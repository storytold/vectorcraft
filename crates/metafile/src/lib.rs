//! Windows metafiles: hand-written EMF and WMF writers and readers, and a QuickDraw picture (PICT)
//! writer and reader.
//!
//! [`export`] writes the visible art over one region of a document (an artboard) as a metafile,
//! and [`export_regions`] one metafile per region:
//!
//! - **EMF**: paths keep their Bézier curves, fills are solid brushes, strokes geometric pens with
//!   their width, caps, joins, miter limit and dashes; strokes a pen can't draw (aligned inside or
//!   outside, width profiles, arrowheads) are their filled outlines and brush strokes their brush
//!   art. Clipping masks clip, type is written as glyph outlines, images keep their pixels (with
//!   their transparency, and in the color of the fill they are colored with), gradients become
//!   images clipped to what they paint and pattern fills their tiles clipped to the shape. The
//!   header's frame is the region in 0.01 mm.
//! - **WMF**: the same art with curves flattened into polygons and 16-bit coordinates, behind a
//!   placeable header that gives the size; WMF has no clipping paths, transparency, dashes on wide
//!   lines or gradients, so clipped art is written whole, images over white, dashes as separate
//!   lines and gradients and patterns as one colour (each loss comes back as a warning).
//! - **PICT**: the art WMF gets, as a QuickDraw version 2 picture in device units of up to 16 to a
//!   point: fills are polygons cut to the picture's frame, strokes their filled outlines, and images
//!   24-bit pixel maps over white (see `pict`).
//!
//! In all three, opaque white art in Difference or Exclusion becomes an inversion of the art below it under
//! the conditions in `docs/mcp.md`. All other art in a blending mode is written as it shows over nothing,
//! with a warning.
//!
//! [`import`] reads either format (an EMF with its EMF+ records too, through `craft_metafile`)
//! into a document of one artboard (the picture's frame) and one layer: paths with fills and
//! strokes, clipping, images and text. Records it doesn't read are skipped, with one warning.
//! A picture cut short by a reader limit, images and pattern brushes that can't be read, clips
//! that can't be applied and raster operations that can't be played each add a warning.
//! [`import_pict`] reads QuickDraw pictures (PICT, versions 1 and 2) into the same kind of
//! document, and [`import_cgm`] the first picture of a binary Computer Graphics Metafile (CGM).
//! For a file on disk, [`import_from`], [`import_pict_from`] and [`import_cgm_from`] keep a copy of
//! its first 64 KiB. They also hold one window of 64 KiB or the size of the largest record, whichever is larger.
//! They assemble an EMF inside a WMF and the parameters of a CGM element from multiple records.
//!
//! [`painted_layers`] gives the same walk's fills and strokes, layer by layer, to writers of other
//! formats.
//!
//! The app walks its document and maps its drawing operations to the shared writers.
#![doc(test(attr(deny(unsafe_code))))]

#[cfg(test)]
mod bytes;
mod dib;
mod encode;
mod import;
mod note_kind;
mod pict;
mod scene;
mod source;

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::Rect;
pub use note_kind::is_loss;
pub use source::ReadError;
use vectorcraft_doc::source::Source;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_effects::stroke::{STROKE_OUTLINE_LOBES, with_baked_lobe_fallbacks, with_lobe_fallback};

/// A metafile format: the Windows metafiles, and QuickDraw pictures, which [`export`] writes and
/// [`is_pict`] and [`import_pict`] read ([`sniff`] and [`import`] read only the Windows formats).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Enhanced Metafile (32-bit coordinates, Bézier curves, paths and clipping).
    Emf,
    /// Windows Metafile with a placeable header (16-bit coordinates, polygons).
    Wmf,
    /// QuickDraw picture, version 2, in a PICT file (16-bit coordinates, polygons).
    Pict,
}

impl Kind {
    /// The format id (`emf`, `wmf`, `pict`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Emf => "emf",
            Self::Wmf => "wmf",
            Self::Pict => "pict",
        }
    }
}

/// The metafile format `bytes` start like, if any.
pub fn sniff(bytes: &[u8]) -> Option<Kind> {
    craft_metafile::sniff(bytes).map(|kind| match kind {
        craft_metafile::Kind::Emf => Kind::Emf,
        craft_metafile::Kind::Wmf => Kind::Wmf,
    })
}

/// A written metafile.
#[derive(Clone, Debug, Default)]
pub struct Output {
    pub bytes: Vec<u8>,
    /// What was approximated or left out.
    pub warnings: Vec<String>,
    /// Whether one of `warnings` is about a difference from the art that can be seen: transparency
    /// written opaque or a blending mode left out, but not type written as outlines. The stroke
    /// outline warning does not count, since pictures in every format draw those strokes the same.
    pub changes_look: bool,
}

