//! Saving, exporting and opening documents in the script object model: `Document.saveAs`,
//! `Document.exportFile`, `Document.fullName`, `Document.path`, `Document.saved`,
//! `Document.close`, `app.open` and `app.userInteractionLevel`, with the option classes the
//! help pages <https://ai-scripting.docsforadobe.dev/jsobjref/Document/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Application/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/IllustratorSaveOptions/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/EPSSaveOptions/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/PDFSaveOptions/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/ExportOptionsPNG24/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/ExportOptionsJPEG/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/ExportOptionsSVG/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/ExportOptionsAutoCAD/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/PDFFileOptions/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/OpenOptionsAutoCAD/> describe.
//!
//! Each method runs a command (`file.saveAs`, `document.export`, `document.open`) inside the run's
//! transaction and writes command warnings to the run's console.
//! The file is a `File` object, and the method reads and writes only where that
//! `File` may ([`super::super::files`]): the path is checked before the command runs, and the
//! command's own reads and writes leave out the files of the open documents that `vc.run`'s
//! commands may use.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - `saveAs` without options selects the format from the script's file name before resolving
//!   symbolic links. A name without a recognized extension uses the document's current format.
//!   Without options, `saveAs` to a `.ai`, `.eps` or `.pdf` path and
//!   `exportFile` as PNG24, JPEG or SVG use the defaults a new options object of that class holds.
//!   `exportFile` adds the format's extension unless the name already ends
//!   with it (`.png`, `.jpg` or `.jpeg`, `.gif`, `.tif` or `.tiff`, `.svg`, `.svgz`), and writes
//!   one file: the active artboard with `artBoardClipping`, otherwise the bounds of the visible art.
//!   An SVG export writes a compressed file when `compressed` is true, which adds `.svgz`, and
//!   when the name ends with `.svgz`.
//!   An SVG with `embedRasterImages` false also writes the document's embedded images beside it,
//!   and when one of those files may not be written, none of them is.
//! - `ExportType.AUTOCAD` is the same value as `ExportType.AutoCAD`. An AutoCAD export writes DWG
//!   (`.dwg`) with `AutoCADExportFileFormat.DWG`, the default, and DXF (`.dxf`) with
//!   `AutoCADExportFileFormat.DXF`. A DWG is written as version 2000 or later: `AutoCADRelease13`
//!   and `AutoCADRelease14` with DWG throw an error that names `AutoCADRelease15`. An option an `ExportOptionsAutoCAD` object leaves out takes the default its help page
//!   gives; `colors`, `rasterFormat`, `unit` and `unitScaleRatio`, which have none there, default to
//!   true colors, PNG, millimeters and 100. `unitScaleRatio` is a percentage: at 100 one `unit` is
//!   one drawing unit. It is at least 0.0001 and at most 1000.
//! - An option the classes here map is applied; a listed option that is not mapped is accepted at
//!   the default its help page gives and throws an error that says it is not available yet at any
//!   other value; a property the help pages do not list throws an error that names it, unless it is
//!   `undefined`. With `pDFPreset` named, a `PDFSaveOptions` option still at a new object's default
//!   keeps the preset's value. A `pDFPreset` in square brackets names the built-in preset of the
//!   name inside them; the default preset's name and `[PDF/X-4:2008]` name VectorCraft Default and
//!   PDF/X-4:2010.
//! - `artboardRange` is a string, or a number read as `String(number)`. With
//!   `saveMultipleArtboards` true, a `.ai` save also writes each artboard of the range (all when it
//!   is empty) to a file of its own, `<name>-<artboard name>.ai`. An EPS save of a range of two or
//!   more artboards writes the file at the path and `<name>_<artboard name>.eps` for each of them, and an EPS
//!   save of one artboard writes only the file at the path, holding that artboard. Without
//!   `saveMultipleArtboards` the range is not used, but a value that is not written as a range of
//!   artboard numbers throws.
//! - `Document.path` is a `Folder` for the folder of the document's file. A file saved or opened
//!   under a relative path is in the process's working folder. A document that has no file has a `fullName` of a `File` for its name in `Folder.current` and a `path` of `""`.
//!   `fullName` and `path` of a document whose file the automation read roots do not allow throw
//!   `Script file access denied`. Changing `Document.saved` runs `document.setSaved`.
//!   Assigning its current value runs no command.
//! - `Document.close` with unsaved changes closes without them with
//!   `SaveOptions.DONOTSAVECHANGES`, and saves them to the document's file first with
//!   `SaveOptions.SAVECHANGES`, which throws for a document that has no file (a converted or
//!   recovered one included). `SaveOptions.PROMPTTOSAVECHANGES`, the default, throws, since a
//!   script cannot show the prompt.
//! - `app.open(file, documentColorSpace?, options?)` takes `options` as a `PDFFileOptions` record:
//!   an object with `pageToOpen` and `pDFCropToBox`, used for that call only. Any other property
//!   but `typename` and `parent` throws the same error, unless it is `undefined`.
//!   Page and crop options require PDF content, including PDF-compatible `.ai` and `.ait` files.
//!   An `OpenOptionsAutoCAD` object selects the built-in DXF or DWG reader and maps the drawing
//!   through the same import options as the desktop dialog. Its unit ratio is drawing units per
//!   chosen unit, and ScaleByValue applies its percentage after that unit mapping.
//!   Built-in file reads by script commands reject files over 8 MiB and cap the read at 8 MiB plus one byte.
//! - Optional arguments use defaults when omitted or `undefined`; explicit `null` throws a type error.
//! - Each method sends command warnings to the Script Console with its name as the prefix.
//! - `app.userInteractionLevel` starts at `UserInteractionLevel.DISPLAYALERTS` in each run. The
//!   commands a script runs never show a dialog, so the level does not change what they do, and it
//!   never allows a file the script's grants do not.

