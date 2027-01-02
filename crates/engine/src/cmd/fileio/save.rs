//! Saving: `document.save`, `file.saveAs`, `file.saveCopy`, `file.saveAsTemplate`,
//! `file.newFromTemplate`, `file.revert` and `file.formatOptions`.
//!
//! Every frontend saves the same way: [`save_plan`] resolves where and how (path, format, options,
//! a suggested name and folder when there is no path), then [`save_with`] encodes, writes through
//! the caller's writer (the file system here; a save panel or a browser download in the apps) and
//! makes the file the document's own (path, format, options, saved state) for Save and Save As.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use vectorcraft_doc::{Document, Node, NodeId};
use vectorcraft_eps::AiVersion;
use vectorcraft_format::Unflushed;
use vectorcraft_render::effects::stroke::{
    STROKE_OUTLINE_LOBES, trims_inner_lobes, with_lobe_fallback, with_trim_inner_lobes, without_lobe_fallback,
};

use super::super::links::{LinkBase, LinkPaths};
use super::super::recovery::{FileVersion, UnflushedFile};
use super::super::{CommandSpec, Result, Session, always, bad, bool_or, bristle_strokes, clock_date, cmd, date_param, has_doc, str_param, switch_or};
use super::load::{ResolvedFile, WrittenFile, load_source_with};
use super::{
    ARTBOARD_PARAMS, ArtboardPick, Encoded, Format, LoadOptions, Loaded, LossySource, OwnFile, format, format_for_name, is_loss_of,
    read_document_file, same_file, with_compression_pref, write_encoded,
};
use crate::{DocState, Prefs};

/// The formats Save As offers, in menu order (append-only). The other writable formats are exports:
/// they never become the document's own file.
pub const SAVE_FORMATS: &[&str] = &["vectorcraft", "template", "pdf", "svg", "svgz", "ai", "eps"];

/// The formats Save as Template writes, the default first: a native template, or a
/// PDF-compatible `.ait` (written as a `.ai` file is).
pub const TEMPLATE_FORMATS: &[&str] = &["template", "ait"];

/// Save-panel filters `(label, [extension])` for `first` (a format id, or a file name whose
/// extension names one): when Save writes that format, one per [`SAVE_FORMATS`] entry with it
/// leading (the panel's default type), else none (an export picks its own). Only the extension a
/// save writes (never the former native name).
pub fn save_filters(first: &str) -> Vec<(&'static str, &'static [&'static str])> {
    filters(SAVE_FORMATS, first)
}

/// [`save_filters`] for Save as Template: one per [`TEMPLATE_FORMATS`] entry.
pub fn template_filters(first: &str) -> Vec<(&'static str, &'static [&'static str])> {
    filters(TEMPLATE_FORMATS, first)
}

/// One filter per format of `ids`, `first` leading; none when `first` names none of them.
fn filters(ids: &[&str], first: &str) -> Vec<(&'static str, &'static [&'static str])> {
    let Some(first) = format_for_name(first).or_else(|| format(first)).filter(|f| ids.contains(&f.id)) else { return vec![] };
    let mut v: Vec<&'static Format> = ids.iter().filter_map(|id| format(id)).collect();
    v.sort_by_key(|f| f.id != first.id);
    v.into_iter().map(|f| (f.label, &f.extensions[..1])).collect()
}

/// How a save treats the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveMode {
    /// File → Save: the document's own path and format.
    Save,
    /// File → Save As: a new path or format, which the document takes on.
    SaveAs,
    /// File → Save a Copy: the document keeps its path, title and modified state.
    Copy,
    /// File → Save as Template: a template copy; the document keeps its path and state too.
    Template,
}

impl SaveMode {
    /// The engine command of this mode.
    pub fn command(self) -> &'static str {
        match self {
            Self::Save => "document.save",
            Self::SaveAs => "file.saveAs",
            Self::Copy => "file.saveCopy",
            Self::Template => "file.saveAsTemplate",
        }
    }

    /// The mode an engine command id runs.
    pub fn of(command: &str) -> Option<Self> {
        [Self::Save, Self::SaveAs, Self::Copy, Self::Template].into_iter().find(|m| m.command() == command)
    }
}

/// A save resolved against the active document, before anything is encoded or written.
#[derive(Clone, Debug)]
pub struct SavePlan {
    pub mode: SaveMode,
    /// Where to write. `None` when no path is known (never saved, converted from an older version,
    /// restored by Data Recovery, or a format other than the document's own): the caller asks for one or takes the bytes.
    pub path: Option<String>,
    pub path_given: bool,
    pub format: &'static Format,
    /// The format's options (only those its encoder reads).
    pub options: Map<String, Value>,
    /// Whether omitted options may use remembered settings and preferences.
    pub(crate) use_remembered_options: bool,
    pub(crate) remember_compression: bool,
    /// Suggested file name: `<name>.<ext>`, `<name> copy.<ext>` or `<name> template.<ext>`.
    pub name: String,
    /// Suggested folder: the document's own, or the Templates folder for a template.
    pub folder: Option<String>,
    /// The `modified` param (as `date_param` reads it): the File Info date a Save or Save As to a file
    /// stamps; `None`: the time it is written.
    pub modified: Option<Option<i64>>,
    /// Warnings about the params themselves: each option a save format takes given beside the
    /// path, and each key of `options`, that the file the save writes doesn't read
    /// ([`file_reads`]), naming that file.
    pub notes: Vec<String>,
    /// The files the document was read from and what reading each left out, when the save needs
    /// `acknowledgeLoss` to write over them and was not given it: every file the save writes is
    /// checked against them before the first is written. It holds the document's own file too, which
    /// a link under a name of another format must not replace ([`LossySource::check_drawing`]).
    pub lossy_source: Option<LossySource>,
    /// The `.ai` options the file doesn't read, with the values the document remembers from its
    /// last `.ai` save: not in `options`, they go back into the remembered options once the file
    /// is the document's own.
    pub kept: Map<String, Value>,
}

impl SavePlan {
    /// Does writing this make the file the document's own (Save and Save As, except to a
    /// template)?
    pub fn retargets(&self) -> bool {
        matches!(self.mode, SaveMode::Save | SaveMode::SaveAs) && self.format.id != "template"
    }
}

/// File Info's dates for a save to a file: the modified date (and the created date, when it has
/// none) become `at`. Not an undo step.
pub fn stamp_save_dates(st: &mut DocState, at: i64) {
    st.stamp_dates(|doc| stamp_doc_dates(std::sync::Arc::make_mut(doc), at));
}

fn stamp_doc_dates(d: &mut Document, at: i64) {
    d.metadata.created.get_or_insert(at);
    d.metadata.modified = Some(at);
}

/// The Templates folder: the `templatesFolder` preference, else `VectorCraft Templates` in the
/// user's documents folder (none where there is no home folder, as on the web).
pub fn templates_folder(prefs: &Prefs) -> Option<String> {
    if !prefs.templates_folder.is_empty() {
        return Some(prefs.templates_folder.clone());
    }
    Some(documents_folder()?.join("VectorCraft Templates").to_string_lossy().to_string())
}

/// The Templates folder for a file dialog to start in (#703): made when it's missing; where it
/// can't be, the nearest folder above it that exists, else the home folder. A dialog asked to
/// start in a folder that isn't there shows an error on some desktops.
pub fn templates_dialog_folder(prefs: &Prefs) -> Option<String> {
    let folder = std::path::PathBuf::from(templates_folder(prefs)?);
    if !folder.is_dir() {
        // Best effort: a folder that can't be made (or automation may not write) leaves the
        // nearest one that exists.
        let _ = super::create_dir(&folder.to_string_lossy());
    }
    folder.ancestors().find(|a| a.is_dir()).map(|a| a.to_string_lossy().into_owned()).or_else(home_folder)
}

/// The user's documents folder: on Linux and the BSDs the one the desktop names
/// (`XDG_DOCUMENTS_DIR` in `user-dirs.dirs`: `~/Documenti`, `~/Dokumente`…), elsewhere `Documents`
/// in the home folder.
fn documents_folder() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(home_folder()?);
    if cfg!(all(unix, not(target_os = "macos"))) {
        let config =
            std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
        if let Some(dir) = read_small(&config.join("user-dirs.dirs")).and_then(|t| xdg_documents(&t, &home)) {
            return Some(dir);
        }
    }
    Some(home.join("Documents"))
}

/// Reads up to 64 KiB of text from a regular file and replaces invalid UTF-8 with replacement characters.
/// If the file exceeds 64 KiB, only lines ending within the limit are returned.
fn read_small(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    const LIMIT: usize = 64 * 1024;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    (&mut file).take(LIMIT as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() == LIMIT && file.metadata().ok()?.len() > LIMIT as u64 {
        bytes.truncate(bytes.iter().rposition(|&byte| byte == b'\n').map_or(0, |last| last + 1));
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A Save As after a refused Save starts in Documents, else home, never the refused folder.
pub fn documents_dialog_folder() -> Option<String> {
    documents_folder().filter(|p| p.is_dir()).map(|p| p.to_string_lossy().into_owned()).or_else(home_folder)
}

/// `XDG_DOCUMENTS_DIR` in a `user-dirs.dirs` file's `text`, `$HOME` being `home`. None when it isn't
/// set, is relative, or is the home folder itself (the spec's way of turning it off).
fn xdg_documents(text: &str, home: &std::path::Path) -> Option<std::path::PathBuf> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with("XDG_DOCUMENTS_DIR="))?;
    let value = line.split_once('=')?.1.trim().trim_matches('"');
    let dir = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => std::path::PathBuf::from(value),
    };
    (dir.has_root() && dir != home).then_some(dir)
}

/// The user's home folder (`HOME`, else `USERPROFILE` on Windows; none on the web).
fn home_folder() -> Option<String> {
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok().filter(|h| !h.is_empty())
}

/// Where exports go by default (Export for Screens): the user's Desktop when there is one, else
/// their home folder (none on the web, which downloads).
pub fn export_folder() -> Option<String> {
    let home = home_folder()?;
    let desktop = std::path::Path::new(&home).join("Desktop");
    Some(if desktop.is_dir() { desktop.to_string_lossy().into_owned() } else { home })
}

/// The folder of a path (`None` for a bare file name).
fn parent_folder(path: &str) -> Option<String> {
    std::path::Path::new(path).parent().map(|p| p.to_string_lossy().to_string()).filter(|p| !p.is_empty())
}

/// A file dialog's starting folder for a path on disk (#4122): the path's parent when it is a
/// folder, else the nearest ancestor directory that exists.
pub fn dialog_folder(path: &str) -> Option<String> {
    let folder = parent_folder(path)?;
    let path = std::path::PathBuf::from(folder);
    path.ancestors().find(|a| a.is_dir()).map(|a| a.to_string_lossy().into_owned())
}

/// A save format by id or extension, or why it isn't one.
fn save_format_of(f: &str) -> std::result::Result<&'static Format, String> {
    match format(f) {
        Some(f) if SAVE_FORMATS.contains(&f.id) => Ok(f),
        Some(f) if TEMPLATE_FORMATS.contains(&f.id) => {
            Err(format!("Save writes {}, not {}: use file.saveAsTemplate to write it", SAVE_FORMATS.join(", "), f.label))
        }
        Some(f) => Err(format!("Save writes {}, not {}: use document.export for other formats", SAVE_FORMATS.join(", "), f.label)),
        None => Err(format!("unknown format `{f}` (Save writes {})", SAVE_FORMATS.join(", "))),
    }
}

/// The format Save writes for `format` (an id or extension), else the format `path`'s extension
/// names, else native (see [`SAVE_FORMATS`]); other formats are exports.
pub fn save_format(format: Option<&str>, path: Option<&str>) -> std::result::Result<&'static Format, String> {
    save_format_of(format.or_else(|| path.and_then(format_for_name).map(|f| f.id)).unwrap_or("vectorcraft"))
}

/// `path` for a template in format `f`: kept when its extension names `f`, with the extension
/// replaced when it names another format (`card.png` → `card.vctemplate`), else with `f`'s
/// extension added (`card`, `card v1.2`).
fn template_path(path: &str, f: &Format) -> String {
    let ext = f.extensions[0];
    match format_for_name(path) {
        Some(g) if g.id == f.id => path.to_string(),
        Some(_) => std::path::Path::new(path).with_extension(ext).to_string_lossy().into_owned(),
        None => format!("{path}.{ext}"),
    }
}

/// [`save_format_of`] for command `cmd`.
fn checked(cmd: &str, f: &str) -> Result<&'static Format> {
    save_format_of(f).map_err(|e| bad(cmd, e))
}

/// Resolve a save of the active document from `{path?, format?, options?, useRememberedOptions?}` (see the commands'
/// params docs). While `s` plays saved steps, the params are read as those of a saved step, also when the app plans the
/// save itself.
pub fn save_plan(s: &Session, mode: SaveMode, p: &Value) -> Result<SavePlan> {
    crate::cmd::reading_saved_step(s.replaying(), || read_save_plan(s, mode, p))
}

/// [`save_plan`] once the readers know whether `p` is a saved step.
fn read_save_plan(s: &Session, mode: SaveMode, p: &Value) -> Result<SavePlan> {
    let cmd = mode.command();
    super::check_acknowledge_loss(p, cmd, true)?;
    let st = s.doc()?;
    let source = st.confirmed_doc();
    let path = str_param(p, "path").map(str::to_string);
    let path_given = path.as_deref().is_some_and(|given| !given.is_empty());
    let saved_template = mode == SaveMode::Template && crate::cmd::is_reading_saved_step();
    let asked = crate::cmd::recorded_text(p, "format", cmd)?;
    let format = match (mode, asked, path.as_deref().and_then(format_for_name)) {
        (SaveMode::Template, f, by_name) => match f.map_or(by_name, format).filter(|f| TEMPLATE_FORMATS.contains(&f.id)) {
            Some(f) => f,
            None if f.is_some() && !saved_template => {
                return Err(bad(cmd, format!("`format` must be one of {}", TEMPLATE_FORMATS.join(", "))));
            }
            None => checked(cmd, "template")?,
        },
        (_, Some(f), _) => checked(cmd, f)?,
        (_, None, Some(f)) => checked(cmd, f.id)?,
        (_, None, None) => checked(cmd, st.format)?,
    };
    let path = if mode == SaveMode::Template { path.map(|p| template_path(&p, format)) } else { path };
    if let Some((key, top, inner)) = disagreeing_option(p, is_svg(format)).map_err(|e| bad(cmd, e))? {
        return Err(bad(cmd, format!("`{key}: {top}` and `options.{key}: {inner}` disagree: give the option once")));
    }
    let mut given: Map<String, Value> = match p.get("options") {
        Some(Value::Object(o)) => o.iter().filter(|(k, _)| reads_option(format, k)).map(|(k, v)| (k.clone(), v.clone())).collect(),
        None | Some(Value::Null) => Map::new(),
        Some(_) => return Err(bad(cmd, "options must be an object (see file.formatOptions)")),
    };
    if is_svg(format) {
        // SVG options also come flat or as `svg: {…}` beside the path; kept flat.
        let mut svg = super::svg_options(&Value::Object(given)).map_err(|e| bad(cmd, e))?;
        svg.extend(super::svg_options(p).map_err(|e| bad(cmd, e))?);
        given = svg;
    } else {
        // So do PDF options (as the Save PDF dialog and document.exportPdf name them) and the
        // native ones (compress, version, preview, precision).
        if let Some(o) = p.as_object() {
            given.extend(
                o.iter().filter(|(k, v)| !v.is_null() && k.as_str() != "path" && reads_option(format, k)).map(|(k, v)| (k.clone(), v.clone())),
            );
        }
    }
    // A saved step's value of another type is the default. The document remembers the options, and a
    // later save refuses such a value.
    if s.replaying() {
        let switch = if format.id == "eps" { "selectedOnly" } else { "separateArtboards" };
        if let Some(v) = given.get_mut(switch).filter(|v| !v.is_null() && !v.is_boolean()) {
            *v = json!(false);
        }
        // The other formats always refused such a `range`.
        if matches!(format.id, "vectorcraft" | "template")
            && let Some(v) = given.get_mut("range").filter(|v| !v.is_string())
        {
            *v = Value::Null;
        }
    }
    let use_remembered = match p.get("useRememberedOptions") {
        None | Some(Value::Bool(true)) => true,
        Some(Value::Bool(false)) => false,
        Some(_) => return Err(bad(cmd, "`useRememberedOptions` must be true or false")),
    };
    let remember_compression = match p.get("rememberCompression") {
        None => true,
        Some(Value::Bool(remember)) if matches!(format.id, "vectorcraft" | "template") => *remember,
        Some(Value::Bool(_)) => return Err(bad(cmd, "`rememberCompression` applies only to VectorCraft documents and templates")),
        Some(_) => return Err(bad(cmd, "`rememberCompression` must be true or false")),
    };
    // With no options given, use the ones the document was last saved with in this format if requested.
    let from_memory = use_remembered && given.is_empty() && format.id == st.format;
    let mut options = if from_memory { remembered_save_options(st) } else { given };
    if is_svg(format)
        && st.svg_open_sizing == vectorcraft_svg::ImportSizing::Standard
        && use_remembered
        && matches!(st.format, "svg" | "svgz")
        && options.get("preserveEditing").and_then(Value::as_bool) == Some(true)
        && !options.contains_key("units")
        && let Some(units) = st.save_options.get("units")
    {
        options.insert("units".into(), units.clone());
    }
    // Plain Standard imports and restored physical roots default to physical sizing even
    // when remembered presentation options are reset. Explicit sizing choices override it.
    if is_svg(format)
        && (st.svg_open_physical
            || (st.svg_open_sizing == vectorcraft_svg::ImportSizing::Standard
                && source.units.svg_unit().is_none()
                && !(st.svg_open_restored && options.get("preserveEditing").and_then(Value::as_bool) == Some(true))))
        && !options.contains_key("units")
        && options.get("responsive").and_then(Value::as_bool) != Some(true)
    {
        options.insert("units".into(), json!("pt"));
    }
    // Remember the effective choice, including the encoder's default, so another document's
    // later save cannot change what this one writes. Invalid non-null values still reach validation.
    if matches!(format.id, "vectorcraft" | "template") {
        for key in ["pdfCompatible", "preview"] {
            if options.get(key).is_none_or(Value::is_null) {
                options.insert(key.into(), json!(!use_remembered || native_preference(s, Some(st), key).unwrap_or(true)));
            }
        }
    }
    // Save writes the document's own file; the other modes only where they are told to.
    let path =
        path.or_else(|| (mode == SaveMode::Save && !st.converted && !st.recovered && format.id == st.format).then(|| st.path.clone()).flatten());
    let stem = st.save_stem();
    let ext = format.extensions[0];
    let name = match mode {
        SaveMode::Copy => format!("{stem} copy.{ext}"),
        SaveMode::Template => format!("{stem} template.{ext}"),
        SaveMode::Save | SaveMode::SaveAs => format!("{stem}.{ext}"),
    };
    let folder = match mode {
        SaveMode::Template => templates_dialog_folder(&s.prefs),
        _ => st.path.as_deref().and_then(parent_folder),
    };
    let modified = date_param(p, "modified", cmd)?;
    let lossy_source = super::lossy_source(st, p).map(|source| source.writing(Some(format.id)));
    if let (Some(path), Some(source)) = (&path, &lossy_source) {
        // Without a path, it is the document's own file: the error names it as the request may see it.
        // A link to the document's own file is refused for a save with a file per artboard too, which
        // makes `path` the document's own path.
        super::check_files_not_lossy_overwrite(source, [path.as_str()], cmd)
            .map_err(|e| if path_given { e } else { super::access::naming_in_error(e, path) })?;
    }
    let chosen = Value::Object(options.clone());
    let written = written_as(cmd, format, &chosen);
    let legacy = legacy_file(cmd, format, &chosen);
    // Beside the path, a key some save format takes; in `options`, any key.
    let top = p.as_object().into_iter().flatten().filter(|(k, v)| !v.is_null() && save_listed(k)).map(|(k, _)| k.to_string());
    let nested = p.get("options").and_then(Value::as_object).into_iter().flatten().filter(|(_, v)| !v.is_null()).map(|(k, _)| k);
    let notes = top
        .filter(|k| !file_reads(format, legacy, k))
        .chain(nested.filter(|k| !file_reads(format, legacy, k)).map(|k| format!("options.{k}")))
        .map(|k| unused_option_note(&k, &written))
        .collect();
    // When the document's own file is a `.ai`, the `.ai` options this file doesn't read and the
    // request doesn't give keep their remembered values ([`SavePlan::kept`]), so that Save Options
    // still shows them (it sends only the ones the file reads). They are neither written nor sent
    // again.
    let mut kept = Map::new();
    if format.id == "ai" && format.id == st.format {
        let last = remembered_save_options(st);
        for o in format.options.iter().filter(|o| !file_reads(format, legacy, o.name)) {
            let value = if from_memory {
                options.remove(o.name)
            } else if options.contains_key(o.name) {
                None
            } else {
                last.get(o.name).cloned()
            };
            if let Some(v) = value {
                kept.insert(o.name.to_string(), v);
            }
        }
    }
    Ok(SavePlan {
        mode,
        path,
        path_given,
        format,
        options,
        use_remembered_options: use_remembered,
        remember_compression,
        name,
        folder,
        modified,
        notes,
        lossy_source,
        kept,
    })
}

