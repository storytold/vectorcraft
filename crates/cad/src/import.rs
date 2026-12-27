//! DXF import: a DXF drawing (ASCII or binary) of any version as a document. A DWG drawing comes
//! in the same way, converted to DXF first ([`crate::dwg`]).
//!
//! The drawing's model space (or a paper layout) comes in at a ratio (1 unit of the art = N
//! drawing units; by default the drawing's own unit at 1:1) or fitted to an artboard, centred
//! or with the drawing's origin on the artboard's bottom-left corner. Each DXF layer holding art
//! becomes a layer (hidden, frozen, locked and non-plotting layers keep that), or all art goes on
//! one. Lines, polylines with arc segments, circles, arcs, ellipses, splines (NURBS), solid and
//! gradient hatches, pattern hatches' lines, solids and regions become paths; text and multiline
//! text point type; points the marks the drawing shows them with; leaders and multileaders their
//! lines, arrowheads and text or block; multilines their lines, caps, joints and fill; named blocks
//! symbols (anonymous ones, such as dimensions, groups of their art); raster images linked images of the
//! files they name, clipped by their clip boundaries. Colours (indexed and true colour),
//! lineweights, linetypes and transparency come through layers and blocks as CAD apps resolve
//! them. External references draw the drawings they name ([`import_with`]). What can't come in is
//! listed in the warnings.
//!
//! - `reader`: what the import uses of the drawing `craft_dxf::model` reads: header, tables,
//!   blocks and layouts.
//! - `refs`: what entities look up in their drawing: styles and blocks by handle, how points show.
//! - `entity`: entities to items (geometry and properties); `mark` the points, `leader` the leaders
//!   and multileaders, `mline` the multilines.
//! - `curve`: bulges, arcs, ellipses and NURBS as Bézier paths.
//! - `hatch`: pattern hatches' lines and gradient hatches' fills.
//! - `text`: text values to plain text.
//! - `build`: items to the document.
//! - `xref`: the drawings external references name.
//!
//! A region's solid-modeler data becomes its outline in `craft_dxf::acis`.

mod build;
mod curve;
mod entity;
mod hatch;
mod leader;
mod mark;
mod mline;
mod reader;
mod refs;
mod text;
mod xref;

use vectorcraft_doc::{Document, Unit};

pub use reader::BINARY_SENTINEL;
pub use xref::{MAX_XREF_BYTES, MAX_XREF_FILES, MAX_XREF_LOOKUPS, MAX_XREF_NAME, Xref, XrefFile, Xrefs};

use crate::{DxfVersion, INSUNITS, SCALE_RANGE};

/// Letter, the box Fit to Artboard fills unless told otherwise (points).
pub const FIT_TO: (f64, f64) = (612.0, 792.0);

/// How a drawing comes in.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportOptions {
    /// The layout (any case): `Model` (`None`, the default) or a paper layout's name.
    pub layout: Option<String>,
    /// Scale the art to fit `fit_to` (its larger side along the art's), instead of the ratio.
    pub fit: bool,
    /// The artboard Fit fills (points, `width × height`).
    pub fit_to: (f64, f64),
    /// The ratio: 1 `unit` of the art is `scale` drawing units. `None`: the drawing's own unit
    /// at 1:1 (millimetres for unitless metric drawings, inches for imperial ones).
    pub unit: Option<Unit>,
    pub scale: Option<f64>,
    /// Lineweights scale with the art (else they keep their printed widths).
    pub scale_lineweights: bool,
    /// The art's centre on the artboard's (else the drawing's origin, or fitted art's
    /// bottom-left corner, on the artboard's bottom-left corner).
    pub center: bool,
    /// All art on one layer. Art on layers that are off or frozen comes in as hidden objects, and
    /// art on locked layers as locked ones. The layer prints when any of the art's layers does.
    /// The art of a block counts as on the layer of its insert (nested blocks: the outermost one).
    pub merge_layers: bool,
    /// The drawing to read for an external reference, by the reference's name (any case; a
    /// nested one's with its parents': `Plan|Doors`), instead of the path it names.
    pub xref_paths: Vec<(String, String)>,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            layout: None,
            fit: false,
            fit_to: FIT_TO,
            unit: None,
            scale: None,
            scale_lineweights: false,
            center: true,
            merge_layers: false,
            xref_paths: vec![],
        }
    }
}