use std::cell::Cell;
use std::rc::Rc;

use serde_json::{Map, Value, json};
use vectorcraft_js::{Data, HostClass, HostError, HostFunction};

pub(super) mod screens;

pub(super) use vectorcraft_script::dom::save_options::{ALIASES, ENUMS, file_path, refused};
use vectorcraft_script::dom::save_options::{
    AUTOCAD, AUTOCAD_OPEN, ExportKind, JPEG, PNG24, SAVE_CLASSES, SVG, artboard_files, autocad_open_params, export_kind, fresh, member,
    not_an_option, options_params, typename, whole_in, with_starts,
};

use super::{
    Answer, Described, Host, Link, MAX_TEXT_BYTES, NO_ACTIVE_DOCUMENT, arg, boolean, class, command, current, doc_ref, get, given, method, named,
    on_doc, property, returns, text, this_doc, typed, whole,
};

/// What the run keeps for these members: whether `userInteractionLevel` is `DONTDISPLAYALERTS`.
#[derive(Default)]
pub(in crate::script) struct State {
    quiet: Cell<bool>,
}

const DISPLAY: &str = "UserInteractionLevel.DISPLAYALERTS";
const QUIET: &str = "UserInteractionLevel.DONTDISPLAYALERTS";

/// Runs `f` with the commands' reads and writes held to the script's own grants
/// ([`super::super::files::Disk::exact`]).
pub(super) fn exactly<T>(h: &Host, f: impl FnOnce() -> Result<T, HostError>) -> Result<T, HostError> {
    h.disk.borrow_mut().exact = true;
    let r = f();
    h.disk.borrow_mut().exact = false;
    r
}

/// Writes each warning in a command's answer `result` to the console after `method`'s name.
pub(super) fn command_warnings(h: &Host, method: &str, result: &Data) {
    if let Data::Object(items) = result {
        for (key, value) in items {
            let warnings: &[Data] = match (key.as_str(), value) {
                ("warning", Data::String(_)) => std::slice::from_ref(value),
                ("warnings", Data::Array(warnings)) => warnings,
                _ => continue,
            };
            for warning in warnings {
                if let Data::String(warning) = warning {
                    super::super::each_line(&format!("{method}: {warning}"), |line, cut| h.line(super::super::console::Entry::Log(line), cut));
                }
            }
        }
    }
}

/// Runs command `id` with `p` and writes each warning it gives to the console after `method`'s
/// name, as `app.documents.addDocument` does: what a save or an export leaves out of its file, or
/// a linked image an open could not read. → the command's answer.
fn warned(h: &Host, method: &str, id: &str, p: &Value) -> Answer {
    let (answer, value) = super::super::command_value(h, id, p)?;
    for w in value.get("warnings").and_then(Value::as_array).into_iter().flatten().take(super::MAX_LISTED).filter_map(Value::as_str) {
        super::super::each_line(&format!("{method}: {w}"), |line, cut| h.line(super::super::console::Entry::Log(line), cut));
    }
    Ok(answer)
}

