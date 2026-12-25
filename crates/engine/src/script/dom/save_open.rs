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
use vectorcraft_doc::Unit;
use vectorcraft_js::{Data, HostClass, HostError, HostFunction};

pub(super) mod screens;

use super::{
    Answer, Described, Host, Link, MAX_TEXT_BYTES, NO_ACTIVE_DOCUMENT, arg, boolean, class, command, current, doc_ref, get, given, method, named,
    num, on_doc, property, returns, text, this_doc, typed, whole,
};

/// The most a scale factor of an export takes, in percent.
pub const MAX_SCALE_PERCENT: f64 = 776.19;
/// The least a scale factor of a raster export takes, in percent: `document.export` writes at least
/// 0.01 pixels per point.
pub const MIN_SCALE_PERCENT: f64 = 1.0;

/// What the run keeps for these members: whether `userInteractionLevel` is `DONTDISPLAYALERTS`.
#[derive(Default)]
pub(in crate::script) struct State {
    quiet: Cell<bool>,
}

/// The enumerations these members use, as `dom`'s are made.
pub(super) const ENUMS: &[(&str, &[&str])] = &[
    ("ExportType", &["AutoCAD", "FLASH", "GIF", "JPEG", "PNG24", "PNG8", "SVG", "TIFF"]),
    ("AutoCADColors", &["Max8Colors", "Max16Colors", "Max256Colors", "TrueColors"]),
    (
        "AutoCADCompatibility",
        &["AutoCADRelease13", "AutoCADRelease18", "AutoCADRelease14", "AutoCADRelease21", "AutoCADRelease15", "AutoCADRelease24"],
    ),
    ("AutoCADExportFileFormat", &["DXF", "DWG"]),
    ("AutoCADExportOption", &["PreserveAppearance", "MaximizeEditability"]),
    ("AutoCADGlobalScaleOption", &["OriginalSize", "ScaleByValue", "FitArtboard"]),
    ("AutoCADRasterFormat", &["PNG", "JPEG"]),
    ("AutoCADUnit", &["Points", "Picas", "Inches", "Millimeters", "Centimeters", "Pixels"]),
    (
        "Compatibility",
        &[
            "ILLUSTRATOR8",
            "ILLUSTRATOR9",
            "ILLUSTRATOR10",
            "ILLUSTRATOR11",
            "ILLUSTRATOR12",
            "ILLUSTRATOR13",
            "ILLUSTRATOR14",
            "ILLUSTRATOR15",
            "ILLUSTRATOR16",
            "ILLUSTRATOR17",
            "ILLUSTRATOR19",
            "JAPANESEVERSION3",
        ],
    ),
    ("PDFCompatibility", &["ACROBAT4", "ACROBAT5", "ACROBAT6", "ACROBAT7", "ACROBAT8"]),
    ("PDFBoxType", &["PDFARTBOX", "PDFBLEEDBOX", "PDFBOUNDINGBOX", "PDFCROPBOX", "PDFMEDIABOX", "PDFTRIMBOX"]),
    ("EPSPreview", &["BWTIFF", "COLORTIFF", "TRANSPARENTCOLORTIFF", "None"]),
    ("EPSPostScriptLevelEnum", &["LEVEL2", "LEVEL3"]),
    ("PDFOverprint", &["DISCARDPDFOVERPRINT", "PRESERVEPDFOVERPRINT"]),
    ("UserInteractionLevel", &["DISPLAYALERTS", "DONTDISPLAYALERTS"]),
    ("SaveOptions", &["DONOTSAVECHANGES", "PROMPTTOSAVECHANGES", "SAVECHANGES"]),
    // The enumerations of the options that keep their defaults (`Default::Member`).
    ("OutputFlattening", &["PRESERVEAPPEARANCE", "PRESERVEPATHS"]),
    (
        "CompressionQuality",
        &[
            "AUTOMATICJPEG2000HIGH",
            "AUTOMATICJPEG2000LOSSLESS",
            "AUTOMATICJPEG2000LOW",
            "AUTOMATICJPEG2000MAXIMUM",
            "AUTOMATICJPEG2000MEDIUM",
            "AUTOMATICJPEG2000MINIMUM",
            "AUTOMATICJPEGHIGH",
            "AUTOMATICJPEGLOW",
            "AUTOMATICJPEGMAXIMUM",
            "AUTOMATICJPEGMEDIUM",
            "AUTOMATICJPEGMINIMUM",
            "JPEG2000HIGH",
            "JPEG2000LOSSLESS",
            "JPEG2000LOW",
            "JPEG2000MAXIMUM",
            "JPEG2000MEDIUM",
            "JPEG2000MINIMUM",
            "JPEGHIGH",
            "JPEGLOW",
            "JPEGMAXIMUM",
            "JPEGMEDIUM",
            "JPEGMINIMUM",
            "None",
            "ZIP4BIT",
            "ZIP8BIT",
        ],
    ),
    ("ColorConversion", &["COLORCONVERSIONREPURPOSE", "COLORCONVERSIONTODEST", "None"]),
    (
        "ColorDestination",
        &[
            "COLORDESTINATIONDOCCMYK",
            "COLORDESTINATIONDOCRGB",
            "COLORDESTINATIONPROFILE",
            "COLORDESTINATIONWORKINGCMYK",
            "COLORDESTINATIONWORKINGRGB",
            "None",
        ],
    ),
    ("ColorProfile", &["INCLUDEALLPROFILE", "INCLUDEDESTPROFILE", "INCLUDERGBPROFILE", "LEAVEPROFILEUNCHANGED", "None"]),
    ("DownsampleMethod", &["AVERAGEDOWNSAMPLE", "BICUBICDOWNSAMPLE", "NODOWNSAMPLE", "SUBSAMPLE"]),
    ("MonochromeCompression", &["CCIT3", "CCIT4", "MONOZIP", "None", "RUNLENGTH"]),
    ("PageMarksTypes", &["Japanese", "Roman"]),
    (
        "PDFChangesAllowedEnum",
        &[
            "CHANGE128ANYCHANGES",
            "CHANGE128COMMENTING",
            "CHANGE128EDITPAGE",
            "CHANGE128FILLFORM",
            "CHANGE128NONE",
            "CHANGE40ANYCHANGES",
            "CHANGE40COMMENTING",
            "CHANGE40NONE",
            "CHANGE40PAGELAYOUT",
        ],
    ),
    ("PDFPrintAllowedEnum", &["PRINT128HIGHRESOLUTION", "PRINT128LOWRESOLUTION", "PRINT128NONE", "PRINT40HIGHRESOLUTION", "PRINT40NONE"]),
    ("PDFTrimMarkWeight", &["TRIMMARKWEIGHT0125", "TRIMMARKWEIGHT025", "TRIMMARKWEIGHT05"]),
    ("PDFXStandard", &["PDFX1A2001", "PDFX1A2003", "PDFX32002", "PDFX32003", "PDFX42007", "PDFXNONE"]),
    ("SVGCSSPropertyLocation", &["ENTITIES", "PRESENTATIONATTRIBUTES", "STYLEATTRIBUTES", "STYLEELEMENTS"]),
    ("SVGDocumentEncoding", &["ASCII", "UTF16", "UTF8"]),
    ("SVGDTDVersion", &["SVG1_0", "SVG1_1", "SVGBASIC1_1", "SVGTINY1_1", "SVGTINY1_1PLUS", "SVGTINY1_2"]),
    ("SVGFontSubsetting", &["ALLGLYPHS", "COMMONENGLISH", "COMMONROMAN", "GLYPHSUSED", "GLYPHSUSEDPLUSENGLISH", "GLYPHSUSEDPLUSROMAN", "None"]),
    ("SVGFontType", &["CEFFONT", "OUTLINEFONT", "SVGFONT"]),
];

