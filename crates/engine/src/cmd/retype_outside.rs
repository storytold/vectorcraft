//! Stroked letters whose glyph has contours that overlap. Outlining such type gives the outside of the
//! glyph, since the stroke runs along it
//! ([`stroke_boundary`](vectorcraft_render::effects::stroke_boundary)), so the shape has other contours than
//! the glyph and matches none. The stroked outlines that match nothing are compared here with the outsides of
//! the glyphs of the fonts compared ([`read`]) and of the installed fonts a search reads ([`ByFace`]), exactly.

use std::collections::HashSet;
use std::sync::Arc;

use kurbo::{BezPath, PathEl, Shape};
use vectorcraft_text::retype::{GlyphMatch, MAX_ELEMENTS, MAX_FACES, RetypeIndex, Script, glyphs_of_several_contours, is_plain};
use vectorcraft_text::{FontDb, FontFace};

use super::super::Result;
use super::installed::Sought;
use super::{Piece, inks};

/// The glyphs [`read`] draws to compare their hulls, shared out equally among the fonts. Each font has at least
/// [`MAX_DRAWN_OF_FACE`] while fewer than [`MAX_DRAWN_IN_ALL`] are drawn.
const MAX_DRAWN: usize = 1 << 17;

/// The glyphs [`ByFace`] or [`read`] draws to compare their hulls, at most, in all: as many as one search of the
/// installed fonts draws for its other comparisons.
const MAX_DRAWN_IN_ALL: usize = 500_000;

/// Those a search draws of one font, at most: a font of thousands of ideographs leaves some to the fonts after it.
const MAX_DRAWN_OF_FACE: usize = 1 << 12;