/// The path to give a command for the real path `real`, or an error when it is not valid UTF-8.
pub(super) fn plain(real: std::path::PathBuf) -> std::result::Result<String, HostError> {
    crate::cmd::findfiles::plain(real).into_os_string().into_string().map_err(|_| HostError::Error("Script file path is not valid UTF-8".into()))
}

/// The built-in preset names scripts use that VectorCraft's built-in presets name otherwise, and the
/// preset each one names here (`Default` is VectorCraft's default preset, as
/// [`vectorcraft_pdf::builtin_preset`] reads it).
const PRESET_ALIASES: &[(&str, &str)] = &[
    ("Illustrator Default", "Default"), // brand-ok: the preset name scripts use
    ("PDF/X-4:2008", "PDF/X-4:2010"),
];

/// A `pDFPreset` in square brackets (`[Smallest File Size]`) names the built-in preset of the name
/// inside the brackets, or the one [`PRESET_ALIASES`] gives for it. A preset the name already
/// names, a saved preset called `[Name]` included, is left as it is, and any other name is left for
/// the save to refuse.
fn builtin_preset_name(h: &Host, q: &mut Map<String, Value>) {
    let Some(name) = q.get("preset").and_then(Value::as_str) else { return };
    let s = h.session.borrow();
    if crate::cmd::fileio::pdf::find_preset(name, &s.prefs.pdf_presets).is_some() {
        return;
    }
    let Some(inside) = name.trim().strip_prefix('[').and_then(|n| n.strip_suffix(']')) else { return };
    let inside = PRESET_ALIASES.iter().find(|(alias, _)| alias.eq_ignore_ascii_case(inside.trim())).map_or(inside, |(_, to)| to);
    let Some(builtin) = vectorcraft_pdf::builtin_preset(inside, vectorcraft_pdf::APP) else { return };
    q.insert("preset".into(), json!(builtin.name));
}

/// `document.saveAs(file, options?)`: `file.saveAs` on the document, in the format the options'
/// class names (`ai`, `eps`, `pdf`), or without options in the format of the path's extension.
fn doc_save_as(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let path = file_path(arg(a, 1), "saveAs")?;
    let mut p = Map::new();
    let given_options = given(arg(a, 2));
    // Without options, a path ending in `.ai`, `.eps` or `.pdf` takes the defaults a new options
    // object of that format's class holds.
    let named_format = save_format_for_name(path, cfg!(windows)).map(|f| f.id);
    let by_extension = SAVE_CLASSES.iter().find(|(_, f)| Some(*f) == named_format).map(|(c, _)| fresh(c));
    if let Some(o) = given_options.or(by_extension.as_ref()) {
        let name = typename(o);
        let Some((class, format)) = SAVE_CLASSES.iter().find(|(c, _)| Some(c.name) == name) else {
            return Err(HostError::Type("saveAs options must be IllustratorSaveOptions, EPSSaveOptions or PDFSaveOptions".into()));
        };
        let mut q = options_params(class, o)?;
        if *format == "pdf" {
            builtin_preset_name(h, &mut q);
        } else {
            artboard_files(format, &mut q)?;
        }
        p.insert("format".into(), json!(format));
        if *format == "ai" {
            p.extend(q);
        } else if !q.is_empty() {
            p.insert("options".into(), Value::Object(q));
        }
    }
    // Without options, the format of the file name as the platform reads it (on Windows, without
    // trailing dots and spaces), else the document's own.
    if !p.contains_key("format") {
        let format = named_format.unwrap_or_else(|| super::with_doc(h, doc, |_, st| st.format));
        p.insert("format".into(), json!(format));
    }
    let real = h.disk.borrow().save_target(path).map_err(|m| refused(m, path))?;
    p.insert("path".into(), json!(plain(real)?));
    exactly(h, || on_doc(h, doc.uid, false, |h| warned(h, "Document.saveAs", "file.saveAs", &Value::Object(p))))?;
    Ok(Data::Undefined)
}

