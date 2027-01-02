//! File → Print: the Print dialog, over `craft::print::ui::HostedPrint`. The print preset and the
//! printer on top, then the sections General, Marks and Bleed, Output, Graphics, Color Management,
//! Advanced, Printer Options (the chosen printer's driver options: tray, media type…) and Summary, with a preview of the printed page: the arrows step through the pages,
//! dragging the art moves its placement on the paper.
//!
//! The values are the print settings (`print.setup`'s; automation reads a section as an object such as
//! `marks`), and agents fill the dialog with `ui.dialog.set`, a row at a time by its dotted key (`marks.trim`). The printer, the copies and the like live in the
//! framework's `Settings`. Print (OK) keeps the settings with the document (`print.setup`) and
//! prints them (`file.print`); Done only keeps them. The preview, the inks and the Summary come
//! from `print.preview`: the dialog lays nothing out itself. OK is held until the pump has run the
//! checks, so a refused print leaves the dialog open with the reason.
//!
//! The same dialog edits a preset (`open_preset`, from Edit → Print Presets): a name instead of
//! the preset and printer, and OK saves the preset.

// PLAN: assumed import paths for the framework facade (`craft_ui`) and the `HostedPrint` builders
// (`layout`, `mode`, `header`, `check_name`, `held_ok`, `take_ok`, `answer_ok`, `take_setup`,
// `set_presets`, `set_message`, `set_sheet(Option<_>)`, `set_field`, `sheet_index`); export-w7 writes them.
use std::borrow::Cow;
use std::sync::{Arc, LazyLock, mpsc};

use craft::behavior::{ColumnWidth, EditEvent, EditEvents, IconId, Mixed};
use craft::host::PickRequest;
use craft::i18n::{Measurement, Region};
use craft::print::ui::{
    Destination, DriverControls, HostedPrint, PrintAnswer, PrintFinish, PrintLayout, PrintMode, PrintSection, PrintSheet, Printer, State,
};
use craft::ui::buttons::ToggleButton;
use craft::ui::choice::Checkbox;
use craft::ui::contract::Entry;
use craft::ui::contract::{Bind, Politeness, Props as _, Show as _, ShowContainer as _, announce};
use craft::ui::dialog::{DialogId, StackDialog as _};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::empty_cell;
use craft::ui::layout_components::{Grid, Stack};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::patterns::presets::{NamedPresetEvent, PresetError, PresetRow};
use craft::ui::pickers::Select;
use craft::ui::pickers::{Anchor9, ReferencePoint, ReferencePointLook};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::{LengthUnits, UnitKind, WordRows};
use craft::ui::runtime::requests::PathKind;
use craft::ui::shell::WindowDialogs;
use craft::ui::text::{LinkMode, LinkedFields, NumberField, SelectableText};
use craft_geom::{Affine, Rect as DRect, Vec2};
use serde_json::{Map, Value, json};
use vectorcraft_color::cms::Intent;
use vectorcraft_doc::Unit;
use vectorcraft_engine::cmd::print::{IMAGE_CHECK_RETRY, PreviewArtCache, document_inks, preview_with_art};
use vectorcraft_engine::cmd::printpresets::DEFAULT_PRESET;
use vectorcraft_pdf::{
    Choice, Emulsion, FontDownload, Media, Orientation, Origin, OutputMode, PostScriptLevel, PrintArtboards, PrintDataFormat, PrintImage,
    PrintLayers, PrintOverprints, PrintScaling, PrintSettings,
};
use vectorcraft_render::effects::stroke::{trim_key, with_trim_inner_lobes};

use super::form;
use crate::background::JobReply;
use crate::file_asks::{self, Owner};
use crate::menus::opt_text;
use crate::panels::separations::intent_label;
use crate::print::{Paper, Papers, PrinterOption};
use crate::{VectorcraftApp, graphics};

mod marked_preview;

pub(crate) const SECTIONS: [&str; 8] =
    ["General", "Marks and Bleed", "Output", "Graphics", "Color Management", "Advanced", "Printer Options", "Summary"];

/// The settings' printer driver options (keyword → choice), one JSON object.
const PRINTER_OPTIONS: &str = "printerOptions";
/// The chosen printer's driver options as the Printer Options section lists them (the pump fills it).
const OFFERED: &str = "__printerOptions";

/// The rows of every section: the keys `form::fields_of` and `form::json_of` map by.
static KEYS: LazyLock<Vec<Param>> = LazyLock::new(|| {
    sections(&Lists::default(), LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0), Unit::Points).into_iter().flat_map(|s| s.params).collect()
});

/// Set when the Print Tiling tool placed the pages (`tileOrigin`): the placement is ignored.
const PLACED: &str = "tileOrigin.placed";

/// The fields that aren't print settings.
const NOT_SETTINGS: [&str; 1] = ["directPdf"];

/// The Printer list's entries besides the system's printers; `PDF_FILE` is the destination that
/// saves the job as a PDF.
const DEFAULT_PRINTER: &str = "Default Printer";
const PDF_FILE: &str = "PDF File";
/// The destination that saves the job as a PostScript file.
const POSTSCRIPT_FILE: &str = "PostScript File";

/// Whether the Printer list's entry `name` saves a file (PDF File, PostScript File) rather than naming a printer.
fn is_file(name: &str) -> bool {
    name == PDF_FILE || name == POSTSCRIPT_FILE
}

/// The Printer Profile entry for no conversion.
const SAME_AS_SOURCE: &str = "Same As Source";
/// The flattener Preset entry for transparency printed as it is.
const KEEP_TRANSPARENCY: &str = "None (keep transparency)";

/// The longest side, in pixels, of the picture of the art in the preview.
const ART_PX: f64 = 1024.0;

/// The nine points of the Placement picker, in `Origin::ALL`'s order.
const ANCHORS: [Anchor9; 9] = [
    Anchor9::TopLeft,
    Anchor9::Top,
    Anchor9::TopRight,
    Anchor9::Left,
    Anchor9::Centre,
    Anchor9::Right,
    Anchor9::BottomLeft,
    Anchor9::Bottom,
    Anchor9::BottomRight,
];

/// The Print dialog the app has open (`app.print_dialog`).
// PLAN: hub-w1 adds the field `print_dialog: dialogs::print::PrintDialogs` to the app; hub-w2 adds `print::pump` to `dialogs::host::pump`.
#[derive(Default)]
pub(crate) struct PrintDialogs {
    open: Option<Open>,
}

/// What the pump keeps of the open dialog: what the answer needs after the framework has answered, and the
/// texture and preview the dialog shows until the document or the settings change.
struct Open {
    id: DialogId,
    mode: PrintMode,
    document: Option<u64>,
    /// The preset the settings were loaded from last (the Print Preset row's selection).
    preset: String,
    /// UI language, shown preset and saved names last supplied to the Print Preset row.
    preset_rows: Option<(crate::i18n::Lang, Option<String>, Vec<String>)>,
    /// The saved preset the editor edits (empty: a new one).
    editing: String,
    /// The picture of the art, with what it was made for.
    art: Option<(ArtKey, egui::TextureHandle)>,
    marked: Option<marked_preview::Picture>,
    /// The live top-left of the artwork in paper points, independent of the picture cache.
    drag_position: Option<egui::Pos2>,
    marks_warning: bool,
    image_warning: bool,
    /// The sheet layout and shared artwork for these settings and document.
    preview: Option<(Stamp, ShownPreview)>,
    /// The document's inks while the preview is refused (`Null`: none to list).
    refused_inks: Value,
    preview_art: PreviewArtCache,
    links_checked: Option<crate::print::PpdInstant>,
    submission: Option<SubmissionCheck>,
    /// Last failed preview with a PPD, retried independently of the metadata read.
    preview_failed: Option<crate::print::PpdInstant>,
    /// The printer row's driver controls, as the dialog was last given them.
    driver: DriverControls,
    /// The printer Setup… ran for with its answer (`print.printerSetup`), until the rows show it.
    setup_sheet: Option<(String, Value)>,
    /// The printer, the interface language and the columns of a row ([`row_columns`]) for which the Printer Options section
    /// lists the driver options (`None`: none yet).
    listed: Option<(String, crate::i18n::Lang, usize)>,
    options_pending: Option<String>,
    /// The driver options read so far, by printer: reading them runs the system's tools.
    offered: std::collections::HashMap<String, Vec<PrinterOption>>,
    /// The printer the Media list was made for, and the paper sizes its driver offers (while its lookup runs, the sizes
    /// of the printer before it).
    papers: (String, Vec<Paper>),
    /// Whether the chosen printer still has a lookup running.
    papers_pending: bool,
    /// The ids of the Size choices the dialog was last given.
    media: Vec<String>,
    /// The columns of a row in an open list ([`row_columns`]), as the dialog was last given its lists.
    row: usize,
    /// The interface language of the section titles, as the dialog was last given its sections.
    language: crate::i18n::Lang,
    /// The unit the lengths show in, as the Units row beside Size last chose it ([`paper_unit`] when it opens).
    unit: Unit,
    /// The unit and the interface language that the Summary was last written in (`None`: not written yet). They fall behind
    /// `unit` and `language` while another drawing is active, and the Summary is written again on the return to this one.
    summary_written: Option<(Unit, crate::i18n::Lang)>,
    /// The [Default] preset's settings as JSON, which the Summary compares the options with.
    defaults: Value,
    /// The printer discovery still running on a background job. The dialog takes its list once it has arrived, so
    /// PDF File stays available while the system's printers are looked up.
    discovery: Option<mpsc::Receiver<Vec<Printer>>>,
    /// The PPD path the rows were made for, and `print.ppd` of it (none for no PPD).
    ppd: (String, Option<Result<Value, String>>),
    /// The external file state read into `ppd`; failed reads are retried.
    ppd_stamp: Option<crate::print::PpdStamp>,
    ppd_watch: crate::print::PpdWatch,
    /// Last failed read, retained until the stamp changes or the retry interval expires.
    ppd_failed: Option<crate::print::PpdInstant>,
}

/// The settings, output format, document identity and paths, external PPD state, stroke trimming key and fonts of a cached preview.
#[derive(PartialEq)]
struct Stamp {
    settings: Value,
    postscript: bool,
    document: (u64, u64),
    ppd: Option<crate::print::PpdStamp>,
    path: Option<String>,
    links_from: Option<String>,
    trim: u64,
    /// The fonts now, while a tool keeps the open document from being laid out in them.
    fonts: Option<u64>,
}
type Preview = vectorcraft_engine::cmd::print::PreviewArtwork;
type ShownPreview = Arc<Result<Preview, String>>;

struct Submission {
    preview: ShownPreview,
    settings: Value,
    printer: String,
    direct_pdf: bool,
    paper: Option<String>,
}

impl PartialEq for Submission {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.preview, &other.preview)
            && self.settings == other.settings
            && self.printer == other.printer
            && self.direct_pdf == other.direct_pdf
            && self.paper == other.paper
    }
}

struct SubmissionCheck {
    submission: Submission,
    changed: mpsc::Receiver<bool>,
}

/// The document (uid, revision), layers, area and size a picture of the art was made for, and for a plate its ink with
/// the output and color settings, as JSON, plus composite overprint simulation, the sheet's pixel orientation, copy grid
/// and the stroke trimming key.
type ArtKey = (u64, u64, PrintLayers, [u64; 4], u32, Option<String>, bool, PixelOrder, Option<CopyGrid>, u64);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct PixelOrder {
    swap_axes: bool,
    reverse_x: bool,
    reverse_y: bool,
}

impl PixelOrder {
    /// Paper turns and mirrors only permute the axes. Placement and scale are already in the image's page box.
    fn from_transform(a: f64, b: f64, c: f64, d: f64) -> Self {
        if a.abs() >= b.abs() {
            Self { swap_axes: false, reverse_x: a < 0.0, reverse_y: d < 0.0 }
        } else {
            Self { swap_axes: true, reverse_x: c < 0.0, reverse_y: b < 0.0 }
        }
    }

    fn apply(self, image: egui::ColorImage) -> egui::ColorImage {
        if self == Self::default() {
            return image;
        }
        let [width, height] = image.size;
        let [new_width, new_height] = if self.swap_axes { [height, width] } else { [width, height] };
        let mut pixels = vec![egui::Color32::TRANSPARENT; image.pixels.len()];
        for y in 0..height {
            for x in 0..width {
                let (column, row) = if self.swap_axes { (y, x) } else { (x, y) };
                let column = if self.reverse_x { new_width - 1 - column } else { column };
                let row = if self.reverse_y { new_height - 1 - row } else { row };
                pixels[row * new_width + column] = image.pixels[y * width + x];
            }
        }
        egui::ColorImage::new([new_width, new_height], pixels)
    }
}

#[derive(Clone, PartialEq)]
struct CopyGrid {
    size: [u32; 2],
    copy_size: [u32; 2],
    /// Each copy's pixel offset in the texture. Moving the entire grid on the paper keeps the picture cached.
    offsets: Vec<(i64, i64)>,
}

impl CopyGrid {
    /// The full art box and its pixel layout, both relative to the first copy's top-left corner.
    fn new(art: DRect, copies: &[Vec2]) -> Option<(DRect, Self)> {
        if copies.len() < 2 || !(art.width() > 0.0 && art.height() > 0.0) {
            return None;
        }
        let local = DRect::new(0.0, 0.0, art.width(), art.height());
        let image = copies.iter().fold(local, |bounds, offset| bounds.union(local + *offset));
        let scale = ART_PX / image.width().max(image.height()).max(1.0);
        let length = |points: f64| (points * scale).round().max(1.0) as u32;
        let size = [length(image.width()), length(image.height())];
        let copy_size = [length(art.width()), length(art.height())];
        let offsets = copies
            .iter()
            .map(|copy| {
                let x = ((copy.x - image.x0) * scale).round() as i64;
                let y = ((copy.y - image.y0) * scale).round() as i64;
                // Rounding the offset and size separately can push a copy past the last pixel.
                (x.clamp(0, i64::from(size[0] - copy_size[0])), y.clamp(0, i64::from(size[1] - copy_size[1])))
            })
            .collect();
        Some((image, Self { size, copy_size, offsets }))
    }

    /// Paint the same picture in every copy box, at a resolution bounded by the whole grid.
    /// The opaque copy areas of the grid raster, in sheet points.
    fn covered_paper(&self, image: egui::Rect) -> Vec<egui::Rect> {
        let points_per_pixel = image.size() / egui::vec2(self.size[0] as f32, self.size[1] as f32);
        let size = egui::vec2(self.copy_size[0] as f32, self.copy_size[1] as f32) * points_per_pixel;
        self.offsets
            .iter()
            .map(|&(x, y)| {
                let min = image.min + egui::vec2(x as f32, y as f32) * points_per_pixel;
                egui::Rect::from_min_size(min, size)
            })
            .collect()
    }

    fn paint(&self, art: &egui::ColorImage) -> egui::ColorImage {
        let [w, h] = self.size;
        let mut grid = image::RgbaImage::new(w, h);
        let source = image::RgbaImage::from_fn(art.size[0] as u32, art.size[1] as u32, |x, y| {
            image::Rgba(art.pixels[y as usize * art.size[0] + x as usize].to_srgba_unmultiplied())
        });
        let [width, height] = self.copy_size;
        let picture = image::imageops::resize(&source, width, height, image::imageops::FilterType::Triangle);
        for &(x, y) in &self.offsets {
            image::imageops::overlay(&mut grid, &picture, x, y);
        }
        egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], grid.as_raw())
    }
}

/// What the pump took from the dialog this pass.
struct Drained {
    /// The printer row's driver controls for the printer chosen.
    driver: DriverControls,
    refresh: bool,
    /// The preset editor's name.
    name: String,
    setup: Option<String>,
    moves: EditEvents<egui::Pos2>,
    events: Vec<NamedPresetEvent<String>>,
    ok: Option<PrintAnswer>,
    settings: Value,
    sheet: usize,
    /// The printer chosen (empty: the default printer or PDF File).
    printer: String,
}

/// The lists the rows offer that the app holds (the profiles, the flattener presets, the printer's papers, the PPD's
/// page sizes).
#[derive(Default)]
struct Lists {
    profiles: Vec<String>,
    flatteners: Vec<String>,
    /// The Size choices: the printer's paper sizes, or the dialog's own papers when it offers none.
    media: Vec<(String, String)>,
    /// The columns of a row in an open list ([`row_columns`]).
    row: usize,
    /// `print.ppd` of the PPD the settings name, or why it can't be read; none without a PPD.
    ppd: Option<Result<Value, String>>,
}

impl Lists {
    fn of(app: &VectorcraftApp, papers: &[Paper], media: &str, ppd: Option<&Result<Value, String>>, row: usize) -> Self {
        Self {
            profiles: vectorcraft_color::cms::profiles().iter().map(|p| p.name.clone()).collect(),
            flatteners: app.session.flattener_presets().iter().map(|p| p.name.clone()).collect(),
            media: media_choices(papers, media, row),
            row,
            ppd: ppd.cloned(),
        }
    }

    /// The PPD's page sizes as (keyword, label); empty without a PPD that could be read. Sizes that look the same in the
    /// open list also show their keyword ([`tell_apart`]).
    fn ppd_sizes(&self) -> Vec<(String, String)> {
        let sizes = match &self.ppd {
            Some(Ok(info)) => info["pageSizes"].as_array().cloned().unwrap_or_default(),
            _ => Vec::new(),
        };
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let mut sizes: Vec<(String, String)> =
            sizes.iter().map(|s| (text(&s["name"]), text(&s["label"]))).filter(|(name, _)| !name.is_empty()).collect();
        tell_apart(&mut sizes, self.row, |name| Some(name.to_string()));
        sizes
    }

    /// Whether the PPD's printer reads PostScript below Level 3, so a PostScript file prints at Level 2.
    fn ppd_level2(&self) -> bool {
        matches!(&self.ppd, Some(Ok(info)) if info["languageLevel"].as_u64().is_some_and(|l| l < 3))
    }

    /// The line under the PPD row: the PPD's name and resolution, or why it can't be read.
    fn ppd_note(&self) -> String {
        match &self.ppd {
            None => String::new(),
            Some(Err(e)) => e.clone(),
            Some(Ok(info)) => {
                let name = info["nickname"].as_str().filter(|n| !n.is_empty()).map(str::to_string);
                let dpi = info["resolution"].as_array().and_then(|r| match (r.first()?.as_u64()?, r.get(1)?.as_u64()?) {
                    (x, y) if x == y => Some(format!("{x} dpi")),
                    (x, y) => Some(format!("{x} × {y} dpi")),
                });
                name.into_iter().chain(dpi).collect::<Vec<_>>().join(" · ")
            }
        }
    }
}

/// `print.ppd` of the PPD at `path`, or why it can't be read; none for no PPD.
fn ppd_of(app: &mut VectorcraftApp, path: &str) -> Option<Result<Value, String>> {
    let path = path.trim();
    (!path.is_empty()).then(|| app.session.execute("print.ppd", &json!({ "path": path })).map_err(|e| e.to_string()))
}

/// The prefix of a Size choice that is one of the printer's own paper sizes (`printer:CR80`).
const PRINTER_PAPER: &str = "printer:";

/// The dialog's own papers, as (id, label).
fn own_media() -> Vec<(String, String)> {
    Media::IDS.iter().zip(Media::LABELS).map(|(i, l)| (i.to_string(), tl!(*l).to_string())).collect()
}

/// The Size choices for a printer whose driver offers `papers`, with `current` (the row's choice) kept when it is one of
/// the dialog's own papers. A paper the dialog has itself, by size, keeps the dialog's id (so `letter` stays `letter`)
/// under the driver's name; the others are `printer:<keyword>`. Custom is always offered. No papers of the driver's: the
/// dialog's own list. The sizes the user saved in macOS follow under their names, before Custom. A driver's paper or a
/// saved size that looks like another choice in a row of `row` columns also shows its [`paper_mark`].
fn media_choices(papers: &[Paper], current: &str, row: usize) -> Vec<(String, String)> {
    let custom = Media::Custom.id();
    // The paper of each choice that is a paper of the driver's or a saved one, also under one of the dialog's own ids.
    let mut listed: std::collections::HashMap<String, &Paper> = std::collections::HashMap::new();
    let mut out = if papers.iter().all(|p| p.saved) {
        let mut out = own_media();
        let at = out.iter().position(|(i, _)| i == custom).unwrap_or(out.len());
        for (i, p) in papers.iter().enumerate() {
            let id = format!("{PRINTER_PAPER}{}", p.key);
            listed.insert(id.clone(), p);
            out.insert(at + i, (id, p.label.clone()));
        }
        out
    } else {
        let mut out: Vec<(String, String)> = Vec::new();
        for p in papers {
            let id = own_media_choice(p, papers).map_or_else(|| format!("{PRINTER_PAPER}{}", p.key), |m| m.id().to_string());
            if out.iter().all(|(i, _)| *i != id) {
                listed.insert(id.clone(), p);
                out.push((id, p.label.clone()));
            }
        }
        out.push((custom.to_string(), tl!(Media::Custom.label()).to_string()));
        out
    };
    if !current.is_empty() && !current.starts_with(PRINTER_PAPER) && out.iter().all(|(i, _)| i != current) {
        // A built-in paper the printer doesn't list stays chosen until it is changed.
        let label = Media::from_name(current).map_or_else(|| current.trim_start_matches(PRINTER_PAPER).to_string(), |m| tl!(m.label()).to_string());
        out.push((current.to_string(), label));
    }
    tell_apart(&mut out, row, |id| listed.get(id).map(|paper| paper_mark(paper)));
    out
}

/// What tells `paper` from another paper of its name: the width and height in inches for a paper of a Windows driver, and
/// the keyword for any other.
fn paper_mark(paper: &Paper) -> String {
    let inches = |hundredths: u32| f64::from(hundredths) / 100.0;
    match paper.hundredths {
        Some((width, height)) => format!("{} x {} {}", inches(width), inches(height), tl!("in")),
        None => paper.saved_keyword().unwrap_or(&paper.key).to_string(),
    }
}

/// The columns of the widest row that an open list shows whole in a window `width` points wide. The list is at most half
/// as wide as the window, and it cuts the end of a wider row. The paddings and the check mark of a row take about 52
/// points. A column is 9.2 points, as wide as the letter O in the text of a row.
fn row_columns(width: f32) -> usize {
    ((width * 0.5 - 52.0) / 9.2).clamp(12.0, 96.0) as usize
}

/// The common letters and signs that are wider than an O. A rare one, such as `Ǽ`, counts as one column too few. The escapes
/// are the Arabic letters seen, sheen, sad and dad.
const WIDE_LETTERS: &str = "MWmw@%©¼½¾ÆæŒœŴŵΜΦΨωώДЖМФШЩЪЫЮжшщюЂЉЊЋљњ\u{633}\u{634}\u{635}\u{636}";

/// The columns that `c` takes in such a row. A character of the Latin, Greek, Cyrillic, Armenian, Hebrew, Arabic, Devanagari,
/// Gujarati, Thai, Lao and Georgian scripts takes one, except the [`WIDE_LETTERS`]. Those and every other character, such as
/// a Chinese one, take two.
fn char_columns(c: char) -> usize {
    let narrow = matches!(
        c,
        '\0'..='\u{6FF}' | '\u{900}'..='\u{97F}' | '\u{A80}'..='\u{AFF}' | '\u{E00}'..='\u{EFF}' | '\u{10A0}'..='\u{10FF}' | '\u{1E00}'..='\u{1FFF}'
    );
    if narrow && !WIDE_LETTERS.contains(c) { 1 } else { 2 }
}

/// The columns that `text` takes.
fn columns(text: &str) -> usize {
    text.chars().map(char_columns).sum()
}

/// The longest start of `text` that takes at most `room` columns. It ends between two visible characters, so a letter keeps
/// its accent.
fn fitting_start(text: &str, mut room: usize) -> &str {
    let mut end = 0;
    for next in vectorcraft_text::edit::cluster_starts(text).chain([text.len()]) {
        let Some(rest) = room.checked_sub(columns(&text[end..next])) else { break };
        room = rest;
        end = next;
    }
    &text[..end]
}

/// `text` as a row of `row` columns shows it: whole when it fits, and cut with an ellipsis otherwise.
fn row_text(text: &str, row: usize) -> Cow<'_, str> {
    if columns(text) <= row {
        return Cow::Borrowed(text);
    }
    Cow::Owned(format!("{}…", fitting_start(text, row.saturating_sub(columns("…"))).trim_end()))
}

/// The longest end of `text` that takes at most `room` columns, like [`fitting_start`].
fn fitting_end(text: &str, mut room: usize) -> &str {
    let starts: Vec<usize> = vectorcraft_text::edit::cluster_starts(text).collect();
    let mut start = text.len();
    for next in starts.into_iter().rev() {
        let Some(rest) = room.checked_sub(columns(&text[next..start])) else { break };
        room = rest;
        start = next;
    }
    &text[start..]
}

/// `text` as [`row_text`] gives it, but cut in its middle, so that its end stays too.
fn middle_text(text: &str, row: usize) -> Cow<'_, str> {
    if columns(text) <= row {
        return Cow::Borrowed(text);
    }
    let room = row.saturating_sub(columns("…"));
    let end = fitting_end(text, room / 2);
    let start = fitting_start(text, room - columns(end));
    Cow::Owned(format!("{}…{}", start.trim_end(), end.trim_start()))
}

/// Adds the keyword to the label of each choice that looks like another choice in a row of `row` columns, as in `A5 (A5R)`.
/// Two labels look alike when they are equal, and when the row cuts both after the same text ([`row_text`]). The result
/// takes at most `row` columns: a label that has no room beside its keyword is cut with an ellipsis. Different labels that
/// would then have one name are cut in the middle ([`middle_text`]). The choice's place in the list replaces a keyword that
/// leaves less than a quarter of the row for such a label. A choice without a keyword keeps its label.
fn tell_apart(choices: &mut [(String, String)], row: usize, keyword: impl Fn(&str) -> Option<String>) {
    let (keys, mut taken): (Vec<Option<String>>, std::collections::HashSet<String>) = {
        let shown: Vec<Cow<'_, str>> = choices.iter().map(|(_, label)| row_text(label, row)).collect();
        let mut named: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for text in &shown {
            *named.entry(text).or_default() += 1;
        }
        let shared = |text: &str| named.get(text).is_some_and(|n| *n > 1);
        let keys: Vec<Option<String>> = choices.iter().zip(&shown).map(|((id, _), text)| if shared(text) { keyword(id) } else { None }).collect();
        let taken = shown.iter().zip(&keys).filter(|(_, key)| key.is_none()).map(|(text, _)| text.to_string()).collect();
        (keys, taken)
    };
    if keys.iter().all(Option::is_none) {
        return;
    }
    let named = |cut: fn(&str, usize) -> Cow<'_, str>, label: &str, suffix: &str| {
        let room = row.saturating_sub(columns(suffix));
        format!("{}{suffix}", cut(label, room))
    };
    let mut labels: std::collections::HashMap<String, std::collections::HashSet<&str>> = std::collections::HashMap::new();
    for ((_, label), key) in choices.iter().zip(&keys) {
        if let Some(key) = key {
            labels.entry(named(row_text, label, &format!(" ({key})"))).or_default().insert(label);
        }
    }
    let shared: std::collections::HashSet<String> = labels.into_iter().filter(|(_, labels)| labels.len() > 1).map(|(name, _)| name).collect();
    for (place, ((_, label), key)) in (1usize..).zip(choices.iter_mut().zip(keys)) {
        let Some(key) = key else { continue };
        let own = format!(" ({key})");
        let cut = if shared.contains(&named(row_text, label, &own)) { middle_text } else { row_text };
        // Another choice can have the very name that the keyword makes. The keyword is then repeated while the row has room
        // for it, and after that the choice's place in the list replaces it.
        let repeats = (row - columns(label).min(row / 4)) / columns(&own);
        let suffixes = (1..=repeats).map(|n| own.repeat(n)).chain((place..).map(|n| format!(" ({n})")));
        for suffix in suffixes {
            let name = named(cut, label, &suffix);
            if taken.insert(name.clone()) {
                *label = name;
                break;
            }
        }
    }
}

