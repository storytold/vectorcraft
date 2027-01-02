//! DXF and DWG export for every path (`document.export {format: dxf|dwg}`, `document.exportDxf`,
//! Export As → DXF Options and DWG Options): the options parsed from the params, one drawing per
//! artboard with Use Artboards, and the formats that can't be written (PageMaker) with what to use
//! instead. A DWG file is the DXF drawing converted by craft-dwg (`vectorcraft_cad::dwg::from_dxf`),
//! from version 2000.

use std::sync::Arc;

use craft_geom::Rect;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use vectorcraft_cad::{ColorDepth, DxfOptions, DxfPreset, DxfVersion, Preserve, RasterFormat};
use vectorcraft_doc::{Document, Unit};

use super::super::{CommandSpec, Result, Session, bad, cmd, has_doc};
use super::{ArtboardPick, Encoded, FormatOption};

const C: &str = "document.export";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "document.exportDxf",
        "Export DXF",
        [],
        None,
        "{path?, format?: dxf (default)|dwg (a DWG file of the same drawing, version 2000 to 2018; records the DWG writer can't write in that version are left out with a warning), dxfPreset?: custom (default)|cnc (CNC / CAM: version 2000, the oldest version that has both lightweight polylines and lineweights; unit mm, scale 1; colors 256, all 2000 holds; preserve editability and alterPaths false, so strokes stay center lines; outlineText true, so type is paths; includeImages and includeHatches false, so fills are their outlines and no image files are written; rasterFormat png; the options given override it), version?: R12|R13|R14|2000|2004|2007|2010|2013|2018 (default), unit?: mm (default; any unit name: pt, in, cm…; R12 to R14 record no unit, so a scale 1 export in a unit other than pt, pc, px or q warns; pt, pc and px have no unit code in any version, so a scale 1 export in one warns, and VectorCraft opens it in inches, or in millimeters for R12 to R14), scale?: 1 (drawing units per unit), scaleLineweights?: false, colors?: 8|16|256|true (default; true colour needs 2004+, else 256), rasterFormat?: png (default)|jpeg (placed images, written next to the file), includeImages?: true (false: placed images and their files are left out), includeHatches?: true (false: fills are their outlines, without solid hatches), preserve?: appearance (default: type as outlines; strokes a CAD line can't draw as filled outlines; the brush art of strokes that have a paint)|editability (type as text, except that type on a path is outlined, and other type in a Standard composer whose characters an app that opens the file would put in another order is outlined with a warning; every stroke a line with its lineweight and dashes), alterPaths?: false (strokes a CAD line can't draw as their filled outlines, with editability too; also strokes wider than 2.11 mm, and every stroke in R13 and R14), outlineText?: false (true outlines all type), groupBlocks?: false (Always Export Group as Block Reference: each group a block of its contents, nested groups blocks inside it, placed by an INSERT on the group's layer), binary?: false (true: a binary DXF of the chosen version instead of ASCII; no preset sets it, and a DWG export doesn't use it), selectedOnly?: false (the selected objects, in their layers), artboard?: 0 (the origin is its bottom-left corner), useArtboards?: true (one drawing per chosen artboard, artboards?/range?, holding the art over it: {stem}-{artboard}.dxf) | false (the origin at the art's bounds)} → {path, bytes, warnings, files?, linked?: [image files]}; no path → {dataBase64, …, linked?: [{name, dataBase64}]}. Layers become DXF layers (hidden: off; locked; non-printing: not plotted); paths become polylines and splines, fills their outlines (which laser and cutter software reads) and solid hatches. Same as document.export {format: dxf} (or dwg). A format other than dxf or dwg, and a key DXF doesn't take, are refused",
        has_doc,
        export_dxf
    )]
}

/// The DXF options `document.formats` lists.
pub(crate) const OPTIONS: &[FormatOption] = &DXF_OPTIONS;

