//! Stroked letters whose glyph has contours that overlap. Outlining such type gives the outside of the
//! glyph, since the stroke runs along it
//! ([`stroke_boundary`](vectorcraft_render::effects::stroke_boundary)), so the shape has other contours than
//! the glyph and matches none. The stroked outlines that match nothing are compared here with the outsides of
//! the glyphs of the fonts compared, exactly.

use std::collections::HashSet;
use std::sync::Arc;

use kurbo::{BezPath, PathEl, Shape};
use vectorcraft_text::retype::{GlyphMatch, MAX_ELEMENTS, RetypeIndex, Script, glyphs_of_several_contours, is_plain};
use vectorcraft_text::{FontDb, FontFace};

use super::super::Result;
use super::{Piece, inks};

/// The glyphs drawn to compare their hulls, at most, shared out equally among the fonts.
const MAX_DRAWN: usize = 1 << 17;

/// The attempts to work out a glyph's outside, at most.
const MAX_OUTSIDES: usize = 4096;

/// Two shapes whose [`roundness`] is this close, as a share of it, may be one shape in another size and turn.
const SAME_HULL: f64 = 0.005;

/// The stroked outlines read as the outside of a glyph.
#[derive(Default)]
pub(super) struct Outsides {
    /// The number of each such piece, and the glyphs it matches.
    pub(super) found: Vec<(usize, Vec<GlyphMatch>)>,
    /// Whether a limit left any glyphs out.
    pub(super) limited: bool,
    /// Whether a limit left out glyphs that an outline without a match may match.
    pub(super) limited_unmatched: bool,
    /// The number of each piece compared, those that match nothing included.
    compared: Vec<usize>,
}

impl Outsides {
    /// Gives each of these pieces its glyphs in `found`, as one part, unless `found` holds exact matches for it.
    pub(super) fn fill(&self, found: &mut [Vec<Vec<GlyphMatch>>]) {
        for (piece, glyphs) in &self.found {
            if let Some(parts) = found.get_mut(*piece).filter(|parts| no_exact(parts)) {
                *parts = vec![glyphs.clone()];
            }
        }
    }

    /// Whether piece number `piece` is one of these.
    pub(super) fn holds(&self, piece: usize) -> bool {
        self.found.iter().any(|(i, _)| *i == piece)
    }

    /// Whether a limit left out glyphs for a piece compared that is none of `united`, the pieces read as
    /// united letters: such a piece is several glyphs and not the outside of one.
    pub(super) fn limited_beside(&self, united: &HashSet<usize>) -> bool {
        self.limited && self.compared.iter().any(|piece| !united.contains(piece))
    }
}

/// Whether the shape with the candidates `parts` matches no glyph exactly.
pub(super) fn no_exact(parts: &[Vec<GlyphMatch>]) -> bool {
    !parts.iter().flatten().any(|m| m.exact)
}

/// The stroked outlines of `pieces` whose number is `open` that match the outside of a glyph of `faces`, among
/// the characters of `script` alone when one is given. No glyph is drawn when there is none to compare.
pub(super) fn read(db: &FontDb, pieces: &[Piece], open: impl Fn(usize) -> bool, faces: &[Arc<FontFace>], script: Option<Script>) -> Result<Outsides> {
    read_with_outside_limit(db, pieces, open, faces, script, MAX_OUTSIDES)
}

/// [`read`], with at most `max_outsides` attempts to work out an outside.
fn read_with_outside_limit(
    db: &FontDb,
    pieces: &[Piece],
    open: impl Fn(usize) -> bool,
    faces: &[Arc<FontFace>],
    script: Option<Script>,
    max_outsides: usize,
) -> Result<Outsides> {
    let stroked = |pc: &Piece| pc.image.is_none() && !matches!(pc.appearance.stroke_paint(), vectorcraft_color::Paint::None);
    let wanted: Vec<(usize, &Piece, f64)> = pieces
        .iter()
        .enumerate()
        .filter(|(i, pc)| stroked(pc) && open(*i) && !is_plain(&pc.path))
        .filter_map(|(i, pc)| Some((i, pc, roundness(&pc.path)?)))
        .collect();
    if wanted.is_empty() || faces.is_empty() {
        return Ok(Outsides::default());
    }
    let mut limited = false;
    let mut attempts = 0;
    let mut outsides = vec![];
    for face in faces {
        vectorcraft_doc::cancel::check()?;
        for (drawn, (gid, ch)) in glyphs_of_several_contours(db, face, script).into_iter().enumerate() {
            if drawn >= MAX_DRAWN / faces.len() {
                limited = true;
                break;
            }
            let outline = db.outline_uncached(face, gid);
            let Some(own) = roundness(&outline) else { continue };
            if !wanted.iter().any(|(_, _, shape)| (own - shape).abs() <= SAME_HULL * shape) {
                continue;
            }
            if attempts >= max_outsides {
                limited = true;
                break;
            }
            vectorcraft_doc::cancel::check()?;
            attempts += 1;
            if let Some(outside) = vectorcraft_render::effects::stroke_boundary(&outline) {
                outsides.push((face.clone(), gid, ch, outside));
            }
        }
    }
    let index = RetypeIndex::of_outlines(outsides);
    let mut found = vec![];
    for (i, pc, _) in &wanted {
        vectorcraft_doc::cancel::check()?;
        let glyphs = super::candidates(&[&index], &pc.path, false, false, pc.filled.then_some(pc.nonzero), 0.0);
        if !glyphs.is_empty() {
            found.push((*i, glyphs));
        }
    }
    let limited_unmatched = limited && found.len() < wanted.len();
    let compared = wanted.iter().map(|(i, _, _)| *i).collect();
    Ok(Outsides { found, limited, limited_unmatched, compared })
}

/// The area of the convex hull of `path` over the square of the hull's length, independent of size,
/// position, and rotation. A glyph whose contours of opposite direction cancel ink at the edge of its hull
/// is not found because its outside has a different hull. `None` for an outline too large to match or without area.
fn roundness(path: &BezPath) -> Option<f64> {
    if path.elements().len() > MAX_ELEMENTS || !path.is_finite() {
        return None;
    }
    let bounds = path.bounding_box();
    let fine = bounds.width().max(bounds.height()) * 5e-4;
    if !(fine.is_finite() && fine > 0.0) {
        return None;
    }
    let mut points = vec![];
    kurbo::flatten(path.iter(), fine, |el| {
        if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
            points.push(p);
        }
    });
    let (area, length) = inks::hull_size(points);
    let roundness = area / (length * length);
    (roundness.is_finite() && roundness > 0.0).then_some(roundness)
}

#[cfg(test)]
#[path = "retype_outside_tests.rs"]
mod tests;
