//! File → Export → Export for Screens (`document.exportForScreens`): the chosen artboards (or the
//! whole document, the chosen assets of the Asset Export panel, layers, or the selection) in every
//! format row at each row's size, into a folder and its sub-folders, or returned for download (each
//! file, or one ZIP); the presets the dialog offers; and the settings the document remembers
//! (`document.exportSettings`), which the Asset Export panel shares ([`SHARED_KEYS`]).
//!
//! A batch export names every file from one pattern (`name`, see [`super::naming`]: the document's
//! and the item's names, a counter, the date), and sorts the files into folders by row, by format,
//! by item, or by item and format (`folders`).

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use craft_geom::Rect;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, Node, NodeKind};
use vectorcraft_metafile::Kind;
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, trims_inner_lobes, with_lobe_fallback, with_trim_inner_lobes};

use vectorcraft_cad::hpgl::write::{MANY_COLORS, MAX_PENS};

use super::super::{EngineError, NodeId, Result, Session, bad, str_param, switch_or};
use super::encode::{HELD_BYTES, add_note, check_jxl_size, clamped_ppi, draws_without_images, full_art_bounds, single_artboard};
use super::export::{CropKind, OutputCrops, crop_by, export_crop, export_reads, selected_artwork, without_artboards};
use super::export_names::{check_reply, check_zip};
use super::file_set::takes_file_beside;
use super::naming::{self, NameParts};
use super::screens_last::first_folders;
use super::{
    ARTBOARD_PARAMS, ArtboardPick, FileSet, Format, LossySource, Note, ReplaceCheck, artboard_file_names_keeping_dots,
    check_files_not_lossy_overwrite, check_replaceable, distinct_names_by, lossy_source, merge, note_texts, replaced, replaces_reply,
    unique_file_names_keeping_dots, writable, write_data_file,
};

mod covered;
mod placed;

use covered::covered_area;
use placed::{Found, Placed, holders, is_dressed, objects_of};

const C: &str = "document.exportForScreens";
/// The Asset Export panel's export, which exports through [`export`].
const ASSETS: &str = "assets.export";

/// How big a raster row's files are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenSize {
    /// Pixels per point (`2x`).
    Scale(f64),
    /// Pixels per inch, stored in the file (`144ppi`: twice 72, so `2x`).
    Ppi(f64),
    /// The width in pixels; the height follows the artboard's proportions (`100w`).
    Width(f64),
    /// The height in pixels (`100h`).
    Height(f64),
}

impl ScreenSize {
    /// `2x` (or `2`), `100w`, `100h` or `72ppi`, in any case; positive numbers only.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        // Digits and `.` only: `str::parse` would also take `+2`, `1e2`, `inf` and `nan`. Digits of
        // other scripts read as ASCII digits do (`"२x"` is `2x`), as number fields read them.
        let num = |t: &str| {
            let t = vectorcraft_doc::ascii_digits(t.trim())?;
            if !t.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return None;
            }
            t.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
        };
        if let Some(n) = s.strip_suffix("ppi") {
            return num(n).map(Self::Ppi);
        }
        if let Some(n) = s.strip_suffix('w') {
            return num(n).map(Self::Width);
        }
        if let Some(n) = s.strip_suffix('h') {
            return num(n).map(Self::Height);
        }
        num(s.strip_suffix('x').unwrap_or(&s)).map(Self::Scale)
    }

    /// The size a format row asks for: `width`, else `height`, else `ppi`, else `scale` (a number,
    /// or text such as `"2x"`, `"100w"`, `"72ppi"`); 1x when it names none.
    fn of_row(row: &Value) -> Result<Self> {
        let positive = |key: &str, make: fn(f64) -> Self| -> Option<Result<Self>> {
            let v = row.get(key).filter(|v| !v.is_null())?;
            Some(
                v.as_f64().filter(|n| n.is_finite() && *n > 0.0).map(make).ok_or_else(|| bad(C, format!("{key} must be a positive number, not {v}"))),
            )
        };
        if let Some(r) = positive("width", Self::Width).or_else(|| positive("height", Self::Height)).or_else(|| positive("ppi", Self::Ppi)) {
            return r;
        }
        match row.get("scale") {
            None | Some(Value::Null) => Ok(Self::Scale(1.0)),
            Some(Value::String(s)) => Self::parse(s)
                .ok_or_else(|| bad(C, format!("scale `{s}`: a factor such as 2x, a width (100w), a height (100h) or a resolution (72ppi)"))),
            Some(_) => positive("scale", Self::Scale).unwrap_or(Ok(Self::Scale(1.0))),
        }
    }

    /// The scale factor, for the sizes that have one of their own.
    fn factor(self) -> Option<f64> {
        match self {
            Self::Scale(s) => Some(s),
            Self::Ppi(p) => Some(p / 72.0),
            Self::Width(_) | Self::Height(_) => None,
        }
    }

    /// Pixels per point for `region` (`cmd` names the command in the error).
    pub(super) fn scale_for(self, cmd: &str, region: Rect) -> Result<f64> {
        let per = |px: f64, pt: f64| (pt > 0.0).then_some(px / pt).ok_or_else(|| bad(cmd, "an empty artboard has no width or height to scale to"));
        match self {
            Self::Width(w) => per(w, region.width()),
            Self::Height(h) => per(h, region.height()),
            _ => Ok(self.factor().unwrap_or(1.0)),
        }
    }

    /// The sub-folder files of this size go into: `1x`, `2x`, `100w`, `100h` (numbers to 3
    /// decimals: 80ppi is `1.111x`).
    pub fn label(self) -> String {
        let n = |v: f64| (v * 1000.0).round() / 1000.0;
        match self {
            Self::Width(w) => format!("{}w", n(w)),
            Self::Height(h) => format!("{}h", n(h)),
            _ => format!("{}x", n(self.factor().unwrap_or(1.0))),
        }
    }

    /// The file-name suffix by default: none at 1x, else `@2x`, `@100w`, `@100h` (a resolution
    /// names its scale: 144ppi is `@2x`).
    pub fn suffix(self) -> String {
        match self.factor() {
            Some(s) if (s - 1.0).abs() < 1e-9 => String::new(),
            _ => format!("@{}", self.label()),
        }
    }
}

/// A file-name suffix that names a pixel size (`@2x`, `@0.5x`, `@100w`, `@100h`): vector rows
/// leave it out.
fn is_size_suffix(s: &str) -> bool {
    s.strip_prefix('@').is_some_and(|t| t.ends_with(|c: char| c.is_ascii_alphabetic()) && ScreenSize::parse(t).is_some())
}

/// The presets of the dialog's format rows: (id, label).
pub const PRESETS: [(&str, &str); 2] = [("mobile", "Mobile 1x/2x/3x"), ("density", "Density buckets (0.75x–4x)")];

/// Screen density buckets: (sub-folder, scale).
const DENSITY: [(&str, f64); 6] = [("ldpi", 0.75), ("mdpi", 1.0), ("hdpi", 1.5), ("xhdpi", 2.0), ("xxhdpi", 3.0), ("xxxhdpi", 4.0)];

/// The format rows of preset `id` (see [`PRESETS`]): PNG at 1x, 2x and 3x (`@2x`, `@3x`), or PNG
/// at every density bucket, each in its bucket's sub-folder under the same name.
pub fn preset_rows(id: &str) -> Option<Vec<Value>> {
    let png = |s: f64| ScreenSize::Scale(s);
    match id {
        "mobile" => Some([1.0, 2.0, 3.0].iter().map(|s| json!({"format": "png", "scale": png(*s).label(), "suffix": png(*s).suffix()})).collect()),
        "density" => {
            Some(DENSITY.iter().map(|(folder, s)| json!({"format": "png", "scale": png(*s).label(), "suffix": "", "folder": folder})).collect())
        }
        _ => None,
    }
}

/// A name safe as one file or folder name: letters, digits, `-`, `_` and `.` kept, anything else
/// `-` (`None` when nothing but dots is left: `.` and `..` name other folders).
fn safe_name(s: &str) -> Option<String> {
    let n: String = s.trim().chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
    (!n.trim_matches('.').is_empty()).then_some(n)
}

/// Text that goes into a file name (prefix, suffix, a data set's name in Batch, a name pattern's text
/// and the names it puts in): the characters Windows does not allow in a file name (`/`, `\`, `:`,
/// `<`, `>`, `"`, `|`, `?`, `*` and the control characters U+0000 to U+001F,
/// <https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file>) become `-` on every
/// platform, so the name cannot make a subfolder or point outside the folder the file is written to.
pub(super) fn file_part(s: &str) -> String {
    s.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') || c < ' ' { '-' } else { c }).collect()
}

/// A whole file or folder name (`Logo@2x.png`, a sub-folder) through [`file_part`], without
/// trailing periods and spaces, and with `-` after a Windows device name that is the whole name or
/// comes before its first period: `CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9` and `LPT1` to `LPT9`,
/// also with `¹`, `²` or `³` for the digit, in any case (`CON.png` becomes `CON-.png`). The same on
/// every platform. Spaces between the device name and the period are dropped (`CON .png` becomes
/// `CON-.png`).
pub(crate) fn safe_file_name(s: &str) -> String {
    name_without_device(&file_part(s))
}

/// The most bytes [`written_stem`] keeps: file systems hold 255 in a name, with the extension and
/// what a command adds to the stem (a date, a number).
const MAX_WRITTEN_STEM: usize = 200;

/// The name without an extension that a document's title `stem` gives a file written without asking
/// for a name: its first [`MAX_WRITTEN_STEM`] bytes through [`safe_file_name`], or `Untitled` when
/// nothing is left of it. The cut comes first: it can leave a Windows device name.
pub fn written_stem(stem: &str) -> String {
    let safe = safe_file_name(&stem[..stem.floor_char_boundary(MAX_WRITTEN_STEM)]);
    if safe.trim().is_empty() { "Untitled".into() } else { safe }
}

/// [`safe_file_name`] without [`file_part`]: drops trailing periods and spaces and puts `-` after a
/// Windows device name, and keeps every other character, so a source file name with `\` or `:` keeps
/// it where the file system allows it.
pub(super) fn name_without_device(name: &str) -> String {
    let name = name.trim_end_matches(['.', ' ']);
    let (base, rest) = name.split_at(name.find('.').unwrap_or(name.len()));
    // Windows ignores spaces before the extension, so `CON .png` is the CON device too.
    let base = base.trim_end_matches(' ');
    let upper = base.to_ascii_uppercase();
    let numbered = |n: &str| n.chars().count() == 1 && n.chars().all(|c| matches!(c, '1'..='9' | '¹' | '²' | '³'));
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT")).is_some_and(numbered);
    if device { format!("{base}-{rest}") } else { name.to_string() }
}

/// Keys of a format row that aren't encoder options.
pub(crate) const ROW_KEYS: [&str; 7] = ["format", "scale", "ppi", "width", "height", "suffix", "folder"];

/// The writable formats a format row can't name.
const UNWRITTEN_FORMATS: [&str; 2] = ["template", "txt"];

/// Can a format row name `f`? Only a format this build writes ([`super::writes`]).
pub(crate) fn writes(f: &Format) -> bool {
    super::writes(f) && !UNWRITTEN_FORMATS.contains(&f.id)
}

/// Does key `key` belong to a row of `formats` alone, so that the settings of format `format` can't set
/// it? The `scale` of DXF and DWG settings is the drawing's own: the drawing units per unit.
pub(crate) fn is_row_key(format: &str, key: &str) -> bool {
    ROW_KEYS.contains(&key) && !(key == "scale" && matches!(format, "dxf" | "dwg"))
}

/// Refuse the plot or drawing `options` of a row in format `f` that its encoder refuses, before any file
/// is written.
fn check_drawing_options(f: &Format, options: &Value) -> Result<()> {
    match f.id {
        "hpgl" => super::hpgl::check_options(options),
        "dxf" | "dwg" => super::dxf::check_options(options, f.id == "dwg"),
        _ => Ok(()),
    }
    .map_err(|e| crate::cmd::assets::of_cmd(C, e))
}

/// Whether a format row can write a file with the extension `ext`, in lower case.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn writes_extension(ext: &str) -> bool {
    any_written(|f| f.extensions.first() == Some(&ext))
}

/// Whether `ext`, in lower case, is any extension of a format that a format row can write (`jpeg` as well as `jpg`):
/// a file written at a given path keeps the extension it has there. Not one that is only read, such as `dws`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn writes_at_path(ext: &str) -> bool {
    super::dxf::read_only_hint(ext).is_none() && any_written(|f| f.extensions.contains(&ext))
}

/// Whether `is` holds for a format, built in or of a plug-in, that a format row can write.
#[cfg(not(target_arch = "wasm32"))]
fn any_written(is: impl Fn(&Format) -> bool) -> bool {
    let added = super::plugin_formats();
    super::FORMATS.iter().chain(added.iter().copied()).any(|f| writes(f) && is(f))
}

/// The extensions of the files an export with params `p` writes besides a ZIP, with those of the images a
/// drawing links to, which are written beside it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn row_extensions(s: &Session, p: &Value) -> Result<Vec<&'static str>> {
    use vectorcraft_cad::RasterFormat;

    let rows = rows_of(s, p, ScreenParams::of(p)?.preset.as_deref())?;
    let mut extensions: Vec<_> = rows.iter().filter_map(|row| row.format.extensions.first().copied()).collect();
    if rows.iter().any(|row| matches!(row.format.id, "dxf" | "dwg")) {
        extensions.extend(RasterFormat::ALL.map(RasterFormat::extension));
    }
    Ok(extensions)
}

/// The number of names beneath the export folder, including the file itself.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn folder_depth(p: &Value) -> Result<usize> {
    Ok(match Folders::of(&ScreenParams::of(p)?)? {
        Folders::None => 1,
        Folders::Rows | Folders::Format | Folders::Item => 2,
        Folders::ItemFormat => 3,
    })
}

/// One format row: what to write, at which size, with which suffix, into which sub-folder.
struct Row {
    format: &'static Format,
    size: ScreenSize,
    suffix: String,
    /// The sub-folder with Create Sub-folders: the row's `folder`, else its size (raster) or format.
    folder: String,
    /// The encoder options: the format's settings, then the row's own.
    options: Value,
    /// What makes two rows the same file: format, size, suffix and options.
    key: String,
    /// The row or the format's settings set `bleed` (a PDF row's own bleed, zero included).
    bleed_given: bool,
}

/// The text format row `row` gives for `key`, `None` when it leaves `key` out or gives null.
fn row_text<'a>(row: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match row.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(bad(C, format!("`{key}` of a format must be a string"))),
    }
}

/// The `settings` of `p`, by format id (`Null` when they are left out). Settings that are not an object,
/// and settings of a format that are neither an object nor null, are an error. So is an option of the
/// wrong type in them ([`check_option_types`]), also for a format without a row.
fn settings_of(p: &Value) -> Result<Value> {
    match p.get("settings") {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(Value::Object(all)) => {
            for (id, own) in all {
                if !own.is_object() && !own.is_null() {
                    return Err(bad(C, format!("`settings.{id}` must be an object")));
                }
                check_option_types(id, own)?;
            }
            Ok(Value::Object(all.clone()))
        }
        Some(_) => Err(bad(C, format!("`{key}` must be an object", key = "settings"))),
    }
}

/// Is `format` a plot, drawing or metafile? Its `useArtboards` is checked and then not used: the export
/// picks the artboards.
fn ignores_use_artboards(format: &str) -> bool {
    matches!(format, "hpgl" | "dxf" | "dwg" | "emf" | "wmf" | "pict" | "cmx")
}

/// Refuse the values of `options`, a row in format `format` or the settings of that format, that have the
/// wrong type and that the encoder reads late or not at all. [`readable_settings`] leaves the same values
/// out of stored settings. A saved step keeps such a `flattener`, which [`export`] leaves out.
fn check_option_types(format: &str, options: &Value) -> Result<()> {
    // An EPS row writes its artboard whatever the value is, so the encoder never sees a wrong one.
    if format == "eps" || ignores_use_artboards(format) {
        super::encode::use_artboards(C, options)?;
    }
    if matches!(format, "dxf" | "dwg") && options.get("selectedOnly").is_some_and(|value| !value.is_null()) {
        switch_or(options, "selectedOnly", false, C)?;
    }
    if !crate::cmd::is_reading_saved_step() && options.get("flattener").is_some_and(|value| is_refused_option(format, "flattener", value)) {
        return Err(bad(C, "`flattener` must be an object"));
    }
    Ok(())
}