/// Other names of enumeration members: `(enumeration, name, member)` makes `enumeration.name` the
/// same value as `enumeration.member`.
pub(super) const ALIASES: &[(&str, &str, &str)] = &[("ExportType", "AUTOCAD", "AutoCAD")];

const DISPLAY: &str = "UserInteractionLevel.DISPLAYALERTS";
const QUIET: &str = "UserInteractionLevel.DONTDISPLAYALERTS";

/// The default a listed option that is not mapped keeps: a value equal to it is accepted.
#[derive(Clone, Copy)]
enum Default {
    Bool(bool),
    Num(f64),
    Text(&'static str),
    /// An enumerated value, by its enumeration and member (`("DownsampleMethod", "NODOWNSAMPLE")` for
    /// `DownsampleMethod.NODOWNSAMPLE`).
    Member(&'static str, &'static str),
    /// The help page gives no default: any value throws.
    Unset,
    /// White as an `RGBColor`: red, green and blue each 255 (its `typename`, when it has one,
    /// `RGBColor`).
    White,
}

impl Default {
    fn matches(self, d: &Data) -> bool {
        match (self, d) {
            (Default::Bool(a), Data::Bool(b)) => a == *b,
            (Default::Num(a), Data::Number(b)) => (a - b).abs() < 1e-9,
            (Default::Text(a), Data::String(b)) => a == b,
            (Default::Member(e, m), Data::String(b)) => b.split_once('.').is_some_and(|(be, bm)| be == e && bm == m),
            (Default::White, Data::Object(items)) => {
                let get = |k: &str| items.iter().find(|(name, _)| name == k).map(|(_, v)| v);
                get("typename").is_none_or(|t| matches!(t, Data::String(t) if t == "RGBColor"))
                    && ["red", "green", "blue"].iter().all(|k| matches!(get(k), Some(Data::Number(n)) if *n == 255.0))
            }
            _ => false,
        }
    }
}

/// A mapped option: from its name and value into the command's params, `Ok(false)` for a name it
/// does not map.
type Mapper = fn(&str, &Data, &mut Map<String, Value>) -> std::result::Result<bool, HostError>;

/// An option class: its name, its mapped options, its listed options that are not mapped, and the
/// defaults a new object starts with.
struct OptionClass {
    name: &'static str,
    map: Mapper,
    kept: &'static [(&'static str, Default)],
    starts: fn() -> Vec<(&'static str, Data)>,
}

fn not_available(class: &str, name: &str) -> HostError {
    HostError::Error(format!("{class}.{name} is not available yet"))
}

/// The error a property that the help page of `class` does not list throws.
fn not_an_option(class: &str, name: &str) -> HostError {
    HostError::Error(format!("{class} has no option {name}"))
}