/// The dialog's own paper of the size of `p`, either way up, to within half a point. None for a size the user saved in
/// macOS, which keeps its name.
fn own_media_of(p: &Paper) -> Option<Media> {
    if p.saved {
        return None;
    }
    let (w, h) = (p.width.min(p.height), p.width.max(p.height));
    Media::ALL.iter().copied().find(|m| m.size().is_some_and(|(mw, mh)| (mw.min(mh) - w).abs() <= 0.5 && (mw.max(mh) - h).abs() <= 0.5))
}

/// [`own_media_of`] `p`, unless another of `papers` with a different size ([`Paper::one_size_with`]) matches the same
/// size: both then stay the printer's own papers.
fn own_media_choice(p: &Paper, papers: &[Paper]) -> Option<Media> {
    let own = own_media_of(p)?;
    (!papers.iter().any(|q| own_media_of(q) == Some(own) && !q.one_size_with(p))).then_some(own)
}

/// The Size choice for `p`, one of the printer's `papers`, that prints it the same way up: `printer:<keyword>`, or the
/// dialog's own paper that stands for it in the list. `None` when that own paper is `p` turned.
fn upright_choice(p: &Paper, papers: &[Paper]) -> Option<String> {
    match own_media_choice(p, papers) {
        None => Some(format!("{PRINTER_PAPER}{}", p.key)),
        Some(own) => own_media_upright(own, (p.width, p.height), 0.5).then(|| own.id().to_string()),
    }
}

/// Whether `own` has this width and height, each to within `within` points.
fn own_media_upright(own: Media, (width, height): (f64, f64), within: f64) -> bool {
    own.size().is_some_and(|(w, h)| (w - width).abs() <= within && (h - height).abs() <= within)
}

/// The most points a side of a custom paper in a Windows driver's settings differs from the size entered: the settings
/// round it to a tenth of a millimeter, and a listed paper's side is rounded to a hundredth of a point.
const CUSTOM_SHEET_ROUNDING: f64 = 0.15;

/// The Size choice for a paper of `size` points: the nearest of the printer's `papers` within half a point on each side
/// (a Windows driver's settings round a side to tenths of a millimeter or hundredths of an inch), else the dialog's own
/// paper of that size, else Custom. A `custom` size takes a paper only within [`CUSTOM_SHEET_ROUNDING`], since a custom
/// size can be a tenth of a millimeter off a standard paper.
fn choice_of_size(papers: &[Paper], size: (f64, f64), custom: bool) -> String {
    let within = if custom { CUSTOM_SHEET_ROUNDING } else { 0.5 };
    let off = |p: &Paper| (p.width - size.0).abs().max((p.height - size.1).abs());
    // The dialog's own paper that stands for a listed one prints at its own size.
    let own_fits = |choice: &str| !custom || Media::from_name(choice).is_none_or(|own| own_media_upright(own, size, within));
    papers
        .iter()
        .filter(|p| off(p) <= within)
        .filter_map(|p| Some((off(p), upright_choice(p, papers)?)))
        .filter(|(_, choice)| own_fits(choice))
        .min_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, choice)| choice)
        .or_else(|| Media::ALL.iter().copied().find(|m| own_media_upright(*m, size, within)).map(|m| m.id().to_string()))
        .unwrap_or_else(|| Media::Custom.id().to_string())
}

/// Sets the Size and Orientation rows to `sheet`, the paper and orientation changed in the printer's settings
/// (`print.printerSetup`'s answer). Size stays while a PPD supplies the sizes (`ppd`), and for a size too small or too
/// large for Custom. An orientation turns Auto-Rotate
/// off, and one the rows already have stays, flipped or not.
fn set_sheet(fields: &mut DialogFields, papers: &[Paper], ppd: bool, sheet: &Value) {
    if !ppd && let Some(size) = sheet["width"].as_f64().zip(sheet["height"].as_f64()) {
        let choice = choice_of_size(papers, size, sheet["custom"].as_bool().unwrap_or(false));
        let custom = choice == Media::Custom.id();
        let sides = vectorcraft_pdf::MIN_PAPER_SIDE..=vectorcraft_pdf::MAX_PAPER_SIDE;
        if !custom || (sides.contains(&size.0) && sides.contains(&size.1)) {
            if custom {
                fields.set("width", round2(size.0));
                fields.set("height", round2(size.1));
            }
            fields.set("media", choice);
        }
    }
    if let Some(landscape) = sheet["landscape"].as_bool() {
        fields.set("autoRotate", false);
        let shown = fields.text("orientation").is_some_and(|id| Orientation::ALL.iter().any(|o| o.id() == id && o.landscape() == landscape));
        if !shown {
            let turned = if landscape { Orientation::Landscape } else { Orientation::Portrait };
            fields.set("orientation", turned.id());
        }
    }
}

/// Shows what Setup… changed of the paper in the rows on the frame after it; dropped when another printer is chosen by
/// then. Done pressed meanwhile keeps the new rows. Print pressed meanwhile keeps the rows it was pressed on, so it is
/// refused until the new preview was seen. → the new Size choice.
fn show_setup_sheet(ctx: &egui::Context, dialogs: &WindowDialogs, open: &mut Open, d: &mut Drained) -> Option<String> {
    let (_, sheet) = open.setup_sheet.take().filter(|(printer, _)| *printer == d.printer)?;
    let ppd = matches!(&open.ppd.1, Some(Ok(info)) if info["pageSizes"].as_array().is_some_and(|sizes| !sizes.is_empty()));
    // While the driver is asked for its papers, the list still holds the printer before it, so a built-in paper or
    // Custom takes the size.
    let papers: &[Paper] = if open.papers_pending { &[] } else { &open.papers.1 };
    if let Some(answer) = d.ok.as_mut().filter(|answer| !matches!(answer.finish, PrintFinish::Print)) {
        set_sheet(&mut answer.fields, papers, ppd, &sheet);
    }
    let (before, media, settings) = on(dialogs, |p| {
        let fields = p.fields_mut();
        let before = fields.text("media").map(str::to_string);
        set_sheet(fields, papers, ppd, &sheet);
        (before, fields.text("media").map(str::to_string), settings(fields))
    })?;
    if media != before || settings != d.settings {
        announce(ctx, tl!("Paper settings updated from the printer's Setup.").to_string(), Politeness::Polite);
    }
    d.settings = settings;
    media
}

/// Setup…: opens the settings of `printer`, the one `chosen` in the dialog, and keeps the paper and orientation changed
/// there for the next frame to show.
fn run_setup(app: &mut VectorcraftApp, ctx: &egui::Context, open: &mut Open, printer: &str, chosen: &str) {
    match app.run("print.printerSetup", json!({ "printer": printer })) {
        Ok(Value::Null) => {}
        Ok(sheet) => {
            open.setup_sheet = Some((chosen.to_string(), sheet));
            ctx.request_repaint();
        }
        Err(e) => app.status(e),
    }
}

/// The printer's paper the Size row names (`printer:CR80`), when it is one of `papers`.
fn printer_paper<'a>(fields: &DialogFields, papers: &'a [Paper]) -> Option<&'a Paper> {
    let key = fields.text("media")?.strip_prefix(PRINTER_PAPER)?;
    papers.iter().find(|p| p.key == key)
}

/// The width and height of the paper the Size row names, one of the printer's `papers` or one of the dialog's own;
/// `None` for Custom, whose size is the one in Width and Height.
fn chosen_size(fields: &DialogFields, papers: &[Paper]) -> Option<(f64, f64)> {
    printer_paper(fields, papers).map(|p| (p.width, p.height)).or_else(|| Media::from_name(fields.text("media")?)?.size())
}

/// Whether `a` and `b` print the same: equal, Width and Height aside when Size is one of the dialog's own papers,
/// which has its own size.
fn same_settings(a: &PrintSettings, b: &PrintSettings) -> bool {
    a == b || (a.media.size().is_some() && PrintSettings { width: b.width, height: b.height, ..a.clone() } == *b)
}

/// The driver's keyword for the paper the Size row names, for the job to ask the queue for: the printer's own paper
/// (`printer:CR80`), or the driver's paper of the size of one of the dialog's own papers (`letter` on a driver that lists
/// `Letter`), or CUPS's custom size for one the user saved in macOS. `None` when the driver lists no such paper, or names
/// it with characters a keyword can't hold.
fn driver_paper_key<'a>(fields: &DialogFields, papers: &'a [Paper]) -> Option<&'a str> {
    let paper = printer_paper(fields, papers).or_else(|| {
        let own = Media::from_name(fields.text("media")?).filter(|m| *m != Media::Custom)?;
        papers.iter().find(|p| own_media_of(p) == Some(own))
    })?;
    paper.saved_keyword().or_else(|| crate::print::is_paper_keyword(&paper.key).then_some(paper.key.as_str()))
}

/// The driver's keyword for the paper of the PPD page size `preview` (`print.preview`) lays the job out on, either way
/// up, to within half a point; `None` when the driver lists no such paper under a keyword.
fn ppd_paper_key<'a>(preview: &Value, papers: &'a [Paper]) -> Option<&'a str> {
    let ppd = preview.get("ppd")?;
    let (width, height) = (ppd["width"].as_f64()?, ppd["height"].as_f64()?);
    let (short, long) = (width.min(height), width.max(height));
    papers
        .iter()
        .find(|p| {
            (p.width.min(p.height) - short).abs() <= 0.5 && (p.width.max(p.height) - long).abs() <= 0.5 && crate::print::is_paper_keyword(&p.key)
        })
        .map(|p| p.key.as_str())
}

fn job_paper<'a>(fields: &DialogFields, preview: &Value, papers: &'a [Paper]) -> Option<&'a str> {
    if fields.text("ppd.path").is_some_and(|path| !path.trim().is_empty()) {
        ppd_paper_key(preview, papers)
    } else {
        driver_paper_key(fields, papers)
    }
}

/// Whether two papers have the same Width and Height, to within half a point.
fn same_size(a: &Paper, b: &Paper) -> bool {
    (a.width - b.width).abs() <= 0.5 && (a.height - b.height).abs() <= 0.5
}

/// The paper of `papers` with the name of `old` and the size nearest to its own ([`same_size`]), the one with its key
/// when two are as near. A Windows paper's key is its name, or its name and size when the printer lists that name at more
/// than one size, so one printer's key can differ from another's for the same paper. A size saved in
/// macOS has the same key on every printer.
fn same_paper<'a>(old: &Paper, papers: &'a [Paper]) -> Option<&'a Paper> {
    let name = |p: &Paper| p.key.split('\t').next().unwrap_or_default().to_string();
    let off = |p: &Paper| (p.width - old.width).abs().max((p.height - old.height).abs());
    papers
        .iter()
        .filter(|p| if old.saved || p.saved { *p == old } else { name(p) == name(old) && same_size(old, p) })
        .min_by(|a, b| off(a).total_cmp(&off(b)).then_with(|| (a.key != old.key).cmp(&(b.key != old.key))))
}

/// The print settings of `fields`, with Width and Height at the size of the printer's paper the Size row names.
fn settings_with_paper(fields: &DialogFields, papers: &[Paper]) -> Value {
    let mut out = settings(fields);
    if let Some(paper) = printer_paper(fields, papers) {
        out["width"] = form::typed_number(paper.width);
        out["height"] = form::typed_number(paper.height);
    }
    out
}

/// The paper sizes the driver of `printer` offers (none for preset editing, the default printer and PDF File). `fresh`
/// starts a new lookup: the dialog opened or the printer changed.
fn papers_of(app: &mut VectorcraftApp, mode: PrintMode, printer: &str, fresh: bool) -> (Vec<Paper>, bool) {
    if mode == PrintMode::PresetEditor || printer.is_empty() || is_file(printer) {
        return (Vec::new(), false);
    }
    match app.services.print.as_mut().map(|s| s.papers(printer, fresh)) {
        Some(Papers::Ready(papers)) => (papers, false),
        Some(Papers::Pending) => (Vec::new(), true),
        None => (Vec::new(), false),
    }
}

/// The printer `destination` names, empty for none.
fn printer_of(destination: &Destination) -> String {
    match destination {
        Destination::Printer(name) => name.clone(),
        _ => String::new(),
    }
}

/// Open the Print dialog on the document's print settings and the system's default printer.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let st = app.session.active().ok_or("no document")?;
    // The settings saved with the document, every field filled in (if never set up: the defaults on the paper printed
    // or kept last, else on the region's). Settings that can't be read are the defaults on the region's paper.
    let saved: PrintSettings = match &st.doc.print_setup {
        Some(v) => serde_json::from_value(v.clone()).unwrap_or_else(|_| app.session.default_print_settings()),
        None => app.session.first_print_settings(),
    };
    // The saved preset these settings are, if any (else [Default], shown as [Custom] if they differ).
    let presets = &app.session.prefs.print_presets;
    let preset = presets.iter().find(|p| p.settings == saved).or_else(|| presets.iter().find(|p| same_settings(&p.settings, &saved)));
    let preset = preset.map_or(DEFAULT_PRESET, |p| p.name.as_str()).to_string();
    let fields = fields_of(&saved)?;
    let document = st.uid;
    start(app, PrintMode::Print, Some(document), fields, preset, Default::default())
}

/// Open the preset editor on the saved preset `name`, or on a new preset starting from `preset`
/// (default: [Default]).
pub fn open_preset(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    let preset = opt_text(params, "preset")?.unwrap_or(DEFAULT_PRESET);
    let (base, name, editing) = match opt_text(params, "name")? {
        Some(name) => {
            let p = app.session.prefs.print_presets.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()));
            let p = p.ok_or_else(|| format!("no saved print preset named `{name}` ({DEFAULT_PRESET} is protected: start a new one from it)"))?;
            (p.name.clone(), p.name.clone(), p.name.clone())
        }
        None => (preset.to_string(), app.session.new_print_preset_name(), String::new()),
    };
    let set = app.session.print_preset_settings(&base).ok_or_else(|| format!("no print preset named `{base}`"))?;
    start(app, PrintMode::PresetEditor, None, fields_of(&set)?, base, (editing, name))
}

/// Host the dialog over the settings `fields`; the preset editor edits the saved preset `editing` (empty: a new one)
/// and starts on the name `name`.
fn start(
    app: &mut VectorcraftApp,
    mode: PrintMode,
    document: Option<u64>,
    mut fields: DialogFields,
    preset: String,
    (editing, name): (String, String),
) -> Result<Value, String> {
    let dialogs = app.dialogs().ok_or("no window to show the dialog in")?;
    let ctx = app.ui_ctx.clone().ok_or("no window to show the dialog in")?;
    let defaults = serde_json::to_value(app.session.default_print_settings()).map_err(|e| e.to_string())?;
    let background = shared_printers(app).is_some();
    let (mut printers, service) = if background { (listed(Vec::new(), true), true) } else { destinations(app) };
    name_entries(&mut printers);
    let mut state = State::default();
    state.settings.destination = Destination::Printer(
        printers.iter().find(|p| p.default).or(printers.first().filter(|_| service)).map_or_else(|| PDF_FILE.to_string(), |p| p.name.clone()),
    );
    state.printers = printers;
    let taken: Vec<String> = taken_names(app);
    let named = editing.clone();
    let driver = driver(has_setup(app), &state.settings.destination);
    let printer = printer_of(&state.settings.destination);
    let (papers, papers_pending) = papers_of(app, mode, &printer, true);
    if papers_pending {
        ctx.request_repaint();
    }
    let media = fields.text("media").map(str::to_string).unwrap_or_default();
    let ppd_path = fields.text("ppd.path").unwrap_or_default().trim().to_string();
    let mut ppd_watch = crate::print::PpdWatch::default();
    let ppd_stamp = ppd_watch.stamp(&ppd_path);
    let ppd = ppd_of(app, &ppd_path);
    normalize_ppd(&mut fields, ppd.as_ref());
    let row = row_columns(ctx.content_rect().width());
    let lists = Lists::of(app, &papers, &media, ppd.as_ref(), row);
    let media: Vec<String> = lists.media.iter().map(|(i, _)| i.clone()).collect();
    let companions = postscript_companions(mode, &state.settings.destination, lists.ppd_level2());
    let unit = paper_unit(app);
    let mut hosted = HostedPrint::new(state, fields, sections(&lists, crate::canvas::rulers::lengths(app, unit), unit))
        .mode(mode)
        .layout(PrintLayout::Sections)
        .driver(driver)
        .header(header_rows(service))
        .json_form(|fields, out| out.extend(nested(form::json_of(&KEYS, fields))))
        .check_name(move |name: &str| refusal(&taken, &named, name).map(|_| PresetError::NameTaken))
        .held_ok();
    let discovery = (background && mode == PrintMode::Print).then(|| discover(app));
    if discovery.is_some() {
        hosted.set_settings_valid(false);
        hosted.set_field("__discovery", true.into());
    }
    for (key, on) in companions {
        hosted.set_field(key, on.into());
    }
    hosted.set_field(UNITS, unit.label().to_string().into());
    // The name row is the dialog's own.
    if mode == PrintMode::PresetEditor {
        hosted.set_json_field(&ctx, "name", json!(name))?;
    }
    let id = dialogs.with(|h| h.open(hosted));
    app.print_dialog.open = Some(Open {
        id,
        row,
        language: crate::i18n::current(),
        unit,
        summary_written: None,
        defaults,
        mode,
        document,
        preset,
        preset_rows: None,
        editing,
        art: None,
        marked: None,
        drag_position: None,
        marks_warning: false,
        image_warning: false,
        preview: None,
        refused_inks: Value::Null,
        preview_art: Default::default(),
        links_checked: None,
        submission: None,
        preview_failed: None,
        driver,
        setup_sheet: None,
        papers: (printer, papers),
        papers_pending,
        media,
        discovery,
        listed: None,
        options_pending: None,
        offered: Default::default(),
        ppd_failed: ppd.as_ref().is_some_and(Result::is_err).then(crate::print::PpdInstant::now),
        ppd: (ppd_path, ppd),
        ppd_stamp,
        ppd_watch,
    });
    Ok(Value::Null)
}

/// The rows above the sections: Send PDF directly on Windows with a print `service`, the line about PPD files in a browser,
/// and the line that stays empty unless the printers are being looked up.
fn header_rows(service: bool) -> Vec<Param> {
    let mut header = if service && cfg!(windows) {
        vec![
            Param::new("directPdf", tl!("Send PDF directly (bypass driver)"), ParamKind::bool(false))
                .tooltip(tl!("Writes the print-ready PDF to the printer's TCP/IP RAW port, for PCL-only drivers that change the custom page size.")),
        ]
    } else {
        vec![]
    };
    if cfg!(target_arch = "wasm32") {
        header.push(Param::custom("__ppd.unavailable", "", |ui, _, _| {
            Text::new(tl!("PPD files are unavailable here. Saved paper settings are used instead.")).show(ui)
        }));
    }
    header.push(Param::custom("__discovery", "", |ui, fields, _| {
        let text = if fields.bool("__discovery") == Some(true) { tl!("Finding printers. PDF File and Done are available.") } else { "" };
        Text::new(text).show(ui)
    }));
    header
}

/// The settings as dialog fields: a section's settings (`output: {mode}`) under the rows' dotted keys
/// (`output.mode`). Width and Height show the size of `media`; a PPD's page sizes hide those rows.
pub(super) fn fields_of(set: &PrintSettings) -> Result<DialogFields, String> {
    match serde_json::to_value(set).map_err(|e| e.to_string())? {
        Value::Object(mut map) => {
            // The driver options stay one object: their keywords are the printer's, not rows of the dialog.
            let options = map.remove(PRINTER_OPTIONS).unwrap_or_else(|| json!({}));
            let mut flat = Map::new();
            flatten_into("", map, &mut flat);
            let mut fields = form::fields_of(&KEYS, &flat);
            fields.set(PRINTER_OPTIONS, FieldValue::Json(options));
            let (width, height) = set.paper();
            fields.set("width", width);
            fields.set("height", height);
            local_ppd(&mut fields, !cfg!(target_arch = "wasm32"));
            Ok(fields)
        }
        _ => Err("print settings are not an object".into()),
    }
}

/// `map`'s values into `out` under dotted keys below `prefix`: every object is opened up, Scale's too (its row keeps
/// `scale.width`, `scale.height` and `scale.linked`).
fn flatten_into(prefix: &str, map: Map<String, Value>, out: &mut Map<String, Value>) {
    for (k, v) in map {
        let key = if prefix.is_empty() { k } else { format!("{prefix}.{k}") };
        match v {
            Value::Object(inner) => flatten_into(&key, inner, out),
            v => {
                out.insert(key, v);
            }
        }
    }
}

/// `flat`'s dotted keys (`output.mode`) as nested objects (`output: {mode}`), as the print settings have them.
fn nested(flat: Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, v) in flat {
        insert_at(&mut out, &key.split('.').collect::<Vec<_>>(), v);
    }
    out
}

/// `v` into `map` at the key path `path`, making the objects on the way.
fn insert_at(map: &mut Map<String, Value>, path: &[&str], v: Value) {
    match path {
        [] => {}
        [last] => {
            map.insert((*last).to_string(), v);
        }
        [first, rest @ ..] => {
            let slot = map.entry(*first).or_insert_with(|| Value::Object(Map::new()));
            if !slot.is_object() {
                *slot = Value::Object(Map::new());
            }
            if let Value::Object(next) = slot {
                insert_at(next, rest, v);
            }
        }
    }
}

/// The Printer list: the system's printers, the system's default printer by itself when the service names none,
/// then PDF File and PostScript File; and whether there is a print service.
fn destinations(app: &mut VectorcraftApp) -> (Vec<Printer>, bool) {
    let service = app.services.print.is_some();
    let list: Vec<Printer> = app.services.print.as_mut().map(|s| s.printers()).unwrap_or_default();
    (listed(list, service), service)
}

/// The Printer list of the system's printers `list`: the default printer by itself when a print `service` names none,
/// then PDF File and PostScript File. These entries get the text that the dialog shows from [`name_entries`].
fn listed(mut list: Vec<Printer>, service: bool) -> Vec<Printer> {
    if service && list.is_empty() {
        list.push(Printer::new(""));
    }
    list.push(Printer::new(PDF_FILE));
    list.push(Printer::new(POSTSCRIPT_FILE));
    list
}

/// Labels the Printer list's own entries (the default printer, PDF File and PostScript File) in the interface language.
fn name_entries(printers: &mut [Printer]) {
    for printer in printers {
        printer.label = match printer.name.as_str() {
            "" => tl!(DEFAULT_PRINTER),
            PDF_FILE => tl!(PDF_FILE),
            POSTSCRIPT_FILE => tl!(POSTSCRIPT_FILE),
            _ => continue,
        }
        .to_string();
    }
}

/// The print service's background printer discovery, if it has one.
fn shared_printers(app: &VectorcraftApp) -> Option<crate::print::SharedPrintersFn> {
    app.services.print.as_ref().and_then(|s| s.shared_printers())
}

/// The Printer list for the dialog to take ([`HostedPrint::listen`]): found on a background job when the print service
/// has a background discovery, otherwise listed here.
fn discover(app: &mut VectorcraftApp) -> mpsc::Receiver<Vec<Printer>> {
    let (tx, rx) = mpsc::channel();
    match shared_printers(app) {
        Some(find) => {
            let reply = JobReply::new(tx, app.ui_ctx.clone());
            // The dialog may close and drop the receiver before the list is ready.
            app.jobs().spawn("printer-discovery", Box::new(move || reply.send(listed(find(), true))));
        }
        None => {
            // The receiver is held by the dialog, so the send cannot fail.
            let _ = tx.send(destinations(app).0);
        }
    }
    rx
}

/// Whether the print service can open a printer's settings (`print.printerSetup`).
fn has_setup(app: &VectorcraftApp) -> bool {
    app.services.print.as_ref().is_some_and(|s| s.has_setup())
}

/// The printer row's Setup…: shown when the print service can open printer settings (`setup`) and `destination`
/// is a printer.
fn driver(setup: bool, destination: &Destination) -> DriverControls {
    let printer = matches!(destination, Destination::Printer(name) if !is_file(name));
    if setup && printer { DriverControls::Page } else { DriverControls::None }
}

/// The names a new preset may not take: [Default] and the saved presets.
fn taken_names(app: &VectorcraftApp) -> Vec<String> {
    std::iter::once(DEFAULT_PRESET.to_string()).chain(app.session.prefs.print_presets.iter().map(|p| p.name.clone())).collect()
}

/// Why the preset editor may not save under `name` (a new preset, `editing` empty, may not take a taken name).
fn refusal(taken: &[String], editing: &str, name: &str) -> Option<String> {
    let name = name.trim();
    (editing.is_empty() && taken.iter().any(|t| t.eq_ignore_ascii_case(name))).then(|| format!("a preset named `{name}` exists"))
}

/// A browser cannot read saved desktop paths. Keep the saved paper and all other options.
fn local_ppd(fields: &mut DialogFields, files_available: bool) {
    if !files_available {
        fields.set("ppd.path", "");
        fields.set("ppd.pageSize", "");
    }
}

/// The print settings the fields stand for (`print.setup`'s `settings`). Width and Height go with a custom size only:
/// they show the size of the dialog's own papers, and the settings keep their earlier values under those.
pub(super) fn settings(fields: &DialogFields) -> Value {
    let browser_fields = cfg!(target_arch = "wasm32").then(|| {
        let mut fields = fields.clone();
        local_ppd(&mut fields, false);
        fields
    });
    let mut p = form::json_of(&KEYS, browser_fields.as_ref().unwrap_or(fields));
    for k in NOT_SETTINGS {
        p.remove(k);
    }
    // A printer's own paper prints as a custom size: the pump keeps Width and Height at its size.
    if p.get("media").and_then(Value::as_str).is_some_and(|m| m.starts_with(PRINTER_PAPER)) {
        p.insert("media".into(), json!(Media::Custom.id()));
    }
    if p.get("media").and_then(Value::as_str).and_then(Media::from_name).is_some_and(|m| m.size().is_some()) {
        p.remove("width");
        p.remove("height");
    }
    let options = p.remove(PRINTER_OPTIONS);
    let mut out = nested(p);
    // None chosen is no object, as the settings write it.
    if let Some(options) = options.filter(|o| o.as_object().is_some_and(|o| !o.is_empty())) {
        out.insert(PRINTER_OPTIONS.into(), options);
    }
    Value::Object(out)
}

/// The words that title File › Print "Print" while the Print dialog is open in Print mode, for the window's shell to
/// show its dialogs under. The framework titles a dialog in sections "Print Settings". Temporary: this is removed, and
/// the dialog is titled with `HostedPrint::title`, once the craft-libs pin includes storytold/craft-libs#4891.
pub(crate) fn title_words(app: &VectorcraftApp) -> Option<WordRows> {
    app.print_dialog.open.as_ref().filter(|open| open.mode == PrintMode::Print)?;
    let title = craft::i18n::Word::keyed("printDialog.title", "Print Settings");
    Some(WordRows::new().row(title, tl!("Print")))
}

/// The work of the open dialog, once per frame: the printer list, Setup…, the preview, the placement the preview was
/// dragged to, the presets and OK.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(mut open) = app.print_dialog.open.take() else { return };
    let Some(dialogs) = app.dialogs() else {
        app.print_dialog.open = Some(open);
        return;
    };
    if serve(app, ctx, &dialogs, &mut open, crate::print::PpdInstant::now()) {
        app.print_dialog.open = Some(open);
    }
}

/// Run `f` on the open dialog.
fn on<R>(dialogs: &WindowDialogs, f: impl FnOnce(&mut HostedPrint) -> R) -> Option<R> {
    dialogs.with(|h| h.get_mut::<HostedPrint>().map(f))
}

pub(crate) fn prepare_confirm(app: &VectorcraftApp, host: &mut craft::ui::dialog::DialogHost, id: DialogId) {
    if let Some(open) = &app.print_dialog.open
        && open.id == id
        && let Some(p) = host.get_mut::<HostedPrint>()
    {
        discovery_valid(p, open.mode, open.discovery.is_some());
    }
}

/// Enables Print unless the dialog prints to a printer while the printer list is still being looked up.
fn discovery_valid(p: &mut HostedPrint, mode: PrintMode, pending: bool) {
    let physical = matches!(&p.state().settings.destination, Destination::Printer(name) if !is_file(name));
    p.set_settings_valid(mode != PrintMode::Print || !(pending || p.state().discovering()) || !physical);
}