/// The DWG options `document.formats` lists: the DXF ones but `binary`, with the versions a DWG is
/// written as.
pub(crate) const DWG_OPTIONS: &[FormatOption] = &{
    let [mut o @ .., binary] = DXF_OPTIONS;
    assert!(matches!(binary.name.as_bytes(), b"binary"), "the last option is `binary`");
    assert!(matches!(o[VERSION].name.as_bytes(), b"version"), "VERSION is the index of the version option");
    o[VERSION] = FormatOption { name: "version", ty: "string", default: "\"2018\"", description: "2000, 2004, 2007, 2010, 2013 or 2018" };
    o
};

/// Where the version option is in [`DXF_OPTIONS`].
const VERSION: usize = 5;

const DXF_OPTIONS: [FormatOption; 19] = [
    super::ARTBOARD,
    super::ARTBOARDS,
    super::RANGE,
    super::USE_ARTBOARDS,
    FormatOption {
        name: "dxfPreset",
        ty: "string",
        default: "\"custom\"",
        description: "custom, or cnc (CNC / CAM: version 2000, mm, 256 colors, editability, type as outlines, no images, no fill hatches); the options given override it",
    },
    FormatOption { name: "version", ty: "string", default: "\"2018\"", description: "R12, R13, R14, 2000, 2004, 2007, 2010, 2013 or 2018" },
    FormatOption {
        name: "unit",
        ty: "string",
        default: "\"mm\"",
        description: "the art unit that `scale` drawing units stand for (pt, in, mm, cm, m, ft…)",
    },
    FormatOption { name: "scale", ty: "number", default: "1", description: "drawing units per unit (1 mm = 1 unit)" },
    FormatOption { name: "scaleLineweights", ty: "boolean", default: "false", description: "lineweights grow with the scale" },
    FormatOption {
        name: "colors",
        ty: "string",
        default: "\"true\"",
        description: "8, 16 or 256 indexed colours, or true colour (DXF 2004 and later)",
    },
    FormatOption {
        name: "rasterFormat",
        ty: "string",
        default: "\"png\"",
        description: "png or jpeg: the files placed images are written to, next to the drawing",
    },
    FormatOption {
        name: "includeImages",
        ty: "boolean",
        default: "true",
        description: "placed images are written, linked to their files; false leaves them and their files out",
    },
    FormatOption {
        name: "includeHatches",
        ty: "boolean",
        default: "true",
        description: "filled areas get a solid hatch after their outlines; false writes the outlines alone",
    },
    FormatOption {
        name: "preserve",
        ty: "string",
        default: "\"appearance\"",
        description: "appearance (type as outlines, strokes a CAD line can't draw as filled outlines) or editability (type as text, strokes as lines; type in a Standard composer that an app would put in another order is outlined)",
    },
    FormatOption {
        name: "alterPaths",
        ty: "boolean",
        default: "false",
        description: "Alter Paths for Appearance: strokes a CAD line can't draw as their filled outlines, with editability too; also strokes wider than 2.11 mm, and every stroke in R13 and R14",
    },
    FormatOption { name: "outlineText", ty: "boolean", default: "false", description: "type as glyph outlines (always with preserve: appearance)" },
    FormatOption {
        name: "groupBlocks",
        ty: "boolean",
        default: "false",
        description: "Always Export Group as Block Reference: each group is a block, placed by an INSERT on its layer",
    },
    FormatOption { name: "selectedOnly", ty: "boolean", default: "false", description: "only the selected objects, in their layers" },
    // Last: DWG_OPTIONS leaves it out.
    FormatOption { name: "binary", ty: "boolean", default: "false", description: "a binary DXF of the chosen version; false writes ASCII" },
];

/// A format that can be neither opened nor written, and what to use instead.
#[derive(Clone, Copy, Debug)]
pub struct Unsupported {
    pub id: &'static str,
    pub label: &'static str,
    /// Lower-case extensions without the dot.
    pub extensions: &'static [&'static str],
    pub hint: &'static str,
}

/// Formats people ask for that VectorCraft doesn't read or write. Append-only.
pub const UNSUPPORTED: &[Unsupported] = &[Unsupported {
    id: "pmd",
    label: "PageMaker",
    extensions: &["pmd"],
    hint: "PageMaker (.pmd) is not supported: open the layout in PageMaker and export PDF or EPS, or place a PDF export here",
}];