/// The native save options, which a save also takes beside the path.
const NATIVE_OPTIONS: [&str; 4] = ["compress", "version", "preview", "precision"];

/// Does some save format (or template format) take option `key`?
fn save_listed(key: &str) -> bool {
    NATIVE_OPTIONS.contains(&key)
        || super::FORMATS
            .iter()
            .filter(|f| SAVE_FORMATS.contains(&f.id) || TEMPLATE_FORMATS.contains(&f.id))
            .flat_map(|f| f.options)
            .any(|o| o.name == key)
}

/// The first option `p` gives both beside the path and in `options` with different values, as
/// `(key, top-level value, options value)`. For an SVG save (`svg`), an SVG option's value on
/// either side is the one its `svg: {…}` object gives, else the flat one.
fn disagreeing_option(p: &Value, svg: bool) -> std::result::Result<Option<(String, Value, Value)>, String> {
    let Some(inner) = p.get("options").filter(|o| o.is_object()) else { return Ok(None) };
    let given = |m: &Value| -> std::result::Result<Map<String, Value>, String> {
        let mut out: Map<String, Value> = m
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, v)| !(v.is_null() || matches!(k.as_str(), "path" | "format" | "options") || svg && k.as_str() == "svg"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if svg {
            out.extend(super::svg_options(m)?);
        }
        Ok(out)
    };
    let top = given(p)?;
    Ok(given(inner)?.into_iter().find_map(|(k, v)| {
        let t = top.get(&k).filter(|t| !same_value(t, &v))?.clone();
        Some((k, t, v))
    }))
}

/// `a == b`, with a whole number and a float of the same value (`3` and `3.0`) the same.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || ((x.is_f64() || y.is_f64()) && x.as_f64() == y.as_f64()),
        _ => a == b,
    }
}

/// The native boolean option `key` (`pdfCompatible` or `preview`) as last chosen: native documents
/// and templates share their own choice. Other source formats use the application's last native
/// choice, keeping an AI file's separate PDF option out of it.
fn native_preference(s: &Session, st: Option<&DocState>, key: &str) -> Option<bool> {
    st.filter(|d| matches!(d.format, "vectorcraft" | "template"))
        .and_then(|d| d.save_options.get(key))
        .and_then(Value::as_bool)
        .or_else(|| s.prefs.native_save_options.get(key).and_then(Value::as_bool))
}

/// Does the next save of `doc` write the native version `version` of its last one? A version below 6
/// can't hold an infinite canvas. Versions before 5 were chosen for older apps and stay for a
/// standard one. Versions 5 and 6 stay while they are what a save writes without a version
/// ([`vectorcraft_format::version_for`]): 6 for the values 5 can't hold, else 5, which more apps open.
fn version_still_fits(version: u64, doc: &Document) -> bool {
    if version < u64::from(vectorcraft_format::LIVE_STAR_SINCE) {
        return !doc.canvas.is_infinite();
    }
    version == u64::from(vectorcraft_format::version_for(doc))
}

/// The options `st` was last saved with, their artboards (`artboard`, `artboards` and `range`)
/// following the artboards they named ([`DocState::save_artboards`]): an artboard deleted since is
/// left out, and one that moved is named by its new number. When none of the artboards the save
/// used is left, the pick is left out, and a save without options writes the artboards it writes
/// when none is named. `range` `"all"` stays as it is. Artboards given to a save are still checked.
/// The artboards are those of the document a save writes ([`DocState::confirmed_doc`]).
pub fn remembered_save_options(st: &DocState) -> Map<String, Value> {
    let source = st.confirmed_doc();
    let mut options = st.save_options.clone();
    if options.get("version").and_then(Value::as_u64).is_some_and(|v| !version_still_fits(v, source)) {
        options.remove("version");
    }
    let ids: Vec<u32> = source.artboards.iter().map(|a| a.id).collect();
    // The encoders refuse a document without artboards themselves.
    if ids.is_empty() {
        return options;
    }
    // Artboard `i` of the save, where it is now (by number when the save's artboards are unknown).
    let then = &st.save_artboards;
    let count = if then.is_empty() { ids.len() } else { then.len() };
    let now = |i: usize| match then.get(i) {
        Some(id) => ids.iter().position(|x| x == id),
        None => (then.is_empty() && i < ids.len()).then_some(i),
    };
    // Each pick that names artboards: `Some` of where they are now (empty: all gone).
    let mut moved: Vec<(&str, Option<Vec<usize>>)> = vec![];
    for k in ARTBOARD_PARAMS {
        let named = match (k, options.get(k)) {
            ("range", Some(Value::String(r))) if r.trim().is_empty() || r.trim().eq_ignore_ascii_case("all") => continue,
            ("range", Some(Value::String(r))) => match vectorcraft_doc::range::parse_range(r, count) {
                Ok(v) => v,
                Err(_) => {
                    moved.push((k, Some(vec![])));
                    continue;
                }
            },
            ("artboards", Some(v @ Value::Array(_))) => match serde_json::from_value::<Vec<usize>>(v.clone()) {
                Ok(v) => v,
                Err(_) => continue,
            },
            ("artboard", Some(v)) => match v.as_u64().and_then(|i| usize::try_from(i).ok()) {
                Some(i) => vec![i],
                None => continue,
            },
            _ => continue,
        };
        let there: Vec<usize> = named.iter().filter_map(|i| now(*i)).collect();
        // A range that reads differently against the artboards there are now (`"2-"` once one
        // was added) is written out as the artboards it named.
        let reads = match (k, options.get(k)) {
            ("range", Some(Value::String(r))) => vectorcraft_doc::range::parse_range(r, ids.len()).ok(),
            _ => Some(named),
        };
        moved.push((k, (reads.as_ref() != Some(&there)).then_some(there)));
    }
    // The pick a save uses (as `ArtboardPick::resolve` reads it: `range`, then `artboards`, then
    // `artboard`) is gone: so is the rest.
    let used = ["range", "artboards", "artboard"].into_iter().find(|k| match options.get(*k) {
        Some(Value::String(r)) => !r.trim().is_empty(),
        Some(v) => !v.is_null(),
        None => false,
    });
    let gone = |k: &str| moved.iter().any(|(m, there)| *m == k && there.as_ref().is_some_and(Vec::is_empty));
    if used.is_some_and(gone) {
        for k in ARTBOARD_PARAMS {
            options.remove(k);
        }
        return options;
    }
    for (k, there) in moved {
        let Some(there) = there else { continue };
        let value = match (k, there.first()) {
            (_, None) => None,
            ("range", Some(_)) => Some(json!(range_text(&there))),
            ("artboards", Some(_)) => Some(json!(there)),
            (_, Some(i)) => Some(json!(i)),
        };
        match value {
            Some(v) => _ = options.insert(k.into(), v),
            None => _ = options.remove(k),
        }
    }
    options
}

/// 0-based artboard indices as a 1-based range in the same order, runs joined (`"1-2, 5"`).
fn range_text(picked: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = vec![];
    for &i in picked {
        match runs.last_mut() {
            Some((_, end)) if *end + 1 == i => *end = i,
            _ => runs.push((i, i)),
        }
    }
    let run = |&(a, b): &(usize, usize)| if a == b { format!("{}", a + 1) } else { format!("{}-{}", a + 1, b + 1) };
    runs.iter().map(run).collect::<Vec<_>>().join(", ")
}

/// Does a save in `f` read option `key`? PDF (and a .ai file, a PDF) also reads its General
/// settings (`createLayers`…) and presets. A save drops each option its format doesn't read.
pub fn reads_option(f: &Format, key: &str) -> bool {
    f.options.iter().any(|o| o.name == key) || (is_pdf(f) && (super::pdf::OPTIONS.iter().any(|o| o.name == key) || super::pdf::is_setting(key)))
}

/// Does the file a save or an export writes in `f` read option `key`, `legacy` when it is a legacy
/// `.ai` file ([`super::legacy_ai::wanted`])? As [`reads_option`], except for `.ai` and `.ait`
/// files: a legacy file reads its own options only ([`super::legacy_ai::reads`]), and the others
/// don't read the legacy file's options or `preserveEditing`, which is on for them whatever is
/// given.
pub fn file_reads(f: &Format, legacy: bool, key: &str) -> bool {
    match (f.id, key) {
        ("ai", _) if legacy => super::legacy_ai::reads(key),
        ("ai" | "ait", "preserveEditing") => false,
        ("ai" | "ait", _) if super::legacy_ai::LEGACY_ONLY.contains(&key) => false,
        _ => reads_option(f, key),
    }
}

/// Is a save or an export of `cmd` in `f` with options `p` to write a legacy `.ai` file? An
/// unknown version is not one (the save or export refuses it).
pub(super) fn legacy_file(cmd: &str, f: &Format, p: &Value) -> bool {
    f.id == "ai" && super::legacy_ai::wanted(cmd, f, p).unwrap_or(false)
}

/// The note a save or an export gives for option `key`, as the request names it, which the file it
/// writes (`written`, see [`written_as`]) doesn't read.
pub(super) fn unused_option_note(key: &str, written: &Format) -> String {
    format!("`{key}` was not used: {} files don't read it", written.label)
}

/// Formats that carry the whole native document: they lose nothing, and record links relative to
/// where they are written. A `.ai` or `.ait` file is a PDF carrying it; EPS carries it in comments.
fn is_native(f: &Format) -> bool {
    matches!(f.id, "vectorcraft" | "template" | "ai" | "ait" | "eps")
}

fn is_pdf(f: &Format) -> bool {
    matches!(f.id, "pdf" | "ai" | "ait")
}

fn is_svg(f: &Format) -> bool {
    matches!(f.id, "svg" | "svgz")
}

/// The document as written: native files carry the view to reopen at and the Layers panel's open
/// rows and transparency grid visibility; a `.ai` file names the view's active artboard
/// ([`DocState::active_artboard`]) as its active one.
fn doc_to_save(st: &DocState, source: &Arc<Document>, f: &Format) -> Arc<Document> {
    if !is_native(f) {
        return source.clone();
    }
    let open = st.layers_open.saved(source);
    let active = moved_active_artboard(st, source, f);
    if source.last_view == st.view && source.layers_open == open && source.transparency_grid == st.transparency_grid && active.is_none() {
        return source.clone();
    }
    let mut d = (**source).clone();
    if active.is_some() {
        d.opened_artboard = active;
    }
    d.last_view = st.view.clone();
    d.transparency_grid = st.transparency_grid;
    d.layers_open = open;
    Arc::new(d)
}

/// The artboard a `.ai` or `.ait` file written from `st` (`doc`, the document it writes) names as
/// its active one, when that is not already the one `doc` opened on: the view's active artboard
/// ([`DocState::active_artboard`]), if `doc` has it.
pub(super) fn moved_active_artboard(st: &DocState, doc: &Document, f: &Format) -> Option<u32> {
    st.active_artboard.filter(|id| matches!(f.id, "ai" | "ait") && doc.artboards.iter().any(|a| a.id == *id) && doc.opened_artboard != Some(*id))
}

/// What a format loses against a native file (reported whenever a save writes it).
fn fidelity_warning(f: &Format) -> Option<String> {
    (!is_native(f)).then(|| {
        format!(
            "{} keeps the artwork but not everything a VectorCraft document holds (editable effects, symbols, swatches, styles): save as VectorCraft to keep it all editable",
            f.label
        )
    })
}

/// A save of the active document, snapshotted and ready to encode and write anywhere (Background
/// Save does both on a worker thread): [`save_job`], then [`SaveJob::write`], then
/// [`SaveJob::finish`]. Cheap to clone (the documents are shared).
#[derive(Clone)]
pub struct SaveJob {
    plan: SavePlan,
    _document_fonts: Option<Arc<crate::cmd::documentfonts::DocumentFonts>>,
    /// The document as written (with the view to reopen at, links relative to the file).
    doc: Arc<Document>,
    /// The encoder's params.
    params: Value,
    recording_options: Value,
    /// The document when the job was made: what counts as saved once the file is written.
    snapshot: Arc<Document>,
    /// The stroke trimming setting when the job's document was captured.
    trim_inner_lobes: bool,
    /// File Handling › Warn When Type Runs Over an Artboard's Edge when the job was made.
    type_edges: bool,
    /// The live document `snapshot` was made from, and the date stamped on `snapshot` (not on the
    /// live document until the file is written).
    source: Arc<Document>,
    /// Where the links of `doc` are looked for from, retained when the save runs in the background.
    link_paths: LinkPaths,
    stamped: Option<i64>,
    /// The artboards also saved to files of their own (`separateArtboards`).
    boards: Vec<usize>,
    /// The client did not give the path ([`SavePlan::path_given`]): a file the file access refuses
    /// before anything is written is named as [`super::access::naming_in_error`] names it
    /// ([`SaveJob::naming_refusals`]).
    redact_paths: bool,
    /// Files written by the job, shared with the copy that finishes it.
    written: Arc<Mutex<Vec<WrittenFile>>>,
    /// The files of the save whose folder was not known to be flushed when it wrote or found them, shared like
    /// `written`.
    unflushed: Arc<Mutex<Vec<UnflushedFile>>>,
    /// What [`Self::note_digest`] got last.
    digest: Arc<Mutex<Option<[u8; 32]>>>,
    /// [`DocState::reverts`] when the job was made.
    reverts: u64,
}