impl Row {
    fn parse(s: &Session, row: &Value, settings: &Value) -> Result<Self> {
        if !row.is_object() {
            return Err(bad(C, "each format is an object {format, scale?, suffix?}"));
        }
        let format = writable(C, Some(row_text(row, "format")?.unwrap_or("png")), None)?;
        if !writes(format) {
            let ids = crate::cmd::params::screen_formats();
            let listed = ids.split_last().map_or_else(String::new, |(last, rest)| format!("{} or {last}", rest.join(", ")));
            return Err(bad(C, format!("Export for Screens writes {listed}")));
        }
        // Vector formats have no pixel size: it doesn't apply and adds no @2x suffix (not even one
        // left over from a raster row switched to SVG or PDF).
        let size = if format.raster { ScreenSize::of_row(row)? } else { ScreenSize::Scale(1.0) };
        let suffix = match row_text(row, "suffix")? {
            Some(s) if !format.raster && is_size_suffix(s) => String::new(),
            Some(s) => file_part(s),
            None => size.suffix(),
        };
        let folder = match row_text(row, "folder")?.and_then(safe_name) {
            Some(f) => f,
            None if format.raster => size.label(),
            // The name the format list shows.
            None if format.id == "hpgl" => "PLT".into(),
            None => format.id.to_uppercase(),
        };
        let format_settings = &settings[format.id];
        check_option_types(format.id, row)?;
        // The format's settings, without anything that picks artboards or sizes (rows do that).
        let mut options = Map::new();
        if let Some(o) = format_settings.as_object() {
            options.extend(o.iter().filter(|(k, _)| !is_row_key(format.id, k) && k.as_str() != "useArtboards").map(|(k, v)| (k.clone(), v.clone())));
        }
        if let Some(o) = without_artboards(row).as_object_mut() {
            o.retain(|k, _| !ROW_KEYS.contains(&k.as_str()));
            super::dxf::merge_format_settings(format.id, &mut options, o);
        }
        for k in ARTBOARD_PARAMS {
            options.remove(k);
        }
        if ignores_use_artboards(format.id) {
            options.remove("useArtboards");
            options.remove("rect");
        }
        // A file per artboard is for viewing: it doesn't carry the whole document to edit.
        options.entry("preserveEditing").or_insert(json!(false));
        let bleed_given = options.get("bleed").is_some_and(|b| !b.is_null());
        let options = Value::Object(options);
        if format.id == "eps" {
            super::eps::check_scoped_export(&options, C)?;
        }
        check_drawing_options(format, &options)?;
        // A PDF preset (built-in or saved) becomes its settings.
        let options = if format.id == "pdf" { super::pdf::expand_preset(s, C, &options)?.into_owned() } else { options };
        let mut row = Self { format, size, suffix, folder, options, key: String::new(), bleed_given };
        row.key = row.file_key();
        Ok(row)
    }

    /// Use Artboard Size goes over `useArtboards: false`, which writes the bounds of the art: takes it out of the options
    /// and out of those under `svg`. A value that is not a boolean stays, so the encoder still refuses it.
    fn keep_artboards(&mut self) {
        let drop = |options: Option<&mut Value>| {
            if let Some(o) = options.and_then(Value::as_object_mut).filter(|o| o.get("useArtboards") == Some(&json!(false))) {
                o.remove("useArtboards");
            }
        };
        drop(self.options.get_mut("svg"));
        drop(Some(&mut self.options));
        self.key = self.file_key();
    }

    /// What makes two rows the same file: two rows that would write the same bytes under the same
    /// name are one file.
    fn file_key(&self) -> String {
        // A valid scale counts as its resolution, as the encoder reads it; one out of range stays
        // apart, because the export refuses it. Fifteen significant digits of a resolution keep apart
        // the sizes a label rounds together, and still make `0.3x` (72 × 0.3 is 21.599999999999998)
        // the same file as `21.6ppi`.
        let size = match self.size {
            ScreenSize::Scale(s) if (0.01..=64.0).contains(&s) => format!("{:.14e}ppi", 72.0 * s),
            ScreenSize::Scale(s) => format!("{s}x"),
            ScreenSize::Ppi(p) => format!("{p:.14e}ppi"),
            ScreenSize::Width(w) => format!("{w}w"),
            ScreenSize::Height(h) => format!("{h}h"),
        };
        format!("{}|{size}|{}|{}", self.format.id, self.suffix, self.options)
    }

    /// Formats that hold a whole document to edit (native, Illustrator, EPS): written from a
    /// document of the item alone, one artboard, rather than with an `artboard` option.
    fn whole_document(&self) -> bool {
        matches!(self.format.id, "vectorcraft" | "ai" | "eps")
    }

    /// Formats of drawings that link to their images, which are files of their own beside the drawing.
    fn links_images(&self) -> bool {
        matches!(self.format.id, "dxf" | "dwg")
    }

    /// The encoder options for `region`, `artboard` of the document written.
    fn options_for(&self, region: Rect, artboard: Option<usize>) -> Result<Value> {
        let mut o = self.options.clone();
        if let Some(b) = artboard.filter(|_| !self.whole_document()) {
            o["artboard"] = json!(b);
        }
        if self.format.raster {
            match self.size {
                // The resolution is stored in the file too.
                ScreenSize::Ppi(ppi) => o["ppi"] = json!(ppi),
                size => {
                    let scale = size.scale_for(C, region)?;
                    if !scale.is_finite() || !(0.01..=64.0).contains(&scale) {
                        return Err(bad(C, "the effective raster scale must be between 0.01 and 64 pixels per point"));
                    }
                    o["scale"] = json!(scale);
                    if let Some(m) = o.as_object_mut() {
                        m.remove("ppi");
                    }
                }
            }
        }
        Ok(o)
    }
}

/// The settings the Asset Export panel shares with the dialog: what is exported, not which art
/// or where to.
pub const SHARED_KEYS: [&str; 7] = ["formats", "preset", "settings", "prefix", "subfolders", "antiAlias", "artboardSize"];

/// The keys `document.exportForScreens` reads: those of [`ScreenParams`], the formats and their
/// settings, `antiAlias`, `richBlack`, `exportPreset`, `acknowledgeLoss` and `openLocation`, which the app reads.
pub(crate) const PARAM_KEYS: [&str; 28] = [
    "artboard",
    "artboards",
    "artboardSize",
    "range",
    "folder",
    "zip",
    "fullDocument",
    "includeBleed",
    "includeArtboardFill",
    "subfolders",
    "preset",
    "prefix",
    "assets",
    "layers",
    "selection",
    "name",
    "counterStart",
    "counterPer",
    "date",
    "folders",
    "pdfs",
    "formats",
    "settings",
    "antiAlias",
    "richBlack",
    "exportPreset",
    "acknowledgeLoss",
    "openLocation",
];

/// What `document.exportForScreens` reads besides the formats.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ScreenParams {
    #[serde(flatten)]
    boards: ArtboardPick,
    folder: Option<String>,
    zip: bool,
    full_document: bool,
    include_bleed: bool,
    /// Include Artboard Fill: the artboards' background colors behind the art (default on).
    include_artboard_fill: Option<bool>,
    /// Use Artboard Size: the files of assets, layers and the selection have the size of the
    /// artboard their art is on ([`home_board`]), with the art at its place on it.
    artboard_size: bool,
    subfolders: bool,
    preset: Option<String>,
    prefix: Option<String>,
    /// Asset ids (Asset Export) to write instead of artboards.
    assets: Option<Vec<u64>>,
    /// Layer ids to write instead of artboards: each layer's art alone.
    layers: Option<Vec<u64>>,
    /// The selection instead of artboards: `one` file of it all, or one for `each` object.
    selection: Option<String>,
    /// The file name pattern ([`naming`]); without it, `prefix` + name + suffix.
    name: Option<String>,
    /// The counter's first value (`####` in `name`).
    counter_start: Option<u64>,
    /// The counter counts `item`s (every file of an artboard has its number) or `file`s.
    counter_per: Option<String>,
    /// The date the pattern's date tokens use (`YYYY-MM-DD`); default today (UTC).
    date: Option<String>,
    /// Where files go: `none` (all in the folder), `rows` (the rows' sub-folders, as
    /// `subfolders`), `format` (a folder per extension), `item`, or `itemFormat`.
    folders: Option<String>,
    /// Export PDFs As: `single` (the artboards a PDF row writes are the pages of one file; refused
    /// with assets, layers or `selection: "each"`) or `multiple` (a file per artboard, the default).
    pdfs: Option<String>,
}

/// How exported files are sorted into folders.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Folders {
    None,
    Rows,
    Format,
    Item,
    ItemFormat,
}

impl Folders {
    fn of(o: &ScreenParams) -> Result<Self> {
        Ok(match o.folders.as_deref() {
            None if o.subfolders || o.preset.is_some() => Self::Rows,
            None | Some("none" | "") => Self::None,
            Some("rows") => Self::Rows,
            Some("format") => Self::Format,
            Some("item") => Self::Item,
            Some("itemFormat") => Self::ItemFormat,
            Some(f) => return Err(bad(C, format!("folders `{f}`: none, rows, format, item or itemFormat"))),
        })
    }
}

/// One thing a batch export writes a file of per row: an artboard, an asset, a layer, the
/// selection or one selected object, or the whole document.
struct Item {
    /// Its name as the user gave it (`<name>`).
    name: String,
    /// Its name made safe and unique among the items (the default file name, the item folder).
    stem: String,
    /// The document written: the whole document with `artboard`, or the item alone. Art that is cut
    /// out has the crop of the first of the rows' [`crop_kinds`].
    doc: Arc<Document>,
    artboard: Option<usize>,
    region: Rect,
    /// The same art for the rows of the other crops ([`Item::for_row`]).
    cuts: Vec<Cut>,
    /// What draws nothing of the art: the rows of these write no file of it.
    empty: Vec<RowArt>,
    /// Full Document: what a PDF row writes (every artboard of the document).
    every_artboard: Option<Arc<Document>>,
    /// Does `doc` hold the art of an asset, a layer or the selection alone ([`OutputCrops::isolated`])?
    alone: bool,
    /// What gives `doc`, and those of `cuts`, their region.
    frame: Frame,
    /// Where the effects in `doc` draw, shared by its artboards ([`board_document`]).
    drawn: Arc<OnceLock<super::save::DrawnBoxes>>,
}

impl Item {
    /// The document the file of row `r` is written from and its region.
    fn for_row(&self, r: &Row) -> (&Arc<Document>, Rect) {
        let kind = CropKind::of(r.format.id);
        self.cuts.iter().find(|cut| cut.kind == kind).map_or((&self.doc, self.region), |cut| (&cut.doc, cut.region))
    }

    /// Are the files of the size of an artboard: is this an artboard, or art with Use Artboard Size that is on one?
    fn on_artboard(&self) -> bool {
        if self.alone { matches!(self.frame, Frame::Artboard { .. }) } else { self.every_artboard.is_none() }
    }

    /// The encoder options for the file of row `r`, which shows `region`.
    fn options_in(&self, r: &Row, region: Rect) -> Result<Value> {
        let mut options = r.options_for(region, self.artboard)?;
        // A drawing of an artboard holds the art over that artboard, as its other files do, and so does one of an
        // asset, a layer or a selection that has the size of its artboard.
        if r.links_images() && self.on_artboard() {
            options["useArtboards"] = json!(true);
        }
        Ok(options)
    }

    /// What gives the file of row `r` its size.
    fn frame_in(&self, r: &Row) -> Frame {
        let kind = CropKind::of(r.format.id);
        self.cuts.iter().find(|cut| cut.kind == kind).map_or(self.frame, |cut| cut.frame)
    }

    /// Does the file of row `r` have the size of an artboard that some of the art in it reaches past?
    fn crosses_artboard_in(&self, r: &Row) -> bool {
        self.frame_in(r) == Frame::Artboard { crosses: true } && !self.is_empty_in(r)
    }

    /// Does the file of row `r` show nothing of the art?
    fn is_empty_in(&self, r: &Row) -> bool {
        !self.empty.is_empty() && self.empty.contains(&RowArt::of(r))
    }
}

/// What the files of a row show of an object.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowArt {
    crop: CropKind,
    /// The format, when its files leave placed images out.
    without_images: Option<&'static str>,
}

impl RowArt {
    fn of(r: &Row) -> Self {
        let id = r.format.id;
        let without_images = match id {
            "hpgl" | "cmx" => true,
            // DXF R12 has no images at all.
            "dxf" | "dwg" => super::dxf::options(&r.options).is_ok_and(|o| !o.include_images || o.version == vectorcraft_cad::DxfVersion::R12),
            _ => false,
        };
        Self { crop: CropKind::of(id), without_images: without_images.then_some(id) }
    }

    /// What the files of `rows` show, each once.
    fn of_rows(rows: &[Row]) -> Vec<Self> {
        let mut kinds: Vec<Self> = Vec::new();
        for kind in rows.iter().map(Self::of) {
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        kinds
    }

    /// Does a file of `doc`, which holds one object in the crop of this row, show some of it? With `base`,
    /// the files of links are looked for from there; without it, linked art counts as it is held.
    fn shows(self, doc: &Document, base: Option<crate::cmd::links::LinkBase<'_>>) -> bool {
        let Some(format) = self.without_images else { return true };
        let Some(base) = base else { return draws_without_images(doc, format) };
        let (full, _) = crate::cmd::place::document::full_documents(doc, base);
        let _reads = full.use_prepared_placed_reads();
        draws_without_images(&full, format)
    }
}

/// The art of an [`Item`] on one artboard, its crop of `kind`.
struct Cut {
    kind: CropKind,
    doc: Arc<Document>,
    region: Rect,
    frame: Frame,
}

/// What gives the files of an [`Item`] their size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frame {
    /// The bounds of the art, or the artboard that the item is.
    Own,
    /// Use Artboard Size: the artboard the art is on. `crosses` when some of the art reaches past it.
    Artboard { crosses: bool },
    /// Use Artboard Size, with art on no artboard: the bounds of the art.
    NoArtboard,
}

/// The note on an export with Use Artboard Size of art that is on no artboard.
pub const OFF_ARTBOARDS: &str = "some of the art is on no artboard: its files have the size of the art";

/// The note on an export with Use Artboard Size to one of [`UNCUT_FORMATS`] of art that crosses the edge of its artboard.
pub const PAST_ARTBOARD: &str = "DXF, DWG, WMF, PICT and VectorCraft files, and AI, EPS, PDF and SVG files with editing data, can keep whole objects and groups past the artboard";

/// The formats that write an object that crosses the edge of the page whole and have no note of their own on it.
const UNCUT_FORMATS: [&str; 7] = ["dxf", "dwg", "wmf", "pict", "vectorcraft", "ai", "eps"];

/// The artboard of `doc` that objects `ids` are on, whose crop is `art`: the one that shows the largest part of them, by
/// the area that the boxes of what each object draws cover on it.
/// The first artboard wins ties. `None` when no artboard shows any.
fn home_board(doc: &Document, crops: &OutputCrops, ids: &[NodeId], art: Rect) -> Option<Rect> {
    let overlap = |a: Rect, b: Rect| {
        let part = Rect::new(a.x0.max(b.x0), a.y0.max(b.y0), a.x1.min(b.x1), a.y1.min(b.y1));
        (part.x1 > part.x0 && part.y1 > part.y0).then_some(part)
    };
    let boards: Vec<Rect> = doc.artboards.iter().map(|b| b.rect).filter(|board| overlap(*board, art).is_some()).collect();
    if boards.is_empty() {
        return None;
    }
    let found = objects_of(doc, ids);
    let parts: Vec<Rect> = if found.iter().flat_map(|of| &of.objects).map(Placed::places).sum::<usize>() < 2 {
        vec![art]
    } else {
        // The gaps between the objects are on no artboard, so each counts by its own bounds. What the groups and layers
        // that hold it clip or change is measured by its crop.
        let drawn_doc = doc.without_template_sublayers();
        let symbols = drawn_doc.symbol_boxes();
        let drawn = |n: &Arc<Node>| vectorcraft_render::encode::output_bounds_of(&symbols, std::slice::from_ref(n));
        let shown = |of: &Found| {
            if !of.measured {
                return crops.crop(&[of.id]).into_iter().collect::<Vec<_>>();
            }
            let cut = holders(doc, of.id).any(|holder| holder.clips() || is_dressed(holder));
            let Some(inside) = (if cut { crops.crop(&[of.id]) } else { Some(art) }) else { return vec![] };
            let boxes = of.objects.iter().filter_map(|o| Some(o.boxes(drawn(&o.node)?)));
            boxes.flatten().filter_map(|part| overlap(part, inside)).collect()
        };
        found.iter().flat_map(shown).collect()
    };
    if let [only] = boards[..] {
        return parts.iter().any(|part| overlap(*part, only).is_some()).then_some(only);
    }
    let mut best: Option<(f64, Rect)> = None;
    for board in boards {
        let on_board: Vec<Rect> = parts.iter().filter_map(|part| overlap(*part, board)).collect();
        let shown = covered_area(&on_board);
        // Equal parts on two artboards can differ by rounding.
        if shown > 0.0 && best.is_none_or(|(most, _)| shown > most * (1.0 + 1e-12)) {
            best = Some((shown, board));
        }
    }
    best.map(|(_, board)| board)
}

/// The objects that the file of layer `id` of `doc` holds, with hidden and template sublayers kept whole for editing.
fn layer_art(doc: &Document, id: u64) -> Vec<NodeId> {
    fn walk(layer: &Node, out: &mut Vec<NodeId>) {
        for n in layer.children().into_iter().flatten().filter(|n| !n.is_ruler_guide()) {
            if n.is_layer() && n.visible && !n.is_template() {
                walk(n, out);
            } else {
                out.push(n.id);
            }
        }
    }
    let mut art = vec![];
    if let Some(layer) = doc.node(NodeId(id)) {
        walk(layer, &mut art);
    }
    art
}

/// The ones among layers `ids` of `doc` that Export for Screens has art to export of: those with a crop of their own art.
/// The files of links are looked for from `base`.
pub fn layers_with_art(doc: &Document, ids: &[NodeId], base: crate::cmd::links::LinkBase<'_>) -> HashSet<NodeId> {
    let layers: Vec<(NodeId, Vec<NodeId>)> =
        ids.iter().filter(|id| doc.node(**id).is_some_and(Node::is_layer)).map(|id| (*id, layer_art(doc, id.0))).collect();
    let all: Vec<NodeId> = layers.iter().flat_map(|(_, art)| art.iter().copied()).collect();
    let crops = OutputCrops::of(doc, &all, base);
    layers.into_iter().filter(|(_, art)| shows_any(doc, art) && crops.crop(art).is_some()).map(|(id, _)| id).collect()
}

/// Is any of objects `ids` of `doc`, or an object in the groups and layers among them, visible? The crop of a group
/// whose objects are all hidden is that of their layout boxes, so it does not tell.
fn shows_any(doc: &Document, ids: &[NodeId]) -> bool {
    fn shows(n: &Node) -> bool {
        n.visible
            && !n.is_template()
            && match &n.kind {
                NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => children.iter().any(|c| shows(c)),
                _ => true,
            }
    }
    ids.iter().any(|id| doc.node(*id).is_some_and(shows))
}