/// The unsupported format an id or extension (any case, leading dot allowed) names.
pub fn unsupported(id_or_ext: &str) -> Option<&'static Unsupported> {
    let k = id_or_ext.trim_start_matches('.').to_ascii_lowercase();
    UNSUPPORTED.iter().find(|u| u.id == k || u.extensions.contains(&k.as_str()))
}

/// Ids and extensions VectorCraft opens but doesn't write, with what to export instead: `.dws`
/// drawing standards files and `.dwt` templates are DWG drawings, and only `.dwg` is written.
const READ_ONLY_HINTS: &[(&[&str], &str)] =
    &[(&["dws", "dwt"], ".dws and .dwt files open but can't be written: export DWG, or export DXF instead, which CAD apps open")];

/// The hint for an id or extension (any case, leading dot allowed) that names a read-only kind of
/// file, even when its format is written under another extension (`.dws` is read as `dwg`).
pub fn read_only_hint(id_or_ext: &str) -> Option<&'static str> {
    let k = id_or_ext.trim_start_matches('.').to_ascii_lowercase();
    READ_ONLY_HINTS.iter().find(|(ids, _)| ids.contains(&k.as_str())).map(|(_, hint)| *hint)
}

/// What to write instead of the format an id or extension (any case, leading dot allowed) names,
/// when that format can't be written: an unsupported format's hint, or a read-only one's (a `.dws`
/// or `.dwt` file).
pub fn write_hint(id_or_ext: &str) -> Option<&'static str> {
    let k = id_or_ext.trim_start_matches('.').to_ascii_lowercase();
    unsupported(&k).map(|u| u.hint).or_else(|| read_only_hint(&k))
}

impl Unsupported {
    pub fn to_json(&self) -> Value {
        json!({ "id": self.id, "label": self.label, "extensions": self.extensions, "hint": self.hint })
    }
}

/// The DXF params, as they come (each checked when read).
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Params {
    #[serde(flatten)]
    boards: ArtboardPick,
    dxf_preset: Option<String>,
    version: Option<Value>,
    unit: Option<String>,
    scale: Option<f64>,
    scale_lineweights: Option<bool>,
    colors: Option<Value>,
    raster_format: Option<String>,
    include_images: Option<bool>,
    include_hatches: Option<bool>,
    preserve: Option<String>,
    alter_paths: Option<bool>,
    outline_text: Option<bool>,
    group_blocks: Option<bool>,
    binary: Option<bool>,
}