/// Writes the file at a path with what the filler it is given writes into it
/// ([`SaveJob::write_streamed`]).
pub type StreamWrite<'a> = &'a mut dyn FnMut(&str, &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<()>;

/// Bytes gathered before writing to an output stream.
const STREAM_BUFFER: usize = 256 << 10;

enum StreamError {
    Encode(crate::EngineError),
    Write(std::io::Error),
}

/// Encodes into a buffered writer, flushes it, and returns the result and byte count.
/// A write failure takes precedence over an encoder error, and cancellation takes precedence over both.
fn encode_buffered<T>(
    w: &mut dyn std::io::Write,
    encode: impl FnOnce(&mut dyn std::io::Write) -> Result<T>,
) -> std::result::Result<(T, u64), StreamError> {
    let mut out = Counted { inner: std::io::BufWriter::with_capacity(STREAM_BUFFER, StopsWhenCancelled(w)), n: 0, failed: None };
    let made = encode(&mut out);
    let result = match (made, out.failed) {
        (_, Some(e)) => Err(StreamError::Write(e)),
        (Ok(made), None) => out.inner.flush().map(|()| (made, out.n)).map_err(StreamError::Write),
        (Err(e), None) => Err(StreamError::Encode(e)),
    };
    // Discard any buffered bytes left by a failure.
    let _ = out.inner.into_parts();
    if crate::cancel::is_cancelled() {
        return Err(StreamError::Encode(crate::EngineError::Cancelled));
    }
    result
}

/// Encodes into a caller's writer and returns the result and byte count.
pub(super) fn stream_to<T>(w: &mut dyn std::io::Write, encode: impl FnOnce(&mut dyn std::io::Write) -> Result<T>) -> Result<(T, u64)> {
    encode_buffered(w, encode).map_err(|e| match e {
        StreamError::Encode(e) => e,
        StreamError::Write(e) => crate::EngineError::Other(e.to_string()),
    })
}

/// Writes the file at `path` through `stream` with what `encode` writes, as it writes it → what
/// `encode` gives, and the file's size. When `encode` fails, its error comes back and the filler
/// fails, so `stream` keeps the file as it was. A write that fails while `encode` runs fails the
/// filler with that error, which `stream` reports. Work canceled ([`crate::cancel`]) before the
/// filler returns gives [`crate::EngineError::Cancelled`]. A panic in `encode` fails the filler too,
/// so `stream` cleans up, and goes on once `stream` has returned.
pub(super) fn stream_file<T>(path: &str, stream: StreamWrite, mut encode: impl FnMut(&mut dyn std::io::Write) -> Result<T>) -> Result<(T, u64)> {
    // The encoder's result, kept apart from the writer's (which `stream` reports).
    let mut encoded = None;
    let mut panicked = None;
    let mut fill = |w: &mut dyn std::io::Write| {
        let not_encoded = || std::io::Error::other("the file couldn't be encoded");
        if panicked.is_some() {
            return Err(not_encoded());
        }
        encoded = None;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| encode_buffered(w, &mut encode))) {
            Ok(Ok(made)) => {
                encoded = Some(Ok(made));
                Ok(())
            }
            Ok(Err(StreamError::Write(e))) => Err(e),
            Ok(Err(StreamError::Encode(e))) => {
                let failure =
                    if matches!(e, crate::EngineError::Cancelled) { std::io::Error::other(crate::cancel::Cancelled) } else { not_encoded() };
                encoded = Some(Err(e));
                Err(failure)
            }
            Err(panic) => {
                panicked = Some(panic);
                Err(not_encoded())
            }
        }
    };
    let streamed = stream(path, &mut fill);
    if let Some(panic) = panicked {
        std::panic::resume_unwind(panic);
    }
    match (encoded, streamed) {
        (Some(Err(e)), _) | (_, Err(e)) => Err(e),
        (Some(Ok(made)), Ok(())) => Ok(made),
        (None, Ok(())) => Err(crate::EngineError::Other(format!("{path}: nothing was written"))),
    }
}

/// A writer that counts the bytes written through it.
struct Counted<W> {
    inner: W,
    n: u64,
    /// The first error of `inner`, whose caller gets one that reads the same.
    failed: Option<std::io::Error>,
}

impl<W> Counted<W> {
    /// `result`, with its error kept in [`Self::failed`]. An interrupted write is only tried again.
    fn noted<T>(&mut self, result: std::io::Result<T>) -> std::io::Result<T> {
        result.map_err(|e| {
            if e.kind() == std::io::ErrorKind::Interrupted {
                return e;
            }
            let same = std::io::Error::new(e.kind(), e.to_string());
            if self.failed.is_none() {
                self.failed = Some(e);
            }
            same
        })
    }
}

impl<W: std::io::Write> std::io::Write for Counted<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf);
        let n = self.noted(written)?;
        self.n += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let flushed = self.inner.flush();
        self.noted(flushed)
    }
}

/// A file a save command of the engine wrote as a document's own ([`Session::take_saved_files`]).
#[derive(Clone, Debug)]
pub struct SavedFile {
    /// The document's uid.
    pub uid: u64,
    pub path: String,
    /// The metadata of the file written, never that of a file another app put there since.
    pub metadata: std::fs::Metadata,
    /// The SHA-256 of the bytes written.
    pub digest: [u8; 32],
    /// The automation roots it was saved under ([`crate::file_access::ScopeHandle::capture_roots`]).
    pub scope: crate::file_access::ScopeHandle,
}

/// A writer that hashes the bytes its inner writer takes.
pub(super) struct Hashed<'a> {
    pub(super) inner: &'a mut dyn std::io::Write,
    pub(super) hash: &'a mut Sha256,
}

impl std::io::Write for Hashed<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(buf.get(..n).unwrap_or(buf));
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// A writer that fails once the work running on this thread is canceled
/// ([`crate::cancel::is_cancelled`]), so a streamed save stops writing into its temporary file.
/// It sits under the stream's buffer: it is checked once per buffer written, not per write.
/// A write that takes none of its bytes fails here too, so it is a write failure also when the
/// buffer passes a large write on and the encoder is the one to see that nothing was taken.
struct StopsWhenCancelled<W>(W);

impl<W: std::io::Write> std::io::Write for StopsWhenCancelled<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if crate::cancel::is_cancelled() {
            return Err(std::io::Error::other(crate::cancel::Cancelled));
        }
        match self.0.write(buf)? {
            0 if !buf.is_empty() => Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "the file took no more data")),
            n => Ok(n),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// The artboards a native or `.ai` save also writes to files of their own: with
/// `separateArtboards`, those `range` names (default all).
fn separate_boards(cmd: &str, f: &Format, doc: &Document, p: &Value) -> Result<Vec<usize>> {
    // A legacy .ai file is a file per artboard already, and doesn't read the switch.
    if !is_native(f) || f.id == "eps" || super::legacy_ai::wanted(cmd, f, p)? {
        return Ok(vec![]);
    }
    // A null option counts as left out, as in the other options of a save.
    let separate = !matches!(p.get("separateArtboards"), Some(Value::Null)) && switch_or(p, "separateArtboards", false, cmd)?;
    if !separate {
        return Ok(vec![]);
    }
    let range = crate::cmd::text_or_null(p, "range", cmd)?.filter(|r| !r.trim().is_empty()).map(str::to_string);
    let n = doc.artboards.len();
    let picked = ArtboardPick { range, ..Default::default() }.resolve(n).map_err(|e| bad(cmd, e))?;
    Ok(picked.unwrap_or_else(|| (0..n).collect()))
}

/// The notes that the artboards' own files (`separateArtboards`) give and the file of the whole
/// document doesn't, each once with the artboards whose files give it.
#[derive(Default)]
struct ArtboardNotes(Vec<(String, Vec<usize>)>);

impl ArtboardNotes {
    /// The most artboards a note names; it counts the others.
    const NAMED: usize = 3;

    /// Add the notes `given` by the file of artboard `board` that `whole`, the file of the whole
    /// document, doesn't give. The caller reports [`STROKE_OUTLINE_LOBES`] for all the files at once.
    fn add(&mut self, board: usize, given: Vec<String>, whole: &Encoded) {
        for text in given {
            let text = numbered_in_document(text, board);
            // The whole file's own note tells of names that were given: an artboard's file finds
            // "Artboard 2" where it has artboard 1.
            let names = text.starts_with("artboard names are left out");
            let told = |tells: &dyn Fn(&str) -> bool| whole.warnings.iter().chain(&whole.setting_notes).any(|w| tells(w));
            // The whole file's count of placed documents with links lacks those that it could not look through.
            let uncounted = holds_all(&text, LINKS_LEFT_OUT) && told(&|w| holds_all(w, LINKS_NOT_LOOKED_FOR));
            if text == STROKE_OUTLINE_LOBES || names || (!uncounted && told(&|w| covers(w, &text))) {
                continue;
            }
            match self.0.iter_mut().find(|(t, _)| *t == text) {
                Some((_, boards)) if boards.last() == Some(&board) => {}
                Some((_, boards)) => boards.push(board),
                None => self.0.push((text, vec![board])),
            }
        }
    }

    /// The notes, each naming its artboards as `doc` does, with the number of one whose name another artboard has too.
    fn board_notes(self, doc: &Document) -> impl Iterator<Item = String> {
        self.0.into_iter().map(|(text, boards)| {
            let shared = |name: &str| doc.artboards.iter().filter(|a| a.name.trim() == name).count() > 1;
            let name = |b: &usize| match doc.artboards.get(*b).map(|a| a.name.trim()).filter(|n| !n.is_empty()) {
                Some(name) if shared(name) => format!("{} (“{name}”)", b + 1),
                Some(name) => format!("“{name}”"),
                None => (b + 1).to_string(),
            };
            let names = boards.iter().take(Self::NAMED).map(name).collect::<Vec<_>>().join(", ");
            match (boards.len(), boards.len().saturating_sub(Self::NAMED)) {
                (1, _) => format!("in the file of artboard {names}: {text}"),
                (_, 0) => format!("in the files of artboards {names}: {text}"),
                (_, n) => format!("in the files of artboards {names} and {n} more: {text}"),
            }
        })
    }
}

/// Parts of the note that counts the placed documents whose linked files are not included.
const LINKS_LEFT_OUT: &[&str] = &["placed document", " files that the saved file does not include: where "];

/// Parts of the note that counts the placed documents in which not all links could be looked for.
const LINKS_NOT_LOOKED_FOR: &[&str] = &["placed document", " may link to files that the saved file does not include"];

/// Parts of the notes that count or list what they are about: RGB colors and images in a CMYK
/// document, placed documents and linked images written as their previews, placed documents that show
/// nothing, placed documents whose linked files are not included or may not be, and missing fonts.
const COUNTING: [&[&str]; 7] = [
    &[vectorcraft_pdf::CMYK_DOCUMENT],
    &["placed document", " output as "],
    &["placed document", " nothing: neither "],
    &["linked image", " output as "],
    LINKS_LEFT_OUT,
    LINKS_NOT_LOOKED_FOR,
    &["that aren't available"],
];

/// Whether `note` has all the `parts` of a kind of note.
fn holds_all(note: &str, parts: &[&str]) -> bool {
    parts.iter().all(|part| note.contains(part))
}

/// Whether `whole`, a note of the file of the whole document, says what `note` of an artboard's
/// file says. One that counts or lists things ([`COUNTING`]) has those on every artboard, one on a
/// large canvas has every graphic style, and one on an undistorted repeater has the group effects
/// left out.
fn covers(whole: &str, note: &str) -> bool {
    use vectorcraft_render::effects::{GROUP_EFFECTS_LEFT_OUT, REPEATER_UNDISTORTED};
    whole == note
        || COUNTING.iter().any(|parts| holds_all(whole, parts) && holds_all(note, parts))
        || (whole.starts_with("on a large canvas, no graphic styles") && note.contains("graphic styles"))
        || (whole == REPEATER_UNDISTORTED && note == GROUP_EFFECTS_LEFT_OUT)
}

/// `note`, given by a file that holds only artboard `board` of a document, with that artboard's
/// number in the document: a note on a page's size counts the artboards of its own file.
fn numbered_in_document(note: String, board: usize) -> String {
    match note.strip_prefix("the page of artboard 1 is ") {
        Some(rest) => format!("the page of artboard {} is {rest}", board + 1),
        None => note,
    }
}

/// Is `w` a warning that linked images or placed documents are output as their previews?
pub(crate) fn tells_of_previews(w: &str) -> bool {
    use crate::cmd::place::document::{PREVIEW_COUNTS, previews_counted};
    PREVIEW_COUNTS.into_iter().any(|tell| previews_counted(tell, w).is_some())
}

/// `doc` reduced to artboard `i` and the art on it (Save each artboard to a separate file):
/// objects that touch the artboard ([`keep_on`]), in their layers; resources are kept. `drawn` is
/// measured from `doc`.
pub(super) fn artboard_doc(doc: &Document, i: usize, drawn: &DrawnBoxes) -> Document {
    let mut d = doc.clone();
    let Some(a) = doc.artboards.get(i) else { return d };
    d.artboards = vec![a.clone()];
    keep_art_on(&mut d, a.rect, drawn);
    d
}

/// Where a document's objects that can draw past their boxes ([`draws_elsewhere`]), and its layers with
/// geometry effects of their own, are drawn: measured once for all the artboards whose art
/// [`keep_art_on`] keeps.
#[derive(Default)]
pub(super) struct DrawnBoxes(HashMap<NodeId, Vec<craft_geom::Rect>>);

impl DrawnBoxes {
    /// [`Self::of`] `doc` with the files of its placed documents, looked for from `base`, as the files written
    /// of it show them: with their own symbols and brushes. A document that is not read has only the box that it
    /// is placed by.
    pub(super) fn of_full(doc: &Document, base: LinkBase<'_>) -> Self {
        use crate::cmd::place::document::{placed_links, with_placed_files};

        let full = with_placed_files(doc, doc, &placed_links(doc), base);
        let _reads = full.use_prepared_placed_reads();
        Self::of(&vectorcraft_brush::with_placed_brushes(&full).with_placed_art())
    }

    pub(super) fn of(doc: &Document) -> Self {
        let mut boxes = Self::default();
        // Measuring draws nothing in a file, so it leaves no warning about a stroke's outline.
        without_lobe_fallback(|| {
            boxes.measure_layers(doc);
            // The canvas draws the effects with the template sublayers, and exports without them.
            if let Cow::Owned(exported) = doc.without_template_sublayers() {
                boxes.measure_layers(&exported);
            }
        });
        boxes
    }

    fn measure_layers(&mut self, doc: &Document) {
        let symbols = doc.symbol_boxes();
        let with_files = symbols_with_files(doc);
        for layer in &doc.layers {
            self.measure(layer, &symbols, &with_files);
        }
    }

    /// `with_files`: [`symbols_with_files`].
    fn measure(&mut self, n: &Node, symbols: &vectorcraft_doc::SymbolBoxes, with_files: &HashSet<&str>) {
        let moves = if n.is_layer() { has_own_geometry(n) } else { draws_elsewhere(n, symbols, with_files) };
        if moves && let Some(b) = vectorcraft_render::effect_bounds(symbols, n) {
            self.0.entry(n.id).or_default().push(b);
        }
        for c in n.children().into_iter().flatten().filter(|_| n.is_layer()) {
            self.measure(c, symbols, with_files);
        }
    }

    fn any(&self, id: NodeId, touches: impl Fn(craft_geom::Rect) -> bool) -> bool {
        self.0.get(&id).is_some_and(|boxes| boxes.iter().any(|b| touches(*b)))
    }
}

/// Reduce `d` to the objects touching `r`, in their layers (resources are kept), opening
/// fitted to its artboard rather than at the master file's view. Its threads keep the frames that
/// stay ([`crate::cmd::threads::keep_held_frames`]). `drawn` is measured from the art that `d` holds.
pub(super) fn keep_art_on(d: &mut Document, r: craft_geom::Rect, drawn: &DrawnBoxes) {
    d.last_view = None;
    d.layers_open = None;
    let mut layers = std::mem::take(&mut d.layers);
    let symbols = d.symbol_boxes();
    for layer in &mut layers {
        keep_on(layer, &symbols, r, drawn);
    }
    drop(symbols);
    d.layers = layers;
    crate::cmd::threads::keep_held_frames(d);
}

/// Keep in layer `n` (and its sublayers) only the objects touching `r`, where they are or where their
/// geometry effects draw them, those without bounds and the clipping path of the objects kept in a
/// clipping layer. A layer whose own geometry effects draw on `r` keeps all its objects: the effects read them together.
fn keep_on(n: &mut Arc<Node>, symbols: &vectorcraft_doc::SymbolBoxes, r: craft_geom::Rect, drawn: &DrawnBoxes) {
    let touches = |b: craft_geom::Rect| b.x0 <= r.x1 && b.x1 >= r.x0 && b.y0 <= r.y1 && b.y1 >= r.y0;
    if drawn.any(n.id, touches) {
        return;
    }
    // An object whose bounds can't be measured (type in a missing font) stays: dropping it loses art.
    let stays = |c: &Node| c.is_layer() || c.visual_bounds_with(symbols).is_none_or(touches) || drawn.any(c.id, touches);
    let n = Arc::make_mut(n);
    let clip = n.clipping_path().map(|c| c.id);
    if let Some(children) = n.children_mut() {
        children.retain(|c| Some(c.id) == clip || stays(c));
        for c in children.iter_mut().filter(|c| c.is_layer()) {
            keep_on(c, symbols, r, drawn);
        }
        // A clipping path off the page that clips nothing on it would only widen the file's bounds.
        if children.iter().all(|c| if Some(c.id) == clip { !stays(c) } else { is_bare(c) }) {
            children.retain(|c| Some(c.id) != clip);
        }
    }
}

/// Whether `n` is a layer without objects, in its sublayers too.
fn is_bare(n: &Node) -> bool {
    n.is_layer() && n.children().into_iter().flatten().all(|c| is_bare(c))
}