/// Gives the dialog `new` sections and keeps the shown one. The dialog finds the shown section by its title. The titles of
/// the sections that it has so far are in the language `before`. When that is not the interface language, the dialog also
/// gets its other texts in the interface language ([`translate_header`]).
fn replace_sections(ctx: &egui::Context, p: &mut HostedPrint, new: Vec<PrintSection>, before: crate::i18n::Lang, service: bool) {
    let fields = p.json_fields().unwrap_or_default();
    let shown = SECTIONS.into_iter().find(|title| fields["section"] == crate::i18n::tr(before, title));
    p.set_sections(new);
    if let Some(title) = shown {
        // One of the new sections has this title, so the dialog takes it.
        let _ = p.set_json_field(ctx, "section", json!(tl!(title)));
    }
    if before != crate::i18n::current() {
        translate_header(p, service);
    }
}

/// Gives the dialog the rows above its sections and the Printer list's own entries in the interface language. `service`:
/// whether there is a print service.
fn translate_header(p: &mut HostedPrint, service: bool) {
    name_entries(&mut p.state_mut().printers);
    // `header` takes the dialog by value, so an empty one stands in its place for the call.
    let empty = HostedPrint::new(State::default(), DialogFields::default(), Vec::new());
    *p = std::mem::replace(p, empty).header(header_rows(service));
}

/// One pass of the pump over the open dialog; false once it has closed.
fn serve(app: &mut VectorcraftApp, ctx: &egui::Context, dialogs: &WindowDialogs, open: &mut Open, now: crate::print::PpdInstant) -> bool {
    // Setup… looks the printers up again on some systems, so the row shows it once the discovery has ended.
    let setup = has_setup(app) && open.discovery.is_none();
    let Some(mut d) = on(dialogs, |p| {
        // The printer row shows Setup… for the printer chosen, and none for PDF File.
        let driver = driver(setup, &p.state().settings.destination);
        p.set_driver(driver);
        Drained {
            driver,
            refresh: p.take_refresh(),
            name: p.preset_name().to_string(),
            // Setup… opens the settings of the printer chosen.
            setup: if p.take_setup() && driver != DriverControls::None {
                p.json_fields().and_then(|f| f["printer"].as_str().map(str::to_string))
            } else {
                None
            },
            moves: p.take_moves(),
            events: p.take_preset_events(),
            ok: p.take_ok(),
            settings: settings(p.fields_mut()),
            sheet: p.sheet_index(),
            printer: printer_of(&p.state().settings.destination),
        }
    }) else {
        // Closed: its answer was acted on when the OK was held.
        let _ = dialogs.with(|h| h.take_by_id::<HostedPrint>(open.id));
        return false;
    };
    // The pump runs after the dialog draws its sheet. Hold that preview before any refresh.
    let shown = open.preview.as_ref().map(|(_, preview)| preview.clone());
    let shown_linked = open.preview_art.watches_links();
    let shown_ppd = open.ppd_stamp.clone();
    marked_preview::prepare_frame(ctx, open, &d.moves);
    for event in std::mem::take(&mut d.events) {
        apply_preset_event(app, dialogs, open, &mut d.settings, event);
    }
    // Another printer, or its driver's answer arriving: the Size list becomes the driver's paper sizes. A preset can
    // choose a size the list lacks, so the Size row is read after the preset events and the list is made again to
    // hold it.
    let mut media = on(dialogs, |p| p.fields().text("media").map(str::to_string)).flatten().unwrap_or_default();
    let printer_changed = d.printer != open.papers.0;
    let mut papers_changed = false;
    // The paper chosen from the previous list, read before the list is replaced.
    let chosen = on(dialogs, |p| printer_paper(p.fields(), &open.papers.1).cloned()).flatten();
    if printer_changed || open.papers_pending {
        let (papers, pending) = papers_of(app, open.mode, &d.printer, printer_changed);
        // The held answer still names a paper from the previous list. It keeps the key only where the Size row can.
        if let Some(answer) = &mut d.ok
            && let Some(paper) = printer_paper(&answer.fields, &open.papers.1)
            && (pending || same_paper(paper, &papers).is_none_or(|new| new.key != paper.key || upright_choice(new, &papers).is_none()))
        {
            answer.fields.set("width", paper.width);
            answer.fields.set("height", paper.height);
            answer.fields.set("media", Media::Custom.id());
        }
        // While the new printer's lookup runs, the Size list keeps the sizes before it, so the paper chosen keeps its
        // name and size until the driver answers.
        papers_changed = !pending;
        open.papers.0 = d.printer.clone();
        if !pending {
            open.papers.1 = papers;
        }
        open.papers_pending = pending;
    }
    if open.papers_pending {
        ctx.request_repaint();
    }
    // A paper the new printer doesn't list, or lists under the same keyword at another size, becomes a custom size of
    // the same Width and Height. One the new printer lists by the same name and size stays chosen, under the key the
    // new list has for it. One the new printer lists at the size of one of the dialog's own papers becomes that
    // paper, the choice the new list offers for it.
    if papers_changed
        && media.starts_with(PRINTER_PAPER)
        && let Some((id, s)) = on(dialogs, |p| {
            let fields = p.fields_mut();
            // The nearest size of that name, since a paper under the same key can be farther off than another.
            let new = match &chosen {
                Some(old) => same_paper(old, &open.papers.1),
                None => printer_paper(fields, &open.papers.1),
            };
            // A built-in paper takes its place only the same way up, since the built-in paper prints at its own size.
            if let Some(new) = new
                && let Some(id) = upright_choice(new, &open.papers.1)
            {
                if fields.text("media") == Some(id.as_str()) {
                    return None;
                }
                fields.set("media", id.as_str());
                return Some((id, settings(fields)));
            }
            if let Some(paper) = &chosen {
                fields.set("width", paper.width);
                fields.set("height", paper.height);
            }
            fields.set("media", Media::Custom.id());
            Some((Media::Custom.id().to_string(), settings(fields)))
        })
        .flatten()
    {
        media = id;
        d.settings = s;
    }
    let ppd_changed = load_ppd(app, dialogs, open, &mut d.settings);
    if let Some(id) = show_setup_sheet(ctx, dialogs, open, &mut d) {
        media = id;
    }
    // Another unit chosen beside Size: every length shows in it, with its own arrow step.
    let unit = on(dialogs, |p| p.fields().text(UNITS).and_then(Unit::named)).flatten().unwrap_or(open.unit);
    let row = row_columns(ctx.content_rect().width());
    let language = crate::i18n::current();
    let unit_changed = unit != open.unit;
    let row_changed = row != open.row;
    let language_changed = language != open.language;
    open.unit = unit;
    open.row = row;
    if papers_changed || ppd_changed || unit_changed || row_changed || language_changed || (!media.is_empty() && !open.media.contains(&media)) {
        let lists = Lists::of(app, &open.papers.1, &media, open.ppd.1.as_ref(), row);
        open.media = lists.media.iter().map(|(i, _)| i.clone()).collect();
        let units = crate::canvas::rulers::lengths(app, unit);
        let before = std::mem::replace(&mut open.language, language);
        let service = app.services.print.is_some();
        on(dialogs, |p| replace_sections(ctx, p, sections(&lists, units, unit), before, service));
        ctx.request_repaint();
    }
    let level2 = hold_level2(dialogs, open, &mut d.settings);
    browse_ppd(app, dialogs, open.id);
    // Width and Height hold the size of the paper that Size names, which is what prints.
    let papers = &open.papers.1;
    if let Some(s) = on(dialogs, |p| {
        let fields = p.fields_mut();
        let (width, height) = chosen_size(fields, papers)?;
        let size = (fields.number("width"), fields.number("height"));
        (size != (Some(width), Some(height))).then(|| {
            fields.set("width", width);
            fields.set("height", height);
            settings(fields)
        })
    })
    .flatten()
    {
        d.settings = s;
        // The rows were drawn before this pass, so the next frame shows the size.
        ctx.request_repaint();
    }
    if open.mode == PrintMode::Print {
        let same = serde_json::from_value::<PrintSettings>(d.settings.clone())
            .ok()
            .is_some_and(|s| app.session.print_preset_settings(&open.preset).is_some_and(|preset| same_settings(&preset, &s)));
        let held = same.then_some(open.preset.as_str());
        let presets = &app.session.prefs.print_presets;
        let listed = open.preset_rows.as_ref().is_some_and(|(lang, name, names)| {
            *lang == language && name.as_deref() == held && names.iter().map(String::as_str).eq(presets.iter().map(|p| p.name.as_str()))
        });
        if !listed {
            let names: Vec<_> = presets.iter().map(|p| p.name.clone()).collect();
            let held = held.map(str::to_owned);
            let rows: Vec<PresetRow<String>> = std::iter::once(PresetRow::item(DEFAULT_PRESET.to_string(), tl!(DEFAULT_PRESET), 0))
                .chain(names.iter().map(|name| PresetRow::item(name.clone(), name.clone(), 0)))
                .collect();
            on(dialogs, |p| p.set_presets(rows, held.clone(), vec![DEFAULT_PRESET.to_string()]));
            open.preset_rows = Some((language, held, names));
        }
    }
    if d.refresh {
        if open.discovery.is_none() {
            open.discovery = Some(discover(app));
        }
        announce(ctx, tl!("Finding printers. PDF File and Done are available."), Politeness::Polite);
    }
    if open.document.is_some_and(|document| app.session.active().is_none_or(|st| st.uid != document)) {
        let submitting = open.submission.take().is_some();
        open.drag_position = None;
        open.marks_warning = false;
        open.image_warning = false;
        let message = tl!("Return to the original drawing to print it");
        on(dialogs, |p| {
            p.set_sheet(None);
            p.set_message(Some(message.into()));
            if submitting || d.ok.is_some() {
                p.answer_ok(Err(message.into()));
            }
        });
        return true;
    }
    // The row was drawn this frame with the controls of the printer before: the next frame shows the new ones.
    if d.driver != open.driver {
        open.driver = d.driver;
        ctx.request_repaint();
    }
    let discovery_pending = open.discovery.is_some();
    if let Some(rx) = &open.discovery {
        let found = match rx.try_recv() {
            Ok(list) => Some(Some(list)),
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
            Err(mpsc::TryRecvError::Empty) => None,
        };
        if let Some(list) = found {
            open.discovery = None;
            let (tx, rx) = mpsc::channel();
            // A discovery that stopped without a list leaves the default printer and PDF File.
            // The receiver is held by the dialog below, so the send cannot fail.
            let _ = tx.send(list.unwrap_or_else(|| listed(Vec::new(), true)));
            on(dialogs, |p| {
                p.listen(rx);
                p.state_mut().poll(ctx);
                name_entries(&mut p.state_mut().printers);
                let selected = match &p.state().settings.destination {
                    Destination::Printer(name) if name.is_empty() => tl!(DEFAULT_PRINTER).to_string(),
                    Destination::Printer(name) => name.clone(),
                    _ => tl!(PDF_FILE).to_string(),
                };
                let message = crate::i18n::fmt(tl!("Printers are ready. Selected printer: {printer}."), &[("printer", &selected)]);
                announce(ctx, message, Politeness::Polite);
            });
        }
    }
    if open.listed != Some((d.printer.clone(), language, row)) {
        list_printer_options(app, dialogs, open, &d.printer);
        if open.options_pending.as_ref() == Some(&d.printer) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        } else {
            // The rows were drawn before this pass, so the next frame shows the listed options.
            ctx.request_repaint();
        }
    }
    if let Some(printer) = &d.setup {
        run_setup(app, ctx, open, printer, &d.printer);
    }
    let doc = app.session.active().map_or((0, 0), |s| (s.uid, s.revision));
    let submitting = d.ok.as_ref().is_some_and(|answer| matches!(answer.finish, PrintFinish::Print));
    let links_changed = check_preview_links(app, open, now);
    let changed = load_preview(app, open, &d.settings, d.printer == POSTSCRIPT_FILE, doc, now);
    if open.preview_art.watches_links() {
        ctx.request_repaint_after(LINK_RECHECK);
    }
    if links_changed && !submitting {
        announce(ctx, tl!("Print preview updated after linked artwork changed.").to_string(), Politeness::Polite);
    }
    let Some(current) = open.preview.as_ref().map(|(_, preview)| preview.clone()) else { return true };
    let pv = current.as_ref().as_ref().map(|(layout, _)| layout);
    announce_image_warning(ctx, open, pv.ok(), submitting);
    let tiling = serde_json::from_value::<PrintScaling>(d.settings["scaling"].clone()).is_ok_and(PrintScaling::tiles);
    if let (Ok(v), false) = (pv.as_ref(), tiling)
        && let Some(sheet) = v["sheets"].as_array().and_then(|s| s.get(d.sheet.min(s.len().saturating_sub(1))))
    {
        for delta in drags(std::mem::take(&mut d.moves)) {
            on(dialogs, |p| {
                move_placement(p.fields_mut(), sheet, delta);
                d.settings = settings_of(p);
            });
        }
    }
    let has_doc = app.session.active().is_some();
    let sheet = pv.as_ref().ok().and_then(|v| print_sheet(app, open, v, d.sheet, &d.settings));
    if sheet.is_none() {
        open.drag_position = None;
    }
    announce_marks_warning(ctx, open, sheet.is_some());
    check_images(app, ctx, open);
    let message = match &pv {
        _ if sheet.is_some() => None,
        _ if !has_doc => Some(tl!("Open a document to preview its pages")),
        Ok(_) => Some(tl!("Nothing to print")),
        Err(_) => Some(tl!("Can't print these settings: see the Summary")),
    };
    // The chosen printer's driver, from the verdict the dialog's printer list prefetched: Send as
    // PostScript is offered only where the driver reads it — or while it is already on, so a kept
    // setting can be turned off when the driver cannot be read.
    let send_as_postscript = d.settings["sendAsPostscript"].as_bool() == Some(true);
    let driver_postscript = send_as_postscript
        || on(dialogs, |p| p.state().settings.destination.clone()).is_some_and(|destination| match destination {
            Destination::Printer(name) if !is_file(&name) => {
                app.services.print.as_mut().and_then(|service| service.cached_postscript(Some(&name))).flatten() == Some(true)
            }
            _ => false,
        });
    on(dialogs, |p| {
        let pending = open.discovery.is_some() || p.state().discovering();
        p.set_sheet(sheet);
        discovery_valid(p, open.mode, pending);
        p.set_field("__discovery", pending.into());
        for (key, on) in postscript_companions(open.mode, &p.state().settings.destination, level2) {
            p.set_field(key, on.into());
        }
        p.set_field(DRIVER_POSTSCRIPT, driver_postscript.into());
        p.set_message(message.map(Into::into));
    });
    write_summary(ctx, dialogs, open, pv, &d.settings, has_doc, changed);
    let refreshed_ppd = ppd_changed || shown_ppd != open.ppd_stamp;
    let shown = if shown_linked || open.preview_art.watches_links() || refreshed_ppd { shown } else { Some(current.clone()) };
    finish_dialog(app, ctx, dialogs, open, d, (shown, current, links_changed), discovery_pending);
    true
}

/// Writes the Summary, the inks and the bitmap companions of the preview `pv` of `settings`, when the preview `changed`
/// or the Summary was written in another unit than that of the fields, or in another interface language.
fn write_summary(
    ctx: &egui::Context,
    dialogs: &WindowDialogs,
    open: &mut Open,
    pv: Result<&Value, &String>,
    settings: &Value,
    has_doc: bool,
    changed: bool,
) {
    let wanted = Some((open.unit, open.language));
    let outdated = open.summary_written != wanted;
    if !changed && !outdated {
        return;
    }
    if outdated {
        open.summary_written = wanted;
        // The dialog was drawn before this pass, so the next frame shows the new text.
        ctx.request_repaint();
    }
    let inks = pv.map_or(&open.refused_inks, |v| &v["documentInks"]).clone();
    let [pages, options, warnings] = summary_texts(pv, settings, &open.defaults, has_doc, open.unit);
    on(dialogs, |p| {
        p.set_field("__summary.pages", pages.into());
        p.set_field("__summary.options", options.into());
        p.set_field("__summary.warnings", warnings.into());
        p.set_field("__inks", FieldValue::Json(inks));
        for (key, on) in bitmap_companions(settings) {
            p.set_field(key, on.into());
        }
    });
}

fn finish_dialog(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    dialogs: &WindowDialogs,
    open: &mut Open,
    d: Drained,
    (shown, current, links_changed): (Option<ShownPreview>, ShownPreview, bool),
    discovery_pending: bool,
) {
    let reply = |result: Result<(), String>| {
        on(dialogs, |p| p.answer_ok(result.map_err(|e| crate::i18n::message(crate::i18n::current(), &e).into())));
    };
    let review = || tl!("Review the updated preview before printing.").to_string();
    let linked = || tl!("Linked artwork changed. Review the updated preview before printing.").to_string();
    let live = |open: &Open| {
        let (stamp, _) = open.preview.as_ref().filter(|(stamp, _)| stamp.settings == d.settings)?;
        on(dialogs, |p| submission(app, open, current.clone(), stamp.settings.clone(), &p.state().settings.destination, p.fields())).flatten()
    };
    let approved = if let Some(pending) = open.submission.take() {
        if links_changed {
            return reply(Err(linked()));
        }
        if live(open).as_ref() != Some(&pending.submission) {
            return reply(Err(review()));
        }
        match pending.changed.try_recv() {
            Ok(false) if !open.preview_art.invalidate_changed_links(app.session.active()) => pending.submission,
            Ok(_) => {
                open.preview_art.clear();
                clear_preview(open);
                ctx.request_repaint();
                return reply(Err(linked()));
            }
            Err(mpsc::TryRecvError::Empty) => {
                open.submission = Some(pending);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => return reply(Err(tl!("Could not verify linked artwork. Try Print again.").into())),
        }
    } else {
        let Some(answer) = d.ok else { return };
        let mut fields = answer.fields;
        normalize_ppd(&mut fields, open.ppd.1.as_ref());
        let settings = settings_with_paper(&fields, &open.papers.1);
        if open.mode == PrintMode::PresetEditor {
            return reply(save_preset(app, open, &d.name, with_dropped_cleared(app, open, settings)));
        }
        if !matches!(answer.finish, PrintFinish::Print) {
            let settings = with_dropped_cleared(app, open, settings);
            // A cache leaves the images that nothing has tried to decode alone. With one of its own, a
            // refused check keeps the images that the dialog's preview still has to check.
            let result = preview_with_art(&app.session, &json!({ "settings": settings }), &mut PreviewArtCache::default())
                .map_err(|e| e.to_string())
                .and_then(|_| app.run("print.setup", json!({ "settings": settings })).map(|_| ()));
            return reply(result);
        }
        if discovery_pending && matches!(&answer.settings.destination, Destination::Printer(name) if !is_file(name)) {
            on(dialogs, HostedPrint::release_ok);
            return;
        }
        if links_changed {
            return reply(Err(linked()));
        }
        let Some(shown) = shown else { return reply(Err(review())) };
        let Some(request) = submission(app, open, shown, settings, &answer.settings.destination, &fields) else {
            return reply(Err(tl!("Can't print these settings: see the Summary").into()));
        };
        if live(open).as_ref() != Some(&request) {
            return reply(Err(review()));
        }
        if let Some(check) = open.preview_art.submission_link_check() {
            let (tx, changed) = mpsc::channel();
            let repaint = ctx.clone();
            app.jobs().spawn(
                "print-link-check",
                Box::new(move || {
                    let _ = tx.send(check());
                    repaint.request_repaint();
                }),
            );
            open.submission = Some(SubmissionCheck { submission: request, changed });
            announce(ctx, tl!("Checking linked artwork before printing.").to_string(), Politeness::Polite);
            return;
        }
        request
    };
    if !open.ppd.0.is_empty() {
        // The regular poll may still hold a digest from before a same-metadata rewrite.
        let mut watch = crate::print::PpdWatch::default();
        let current_ppd = watch.stamp(&open.ppd.0);
        let preview_ppd = open.preview.as_ref().and_then(|(stamp, _)| stamp.ppd.as_ref());
        if current_ppd.as_ref() != preview_ppd || !current_ppd.as_ref().is_some_and(crate::print::PpdStamp::was_read) {
            open.ppd_watch = watch;
            clear_preview(open);
            ctx.request_repaint();
            return reply(Err(review()));
        }
    }
    reply(accept(app, open, approved));
}

fn marks_warning() -> &'static str {
    tl!("Printer marks are temporarily unavailable in the preview.")
}

/// Announced when the preview starts warning that an image can't be decoded.
fn image_warning() -> &'static str {
    tl!("An image can't be decoded and won't print.")
}

fn announce_marks_warning(ctx: &egui::Context, open: &mut Open, shows_sheet: bool) {
    let visible = shows_sheet && marked_preview::failed(open);
    if visible != std::mem::replace(&mut open.marks_warning, visible) {
        // The pump runs after the sheet has painted.
        ctx.request_repaint();
        if visible {
            announce(ctx, marks_warning(), Politeness::Polite);
        }
    }
}

/// Announce the image warning once when it appears. While Print is `submitting`, a new warning waits for the
/// next pass: Print can be refused, and the dialog then stays open.
fn announce_image_warning(ctx: &egui::Context, open: &mut Open, preview: Option<&Value>, submitting: bool) {
    let visible = preview
        .and_then(|v| v["warnings"].as_array())
        .is_some_and(|warnings| warnings.iter().any(|w| w.as_str() == Some(vectorcraft_engine::cmd::rasterfx::UNDECODED)));
    if visible && submitting && !open.image_warning {
        ctx.request_repaint();
        return;
    }
    if visible != std::mem::replace(&mut open.image_warning, visible) && visible {
        announce(ctx, image_warning(), Politeness::Polite);
    }
}

/// Resolve the Size and language level from the PPD for both live fields and held answers.
fn normalize_ppd(fields: &mut DialogFields, ppd: Option<&Result<Value, String>>) {
    local_ppd(fields, !cfg!(target_arch = "wasm32"));
    let Some(Ok(info)) = ppd else { return };
    let sizes = info["pageSizes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let size = fields.text("ppd.pageSize").unwrap_or_default();
    let exact = sizes.iter().find_map(|s| s["name"].as_str().filter(|name| *name == size.trim()));
    let selected = exact
        .or_else(|| sizes.iter().find_map(|s| s["name"].as_str().filter(|name| name.eq_ignore_ascii_case(size.trim()))))
        .or_else(|| info["defaultPageSize"].as_str())
        .unwrap_or_default();
    fields.set("ppd.pageSize", selected);
    if info["languageLevel"].as_u64().is_some_and(|l| l < 3) {
        fields.set("graphics.postscript", PostScriptLevel::Two.id());
    }
}

/// Poll linked-file metadata between submission checks of the prepared artwork's contents.
const LINK_RECHECK: std::time::Duration = std::time::Duration::from_secs(1);

fn check_preview_links(app: &VectorcraftApp, open: &mut Open, now: crate::print::PpdInstant) -> bool {
    if open.links_checked.is_some_and(|at| now.saturating_duration_since(at) < LINK_RECHECK) {
        return false;
    }
    open.links_checked = Some(now);
    let changed = open.preview_art.invalidate_changed_links(app.session.active());
    if changed {
        clear_preview(open);
    }
    changed
}

fn clear_preview(open: &mut Open) {
    open.preview = None;
    clear_preview_textures(open);
}

fn clear_preview_textures(open: &mut Open) {
    open.art = None;
    open.marked = None;
}

/// Cache the preview for the selected output and retry failed PPD reads independently of metadata.
fn load_preview(
    app: &mut VectorcraftApp,
    open: &mut Open,
    settings: &Value,
    postscript: bool,
    doc: (u64, u64),
    now: crate::print::PpdInstant,
) -> bool {
    let trim = trim_key();
    check_preview_links(app, open, now);
    app.session.poll_fonts();
    let state = app.session.active();
    let stamp = Stamp {
        settings: settings.clone(),
        postscript,
        document: doc,
        ppd: open.ppd_stamp.clone(),
        path: state.and_then(|state| state.path.clone()),
        links_from: state.and_then(|state| state.links_from.clone()),
        trim,
        fonts: app.session.fonts_not_laid_out_in(),
    };
    let has_ppd = settings["ppd"]["path"].as_str().is_some_and(|path| !path.trim().is_empty());
    let changed = open.preview.as_ref().is_none_or(|(s, _)| *s != stamp)
        || (has_ppd && crate::print::ppd_retry_due(open.preview_failed, now))
        || open.preview_art.found_undecodable();
    if changed {
        let format = if postscript { "postscript" } else { "pdf" };
        // The prepared preview is what prints, so a driver option the dialog took back is cleared in it too.
        let params = json!({ "settings": with_dropped_cleared(app, open, settings.clone()), "format": format });
        let art = &mut open.preview_art;
        let (result, refused_inks) = app.session.with_layout_now(|session| {
            let result = with_trim_inner_lobes(trim & 1 != 0, || preview_with_art(session, &params, art)).map_err(|e| e.to_string());
            let refused_inks = match &result {
                Ok(_) => Value::Null,
                Err(_) => with_trim_inner_lobes(trim & 1 != 0, || document_inks(session, &params, art)).unwrap_or_default(),
            };
            (result, refused_inks)
        });
        let previous_art = open.preview.as_ref().and_then(|(_, p)| p.as_ref().as_ref().ok()).map(|(_, art)| art);
        if !previous_art.zip(result.as_ref().ok()).is_some_and(|(previous, (_, art))| Arc::ptr_eq(&previous.doc, &art.doc)) {
            clear_preview_textures(open);
        }
        open.refused_inks = refused_inks;
        open.preview_failed = (has_ppd && result.is_err()).then_some(now);
        open.preview = Some((stamp, Arc::new(result)));
    }
    changed
}

/// Decode the images that print and that drawing the sheet left untried on a background job. The
/// next pass makes the preview again when one of them can't be decoded, so that the Summary says so.
/// Retry images whose results are still unknown after a delay.
fn check_images(app: &VectorcraftApp, ctx: &egui::Context, open: &mut Open) {
    if open.preview_art.found_undecodable() {
        ctx.request_repaint();
    } else if let Some(check) = open.preview_art.start_image_check(ctx.input(|i| i.time)) {
        let repaint = ctx.clone();
        app.jobs().spawn(
            "print-image-check",
            Box::new(move || {
                check();
                repaint.request_repaint();
            }),
        );
    } else if open.preview_art.needs_image_check() {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(IMAGE_CHECK_RETRY));
    }
}

/// Refresh external PPD metadata and normalize fields even when its path is unchanged.
fn load_ppd(app: &mut VectorcraftApp, dialogs: &WindowDialogs, open: &mut Open, settings: &mut Value) -> bool {
    let path = settings["ppd"]["path"].as_str().unwrap_or_default().trim().to_string();
    let stamp = open.ppd_watch.stamp(&path);
    let now = crate::print::PpdInstant::now();
    let refresh = path != open.ppd.0 || stamp != open.ppd_stamp || crate::print::ppd_retry_due(open.ppd_failed, now);
    let mut changed = false;
    if refresh {
        let ppd = ppd_of(app, &path);
        changed = path != open.ppd.0 || ppd != open.ppd.1;
        open.ppd_failed = ppd.as_ref().is_some_and(Result::is_err).then_some(now);
        open.ppd = (path, ppd);
        open.ppd_stamp = stamp;
        if changed {
            open.preview = None;
        }
    }
    if !open.ppd.0.is_empty()
        && let Some(ctx) = &app.ui_ctx
    {
        ctx.request_repaint_after(crate::print::PPD_RETRY);
    }
    if let Some(s) = on(dialogs, |p| {
        normalize_ppd(p.fields_mut(), open.ppd.1.as_ref());
        self::settings(p.fields_mut())
    }) {
        *settings = s;
    }
    changed
}

/// A PPD below Level 3 holds the language level at 2 in the dialog and in `settings`. Whether the PPD is one.
fn hold_level2(dialogs: &WindowDialogs, open: &Open, settings: &mut Value) -> bool {
    let level2 = matches!(&open.ppd.1, Some(Ok(info)) if info["languageLevel"].as_u64().is_some_and(|l| l < 3));
    if level2
        && settings["graphics"]["postscript"].as_str() != Some(PostScriptLevel::Two.id())
        && let Some(s) = on(dialogs, |p| {
            p.fields_mut().set("graphics.postscript", PostScriptLevel::Two.id());
            self::settings(p.fields_mut())
        })
    {
        *settings = s;
    }
    level2
}

