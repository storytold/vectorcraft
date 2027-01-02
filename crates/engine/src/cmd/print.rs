//! File → Print as a print-ready PDF or a PostScript file (`file.print`), what it would print
//! (`print.preview`) and the print settings saved with the document (`print.setup`,
//! [`vectorcraft_doc::Document::print_setup`]).

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};

use craft_geom::{Affine, Rect, Vec2};
use craft_i18n::Paper;
/// The region [`Session::use_print_region`] takes. Its `paper` chooses the paper, not its `measurement`.
pub use craft_i18n::Region;
use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Cms, RetainedProfile};
use vectorcraft_doc::{Document, ImageBlob, Node};
use vectorcraft_eps::{DataFormat, DeviceInk, Level, MAX_PPD_BYTES, Ppd, PrintFonts, PrintJob, PrintPage};
use vectorcraft_pdf::{
    Choice as _, DocumentColors, MAX_PAPER_SIDE, MIN_PAPER_SIDE, Media, PostScriptLevel, PrintDataFormat, PrintLayers, PrintOptions, PrintPreview,
    PrintSettings,
};
use vectorcraft_render::DecodeFailures;
use vectorcraft_render::effects::rendered::{leaving_textures_unread, texture_known_readable, texture_readable};
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, trims_inner_lobes, with_lobe_fallback, with_trim_inner_lobes};
use vectorcraft_text::FontDb;

use super::fileio::pdf::{merge, pdf_error};
use super::fileio::{extension, write_kept_or_return};
use super::flatten::{FlattenOptions, live_instance_warning};
use super::fonts::{PrintedImage, PrintedObjects};
use super::printadvanced::JobFormat;
use super::rasterfx::{LostImages, any_undecodable};
use super::{
    CommandSpec, EngineError, Result, Session, always, bad, bristle_strokes, cmd, has_doc, recorded_switch_or, str_param, switch_or, text_param,
    u64_req,
};

const SETUP: &str = "print.setup";
const PPD: &str = "print.ppd";
/// The warning of a PostScript job whose transparent art was flattened.
const TRANSPARENCY_FLATTENED: &str = "transparency is flattened into opaque art and images (PostScript has none): see flattenerPreset";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "print.setup",
            "Print Setup",
            [],
            None,
            "{preset?: name ([Default] or a saved print preset, any case: print.presets.list; its settings replace the document's, as choosing it in the Print dialog does), settings?: {copies: 1 (1–999), collate: true, reverse, artboards: all|range|ignore (all the art as one page), range: \"1-3, 5\" (1-based, with artboards: range), skipBlank (leave out artboards with no art that prints), sendAsPostscript (a printer whose driver reads PostScript gets the job as RAW PostScript, so named inks such as CutContour reach its RIP by name; off: the job goes through the driver as a PDF), media: letter|legal|tabloid|a3|a4|a5|a6|b4|b5|b4 (jis)|b5 (jis)|b6 (jis)|japanese postcard|japanese double postcard|japanese envelope #3|japanese envelope #4|kaku #2|kaku #3|yonroku-ban|custom (a document never set up is on the paper that print.setup kept last, else on the paper of the system's region (letter in such regions as the United States, Canada and Mexico, a4 elsewhere), [Default] always on the region's; a paper is named by its id or its dialog label, any case and spacing, so `B5 (JIS)` works; b4 and b5 stay the ISO 216 sizes, 250 × 353 and 176 × 250 mm, and the JIS sizes are b4 (jis) 257 × 364 mm, b5 (jis) 182 × 257 mm and b6 (jis) 128 × 182 mm), width, height (custom paper, 3–14400 pt), orientation: portrait|landscape|portraitFlipped|landscapeFlipped, autoRotate: true (turn the paper to each artboard; orientation ignored), transverse (the page a quarter turn on the paper), printLayers: visiblePrintable|visible|all (template layers never print), placement: {origin: topLeft|top|topRight|left|center|right|bottomLeft|bottom|bottomRight (the point of the printed area, the artboard with its bleed and marks, on the same point of the imageable area), x, y (pt, right and down)}, scaling: none|fit|custom|tileFull|tileImageable, scale: {width: 100, height: 100 (1–1000 % with custom and tiling), linked: true (width and height stay equal: give one and the other follows, and turning it on sets the height to the width; a different width and height without linked turn it off, and with linked: true, or linked: null over a linked scale, are an error; a saved scale without linked reads it as false)}, overlap: 0 (pt between tiles), tileRange: \"\" (1-based tiles across then down; empty: all), copiesPerSheet: false (not with tiling: as many copies of each artboard, with its bleed and marks, as fit the imageable area, across then down, not turned; the placement places the grid; an artboard that doesn't fit prints one copy per sheet, with a warning), gutter: 0 (pt between copies, 0–720), margin: 0 (pt the device can't print around the paper: the imageable area is inside it), ppd: {path: \"\" (a PostScript Printer Description file, print.ppd: one of its page sizes is the paper and that size's imageable area replaces the margin; a PPD below language level 3 prints PostScript at level 2; empty: no PPD), pageSize: \"\" (one of its page sizes by keyword; empty: its default)}, marks: {trim, registration, colorBars, pageInfo, kind: roman|japanese, weight: 0.25, offset: 6} (as document.exportPdf, at the paper's scale; page information adds the tile and the ink), bleed: {useDocument: true (the document's bleed, document.setup), top, bottom, left, right} (pt), output: {mode: composite|separations (one gray page per ink that prints)|inRipSeparations (one composite page in CMYK and spot inks: PostScript output asks the output device to make a plate of each ink that prints, with its halftone screen; PDF output asks for none, with a note), emulsion: up|down (down mirrors), image: positive|negative, spotsToProcess (both separation modes), overprintBlack: false (both separation modes: solid 100% K or 100% gray fills, strokes and characters, to within half a percent, overprint in the printed copy, gradients when every stop is (every point of a freeform one); rich, RGB, spot-linked and lighter blacks are not marked, and paints already set to overprint keep it; composite ignores it), inks: [{name: \"Cyan\"|…|a spot swatch, print: true, frequency (lpi, default 60), angle (screen angle, degrees counter-clockwise as PostScript setscreen takes it; default C 15, M 75, Y 0, K 45, spots 45), convertToProcess: false (a spot ink only: it prints on the process plates, with no plate of its own, and its print, frequency and angle are kept for when it prints as a spot ink again; spotsToProcess converts every spot ink whatever it says)}]}, graphics: {autoFlatness: true, flatness: 1 (0.2–100), fonts: none|subset|complete (PostScript output: subset (default) sends each page the glyphs it shows, complete sends every glyph of each font once before the first page, none sends no font and names the printer's own; PDF output embeds subsets of the fonts whose licenses allow it, and draws the others as outlines, with any of them, and none or complete adds a note), postscript: \"3\"|\"2\" (the language level of a PostScript file), dataFormat: ascii|binary (ASCII sends PostScript image data as ASCII85 text. Binary sends it in counted %%BeginData blocks and reports when reused Level 2 images stay in ASCII85)}, color: {intent: perceptual|relativeColorimetric|saturation|absoluteColorimetric, preserveNumbers: true (CMYK colors keep their values), profile: \"\" (the printer profile, an RGB or CMYK one: composite PDF colors are converted to it with the intent, separations separate with a CMYK one; empty: as they are)}, advanced: {printAsBitmap (composite pages print as one image each, at bitmapResolution, or lower for a page larger than 64 Mpx or 32,768 px a side, with a warning when bitmapResolution was given), bitmapResolution: 0 (ppi Print as Bitmap prints at on paper, so a print scale above 100% renders more pixels, 1–9600; 0: the document's raster effects resolution; other output leaves it unused), overprints: preserve|discard|simulate (composite output; preserve writes them to overprint (/OP) and includes brush art in composite PostScript, simulate prints them as Overprint Preview shows them; separations always keep them), flattenerPreset: \"\" (a flattener preset, built-in or saved: transparency is flattened before printing; empty: it prints live; PostScript defaults to medium)}, tileOrigin: {placed: false, x, y} (where the Print Tiling tool put the pages: print.tiling.set), printerOptions: {InputSlot: \"Tray2\", MediaType: \"Glossy\"} (the printer driver's own job options, keyword → choice, as print.printerOptions lists them: the paper tray, media type and the like; \"\" leaves an option to the printer; kept with the settings and presets, sent with the job by the app's file.print on macOS and Linux)}} store the print settings with the document, over the ones it has or the preset's (null keeps a value), as one undo step, and keep their paper (media, width, height) in the preferences: the Print dialog opens on it for a document never set up; no settings or preset → {settings} (the current ones, defaults if never set up)",
            has_doc,
            setup
        ),
        cmd!(
            query "print.preview",
            "Print Preview",
            [],
            None,
            "{preset?: name (as print.setup's: its settings instead of the document's), settings?: {…settings of print.setup} (over the document's or the preset's), includeArtboardFill?: true (each artboard's background color prints behind its art; false leaves it out), format?: pdf (default) | postscript (for output-specific setting notes), flattenerPreset?: \"medium\" (PostScript: as file.print's, for the warnings)} → {pages (copies included), sheets: [{artboard (0-based; null with artboards ignored), tile? (1-based), ink? (separations), width, height (pt, the page), orientation, scale: [width %, height %], transform: [a, b, c, d, e, f] (document space → the page, pt, y down), area: [x0, y0, x1, y1] (the document region the page prints), trim: [x0, y0, x1, y1] (the artboard on the page; with copies per sheet, the box around every copy's), copies?: [[x0, y0, x1, y1]…] (copies per sheet: each copy's artboard on the page, across then down), copyOffsets?: [[dx, dy]…] (each copy's offset from the first, in page axes and points, in the same order as copies), imageable: [x0, y0, x1, y1] (the imageable area on the page)}] (one copy, in order), ppd?: {path, nickname, pageSize, label, width, height, edges: [left, top, right, bottom] (pt the device can't print; null: the margin), languageLevel, resolution: [x, y] (dpi)} (the PPD's paper, when the settings name one), tiles: [{artboard, columns, rows, printed: [1-based tiles], tiles: [[x0, y0, x1, y1]…] (document space)}], inks: [{name, spot, print, frequency, angle}] (both separation modes: the plates, the output device's with inRipSeparations), documentInks: [{name, spot, print, frequency, angle, convertToProcess?: true (a spot ink printing as process, with no plate)}] (both separation modes: every ink of the document), warnings (art larger than the imageable area, type that prints in the fallback font, type that doesn't fit its frame, an image that can't be decoded, why a 3D object in Rendered mode prints with its shaded faces, more than 30 bristle brush strokes in the document, options not applied yet…), settings, layout: {settings (resolved paper settings), imageable: [left, top, right, bottom] | null (resolved unprintable edges, pt)} (one paper snapshot for artwork and marks)} without printing",
            has_doc,
            preview
        ),
        cmd!(
            "file.print",
            "Print",
            [],
            Some("Cmd+P"),
            "{preset?: name (as print.setup's: its settings instead of the document's; the saved settings stay), settings?: {…settings of print.setup} (over the document's or the preset's), includeArtboardFill?: true (each artboard's background color prints behind its art; false leaves it out), path?, format?: pdf (default: a print-ready PDF) | postscript (the default for a .ps path: a PostScript file with DSC comments, %%Pages, a page per sheet with its paper size, marks, separations with their ink and halftone screen, or with inRipSeparations a request that the output device make them, the fixed flatness, negatives), level?: 3|2 (the PostScript language level. It defaults to the settings' graphics.postscript. With a PPD below level 3, it defaults to 2 and refuses an explicit level 3), dataFormat?: ascii|binary (PostScript image data. Defaults to the settings' graphics.dataFormat. Binary output reports when reused Level 2 images stay in ASCII85), flattenerPreset?: \"medium\" (PostScript: the preset that flattens transparency, high, low or a saved preset from flattener.presets.list), acknowledgeLoss?: bool (with path: write over the file the document was read from although reading it left things out), maxPages?: n (a whole number: the job is composed only when it prints at most n pages, copies counted; with more, nothing is composed or written and the reply is {pages, format}), forPrinter?: bool (the PDF goes to a print queue: a page whose paper is turned to landscape is written upright, the art turned a quarter anticlockwise, as a printer driver turns a landscape job; macOS prints a landscape page as it is, cut off on upright paper; paper wide in Portrait and transverse pages stay as they are), spoolerCopies?: bool (the PDF goes to a print queue that makes the copies: it holds one copy, and the reply adds copies and collate for the queue; pages still counts every copy; an error with a path or PostScript), documentColors?: profile|device|srgb (how a composite PDF of a CMYK document writes its colors when color.profile is empty; default profile: the document's ink numbers, tagged with its CMYK profile, or, when it holds overprints that advanced.overprints keeps, device CMYK with that profile as the output intent; device: the ink numbers as device CMYK, untagged; srgb: every color, spot and Registration colors and printer's marks included, converted to sRGB, with overprints knocking out; no effect on an RGB document, separations or a job with a printer profile; an error with PostScript)} print the document, one page per sheet of paper (per tile, per ink, per copy; with copiesPerSheet, a sheet holds as many copies of an artboard as fit) → {pages, format, path, bytes, warnings, printerOptions? (PDF: the settings' printer driver options, for the print queue)}; no path → {dataBase64, bytes, pages, format, warnings, printerOptions?}. A document with more than 30 bristle brush strokes prints with a warning. Raster effects print at the document's raster effects resolution; a PDF leaves halftone screens and flatness to the output device. A PDF or PostScript print job can stop while reading separated image plates or between output sheets. If the print job observes cancellation before file replacement, the existing output file stays intact. With output.mode separations or inRipSeparations the job is an error when there isn't enough memory for the inks of an image that prints.",
            has_doc,
            print
        ),
        cmd!(
            query "print.ppd",
            "Read PPD",
            [],
            None,
            "{path} read a PostScript Printer Description (.ppd, at most 4 MB) → {path, nickname, languageLevel (null: not given), resolution: [x, y] (its default, dpi; null: not given), defaultPageSize, pageSizes: [{name (the keyword print.setup's ppd.pageSize takes), label, width, height (pt), edges: [left, top, right, bottom] (pt its imageable area leaves; null: none given)}]} (sizes from 3 to 14400 pt)",
            always,
            ppd_info
        ),
    ]
}