/// Whether `n` has a visible geometry effect of its own, or one on a visible fill or stroke.
fn has_own_geometry(n: &Node) -> bool {
    use vectorcraft_render::effects::has_geometry;

    has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| i.visible() && has_geometry(i.effects()))
}

/// Whether `n` or an object in it can draw past its box: with a geometry effect ([`has_own_geometry`]), as
/// a symbol whose art has effects, or as a placed file, whose art can lie past the box that the file is
/// placed by. So can a symbol in `with_files` ([`symbols_with_files`]).
fn draws_elsewhere(n: &Node, symbols: &vectorcraft_doc::SymbolBoxes, with_files: &HashSet<&str>) -> bool {
    use std::ops::ControlFlow::{Break, Continue};

    let in_symbol = |n: &Node| matches!(&n.kind, vectorcraft_doc::NodeKind::SymbolInstance { symbol, .. } if symbols.has_effects(symbol));
    n.try_walk(&mut |n| if has_own_geometry(n) || in_symbol(n) || shows_file(n, with_files) { Break(()) } else { Continue(()) }).is_break()
}

/// Whether `n` itself is a placed file or an instance of a symbol in `with_files`.
fn shows_file(n: &Node, with_files: &HashSet<&str>) -> bool {
    use vectorcraft_doc::NodeKind;

    match &n.kind {
        NodeKind::PlacedDocument(_) => true,
        NodeKind::SymbolInstance { symbol, .. } => with_files.contains(symbol.as_str()),
        _ => false,
    }
}

/// The names of the symbols of `doc` whose art shows a placed file, also through the symbols in it.
fn symbols_with_files(doc: &Document) -> HashSet<&str> {
    use std::ops::ControlFlow::{Break, Continue};

    use vectorcraft_doc::NodeKind;

    // The symbols whose art has an instance of each symbol, and those found whose own are still to be looked at.
    let mut users: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut next = vec![];
    for s in &doc.symbols {
        let holds = s.art.try_walk(&mut |n| {
            match &n.kind {
                NodeKind::PlacedDocument(_) => return Break(()),
                NodeKind::SymbolInstance { symbol, .. } => users.entry(symbol).or_default().push(&s.name),
                _ => {}
            }
            Continue(())
        });
        if holds.is_break() {
            next.push(s.name.as_str());
        }
    }
    let mut found = HashSet::new();
    while let Some(name) = next.pop() {
        if found.insert(name) {
            next.extend(users.remove(name).into_iter().flatten());
        }
    }
    found
}

/// `doc` with empty layers: the pages of a `.ai` file saved without PDF content.
fn blank_pages(doc: &Document) -> Document {
    let mut d = doc.clone();
    for layer in &mut d.layers {
        if let Some(children) = Arc::make_mut(layer).children_mut() {
            children.clear();
        }
    }
    d
}

/// Why a `.ai` file saved without PDF content looks empty elsewhere.
const NOT_PDF_COMPATIBLE: &str = "saved without PDF content: VectorCraft opens it as before, other apps show empty pages";
/// The same, for a file that carries the editing copy of its art.
const NOT_PDF_COMPATIBLE_EDITING: &str =
    "saved without PDF content: VectorCraft and apps that read its editing data open it, other apps show empty pages";

/// `f` (`.ai` or `.ait`) named, in its option errors, as a file saved without PDF content.
fn without_pdf(f: &Format) -> Format {
    let label = if f.id == "ait" { "non-PDF-compatible .ait template" } else { "non-PDF-compatible .ai" };
    Format { label, ..*f }
}

/// `f` named, in its errors and notes, as the file a save with options `p` writes: a version 7
/// `.ai` as the legacy `.ai`, and a `.ai` or `.ait` with `pdfCompatible: false` as one saved
/// without PDF content.
pub(super) fn written_as(cmd: &str, f: &Format, p: &Value) -> Format {
    if f.id == "ai" && super::legacy_ai::wanted(cmd, f, p).unwrap_or(false) {
        super::legacy_ai::named(f)
    } else if matches!(f.id, "ai" | "ait") && !bool_or(p, "pdfCompatible", true) {
        without_pdf(f)
    } else {
        *f
    }
}

/// `e`, an error of the export encoders, under the save command `cmd` instead of
/// `document.export`.
fn named_for_save(cmd: &str, e: crate::EngineError) -> crate::EngineError {
    match e {
        crate::EngineError::BadParams { cmd: c, msg } if c == "document.export" => bad(cmd, msg),
        e => e,
    }
}

/// Refuse the artboards a `.ai` or `.ait` save is given (`artboard`, `artboards`, or a `range`
/// that isn't empty) when one of them is not in `doc`, with the error an export gives. The save
/// then writes every artboard, or a legacy `.ai` file's `range`, whatever `artboard` and
/// `artboards` name. An empty `artboards` list is not refused: the save writes every artboard.
fn named_artboards_exist(cmd: &str, f: &Format, doc: &Document, p: &Value) -> Result<()> {
    let n = doc.artboards.len();
    // The encoders refuse a document without artboards themselves.
    if n == 0 {
        return Ok(());
    }
    // The writer's option reader reports type errors with the format's label.
    let Ok(mut picked) = super::encode::options::<ArtboardPick>(&written_as(cmd, f, p), p) else {
        return Ok(());
    };
    picked.range = picked.range.filter(|r| !r.trim().is_empty());
    if picked.range.is_none() && picked.artboards.as_ref().is_some_and(Vec::is_empty) {
        return Ok(());
    }
    picked.resolve(n).map_err(|e| bad(cmd, e))?;
    Ok(())
}

/// The `.ai` options `editingData`, whether the file also carries the editing copy of the art that
/// other apps read, and `embedProfiles`, whether that copy (as the native document) carries the
/// document's assigned profile (both default on).
#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AiEditingData {
    editing_data: Option<bool>,
    embed_profiles: Option<bool>,
}

/// Why a `.ai` file of the art's bounds (`useArtboards: false`) carries no editing data.
pub const AI_EDITING_NEEDS_THE_ARTBOARDS: &str =
    "Preserve editing was left out: an .ai file of the art's bounds would replace the document's artboards when reopened";

/// The error for a `.ai` file of the art's bounds without PDF content.
pub const ART_PAGE_NEEDS_PDF: &str = "pdfCompatible: false needs the artboards to keep the editable artwork when useArtboards is false";