/// Browse on the PPD row: a `.ppd` file, which goes back into the row of the dialog `id`.
fn browse_ppd(app: &mut VectorcraftApp, dialogs: &WindowDialogs, id: DialogId) {
    let Some(request) = on(dialogs, |p| p.requests_mut().take_path()).flatten() else { return };
    let pick = PickRequest::open("ppd").filter(tl!("PostScript Printer Descriptions"), &["ppd"]);
    file_asks::ask(app, pick, Owner::Free, move |app, picked| {
        if let (Some(path), Some(dialogs)) = (picked.first_path(), app.dialogs()) {
            dialogs.with(|h| {
                if let Some(p) = h.get_mut_by_id::<HostedPrint>(id) {
                    p.requests_mut().answer_path(request.key, path);
                }
            });
        }
        Ok(Value::Null)
    });
}

/// The driver options `offered` as the Printer Options section lists them. An option that the driver repeats is listed
/// once, as its first entry gives it. Options that share a name also show their key. A name stands beside its field, where
/// a long one wraps, so it is never cut. Choices of one option that look the same in a row of `row` columns also show
/// their keyword.
fn listed_options(offered: &[PrinterOption], row: usize) -> Vec<Value> {
    let mut keys = std::collections::HashSet::new();
    let mut listed: Vec<PrinterOption> = offered.iter().filter(|o| keys.insert(o.key.as_str())).cloned().collect();
    let mut names: Vec<(String, String)> = listed.iter().map(|o| (o.key.clone(), o.label.clone())).collect();
    tell_apart(&mut names, usize::MAX, |key| Some(key.to_string()));
    for (option, (_, name)) in listed.iter_mut().zip(names) {
        option.label = name;
        // The first choice, empty, leaves the option to the printer again (not sent with the job). An option
        // with an empty choice of its own, such as macOS's Auto Select tray, already has it.
        if option.choices.iter().all(|(choice, _)| !choice.is_empty()) {
            option.choices.insert(0, (String::new(), tl!("Printer Default").to_string()));
        }
        tell_apart(&mut option.choices, row, |choice| (!choice.is_empty()).then(|| choice.to_string()));
    }
    listed.iter().map(crate::print::option_json).collect()
}

/// List the driver options of `printer` ("" for PDF File: none) in the Printer Options section. The choices are checked
/// against them ([`take_back_choices`]) unless the section already lists the options of `printer`, as it does when only the
/// width of the window or the interface language is another.
fn list_printer_options(app: &mut VectorcraftApp, dialogs: &WindowDialogs, open: &mut Open, printer: &str) {
    let offered = match (printer.is_empty() || printer == PDF_FILE, open.offered.get(printer)) {
        (true, _) => Vec::new(),
        (false, Some(known)) => known.clone(),
        (false, None) => {
            let fresh = open.options_pending.as_deref() != Some(printer);
            let read = app.services.print.as_mut().map(|s| s.poll_printer_options(printer, fresh));
            let read = match read {
                Some(crate::print::PrinterLookup::Pending) => {
                    if fresh {
                        open.listed = None;
                        open.options_pending = Some(printer.to_string());
                        on(dialogs, |p| p.set_field(OFFERED, FieldValue::Json(json!({"printer": printer, "pending": true}))));
                    }
                    return;
                }
                Some(crate::print::PrinterLookup::Ready(options)) => options,
                None => Vec::new(),
            };
            open.offered.insert(printer.to_string(), read.clone());
            read
        }
    };
    open.options_pending = None;
    let checked = open.listed.as_ref().is_some_and(|(listed, ..)| listed == printer);
    open.listed = Some((printer.to_string(), crate::i18n::current(), open.row));
    let list = listed_options(&offered, open.row);
    on(dialogs, |p| {
        if !checked {
            take_back_choices(p.fields_mut(), &offered);
        }
        p.set_field(OFFERED, FieldValue::Json(json!({ "printer": printer, "options": list })));
    });
}

/// Takes back the choices of `fields` that the options `offered` don't have. A choice for an option that is not in
/// `offered` stays, for the printer it was made for (a preset's).
fn take_back_choices(fields: &mut DialogFields, offered: &[PrinterOption]) {
    let mut chosen = match fields.get(PRINTER_OPTIONS) {
        Some(FieldValue::Json(Value::Object(m))) => m.clone(),
        _ => Map::new(),
    };
    chosen.retain(|key, value| {
        offered.iter().find(|o| o.key == *key).is_none_or(|o| value.as_str().is_some_and(|v| v.is_empty() || o.choices.iter().any(|(c, _)| c == v)))
    });
    fields.set(PRINTER_OPTIONS, FieldValue::Json(Value::Object(chosen)));
}

/// The Printer Options section: a choice per driver option of the chosen printer (the pump lists them in
/// `__printerOptions`), under the driver's groups, each on the printer's own choice until another is picked.
fn printer_options_rows(ui: &mut egui::Ui, fields: &mut DialogFields, _: &mut craft::ui::patterns::form_dialogs::CustomContext) -> egui::Response {
    let listed = match fields.get(OFFERED) {
        Some(FieldValue::Json(v)) => v.clone(),
        _ => Value::Null,
    };
    let options = listed["options"].as_array().cloned().unwrap_or_default();
    if options.is_empty() {
        let text = if listed["pending"].as_bool() == Some(true) {
            tl!("Reading printer options…")
        } else if listed["printer"].as_str().is_none_or(str::is_empty) {
            tl!("Choose a printer to see its own options, such as the paper tray and the media type.")
        } else {
            tl!("This printer lists no options of its own here. Printer options are read from the printer's driver on macOS and Linux.")
        };
        return Text::new(text).shade(Shade::Muted).show(ui);
    }
    let mut chosen = match fields.get(PRINTER_OPTIONS) {
        Some(FieldValue::Json(Value::Object(m))) => m.clone(),
        _ => Map::new(),
    };
    let before = chosen.clone();
    // A full-width custom row is drawn in the form's `Row` (left to right): a `Stack` puts the options one under another.
    let response = Stack::new()
        .show(ui, |ui, _| {
            let mut group = "";
            for option in &options {
                let (Some(key), Some(label)) = (option["key"].as_str(), option["label"].as_str()) else { continue };
                let g = option["group"].as_str().unwrap_or_default();
                if g != group && !g.is_empty() {
                    Text::new(g.to_string()).shade(Shade::Muted).show(ui);
                }
                group = g;
                let choices = option["choices"].as_array().map(Vec::as_slice).unwrap_or_default();
                let entries: Vec<Entry<String>> =
                    choices.iter().filter_map(|c| Some(Entry::new(c["choice"].as_str()?.to_string(), c["label"].as_str()?.to_string()))).collect();
                let current = chosen.get(key).and_then(Value::as_str).or(option["default"].as_str()).unwrap_or_default().to_string();
                let picked = Field::new(label.to_string())
                    .show(ui, |ui, _| {
                        Select::new(label.to_string(), Bind::given(current.clone()), &entries)
                            .id_salt(("printer-option", key))
                            .show(ui)
                            .events
                            .committed()
                            .cloned()
                    })
                    .inner
                    .flatten();
                if let Some(choice) = picked {
                    chosen.insert(key.to_string(), json!(choice));
                }
            }
        })
        .output;
    if chosen != before {
        fields.set(PRINTER_OPTIONS, FieldValue::Json(Value::Object(chosen)));
    }
    response
}

/// A preset the Print Preset row picked or named.
fn apply_preset_event(app: &mut VectorcraftApp, dialogs: &WindowDialogs, open: &mut Open, settings: &mut Value, event: NamedPresetEvent<String>) {
    match event {
        NamedPresetEvent::Apply(key) => {
            let loaded =
                app.session.print_preset_settings(&key).ok_or_else(|| format!("no print preset named `{key}`")).and_then(|set| fields_of(&set));
            match loaded {
                Ok(new) => {
                    if let Some(s) = on(dialogs, |p| {
                        for (k, v) in new.iter() {
                            p.fields_mut().set(k.to_string(), v.clone());
                        }
                        settings_of(p)
                    }) {
                        *settings = s;
                    }
                    open.preset = key;
                    // Its printer options are checked against the printer's again, as a changed printer's are.
                    open.listed = None;
                }
                Err(e) => app.status(e),
            }
        }
        NamedPresetEvent::Create { name, .. } => {
            // A printer's paper chosen this pass is saved at its size, which the dialog shows once the pump has run.
            let saved = on(dialogs, |p| settings_with_paper(p.fields(), &open.papers.1)).unwrap_or_else(|| settings.clone());
            match app.run("print.presets.save", json!({ "name": name, "preset": DEFAULT_PRESET, "settings": saved })) {
                Ok(r) => open.preset = r["name"].as_str().unwrap_or(&name).to_string(),
                Err(e) => app.status(e),
            }
        }
        // Rename and Delete are the Print Presets dialog's.
        _ => {}
    }
}

fn settings_of(p: &mut HostedPrint) -> Value {
    settings(p.fields_mut())
}

/// The committed moves of the preview's art, each as the paper points it moved by; a click that moved nothing is none.
fn drags(moves: EditEvents<egui::Pos2>) -> Vec<(f64, f64)> {
    moves
        .into_iter()
        // PLAN: assumed `EditEvents: IntoIterator`; a gesture folded into one `Set` is not matched here.
        .filter_map(|e| match e {
            EditEvent::Commit { before: Mixed::Same(from), after, .. } => Some((f64::from(after.x - from.x), f64::from(after.y - from.y))),
            _ => None,
        })
        .filter(|d| *d != (0.0, 0.0))
        .collect()
}

fn sends_direct_pdf(fields: &DialogFields) -> bool {
    fields.bool("directPdf").unwrap_or(false)
}

fn applies_job_paper(app: &VectorcraftApp, printer: &str, fields: &DialogFields) -> bool {
    !is_file(printer) && !sends_direct_pdf(fields) && app.services.print.as_ref().is_some_and(|s| s.applies_paper())
}

fn submission(
    app: &VectorcraftApp,
    open: &Open,
    preview: ShownPreview,
    settings: Value,
    destination: &Destination,
    fields: &DialogFields,
) -> Option<Submission> {
    let printer = match destination {
        Destination::Printer(name) => name.clone(),
        _ => PDF_FILE.to_owned(),
    };
    let (layout, _) = preview.as_ref().as_ref().ok()?;
    let paper = applies_job_paper(app, &printer, fields).then(|| job_paper(fields, layout, &open.papers.1)).flatten().map(str::to_owned);
    Some(Submission { preview, settings, printer, direct_pdf: sends_direct_pdf(fields), paper })
}

/// Keep the confirmed settings and submit the prepared artwork used by the preview.
fn accept(app: &mut VectorcraftApp, open: &Open, submission: Submission) -> Result<(), String> {
    let Submission { preview, settings, printer, direct_pdf, paper } = submission;
    let preview = preview.as_ref().as_ref().map_err(Clone::clone)?;
    let to_file = is_file(&printer);
    if !to_file && !direct_pdf && app.services.print.as_ref().is_some_and(|s| s.applies_paper()) && (open.papers_pending || open.papers.0 != printer)
    {
        return Err("The printer's paper sizes are still loading; try Print again in a moment.".into());
    }
    if !to_file && open.options_pending.as_deref() == Some(printer.as_str()) {
        return Err("The printer's options are still loading; try Print again in a moment.".into());
    }
    let settings = with_dropped_cleared(app, open, settings);
    app.run("print.setup", json!({ "settings": settings }))?;
    let mut job = json!({ "settings": settings, "printer": if to_file { "" } else { &printer }, "toFile": to_file, "directPdf": direct_pdf });
    if printer == POSTSCRIPT_FILE {
        job["format"] = json!("postscript");
    }
    if let Some(paper) = paper {
        job["paper"] = json!(paper);
    }
    crate::print::run_with_preview(app, &job, Some(preview)).map(|_| ())
}

/// `settings` with an empty choice for each driver option the kept settings (the document's, or the preset's being
/// edited) name and `settings` leaves out. The settings go over the kept ones key by key, so a driver option the dialog
/// took back would come back from them: the empty choice leaves it to the printer. A Width or Height of the document's
/// that can't be read is replaced too ([`replace_unreadable_size`]).
fn with_dropped_cleared(app: &VectorcraftApp, open: &Open, mut settings: Value) -> Value {
    let saved: Vec<String> = match open.mode {
        PrintMode::PresetEditor if open.editing.is_empty() => vec![],
        PrintMode::PresetEditor => {
            app.session.print_preset_settings(&open.editing).map(|s| s.printer_options.into_keys().collect()).unwrap_or_default()
        }
        _ => app
            .session
            .active()
            .and_then(|d| d.doc.print_setup.as_ref())
            .and_then(|s| s.get(PRINTER_OPTIONS))
            .and_then(Value::as_object)
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default(),
    };
    clear_dropped(&mut settings, saved);
    // The preset editor's preview goes over the document's settings as well.
    if let Some(saved) = app.session.active().and_then(|d| d.doc.print_setup.as_ref()) {
        replace_unreadable_size(&mut settings, saved, &app.session.default_print_settings());
    }
    settings
}

/// Gives `settings` the Width or Height of `default` for one it leaves out that is not a number in `saved`, the
/// document's settings: they go over those, which would be refused.
fn replace_unreadable_size(settings: &mut Value, saved: &Value, default: &PrintSettings) {
    for (key, side) in [("width", default.width), ("height", default.height)] {
        if settings.get(key).is_none() && saved.get(key).is_some_and(|v| !v.is_number()) {
            settings[key] = json!(side);
        }
    }
}

/// Gives each driver option in `saved` that `settings` leaves out an empty choice.
fn clear_dropped(settings: &mut Value, saved: Vec<String>) {
    let Some(out) = settings.as_object_mut() else { return };
    for key in saved {
        if let Some(chosen) = out.entry(PRINTER_OPTIONS).or_insert_with(|| json!({})).as_object_mut() {
            chosen.entry(key).or_insert_with(|| json!(""));
        }
    }
}

/// Save Preset (the preset editor's OK): `print.presets.save`, then back to Edit → Print Presets on it.
fn save_preset(app: &mut VectorcraftApp, open: &Open, name: &str, settings: Value) -> Result<(), String> {
    if let Some(why) = refusal(&taken_names(app), &open.editing, name) {
        return Err(why);
    }
    let p = if open.editing.is_empty() {
        json!({ "name": name, "preset": DEFAULT_PRESET, "settings": settings })
    } else {
        json!({ "name": open.editing, "newName": name, "settings": settings })
    };
    let r = app.run("print.presets.save", p)?;
    super::print_presets::open(app, r["name"].as_str())
}

/// A `[x0, y0, x1, y1]` array as a rectangle.
fn rect_of(v: &Value) -> Option<DRect> {
    let n = |i: usize| v.get(i).and_then(Value::as_f64);
    Some(DRect::new(n(0)?, n(1)?, n(2)?, n(3)?))
}

fn egui_rect(r: &DRect) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(r.x0 as f32, r.y0 as f32), egui::pos2(r.x1 as f32, r.y1 as f32))
}

/// Lay out the preview texture before applying the sheet's placement.
fn sheet_art(sheet: &Value, area: DRect) -> Option<(egui::Rect, PixelOrder, Option<CopyGrid>)> {
    let coeffs: Vec<f64> = sheet["transform"].as_array()?.iter().filter_map(Value::as_f64).collect();
    let [a, b, c, d, e, f] = <[f64; 6]>::try_from(coeffs).ok()?;
    let art = Affine::new([a, b, c, d, 0.0, 0.0]).transform_rect_bbox(area);
    let copies: Vec<_> =
        sheet["copyOffsets"].as_array().into_iter().flatten().filter_map(|v| Some(Vec2::new(v.get(0)?.as_f64()?, v.get(1)?.as_f64()?))).collect();
    let placement = Vec2::new(e, f);
    let order = PixelOrder::from_transform(a, b, c, d);
    Some(match CopyGrid::new(art, &copies) {
        Some((image, grid)) => (egui_rect(&(image + (placement + art.origin().to_vec2()))), order, Some(grid)),
        None => (egui_rect(&(art + placement)), order, None),
    })
}

/// The sheet the preview shows: sheet `index` (clamped to the pages there are) of the `print.preview` reply `pv`.
fn print_sheet(app: &mut VectorcraftApp, open: &mut Open, pv: &Value, index: usize, settings: &Value) -> Option<PrintSheet> {
    let sheets = pv["sheets"].as_array()?;
    let index = index.min(sheets.len().checked_sub(1)?);
    let sheet = sheets.get(index)?;
    let paper = egui::vec2(sheet["width"].as_f64().unwrap_or(0.0) as f32, sheet["height"].as_f64().unwrap_or(0.0) as f32);
    if !(paper.x.is_finite() && paper.y.is_finite() && paper.x > 0.0 && paper.y > 0.0) {
        return None;
    }
    let area = rect_of(&sheet["area"])?;
    let (image, order, grid) = sheet_art(sheet, area)?;
    let layers = serde_json::from_value::<PrintLayers>(settings["printLayers"].clone()).unwrap_or(PrintLayers::VisiblePrintable);
    // A separation's sheet shows its ink's plate, separated with the settings the preview was made for.
    let plate = match sheet["ink"].as_str() {
        Some(ink) => Some((serde_json::from_value::<PrintSettings>(pv["settings"].clone()).ok()?, ink)),
        None => None,
    };
    // In-RIP Separations print a page without a plate and don't use the Overprints option.
    let simulate = plate.is_none()
        && !separates(pv["settings"]["output"]["mode"].as_str())
        && pv["settings"]["advanced"]["overprints"].as_str() == Some(PrintOverprints::Simulate.id());
    // With copies per sheet, `copies` holds each copy's artboard on the page.
    let copies: Vec<egui::Rect> =
        sheet["copies"].as_array().map(|a| a.iter().filter_map(rect_of).map(|r| egui_rect(&r)).collect()).unwrap_or_default();
    let outlines = if copies.is_empty() { rect_of(&sheet["trim"]).map(|r| egui_rect(&r)).into_iter().collect() } else { copies };
    let mut what = vec![];
    match sheet["artboard"].as_u64() {
        Some(a) => what.push(crate::i18n::fmt(tl!("Artboard {number}"), &[("number", &(a + 1).to_string())])),
        None => what.push(tl!("All the art").into()),
    }
    if let Some(tile) = sheet["tile"].as_u64() {
        what.push(crate::i18n::fmt(tl!("tile {number}"), &[("number", &tile.to_string())]));
    }
    if let Some(ink) = sheet["ink"].as_str() {
        what.push(ink.to_string());
    }
    let key = art_key(app.session.active()?, layers, area, plate.as_ref(), simulate, (order, grid.clone()))?;
    let (image, texture) =
        marked_preview::picture(app, open, &pv["layout"], (index, paper), (image, grid.as_ref(), Some(&key)), crate::print::PpdInstant::now, |doc| {
            order.apply(art_image(doc, layers, area, plate.as_ref().map(|(set, ink)| (set, *ink)), simulate))
        })
        .map(|marked| marked.sheet_image())
        .or_else(|| art_texture(app, open, area, plate, key).map(|texture| (image, texture)))?;
    let unit = open.unit;
    let scale = sheet["scale"].as_array().map(|s| s.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).unwrap_or_default();
    let scale = match scale.as_slice() {
        [w, h] if (w - h).abs() < 1e-6 => format!("{}%", round2(*w)),
        [w, h] => format!("{}% × {}%", round2(*w), round2(*h)),
        _ => String::new(),
    };
    let size = format!("{} × {}", unit.number(f64::from(paper.x)), unit.format(f64::from(paper.y)));
    let mut readout = format!("{}\n{size} · {scale}", what.join(" · "));
    if marked_preview::failed(open) {
        readout.push('\n');
        readout.push_str(marks_warning());
    }
    let mut out = PrintSheet::new(paper, image, egui::load::SizedTexture::new(texture.id(), texture.size_vec2()), readout.into())
        .count(sheets.len())
        .outlines(outlines);
    // The imageable area inside the device's margin, or the PPD's, when it is inside the page.
    if let Some(im) = rect_of(&sheet["imageable"]).map(|r| egui_rect(&r))
        && (im.min.to_vec2().length() > 0.5 || (paper - im.max.to_vec2()).length() > 0.5)
    {
        out = out.printable(im);
    }
    Some(out)
}

/// Move the placement so the art of `sheet` moves `(dx, dy)` points on the page: the move turned
/// back onto the paper (the page may be turned or mirrored), at the art's scale.
pub(super) fn move_placement(fields: &mut DialogFields, sheet: &Value, (dx, dy): (f64, f64)) {
    let n = |k: &str, i: usize| sheet[k].get(i).and_then(Value::as_f64);
    let (Some(a), Some(b), Some(c), Some(e)) = (n("transform", 0), n("transform", 1), n("transform", 2), n("transform", 3)) else { return };
    let (Some(sx), Some(sy)) = (n("scale", 0), n("scale", 1)) else { return };
    let (sx, sy) = (sx / 100.0, sy / 100.0);
    if !(sx > 0.0 && sy > 0.0) {
        return;
    }
    // The transform's linear part is the page's turn times the scale, and the turn's inverse is
    // its transpose: the columns over the scale.
    let (px, py) = ((a * dx + b * dy) / sx, (c * dx + e * dy) / sy);
    let num = |fields: &DialogFields, k: &str| fields.number(k).unwrap_or(0.0);
    if fields.bool(PLACED) == Some(true) {
        // Pages the Print Tiling tool placed: their corner moves the other way over the art.
        let x = num(fields, "tileOrigin.x") - px / sx;
        let y = num(fields, "tileOrigin.y") - py / sy;
        fields.set("tileOrigin.x", round2(x));
        fields.set("tileOrigin.y", round2(y));
        return;
    }
    let x = num(fields, "placement.x") + px;
    let y = num(fields, "placement.y") + py;
    fields.set("placement.x", round2(x));
    fields.set("placement.y", round2(y));
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Pixel inputs shared by the marked preview and its plain artwork fallback.
fn art_key(
    st: &vectorcraft_engine::DocState,
    layers: PrintLayers,
    area: DRect,
    plate: Option<&(PrintSettings, &str)>,
    simulate: bool,
    (order, copies): (PixelOrder, Option<CopyGrid>),
) -> Option<ArtKey> {
    // A plate also changes with the output and color settings it is separated with.
    let separated = match &plate {
        Some((set, ink)) => Some(serde_json::to_string(&(ink, &set.output, &set.color)).ok()?),
        None => None,
    };
    let area = [area.x0, area.y0, area.x1, area.y1].map(f64::to_bits);
    Some((st.uid, st.revision, layers, area, ART_PX as u32, separated, simulate, order, copies, trim_key()))
}

/// The document that the pictures of sheets show: the art that the preview prepared, else that of `st`
/// without the temporary layer of symbol or opacity mask editing, which does not print.
fn printed_art<'a>(open: &'a Open, st: &'a vectorcraft_engine::DocState) -> Cow<'a, vectorcraft_doc::Document> {
    let prepared = open.preview.as_ref().and_then(|(_, preview)| preview.as_ref().as_ref().ok());
    prepared.map_or_else(|| st.doc.without_edit_modes(), |(_, art)| Cow::Borrowed(art.doc.as_ref()))
}

/// The art of `area` as it prints ([`art_image`]); kept until its pixel inputs change.
fn art_texture(app: &VectorcraftApp, open: &mut Open, area: DRect, plate: Option<(PrintSettings, &str)>, key: ArtKey) -> Option<egui::TextureHandle> {
    let st = app.session.active()?;
    if let Some((k, tex)) = &open.art
        && *k == key
    {
        return Some(tex.clone());
    }
    let (_, _, layers, _, _, _, simulate, order, copies, trim) = &key;
    let plate = plate.as_ref().map(|(set, ink)| (set, *ink));
    let mut image = {
        let art = printed_art(open, st);
        let _reads = art.use_prepared_placed_reads();
        order.apply(with_trim_inner_lobes(trim & 1 != 0, || art_image(&art, *layers, area, plate, *simulate)))
    };
    if let Some(copies) = copies {
        image = copies.paint(&image);
    }
    let ctx = app.ui_ctx.clone()?;
    let tex = ctx.load_texture("print-preview-art", image, egui::TextureOptions::LINEAR);
    open.art = Some((key, tex.clone()));
    Some(tex)
}

/// The picture of `area` of `doc` as a sheet prints it: the layers that print, with the artboards' background colors
/// behind them. With `plate` (the job's settings and an ink), the picture is that ink's plate, in the gray of its
/// coverage. With `simulate`, composite art uses the print writer's overprint simulation.
pub(super) fn art_image(
    doc: &vectorcraft_doc::Document,
    layers: PrintLayers,
    area: DRect,
    plate: Option<(&PrintSettings, &str)>,
    simulate: bool,
) -> egui::ColorImage {
    let mut doc = doc.with_artboard_fills(0..doc.artboards.len()).unwrap_or_else(|| doc.clone());
    vectorcraft_pdf::keep_layers(&mut doc.layers, layers);
    // Appearances throughout the document print without their template sublayers.
    if let std::borrow::Cow::Owned(filtered) = doc.without_template_sublayers() {
        doc = filtered;
    }
    if let Some((set, ink)) = plate {
        // Printing renders raster effects before applying print settings and separating inks.
        doc = vectorcraft_effects::keeping_spot_blends(|| vectorcraft_engine::flatten_raster_effects_for_print(&doc, set)).unwrap_or(doc);
        doc = vectorcraft_pdf::plate_document(&doc, set, ink);
    } else if simulate {
        // Use the document prepared by the writer so the same overprinting art darkens the composite preview.
        let mut set = PrintSettings { print_layers: layers, ..Default::default() };
        set.advanced.overprints = PrintOverprints::Simulate;
        doc = vectorcraft_engine::flatten_raster_effects(&doc).unwrap_or(doc);
        doc = vectorcraft_pdf::printed_document(&doc, &set).into_owned();
    }
    // The simulated composite keeps character flags for the renderer to darken, as printing does.
    graphics::region_image_overprints(&doc, area, ART_PX as u32, plate.is_some() || simulate)
}

/// The ink of the plate the open dialog's preview picture shows; none for composite art.
#[cfg(test)]
pub(super) fn shown_plate(app: &VectorcraftApp) -> Option<String> {
    let (key, _) = app.print_dialog.open.as_ref()?.art.as_ref()?;
    let separated: Value = serde_json::from_str(key.5.as_ref()?).ok()?;
    separated[0].as_str().map(str::to_string)
}

// ---------- sections ----------

/// A select over the choices of `T`.
fn pick<T: Choice>(key: &str, label: &'static str) -> Param {
    Param::new(key, label, ParamKind::choice(T::IDS.iter().zip(T::LABELS).map(|(i, l)| (i.to_string(), tl!(*l).into())).collect(), None))
}

fn flag(key: &str, label: &'static str) -> Param {
    Param::new(key, label, ParamKind::bool(false))
}

/// A note under the row before it, starting where the section's controls start.
fn note(key: &str, text: &'static str) -> Param {
    Param::read_only_text(key, "", text)
}

/// The unit the dialog's lengths show in when it opens: [`paper_unit_of`] the document's General unit in the system's
/// region. The Units row beside Size chooses another.
pub(super) fn paper_unit(app: &VectorcraftApp) -> Unit {
    paper_unit_of(app.session.general_unit(), Region::system().measurement)
}

/// The document's `general` unit when it is one paper is measured in. Paper isn't sold in points or pixels, so a
/// document in those shows millimeters, or inches where the region measures in inches.
pub(super) fn paper_unit_of(general: Unit, measurement: Measurement) -> Unit {
    match (general, measurement) {
        (Unit::Points | Unit::Pixels, Measurement::Metric) => Unit::Millimeters,
        (Unit::Points | Unit::Pixels, Measurement::Us) => Unit::Inches,
        _ => general,
    }
}

/// A length stored in points and shown in `units`, whose arrows step by `step` in the shown unit ([`length_step`]).
fn length(key: &str, label: &'static str, units: LengthUnits, step: f64) -> Param {
    debug_assert!(LENGTHS.contains(&key), "{key} is a length the Summary shows in the dialog's unit");
    Param::number(key, label, 0.0, step, 2).length(units)
}

/// The settings the dialog shows as lengths: stored in points, shown in its unit, in the fields and in the Summary.
const LENGTHS: [&str; 14] = [
    "width",
    "height",
    "placement.x",
    "placement.y",
    "tileOrigin.x",
    "tileOrigin.y",
    "overlap",
    "gutter",
    "margin",
    "marks.offset",
    "bleed.top",
    "bleed.bottom",
    "bleed.left",
    "bleed.right",
];

/// The Units row beside Size: the unit the dialog's lengths show in. It is the dialog's own, not a print setting.
const UNITS: &str = "__units";

/// One arrow press in a length shown in `unit`, in that unit: a millimeter in the metric units, a sixteenth of an
/// inch in the inch-based ones, and a point in points, picas and pixels, as one press added before.
pub(super) fn length_step(unit: Unit) -> f64 {
    let points = match unit {
        Unit::Inches | Unit::FeetInches | Unit::Feet | Unit::Yards => 72.0 / 16.0,
        Unit::Millimeters | Unit::Centimeters | Unit::Meters | Unit::Q | Unit::Ha => 72.0 / 25.4,
        Unit::Points | Unit::Picas | Unit::Pixels => 1.0,
    };
    unit.from_pt(points)
}

/// The ids of the scalings that tile (`tiles`), or that don't.
fn scaling_ids(tiles: bool) -> Vec<&'static str> {
    // PLAN: assumed `PrintScaling::ALL`.
    PrintScaling::ALL.iter().filter(|s| s.tiles() == tiles).map(|s| s.id()).collect()
}