/// The glyphs drawn of each of `faces` fonts compared together, at most.
fn share_of(faces: usize) -> usize {
    (MAX_DRAWN / faces.max(1)).max(MAX_DRAWN_OF_FACE)
}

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

    /// Adds what the pieces that these leave without a match match in other fonts.
    pub(super) fn extend(&mut self, other: Outsides) {
        self.found.extend(other.found);
        self.limited |= other.limited;
        self.compared.extend(other.compared);
    }

    /// Whether a limit left out glyphs that a piece compared without an exact match in `found` may match.
    pub(super) fn limited_unmatched(&self, found: &[Vec<Vec<GlyphMatch>>]) -> bool {
        self.limited && self.compared.iter().any(|piece| found.get(*piece).is_some_and(|parts| no_exact(parts)))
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

/// Whether `pc` is an outline with a stroke, which may be the outside of a glyph.
pub(super) fn is_stroked(pc: &Piece) -> bool {
    pc.image.is_none() && !matches!(pc.appearance.stroke_paint(), vectorcraft_color::Paint::None)
}

/// A glyph of a face, under its character, with its outside in font units.
type Outside = (Arc<FontFace>, u32, char, BezPath);

/// The outsides of the glyphs of `face` whose hull is that of one of the shapes of these `shapes` ([`roundness`]),
/// among the characters of `script` alone when one is given, and whether `drawn` (the glyphs left to draw) and
/// `attempts` (the outsides left to work out) were enough for all of them.
fn outsides_of(
    db: &FontDb,
    face: &Arc<FontFace>,
    script: Option<Script>,
    shapes: &[f64],
    drawn: &mut usize,
    attempts: &mut usize,
) -> Result<(Vec<Outside>, bool)> {
    let mut outsides = vec![];
    for (gid, ch) in glyphs_of_several_contours(db, face, script) {
        let Some(left) = drawn.checked_sub(1) else { return Ok((outsides, false)) };
        *drawn = left;
        let outline = db.outline_uncached(face, gid);
        // The number of contours is not known before for a face that no index keeps.
        if outline.subpaths().nth(1).is_none() {
            continue;
        }
        let Some(own) = roundness(&outline) else { continue };
        if !shapes.iter().any(|shape| (own - shape).abs() <= SAME_HULL * shape) {
            continue;
        }
        let Some(left) = attempts.checked_sub(1) else { return Ok((outsides, false)) };
        *attempts = left;
        vectorcraft_doc::cancel::check()?;
        if let Some(outside) = vectorcraft_render::effects::stroke_boundary(&outline) {
            outsides.push((face.clone(), gid, ch, outside));
        }
    }
    Ok((outsides, true))
}

/// The stroked shapes of one search, compared with the outsides of the glyphs of one face after another.
pub(super) struct ByFace {
    /// The number of each stroked shape and its [`roundness`].
    wanted: Vec<(usize, f64)>,
    /// The glyphs left to draw.
    drawn: usize,
    /// Those drawn of one face, at most.
    of_face: usize,
    /// The outsides left to work out.
    attempts: usize,
}

impl ByFace {
    /// For a search, which reads any number of faces.
    pub(super) fn new(shapes: &[Sought]) -> Self {
        let wanted = shapes.iter().enumerate().filter(|(_, s)| s.stroked && !is_plain(s.path)).filter_map(|(k, s)| Some((k, roundness(s.path)?)));
        Self { wanted: wanted.collect(), drawn: MAX_DRAWN_IN_ALL, of_face: MAX_DRAWN_OF_FACE, attempts: MAX_OUTSIDES }
    }

    /// For `faces` faces, each compared as far as [`read`] compares it among as many.
    pub(super) fn among(shapes: &[Sought], faces: usize) -> Self {
        Self { of_face: share_of(faces), ..Self::new(shapes) }
    }

    /// Which of `shapes` whose number is `open` are the outside of a glyph of `face`, by number, and whether every
    /// glyph was compared with them.
    pub(super) fn fits(
        &mut self,
        db: &FontDb,
        face: &Arc<FontFace>,
        shapes: &[Sought],
        script: Option<Script>,
        open: impl Fn(usize) -> bool,
    ) -> Result<(Vec<usize>, bool)> {
        let wanted: Vec<(usize, f64)> = self.wanted.iter().copied().filter(|(k, _)| open(*k)).collect();
        if wanted.is_empty() {
            return Ok((vec![], true));
        }
        let hulls: Vec<f64> = wanted.iter().map(|(_, own)| *own).collect();
        let share = self.drawn.min(self.of_face);
        let mut drawn = share;
        let (outsides, complete) = outsides_of(db, face, script, &hulls, &mut drawn, &mut self.attempts)?;
        self.drawn -= share - drawn;
        let index = RetypeIndex::of_outlines(outsides);
        let is_outside = |s: &Sought| !super::candidates(&[&index], s.path, false, false, s.fill, 0.0).is_empty();
        let fits = wanted.iter().map(|(k, _)| *k).filter(|k| shapes.get(*k).is_some_and(is_outside)).collect();
        Ok((fits, complete))
    }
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
    let wanted: Vec<(usize, &Piece, f64)> = pieces
        .iter()
        .enumerate()
        .filter(|(i, pc)| is_stroked(pc) && open(*i) && !is_plain(&pc.path))
        .filter_map(|(i, pc)| Some((i, pc, roundness(&pc.path)?)))
        .collect();
    if wanted.is_empty() || faces.is_empty() {
        return Ok(Outsides::default());
    }
    let hulls: Vec<f64> = wanted.iter().map(|(_, _, own)| *own).collect();
    let mut limited = false;
    let mut attempts = max_outsides;
    let mut left = MAX_DRAWN_IN_ALL;
    // One index holds at most `MAX_FACES` faces. All of them share the limits.
    let mut indexes = vec![];
    for group in faces.chunks(MAX_FACES) {
        let mut outsides = vec![];
        for face in group {
            vectorcraft_doc::cancel::check()?;
            // At least as many as a search draws of a font, which may have loaded this one for a late glyph.
            let share = share_of(faces.len()).min(left);
            let mut drawn = share;
            let (of_face, complete) = outsides_of(db, face, script, &hulls, &mut drawn, &mut attempts)?;
            left -= share - drawn;
            outsides.extend(of_face);
            limited |= !complete;
        }
        if !outsides.is_empty() {
            indexes.push(RetypeIndex::of_outlines(outsides));
        }
    }
    let indexes: Vec<&RetypeIndex> = indexes.iter().collect();
    let mut found = vec![];
    for (i, pc, _) in &wanted {
        vectorcraft_doc::cancel::check()?;
        let glyphs = super::candidates(&indexes, &pc.path, false, false, pc.filled.then_some(pc.nonzero), 0.0);
        if !glyphs.is_empty() {
            found.push((*i, glyphs));
        }
    }
    let compared = wanted.iter().map(|(i, _, _)| *i).collect();
    Ok(Outsides { found, limited, compared })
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
pub(super) mod tests;