/// With `useArtboards: false` in `p`: the PDF-compatible `.ai` file of one page, the bounds of
/// `doc`'s visible art on the layers its pages draw ([`super::pdf::art_page`]). It carries neither
/// the native document nor the editing copy for other apps, and its notes end with
/// [`AI_EDITING_NEEDS_THE_ARTBOARDS`].
/// `pdfCompatible: false` is refused, and so is an older version, which only the editing copy holds.
/// `None` when `p` asks for the artboards or for a legacy version 7 `.ai` file.
pub(super) fn encode_ai_art_page(cmd: &str, f: &Format, doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Option<Encoded>> {
    if super::encode::use_artboards(cmd, p)? != Some(false) || super::legacy_ai::wanted(cmd, f, p)? {
        return Ok(None);
    }
    if let Some(n) = super::legacy_ai::editing_version(cmd, f, p)?.number() {
        return Err(bad(cmd, format!("aiVersion {n} needs the artboards: useArtboards can't be false")));
    }
    if !bool_or(p, "pdfCompatible", true) {
        return Err(bad(cmd, ART_PAGE_NEEDS_PDF));
    }
    let Some((art, q)) = super::pdf::art_page(cmd, doc, &ai_pdf_params(p, false), base)? else { return Ok(None) };
    let mut enc = encode_ai_pages(cmd, f, &art, &q, base, false)?;
    enc.setting_notes.push(AI_EDITING_NEEDS_THE_ARTBOARDS.to_string());
    Ok(Some(enc))
}

/// The shared Save and Export encoder for `.ai` files (and `.ait` templates, the same file):
/// PDF-compatible by default (with an older version's editing data for `aiVersion: "14"`, `"15"` or
/// `"16"`), without PDF
/// content (`pdfCompatible: false`), or legacy version 7 `.ai` files (`aiVersion: "7"`). The
/// document's links are looked for from `base`. Reports cuts in drawn brush strokes.
pub(super) fn encode_ai(cmd: &str, f: &Format, doc: &Document, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    if super::legacy_ai::wanted(cmd, f, p)? {
        let cut_before = vectorcraft_brush::strokes_cut();
        let mut enc = super::legacy_ai::encode(cmd, f, doc, p, base)?;
        enc.add_warnings(crate::cmd::rasterfx::cut_brush_warning(cut_before));
        return Ok(enc);
    }
    encode_ai_pages(cmd, f, doc, p, base, true)
}

/// `p` with the PDF options a `.ai` file is written with: Preserve Editing when `editing` is true,
/// layers unless a standard decides, long pages with a `UserUnit`, and `compress` as
/// `compression.compressText`.
fn ai_pdf_params(p: &Value, editing: bool) -> Value {
    let mut params = if p.is_object() { p.clone() } else { json!({}) };
    if let Some(o) = params.as_object_mut() {
        o.insert("preserveEditing".into(), json!(editing));
        // Keep upstream AI PDF layers, including hidden layers, unless a standard decides.
        if o.get("standard").is_none_or(Value::is_null) {
            o.entry("createLayers").or_insert(json!(true));
        }
        // A page longer than 14,400 pt keeps its `UserUnit` (PDF export writes it in points).
        if o.get("longPagesInPoints").is_none_or(Value::is_null) {
            o.insert("longPagesInPoints".into(), json!(false));
        }
        if let Some(c) = o.get("compress").and_then(Value::as_bool) {
            let compression = o.entry("compression").or_insert_with(|| json!({}));
            if let Some(m) = compression.as_object_mut() {
                m.insert("compressText".into(), json!(c));
            }
        }
    }
    params
}

/// The options of a `.ai` file that isn't a legacy one: those of its native document, and the form
/// of its editing copy for other apps with its `embedProfiles` option (`None` without a copy). A
/// file without PDF content and one of an older version, which only that copy holds, need every artboard.
fn ai_page_options(cmd: &str, f: &Format, doc: &Document, params: &Value) -> Result<(vectorcraft_format::SaveOptions, Option<(AiVersion, bool)>)> {
    let version = super::legacy_ai::editing_version(cmd, f, params)?;
    version.check_artboards(doc).map_err(|e| bad(cmd, e))?;
    let pdf_compatible = bool_or(params, "pdfCompatible", true);
    let f = &if pdf_compatible { *f } else { without_pdf(f) };
    let native_options = super::native::ai_options(cmd, f, doc, params)?;
    let needs_all = if !pdf_compatible {
        Some("pdfCompatible: false needs every artboard to keep the editable artwork".to_string())
    } else {
        version.number().map(|n| format!("aiVersion {n} needs every artboard"))
    };
    if let Some(why) = needs_all {
        let picked: ArtboardPick = super::encode::options(f, params)?;
        let picked = picked.resolve(doc.artboards.len()).map_err(|e| bad(cmd, e))?;
        if picked.is_some_and(|v| !v.into_iter().eq(0..doc.artboards.len())) {
            return Err(bad(cmd, why));
        }
    }
    let other_apps: AiEditingData = super::encode::options(f, params)?;
    let editing = other_apps.editing_data.unwrap_or(true);
    if let Some(n) = version.number().filter(|_| !editing) {
        return Err(bad(cmd, format!("aiVersion {n} is the form of the editing data: editingData can't be false")));
    }
    Ok((native_options, editing.then_some((version, other_apps.embed_profiles.unwrap_or(true)))))
}

/// [`encode_ai`] of a `.ai` file with or without PDF content, carrying the native document and
/// the editing copy for other apps when `editing` is true, and neither otherwise.
fn encode_ai_pages(cmd: &str, f: &Format, doc: &Document, p: &Value, base: LinkBase<'_>, editing: bool) -> Result<Encoded> {
    let params = ai_pdf_params(p, editing);
    let pdf_compatible = bool_or(&params, "pdfCompatible", true);
    let (native_options, editing_copy) = ai_page_options(cmd, f, doc, &params)?;
    let edited = doc.without_edit_modes();
    // Resolve placed files only for the drawn pages. Missing files become preview images there;
    // the native attachment keeps the original placed objects and their relinkable metadata.
    let (pages, placed_warnings) = if pdf_compatible {
        crate::cmd::place::document::full_documents(&edited, base)
    } else {
        (std::borrow::Cow::Owned(blank_pages(&edited)), Vec::new())
    };
    let _reads = pages.use_prepared_placed_reads();
    let native_warnings = Mutex::new(Vec::new());
    let native = || {
        super::native::ai_native(cmd, &edited, &native_options, base).map(|(bytes, warnings)| {
            *native_warnings.lock().unwrap_or_else(PoisonError::into_inner) = warnings;
            bytes
        })
    };
    let carries_editing = AtomicBool::new(false);
    let private = || {
        let Some((version, embed_profiles)) = editing_copy else { return Ok(None) };
        // The art with placed files resolved as the pages draw them, also when the pages are blank.
        let resolved;
        let (art, mut resolved_warnings): (&Document, Vec<String>) = if pdf_compatible {
            (&pages, Vec::new())
        } else {
            let (d, w) = crate::cmd::place::document::full_documents(&edited, base);
            resolved = d;
            (&resolved, w)
        };
        let _reads = art.use_prepared_placed_reads();
        // With the artboards' background colors, as the pages draw them.
        let art = super::export::with_artboard_fills(art, &params, 0..art.artboards.len()).map_err(|e| bad(cmd, e))?;
        let (data, lost) = super::pdf::editor_data(cmd, &art, version, embed_profiles)?;
        // Placed files that weren't found are written as their previews here too.
        resolved_warnings.extend(lost);
        carries_editing.store(true, Ordering::Relaxed);
        Ok(Some((data, resolved_warnings)))
    };
    // Blank pages are shallow, but the editing copy draws `edited` with its placed files resolved after this check, so the
    // deep-thread decision for a file without PDF content is made on `edited` itself.
    let (bytes, notes) = if pdf_compatible {
        super::pdf::encode_carrying(cmd, &pages, &params, native, private)?
    } else {
        let (native, private) = (native, private);
        crate::cmd::rasterfx::on_deep_stack_refusing(&edited, || super::pdf::encode_carrying(cmd, &pages, &params, native, private))
            .map_err(crate::EngineError::Other)??
    };
    let mut enc = Encoded::one_with_notes(bytes, notes);
    // The editing copy holds all of the art, whatever the pages show.
    enc.warnings.extend(if carries_editing.load(Ordering::Relaxed) {
        placed_warnings
    } else {
        super::pdf::page_preview_warnings(cmd, &pages, &params, &placed_warnings)?
    });
    for warning in native_warnings.into_inner().unwrap_or_else(PoisonError::into_inner) {
        crate::cmd::place::document::add_copy_warning(&mut enc.warnings, warning);
    }
    // A note on the options: `pdfCompatible: false` writes blank pages.
    if !pdf_compatible {
        enc.setting_notes.push(if carries_editing.load(Ordering::Relaxed) { NOT_PDF_COMPATIBLE_EDITING } else { NOT_PDF_COMPATIBLE }.to_string());
    }
    Ok(enc)
}

/// The file that a write to `path`, which is not there, creates, compared without the case and the Unicode normalization of
/// its name: a file system such as APFS takes `é` and `e` with a combining accent for one name.
fn created_file_key(path: &str) -> std::path::PathBuf {
    use unicode_normalization::UnicodeNormalization as _;
    // Decomposed before the case is folded: a composed letter can lack an upper case that its base letter has.
    super::export_names::destination_key_by(path, |name| super::screens::fold(&name.nfd().collect::<String>()))
}

/// Refuse `plan`, a save of the active document, when it would give the document a file that is another open document's own
/// ([`DocState::path`]) or that a running save is giving one ([`Session::saving_files`]): two documents with one file could
/// each replace what the other saved. A copy, a template and a save to the document's own file pass, and so does a path that
/// the running request may not write, which the write refuses. The web, which downloads under a name, has no files that
/// documents could share.
pub fn check_not_open_elsewhere(s: &Session, plan: &SavePlan) -> Result<()> {
    if cfg!(target_arch = "wasm32") || !plan.retargets() {
        return Ok(());
    }
    let (Some(path), Some(st)) = (plan.path.as_deref(), s.active()) else { return Ok(()) };
    let own = st.path.as_deref().filter(|_| !st.converted && !st.recovered);
    if own == Some(path) || crate::file_access::check_write_unrecorded(path).is_err() {
        return Ok(());
    }
    let target = ResolvedFile::new(path);
    // Two files that are not there are compared by the files their writes create.
    let created = target.real().is_none().then(|| created_file_key(path));
    let is_target = |file: &str| {
        let is_created = |created: &std::path::PathBuf| ResolvedFile::new(file).real().is_none() && created_file_key(file) == *created;
        target.is(file) || created.as_ref().is_some_and(is_created)
    };
    let open = s.documents().iter().filter_map(|other| Some((other.uid, other.path.as_deref()?)));
    let saving = s.saving_files.iter().map(|(uid, file)| (*uid, file.as_str()));
    let mut others = open.chain(saving).filter(|(uid, _)| *uid != st.uid).map(|(_, file)| file);
    if !others.any(is_target) {
        return Ok(());
    }
    Err(bad(plan.mode.command(), format!("{path} is open in another document: save under another name, or close that document first")))
}

/// Snapshot the active document's confirmed drawing for `plan` (stamping File Info's dates on the
/// snapshot when the file becomes the document's own; the live document gets them in [`SaveJob::finish`]).
/// Bad options fail here, before anything is encoded. The caller refuses a file that another open document has
/// ([`check_not_open_elsewhere`]).
pub fn save_job(s: &mut Session, plan: SavePlan) -> Result<SaveJob> {
    // A Shape Builder merge still being computed for a click is saved with the document.
    s.finish_tool_edit_later()?;
    s.finish_fonts()?;
    // The web build, without a clock, leaves the dates unless given one.
    let at = if plan.path.is_some() && plan.retargets() { clock_date(s, "modified", plan.modified) } else { None };
    let st = s.doc()?;
    job_for_stamped(s, st, st.confirmed_doc(), plan, at)
}

/// Snapshot the confirmed drawing of `st` (any open document of `s`) for `plan`, without stamping
/// dates (Data Recovery snapshots documents that aren't active).
pub(crate) fn job_for(s: &Session, st: &DocState, plan: SavePlan) -> Result<SaveJob> {
    job_for_stamped(s, st, st.confirmed_doc(), plan, None)
}

fn job_for_stamped(s: &Session, st: &DocState, source: &Arc<Document>, plan: SavePlan, stamped: Option<i64>) -> Result<SaveJob> {
    let cmd = plan.mode.command();
    let mut own = doc_to_save(st, source, plan.format);
    // An interaction can keep what is written from being laid out in the fonts now
    // ([`Session::finish_fonts`]).
    Session::lay_out_to_write(&mut own, st.threads_wait_for_packs);
    let mut params = plan.options.clone();
    if is_svg(plan.format) {
        // A save keeps hidden layers (not displayed) unless told otherwise; exports leave them out.
        params.entry("hiddenLayers").or_insert(Value::Bool(true));
    }
    let params = Value::Object(params);
    // Other formats are checked below, with the options the encoder reads.
    if is_svg(plan.format) {
        let (_, boards, _) = super::svg::plan(&own, &params).map_err(|e| bad(cmd, e))?;
        check_single_save_file(cmd, boards.len())?;
        super::check_linked_images(cmd, plan.format.id, st, &own, &params)?;
    }
    // The file the document is saved as (else its own) titles it if New's name is all it has.
    let file = plan.path.as_deref().filter(|_| plan.retargets()).or(st.path.as_deref());
    if let Some(d) = super::titled_for_export(&own, file, plan.format.id) {
        own = Arc::new(d);
    }
    let mut snapshot = source.clone();
    let trim_inner_lobes = trims_inner_lobes();
    let type_edges = s.prefs.warn_type_over_artboard_edge;
    if let Some(at) = stamped {
        stamp_doc_dates(Arc::make_mut(&mut own), at);
        stamp_doc_dates(Arc::make_mut(&mut snapshot), at);
    }
    // A native file records its links' paths relative to where it is written.
    let base = LinkBase::of(st);
    let native_dest = plan.path.as_deref().filter(|_| is_native(plan.format));
    let link_paths = native_dest.map_or_else(|| LinkPaths::of(st), |p| LinkPaths::rebased(st, p));
    let relative = native_dest.and_then(|p| crate::cmd::links::with_relative_paths(&own, base, p));
    let doc = relative.map_or(own, Arc::new);
    let mut params = params;
    if matches!(plan.format.id, "vectorcraft" | "template") {
        // Not remembered with the options: the preference decides each time it isn't given.
        if plan.use_remembered_options {
            params = with_compression_pref(&s.prefs, &params);
        }
        super::native::save_options(cmd, plan.format, &doc, &params).map_err(|e| named_for_save(cmd, e))?;
    }
    let boards = separate_boards(cmd, plan.format, &doc, &params)?;
    let mut params = super::pdf::expand_preset(s, cmd, &params)?.into_owned();
    match plan.format.id {
        "pdf" => super::pdf::check_save_options(cmd, &doc, &params)?,
        "eps" => super::eps::check_save_options(&doc, &params).map_err(|e| named_for_save(cmd, e))?,
        _ => {}
    }
    let recording_options = params.clone();
    let legacy = super::legacy_ai::wanted(cmd, plan.format, &params)?;
    if matches!(plan.format.id, "ai" | "ait") {
        named_artboards_exist(cmd, plan.format, &doc, &params)?;
    }
    if let (Some(o), "ai" | "ait") = (params.as_object_mut(), plan.format.id) {
        // Save keeps every artboard; exports may choose a subset instead. A legacy .ai file per
        // artboard keeps a range given: the artboards to save.
        let chosen = legacy && plan.format.id == "ai" && o.get("range").and_then(Value::as_str).is_some_and(|r| !r.trim().is_empty());
        // A `range` that isn't text is left for the encoder to refuse, as an export refuses it.
        let text = o.get("range").is_none_or(|r| r.is_string() || r.is_null());
        if !chosen && text {
            o.insert("range".into(), json!("all"));
        }
    }
    // A saved `.ai` or `.ait` file has the artboards as its pages, whatever `useArtboards` says.
    let checked = match (&params, plan.format.id) {
        (Value::Object(o), "ai" | "ait") => {
            std::borrow::Cow::Owned(Value::Object(o.iter().filter(|(k, _)| *k != "useArtboards").map(|(k, v)| (k.clone(), v.clone())).collect()))
        }
        _ => std::borrow::Cow::Borrowed(&params),
    };
    if legacy {
        super::legacy_ai::check_save_options(cmd, plan.format, &doc, &checked).map_err(|e| named_for_save(cmd, e))?;
    } else if matches!(plan.format.id, "ai" | "ait") {
        check_ai_save_options(cmd, plan.format, &doc, &checked)?;
    }
    super::access::check_scripts_of(cmd, source, st.path.as_deref(), || {
        super::access::names_linked_scripts(cmd, plan.format.id, &checked, source.artboards.len())
    })?;
    super::access::check_native_images(cmd, plan.format.id, source, base, &checked)?;
    let redact_paths = !plan.path_given;
    Ok(SaveJob {
        plan,
        _document_fonts: st.document_fonts(),
        doc,
        params,
        recording_options,
        snapshot,
        trim_inner_lobes,
        type_edges,
        source: source.clone(),
        link_paths,
        stamped,
        boards,
        redact_paths,
        written: Arc::default(),
        unflushed: Arc::default(),
        digest: Arc::default(),
        reverts: st.reverts,
    })
}

fn check_ai_save_options(cmd: &str, f: &Format, doc: &Document, p: &Value) -> Result<()> {
    let pdf = ai_pdf_params(p, true);
    ai_page_options(cmd, f, doc, &pdf).map_err(|e| named_for_save(cmd, e))?;
    super::pdf::check_page_options(cmd, doc, &pdf)
}

fn check_single_save_file(cmd: &str, count: usize) -> Result<()> {
    if count == 1 { Ok(()) } else { Err(bad(cmd, "Save writes one artboard: name one, or export several with document.export")) }
}

impl SavePlan {
    /// Check that a save job can be prepared before a frontend applies pending document edits.
    /// During a dialog preview, check the confirmed document.
    pub fn validate(&self, s: &Session) -> Result<()> {
        let st = s.doc()?;
        job_for_stamped(s, st, st.confirmed_doc(), self.clone(), None).map(drop)
    }
}

impl SaveJob {
    pub fn plan(&self) -> &SavePlan {
        &self.plan
    }

    /// Effective save options before the encoder adjusts the artboard range.
    pub fn recording_options(&self) -> &Value {
        &self.recording_options
    }

    /// Whether replay uses the captured compression for this write only.
    pub fn records_compression_for_write_only(&self) -> bool {
        matches!(self.plan.format.id, "vectorcraft" | "template")
            && self.recording_options.get("compress").is_some_and(Value::is_boolean)
            && (!self.plan.remember_compression || self.plan.options.get("compress").is_none_or(Value::is_null))
    }

    /// The job for a save whose path the client did not give: a file the file access refuses
    /// before anything is written is named in the error as the request being served may see it
    /// ([`super::access::naming_in_error`]).
    pub(crate) fn naming_refusals(mut self) -> Self {
        self.redact_paths = true;
        self
    }

    /// The document when the job was made (what counts as saved once the file is written).
    pub(crate) fn snapshot(&self) -> &Arc<Document> {
        &self.snapshot
    }

    /// The document the job writes (the snapshot, as the file keeps it).
    pub(crate) fn doc(&self) -> &Arc<Document> {
        &self.doc
    }

    /// Encode `doc` (the job's document, changed) as the job encodes its own: one file.
    pub(crate) fn encode_doc(&self, doc: &Document) -> Result<Encoded> {
        self.encode_one(doc)
    }

    /// Encode the file → it (and, with `separateArtboards`, a file per artboard after it), with
    /// the notes ([`Self::document_warnings`] first, then the encoder's own notes: PDF options not
    /// applied yet…, the other way around for a VectorCraft file or template, then the plan's notes
    /// on its params, which are notes on the options). A note that only artboards' files give names
    /// those artboards ([`ArtboardNotes`]), and each artboard's file that shows previews of linked
    /// files is named with them, also where the whole document's file does too.
    pub fn encode(&self) -> Result<Encoded> {
        let _output = vectorcraft_doc::placed_document::OutputReads::begin();
        let _layouts = vectorcraft_text::OutputLayouts::begin();
        let (encoded, fallback) = with_lobe_fallback(|| -> Result<Encoded> {
            let mut enc = self.encode_one(&self.doc)?;
            let drawn = if self.boards.is_empty() { DrawnBoxes::default() } else { DrawnBoxes::of_full(&self.doc, self.link_paths.base()) };
            let (mut lost, mut settings) = (ArtboardNotes::default(), ArtboardNotes::default());
            for &b in &self.boards {
                let one = self.encode_one(&artboard_doc(&self.doc, b, &drawn))?;
                // The main file can find a linked file through a copy on another artboard.
                let (previews, others): (Vec<_>, Vec<_>) = one.warnings.into_iter().partition(|w| tells_of_previews(w));
                lost.add(b, others, &enc);
                settings.add(b, one.setting_notes, &enc);
                enc.files.extend(one.files.into_iter().map(|(_, bytes)| (Some(b), bytes)));
                let name = self.doc.artboards.get(b).map_or("", |a| a.name.as_str());
                enc.warnings.extend(previews.into_iter().map(|w| format!("the file of artboard {} “{name}”: {w}", b + 1)));
            }
            enc.warnings.extend(lost.board_notes(&self.doc));
            enc.setting_notes.extend(settings.board_notes(&self.doc));
            Ok(enc)
        });
        let mut enc = encoded?;
        if fallback && !enc.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES) {
            enc.warnings.push(STROKE_OUTLINE_LOBES.into());
        }
        // Of a VectorCraft file they name no loss, so they follow what its version can't hold.
        let at = if matches!(self.plan.format.id, "vectorcraft" | "template") { enc.warnings.len() } else { 0 };
        enc.warnings.splice(at..at, self.document_warnings());
        enc.setting_notes.extend(self.plan.notes.iter().cloned());
        Ok(enc)
    }

    /// The warnings that the document and the format alone give: the artboards an SVG file leaves
    /// out first (the status bar shows only the first warning), then what every file in the format
    /// loses, then the document's many bristle brush strokes, which lose nothing.
    fn document_warnings(&self) -> impl Iterator<Item = String> {
        let f = self.plan.format;
        let lost = if is_svg(f) { super::svg::lost_artboards_warning(&self.doc, &self.params, f.label) } else { None };
        lost.into_iter().chain(fidelity_warning(f)).chain(bristle_strokes::warning(&self.doc).map(str::to_owned))
    }

    /// The warnings known before the file is encoded, in the order a written file's reply gives
    /// them: [`Self::document_warnings`], then the plan's notes on its params (a reply sent before
    /// the file is written, as Background Save's, gives these).
    pub fn known_warnings(&self) -> Vec<String> {
        self.document_warnings().chain(self.plan.notes.iter().cloned()).collect()
    }

    /// Encode one file of `doc` in the job's format.
    fn encode_one(&self, doc: &Document) -> Result<Encoded> {
        let (cmd, f) = (self.plan.mode.command(), self.plan.format);
        let left_out = crate::cmd::rasterfx::LeftOut::so_far();
        let base = self.link_paths.base();
        let mut enc = crate::cmd::fonts::checking_type_edges(self.type_edges, || {
            with_trim_inner_lobes(self.trim_inner_lobes, || match f.id {
                "ai" | "ait" => encode_ai(cmd, f, doc, &self.params, base),
                "eps" => super::eps::encode_save(doc, &self.params, base),
                _ => super::encode::encode_all_with_base(doc, f.id, &self.params, base),
            })
        })
        .map_err(|e| named_for_save(cmd, e))?;
        // The document would count as saved, but couldn't be opened again as it is.
        if let Some(why) = enc.notes().iter().find_map(|note| note.strip_prefix(super::encode::EDITING_LEFT_OUT)) {
            return Err(bad(cmd, why));
        }
        // Export gives the other formats this warning itself.
        if matches!(f.id, "ai" | "ait" | "eps") {
            super::encode::note_left_out_of_files(&mut enc, doc, f.id, base, left_out);
        }
        // A legacy .ai file per artboard, or the files the EPS encoder writes: one, or with Use
        // Artboards and two or more artboards the central file at the path and a file per
        // artboard beside it.
        let per_artboard = f.id == "eps" || (f.id == "ai" && super::legacy_ai::wanted(cmd, f, &self.params)?);
        if !per_artboard {
            check_single_save_file(cmd, enc.files.len())?;
        }
        Ok(enc)
    }

    /// Encode the file and write it with `write` (the file, then its artboards' files and the
    /// images an SVG links to, beside it). Without a path → `{dataBase64, bytes, format, name,
    /// folder?, warnings, files?: [{name, dataBase64}] (every file, when there are several),
    /// linked?: [{name, dataBase64}]}`; with one → `{path, format, bytes, warnings, files?:
    /// [path…], linked?: [path…]}`.
    pub fn write(&self, write: impl FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
        self.write_unless(|_, _| None, write)
    }

    /// [`SaveJob::write`], once `stop` has seen the planned paths in order and the ascending
    /// indices of files left untouched. When `stop` returns a value, no files are written and
    /// that value is returned. If file access refuses any write in a multi-file save, none is
    /// written. Canceling ([`crate::cancel`]) before the first write returns
    /// [`crate::EngineError::Cancelled`] without writing any files. Once the first file is written,
    /// the save writes the rest.
    pub fn write_unless(&self, stop: impl FnOnce(&[&str], &[usize]) -> Option<Value>, write: impl FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
        self.write_unless_with_content_names(|paths, _, untouched| stop(paths, untouched), write)
    }

    /// [`Self::write_unless`] with the range of content-named paths as the second callback argument.
    pub fn write_unless_with_content_names(
        &self,
        stop: impl FnOnce(&[&str], Range<usize>, &[usize]) -> Option<Value>,
        mut write: impl FnMut(&str, &[u8]) -> Result<()>,
    ) -> Result<Value> {
        self.forget_written();
        let (plan, doc) = (&self.plan, &*self.doc);
        crate::cancel::check()?;
        let enc = self.encode()?;
        crate::cancel::check()?;
        let extra = json!({ "format": plan.format.id, "warnings": enc.notes() });
        let Some(path) = &plan.path else {
            let mut out = write_encoded(None, &plan.name, doc, &enc, extra, None)?;
            out["name"] = json!(plan.name);
            if let Some(folder) = &plan.folder {
                out["folder"] = json!(folder);
            }
            return Ok(out);
        };
        let files = enc.named(doc, path);
        // The SVG encoder lists generated images after the main files. Placed links are
        // references to existing paths.
        let generated = if is_svg(plan.format) { enc.linked.len() } else { 0 };
        let content_named = enc.files.len()..enc.files.len() + generated;
        // A generated image is named after its bytes: a file by its name that holds them already is
        // left as it is.
        let mut writes = Vec::new();
        let mut untouched = Vec::new();
        for (i, file @ (p, bytes)) in files.iter().enumerate() {
            if content_named.contains(&i) && super::export_names::holds_bytes(p, bytes) {
                untouched.push(i);
            } else {
                writes.push((i, file));
            }
        }
        if let Some(stopped) = stop(&files.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), content_named.clone(), &untouched) {
            return Ok(stopped);
        }
        if let Some(source) = &plan.lossy_source {
            for (_, (p, _)) in &writes {
                super::check_losses_kept(source, [p.as_str()], plan.mode.command())
                    .map_err(|e| if self.redact_paths { super::access::naming_in_error(e, p) } else { e })?;
            }
        }
        // Every path is checked against the file access in force, and as a write target, before
        // the first file is written. A refused file, or a folder at a file's path, is not handed to
        // `write`, so a writer that does not check the file access writes none of the files; the
        // error is the file access's own refusal, as the writers that check it give.
        #[cfg(not(target_arch = "wasm32"))]
        if files.len() > 1 {
            if let Some(refused) = writes.iter().find_map(|(i, (p, bytes))| {
                let check = || super::access::may_write_file(p);
                let result = if content_named.contains(i) { super::export_names::write_image_again(p, bytes, check) } else { check() };
                result.err().map(|e| if self.redact_paths { super::access::naming_in_error(e, p) } else { e })
            }) {
                return Err(refused);
            }
            super::export_names::distinct_write_targets(files.iter().map(|(p, _)| p.as_str()))?;
            super::export_names::portal_grants_only(path, files.iter().map(|(p, _)| p.as_str()))
                .map_err(|e| if self.redact_paths { super::access::naming_in_error(e, path) } else { e })?;
        }
        // An existing destination that is a read-only file is refused before any file is written too, and so
        // is another program's version of the document's own file. The writer of a save refuses the only
        // file of a save itself.
        #[cfg(not(target_arch = "wasm32"))]
        if files.len() > 1 {
            for (_, (p, _)) in &writes {
                super::access::refuse_read_only(p)
                    .and_then(|()| super::own_file::may_replace(p).map(drop))
                    .map_err(|e| if self.redact_paths { super::access::naming_in_error(e, p) } else { e })?;
            }
        }
        let main_source = plan.lossy_source.as_ref();
        let by_name = main_source.cloned().map(|source| source.writing(None));
        let check_kept = |i, p: &str| {
            let source = by_name.as_ref().filter(|_| content_named.contains(&i)).or(main_source);
            self.check_kept(p, source)
        };
        writes.iter().try_for_each(|(i, (p, _))| check_kept(*i, p))?;
        for (n, &(i, (p, bytes))) in writes.iter().enumerate() {
            // A path may have come to lead to one of those files while the ones before it were written.
            check_kept(i, p)?;
            let mut write_one = || {
                if n == 0 {
                    write(p, bytes)
                } else {
                    // Once a file is in place, a Cancel no longer stops the save: the set is written whole.
                    crate::cancel::scope(&crate::cancel::CancelToken::new(), None, || write(p, bytes))
                }
            };
            let (put, unflushed) = vectorcraft_format::noting_unflushed(|| {
                if content_named.contains(&i) {
                    super::export_names::write_image_again(p, bytes, write_one)?;
                    super::export_names::note_image(p, bytes);
                    Ok(())
                } else {
                    write_one()
                }
            });
            put?;
            self.note_written(p, unflushed, || Some(FileVersion::holding(p, bytes)));
        }
        self.flush_images(files.iter().enumerate().filter(|(i, _)| untouched.contains(i)).map(|(_, (p, bytes))| (p.as_str(), &**bytes)));
        let bytes = files.first().map_or(0, |f| f.1.len());
        let mut out = super::merge(json!({ "path": path, "bytes": bytes }), extra);
        let (main, linked) = files.split_at(enc.files.len().min(files.len()));
        if main.len() > 1 {
            out["files"] = main.iter().map(|(p, _)| json!(p)).collect();
        }
        if !linked.is_empty() {
            out["linked"] = linked.iter().map(|(p, _)| json!(p)).collect();
        }
        Ok(out)
    }

    /// Flushes the folder of `images`, which the save leaves as they are: the save that wrote them can have gone
    /// without that flush. They are all beside the saved file.
    fn flush_images<'a>(&self, images: impl Iterator<Item = (&'a str, &'a [u8])>) {
        let mut images = images.peekable();
        let Some((first, _)) = images.peek() else { return };
        // A flush that fails is one of those noted. The images are in place.
        let (_, unflushed) = vectorcraft_format::noting_unflushed(|| super::folder_flushed(first));
        for (path, bytes) in images {
            self.note_unflushed(unflushed.clone(), || Some(FileVersion::holding(path, bytes)));
        }
    }

    /// Forgets the files of an earlier run of the job.
    fn forget_written(&self) {
        self.written.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.unflushed.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.note_digest(None);
    }

    /// Remembers the file just written to `path`, with [`Self::note_unflushed`].
    fn note_written(&self, path: &str, unflushed: Vec<Unflushed>, version: impl FnOnce() -> Option<FileVersion>) {
        self.written.lock().unwrap_or_else(PoisonError::into_inner).push(WrittenFile::new(path));
        self.note_unflushed(unflushed, version);
    }

    /// Remembers a file of the save whose writes `unflushed` returned before its folder was known to be
    /// flushed, when there are any. `version` gives the version that they wrote.
    fn note_unflushed(&self, unflushed: Vec<Unflushed>, version: impl FnOnce() -> Option<FileVersion>) {
        if !unflushed.is_empty() {
            let file = UnflushedFile { version: version(), writes: unflushed };
            self.unflushed.lock().unwrap_or_else(PoisonError::into_inner).push(file);
        }
    }

    /// An error when `path` leads to a file that reading left something out of, or is a link to the
    /// document's own file and the write has another format ([`LossySource::check_drawing`]).
    fn check_kept(&self, path: &str, source: Option<&LossySource>) -> Result<()> {
        let Some(source) = source else { return Ok(()) };
        super::check_files_not_lossy_overwrite(source, [path], self.plan.mode.command())
            .map_err(|e| if self.redact_paths { super::access::naming_in_error(e, path) } else { e })
    }

    /// Is the file written as it is encoded by [`SaveJob::write_streamed`]? A native file (or
    /// template) to a path, without a file per artboard.
    pub fn streams(&self) -> bool {
        self.plan.path.is_some() && matches!(self.plan.format.id, "vectorcraft" | "template") && self.boards.is_empty()
    }

    /// [`SaveJob::write`] through `stream`, which writes the file at a path with what the filler
    /// it is given writes (atomically, as [`vectorcraft_format::write_atomic_with`]). A native
    /// file goes into it as it is encoded ([`SaveJob::streams`]), never held whole in memory;
    /// other files are encoded first, then written into it. Work canceled ([`crate::cancel`])
    /// while the native file is encoded, or before its filler returns, returns
    /// [`crate::EngineError::Cancelled`]: the filler fails, so `stream` keeps the file as it was
    /// (the atomic writer checks once more before it puts the file in place).
    pub fn write_streamed(&self, stream: StreamWrite) -> Result<Value> {
        self.write_streamed_unless(|_, _, _| None, stream)
    }

    /// The writer given to [`Self::write_streamed`] tells the SHA-256 of the bytes that it has just written,
    /// when it took one. A recovery copy that is kept for the save names the version by it
    /// ([`crate::cmd::recovery::saved`]).
    pub fn note_digest(&self, digest: Option<[u8; 32]>) {
        *self.digest.lock().unwrap_or_else(PoisonError::into_inner) = digest;
    }

    /// [`SaveJob::write_streamed`] with the same check as [`Self::write_unless_with_content_names`].
    fn write_streamed_unless(&self, stop: impl FnOnce(&[&str], Range<usize>, &[usize]) -> Option<Value>, stream: StreamWrite) -> Result<Value> {
        let (Some(path), true) = (&self.plan.path, self.streams()) else {
            return self.write_unless_with_content_names(stop, |p, b| stream(p, &mut |w| w.write_all(b)));
        };
        self.forget_written();
        crate::cancel::check()?;
        if let Some(stopped) = stop(&[path.as_str()], Range::default(), &[]) {
            return Ok(stopped);
        }
        let (cmd, f) = (self.plan.mode.command(), self.plan.format);
        let encode = |w: &mut dyn std::io::Write| -> Result<_> {
            // The writer has just followed the links of `path`: it replaces the file they lead to now.
            self.check_kept(path, self.plan.lossy_source.as_ref())?;
            let (limited, kept_lobes) = with_lobe_fallback(|| {
                with_trim_inner_lobes(self.trim_inner_lobes, || {
                    super::native::encode_to(cmd, f, &self.doc, &self.params, self.link_paths.base(), &mut *w)
                })
            });
            let limited = limited?;
            // Checked with every byte written, the buffered ones too.
            w.flush().map_err(|e| crate::EngineError::Other(e.to_string()))?;
            self.check_kept(path, self.plan.lossy_source.as_ref())?;
            Ok((limited, kept_lobes))
        };
        let (streamed, unflushed) = vectorcraft_format::noting_unflushed(|| stream_file(path, stream, encode));
        let ((limited, fallback), written) = streamed?;
        let digest = *self.digest.lock().unwrap_or_else(PoisonError::into_inner);
        self.note_written(path, unflushed, || digest.map(|digest| FileVersion::new(path, written, digest)));
        // What the file loses first: the status bar shows only the first warning.
        let lost = fallback.then(|| STROKE_OUTLINE_LOBES.to_owned()).into_iter().chain(limited);
        let warnings: Vec<_> = lost.chain(self.known_warnings()).collect();
        Ok(json!({ "path": path, "bytes": written, "format": f.id, "warnings": warnings }))
    }

    /// Once written: Save and Save As (except to a template) make the file `st`'s own: path,
    /// title, format, options, and the snapshot as the saved state (edits made since the job was
    /// made keep the document modified; changes that are not edits to save don't,
    /// [`DocState::same_content`]). A dialog preview on the saved snapshot goes on from
    /// the stamped baseline. A dialog preview started after a newer edit also keeps the dates
    /// on its baseline when canceled. Saved outside a command a script runs, from the document's
    /// content as it is now, the document is as the person left it ([`DocState::by_script`]).
    /// A file written over one the document was read from no longer has what reading left out,
    /// unless another file has replaced the written one, or a File › Revert has read the document
    /// again, since.
    pub fn finish(self, st: &mut DocState) {
        if st.reverts == self.reverts {
            let written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
            let written: Vec<String> = written.iter().filter_map(WrittenFile::unreplaced).map(str::to_string).collect();
            let is_written = |source: &str| written.iter().any(|path| same_file(source, path));
            let sources = usize::from(st.imported_from.is_some()) + st.also_imported_from.len();
            if st.imported_from.as_deref().is_some_and(is_written) {
                st.imported_from = None;
            }
            st.also_imported_from.retain(|source| !is_written(source));
            // The losses are those of every file of one import: the files not written over keep them.
            if sources > 0 && st.imported_from.is_none() && st.also_imported_from.is_empty() {
                st.import_losses.clear();
            }
            st.other_losses.forget(&written);
            // The file the links are named from has the format of the drawing written over it. One of
            // the save's other files, such as a linked image, leaves its format unknown.
            if let Some(from) = st.links_from.as_deref().filter(|from| st.links_format.is_some() && is_written(from)) {
                let is_drawing = self.plan.path.as_deref().is_some_and(|path| same_file(from, path));
                st.links_format = is_drawing.then_some(self.plan.format.id);
            }
            // A file written over is no longer the one the document was converted from: it can have
            // another format.
            st.source_file.take_if(|source| is_written(&source.path));
        }
        let retargets = self.plan.retargets();
        if let (true, Some(path)) = (retargets, self.plan.path) {
            let from_preview_base = Self::stamp_preview_base(st, &self.source, &self.snapshot, self.stamped);
            if !crate::file_access::in_script_command() && (from_preview_base || st.same_content(&self.source)) {
                st.by_script = None;
            }
            st.path = Some(path);
            st.format = self.plan.format.id;
            st.save_options = self.plan.options;
            st.save_options.extend(self.plan.kept);
            if !self.plan.remember_compression {
                st.save_options.remove("compress");
            }
            // A later save rounds only when it gives `precision` too.
            st.save_options.remove("precision");
            st.save_artboards = self.snapshot.artboards.iter().map(|a| a.id).collect();
            st.converted = false;
            st.recovered = false;
            // The document's file is now the one written, by this app: File › Revert reads it as it
            // opens by default.
            st.opened_text_as = Default::default();
            st.opened_from_pdf_content = false;
            if let Some(at) = self.stamped {
                if Arc::ptr_eq(&st.doc, &self.source) {
                    // The saved state and any unchanged preview share this allocation.
                    st.stamp_dates(|doc| *doc = self.snapshot.clone());
                } else if from_preview_base {
                    stamp_save_dates(st, at);
                } else if st.same_content(&self.source) {
                    // Changed while the save ran only by changes that are not edits to save
                    // (Puppet Warp pins dropped, Edit Text ended, type laid out again after a font
                    // scan): with the dates, the document counts as saved.
                    stamp_save_dates(st, at);
                    return st.mark_saved();
                } else {
                    // Edited while the save ran: the dates still go on, the edits stay unsaved. The
                    // undo history holds the document as it was before the dates, so that is the
                    // saved state: undoing back to it leaves the document unmodified.
                    stamp_save_dates(st, at);
                    return st.mark_saved_as(&self.source);
                }
            }
            st.mark_saved_as(&self.snapshot);
        }
    }

    /// Stamp a dialog's baseline separately when it differs from the document on show.
    /// Return whether the baseline holds the saved snapshot. A History bookmark on the baseline
    /// stays on the baseline that replaces it.
    fn stamp_preview_base(st: &mut DocState, source: &Arc<Document>, snapshot: &Arc<Document>, stamped: Option<i64>) -> bool {
        let Some(it) = st.interaction.as_mut().filter(|it| it.dialog_preview) else { return false };
        let before = Arc::as_ptr(&it.doc);
        if Arc::ptr_eq(&it.doc, source) {
            it.doc = snapshot.clone();
            st.history.rebind_bookmarks(before, &it.doc);
            return true;
        }
        if let Some(at) = stamped
            && !Arc::ptr_eq(&it.doc, &st.doc)
        {
            stamp_doc_dates(Arc::make_mut(&mut it.doc), at);
            st.history.rebind_bookmarks(before, &it.doc);
        }
        false
    }

    /// Finish the save for document `uid` if it is still open. End its Data Recovery copy once
    /// its own file is saved and no unsaved edits remain; the copy of a save whose folder is not known
    /// to be flushed is kept until then ([`crate::cmd::recovery::saved`]). Refresh placements in other documents.
    /// A missing artboard keeps its old placements while the others update. If a document refuses
    /// the update, all its placements keep what they showed. Return one warning per distinct reason
    /// per document for [`add_save_warnings`]. A missing file or one the opener may not read gives none.
    pub fn complete(self, s: &mut Session, uid: u64) -> Vec<String> {
        let saved = self.plan.path.clone().filter(|_| self.plan.retargets());
        let unflushed = std::mem::take(&mut *self.unflushed.lock().unwrap_or_else(PoisonError::into_inner));
        if saved.is_some() && self.plan.format.id == "vectorcraft" {
            let mut last = self.plan.options.clone();
            last.retain(|k, _| carried_to_new_documents(k));
            s.prefs.native_save_options = last;
        }
        // The other open documents that place this one show the new version.
        let written = self.plan.path.clone().filter(|_| matches!(self.plan.format.id, "vectorcraft" | "template"));
        // A save of the arrowheads file lists its heads in the arrowhead menus, and one of the
        // bevels file its bevels in the Bevel Shape menus.
        let native = self.plan.format.id == "vectorcraft";
        if let Some(st) = s.document_mut(uid) {
            self.finish(st);
        }
        if let Some(path) = saved {
            crate::cmd::recovery::saved(s, uid, &super::access::absolute_path(&path), None, unflushed);
            // A background save may have written an older snapshot. Keep the recovery copy
            // while newer edits are still unsaved, including if the next save fails. A dialog's
            // live preview is not such an edit.
            if s.document_mut(uid).is_none_or(|st| !st.has_unsaved_work()) {
                crate::cmd::recovery::forget(s, uid);
            }
            // Also when the document closed while its file was being written.
            s.note_plugin_event(vectorcraft_plugins::Event::DocumentSaved, uid);
        }
        let Some(path) = written else { return vec![] };
        if native {
            s.arrowheads_saved(&path);
            s.bevels_saved(&path);
        }
        crate::cmd::links::refresh_placed(s, uid, &path)
    }
}

