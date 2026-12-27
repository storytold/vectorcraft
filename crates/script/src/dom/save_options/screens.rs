//! The options of `document.exportForScreens`.

use std::rc::Rc;

use serde_json::{Map, Value, json};
use vectorcraft_js::{Data, HostClass, HostError, HostFunction};

use super::super::{Link, current};
use super::{Default, MAX_TEXT_BYTES, OptionClass, boolean, fresh, member, num, text, typename, whole, whole_in, written_as_range};

/// The enumerations these members use, as `dom`'s are made.
pub const ENUMS: &[(&str, &[&str])] = &[
    ("ExportForScreensType", &["SE_JPEG100", "SE_JPEG20", "SE_JPEG50", "SE_JPEG80", "SE_PDF", "SE_PNG24", "SE_PNG8", "SE_SVG"]),
    ("ExportForScreensScaleType", &["SCALEBYFACTOR", "SCALEBYHEIGHT", "SCALEBYRESOLUTION", "SCALEBYWIDTH"]),
    ("AntiAliasingMethod", &["ARTOPTIMIZED", "None", "TYPEOPTIMIZED"]),
    ("JPEGCompressionMethodType", &["BASELINEOPTIMIZED", "BASELINESTANDARD", "PROGRESSIVE"]),
    ("RasterImageLocation", &["EMBED", "LINK", "PRESERVE"]),
    ("SVGCSSPropertyLocation", &["ENTITIES", "PRESENTATIONATTRIBUTES", "STYLEATTRIBUTES", "STYLEELEMENTS"]),
    ("SVGFontType", &["OUTLINEFONT", "SVGFONT"]),
    ("SVGIdType", &["SVGIDMINIMAL", "SVGIDREGULAR", "SVGIDUNIQUE"]),
];

/// The members of `enumeration` in [`ENUMS`].
pub fn members(enumeration: &str) -> &'static [&'static str] {
    ENUMS.iter().find(|(n, _)| *n == enumeration).map_or(&[][..], |(_, m)| *m)
}

/// The member of `enumeration` that `d` names.
pub fn pick<'a>(d: &'a Data, enumeration: &str, what: &str) -> std::result::Result<&'a str, HostError> {
    member(d, enumeration, members(enumeration), what)
}

/// The least and most pixels per point a raster file of an export has.
pub const SCALE_FACTORS: (f64, f64) = (0.01, 64.0);

// ---- Raster options ----

/// The options JPEG, PNG24 and PNG8 share: anti-aliasing and the size, the size kept under `_scale`
/// and `_scaleValue` until [`size`] reads them together.
pub fn raster_map(class: &str, name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("{class}.{name}");
    match name {
        "antiAliasing" => {
            let mode = match pick(d, "AntiAliasingMethod", &what)? {
                "ARTOPTIMIZED" => "art",
                "TYPEOPTIMIZED" => "type",
                _ => "none",
            };
            p.insert("antiAlias".into(), json!(mode));
        }
        "scaleType" => {
            p.insert("_scale".into(), json!(pick(d, "ExportForScreensScaleType", &what)?));
        }
        "scaleTypeValue" => match d {
            Data::Number(n) if n.is_finite() && *n > 0.0 => {
                p.insert("_scaleValue".into(), json!(n));
            }
            Data::Number(_) => return Err(HostError::Range(format!("{what} must be a number above 0"))),
            _ => return Err(HostError::Type(format!("{what} must be a number"))),
        },
        _ => return Ok(false),
    }
    Ok(true)
}

/// The format row's size from `_scale` and `_scaleValue`: a factor (`scale`), a width or a height
/// in pixels (`width`, `height`), or a resolution (`ppi`).
pub fn size(p: &mut Map<String, Value>) -> std::result::Result<(), HostError> {
    let how = p.remove("_scale").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "SCALEBYFACTOR".into());
    let value = p.remove("_scaleValue").and_then(|v| v.as_f64()).unwrap_or(1.0);
    let (lo, hi) = SCALE_FACTORS;
    let (key, per_point) = match how.as_str() {
        "SCALEBYWIDTH" => ("width", None),
        "SCALEBYHEIGHT" => ("height", None),
        "SCALEBYRESOLUTION" => ("ppi", Some(value / 72.0)),
        _ => ("scale", Some(value)),
    };
    if per_point.is_some_and(|f| !(lo..=hi).contains(&f)) {
        let range = if key == "ppi" { "from 0.72 to 4608" } else { "from 0.01 to 64" };
        return Err(HostError::Range(format!("scaleTypeValue must be {range} with ExportForScreensScaleType.{how}")));
    }
    p.insert(key.into(), json!(value));
    Ok(())
}