fn whole_in(d: &Data, what: &str, lo: u64, hi: u64) -> std::result::Result<u64, HostError> {
    match d {
        Data::Number(n) => {
            whole(*n).filter(|n| (lo..=hi).contains(n)).ok_or_else(|| HostError::Range(format!("{what} must be a whole number from {lo} to {hi}")))
        }
        _ => Err(HostError::Type(format!("{what} must be a number"))),
    }
}

/// The member of `enumeration` that `d` names (`"Enumeration.MEMBER"`), one of `members`.
fn member<'a>(d: &'a Data, enumeration: &str, members: &[&str], what: &str) -> std::result::Result<&'a str, HostError> {
    let bad = || HostError::Type(format!("{what} must be a {enumeration} value"));
    let Data::String(s) = d else { return Err(bad()) };
    let m = s.strip_prefix(enumeration).and_then(|r| r.strip_prefix('.')).ok_or_else(bad)?;
    if members.contains(&m) { Ok(m) } else { Err(bad()) }
}

/// A `Compatibility` value as the `aiVersion` it is written with: the versions from 17 on are the
/// file VectorCraft writes (`None`), and 14, 15 and 16 are those `.ai` versions, which only `.ai`
/// files have; the others are not available.
fn compatibility(class: &str, d: &Data) -> std::result::Result<Option<&'static str>, HostError> {
    let all = ENUMS.iter().find(|(n, _)| *n == "Compatibility").map_or(&[][..], |(_, m)| *m);
    match member(d, "Compatibility", all, &format!("{class}.compatibility"))? {
        "ILLUSTRATOR17" | "ILLUSTRATOR19" => Ok(None),
        "ILLUSTRATOR14" if class == "IllustratorSaveOptions" => Ok(Some("14")),
        "ILLUSTRATOR15" if class == "IllustratorSaveOptions" => Ok(Some("15")),
        "ILLUSTRATOR16" if class == "IllustratorSaveOptions" => Ok(Some("16")),
        _ => Err(not_available(class, "compatibility")),
    }
}

/// An artboard range: a string, or a whole number from 1 read as `String(number)` reads it, given to
/// the command as `range` unless it is empty. Any other number throws.
fn range(d: &Data, what: &str, p: &mut Map<String, Value>) -> std::result::Result<(), HostError> {
    let s = match d {
        Data::String(s) => s.clone(),
        Data::Number(n) => {
            whole(*n).filter(|n| *n >= 1).ok_or_else(|| HostError::Range(format!("{what} must be a whole number from 1 or a range")))?;
            vectorcraft_js::number_to_string(*n)
        }
        _ => return Err(HostError::Type(format!("{what} must be a string or a number"))),
    };
    if s.len() > MAX_TEXT_BYTES {
        return Err(HostError::Range(format!("{what} is too long")));
    }
    if !s.trim().is_empty() {
        p.insert("range".into(), json!(s));
    }
    Ok(())
}

// ---- Save options ----

fn ai_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("IllustratorSaveOptions.{name}");
    match name {
        "compressed" => p.insert("compress".into(), json!(boolean(d, &what)?)),
        "pdfCompatible" => p.insert("pdfCompatible".into(), json!(boolean(d, &what)?)),
        "embedICCProfile" => p.insert("embedProfiles".into(), json!(boolean(d, &what)?)),
        "compatibility" => {
            // Named also for the default: a save without it repeats the version last saved.
            p.insert("aiVersion".into(), json!(compatibility("IllustratorSaveOptions", d)?.unwrap_or("pdf")))
        }
        "artboardRange" | "saveMultipleArtboards" => return artboards_map("IllustratorSaveOptions", name, d, p),
        _ => return Ok(false),
    };
    Ok(true)
}

/// `artboardRange` and `saveMultipleArtboards` of a `.ai` or EPS save, as `range` and
/// [`MULTIPLE`] until [`artboard_files`] reads them together.
fn artboards_map(class: &str, name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("{class}.{name}");
    if name == "artboardRange" {
        range(d, &what, p)?;
    } else {
        p.insert(MULTIPLE.into(), json!(boolean(d, &what)?));
    }
    Ok(true)
}

/// The key [`artboards_map`] keeps `saveMultipleArtboards` under.
const MULTIPLE: &str = "_multiple";

/// The params of a `.ai` (`format` `ai`) or EPS save for `saveMultipleArtboards` and
/// `artboardRange`: with `saveMultipleArtboards` true, the range (all when it is empty) goes to
/// `separateArtboards` of a `.ai` save or `useArtboards` of an EPS save, which write the artboards'
/// files; otherwise the range is not used, as the help pages say, but one that is not written as a
/// range ([`written_as_range`]) still throws.
fn artboard_files(format: &str, q: &mut Map<String, Value>) -> std::result::Result<(), HostError> {
    let multiple = q.remove(MULTIPLE).and_then(|v| v.as_bool()).unwrap_or(false);
    if !multiple {
        if let Some(Value::String(r)) = q.remove("range")
            && !r.trim().eq_ignore_ascii_case("all")
            && !written_as_range(&r)
        {
            return Err(HostError::Range(format!("artboardRange `{r}` is not a range of artboard numbers")));
        }
    } else if format == "ai" {
        q.insert("separateArtboards".into(), json!(true));
    } else {
        q.insert("useArtboards".into(), json!(true));
    }
    Ok(())
}

