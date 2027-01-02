//! The save, export and open options of scripts, as the commands' params.

pub mod screens;

use serde_json::{Map, Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_js::{Data, HostError};

use super::{MAX_TEXT_BYTES, boolean, num, text, whole};

/// The most a scale factor of an export takes, in percent.
pub const MAX_SCALE_PERCENT: f64 = 776.19;

/// The least a scale factor of a raster export takes, in percent: `document.export` writes at least
/// 0.01 pixels per point.
pub const MIN_SCALE_PERCENT: f64 = 1.0;

/// The enumerations these members use, as `dom`'s are made.
pub const ENUMS: &[(&str, &[&str])] = &[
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
pub const ALIASES: &[(&str, &str, &str)] = &[("ExportType", "AUTOCAD", "AutoCAD")];

/// The default a listed option that is not mapped keeps: a value equal to it is accepted.
#[derive(Clone, Copy)]
pub enum Default {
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
    pub fn matches(self, d: &Data) -> bool {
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
pub type Mapper = fn(&str, &Data, &mut Map<String, Value>) -> std::result::Result<bool, HostError>;

/// An option class: its name, its mapped options, its listed options that are not mapped, and the
/// defaults a new object starts with.
pub struct OptionClass {
    pub name: &'static str,
    pub map: Mapper,
    pub kept: &'static [(&'static str, Default)],
    pub starts: fn() -> Vec<(&'static str, Data)>,
}

pub fn not_available(class: &str, name: &str) -> HostError {
    HostError::Error(format!("{class}.{name} is not available yet"))
}

/// The error a property that the help page of `class` does not list throws.
pub fn not_an_option(class: &str, name: &str) -> HostError {
    HostError::Error(format!("{class} has no option {name}"))
}

pub fn whole_in(d: &Data, what: &str, lo: u64, hi: u64) -> std::result::Result<u64, HostError> {
    match d {
        Data::Number(n) => {
            whole(*n).filter(|n| (lo..=hi).contains(n)).ok_or_else(|| HostError::Range(format!("{what} must be a whole number from {lo} to {hi}")))
        }
        _ => Err(HostError::Type(format!("{what} must be a number"))),
    }
}

/// The member of `enumeration` that `d` names (`"Enumeration.MEMBER"`), one of `members`.
pub fn member<'a>(d: &'a Data, enumeration: &str, members: &[&str], what: &str) -> std::result::Result<&'a str, HostError> {
    let bad = || HostError::Type(format!("{what} must be a {enumeration} value"));
    let Data::String(s) = d else { return Err(bad()) };
    let m = s.strip_prefix(enumeration).and_then(|r| r.strip_prefix('.')).ok_or_else(bad)?;
    if members.contains(&m) { Ok(m) } else { Err(bad()) }
}

/// A `Compatibility` value as the `aiVersion` it is written with: the versions from 17 on are the
/// file VectorCraft writes (`None`), and 14, 15 and 16 are those `.ai` versions, which only `.ai`
/// files have; the others are not available.
pub fn compatibility(class: &str, d: &Data) -> std::result::Result<Option<&'static str>, HostError> {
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
pub fn range(d: &Data, what: &str, p: &mut Map<String, Value>) -> std::result::Result<(), HostError> {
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

pub fn ai_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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
pub fn artboards_map(class: &str, name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("{class}.{name}");
    if name == "artboardRange" {
        range(d, &what, p)?;
    } else {
        p.insert(MULTIPLE.into(), json!(boolean(d, &what)?));
    }
    Ok(true)
}

/// The key [`artboards_map`] keeps `saveMultipleArtboards` under.
pub const MULTIPLE: &str = "_multiple";

/// The params of a `.ai` (`format` `ai`) or EPS save for `saveMultipleArtboards` and
/// `artboardRange`: with `saveMultipleArtboards` true, the range (all when it is empty) goes to
/// `separateArtboards` of a `.ai` save or `useArtboards` of an EPS save, which write the artboards'
/// files; otherwise the range is not used, as the help pages say, but one that is not written as a
/// range ([`written_as_range`]) still throws.
pub fn artboard_files(format: &str, q: &mut Map<String, Value>) -> std::result::Result<(), HostError> {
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
pub fn written_as_range(r: &str) -> bool {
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

pub const AI_KEPT: &[(&str, Default)] = &[
    ("embedLinkedFiles", Default::Bool(false)),
    ("flattenOutput", Default::Member("OutputFlattening", "PRESERVEAPPEARANCE")),
    ("fontSubsetThreshold", Default::Num(100.0)),
];

pub fn ai_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("compatibility", text("Compatibility.ILLUSTRATOR19")),
        ("compressed", Data::Bool(true)),
        ("pdfCompatible", Data::Bool(true)),
        ("embedICCProfile", Data::Bool(false)),
    ]
}

pub fn eps_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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

pub const EPS_KEPT: &[(&str, Default)] = &[
    ("compatibleGradientPrinting", Default::Bool(false)),
    ("embedAllFonts", Default::Bool(false)),
    ("embedLinkedFiles", Default::Unset),
    ("flattenOuput", Default::Unset),
];

pub fn eps_starts() -> Vec<(&'static str, Data)> {
    vec![("postScript", text("EPSPostScriptLevelEnum.LEVEL2")), ("overprint", text("PDFOverprint.PRESERVEPDFOVERPRINT"))]
}

pub fn pdf_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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

pub const PDF_KEPT: &[(&str, Default)] = &[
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

pub fn pdf_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("compatibility", text("PDFCompatibility.ACROBAT5")),
        ("artboardRange", text("")),
        ("preserveEditability", Data::Bool(true)),
        ("acrobatLayers", Data::Bool(false)),
        ("compressArt", Data::Bool(true)),
    ]
}

pub const SAVE_CLASSES: &[(OptionClass, &str)] = &[
    (OptionClass { name: "IllustratorSaveOptions", map: ai_map, kept: AI_KEPT, starts: ai_starts }, "ai"),
    (OptionClass { name: "EPSSaveOptions", map: eps_map, kept: EPS_KEPT, starts: eps_starts }, "eps"),
    (OptionClass { name: "PDFSaveOptions", map: pdf_map, kept: PDF_KEPT, starts: pdf_starts }, "pdf"),
];

// ---- Export options ----

/// The raster options PNG24 and JPEG share: anti-aliasing, the clip to the artboard and the scale.
pub fn raster_map(class: &str, name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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

pub fn png24_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    if name == "transparency" {
        let clear = boolean(d, "ExportOptionsPNG24.transparency")?;
        p.insert("background".into(), json!(if clear { "transparent" } else { "white" }));
        return Ok(true);
    }
    raster_map("ExportOptionsPNG24", name, d, p)
}

pub const PNG24_KEPT: &[(&str, Default)] = &[("matte", Default::Bool(true)), ("matteColor", Default::White), ("saveAsHTML", Default::Bool(false))];

pub fn png24_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("antiAliasing", Data::Bool(true)),
        ("artBoardClipping", Data::Bool(false)),
        ("horizontalScale", num(100.0)),
        ("verticalScale", num(100.0)),
        ("transparency", Data::Bool(true)),
    ]
}