/// The keys of the paper `print.setup` keeps in the preferences (`Prefs::last_print_paper`).
pub const PAPER: [&str; 3] = ["media", "width", "height"];

/// Read at most the PPD size limit plus one byte from `path`, then parse or refuse it.
fn read_ppd(cmd: &str, path: &str) -> Result<Ppd> {
    let bytes = super::fileio::read_file_head(path, MAX_PPD_BYTES + 1).map_err(|e| bad(cmd, format!("PPD: {e}")))?;
    vectorcraft_eps::parse_ppd(&bytes).map_err(|e| bad(cmd, format!("{path}: {e}")))
}

/// A page size's unprintable edges, `[left, top, right, bottom]` (pt), from its imageable area.
fn edges(size: &vectorcraft_eps::PpdPageSize) -> Option<[f64; 4]> {
    size.imageable.map(|[l, b, r, t]| [l, size.height - t, size.width - r, b].map(|v| v.max(0.0)))
}

fn ppd_info(_: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(PPD, "path: the .ppd file to read"))?;
    let ppd = read_ppd(PPD, path)?;
    let sizes: Vec<Value> =
        ppd.page_sizes.iter().map(|s| json!({ "name": s.name, "label": s.label, "width": s.width, "height": s.height, "edges": edges(s) })).collect();
    Ok(json!({
        "path": path,
        "nickname": ppd.nickname,
        "languageLevel": ppd.language_level,
        "resolution": ppd.default_resolution.map(|(x, y)| [x, y]),
        "defaultPageSize": ppd.default_size().map(|s| s.name.clone()),
        "pageSizes": sizes,
    }))
}

/// `set` as it lays out: with a PPD (`ppd.path`), the page size `ppd.pageSize` names (else the
/// PPD's default) is the paper and its imageable area gives the unprintable edges, and a PPD below
/// language level 3 makes the PostScript level 2; without one, `set` as it is. → the settings and
/// what the PPD gave (`print.preview`'s `ppd`).
pub(crate) fn laid_out(cmd: &str, mut set: PrintSettings) -> Result<(PrintSettings, Option<Value>)> {
    let path = set.ppd.path.trim().to_string();
    if path.is_empty() {
        return Ok((set, None));
    }
    let ppd = read_ppd(cmd, &path)?;
    let wanted = set.ppd.page_size.trim();
    let size = if wanted.is_empty() { ppd.default_size() } else { ppd.page_size(wanted) };
    let Some(size) = size else {
        let names: Vec<&str> = ppd.page_sizes.iter().map(|s| s.name.as_str()).collect();
        return Err(bad(
            cmd,
            match names.is_empty() {
                true => format!("{path}: the PPD lists no page size from {MIN_PAPER_SIDE} to {MAX_PAPER_SIDE} pt"),
                false => format!("ppd.pageSize: the PPD has no page size `{wanted}` ({})", names.join(", ")),
            },
        ));
    };
    set.media = Media::Custom;
    set.width = size.width;
    set.height = size.height;
    set.imageable = edges(size);
    if ppd.language_level.is_some_and(|l| l < 3) {
        set.graphics.postscript = PostScriptLevel::Two;
    }
    set.check().map_err(|e| pdf_error(cmd, e))?;
    let info = json!({
        "path": path,
        "nickname": ppd.nickname,
        "pageSize": size.name,
        "label": size.label,
        "width": size.width,
        "height": size.height,
        "edges": set.imageable,
        "languageLevel": ppd.language_level,
        "resolution": ppd.default_resolution.map(|(x, y)| [x, y]),
    });
    Ok((set, Some(info)))
}

impl Session {
    /// Start documents never set up for printing, and the [Default] print preset, on the paper of `region`: Letter in
    /// such regions as the United States, Canada and Mexico, and A4 elsewhere. A session starts on Letter until its
    /// host gives the system's region.
    pub fn use_print_region(&mut self, region: &Region) {
        self.region_paper = match region.paper {
            Paper::A4 => Media::A4,
            Paper::Letter => Media::Letter,
        };
    }

    /// The default print settings, those of the [Default] print preset: on the region's paper
    /// ([`Session::use_print_region`]), whose size a custom paper given no size takes.
    pub fn default_print_settings(&self) -> PrintSettings {
        // test-lint: allow letter-paper the region's paper goes over it below
        let default = PrintSettings::default();
        let (width, height) = self.region_paper.size().unwrap_or((default.width, default.height));
        PrintSettings { media: self.region_paper, width, height, ..default }
    }

    /// The print settings of a document never set up: the default ones on the paper `print.setup` kept last
    /// ([`crate::Prefs::last_print_paper`]), or on the region's when none is kept or it no longer reads (an older or
    /// edited preferences file).
    pub fn first_print_settings(&self) -> PrintSettings {
        let default = self.default_print_settings();
        with_paper(&default, &self.prefs.last_print_paper).unwrap_or(default)
    }
}

/// `set` on the paper `kept` ([`PAPER`]'s keys; one left out keeps `set`'s); `None` when it doesn't read or can't print.
fn with_paper(set: &PrintSettings, kept: &serde_json::Map<String, Value>) -> Option<PrintSettings> {
    let side = |key: &str, default: f64| kept.get(key).map_or(Some(default), Value::as_f64);
    let set = PrintSettings {
        media: kept.get("media").map_or(Ok(set.media), Media::deserialize).ok()?,
        width: side("width", set.width)?,
        height: side("height", set.height)?,
        ..set.clone()
    };
    set.check().is_ok().then_some(set)
}

/// The print settings saved with `doc`, a document of `s` ([`Session::first_print_settings`] if never set up), as JSON.
fn saved(s: &Session, doc: &Document) -> Value {
    doc.print_setup.clone().unwrap_or_else(|| serde_json::to_value(s.first_print_settings()).unwrap_or_default())
}

/// The settings of `doc`, a document of `s`, with `p.settings` over them, checked.
pub(crate) fn settings(cmd: &str, s: &Session, doc: &Document, p: &Value) -> Result<PrintSettings> {
    settings_over(cmd, saved(s, doc), p)
}

/// The settings `p` asks for: those of the print preset `p.preset` names ([Default] or a saved
/// one, any case), else those saved with `doc`, with `p.settings` over them, checked.
fn preset_or_saved(cmd: &str, s: &Session, doc: &Document, p: &Value) -> Result<PrintSettings> {
    let base = match p.get("preset") {
        None | Some(Value::Null) => saved(s, doc),
        Some(Value::String(name)) => {
            let set = s.print_preset_settings(name).ok_or_else(|| {
                let names: Vec<String> = s.print_presets().into_iter().map(|q| q.name).collect();
                bad(cmd, format!("no print preset named `{name}` (presets: {})", names.join(", ")))
            })?;
            to_json(&set)?
        }
        Some(_) => return Err(bad(cmd, "preset must be the name of a print preset")),
    };
    settings_over(cmd, base, p)
}

/// The settings `v` (JSON) with `p.settings` over them, checked.
pub(crate) fn settings_over(cmd: &str, mut v: Value, p: &Value) -> Result<PrintSettings> {
    match p.get("settings") {
        None | Some(Value::Null) => {}
        Some(over @ Value::Object(_)) => merge(&mut v, over),
        Some(_) => return Err(bad(cmd, "settings must be an object")),
    }
    link_scale(cmd, &mut v, p.get("settings").and_then(|s| s.get("scale")).filter(|s| s.is_object()))?;
    let set = PrintSettings::deserialize(&v).map_err(|e| bad(cmd, format!("print settings: {e}")))?;
    set.check().map_err(|e| pdf_error(cmd, e))?;
    Ok(set)
}

/// Keep the custom scale's width and height equal in the merged settings `v` while `scale.linked`
/// is on, after `over` (the request's `scale`) was merged in: the one side the request gives sets
/// the other, and otherwise the height takes the width (as turning the link on does). A request
/// that gives a different width and height without a `linked` key turns the link off; with
/// `linked: true`, or with `linked: null` over a linked scale, it is refused.
fn link_scale(cmd: &str, v: &mut Value, over: Option<&Value>) -> Result<()> {
    let given = |k: &str| over.and_then(|o| o.get(k)).filter(|x| !x.is_null());
    let (width, height) = (given("width").cloned(), given("height").cloned());
    let apart = matches!((&width, &height), (Some(w), Some(h)) if w.as_f64() != h.as_f64());
    let Some(scale) = v.get_mut("scale").and_then(Value::as_object_mut) else { return Ok(()) };
    if apart && over.and_then(|o| o.get("linked")).is_none() {
        scale.insert("linked".into(), Value::Bool(false));
    }
    if scale.get("linked") != Some(&Value::Bool(true)) {
        return Ok(());
    }
    if apart {
        return Err(bad(cmd, "scale: give one percentage, or the same width and height, while scale.linked is on (linked: false scales them apart)"));
    }
    let (from, to) = if width.is_none() && height.is_some() { ("height", "width") } else { ("width", "height") };
    if let Some(value) = scale.get(from).cloned() {
        scale.insert(to.into(), value);
    }
    Ok(())
}

pub(crate) fn to_json(set: &PrintSettings) -> Result<Value> {
    serde_json::to_value(set).map_err(|e| EngineError::Other(e.to_string()))
}