/// Whether `r` is written as an artboard range, whatever artboards a document has: one or more
/// parts separated by commas, each a number from 1, or two of them joined by `-` or `–` with either one left out
/// and the first no greater than the second.
fn written_as_range(r: &str) -> bool {
    // A number of digits alone, from 1; past `u64` it counts as the largest.
    let num = |t: &str| -> Option<Option<u64>> {
        let t = t.trim();
        if t.is_empty() {
            return Some(None);
        }
        let n = t.bytes().all(|b| b.is_ascii_digit()).then(|| t.parse::<u64>().unwrap_or(u64::MAX))?;
        (n >= 1).then_some(Some(n))
    };
    let mut parts = r.split(',').map(str::trim).filter(|p| !p.is_empty()).peekable();
    parts.peek().is_some()
        && parts.all(|part| match part.replace('\u{2013}', "-").split_once('-') {
            Some((a, b)) => match (num(a), num(b)) {
                (Some(Some(a)), Some(Some(b))) => a <= b,
                (Some(a), Some(b)) => a.is_some() || b.is_some(),
                _ => false,
            },
            None => matches!(num(part), Some(Some(_))),
        })
}

const AI_KEPT: &[(&str, Default)] = &[
    ("embedLinkedFiles", Default::Bool(false)),
    ("flattenOutput", Default::Member("OutputFlattening", "PRESERVEAPPEARANCE")),
    ("fontSubsetThreshold", Default::Num(100.0)),
];

fn ai_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("compatibility", text("Compatibility.ILLUSTRATOR19")),
        ("compressed", Data::Bool(true)),
        ("pdfCompatible", Data::Bool(true)),
        ("embedICCProfile", Data::Bool(false)),
    ]
}

fn eps_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("EPSSaveOptions.{name}");
    match name {
        "cmykPostScript" => {
            p.insert("cmykPostScript".into(), json!(boolean(d, &what)?));
        }
        "includeDocumentThumbnails" => {
            p.insert("thumbnails".into(), json!(boolean(d, &what)?));
        }
        "postScript" => {
            let level = if member(d, "EPSPostScriptLevelEnum", &["LEVEL2", "LEVEL3"], &what)? == "LEVEL2" { 2 } else { 3 };
            p.insert("level".into(), json!(level));
        }
        "preview" => {
            let (format, transparent) = match member(d, "EPSPreview", &["BWTIFF", "COLORTIFF", "TRANSPARENTCOLORTIFF", "None"], &what)? {
                "BWTIFF" => ("tiffBw", None),
                "COLORTIFF" => ("tiffColor", Some(false)),
                "TRANSPARENTCOLORTIFF" => ("tiffColor", Some(true)),
                _ => ("none", None),
            };
            p.insert("previewFormat".into(), json!(format));
            if let Some(t) = transparent {
                p.insert("transparentPreview".into(), json!(t));
            }
        }
        "overprint" => {
            let keep = member(d, "PDFOverprint", &["DISCARDPDFOVERPRINT", "PRESERVEPDFOVERPRINT"], &what)? == "PRESERVEPDFOVERPRINT";
            p.insert("overprints".into(), json!(if keep { "preserve" } else { "discard" }));
        }
        "compatibility" => {
            compatibility("EPSSaveOptions", d)?;
        }
        "artboardRange" | "saveMultipleArtboards" => return artboards_map("EPSSaveOptions", name, d, p),
        _ => return Ok(false),
    }
    Ok(true)
}

const EPS_KEPT: &[(&str, Default)] = &[
    ("compatibleGradientPrinting", Default::Bool(false)),
    ("embedAllFonts", Default::Bool(false)),
    ("embedLinkedFiles", Default::Unset),
    ("flattenOuput", Default::Unset),
];

fn eps_starts() -> Vec<(&'static str, Data)> {
    vec![("postScript", text("EPSPostScriptLevelEnum.LEVEL2")), ("overprint", text("PDFOverprint.PRESERVEPDFOVERPRINT"))]
}