fn save_format_for_name(path: &str, windows: bool) -> Option<&'static crate::cmd::fileio::Format> {
    let name = filename_for_suffix(path, windows);
    // A name that is only a dot and an extension, such as `.pdf`, picks its format only for the
    // `.ai`, `.eps` and `.pdf` options classes; any other name takes the usual extension rule.
    match name.rsplit_once('.') {
        Some(("", extension)) if SAVE_CLASSES.iter().any(|(_, f)| extension.eq_ignore_ascii_case(f)) => {
            crate::cmd::fileio::format_for_name(&format!("x.{extension}"))
        }
        _ => crate::cmd::fileio::format_for_name(name),
    }
}

pub(crate) fn filename_for_suffix(path: &str, windows: bool) -> &str {
    let name = if windows { path.rsplit(['/', '\\']).next() } else { path.rsplit('/').next() }.unwrap_or(path);
    if windows { name.trim_end_matches(['.', ' ']) } else { name }
}

pub(crate) fn with_extension(path: &str, extensions: &[&str], windows: bool) -> String {
    let name = filename_for_suffix(path, windows).to_lowercase();
    match extensions.first() {
        Some(first) if !extensions.iter().any(|e| name.ends_with(&format!(".{e}"))) => format!("{path}.{first}"),
        _ => path.to_string(),
    }
}

/// `document.exportFile(file, exportType, options?)`: `document.export` of one file, which leaves
/// the document's path as it is.
fn doc_export_file(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let path = file_path(arg(a, 1), "exportFile")?;
    let kind = export_kind(arg(a, 2))?;
    // Without options, an export takes the defaults a new options object of its class holds.
    let mut p = match given(arg(a, 3)) {
        None => match kind.options {
            Some(class) => options_params(class, &fresh(class))?,
            None => Map::new(),
        },
        Some(o) => match kind.options {
            // An AutoCAD option left out takes its help page's default, not the DXF writer's.
            Some(class) if class.name == AUTOCAD.name => options_params(class, &with_starts(class, o))?,
            Some(class) => options_params(class, o)?,
            None if matches!(o, Data::Null) => return Err(HostError::Type("the options must be an object".into())),
            None => return Err(HostError::Error(format!("options for {} are not available yet", kind.format))),
        },
    };
    // `AutoCADExportFileFormat.DWG` writes the same drawing as a DWG file.
    let kind = match p.remove("_dwg") {
        Some(Value::Bool(true)) => ExportKind { format: "dwg", extensions: &["dwg"], options: kind.options },
        _ => kind,
    };
    if kind.format == "dwg" && matches!(p.get("version").and_then(Value::as_str), Some("R13" | "R14")) {
        return Err(HostError::Error("AutoCADExportFileFormat.DWG needs AutoCADRelease15 or a later version".into()));
    }
    // A DXF or DWG version before 2004 holds no true color: with `colors` left out it takes 256
    // indexed colors, and `AutoCADColors.TrueColors` with it throws.
    if matches!(kind.format, "dxf" | "dwg") && matches!(p.get("version").and_then(Value::as_str), Some("R13" | "R14" | "2000")) {
        match p.get("colors") {
            None => {
                p.insert("colors".into(), json!(256));
            }
            Some(c) if c.as_str() == Some("true") => {
                return Err(HostError::Error("AutoCADColors.TrueColors needs AutoCADRelease18 or a later version".into()));
            }
            Some(_) => {}
        }
    }
    // An SVG export to a name that ends with `.svgz` writes a compressed file, whatever `compressed` holds.
    let svgz_name = path.rsplit(['/', '\\']).next().is_some_and(|n| n.to_lowercase().ends_with(".svgz"));
    let svgz = p.remove("_svgz").and_then(|v| v.as_bool()).unwrap_or(false) || (kind.format == "svg" && svgz_name);
    let clip = p.remove("_clip").and_then(|v| v.as_bool()).unwrap_or(false);
    let (hs, vs) = (p.remove("_h").and_then(|v| v.as_f64()).unwrap_or(100.0), p.remove("_v").and_then(|v| v.as_f64()).unwrap_or(100.0));
    if (hs - vs).abs() > 1e-9 {
        return Err(HostError::Error("different horizontalScale and verticalScale are not available yet".into()));
    }
    // A raster file has one pixel per point at 100%, whatever the document's raster effects resolution.
    // A DXF's or DWG's `scale` is its drawing units per unit, from `unitScaleRatio` divided by 100.
    if !matches!(kind.format, "svg" | "dxf" | "dwg") {
        p.insert("scale".into(), json!(hs / 100.0));
    }
    let format = if svgz { "svgz" } else { kind.format };
    p.insert("format".into(), json!(format));
    if kind.format == "svg" {
        p.insert("useArtboards".into(), json!(false));
    } else if clip {
        let artboard = super::with_doc(h, doc, |_, st| super::active_artboard(st));
        p.insert("artboard".into(), json!(artboard));
    } else {
        p.insert("useArtboards".into(), json!(false));
    }
    let named = with_extension(path, if svgz { &["svgz"] } else { kind.extensions }, cfg!(windows));
    let real = h.disk.borrow().save_target(&named).map_err(|m| refused(m, &named))?;
    p.insert("path".into(), json!(plain(real)?));
    exactly(h, || on_doc(h, doc.uid, false, |h| warned(h, "Document.exportFile", "document.export", &Value::Object(p))))?;
    Ok(Data::Undefined)
}