/// Add `warnings`, from [`SaveJob::complete`], after those in the reply `out` of [`SaveJob::write`], an
/// object with a list of `warnings`.
pub fn add_save_warnings(out: &mut Value, warnings: Vec<String>) {
    if let Some(all) = out.get_mut("warnings").and_then(Value::as_array_mut) {
        all.extend(warnings.into_iter().map(Value::from));
    }
}

/// Encode `plan` and write it with `write`, then make the file the document's own (see
/// [`SaveJob`]). Without a path the document is unchanged. A file that another open document has is refused
/// ([`check_not_open_elsewhere`]).
pub fn save_with(s: &mut Session, plan: SavePlan, write: impl FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
    check_not_open_elsewhere(s, &plan)?;
    let job = save_job(s, plan)?;
    let uid = s.doc()?.uid;
    let mut out = job.write(write)?;
    add_save_warnings(&mut out, job.complete(s, uid));
    Ok(out)
}

/// Whether a save of the active document in `mode` with `p` puts its art or text back into the library
/// graphic or text item it was opened from (`library.editGraphic`, `library.editText`): Save, given no
/// path, format or option, while the document has no file of its own and the library still holds the
/// item. Never for a command a script runs, whose changes to a library an undo of the run could not
/// put back.
pub fn saves_library_graphic(s: &Session, mode: SaveMode, p: &Value) -> bool {
    let plain = |(k, v): (&String, &Value)| v.is_null() || matches!(k.as_str(), "modified" | "acknowledgeLoss");
    mode == SaveMode::Save
        && !crate::file_access::in_script_command()
        && p.as_object().is_none_or(|o| o.iter().all(plain))
        && s.active().is_some_and(|st| s.libraries.edited_in(st).is_some())
}

/// Put the active document's confirmed drawing back into the library graphic or text item it was
/// opened from, and count it as saved. A drawing without unsaved changes leaves the library as it is,
/// also while a dialog previews a change of it.
fn save_to_library(s: &mut Session) -> Result<Value> {
    s.finish_tool_edit_later()?;
    let st = s.doc()?;
    let uid = st.uid;
    let source = st.confirmed_doc().clone();
    let item = s.libraries.edited_in(st).cloned().ok_or_else(|| bad("document.save", "the document was not opened from a library"))?;
    let changed = !st.is_saved(&source);
    let (reply, unflushed) = vectorcraft_format::noting_unflushed(|| crate::cmd::library::save_item(s, &item, &source, changed));
    let reply = reply?;
    if changed {
        crate::cmd::library::saved_item(s, uid, &item, unflushed);
    }
    let st = s.doc_mut()?;
    if changed && st.same_content(&source) {
        st.by_script = None;
    }
    // Also without changes: the saved document can be a later one with the content of `source`.
    st.mark_saved_as(&source);
    if !st.has_unsaved_work() {
        crate::cmd::recovery::forget(s, uid);
    }
    if changed {
        s.note_plugin_event(vectorcraft_plugins::Event::DocumentSaved, uid);
    }
    Ok(reply)
}