fn setup(s: &mut Session, p: &Value) -> Result<Value> {
    let doc = &s.doc()?.doc;
    let set = to_json(&preset_or_saved(SETUP, s, doc, p)?)?;
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    if !given("settings") && !given("preset") {
        return Ok(json!({ "settings": set }));
    }
    let changed = doc.print_setup.as_ref() != Some(&set);
    // The paper kept is the one a document never set up opens Print on.
    s.prefs.last_print_paper = PAPER.iter().filter_map(|k| Some((k.to_string(), set.get(*k)?.clone()))).collect();
    if changed {
        let stored = set.clone();
        s.edit("Print Setup", |d, _| {
            d.print_setup = Some(stored);
            Ok(())
        })?;
    }
    Ok(json!({ "settings": set }))
}

fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    preview_layout(s, p, None).map(|(preview, _)| preview)
}

/// Recovered artwork can be reused across settings changes that leave the artwork unchanged.
#[derive(Default)]
pub struct PreviewArtCache {
    prepared: Option<CachedPreviewArt>,
    link_check: Option<std::sync::mpsc::Receiver<bool>>,
    /// The images of the last preview that nothing had tried to decode when it was made.
    untried: Arc<Vec<Untried>>,
    /// When their last check started, in seconds.
    image_check_started: Option<f64>,
}

/// Minimum time in seconds between checks of the same preview's images.
pub const IMAGE_CHECK_RETRY: f64 = 2.0;

struct CachedPreviewArt {
    document: (u64, u64),
    path: Option<String>,
    links_from: Option<String>,
    layers: PrintLayers,
    changed_plates: BTreeSet<vectorcraft_doc::NodeId>,
    /// The fonts the document was laid out in ([`Document::type_measured`]).
    type_measured: u64,
    art: PreparedPrintArt,
    files: Arc<super::links::OutputFiles>,
    /// The [`printed_face_warnings`] of the last preview.
    face_warnings: Option<FaceWarnings>,
}

/// The [`printed_face_warnings`] of a preview that prints the objects in `areas`, as a bitmap or not.
struct FaceWarnings {
    areas: Vec<Rect>,
    bitmap: bool,
    warnings: Vec<String>,
    /// The textures of these objects that nothing had tried to decode when the warnings were made.
    textures: Vec<Untried>,
}

/// An image of a preview that [`PreviewArtCache::start_image_check`] has to decode.
#[derive(Clone)]
enum Untried {
    /// An image that prints.
    Printed(ImageBlob),
    /// A texture of a 3D object that prints as an image, and whether it decodes, once [`Self::decodable`] has told.
    Texture(ImageBlob, Arc<OnceLock<bool>>),
}

impl Untried {
    /// Whether the image decodes, when something has tried that.
    fn known_decodable(&self) -> Option<bool> {
        match self {
            Self::Printed(image) => vectorcraft_render::image_known_decodable(image),
            Self::Texture(image, readable) => readable.get().copied().or_else(|| texture_known_readable(image)),
        }
    }

    /// Whether the image decodes. This decodes it when nothing has tried that.
    fn decodable(&self) -> bool {
        match self {
            Self::Printed(image) => vectorcraft_render::image_decodable(image),
            Self::Texture(image, readable) => *readable.get_or_init(|| texture_known_readable(image).unwrap_or_else(|| texture_readable(image))),
        }
    }
}

impl CachedPreviewArt {
    fn matches_document(&self, state: &crate::DocState) -> bool {
        self.document == (state.uid, state.revision) && self.path == state.path && self.links_from == state.links_from
    }
}

impl PreviewArtCache {
    pub(crate) fn forget_document(&mut self, uid: u64) {
        if self.prepared.as_ref().is_some_and(|art| art.document.0 == uid) {
            self.clear();
        }
    }

    /// Drop the prepared artwork if any file its recovery depended on changed.
    pub fn invalidate_changed_links(&mut self, state: Option<&crate::DocState>) -> bool {
        let changed =
            self.prepared.as_ref().zip(state).is_some_and(|(art, state)| {
                art.document == (state.uid, state.revision) && (!art.matches_document(state) || art.files.changed(false))
            });
        if changed {
            self.clear();
        }
        changed
    }

    /// Snapshot the prepared preview's file checks so the dialog can run them off its UI thread.
    pub fn submission_link_check(&self) -> Option<impl FnOnce() -> bool + Send + use<>> {
        let files = self.prepared.as_ref()?.files.clone();
        let scope = crate::file_access::ScopeHandle::capture();
        (!files.is_empty()).then_some(move || scope.run(|| files.changed(true)))
    }

    /// Drop the artwork and any pending check of that snapshot.
    pub fn clear(&mut self) {
        self.prepared = None;
        self.link_check = None;
        self.forget_images();
    }

    fn forget_images(&mut self) {
        self.untried = Arc::default();
        self.image_check_started = None;
    }

    /// Whether one of the `images` that print is known not to decode. The ones nothing has tried to
    /// decode are kept for [`Self::start_image_check`], so that a preview made on the UI thread
    /// decodes none. So are the textures that its [`Self::face_warnings`] leave untried, also one that was found
    /// not to decode since those were made, which they leave out ([`Self::found_undecodable`]).
    fn note_images(&mut self, images: impl Iterator<Item = ImageBlob>) -> bool {
        self.forget_images();
        let (mut untried, mut undecodable) = (vec![], false);
        for image in images.map(Untried::Printed) {
            // Asked once an image: another thread may be decoding it.
            match image.known_decodable() {
                Some(true) => {}
                Some(false) => {
                    undecodable = true;
                    untried.clear();
                    break;
                }
                None => untried.push(image),
            }
        }
        let faces = self.prepared.as_ref().and_then(|art| art.face_warnings.as_ref());
        let textures = faces.into_iter().flat_map(|made| &made.textures);
        untried.extend(textures.filter(|texture| texture.known_decodable() != Some(true)).cloned());
        self.untried = Arc::new(untried);
        undecodable
    }

    /// Whether an image that prints, or a texture, was found not to decode after the last preview was
    /// made: that preview's warnings leave it out.
    pub fn found_undecodable(&self) -> bool {
        self.untried.iter().any(|image| image.known_decodable() == Some(false))
    }

    /// Whether any image is still unknown and no check is running.
    pub fn needs_image_check(&self) -> bool {
        Arc::weak_count(&self.untried) == 0 && self.untried.iter().any(|image| image.known_decodable().is_none())
    }

    /// The decoding of the images that the last preview left untried, to run off the UI thread.
    /// Returns `None` while a check is running, all results are known, or the retry delay has not
    /// passed since the last start. `now` is the current time in seconds. The check stops at the
    /// first image that can't be decoded, and once another preview or [`Self::clear`] replaces them.
    pub fn start_image_check(&mut self, now: f64) -> Option<impl FnOnce() + Send + use<>> {
        if self.image_check_started.is_some_and(|started| now - started < IMAGE_CHECK_RETRY) || !self.needs_image_check() {
            return None;
        }
        self.image_check_started = Some(now);
        let (images, count) = (Arc::downgrade(&self.untried), self.untried.len());
        Some(move || {
            for i in 0..count {
                let Some(image) = images.upgrade().and_then(|images| images.get(i).cloned()) else { return };
                if !image.decodable() {
                    return;
                }
            }
        })
    }

    pub(super) fn start_link_check(&mut self) -> Option<impl FnOnce() + Send + use<>> {
        if self.link_check.is_some() {
            return None;
        }
        let check = self.submission_link_check()?;
        let (tx, rx) = std::sync::mpsc::channel();
        self.link_check = Some(rx);
        Some(move || {
            let _ = tx.send(check());
        })
    }

    pub(super) fn poll_link_check(&mut self) -> bool {
        let Some(rx) = &self.link_check else { return false };
        let changed = match rx.try_recv() {
            Ok(changed) => changed,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        };
        self.link_check = None;
        if changed {
            self.clear();
        }
        changed
    }

    #[cfg(test)]
    pub(crate) fn prepared_art(&self) -> Option<Arc<Document>> {
        self.prepared.as_ref().map(|art| art.art.doc.clone())
    }

    #[cfg(test)]
    pub(crate) fn assume_current_link_stamps(&mut self) {
        Arc::make_mut(&mut self.prepared.as_mut().unwrap().files).assume_current_stamps();
    }

    /// Whether an external file can change the prepared artwork.
    pub fn watches_links(&self) -> bool {
        self.prepared.as_ref().is_some_and(|art| !art.files.is_empty())
    }

    fn art(&mut self, state: &crate::DocState, layers: PrintLayers, changed_plates: &BTreeSet<vectorcraft_doc::NodeId>) -> PreparedPrintArt {
        if let Some(cached) = &self.prepared
            && cached.matches_document(state)
            && cached.layers == layers
            && &cached.changed_plates == changed_plates
            && cached.type_measured == state.doc.type_measured.get()
        {
            return cached.art.clone();
        }
        let (art, files) = super::links::OutputFiles::capture(|| full_print_art(state, layers));
        self.link_check = None;
        self.prepared = Some(CachedPreviewArt {
            document: (state.uid, state.revision),
            path: state.path.clone(),
            links_from: state.links_from.clone(),
            layers,
            changed_plates: changed_plates.clone(),
            type_measured: state.doc.type_measured.get(),
            art: art.clone(),
            files: Arc::new(files),
            face_warnings: None,
        });
        art
    }

    /// The [`printed_face_warnings`] of the prepared artwork over `areas`. They are made again only for other
    /// artwork or areas, when `bitmap` changes, or when one of their textures was found not to decode: most settings
    /// of the Print dialog change none of these. They decode no texture ([`Self::note_images`]).
    fn face_warnings(&mut self, areas: &[Rect], bitmap: bool) -> Vec<String> {
        let Some(cached) = &mut self.prepared else { return vec![] };
        let readable = |made: &FaceWarnings| !made.textures.iter().any(|texture| texture.known_decodable() == Some(false));
        if let Some(made) = cached.face_warnings.as_ref().filter(|made| made.areas == areas && made.bitmap == bitmap && readable(made)) {
            return made.warnings.clone();
        }
        let (warnings, textures) = leaving_textures_unread(|| printed_face_warnings(&cached.art.doc, areas, bitmap));
        let textures = textures.into_iter().map(|image| Untried::Texture(image, Arc::default())).collect();
        cached.face_warnings = Some(FaceWarnings { areas: areas.to_vec(), bitmap, warnings: warnings.clone(), textures });
        warnings
    }
}

/// Artwork prepared for a print preview, with warnings from reading its linked files.
#[derive(Clone, Debug)]
pub struct PreparedPrintArt {
    /// The document the sheets draw.
    pub doc: Arc<Document>,
    /// The warnings for the colors that linked files left off.
    color_notes: Vec<String>,
}

/// The print preview and the prepared artwork used for its sheet layout.
pub type PreviewArtwork = (Value, PreparedPrintArt);

pub fn preview_with_art(s: &Session, p: &Value, cache: &mut PreviewArtCache) -> Result<PreviewArtwork> {
    // A preview that fails leaves no images to check.
    cache.forget_images();
    let (preview, files) = super::links::OutputFiles::capture(|| preview_layout(s, p, Some(cache)));
    if let Some(art) = &mut cache.prepared {
        Arc::make_mut(&mut art.files).include(files);
    }
    preview
}