/// A string or number param as text (`2018` and `"2018"` alike).
pub(crate) fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The options `preset` sets, as params (Custom: the export's defaults).
pub fn preset_options(preset: DxfPreset) -> Map<String, Value> {
    let o = preset.options();
    Map::from_iter(
        [
            ("version", json!(o.version.id())),
            ("unit", json!(o.unit.label())),
            ("scale", json!(o.scale)),
            ("scaleLineweights", json!(o.scale_lineweights)),
            ("colors", json!(o.colors.id())),
            ("rasterFormat", json!(o.raster.id())),
            ("includeImages", json!(o.include_images)),
            ("includeHatches", json!(o.include_hatches)),
            ("preserve", json!(o.preserve.id())),
            ("alterPaths", json!(o.alter_paths)),
            ("outlineText", json!(o.outline_text)),
        ]
        .map(|(k, v)| (k.to_string(), v)),
    )
}

/// Merge the given settings over existing settings for one format. For DXF and DWG, apply a
/// recognized preset from the given settings before applying the explicit options.
pub fn merge_format_settings(format: &str, options: &mut Map<String, Value>, given: &Map<String, Value>) {
    if matches!(format, "dxf" | "dwg")
        && let Some(preset) = given.get("dxfPreset").and_then(Value::as_str).and_then(DxfPreset::from_id)
    {
        options.extend(preset_options(preset));
    }
    options.extend(given.iter().map(|(key, value)| (key.clone(), value.clone())));
}

/// `field` of a `kind` (DXF or DWG) export read by `read`, or an error listing what it may be.
fn choice<T>(kind: &str, field: &str, v: Option<String>, read: impl Fn(&str) -> Option<T>, default: T, allowed: &str) -> Result<T> {
    match v {
        None => Ok(default),
        Some(s) => read(&s).ok_or_else(|| bad(C, format!("{kind} {field} `{s}`: {allowed}"))),
    }
}

/// The DXF options in `p` (the region and crop are set per drawing) and the artboard choice; with
/// `dwg`, a version a DWG file is written as.
fn parse(p: &Value, dwg: bool) -> Result<(DxfOptions, ArtboardPick)> {
    let kind = if dwg { "DWG" } else { "DXF" };
    let q: Params = if p.is_object() { Params::deserialize(p).map_err(|e| bad(C, format!("{kind} options: {e}")))? } else { Params::default() };
    // The options a preset sets are the defaults of those `p` leaves out.
    let d = choice(kind, "dxfPreset", q.dxf_preset, DxfPreset::from_id, DxfPreset::Custom, "custom or cnc")?.options();
    let scale = q.scale.unwrap_or(d.scale);
    if !(scale.is_finite() && vectorcraft_cad::SCALE_RANGE.contains(&scale)) {
        return Err(bad(C, format!("{kind} scale must be a positive number up to {}, not {scale}", vectorcraft_cad::SCALE_RANGE.end())));
    }
    let version = q.version.as_ref().map(text);
    let version = if dwg {
        let read = |s: &str| DxfVersion::from_id(s).filter(|v| vectorcraft_cad::dwg::writes(*v));
        choice(kind, "version", version, read, d.version, &vectorcraft_cad::dwg::written_versions())?
    } else {
        choice(kind, "version", version, DxfVersion::from_id, d.version, "R12, R13, R14, 2000, 2004, 2007, 2010, 2013 or 2018")?
    };
    let opts = DxfOptions {
        version,
        unit: choice(kind, "unit", q.unit, Unit::named, d.unit, "a unit such as mm, cm, in or pt")?,
        scale,
        scale_lineweights: q.scale_lineweights.unwrap_or(d.scale_lineweights),
        colors: choice(kind, "colors", q.colors.as_ref().map(text), ColorDepth::from_id, d.colors, "8, 16, 256 or true")?,
        raster: choice(kind, "rasterFormat", q.raster_format, RasterFormat::from_id, d.raster, "png or jpeg")?,
        include_images: q.include_images.unwrap_or(d.include_images),
        include_hatches: q.include_hatches.unwrap_or(d.include_hatches),
        preserve: choice(kind, "preserve", q.preserve, Preserve::from_id, d.preserve, "appearance or editability")?,
        alter_paths: q.alter_paths.unwrap_or(d.alter_paths),
        outline_text: q.outline_text.unwrap_or(d.outline_text),
        group_blocks: q.group_blocks.unwrap_or(d.group_blocks),
        // A DWG is converted from the ASCII form.
        binary: !dwg && q.binary.unwrap_or(d.binary),
        ..d
    };
    Ok((opts, q.boards))
}

/// Is `p` a DWG export (`format: dwg`, or `.dwg` and the other names of the DWG format)?
fn is_dwg(p: &Value) -> bool {
    p.get("format").and_then(Value::as_str).and_then(super::format).is_some_and(|f| f.id == "dwg")
}

/// Check the DXF options in `p` without exporting (dialogs keep themselves open on an error);
/// with `format: dwg`, as DWG options.
pub fn check(p: &Value) -> std::result::Result<(), String> {
    parse(p, is_dwg(p)).map(|_| ()).map_err(|e| e.to_string())
}

/// [`check`] for a caller that knows the format: DWG options with `dwg`.
pub(super) fn check_options(p: &Value, dwg: bool) -> Result<()> {
    parse(p, dwg).map(drop)
}

/// The DXF options in `p` (the region and crop left at their defaults).
pub fn options(p: &Value) -> std::result::Result<DxfOptions, String> {
    parse(p, false).map(|(o, _)| o).map_err(|e| e.to_string())
}

/// Encode `doc` as DXF, or with `dwg` as DWG: one drawing whose origin is the chosen artboard's
/// bottom-left corner (default the first), or with `use_artboards` one drawing per chosen artboard
/// (default all) holding the art over it.
pub(super) fn encode(doc: &Document, p: &Value, use_artboards: Option<bool>, dwg: bool) -> Result<Encoded> {
    let (opts, pick) = parse(p, dwg)?;
    let n = doc.artboards.len();
    let rect = |b: usize| doc.artboards.get(b).map(|a| a.rect).ok_or_else(|| bad(C, format!("no artboard {}", b + 1)));
    let drawings: Vec<(Option<usize>, Rect, bool)> = match use_artboards {
        Some(true) => {
            let boards = pick.resolve(n).map_err(|e| bad(C, e))?.unwrap_or_else(|| (0..n).collect());
            boards.into_iter().map(|b| rect(b).map(|r| (Some(b), r, true))).collect::<Result<_>>()?
        }
        _ if n == 0 => vec![(None, doc.art_bounds().unwrap_or(Rect::ZERO), false)],
        _ => {
            let b = match pick.resolve(n).map_err(|e| bad(C, e))?.as_deref() {
                None => 0,
                Some([b]) => *b,
                Some(_) => return Err(bad(C, "a DXF or DWG drawing has one origin: pass useArtboards: true for one drawing per artboard")),
            };
            vec![(Some(b), rect(b)?, false)]
        }
    };
    let regions: Vec<(Rect, bool)> = drawings.iter().map(|&(_, region, crop)| (region, crop)).collect();
    let outs = vectorcraft_cad::export_drawings(doc, &opts, &regions).map_err(|e| bad(C, e))?;
    // A drawing that isn't cropped holds all the art.
    let areas = regions.iter().map(|&(region, crop)| crop.then_some(region)).collect();
    // Hidden layers are written, switched off, also those in symbols.
    let mut enc = Encoded {
        areas,
        held: super::HeldArt { hidden: super::HiddenArtwork::Layers, masks: false, tiles: false, non_printing: true },
        ..Encoded::default()
    };
    let mut left_out = vectorcraft_cad::dwg::Unwritten::new();
    for ((board, _, _), out) in drawings.into_iter().zip(outs) {
        let mut warnings = out.warnings;
        let bytes = if dwg {
            vectorcraft_doc::cancel::check()?;
            let (bytes, unwritten) = vectorcraft_cad::dwg::from_dxf(&out.bytes, opts.version).map_err(|e| bad(C, e))?;
            for (kind, n) in unwritten {
                *left_out.entry(kind).or_insert(0) += n;
            }
            // The DXF writer's version notes ("true colour needs DXF 2004 or later") hold for the DWG.
            warnings = warnings.into_iter().map(|w| w.replacen("needs DXF ", "needs DWG ", 1)).collect();
            bytes
        } else {
            out.bytes
        };
        enc.files.push((board, bytes));
        for w in warnings {
            if !enc.warnings.contains(&w) {
                enc.warnings.push(w);
            }
        }
        enc.add_setting_notes(out.setting_notes);
        for img in out.images {
            if !enc.linked.iter().any(|l| l.name == img.name) {
                enc.linked.push(vectorcraft_svg::LinkedImage { name: img.name, bytes: Arc::new(img.bytes) });
            }
        }
    }
    if enc.files.is_empty() {
        return Err(bad(C, "the document has no artboard"));
    }
    enc.warnings.extend(crate::cmd::fonts::members_apart_warning(doc, enc.areas.as_deref(), super::HiddenArtwork::Layers));
    enc.warnings.extend(vectorcraft_cad::dwg::left_out_warning(&left_out, enc.files.len()));
    Ok(enc)
}

fn export_dxf(s: &mut Session, p: &Value) -> Result<Value> {
    let mut q = if p.is_object() { p.clone() } else { json!({}) };
    q["format"] = json!(super::export::own_format("document.exportDxf", p, "dxf", &["dwg"])?);
    super::export::export(s, &q)
}