/// The crops the files of `rows` have, each once: the one of pictures and pages first, which PNG, SVG,
/// PDF and native rows have, then those of plots, drawings and metafiles.
fn crop_kinds(rows: &[Row]) -> Vec<CropKind> {
    let mut kinds: Vec<CropKind> = Vec::new();
    for kind in rows.iter().map(|r| CropKind::of(r.format.id)) {
        if kinds.contains(&kind) {
            continue;
        }
        let at = if kind == CropKind::Art { 0 } else { kinds.len() };
        kinds.insert(at, kind);
    }
    kinds
}

/// The ones among `kinds` whose files show nothing of object `id` of `doc` alone.
fn empty_rows(doc: &Document, id: NodeId, kinds: &[RowArt]) -> Vec<RowArt> {
    let crop = |kind: CropKind| match kind {
        CropKind::Art => export_crop(doc, &[id]),
        kind => crop_by(doc, &[id], kind),
    };
    let shows = |kind: &RowArt| crop(kind.crop).is_some() && (kind.without_images.is_none() || kind.shows(&super::export::alone(doc, &[id]), None));
    kinds.iter().copied().filter(|kind| !shows(kind)).collect()
}

/// The ones among `kinds` whose files show nothing of the object that `cuts` holds in the crops it has.
fn empty_cuts(cuts: &[Cut], kinds: &[RowArt], base: crate::cmd::links::LinkBase<'_>) -> Vec<RowArt> {
    let shows = |kind: &RowArt| cuts.iter().find(|cut| cut.kind == kind.crop).is_some_and(|cut| kind.shows(&cut.doc, Some(base)));
    kinds.iter().copied().filter(|kind| !shows(kind)).collect()
}

/// Give each HP-GL row without a pen table the first `MAX_PENS` distinct colors its plots use.
/// Every plot in the row uses the same table. Resolve linked files from `base` and return whether
/// any row has more colors than pens.
fn share_pens(rows: &mut [Row], items: &[Item], base: crate::cmd::links::LinkBase<'_>) -> Result<bool> {
    let mut many_colors = false;
    if items.len() < 2 {
        return Ok(many_colors);
    }
    for r in rows.iter_mut().filter(|r| r.format.id == "hpgl" && r.options.get("pens").is_none_or(Value::is_null)) {
        let mut pens: Vec<String> = Vec::new();
        'items: for item in items.iter().filter(|item| !item.is_empty_in(r)) {
            vectorcraft_doc::cancel::check()?;
            let (doc, region) = item.for_row(r);
            let (full, _) = crate::cmd::place::document::full_documents(doc, base);
            let _reads = full.use_prepared_placed_reads();
            let options = r.options_for(region, item.artboard)?;
            let (used, more) = vectorcraft_doc::cancel::quiet(|| super::hpgl::used_pens(&full, &options))?;
            many_colors |= more;
            for pen in used {
                if !pens.contains(&pen) {
                    if pens.len() == MAX_PENS {
                        many_colors = true;
                        break 'items;
                    }
                    pens.push(pen);
                }
            }
            // test-lint: allow silent-cut the caller adds MANY_COLORS to the warnings
            if more && pens.len() == MAX_PENS {
                break;
            }
        }
        if !pens.is_empty() {
            r.options["pens"] = json!(pens);
        }
    }
    Ok(many_colors)
}

impl ScreenParams {
    fn of(p: &Value) -> Result<Self> {
        if p.is_object() { Self::deserialize(p).map_err(|e| bad(C, e.to_string())) } else { Ok(Self::default()) }
    }

    /// An error when more than one of `assets`, `layers`, `selection` and `fullDocument` is given,
    /// and when `pdfs: "single"` is given with `assets`, `layers` or `selection: "each"`, whose
    /// files each hold the art of one item.
    fn one_source(&self) -> Result<()> {
        let sources = [self.full_document, self.assets.is_some(), self.layers.is_some(), self.selection.is_some()].iter().filter(|b| **b).count();
        if sources > 1 {
            return Err(bad(C, "give one of assets, layers, selection or fullDocument"));
        }
        let per_piece = self.assets.is_some() || self.layers.is_some() || self.selection.as_deref() == Some("each");
        if per_piece && self.pdfs.as_deref() == Some("single") {
            return Err(bad(C, "pdfs `single` writes artboards as the pages of one PDF: assets, layers and selection `each` write a PDF each"));
        }
        Ok(())
    }

    /// `selection`: `None` without it, `Some(false)` for `one` file, `Some(true)` for `each` object.
    fn selection_mode(&self) -> Result<Option<bool>> {
        match self.selection.as_deref() {
            None => Ok(None),
            Some("one") => Ok(Some(false)),
            Some("each") => Ok(Some(true)),
            Some(m) => Err(bad(C, format!("selection `{m}`: one or each"))),
        }
    }
}

/// How a batch export names its files and sorts them into folders.
struct Naming {
    /// The `name` pattern, when it holds more than spaces.
    pattern: Option<String>,
    /// The `prefix`, through [`file_part`].
    prefix: String,
    /// The document's name, safe as a file name (`<filename>`, the Full Document's item).
    filename: String,
    /// The date and time the pattern's tokens use.
    when: [i64; 6],
    counter_start: u64,
    /// The counter counts files rather than items.
    per_file: bool,
    folders: Folders,
    /// Export PDFs As › Single file.
    single_pdf: bool,
}

/// The timestamp filename tokens use when the export settings supply no date.
pub fn naming_time(s: &Session) -> Option<i64> {
    use vectorcraft_doc::metadata::{now_unix, output_time_with_clock};

    output_time_with_clock(|| s.recovery.host_time().or_else(now_unix))
}

impl Naming {
    /// The naming of params `o` for a document whose files are named `stem` ([`crate::DocState::save_stem`]).
    fn of(o: &ScreenParams, stem: &str, default_time: Option<i64>) -> Result<Self> {
        let folders = Folders::of(o)?;
        // A prefix names files, not folders.
        let prefix = file_part(o.prefix.as_deref().unwrap_or(""));
        let when = match o.date.as_deref() {
            Some(d) => naming::parse_date(d).ok_or_else(|| bad(C, format!("date `{d}`: YYYY-MM-DD")))?,
            None => default_time.map_or([1970, 1, 1, 0, 0, 0], vectorcraft_doc::metadata::civil),
        };
        let per_file = match o.counter_per.as_deref() {
            None | Some("item") => false,
            Some("file") => true,
            Some(c) => return Err(bad(C, format!("counterPer `{c}`: item or file"))),
        };
        let single_pdf = match o.pdfs.as_deref() {
            None | Some("multiple") => false,
            Some("single") => true,
            Some(m) => return Err(bad(C, format!("pdfs `{m}`: single or multiple"))),
        };
        let filename = safe_name(stem).unwrap_or_else(|| "Untitled".into());
        let pattern = o.name.clone().filter(|n| !n.trim().is_empty());
        Ok(Self { pattern, prefix, filename, when, counter_start: o.counter_start.unwrap_or(1), per_file, folders, single_pdf })
    }

    fn for_session(o: &ScreenParams, stem: &str, s: &Session) -> Result<Self> {
        Self::of(o, stem, naming_time(s))
    }

    /// The sub-folder (`None` for the export folder itself) and the file name of the file row `r`
    /// writes of `item`, the `index`th item (from 0), when `files` files came before it.
    fn file(&self, item: &Item, index: usize, files: u64, r: &Row) -> (Option<String>, String) {
        let counter = self.counter_start.saturating_add(if self.per_file { files } else { index as u64 });
        let ext = r.format.extensions.first().copied().unwrap_or(r.format.id);
        let prefix = &self.prefix;
        let stem = match self.pattern.as_deref() {
            Some(pattern) => {
                let parts = NameParts {
                    filename: &self.filename,
                    name: &item.name,
                    index: index + 1,
                    counter,
                    format: ext,
                    scale: &if r.format.raster { r.size.label() } else { String::new() },
                    suffix: &r.suffix,
                    when: self.when,
                };
                let named = naming::render(pattern, &parts);
                let named = if named.is_empty() { item.stem.clone() } else { named };
                if naming::has_suffix_token(pattern) { format!("{prefix}{named}") } else { format!("{prefix}{named}{}", r.suffix) }
            }
            None => format!("{prefix}{}{}", item.stem, r.suffix),
        };
        let file = safe_file_name(&format!("{stem}.{ext}"));
        let sub = match self.folders {
            Folders::None => None,
            Folders::Rows => Some(safe_file_name(&r.folder)),
            Folders::Format => Some(ext.to_string()),
            Folders::Item => Some(item.stem.clone()),
            Folders::ItemFormat => Some(format!("{}/{ext}", item.stem)),
        };
        (sub, file)
    }
}

/// The format rows `p` asks for (`formats`, else `preset`'s, else one PNG at 1x), each with the
/// format's `settings` and the top-level `antiAlias`. A saved step plays without the values that are
/// refused now, as when it was recorded. Its `flattener` of the wrong type stays in the row's options:
/// it overrides the format's settings and makes the row a file of its own ([`Row::file_key`]).
fn rows_of(s: &Session, p: &Value, preset: Option<&str>) -> Result<Vec<Row>> {
    let recorded = p.as_object().filter(|_| crate::cmd::is_reading_saved_step());
    let refused = |format: &str, key: &str, value: &Value| key != "flattener" && is_refused_option(format, key, value);
    let recorded = recorded.map(|p| Value::Object(without_values(p.clone(), refused)));
    let p = recorded.as_ref().unwrap_or(p);
    let settings = settings_of(p)?;
    let rows: Vec<Value> = match (preset, p.get("formats")) {
        (Some(_), Some(f)) if !f.is_null() => return Err(bad(C, "give formats or a preset, not both")),
        (Some(id), _) => preset_rows(id).ok_or_else(|| bad(C, format!("preset `{id}`: mobile or density")))?,
        (None, Some(Value::Array(rows))) => rows.clone(),
        (None, None | Some(Value::Null)) => vec![json!({})],
        (None, Some(v)) => return Err(bad(C, format!("formats must be an array of rows, not {v}"))),
    };
    let mut rows: Vec<Row> = rows.iter().map(|r| Row::parse(s, r, &settings)).collect::<Result<_>>()?;
    if rows.is_empty() {
        return Err(bad(C, "no formats to export"));
    }
    // A top-level anti-aliasing mode applies to every row that doesn't name its own.
    if let Some(aa) = p.get("antiAlias") {
        for r in &mut rows {
            if let Some(m) = r.options.as_object_mut() {
                m.entry("antiAlias").or_insert_with(|| aa.clone());
            }
            // Two rows whose options are now the same are one file.
            r.key = r.file_key();
        }
    }
    let of_art = ["assets", "layers", "selection"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null()));
    if of_art && p.get("artboardSize") == Some(&json!(true)) {
        rows.iter_mut().for_each(Row::keep_artboards);
    }
    Ok(rows)
}

/// A note for each option of a format row (`formats`) or of a format's `settings` in the request
/// `asked` that some format takes but the file the row writes, or every row of that format writes,
/// doesn't read (`{format: png, quality: 80}`), in the wording of a save's note and named as the
/// request names it (`formats[0].quality`, `settings.png.quality`). The rows and settings the
/// export writes with are those of `p` (`asked` with a preset or the remembered settings laid
/// under it). A row's own keys (`ppi`, `scale`, `suffix`…) get none in a row and one in a format's
/// settings, where the export doesn't use them. The keys the export reads for every format
/// (`includeArtboardFill`, `richBlack`, `params`) and an artboard choice (the export picks the
/// artboards) get none, and neither do the other options of an exporter plug-in's format.
pub(crate) fn unused_option_notes(asked: &Value, p: &Value) -> Vec<String> {
    let listed = |k: &str| super::FORMATS.iter().filter(|f| f.write).flat_map(|f| f.options).any(|o| o.name == k);
    let own = |k: &str| {
        ROW_KEYS.contains(&k) || ARTBOARD_PARAMS.contains(&k) || matches!(k, "useArtboards" | "includeArtboardFill" | "richBlack" | "params")
    };
    // The keys of `given` that `f`, writing with `options` (the format's settings and the row's
    // own), doesn't read.
    let unread = |f: &Format, given: &Map<String, Value>, options: &Value| -> Vec<String> {
        if vectorcraft_plugins::export::by_format(f.id).is_some() {
            return Vec::new();
        }
        let legacy = super::save::legacy_file(C, f, options);
        given.iter().filter(|(k, v)| !v.is_null() && !own(k) && listed(k) && !export_reads(f, legacy, k)).map(|(k, _)| k.clone()).collect()
    };
    let note = |key: String, f: &Format, options: &Value| super::save::unused_option_note(&key, &super::save::written_as(C, f, options));
    let settings = p.get("settings").and_then(Value::as_object);
    let of_format = |id: &str| settings.and_then(|s| s.get(id)).and_then(Value::as_object).cloned().unwrap_or_default();
    // A row's format and the options it writes with.
    let row_of = |row: &Value| -> Option<(&'static Format, Value)> {
        let (Some(row), Ok(f)) = (row.as_object(), writable(C, Some(str_param(row, "format").unwrap_or("png")), None)) else { return None };
        let mut options = of_format(f.id);
        options.extend(row.iter().map(|(k, v)| (k.clone(), v.clone())));
        Some((f, Value::Object(options)))
    };
    let mut out: Vec<String> = Vec::new();
    if let Some(Value::Array(rows)) = asked.get("formats") {
        for (i, row) in rows.iter().enumerate() {
            let (Some((f, options)), Some(given)) = (row_of(row), row.as_object()) else { continue };
            out.extend(selected_only_note(f, given, &format!("formats[{i}]")));
            out.extend(unread(f, given, &options).into_iter().map(|k| note(format!("formats[{i}].{k}"), f, &options)));
        }
    }
    // The rows written, each with its own keys: a format's settings are read as each of its rows
    // writes them (a row may name another `.ai` version), else as they are.
    let written: Vec<(&Format, Value, Map<String, Value>)> = match p.get("formats") {
        Some(Value::Array(rows)) => {
            rows.iter().filter_map(|row| row_of(row).map(|(f, options)| (f, options, row.as_object().cloned().unwrap_or_default()))).collect()
        }
        _ => Vec::new(),
    };
    for (id, given) in asked.get("settings").and_then(Value::as_object).into_iter().flatten() {
        let (Some(given), Ok(f)) = (given.as_object(), writable(C, Some(id), None)) else { continue };
        out.extend(selected_only_note(f, given, &format!("settings.{id}")));
        let mut rows: Vec<(&Value, Option<&Map<String, Value>>)> =
            written.iter().filter(|(g, ..)| g.id == f.id).map(|(_, o, row)| (o, Some(row))).collect();
        let alone = Value::Object(of_format(f.id));
        if rows.is_empty() {
            rows.push((&alone, None));
        }
        let unread_by: Vec<Vec<String>> = rows.iter().map(|(o, _)| unread(f, given, o)).collect();
        // A setting a row reads and doesn't give itself is used. One no row uses is noted when a
        // row doesn't read it, naming the first such row's file.
        for (k, v) in given {
            // `Row::parse` leaves these out of every format's settings.
            if is_row_key(f.id, k) {
                if !v.is_null() {
                    out.push(format!("`settings.{id}.{k}` was not used: only a row of `formats` sets it"));
                }
                continue;
            }
            // A row's own key, null too, replaces the setting.
            let overridden = |row: Option<&Map<String, Value>>| row.is_some_and(|r| r.contains_key(k));
            let used = rows.iter().zip(&unread_by).any(|((_, row), u)| !u.contains(k) && !overridden(*row));
            let unread_row = rows.iter().zip(&unread_by).find(|(_, u)| u.contains(k));
            if let (false, false, Some(((options, _), _))) = (v.is_null(), used, unread_row) {
                out.push(note(format!("settings.{id}.{k}"), f, options));
            }
        }
    }
    out
}

/// The note on `selectedOnly: true` among the options `given` at `place` for a drawing in format `f`: the export
/// picks the art of each file.
fn selected_only_note(f: &Format, given: &Map<String, Value>, place: &str) -> Option<String> {
    let set = matches!(f.id, "dxf" | "dwg") && given.get("selectedOnly") == Some(&Value::Bool(true));
    set.then(|| format!("`{place}.selectedOnly` was not used: `selection` exports the selected objects alone"))
}

/// Check the export settings in `p` (formats, preset, settings…) as an export would read them.
pub(crate) fn check_settings(s: &Session, p: &Value) -> Result<()> {
    rows_of(s, p, ScreenParams::of(p)?.preset.as_deref()).map(|_| ())
}