/// The preview's `documentInks` for settings `p` that [`preview_with_art`] refuses, such as ones
/// with no ink set to print or with a frequency out of range: the inks with those options, so that
/// they can be changed. `Null` for composite output.
pub fn document_inks(s: &Session, p: &Value, cache: &mut PreviewArtCache) -> Result<Value> {
    let state = s.doc()?;
    let mut settings = saved(s, &state.doc);
    if let Some(over @ Value::Object(_)) = p.get("settings") {
        merge(&mut settings, over);
    }
    let set = PrintSettings::deserialize(&settings).map_err(|e| bad("print.preview", format!("print settings: {e}")))?;
    if !set.output.mode.separates() {
        return Ok(Value::Null);
    }
    // Baking the art for printing keeps its swatches, which the inks come from, so the cached art is enough.
    let (inks, _) = vectorcraft_pdf::document_inks(&cache.art(state, set.print_layers, &BTreeSet::new()).doc, &set);
    serde_json::to_value(inks).map_err(|e| EngineError::Other(e.to_string()))
}

fn preview_layout(s: &Session, p: &Value, cache: Option<&mut PreviewArtCache>) -> Result<PreviewArtwork> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let (result, notes) = with_stroke_notes(|| preview_job(s, p, cache));
    let (mut preview, art) = result?;
    add_stroke_notes(&mut preview, notes);
    Ok((preview, art))
}

/// The name of the preset that flattens a PostScript job of `set`, as PostScript has no transparency:
/// `flattenerPreset` of `p`, else the Advanced preset, else medium. A null or blank name is none.
fn postscript_flattener(cmd: &str, p: &Value, set: &PrintSettings) -> Result<String> {
    let given = if p["flattenerPreset"].is_null() { None } else { text_param(p, "flattenerPreset", cmd)? };
    let named = [given, Some(set.advanced.flattener_preset.as_str())];
    Ok(named.into_iter().flatten().find(|n| !n.trim().is_empty()).unwrap_or("medium").to_owned())
}

/// Lay out the print job and collect its preview notes.
fn preview_job(s: &Session, p: &Value, mut cache: Option<&mut PreviewArtCache>) -> Result<PreviewArtwork> {
    const C: &str = "print.preview";
    let state = s.doc()?;
    let doc = &state.doc;
    let postscript = to_postscript(C, p.get("format"), None)?;
    let set = preset_or_saved(C, s, doc, p)?;
    // The settings answered keep the preset they hold.
    let mut flattened = Cow::Borrowed(&set);
    if postscript {
        flattened.to_mut().advanced.flattener_preset = postscript_flattener(C, p, &set)?;
    }
    let flattener = super::printadvanced::flattener(C, &flattened, &s.prefs.flattener_presets)?;
    let include_fill = super::fileio::include_artboard_fill(p).map_err(|e| bad(C, e))?;
    let (laid, ppd) = laid_out(C, set.clone())?;
    let art = match cache.as_deref_mut() {
        Some(cache) => cache.art(state, laid.print_layers, &BTreeSet::new()),
        None => full_print_art(state, laid.print_layers),
    };
    let full = &art.doc;
    let _reads = full.use_prepared_placed_reads();
    let filled = include_fill.then(|| full.with_artboard_fills(0..full.artboards.len())).flatten();
    let doc = filled.as_ref().unwrap_or(full);
    let (pv, fallback) = with_lobe_fallback(|| vectorcraft_pdf::preview_for_output(doc, &laid, postscript));
    let mut pv = pv.map_err(|e| pdf_error(C, e))?;
    if fallback {
        pv.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    pv.setting_notes.extend(super::printadvanced::bitmap_notes(C, doc, &laid)?);
    let bitmap = laid.advanced.print_as_bitmap && laid.output.mode == vectorcraft_pdf::OutputMode::Composite;
    let live = !postscript && !bitmap && flattener.is_none();
    let on_plates = postscript && laid.output.mode == vectorcraft_pdf::OutputMode::Separations;
    let omits = live || on_plates && flattener.as_ref().is_none_or(|o| o.preserve_overprints);
    let printed = areas(&pv);
    let ArtWarnings { fallbacks: mut warnings, typed, mut images, missing_image, .. } = art_warnings(doc, &laid, &printed, bitmap, omits, postscript);
    let printed = shown_areas(&printed, bitmap);
    let faces = match cache.as_deref_mut() {
        Some(cache) => cache.face_warnings(&printed, bitmap),
        None => printed_face_warnings(full, &printed, bitmap),
    };
    // Which images a flattener draws is known only once it has run, so with a preset and in
    // PostScript, which is always flattened, all of them count, except those left out of every
    // plate that PostScript separations print.
    if live {
        images.retain(|image| image.in_effect || image.colorized || !vectorcraft_pdf::print_holds_jpeg(&image.blob));
    }
    let oversized = live && images.iter().any(|image| image.colorized && image.blob.exceeds_decode_limit());
    let undecoded = match cache {
        Some(cache) if oversized => {
            cache.note_images(std::iter::empty());
            true
        }
        Some(cache) => cache.note_images(images.into_iter().map(|image| image.blob)),
        None => oversized || any_undecodable(&images)?,
    };
    if undecoded || missing_image {
        warnings.push(super::rasterfx::UNDECODED.to_owned());
    }
    warnings.append(&mut pv.warnings);
    warnings.extend(art.color_notes.iter().cloned());
    warnings.extend(faces);
    warnings.extend(typed);
    warnings.extend(bristle_strokes::warning(&state.doc).map(str::to_owned));
    // What the job loses comes first, then the notes on the options.
    warnings.append(&mut pv.setting_notes);
    pv.warnings = warnings;
    let mut v = serde_json::to_value(pv).map_err(|e| EngineError::Other(e.to_string()))?;
    if let Some(ppd) = ppd {
        v["ppd"] = ppd;
    }
    v["settings"] = to_json(&set)?;
    // Keep the resolved paper and unprintable edges together for preview consumers.
    v["layout"] = json!({"settings": to_json(&laid)?, "imageable": laid.imageable});
    Ok((v, art))
}

/// Read the paper settings from a preview, including the edges omitted when saving settings.
pub fn preview_paper_settings(layout: &Value) -> serde_json::Result<PrintSettings> {
    let mut settings: PrintSettings = serde_json::from_value(layout["settings"].clone())?;
    settings.imageable = serde_json::from_value(layout["imageable"].clone())?;
    Ok(settings)
}

/// Reuse the Print dialog's saved settings and page geometry for production preflight, without
/// printing, writing a file or duplicating its type warnings.
pub(super) struct PreflightContext<'a> {
    pub art: Cow<'a, Document>,
    pub layers: PrintLayers,
    pub bitmap: bool,
    pub pages: Vec<(Rect, Affine)>,
    pub warnings: Vec<String>,
    /// Actual artboards in the saved Print scope; none when Print ignores artboards.
    pub saved_artboards: Option<Vec<usize>>,
}

pub(super) fn preflight_context<'a>(
    s: &'a Session,
    indices: Option<&[usize]>,
    cache: Option<&mut PreviewArtCache>,
    changed_plates: &BTreeSet<vectorcraft_doc::NodeId>,
) -> Result<PreflightContext<'a>> {
    let state = s.doc()?;
    let settings = if let Some(indices) = indices {
        json!({ "settings": { "artboards": "range", "range": indices.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(",") } })
    } else {
        json!({})
    };
    let (set, _) = laid_out("document.preflight", preset_or_saved("document.preflight", s, &state.doc, &settings)?)?;
    super::printadvanced::flattener("document.preflight", &set, &s.prefs.flattener_presets)?;
    let full = if let Some(cache) = cache {
        cache.invalidate_changed_links(Some(state));
        (*cache.art(state, set.print_layers, changed_plates).doc).clone()
    } else {
        full_print_art_of(&state.doc, super::links::LinkBase::of(state), set.print_layers).0
    };
    let _reads = full.use_prepared_placed_reads();
    let filled = full.with_artboard_fills(0..full.artboards.len());
    let mut pv = vectorcraft_pdf::preview(filled.as_ref().unwrap_or(&full), &set).map_err(|e| pdf_error("document.preflight", e))?;
    let pages = printed_areas_with_transforms(&pv);
    let saved_artboards = (indices.is_none() && !matches!(set.artboards, vectorcraft_pdf::PrintArtboards::Ignore)).then(|| {
        let mut seen = BTreeSet::new();
        pv.sheets.iter().filter_map(|sheet| sheet.artboard).filter(|index| seen.insert(*index)).collect()
    });
    pv.setting_notes.extend(super::printadvanced::bitmap_notes("document.preflight", filled.as_ref().unwrap_or(&full), &set)?);
    pv.warnings.append(&mut pv.setting_notes);
    let bitmap = set.advanced.print_as_bitmap && set.output.mode == vectorcraft_pdf::OutputMode::Composite;
    Ok(PreflightContext { art: Cow::Owned(filled.unwrap_or(full)), layers: set.print_layers, bitmap, pages, warnings: pv.warnings, saved_artboards })
}

/// The parts of the document (document space) that the pages of `pv` print.
pub(super) fn areas(pv: &PrintPreview) -> Vec<Rect> {
    printed_areas_with_transforms(pv).into_iter().map(|(area, _)| area).collect()
}

/// Visible document regions and their transforms, including later copies when a grid is offset.
fn printed_areas_with_transforms(pv: &PrintPreview) -> Vec<(Rect, Affine)> {
    let mut pages = Vec::with_capacity(pv.sheets.len());
    for sheet in &pv.sheets {
        let [x0, y0, x1, y1] = sheet.area;
        let area = Rect::new(x0, y0, x1, y1);
        let to_page = Affine::new(sheet.transform);
        let first = sheet.copies.first().copied().unwrap_or_default();
        let later = sheet.copies.iter().skip(1).map(|copy| Affine::translate((copy[0] - first[0], copy[1] - first[1])) * to_page);
        let placements = std::iter::once(to_page).chain(later);
        collect_copy_areas(&mut pages, area, (sheet.width, sheet.height), placements);
    }
    pages
}

/// Add the visible regions and transforms of one sheet's placements.
fn collect_copy_areas(pages: &mut Vec<(Rect, Affine)>, area: Rect, paper: (f64, f64), placements: impl Iterator<Item = Affine>) {
    let start = pages.len();
    for to_copy in placements {
        let Some(visible) = on_page(area, to_copy, paper) else { continue };
        if visible == area {
            // Every copy has the same scale, so a complete one covers any partial copies.
            pages.truncate(start);
            pages.push((visible, to_copy));
            break;
        }
        pages.push((visible, to_copy));
    }
}

/// The part of `area` (document space) that lands on a `w` × `h` page placed by `to_page`
/// (document space → the page); `None` when none of it does.
fn on_page(area: Rect, to_page: Affine, (w, h): (f64, f64)) -> Option<Rect> {
    let det = to_page.determinant();
    if !(det.is_finite() && det.abs() > 1e-12) {
        return Some(area);
    }
    let page = to_page.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, w, h));
    let r = area.intersect(page);
    (r.area() > 0.0).then_some(r)
}

/// `doc` with its placed files' art mounted for the fallback and type checks, as the PDF writer
/// mounts it: the files placed in the art of the brushes that its strokes draw with are included,
/// and the strokes in a placed file draw with that file's own brushes. With it, the warning that
/// only part of the placed art was mounted.
pub(super) fn inspect_print_placements(doc: &Document, bitmap: bool) -> (Cow<'_, Document>, Option<&'static str>) {
    if !doc.has_placed() && !doc.unknown.contains_key(vectorcraft_brush::DOC_KEY) {
        return (Cow::Borrowed(doc), None);
    }
    let mut scoped = doc.clone();
    vectorcraft_brush::scope_placed_brushes(&mut scoped);
    let (art, incomplete) = if bitmap { scoped.with_bitmap_placed_art() } else { (scoped.with_placed_art(), false) };
    let art = match art {
        Cow::Owned(art) => Cow::Owned(art),
        Cow::Borrowed(_) => Cow::Borrowed(doc),
    };
    (art, incomplete.then_some("Bitmap print warnings checked only part of the placed artwork because the inspection reached its limit."))
}