/// `app.open(file, documentColorSpace?, options?)`: `document.open` of the file, which becomes
/// the active document. → the document.
fn app_open(h: &Host, a: &[Data]) -> Answer {
    let path = file_path(arg(a, 1), "open")?;
    let mut p = Map::new();
    if let Some(d) = given(arg(a, 2)) {
        let mode = if member(d, "DocumentColorSpace", &["CMYK", "RGB"], "documentColorSpace")? == "RGB" { "rgb" } else { "cmyk" };
        p.insert("colorMode".into(), json!(mode));
    }
    if let Some(o) = given(arg(a, 3)).filter(|o| typename(o) == Some(AUTOCAD_OPEN.name)) {
        p.insert("dxf".into(), autocad_open_params(o)?);
    } else if let Some(o) = given(arg(a, 3)) {
        let Data::Object(items) = o else {
            return Err(HostError::Type("open's options must be a PDFFileOptions record or OpenOptionsAutoCAD object".into()));
        };
        if typename(o).is_some_and(|t| t != "PDFFileOptions") {
            return Err(HostError::Type("open's options must be a PDFFileOptions record or OpenOptionsAutoCAD object".into()));
        }
        for (k, v) in items {
            if matches!(v, Data::Undefined) {
                continue;
            }
            match k.as_str() {
                "pageToOpen" => {
                    p.insert("page".into(), json!(whole_in(v, "PDFFileOptions.pageToOpen", 1, 1_000_000)?));
                }
                "pDFCropToBox" => {
                    let boxes = ["PDFARTBOX", "PDFBLEEDBOX", "PDFBOUNDINGBOX", "PDFCROPBOX", "PDFMEDIABOX", "PDFTRIMBOX"];
                    let crop = match member(v, "PDFBoxType", &boxes, "PDFFileOptions.pDFCropToBox")? {
                        "PDFARTBOX" => "art",
                        "PDFBLEEDBOX" => "bleed",
                        "PDFBOUNDINGBOX" => "bounding",
                        "PDFCROPBOX" => "crop",
                        "PDFMEDIABOX" => "media",
                        _ => "trim",
                    };
                    p.insert("cropTo".into(), json!(crop));
                }
                // The read-only members the help page lists.
                "typename" | "parent" => {}
                _ => return Err(not_an_option("PDFFileOptions", k)),
            }
        }
    }
    if p.contains_key("cropTo") {
        p.insert("editingData".into(), json!(false));
    }
    // The command opens the given path; a real path that is not valid UTF-8 is still refused.
    let real = h.disk.borrow().open_target(path).map_err(|m| refused(m, path))?;
    // The document's size is read before any of it is; a placed image keeps its own limit and message.
    if std::fs::metadata(&real).is_ok_and(|m| m.len() > super::super::files::MAX_OPEN_BYTES) {
        return Err(refused(super::super::files::OPEN_TOO_LARGE, path));
    }
    plain(real)?;
    p.insert("path".into(), json!(plain(std::path::PathBuf::from(path))?));
    let r = crate::cmd::fileio::with_read_limit(super::super::files::MAX_OPEN_BYTES as usize, || {
        exactly(h, || warned(h, "app.open", "document.open", &Value::Object(p)))
    })
    .map_err(|e| match e {
        HostError::Error(message) if message == crate::cmd::fileio::READ_TOO_LARGE => refused(super::super::files::OPEN_TOO_LARGE, path),
        e => e,
    })?;
    let index = match &r {
        Data::Object(items) => items.iter().find_map(|(k, v)| match (k.as_str(), v) {
            ("index", Data::Number(n)) => whole(*n).and_then(|i| usize::try_from(i).ok()),
            _ => None,
        }),
        _ => None,
    };
    let s = h.session.borrow();
    let st = index.and_then(|i| s.documents().get(i)).or_else(|| s.active()).ok_or_else(|| HostError::Error(NO_ACTIVE_DOCUMENT.into()))?;
    Ok(doc_ref(h, st.uid))
}

