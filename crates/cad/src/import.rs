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
//! - `parts`: the drawing's tags, read in parts from its file.
//! - `refs`: what entities look up in their drawing: styles and blocks by handle, how points show.
//! - `entity`: entities to items (geometry and properties); `mark` the points, `leader` the leaders
//!   and multileaders, `mline` the multilines.
//! - `curve`: bulges, arcs, ellipses and NURBS as Bézier paths.
//! - `hatch`: pattern hatches' lines and gradient hatches' fills.
//! - `outline`: fills written as outlines and a hatch, as one filled path.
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
mod outline;
mod parts;
mod reader;
mod refs;
mod text;
mod xref;

use vectorcraft_doc::source::{READ_STEP, Source};
use vectorcraft_doc::{Document, Unit, cancel};

use parts::{Parts, Room, Want};

pub use reader::BINARY_SENTINEL;
pub use xref::{MAX_XREF_BYTES, MAX_XREF_FILES, MAX_XREF_LOOKUPS, MAX_XREF_NAME, Xref, XrefData, XrefFile, Xrefs, xref_lookups};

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
    /// The names of the external references whose files were looked for, found or not. A reference past
    /// the limits ([`xref_lookups`]) isn't, though `missing_xrefs` can list it.
    pub checked_xrefs: Vec<String>,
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

/// The steps in which reading a drawing reports its progress ([`READ_STEP`]).
pub(crate) const STEPS: u64 = 1000;

/// Reports the progress of one pass of the read: a part of [`STEPS`], told as so many bytes of the file,
/// as the reports of the file itself are.
pub(crate) struct Steps {
    /// How many bytes the file has.
    size: u64,
    from: u64,
    to: u64,
    /// The last step reported.
    last: Option<u64>,
}

impl Steps {
    pub fn new(size: u64, from: u64, to: u64) -> Self {
        Self { size, from, to, last: None }
    }

    /// `done` of `total` of the pass is done. Reported once for each of the [`STEPS`].
    pub fn at(&mut self, done: u64, total: u64) {
        let step = self.from + self.to.saturating_sub(self.from).saturating_mul(done.min(total)) / total.max(1);
        if self.last.replace(step) != Some(step) {
            cancel::progress(self.size.saturating_mul(step) / STEPS, self.size, READ_STEP);
        }
    }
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
    info_of(Source::Borrowed(bytes))
}

/// [`info`] of the drawing in `source`, which can be on disk. The entities are not kept in memory.
/// For a file on disk, the caller must call [`Source::finish`] afterward, even if the read fails.
/// It returns an error if the file changed during the read.
pub fn info_of(source: Source<'_>) -> Result<DxfInfo, String> {
    let parts = Parts::read(source, Room::default(), Want::Info)?;
    let d = reader::Drawing::read(parts.document());
    if d.sections == 0 {
        return Err("not a DXF drawing".into());
    }
    let h = &d.header;
    let (unit, scale) = default_ratio(h);
    // A DWG's own version: the DXF it converts to can be newer (an R12 DWG converts to an R13 DXF).
    let acadver = craft_dwg::version(source.head()).unwrap_or_else(|| h.acadver.clone());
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
    import_from(Source::Borrowed(bytes), o, x)
}

/// [`import_with`] of the drawing in `source`, which can be on disk. It is read in parts: the header,
/// tables, objects and blocks stay in memory, and the entities of a large drawing are read a batch at
/// a time. The read reports [`READ_STEP`] steps, and ends with an error once it is canceled
/// ([`vectorcraft_doc::cancel`]).
/// For a file on disk, the caller must call [`Source::finish`] afterward, even if the read fails.
/// It returns an error if the file changed during the read.
pub fn import_from(source: Source<'_>, o: &ImportOptions, x: &Xrefs<'_>) -> Result<Imported, String> {
    import_impl(source, o, x, false, Room::default()).map(|(imported, _)| imported)
}

/// Import a drawing as [`import_from`] does, fitting it if the requested scale fails and returning the reason.
pub fn import_or_fitted(source: Source<'_>, o: &ImportOptions, x: &Xrefs<'_>) -> Result<(Imported, Option<String>), String> {
    import_impl(source, o, x, true, Room::default())
}

fn import_impl(source: Source<'_>, o: &ImportOptions, x: &Xrefs<'_>, fit_on_refusal: bool, room: Room) -> Result<(Imported, Option<String>), String> {
    let (w, h) = o.fit_to;
    if !(w > 0.0 && h > 0.0 && w.max(h) <= build::MAX_EXTENT) {
        return Err(format!("the artboard to fit must be a positive size up to {} pt", build::MAX_EXTENT));
    }
    if let Some(s) = o.scale
        && !(s.is_finite() && SCALE_RANGE.contains(&s))
    {
        return Err(format!("scale must be a number from {} to {}, not {s}", SCALE_RANGE.start(), SCALE_RANGE.end()));
    }
    let parts = Parts::read(source, room, Want::Art)?;
    let mut notes = parts.notes.clone();
    let mut d = reader::Drawing::read(parts.document());
    if d.sections == 0 {
        return Err("not a DXF drawing".into());
    }
    let mut loader = xref::Loader::new(o, x, room);
    // The progress is that of the drawing itself.
    cancel::quiet(|| loader.load(&xref::named(&d), xref::Holder::imported(x.path)));
    if cancel::is_cancelled() {
        return Err(parts::CANCELED.into());
    }
    let xref::Loader { files, missing, checked, warnings: xref_notes, by_memory, .. } = loader;
    let read_xrefs = files.iter().map(|f| (f.name.clone(), f.path.clone())).collect();
    let drawings = xref::drawings(&files, xref::UNCHECKED_MEMORY, by_memory)?;
    xref::attach(&mut d, &files, drawings)?;
    notes.extend(xref_notes);
    notes.extend(files.iter().flat_map(|f| f.drawing.parts.notes.iter().cloned()));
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
    // The drawings it references are read in chunks of their own.
    let dxf_bytes = files.iter().fold(parts.dxf_bytes(), |n, f| n.saturating_add(f.drawing.parts.dxf_bytes()));
    let built = build::Build::new(&d, o).in_chunks(parts.chunks(dxf_bytes)).run(layout, &parts, (natural, ratio), fit_on_refusal)?;
    let build::Built { mut document, mut warnings, refused } = built;
    // A drawing read in one pass has reported that pass only.
    cancel::progress(source.len(), source.len(), READ_STEP);
    if cancel::is_cancelled() {
        return Err(parts::CANCELED.into());
    }
    document.units = if o.fit || refused.is_some() { unit } else { o.unit.unwrap_or(unit) };
    warnings.extend(notes);
    document.limit_depth_noting(&mut warnings);
    Ok((Imported { document, warnings, missing_xrefs: missing, read_xrefs, checked_xrefs: checked }, refused))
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
mod tests_parts;
#[cfg(test)]
mod tests_region;
#[cfg(test)]
mod tests_xref;