/// What [`art_warnings`] finds in the art that reaches the printed sheets.
struct ArtWarnings {
    /// Art that prints as a preview of its linked file.
    fallbacks: Vec<String>,
    /// Type in the fallback font and type that doesn't fit.
    typed: Vec<String>,
    /// The pixels of the images that print ([`super::fonts::PrintedArt::images`]).
    images: Vec<PrintedImage>,
    /// Whether an image prints without its pixels ([`super::fonts::PrintedArt::missing_image`]).
    missing_image: bool,
    /// The objects that print ([`super::fonts::PrintedArt::objects`]).
    objects: PrintedObjects,
}

/// What the art of `doc` over the printed `areas` warns of. `omits`: the output leaves out the
/// overprinting colorized images that put no ink down, as a PDF whose art is neither flattened nor
/// printed as a bitmap does, and as PostScript separations do, whose plates are made before they
/// are flattened. Otherwise a flattener draws a damaged one. `postscript`: the output is PostScript.
fn art_warnings(doc: &Document, set: &PrintSettings, areas: &[Rect], bitmap: bool, omits: bool, postscript: bool) -> ArtWarnings {
    let (doc, incomplete) = inspect_print_placements(doc, bitmap);
    let mut layers = doc.layers.clone();
    vectorcraft_pdf::keep_layers(&mut layers, set.print_layers);
    // In-RIP Separations print one composite page that keeps its overprints.
    let (plates, in_rip) = (set.output.mode == vectorcraft_pdf::OutputMode::Separations, set.output.mode == vectorcraft_pdf::OutputMode::InRip);
    let keeps = in_rip || (!plates && set.advanced.overprints == vectorcraft_pdf::PrintOverprints::Preserve);
    let preserves = keeps && !doc.setup.discard_white_overprint;
    let separation = (omits && plates).then(|| vectorcraft_pdf::InklessImages::new(&doc, set, postscript));
    let white = (omits && preserves).then(|| vectorcraft_doc::overprint::DiscardWhite::of(&doc));
    let omitted = |n: &Node| {
        separation.as_ref().is_some_and(|s| s.omits(n))
            || white.as_ref().is_some_and(|w| {
                // The composite writer can decode the masked image before checking its color.
                !n.extras().mask.as_deref().is_some_and(|m| !m.disabled && n.image_quad() == m.art.image_quad())
                    && n.colorize_overprints()
                    && n.extras().colorize.as_deref().is_some_and(|p| w.paper_white(p))
            })
    };
    let printed = super::fonts::printed_art(&doc, &layers, areas, omits.then_some(&omitted), plates);
    let mut fallbacks = fallback_warnings(&printed.fallbacks);
    fallbacks.extend(incomplete.filter(|_| printed.fallbacks.uninspected).map(str::to_owned));
    let overflow: Vec<_> = printed.overflow.into_iter().collect();
    let typed = super::fonts::export_font_warnings_of(printed.fonts).into_iter().chain(super::typecmd::overflow_warning(&overflow)).collect();
    ArtWarnings { fallbacks, typed, images: printed.images, missing_image: printed.missing_image, objects: printed.objects }
}

pub(super) fn fallback_warnings(fallbacks: &super::fonts::PrintedFallbacks) -> Vec<String> {
    let mut warnings = vec![];
    super::links::warn_image_previews(fallbacks.images.len(), &mut warnings);
    super::links::warn_image_preview_limit(fallbacks.image_read_limit.len(), &mut warnings);
    super::place::document::warn_placed_previews(fallbacks.placed.len(), &mut warnings);
    let limited = fallbacks.placed_read_limit.len() + fallbacks.placed_left_out.len();
    super::place::document::warn_placed_preview_limit(limited, &mut warnings);
    super::place::document::warn_placed_without_file(fallbacks.placed_without_file.len(), &mut warnings);
    warnings
}

const PRINT: &str = "file.print";

/// Whether to use PostScript. A named format takes precedence over the path's `.ps` suffix.
pub fn to_postscript(cmd: &str, format: Option<&Value>, path: Option<&str>) -> Result<bool> {
    match format {
        None | Some(Value::Null) => Ok(path.is_some_and(|path| extension(path) == "ps")),
        Some(Value::String(f)) if f == "postscript" => Ok(true),
        Some(Value::String(f)) if f == "pdf" => Ok(false),
        Some(f) => Err(bad(cmd, format!("format `{}`: pdf or postscript", super::fileio::dxf::text(f)))),
    }
}

fn omit_templates(nodes: &mut Vec<Arc<Node>>) {
    nodes.retain_mut(|n| {
        if n.is_template() {
            return false;
        }
        if n.children().is_some()
            && let Some(children) = Arc::make_mut(n).children_mut()
        {
            omit_templates(children);
        }
        true
    });
}

/// `doc` with the layers that print as `which` says, without template layers and without the temporary
/// layer of opacity mask or symbol editing. Symbol art and the other art of the document leave out the
/// template sublayers that an appearance would read.
fn select_print_layers(doc: &Document, which: PrintLayers) -> Document {
    let mut selected = doc.without_edit_modes().into_owned();
    vectorcraft_pdf::keep_layers(&mut selected.layers, which);
    omit_templates(&mut selected.layers);
    match selected.without_template_sublayers() {
        Cow::Borrowed(_) => selected,
        Cow::Owned(filtered) => filtered,
    }
}

/// The document a job prints empties the template sublayers of a symbol's filled layer, whose shapes
/// the fill would paint.
#[cfg(test)]
#[test]
fn print_leaves_template_sublayers_out_of_a_symbols_fill() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, NodeKind, Symbol};

    for template in [true, false] {
        let mut doc = Document::new(100.0, 100.0);
        let square = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default_art());
        let mut sublayer = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { template: is_template, .. } = &mut sublayer.kind {
            *is_template = template;
        }
        sublayer.children_mut().unwrap().push(Arc::new(square));
        let mut art = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
        art.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        art.children_mut().unwrap().push(Arc::new(sublayer));
        doc.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });

        let selected = select_print_layers(&doc, PrintLayers::VisiblePrintable);
        let held = &selected.symbols[0].art.children().unwrap()[0];
        assert_eq!(held.children().unwrap().is_empty(), template, "template sublayer: {template}");
    }
}

fn full_print_art(state: &crate::DocState, which: PrintLayers) -> PreparedPrintArt {
    let (doc, color_notes) = full_print_art_of(&state.doc, super::links::LinkBase::of(state), which);
    PreparedPrintArt { doc: Arc::new(doc), color_notes }
}

/// [`full_print_art`] of `doc`, whose links are looked for from `base`.
fn full_print_art_of(doc: &Document, base: super::links::LinkBase<'_>, which: PrintLayers) -> (Document, Vec<String>) {
    let selected = select_print_layers(doc, which);
    let selected = match selected.with_open_fills_hidden() {
        Cow::Borrowed(_) => selected,
        Cow::Owned(drawn) => drawn,
    };
    let (full, warnings) = super::place::document::full_print_documents(&selected, doc, base);
    let full = match full {
        Cow::Borrowed(_) => selected,
        Cow::Owned(full) => full,
    };
    (full, warnings)
}

fn print(s: &mut Session, p: &Value) -> Result<Value> {
    print_with_art(s, p, None)
}

pub(crate) fn print_with_art(s: &mut Session, p: &Value, preview: Option<&PreviewArtwork>) -> Result<Value> {
    with_print_stroke_warnings(|| super::fileio::over_own_file_at(s, p, |s| print_job(s, p, preview)))
}