/// Set by the pump while Print as Bitmap is on for composite output: Advanced › Resolution takes input.
const BITMAP_ON: &str = "__bitmap.on";
/// Set by the pump while `advanced.bitmapResolution` is 0: the note on the raster effects resolution shows.
const BITMAP_AT_DOCUMENT: &str = "__bitmap.atDocument";

/// Whether output mode `mode` separates into inks ([`OutputMode::separates`]).
fn separates(mode: Option<&str>) -> bool {
    OutputMode::separating_ids().any(|id| Some(id) == mode)
}

/// The values of [`BITMAP_ON`] and [`BITMAP_AT_DOCUMENT`] for the print settings `settings`.
fn bitmap_companions(settings: &Value) -> [(&'static str, bool); 2] {
    let composite = !separates(settings["output"]["mode"].as_str());
    let on = composite && settings["advanced"]["printAsBitmap"].as_bool() == Some(true);
    // 0, the default, leaves the resolution to the document.
    let at_document = settings["advanced"]["bitmapResolution"].as_f64().is_none_or(|ppi| ppi == 0.0);
    [(BITMAP_ON, on), (BITMAP_AT_DOCUMENT, at_document)]
}

/// Set by the pump while the Printer is PostScript File (or a preset is edited, which keeps them for it): Graphics ›
/// Data Format takes input.
const POSTSCRIPT_ON: &str = "__postscript.on";
/// Set by the pump when the chosen printer's driver reads PostScript: Send as PostScript is offered.
const DRIVER_POSTSCRIPT: &str = "__driver.postscript";
/// Set by the pump while Graphics › Language level takes input: PostScript File without a PPD below Level 3.
const POSTSCRIPT_LEVEL: &str = "__postscript.level";

/// The values of [`POSTSCRIPT_ON`] and [`POSTSCRIPT_LEVEL`] for `destination` in `mode`, with a PPD below Level 3
/// (`level2`).
fn postscript_companions(mode: PrintMode, destination: &Destination, level2: bool) -> [(&'static str, bool); 2] {
    let on = mode == PrintMode::PresetEditor || matches!(destination, Destination::Printer(name) if name == POSTSCRIPT_FILE);
    [(POSTSCRIPT_ON, on), (POSTSCRIPT_LEVEL, on && !level2)]
}

/// A summary line that the pump fills (`key` is a `__` companion of the fields), selectable and named `label`.
fn shown(key: &'static str, label: &'static str) -> Param {
    Param::custom(key, "", move |ui, fields, _| SelectableText::new(label, fields.text(key).unwrap_or_default()).multiline().show(ui))
}

/// The sections of the dialog, with the rows of each; its lengths show in `units`, the lengths of `unit`.
fn sections(lists: &Lists, units: LengthUnits, unit: Unit) -> Vec<PrintSection> {
    let step = length_step(unit);
    let unit_choices = Unit::ALL.iter().map(|u| (u.label().to_string(), tl!(u.label()).into())).collect();
    let tiles = scaling_ids(true);
    let flat = scaling_ids(false);
    let composite = [OutputMode::Composite.id()];
    let scaling_on: Vec<&str> = tiles.iter().copied().chain([PrintScaling::Custom.id()]).collect();
    let counts: Vec<i64> = (2..=i64::from(vectorcraft_pdf::MAX_COPIES)).collect();
    let media = if lists.media.is_empty() { own_media() } else { lists.media.clone() };
    // A readable PPD supplies the paper sizes.
    let ppd_sizes = lists.ppd_sizes();
    let ppd = !ppd_sizes.is_empty();
    let ppd_note = lists.ppd_note();
    let artboards = vec![
        (PrintArtboards::All.id().to_string(), tl!("All").into()),
        (PrintArtboards::Range.id().to_string(), tl!("Range:").into()),
        (PrintArtboards::Ignore.id().to_string(), tl!("Ignore Artboards (all the art as one page)").into()),
    ];
    let general = vec![
        Param::new("copies", tl!("Copies:"), ParamKind::int(Some(1), Some(i64::from(vectorcraft_pdf::MAX_COPIES)), 1)),
        flag("collate", tl!("Collate")).enabled_when_in("copies", counts),
        flag("reverse", tl!("Reverse Order")),
        Param::new("artboards", tl!("Artboards"), ParamKind::radio(artboards, None)),
        Param::new("range", tl!("Range:"), ParamKind::text(""))
            .hint("1-3, 5")
            .enabled_when("artboards", PrintArtboards::Range.id())
            .under_option(PrintArtboards::Range.id()),
        flag("skipBlank", tl!("Skip Blank Artboards")).enabled_when_in("artboards", [PrintArtboards::All.id(), PrintArtboards::Range.id()]),
        flag("sendAsPostscript", tl!("Send as PostScript"))
            .visible_when(DRIVER_POSTSCRIPT, true)
            .tooltip(tl!("Send the job to this printer as RAW PostScript, so spot inks such as CutContour reach its RIP by name. The printer's Setup… settings and Printer Options do not apply.")),
        Param::section(tl!("Media")),
        // The web build reads no files by path: it has no PPD row.
        Param::new("ppd.path", tl!("PPD:"), ParamKind::text(""))
            .hint(tl!("None"))
            .browse(PathKind::open_file(&["ppd"]))
            .shown(!cfg!(target_arch = "wasm32")),
        Param::custom("__ppd.note", "", move |ui, _, _| Text::new(ppd_note.clone()).shade(Shade::Muted).show(ui)).shown(lists.ppd.is_some()),
        Param::new("ppd.pageSize", tl!("Size:"), ParamKind::choice(ppd_sizes.into_iter().map(|(i, l)| (i, l.into())).collect(), None)).shown(ppd),
        Param::new("media", tl!("Size:"), ParamKind::choice(media.into_iter().map(|(i, l)| (i, l.into())).collect(), None)).shown(!ppd),
        // Paper is measured in millimeters or inches; someone who works in points can show them here.
        Param::new(UNITS, tl!("Units:"), ParamKind::choice(unit_choices, None)),
        length("width", tl!("Width:"), units, step).enabled_when("media", "custom").shown(!ppd),
        length("height", tl!("Height:"), units, step).enabled_when("media", "custom").shown(!ppd),
        Param::section(tl!("Orientation")),
        flag("autoRotate", tl!("Auto-Rotate (turn the paper to each artboard)")),
        pick::<Orientation>("orientation", tl!("Orientation:")).enabled_when("autoRotate", false),
        flag("transverse", tl!("Transverse (the page a quarter turn on the paper)")),
        Param::section(tl!("Options")),
        pick::<PrintLayers>("printLayers", tl!("Print Layers:")),
        Param::custom("placement.origin", tl!("Placement:"), |ui, fields, _| {
            let at = fields.text("placement.origin").and_then(|id| Origin::ALL.iter().position(|o| o.id() == id)).unwrap_or(4);
            let mut anchor = ANCHORS.get(at).copied();
            let out = ReferencePoint::new(tl!("Placement"), Bind::bound(&mut anchor)).look(ReferencePointLook::Squares).show(ui);
            if let Some(i) = anchor.and_then(|a| ANCHORS.iter().position(|x| *x == a)).filter(|i| *i != at)
                && let Some(o) = Origin::ALL.get(i)
            {
                fields.set("placement.origin", o.id().to_string());
            }
            out.response
        })
        .enabled_when_in("scaling", flat.clone()),
        length("placement.x", "X:", units, step).enabled_when_in("scaling", flat.clone()),
        length("placement.y", "Y:", units, step).enabled_when_in("scaling", flat.clone()),
        flag(PLACED, tl!("The Print Tiling tool placed the pages (uncheck to place them with the placement again)")).visible_when(PLACED, true),
        length("tileOrigin.x", "X:", units, step).visible_when(PLACED, true),
        length("tileOrigin.y", "Y:", units, step).visible_when(PLACED, true),
        pick::<PrintScaling>("scaling", tl!("Scaling:")),
        Param::custom("scale", tl!("Scale:"), |ui, fields, _| {
            let mut parts = [Mixed::Same(fields.number("scale.width")), Mixed::Same(fields.number("scale.height"))];
            let mut linked = fields.bool("scale.linked").unwrap_or(false);
            let out = LinkedFields::<2>::new(tl!("Scale"), Bind::bound(&mut parts), Bind::bound(&mut linked))
                .mode(LinkMode::Equal)
                .range(1.0..=1000.0)
                .show(ui);
            for (key, part) in ["scale.width", "scale.height"].into_iter().zip(parts) {
                if let Mixed::Same(Some(v)) = part
                    && fields.number(key) != Some(v)
                {
                    fields.set(key, v);
                }
            }
            if fields.bool("scale.linked").unwrap_or(false) != linked {
                fields.set("scale.linked", linked);
            }
            out.edit.response
        })
        // A value set from outside: `scale` as `{width?, height?, linked?}`, or one of its parts.
        .on_set(|fields: &mut DialogFields, key: &str, value: Value| {
            let incoming = match (key.strip_prefix("scale."), value) {
                (None, Value::Object(parts)) => parts,
                (Some(part), value) => Map::from_iter([(part.to_string(), value)]),
                (None, _) => return Err("Scale takes {width, height, linked}".to_string()),
            };
            let current: Map<String, Value> = ["width", "height", "linked"]
                .into_iter()
                .filter_map(|k| {
                    let key = format!("scale.{k}");
                    let v = if k == "linked" { fields.bool(&key).map(Value::from) } else { fields.number(&key).map(Value::from) };
                    v.map(|v| (k.to_string(), v))
                })
                .collect();
            for (k, v) in merge_scale(&current, &incoming) {
                match v {
                    Value::Bool(b) => fields.set(format!("scale.{k}"), b),
                    Value::Number(n) => fields.set(format!("scale.{k}"), n.as_f64().unwrap_or(100.0)),
                    _ => {}
                }
            }
            Ok(())
        })
        .enabled_when_in("scaling", scaling_on),
        length("overlap", tl!("Overlap:"), units, step).enabled_when_in("scaling", tiles.clone()),
        Param::new("tileRange", tl!("Tile Range:"), ParamKind::text("")).enabled_when_in("scaling", tiles.clone()),
        note("tilesNote", tl!("Tiles are numbered across, then down; leave the range empty for every tile.")).visible_when_in("scaling", tiles),
        flag("copiesPerSheet", tl!("Copies per Sheet (as many as fit, in a grid)")).enabled_when_in("scaling", flat.iter().copied()),
        length("gutter", tl!("Gutter:"), units, step).enabled_when_in("scaling", flat).enabled_when("copiesPerSheet", true),
    ];
    let marks = marks_and_bleed(units, step);
    let output = vec![
        pick::<OutputMode>("output.mode", tl!("Mode:")),
        pick::<Emulsion>("output.emulsion", tl!("Emulsion:")),
        pick::<PrintImage>("output.image", tl!("Image:")),
        flag("output.spotsToProcess", tl!("Convert All Spot Colors to Process")).enabled_when_in("output.mode", OutputMode::separating_ids()),
        flag("output.overprintBlack", tl!("Overprint Black")).enabled_when_in("output.mode", OutputMode::separating_ids()),
        Param::section(tl!("Document Ink Options")),
        Param::custom("output.inks", "", ink_table),
    ];
    let graphics = vec![
        Param::section(tl!("PostScript")),
        pick::<PostScriptLevel>("graphics.postscript", tl!("Language level:")).enabled_when(POSTSCRIPT_LEVEL, true),
        pick::<PrintDataFormat>("graphics.dataFormat", tl!("Data Format:")).enabled_when(POSTSCRIPT_ON, true),
        note("postscriptNote", tl!("These apply when the Printer is PostScript File.")).visible_when(POSTSCRIPT_ON, false),
        note("level2Note", tl!("The PPD's printer reads PostScript Level 2.")).shown(lists.ppd_level2()),
        Param::section(tl!("Paths")),
        flag("graphics.autoFlatness", tl!("Automatic flatness")),
        Param::number("graphics.flatness", tl!("Flatness:"), 1.0, 0.1, 1)
            .bounds(Some(0.2), Some(100.0))
            .tooltip(tl!("0.2 (quality) to 100 (speed)"))
            .enabled_when("graphics.autoFlatness", false),
        Param::section(tl!("Fonts")),
        pick::<FontDownload>("graphics.fonts", tl!("Download:")),
    ];
    let profiles: Vec<(String, _)> =
        std::iter::once((String::new(), tl!(SAME_AS_SOURCE).into())).chain(lists.profiles.iter().map(|p| (p.clone(), p.clone().into()))).collect();
    let intents = Intent::ALL
        .iter()
        .map(|i| (serde_json::to_value(i).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(), intent_label(*i).into()))
        .collect();
    let color = vec![
        Param::new("color.profile", tl!("Printer profile:"), ParamKind::choice(profiles, None)),
        note("profileNote", tl!("Composite colors are converted to it; separations separate with it when it is a CMYK profile.")),
        Param::new("color.intent", tl!("Rendering intent:"), ParamKind::choice(intents, None)),
        note("intentNote", tl!("How colors outside the press's gamut are separated.")),
        flag("color.preserveNumbers", tl!("Preserve CMYK Numbers")),
        note("preserveNote", tl!("CMYK colors print with their own values; off, they go through the color settings too.")),
    ];
    let flatteners: Vec<(String, _)> = std::iter::once((String::new(), tl!(KEEP_TRANSPARENCY).into()))
        .chain(lists.flatteners.iter().map(|p| (p.clone(), p.clone().into())))
        .collect();
    let advanced = vec![
        Param::section(tl!("Printer")),
        length("margin", tl!("Unprintable margin:"), units, step),
        note("marginNote", tl!("The edge of the paper the printer can't reach: the art goes inside it, and the preview shows it dashed."))
            .shown(!ppd),
        note(
            "ppdMarginNote",
            tl!("The PPD's imageable area sets the unprintable edges. The margin applies to a PPD page size without an imageable area."),
        )
        .shown(ppd),
        flag("advanced.printAsBitmap", tl!("Print as Bitmap")).enabled_when_in("output.mode", composite),
        Param::number("advanced.bitmapResolution", tl!("Resolution:"), 0.0, 1.0, 0)
            .bounds(Some(0.0), Some(vectorcraft_pdf::MAX_BITMAP_RESOLUTION))
            .unit(UnitKind::PixelsPerInch)
            .enabled_when(BITMAP_ON, true),
        note("bitmapNote", tl!("Each page prints as one image, at the document's raster effects resolution.")).visible_when(BITMAP_AT_DOCUMENT, true),
        Param::section(tl!("Overprint and Transparency Flattener Options")),
        pick::<PrintOverprints>("advanced.overprints", tl!("Overprints:")).enabled_when_in("output.mode", composite),
        Param::new("advanced.flattenerPreset", tl!("Preset:"), ParamKind::choice(flatteners, None)),
        note(
            "flattenerNote",
            tl!(
                "Simulate prints overprints as Overprint Preview shows them; separations always keep them. A preset flattens transparency before printing (PostScript files always flatten it)."
            ),
        ),
    ];
    let printer = vec![
        Param::custom(PRINTER_OPTIONS, "", printer_options_rows)
            .opens_with(FieldValue::Json(json!({})))
            .full_width()
            // Set from outside: keyword → choice, as the settings keep them.
            .on_set(|fields: &mut DialogFields, key: &str, value: Value| match value {
                Value::Object(o) if o.values().all(Value::is_string) => {
                    fields.set(key, FieldValue::Json(Value::Object(o)));
                    Ok(())
                }
                _ => Err("Printer options take {keyword: choice}, such as {\"InputSlot\": \"Tray2\"}".to_string()),
            }),
        note(
            "printerOptionsNote",
            tl!("The printer's driver applies these with the job. Presets keep them; a printer that doesn't offer an option prints without it."),
        ),
    ];
    let summary = vec![
        Param::section(tl!("Pages")),
        shown("__summary.pages", tl!("Pages")),
        Param::section(tl!("Options")),
        shown("__summary.options", tl!("Options")),
        Param::section(tl!("Warnings")),
        shown("__summary.warnings", tl!("Warnings")),
    ];
    [general, marks, output, graphics, color, advanced, printer, summary]
        .into_iter()
        .zip(SECTIONS)
        .map(|(params, title)| PrintSection::new(tl!(title), params))
        .collect()
}

/// The Marks and Bleed rows, their lengths shown in `units` and stepped by `step`: no link between the bleed sides.
fn marks_and_bleed(units: LengthUnits, step: f64) -> Vec<Param> {
    // PLAN: the marks' option rows follow the Save PDF dialog's `marks_and_bleeds` (export-w17 deletes it): the kinds, the weights and the bleed.
    let weights: Vec<(String, _)> = [0.125, 0.25, 0.5, 0.75, 1.0].iter().map(|w| (w.to_string(), format!("{w} pt").into())).collect();
    vec![
        Param::section(tl!("Marks")),
        flag("marks.trim", tl!("Trim Marks")),
        flag("marks.registration", tl!("Registration Marks")),
        flag("marks.colorBars", tl!("Color Bars")),
        flag("marks.pageInfo", tl!("Page Information")),
        pick::<vectorcraft_pdf::MarkKind>("marks.kind", tl!("Printer's Marks Type:")),
        Param::new("marks.weight", tl!("Trim Mark Weight:"), ParamKind::choice(weights, None)),
        length("marks.offset", tl!("Offset:"), units, step),
        Param::section(tl!("Bleeds")),
        flag("bleed.useDocument", tl!("Use document bleed settings")),
        length("bleed.top", tl!("Top:"), units, step).enabled_when("bleed.useDocument", false),
        length("bleed.bottom", tl!("Bottom:"), units, step).enabled_when("bleed.useDocument", false),
        length("bleed.left", tl!("Left:"), units, step).enabled_when("bleed.useDocument", false),
        length("bleed.right", tl!("Right:"), units, step).enabled_when("bleed.useDocument", false),
    ]
}

/// The Document Ink table: every ink of the document (the pump writes them into `__inks`, also while the preview is
/// refused), the spot inks printing as process included. Nothing but a note unless the output separates into inks and
/// there are some.
fn ink_table(ui: &mut egui::Ui, fields: &mut DialogFields, _: &mut craft::ui::patterns::form_dialogs::CustomContext) -> egui::Response {
    let inks = match fields.get("__inks") {
        Some(FieldValue::Json(v)) => v.as_array().cloned().unwrap_or_default(),
        _ => Vec::new(),
    };
    if !separates(fields.text("output.mode")) || inks.is_empty() {
        return Text::new(tl!("Separations list the document's inks here: one page per ink that prints.")).shade(Shade::Muted).show(ui);
    }
    let all_spots = fields.bool("output.spotsToProcess") == Some(true);
    ui.scope(|ui| {
        Grid::new(&[ColumnWidth::Content; 5]).show(ui, |ui, _| {
            for head in [tl!("Print"), "", tl!("Ink"), tl!("Frequency"), tl!("Angle")] {
                if head.is_empty() {
                    empty_cell(ui);
                } else {
                    Text::new(head).shade(Shade::Muted).show(ui);
                }
            }
            for ink in &inks {
                let name = ink["name"].as_str().unwrap_or_default();
                let spot = ink["spot"] == true;
                // A spot ink printing as process has no plate: its plate options wait for it to print as a spot ink again.
                let process = ink["convertToProcess"] == true;
                // The row's label names the box, which the Ink column beside it shows.
                let on = ink["print"].as_bool().unwrap_or(true);
                let mut print = on;
                Checkbox::new(Bind::bound(&mut print)).label(name.to_string()).enabled(!process).id_salt(("print-ink", name)).show(ui);
                if print != on {
                    set_ink(fields, name, "print", json!(print));
                }
                match spot.then(|| ink_kind_button(ui, name, process, !all_spots)) {
                    Some(Some(on)) => set_ink(fields, name, "convertToProcess", json!(on)),
                    Some(None) => {}
                    None => empty_cell(ui),
                }
                Text::new(if spot { format!("{name} ({})", tl!("spot")) } else { name.to_string() }).show(ui);
                for (k, heading, unit) in [("frequency", tl!("Frequency"), tl!("lpi")), ("angle", tl!("Angle"), "°")] {
                    let v = ink[k].as_f64().unwrap_or(0.0);
                    let typed = NumberField::new(format!("{heading} {name}"), Bind::given(Some(v)))
                        .unit(unit)
                        .fixed_decimals(2)
                        .enabled(!process)
                        .id_salt(("print-ink", name, k))
                        .show(ui);
                    if let Some(Some(x)) = typed.edit.events.landed() {
                        set_ink(fields, name, k, json!(x));
                    }
                }
            }
        });
        Text::new(tl!("Frequencies and angles are the output device's to apply.")).shade(Shade::Muted).show(ui);
    })
    .response
}

/// The icon before spot ink `name`'s name: the spot icon while it prints as a spot ink, the four process inks while it
/// prints as process (`process`). A click switches it; dimmed (`enabled` off) while Convert All Spot Colors to Process
/// converts every spot ink. Whether it prints as process after a click.
fn ink_kind_button(ui: &mut egui::Ui, name: &str, process: bool, enabled: bool) -> Option<bool> {
    let label = if process {
        crate::i18n::fmt(tl!("Keep {name} as spot"), &[("name", name)])
    } else {
        crate::i18n::fmt(tl!("Convert {name} to process"), &[("name", name)])
    };
    ToggleButton::new(label, Bind::given(process))
        .icon(IconSpec::svg(IconId::new("dc-swatch-spot")))
        .on_icon(crate::panels::swatches::cmyk_glyph())
        .icon_only()
        .enabled(enabled)
        .id_salt(("print-ink-kind", name))
        .show(ui)
        .value()
        .copied()
}

/// Set option `key` of ink `name` in `output.inks` (the ink gets its own entry the first time).
fn set_ink(fields: &mut DialogFields, name: &str, key: &str, value: Value) {
    let mut inks = match fields.get("output.inks") {
        Some(FieldValue::Json(Value::Array(a))) => a.clone(),
        _ => Vec::new(),
    };
    match inks.iter_mut().find(|i| i["name"] == name) {
        Some(ink) => ink[key] = value,
        None => {
            let mut ink = json!({ "name": name, "print": true });
            ink[key] = value;
            inks.push(ink);
        }
    }
    fields.set("output.inks", FieldValue::Json(Value::Array(inks)));
}

/// The Scale object after a value was set from outside (`ui.dialog.set`), from the one it was: an object with W and H
/// apart and no `linked` turns the link off; a missing or `null` W, H or `linked` keeps the current value; with the
/// link on, a changed W (or H) gives its value to the other; both changed apart while linked is kept as sent, for
/// `print.preview` to refuse.
fn merge_scale(current: &Map<String, Value>, incoming: &Map<String, Value>) -> Map<String, Value> {
    let num = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_f64);
    let mut out = current.clone();
    for k in ["width", "height", "linked"] {
        if let Some(v) = incoming.get(k).filter(|v| !v.is_null()) {
            out.insert(k.into(), v.clone());
        }
    }
    if incoming.get("linked").is_none() && num(incoming, "width").zip(num(incoming, "height")).is_some_and(|(w, h)| w != h) {
        out.insert("linked".into(), json!(false));
    }
    let (w, h) = (num(&out, "width"), num(&out, "height"));
    if out.get("linked") == Some(&json!(true)) && w != h {
        let (w_moved, h_moved) = (w != num(current, "width"), h != num(current, "height"));
        if w.is_none() || (!w_moved && h_moved) {
            if let Some(h) = h {
                out.insert("width".into(), json!(h));
            }
        } else if !(w_moved && h_moved)
            && let Some(w) = w
        {
            out.insert("height".into(), json!(w));
        } else if let (false, Some(w)) = (h_moved, w) {
            out.insert("height".into(), json!(w));
        }
    }
    out
}

/// The section an option is set in, and whether its first key is the section's own object
/// (`output.mode` → Output › Mode).
pub(super) fn section_of(option: &str) -> (usize, bool) {
    match option.split('.').next().unwrap_or_default() {
        "marks" | "bleed" => (1, false),
        "output" => (2, true),
        "graphics" => (3, true),
        "color" => (4, true),
        "margin" => (5, false),
        "advanced" => (5, true),
        "printerOptions" => (6, true),
        _ => (0, false),
    }
}

/// `output.mode` → "Output › Mode", `placement.x` → "General › Placement › X".
pub(super) fn option_label(option: &str) -> String {
    let (section, own) = section_of(option);
    let keys = option
        .split('.')
        .skip(usize::from(own))
        .map(|k| if k == "ppd" { "PPD".to_string() } else { form::humanize(k).trim_end_matches(':').to_string() });
    std::iter::once(SECTIONS.get(section).copied().unwrap_or_default().to_string()).chain(keys).collect::<Vec<_>>().join(" › ")
}

/// Changed options (`{option, value}`) with their choices as the dialog names them, in the UI
/// language (`tileFull` → "Tile Full Pages").
pub(super) fn labelled(changed: &mut [Value]) {
    fn label<T: Choice>(id: &str) -> Option<&'static str> {
        T::IDS.iter().position(|i| *i == id).and_then(|i| T::LABELS.get(i)).map(|l| tl!(*l))
    }
    for c in changed {
        let Some(id) = c["value"].as_str() else { continue };
        let named = match c["option"].as_str().unwrap_or_default() {
            "artboards" => label::<PrintArtboards>(id),
            "media" => label::<Media>(id),
            "orientation" => label::<Orientation>(id),
            "printLayers" => label::<PrintLayers>(id),
            "placement.origin" => label::<Origin>(id),
            "scaling" => label::<PrintScaling>(id),
            "marks.kind" => label::<vectorcraft_pdf::MarkKind>(id),
            "output.mode" => label::<OutputMode>(id),
            "output.emulsion" => label::<Emulsion>(id),
            "output.image" => label::<PrintImage>(id),
            "graphics.fonts" => label::<FontDownload>(id),
            "graphics.postscript" => label::<PostScriptLevel>(id),
            "graphics.dataFormat" => label::<PrintDataFormat>(id),
            "advanced.overprints" => label::<PrintOverprints>(id),
            "color.intent" => serde_json::from_value::<Intent>(c["value"].clone()).ok().map(intent_label),
            _ => None,
        };
        if let Some(l) = named {
            c["value"] = json!(l);
        }
    }
}