/// `name` the way a case-insensitive file system compares names: lower-cased, then each character
/// upper-cased where its upper case is one character. Names with the same lower case give the
/// same key, and so do `ΟΣ`, `ος` and `οσ` (`ΟΣ`); `ᾈ` and `ᾀ` give `ᾀ`, and `ß` stays `ß`.
/// Dotless `ı` stays `ı`, as NTFS and Unicode case folding outside Turkic languages keep it apart
/// from `i` and `I`.
pub(crate) fn fold(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| {
            if c == 'ı' {
                return c;
            }
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

thread_local! {
    /// The [`fold`]ed names the exports run by [`sharing_names`] on this thread have taken so far.
    static SHARED_NAMES: std::cell::RefCell<Option<HashSet<String>>> = const { std::cell::RefCell::new(None) };
}

/// `f`, with every `document.exportForScreens` it runs on this thread naming its files around
/// the names the ones before it took, so a later export does not write over an earlier one's file
/// (it numbers its own: `-2`, `-3`…).
pub(crate) fn sharing_names<T>(f: impl FnOnce() -> T) -> T {
    let outer = SHARED_NAMES.with(|n| n.borrow_mut().replace(HashSet::new()));
    let r = f();
    SHARED_NAMES.with(|n| *n.borrow_mut() = outer);
    r
}

/// The key the names taken by an earlier export are held under in [`Output::taken`]: no file of
/// this export has it.
const EARLIER_EXPORT: &str = "\0earlier export";
/// What wrote an image that a drawing links to, in [`Output::taken`].
const LINKED_IMAGE: &str = "\0linked image";

/// The file names (and bytes) an export wrote, or the files it returns.
#[derive(Default)]
struct Output {
    /// Relative names already used, by their [`fold`]ed spelling, with what wrote each (two
    /// identical rows write one file; different files that would share a name get `-2`, `-3`…).
    taken: std::collections::HashMap<String, String>,
    /// Each sub-folder as the first file in it spells it, by its [`fold`]ed name.
    folders: std::collections::HashMap<String, String>,
    /// For each [`fold`]ed name asked for, the number to try next: many files given one name
    /// would otherwise try `-2`, `-3`… from the start each time.
    next: std::collections::HashMap<String, u64>,
    /// Each [`fold`]ed name asked for with the file (`key`) that got a name from it.
    claimed: HashSet<(String, String)>,
    /// `(relative name, bytes)` kept to return or zip (empty when written to a folder).
    kept: Vec<(String, Vec<u8>)>,
    /// The paths written.
    written: Vec<String>,
}

impl Output {
    /// An output whose files (not those of a `zip`) are named around the names earlier exports of
    /// a [`sharing_names`] run took.
    fn sharing(zip: bool) -> Self {
        let mut out = Self::default();
        if !zip {
            SHARED_NAMES.with(|n| {
                for name in n.borrow().iter().flatten() {
                    out.taken.insert(name.clone(), EARLIER_EXPORT.to_string());
                }
            });
        }
        out
    }

    /// The name the file `key` writes as `name` takes: `name`, else `name-2`, `name-3`… when
    /// another file has it, with or without a name pattern; `None` when the same file (`key`) was
    /// written as `name` already. Names are compared without case, and a sub-folder keeps the
    /// spelling of the first file put in it.
    fn claim(&mut self, name: &str, key: &str) -> Option<String> {
        let name = match name.rsplit_once('/') {
            Some((dir, file)) => {
                let dir = self.folders.entry(fold(dir)).or_insert_with(|| dir.to_string());
                format!("{dir}/{file}")
            }
            None => name.to_string(),
        };
        let asked = (fold(&name), key.to_string());
        // The same file under the same name again: it has its name already.
        if self.claimed.contains(&asked) {
            return None;
        }
        let (base, ext) = name.rsplit_once('.').map_or((name.as_str(), ""), |(b, e)| (b, e));
        let start = self.next.get(&asked.0).copied().unwrap_or(1);
        for n in start.. {
            let candidate = if n == 1 {
                name.to_string()
            } else if ext.is_empty() {
                format!("{base}-{n}")
            } else {
                format!("{base}-{n}.{ext}")
            };
            match self.taken.get(&fold(&candidate)) {
                Some(k) if k == key => return None,
                Some(_) => continue,
                None => {
                    self.taken.insert(fold(&candidate), key.to_string());
                    self.next.insert(asked.0.clone(), n + 1);
                    self.claimed.insert(asked);
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// The bytes of the files kept.
    fn kept_bytes(&self) -> u64 {
        self.kept.iter().map(|(_, bytes)| bytes.len() as u64).sum()
    }

    /// Write `bytes` as `name` (relative) under `folder` with `writer`, or keep them. An error when
    /// the files kept don't fit in the memory beside the ZIP or the reply made of them.
    fn put(
        &mut self,
        folder: Option<&str>,
        keep: bool,
        name: String,
        bytes: Vec<u8>,
        writer: &mut dyn FnMut(&str, &[u8]) -> Result<()>,
    ) -> Result<()> {
        match folder {
            Some(dir) if !keep => {
                let path = format!("{dir}/{name}");
                // A cancel that came while the file was encoded writes nothing more.
                vectorcraft_doc::cancel::check()?;
                writer(&path, &bytes)?;
                self.written.push(path);
            }
            _ => {
                self.kept.push((name, bytes));
                if keep {
                    check_zip(self.kept_bytes(), self.kept.iter().map(|(_, bytes)| bytes.len() as u64).max().unwrap_or(0))?;
                } else {
                    check_reply(self.kept_bytes(), 0)?;
                }
            }
        }
        Ok(())
    }

    /// Lists the file put last at `(written, kept)`, the numbers of files there were before some others.
    fn list_last_at(&mut self, (written, kept): (usize, usize)) {
        if let Some(files) = self.written.get_mut(written..).filter(|files| !files.is_empty()) {
            files.rotate_right(1);
        }
        if let Some(files) = self.kept.get_mut(kept..).filter(|files| !files.is_empty()) {
            files.rotate_right(1);
        }
    }

    /// An error when another file of the export took the name of the image `name` (relative) that a
    /// drawing links to: the drawing names the image by it. An image's name is made from its bytes, so
    /// an earlier export's file of the name is the same image.
    fn check_image_name(&self, name: &str) -> Result<()> {
        match self.taken.get(&fold(name)).map(String::as_str) {
            None | Some(LINKED_IMAGE | EARLIER_EXPORT) => Ok(()),
            Some(_) => Err(bad(C, format!("the image `{name}` that a drawing links to has the name of another file of the export"))),
        }
    }

    /// Write `bytes` as the image `name` (relative) that a drawing in the same folder links to, or
    /// keep them, once for all the drawings that show it. A file in `folder` that holds the bytes
    /// already is not written again.
    fn put_image(
        &mut self,
        folder: Option<&str>,
        keep: bool,
        name: String,
        bytes: &[u8],
        writer: &mut dyn FnMut(&str, &[u8]) -> Result<()>,
    ) -> Result<()> {
        if self.taken.insert(fold(&name), LINKED_IMAGE.to_string()).as_deref() == Some(LINKED_IMAGE) {
            return Ok(());
        }
        let Some(dir) = folder.filter(|_| !keep) else {
            return self.put(folder, keep, name, bytes.to_vec(), writer);
        };
        let path = format!("{dir}/{name}");
        if super::export_names::holds_bytes(&path, bytes) {
            self.written.push(path);
            return Ok(());
        }
        super::export_names::write_image_again(&path, bytes, || self.put(folder, keep, name, bytes.to_vec(), writer))?;
        super::export_names::note_image(&path, bytes);
        Ok(())
    }
}

/// Journal metadata for a completed export whose files an earlier replay step writes.
pub(crate) const REMEMBER_ONLY: &str = "rememberExportOnly";

/// File → Export for Screens: [`export`] (over the settings of `exportPreset`, when given), with
/// the params remembered in the document (`document.exportSettings`).
pub(super) fn export_for_screens(s: &mut Session, p: &Value) -> Result<Value> {
    // A folder the client gave, as against the one its `exportPreset` keeps.
    let given = p.get("folder").is_some();
    let asked = p;
    let p = with_preset(s, p)?;
    if s.replaying() && asked[REMEMBER_ONLY] == true {
        let mut settings = p;
        if let Some(o) = settings.as_object_mut() {
            o.remove(REMEMBER_ONLY);
        }
        remember(s, &settings);
        return Ok(Value::Null);
    }
    let hidden = if given { None } else { str_param(&p, "folder").filter(|f| !f.is_empty() && !super::access::shown(f)) };
    let mut r = export(s, &p, asked).map_err(|e| match hidden {
        Some(folder) => super::access::naming_in_error(e, folder),
        None => e,
    })?;
    if let Some(Some(export)) = s.screens_hand_off.as_mut()
        && let Some(folder) = hidden
    {
        export.hidden = Some((folder.to_string(), super::access::error_name(folder)));
    }
    if s.screens_hand_off.is_some() {
        let settings = ScreenExportSettings::prepare(s, &p);
        if let Some(Some(export)) = s.screens_hand_off.as_mut() {
            export.settings = settings;
        }
    } else if r.get("replaces").is_none() {
        remember(s, &p);
    }
    if !given && let Some(folder) = str_param(&p, "folder").filter(|f| !f.is_empty()) {
        leave_out_unreadable_folder(&mut r, folder);
    }
    Ok(r)
}

/// The reply `r` of an export into `folder`, a folder the client did not give, as the request being
/// served may see it: when `folder` is outside the read roots ([`super::access::shown`]), the ZIP's
/// `path` is left out and `files` names each file written relative to `folder` (`2x/Logo@2x.png`),
/// as the reply of an export to a ZIP names them. Replacement names use the same relative form.
fn leave_out_unreadable_folder(r: &mut Value, folder: &str) {
    if !super::access::shown(folder) {
        leave_out_folder(r, folder);
    }
}

/// The reply `r` of an export into `folder` with the ZIP's `path` left out and `files` named
/// relative to `folder` ([`leave_out_unreadable_folder`]).
fn leave_out_folder(r: &mut Value, folder: &str) {
    let Some(o) = r.as_object_mut() else { return };
    o.remove("path");
    let inside = format!("{folder}/");
    for key in ["files", "replaces"] {
        if let Some(Value::Array(files)) = o.get_mut(key) {
            for file in files {
                // A ZIP's files are named relative to it already.
                if let Some(name) = file.as_str().and_then(|path| path.strip_prefix(&inside)) {
                    *file = json!(name);
                }
            }
        }
    }
}

/// Is `value` of a type that an export refuses for option `key` of a row in format `format` or of the
/// settings of that format ([`check_option_types`])? An option that the format does not read is not refused.
fn is_refused_option(format: &str, key: &str, value: &Value) -> bool {
    !value.is_null()
        && match key {
            "flattener" => matches!(format, "eps" | "pdf") && !value.is_object(),
            "useArtboards" => (format == "eps" || ignores_use_artboards(format)) && !value.is_boolean(),
            "selectedOnly" => matches!(format, "dxf" | "dwg") && !value.is_boolean(),
            _ => false,
        }
}

/// Removes values from stored export settings that the settings and row readers refuse.
pub fn readable_settings(settings: Map<String, Value>) -> Map<String, Value> {
    without_values(settings, is_refused_option)
}

/// The settings of a preset in a file, without the values of the wrong type that earlier versions imported and
/// did not read. The options of a drawing were always checked, so the import still refuses them.
fn imported_settings(settings: Map<String, Value>) -> Map<String, Value> {
    without_values(settings, |format, key, value| key == "flattener" && is_refused_option(format, key, value))
}

/// `settings` without the names and format settings of the wrong type, and without the options that `refused`
/// picks by their format, key and value.
fn without_values(mut settings: Map<String, Value>, refused: impl Fn(&str, &str, &Value) -> bool) -> Map<String, Value> {
    match settings.get_mut("settings") {
        Some(Value::Object(all)) => {
            all.retain(|_, own| own.is_object());
            for (format, own) in all.iter_mut() {
                if let Some(own) = own.as_object_mut() {
                    own.retain(|key, value| !refused(format, key, value));
                }
            }
        }
        Some(_) => _ = settings.remove("settings"),
        None => {}
    }
    for row in settings.get_mut("formats").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
        // A name of the format in a row can be another one than its id, such as an extension.
        let format = row.get("format").and_then(Value::as_str).and_then(super::format).map_or("png", |f| f.id);
        row.retain(|key, value| match key.as_str() {
            "format" | "suffix" | "folder" => value.is_string(),
            key => !refused(format, key, value),
        });
    }
    settings
}

/// Export settings kept in the document or a preset, as the request being served may see them: a
/// `folder` outside the read roots ([`super::access::shown`]) is left out.
pub(super) fn leave_out_unreadable_settings_folder(mut settings: Map<String, Value>) -> Map<String, Value> {
    if settings.get("folder").and_then(Value::as_str).is_some_and(|f| !f.is_empty() && !super::access::shown(f)) {
        settings.remove("folder");
    }
    settings
}

// ---------- export presets ----------

/// A saved batch export: what to write and how to name and sort it, to use again
/// (`document.exportPresets.*`, `exportPreset`). Kept with the preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenExportPreset {
    pub name: String,
    /// The [`PRESET_KEYS`] of `document.exportForScreens` params.
    pub settings: Map<String, Value>,
}

/// What a preset keeps: the formats, their settings, the naming and the folders; not which art
/// (it changes with the document) nor where to (unless given).
pub const PRESET_KEYS: [&str; 16] = [
    "formats",
    "settings",
    "preset",
    "name",
    "prefix",
    "counterStart",
    "counterPer",
    "date",
    "folders",
    "subfolders",
    "includeBleed",
    "includeArtboardFill",
    "artboardSize",
    "antiAlias",
    "folder",
    "fullDocument",
];

/// The built-in export presets: (name, settings).
pub fn builtin_presets() -> Vec<ScreenExportPreset> {
    let marks = json!({"trim": true, "registration": true, "colorBars": true, "pageInfo": true});
    let preset = |name: &str, settings: Value| ScreenExportPreset { name: name.into(), settings: settings.as_object().cloned().unwrap_or_default() };
    vec![
        preset(
            "Logo Package",
            json!({
                "name": "<filename>-<name>",
                "folders": "format",
                "formats": [
                    {"format": "svg"},
                    {"format": "png", "scale": "1x", "suffix": ""},
                    {"format": "png", "scale": "2x", "suffix": "@2x"},
                    {"format": "pdf"},
                    {"format": "pdf", "suffix": "-print", "marks": marks},
                ],
            }),
        ),
        preset("Print-Ready PDF", json!({"formats": [{"format": "pdf", "suffix": "-print", "marks": marks, "bleed": {"useDocument": true}}]})),
    ]
}

/// The preset called `name`: a saved one, else a built-in one.
fn find_preset(s: &Session, name: &str) -> Option<ScreenExportPreset> {
    let saved = s.prefs.screen_export_presets.iter().find(|p| p.name == name);
    saved
        .map(|p| ScreenExportPreset { name: p.name.clone(), settings: readable_settings(p.settings.clone()) })
        .or_else(|| builtin_presets().into_iter().find(|p| p.name == name))
}

/// `p` over the settings of its `exportPreset`, when it names one (its own keys win).
pub(super) fn with_preset(s: &Session, p: &Value) -> Result<Value> {
    let Some(name) = crate::cmd::recorded_text(p, "exportPreset", C)? else { return Ok(p.clone()) };
    let preset = find_preset(s, name).ok_or_else(|| bad(C, format!("no export preset `{name}` (see document.exportPresets.list)")))?;
    Ok(over_settings(preset.settings, p))
}

/// `p`, less its `exportPreset`, over the `settings` of a preset.
fn over_settings(mut settings: Map<String, Value>, p: &Value) -> Value {
    if let Some(o) = p.as_object() {
        settings.extend(o.iter().filter(|(k, _)| k.as_str() != "exportPreset").map(|(k, v)| (k.clone(), v.clone())));
    }
    Value::Object(settings)
}

/// The command that saves an export preset.
pub(super) const PRESET_SAVE: &str = "document.exportPresets.save";
/// The command that adds the export presets of a file.
pub(super) const PRESET_IMPORT: &str = "document.exportPresets.import";

/// The params that an export with params `p` can have in a batch with the steps `changes`, each a
/// [`PRESET_SAVE`] or a [`PRESET_IMPORT`] with its params: over its `exportPreset` as saved now, and as
/// each step saves it. The batch plays its steps again for each source, so a step after the export
/// counts too. `None` when an import can give the preset, whose settings are not known before it runs.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn with_changed_presets(s: &Session, p: &Value, changes: &[(&str, &Value)]) -> Option<Vec<Value>> {
    let Some(name) = str_param(p, "exportPreset") else { return Some(vec![p.clone()]) };
    let now = find_preset(s, name).map(|preset| over_settings(preset.settings, p));
    // No step changes a built-in preset.
    if builtin_presets().iter().any(|preset| preset.name == name) {
        return Some(now.into_iter().collect());
    }
    if changes.iter().any(|(id, _)| *id == PRESET_IMPORT) {
        return None;
    }
    let saves = changes.iter().filter(|(_, step)| str_param(step, "name").and_then(preset_name).as_deref() == Some(name));
    let saved = saves.filter_map(|(_, step)| step["settings"].as_object()).map(|given| over_settings(kept_settings(given), p));
    Some(now.into_iter().chain(saved).collect())
}

/// The rows of `document.exportPresets.list`: the built-in presets, then `saved`, each
/// `{name, builtIn, settings}`.
pub fn preset_list(saved: &[ScreenExportPreset]) -> Value {
    let row =
        |p: &ScreenExportPreset, built_in: bool| json!({"name": p.name, "builtIn": built_in, "settings": readable_settings(p.settings.clone())});
    Value::Array(builtin_presets().iter().map(|p| row(p, true)).chain(saved.iter().map(|p| row(p, false))).collect())
}

pub(super) fn presets_list(s: &mut Session, _: &Value) -> Result<Value> {
    let saved: Vec<ScreenExportPreset> = s
        .prefs
        .screen_export_presets
        .iter()
        .map(|p| ScreenExportPreset { name: p.name.clone(), settings: leave_out_unreadable_settings_folder(p.settings.clone()) })
        .collect();
    Ok(json!({ "presets": preset_list(&saved) }))
}

/// The [`PRESET_KEYS`] of `given`.
fn kept_settings(given: &Map<String, Value>) -> Map<String, Value> {
    given.iter().filter(|(k, _)| PRESET_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// The [`PRESET_KEYS`] of `given`, refused as an error of command `cmd` when an export would
/// refuse them.
fn preset_settings(s: &Session, cmd: &str, given: &Map<String, Value>) -> Result<Map<String, Value>> {
    let settings = kept_settings(given);
    // Refuse what an export would refuse, now rather than when the preset is used.
    check_settings(s, &Value::Object(settings.clone())).map_err(|e| bad(cmd, e.to_string()))?;
    validate_naming(&Value::Object(settings.clone())).map_err(|e| bad(cmd, e.to_string()))?;
    let mut settings = settings;
    remove_passwords(&mut settings);
    Ok(settings)
}

/// Validates the naming parameters shared by Export for Screens and its presets.
pub fn validate_naming(params: &Value) -> Result<()> {
    Naming::of(&ScreenParams::of(params)?, "", None).map(drop)
}

/// The longest export preset name kept (characters), as for asset names (`assets::MAX_NAME`).
const MAX_PRESET_NAME: usize = 255;

/// `name` trimmed and at most [`MAX_PRESET_NAME`] characters long (`None` when empty), as
/// `assets::clean_name` keeps an asset name.
fn preset_name(name: &str) -> Option<String> {
    let n: String = name.trim().chars().take(MAX_PRESET_NAME).collect();
    (!n.is_empty()).then_some(n)
}

pub(super) fn presets_save(s: &mut Session, p: &Value) -> Result<Value> {
    const SAVE: &str = PRESET_SAVE;
    let name = str_param(p, "name").and_then(preset_name).ok_or_else(|| bad(SAVE, "give the preset a name"))?;
    if builtin_presets().iter().any(|b| b.name == name) {
        return Err(bad(SAVE, format!("`{name}` is a built-in preset: save under another name")));
    }
    let given = p.get("settings").and_then(Value::as_object).ok_or_else(|| bad(SAVE, "settings is an object of document.exportForScreens params"))?;
    let settings = preset_settings(s, SAVE, given)?;
    let preset = ScreenExportPreset { name: name.clone(), settings };
    let created = match s.prefs.screen_export_presets.iter_mut().find(|q| q.name == name) {
        Some(slot) => {
            *slot = preset.clone();
            false
        }
        None => {
            s.prefs.screen_export_presets.push(preset.clone());
            true
        }
    };
    Ok(json!({ "name": name, "created": created, "settings": preset.settings }))
}

pub(super) fn presets_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const DELETE: &str = "document.exportPresets.delete";
    let name = str_param(p, "name").ok_or_else(|| bad(DELETE, "missing `name`"))?;
    if builtin_presets().iter().any(|b| b.name == name) {
        return Err(bad(DELETE, format!("`{name}` is built in and stays")));
    }
    let before = s.prefs.screen_export_presets.len();
    s.prefs.screen_export_presets.retain(|q| q.name != name);
    if s.prefs.screen_export_presets.len() == before {
        return Err(bad(DELETE, format!("no saved export preset `{name}`")));
    }
    s.deleted_export_presets.insert(name.to_string());
    Ok(json!({ "deleted": name }))
}

impl Session {
    /// Take the names of the saved export presets that `document.exportPresets.delete` (on its own or
    /// as a step of a batch or an action; a script cannot run it) deleted since the last call. A name is
    /// listed also when a preset was saved under it again. A frontend that shows which preset is applied
    /// asks this.
    pub fn take_deleted_export_presets(&mut self) -> std::collections::BTreeSet<String> {
        std::mem::take(&mut self.deleted_export_presets)
    }
}

/// What `document.exportPresets.export` writes and `document.exportPresets.import` reads.
#[derive(Serialize, Deserialize)]
struct PresetFile {
    format: String,
    #[serde(default)]
    presets: Vec<ScreenExportPreset>,
}

/// The `format` of an export presets file, also its extension.
pub const PRESET_FILE_FORMAT: &str = "vcexportpresets";

/// The extensions of export presets files (opening one imports it).
pub const PRESET_FILE_EXTS: &[&str] = &[PRESET_FILE_FORMAT];

/// The most presets one file imports.
const MAX_IMPORT: usize = 1000;

/// The most bytes in an export presets file.
const MAX_PRESET_FILE_BYTES: usize = 4 << 20;

pub(super) fn presets_export(s: &mut Session, p: &Value) -> Result<Value> {
    const EXPORT: &str = "document.exportPresets.export";
    // A file holds no more presets than an import reads.
    let too_many = || bad(EXPORT, format!("more than {MAX_IMPORT} presets"));
    let presets = match p.get("names") {
        Some(Value::Array(names)) if names.len() > MAX_IMPORT => return Err(too_many()),
        Some(Value::Array(names)) => {
            let find = |n: &Value| {
                let n = n.as_str().ok_or_else(|| bad(EXPORT, "`names` lists preset names"))?;
                find_preset(s, n).ok_or_else(|| bad(EXPORT, format!("no export preset `{n}` (see document.exportPresets.list)")))
            };
            names.iter().map(find).collect::<Result<Vec<_>>>()?
        }
        None | Some(Value::Null) => s.prefs.screen_export_presets.clone(),
        Some(_) => return Err(bad(EXPORT, "`names` is a list of preset names")),
    };
    if presets.is_empty() {
        return Err(bad(EXPORT, "no saved export presets to export (name built-in ones in `names`)"));
    }
    if presets.len() > MAX_IMPORT {
        return Err(too_many());
    }
    let count = presets.len();
    let presets: Vec<ScreenExportPreset> = presets
        .into_iter()
        .map(|p| ScreenExportPreset { settings: leave_out_unreadable_settings_folder(readable_settings(p.settings)), ..p })
        .collect();
    let text = serde_json::to_string_pretty(&PresetFile { format: PRESET_FILE_FORMAT.into(), presets }).map_err(|e| bad(EXPORT, e.to_string()))?;
    if text.len() > MAX_PRESET_FILE_BYTES {
        return Err(bad(EXPORT, format!("export presets file is larger than {MAX_PRESET_FILE_BYTES} bytes")));
    }
    match crate::cmd::text_or_null(p, "path", EXPORT)? {
        Some(path) => {
            write_data_file(s, path, text.as_bytes(), EXPORT)?;
            Ok(json!({"path": path, "count": count}))
        }
        None => Ok(json!({"data": text, "count": count})),
    }
}

pub(super) fn presets_import(s: &mut Session, p: &Value) -> Result<Value> {
    const IMPORT: &str = PRESET_IMPORT;
    let bytes = match (str_param(p, "path"), str_param(p, "data"), str_param(p, "dataBase64")) {
        (Some(path), ..) => super::read_file_head(path, MAX_PRESET_FILE_BYTES + 1)?,
        (None, Some(text), _) => {
            if text.len() > MAX_PRESET_FILE_BYTES {
                return Err(bad(IMPORT, format!("export presets file is larger than {MAX_PRESET_FILE_BYTES} bytes")));
            }
            text.as_bytes().to_vec()
        }
        (None, None, Some(b64)) => {
            if b64.bytes().filter(|b| !b.is_ascii_whitespace()).count() > MAX_PRESET_FILE_BYTES.div_ceil(3) * 4 {
                return Err(bad(IMPORT, format!("export presets file is larger than {MAX_PRESET_FILE_BYTES} bytes")));
            }
            vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(IMPORT, "bad dataBase64"))?
        }
        _ => return Err(bad(IMPORT, "give `path`, `data` or `dataBase64`")),
    };
    if bytes.len() > MAX_PRESET_FILE_BYTES {
        return Err(bad(IMPORT, format!("export presets file is larger than {MAX_PRESET_FILE_BYTES} bytes")));
    }
    let file: PresetFile = serde_json::from_slice(&bytes).map_err(|e| bad(IMPORT, format!("not an export presets file: {e}")))?;
    if file.format != PRESET_FILE_FORMAT {
        return Err(bad(IMPORT, format!("not an export presets file (format `{}`)", file.format)));
    }
    if file.presets.len() > MAX_IMPORT {
        return Err(bad(IMPORT, format!("more than {MAX_IMPORT} presets")));
    }
    // Check the settings of every preset before adding any.
    let mut presets = vec![];
    for q in file.presets {
        let settings = preset_settings(s, IMPORT, &imported_settings(q.settings)).map_err(|e| match e {
            EngineError::BadParams { msg, .. } => bad(IMPORT, format!("`{}`: {msg}", q.name)),
            e => e,
        })?;
        let name = preset_name(&q.name).unwrap_or_else(|| "Export Preset".to_string());
        presets.push((name, settings));
    }
    let replace = switch_or(p, "replace", false, IMPORT)?;
    let saved = &mut s.prefs.screen_export_presets;
    let saved_before = saved.len();
    // A built-in name, or a saved one that stays, gets a number.
    let mut taken: std::collections::HashSet<String> =
        builtin_presets().into_iter().map(|b| b.name).chain(saved.iter().map(|q| q.name.clone())).collect();
    let mut imported = vec![];
    for (base, settings) in presets {
        if replace && let Some(slot) = saved.iter_mut().take(saved_before).find(|q| q.name == base) {
            slot.settings = settings;
            imported.push(base);
            continue;
        }
        let mut name = super::import_name(&base, |n| taken.contains(n));
        if name.chars().count() > MAX_PRESET_NAME {
            // A number after a long name stays within the limit: the name is cut to leave room for
            // a space and the longest number.
            let short: String = base.chars().take(MAX_PRESET_NAME - 21).collect();
            let short = short.trim_end();
            name = super::import_name(short, |n| n == short || taken.contains(n));
        }
        taken.insert(name.clone());
        saved.push(ScreenExportPreset { name: name.clone(), settings });
        imported.push(name);
    }
    Ok(json!({ "imported": imported }))
}

/// `settings` (a document's export settings) with export preset `name` applied as the Asset
/// Export panel applies one: its formats (or mobile/density `preset`), its format settings over
/// the ones there, its prefix (none when it has none), its folders (`folders`, or `subfolders`)
/// with Create Sub-folders on for a folder per row, its anti-aliasing and its Use Artboard Size.
pub(crate) fn with_export_preset(s: &Session, cmd: &str, settings: &mut Map<String, Value>, name: &str) -> Result<()> {
    let preset = find_preset(s, name).ok_or_else(|| bad(cmd, format!("no export preset `{name}` (see document.exportPresets.list)")))?.settings;
    if let Some(formats) = preset.get("formats") {
        settings.insert("formats".into(), formats.clone());
        settings.remove("preset");
    } else if let Some(p) = preset.get("preset") {
        settings.insert("preset".into(), p.clone());
        settings.remove("formats");
    }
    if let Some(given) = preset.get("settings").and_then(Value::as_object) {
        let all = settings.entry("settings").or_insert_with(|| json!({}));
        if !all.is_object() {
            *all = json!({});
        }
        if let Some(all) = all.as_object_mut() {
            for (id, o) in given {
                match (all.get_mut(id).and_then(Value::as_object_mut), o.as_object()) {
                    (Some(mine), Some(o)) => super::dxf::merge_format_settings(id, mine, o),
                    // Null leaves the format's settings as they are.
                    _ if o.is_null() => {}
                    _ => _ = all.insert(id.clone(), o.clone()),
                }
            }
        }
    }
    // No prefix is an empty one, so that the prefix of the last Export for Screens is not shown in its place.
    settings.insert("prefix".into(), preset.get("prefix").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!("")));
    // Its `folders` (Export for Screens shows it; empty is none, as an export reads it), else its
    // `subfolders` (a folder per row or none). Create Sub-folders is on for a folder per row, as
    // the dialog sets it.
    let folders = preset
        .get("folders")
        .and_then(Value::as_str)
        .map(|f| if f.is_empty() { "none" } else { f })
        .or_else(|| preset.get("subfolders").and_then(Value::as_bool).map(|b| if b { "rows" } else { "none" }));
    if let Some(f) = folders {
        settings.insert("folders".into(), json!(f));
        settings.insert("subfolders".into(), json!(f == "rows"));
    }
    if let Some(aa) = preset.get("antiAlias") {
        settings.insert("antiAlias".into(), aa.clone());
    }
    if let Some(on) = preset.get("artboardSize").filter(|v| v.is_boolean()) {
        settings.insert("artboardSize".into(), on.clone());
    }
    Ok(())
}

/// Does the file of `item` that row `r` writes carry the native document, and with it the
/// JavaScript files the document links ([`super::access::names_linked_scripts`])? A PDF holds the
/// artboards it is written with: those of `single` (Export PDFs As › Single file), every artboard
/// (Full Document), else the item's artboard of its document.
fn names_scripts(item: &Item, r: &Row, single: Option<&[usize]>) -> bool {
    if r.format.id != "pdf" {
        return super::access::names_linked_scripts(C, r.format.id, &r.options, item.doc.artboards.len());
    }
    let (doc, options) = match (single, &item.every_artboard) {
        (Some(boards), _) => {
            let mut options = r.options.clone();
            options["range"] = json!(boards.iter().map(|b| (b + 1).to_string()).collect::<Vec<_>>().join(", "));
            (&item.doc, options)
        }
        (None, Some(all)) => (all, r.options.clone()),
        (None, None) => match r.options_for(item.region, item.artboard) {
            Ok(options) => (&item.doc, options),
            Err(_) => return true,
        },
    };
    super::access::names_linked_scripts(C, "pdf", &options, doc.artboards.len())
}

/// The document the file of `item` that row `r` writes carries when it carries one
/// ([`names_scripts`]): Full Document's PDF of every artboard, the item's artboard alone for a
/// native, `.ai` or EPS row ([`board_document`]), else the item's document. `ungrown`: the document
/// with its artboards as they are, which a PDF row writes, when Include Bleed grew them by the
/// document's bleed.
fn carried_document<'a>(item: &'a Item, r: &Row, single: Option<&[usize]>, ungrown: Option<&'a Document>) -> std::borrow::Cow<'a, Document> {
    match (&item.every_artboard, r.format.id, single) {
        (_, "pdf", _) if let Some(doc) = ungrown => std::borrow::Cow::Borrowed(doc),
        (Some(all), "pdf", None) => std::borrow::Cow::Borrowed(&**all),
        _ if r.whole_document() && item.artboard.is_some() => std::borrow::Cow::Owned(board_document(item, ungrown.is_some())),
        _ => std::borrow::Cow::Borrowed(&*item.doc),
    }
}

/// The document a native, `.ai` or EPS row writes for `item`'s artboard: that artboard alone, with
/// its background color and the art on it, as Save's separateArtboards writes it (#3868). When
/// Include Bleed grew the artboard (`grown`), the artboard already holds the bleed, so the document
/// is written with a bleed of 0: opened again, its pages are not grown by the bleed a second time.
/// An asset, a layer, a selection or Full Document keeps all the art it holds, its template
/// sublayers included; with Use Artboard Size only the art on the artboard. The writer of a legacy `.ai` file leaves out what is off the page.
fn board_document(item: &Item, grown: bool) -> Document {
    let mut d = single_artboard(&item.doc, item.region, &item.name);
    if let (Some(a), Some(from)) = (d.artboards.first_mut(), item.doc.artboards.get(item.artboard.unwrap_or(0))) {
        a.color = from.color;
    }
    if item.alone || item.every_artboard.is_some() {
        (d.last_view, d.layers_open) = (None, None);
    }
    if item.on_artboard() {
        super::save::keep_art_on(&mut d, item.region, item.drawn.get_or_init(|| super::save::DrawnBoxes::of(&item.doc)));
    }
    if grown && item.every_artboard.is_none() {
        d.setup.bleed = [0.0; 4];
    }
    d
}

/// Every chosen artboard (asset, layer, selected object) in every format row, one file each (a PDF
/// holds its artboard alone), or with `fullDocument` one file per row (a PDF of every artboard,
/// else the bounds of all art). Items that share a name get `-2`, `-3`… instead of overwriting, and
/// so do different files that would share a name, with or without the `name` pattern. The reply's
/// `warnings` lists every warning the encoders give for the files, each once, what the files lose
/// first ([`super::note_texts`]), and a note for each option of the request `asked` (`p` before a
/// preset or the remembered settings were laid under it) that the files the rows write don't read
/// ([`unused_option_notes`]).
pub(crate) fn export(s: &mut Session, p: &Value, asked: &Value) -> Result<Value> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    switch_or(asked, "acknowledgeLoss", false, C)?;
    if asked.get("openLocation").is_some_and(|v| !v.is_boolean() && !v.is_null()) {
        return Err(bad(C, "`openLocation` is true or false"));
    }
    let unused = unused_option_notes(asked, p);
    let o = ScreenParams::of(p)?;
    let rows = rows_of(s, p, o.preset.as_deref())?;
    check_written_passwords(p, &rows)?;
    o.one_source()?;
    // `<filename>`: the document's file, as Save names it, or its title before it is saved.
    let st = s.doc()?;
    let naming = Naming::for_session(&o, &st.save_stem(), s)?;
    let selection = o.selection_mode()?;
    let selected = if selection.is_some() { selected_artwork(s)? } else { vec![] };
    let original = s.doc()?.doc.clone();
    // Include Bleed: each artboard grown by the document's bleed. The files of assets, layers and a
    // selection have the bounds of their art, or with Use Artboard Size those of the artboard as it is.
    let pieces = o.assets.is_some() || o.layers.is_some() || o.selection.is_some();
    let grown = o.include_bleed && original.setup.has_bleed() && !pieces;
    let doc = if grown {
        let mut d = (*original).clone();
        for a in &mut d.artboards {
            a.rect = original.setup.bleed_rect(a.rect);
        }
        Arc::new(d)
    } else {
        original.clone()
    };
    // A PDF page of an artboard keeps the artboard as its TrimBox and puts its row's bleed around
    // it once: it is written from the document with the artboards as they are.
    let ungrown = grown.then_some(original);
    let trim_inner_lobes = trims_inner_lobes();
    let type_edges = s.prefs.warn_type_over_artboard_edge;
    let base = crate::cmd::links::LinkBase::of(s.doc()?);
    let ((items, crop_lobe_fallback), opened_clips) = with_trim_inner_lobes(trim_inner_lobes, || {
        crate::cmd::rasterfx::with_opened_clip_warning(|| {
            with_lobe_fallback(|| items(&doc, &o, selection, &selected, &naming.filename, &rows, Some(base)))
        })
    });
    let items = items?;
    for row in &rows {
        let regions = items.iter().filter(|item| !item.is_empty_in(row)).map(|item| item.for_row(row).1);
        match row.format.id {
            "hpgl" => {
                for region in regions {
                    vectorcraft_cad::hpgl::write::check_region(region).map_err(|e| bad(C, e))?;
                }
            }
            "cmx" => {
                for region in regions {
                    vectorcraft_metafile::check_regions(&[region]).map_err(|e| bad(C, e))?;
                }
            }
            id => {
                let kind = match id {
                    "emf" => Kind::Emf,
                    "wmf" => Kind::Wmf,
                    "pict" => Kind::Pict,
                    _ => continue,
                };
                for region in regions {
                    super::metafile::check_regions(C, &[region], kind)?;
                }
            }
        }
    }
    for row in rows.iter().filter(|row| row.format.raster) {
        for item in items.iter().filter(|item| !item.is_empty_in(row)) {
            row.options_for(item.region, item.artboard)?;
            // The writer checks each file's size too, but only once earlier files are written.
            let scale = match row.size {
                ScreenSize::Ppi(ppi) => clamped_ppi(ppi) / 72.0,
                size => size.scale_for(C, item.region)?,
            };
            if let Ok((width, height)) = vectorcraft_render::raster_size(item.region, scale) {
                check_jxl_size(row.format, width, height)?;
            }
        }
    }
    // Before the folder is made or any row is written, with the artboards each file holds.
    let single: Option<Vec<usize>> = items.iter().map(|i| i.artboard).collect::<Option<Vec<_>>>().filter(|a| naming.single_pdf && a.len() > 1);
    let st = s.doc()?;
    super::check_scripts_of(C, &st.doc, st.path.as_deref(), || rows.iter().any(|r| items.iter().any(|i| names_scripts(i, r, single.as_deref()))))?;
    // The file each item writes for each SVG row, before the folder is made or any row is written.
    for r in rows.iter().filter(|r| matches!(r.format.id, "svg" | "svgz")) {
        for item in items.iter().filter(|item| !item.is_empty_in(r)) {
            super::check_images_in(C, r.format.id, &item.doc, base, &r.options_for(item.region, item.artboard)?)?;
        }
    }
    // The native document the files of the other rows carry, each document looked through once.
    if crate::file_access::current().is_some() {
        let mut looked: HashSet<(usize, bool, Option<usize>, Option<&str>)> = HashSet::new();
        for r in rows.iter().filter(|r| !matches!(r.format.id, "svg" | "svgz")) {
            let (id, copied) = (r.format.id, super::access::copies_art(C, r.format.id, &r.options));
            // A single-file PDF carries the first item's document alone, as the writer writes it.
            let written = items.iter().enumerate().filter(|(_, item)| !item.is_empty_in(r));
            let carried = written.filter(|(index, _)| !(single.is_some() && r.format.id == "pdf" && *index > 0));
            for (_, item) in carried.filter(|(_, i)| names_scripts(i, r, single.as_deref())) {
                let all = item.every_artboard.is_some() && r.format.id == "pdf" && single.is_none();
                let board = item.artboard.filter(|_| !all && r.whole_document());
                let doc = || carried_document(item, r, single.as_deref(), ungrown.as_deref());
                // Formats that hold the art of placed documents hold it differently.
                if looked.insert((Arc::as_ptr(&item.doc) as usize, all, board, copied.then_some(id)))
                    && super::access::carried_names_hidden_file(id, copied, &doc(), base)
                {
                    return Err(bad(C, super::access::IMAGE_OUTSIDE));
                }
            }
        }
    }
    // Appearance of Black › Printing / Exporting for RGB raster rows. A recorded step keeps the choice made now for the
    // rows without their own.
    let rich = switch_or(p, "richBlack", s.prefs.black_output == "rich", C)?;
    s.note_journal("richBlack", json!(rich));
    // Include Artboard Fill off: the encoders leave the background colors out.
    let fill = if o.include_artboard_fill == Some(false) { json!({ "includeArtboardFill": false }) } else { json!({}) };
    let rows = rows
        .into_iter()
        .map(|mut r| {
            if ungrown.is_some() {
                use_document_bleed(&mut r);
            }
            let row_rich = switch_or(&r.options, "richBlack", rich, C)?;
            let mut options = merge(merge(r.options.clone(), json!({ "richBlack": row_rich })), fill.clone());
            // Only a saved step still has a `flattener` of the wrong type here ([`rows_of`]).
            if is_refused_option(r.format.id, "flattener", &options["flattener"])
                && let Some(o) = options.as_object_mut()
            {
                o.remove("flattener");
            }
            Ok(Row { options, ..r })
        })
        .collect::<Result<Vec<_>>>()?;
    let st = s.doc()?;
    let link_paths = (st.path.clone(), st.links_from.clone());
    let export = ScreenExport {
        cmd: C,
        o,
        rows,
        naming,
        items,
        unused,
        trim_inner_lobes,
        type_edges,
        crop_lobe_fallback,
        opened_clips,
        hidden: None,
        ungrown,
        link_paths,
        settings: None,
        document_fonts: st.document_fonts(),
        // Only the request itself allows the loss: a preset or the remembered settings can't.
        lossy: lossy_source(st, asked),
    };
    check_replaceable(export.targets().iter().map(String::as_str))?;
    let replaced = export.replaced(s.replace_check.as_ref());
    let asks = (!replaced.is_empty()).then(|| replaces_reply(&replaced));
    match (&mut s.screens_hand_off, asks) {
        (Some(slot), asks) => {
            *slot = Some(export);
            Ok(asks.unwrap_or_default())
        }
        (None, Some(asks)) => Ok(asks),
        (None, None) => {
            let own = super::OwnFiles::of(s);
            export.targets().iter().try_for_each(|path| own.check(path))?;
            let mut collision = None;
            let reply = export.write(&mut |path, bytes| {
                let write = || super::access::write_export_file(path, bytes, s.replace_check.as_ref(), None);
                if collision.is_none() && !own.replacing(path, write)? {
                    collision = Some(path.to_string());
                }
                Ok(())
            })?;
            Ok(collision.map_or(reply, |path| replaces_reply(&[path])))
        }
    }
}

/// Do the PDF `options` (a built-in preset's settings under them) give the pages a bleed: the
/// document's, or a value above 0 on some side? Options the PDF encoder refuses count as giving
/// one, so they are left as they are for the encoder to refuse.
fn pdf_bleeds(options: &Value) -> bool {
    super::pdf::settings(C, options)
        .map_or(true, |s| s.bleed.use_document || [s.bleed.top, s.bleed.bottom, s.bleed.left, s.bleed.right].iter().any(|b| *b > 0.0))
}

/// Include Bleed with artboards: a PDF row `r` that sets no bleed of its own, and whose preset
/// gives none, puts the document's bleed around the artboard, and is the same file as a row that
/// asks for the document's bleed. A saved preset's bleed values stay, as they do in that row.
fn use_document_bleed(r: &mut Row) {
    if r.format.id == "pdf" && !r.bleed_given && !pdf_bleeds(&r.options) {
        match r.options.get_mut("bleed").and_then(Value::as_object_mut) {
            Some(b) => {
                b.insert("useDocument".into(), json!(true));
            }
            None => r.options["bleed"] = json!({ "useDocument": true }),
        }
        r.key = r.file_key();
    }
}

/// Export PDFs As › Single file: with several artboards, a PDF row writes them all as the pages of
/// one file, named as the document, with the first of them → those artboards.
fn single_pdf_artboards(naming: &Naming, items: &[Item]) -> Option<Vec<usize>> {
    items.iter().map(|i| i.artboard).collect::<Option<Vec<_>>>().filter(|a| naming.single_pdf && a.len() > 1)
}

/// Names the files of an export, item by item and row by row, as the export writes them.
struct FileNamer<'a> {
    naming: &'a Naming,
    /// Export PDFs As › Single file with several artboards.
    single: bool,
    /// The files named so far.
    files: u64,
}