/// The warnings about strokes that a print job drew another way or in part.
type StrokeNotes = [Option<&'static str>; 2];

/// What `run` returns, with [`STROKE_OUTLINE_LOBES`] when an outline kept its inner lobes and
/// [`vectorcraft_brush::STROKE_CUT`] when a brush stroke was cut at its limit.
fn with_stroke_notes<R>(run: impl FnOnce() -> R) -> (R, StrokeNotes) {
    let cut_before = vectorcraft_brush::strokes_cut();
    let (result, fallback) = with_lobe_fallback(run);
    (result, [fallback.then_some(STROKE_OUTLINE_LOBES), super::rasterfx::cut_brush_warning(cut_before)])
}

/// Report what [`with_stroke_notes`] finds during preparation or writing once, preserving a writer's
/// existing warning.
fn with_print_stroke_warnings(run: impl FnOnce() -> Result<Value>) -> Result<Value> {
    let (result, notes) = with_stroke_notes(run);
    let mut result = result?;
    add_stroke_notes(&mut result, notes);
    Ok(result)
}

/// Add to the `warnings` of `result` those of `notes` that it does not have.
fn add_stroke_notes(result: &mut Value, notes: StrokeNotes) {
    let Some(warnings) = result.get_mut("warnings").and_then(Value::as_array_mut) else { return };
    for note in notes.into_iter().flatten() {
        if !warnings.iter().any(|w| w.as_str() == Some(note)) {
            warnings.push(json!(note));
        }
    }
}

/// Prepare the document and write the requested PDF or PostScript job.
fn print_job(s: &mut Session, p: &Value, preview: Option<&PreviewArtwork>) -> Result<Value> {
    vectorcraft_doc::cancel::check()?;
    let path = str_param(p, "path");
    if let Some(path) = path {
        super::fileio::check_not_lossy_overwrite(s.doc()?, path, p, PRINT)?;
    }
    let request = print_request(s, p, preview)?;
    if s.print_hand_off.is_some() {
        request.set.check().map_err(|e| pdf_error(PRINT, e))?;
        if request.set.artboards == vectorcraft_pdf::PrintArtboards::Range {
            vectorcraft_doc::range::parse_range(&request.set.range, request.source.artboards.len()).map_err(|e| bad(PRINT, e))?;
        }
        // Tiles and Copies per Sheet can lay out many rectangles, so their errors come with the job.
        if request.preview_art.is_none() && !request.set.copies_per_sheet && !request.set.scaling.tiles() {
            pages_by_artboards(&request.source, &request.set)?;
        }
        s.print_hand_off = Some(Some(PrintTask::new(s.doc()?, request)));
        return Ok(json!({}));
    }
    let ComposedPrint { bytes, reply } = compose(request)?;
    match bytes {
        Some(bytes) => {
            let written = if reply["format"] == "postscript" { "ps" } else { "pdf" };
            let lossy = super::fileio::lossy_source(s.doc()?, p).map(|source| source.writing(Some(written)));
            write_kept_or_return(path, &bytes, reply, lossy.as_ref(), PRINT)
        }
        None => Ok(reply),
    }
}

/// What `file.print` reads from the session and its params, every option checked.
struct PrintRequest {
    source: Arc<Document>,
    /// The document's file and the file it was read from, which its links are looked for beside.
    link_paths: (Option<String>, Option<String>),
    /// The artwork of a confirmed Print dialog preview, printed as it is.
    preview_art: Option<PreparedPrintArt>,
    set: PrintSettings,
    postscript: bool,
    spooler_copies: bool,
    for_printer: bool,
    /// How a PDF writes the colors of a CMYK document.
    colors: DocumentColors,
    level: Level,
    data: DataFormat,
    max_pages: Option<u64>,
    include_fill: bool,
    flattener: Option<FlattenOptions>,
    flattener_presets: Vec<super::FlattenerPreset>,
    rich_black: bool,
}

/// A `file.print` job taken from the session ([`Session::prepare_print`]): the document as it is
/// then, with the settings, colors and fonts it prints with. [`PrintTask::compose`] makes the job
/// without the session, on any thread.
pub struct PrintTask {
    request: PrintRequest,
    cms: Arc<Cms>,
    /// The document's profiles and the printer profile, which the app can remove while the job waits.
    profiles: Vec<RetainedProfile>,
    trim_inner_lobes: bool,
    document_fonts: Option<Arc<super::documentfonts::DocumentFonts>>,
}

/// A composed `file.print` job.
pub struct ComposedPrint {
    /// The PDF or PostScript bytes; `None` for a job of more pages than its `maxPages`.
    pub bytes: Option<Vec<u8>>,
    /// The command's reply without the bytes: `{pages, format, warnings, copies?, collate?,
    /// printerOptions?}`, or `{pages, format}` with no bytes.
    pub reply: Value,
}

impl PrintTask {
    fn new(state: &crate::DocState, request: PrintRequest) -> Self {
        let cms = super::colormgmt::doc_cms(&request.source);
        let colors = cms.settings();
        let names = [request.set.color.profile.trim(), colors.rgb.as_str(), colors.cmyk.as_str()];
        let profiles = names.into_iter().filter(|name| !name.is_empty()).filter_map(RetainedProfile::resolve).collect();
        // The documents placed in it are read as the job is composed, and their type may be drawn in
        // any open document's fonts.
        let mut places = false;
        super::links::with_brush_art(&request.source).visit_placed(|_, _| places = true);
        let document_fonts = if places { super::documentfonts::snapshot_every_font(state) } else { state.document_fonts() };
        Self { profiles, trim_inner_lobes: trims_inner_lobes(), document_fonts, cms, request }
    }

    /// The printer driver options of the job's settings, which go to the print queue with it.
    pub fn printer_options(&self) -> &BTreeMap<String, String> {
        &self.request.set.printer_options
    }

    /// Compose the job, with the colors and fonts of its own document whichever one is in front by
    /// then. Linked files are read now.
    pub fn compose(self) -> Result<ComposedPrint> {
        let Self { request, cms, profiles, trim_inner_lobes, document_fonts: _document_fonts } = self;
        let source = request.source.clone();
        let _lent = FontDb::global().lend_document_composite_fonts(&source.composite_fonts);
        let run = || RetainedProfile::with_lookups(profiles, || cms::with_active(cms, || compose(request)));
        let (composed, notes) = with_trim_inner_lobes(trim_inner_lobes, || with_stroke_notes(run));
        let mut composed = composed?;
        add_stroke_notes(&mut composed.reply, notes);
        Ok(composed)
    }
}

impl Session {
    /// Run `file.print` with `params` (no `path`) as a command, checked and journaled as any other,
    /// that composes nothing → the job it prepared and the command's reply, which has no pages, bytes
    /// or warnings of the job. A drag in progress goes on, and a preview it has not applied stays
    /// unapplied and out of the job. `preview` is the artwork and layout of a confirmed Print
    /// dialog preview, as [`Session::execute_print_preview`] takes it. An error that needs the art,
    /// the tiles or the copies laid out comes from [`PrintTask::compose`].
    pub fn prepare_print(&mut self, params: &Value, preview: Option<&PreviewArtwork>) -> Result<(PrintTask, Value)> {
        if params.get("path").is_some_and(|v| !v.is_null()) {
            return Err(bad(PRINT, "a prepared print job takes no path"));
        }
        self.print_hand_off = Some(None);
        let r = match preview {
            Some(preview) => self.execute_print_preview(params, preview),
            None => self.execute(PRINT, params),
        };
        let handed = self.print_hand_off.take().flatten();
        let reply = r?;
        let task = handed.ok_or_else(|| bad(PRINT, "the command prepared no print job"))?;
        Ok((task, reply))
    }
}

/// Check the params of `file.print` and take what it prints from the session.
fn print_request(s: &Session, p: &Value, preview: Option<&PreviewArtwork>) -> Result<PrintRequest> {
    let postscript = to_postscript(PRINT, p.get("format"), str_param(p, "path"))?;
    let spooler_copies = switch_or(p, "spoolerCopies", false, PRINT)?;
    if spooler_copies && (postscript || str_param(p, "path").is_some()) {
        return Err(bad(PRINT, "spoolerCopies is for a PDF that goes to a print queue: a file holds every copy"));
    }
    let colors = match p.get("documentColors").filter(|v| !v.is_null()) {
        None => DocumentColors::default(),
        Some(_) if postscript => return Err(bad(PRINT, "documentColors is for a PDF: PostScript prints the document's colors")),
        Some(v) => {
            let colors = DocumentColors::ALL.iter().copied().find(|c| v.as_str() == Some(c.id()));
            colors.ok_or_else(|| bad(PRINT, format!("documentColors `{}`: profile, device or srgb", super::fileio::dxf::text(v))))?
        }
    };
    let max_pages = match p.get("maxPages") {
        None => None,
        Some(_) => Some(u64_req(p, "maxPages", PRINT)?),
    };
    let data = match p.get("dataFormat").filter(|v| !v.is_null()) {
        None => None,
        Some(Value::String(f)) if f == "ascii" => Some(DataFormat::Ascii),
        Some(Value::String(f)) if f == "binary" => Some(DataFormat::Binary),
        Some(v) => return Err(bad(PRINT, format!("dataFormat `{}`: ascii or binary", super::fileio::dxf::text(v)))),
    };
    let state = s.doc()?;
    let doc = &state.doc;
    let (mut set, ppd) = if let Some((layout, _)) = preview {
        let settings = preview_paper_settings(&layout["layout"]).map_err(|e| bad(PRINT, e.to_string()))?;
        (settings, layout.get("ppd").cloned())
    } else {
        laid_out(PRINT, preset_or_saved(PRINT, s, doc, p)?)?
    };
    if postscript {
        set.advanced.flattener_preset = postscript_flattener(PRINT, p, &set)?;
    }
    let include_fill = super::fileio::include_artboard_fill(p).map_err(|e| bad(PRINT, e))?;
    let level = match p.get("level").filter(|v| postscript && !v.is_null()) {
        Some(v) => {
            let t = super::fileio::dxf::text(v);
            let level = Level::from_id(&t).ok_or_else(|| bad(PRINT, format!("level `{t}`: 2 or 3")))?;
            if level == Level::Three
                && let Some(ppd_level) = ppd.as_ref().and_then(|info| info["languageLevel"].as_u64()).filter(|level| *level < 3)
            {
                return Err(bad(PRINT, format!("level 3: the PPD's printer reads PostScript Level {ppd_level}")));
            }
            level
        }
        None => match set.graphics.postscript {
            PostScriptLevel::Two => Level::Two,
            PostScriptLevel::Three => Level::Three,
        },
    };
    let data = data.unwrap_or(match set.graphics.data_format {
        PrintDataFormat::Ascii => DataFormat::Ascii,
        PrintDataFormat::Binary => DataFormat::Binary,
    });
    let flattener = super::printadvanced::flattener(PRINT, &set, &s.prefs.flattener_presets)?;
    Ok(PrintRequest {
        source: state.doc.clone(),
        link_paths: (state.path.clone(), state.links_from.clone()),
        preview_art: preview.map(|(_, art)| art.clone()),
        set,
        postscript,
        spooler_copies,
        for_printer: recorded_switch_or(p, "forPrinter", false, PRINT)?,
        colors,
        level,
        data,
        max_pages,
        include_fill,
        flattener,
        flattener_presets: s.prefs.flattener_presets.clone(),
        rich_black: s.prefs.black_output == "rich",
    })
}

/// The pages of a job whose artboards alone determine them, counted on the artboards of `doc` with
/// no art; `None` for any other job.
fn pages_by_artboards(doc: &Document, set: &PrintSettings) -> Result<Option<usize>> {
    if set.skip_blank || matches!(set.artboards, vectorcraft_pdf::PrintArtboards::Ignore) || set.output.mode != vectorcraft_pdf::OutputMode::Composite
    {
        return Ok(None);
    }
    let mut bare = Document::new(0.0, 0.0);
    bare.artboards = doc.artboards.clone();
    bare.setup.bleed = doc.setup.bleed;
    bare.color_mode = doc.color_mode;
    bare.layers.clear();
    vectorcraft_pdf::preview(&bare, set).map(|pv| Some(pv.pages)).map_err(|e| pdf_error(PRINT, e))
}

/// Prepare the document of `request` and make its PDF or PostScript job.
fn compose(request: PrintRequest) -> Result<ComposedPrint> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let PrintRequest {
        source,
        link_paths,
        preview_art,
        mut set,
        postscript,
        spooler_copies,
        for_printer,
        colors,
        level,
        data,
        max_pages,
        include_fill,
        flattener,
        flattener_presets,
        rich_black,
    } = request;
    let too_many = |pages: usize| max_pages.is_some_and(|m| pages as u64 > m);
    let format = if postscript { "postscript" } else { "pdf" };
    let pages_only = |pages: usize| ComposedPrint { bytes: None, reply: json!({ "pages": pages, "format": format }) };
    let bitmap = set.advanced.print_as_bitmap && set.output.mode == vectorcraft_pdf::OutputMode::Composite;
    // When only the artboards determine the page count, reject oversized jobs before preparing any
    // artwork. The pages are counted again on the prepared art.
    if max_pages.is_some() {
        vectorcraft_doc::cancel::check()?;
        if let Some(pages) = pages_by_artboards(&source, &set)?
            && too_many(pages)
        {
            vectorcraft_doc::cancel::check()?;
            return Ok(pages_only(pages));
        }
    }
    let (full, color_notes) = match &preview_art {
        Some(art) => (Cow::Borrowed(art.doc.as_ref()), art.color_notes.clone()),
        None => {
            let base = super::links::LinkBase::of_files(link_paths.0.as_deref(), link_paths.1.as_deref());
            let (art, notes) = full_print_art_of(&source, base, set.print_layers);
            (Cow::Owned(art), notes)
        }
    };
    let _reads = full.use_prepared_placed_reads();
    // The artboards' background colors print behind the art.
    let filled = include_fill.then(|| full.with_artboard_fills(0..full.artboards.len())).flatten();
    let warning_art = filled.as_ref().unwrap_or(&full);
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let left_out = super::rasterfx::LeftOut::so_far();
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    let contours = super::rasterfx::contour_counts();
    // Raster effects print as images at the document's raster effects resolution.
    let flatten = || super::rasterfx::flatten_raster_effects_noting(warning_art, Some(&set));
    let separations = set.output.mode == vectorcraft_pdf::OutputMode::Separations;
    let (flat, mut lost) = if separations { vectorcraft_render::effects::keeping_spot_blends(flatten) } else { flatten() };
    keep_spot_ink_notes(&mut lost, warning_art, &set, (!postscript).then_some(colors), bitmap);
    let flattened = vectorcraft_render::rasterize_band_fallbacks();
    let contours = [contours, super::rasterfx::contour_counts()];
    let doc = flat.as_ref().unwrap_or(warning_art);
    // Print as Bitmap and the flattener preset (Advanced) render and flatten it first.
    let mut prepared_notes = super::printadvanced::PreparedNotes::default();
    let job_format = if postscript { JobFormat::PostScript(level) } else { JobFormat::Pdf(colors) };
    let undecoded = vectorcraft_render::decode_failures();
    // PostScript separations flatten each plate once it is made, so each ink is composited by itself.
    let plate_flattener = flattener.as_ref().filter(|_| postscript && set.output.mode == vectorcraft_pdf::OutputMode::Separations);
    let prepared = match plate_flattener {
        Some(preset) => super::printadvanced::separation_source(doc, &set, preset, &mut prepared_notes),
        None => super::printadvanced::prepare_noting(PRINT, doc, &set, &flattener_presets, rich_black, job_format, &mut prepared_notes)?,
    };
    // Plates made from a picture that lacks an image would lack its inks, so the job is refused as it is
    // for an image that the writer reads ([`vectorcraft_pdf::PdfError::NoPlateMemory`]). `losses` are
    // those of the flattener, which has also run on the plates of PostScript separations by the time
    // this is asked.
    let separates = set.output.mode != vectorcraft_pdf::OutputMode::Composite;
    let refuse_without_inks = |printed: &ArtWarnings, losses: &[String]| {
        // The flattener draws all of the art, and its note tells of the part that prints.
        let flattened = DecodeFailures::since(undecoded);
        let flattened = flattened.no_memory_for_inks()
            && losses.iter().any(|w| w == super::rasterfx::UNDECODED)
            && (printed.images.iter().any(|image| flattened.no_room_for(&image.blob)) || flattened.no_room_outside(warning_art.images.values()));
        if separates && (flattened || lost.no_inks(warning_art, &printed.images, &printed.objects)) {
            return Err(pdf_error(PRINT, vectorcraft_pdf::PdfError::NoPlateMemory));
        }
        Ok(())
    };
    // The type is read before raster effects and Print as Bitmap turn it into images.
    if !postscript {
        let super::printadvanced::PreparedNotes { notes: bitmap_notes, losses: mut prepared_losses, flattened_contours, .. } = prepared_notes;
        let contours = PrintedContours { before: contours[0], prepared: contours[1], flattened: flattened_contours };
        let printed = prepared.as_ref().unwrap_or(doc);
        let laid_out = vectorcraft_pdf::preview(printed, &set).map_err(|e| pdf_error(PRINT, e))?;
        // `maxPages` is checked on the art as it prints, before the job is composed.
        if too_many(laid_out.pages) {
            vectorcraft_doc::cancel::check()?;
            return Ok(pages_only(laid_out.pages));
        }
        let printed_areas = areas(&laid_out);
        let live = !bitmap && flattener.is_none();
        let found = art_warnings(warning_art, &set, &printed_areas, bitmap, live, false);
        refuse_without_inks(&found, &prepared_losses)?;
        note_undecoded(&lost, warning_art, &found, &mut prepared_losses)?;
        prepared_losses.extend(lost.unturned_from(&found.objects));
        let ArtWarnings { fallbacks: mut warnings, typed, objects, .. } = found;
        // The driver's options go to the print queue with the job, not into the PDF.
        let driver = set.printer_options.clone();
        let copies = spooler_copies.then_some((set.copies.max(1), set.collate));
        if spooler_copies {
            // Copies per Sheet fills a geometric grid independently of the number of sheet repetitions.
            set.copies = 1;
        }
        let options = PrintOptions { settings: set, for_printer, colors, rich_black, ..Default::default() };
        let r = vectorcraft_pdf::print(printed, &options).map_err(|e| pdf_error(PRINT, e))?;
        // What the job loses comes first, then the notes on the options. Preparing the art and the
        // PDF writer can both report the same loss.
        for w in prepared_losses.iter().chain(&color_notes) {
            if !warnings.contains(w) {
                warnings.push(w.clone());
            }
        }
        warnings.extend(r.warnings.into_iter().filter(|w| !prepared_losses.contains(w) && !color_notes.contains(w)));
        warnings.extend(printed_strokes_warning(warning_art, &printed_areas, uncut_before));
        warnings.extend(printed_band_warning(warning_art, &printed_areas, band_fallbacks, flattened, bitmap));
        warnings.extend(printed_image_warnings(doc, &printed_areas, &lost, bitmap));
        note_printed_contours(warning_art, &printed_areas, &contours, bitmap, &mut warnings);
        warnings.extend(printed_resolution_warnings(&lost, warning_art, doc, &objects, &printed_areas, bitmap));
        note_printed_left_out(warning_art, &printed_areas, left_out, bitmap, &mut warnings);
        warnings.extend(printed_face_warnings(warning_art, &shown_areas(&printed_areas, bitmap), bitmap));
        warnings.extend(typed);
        warnings.extend(bristle_strokes::warning(&source).map(str::to_owned));
        warnings.extend(r.setting_notes);
        warnings.extend(bitmap_notes);
        let mut reply = json!({ "pages": r.pages, "format": "pdf", "warnings": warnings });
        if let Some((copies, collate)) = copies {
            reply["pages"] = json!(laid_out.pages);
            reply["copies"] = json!(copies);
            reply["collate"] = json!(collate);
        }
        if !driver.is_empty() {
            reply["printerOptions"] = json!(driver);
        }
        vectorcraft_doc::cancel::check()?;
        return Ok(ComposedPrint { bytes: Some(r.bytes), reply });
    }
    let flatness = (!set.graphics.auto_flatness).then_some(set.graphics.flatness);
    let fonts = match set.graphics.fonts {
        vectorcraft_pdf::FontDownload::None => PrintFonts::Resident,
        vectorcraft_pdf::FontDownload::Subset => PrintFonts::Subset,
        vectorcraft_pdf::FontDownload::Complete => PrintFonts::Complete,
    };
    let options = PrintOptions { settings: set, postscript: true, ..Default::default() };
    let plan = vectorcraft_pdf::plan(prepared.as_ref().unwrap_or(doc), &options).map_err(|e| pdf_error(PRINT, e))?;
    if too_many(plan.order.len()) {
        vectorcraft_doc::cancel::check()?;
        return Ok(pages_only(plan.order.len()));
    }
    let pages: Vec<PrintPage> = plan
        .sheets
        .iter()
        .map(|sh| PrintPage {
            doc: sh.plate.and_then(|i| plan.plates.get(i)).unwrap_or(&plan.doc),
            size: sh.size,
            view: sh.view,
            window: sh.window,
            place: sh.place,
            copies: &sh.copies,
            area: sh.area,
            marks: sh.marks.as_ref(),
            negative: sh.negative,
            ink: sh.ink.as_ref().map(|i| (i.name.as_str(), i.frequency, i.angle)),
        })
        .collect();
    let device_ink =
        |i: &vectorcraft_pdf::PrintInk| DeviceInk { name: i.name.clone(), spot: i.spot, print: i.print, frequency: i.frequency, angle: i.angle };
    let device_inks: Vec<DeviceInk> = plan.device_inks.iter().map(device_ink).collect();
    let in_rip = !device_inks.is_empty();
    let separate_cmyk_images = !options.settings.color.preserve_numbers;
    let job = PrintJob { level, title: plan.title.clone(), created: plan.created, flatness, fonts, data, device_inks, separate_cmyk_images };
    // Flattened plates hold images of their own, so the writer keeps one at a time.
    let mut flatten_error = None;
    let flatten = |sheet: usize| {
        let (Some(preset), Some(i)) = (plate_flattener, plan.sheets.get(sheet).and_then(|sheet| sheet.plate)) else { return Ok(None) };
        let Some(plate) = plan.plates.get(i) else { return Ok(None) };
        let on_plate = sheet_areas(plan.sheets.iter().filter(|sheet| sheet.plate == Some(i)));
        super::printadvanced::flatten_plate(plate, preset, level, &on_plate, &mut prepared_notes).map_err(|e| {
            let message = e.to_string();
            flatten_error = Some(e);
            message
        })
    };
    let write = || vectorcraft_eps::print_preparing(&pages, &plan.order, &job, flatten);
    // The plates hold the same outlines in other colors.
    let regions = (plate_flattener.is_some() && plan.plates.len() > 1).then(vectorcraft_flatten::RegionRoom::take);
    // Colors made while the page is written (images, brushes) convert as those of plates do.
    let out = if in_rip { vectorcraft_pdf::in_separation_spaces(&plan.doc, &options.settings, write) } else { write() };
    drop(regions);
    vectorcraft_doc::cancel::check()?;
    if let Some(e) = flatten_error {
        return Err(e);
    }
    let out = out.map_err(|e| bad(PRINT, e))?;
    // What the job loses, then the notes on the options: a reply lists them in that order.
    let super::printadvanced::PreparedNotes {
        notes: mut setting_notes,
        losses: mut prepared_losses,
        transparency_flattened,
        live_text,
        live_strokes,
        flattened_contours,
    } = prepared_notes;
    let contours = PrintedContours { before: contours[0], prepared: contours[1], flattened: flattened_contours };
    prepared_losses.extend(live_instance_warning(live_text, live_strokes));
    let areas = sheet_areas(plan.sheets.iter());
    let omits = plate_flattener.is_some_and(|o| o.preserve_overprints);
    let found = art_warnings(warning_art, &options.settings, &areas, bitmap, omits, true);
    refuse_without_inks(&found, &prepared_losses)?;
    note_undecoded(&lost, warning_art, &found, &mut prepared_losses)?;
    prepared_losses.extend(lost.unturned_from(&found.objects));
    let ArtWarnings { fallbacks: mut warnings, typed, objects, .. } = found;
    warnings.extend(transparency_flattened.then(|| TRANSPARENCY_FLATTENED.to_owned()));
    warnings.extend(printed_strokes_warning(warning_art, &areas, uncut_before));
    warnings.extend(printed_band_warning(warning_art, &areas, band_fallbacks, flattened, bitmap));
    warnings.extend(printed_image_warnings(doc, &areas, &lost, bitmap));
    note_printed_contours(warning_art, &areas, &contours, bitmap, &mut warnings);
    warnings.extend(printed_resolution_warnings(&lost, warning_art, doc, &objects, &areas, bitmap));
    for w in prepared_losses.iter().chain(&color_notes).chain(&plan.warnings).chain(&out.warnings) {
        if !warnings.contains(w) {
            warnings.push(w.clone());
        }
    }
    note_printed_left_out(warning_art, &areas, left_out, bitmap, &mut warnings);
    warnings.extend(printed_face_warnings(warning_art, &shown_areas(&areas, bitmap), bitmap));
    warnings.extend(typed);
    warnings.extend(bristle_strokes::warning(&source).map(str::to_owned));
    for w in plan.setting_notes.iter().chain(&out.setting_notes) {
        if !warnings.contains(w) && !setting_notes.contains(w) {
            setting_notes.push(w.clone());
        }
    }
    warnings.extend(setting_notes);
    vectorcraft_doc::cancel::check()?;
    let reply = json!({ "pages": plan.order.len(), "format": "postscript", "warnings": warnings });
    Ok(ComposedPrint { bytes: Some(out.bytes), reply })
}