/// A line per changed option (`{option, value}`, after [`labelled`]): "Section › Option: value". A length, stored
/// in points, shows in `unit` as the dialog's fields do.
pub(super) fn changed_lines(changed: &[Value], unit: Unit) -> Vec<String> {
    changed
        .iter()
        .map(|c| {
            let length = c["option"].as_str().is_some_and(|o| LENGTHS.contains(&o));
            let value = match &c["value"] {
                Value::Number(n) if length => n.as_f64().map_or_else(|| n.to_string(), |pt| unit.format(pt)),
                Value::Bool(b) => if *b { tl!("On") } else { tl!("Off") }.to_string(),
                Value::String(s) => s.clone(),
                Value::Object(m) => m.iter().map(|(k, v)| format!("{k} {}", v.as_str().unwrap_or_default())).collect::<Vec<_>>().join(", "),
                other => other.to_string(),
            };
            format!("{} {value}", crate::i18n::colon(&option_label(c["option"].as_str().unwrap_or_default())))
        })
        .collect()
}

/// The Summary's pages, options and warnings texts for the preview `pv` of `settings`; the options are those that differ
/// from `defaults`.
fn summary_texts(pv: Result<&Value, &String>, settings: &Value, defaults: &Value, has_doc: bool, unit: Unit) -> [String; 3] {
    let lang = crate::i18n::current();
    let warn = |w: &str| format!("⚠ {}", crate::i18n::message(lang, w));
    let pages = match pv {
        Ok(v) => {
            let per_copy = v["sheets"].as_array().map_or(0, Vec::len);
            crate::i18n::fmt(tl!("{pages} in all, {count} per copy"), &[("pages", &v["pages"].to_string()), ("count", &per_copy.to_string())])
        }
        // A preset edited without a document has no pages to count.
        Err(_) if !has_doc => String::new(),
        Err(e) => warn(e),
    };
    let mut changed = vec![];
    vectorcraft_engine::cmd::fileio::pdf::changed("", settings, defaults, &mut changed);
    changed.sort_by_key(|c| section_of(c["option"].as_str().unwrap_or_default()).0);
    labelled(&mut changed);
    let options = if changed.is_empty() { tl!("Every option is at its default.").to_string() } else { changed_lines(&changed, unit).join("\n") };
    let warnings = match pv {
        Ok(v) => {
            let lines: Vec<String> = v["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(warn).collect();
            if lines.is_empty() { tl!("None.").to_string() } else { lines.join("\n") }
        }
        Err(_) => String::new(),
    };
    [pages, options, warnings]
}

#[cfg(test)]
mod plate_cache_tests {
    use super::*;
    use crate::Services;
    use vectorcraft_engine::Session;

    fn dialog_preview(app: &mut VectorcraftApp, open: &mut Open, settings: &Value) -> Value {
        let st = app.session.doc().unwrap();
        let stamp = (st.uid, st.revision);
        load_preview(app, open, settings, false, stamp, crate::print::PpdInstant::now());
        open.preview.as_ref().unwrap().1.as_ref().as_ref().unwrap().0.clone()
    }

    /// Place a `width` × `height` PNG in the document. Every test shares the decoded images, so each needs a size of its own.
    fn place_png(app: &mut VectorcraftApp, width: u32, height: u32) -> (vectorcraft_doc::NodeId, Vec<u8>) {
        let mut png = vec![];
        image::RgbaImage::from_pixel(width, height, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let placed = app.session.execute("file.place", &json!({"name": "cut.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
        (vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap()), png)
    }

    /// Give the image `id` the start of `png` in place of its data, without a new document revision.
    fn cut_png(app: &mut VectorcraftApp, id: vectorcraft_doc::NodeId, mut png: Vec<u8>) -> vectorcraft_doc::ImageBlob {
        png.truncate(png.windows(4).position(|w| w == b"IDAT").unwrap() + 8);
        let cut = vectorcraft_doc::ImageBlob::new("image/png", png);
        let key = cut.content_key();
        let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        doc.images.insert(key.clone(), cut.clone());
        let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("{id:?} is not an image") };
        im.key = key;
        cut
    }

    fn names_undecoded(layout: &Value) -> bool {
        layout["warnings"].to_string().contains("couldn't be decoded")
    }

    /// How many times the next three frames announce the image warning in a live region. The frames are a second
    /// apart, longer than the live region holds an announcement, so each announcement counts once.
    fn image_warning_announcements(app: &mut VectorcraftApp) -> usize {
        use egui::accesskit::{Live, Role};

        let ctx = app.ui_ctx.clone().unwrap();
        let start = ctx.input(|i| i.time);
        (0..3)
            .map(|frame| {
                let raw = egui::RawInput { time: Some(start + f64::from(frame)), ..Default::default() };
                let update = crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.unwrap();
                let announces = |node: &egui::accesskit::Node| {
                    node.role() == Role::Status
                        && node.live() == Some(Live::Polite)
                        && node.label().is_some_and(|label| label.contains(image_warning()))
                };
                update.nodes.iter().filter(|(_, node)| announces(node)).count()
            })
            .sum()
    }

    #[test]
    fn sizes_saved_in_macos_follow_the_other_papers_before_custom() {
        for (driver, first) in [("", Media::LABELS[0]), ("*PaperDimension CR80/CR80 Card: \"153 243\"\n", "CR80 Card")] {
            let mut papers = crate::print::ppd_papers(driver);
            crate::print::add_saved_papers(&mut papers, [("Jar".to_string(), 144.5, 72.0)]);
            let labels: Vec<String> = super::media_choices(&papers, "", row_columns(800.0)).into_iter().map(|(_, label)| label).collect();
            assert_eq!(labels.first().map(String::as_str), Some(first), "{labels:?}");
            assert_eq!(labels[labels.len() - 2..], ["Jar", Media::Custom.label()], "{labels:?}");
        }
    }

    /// A driver's upright and turned A5 and the dialog's own A5, kept from another printer, have one name.
    #[test]
    fn papers_of_one_name_show_their_keyword() {
        let papers =
            crate::print::ppd_papers("*PaperDimension A5/A5: \"420 595\"\n*PaperDimension A5R/A5: \"595 420\"\n*PaperDimension B9/B9: \"124 176\"\n");
        let choices = super::media_choices(&papers, Media::A5.id(), row_columns(800.0));
        let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
        assert_eq!(labels, ["A5 (A5)", "A5 (A5R)", "B9", Media::Custom.label(), Media::A5.label()]);
        // Papers that take the dialog's own ids are told apart too.
        let papers = crate::print::ppd_papers("*PaperDimension Letter/Plain: \"612 792\"\n*PaperDimension A4/Plain: \"595 842\"\n");
        let choices = super::media_choices(&papers, Media::Letter.id(), row_columns(800.0));
        let shown: Vec<(&str, &str)> = choices.iter().map(|(id, label)| (id.as_str(), label.as_str())).collect();
        let custom = (Media::Custom.id(), Media::Custom.label());
        assert_eq!(shown, [(Media::Letter.id(), "Plain (Letter)"), (Media::A4.id(), "Plain (A4)"), custom]);
    }

    /// A name with its keyword can be the name of another paper, listed before or after it: each keeps a label of its own.
    #[test]
    fn a_paper_name_with_its_keyword_is_no_other_paper_s_name() {
        let card = "*PaperDimension Card/Card: \"153 243\"\n*PaperDimension CardR/Card: \"243 153\"\n";
        let special = "*PaperDimension Special/Card (Card): \"200 300\"\n";
        let labels = |driver: String| -> Vec<String> {
            super::media_choices(&crate::print::ppd_papers(&driver), "", row_columns(800.0)).into_iter().map(|(_, label)| label).collect()
        };
        let custom = Media::Custom.label();
        assert_eq!(labels(format!("{card}{special}")), ["Card (Card) (Card)", "Card (CardR)", "Card (Card)", custom]);
        assert_eq!(labels(format!("{special}{card}")), ["Card (Card)", "Card (Card) (Card)", "Card (CardR)", custom]);
    }

    /// Two sizes saved in macOS under one name show CUPS's keyword, without the saved name that is also in their key. They do
    /// so below the dialog's own papers and below a driver's.
    #[test]
    fn saved_sizes_of_one_name_show_their_keyword() {
        for driver in ["", "*PaperDimension CR80/CR80 Card: \"153 243\"\n"] {
            let mut papers = crate::print::ppd_papers(driver);
            crate::print::add_saved_papers(
                &mut papers,
                [("Jar", 144.0), ("Jar", 216.0), ("Lid", 90.0)].map(|(name, width)| (name.to_string(), width, 72.0)),
            );
            let labels: Vec<String> = super::media_choices(&papers, "", row_columns(800.0)).into_iter().map(|(_, label)| label).collect();
            assert_eq!(labels[labels.len() - 4..], ["Jar (Custom.144x72)", "Jar (Custom.216x72)", "Lid", Media::Custom.label()], "{labels:?}");
        }
    }

    /// The names in the Size list for the sizes of a Windows driver, in a window `window` points wide. Each size is a name, a
    /// width and a height, the sides in hundredths of an inch.
    fn windows_size_names(sizes: &[(&str, u32, u32)], window: f32) -> Vec<String> {
        let sizes: Vec<craft::print::WindowsPaperSize> = sizes
            .iter()
            .map(|(name, width, height)| {
                let mut size = craft::print::WindowsPaperSize::default();
                size.name = name.to_string();
                size.width = width * 254;
                size.height = height * 254;
                size
            })
            .collect();
        let papers = crate::print::windows_papers(&sizes);
        media_choices(&papers, "", row_columns(window)).into_iter().map(|(_, name)| name).collect()
    }

    /// Sizes of a Windows driver that share a name show their width and height in inches, also when they are as large as the
    /// dialog's own A4 and Letter. A name that no other choice has stays as it is. The sides are repeated when another choice
    /// has the very name that they make.
    #[test]
    fn sizes_of_a_windows_driver_that_share_a_name_show_their_sides() {
        let custom = Media::Custom.label();
        let sizes = [("Custom", 400, 600), ("Custom", 500, 1181), ("Custom 500x1181", 520, 720), ("Custom (4 x 6 in)", 300, 300)];
        let shown = ["Custom (4 x 6 in) (4 x 6 in)", "Custom (5 x 11.81 in)", "Custom 500x1181", "Custom (4 x 6 in)", custom];
        assert_eq!(windows_size_names(&sizes, 800.0), shown);
        let sizes = [("Envelope", 412, 950), ("Envelope", 387, 750), ("Envelope", 827, 1169), ("Envelope", 850, 1100)];
        let shown = ["Envelope (4.12 x 9.5 in)", "Envelope (3.87 x 7.5 in)", "Envelope (8.27 x 11.69 in)", "Envelope (8.5 x 11 in)", custom];
        assert_eq!(windows_size_names(&sizes, 800.0), shown);
    }

    /// Long names of a Windows driver's sizes that start alike are cut in front of the sides, which the row shows whole.
    #[test]
    fn long_names_of_a_windows_driver_leave_room_for_the_sides() {
        let (long, sided) = ("é".repeat(128), format!("{} (4 x 6 in)", "é".repeat(117)));
        let sizes = [(long.as_str(), 400, 600), (long.as_str(), 500, 700), (sided.as_str(), 300, 300)];
        // The width of the window, and how many letters of each name its row has room for.
        for (window, letters) in [(800.0, 24), (1920.0, 83)] {
            let start = "é".repeat(letters);
            let shown = ["4 x 6", "5 x 7", "3 x 3"].map(|sides| format!("{start}… ({sides} in)"));
            assert_eq!(windows_size_names(&sizes, window)[..3], shown, "in a window of {window} points");
        }
    }

    /// Two long names of one size that differ at their ends are cut in the middle. The same name with other sides is cut at
    /// its end, since its sides tell it apart. Names that are alike at both ends show their sides another time.
    #[test]
    fn long_names_of_one_windows_size_show_their_ends() {
        let custom = Media::Custom.label();
        let [glossy, matte] = ["glossy", "matte"].map(|end| format!("Photo paper for full bleed printing, {end}"));
        let sizes = [(glossy.as_str(), 400, 600), (matte.as_str(), 400, 600), (matte.as_str(), 500, 700)];
        let shown = ["Photo paper…ting, glossy (4 x 6 in)", "Photo paper…ting, matte (4 x 6 in)", "Photo paper for full ble… (5 x 7 in)", custom];
        assert_eq!(windows_size_names(&sizes, 800.0), shown);
        // A wider row shows both names whole.
        assert_eq!(windows_size_names(&sizes[..2], 1600.0), [glossy.as_str(), matte.as_str(), custom]);
        let [blue, green] = ["blue", "green"].map(|color| format!("Photo paper for full bleed printing with a {color} tint on both sides of it"));
        let names = windows_size_names(&[(blue.as_str(), 400, 600), (green.as_str(), 400, 600)], 800.0);
        assert_eq!(names, ["Photo paper…sides of it (4 x 6 in)", "Photo p…of it (4 x 6 in) (4 x 6 in)", custom]);
    }

    /// The unit of the sides is in the interface language of the moment, and the name is the driver's in every language.
    #[test]
    fn the_sides_of_a_windows_driver_s_sizes_are_in_the_interface_language() {
        use crate::i18n::{Lang, LangExt as _, in_language, tr};

        let russian = Lang::from_code("ru").expect("ru registered");
        let unit = tr(russian, "in");
        assert_ne!(unit, "in", "ru translates the unit");
        let names = in_language(russian, || windows_size_names(&[("Card", 400, 600), ("Card", 500, 700)], 800.0));
        let custom = tr(russian, Media::Custom.label()).to_string();
        assert_eq!(names, [format!("Card (4 x 6 {unit})"), format!("Card (5 x 7 {unit})"), custom]);
    }

    /// A shared name is shown whole when it fits in the row beside its keyword, and it is cut with an ellipsis when it does
    /// not. A wide letter takes two columns. The choice's place in the list replaces a keyword that leaves less than a
    /// quarter of the row for a name that does not fit beside it. It also replaces a keyword that another choice has and
    /// that the row has no room to repeat.
    #[test]
    fn a_long_name_or_keyword_leaves_two_choices_of_one_name_apart() {
        let row = 48;
        let key = "K".repeat(33);
        let long_key = format!("{key}k");
        let longer_key = format!("{long_key}k");
        let name = "U".repeat(12);
        let long_name = format!("{name}U");
        let lone_name = "o".repeat(row + 1);
        let cut = format!("{}…", "U".repeat(10));
        let widest_name = "U".repeat(44);
        let overwide_name = format!("{widest_name}U");
        let overwide_cut = format!("{}…", "U".repeat(42));
        let wide_letters = "MWmw@%紙".repeat(4);
        let wide_letters_cut = format!("{}…", "MWmw@%紙".repeat(3));
        let card_key = "K".repeat(41);
        let longer_card_key = format!("{card_key}K");
        // The keyword, the name and the name in the list.
        let rows = [
            (key.as_str(), name.as_str(), format!("{name} ({key})")),
            ("B", name.as_str(), format!("{name} (B)")),
            (key.as_str(), long_name.as_str(), format!("{cut} ({key})")),
            (long_key.as_str(), long_name.as_str(), format!("{long_name} (4)")),
            (longer_key.as_str(), long_name.as_str(), format!("{long_name} (5)")),
            ("5", long_name.as_str(), format!("{long_name} (5) (5)")),
            ("D", lone_name.as_str(), lone_name.clone()),
            ("E", widest_name.as_str(), format!("{widest_name} (E)")),
            ("F", widest_name.as_str(), format!("{widest_name} (F)")),
            ("G", overwide_name.as_str(), format!("{overwide_cut} (G)")),
            ("H", overwide_name.as_str(), format!("{overwide_cut} (H)")),
            (key.as_str(), long_name.as_str(), format!("{long_name} (12)")),
            ("I", wide_letters.as_str(), format!("{wide_letters_cut} (I)")),
            ("J", wide_letters.as_str(), format!("{wide_letters_cut} (J)")),
            (card_key.as_str(), "Card", format!("Card ({card_key})")),
            (longer_card_key.as_str(), "Card", "Card (16)".to_string()),
        ];
        let mut choices: Vec<(String, String)> = rows.iter().map(|(key, name, _)| (key.to_string(), name.to_string())).collect();
        tell_apart(&mut choices, row, |key| Some(key.to_string()));
        assert_eq!(choices, rows.map(|(key, _, shown)| (key.to_string(), shown)));
    }

    /// The names that a list whose rows have `row` columns shows for the choices `rows`, each a keyword and a name.
    fn names_in_list(rows: &[(&str, &str)], row: usize) -> Vec<String> {
        let mut choices: Vec<(String, String)> = rows.iter().map(|(key, name)| (key.to_string(), name.to_string())).collect();
        tell_apart(&mut choices, row, |key| Some(key.to_string()));
        choices.into_iter().map(|(_, name)| name).collect()
    }

    /// Two names that differ only after the text that a row shows also show their keyword. A wider row shows both names whole,
    /// without a keyword.
    #[test]
    fn names_that_a_row_cuts_after_the_same_text_show_their_keyword() {
        let [paper, board] = ["paper", "board"].map(|end| format!("Heavy card stock for full bleed printing on both sides of coated {end}"));
        let rows = [("StockA", paper.as_str()), ("StockB", board.as_str()), ("Plain", "Plain")];
        let cut = ["Heavy card stock for full… (StockA)", "Heavy card stock for full… (StockB)", "Plain"];
        assert_eq!(names_in_list(&rows, row_columns(800.0)), cut);
        assert_eq!(names_in_list(&rows, row_columns(1600.0)), rows.map(|(_, name)| name));
    }

    /// A Cyrillic letter takes as much room as a Latin one, so a name of 20 characters stays whole beside its keyword.
    #[test]
    fn a_cyrillic_name_is_whole_beside_its_keyword() {
        let name = "Плотная бумага синяя";
        let shown = ["CardA", "CardB"].map(|key| format!("{name} ({key})"));
        assert_eq!(names_in_list(&[("CardA", name), ("CardB", name)], row_columns(800.0)), shown);
    }

    /// A name is cut between two visible characters. A letter stays out of the row when its accent has no room in it, and a
    /// flag stays out when its second half has none.
    #[test]
    fn a_name_is_cut_between_visible_characters() {
        // How many letters stand before the character, and the character: an e with a separate accent, and a flag.
        for (letters, character) in [(30, "e\u{301}"), (28, "\u{1F1E9}\u{1F1EA}")] {
            let start = "n".repeat(letters);
            let name = format!("{start}{character}nnnnnnnn");
            let shown = ["A", "B"].map(|key| format!("{start}… ({key})"));
            assert_eq!(names_in_list(&[("A", name.as_str()), ("B", name.as_str())], row_columns(800.0)), shown);
        }
    }

    /// Two papers of one name fit in the row at each width of the window: with their places in the list in a window of 400
    /// points, with their keywords at 800 points, and with the whole name and the keywords at 1600 points.
    #[test]
    fn driver_papers_of_one_name_fit_at_each_window_width() {
        let name = "Heavy card stock for full bleed printing";
        let keys = ["HeavyCardFullBleedPrintA", "HeavyCardFullBleedPrintB"];
        let [first, second] = keys;
        let papers =
            crate::print::ppd_papers(&format!("*PaperDimension {first}/{name}: \"153 243\"\n*PaperDimension {second}/{name}: \"243 153\"\n"));
        // The width of the window, and how the two rows end.
        let cases = [
            (400.0, ["card… (1)".to_string(), "card… (2)".to_string()]),
            (800.0, keys.map(|key| format!("… ({key})"))),
            (1600.0, keys.map(|key| format!("{name} ({key})"))),
        ];
        for (width, ends) in cases {
            let row = row_columns(width);
            let choices = super::media_choices(&papers, "", row);
            assert_eq!(choices.len(), 3, "the two papers and Custom: {choices:?}");
            for ((_, label), end) in choices.iter().zip(&ends) {
                assert!(columns(label) <= row && label.ends_with(end.as_str()), "{label} at {width} points");
            }
        }
    }

    /// Page sizes of a PPD that share a name show their keyword, and each keeps the keyword that chooses it.
    #[test]
    fn page_sizes_of_one_name_show_their_keyword() {
        // Keyword, name in the PPD (without one, the keyword is the name) and name in the list.
        let rows = [
            ("Card", "", "Card (Card) (Card)"),
            ("CardR", "/Card", "Card (CardR)"),
            ("Special", "/Card (Card)", "Card (Card)"),
            ("Letter", "/US Letter", "US Letter"),
        ];
        let mut ppd = String::from("*PPD-Adobe: \"4.3\"\n");
        for (keyword, name, _) in rows {
            ppd += &format!("*PageSize {keyword}{name}: \"/PageSize[153 243]\"\n");
        }
        let dir = vectorcraft_testkit::TempDir::new("vc-ppd-size-names");
        let path = dir.join("names.ppd");
        std::fs::write(&path, ppd).unwrap();
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let lists = Lists { ppd: ppd_of(&mut app, &path.to_string_lossy()), row: row_columns(800.0), ..Lists::default() };
        let sizes = lists.ppd_sizes();
        let shown: Vec<(&str, &str)> = sizes.iter().map(|(keyword, label)| (keyword.as_str(), label.as_str())).collect();
        assert_eq!(shown, rows.map(|(keyword, _, label)| (keyword, label)));
    }

    /// Driver options that share a name show their key, and choices of one option that share a name show their keyword. The
    /// choice that leaves the option to the printer keeps its name. An option that the driver repeats is listed once, as
    /// its first entry gives it, and its key shows only when another option has its name.
    #[test]
    fn printer_options_of_one_name_show_their_keyword() {
        let choices =
            |rows: &[(&str, &str)]| -> Vec<(String, String)> { rows.iter().map(|(keyword, name)| (keyword.to_string(), name.to_string())).collect() };
        let option = |key: &str, label: &str, rows: &[(&str, &str)]| PrinterOption {
            key: key.into(),
            label: label.into(),
            group: "Paper".into(),
            choices: choices(rows),
            default: String::new(),
        };
        let offered = [
            option("InputSlot", "Source", &[("", "Auto Select"), ("Tray1", "Cassette"), ("Tray2", "Cassette"), ("Auto", "Auto Select")]),
            option("CoverSlot", "Source", &[("Tray2", "Cassette"), ("Default", "Printer Default")]),
            option("InputSlot", "Source", &[("Tray3", "Drawer")]),
            option("Staple", "Finish", &[("None", "Off")]),
            option("Staple", "Finish", &[("Left", "On")]),
        ];
        let text = |value: &Value| value.as_str().unwrap().to_string();
        let shown: Vec<(String, Vec<(String, String)>)> = listed_options(&offered, row_columns(800.0))
            .iter()
            .map(|option| {
                let choices = option["choices"].as_array().unwrap();
                (text(&option["label"]), choices.iter().map(|c| (text(&c["choice"]), text(&c["label"]))).collect())
            })
            .collect();
        let sources = choices(&[("", "Auto Select"), ("Tray1", "Cassette (Tray1)"), ("Tray2", "Cassette (Tray2)"), ("Auto", "Auto Select (Auto)")]);
        let covers = choices(&[("", "Printer Default"), ("Tray2", "Cassette"), ("Default", "Printer Default (Default)")]);
        let finish = choices(&[("", "Printer Default"), ("None", "Off")]);
        let options = [("Source (InputSlot)", sources), ("Source (CoverSlot)", covers), ("Finish", finish)];
        assert_eq!(shown, options.map(|(label, choices)| (label.to_string(), choices)));
    }

    /// The name of an option is whole at each width of the window, because it stands beside its field. The names of its choices
    /// are rows of an open list, so they are cut where the row ends.
    #[test]
    fn a_long_option_name_is_whole_and_the_names_of_its_choices_fit_in_the_row() {
        const NAME: &str = "Heavy card stock for full bleed printing on coated paper";
        let offered = ["StockA", "StockB"].map(|key| PrinterOption {
            key: key.into(),
            label: NAME.into(),
            group: "Paper".into(),
            choices: ["GlossA", "GlossB"].map(|choice| (choice.to_string(), NAME.to_string())).to_vec(),
            default: String::new(),
        });
        for (window, start) in [(800.0, "Heavy card stock for full…"), (1400.0, NAME)] {
            let listed = listed_options(&offered, row_columns(window));
            let names: Vec<&str> = listed.iter().filter_map(|option| option["label"].as_str()).collect();
            assert_eq!(names, [format!("{NAME} (StockA)"), format!("{NAME} (StockB)")], "in a window of {window} points");
            let choices: Vec<&str> = listed[0]["choices"].as_array().unwrap().iter().filter_map(|choice| choice["label"].as_str()).collect();
            let shown = ["Printer Default".to_string(), format!("{start} (GlossA)"), format!("{start} (GlossB)")];
            assert_eq!(choices, shown, "in a window of {window} points");
        }
    }

    /// While a driver's options are being read, the pump looks for them again after a wait. The rows of a frame are drawn
    /// before its pump runs, so the pass that lists the options asks for the next frame at once. The passes after it wait
    /// again.
    #[test]
    fn the_pass_that_lists_the_printer_options_asks_for_the_frame_that_draws_them() {
        use crate::print::{PrintJob, PrintService, Printer, PrinterLookup};

        /// A print service with one printer, whose driver's options are being read while the flag is set.
        struct Reading(std::rc::Rc<std::cell::Cell<bool>>);

        impl PrintService for Reading {
            fn printers(&mut self) -> Vec<Printer> {
                vec![Printer::new("Office").is_default(true)]
            }

            fn print(&mut self, _: &PrintJob) -> Result<String, String> {
                Err("This printer only lists its options.".into())
            }

            fn poll_printer_options(&mut self, _: &str, _: bool) -> PrinterLookup<Vec<PrinterOption>> {
                if self.0.get() {
                    return PrinterLookup::Pending;
                }
                let choices = [("Tray1", "Tray 1"), ("Tray2", "Tray 2")].map(|(choice, name)| (choice.to_string(), name.to_string()));
                PrinterLookup::Ready(vec![PrinterOption {
                    key: "InputSlot".into(),
                    label: "Paper Source".into(),
                    group: "General".into(),
                    choices: choices.to_vec(),
                    default: "Tray1".into(),
                }])
            }
        }

        let reading = std::rc::Rc::new(std::cell::Cell::new(true));
        let services = Services { print: Some(Box::new(Reading(reading.clone()))), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.session.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        app.run("file.print", json!({})).unwrap();
        super::super::tests_print::pump(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        // One pass of the pump, and whether the window draws the next frame at once.
        let asks = |app: &mut VectorcraftApp| {
            let out = crate::testing::part_frame(app, &ctx, Default::default(), |app, _| serve_print_at(app, crate::print::PpdInstant::now()));
            out.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|viewport| viewport.repaint_delay.is_zero())
        };
        let pending = |app: &VectorcraftApp| app.print_dialog.open.as_ref().unwrap().options_pending.clone();
        assert!((0..40).any(|_| !asks(&mut app)), "the pump waits while the options are read");
        assert_eq!(pending(&app).as_deref(), Some("Office"));
        reading.set(false);
        assert!(asks(&mut app), "the next frame draws the listed options");
        assert_eq!(pending(&app), None);
        assert!((0..40).any(|_| !asks(&mut app)), "the pump waits once the options are drawn");
    }

    #[test]
    fn a_paper_from_setup_keeps_a_ppd_size_and_a_flipped_orientation() {
        let kept = PrintSettings { media: Media::A5, orientation: Orientation::LandscapeFlipped, auto_rotate: false, ..Default::default() };
        let shown = |ppd: bool, sheet: Value| {
            let mut fields = fields_of(&kept).unwrap();
            set_sheet(&mut fields, &[], ppd, &sheet);
            (fields.text("media").unwrap().to_string(), fields.text("orientation").unwrap().to_string())
        };
        let own = |media: Media, orientation: Orientation| (media.id().to_string(), orientation.id().to_string());
        // A driver that lists no papers: the dialog's own paper of the size.
        let a4 = json!({"width": 210.0 * 72.0 / 25.4, "height": 297.0 * 72.0 / 25.4, "landscape": true});
        assert_eq!(shown(false, a4.clone()), own(Media::A4, Orientation::LandscapeFlipped));
        assert_eq!(shown(true, a4), own(Media::A5, Orientation::LandscapeFlipped), "a PPD supplies the sizes");
        assert_eq!(shown(false, json!({"landscape": false})), own(Media::A5, Orientation::Portrait));
        for side in [2.0, 14_500.0] {
            let sheet = json!({"width": 300.0, "height": side});
            assert_eq!(shown(false, sheet), own(Media::A5, Orientation::LandscapeFlipped), "Custom can't be {side} pt high");
            let turned = json!({"width": 300.0, "height": side, "custom": true, "landscape": false});
            assert_eq!(shown(false, turned), own(Media::A5, Orientation::Portrait), "the orientation is taken without the size");
        }
        let mut turning = fields_of(&PrintSettings { auto_rotate: true, ..kept.clone() }).unwrap();
        set_sheet(&mut turning, &[], false, &json!({"landscape": true}));
        assert_eq!((turning.bool("autoRotate"), turning.text("orientation")), (Some(false), Some(Orientation::LandscapeFlipped.id())));
        // 0.3 mm wider than A4 is not the A4 that the driver lists.
        let listed = Paper { key: "A4".into(), label: "A4".into(), width: 595.44, height: 841.68, hundredths: None, saved: false };
        assert_eq!(choice_of_size(&[listed], (210.3 * 72.0 / 25.4, 297.0 * 72.0 / 25.4), false), Media::Custom.id());
    }

    #[test]
    fn a_custom_size_from_setup_takes_only_a_paper_of_that_size() {
        let paper = |key: &str, width: f64, height: f64| Paper { key: key.into(), label: key.into(), width, height, hundredths: None, saved: false };
        let mm = |width: f64, height: f64| (width * 72.0 / 25.4, height * 72.0 / 25.4);
        let (wide, a4) = (mm(210.1, 297.0), mm(210.0, 297.0));
        // The driver lists its A4 with the side rounded up to 210.1 mm, and the dialog's A4 that stands for it is 210 mm wide.
        let rounded = [paper("A4", 595.56, 841.89)];
        assert_eq!(choice_of_size(&rounded, wide, false), Media::A4.id());
        assert_eq!(choice_of_size(&rounded, wide, true), Media::Custom.id());
        // The same with the height rounded up to 297.1 mm.
        let (tall, rounded) = (mm(210.0, 297.1), [paper("A4", 595.28, 842.17)]);
        assert_eq!(choice_of_size(&rounded, tall, false), Media::A4.id());
        assert_eq!(choice_of_size(&rounded, tall, true), Media::Custom.id());
        // Without a list, the dialog's own A4.
        assert_eq!(choice_of_size(&[], wide, false), Media::A4.id());
        assert_eq!(choice_of_size(&[], wide, true), Media::Custom.id());
        assert_eq!(choice_of_size(&[], a4, true), Media::A4.id());
        // The settings hold a 104.775 x 241.3 mm envelope as 104.8 x 241.3 mm.
        let envelope = [paper("Envelope", 297.0, 684.0)];
        assert_eq!(choice_of_size(&envelope, mm(104.8, 241.3), true), "printer:Envelope");
        assert_eq!(choice_of_size(&envelope, mm(104.9, 241.3), true), Media::Custom.id());
        assert_eq!(choice_of_size(&envelope, mm(104.9, 241.3), false), "printer:Envelope");
    }

    #[test]
    fn a_paper_of_another_printer_is_the_nearest_of_its_name() {
        let size = |width: u32| {
            let mut size = craft::print::WindowsPaperSize::default();
            size.name = "Envelope".into();
            size.width = width;
            size.height = 241_300;
            size
        };
        let old = crate::print::windows_papers(&[size(104_775)]);
        // Both are within half a point of the paper chosen.
        let papers = crate::print::windows_papers(&[size(104_900), size(104_775)]);
        assert_eq!(same_paper(&old[0], &papers).map(|p| p.key.as_str()), Some("Envelope\t412x950"));
        // Both are 297.07 pt wide, so the one with the key of the paper chosen is kept.
        let old = crate::print::windows_papers(&[size(104_799), size(200_000)]);
        let papers = crate::print::windows_papers(&[size(104_800), size(104_799)]);
        assert_eq!(same_paper(&old[0], &papers).map(|p| p.key.as_str()), Some("Envelope\t412x950"));
    }

    /// Done checks the settings without decoding the images that nothing has tried to decode.
    #[test]
    fn done_keeps_the_settings_without_decoding_the_images() {
        use super::super::tests_print::{hold_confirmation, print_with_manual_jobs, pump, set};

        let (mut app, _jobs) = print_with_manual_jobs(Services::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let (id, png) = place_png(&mut app, 29, 13);
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        // The sheet shown keeps the picture of the whole image, so only Done reads the cut one.
        let cut = cut_png(&mut app, id, png);
        set(&mut app, "choice", json!("done"));
        hold_confirmation(&mut app);
        assert!(app.session.active().unwrap().doc.print_setup.is_none());
        serve_print_at(&mut app, crate::print::PpdInstant::now());
        assert!(app.session.active().unwrap().doc.print_setup.is_some(), "Done keeps the settings");
        assert_eq!(vectorcraft_render::image_known_decodable(&cut), None, "Done decodes nothing");
        let preview = app.session.execute("print.preview", &json!({})).unwrap();
        assert!(names_undecoded(&preview), "the image prints: {preview}");
    }

    /// Without the art of a preview, the pictures of the sheets show the document without the layer of a symbol
    /// that is being edited.
    #[test]
    fn a_sheet_without_a_preview_leaves_out_the_editing_layer() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.session.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let dot = app.session.execute("shape.ellipse", &json!({"x": 40, "y": 20, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.session.execute("symbol.new", &json!({"name": "Dot", "ids": [dot], "keepArt": true})).unwrap();
        app.session.execute("symbol.edit", &json!({"name": "Dot"})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        open.preview = None;
        let st = app.session.active().unwrap();
        let editing = st.doc.symbol_edit.as_ref().expect("the symbol is still being edited").layer;
        let art = printed_art(&open, st);
        assert!(st.doc.node(editing).is_some());
        assert!(art.node(editing).is_none(), "the editing layer does not print");
        assert_eq!(art.layers.len(), 1, "the layer of the page prints");
    }

    /// The dialog's preview decodes no images itself. Once the background check finds one that
    /// can't be decoded, a live region says so and the preview is made again and names it.
    #[test]
    fn print_dialog_names_a_damaged_image_after_checking_it_in_the_background() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.session.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
        let (id, png) = place_png(&mut app, 23, 11);
        cut_png(&mut app, id, png);
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let settings = json!({});
        let named = |layout: Value| names_undecoded(&layout);
        assert!(!named(dialog_preview(&mut app, &mut open, &settings)), "nothing has decoded the image yet");
        let check = open.preview_art.start_image_check(0.0).unwrap();
        assert!(open.preview_art.start_image_check(IMAGE_CHECK_RETRY).is_none(), "one check at a time");
        check();
        app.print_dialog.open = Some(open);
        assert_eq!(image_warning_announcements(&mut app), 1, "the finding enters the live region once");
        let mut open = app.print_dialog.open.take().unwrap();
        assert!(named(dialog_preview(&mut app, &mut open, &settings)));
        assert!(
            !open.preview_art.found_undecodable() && open.preview_art.start_image_check(IMAGE_CHECK_RETRY).is_none(),
            "the preview has the answer"
        );
    }

    /// An image check that finishes in the frame of a refused Print is announced once the dialog stays open.
    #[test]
    fn print_dialog_announces_a_damaged_image_after_print_is_refused() {
        use super::super::tests_print::{hold_confirmation, is_open, print_with_manual_jobs, pump, reopen_linked_print_preview};

        let downloads = std::rc::Rc::new(std::cell::Cell::new(0));
        let captured = downloads.clone();
        let services = Services {
            download: Some(Box::new(move |_, _| {
                captured.set(captured.get() + 1);
                Ok(())
            })),
            ..Default::default()
        };
        let (mut app, _jobs) = print_with_manual_jobs(services);
        let dir = vectorcraft_testkit::TempDir::new("print-refused-damaged-image");
        // The preview watches a linked file only when the document holds a reduced copy of its image.
        reopen_linked_print_preview(&mut app, &dir);
        let (id, png) = place_png(&mut app, 31, 17);
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        cut_png(&mut app, id, png);
        // The preview shown leaves the cut image unchecked, and the check ends just before Print is served.
        let mut open = app.print_dialog.open.take().unwrap();
        let settings = open.preview.take().unwrap().0.settings;
        open.preview_art.clear();
        assert!(!names_undecoded(&dialog_preview(&mut app, &mut open, &settings)), "nothing has decoded the cut image yet");
        open.preview_art.start_image_check(0.0).unwrap()();
        assert!(open.preview_art.found_undecodable() && open.preview_art.watches_links());
        let now = open.links_checked.unwrap();
        app.print_dialog.open = Some(open);

        hold_confirmation(&mut app);
        serve_print_at(&mut app, now);
        assert_eq!(downloads.get(), 0, "the new preview needs review before it prints");
        assert!(is_open(&app));
        let open = app.print_dialog.open.as_ref().unwrap();
        assert!(names_undecoded(&open.preview.as_ref().unwrap().1.as_ref().as_ref().unwrap().0));
        assert_eq!(image_warning_announcements(&mut app), 1, "the warning held back by Print is announced once");
    }

    #[test]
    fn print_dialog_rebuilds_sheet_textures_after_save_as() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let dir = vectorcraft_testkit::TempDir::new("print-dialog-save-as");
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        let (source, saved) = super::super::tests_print::linked_print_document(&mut app, &dir);
        let moved = dir.join("moved");
        std::fs::create_dir(&moved).unwrap();
        std::fs::rename(&source, moved.join("photo.png")).unwrap();
        app.session.execute("document.open", &json!({"path": saved})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let state = app.session.active().unwrap();
        let stamp = (state.uid, state.revision);
        let now = crate::print::PpdInstant::now();
        let plain = json!({});
        let marked = json!({"marks": {"trim": true}});
        let warning = "linked image output as its preview";
        for settings in [&plain, &marked] {
            assert!(load_preview(&mut app, &mut open, settings, false, stamp, now));
            let preview = open.preview.as_ref().unwrap().1.clone();
            let (layout, _) = preview.as_ref().as_ref().unwrap();
            assert!(layout["warnings"].to_string().contains(warning), "{layout}");
            print_sheet(&mut app, &mut open, layout, 0, settings).unwrap();
        }
        assert!(open.art.is_some() && open.marked.is_some());
        app.session.execute("document.save", &json!({"path": moved.join("job.vectorcraft")})).unwrap();
        let state = app.session.active().unwrap();
        assert_eq!((state.uid, state.revision), stamp);
        assert!(load_preview(&mut app, &mut open, &marked, false, stamp, now));
        assert!(open.art.is_none() && open.marked.is_none(), "both textures belonged to the old link base");
        let preview = open.preview.as_ref().unwrap().1.clone();
        let (layout, _) = preview.as_ref().as_ref().unwrap();
        assert!(!layout["warnings"].to_string().contains(warning), "{layout}");
        assert!(print_sheet(&mut app, &mut open, layout, 0, &marked).is_some());
        assert!(open.marked.is_some() && !marked_preview::failed(&open));
    }

    fn serve_print_at(app: &mut VectorcraftApp, now: crate::print::PpdInstant) {
        let ctx = app.ui_ctx.clone().unwrap();
        let dialogs = app.dialogs().unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        assert!(serve(app, &ctx, &dialogs, &mut open, now));
        app.print_dialog.open = Some(open);
    }

    #[test]
    fn print_confirmation_requires_review_after_save_as_changes_link_base() {
        use super::super::tests_print::{confirm, hold_confirmation, is_open, linked_print_document, print_with_manual_jobs, pump};

        let downloads = std::rc::Rc::new(std::cell::Cell::new(0));
        let captured = downloads.clone();
        let services = Services {
            download: Some(Box::new(move |_, _| {
                captured.set(captured.get() + 1);
                Ok(())
            })),
            ..Default::default()
        };
        let (mut app, jobs) = print_with_manual_jobs(services);
        let dir = vectorcraft_testkit::TempDir::new("print-confirm-save-as");
        let (source, saved) = linked_print_document(&mut app, &dir);
        let moved = dir.join("moved");
        std::fs::create_dir(&moved).unwrap();
        std::fs::rename(source, moved.join("photo.png")).unwrap();
        app.session.execute("document.open", &json!({"path": saved})).unwrap();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        let open = app.print_dialog.open.as_mut().unwrap();
        let prior = open.preview.as_ref().unwrap().1.clone();
        let warning = "linked image output as its preview";
        assert!(prior.as_ref().as_ref().unwrap().0["warnings"].to_string().contains(warning));
        let now = open.links_checked.unwrap();

        let revision = app.session.active().unwrap().revision;
        app.session.execute("document.save", &json!({"path": moved.join("job.vectorcraft")})).unwrap();
        assert_eq!(app.session.active().unwrap().revision, revision);
        hold_confirmation(&mut app);
        serve_print_at(&mut app, now);
        assert_eq!(jobs.waiting(), 0, "the replacement preview cannot start verification on the first confirmation");
        assert_eq!(downloads.get(), 0);
        assert!(is_open(&app));
        let current = &app.print_dialog.open.as_ref().unwrap().preview.as_ref().unwrap().1;
        assert!(!current.as_ref().as_ref().unwrap().0["warnings"].to_string().contains(warning));
        confirm(&mut app);
        assert!(jobs.run_next());
        pump(&mut app);
        assert_eq!(downloads.get(), 1);
    }

    #[test]
    fn print_output_keeps_verified_artwork_after_the_link_changes() {
        use super::super::tests_print::{print_with_manual_jobs, pump, reopen_linked_print_preview};

        let written = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let captured = written.clone();
        let services = Services {
            download: Some(Box::new(move |_, bytes| {
                captured.borrow_mut().push(bytes.to_vec());
                Ok(())
            })),
            ..Default::default()
        };
        let (mut app, _) = print_with_manual_jobs(services);
        let dir = vectorcraft_testkit::TempDir::new("print-verified-art");
        let source = reopen_linked_print_preview(&mut app, &dir);
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        let open = app.print_dialog.open.as_ref().unwrap();
        let verified = open.preview.as_ref().unwrap().1.clone();
        let verified = verified.as_ref().as_ref().unwrap();
        assert!(!open.preview_art.submission_link_check().unwrap()());
        // Change the source after verification and the dialog's last freshness gate.
        std::fs::remove_file(source).unwrap();

        for (format, signature) in [("pdf", &b"%PDF-"[..]), ("postscript", &b"%!PS-Adobe"[..])] {
            let job = json!({"settings": verified.0["settings"], "format": format, "toFile": true});
            let reply = crate::print::run_with_preview(&mut app, &job, Some(verified)).unwrap();
            let warning = "linked image output as its preview";
            assert!(!reply["warnings"].to_string().contains(warning), "{format} reloaded the source: {reply}");
            assert!(written.borrow().last().unwrap().starts_with(signature));
            let live = crate::print::run(&mut app, &job).unwrap();
            assert!(live["warnings"].to_string().contains(warning), "{format}: {live}");
        }
    }

    #[test]
    fn print_output_keeps_verified_paper_after_the_ppd_changes() {
        use super::super::tests_print::{print_with_manual_jobs, pump, set};

        let services = Services { download: Some(Box::new(|_, _| Ok(()))), ..Default::default() };
        let (mut app, _) = print_with_manual_jobs(services);
        let dir = vectorcraft_testkit::TempDir::new("print-verified-paper");
        let ppd = dir.join("paper.ppd");
        std::fs::write(&ppd, "*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[200 300]\"\n*ImageableArea A: \"10 20 180 280\"\n").unwrap();
        app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "ppd.path", json!(ppd));
        pump(&mut app);
        let verified = app.print_dialog.open.as_ref().unwrap().preview.as_ref().unwrap().1.clone();
        let verified = verified.as_ref().as_ref().unwrap();
        assert_eq!(verified.0["ppd"]["width"], 200.0);
        std::fs::remove_file(ppd).unwrap();
        let job = json!({"settings": verified.0["settings"], "format": "postscript", "toFile": true});
        assert!(crate::print::run(&mut app, &job).is_err(), "a new print resolves the missing PPD");
        let result = crate::print::run_with_preview(&mut app, &job, Some(verified)).unwrap();
        assert!(result["pages"].as_u64().is_some_and(|pages| pages > 0), "{result}");
    }

    #[test]
    fn print_confirmation_checks_ppd_contents_before_submitting() {
        assert_ppd_change_requires_review(true);
    }

    #[test]
    fn print_confirmation_requires_review_when_the_ppd_preview_refreshes() {
        assert_ppd_change_requires_review(false);
    }

    fn assert_ppd_change_requires_review(preserve_metadata: bool) {
        use super::super::tests_print::{confirm, hold_confirmation, is_open, pump};

        let downloads = std::rc::Rc::new(std::cell::Cell::new(0));
        let captured = downloads.clone();
        let services = Services {
            download: Some(Box::new(move |_, _| {
                captured.set(captured.get() + 1);
                Ok(())
            })),
            ..Default::default()
        };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        let dir = vectorcraft_testkit::TempDir::new("vc-confirm-ppd");
        let path = dir.join("fixture.ppd");
        let ppd = |width| format!("*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[{width} 800]\"\n");
        std::fs::write(&path, ppd(600)).unwrap();
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("print.setup", json!({"settings": {"ppd": {"path": path}, "autoRotate": false}})).unwrap();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        let open = app.print_dialog.open.as_mut().unwrap();
        let now = open.links_checked.unwrap();
        let width = |open: &Open| open.preview.as_ref().unwrap().1.as_ref().as_ref().unwrap().0["sheets"][0]["width"].as_f64().unwrap();
        let original = width(open);

        std::fs::write(&path, if preserve_metadata { ppd(900) } else { ppd(1000) }).unwrap();
        if preserve_metadata {
            // Model a rewrite that the periodic metadata poll cannot distinguish.
            open.ppd_stamp = open.ppd_watch.hold_digest(path.to_str().unwrap());
            open.preview.as_mut().unwrap().0.ppd = open.ppd_stamp.clone();
        }
        hold_confirmation(&mut app);
        serve_print_at(&mut app, now);
        assert_eq!(downloads.get(), 0, "a PPD rewrite needs review before submission (preserved metadata: {preserve_metadata})");
        assert!(is_open(&app));
        pump(&mut app);
        assert!(width(app.print_dialog.open.as_ref().unwrap()) > original);
        confirm(&mut app);
        assert_eq!(downloads.get(), 1, "confirming the new preview prints it");
    }

    #[test]
    fn print_dialog_rechecks_links_after_the_worker_finishes() {
        use super::super::tests_print::{confirm, is_open, print_with_manual_jobs, pump, reopen_linked_print_preview};
        let downloads = std::rc::Rc::new(std::cell::Cell::new(0));
        let captured = downloads.clone();
        let services = Services {
            download: Some(Box::new(move |_, _| {
                captured.set(captured.get() + 1);
                Ok(())
            })),
            ..Default::default()
        };
        let (mut app, jobs) = print_with_manual_jobs(services);
        let dir = vectorcraft_testkit::TempDir::new("print-dialog-link-handoff");
        let source = reopen_linked_print_preview(&mut app, &dir);
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        confirm(&mut app);
        assert!(jobs.run_next());
        std::fs::remove_file(&source).unwrap();
        let now = app.print_dialog.open.as_ref().unwrap().links_checked.unwrap();
        serve_print_at(&mut app, now);
        assert_eq!(downloads.get(), 0, "a file changed after the check, within the metadata polling interval");
        assert!(is_open(&app));
        pump(&mut app);
        confirm(&mut app);
        assert!(jobs.run_next());
        pump(&mut app);
        assert_eq!(downloads.get(), 1, "confirming the new preview prints it");
    }

    #[test]
    fn print_dialog_can_retry_after_link_verification_stops() {
        use super::super::tests_print::{confirm, is_open, print_with_manual_jobs, pump, reopen_linked_print_preview};

        let downloads = std::rc::Rc::new(std::cell::Cell::new(0));
        let captured = downloads.clone();
        let services = Services {
            download: Some(Box::new(move |_, _| {
                captured.set(captured.get() + 1);
                Ok(())
            })),
            ..Default::default()
        };
        let (mut app, jobs) = print_with_manual_jobs(services);
        let dir = vectorcraft_testkit::TempDir::new("print-dialog-link-worker-stops");
        reopen_linked_print_preview(&mut app, &dir);
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        confirm(&mut app);

        let (tx, stopped) = mpsc::channel();
        drop(tx);
        app.print_dialog.open.as_mut().unwrap().submission.as_mut().unwrap().changed = stopped;
        pump(&mut app);
        assert!(is_open(&app));
        assert_eq!(downloads.get(), 0, "a stopped check cannot submit the job");

        assert!(jobs.run_next(), "drain the abandoned result");
        confirm(&mut app);
        assert!(jobs.run_next(), "Print starts a fresh check");
        pump(&mut app);
        assert_eq!(downloads.get(), 1, "a successful retry submits the job once");
    }

    const LINKED_INK: &str = "Recovered Press Spot";

    fn linked_print_preview_fixture(dir: &vectorcraft_testkit::TempDir) -> (VectorcraftApp, Open, std::path::PathBuf, Vec<u8>) {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint, Swatch};
        use vectorcraft_doc::{Appearance, Document, Node};

        let source = dir.join("original.vectorcraft");
        let alternate = dir.join("alternate.vectorcraft");
        let saved = dir.join("parent.vectorcraft");
        let ink = LINKED_INK;
        let color = Color::cmyk(0.0, 0.7, 0.9, 0.1);
        let mut child = Document::new(100.0, 100.0);
        child.swatches.push(Swatch { name: ink.into(), paint: Paint::solid(color), global: true, spot: true });
        let paint = Paint::Solid { color, swatch: Some(ink.into()), tint: 1.0 };
        let id = child.alloc_id();
        let path = craft_geom::shapes::rectangle(DRect::new(10.0, 10.0, 90.0, 90.0));
        child.insert(Some(child.layers[0].id), 0, Node::path(id, path, Appearance::basic(paint, Paint::None, 0.0))).unwrap();
        let bytes = vectorcraft_format::save_file(&child);
        std::fs::write(&source, &bytes).unwrap();
        std::fs::write(&alternate, &bytes).unwrap();

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        let s = &mut app.session;
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("file.place", &json!({"path": source, "at": [50, 50]})).unwrap();
        let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
        s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
        s.execute("file.place", &json!({"path": alternate, "at": [150, 50]})).unwrap();
        s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.retain(|swatch| swatch.name != ink);
        s.execute("document.save", &json!({"path": saved})).unwrap();
        std::fs::remove_file(&source).unwrap();
        std::fs::remove_file(&alternate).unwrap();
        s.execute("document.open", &json!({"path": saved})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let open = app.print_dialog.open.take().unwrap();
        (app, open, alternate, bytes)
    }

    #[test]
    fn print_dialog_refreshes_when_linked_art_changes() {
        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let dir = vectorcraft_testkit::TempDir::new("print-dialog-link-refresh");
        let (mut app, mut open, alternate, bytes) = linked_print_preview_fixture(&dir);
        let st = app.session.active().unwrap();
        let stamp = (st.uid, st.revision);
        let settings = json!({"output": {"mode": "separations"}, "marks": {"trim": true}});
        let mut now = crate::print::PpdInstant::now();
        for (file, recovered) in [
            (None, false),
            (Some(bytes.as_slice()), true),
            (Some(b"changed content".as_slice()), false),
            (Some(bytes.as_slice()), true),
            (None, false),
        ] {
            if let Some(file) = file {
                std::fs::write(&alternate, file).unwrap();
            } else if alternate.exists() {
                std::fs::remove_file(&alternate).unwrap();
            }
            assert!(load_preview(&mut app, &mut open, &settings, false, stamp, now));
            assert!(open.marked.is_none(), "link changes invalidate the rendered marks job");
            let pv = open.preview.as_ref().unwrap().1.as_ref().as_ref().unwrap().0.clone();
            assert_eq!(pv["warnings"].to_string().contains("placed document output as its preview"), !recovered);
            assert_eq!(pv["documentInks"].to_string().contains(LINKED_INK), recovered);
            let _sheet = print_sheet(&mut app, &mut open, &pv, 0, &settings).expect("the refreshed preview has a sheet");
            assert!(open.marked.is_some() && !marked_preview::failed(&open), "marks use the refreshed print layout");
            now += LINK_RECHECK;
        }
    }

    #[test]
    fn print_dialog_reuses_linked_art_for_layout_and_format_changes() {
        let dir = vectorcraft_testkit::TempDir::new("print-dialog-layout-reuses-art");
        let (mut app, mut open, alternate, bytes) = linked_print_preview_fixture(&dir);
        std::fs::write(&alternate, &bytes).unwrap();
        let st = app.session.active().unwrap();
        let stamp = (st.uid, st.revision);
        let settings = json!({"output": {"mode": "separations"}});
        let now = crate::print::PpdInstant::now();
        load_preview(&mut app, &mut open, &settings, false, stamp, now);
        let preview = open.preview.as_ref().unwrap().1.clone();
        let (_, art) = preview.as_ref().as_ref().unwrap();
        let (key, recovered) = art.doc.images.iter().find(|(_, blob)| blob.bytes.as_slice() == bytes).unwrap();
        let placed = json!({"output": {"mode": "separations"}, "copies": 2, "placement": {"x": 15.0}});
        for (settings, postscript) in [(json!({"output": {"mode": "separations"}, "copies": 2}), false), (placed.clone(), false), (placed, true)] {
            assert!(load_preview(&mut app, &mut open, &settings, postscript, stamp, now));
            let (pv, art) = open.preview.as_ref().unwrap().1.as_ref().as_ref().unwrap();
            assert!(pv["pages"].as_u64().unwrap() > 1);
            assert!(Arc::ptr_eq(&art.doc.images[key].bytes, &recovered.bytes), "the preview reread the linked original");
        }
    }

    #[test]
    fn recovered_spot_art_appears_on_the_print_dialog_plate() {
        let dir = vectorcraft_testkit::TempDir::new("print-dialog-recovered-spot");
        let (mut app, mut open, alternate, bytes) = linked_print_preview_fixture(&dir);
        std::fs::write(&alternate, bytes).unwrap();
        let st = app.session.active().unwrap();
        let stamp = (st.uid, st.revision);
        let settings = json!({"output": {"mode": "separations"}});
        load_preview(&mut app, &mut open, &settings, false, stamp, crate::print::PpdInstant::now());
        let preview = open.preview.as_ref().unwrap().1.clone();
        let (pv, _) = preview.as_ref().as_ref().unwrap();
        let index = pv["sheets"].as_array().unwrap().iter().position(|sheet| sheet["ink"] == LINKED_INK).unwrap();
        print_sheet(&mut app, &mut open, pv, index, &settings).unwrap();
        let texture = open.art.as_ref().unwrap().1.id();
        let ctx = app.ui_ctx.as_ref().unwrap();
        let mut delta = ctx.tex_manager().write().take_delta();
        let updated = delta.set.get(&texture).unwrap().last().unwrap();
        let egui::ImageData::Color(image) = &updated.image;
        let [w, h] = image.size;
        let left = image.pixels[h / 2 * w + w / 4].r();
        let right = image.pixels[h / 2 * w + w * 3 / 4].r();
        delta.clear();
        assert!(left < right, "the recovered plate draws ink only on the left: {left} vs {right}");
    }

    #[test]
    fn composite_print_preview_shows_simulated_overprints() {
        check_composite_preview(false, false);
    }

    #[test]
    fn composite_print_preview_simulates_overprints_in_every_copy() {
        check_composite_preview(true, false);
        check_composite_preview(true, true);
    }

    fn check_composite_preview(copies_per_sheet: bool, trim_marks: bool) {
        use craft::print::ui::SheetContent;

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("file.new", json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
        for (x, color) in [(10, "#00ffff"), (40, "#ffff00")] {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
            app.run("paint.setStroke", json!({"ids": [id], "none": true})).unwrap();
            if x == 40 {
                app.run("object.setOverprint", json!({"ids": [id], "fill": true})).unwrap();
            }
        }
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let mut pictures = std::collections::HashMap::new();
        let mut pixels = |overprints| {
            // Leave room for two artboards, their trim marks on all sides, and the gutter.
            let settings = json!({
                "media": "custom", "width": 530, "height": 165, "autoRotate": false,
                "copiesPerSheet": copies_per_sheet, "gutter": 10, "advanced": {"overprints": overprints},
                "marks": {"trim": trim_marks},
            });
            let preview = app.session.execute("print.preview", &json!({"settings": settings})).unwrap();
            let sheet = print_sheet(&mut app, &mut open, &preview, 0, &settings).expect("a sheet preview");
            assert!(!marked_preview::failed(&open), "the marked preview must render with simulated artwork");
            let SheetContent::Image { image: bounds, picture, .. } = sheet.content else { panic!("the preview shows the art") };
            let mut delta = app.ui_ctx.as_ref().unwrap().tex_manager().write().take_delta();
            if let Some(last) = delta.set.get(&picture.id).and_then(|deltas| deltas.last()) {
                pictures.insert(picture.id, last.image.clone());
            }
            delta.clear();
            let egui::ImageData::Color(image) = &pictures[&picture.id];
            let [width, height] = image.size;
            let copies = match preview["sheets"][0]["copies"].as_array() {
                Some(copies) => copies.iter().map(|copy| egui_rect(&rect_of(copy).unwrap())).collect::<Vec<_>>(),
                None => vec![bounds],
            };
            assert_eq!(copies.len(), if copies_per_sheet { 2 } else { 1 }, "trim marks enabled: {trim_marks}");
            let samples = copies
                .iter()
                .map(|copy| {
                    let overlap = copy.min + egui::vec2(copy.width() * 55.0 / 200.0, copy.height() * 30.0 / 100.0);
                    assert!(bounds.contains(overlap), "the texture covers the overlap in every copy");
                    let x = ((overlap.x - bounds.min.x) / bounds.width() * width as f32) as usize;
                    let y = ((overlap.y - bounds.min.y) / bounds.height() * height as f32) as usize;
                    image.pixels[y * width + x]
                })
                .collect::<Vec<_>>();
            (picture.id, samples)
        };
        let (discard, yellow) = pixels("discard");
        let (simulate, green) = pixels("simulate");
        for (&yellow, &green) in yellow.iter().zip(&green) {
            assert!(yellow.r() > 192 && yellow.g() > 192 && yellow.b() < 64, "Discard shows the yellow foreground: {yellow:?}");
            let other_channels = green.r().max(green.b());
            assert!(green.g() > 128 && green.g().saturating_sub(other_channels) >= 80, "Simulate shows the green ink overlap: {green:?}");
        }
        assert_ne!(discard, simulate, "changing the overprint mode redraws the composite");
        assert_eq!(pixels("simulate").0, simulate, "an unchanged overprint mode reuses its texture");
        assert_eq!(pixels("discard").1, yellow, "switching back to Discard restores the yellow foreground");
    }

    #[test]
    fn fractional_copy_grid_reuses_texture_after_placement_changes() {
        use craft::print::ui::SheetContent;

        // The two copies and their gutter span 128 pt, putting the short raster side at 32.5 pixels before rounding.
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("file.new", json!({"width": 58, "height": 4.0625})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let mut settings = json!({"media": "custom", "width": 140, "height": 8, "autoRotate": false, "copiesPerSheet": true, "gutter": 12});
        let preview = dialog_preview(&mut app, &mut open, &settings);
        let original = print_sheet(&mut app, &mut open, &preview, 0, &settings).unwrap();
        let SheetContent::Image { image, picture, .. } = original.content else { panic!("expected artwork") };
        for y in [12.01, 3.03] {
            settings["placement"] = json!({"origin": "center", "x": 12, "y": y});
            let preview = dialog_preview(&mut app, &mut open, &settings);
            let shifted = print_sheet(&mut app, &mut open, &preview, 0, &settings).unwrap();
            let SheetContent::Image { image: shifted_image, picture: shifted_picture, .. } = shifted.content else { panic!("expected artwork") };
            assert_ne!(image.min, shifted_image.min);
            assert_eq!(picture.id, shifted_picture.id, "fractional copies keep their texture when moved");
        }
        settings["gutter"] = json!(18.0);
        let preview = dialog_preview(&mut app, &mut open, &settings);
        let changed = print_sheet(&mut app, &mut open, &preview, 0, &settings).unwrap();
        let SheetContent::Image { picture: changed_picture, .. } = changed.content else { panic!("expected artwork") };
        assert_ne!(picture.id, changed_picture.id, "a new grid requires a new texture");
        *app.session = Session::new();
        assert!(print_sheet(&mut app, &mut open, &preview, 0, &settings).is_none(), "a closed document cannot reuse the grid");
    }

    #[test]
    fn copy_grid_leaves_single_copies_alone_and_refuses_empty_art() {
        let art = DRect::new(0.0, 0.0, 20.0, 30.0);
        let offsets = [Vec2::ZERO, Vec2::new(25.0, 0.0)];
        assert!(CopyGrid::new(art, &[]).is_none());
        assert!(CopyGrid::new(art, &offsets[..1]).is_none());
        assert!(CopyGrid::new(DRect::new(0.0, 0.0, 0.0, 30.0), &offsets).is_none());
        assert!(CopyGrid::new(art, &offsets).is_some());
    }

    #[test]
    fn thin_boundary_copies_remain_inside_the_texture_on_both_axes() {
        for vertical in [false, true] {
            let (art, step) = if vertical {
                (DRect::new(0.0, 0.0, 10.0, 1.0), Vec2::new(0.0, 701.0))
            } else {
                (DRect::new(0.0, 0.0, 1.0, 10.0), Vec2::new(701.0, 0.0))
            };
            let offsets: Vec<_> = (0..20).map(|i| step * f64::from(i)).collect();
            let (_, grid) = CopyGrid::new(art, &offsets).unwrap();
            let painted = grid.paint(&egui::ColorImage::filled([1, 1], egui::Color32::RED));
            assert_eq!(painted.pixels.last(), Some(&egui::Color32::RED), "the final copy survives rounding on either axis");
            assert!(painted.pixels.contains(&egui::Color32::TRANSPARENT), "gutters stay empty");
            for &(x, y) in &grid.offsets {
                assert!(x >= 0 && y >= 0);
                assert!(x + i64::from(grid.copy_size[0]) <= i64::from(grid.size[0]));
                assert!(y + i64::from(grid.copy_size[1]) <= i64::from(grid.size[1]));
            }
        }
    }

    #[test]
    fn asymmetric_print_preview_art_follows_the_page_transform() {
        use craft::print::ui::SheetContent;

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("file.new", json!({"width": 100, "height": 60})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#e00000", "ids": [id]})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let mut images = std::collections::HashMap::new();
        for (name, orientation, emulsion, transverse, (u, v)) in [
            ("normal", "portrait", "up", false, (0.2, 1.0 / 3.0)),
            ("emulsion down", "portrait", "down", false, (0.8, 1.0 / 3.0)),
            ("flipped", "portraitFlipped", "up", false, (0.8, 2.0 / 3.0)),
            ("transverse", "portrait", "up", true, (2.0 / 3.0, 0.2)),
            ("mirrored transverse", "portrait", "down", true, (2.0 / 3.0, 0.8)),
        ] {
            let settings = json!({"autoRotate": false, "orientation": orientation, "transverse": transverse, "output": {"emulsion": emulsion}});
            let st = app.session.doc().unwrap();
            let stamp = (st.uid, st.revision);
            load_preview(&mut app, &mut open, &settings, false, stamp, crate::print::PpdInstant::now());
            let preview = open.preview.as_ref().unwrap().1.clone();
            let (preview, _) = preview.as_ref().as_ref().unwrap();
            let sheet = print_sheet(&mut app, &mut open, preview, 0, &settings).expect("a sheet preview");
            let SheetContent::Image { picture, .. } = sheet.content else { panic!("the preview shows a picture") };
            let mut delta = app.ui_ctx.as_ref().unwrap().tex_manager().write().take_delta();
            for (id, deltas) in &delta.set {
                if let Some(last) = deltas.last() {
                    images.insert(*id, last.image.clone());
                }
            }
            delta.clear();
            let egui::ImageData::Color(image) = &images[&picture.id];
            let [width, height] = image.size;
            let pixel = image.pixels[(v * height as f64) as usize * width + (u * width as f64) as usize];
            assert!(pixel.r() > 160 && pixel.g() < 50 && pixel.b() < 50, "{name}: the red patch follows the page transform, got {pixel:?}");
        }
    }

    /// Changing stroke trimming redraws the same sheet even when the document revision stays put.
    #[test]
    fn art_texture_cache_tracks_stroke_trimming() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let area = DRect::new(0.0, 0.0, 100.0, 100.0);
        let layers = PrintSettings::default().print_layers;
        let mut draw = |trim| {
            with_trim_inner_lobes(trim, || {
                let key = art_key(app.session.active().unwrap(), layers, area, None, false, (PixelOrder::default(), None)).unwrap();
                art_texture(&app, &mut open, area, None, key).unwrap().id()
            })
        };
        let original = draw(false);
        assert_eq!(draw(false), original);
        assert_ne!(draw(true), original);
    }

    #[test]
    fn copies_per_sheet_preview_paints_every_mirrored_copy() {
        use craft::print::ui::SheetContent;

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let shape = app.run("shape.rectangle", json!({"x": 10, "y": 0, "width": 30, "height": 100})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#e00000", "ids": [shape]})).unwrap();
        app.run("paint.setStroke", json!({"none": true, "ids": [shape]})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let settings = json!({"media": "custom", "width": 240, "height": 120, "autoRotate": false, "copiesPerSheet": true, "gutter": 10, "output": {"emulsion": "down"}});
        let preview = dialog_preview(&mut app, &mut open, &settings);
        let copies = preview["sheets"][0]["copies"].as_array().expect("the sheet has copies");
        assert_eq!(copies.len(), 2);
        let sheet = print_sheet(&mut app, &mut open, &preview, 0, &settings).expect("a sheet with art");
        let SheetContent::Image { image, picture, .. } = sheet.content else { panic!("the print preview shows a picture") };
        let mut delta = app.ui_ctx.as_ref().unwrap().tex_manager().write().take_delta();
        let texture =
            delta.set.iter().find(|(id, _)| **id == picture.id).and_then(|(_, deltas)| deltas.last()).expect("the preview uploads its new picture");
        let egui::ImageData::Color(colors) = texture.image.clone();
        delta.clear();
        for copy in copies {
            let copy = egui_rect(&rect_of(copy).unwrap());
            let center = copy.center() + egui::vec2(copy.width() * 0.25, 0.0);
            assert!(image.contains(center), "the preview image covers this copy: {center:?} in {image:?}");
            let u = (center.x - image.min.x) / image.width();
            let v = (center.y - image.min.y) / image.height();
            let pixel = colors.pixels[(v * colors.size[1] as f32) as usize * colors.size[0] + (u * colors.size[0] as f32) as usize];
            assert!(pixel.r() > 160 && pixel.g() < 50 && pixel.b() < 50, "the artwork is visible in each copy: {pixel:?}");
        }
        let mut moved = settings;
        moved["placement"] = json!({"origin": "center", "x": 12, "y": 3});
        let preview = dialog_preview(&mut app, &mut open, &moved);
        let shifted = print_sheet(&mut app, &mut open, &preview, 0, &moved).expect("a moved sheet");
        let SheetContent::Image { image: new_image, picture: same_picture, .. } = shifted.content else { panic!("the preview shows a picture") };
        assert_ne!(image.min, new_image.min, "placement moves the grid on the paper");
        assert_eq!(same_picture.id, picture.id, "moving a grid reuses its painted picture");
    }

    #[test]
    fn a_print_copy_keeps_its_art_outside_the_paper_until_it_can_be_dragged_into_view() {
        let sheet = json!({"transform": [1, 0, 0, 1, 150, 0], "copyOffsets": [[0, 0], [-180, -30]]});
        let (image, _, grid) = sheet_art(&sheet, DRect::new(0.0, 0.0, 40.0, 40.0)).unwrap();
        let art = egui::ColorImage::new([2, 2], vec![egui::Color32::RED, egui::Color32::GREEN, egui::Color32::GREEN, egui::Color32::BLUE]);
        let paint = grid.unwrap().paint(&art);
        let off_paper = DRect::new(-30.0, -30.0, 10.0, 10.0);
        assert!(image.contains_rect(egui_rect(&off_paper)), "the image retains the off-paper part of the copy while it moves");
        assert!(paint.size.iter().all(|side| *side <= ART_PX as usize), "the copy grid never exceeds the preview resolution");
        assert_eq!(paint.pixels.first(), Some(&egui::Color32::RED), "the off-paper corner retains its source pixels");
    }

    /// The art the dialog prepares is what prints. While the Dimension tool waits for its second
    /// point, it is made from the type laid out in the fonts now, and the open document stays.
    #[test]
    fn the_prepared_art_has_type_laid_out_in_the_fonts_now_between_a_tools_clicks() {
        use vectorcraft_doc::{Document, NodeId, NodeKind, TextKind};
        use vectorcraft_engine::ViewInfo;
        use vectorcraft_engine::tools::{PointerEvent, PointerKind};
        let height = |doc: &Document, id: NodeId| {
            let Some(NodeKind::Text(text)) = doc.node(id).map(|node| &node.kind) else { panic!("no type object {id:?}") };
            let TextKind::Area { frame } = &text.kind else { panic!("{id:?} is not area type") };
            frame.bounds().unwrap().height()
        };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("file.new", json!({"width": 600, "height": 600})).unwrap();
        let area = json!({"width": 170, "height": 40, "fit": "autoHeight"});
        let story = json!({"x": 10, "y": 10, "text": "word ".repeat(40), "size": 13, "area": area});
        let id = NodeId(app.run("text.create", story).unwrap()["id"].as_u64().unwrap());
        let laid_out = height(&app.session.doc().unwrap().doc, id);
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let view = ViewInfo::default();
        app.session.select_tool("dimension", view).unwrap();
        for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(kind, 400.0, 400.0), view).unwrap();
        }
        assert!(app.session.tool_busy(), "the first point waits for the second");
        // A frame as other fonts sized it.
        let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        if let Some(NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind)
            && let TextKind::Area { frame } = &mut text.kind
        {
            *frame = craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&DRect::new(0.0, 0.0, 170.0, 500.0), 0.1));
        }
        doc.type_measured.set(0);
        let shown = app.session.doc().unwrap().doc.clone();
        assert_ne!(height(&shown, id), laid_out);
        dialog_preview(&mut app, &mut open, &json!({}));
        let preview = open.preview.as_ref().unwrap().1.clone();
        let (_, art) = preview.as_ref().as_ref().unwrap();
        assert!((height(&art.doc, id) - laid_out).abs() < 0.01, "the sheet has the frame the other fonts sized: {}", height(&art.doc, id));
        assert!(app.session.tool_busy() && Arc::ptr_eq(&app.session.doc().unwrap().doc, &shown), "the open document was replaced");
    }

    #[test]
    fn plate_texture_cache_tracks_ink_settings_and_composite_and_handles_missing_state() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let st = app.session.doc().unwrap();
        let stamp = (st.uid, st.revision);
        load_preview(&mut app, &mut open, &json!({}), false, stamp, crate::print::PpdInstant::now());
        let area = DRect::new(0.0, 0.0, 100.0, 100.0);
        let mut set = PrintSettings::default();
        set.output.mode = OutputMode::Separations;
        let texture = |app: &VectorcraftApp, open: &mut Open, set: &PrintSettings, ink: Option<&str>, simulate: bool| {
            let plate = ink.map(|ink| (set.clone(), ink));
            let key = art_key(app.session.active()?, set.print_layers, area, plate.as_ref(), simulate, (PixelOrder::default(), None))?;
            art_texture(app, open, area, plate, key).map(|texture| texture.id())
        };
        let cyan = texture(&app, &mut open, &set, Some("Cyan"), false).unwrap();
        let same = texture(&app, &mut open, &set, Some("Cyan"), false).unwrap();
        assert_eq!(cyan, same, "an unchanged plate reuses its texture");
        let magenta = texture(&app, &mut open, &set, Some("Magenta"), false).unwrap();
        assert_ne!(cyan, magenta, "changing ink redraws the plate");
        set.color.preserve_numbers = !set.color.preserve_numbers;
        let color = texture(&app, &mut open, &set, Some("Magenta"), false).unwrap();
        assert_ne!(magenta, color, "changing color settings redraws the plate");
        set.output.overprint_black = true;
        let output = texture(&app, &mut open, &set, Some("Magenta"), false).unwrap();
        assert_ne!(color, output, "changing output settings redraws the plate");
        let composite = texture(&app, &mut open, &set, None, false).unwrap();
        assert_ne!(output, composite, "composite art cannot reuse a plate");
        app.ui_ctx = None;
        assert!(texture(&app, &mut open, &set, None, true).is_none(), "a different composite mode requires a rebuilt texture");
        assert_eq!(texture(&app, &mut open, &set, None, false), Some(composite), "a failed upload preserves the cached composite");
        assert!(texture(&app, &mut open, &set, Some("Cyan"), false).is_none(), "no context cannot upload a new plate");
        *app.session = Session::new();
        assert!(texture(&app, &mut open, &set, None, false).is_none(), "no document cannot reuse stale art");
    }
}

#[cfg(test)]
mod ppd_refresh_tests {
    use super::*;

    #[test]
    fn ppd_preview_stamp_refreshes_when_restored_metadata_matches() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        let dir = vectorcraft_testkit::TempDir::new("vc-preview-stamp");
        let path = dir.join("fixture.ppd");
        let ppd = |width| format!("*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[{width} 800]\"\n");
        std::fs::write(&path, ppd(600)).unwrap();
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("print.setup", json!({"settings": {"ppd": {"path": path, "pageSize": "A"}, "autoRotate": false}})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        let info = open.ppd.1.clone();
        let stamp = open.ppd_stamp.clone();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let dialogs = app.dialogs().unwrap();
        let mut settings = on(&dialogs, settings_of).unwrap();
        let original_settings = settings.clone();
        let doc = app.session.active().map(|s| (s.uid, s.revision)).unwrap();
        let now = crate::print::PpdInstant::now();
        // Metadata describes the original file, but the preview reads an intervening edit.
        std::fs::write(&path, ppd(900)).unwrap();
        assert!(load_preview(&mut app, &mut open, &settings, false, doc, now));
        assert_eq!(open.preview.as_ref().unwrap().1.as_ref().as_ref().unwrap().0["sheets"][0]["width"], 900.0);
        std::fs::write(&path, ppd(600)).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
        open.ppd_watch = Default::default(); // Force a content poll on every platform.
        load_ppd(&mut app, &dialogs, &mut open, &mut settings);
        assert_eq!(open.ppd.1, info, "restored metadata compares equal");
        assert_eq!(settings, original_settings);
        assert_ne!(open.ppd_stamp, stamp);
        assert!(load_preview(&mut app, &mut open, &settings, false, doc, now));
        let restored = open.preview.as_ref().unwrap().1.clone();
        assert_eq!(restored.as_ref().as_ref().unwrap().0["sheets"][0]["width"], 600.0);
        assert!(!load_preview(&mut app, &mut open, &settings, false, doc, now));
        assert!(Arc::ptr_eq(&restored, &open.preview.as_ref().unwrap().1));
        // A missing file also changes the stamp and must replace a successful preview.
        std::fs::remove_file(&path).unwrap();
        load_ppd(&mut app, &dialogs, &mut open, &mut settings);
        assert!(load_preview(&mut app, &mut open, &settings, false, doc, now));
        assert!(open.preview.as_ref().unwrap().1.is_err());
    }

    #[test]
    fn ppd_preview_read_failures_retry_independently_of_metadata() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        let dir = vectorcraft_testkit::TempDir::new("vc-preview-read-retry");
        let path = dir.join("fixture.ppd");
        let contents = "*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[600 800]\"\n";
        std::fs::write(&path, contents).unwrap();
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("print.setup", json!({"settings": {"ppd": {"path": path}}})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let mut open = app.print_dialog.open.take().unwrap();
        assert!(open.ppd.1.as_ref().unwrap().is_ok());
        let settings = app.session.active().unwrap().doc.print_setup.clone().unwrap();
        let doc = app.session.active().map(|s| (s.uid, s.revision)).unwrap();
        let now = crate::print::PpdInstant::now();
        // The file becomes invalid after the metadata read, before the preview reads it again.
        std::fs::write(&path, "invalid").unwrap();
        assert!(load_preview(&mut app, &mut open, &settings, false, doc, now));
        assert!(open.preview.as_ref().unwrap().1.is_err());
        assert!(open.ppd_failed.is_none());
        let failed = open.preview.as_ref().unwrap().1.clone();
        assert!(!load_preview(&mut app, &mut open, &settings, false, doc, now));
        assert!(Arc::ptr_eq(&failed, &open.preview.as_ref().unwrap().1));
        assert!(load_preview(&mut app, &mut open, &settings, true, doc, now), "a format change refreshes a failed preview immediately");
        assert!(open.preview.as_ref().unwrap().1.is_err());
        let failed = open.preview.as_ref().unwrap().1.clone();
        assert!(!load_preview(&mut app, &mut open, &settings, true, doc, now));
        assert!(Arc::ptr_eq(&failed, &open.preview.as_ref().unwrap().1));
        let retry = now + crate::print::PPD_RETRY;
        assert!(load_preview(&mut app, &mut open, &settings, true, doc, retry));
        assert!(open.preview.as_ref().unwrap().1.is_err());
        assert_eq!(open.preview_failed, Some(retry));
        std::fs::write(&path, contents).unwrap();
        let info = ppd_of(&mut app, path.to_str().unwrap());
        assert_eq!(info, open.ppd.1, "restored metadata is unchanged");
        assert!(!load_preview(&mut app, &mut open, &settings, true, doc, retry));
        assert!(load_preview(&mut app, &mut open, &settings, true, doc, retry + crate::print::PPD_RETRY));
        assert!(open.preview.as_ref().unwrap().1.is_ok());
        assert!(open.preview_failed.is_none());
        let successful = open.preview.as_ref().unwrap().1.clone();
        assert!(!load_preview(&mut app, &mut open, &settings, true, doc, retry + crate::print::PPD_RETRY * 2));
        assert!(Arc::ptr_eq(&successful, &open.preview.as_ref().unwrap().1));
        // Settings without a PPD do not repeatedly retry a persistent settings error.
        let invalid = json!({"copies": 0, "ppd": {"path": ""}});
        assert!(load_preview(&mut app, &mut open, &invalid, false, doc, now));
        assert!(open.preview.as_ref().unwrap().1.is_err());
        assert!(open.preview_failed.is_none());
        assert!(!load_preview(&mut app, &mut open, &invalid, false, doc, retry));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ppd_unavailable_paths_leave_other_print_settings_usable() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        let set: PrintSettings = serde_json::from_value(json!({
            "media": "custom", "width": 400, "height": 500, "copies": 3,
            "ppd": {"path": "/unavailable/desktop.ppd", "pageSize": "Desktop"},
            "graphics": {"postscript": "2", "dataFormat": "binary"}
        }))
        .unwrap();
        let desktop = fields_of(&set).unwrap();
        assert!(app.session.execute("print.preview", &json!({"settings": settings(&desktop)})).is_err());
        let mut browser = desktop.clone();
        local_ppd(&mut browser, false);
        let saved = settings(&browser);
        assert_eq!(saved["ppd"]["path"], "");
        let mut expected = settings(&desktop);
        expected["ppd"] = saved["ppd"].clone();
        assert_eq!(saved, expected, "only unavailable PPD settings are cleared");
        assert_eq!(saved["copies"], 3);
        assert_eq!((saved["width"].as_f64(), saved["height"].as_f64()), (Some(400.0), Some(500.0)));
        assert_eq!(saved["graphics"]["dataFormat"], "binary");
        app.session.execute("print.preview", &json!({"settings": saved})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("vc-browser-ppd");
        let out = dir.join("fixture.pdf");
        app.session.execute("file.print", &json!({"settings": saved, "path": out})).unwrap();
        assert!(std::fs::read(&out).unwrap().starts_with(b"%PDF"));
        std::fs::remove_file(out).unwrap();
        local_ppd(&mut browser, false);
        assert_eq!(settings(&browser), saved, "clearing an absent path is harmless");
        let mut available = desktop.clone();
        local_ppd(&mut available, true);
        assert_eq!(settings(&available), settings(&desktop), "desktop settings keep their path");
    }

    #[test]
    fn ppd_dialog_failures_retry_at_bounded_intervals() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        let dir = vectorcraft_testkit::TempDir::new("vc-failed-dialog-ppd");
        let path = dir.join("fixture.ppd");
        std::fs::write(&path, "invalid").unwrap();
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("print.setup", json!({"settings": {"ppd": {"path": path}}})).unwrap();
        app.run("file.print", json!({})).unwrap();
        super::super::tests_print::pump(&mut app);
        let failed_at = app.print_dialog.open.as_ref().unwrap().ppd_failed.unwrap();
        // Keep startup and scheduling time out of the cache-reuse assertion.
        let held = failed_at + std::time::Duration::from_secs(86_400);
        app.print_dialog.open.as_mut().unwrap().ppd_failed = Some(held);
        super::super::tests_print::pump(&mut app);
        assert_eq!(app.print_dialog.open.as_ref().unwrap().ppd_failed, Some(held));
        let expired = failed_at - crate::print::PPD_RETRY;
        app.print_dialog.open.as_mut().unwrap().ppd_failed = Some(expired);
        super::super::tests_print::pump(&mut app);
        assert_ne!(app.print_dialog.open.as_ref().unwrap().ppd_failed, Some(expired));
        std::fs::write(&path, "*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[600 800]\"\n").unwrap();
        super::super::tests_print::pump(&mut app);
        let open = app.print_dialog.open.as_ref().unwrap();
        assert!(open.ppd_failed.is_none());
        assert!(open.preview.as_ref().unwrap().1.is_ok(), "restored files bypass the failure delay");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ppd_preview_refreshes_changed_removed_and_restored_files() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        let dir = vectorcraft_testkit::TempDir::new("vc-preview-ppd");
        let path = dir.join("fixture.ppd");
        let ppd = |width| format!("*PPD-Adobe: \"4.3\"\n*PageSize A: \"/PageSize[{width} 800]\"\n");
        std::fs::write(&path, ppd(600)).unwrap();
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("print.setup", json!({"settings": {"ppd": {"path": path}, "autoRotate": false}})).unwrap();
        app.run("file.print", json!({})).unwrap();
        let preview = |app: &mut VectorcraftApp| {
            super::super::tests_print::pump(app);
            app.print_dialog.open.as_ref().unwrap().preview.as_ref().unwrap().1.clone()
        };
        let first = preview(&mut app);
        assert_eq!(first.as_ref().as_ref().unwrap().0["sheets"][0]["width"], 600.0);
        assert!(Arc::ptr_eq(&first, &preview(&mut app)));
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, ppd(900)).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
        app.print_dialog.open.as_mut().unwrap().ppd_watch = Default::default(); // Run the next content poll without waiting.
        assert_eq!(preview(&mut app).as_ref().as_ref().unwrap().0["sheets"][0]["width"], 900.0);
        std::fs::remove_file(&path).unwrap();
        assert!(preview(&mut app).is_err());
        std::fs::write(&path, "invalid").unwrap();
        let failed = preview(&mut app);
        assert!(failed.is_err());
        let failed_at = app.print_dialog.open.as_ref().unwrap().ppd_failed.unwrap();
        // Keep startup and scheduling time out of the cache-reuse assertion.
        let held = failed_at + std::time::Duration::from_secs(86_400);
        app.print_dialog.open.as_mut().unwrap().ppd_failed = Some(held);
        app.print_dialog.open.as_mut().unwrap().preview_failed = Some(held);
        assert!(Arc::ptr_eq(&failed, &preview(&mut app)));
        assert_eq!(app.print_dialog.open.as_ref().unwrap().ppd_failed, Some(held));
        let expired = failed_at - crate::print::PPD_RETRY;
        app.print_dialog.open.as_mut().unwrap().ppd_failed = Some(expired);
        assert!(preview(&mut app).is_err());
        assert_ne!(app.print_dialog.open.as_ref().unwrap().ppd_failed, Some(expired));
        std::fs::write(&path, ppd(1000)).unwrap();
        assert_eq!(preview(&mut app).as_ref().as_ref().unwrap().0["sheets"][0]["width"], 1000.0);
        std::fs::remove_file(path).unwrap();
    }
}