impl<'a> FileNamer<'a> {
    fn new(naming: &'a Naming, items: &[Item]) -> Self {
        Self { naming, single: single_pdf_artboards(naming, items).is_some(), files: 0 }
    }

    /// The relative name of the file row `r` writes of `item`, the `index`th item, or `None` when
    /// it writes none: a file another row wrote already, or a single-file PDF past its first
    /// artboard. `out` holds the names taken before and takes this one.
    fn next(&mut self, out: &mut Output, index: usize, item: &Item, r: &Row) -> Option<String> {
        let single = self.single && r.format.id == "pdf";
        if single && index > 0 || item.is_empty_in(r) {
            return None;
        }
        let naming = self.naming;
        let document = single.then(|| Item {
            name: naming.filename.clone(),
            stem: naming.filename.clone(),
            doc: item.doc.clone(),
            artboard: None,
            region: item.region,
            cuts: Vec::new(),
            empty: Vec::new(),
            every_artboard: None,
            alone: item.alone,
            frame: item.frame,
            drawn: Default::default(),
        });
        let (sub, file) = naming.file(document.as_ref().unwrap_or(item), index, self.files, r);
        let name = sub.map_or_else(|| file.clone(), |d| format!("{d}/{file}"));
        let name = out.claim(&name, &format!("{}|{}", item.stem, r.key));
        self.files += u64::from(name.is_some());
        name
    }
}