/// Write the visible art of `doc` over `region` (document space: its top-left corner is the
/// picture's origin, its size the picture's) as `kind`. Live geometry effects are applied first,
/// in symbols' art too, where each instance places that art (EMF clips 9-slice cells, WMF does
/// not); template layers, hidden objects and guides are left out. Raster effects should be turned
/// into images before (the engine does); the ones left are reported and left out.
pub fn export(doc: &Document, region: Rect, kind: Kind) -> Result<Output, String> {
    Ok(export_regions(doc, &[region], kind)?.pop().unwrap_or_default())
}

/// The error [`export_regions`] returns for `regions`, without writing anything: a region whose
/// corners are not all finite, or that has no width or no height, is empty. Corners in either
/// order are allowed.
pub fn check_regions(regions: &[Rect]) -> Result<(), String> {
    let empty = |r: Rect| ![r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()) || r.width() <= 0.0 || r.height() <= 0.0;
    if regions.iter().any(|r| empty(r.abs())) {
        return Err("the export region is empty".into());
    }
    Ok(())
}

/// [`check_regions`] for `kind`: a PICT picture's frame is also at most 32,767 points on a side.
pub fn check_regions_for(regions: &[Rect], kind: Kind) -> Result<(), String> {
    check_regions(regions)?;
    if kind == Kind::Pict {
        regions.iter().try_for_each(|r| pict::check_region(r.abs()))?;
    }
    Ok(())
}

/// Write the visible art of `doc` over each of `regions` as `kind`, one metafile per region in the
/// same order, each as [`export`] writes it over that region. The live effects are applied once
/// for all of them. When any region is empty (or, for PICT, over 32,767 points on a side),
/// nothing is written and the result is an error.
pub fn export_regions(doc: &Document, regions: &[Rect], kind: Kind) -> Result<Vec<Output>, String> {
    export_regions_with(
        doc,
        regions,
        kind,
        |doc| {
            // The scene writes layers that do not print and leaves hidden layers and objects and
            // opacity masks out. Only EMF files hold pattern tiles.
            let layers = vectorcraft_effects::WrittenLayers { non_printing: true, tiles: kind == Kind::Emf, ..Default::default() };
            vectorcraft_effects::bake_document_placing_symbols(&vectorcraft_brush::with_placed_brushes(doc), kind == Kind::Emf, layers)
        },
        write_region,
    )
}

/// Write the regions with the given shared baking and per-region writing steps.
fn export_regions_with(
    doc: &Document,
    regions: &[Rect],
    kind: Kind,
    bake: impl FnOnce(&Document) -> Option<Document>,
    write: impl Fn(&Document, Rect, Kind) -> Result<Output, String>,
) -> Result<Vec<Output>, String> {
    check_regions_for(regions, kind)?;
    if regions.is_empty() {
        return Ok(Vec::new());
    }
    let _profiles = vectorcraft_render::keep_cmyk_profiles();
    let drawn = doc.with_open_fills_hidden();
    let baked = with_baked_lobe_fallbacks(|| bake(&drawn));
    let doc = baked.as_ref().unwrap_or(&drawn);
    regions
        .iter()
        .map(|r| {
            let (out, fallback) = with_lobe_fallback(|| write(doc, r.abs(), kind));
            let mut out = out?;
            if fallback {
                out.warnings.push(STROKE_OUTLINE_LOBES.into());
            }
            Ok(out)
        })
        .collect()
}

/// Write one region after baking.
fn write_region(doc: &Document, region: Rect, kind: Kind) -> Result<Output, String> {
    let (ops, mut warnings) = scene_for(doc, region, kind).run();
    let bytes = encode::write(ops, region, kind, doc.info_title(), &mut warnings)?;
    let changes_look = warnings.iter().any(|w| !scene::keeps_look(w));
    Ok(Output { bytes, warnings, changes_look })
}

/// The scene of `doc` over `region` as the writer of `kind` takes it.
fn scene_for(doc: &Document, region: Rect, kind: Kind) -> scene::Scene<'_> {
    scene::Scene::new(doc, region, kind == Kind::Emf)
        .with_outlined_pen(kind == Kind::Pict)
        .with_inversions(encode::units_per_point(region, kind), encode::most_units(kind))
}