fn pdf_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("PDFSaveOptions.{name}");
    match name {
        "pDFPreset" => {
            let Data::String(s) = d else { return Err(HostError::Type(format!("{what} must be a string"))) };
            if s.len() > MAX_TEXT_BYTES {
                return Err(HostError::Range(format!("{what} is too long")));
            }
            p.insert("preset".into(), json!(s));
        }
        "compatibility" => {
            let version = match member(d, "PDFCompatibility", &["ACROBAT4", "ACROBAT5", "ACROBAT6", "ACROBAT7", "ACROBAT8"], &what)? {
                "ACROBAT4" => "1.3",
                "ACROBAT5" => "1.4",
                "ACROBAT6" => "1.5",
                "ACROBAT7" => "1.6",
                _ => "1.7",
            };
            p.insert("compatibility".into(), json!(version));
        }
        "artboardRange" => range(d, &what, p)?,
        "preserveEditability" => {
            p.insert("preserveEditing".into(), json!(boolean(d, &what)?));
        }
        "acrobatLayers" => {
            p.insert("createLayers".into(), json!(boolean(d, &what)?));
        }
        "compressArt" => {
            p.insert("compression".into(), json!({"compressText": boolean(d, &what)?}));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

const PDF_KEPT: &[(&str, Default)] = &[
    ("bleedLink", Default::Bool(true)),
    ("bleedOffsetRect", Default::Unset),
    ("colorBars", Default::Bool(false)),
    ("colorCompression", Default::Member("CompressionQuality", "None")),
    ("colorConversionID", Default::Member("ColorConversion", "None")),
    ("colorDestinationID", Default::Member("ColorDestination", "None")),
    ("colorDownsampling", Default::Num(150.0)),
    ("colorDownsamplingImageThreshold", Default::Num(225.0)),
    ("colorDownsamplingMethod", Default::Member("DownsampleMethod", "NODOWNSAMPLE")),
    ("colorProfileID", Default::Member("ColorProfile", "None")),
    ("colorTileSize", Default::Num(256.0)),
    ("documentPassword", Default::Text("")),
    ("enableAccess", Default::Bool(true)),
    ("enableCopy", Default::Bool(true)),
    ("enableCopyAccess", Default::Bool(true)),
    ("enablePlainText", Default::Bool(false)),
    ("flattenerOptions", Default::Unset),
    ("flattenerPreset", Default::Unset),
    ("fontSubsetThreshold", Default::Num(100.0)),
    ("generateThumbnails", Default::Bool(true)),
    ("grayscaleCompression", Default::Member("CompressionQuality", "None")),
    ("grayscaleDownsampling", Default::Num(150.0)),
    ("grayscaleDownsamplingImageThreshold", Default::Num(225.0)),
    ("grayscaleDownsamplingMethod", Default::Member("DownsampleMethod", "NODOWNSAMPLE")),
    ("grayscaleTileSize", Default::Num(256.0)),
    ("monochromeCompression", Default::Member("MonochromeCompression", "None")),
    ("monochromeDownsampling", Default::Num(300.0)),
    ("monochromeDownsamplingImageThreshold", Default::Num(450.0)),
    ("monochromeDownsamplingMethod", Default::Member("DownsampleMethod", "NODOWNSAMPLE")),
    ("offset", Default::Num(0.0)),
    ("optimization", Default::Bool(false)),
    ("outputCondition", Default::Unset),
    ("outputConditionID", Default::Unset),
    ("pageInformation", Default::Bool(false)),
    ("pageMarksType", Default::Member("PageMarksTypes", "Roman")),
    ("pDFAllowPrinting", Default::Member("PDFPrintAllowedEnum", "PRINT128HIGHRESOLUTION")),
    ("pDFChangesAllowed", Default::Member("PDFChangesAllowedEnum", "CHANGE128ANYCHANGES")),
    ("pDFXStandard", Default::Member("PDFXStandard", "PDFXNONE")),
    ("pDFXStandardDescription", Default::Unset),
    ("permissionPassword", Default::Text("")),
    ("printerResolution", Default::Num(800.0)),
    ("registrationMarks", Default::Bool(false)),
    ("requireDocumentPassword", Default::Bool(false)),
    ("requirePermissionPassword", Default::Bool(false)),
    ("trapped", Default::Bool(false)),
    ("trimMarks", Default::Bool(false)),
    ("trimMarkWeight", Default::Member("PDFTrimMarkWeight", "TRIMMARKWEIGHT0125")),
    ("viewAfterSaving", Default::Bool(false)),
];

fn pdf_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("compatibility", text("PDFCompatibility.ACROBAT5")),
        ("artboardRange", text("")),
        ("preserveEditability", Data::Bool(true)),
        ("acrobatLayers", Data::Bool(false)),
        ("compressArt", Data::Bool(true)),
    ]
}

const SAVE_CLASSES: &[(OptionClass, &str)] = &[
    (OptionClass { name: "IllustratorSaveOptions", map: ai_map, kept: AI_KEPT, starts: ai_starts }, "ai"),
    (OptionClass { name: "EPSSaveOptions", map: eps_map, kept: EPS_KEPT, starts: eps_starts }, "eps"),
    (OptionClass { name: "PDFSaveOptions", map: pdf_map, kept: PDF_KEPT, starts: pdf_starts }, "pdf"),
];

// ---- Export options ----

/// The raster options PNG24 and JPEG share: anti-aliasing, the clip to the artboard and the scale.
fn raster_map(class: &str, name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("{class}.{name}");
    match name {
        "antiAliasing" => {
            p.insert("antiAlias".into(), json!(if boolean(d, &what)? { "art" } else { "none" }));
        }
        "artBoardClipping" => {
            p.insert("_clip".into(), json!(boolean(d, &what)?));
        }
        "horizontalScale" | "verticalScale" => {
            let n = match d {
                Data::Number(n) if n.is_finite() => *n,
                _ => return Err(HostError::Type(format!("{what} must be a finite number"))),
            };
            if !(MIN_SCALE_PERCENT..=MAX_SCALE_PERCENT).contains(&n) {
                return Err(HostError::Range(format!("{what} must be at least 1 and at most 776.19")));
            }
            let key = if name == "horizontalScale" { "_h" } else { "_v" };
            p.insert(key.into(), json!(n));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn png24_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    if name == "transparency" {
        let clear = boolean(d, "ExportOptionsPNG24.transparency")?;
        p.insert("background".into(), json!(if clear { "transparent" } else { "white" }));
        return Ok(true);
    }
    raster_map("ExportOptionsPNG24", name, d, p)
}

const PNG24_KEPT: &[(&str, Default)] = &[("matte", Default::Bool(true)), ("matteColor", Default::White), ("saveAsHTML", Default::Bool(false))];

fn png24_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("antiAliasing", Data::Bool(true)),
        ("artBoardClipping", Data::Bool(false)),
        ("horizontalScale", num(100.0)),
        ("verticalScale", num(100.0)),
        ("transparency", Data::Bool(true)),
    ]
}