/// An export as `document.exportForScreens` and `assets.export` take it from the session: the
/// params, the format rows, the naming, and each item with the document it writes
/// ([`Session::prepare_screen_export`]). [`ScreenExport::write`] encodes and writes its files
/// without the session, on any thread.
pub struct ScreenExport {
    /// The command whose errors it gives: `document.exportForScreens` or `assets.export`.
    cmd: &'static str,
    settings: Option<ScreenExportSettings>,
    o: ScreenParams,
    rows: Vec<Row>,
    naming: Naming,
    items: Vec<Item>,
    /// The notes on options the files don't read ([`unused_option_notes`]).
    unused: Vec<String>,
    /// Whether to trim inner stroke lobes, as set when the export was prepared.
    trim_inner_lobes: bool,
    /// Whether the files warn about type over an artboard's edge, as File Handling › Warn When
    /// Type Runs Over an Artboard's Edge was set when the export was prepared.
    type_edges: bool,
    /// Whether evaluating art for a crop kept a stroke's inner lobes.
    crop_lobe_fallback: bool,
    /// The warning when a crop was measured with clipping paths open.
    opened_clips: Option<&'static str>,
    /// The export folder and the name the request that prepared the export may see it by, when the
    /// folder came from the `exportPreset` and is outside that request's read roots: the reply and
    /// the errors of [`ScreenExport::write`] name it as [`export_for_screens`] does.
    hidden: Option<(String, String)>,
    /// Include Bleed with artboards: the document with the artboards as they are, which PDF rows
    /// write (the items hold the artboards grown by the bleed).
    ungrown: Option<Arc<Document>>,
    link_paths: (Option<String>, Option<String>),
    document_fonts: Option<Arc<crate::cmd::documentfonts::DocumentFonts>>,
    /// The files the document was read from and what reading each left out, while the export may not
    /// replace them ([`lossy_source`]).
    lossy: Option<LossySource>,
}

impl Session {
    /// The folder `document.exportForScreens` (`id`) with `params` writes into, the client's
    /// `folder` or else the one its `exportPreset` keeps, with the name the request being served may
    /// see it by when the reply leaves it out: a preset's folder outside the read roots, named by
    /// its own name ([`super::access::shown_path`]). `assets.export` takes no preset, so for it the
    /// folder is the client's. → `None` without a folder (the files come back in the reply) or for
    /// an unknown preset, which the export itself refuses.
    pub fn screen_export_folder(&self, id: &str, params: &Value) -> Option<(String, Option<String>)> {
        let given = params.get("folder").is_some();
        let p = if given || id == ASSETS { params.clone() } else { with_preset(self, params).ok()? };
        let folder = str_param(&p, "folder").filter(|f| !f.is_empty())?.to_string();
        let hidden = (!given && !super::access::shown(&folder)).then(|| super::access::shown_path(&folder).into_owned());
        Some((folder, hidden))
    }

    /// Run `assets.export` when `id` names it, else `document.exportForScreens`, with `params` as
    /// a command (checked and journaled as any other; settings are taken with `ScreenExport::take_settings`)
    /// that encodes and writes nothing → the export it prepared, which [`ScreenExport::write`]
    /// encodes and writes (on the desktop with Background Export on, Export for Screens and the
    /// Asset Export panel do this on the background thread).
    pub fn prepare_screen_export(&mut self, id: &str, params: &Value) -> Result<ScreenExport> {
        let cmd = if id == ASSETS { ASSETS } else { C };
        self.screens_hand_off = Some(None);
        let r = self.execute(cmd, params);
        let handed = self.screens_hand_off.take().flatten();
        match (r, handed) {
            (Err(e), _) => Err(e),
            (Ok(_), Some(export)) => Ok(ScreenExport { cmd, ..export }),
            // Every run that succeeds hands one over.
            (Ok(_), None) => Err(bad(cmd, "nothing to export")),
        }
    }
}

/// Settings of a prepared export, committed only after all its files were written.
pub struct ScreenExportSettings {
    uid: u64,
    reverts: u64,
    order: u64,
    settings: Map<String, Value>,
    first_folders: [(String, Value); 2],
    /// `settings` go over what the document remembers by then, and do not replace it.
    over: bool,
}

impl ScreenExportSettings {
    fn prepare(s: &mut Session, p: &Value) -> Option<Self> {
        let mut settings = p.as_object()?.clone();
        settings.remove("zip");
        settings.remove("assets");
        settings.remove("layers");
        settings.remove("acknowledgeLoss");
        settings.remove("richBlack");
        remove_passwords(&mut settings);
        let first_folders = first_folders(&s.prefs);
        let st = s.active_mut()?;
        st.exports_started += 1;
        Some(Self { uid: st.uid, reverts: st.reverts, order: st.exports_started, settings, first_folders, over: false })
    }

    /// `folder` and Open Location after Export alone, for an export of 3D assets without pictures: the active document keeps
    /// its other settings, as they are when the files are written. A document without settings gets Create Sub-folders as
    /// the last export left it when this export was prepared, or on by default.
    pub fn with_folder(s: &mut Session, folder: &str, open_location: bool) -> Option<Self> {
        let changed = Self::prepare(s, &json!({ "folder": folder, "openLocation": open_location }))?;
        Some(Self { over: true, ..changed })
    }

    /// Remember for the owning document unless it was closed, reverted, or a newer export completed. The folder and Open
    /// Location alone also go beside picture settings changed since the export started, unless those changed either too.
    pub fn remember(mut self, s: &mut Session) {
        let Some(st) = s.document_mut(self.uid) else { return };
        let remembered = if self.over { st.export_folder_remembered } else { st.exports_remembered };
        if st.reverts != self.reverts || remembered >= self.order {
            return;
        }
        st.exports_remembered = st.exports_remembered.max(self.order);
        st.export_folder_remembered = st.export_folder_remembered.max(self.order);
        if self.over {
            let mut settings = st.doc.export_settings.clone();
            if settings.is_empty() {
                settings.extend(self.first_folders);
            }
            settings.append(&mut self.settings);
            self.settings = settings;
        }
        if st.doc.export_settings != self.settings {
            Arc::make_mut(&mut st.doc).export_settings = self.settings;
            st.revision += 1;
        }
    }
}

impl ScreenExport {
    /// Keep the document fonts alive until the caller releases its staging lock.
    pub fn document_fonts(&self) -> Option<Arc<crate::cmd::documentfonts::DocumentFonts>> {
        self.document_fonts.clone()
    }

    /// Take the settings to remember after a successful write.
    pub fn take_settings(&mut self) -> Option<ScreenExportSettings> {
        self.settings.take()
    }
    /// Let [`ScreenExport::write`] make the file the document was read from too, although reading it
    /// left things out: its writer keeps the files, and the caller asks about that one before it
    /// writes them ([`source_overwrite_losses`](super::source_overwrite_losses)). A link to the
    /// document's own file under a name of another format is still refused.
    pub fn keep_for_caller(&mut self) {
        self.lossy = self.lossy.take().and_then(LossySource::without_losses);
    }

    /// The files [`ScreenExport::write`] writes into the export folder that `check` says to ask
    /// about before they are replaced; none without a folder.
    pub fn replaced(&self, check: Option<&ReplaceCheck>) -> Vec<String> {
        if check.is_none() {
            return vec![];
        }
        replaced(check, self.targets().iter().map(String::as_str))
    }

    /// The path of every file [`ScreenExport::write`] writes into the export folder; none without
    /// a folder.
    fn targets(&self) -> Vec<String> {
        let Some(dir) = self.o.folder.as_deref().filter(|f| !f.is_empty()) else { return vec![] };
        let mut names = vec![];
        if self.o.zip {
            names.push(zip_name(&self.naming));
        } else {
            let (mut out, mut namer) = (Output::sharing(false), FileNamer::new(&self.naming, &self.items));
            for (index, item) in self.items.iter().enumerate() {
                names.extend(self.rows.iter().filter_map(|r| namer.next(&mut out, index, item, r)));
            }
        }
        names.into_iter().map(|name| format!("{dir}/{name}")).collect()
    }

    /// Refuse the export when one of its files is the file the document was read from and reading
    /// it left things out ([`lossy_source`]).
    fn check_not_lossy_overwrite(&self) -> Result<()> {
        let Some(source) = &self.lossy else { return Ok(()) };
        check_files_not_lossy_overwrite(source, self.targets().iter().map(String::as_str), C)
    }