/// A fill or a stroke of the visible art, in document space ([`painted_layers`]).
#[derive(Clone, Debug)]
pub enum Painted {
    Fill {
        path: craft_geom::BezPath,
        rule: craft_geom::FillRule,
        rgb: [u8; 3],
        /// The solid paint `rgb` comes from (`None`: the one colour of a gradient or pattern).
        paint: Option<vectorcraft_color::Paint>,
    },
    Stroke {
        path: craft_geom::BezPath,
        rgb: [u8; 3],
        /// The solid paint `rgb` comes from (`None`: the one colour of a gradient or pattern).
        paint: Option<vectorcraft_color::Paint>,
        /// Points.
        width: f64,
        cap: vectorcraft_doc::LineCap,
        join: vectorcraft_doc::LineJoin,
        /// The miter limit, as a multiple of the width.
        miter: f64,
        /// A dash pattern that draws dashes (points).
        dash: Option<vectorcraft_doc::Dash>,
    },
    /// An open path that Document Setup leaves unfilled and that has no stroke.
    Nothing { path: craft_geom::BezPath },
}

/// The visible art of a document, layer by layer ([`painted_layers`]).
#[derive(Clone, Debug, Default)]
pub struct PaintedLayers {
    /// Each top-level layer's name (empty when it has none) and its fills and strokes in
    /// paint order, in the document's order of layers (the bottom layer first).
    pub layers: Vec<(String, Vec<Painted>)>,
    /// What was approximated or left out, as the WMF writer reports it.
    pub warnings: Vec<String>,
    /// Visible images that could be decoded were left out (one that can't be decoded has its own
    /// warning).
    pub images: bool,
    /// The lists hold paths of a group of the document that does not clip. The groups in the art of
    /// symbols, brushes and live objects do not count.
    pub groups: bool,
    /// The swatches the paints name: the document's, and those of the documents it places. Each solid
    /// color is as the document shows it ([`vectorcraft_doc::inks::shown_solid`]).
    pub swatches: Vec<vectorcraft_color::Swatch>,
}