fn jpeg_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    match name {
        "qualitySetting" => {
            p.insert("quality".into(), json!(whole_in(d, "ExportOptionsJPEG.qualitySetting", 0, 100)?));
            Ok(true)
        }
        "optimization" => {
            let optimized = boolean(d, "ExportOptionsJPEG.optimization")?;
            p.insert("method".into(), json!(if optimized { "optimized" } else { "baseline" }));
            Ok(true)
        }
        _ => raster_map("ExportOptionsJPEG", name, d, p),
    }
}

const JPEG_KEPT: &[(&str, Default)] =
    &[("blurAmount", Default::Num(0.0)), ("matte", Default::Bool(true)), ("matteColor", Default::White), ("saveAsHTML", Default::Bool(false))];

fn jpeg_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("antiAliasing", Data::Bool(true)),
        ("horizontalScale", num(100.0)),
        ("verticalScale", num(100.0)),
        ("optimization", Data::Bool(true)),
        ("qualitySetting", num(30.0)),
    ]
}

fn svg_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("ExportOptionsSVG.{name}");
    match name {
        "coordinatePrecision" => {
            p.insert("decimals".into(), json!(whole_in(d, &what, 1, 7)?));
        }
        "embedRasterImages" => {
            p.insert("images".into(), json!(if boolean(d, &what)? { "embed" } else { "link" }));
        }
        "compressed" => {
            p.insert("_svgz".into(), json!(boolean(d, &what)?));
        }
        "cssProperties" => {
            let locations = ["ENTITIES", "PRESENTATIONATTRIBUTES", "STYLEATTRIBUTES", "STYLEELEMENTS"];
            let styling = match member(d, "SVGCSSPropertyLocation", &locations, &what)? {
                "ENTITIES" => "entities",
                "PRESENTATIONATTRIBUTES" => "presentation",
                "STYLEELEMENTS" => "css",
                _ => "style",
            };
            p.insert("styling".into(), json!(styling));
        }
        "preserveEditability" => {
            p.insert("preserveEditing".into(), json!(boolean(d, &what)?));
        }
        "includeVariablesAndDatasets" => {
            p.insert("variableData".into(), json!(boolean(d, &what)?));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

const SVG_KEPT: &[(&str, Default)] = &[
    ("artboardRange", Default::Text("")),
    ("documentEncoding", Default::Member("SVGDocumentEncoding", "ASCII")),
    ("DTD", Default::Member("SVGDTDVersion", "SVG1_1")),
    ("fontSubsetting", Default::Member("SVGFontSubsetting", "ALLGLYPHS")),
    ("fontType", Default::Member("SVGFontType", "CEFFONT")),
    ("includeFileInfo", Default::Bool(false)),
    ("includeUnusedStyles", Default::Bool(false)),
    ("optimizeForSVGViewer", Default::Bool(false)),
    ("saveMultipleArtboards", Default::Bool(false)),
    ("slices", Default::Bool(false)),
    ("sVGAutoKerning", Default::Bool(false)),
    ("sVGTextOnPath", Default::Bool(false)),
];

fn svg_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("compressed", Data::Bool(false)),
        ("coordinatePrecision", num(3.0)),
        ("cssProperties", text("SVGCSSPropertyLocation.STYLEATTRIBUTES")),
        ("embedRasterImages", Data::Bool(false)),
        ("includeVariablesAndDatasets", Data::Bool(false)),
        ("preserveEditability", Data::Bool(false)),
    ]
}

/// The members of the enumeration `name` in [`ENUMS`].
fn members_of(name: &str) -> &'static [&'static str] {
    ENUMS.iter().find(|(n, _)| *n == name).map_or(&[][..], |(_, m)| *m)
}

fn autocad_unit(d: &Data, what: &str) -> std::result::Result<Unit, HostError> {
    Ok(match member(d, "AutoCADUnit", members_of("AutoCADUnit"), what)? {
        "Points" => Unit::Points,
        "Picas" => Unit::Picas,
        "Inches" => Unit::Inches,
        "Millimeters" => Unit::Millimeters,
        "Centimeters" => Unit::Centimeters,
        _ => Unit::Pixels,
    })
}