/// The parts of the document (document space) that planned `sheets` print.
fn sheet_areas<'a>(sheets: impl Iterator<Item = &'a vectorcraft_pdf::PlannedSheet>) -> Vec<Rect> {
    let mut areas = vec![];
    for sheet in sheets {
        let moves = if sheet.copies.is_empty() { &[Vec2::ZERO][..] } else { &sheet.copies };
        // The writer translates each copy in drawing space before putting it on the paper.
        let placements = moves.iter().map(|m| sheet.view * Affine::translate(*m) * sheet.place);
        collect_copy_areas(&mut areas, sheet.area, sheet.size, placements);
    }
    areas.into_iter().map(|(area, _)| area).collect()
}

/// The warning of a print job for white strokes left in halftone dots since the count was `before`,
/// in the part of `art` over the printed `areas`.
fn printed_strokes_warning(art: &Document, areas: &[Rect], before: u64) -> Option<String> {
    // No area means that no artwork was printed.
    if areas.is_empty() {
        return None;
    }
    super::fileio::uncut_strokes_warning_over(art, areas, super::fileio::HiddenArtwork::Omitted, before).map(str::to_owned)
}

/// Add to `warnings` those of a print job for what baking all of `art` left out since `before`. The steps of a blend
/// count when the blend reaches the printed `areas`, and so does an effect left incomplete. A page printed as a
/// `bitmap` is drawn without a bake, and so are the placed documents of a vector page, so their art is checked for
/// incomplete effects here ([`super::fileio::note_incomplete_effects`]).
fn note_printed_left_out(art: &Document, areas: &[Rect], before: super::rasterfx::LeftOut, bitmap: bool, warnings: &mut Vec<String>) {
    let shown = shown_areas(areas, bitmap);
    let held = printed_art(bitmap);
    let left_out = before.incomplete_effects_over(art, Some(&shown), held).blend_steps_over(art, &shown, held.hidden);
    super::rasterfx::note_left_out(left_out, warnings);
    if bitmap || super::fileio::places_files(art) {
        super::fileio::note_incomplete_effects(art, Some(&shown), held, warnings);
    }
}