/// The visible art of `doc` over `region` as fills and strokes, one list for each top-level
/// layer, taken as the WMF writer takes it: live effects applied, type as glyph outlines,
/// gradients and patterns as one colour, clipping masks not applied, and strokes a pen can't draw
/// (aligned inside or outside, width profiles, arrowheads, tight curves whose inner lobes are
/// trimmed) as their filled outlines. Images are left out. An empty region is an error.
pub fn painted_layers(doc: &Document, region: Rect) -> Result<PaintedLayers, String> {
    let (out, fallback) = with_lobe_fallback(|| painted_layers_inner(doc, region));
    let mut out = out?;
    if fallback {
        out.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    Ok(out)
}

/// Bake the live effects and collect shapes by layer.
fn painted_layers_inner(doc: &Document, region: Rect) -> Result<PaintedLayers, String> {
    check_regions(&[region])?;
    let layers = vectorcraft_effects::WrittenLayers { non_printing: true, ..Default::default() };
    let mut groups = HashSet::new();
    plain_groups(&doc.layers, &mut groups);
    let drawn = doc.with_open_fills_hidden();
    let baked = vectorcraft_effects::bake_document_placing_symbols(&vectorcraft_brush::with_placed_brushes(&drawn), false, layers);
    let doc = baked.as_ref().unwrap_or(&drawn);
    let (by_layer, mut warnings, groups) = scene::Scene::new(doc, region.abs(), false).with_groups(groups).run_by_layer();
    let mut out = PaintedLayers { groups, ..PaintedLayers::default() };
    for (layer, ops) in doc.layers.iter().zip(by_layer) {
        let mut painted = Vec::with_capacity(ops.len());
        for op in ops {
            match op {
                scene::Op::Fill { path, rule, rgb, paint, .. } => painted.push(Painted::Fill { path, rule, rgb, paint }),
                // This scene has no inversions: it leaves the art that would be one white.
                scene::Op::Invert { path, rule } => painted.push(Painted::Fill { path, rule, rgb: [255; 3], paint: None }),
                scene::Op::Stroke { path, pen } => painted.push(Painted::Stroke {
                    path,
                    rgb: pen.rgb,
                    paint: pen.paint,
                    width: pen.width,
                    cap: pen.cap,
                    join: pen.join,
                    miter: pen.miter,
                    dash: pen.dash,
                }),
                scene::Op::Unpainted { path } => painted.push(Painted::Nothing { path }),
                scene::Op::Image { .. } => out.images = true,
                scene::Op::Clip { .. } | scene::Op::Unclip => {}
            }
        }
        out.layers.push((layer.name.clone().unwrap_or_default(), painted));
    }
    // The images are left out, so how a distorted one would have been written does not apply. An
    // image that can't be decoded keeps its warning: it is missing either way.
    warnings.retain(|w| !scene::IMAGE_NOTES.contains(&w.as_str()));
    out.warnings = warnings;
    out.swatches = doc.swatches_iter().map(|s| shown_swatch(doc, s)).collect();
    Ok(out)
}

/// Adds the ids of the groups in `nodes` that do not clip, at any depth of layers and groups. Baking
/// keeps the id of a group on the art it makes of it.
fn plain_groups(nodes: &[Arc<Node>], ids: &mut HashSet<NodeId>) {
    for n in nodes {
        if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &n.kind {
            if matches!(n.kind, NodeKind::Group { clip: false, .. }) {
                ids.insert(n.id);
            }
            plain_groups(children, ids);
        }
    }
}

/// Swatch `s` with a solid color as `doc` shows it ([`vectorcraft_doc::inks::shown_solid`]).
fn shown_swatch(doc: &Document, s: &vectorcraft_color::Swatch) -> vectorcraft_color::Swatch {
    let mut s = s.clone();
    if let vectorcraft_color::Paint::Solid { color, .. } = &mut s.paint {
        *color = vectorcraft_doc::inks::shown_solid(doc, color);
    }
    s
}

/// A metafile read into a document.
#[derive(Clone, Debug)]
pub struct Imported {
    pub document: Document,
    pub kind: Kind,
    /// What was approximated or skipped.
    pub warnings: Vec<String>,
}

/// Read an EMF or WMF file (with or without a placeable header) into a document whose one
/// artboard is the picture's frame.
pub fn import(bytes: &[u8]) -> Result<Imported, String> {
    import_from(Source::Borrowed(bytes)).map_err(|e| e.to_string())
}

/// [`import`] of a file that is read one record at a time.
pub fn import_from(source: Source<'_>) -> Result<Imported, ReadError> {
    let mut i = to_scale(source)?;
    keep_strokes_in_range(&mut i.document);
    Ok(i)
}

/// [`import`] for a caller that scales the art: the weights and dashes of its strokes are the
/// picture's, also past the ranges a document takes. The caller keeps them in range once the art
/// is scaled ([`vectorcraft_doc::Node::keep_strokes_in_range`]).
pub fn import_to_scale(bytes: &[u8]) -> Result<Imported, String> {
    to_scale(Source::Borrowed(bytes)).map_err(|e| e.to_string())
}

fn to_scale(source: Source<'_>) -> Result<Imported, ReadError> {
    let mut i = source::finished(source, import::import(source))?;
    i.document.limit_depth_noting(&mut i.warnings);
    Ok(i)
}

/// Keep the strokes of a picture read into `doc` within the ranges a document takes.
fn keep_strokes_in_range(doc: &mut Document) {
    for layer in &mut doc.layers {
        std::sync::Arc::make_mut(layer).keep_strokes_in_range();
    }
}

/// A QuickDraw picture read into a document.
#[derive(Clone, Debug)]
pub struct Picture {
    pub document: Document,
    /// What was approximated or skipped.
    pub warnings: Vec<String>,
}

/// Do `bytes` hold a QuickDraw picture (version 1 or 2), after a PICT file's 512 bytes of
/// application data or on their own?
pub fn is_pict(bytes: &[u8]) -> bool {
    craft_metafile::is_pict(bytes)
}

/// Read a QuickDraw picture (version 1 or 2; a PICT file, or a picture on its own) into a document
/// whose one artboard is the picture's frame.
pub fn import_pict(bytes: &[u8]) -> Result<Picture, String> {
    import_pict_from(Source::Borrowed(bytes)).map_err(|e| e.to_string())
}

/// [`import_pict`] of a file that is read opcode by opcode.
pub fn import_pict_from(source: Source<'_>) -> Result<Picture, ReadError> {
    let mut p = source::finished(source, import::import_pict(source))?;
    p.document.limit_depth_noting(&mut p.warnings);
    keep_strokes_in_range(&mut p.document);
    Ok(p)
}

/// Do `bytes` start like a binary CGM: BEGIN METAFILE, then METAFILE VERSION?
pub fn is_cgm(bytes: &[u8]) -> bool {
    craft_metafile::is_cgm(bytes)
}

/// Read the first picture of a binary Computer Graphics Metafile (CGM, ISO/IEC 8632-3) into a
/// document whose one artboard is the picture's VDC extent.
pub fn import_cgm(bytes: &[u8]) -> Result<Picture, String> {
    import_cgm_from(Source::Borrowed(bytes)).map_err(|e| e.to_string())
}

/// [`import_cgm`] of a file that is read one element at a time.
pub fn import_cgm_from(source: Source<'_>) -> Result<Picture, ReadError> {
    let mut p = source::finished(source, import::import_cgm(source))?;
    p.document.limit_depth_noting(&mut p.warnings);
    keep_strokes_in_range(&mut p.document);
    Ok(p)
}

#[cfg(test)]
mod tests;