fn autocad_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("ExportOptionsAutoCAD.{name}");
    let pick = |enumeration: &str| member(d, enumeration, members_of(enumeration), &what);
    match name {
        "alterPathsForAppearance" => {
            p.insert("alterPaths".into(), json!(boolean(d, &what)?));
        }
        "colors" => {
            let colors = match pick("AutoCADColors")? {
                "Max8Colors" => json!(8),
                "Max16Colors" => json!(16),
                "Max256Colors" => json!(256),
                _ => json!("true"),
            };
            p.insert("colors".into(), colors);
        }
        "convertTextToOutlines" => {
            p.insert("outlineText".into(), json!(boolean(d, &what)?));
        }
        "exportFileFormat" => {
            p.insert("_dwg".into(), json!(pick("AutoCADExportFileFormat")? == "DWG"));
        }
        "exportOption" => {
            let preserve = if pick("AutoCADExportOption")? == "PreserveAppearance" { "appearance" } else { "editability" };
            p.insert("preserve".into(), json!(preserve));
        }
        "exportSelectedArtOnly" => {
            p.insert("selectedOnly".into(), json!(boolean(d, &what)?));
        }
        "rasterFormat" => {
            p.insert("rasterFormat".into(), json!(if pick("AutoCADRasterFormat")? == "JPEG" { "jpeg" } else { "png" }));
        }
        "scaleLineweights" => {
            p.insert("scaleLineweights".into(), json!(boolean(d, &what)?));
        }
        "unit" => {
            let unit = autocad_unit(d, &what)?;
            p.insert("unit".into(), json!(unit.key()));
        }
        "unitScaleRatio" => {
            let n = match d {
                Data::Number(n) if n.is_finite() => *n,
                _ => return Err(HostError::Type(format!("{what} must be a finite number"))),
            };
            // A percentage: the DXF writer's `scale` is `n / 100`, and its smallest scale (1e-6) is
            // 0.0001%.
            if !(0.0001..=1000.0).contains(&n) {
                return Err(HostError::Range(format!("{what} must be at least 0.0001 and at most 1000")));
            }
            p.insert("scale".into(), json!((n / 100.0).max(*vectorcraft_cad::SCALE_RANGE.start())));
        }
        "version" => {
            let version = match pick("AutoCADCompatibility")? {
                "AutoCADRelease13" => "R13",
                "AutoCADRelease14" => "R14",
                "AutoCADRelease15" => "2000",
                "AutoCADRelease18" => "2004",
                "AutoCADRelease21" => "2007",
                _ => "2010",
            };
            p.insert("version".into(), json!(version));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn autocad_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("alterPathsForAppearance", Data::Bool(false)),
        ("convertTextToOutlines", Data::Bool(false)),
        ("exportFileFormat", text("AutoCADExportFileFormat.DWG")),
        ("exportOption", text("AutoCADExportOption.MaximizeEditability")),
        ("exportSelectedArtOnly", Data::Bool(false)),
        ("scaleLineweights", Data::Bool(false)),
        ("version", text("AutoCADCompatibility.AutoCADRelease24")),
    ]
}

/// The options object `d` with the options of a new `class` object it leaves out, or holds as
/// `undefined`, added.
fn with_starts(class: &OptionClass, d: &Data) -> Data {
    let Data::Object(items) = d else { return d.clone() };
    let mut items = items.clone();
    for (k, v) in (class.starts)() {
        match items.iter_mut().find(|(n, _)| n == k) {
            Some((_, held)) if matches!(held, Data::Undefined) => *held = v,
            Some(_) => {}
            None => items.push((k.to_string(), v)),
        }
    }
    Data::Object(items)
}

const PNG24: OptionClass = OptionClass { name: "ExportOptionsPNG24", map: png24_map, kept: PNG24_KEPT, starts: png24_starts };
const JPEG: OptionClass = OptionClass { name: "ExportOptionsJPEG", map: jpeg_map, kept: JPEG_KEPT, starts: jpeg_starts };
const SVG: OptionClass = OptionClass { name: "ExportOptionsSVG", map: svg_map, kept: SVG_KEPT, starts: svg_starts };
const AUTOCAD: OptionClass = OptionClass { name: "ExportOptionsAutoCAD", map: autocad_map, kept: &[], starts: autocad_starts };

/// An `ExportType`: the format `document.export` writes, the extensions a file name may already
/// end with (the first is added), and its option class (`None`: no options are taken).
struct ExportKind {
    format: &'static str,
    extensions: &'static [&'static str],
    options: Option<&'static OptionClass>,
}

fn export_kind(d: &Data) -> std::result::Result<ExportKind, HostError> {
    let raster = |format, extensions| ExportKind { format, extensions, options: None };
    Ok(match member(d, "ExportType", members_of("ExportType"), "exportType")? {
        "AutoCAD" => ExportKind { format: "dxf", extensions: &["dxf"], options: Some(&AUTOCAD) },
        "PNG24" => ExportKind { format: "png", extensions: &["png"], options: Some(&PNG24) },
        "JPEG" => ExportKind { format: "jpg", extensions: &["jpg", "jpeg"], options: Some(&JPEG) },
        "SVG" => ExportKind { format: "svg", extensions: &["svg"], options: Some(&SVG) },
        "PNG8" => raster("png8", &["png"]),
        "GIF" => raster("gif", &["gif"]),
        "TIFF" => raster("tiff", &["tif", "tiff"]),
        other => return Err(HostError::Error(format!("ExportType.{other} is not available yet"))),
    })
}

fn autocad_open_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("centerArtwork", Data::Bool(true)),
        ("globalScaleOption", text("AutoCADGlobalScaleOption.FitArtboard")),
        ("globalScalePercent", num(100.0)),
        ("mergeLayers", Data::Bool(false)),
        ("scaleLineweights", Data::Bool(false)),
        ("selectedLayoutName", text("")),
        ("unit", text("AutoCADUnit.Millimeters")),
        ("unitScaleRatio", num(1.0)),
    ]
}