/// The document's file, `None` for a document that has none, or `Script file access denied` with
/// the document's name when the automation read roots do not allow the file to be named
/// ([`crate::file_access::check_read`]), as `app.getIsFileOpen` reads them.
fn shown_file(st: &crate::DocState) -> std::result::Result<Option<String>, HostError> {
    let path = st.path.as_deref().map(absolute_file).transpose()?;
    match path.as_deref() {
        Some(p) if crate::file_access::check_read(p).is_err() => {
            Err(HostError::Error(format!("{}: {}", super::super::files::ACCESS_DENIED, st.title())))
        }
        _ => Ok(path),
    }
}

fn absolute_file(path: &str) -> std::result::Result<String, HostError> {
    let path = std::path::Path::new(path);
    if path.is_absolute() {
        Ok(path.to_string_lossy().into_owned())
    } else {
        let cwd = std::env::current_dir().map_err(|e| HostError::Error(e.to_string()))?;
        Ok(cwd.join(path).to_string_lossy().into_owned())
    }
}

/// `document.fullName`: a `File` for the document's file, or, for a document that has none, a
/// `File` for its name in `Folder.current`.
fn doc_full_name(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    super::with_doc(h, doc, |_, st| {
        Ok(match shown_file(st)? {
            Some(p) => vectorcraft_js::file_ref(&p),
            None => vectorcraft_js::file_ref(&st.title()),
        })
    })
}

/// `document.path`: a `Folder` for the folder of the document's file, or an empty string for a
/// document that has none.
fn doc_path(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let folder = super::with_doc(h, doc, |_, st| {
        Ok(shown_file(st)?.and_then(|p| {
            let parent = std::path::Path::new(&p).parent()?.to_string_lossy().into_owned();
            (!parent.is_empty()).then_some(parent)
        }))
    })?;
    Ok(folder.map_or_else(|| text(""), |f| vectorcraft_js::folder_ref(&f)))
}

/// `document.saved`: whether the document has no changes since it was opened or last saved.
fn doc_saved(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    Ok(Data::Bool(super::with_doc(h, doc, |_, st| !st.is_dirty())))
}

/// `document.saved = value`: `document.setSaved`, which records the document as saved or as having
/// unsaved changes without saving it.
fn doc_set_saved(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let saved = boolean(arg(a, 1), "Document.saved")?;
    if saved == super::with_doc(h, doc, |_, st| !st.is_dirty()) {
        return Ok(Data::Undefined);
    }
    command(h, "document.setSaved", &json!({"index": doc.index, "saved": saved}))?;
    Ok(Data::Undefined)
}

/// The error `close` gives for a document with unsaved changes with
/// `SaveOptions.PROMPTTOSAVECHANGES`.
const UNSAVED_CHANGES: &str =
    "the document has unsaved changes: save them first, or close with SaveOptions.SAVECHANGES or SaveOptions.DONOTSAVECHANGES";

/// The error `close(SaveOptions.SAVECHANGES)` gives for a document with unsaved changes that has
/// no file to save to.
const NO_FILE_TO_SAVE: &str =
    "the document has unsaved changes and no file to save them to: save it with saveAs first, or close with SaveOptions.DONOTSAVECHANGES";

/// The error `close(SaveOptions.SAVECHANGES)` gives for a document with unsaved changes whose
/// save would keep only some of its artboards.
const SAVES_SOME_ARTBOARDS: &str =
    "the save would keep only some of its artboards: save it with saveAs first, or close with SaveOptions.DONOTSAVECHANGES";