/// An imported drawing.
#[derive(Clone, Debug)]
pub struct Imported {
    pub document: Document,
    /// What was approximated or left out.
    pub warnings: Vec<String>,
    /// The external references left out because their drawings weren't found, were too large or
    /// couldn't be read.
    pub missing_xrefs: Vec<Xref>,
    /// The names of the external references whose drawings were read (a nested one's with its
    /// parents': `Plan|Doors`), each with the path of the file read.
    pub read_xrefs: Vec<(String, String)>,
}

/// What a drawing holds, for the import options.
#[derive(Clone, Debug, PartialEq)]
pub struct DxfInfo {
    /// The drawing's version (`2018`, `R12`…; the `$ACADVER` code when it's none of the known ones). A DWG
    /// file's is the DWG's own, not that of the DXF it converts to.
    pub version: String,
    /// The drawing unit's name (`Millimeters`, `Unitless`…).
    pub units: String,
    /// `Model`, then the paper layouts.
    pub layouts: Vec<String>,
    /// The layer table's layers.
    pub layers: Vec<String>,
    /// The external references, by name, with the path each names (empty when it names none);
    /// overlays included.
    pub xrefs: Vec<Xref>,
    /// The default ratio: 1 `unit` = `scale` drawing units.
    pub unit: Unit,
    pub scale: f64,
}

/// Does `bytes` look like a DXF file (ASCII or binary)?
pub fn is_dxf(bytes: &[u8]) -> bool {
    if bytes.starts_with(reader::BINARY_SENTINEL) {
        return true;
    }
    let head = String::from_utf8_lossy(bytes.get(..bytes.len().min(1024)).unwrap_or(bytes));
    let mut lines = head.trim_start_matches('\u{feff}').lines().map(str::trim).skip_while(|l| l.is_empty());
    // Comments (999) may come first; then the first section.
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        match code {
            "999" => continue,
            "0" => return value == "SECTION",
            _ => return false,
        }
    }
    false
}

/// The tags of a DXF file, or of a DWG file converted to DXF ([`crate::dwg`]), and what the read
/// left out: where the file is damaged, and what the DWG conversion couldn't read.
fn tags(bytes: &[u8]) -> Result<(Vec<craft_dxf::Tag>, Vec<String>), String> {
    if let Some(why) = crate::dwg::unreadable(bytes) {
        return Err(why);
    }
    if crate::dwg::is_dwg(bytes) {
        let converted = crate::dwg::to_dxf(bytes)?;
        return converted_tags(&converted);
    }
    // A DWG version code with nothing after it.
    if [&b"AC10"[..], b"AD10"].iter().any(|magic| bytes.starts_with(magic)) {
        return Err("DWG: the file is cut short".into());
    }
    dxf_tags(bytes)
}

/// The tags of a DWG file's conversion, at most as many as its limits allow, and what the conversion
/// left out.
fn converted_tags(converted: &crate::dwg::Converted) -> Result<(Vec<craft_dxf::Tag>, Vec<String>), String> {
    let (tags, mut notes) = match craft_dxf::parse_with_limit(&converted.dxf, converted.max_tags) {
        // A damaged DXF is read up to the damage.
        Err(e) if !matches!(e, craft_dxf::DxfError::TooLarge { .. } | craft_dxf::DxfError::OutOfMemory { .. }) => dxf_tags(&converted.dxf)?,
        parsed => checked_tags(&converted.dxf, parsed.map(|tags| (tags, None)))?,
    };
    notes.extend(converted.notes.iter().cloned());
    Ok((tags, notes))
}

/// The tags of a DXF file and any warning about incomplete input.
fn dxf_tags(bytes: &[u8]) -> Result<(Vec<craft_dxf::Tag>, Vec<String>), String> {
    checked_tags(bytes, craft_dxf::parse_recovering(bytes))
}