pub fn jpeg_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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

pub const JPEG_KEPT: &[(&str, Default)] =
    &[("blurAmount", Default::Num(0.0)), ("matte", Default::Bool(true)), ("matteColor", Default::White), ("saveAsHTML", Default::Bool(false))];

pub fn jpeg_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("antiAliasing", Data::Bool(true)),
        ("horizontalScale", num(100.0)),
        ("verticalScale", num(100.0)),
        ("optimization", Data::Bool(true)),
        ("qualitySetting", num(30.0)),
    ]
}

pub fn svg_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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

pub const SVG_KEPT: &[(&str, Default)] = &[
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

pub fn svg_starts() -> Vec<(&'static str, Data)> {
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
pub fn members_of(name: &str) -> &'static [&'static str] {
    ENUMS.iter().find(|(n, _)| *n == name).map_or(&[][..], |(_, m)| *m)
}

pub fn autocad_unit(d: &Data, what: &str) -> std::result::Result<Unit, HostError> {
    Ok(match member(d, "AutoCADUnit", members_of("AutoCADUnit"), what)? {
        "Points" => Unit::Points,
        "Picas" => Unit::Picas,
        "Inches" => Unit::Inches,
        "Millimeters" => Unit::Millimeters,
        "Centimeters" => Unit::Centimeters,
        _ => Unit::Pixels,
    })
}

pub fn autocad_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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

pub fn autocad_starts() -> Vec<(&'static str, Data)> {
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
pub fn with_starts(class: &OptionClass, d: &Data) -> Data {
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

pub const PNG24: OptionClass = OptionClass { name: "ExportOptionsPNG24", map: png24_map, kept: PNG24_KEPT, starts: png24_starts };

pub const JPEG: OptionClass = OptionClass { name: "ExportOptionsJPEG", map: jpeg_map, kept: JPEG_KEPT, starts: jpeg_starts };

pub const SVG: OptionClass = OptionClass { name: "ExportOptionsSVG", map: svg_map, kept: SVG_KEPT, starts: svg_starts };

pub const AUTOCAD: OptionClass = OptionClass { name: "ExportOptionsAutoCAD", map: autocad_map, kept: &[], starts: autocad_starts };

/// An `ExportType`: the format `document.export` writes, the extensions a file name may already
/// end with (the first is added), and its option class (`None`: no options are taken).
pub struct ExportKind {
    pub format: &'static str,
    pub extensions: &'static [&'static str],
    pub options: Option<&'static OptionClass>,
}

pub fn export_kind(d: &Data) -> std::result::Result<ExportKind, HostError> {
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

pub fn autocad_open_starts() -> Vec<(&'static str, Data)> {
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

pub fn autocad_open_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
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

pub const AUTOCAD_OPEN: OptionClass = OptionClass { name: "OpenOptionsAutoCAD", map: autocad_open_map, kept: &[], starts: autocad_open_starts };

pub fn autocad_open_params(options: &Data) -> std::result::Result<Value, HostError> {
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
pub fn options_params(class: &OptionClass, d: &Data) -> std::result::Result<Map<String, Value>, HostError> {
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
pub fn fresh(class: &OptionClass) -> Data {
    let mut items = vec![("typename".to_string(), text(class.name))];
    items.extend((class.starts)().into_iter().map(|(k, v)| (k.to_string(), v)));
    Data::Object(items)
}

/// The typename of an options object, when it has one.
pub fn typename(d: &Data) -> Option<&str> {
    let Data::Object(items) = d else { return None };
    items.iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("typename", Data::String(s)) => Some(s.as_str()),
        _ => None,
    })
}

// ---- Files ----

/// The path of the `File` argument `d`, or a `TypeError` naming the method.
pub fn file_path<'a>(d: &'a Data, method: &str) -> std::result::Result<&'a str, HostError> {
    vectorcraft_js::file_ref_path(d).ok_or_else(|| HostError::Type(format!("{method} needs a File")))
}

/// The error a refused path throws: the `File` error and the path.
pub fn refused(message: &str, path: &str) -> HostError {
    HostError::Error(format!("{message}: {path}"))
}