    /// Make the export folder, encode the files and write each with `writer` into the folder and
    /// its sub-folders, or keep them to zip (the zip written with `writer` into the folder) or to
    /// return → the reply of `document.exportForScreens`. It reports one progress step per file
    /// ([`vectorcraft_doc::cancel::progress`]), and a cancel stops it before it encodes or writes
    /// another file. When a file would replace the one the document was read from and reading it
    /// left things out, it makes and writes nothing, unless the params had `acknowledgeLoss` or
    /// the caller asks about that file itself ([`ScreenExport::keep_for_caller`]). A path that comes
    /// to lead to that file while the export is written stops it before `writer` gets that path.
    ///
    /// It makes and writes nothing either when a folder takes no new file and another file of the export would be
    /// replaced. An image that a DXF or DWG drawing links to counts as a new file unless it is there already. An export
    /// that stops with another error removes the new files that `writer` put in place and the folders it made, unless a
    /// file was replaced before: the error then names each file that was replaced. After a cancel the files that are
    /// finished stay.
    pub fn write(mut self, writer: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
        let cmd = self.cmd;
        let hidden = self.hidden.take();
        let lossy = self.lossy.clone();
        let writer = &mut |path: &str, bytes: &[u8]| {
            if let Some(source) = &lossy {
                check_files_not_lossy_overwrite(source, [path], C)?;
            }
            writer(path, bytes)
        };
        // A refusal names `assets.export` when that command prepared the export, as its reply does.
        let (trim, edges) = (self.trim_inner_lobes, self.type_edges);
        let r = self
            .check_not_lossy_overwrite()
            .and_then(|()| crate::cmd::fonts::checking_type_edges(edges, || with_trim_inner_lobes(trim, || encode_and_write(self, writer))))
            .map_err(|e| if cmd == C { e } else { crate::cmd::assets::of_cmd(cmd, e) });
        match hidden {
            Some((folder, name)) => {
                let mut r = r.map_err(|e| super::access::naming_as(e, &folder, &name))?;
                leave_out_folder(&mut r, &folder);
                Ok(r)
            }
            None => r,
        }
    }
}

/// The name of the ZIP an export named by `naming` is packed into.
fn zip_name(naming: &Naming) -> String {
    safe_file_name(&format!("{}{}.zip", naming.prefix, naming.filename))
}

/// [`ScreenExport::write`].
fn encode_and_write(export: ScreenExport, writer: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
    let files = FileSet::default();
    let writer = &mut |path: &str, bytes: &[u8]| files.write(path, bytes, || writer(path, bytes).map(|()| true)).map(drop);
    encode_into(&files, export, writer).map_err(|e| {
        if matches!(e, EngineError::Cancelled) {
            files.keep_files();
        }
        files.give_up(e)
    })
}

/// Refuses an export into `dir` that would replace a drawing in a folder that takes no new file, when an image that
/// the drawing links to ([`Row::links_images`]) is not there yet. Only the drawings in such a folder are encoded for
/// this. The folder of a drawing that is a new file itself is checked by [`FileSet::prepare`].
fn check_image_folders(dir: &str, (items, rows): (&[Item], &[Row]), naming: &Naming, base: crate::cmd::links::LinkBase<'_>) -> Result<()> {
    let is_file = |path: &str| std::path::Path::new(path).is_file();
    let (mut out, mut namer) = (Output::sharing(false), FileNamer::new(naming, items));
    // The folders that take a new file.
    let mut open = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        for r in rows {
            let Some(name) = namer.next(&mut out, index, item, r).filter(|_| r.links_images()) else { continue };
            let path = format!("{dir}/{name}");
            let folder = path.rsplit_once('/').map_or(dir, |(folder, _)| folder);
            if open.contains(folder) || !is_file(&path) {
                continue;
            }
            let Err(refused) = takes_file_beside(&path) else {
                open.insert(folder.to_string());
                continue;
            };
            vectorcraft_doc::cancel::check()?;
            let (art, region) = item.for_row(r);
            let options = item.options_in(r, region)?;
            let drawing = vectorcraft_doc::cancel::quiet(|| super::encode::encode_with_images(art, r.format.id, &options, base))?;
            if drawing.images.iter().any(|image| !is_file(&format!("{folder}/{}", image.name))) {
                return Err(refused);
            }
        }
    }
    Ok(())
}

/// [`encode_and_write`] with the folders noted in `files`, where `writer` notes the files.
fn encode_into(files: &FileSet, export: ScreenExport, writer: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let targets = export.targets();
    let ScreenExport {
        o,
        mut rows,
        naming,
        items,
        unused,
        crop_lobe_fallback,
        opened_clips,
        ungrown,
        link_paths,
        document_fonts: _document_fonts,
        ..
    } = export;
    let base = crate::cmd::links::LinkBase::of_files(link_paths.0.as_deref(), link_paths.1.as_deref());
    let many_colors = share_pens(&mut rows, &items, base)?;
    let folder = o.folder.as_deref().filter(|f| !f.is_empty());
    if let Some(dir) = folder {
        files.make_folder(dir)?;
        files.prepare(&targets)?;
        if !o.zip {
            check_image_folders(dir, (&items, &rows), &naming, base)?;
        }
    }
    let mut out = Output::sharing(o.zip);
    // The notes on the options, then the encoders' notes for every file, each once.
    let mut notes: Vec<Note> = Vec::new();
    for text in unused {
        add_note(&mut notes, Note::setting(text));
    }
    if crop_lobe_fallback {
        add_note(&mut notes, Note::loss(STROKE_OUTLINE_LOBES));
    }
    if let Some(warning) = opened_clips {
        add_note(&mut notes, Note::loss(warning));
    }
    if many_colors {
        add_note(&mut notes, Note::loss(MANY_COLORS));
    }
    if items.iter().any(|item| item.frame == Frame::NoArtboard) {
        add_note(&mut notes, Note::setting(OFF_ARTBOARDS));
    }
    // `null` leaves Preserve Editing to the PDF settings, which can turn it on.
    let editable = |r: &Row| match r.format.id {
        "pdf" => r.options["preserveEditing"] != false,
        "svg" | "svgz" => r.options["preserveEditing"] == true || r.options["svg"]["preserveEditing"] == true,
        id => UNCUT_FORMATS.contains(&id),
    };
    let uncut = |r: &Row| editable(r) && items.iter().any(|item| item.crosses_artboard_in(r));
    if rows.iter().any(uncut) {
        add_note(&mut notes, Note::setting(PAST_ARTBOARD));
    }
    // The document a PDF row writes: with Include Bleed, the artboards as they are.
    let pdf_doc = ungrown.as_deref();
    // A PDF page of an artboard has the artboard as its trim, with or without Include Bleed. A
    // page of its art's bounds has every object at its edge: it doesn't say whether art stops
    // short of the bleed.
    let artboard_page = |item: &Item, r: &Row| !item.alone || matches!(item.frame_in(r), Frame::Artboard { .. });
    let mut write = |on_page: bool, doc: &Document, format: &str, options: &Value| -> Result<(Vec<u8>, Vec<vectorcraft_svg::LinkedImage>)> {
        // The steps are the files: an encoder's own steps (artboards, pages) are not reported.
        let file = vectorcraft_doc::cancel::quiet(|| super::encode::encode_with_images(doc, format, options, base))?;
        for n in file.notes.into_iter().filter(|n| on_page || !super::pdf::is_short_of_bleed(&n.text)) {
            add_note(&mut notes, n);
        }
        Ok((file.bytes, file.images))
    };
    // A whole-document copy of an artboard of an item's document, for the formats that write
    // documents to edit.
    let mut board_docs: std::collections::HashMap<(usize, usize), Arc<Document>> = std::collections::HashMap::new();
    let mut namer = FileNamer::new(&naming, &items);
    // One step per item and row, the files a name collision skips included.
    let steps = (items.len() * rows.len()) as u64;
    let mut step = 0u64;
    let artboards = single_pdf_artboards(&naming, &items);
    for (index, item) in items.iter().enumerate() {
        for r in &rows {
            vectorcraft_doc::cancel::check()?;
            vectorcraft_doc::cancel::progress(step, steps, &format!("Exporting file {} of {steps}", step + 1));
            step += 1;
            let Some(name) = namer.next(&mut out, index, item, r) else { continue };
            let single = artboards.as_ref().filter(|_| r.format.id == "pdf");
            let on_page = artboard_page(item, r);
            let (bytes, images) = if let Some(boards) = single {
                let mut options = r.options.clone();
                options["range"] = json!(boards.iter().map(|b| (b + 1).to_string()).collect::<Vec<_>>().join(", "));
                write(on_page, pdf_doc.unwrap_or(&item.doc), "pdf", &options)?
            } else if let (Some(all), "pdf") = (&item.every_artboard, r.format.id) {
                // One page per artboard.
                let mut options = r.options.clone();
                options["range"] = json!("all");
                write(on_page, pdf_doc.unwrap_or(all), "pdf", &options)?
            } else if r.whole_document() && item.artboard.is_some() {
                let b = item.artboard.unwrap_or(0);
                let d = board_docs
                    .entry((Arc::as_ptr(&item.doc) as usize, b))
                    .or_insert_with(|| Arc::new(board_document(item, pdf_doc.is_some())))
                    .clone();
                let d = item.alone.then(|| super::export::for_format(C, r.format, &r.options, &d)).flatten().map_or(d, Arc::new);
                let mut options = r.options_for(item.region, None)?;
                // An EPS page is the artboard, not its art's bounds: an artboard without art still writes.
                if r.format.id == "eps" {
                    options["useArtboards"] = json!(true);
                }
                write(on_page, &d, r.format.id, &options)?
            } else {
                let (art, region) = item.for_row(r);
                let doc = if r.format.id == "pdf" { pdf_doc.unwrap_or(art) } else { art };
                let mut options = item.options_in(r, region)?;
                if r.format.raster {
                    options[HELD_BYTES] = json!(out.kept_bytes());
                }
                write(on_page, doc, r.format.id, &options)?
            };
            let sub = name.rsplit_once('/').map_or(String::new(), |(sub, _)| format!("{sub}/"));
            let images: Vec<(String, _)> = images.into_iter().map(|image| (format!("{sub}{}", image.name), image.bytes)).collect();
            // The images first, so no drawing is written whose images are missing. It is listed before them.
            images.iter().try_for_each(|(name, _)| out.check_image_name(name))?;
            let before = (out.written.len(), out.kept.len());
            for (name, bytes) in images {
                out.put_image(folder, o.zip, name, &bytes, writer)?;
            }
            out.put(folder, o.zip, name, bytes, writer)?;
            out.list_last_at(before);
        }
    }
    if !o.zip {
        SHARED_NAMES.with(|n| {
            if let Some(shared) = n.borrow_mut().as_mut() {
                shared.extend(out.taken.keys().cloned());
            }
        });
    }
    // A cancel that came while the last file was encoded returns no files. A folder export
    // without a ZIP has written every file by now, so it returns them.
    if o.zip || folder.is_none() {
        vectorcraft_doc::cancel::check()?;
    }
    // What the files lose first, across every file.
    let warnings = note_texts(&notes);
    if o.zip {
        let names: Vec<String> = out.kept.iter().map(|(n, _)| n.clone()).collect();
        let zip = super::zip::deflate(&out.kept, super::zip::FIXED_TIME, vectorcraft_doc::cancel::is_cancelled);
        // A cancel that came while the files were deflated returns and writes no archive.
        vectorcraft_doc::cancel::check()?;
        let zip = zip.map_err(|e| bad(C, e))?;
        if folder.is_none() {
            out.kept.clear();
            check_reply(zip.len() as u64, 0)?;
        }
        let zip_name = zip_name(&naming);
        return match folder {
            Some(dir) => {
                let path = format!("{dir}/{zip_name}");
                writer(&path, &zip)?;
                Ok(json!({ "path": path, "bytes": zip.len(), "files": names, "warnings": warnings }))
            }
            None => Ok(
                json!({ "name": zip_name, "dataBase64": vectorcraft_format::base64_encode(&zip), "bytes": zip.len(), "files": names, "warnings": warnings }),
            ),
        };
    }
    Ok(match folder {
        Some(_) => json!({ "files": out.written, "warnings": warnings }),
        None => {
            let files: Vec<Value> =
                out.kept.iter().map(|(name, bytes)| json!({ "name": name, "dataBase64": vectorcraft_format::base64_encode(bytes) })).collect();
            json!({ "files": files, "warnings": warnings })
        }
    })
}

/// The path, relative to the export folder, of the first file `document.exportForScreens` with
/// params `p` writes (sub-folders included: `2x/Logo@2x.png`): the first format row's file of the
/// first artboard, asset, layer or selected object, or of the whole document, named as [`export`]
/// names it. It encodes and writes nothing and cuts no art out of the document: of the objects
/// selected for a file each, it measures only the first ones, up to the first that draws something.
/// It does not refuse what the export refuses for drawing nothing: a checked asset or layer, the
/// selection as one file, or the Full Document with no visible art.
/// The Export for Screens dialog shows it on its Example line.
pub fn first_file(s: &Session, p: &Value) -> Result<String> {
    first_file_at(s, p, naming_time(s))
}

/// The first file with a sampled export clock reading. An explicit `date` in `p` still takes precedence.
pub fn first_file_at(s: &Session, p: &Value, time: Option<i64>) -> Result<String> {
    let p = with_preset(s, p)?;
    let o = ScreenParams::of(&p)?;
    let rows = rows_of(s, &p, o.preset.as_deref())?;
    o.one_source()?;
    let selection = o.selection_mode()?;
    let st = s.doc()?;
    let doc = &st.doc;
    let mut selected = if selection.is_some() { selected_artwork(s)? } else { vec![] };
    // A file per object: objects that draw nothing write no file.
    if selection == Some(true) {
        let kinds = RowArt::of_rows(&rows);
        selected = selected.into_iter().find(|id| empty_rows(doc, *id, &kinds).len() < kinds.len()).into_iter().collect();
    }
    let naming = Naming::of(&o, &st.save_stem(), time)?;
    let items = items(doc, &o, selection, &selected, &naming.filename, &rows, None)?;
    let first = items.first().and_then(|item| Some((item, rows.iter().find(|r| !item.is_empty_in(r))?)));
    let Some((item, r)) = first else { return Err(bad(C, "nothing to export")) };
    // Export PDFs As › Single file: a PDF row with several artboards writes one file named as the
    // document, as the export names it.
    let single = naming.single_pdf && r.format.id == "pdf" && items.len() > 1 && items.iter().all(|i| i.artboard.is_some());
    let document = single.then(|| Item {
        name: naming.filename.clone(),
        stem: naming.filename.clone(),
        doc: item.doc.clone(),
        artboard: None,
        region: item.region,
        cuts: Vec::new(),
        empty: Vec::new(),
        every_artboard: None,
        alone: item.alone,
        frame: item.frame,
        drawn: Default::default(),
    });
    let (sub, file) = naming.file(document.as_ref().unwrap_or(item), 0, 0, r);
    Ok(sub.map_or_else(|| file.clone(), |d| format!("{d}/{file}")))
}

/// The paths, relative to the export folder, of the row files `document.exportForScreens` with
/// params `p` writes, in the order it writes them. Rows that make the same file write it once.
/// The export reply also lists the images linked by DXF and DWG drawings.
/// Like [`first_file`], this lists names without encoding, writing, cutting out art, or checking
/// whether the export would refuse an item for drawing nothing. The Export for Screens dialog
/// counts these files, and its web build downloads one file as itself and several as one ZIP.
pub fn file_names(s: &Session, p: &Value) -> Result<Vec<String>> {
    file_names_of(s, &with_preset(s, p)?)
}

/// [`file_names`] for params `p` that name no `exportPreset`, as [`export`] takes them (the
/// `assets.export` command's params among them).
pub(crate) fn file_names_of(s: &Session, p: &Value) -> Result<Vec<String>> {
    let o = ScreenParams::of(p)?;
    let mut rows = rows_of(s, p, o.preset.as_deref())?;
    o.one_source()?;
    let selection = o.selection_mode()?;
    let st = s.doc()?;
    let doc = &st.doc;
    let selected = if selection.is_some() { selected_artwork(s)? } else { vec![] };
    let naming = Naming::for_session(&o, &st.save_stem(), s)?;
    let items = items(doc, &o, selection, &selected, &naming.filename, &rows, None)?;
    if o.include_bleed && doc.setup.has_bleed() && o.assets.is_none() && o.layers.is_none() && o.selection.is_none() {
        rows.iter_mut().for_each(use_document_bleed);
    }
    let (mut out, mut namer) = (Output::default(), FileNamer::new(&naming, &items));
    let mut names = vec![];
    for (index, item) in items.iter().enumerate() {
        names.extend(rows.iter().filter_map(|r| namer.next(&mut out, index, item, r)));
    }
    Ok(names)
}