/// The tags `parsed` from the DXF `bytes`, with the line the file is damaged at if it is, and any
/// warning about incomplete input.
fn checked_tags(bytes: &[u8], parsed: craft_dxf::Result<(Vec<craft_dxf::Tag>, Option<usize>)>) -> Result<(Vec<craft_dxf::Tag>, Vec<String>), String> {
    let (tags, damaged) = parsed.map_err(|e| match e {
        craft_dxf::DxfError::TooLarge { .. } => "the drawing is too large to open".to_string(),
        craft_dxf::DxfError::OutOfMemory { .. } => "there is not enough memory to open the drawing".to_string(),
        _ if bytes.starts_with(reader::BINARY_SENTINEL) => "this binary DXF file is damaged or cut short".to_string(),
        _ => "not a DXF drawing".to_string(),
    })?;
    if tags.is_empty() {
        return Err("not a DXF drawing".into());
    }
    let has_eof = tags.last().is_some_and(|tag| tag.code == 0 && tag.str_ref().is_some_and(|value| value.trim_end() == "EOF"));
    let warning = match damaged {
        Some(line) => Some(format!("the file is damaged at line {line}: what follows is left out")),
        None if !has_eof => Some("the DXF end-of-file marker is missing: the drawing may be incomplete".into()),
        None => None,
    };
    Ok((tags, warning.into_iter().collect()))
}

/// The unit of `$INSUNITS` code `code` and the scale that shows the drawing 1:1 in it.
fn default_ratio(h: &reader::Header) -> (Unit, f64) {
    if let Some((_, u)) = INSUNITS.iter().find(|(c, _)| i64::from(*c) == h.insunits) {
        return (*u, 1.0);
    }
    match build::insunits_points(h.insunits) {
        Some(pt) => (Unit::Millimeters, Unit::Millimeters.points() / pt),
        None if h.measurement == Some(0) => (Unit::Inches, 1.0),
        None => (Unit::Millimeters, 1.0),
    }
}

/// The name of `$INSUNITS` code `code`.
fn units_name(code: i64) -> &'static str {
    usize::try_from(code).ok().and_then(|i| UNITS_NAMES.get(i)).copied().unwrap_or("Unitless")
}

/// The names [`DxfInfo::units`] reports, indexed by `$INSUNITS` code.
pub const UNITS_NAMES: [&str; 25] = [
    "Unitless",
    "Inches",
    "Feet",
    "Miles",
    "Millimeters",
    "Centimeters",
    "Meters",
    "Kilometers",
    "Microinches",
    "Mils",
    "Yards",
    "Angstroms",
    "Nanometers",
    "Microns",
    "Decimeters",
    "Decameters",
    "Hectometers",
    "Gigameters",
    "Astronomical units",
    "Light years",
    "Parsecs",
    "US survey feet",
    "US survey inches",
    "US survey yards",
    "US survey miles",
];

/// Read what `bytes` holds: its version, units, layouts and layers.
pub fn info(bytes: &[u8]) -> Result<DxfInfo, String> {
    let (tags, _) = tags(bytes)?;
    let d = reader::Drawing::read(craft_dxf::model::Document::read(&tags));
    if d.sections == 0 {
        return Err("not a DXF drawing".into());
    }
    let h = &d.header;
    let (unit, scale) = default_ratio(h);
    // A DWG's own version: the DXF it converts to can be newer (an R12 DWG converts to an R13 DXF).
    let acadver = craft_dwg::version(bytes).unwrap_or_else(|| h.acadver.clone());
    let version = DxfVersion::ALL.into_iter().find(|v| v.acadver() == acadver).map_or(acadver, |v| v.id().to_string());
    Ok(DxfInfo {
        version,
        units: units_name(h.insunits).into(),
        layouts: d.layouts.iter().map(|l| l.name.clone()).collect(),
        layers: d.layers.iter().map(|l| l.name.clone()).collect(),
        xrefs: xref::named(&d).into_iter().map(|(_, name, path, _)| Xref { name, path: path.unwrap_or_default() }).collect(),
        unit,
        scale,
    })
}