/// Whether the file that saving `st` with its remembered options writes would omit artboards. A
/// PDF with `useArtboards: false` holds one page of the art's bounds. A native file holds every
/// artboard, and its `range` names only the separate files of `separateArtboards`. A `.ai` file
/// other than a legacy version 7 one with `separateArtboards` holds every artboard too. An EPS
/// file embeds the whole document in its main file, so its `artboardRange` never omits an artboard
/// from what reopens.
fn picks_artboards(st: &crate::doc_state::DocState) -> bool {
    if matches!(st.format, "eps" | "vectorcraft" | "template") {
        return false;
    }
    let options = Value::Object(crate::cmd::fileio::remembered_save_options(st));
    let doc = st.confirmed_doc();
    let svg = matches!(st.format, "svg" | "svgz");
    if svg && crate::cmd::fileio::svg_lost_artboards_warning(doc, &options, st.format).is_some() {
        return true;
    }
    if st.format == "pdf" && options.get("useArtboards") == Some(&Value::Bool(false)) {
        return true;
    }
    let legacy = crate::cmd::fileio::saves_legacy_ai(st.format, &options);
    if matches!(st.format, "ai" | "ait") && options.get("separateArtboards") == Some(&Value::Bool(true)) && !legacy {
        return false;
    }
    let count = doc.artboards.len();
    // A `.ai` file other than a legacy one saves with `range` "all" (a `range` that isn't text is
    // left for the save to refuse).
    let modern_ai = matches!(st.format, "ai" | "ait") && !legacy;
    let mut effective = options.clone();
    if let (true, Value::Object(o)) = (modern_ai, &mut effective)
        && o.get("range").is_none_or(|r| r.is_string() || r.is_null())
    {
        o.insert("range".into(), json!("all"));
    }
    let resolved = serde_json::from_value::<crate::cmd::fileio::ArtboardPick>(effective).map_err(|e| e.to_string()).and_then(|p| p.resolve(count));
    // Such a `.ai` file, and an SVG file that carries the native document, keep every artboard;
    // a pick the save refuses still refuses (an SVG save with `useArtboards: false` reads no pick).
    if modern_ai {
        return resolved.is_err();
    }
    if svg && crate::cmd::fileio::svg_preserves_editing(doc, &options) {
        return options.get("useArtboards") != Some(&Value::Bool(false)) && resolved.is_err();
    }
    match resolved {
        Ok(None) => false,
        Ok(Some(indices)) => (0..count).any(|i| !indices.contains(&i)),
        Err(_) => true,
    }
}

/// `document.close(saveOptions?)`: `file.close` of the document. A document without unsaved
/// changes closes with any `SaveOptions`. With unsaved changes, `SaveOptions.DONOTSAVECHANGES`
/// closes it without them; `SaveOptions.SAVECHANGES` saves them to the document's file with
/// `file.saveAs` in the format the document was last saved in, after the write-access check `saveAs` makes of
/// the path, and then closes it, and throws [`NO_FILE_TO_SAVE`]
/// for a document that has no file, a converted or recovered one included, and
/// [`SAVES_SOME_ARTBOARDS`] before writing when the save would omit artboards; and
/// `SaveOptions.PROMPTTOSAVECHANGES`, the default, throws [`UNSAVED_CHANGES`], since a script
/// cannot show the prompt.
fn doc_close(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let how = match given(arg(a, 1)) {
        Some(d) => member(d, "SaveOptions", &["DONOTSAVECHANGES", "PROMPTTOSAVECHANGES", "SAVECHANGES"], "saveOptions")?,
        None => "PROMPTTOSAVECHANGES",
    };
    let (dirty, file, format, picked) =
        super::with_doc(h, doc, |_, st| (st.is_dirty(), st.path.clone().filter(|_| !st.converted && !st.recovered), st.format, picks_artboards(st)));
    if dirty {
        match how {
            "DONOTSAVECHANGES" => {}
            "SAVECHANGES" => {
                let path = absolute_file(&file.ok_or_else(|| HostError::Error(NO_FILE_TO_SAVE.into()))?)?;
                if picked {
                    return Err(HostError::Error(SAVES_SOME_ARTBOARDS.into()));
                }
                // A refusal names the document, as `fullName` does when the read roots hide its file.
                let name = super::with_doc(h, doc, |_, st| st.title());
                let real = h.disk.borrow().save_target(&path).map_err(|m| refused(m, &name))?;
                let p = json!({"path": plain(real)?, "format": format});
                exactly(h, || on_doc(h, doc.uid, false, |h| warned(h, "Document.close", "file.saveAs", &p)))?;
            }
            _ => return Err(HostError::Error(UNSAVED_CHANGES.into())),
        }
    }
    command(h, "file.close", &json!({"index": doc.index}))?;
    Ok(Data::Undefined)
}