/// A save command: plan, then write with the file system (a native file as it is encoded).
fn save(s: &mut Session, mode: SaveMode, p: &Value) -> Result<Value> {
    if saves_library_graphic(s, mode, p) {
        return save_to_library(s);
    }
    save_unless(s, mode, p, |_, _, _| None, &mut |_| ())
}

/// What [`save_to_new_names`] fails with when it wrote some of a copy's files before it found the
/// name of another one taken.
pub(crate) const COPY_INCOMPLETE: &str =
    "another program created a file at one of the copy's names while it was written. That file was kept, so the copy is not complete";

/// A save in `mode` that only creates files: `taken` tells whether a file is at a path, and the
/// writers refuse a name that another program takes after that ([`super::new_names::only_create`]). `None` when
/// a name is taken: nothing is written, and the caller tries another `path`. A name taken once a
/// file of the copy is written is an error ([`COPY_INCOMPLETE`]). Images named after their content
/// are written as in every save.
pub(crate) fn save_to_new_names(s: &mut Session, mode: SaveMode, p: &Value, taken: &dyn Fn(&str) -> bool) -> Result<Option<Value>> {
    save_to_new_names_after(s, mode, p, taken, &mut |_| ())
}

/// [`save_to_new_names`], with a call of `before_write` for each file right before it is written.
fn save_to_new_names_after(
    s: &mut Session,
    mode: SaveMode,
    p: &Value,
    taken: &dyn Fn(&str) -> bool,
    before_write: &mut dyn FnMut(&str),
) -> Result<Option<Value>> {
    let names = super::NewNames::default();
    let (mut noted, mut stopped) = (0, false);
    let stop = |paths: &[&str], content_named: Range<usize>, _: &[usize]| {
        let own: Vec<&str> = paths.iter().enumerate().filter(|(i, _)| !content_named.contains(i)).map(|(_, path)| *path).collect();
        if own.iter().any(|path| taken(path)) {
            stopped = true;
            return Some(Value::Null);
        }
        own.iter().for_each(|path| super::new_names::only_create(path));
        noted = own.len();
        None
    };
    // The file written last, and whether its name was taken when its write began.
    let mut last = None;
    let mut before = |path: &str| {
        before_write(path);
        last = Some((path.to_string(), taken(path)));
    };
    let (saved, late) = names.run(|| super::asking_if_taken(|| save_unless(s, mode, p, stop, &mut before)));
    let error = match saved {
        Ok(saved) => return Ok((!stopped).then_some(saved)),
        Err(error) => error,
    };
    // A written name is no longer noted.
    let left = names.take();
    let none_written = left.len() == noted;
    // The checks before a write refuse a folder, a read-only file or a link out of the folders a
    // caller may write in with errors of their own, also when it came late. Once a file is written,
    // only the name of the file that failed explains the error: it can be taken before its write began
    // or before the check that refused it. While nothing is written, any name taken means that the copy
    // cannot have this number, also when another file was refused: a refusal with another cause comes back
    // when the caller tries the next one.
    let failed_name_taken = || last.as_ref().is_some_and(|(path, was_taken)| left.contains(path) && (*was_taken || taken(path)));
    let came_late = || if none_written { left.iter().any(|path| taken(path)) } else { failed_name_taken() };
    let late = late || (!matches!(error, crate::EngineError::Cancelled) && came_late());
    if late && none_written {
        return Ok(None);
    }
    Err(if late { bad(mode.command(), COPY_INCOMPLETE) } else { error })
}

/// [`save`] to files, once `stop` has seen their paths ([`SaveJob::write_streamed_unless`]): when it
/// returns a value, nothing is written, the document does not count as saved, and that value is returned.
/// A tool edit that was still pending is committed by then ([`save_job`]). `before_write` is called with the path of each file right before it is written.
fn save_unless(
    s: &mut Session,
    mode: SaveMode,
    p: &Value,
    stop: impl FnOnce(&[&str], Range<usize>, &[usize]) -> Option<Value>,
    before_write: &mut dyn FnMut(&str),
) -> Result<Value> {
    super::over_own_file_at(s, p, |s| save_files(s, mode, p, stop, before_write))
}

/// [`save_unless`] while the document's own file is compared before it is replaced.
fn save_files(
    s: &mut Session,
    mode: SaveMode,
    p: &Value,
    stop: impl FnOnce(&[&str], Range<usize>, &[usize]) -> Option<Value>,
    before_write: &mut dyn FnMut(&str),
) -> Result<Value> {
    let plan = save_plan(s, mode, p)?;
    check_not_open_elsewhere(s, &plan)?;
    // A template's path can get its extension there.
    if let Some(path) = plan.path.as_deref() {
        super::own_file::will_write(path);
    }
    let job = save_job(s, plan)?;
    // The files per artboard and the linked images get their names from the encoder.
    super::will_write_beside(job.plan.path.as_deref().filter(|_| !job.streams()));
    let given = job.plan.path_given;
    let job = if given { job } else { job.naming_refusals() };
    let uid = s.doc()?.uid;
    let target = job.plan.path.clone();
    let mut wrote = None;
    // Without a path, the files written are the document's own file and those beside it.
    let mut write = |path: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        before_write(path);
        let mut hash = Sha256::new();
        let mut hashed = |w: &mut dyn std::io::Write| {
            hash = Sha256::new();
            fill(&mut Hashed { inner: w, hash: &mut hash })
        };
        let mut metadata = None;
        let result = super::access::write_save_file_noted(path, &mut hashed, &mut metadata);
        let written: Option<(_, [u8; 32])> = metadata.map(|metadata| (metadata, hash.finalize().into()));
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((metadata, digest)) = &written {
            super::own_file::replaced(path, metadata, *digest);
        }
        result.map_err(|e| if given { e } else { super::access::naming_in_error(e, path) })?;
        if target.as_deref() == Some(path) {
            job.note_digest(written.as_ref().map(|(_, digest)| *digest));
            wrote = written;
        }
        Ok(())
    };
    let mut stopped = false;
    let stop = |paths: &[&str], content_named: Range<usize>, untouched: &[usize]| stop(paths, content_named, untouched).inspect(|_| stopped = true);
    let mut out = job.write_streamed_unless(stop, &mut write)?;
    if stopped {
        return Ok(out);
    }
    add_save_warnings(&mut out, job.complete(s, uid));
    if let (Some(path), Some((metadata, digest))) = (target, wrote) {
        let written = OwnFile::written(&path, metadata.len(), metadata.modified().ok(), Some(digest));
        s.note_own_file(uid, &path, written);
        s.note_saved_file(SavedFile { uid, path, metadata, digest, scope: crate::file_access::ScopeHandle::capture_roots() });
    }
    leave_out_unreadable_save_paths(&mut out, str_param(p, "path"));
    Ok(out)
}

/// The reply `out` of a save with the `path` param `given`, as the request being served may see it
/// ([`super::access::shown`]). A save without a path writes the document's own file: its `path` is
/// left out, and the `files` and `linked` written beside it are named by their file names, when they
/// are outside the read roots. The suggested `folder` of a reply without a path is left out when it
/// is outside them. Without roots in force `out` is unchanged.
pub fn leave_out_unreadable_save_paths(out: &mut Value, given: Option<&str>) {
    use super::access::{shown, shown_path};

    if crate::file_access::current().is_none() {
        return;
    }
    let Some(o) = out.as_object_mut() else { return };
    if o.get("folder").and_then(Value::as_str).is_some_and(|f| !shown(f)) {
        o.remove("folder");
    }
    // Every path the reply names then is the one the client gave, or beside it.
    if given.is_some_and(|g| !g.is_empty()) {
        return;
    }
    if o.get("path").and_then(Value::as_str).is_some_and(|p| !shown(p)) {
        o.remove("path");
    }
    for key in ["files", "linked"] {
        if let Some(Value::Array(rows)) = o.get_mut(key) {
            for row in rows {
                if let Value::String(p) = row
                    && !shown(p)
                {
                    *row = json!(shown_path(p));
                }
            }
        }
    }
}

fn can_revert(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    match (&st.path, st.is_dirty()) {
        (None, _) => Err("the document has never been saved".into()),
        (_, false) => Err("no changes since the last save".into()),
        _ => Ok(()),
    }
}

/// File → Revert: read and decode the saved file first (on any failure the document is left as it
/// is), then replace the document in its tab. A PDF's text is read as it was when the document
/// opened (`textAs`). What reading the file leaves out this time is what a save over it asks about;
/// other files the document was read from keep theirs ([`DocState::other_losses`]).
fn revert(s: &mut Session, _: &Value) -> Result<Value> {
    let index = s.active_index().ok_or(crate::EngineError::NoDocument)?;
    let st = s.doc()?;
    let path = st.path.clone().ok_or_else(|| bad("file.revert", "the document has never been saved"))?;
    let svg_open_sizing = st.svg_open_sizing;
    let text_as = st.opened_text_as;
    let stamp = super::source_stamp(&path);
    let input = super::reader::input(&path, &Value::Null, || read_document_file(&path)).map_err(|e| super::access::naming_in_error(e, &path))?;
    let opts = LoadOptions { svg_sizing: svg_open_sizing, text_as, path: Some(path.clone()), ..Default::default() };
    let (loaded, own_file) = input.read(|input| {
        let before = OwnFile::before_decoding(stamp, input);
        load_source_with(&path, input, &opts).map(|loaded| (loaded, OwnFile::given(&path, stamp, input, before)))
    })?;
    let Loaded {
        mut doc, native_pdf_compatible, native_has_preview, format, restored, svg_physical_size, editing_data, editor_copy, warnings, ..
    } = loaded.with_grid_prefs(&s.prefs).with_unit_prefs(&s.prefs);
    doc.template = false;
    // The color management policies apply as when the file is opened, after the notes of reading it.
    let (policy_notes, policy_changed) = crate::cmd::colormgmt::apply_open_policies(&mut doc);
    let losses: Vec<String> = warnings.iter().filter(|w| is_loss_of(format.id, w)).cloned().collect();
    let notes: Vec<String> = warnings.into_iter().chain(policy_notes).collect();
    // Back to the saved file: its recovery copy has nothing left to recover.
    let uid = s.doc()?.uid;
    crate::cmd::recovery::forget(s, uid);
    s.replace_document(index, doc);
    let st = s.doc_mut()?;
    st.own_file.note_read(own_file.or_else(|| OwnFile::now(&path)));
    st.svg_open_sizing = svg_open_sizing;
    st.svg_open_restored = matches!(format.id, "svg" | "svgz") && restored;
    st.svg_open_physical = st.svg_open_restored && svg_physical_size;
    st.opened_text_as = text_as;
    st.opened_from_pdf_content = format.id == "pdf" && !restored && !editing_data && !editor_copy;
    // Another file the document was read from, before a Save As, still holds what that left out, and
    // so do the further files of one import.
    if !st.import_losses.is_empty() {
        for file in std::mem::take(&mut st.also_imported_from) {
            st.other_losses.read(&file, st.import_losses.clone());
        }
    }
    if !st.import_losses.is_empty() && st.imported_from.as_deref().is_some_and(|source| !same_file(source, &path)) {
        st.other_losses.read(&path, losses);
    } else {
        st.other_losses.forget(std::slice::from_ref(&path));
        st.imported_from = (!losses.is_empty()).then(|| path.clone());
        st.import_losses = losses;
    }
    if policy_changed {
        st.mark_unsaved();
    }
    if let Some(pdf) = native_pdf_compatible {
        st.save_options.insert("pdfCompatible".into(), json!(pdf));
        if native_has_preview {
            st.save_options.insert("preview".into(), json!(true));
        } else if st.save_options.get("preview").and_then(Value::as_bool) == Some(true) {
            st.save_options.remove("preview");
        }
    }
    let mut reply = json!({ "path": path });
    if !notes.is_empty() {
        reply["warnings"] = json!(notes);
    }
    Ok(reply)
}

/// Does a native save's option `key` carry over to the next document's Save Options? The
/// artboards it picked, Use Compression (its preference decides), the precision and the format
/// version stay with the document that was saved: a new document starts at the current version.
fn carried_to_new_documents(key: &str) -> bool {
    !ARTBOARD_PARAMS.contains(&key) && !matches!(key, "separateArtboards" | "compress" | "precision" | "version")
}