fn autocad_open_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("OpenOptionsAutoCAD.{name}");
    let (key, value) = match name {
        "centerArtwork" => ("center", json!(boolean(d, &what)?)),
        "mergeLayers" | "scaleLineweights" => (name, json!(boolean(d, &what)?)),
        "globalScaleOption" => ("mode", json!(member(d, "AutoCADGlobalScaleOption", members_of("AutoCADGlobalScaleOption"), &what)?)),
        "globalScalePercent" | "unitScaleRatio" => {
            let Data::Number(n) = d else { return Err(HostError::Type(format!("{what} must be a number"))) };
            if name == "globalScalePercent" && !(0.0..=100.0).contains(n) {
                return Err(HostError::Range(format!("{what} must be from 0 to 100")));
            }
            if name == "unitScaleRatio" && !n.is_finite() {
                return Err(HostError::Range(format!("{what} must be finite")));
            }
            (name, json!(n))
        }
        "selectedLayoutName" => {
            let Data::String(layout) = d else { return Err(HostError::Type(format!("{what} must be a string"))) };
            if layout.len() > MAX_TEXT_BYTES {
                return Err(HostError::Range(format!("{what} is too long")));
            }
            ("layout", json!(layout))
        }
        "unit" => ("unit", json!(autocad_unit(d, &what)?.key())),
        "parent" => return Ok(true),
        _ => return Ok(false),
    };
    p.insert(key.into(), value);
    Ok(true)
}

const AUTOCAD_OPEN: OptionClass = OptionClass { name: "OpenOptionsAutoCAD", map: autocad_open_map, kept: &[], starts: autocad_open_starts };

fn autocad_open_params(options: &Data) -> std::result::Result<Value, HostError> {
    let mut p = options_params(&AUTOCAD_OPEN, &with_starts(&AUTOCAD_OPEN, options))?;
    let mode = p.remove("mode");
    let percent = p.remove("globalScalePercent").and_then(|v| v.as_f64()).unwrap_or(100.0);
    let ratio = p.remove("unitScaleRatio").and_then(|v| v.as_f64()).unwrap_or(1.0);
    let fit = mode.as_ref().and_then(Value::as_str) == Some("FitArtboard");
    p.insert("fit".into(), json!(fit));
    if !fit {
        let scale = if mode.as_ref().and_then(Value::as_str) == Some("ScaleByValue") { ratio / (percent / 100.0) } else { ratio };
        if !vectorcraft_cad::SCALE_RANGE.contains(&scale) {
            return Err(HostError::Range("OpenOptionsAutoCAD requests a drawing scale outside the CAD reader's positive range".into()));
        }
        p.insert("scale".into(), json!(scale));
    }
    Ok(Value::Object(p))
}

/// The command's params for the options object `d` of `class`, read as the module's rules say.
fn options_params(class: &OptionClass, d: &Data) -> std::result::Result<Map<String, Value>, HostError> {
    let wrong = || HostError::Type(format!("the options must be an {} object", class.name));
    let Data::Object(items) = d else { return Err(wrong()) };
    if !items.iter().any(|(k, v)| k == "typename" && matches!(v, Data::String(s) if s == class.name)) {
        return Err(wrong());
    }
    // With a PDF preset named, an option still at a new object's default leaves the preset's value.
    let preset = class.name == "PDFSaveOptions" && items.iter().any(|(k, v)| k == "pDFPreset" && matches!(v, Data::String(s) if !s.is_empty()));
    let starts = if preset { (class.starts)() } else { Vec::new() };
    let mut p = Map::new();
    for (k, v) in items {
        if k == "typename" || matches!(v, Data::Undefined) || starts.iter().any(|(n, s)| n == k && s == v) {
            continue;
        }
        if (class.map)(k, v, &mut p)? {
            continue;
        }
        match class.kept.iter().find(|(n, _)| n == k) {
            Some((_, default)) if default.matches(v) => {}
            Some(_) => return Err(not_available(class.name, k)),
            None => return Err(not_an_option(class.name, k)),
        }
    }
    Ok(p)
}

/// What `new Name()` gives for `class`: its `typename` and the defaults its help page gives for the
/// options mapped here.
fn fresh(class: &OptionClass) -> Data {
    let mut items = vec![("typename".to_string(), text(class.name))];
    items.extend((class.starts)().into_iter().map(|(k, v)| (k.to_string(), v)));
    Data::Object(items)
}

/// The typename of an options object, when it has one.
fn typename(d: &Data) -> Option<&str> {
    let Data::Object(items) = d else { return None };
    items.iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("typename", Data::String(s)) => Some(s.as_str()),
        _ => None,
    })
}

// ---- Files ----

/// The path of the `File` argument `d`, or a `TypeError` naming the method.
pub(super) fn file_path<'a>(d: &'a Data, method: &str) -> std::result::Result<&'a str, HostError> {
    vectorcraft_js::file_ref_path(d).ok_or_else(|| HostError::Type(format!("{method} needs a File")))
}

/// The error a refused path throws: the `File` error and the path.
pub(super) fn refused(message: &str, path: &str) -> HostError {
    HostError::Error(format!("{message}: {path}"))
}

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
    .chain(screens::classes(link))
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