/// Import a DXF or DWG drawing with `o`; its external references are left out as not found.
pub fn import(bytes: &[u8], o: &ImportOptions) -> Result<Imported, String> {
    import_with(bytes, o, &Xrefs::none())
}

/// Import a DXF or DWG drawing with `o`, reading the drawings its external references name
/// through `x`.
pub fn import_with(bytes: &[u8], o: &ImportOptions, x: &Xrefs<'_>) -> Result<Imported, String> {
    import_impl(bytes, o, x, false).map(|(imported, _)| imported)
}

/// Import a drawing, fitting it if the requested scale fails and returning the reason.
pub fn import_or_fitted(bytes: &[u8], o: &ImportOptions, x: &Xrefs<'_>) -> Result<(Imported, Option<String>), String> {
    import_impl(bytes, o, x, true)
}

fn import_impl(bytes: &[u8], o: &ImportOptions, x: &Xrefs<'_>, fit_on_refusal: bool) -> Result<(Imported, Option<String>), String> {
    let (w, h) = o.fit_to;
    if !(w > 0.0 && h > 0.0 && w.max(h) <= build::MAX_EXTENT) {
        return Err(format!("the artboard to fit must be a positive size up to {} pt", build::MAX_EXTENT));
    }
    if let Some(s) = o.scale
        && !(s.is_finite() && SCALE_RANGE.contains(&s))
    {
        return Err(format!("scale must be a number from {} to {}, not {s}", SCALE_RANGE.start(), SCALE_RANGE.end()));
    }
    let (tags, mut notes) = tags(bytes)?;
    let mut d = reader::Drawing::read(craft_dxf::model::Document::read(&tags));
    if d.sections == 0 {
        return Err("not a DXF drawing".into());
    }
    let mut loader = xref::Loader::new(o, x);
    loader.load(xref::named(&d), None, x.path, "", 0);
    let xref::Loader { files, missing, warnings: xref_notes, .. } = loader;
    let read_xrefs = files.iter().map(|f| (f.name.clone(), f.path.clone())).collect();
    let drawings = files.iter().map(|f| reader::Drawing::read(craft_dxf::model::Document::read(&f.tags))).collect();
    xref::attach(&mut d, &files, drawings);
    notes.extend(xref_notes);
    notes.extend(files.iter().flat_map(|f| f.notes.iter().cloned()));
    let layout = match &o.layout {
        None => d.layouts.first(),
        Some(name) => d.layout(name),
    };
    let Some(layout) = layout else {
        let names: Vec<&str> = d.layouts.iter().map(|l| l.name.as_str()).collect();
        return Err(format!("the drawing has no layout `{}` (it has {})", o.layout.as_deref().unwrap_or_default(), names.join(", ")));
    };
    let (unit, scale) = default_ratio(&d.header);
    let natural = unit.points() / scale;
    let ratio = match (o.unit, o.scale) {
        (None, None) => natural,
        (u, s) => u.unwrap_or(unit).points() / s.unwrap_or(1.0),
    };
    let ((mut document, mut warnings), refused) = match build::Build::new(&d, o).run(layout, natural, ratio) {
        Ok(built) => (built, None),
        Err(why) if fit_on_refusal && !o.fit => {
            let fitted = ImportOptions { fit: true, ..o.clone() };
            (build::Build::new(&d, &fitted).run(layout, natural, ratio)?, Some(why))
        }
        Err(why) => return Err(why),
    };
    document.units = if o.fit || refused.is_some() { unit } else { o.unit.unwrap_or(unit) };
    warnings.extend(notes);
    document.limit_depth_noting(&mut warnings);
    Ok((Imported { document, warnings, missing_xrefs: missing, read_xrefs }, refused))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_annotation;
#[cfg(test)]
mod tests_dwg;
#[cfg(test)]
mod tests_image;
#[cfg(test)]
mod tests_region;
#[cfg(test)]
mod tests_xref;