/// `file.formatOptions`: a writable format's options with the values Save would use.
fn format_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "file.formatOptions";
    let st = s.active();
    let id = crate::cmd::recorded_text(p, "format", C)?.or(st.map(|d| d.format)).unwrap_or("vectorcraft");
    let f = format(id)
        .filter(|f| super::writes(f) || SAVE_FORMATS.contains(&f.id) || TEMPLATE_FORMATS.contains(&f.id))
        .ok_or_else(|| bad(C, format!("`{id}` is no writable format (see document.formats)")))?;
    // A document not yet saved as a native file starts from the native options used last.
    let mut saved = st.filter(|d| d.format == f.id).map(remembered_save_options).filter(|m| !m.is_empty()).or_else(|| {
        let mut last = s.prefs.native_save_options.clone();
        // Preferences written by an older release can still hold its version.
        last.retain(|k, _| carried_to_new_documents(k));
        (f.id == "vectorcraft" && !last.is_empty()).then_some(last)
    });
    // A save reads a null option as one left out.
    if let Some(m) = &mut saved {
        m.retain(|_, v| !v.is_null());
    }
    // A native save compresses as Use Compression says, unless told otherwise.
    let prefs = with_compression_pref(&s.prefs, &json!({}));
    let native = matches!(f.id, "vectorcraft" | "template");
    let mut v = f.to_json();
    if let Some(options) = v["options"].as_object_mut() {
        for (name, o) in options.iter_mut() {
            let default = prefs.get(name).filter(|_| native).unwrap_or(&o["default"]);
            o["value"] = saved.as_ref().and_then(|m| m.get(name)).unwrap_or(default).clone();
            if native
                && matches!(name.as_str(), "pdfCompatible" | "preview")
                && let Some(chosen) = native_preference(s, st, name)
            {
                o["value"] = json!(chosen);
            }
        }
        // Unless a version was chosen, the document decides it (version 6 only when 5 can't hold it).
        if native
            && let Some(d) = st
            && let Some(version) = options.get_mut("version")
            && saved.as_ref().is_none_or(|m| !m.contains_key("version"))
        {
            version["value"] = json!(vectorcraft_format::version_for(d.confirmed_doc()));
        }
    }
    // An EPS save that named artboards without Use Artboards, or with it on, had it on (the
    // encoder reads them so): it shows on, with those artboards as the range.
    if f.id == "eps"
        && let Some(m) = &saved
        && m.get("useArtboards").and_then(Value::as_bool) != Some(false)
    {
        let range = m.get("range").and_then(Value::as_str).filter(|r| !r.trim().is_empty());
        let boards = m
            .get("artboards")
            .and_then(|a| serde_json::from_value::<Vec<usize>>(a.clone()).ok())
            .or_else(|| m.get("artboard").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok()).map(|i| vec![i]))
            .filter(|b| !b.is_empty());
        if range.is_some() || boards.is_some() {
            v["options"]["useArtboards"]["value"] = json!(true);
            if let (None, Some(boards)) = (range, boards) {
                v["options"]["range"]["value"] = json!(range_text(&boards));
            }
        }
    }
    v["saveFormats"] =
        SAVE_FORMATS.iter().filter_map(|id| format(id)).map(|f| json!({"id": f.id, "label": f.label, "extensions": f.extensions})).collect();
    Ok(v)
}

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "document.save",
            "Save Document",
            [],
            None,
            "{path?, format?: vectorcraft|template|pdf|svg|svgz|ai|eps (default: the path's extension, else the document's own format), options?: {…the format's options, see file.formatOptions; default: as last saved}, acknowledgeLoss?: bool | [absolute path…] (write over a file the document was read from although reading it left things out; a list of at most 2000 real paths accepts the loss of those files alone), useRememberedOptions?: bool (default true; false uses format defaults for omitted options, including native pdfCompatible: true, preview: true and compress: false), rememberCompression?: bool (VectorCraft documents and templates only, default true. With false, `compress` applies to this write and later saves use the preference unless given `compress`), svg?: {…SVG options} (an SVG save keeps hidden layers, display:none, unless hiddenLayers is false), …the SVG and PDF options given flat instead (an option given flat or in svg and in options with different values is an error), compress?: bool (native, also in options: gzip; default: the useCompression preference unless useRememberedOptions is false; warnings name an option given flat or in options that the file doesn't read: a legacy .ai reads only its own options, and other .ai files don't read outlineText, hiddenObjects, transparentImages or preserveEditing), version?: 1..6 (default: in a save in the document's current format that gives no option the format reads and leaves useRememberedOptions on, the version of the document's last save since it was opened or created, when the document still goes with it; otherwise 6 for a document that needs it (see file.formatOptions), such as one on an infinite canvas, and 5 for any other; lower for older VectorCraft versions; 1 and 2 are never compressed; a document on an infinite canvas can't be saved below 6), preview?: true (embed a PNG of the first artboard, at most 1024 px, for file browsers; false leaves it out), precision?: 0..9 (native: round path anchors and handles to this many decimal places, a smaller file; the art of a symbol larger than 20 pt gets the extra places that keep an instance of its own size within them; colors, transforms and type stay exact; default: exact, and a later save without it writes exactly again), separateArtboards?: false (native and .ai: also save each artboard of `range` to <name>-<artboard>.<ext> beside the file, holding that artboard and the art touching it; the result's files lists every file written, and a warning that only artboards' files give names those artboards, with the number of one whose name another has too), range?: \"1-3, 5\"|\"all\" (default; with separateArtboards), includeLinked?: false (keep linked files' own pixels, not just their previews; they stay linked), embedProfiles?: true (carry the ICC profiles loaded from files that the document is tagged with; opening the file installs them where missing), pdfCompatible?: true (native: also carry a PDF of every artboard; false omits it) | true for .ai (false: blank pages, only the native document; a .ai file's compress, default true, is its compression.compressText), modified?: Unix seconds|null (the File Info modified date, and created date when there is none, a save to a file stamps; default now, recorded in the journal so a replay matches; null: leave the dates)} → {path, format, bytes, warnings, files?: [path…] (the file and its artboards' files), linked?: [path…] (images an SVG links to)}. Save writes one artboard, except a .ai file and EPS (below): a .ai file is a PDF-compatible file of every artboard carrying the native document (preserveEditing always on; PDF options flat or in options), which document.open restores exactly, on the active artboard (the app's, else the one the document opened on; with editingData: false, the first); separateArtboards writes more files, one per artboard; an access-rule, file-type (a directory), read-only (an existing read-only file) or destination-collision failure found before writing leaves every file unchanged; a later write failure can leave earlier files written. The document's own file stays as it is, with a CHANGED_ON_DISK error, when another program changed it since the app read or wrote it. EPS takes the options of document.exportEps: by default one file whose bounding box fits the visible art (the first artboard when no art shows), carrying the whole editable document; useArtboards: true (also when artboard, artboards or range names artboards; file.formatOptions then reports it true) makes the chosen artboard the page, drawn with its background color (without Use Artboards, only the first artboard's page when no art shows has its color), and with two or more chosen the file at the path is the central file of the visible art (again the first artboard when none shows) and each artboard is also written to <name>_<artboard>.eps beside it, holding that artboard; selectedOnly is refused; its PostScript appearance flattens transparency, as EPS requires. Without a path it writes the document's own file in its own format: a document opened from or saved as SVG/PDF/EPS saves as that again (warnings name what the format loses). A document with more than 30 bristle brush strokes saves with a warning, and so does a setting a lower version can't hold: a Pucker & Bloat amount past 100% either way below version 6 (saved at 100%), the Mojikumi set GyomatsuYakumonoZenkakuOrHankaku, TsumeGumi or BetaGumi below version 6 (saved as the closest set that version has), a Color Halftone radius outside 4 to 127 pt below version 4 (saved at 4 or 127 pt); so does a placed document whose file can't be found or changed since it was read, below version 4 (saved as a picture, its preview) and with includeLinked (its preview alone is kept, and from version 4 it stays linked), and a linked image whose file can't be found with includeLinked (with separateArtboards also for each artboard's own file, naming the artboard), and with includeLinked also placed documents that link to files themselves, which the saved file does not include; a reply sent before a background save has written the file leaves out the warnings of effect settings, placed documents and linked images. No path known (never saved, converted from an older version, restored by Data Recovery, or another format) → {dataBase64, format, name, folder?, warnings} and the document stays modified. A document library.editGraphic or library.editText opened, saved without a path, format or option, puts its art or text back into the library instead of a file, while the library holds the item (a script's save never does) → {library, kind: graphic|text, item, name, warnings}. Under automation read roots, a reply leaves out the document's own file outside them when no path is given (files and linked then name the files by their file names), and a suggested folder outside them; an svg or svgz save (a document whose own format is SVG or SVGZ included), and a save whose file carries the native document (vectorcraft, template, eps, ai but a version 7 file, pdf of every artboard with preserveEditing on and useArtboards not false), is refused, before any file is written, while the document links a JavaScript file outside them (svgInteractivity; a URL is not checked), or while the file would name a linked image's file outside them (images: link, preserveEditing, or an image whose pixels the document doesn't hold; a URL is not checked), also by file.saveAs and file.saveCopy. A key that no save format takes, beside the path or in options, and an unknown key inside a PDF option's object or svg, are refused. A terminal filesystem permission/read-only refusal returns READ_ONLY_LOCATION: followed by the reason; recovery-copy failures keep their original error. Non-UI callers never open a save panel",
            has_doc,
            |s, p| save(s, SaveMode::Save, p)
        ),
        cmd!(
            "file.saveAs",
            "Save As…",
            ["File"],
            Some("Cmd+Shift+S"),
            "{…as document.save} {path?, format?: vectorcraft|template|pdf|svg|svgz|ai|eps (default: the path's extension, else the document's own; ait, a .ait template, is written by file.saveAsTemplate), options?, svg?, precision?, modified?} With a path, the document takes on the new path, name and format unless it writes a template. A save fails if it would give the document a file that another open document already owns. Path → {path, format, bytes, warnings}; no path → {dataBase64, format, name, folder?, warnings}",
            has_doc,
            |s, p| save(s, SaveMode::SaveAs, p)
        ),
        cmd!(
            "file.saveCopy",
            "Save a Copy…",
            ["File"],
            Some("Cmd+Alt+S"),
            "{…as document.save} {path?, format?, options?, precision?} write a copy; the document keeps its path, title and modified state → {path, format, bytes, warnings}; no path → {dataBase64, format, name: \"<name> copy.<ext>\", folder?, warnings}",
            has_doc,
            |s, p| save(s, SaveMode::Copy, p)
        ),
        cmd!(
            "file.saveAsTemplate",
            "Save as Template…",
            ["File"],
            None,
            "{…as document.save} {path? (saved with the format's extension: one naming another format is replaced, and one is added to a name without it), format?: template (default) | ait (also when format is not given and the path ends in .ait), compress?, version?, preview?, precision?} a template that opens as a new untitled document: a native template (.vctemplate), or a PDF-compatible .ait written as a .ai file is (the .ai options and the PDF options, as document.save takes them for .ai; aiVersion 7 is an error); the document is unchanged → {path, format, bytes, warnings}; no path → {dataBase64, format, name: \"<name> template.<ext>\", folder: the Templates folder (preference templatesFolder), warnings}. Under automation read roots, it is refused, before any file is written, while the document links a JavaScript file outside them, as document.save refuses it",
            has_doc,
            |s, p| save(s, SaveMode::Template, p)
        ),
        cmd!(
            "file.newFromTemplate",
            "New from Template…",
            ["File"],
            Some("Cmd+Shift+N"),
            "{path} or {name, dataBase64}: open a template (or any readable file) as a new untitled document; new art starts with the document's Default Graphic Style, as after paint.default; the color management policies of edit.colorSettings apply as at document.open → {index, title, format, warnings (with the policies' notes)}",
            always,
            super::load::new_from_template
        ),
        cmd!(
            "file.revert",
            "Revert",
            ["File"],
            Some("F12"),
            "{confirmed?: bool (the app's own: it asks first, then runs the command with it)} discard the changes: reload the saved file into the same tab (history cleared; the tab keeps its place and view; a PDF's text is read with the text choice it was opened with, until the document is saved). Saved, modified documents only; if the file can't be read the document is left as it is → {path, warnings?: the notes of reading the file, as document.open gives them, then those of the color management policies of edit.colorSettings, which apply as at document.open}. The app asks first (a confirm dialog) unless confirmed: true",
            can_revert,
            revert
        ),
        cmd!(
            query "file.formatOptions",
            "Format Options",
            [],
            None,
            "{format?: a writable format id or ait (default: the document's own)} → {id, label, extensions, mime, read, write, raster, options: {name: {type, default, description, value}}, saveFormats: [{id, label, extensions}]}; value = the document's option as last saved in that format, else (native, for a document not yet saved as one) as the last native save used it, else the default (EPS: useArtboards is true when the last save named artboards without it, and range then names them)",
            always,
            format_options
        ),
    ]
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests_own_file {
    use serde_json::json;

    use super::{SaveMode, save_unless};
    use crate::{EngineError, Session};

    /// A template whose name gets its extension is saved through a hard link to the document's file: the
    /// file that another program puts in the link's place once the template is encoded stays. Such a link may be
    /// replaced with a template when reading the document's file left something out and the request accepts that.
    #[test]
    fn a_template_keeps_a_file_put_in_the_place_of_a_hard_link() {
        let folder = vectorcraft_testkit::TempDir::new("template-hard-link");
        let (own, link) = (folder.join("own.vectorcraft"), folder.join("copy.vctemplate"));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        s.execute("document.save", &json!({"path": own.to_string_lossy()})).unwrap();
        let st = s.doc_mut().unwrap();
        st.imported_from = Some(own.to_string_lossy().into_owned());
        st.import_losses = vec!["hidden text".into()];
        std::fs::hard_link(&own, &link).unwrap();
        let mut before_write = |path: &str| {
            assert_eq!(std::path::Path::new(path), link);
            std::fs::remove_file(&link).unwrap();
            std::fs::write(&link, "another program's version").unwrap();
        };
        let params = json!({"path": folder.join("copy").to_string_lossy(), "acknowledgeLoss": true});
        let saved = save_unless(&mut s, SaveMode::Template, &params, |_, _, _| None, &mut before_write);
        assert!(matches!(saved, Err(EngineError::ChangedOnDisk)), "{saved:?}");
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "another program's version");
    }

    /// Another program changed the document's file, which a copy with a file for each artboard writes last: the
    /// refused copy leaves the files before it as they are too.
    #[test]
    fn a_copy_refused_for_its_last_file_writes_none() {
        let folder = vectorcraft_testkit::TempDir::new("copy-refused");
        let copies = json!({"path": folder.join("logo.eps").to_string_lossy(), "options": {"useArtboards": true}});
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 50, "height": 50, "artboards": 2})).unwrap();
        let copied = s.execute("file.saveCopy", &copies).unwrap();
        let files: Vec<String> = serde_json::from_value(copied["files"].clone()).unwrap();
        assert_eq!(files.len(), 3, "the central file and one for each artboard");
        s.execute("document.save", &json!({"path": files[2]})).unwrap();
        let contents = || files.iter().map(|file| std::fs::read(file).unwrap()).collect::<Vec<_>>();
        std::fs::write(&files[2], "another program's version").unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let before = contents();
        let refused = s.execute("file.saveCopy", &copies).unwrap_err().to_string();
        assert!(refused.contains(crate::CHANGED_ON_DISK), "{refused}");
        assert_eq!(contents(), before);
    }
}

/// Saving AI or AIT reports a cut on the PDF pages once, as PDF and AI export do.
#[cfg(test)]
#[test]
fn ai_and_ait_saves_report_brush_cuts_on_pdf_pages() {
    use vectorcraft_brush::{STROKE_CUT, restore_strokes_cut, strokes_cut};
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};

    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
    session.execute("brush.apply", &json!({"name": "6 pt. Flat"})).unwrap();
    let cut: ProgressSink = std::rc::Rc::new(|_, _, step| {
        if step.starts_with("Writing page ") {
            restore_strokes_cut(strokes_cut() + 1);
        }
    });
    let token = CancelToken::new();
    for (format, mode) in [("ai", SaveMode::SaveAs), ("ait", SaveMode::Template)] {
        let params = json!({"format": format, "thumbnails": false});
        let plan = save_plan(&session, mode, &params).unwrap();
        let job = save_job(&mut session, plan).unwrap();
        let out = scope(&token, Some(cut.clone()), || job.encode()).unwrap();
        assert_eq!(out.warnings.iter().filter(|w| *w == STROKE_CUT).count(), 1, "save {format}");
    }
    let doc = &session.active().unwrap().doc;
    for format in ["pdf", "ai"] {
        let out = scope(&token, Some(cut.clone()), || super::encode::encode_all(doc, format, &json!({"thumbnails": false}))).unwrap();
        assert_eq!(out.warnings.iter().filter(|w| *w == STROKE_CUT).count(), 1, "export {format}");
    }
}

/// Version 7 AI Save and Export each report one warning for a brush cut.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn legacy_ai_saves_and_exports_report_brush_cuts_once() {
    use crate::cmd::place::document::{count_brush_cut_on_link_read, with_linked_preview};
    use vectorcraft_brush::STROKE_CUT;

    with_linked_preview(|session| {
        let params = json!({"format": "ai", "aiVersion": "7"});
        let plan = save_plan(session, SaveMode::SaveAs, &params).unwrap();
        let job = save_job(session, plan).unwrap();
        let saved = count_brush_cut_on_link_read(|| job.encode()).unwrap();
        assert_eq!(saved.warnings.iter().filter(|w| *w == STROKE_CUT).count(), 1, "save");

        let doc = &session.active().unwrap().doc;
        let exported = count_brush_cut_on_link_read(|| super::encode::encode_all(doc, "ai", &params)).unwrap();
        assert_eq!(exported.warnings.iter().filter(|w| *w == STROKE_CUT).count(), 1, "export");
    });
}

#[cfg(all(test, unix))]
mod tests_new_names {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use serde_json::json;

    use super::{COPY_INCOMPLETE, SaveMode, save_to_new_names_after};
    use crate::Session;
    use crate::file_access::{AutomationRoots, confine};

    /// A link out of the folders a caller may write in, made at an artboard file's name once the main
    /// file is written, is refused by the access check before the writer finds the name taken: the
    /// copy is reported as incomplete, and nothing is written where the link leads. This also holds for a
    /// link made after the name was looked up for the last time before that check. When only the name
    /// of another file is taken, the error stays the one of the file that failed.
    #[test]
    fn a_late_link_that_the_access_check_refuses_leaves_the_copy_incomplete() {
        for (failed_name_taken, after_look_up) in [(true, false), (false, false), (true, true)] {
            let (dir, outside) = (vectorcraft_testkit::TempDir::new("late-link"), vectorcraft_testkit::TempDir::new("late-link-outside"));
            let (main, target) = (dir.join("late.vectorcraft"), outside.join("board.vectorcraft"));
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 3})).unwrap();
            let link = RefCell::new(None::<PathBuf>);
            let make_link = |path: &str| {
                let path = PathBuf::from(path);
                if path != main && link.borrow().is_none() {
                    std::os::unix::fs::symlink(&target, &path).unwrap();
                    *link.borrow_mut() = Some(path);
                }
            };
            let mut before_write = |path: &str| {
                if !after_look_up {
                    make_link(path);
                }
            };
            let taken = |path: &str| {
                let found = link.borrow().as_ref().is_some_and(|link| (link.as_path() == std::path::Path::new(path)) == failed_name_taken);
                // The names are also looked up before the main file is written.
                if after_look_up && main.is_file() {
                    make_link(path);
                }
                found
            };
            let params = json!({"path": main.to_string_lossy(), "format": "vectorcraft", "separateArtboards": true});
            let roots = AutomationRoots::new(&[], &[dir.as_path()]).unwrap();
            let saved = confine(roots.as_ref(), || save_to_new_names_after(&mut s, SaveMode::Copy, &params, &taken, &mut before_write));
            let error = saved.unwrap_err().to_string();
            assert_eq!(error.contains(COPY_INCOMPLETE), failed_name_taken, "made after the look up {after_look_up}: {error}");
            assert!(main.is_file(), "the main file is written first");
            let link = link.borrow().clone().unwrap();
            assert_eq!(std::fs::read_link(&link).unwrap(), target, "the link is kept");
            assert!(!target.exists(), "nothing is written where the link leads");
        }
    }
}

#[cfg(test)]
mod tests_folders {
    use std::path::{Path, PathBuf};

    /// #703: the documents folder a desktop names in `user-dirs.dirs`, not an English `Documents`.
    #[test]
    fn the_desktops_documents_folder_is_read_from_user_dirs() {
        let home = Path::new("/home/david");
        let file = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Scrivania\"\nXDG_DOCUMENTS_DIR=\"$HOME/Documenti\"\n";
        assert_eq!(super::xdg_documents(file, home), Some(PathBuf::from("/home/david/Documenti")));
        assert_eq!(super::xdg_documents("XDG_DOCUMENTS_DIR=\"/data/docs\"", home), Some(PathBuf::from("/data/docs")));
        // "$HOME/" turns it off; a relative or missing one isn't used.
        assert_eq!(super::xdg_documents("XDG_DOCUMENTS_DIR=\"$HOME/\"", home), None);
        assert_eq!(super::xdg_documents("XDG_DOCUMENTS_DIR=\"docs\"", home), None);
        assert_eq!(super::xdg_documents("XDG_MUSIC_DIR=\"$HOME/Musica\"", home), None);
    }

    /// A `user-dirs.dirs` over 64 KiB is read up to the last complete line within 64 KiB, so a documents folder set
    /// near its top is still used.
    #[test]
    fn an_oversized_user_dirs_file_keeps_complete_lines_within_the_limit() {
        let base = std::env::temp_dir().join(format!("vc-user-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        assert_eq!(super::read_small(&base), None);
        let file = base.join("user-dirs.dirs");
        let line = "XDG_DOCUMENTS_DIR=\"$HOME/Documenti\"\n";
        std::fs::write(&file, line).unwrap();
        assert_eq!(super::read_small(&file).as_deref(), Some(line));
        std::fs::write(&file, format!("{line}{}", "#".repeat(64 * 1024))).unwrap();
        let text = super::read_small(&file).unwrap();
        assert_eq!(text, line);
        assert_eq!(super::xdg_documents(&text, Path::new("/home/david")), Some(PathBuf::from("/home/david/Documenti")));
        let _ = std::fs::remove_dir_all(&base);
    }
}