/// What `o` exports a file of per row ([`Item`]): the whole document, the assets, the layers, the
/// selection (one item, or one per object), else the chosen artboards.
/// `rows`: the formats, which decide whether the Full Document's art is measured. `art`: each asset,
/// layer and selected object is cut out of the document, whose links are looked for from there;
/// without it, only the items' names are made, every item holds the whole document, and only one of
/// the objects of a file each is left out for drawing nothing.
fn items(
    doc: &Arc<Document>,
    o: &ScreenParams,
    selection: Option<bool>,
    selected: &[NodeId],
    filename: &str,
    rows: &[Row],
    art: Option<crate::cmd::links::LinkBase<'_>>,
) -> Result<Vec<Item>> {
    // Without the Full Document or artboards, the crops of the objects cut out.
    let cut_out: Option<Vec<NodeId>> = match (&o.assets, &o.layers) {
        _ if art.is_none() || o.full_document => None,
        (Some(ids), _) => Some(ids.iter().filter_map(|id| doc.asset(*id)).flat_map(|a| a.nodes.iter().copied()).collect()),
        (None, Some(ids)) => Some(ids.iter().flat_map(|id| layer_art(doc, *id)).collect()),
        (None, None) => selection.map(|_| selected.to_vec()),
    };
    let crops = art.zip(cut_out).map(|(base, ids)| OutputCrops::of(doc, &ids, base));
    // The art of `ids` alone, as an item named `name`, cut once for each crop the rows need in
    // which it shows something. With Use Artboard Size every crop uses the artboard of the
    // picture crop when there is one.
    let kinds = crop_kinds(rows);
    let cuts_of = |ids: &[NodeId], name: &str| -> Vec<Cut> {
        let Some(crops) = &crops else {
            return vec![Cut { kind: CropKind::Art, doc: doc.clone(), region: Rect::ZERO, frame: Frame::Own }];
        };
        let ids = doc.paint_order(ids.iter().copied());
        let mut home =
            if o.artboard_size && !kinds.contains(&CropKind::Art) { crops.crop(&ids).map(|art| home_board(doc, crops, &ids, art)) } else { None };
        let mut cuts = vec![];
        for kind in &kinds {
            let mut frame = Frame::Own;
            let page = |art: Rect| {
                if !o.artboard_size {
                    return None;
                }
                let board = *home.get_or_insert_with(|| home_board(doc, crops, &ids, art));
                let past = |board: Rect| [board.x0 - art.x0, board.y0 - art.y0, art.x1 - board.x1, art.y1 - board.y1];
                let crosses = |board: Rect| past(board).iter().any(|by| *by > 1e-6);
                frame = board.map_or(Frame::NoArtboard, |board| Frame::Artboard { crosses: crosses(board) });
                board
            };
            let Some((d, region)) = crops.isolated_on(&ids, name, *kind, page) else { continue };
            cuts.push(Cut { kind: *kind, doc: Arc::new(d), region, frame });
        }
        cuts
    };
    // The same for a file of every row: `None` when one of the crops shows nothing.
    let alone = |ids: &[NodeId], name: &str| Some(cuts_of(ids, name)).filter(|cuts| crops.is_none() || cuts.len() == kinds.len());
    // Each item's stem follows Windows' file-naming rules, and no two items share one, compared as
    // the item folders are (`fold`).
    let safe = |stems: Vec<String>| distinct_names_by(stems.iter().map(|s| safe_file_name(s)), fold);
    let named = |pieces: Vec<(String, Vec<Cut>, Vec<RowArt>)>, fallback: &str| -> Vec<Item> {
        let stems = safe(unique_file_names_keeping_dots(pieces.iter().map(|(n, ..)| (n.as_str(), fallback.to_string()))));
        pieces.into_iter().zip(stems).filter_map(|((name, cuts, empty), stem)| item_of(name, stem, cuts, empty)).collect()
    };
    if o.full_document {
        // The bounds of all visible art, as the one artboard of the files that aren't PDFs (a PDF
        // row writes every artboard of the document itself). It is named after the document: an
        // SVG of one artboard takes the artboard's name as its title (#3544), and this one stands
        // for the whole document.
        // Plots and drawings are measured by what they draw, as `useArtboards: false` measures them.
        let measured = |kind: CropKind, base| match kind {
            CropKind::Plot => full_art_bounds(doc, "hpgl", base),
            CropKind::Drawing => full_art_bounds(doc, "dxf", base),
            CropKind::Art | CropKind::Whole => crate::cmd::place::document::measured_full(doc, base, vectorcraft_render::encode::read_output_bounds),
        };
        let mut cuts = vec![];
        for kind in crop_kinds(rows) {
            let only_pdf = || kind == CropKind::Art && rows.iter().all(|r| r.format.id == "pdf" || CropKind::of(r.format.id) != kind);
            let Some(base) = art.filter(|_| !only_pdf()) else {
                cuts.push(Cut { kind, doc: doc.clone(), region: Rect::ZERO, frame: Frame::Own });
                continue;
            };
            let region = measured(kind, base).ok_or_else(|| bad(C, "nothing to export: the document has no visible art"))?;
            cuts.push(Cut { kind, doc: Arc::new(single_artboard(doc, region, &doc.title)), region, frame: Frame::Own });
        }
        let name = filename.to_string();
        let stem = safe_file_name(&name);
        let item = item_of(name, stem, cuts, Vec::new());
        return Ok(item.map(|item| Item { every_artboard: Some(doc.clone()), alone: false, ..item }).into_iter().collect());
    }
    if let Some(ids) = &o.assets {
        let mut pieces = vec![];
        for id in ids {
            let a = doc.asset(*id).ok_or_else(|| bad(C, format!("no asset {id} (see assets.list)")))?;
            if a.format_3d.is_some() {
                return Err(bad(C, format!("asset {id} is a 3D asset: assets.export3D writes it")));
            }
            let cuts = alone(&a.nodes, &a.name).ok_or_else(|| bad(C, format!("asset `{}` has no art to export", a.name)))?;
            pieces.push((a.name.clone(), cuts, Vec::new()));
        }
        if pieces.is_empty() {
            return Err(bad(C, "no assets to export"));
        }
        return Ok(named(pieces, "Asset"));
    }
    if let Some(ids) = &o.layers {
        let mut pieces = vec![];
        for id in ids {
            let layer = doc.node(NodeId(*id)).filter(|n| n.is_layer()).ok_or_else(|| bad(C, format!("no layer {id} (see layer.list)")))?;
            let name = layer.display_name();
            let art = layer_art(doc, *id);
            let cuts = if shows_any(doc, &art) { alone(&art, &name) } else { None };
            let cuts = cuts.ok_or_else(|| bad(C, format!("layer `{name}` has no art to export")))?;
            pieces.push((name, cuts, Vec::new()));
        }
        if pieces.is_empty() {
            return Err(bad(C, "no layers to export"));
        }
        return Ok(named(pieces, "Layer"));
    }
    if let Some(each) = selection {
        if selected.is_empty() {
            return Err(bad(C, "select something to export"));
        }
        let mut pieces = vec![];
        if each {
            let row_kinds = RowArt::of_rows(rows);
            for id in selected {
                let name = doc.node(*id).map(|n| n.display_name()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Selection".into());
                let cuts = cuts_of(&[*id], &name);
                // The rows whose file shows nothing of the object write none of it.
                let empty = match art {
                    Some(base) => empty_cuts(&cuts, &row_kinds, base),
                    None => empty_rows(doc, *id, &row_kinds),
                };
                if empty.len() < row_kinds.len() {
                    pieces.push((name, cuts, empty));
                }
            }
        } else if let Some(cuts) = alone(selected, "Selection") {
            pieces.push(("Selection".to_string(), cuts, Vec::new()));
        }
        if pieces.is_empty() {
            return Err(bad(C, "the selection has no art to export"));
        }
        return Ok(named(pieces, "Selection"));
    }
    let n = doc.artboards.len();
    let boards = o.boards.resolve(n).map_err(|e| bad(C, e))?.unwrap_or_else(|| (0..n).collect());
    if boards.is_empty() {
        return Err(bad(C, "the document has no artboard"));
    }
    let stems = safe(artboard_file_names_keeping_dots(doc, &boards));
    let drawn = Arc::<OnceLock<_>>::default();
    Ok(boards
        .into_iter()
        .zip(stems)
        .map(|(b, stem)| {
            let a = doc.artboards.get(b);
            let name = a.map(|a| a.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| stem.clone());
            let (region, drawn) = (a.map_or(Rect::ZERO, |a| a.rect), drawn.clone());
            let (cuts, empty) = (Vec::new(), Vec::new());
            Item {
                name,
                stem,
                doc: doc.clone(),
                artboard: Some(b),
                region,
                cuts,
                empty,
                every_artboard: None,
                alone: false,
                frame: Frame::Own,
                drawn,
            }
        })
        .collect())
}

/// The item of art that is cut out, each of `cuts` a document of that art on one artboard, and the
/// rows that show nothing of it, `empty`; `None` without a cut.
fn item_of(name: String, stem: String, mut cuts: Vec<Cut>, empty: Vec<RowArt>) -> Option<Item> {
    if cuts.is_empty() {
        return None;
    }
    let Cut { doc, region, frame, .. } = cuts.remove(0);
    Some(Item { name, stem, doc, artboard: Some(0), region, cuts, empty, every_artboard: None, alone: true, frame, drawn: Default::default() })
}

/// Keep the params of a successful export in the document (without `zip`, a delivery detail, `assets` and
/// `layers`, choices of art, and `acknowledgeLoss`, which holds for one export), so the dialog reopens on them.
fn remember(s: &mut Session, p: &Value) {
    if let Some(settings) = ScreenExportSettings::prepare(s, p) {
        settings.remember(s);
    }
}

/// The PDF passwords an export may be given (`security` of a PDF row or of `settings.pdf`).
const PASSWORD_KEYS: [&str; 2] = ["openPassword", "permissionsPassword"];

/// Left where [`remove_passwords`] took a password out: an export of these settings is refused
/// until a password is given again ([`check_passwords`]), rather than written unprotected.
pub(super) const PASSWORD_REQUIRED: &str = "passwordRequired";

/// `settings` without the PDF passwords anywhere in them: settings kept in the document (which
/// native saves write) or in the preferences hold the export's choices, never its secrets, as
/// the PDF settings themselves are saved without them. Where one was given, [`PASSWORD_REQUIRED`]
/// says so.
pub(super) fn remove_passwords(settings: &mut Map<String, Value>) {
    let mut removed = false;
    for key in PASSWORD_KEYS {
        removed |= settings.remove(key).is_some_and(|v| v.as_str().is_none_or(|p| !p.is_empty()));
    }
    if removed {
        settings.insert(PASSWORD_REQUIRED.into(), Value::Bool(true));
    }
    for v in settings.values_mut() {
        remove_passwords_in(v);
    }
}

/// [`check_passwords`] on the params `p` of an export that writes `rows`. The `settings` of a format
/// no row writes are not checked: PDF settings kept from another export don't stop one of pictures.
fn check_written_passwords(p: &Value, rows: &[Row]) -> Result<()> {
    let given = p.as_object().into_iter().flatten();
    given.filter(|(key, _)| *key != "settings").try_for_each(|(_, v)| check_passwords(v))?;
    rows.iter().filter_map(|row| p.get("settings")?.get(row.format.id)).try_for_each(check_passwords)
}

/// Refuse export params `v` that hold settings whose PDF passwords were left out
/// ([`PASSWORD_REQUIRED`]) without a password given again.
fn check_passwords(v: &Value) -> Result<()> {
    match v {
        Value::Object(m) => {
            let given = PASSWORD_KEYS.iter().any(|k| m.get(*k).and_then(Value::as_str).is_some_and(|p| !p.is_empty()));
            if m.get(PASSWORD_REQUIRED) == Some(&Value::Bool(true)) && !given {
                return Err(bad(
                    C,
                    "the PDF security settings were saved without their passwords: give openPassword or permissionsPassword again, or security without passwordRequired to export unprotected",
                ));
            }
            m.values().try_for_each(check_passwords)
        }
        Value::Array(items) => items.iter().try_for_each(check_passwords),
        _ => Ok(()),
    }
}

fn remove_passwords_in(v: &mut Value) {
    match v {
        Value::Object(m) => remove_passwords(m),
        Value::Array(items) => items.iter_mut().for_each(remove_passwords_in),
        _ => {}
    }
}

/// Make `settings` the document's export settings. Not an undo step (like the settings of any
/// export); the document has changed only if they differ.
pub(crate) fn store_settings(s: &mut Session, mut settings: Map<String, Value>) -> Result<()> {
    remove_passwords(&mut settings);
    let st = s.doc_mut()?;
    st.exports_started += 1;
    st.exports_remembered = st.exports_started;
    if ["folder", "openLocation"].iter().any(|key| st.doc.export_settings.get(*key) != settings.get(*key)) {
        st.export_folder_remembered = st.exports_started;
    }
    if st.doc.export_settings != settings {
        Arc::make_mut(&mut st.doc).export_settings = settings;
        st.revision += 1;
    }
    Ok(())
}

/// `document.exportSettings`: the Export for Screens settings the document last exported with.
pub(super) fn export_settings(s: &mut Session, _: &Value) -> Result<Value> {
    let settings = readable_settings(s.doc()?.doc.export_settings.clone());
    Ok(json!({ "settings": leave_out_unreadable_settings_folder(settings) }))
}

#[cfg(test)]
mod tests {
    use super::super::access::naming_in_message;
    use super::{Output, safe_file_name, written_stem};

    /// The name of a file written without asking for one is valid on every system and leaves room
    /// for an extension, also when the cut takes away what followed a device name.
    #[test]
    fn a_written_stem_is_a_valid_file_name() {
        let device = format!("NUL{}x", " ".repeat(200));
        let (accents, cut) = ("é".repeat(150), "é".repeat(100));
        let rows = [
            ("project.v2", "project.v2"),
            ("project.v2?", "project.v2-"),
            ("..", "Untitled"),
            (" ", "Untitled"),
            (device.as_str(), "NUL-"),
            (accents.as_str(), cut.as_str()),
        ];
        for (stem, name) in rows {
            assert_eq!(written_stem(stem), name, "{stem}");
        }
    }

    /// A hidden export folder is named by its name where a message is about it, also more than once, and a root
    /// that starts with the same text, in a list of roots too, or a longer path, stays whole.
    #[test]
    fn a_hidden_folder_is_named_by_its_name_in_a_message() {
        let f = "/work/out";
        let cases = [
            (
                "/work/out/c.png: disk full. These files were already replaced: /work/out/a.png, /work/out/b.png, /work/outer/d.png",
                "out/c.png: disk full. These files were already replaced: out/a.png, out/b.png, /work/outer/d.png",
            ),
            (
                "automation path rejected: outside the write roots /allowed, /work/out/in: /work/out",
                "automation path rejected: outside the write roots /allowed, /work/out/in: out",
            ),
            (
                "automation path rejected: outside the read roots /work/out/in, /work/out/on, /allowed: /work/out/a.png. These files were already replaced: /work/out/b.png, /work/out/c.png",
                "automation path rejected: outside the read roots /work/out/in, /work/out/on, /allowed: out/a.png. These files were already replaced: out/b.png, out/c.png",
            ),
            (
                "automation path rejected: outside the write root /work/out/in: /work/out",
                "automation path rejected: outside the write root /work/out/in: out",
            ),
            ("automation path rejected: cannot resolve /work/out: denied", "automation path rejected: cannot resolve out: denied"),
            ("/work/out/2x/a.png: disk full", "out/2x/a.png: disk full"),
            ("automation path rejected: outside the write root /a: /work/outer", "automation path rejected: outside the write root /a: /work/outer"),
        ];
        for (msg, want) in cases {
            assert_eq!(naming_in_message(msg, f, "out"), want, "{msg}");
        }
    }

    /// Files given one name are numbered in turn, each numbering going on from the last one (so
    /// thousands of them don't each try every number used before), and a file asking again for
    /// the name it got is told it has it.
    #[test]
    fn taken_names_are_numbered_from_the_last_number() {
        let mut out = Output::default();
        assert_eq!(out.claim("a.png", "1").as_deref(), Some("a.png"));
        assert_eq!(out.claim("A.png", "2").as_deref(), Some("A-2.png"));
        assert_eq!(out.claim("a-3.png", "x").as_deref(), Some("a-3.png"));
        assert_eq!(out.claim("a.png", "3").as_deref(), Some("a-4.png"));
        assert_eq!(out.claim("a.png", "2"), None);
        assert_eq!(out.claim("a.png", "1"), None);
        assert_eq!(out.claim("sub/a.png", "1").as_deref(), Some("sub/a.png"));
        for k in 0..20_000 {
            assert!(out.claim("same.png", &k.to_string()).is_some());
        }
        assert_eq!(out.claim("same.png", "last").as_deref(), Some("same-20001.png"));
    }

    #[test]
    fn device_name_with_space_before_extension_is_protected() {
        assert_eq!(safe_file_name("CON.png"), "CON-.png");
        assert_eq!(safe_file_name("CON .png"), "CON-.png");
        assert_eq!(safe_file_name("NUL .png"), "NUL-.png");
        assert_eq!(safe_file_name("COM1 .png"), "COM1-.png");
        assert_eq!(safe_file_name("lpt9  .png"), "lpt9-.png");
        assert_eq!(safe_file_name("My CON .png"), "My CON .png");
    }

    /// The settings an export leaves in the document keep its PDF security choices but not its
    /// passwords, in a row or in `settings.pdf`.
    #[test]
    fn stored_settings_leave_out_pdf_passwords() {
        fn assemble(parts: &[&str]) -> String {
            parts.concat()
        }
        let mut s = crate::Session::new();
        s.execute("file.new", &serde_json::json!({"width": 100, "height": 100})).unwrap();
        let open_key = assemble(&["open", "Password"]);
        let perm_key = assemble(&["permissions", "Password"]);
        let open_sample = assemble(&["open ", "sesame"]);
        let perm_sample = assemble(&["own", "er"]);
        let mut row_security = serde_json::Map::new();
        row_security.insert(open_key.clone(), serde_json::Value::String(open_sample.clone()));
        row_security.insert(perm_key, serde_json::Value::String(perm_sample));
        row_security.insert("printing".into(), serde_json::Value::from("low"));
        let mut pdf_security = serde_json::Map::new();
        pdf_security.insert(open_key, serde_json::Value::String(open_sample));
        pdf_security.insert("copy".into(), serde_json::Value::from(false));
        let given = serde_json::json!({
            "formats": [{"format": "pdf", "security": row_security}],
            "settings": {"pdf": {"security": pdf_security}},
        });
        super::store_settings(&mut s, given.as_object().unwrap().clone()).unwrap();
        let kept = serde_json::Value::Object(s.doc().unwrap().doc.export_settings.clone());
        assert!(!kept.to_string().contains("Password"), "{kept}");
        assert_eq!(kept["formats"][0]["security"]["printing"], "low");
        assert_eq!(kept["settings"]["pdf"]["security"]["copy"], false);
        assert_eq!(kept["formats"][0]["security"]["passwordRequired"], true);
    }
}