pub fn jpeg_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    const CLASS: &str = "ExportForScreensOptionsJPEG";
    let what = format!("{CLASS}.{name}");
    match name {
        "compressionMethod" => {
            let method = match pick(d, "JPEGCompressionMethodType", &what)? {
                "BASELINEOPTIMIZED" => "optimized",
                "PROGRESSIVE" => "progressive",
                _ => "baseline",
            };
            p.insert("method".into(), json!(method));
        }
        "embedICCProfile" => {
            p.insert("embedIcc".into(), json!(boolean(d, &what)?));
        }
        "progressiveScan" => {
            p.insert("scans".into(), json!(whole_in(d, &what, 3, 5)?));
        }
        _ => return raster_map(CLASS, name, d, p),
    }
    Ok(true)
}

pub fn jpeg_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("antiAliasing", text("AntiAliasingMethod.ARTOPTIMIZED")),
        ("compressionMethod", text("JPEGCompressionMethodType.BASELINESTANDARD")),
        ("embedICCProfile", Data::Bool(false)),
        ("progressiveScan", num(3.0)),
        ("scaleType", text("ExportForScreensScaleType.SCALEBYFACTOR")),
        ("scaleTypeValue", num(1.0)),
    ]
}

/// PNG24's background, kept under `_transparent` and `_black` until [`background`] reads them
/// together.
pub fn png24_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    const CLASS: &str = "ExportForScreensOptionsPNG24";
    let what = format!("{CLASS}.{name}");
    match name {
        "transparency" => {
            p.insert("_transparent".into(), json!(boolean(d, &what)?));
        }
        "backgroundBlack" => {
            p.insert("_black".into(), json!(boolean(d, &what)?));
        }
        "interlaced" => {
            p.insert("interlaced".into(), json!(boolean(d, &what)?));
        }
        _ => return raster_map(CLASS, name, d, p),
    }
    Ok(true)
}

/// The PNG24 row's `background`: transparent with `transparency`, otherwise black with
/// `backgroundBlack` and white without it.
pub fn background(p: &mut Map<String, Value>) {
    let transparent = p.remove("_transparent").and_then(|v| v.as_bool()).unwrap_or(true);
    let black = p.remove("_black").and_then(|v| v.as_bool()).unwrap_or(false);
    let background = if transparent {
        "transparent"
    } else if black {
        "black"
    } else {
        "white"
    };
    p.insert("background".into(), json!(background));
}

pub fn png24_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("antiAliasing", text("AntiAliasingMethod.ARTOPTIMIZED")),
        ("backgroundBlack", Data::Bool(false)),
        ("interlaced", Data::Bool(false)),
        ("scaleType", text("ExportForScreensScaleType.SCALEBYFACTOR")),
        ("scaleTypeValue", num(1.0)),
        ("transparency", Data::Bool(true)),
    ]
}

pub fn png8_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    const CLASS: &str = "ExportForScreensOptionsPNG8";
    let what = format!("{CLASS}.{name}");
    match name {
        "colorCount" => {
            p.insert("colors".into(), json!(whole_in(d, &what, 2, 256)?));
        }
        "interlaced" => {
            p.insert("interlaced".into(), json!(boolean(d, &what)?));
        }
        "transparency" => {
            p.insert("transparency".into(), json!(boolean(d, &what)?));
        }
        // Matted on white, the default `matteColor`, or not matted.
        "matte" => {
            p.insert("matte".into(), json!(if boolean(d, &what)? { "white" } else { "none" }));
        }
        _ => return raster_map(CLASS, name, d, p),
    }
    Ok(true)
}

pub const PNG8_KEPT: &[(&str, Default)] = &[("matteColor", Default::Unset)];

pub fn png8_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("antiAliasing", text("AntiAliasingMethod.ARTOPTIMIZED")),
        ("colorCount", num(128.0)),
        ("interlaced", Data::Bool(false)),
        ("matte", Data::Bool(true)),
        ("scaleType", text("ExportForScreensScaleType.SCALEBYFACTOR")),
        ("scaleTypeValue", num(1.0)),
        ("transparency", Data::Bool(true)),
    ]
}

// ---- Vector options ----