/// The art that prints. A page printed as a `bitmap` shows what a picture does.
fn printed_art(bitmap: bool) -> super::fileio::HeldArt {
    if bitmap { super::fileio::HeldArt::picture() } else { super::fileio::HeldArt::default() }
}

/// Add the undecoded image note to `losses` when an image prints whose pixels the document doesn't
/// hold, or when the raster effects of the art that prints miss an image
/// ([`LostImages::missing_from`]). The effects of all of `art` are rendered, also where nothing
/// prints, and the writer finds only the finished pixels. The warning of
/// [`LostImages::note_unsized_symbols`] is added too.
fn note_undecoded(lost: &LostImages, art: &Document, printed: &ArtWarnings, losses: &mut Vec<String>) -> Result<()> {
    lost.note_unsized_symbols(losses);
    if losses.iter().any(|w| w == super::rasterfx::UNDECODED) {
        return Ok(());
    }
    if printed.missing_image || lost.missing_from(art, &printed.images, &printed.objects)? {
        losses.push(super::rasterfx::UNDECODED.to_owned());
    }
    Ok(())
}

/// The warnings of a print job about the images of raster effects that a size limit made coarser than
/// they were asked for ([`LostImages::resolution_warnings`]). Staged images can be drawn into other
/// images, so they count where the source uses them. The others count where the prepared art uses them.
fn printed_resolution_warnings(
    lost: &LostImages,
    source: &Document,
    prepared: &Document,
    objects: &PrintedObjects,
    areas: &[Rect],
    bitmap: bool,
) -> Vec<String> {
    // No area means that no artwork was printed.
    if areas.is_empty() {
        return vec![];
    }
    let (before, after) = (std::cell::OnceCell::new(), std::cell::OnceCell::new());
    lost.resolution_warnings(source, objects, |staged, key| {
        let (art, used) = if staged { (source, &before) } else { (prepared, &after) };
        let used = used.get_or_init(|| {
            let scoped = vectorcraft_brush::with_placed_brushes(art);
            let mounted = scoped.with_placed_art();
            let art = mounted.without_template_layers();
            let shown = super::fileio::shown_art(&art, &shown_areas(areas, bitmap), super::fileio::HiddenArtwork::Omitted);
            super::fileio::drawn_definitions(&shown).0
        });
        used.contains(key)
    })
}

/// The Rasterize band warning of a print job. The fallbacks counted from `before` to `flattened`
/// come from preparing the raster effects of all of `art`, and count only when the art over the
/// printed `areas`, extended by 1 pt on each side for vector printing only, reports one too.
/// Later fallbacks come from drawing what prints.
fn printed_band_warning(art: &Document, areas: &[Rect], before: u64, flattened: u64, bitmap: bool) -> Option<String> {
    // The export helper interprets no regions as the whole document. An empty print layout
    // instead means that no artwork was printed.
    if areas.is_empty() {
        return None;
    }
    let printed = vectorcraft_render::rasterize_band_fallbacks() != flattened
        || flattened != before && super::fileio::rasterize_band_fallback_over(art, &shown_areas(areas, bitmap));
    super::rasterfx::rasterize_band_warning(before).filter(|_| printed).map(str::to_owned)
}

/// Forget the images that mix a stain by the amounts of each ink when the job prints every spot ink of
/// `doc` in process colors: a page printed as a bitmap, or one that `colors` converts to sRGB. PostScript
/// has no `colors`. Separations leave the inks that they convert out of those notes.
fn keep_spot_ink_notes(lost: &mut LostImages, doc: &Document, set: &PrintSettings, colors: Option<DocumentColors>, bitmap: bool) {
    let composite = set.output.mode == vectorcraft_pdf::OutputMode::Composite;
    if bitmap || (composite && !vectorcraft_pdf::spots_printed_as_process(doc, set, colors).is_empty()) {
        lost.inks_mixed.clear();
    }
}

/// The warnings of a print job for the images of raster effects that lose a blend mode and for those that
/// mix a stain by the amounts of each ink, as `lost` lists them, when `art` over the printed `areas`
/// shows one of them. `art` is the document whose raster effects are images.
fn printed_image_warnings(art: &Document, areas: &[Rect], lost: &LostImages, bitmap: bool) -> Vec<String> {
    use super::fileio::{HiddenArtwork, writes_blend_loss};
    use super::rasterfx::{BLENDS_LOST, INKS_MIXED, writes_ink_mix};
    // No area means that no artwork was printed.
    if areas.is_empty() {
        return vec![];
    }
    let shown = shown_areas(areas, bitmap);
    let blends_lost = writes_blend_loss(art, &shown, HiddenArtwork::Omitted, &lost.blends_lost);
    let inks_mixed = writes_ink_mix(art, &shown, HiddenArtwork::Omitted, &lost.inks_mixed);
    let noted = [(blends_lost, BLENDS_LOST), (inks_mixed, INKS_MIXED)];
    noted.into_iter().filter(|(printed, _)| *printed).map(|(_, warning)| warning.to_owned()).collect()
}

/// The areas whose objects print: vector pages write objects within 1 pt of theirs.
pub(super) fn shown_areas(areas: &[Rect], bitmap: bool) -> Cow<'_, [Rect]> {
    if bitmap { Cow::Borrowed(areas) } else { Cow::Owned(areas.iter().map(|r| r.inflate(1.0, 1.0)).collect()) }
}

/// Why 3D objects of `art` in Rendered mode print with their shaded faces ([`super::fileio::note_shaded_faces`]).
/// `areas` are those whose objects print ([`shown_areas`]).
fn printed_face_warnings(art: &Document, areas: &[Rect], bitmap: bool) -> Vec<String> {
    let mut warnings = vec![];
    super::fileio::note_shaded_faces(art, Some(areas), printed_art(bitmap), &mut warnings);
    warnings
}

/// The contour gradients counted ([`super::rasterfx::contour_counts`]) while a print job is made.
struct PrintedContours {
    /// The counts before the raster effects of the art were prepared.
    before: (usize, usize),
    /// The counts after that.
    prepared: (usize, usize),
    /// How many of the later ones the flattener drew. The notes for those that print are among what the
    /// flattened art lost.
    flattened: (usize, usize),
}

/// Add to `warnings` those for contour gradients that a print job draws into images with their first
/// stop or at a lower resolution. As with [`printed_band_warning`], the gradients drawn while the
/// raster effects of all of `art` are prepared count only when the art over the printed `areas`
/// draws them too. Those of the flattener do not count here.
fn note_printed_contours(art: &Document, areas: &[Rect], counts: &PrintedContours, bitmap: bool, warnings: &mut Vec<String>) {
    // No area means that no artwork was printed.
    if areas.is_empty() {
        return;
    }
    let PrintedContours { before, prepared, flattened } = *counts;
    let mut found: Vec<_> = super::rasterfx::contour_warnings((prepared.0 + flattened.0, prepared.1 + flattened.1)).collect();
    if prepared != before {
        let hidden = super::fileio::HiddenArtwork::Omitted;
        found.extend(super::fileio::contour_warnings_over(art, &shown_areas(areas, bitmap), hidden, super::rasterfx::flatten_raster_effects));
    }
    for warning in found {
        if !warnings.iter().any(|w| w == warning) {
            warnings.push(warning.to_owned());
        }
    }
}

#[cfg(test)]
#[test]
fn preview_retries_an_unknown_image_after_a_delay() {
    let mut cache = PreviewArtCache::default();
    let image = ImageBlob::new("image/png", b"print preview retry image".to_vec());
    cache.note_images(std::iter::once(image));
    drop(cache.start_image_check(0.0).unwrap());
    assert!(cache.start_image_check(IMAGE_CHECK_RETRY / 2.0).is_none());
    assert!(cache.start_image_check(IMAGE_CHECK_RETRY + 1.0).is_some());
}

/// A texture that a check finds not to decode after a preview made its warnings and before it listed its images is among
/// those images, so that the dialog makes another preview. That one has the warning and lists the texture no more.
#[cfg(test)]
#[test]
fn a_preview_lists_a_texture_that_is_found_unreadable_while_it_is_made() {
    use vectorcraft_render::effects::rendered::shows_shaded_faces;
    use vectorcraft_render::effects::{EXTRUDE, new_effect};

    let mut file = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 40, 255])).write_to(&mut file, image::ImageFormat::Png).unwrap();
    let mut file = file.into_inner();
    file.truncate(file.len() - 20);
    let texture = ImageBlob::png(file);

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.edit("Set Up", |d, _| {
        let square = craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0));
        let mut n = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
        let mut effect = new_effect(EXTRUDE, &json!({"depth": 5, "render": {"mode": "rendered", "quality": "low"}})).unwrap();
        effect.params["material"] = json!({"maps": {"normal": {"key": "Texture", "linear": true}}});
        n.appearance.effects = vec![effect];
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        d.images.insert("Texture".into(), texture.clone());
        Ok(())
    })
    .unwrap();

    let mut cache = PreviewArtCache::default();
    let tells = |cache: &mut PreviewArtCache| {
        let (preview, _) = preview_with_art(&s, &json!({}), cache).unwrap();
        preview["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).any(shows_shaded_faces)
    };
    assert!(!tells(&mut cache) && !cache.found_undecodable(), "nothing has decoded the texture");
    assert!(!texture_readable(&texture));
    cache.note_images(std::iter::empty());
    assert!(cache.found_undecodable(), "the warnings do not tell of the texture");
    assert!(tells(&mut cache), "the next preview tells of it");
    assert!(!cache.found_undecodable() && !cache.needs_image_check(), "no other preview is needed");
}

/// A fallback during preparation reaches the reply even if writing reports none, and is only listed once.
#[cfg(test)]
#[test]
fn print_reports_a_lobe_fallback_during_preparation() {
    use vectorcraft_render::effects::stroke::{note_lobe_fallback, with_trim_inner_lobes};

    with_trim_inner_lobes(true, || {
        for writer_fallback in [false, true] {
            let reply = with_print_stroke_warnings(|| {
                note_lobe_fallback();
                let (_, fallback) = with_lobe_fallback(|| {
                    if writer_fallback {
                        note_lobe_fallback();
                    }
                });
                let warnings: Vec<_> = fallback.then_some(STROKE_OUTLINE_LOBES).into_iter().collect();
                Ok(json!({ "warnings": warnings }))
            })
            .unwrap();
            assert_eq!(reply["warnings"], json!([STROKE_OUTLINE_LOBES]));
        }
    });
}

/// A brush stroke cut at its limit while a job is made reaches the reply once.
#[cfg(test)]
#[test]
fn print_reports_a_cut_brush_stroke() {
    use vectorcraft_brush::{STROKE_CUT, restore_strokes_cut, strokes_cut};

    for given in [json!([]), json!([STROKE_CUT])] {
        let reply = with_print_stroke_warnings(|| {
            restore_strokes_cut(strokes_cut() + 1);
            Ok(json!({ "warnings": given }))
        })
        .unwrap();
        assert_eq!(reply["warnings"], json!([STROKE_CUT]));
    }
    let whole = with_print_stroke_warnings(|| Ok(json!({ "warnings": [] }))).unwrap();
    assert_eq!(whole["warnings"], json!([]));
}