fn app_interaction(h: &Host, _: &[Data]) -> Answer {
    Ok(text(if h.dom.save_options.quiet.get() { QUIET } else { DISPLAY }))
}

fn app_set_interaction(h: &Host, a: &[Data]) -> Answer {
    let quiet = member(arg(a, 1), "UserInteractionLevel", &["DISPLAYALERTS", "DONTDISPLAYALERTS"], "userInteractionLevel")? == "DONTDISPLAYALERTS";
    h.dom.save_options.quiet.set(quiet);
    Ok(Data::Undefined)
}

/// The members these add to `Application`.
pub(super) fn application_members(l: &Link) -> Vec<Described> {
    named(vec![
        ("open", method(l, app_open), returns("Document", &[("file", "File"), ("documentColorSpace", "DocumentColorSpace"), ("options", "*")])),
        ("userInteractionLevel", property(l, app_interaction, app_set_interaction), typed("UserInteractionLevel")),
    ])
}

/// The members these add to `Document`.
pub(super) fn document_members(l: &Link) -> Vec<Described> {
    named(vec![
        ("saveAs", method(l, doc_save_as), returns("undefined", &[("saveIn", "File"), ("options", "*")])),
        ("exportFile", method(l, doc_export_file), returns("undefined", &[("exportFile", "File"), ("exportFormat", "ExportType"), ("options", "*")])),
        ("fullName", get(l, doc_full_name), typed("File")),
        ("path", get(l, doc_path), typed("Folder|string")),
        ("saved", property(l, doc_saved, doc_set_saved), typed("boolean")),
        ("close", method(l, doc_close), returns("undefined", &[("saveOptions", "SaveOptions")])),
    ])
    .into_iter()
    .chain(screens::document_members(l))
    .collect()
}

/// The option classes: each `new Name()` gives a record with its `typename` and the defaults its
/// help page gives for the options mapped here.
pub(super) fn classes(link: &Link) -> Vec<HostClass> {
    let all = SAVE_CLASSES.iter().map(|(c, _)| c).chain([&PNG24, &JPEG, &SVG, &AUTOCAD, &AUTOCAD_OPEN]);
    all.map(|c| {
        let l = link.clone();
        let f: HostFunction = Rc::new(move |_: Vec<Data>| {
            current(&l)?.charge_call(64)?;
            Ok(fresh(c))
        });
        HostClass { construct: Some(f), ..class(c.name, None, Vec::new(), None) }
    })
    .chain(screens::classes(&link.run))
    .collect()
}

#[cfg(test)]
mod save_format_tests {
    use super::save_format_for_name;

    #[test]
    fn save_as_selects_the_format_from_windows_filename_aliases() {
        for extension in ["svg", "svgz", "ai", "eps", "pdf"] {
            for suffix in [".", " ", ". .  ", "..."] {
                for prefix in ["", "/exports/", "C:\\exports\\"] {
                    let name = format!("{prefix}drawing.{}{suffix}", extension.to_ascii_uppercase());
                    assert_eq!(save_format_for_name(&name, true).map(|f| f.id), Some(extension), "{name}");
                    assert!(save_format_for_name(&name, false).is_none(), "{name}");
                }
            }
        }
        for name in ["drawing", "drawing. . ", "drawing.svg\t", "drawing.svg\u{a0}", "folder.svg/drawing", "folder.svg\\drawing"] {
            assert!(save_format_for_name(name, true).is_none(), "{name}");
        }
        // Production passes `cfg!(windows)`; a Windows host still splits this name at the backslash.
        #[cfg(unix)]
        assert_eq!(save_format_for_name("proof\\.svg", false).map(|f| f.id), Some("svg"));
        #[cfg(windows)]
        assert!(save_format_for_name("proof\\.svg", false).is_none());
        for windows in [false, true] {
            assert_eq!(save_format_for_name(".pdf", windows).map(|f| f.id), Some("pdf"));
            assert!(save_format_for_name(".svg", windows).is_none());
            assert!(save_format_for_name("/exports/.png", windows).is_none());
            assert_eq!(save_format_for_name("/exports/.eps", windows).map(|f| f.id), Some("eps"));
            assert_eq!(save_format_for_name("drawing.svg", windows).map(|f| f.id), Some("svg"));
            assert_eq!(save_format_for_name("drawing.svgz", windows).map(|f| f.id), Some("svgz"));
        }
    }
}