pub fn svg_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("ExportForScreensOptionsWebOptimizedSVG.{name}");
    let (key, value) = match name {
        "coordinatePrecision" => ("decimals", json!(whole_in(d, &what, 1, 7)?)),
        "cssProperties" => {
            let styling = match pick(d, "SVGCSSPropertyLocation", &what)? {
                "ENTITIES" => "entities",
                "PRESENTATIONATTRIBUTES" => "presentation",
                "STYLEELEMENTS" => "css",
                _ => "style",
            };
            ("styling", json!(styling))
        }
        "fontType" => ("outlineText", json!(pick(d, "SVGFontType", &what)? == "OUTLINEFONT")),
        "rasterImageLocation" => {
            if pick(d, "RasterImageLocation", &what)? == "LINK" {
                return Err(HostError::Error(format!("{what}: RasterImageLocation.LINK is not available yet")));
            }
            ("images", json!("embed"))
        }
        "svgId" => {
            let ids = match pick(d, "SVGIdType", &what)? {
                "SVGIDMINIMAL" => "minimal",
                "SVGIDUNIQUE" => "unique",
                _ => "layerNames",
            };
            ("objectIds", json!(ids))
        }
        "svgMinify" => ("minify", json!(boolean(d, &what)?)),
        "svgResponsive" => ("responsive", json!(boolean(d, &what)?)),
        _ => return Ok(false),
    };
    p.insert(key.into(), value);
    Ok(true)
}

pub fn svg_starts() -> Vec<(&'static str, Data)> {
    vec![
        ("coordinatePrecision", num(3.0)),
        ("cssProperties", text("SVGCSSPropertyLocation.STYLEATTRIBUTES")),
        ("fontType", text("SVGFontType.SVGFONT")),
        ("rasterImageLocation", text("RasterImageLocation.PRESERVE")),
        ("svgId", text("SVGIdType.SVGIDREGULAR")),
        ("svgMinify", Data::Bool(false)),
        ("svgResponsive", Data::Bool(true)),
    ]
}

/// The PDF preset's name, at most 255 bytes, as the reference page limits it.
pub fn pdf_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    if name != "pdfPreset" {
        return Ok(false);
    }
    let what = "ExportForScreensPDFOptions.pdfPreset";
    let Data::String(s) = d else { return Err(HostError::Type(format!("{what} must be a string"))) };
    if s.len() > 255 {
        return Err(HostError::Range(format!("{what} is longer than 255 bytes")));
    }
    if !s.is_empty() {
        p.insert("preset".into(), json!(s));
    }
    Ok(true)
}

pub fn pdf_starts() -> Vec<(&'static str, Data)> {
    Vec::new()
}

// ---- What to export ----

