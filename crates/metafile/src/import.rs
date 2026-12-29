//! The metafile readers. EMF (with its EMF+ records) and WMF files, and QuickDraw pictures (PICT),
//! and binary CGM files are read by `craft_metafile`, and `picture` turns what they draw into
//! document objects.
//!
//! Fills and strokes become paths with a fill and a stroke; lines drawn one after another with the
//! same pen join into one path. Clips become clipping groups around what they clip. Images keep
//! their pixels (as PNG), text becomes point type in the font the file names.

mod cut;
mod picture;

#[cfg(test)]
pub(crate) use picture::PICT_TRUNCATED;

use craft_geom::{BezPath, PathEl, Point, Rect, Shape};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::source::{Chunks, Source};

use crate::ReadError;

/// How many bytes of a file get [`MAX_NODES`], the pixels of brush tiles and the limits of the reader (4 MiB).
/// The shortest record or element that draws an object takes a few bytes, so ordinary art keeps within the
/// limits.
const CHUNK_BYTES: u64 = 4 << 20;
/// Most objects an import makes for each chunk of the file (a hostile file can't exhaust memory with
/// them). Past the first chunk's, the free memory is checked too.
const MAX_NODES: usize = 1 << 20;
/// Objects reaching further than this from the origin (points, well inside the canvas) are left
/// out: they come from damaged or hostile coordinates. Clips reaching further are cut to what they
/// clip.
const LIMIT: f64 = 1e6;
/// Width of a cosmetic pen (one pixel of a 96 ppi screen), points.
const HAIRLINE: f64 = 0.75;

const BAD_IMAGE: &str = "an image that couldn't be read was left out";
const FAR_AWAY: &str = "objects far outside the picture were left out";

/// Is `r` finite and within [`LIMIT`]?
fn sane(r: Rect) -> bool {
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite() && v.abs() <= LIMIT)
}

/// Is `path` one upright rectangle around the whole of `frame`? Writers clip to one first; it clips
/// nothing in the picture. A path of more than one figure is not one rectangle, even when its
/// figures run along the sides of a box. Nor is one figure that runs back over its own edges, so
/// that it encloses less than the whole box.
fn around(path: &BezPath, frame: Rect) -> bool {
    if path.elements().len() > 6 {
        return false;
    }
    let b = path.bounding_box();
    let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)];
    let near = |p: Point, q: Point| (p - q).hypot() <= 1e-6 * (1.0 + b.width().max(b.height()));
    // Each edge, the closing one included, runs along a side: from a corner to itself or to a
    // neighbor (corners are in order around the box), never across it.
    let along = |i: usize, j: usize| (i + 4 - j) % 4 != 2;
    let mut seen = [false; 4];
    let mut points = Vec::with_capacity(6);
    let (mut first, mut last) = (None, None);
    for e in path.elements() {
        let (p, start) = match e {
            PathEl::MoveTo(p) => (*p, true),
            PathEl::LineTo(p) => (*p, false),
            PathEl::ClosePath => break,
            _ => return false,
        };
        let Some(i) = corners.iter().position(|c| near(*c, p)) else { return false };
        if start {
            if first.is_some() {
                return false;
            }
            first = Some(i);
        } else if last.is_some_and(|l| !along(l, i)) {
            return false;
        }
        last = Some(i);
        seen[i] = true;
        points.push(corners[i]);
    }
    if let (Some(f), Some(l)) = (first, last)
        && !along(f, l)
    {
        return false;
    }
    // Every edge runs along a side, so the figure winds the same number of times around every
    // point inside the box: once, when its area is the box's.
    let twice_area: f64 = points.iter().zip(points.iter().cycle().skip(1)).map(|(p, q)| (*p - corners[0]).cross(*q - corners[0])).sum();
    if (twice_area.abs() - 2.0 * b.area()).abs() > 1e-6 * (1.0 + 2.0 * b.area()) {
        return false;
    }
    let b = b.inflate(0.5, 0.5);
    seen.iter().all(|s| *s) && b.contains(frame.origin()) && b.contains(Point::new(frame.x1, frame.y1))
}

fn rgb(c: [u8; 3]) -> Paint {
    Paint::solid(Color::rgb8(c[0], c[1], c[2]))
}

pub(crate) use picture::import;

/// The chunks of `source` that each get the limits of an import.
fn chunks(source: Source<'_>) -> Chunks {
    Chunks::of(source.len(), CHUNK_BYTES)
}

/// Read a QuickDraw picture (PICT, versions 1 and 2) through `craft_metafile`.
pub(crate) fn import_pict(source: Source<'_>) -> Result<crate::Picture, ReadError> {
    let mut pic = crate::source::Metafile::new(source, chunks(source))?.parse_pict_blended()?.map_err(|e| match e {
        craft_metafile::Error::NotPict => "not a PICT file".to_string(),
        _ => "the PICT file is damaged".to_string(),
    })?;
    let near = std::mem::take(&mut pic.picture.unplayed_raster_ops);
    let mut p = picture::convert(pic.picture, pic.blends, chunks(source))?;
    if near > 0 {
        p.warnings.push(if near == 1 {
            format!("{near} drawing in a transfer mode that VectorCraft can only approximate may look different")
        } else {
            format!("{near} drawings in a transfer mode that VectorCraft can only approximate may look different")
        });
    }
    Ok(p)
}

/// The longer side of a CGM picture without a metric scale, points (8 inches).
const CGM_SIDE: f64 = 576.0;

/// Read the first picture of a binary CGM (ISO/IEC 8632-3) through `craft_metafile`.
pub(crate) fn import_cgm(source: Source<'_>) -> Result<crate::Picture, ReadError> {
    let cgm = crate::source::Metafile::new(source, chunks(source))?.parse_cgm(CGM_SIDE)?.map_err(|e| e.to_string())?;
    let n = cgm.notes;
    let mut p = picture::convert(cgm.picture, vec![], chunks(source))?;
    let notes = [
        (n.fills_approximated, "hatch, pattern and interpolated fills were filled with their fill color"),
        (n.more_pictures, "the file holds more than one picture: only the first was read"),
        (n.cie_colors, "colors in a CIE color model were read as RGB"),
        (n.text_path, "text set to run left, up or down was set to run right"),
        (n.restricted_text, "restricted text was set at its character height without fitting it to its box"),
        (n.character_spacing, "character spacing was not applied"),
        (n.text_cut, "text past 16,384 characters in one string was cut"),
        (n.fonts_cut, "fonts past the first 256 of the font list were not read: their text uses the default font"),
        (n.append_attributes, "appended text that followed a change to the text's look was set as its text began"),
        (n.text_alignment, "text with continuous alignment was aligned left or on its baseline"),
        (n.marker_types, "markers of types other than dot, plus, asterisk, circle and cross were drawn as plus signs"),
        (n.unsupported_char_set, "text in a character set other than ASCII, Latin-1, UTF-8 and UTF-16 was read as Latin-1"),
    ];
    p.warnings.extend(notes.iter().filter(|(on, _)| *on).map(|(_, w)| (*w).to_string()));
    if n.damaged_elements > 0 {
        let k = n.damaged_elements;
        p.warnings.push(if k == 1 {
            format!("{k} drawing element cut short or describing no shape was left out")
        } else {
            format!("{k} drawing elements cut short or describing no shape were left out")
        });
    }
    Ok(p)
}