/// `ExportForScreensItemToExport`'s properties, kept under `_artboards`, `_assets` and `_document`
/// until [`exports`] reads them.
pub fn item_map(name: &str, d: &Data, p: &mut Map<String, Value>) -> std::result::Result<bool, HostError> {
    let what = format!("ExportForScreensItemToExport.{name}");
    match name {
        "artboards" => {
            let r = match d {
                Data::String(s) if s.len() > MAX_TEXT_BYTES => return Err(HostError::Range(format!("{what} is too long"))),
                Data::String(s) => s.clone(),
                Data::Number(n) => {
                    whole(*n).filter(|n| *n >= 1).ok_or_else(|| HostError::Range(format!("{what} must be a whole number from 1 or a range")))?;
                    vectorcraft_js::number_to_string(*n)
                }
                _ => return Err(HostError::Type(format!("{what} must be a string"))),
            };
            p.insert("_artboards".into(), json!(r));
        }
        "assets" => {
            let Data::Array(ids) = d else { return Err(HostError::Type(format!("{what} must be an array of asset ids"))) };
            let ids = ids
                .iter()
                .map(|id| match id {
                    Data::Number(n) => whole(*n).ok_or_else(|| HostError::Range(format!("{what} holds {n}, not an asset id"))),
                    _ => Err(HostError::Type(format!("{what} must be an array of asset ids"))),
                })
                .collect::<std::result::Result<Vec<u64>, HostError>>()?;
            p.insert("_assets".into(), json!(ids));
        }
        "document" => {
            p.insert("_document".into(), json!(boolean(d, &what)?));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub fn item_starts() -> Vec<(&'static str, Data)> {
    vec![("artboards", text("all")), ("assets", Data::Array(Vec::new())), ("document", Data::Bool(false))]
}

pub const JPEG: OptionClass = OptionClass { name: "ExportForScreensOptionsJPEG", map: jpeg_map, kept: &[], starts: jpeg_starts };

pub const PNG24: OptionClass = OptionClass { name: "ExportForScreensOptionsPNG24", map: png24_map, kept: &[], starts: png24_starts };

pub const PNG8: OptionClass = OptionClass { name: "ExportForScreensOptionsPNG8", map: png8_map, kept: PNG8_KEPT, starts: png8_starts };

pub const SVG: OptionClass = OptionClass { name: "ExportForScreensOptionsWebOptimizedSVG", map: svg_map, kept: &[], starts: svg_starts };

pub const PDF: OptionClass = OptionClass { name: "ExportForScreensPDFOptions", map: pdf_map, kept: &[], starts: pdf_starts };

pub const ITEM: OptionClass = OptionClass { name: "ExportForScreensItemToExport", map: item_map, kept: &[], starts: item_starts };

/// The params of `class` for `d` (a new object's when `d` is omitted), over a new object's, so a
/// property a record leaves out keeps its default.
pub fn params(class: &OptionClass, d: Option<&Data>) -> std::result::Result<Map<String, Value>, HostError> {
    let mut p = super::options_params(class, &fresh(class))?;
    if let Some(d) = d {
        p.extend(super::options_params(class, d)?);
    }
    Ok(p)
}

/// The format row `exportFormat` (`d`) asks for, with its option class.
pub fn format(d: &Data) -> std::result::Result<(Map<String, Value>, &'static OptionClass), HostError> {
    let (format, quality, class) = match pick(d, "ExportForScreensType", "exportFormat")? {
        "SE_JPEG100" => ("jpg", Some(100), &JPEG),
        "SE_JPEG80" => ("jpg", Some(80), &JPEG),
        "SE_JPEG50" => ("jpg", Some(50), &JPEG),
        "SE_JPEG20" => ("jpg", Some(20), &JPEG),
        "SE_PNG24" => ("png", None, &PNG24),
        "SE_PNG8" => ("png8", None, &PNG8),
        "SE_SVG" => ("svg", None, &SVG),
        _ => ("pdf", None, &PDF),
    };
    let mut row = Map::new();
    row.insert("format".into(), json!(format));
    if let Some(q) = quality {
        row.insert("quality".into(), json!(q));
    }
    Ok((row, class))
}

/// The exports `itemToExport` asks for, in order: the artboards, the assets and the whole
/// document, each as the params that pick it.
pub fn exports(d: Option<&Data>) -> std::result::Result<Vec<Map<String, Value>>, HostError> {
    if let Some(d) = d
        && typename(d) != Some(ITEM.name)
    {
        return Err(HostError::Type("itemToExport must be an ExportForScreensItemToExport object".into()));
    }
    let mut p = params(&ITEM, d)?;
    let mut out = Vec::new();
    if let Some(Value::String(r)) = p.remove("_artboards") {
        let all = r.trim().eq_ignore_ascii_case("all");
        if !r.trim().is_empty() {
            if !all && !written_as_range(&r) {
                return Err(HostError::Range(format!("ExportForScreensItemToExport.artboards `{r}` is not a range of artboard numbers")));
            }
            out.push(Map::from_iter([("range".to_string(), json!(if all { "all" } else { r.as_str() }))]));
        }
    }
    if let Some(ids) = p.remove("_assets").filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) {
        out.push(Map::from_iter([("assets".to_string(), ids)]));
    }
    if p.remove("_document").and_then(|v| v.as_bool()) == Some(true) {
        out.push(Map::from_iter([("fullDocument".to_string(), json!(true))]));
    }
    if out.is_empty() {
        return Err(HostError::Error(
            "exportForScreens has nothing to export: itemToExport names no artboards, no assets and not the document".into(),
        ));
    }
    Ok(out)
}

/// The path of the `Folder` (or `File`) argument `d`, or a `TypeError`.
pub fn folder_path(d: &Data) -> std::result::Result<&str, HostError> {
    let wrong = || HostError::Type("exportForScreens needs a Folder".into());
    if let Some(p) = vectorcraft_js::file_ref_path(d) {
        return Ok(p);
    }
    let Data::Object(items) = d else { return Err(wrong()) };
    match items.as_slice() {
        [(k, Data::String(path))] if k == vectorcraft_js::FOLDER_REF_KEY => Ok(path),
        _ => Err(wrong()),
    }
}

/// The classes: each `new Name()` gives a record with its `typename` and the defaults its reference
/// page gives.
pub fn classes(link: &Link) -> Vec<HostClass> {
    [&ITEM, &JPEG, &PNG24, &PNG8, &SVG, &PDF]
        .into_iter()
        .map(|c| {
            let l = link.clone();
            let f: HostFunction = Rc::new(move |_: Vec<Data>| {
                current(&l)?.charge_call(64)?;
                Ok(fresh(c))
            });
            HostClass { name: c.name.into(), parent: None, members: Vec::new(), info: Vec::new(), index: None, construct: Some(f) }
        })
        .collect()
}
