//! Letters of a placed image that touch trace as one part. If that part matches no whole glyph,
//! it is cut from top to bottom at the narrow places of its ink, across the image's own rows,
//! and read as two letters or more when every piece between two cuts is a glyph, matched as a whole
//! letter is ([`super::traced_candidates`]). The pieces are the part itself, cut, so together they
//! cover it. The letters of one part share a font, a size, a turn and a baseline: those of the
//! matched letters beside it in its row, when there are any.
//!
//! A part that fits a glyph in the fonts chosen for it is read as one letter. Of two split readings the
//! closer one is taken, and a part that reads about as well with other cuts stays in the image. Each cut runs
//! straight down the image, so letters that overlap by more than the tolerance, or that lean over
//! each other, stay in it too. How a part is cut and which reading is taken are VectorCraft's own.
//!
//! Outlined letters united into one contour are cut and read the same way ([`super::united`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use craft_pathops as po;
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape as _, Vec2};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_text::retype::{
    GlyphMatch, MAX_FACES, MAX_NEAR_KEYS, NEAR_FITS, NearKey, RetypeIndex, Script, is_combining_mark, is_plain, near_key,
};
use vectorcraft_text::{FontDb, FontFace};

use super::super::Result;
use super::{MAX_PIECES, MAX_SHARED_FACES, Piece, inks::Near, traced_candidates, traced_painted};

/// At most this many parts enter cutting in one command.
const MAX_CUT_PARTS: usize = 64;
/// At most this many pieces of parts, one for each two borders, are made for one command: as many
/// as the letters it compares.
const MAX_RUNS: usize = MAX_PIECES;
/// The most glyph fits kept across complete split lines for one part.
const MAX_SAVED_FITS: usize = 16_384;
/// A part is cut at its narrowest places alone, at most this many.
const MAX_VALLEYS: usize = 8;
/// A part of more path elements is art, not letters.
const MAX_ELEMENTS: usize = 4096;
/// The most points where a part's outline crosses the columns it is measured at.
const MAX_CROSSINGS: usize = 1 << 18;
/// The columns a part is measured at: this many for each of its heights, within these bounds.
const COLUMNS: f64 = 128.0;
const MIN_COLUMNS: f64 = 16.0;
const MAX_COLUMNS: f64 = 1024.0;
/// The parts of a column that the middle of a narrow place is measured at again.
const FINE: usize = 16;
/// Ink that narrows and widens by less than this share of the part's height is no narrow place.
const DEPTH: f64 = 0.06;
/// The least and the most width of a letter, over the height of its part.
const LETTER_WIDTH: (f64, f64) = (0.05, 2.5);
/// Two borders closer than this share of the part's height are one.
const SAME_BORDER: f64 = 0.02;
/// Contours that reach a cut and have less area than the square of this share of the part's height are dropped.
const SPECK: f64 = 0.02;
/// The outlines of a face that a run of one contour is fitted to, at most: those closest to it in
/// proportion. A run of more contours, which takes more comparisons, is fitted to that many divided
/// by its contours.
const RUN_OUTLINES: usize = 48;
/// A letter may be turned this much from the image, radians: a scan lies slightly askew.
pub(super) const ASKEW: f64 = 0.1;
/// The most matched letters beside a part that set its line: more than half of them must agree on it.
const MAX_BESIDE: usize = 3;
/// How far from a part a letter beside it may lie, over the part's height: letters farther along its
/// row can be of another text.
const BESIDE: f64 = 1.0;
/// Two readings whose cuts all lie within this share of the part's height are one.
const SAME_CUT: f64 = 0.1;
/// Two readings whose leftover distances differ by less than this share of the tolerance are as good.
const AS_GOOD: f64 = 0.1;
/// Two near keys this close in proportion find the same glyphs.
const SAME_KEY: f64 = 0.01;

#[cfg(test)]
thread_local! {
    /// How many paths the matcher compared on this thread.
    static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A piece's fit in one face.
#[derive(Clone)]
pub(super) struct FaceFit {
    /// The face that fits the piece.
    pub(super) face: Arc<FontFace>,
    /// The leftover distance of the closest glyph.
    pub(super) residual: f64,
    /// Whether any matching glyph is a character other than a combining mark.
    pub(super) character: bool,
}

/// The faces a piece fits, including fits to combining marks.
pub(super) type Fitted = Vec<FaceFit>;

/// The faces that the letter with the candidates `parts` fits.
pub(super) fn fitted(parts: &[Vec<GlyphMatch>]) -> Fitted {
    let mut out: Fitted = vec![];
    for m in parts.iter().flatten() {
        let character = !is_combining_mark(m.ch);
        match out.iter_mut().find(|fit| fit.face.id() == m.face.id()) {
            Some(fit) => {
                fit.residual = fit.residual.min(m.residual);
                fit.character |= character;
            }
            None => out.push(FaceFit { face: m.face.clone(), residual: m.residual, character }),
        }
    }
    out
}

/// What the parts are read from.
pub(super) struct Search<'a> {
    pub(super) db: &'a FontDb,
    pub(super) d: &'a Document,
    pub(super) pieces: &'a [Piece],
    /// The faces each of `pieces` fits; none for one that matches nothing.
    pub(super) fitted: &'a [Fitted],
    /// Only the characters of this script are compared.
    pub(super) script: Option<Script>,
    pub(super) tolerance: f64,
}

/// One letter of a part.
struct Letter {
    path: BezPath,
    /// The glyphs it matches, those of the font that fits the whole part closest first.
    matches: Vec<GlyphMatch>,
}

impl Letter {
    fn is_centered_in(&self, area: Option<Rect>) -> bool {
        area.is_none_or(|area| area.contains(self.path.bounding_box().center()))
    }
}

/// A part read as letters, from the left.
pub(super) struct Touching {
    /// The part's number among the pieces.
    piece: usize,
    letters: Vec<Letter>,
    conversion_face: u32,
}

impl Touching {
    /// Piece number `piece` read as `letters`, each with its ink and the glyphs it matches.
    pub(super) fn new(piece: usize, letters: Vec<(BezPath, Vec<GlyphMatch>)>, conversion_face: u32) -> Self {
        Touching { piece, letters: letters.into_iter().map(|(path, matches)| Letter { path, matches }).collect(), conversion_face }
    }

    /// The part's number among the pieces.
    pub(super) fn piece(&self) -> usize {
        self.piece
    }

    /// The number of letters whose centers lie in `area`, when one is given.
    pub(super) fn centered_letters(&self, area: Option<Rect>) -> usize {
        self.letters.iter().filter(|letter| letter.is_centered_in(area)).count()
    }
}

/// What is left of the limits one command has for cutting, shared by all the parts it cuts.
pub(super) struct Room {
    /// The parts that can still be cut, at most [`MAX_CUT_PARTS`].
    pub(super) parts: usize,
    /// The cuts that can still be made, at most [`MAX_RUNS`].
    runs: usize,
    /// The letters that can still join the command's pieces, at most [`MAX_PIECES`] in all.
    pub(super) pieces: usize,
    /// The first ink's near keys looked up so far, at most [`MAX_NEAR_KEYS`]. The other ink gets the slots left.
    near_keys: Vec<NearKey>,
}

impl Room {
    /// The limits of a command that compares `pieces` pieces.
    pub(super) fn new(pieces: usize) -> Self {
        Room { parts: MAX_CUT_PARTS, runs: MAX_RUNS, pieces: MAX_PIECES.saturating_sub(pieces), near_keys: vec![] }
    }

    /// The near keys that reading the first ink looked up.
    pub(super) fn near_keys(&self) -> &[NearKey] {
        &self.near_keys
    }

    /// Notes the near keys of one batch of the first ink, each once.
    fn note_near_keys(&mut self, keys: &[NearKey]) {
        for key in keys {
            if self.near_keys.len() < MAX_NEAR_KEYS && !self.near_keys.contains(key) {
                self.near_keys.push(*key);
            }
        }
    }

    /// How many of `wanted` more pieces the command can take. They come out of the pieces' room.
    pub(super) fn take(&mut self, wanted: usize) -> usize {
        let taken = wanted.min(self.pieces);
        self.pieces -= taken;
        taken
    }

    /// Takes `letters` more pieces when the room holds all of them beside the `kept` pieces that are still to come.
    pub(super) fn take_beside(&mut self, letters: usize, kept: usize) -> bool {
        let fits = letters <= self.pieces.saturating_sub(kept);
        if fits {
            self.pieces -= letters;
        }
        fits
    }
}

/// The unmatched parts of `s` that read as whole glyphs or touching letters, and whether a limit left some
/// unread. For an image with matched letters, each part tries the highest-ranked fonts of the letters
/// beside it first, then the image's, up to [`MAX_SHARED_FACES`]. `faces` supplies the fonts for
/// images without matched letters. At most [`MAX_FACES`] are compared at a time. What is cut and
/// added comes out of `room`.
pub(super) fn read(s: &Search, room: &mut Room, faces: impl FnOnce() -> Vec<Arc<FontFace>>) -> Result<(Vec<Touching>, bool)> {
    read_with_near(s, room, None, faces)
}

/// Reads touching letters with the remaining near allowance when one is shared.
pub(super) fn read_with_near(
    s: &Search,
    room: &mut Room,
    near: Option<&mut Near>,
    faces: impl FnOnce() -> Vec<Arc<FontFace>>,
) -> Result<(Vec<Touching>, bool)> {
    #[cfg(test)]
    super::reading_starts();
    let (cuts, mut truncated) = read_cuts(s, room, None, near, faces)?;
    let mut out: Vec<Touching> = vec![];
    for cut in cuts {
        // Choosing the letters of a cut compares its other cuts again.
        vectorcraft_doc::cancel::check()?;
        let letters = cut.best.as_ref().and_then(|r| r.letters(s, &cut.part));
        truncated |= cut.part.limited && letters.is_none();
        if let Some(letters) = letters
            && let Some(conversion_face) = cut.conversion_face(&letters, s.tolerance)
        {
            out.push(Touching { piece: cut.part.piece, letters, conversion_face });
        }
    }
    // The letters take places of the pieces a command compares.
    out.sort_by_key(|t| t.piece);
    out.retain(|t| match room.pieces.checked_sub(t.letters.len().saturating_sub(1)) {
        Some(left) => {
            room.pieces = left;
            true
        }
        None => {
            truncated = true;
            false
        }
    });
    Ok((out, truncated))
}

/// The numbers of the pieces of ink whose outlines do not read as lettering with the cuts given, by piece.
type UnreadInk<'a> = dyn Fn(&HashMap<usize, Cut>) -> HashSet<usize> + 'a;

/// What is known of united outlines whose ink is cut.
#[derive(Clone, Copy)]
pub(super) struct UnitedInk<'a> {
    /// The verified glyph poses of each piece.
    pub(super) verified: &'a [&'a [GlyphMatch]],
    pub(super) unread: &'a UnreadInk<'a>,
}

/// Cuts parts and saves their complete readings within the command's limits, using what is known of `united` outlines
/// when they are read and the remaining near allowance when one is shared.
pub(super) fn read_cuts(
    s: &Search,
    room: &mut Room,
    united: Option<UnitedInk>,
    mut near: Option<&mut Near>,
    faces: impl FnOnce() -> Vec<Arc<FontFace>>,
) -> Result<(Vec<Cut>, bool)> {
    // A letter cut from its neighbor is never exactly a glyph.
    if s.tolerance.is_nan() || s.tolerance <= 0.0 {
        return Ok((vec![], false));
    }
    let verified = united.map(|u| u.verified);
    let (parts, mut truncated) = cut_parts(s, room)?;
    let (known, open): (Vec<Part>, Vec<Part>) = parts.into_iter().partition(|p| !p.faces.is_empty());
    let mut readings: Vec<PartReading> = std::iter::repeat_with(PartReading::default).take(known.len()).collect();
    let (mut parts, mut into) = (known.as_slice(), readings.as_mut_slice());
    while !parts.is_empty() {
        let (count, shared) = with_shared_faces(parts);
        let ((now, later), (now_into, later_into)) = (parts.split_at(count), std::mem::take(&mut into).split_at_mut(count));
        truncated |= read_in(s, room, now, shared, now_into, verified, near.as_deref_mut())?;
        (parts, into) = (later, later_into);
    }
    let faces = if open.is_empty() { vec![] } else { faces() };
    let order: Arc<[u32]> = faces.iter().map(|f| f.id()).collect();
    let (latin, mut open) = read_latin(s, room, open, &faces, verified, near.as_deref_mut())?;
    let limited: HashSet<usize> = latin.iter().filter(|(_, reading)| reading.incomplete).map(|(part, _)| part.piece).collect();
    let cut = |(part, reading): ReadPart| Cut { part, best: reading.best, order: order.clone() };
    let mut out: Vec<Cut> = known.into_iter().zip(readings).map(cut).collect();
    let mut latin: Vec<Cut> = latin.into_iter().map(cut).collect();
    if let Some(united) = united {
        open.extend(unread_ink(united.unread, &mut out, &mut latin));
    }
    // A limit kept a part that is read from being compared with every font.
    truncated |= latin.iter().any(|cut| limited.contains(&cut.piece()));
    out.extend(latin);
    // The first parts take the comparisons there are.
    open.sort_by_key(|part| part.piece);
    let mut open_readings: Vec<PartReading> = std::iter::repeat_with(PartReading::default).take(open.len()).collect();
    if !open.is_empty() {
        for group in faces.chunks(MAX_FACES) {
            truncated |= read_in(s, room, &open, group.to_vec(), &mut open_readings, verified, near.as_deref_mut())?;
        }
    }
    out.extend(open.into_iter().zip(open_readings).map(cut));
    Ok((out, truncated))
}

/// A part and what the comparisons with the fonts gave for it.
type ReadPart = (Part, PartReading);

/// The parts of `open` that the Latin characters of `faces` read, and the parts still to be read.
///
/// The runs of a part are compared with a set number of outlines, whatever the number of fonts, so the
/// characters of the large fonts (a Chinese one has tens of thousands) would take the places of the letters
/// of the others. A few fonts have room for all their characters at once.
fn read_latin(
    s: &Search,
    room: &mut Room,
    open: Vec<Part>,
    faces: &[Arc<FontFace>],
    verified: Option<&[&[GlyphMatch]]>,
    mut near: Option<&mut Near>,
) -> Result<(Vec<ReadPart>, Vec<Part>)> {
    if open.is_empty() || s.script.is_some() || faces.len().saturating_mul(RUN_OUTLINES) <= NEAR_FITS {
        return Ok((vec![], open));
    }
    let latin = Search { script: Some(Script::Roman), ..*s };
    // Half of a shared allowance stays for the parts that Latin characters do not read.
    let kept = near.as_deref_mut().map_or(0, |near| {
        let kept = near.work / 2;
        near.work -= kept;
        kept
    });
    let mut readings: Vec<PartReading> = std::iter::repeat_with(PartReading::default).take(open.len()).collect();
    for group in faces.chunks(MAX_FACES) {
        read_in(&latin, room, &open, group.to_vec(), &mut readings, verified, near.as_deref_mut())?;
    }
    // A reading that gives no letters (other cuts are as good, or all are bars) leaves the part to every character.
    let gives_letters = |part: &Part, reading: &PartReading| reading.best.as_ref().is_some_and(|r| r.letters(&latin, part).is_some());
    let (mut read, left): (Vec<_>, Vec<_>) = open.into_iter().zip(readings).partition(|(part, reading)| gives_letters(part, reading));
    let mut left: Vec<Part> = left.into_iter().map(|(part, _)| part).collect();
    // The ink of united outlines, which comes with `verified` poses, was compared whole before.
    if verified.is_none() {
        let again = prefer_whole_glyphs(s, &mut read, faces, near.as_deref_mut())?;
        let (again, whole): (Vec<_>, Vec<_>) = read.into_iter().partition(|(part, _)| again.contains(&part.piece));
        left.extend(again.into_iter().map(|(part, _)| part));
        read = whole;
    }
    if let Some(near) = near {
        near.work += kept;
    }
    Ok((read, left))
}

/// Takes out of `latin` the ink of the outlines that `known` and `latin` together do not read as lettering
/// (its pieces share no font, or only one that repeats a glyph), and returns it to be read again.
fn unread_ink(unread: &UnreadInk, known: &mut Vec<Cut>, latin: &mut Vec<Cut>) -> Vec<Part> {
    if latin.is_empty() {
        return vec![];
    }
    let read_now: HashSet<usize> = latin.iter().map(Cut::piece).collect();
    let cuts: HashMap<usize, Cut> = known.drain(..).chain(latin.drain(..)).map(|cut| (cut.piece(), cut)).collect();
    let unread = unread(&cuts);
    let mut again = vec![];
    for (piece, cut) in cuts {
        match (read_now.contains(&piece), unread.contains(&piece)) {
            (true, true) => again.push(cut.part),
            (true, false) => latin.push(cut),
            (false, _) => known.push(cut),
        }
    }
    again
}

/// Reads as one letter each part in `read` that a glyph of any script in `faces` fits whole, the closest glyph
/// first. Returns the pieces cut into letters that a limit keeps from being compared.
fn prefer_whole_glyphs(s: &Search, read: &mut [ReadPart], faces: &[Arc<FontFace>], mut near: Option<&mut Near>) -> Result<HashSet<usize>> {
    let mut unknown = HashSet::new();
    let mut keys = vec![];
    let mut compared = vec![];
    for (part, reading) in read {
        let Some(path) = s.pieces.get(part.piece).map(|pc| &pc.path) else { continue };
        if near_key(path).is_some_and(|key| !add_near_key(&mut keys, key, MAX_NEAR_KEYS, near.as_deref_mut())) {
            unknown.insert(part.piece);
        }
        compared.push((&*part, path, reading, vec![]));
    }
    if compared.is_empty() {
        return Ok(unknown);
    }
    for group in faces.chunks(MAX_FACES) {
        if near.as_ref().is_some_and(|near| near.work == 0) {
            unknown.extend(compared.iter().map(|(part, ..)| part.piece));
            break;
        }
        let index = RetypeIndex::build_near_in(s.db, group.to_vec(), &BTreeSet::new(), &keys, None);
        let index = if let Some(near) = near.as_ref() { index.with_near_work(near.work) } else { index };
        for (part, path, _, whole) in &mut compared {
            vectorcraft_doc::cancel::check()?;
            whole.extend(glyphs(s, &index, &[], part.turn, path));
            if index.near_work_is_spent() {
                unknown.insert(part.piece);
            }
        }
        if let Some(near) = near.as_deref_mut() {
            near.work = index.near_work_left();
        }
    }
    for (part, _, reading, mut whole) in compared {
        // The whole glyphs found before stay beside those of the other scripts.
        let found: HashSet<_> = whole.iter().map(|m| (m.face.id(), m.gid)).collect();
        let before = reading.best.iter().flat_map(|r| &r.whole);
        whole.extend(before.filter(|m| !found.contains(&(m.face.id(), m.gid))).cloned());
        whole.sort_by(|a, b| a.residual.total_cmp(&b.residual));
        let (Some(closest), Some(last)) = (whole.first(), part.borders.len().checked_sub(1)) else { continue };
        // A whole glyph found is kept also when a limit ends the comparison after it.
        let incomplete = unknown.remove(&part.piece) || reading.incomplete;
        let best = Reading { spans: vec![(0, last)], worst: closest.residual, lines: vec![], lines_omitted: false, whole };
        *reading = PartReading { best: Some(best), incomplete };
    }
    Ok(unknown)
}

/// The font to set `letters` in when nothing beside them tells: of the fonts with a glyph for every letter,
/// the closest one, or the first of `order` that is about as close. Fonts share drawings (Noto Sans CJK has
/// the Latin letters of Source Sans, larger), and tracing noise would choose between those.
pub(super) fn preferred_face<'a>(letters: impl Iterator<Item = &'a [GlyphMatch]>, order: &[u32], tolerance: f64) -> Option<u32> {
    let mut worst: Option<BTreeMap<u32, f64>> = None;
    for matches in letters {
        let mut own: BTreeMap<u32, f64> = BTreeMap::new();
        for m in matches {
            let closest = own.entry(m.face.id()).or_insert(m.residual);
            *closest = closest.min(m.residual);
        }
        if let Some(before) = &worst {
            own = own.into_iter().filter_map(|(face, d)| Some((face, d.max(*before.get(&face)?)))).collect();
        }
        worst = Some(own);
    }
    let worst = worst?;
    let best = worst.values().copied().min_by(f64::total_cmp)?;
    let place = |face: u32| order.iter().position(|id| *id == face).unwrap_or(usize::MAX);
    let close = worst.into_iter().filter(|(_, d)| about_as_good(*d, best, tolerance));
    close.min_by(|(a, x), (b, y)| place(*a).cmp(&place(*b)).then(x.total_cmp(y))).map(|(face, _)| face)
}

/// A cut part and its readings, including lines in fonts that use other cuts.
pub(super) struct Cut {
    part: Part,
    best: Option<Reading>,
    /// The ids of the fonts compared with the parts that no letter beside them gives fonts, first to last.
    order: Arc<[u32]>,
}

impl Cut {
    pub(super) fn piece(&self) -> usize {
        self.part.piece
    }

    /// The font its `letters` are set in: [`Part::conversion_face`], or without fonts of the part's own the
    /// [`preferred_face`].
    fn conversion_face(&self, letters: &[Letter], tolerance: f64) -> Option<u32> {
        let open = || preferred_face(letters.iter().map(|l| l.matches.as_slice()), &self.order, tolerance);
        self.part.faces.is_empty().then(open).flatten().or_else(|| self.part.conversion_face(letters))
    }

    pub(super) fn limited(&self) -> bool {
        self.part.limited
    }

    /// Whether the part's font list allows this face.
    pub(super) fn tried(&self, face: u32) -> bool {
        self.part.faces.is_empty() || self.part.faces.iter().any(|f| f.id() == face)
    }

    /// The faces with complete readings of this part.
    pub(super) fn faces(&self) -> impl Iterator<Item = u32> + '_ {
        self.best.iter().flat_map(Reading::faces)
    }

    /// The part's closest reading, or its closest reading in one face.
    pub(super) fn letters(&self, s: &Search, face: Option<u32>) -> Option<Vec<(BezPath, Vec<GlyphMatch>)>> {
        let best = self.best.as_ref()?;
        let restricted;
        let reading = match face {
            Some(face) => {
                restricted = best.in_face(&self.part, face)?;
                &restricted
            }
            None => best,
        };
        reading.letters(s, &self.part).map(|letters| letters.into_iter().map(|l| (l.path, l.matches)).collect())
    }

    /// Whether another font that reads the outline can read this part about as well with different cuts.
    pub(super) fn has_competing_cuts(&self, face: u32, complete: &BTreeSet<u32>, tolerance: f64) -> bool {
        let Some(best) = &self.best else { return false };
        let Some(chosen) = best.in_face(&self.part, face) else { return false };
        let borders = &self.part.borders;
        let same_cut = SAME_CUT * self.part.height;
        !chosen.is_whole()
            && complete.iter().filter(|&&other| other != face).filter_map(|&other| best.in_face(&self.part, other)).any(|other| {
                about_as_good(other.worst, chosen.worst, tolerance)
                    && (other.spans.len() != chosen.spans.len()
                        || other.spans.iter().zip(&chosen.spans).any(|(&(_, a), &(_, b))| cuts_differ(borders[a], borders[b], same_cut)))
            })
    }

    #[cfg(test)]
    pub(super) fn from_fits(piece: usize, fits: Vec<(usize, usize, GlyphMatch)>, tolerance: f64) -> Self {
        let borders = vec![0.0, 10.0, 20.0, 30.0];
        let mut fits: Vec<_> = fits.into_iter().map(|(from, to, glyph)| Fit { step: Step { from, to, residual: glyph.residual }, glyph }).collect();
        fits.sort_by_key(|f| f.step.from);
        let runs = fits
            .iter()
            .map(|f| {
                let Step { from, to, .. } = f.step;
                Run { from, to, path: Rect::new(borders[from], 0.0, borders[to], 10.0).to_path(0.0) }
            })
            .collect();
        let best = reading_from_fits(&borders, &fits, None, tolerance);
        let part = Part { piece, turn: 0.0, height: 10.0, borders, runs, faces: vec![], beside: vec![], limited: false };
        Cut { part, best, order: Arc::default() }
    }
}

/// How many of the first `parts` (one at least) have no more than [`MAX_FACES`] fonts between them,
/// and those fonts.
fn with_shared_faces(parts: &[Part]) -> (usize, Vec<Arc<FontFace>>) {
    let mut shared: Vec<Arc<FontFace>> = vec![];
    for (i, part) in parts.iter().enumerate() {
        let more: Vec<_> = part.faces.iter().filter(|f| !shared.iter().any(|k| k.id() == f.id())).cloned().collect();
        if i > 0 && shared.len() + more.len() > MAX_FACES {
            return (i, shared);
        }
        shared.extend(more);
    }
    (parts.len(), shared)
}

/// Reads each part in another batch of faces and reports whether a limit made a search incomplete.
/// Without `near`, `room` notes the near keys of an image's parts for the other ink. Outlines, which come with
/// `verified` poses, leave those slots alone.
fn read_in(
    s: &Search,
    room: &mut Room,
    parts: &[Part],
    faces: Vec<Arc<FontFace>>,
    readings: &mut [PartReading],
    verified: Option<&[&[GlyphMatch]]>,
    mut near: Option<&mut Near>,
) -> Result<bool> {
    vectorcraft_doc::cancel::check()?;
    if near.as_ref().is_some_and(|near| near.work == 0) {
        return read_batch(parts, readings, 0, |_| (None, true));
    }
    let (keys, complete) = near_keys(s, parts, MAX_NEAR_KEYS, near.as_deref_mut());
    if near.is_some() && keys.is_empty() {
        return read_batch(parts, readings, complete, |_| (None, false));
    }
    if near.is_none() && verified.is_none() {
        room.note_near_keys(&keys);
    }
    let index = RetypeIndex::build_near_in(s.db, faces, &BTreeSet::new(), &keys, s.script);
    let index = if let Some(near) = near.as_ref() { index.with_near_work(near.work) } else { index };
    let limited = read_batch(parts, readings, complete, |part| {
        let reading = match verified {
            Some(verified) => reading_with_anchors(s, part, &index, || {
                let beside: Vec<_> = part.beside.iter().map(|i| verified.get(*i).copied().unwrap_or_default()).collect();
                agreeing_anchors(&beside, s.tolerance)
            }),
            None => reading_of(s, part, &index),
        };
        // A lookup that reaches its own allowance has tried the glyphs closest in proportion, as one
        // that reaches its number of outlines has. Only the index's budget leaves shapes unread.
        (reading, index.near_work_is_spent())
    })?;
    if let Some(near) = near {
        near.work = index.near_work_left();
    }
    Ok(limited)
}

/// The result of comparing a part across font batches.
#[derive(Default)]
struct PartReading {
    /// The best reading that can still be used.
    best: Option<Reading>,
    /// Whether a limit prevented checking all the split readings.
    incomplete: bool,
}

/// Reads parts in order until the batch spends its budget. Only the first `complete` parts have all their keys.
/// The comparison reports whether it spent the last of the budget.
fn read_batch(
    parts: &[Part],
    readings: &mut [PartReading],
    complete: usize,
    mut compare: impl FnMut(&Part) -> (Option<Reading>, bool),
) -> Result<bool> {
    let (mut spent, mut truncated) = (false, false);
    for (i, (part, best)) in parts.iter().zip(readings).enumerate() {
        vectorcraft_doc::cancel::check()?;
        let reading = if spent {
            None
        } else {
            let (reading, exhausted) = compare(part);
            spent = exhausted;
            reading
        };
        truncated |= best.record(reading, spent || i >= complete);
    }
    Ok(truncated)
}

impl PartReading {
    /// Keeps whole glyphs and keeps split readings only while the search is complete. Reports any limit reached in this batch.
    fn record(&mut self, reading: Option<Reading>, limited: bool) -> bool {
        if let Some(reading) = reading.filter(|r| r.is_whole() || !(limited || self.incomplete)) {
            self.best = Some(match self.best.take() {
                Some(before) => before.or_closer(reading),
                None => reading,
            });
        }
        let limited = limited || self.best.as_ref().is_some_and(Reading::lines_are_limited);
        if limited {
            self.incomplete = true;
            self.best = self.best.take().filter(Reading::is_whole);
        }
        limited
    }
}

/// The closest reading of a part in the fonts compared so far.
struct Reading {
    /// The borders each letter lies between, from the left. A single span reads the whole path.
    spans: Vec<(usize, usize)>,
    /// How far the letter furthest from its glyph is from it.
    worst: f64,
    /// The fits of every line that reads the whole part with cuts, each line in one font.
    lines: Vec<Vec<Fit>>,
    /// Whether the split lines exceeded the space available in a batch.
    lines_omitted: bool,
    /// Matches for a whole glyph, closest first.
    whole: Vec<GlyphMatch>,
}

impl Reading {
    /// The face of each whole glyph and of each line.
    fn faces(&self) -> impl Iterator<Item = u32> + '_ {
        self.whole.iter().chain(self.lines.iter().filter_map(|line| line.first().map(|f| &f.glyph))).map(|m| m.face.id())
    }

    /// Chooses the closest row in one face using the fits already available for this part.
    fn in_face(&self, part: &Part, face: u32) -> Option<Self> {
        if self.is_whole() {
            let whole: Vec<_> = self.whole.iter().filter(|m| m.face.id() == face).cloned().collect();
            return Some(Self { spans: self.spans.clone(), worst: whole.first()?.residual, lines: vec![], lines_omitted: false, whole });
        }
        let lines: Vec<_> = self.lines.iter().filter(|line| line.first().is_some_and(|f| f.glyph.face.id() == face)).cloned().collect();
        let (worst, row) = lines
            .iter()
            .filter_map(|line| {
                let steps: Vec<_> = line.iter().map(|f| f.step).collect();
                best_row(&part.borders, &steps, None, 0.0)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(Self { spans: row.iter().map(|l| (l.from, l.to)).collect(), worst, lines, lines_omitted: false, whole: vec![] })
    }

    /// Whether the reading uses a single whole glyph.
    fn is_whole(&self) -> bool {
        self.spans.len() == 1
    }

    /// Whether some split lines could not be kept within the space available for this part.
    fn lines_are_limited(&self) -> bool {
        self.lines_omitted || self.lines.iter().map(Vec::len).sum::<usize>() > MAX_SAVED_FITS
    }

    /// Combines readings in different fonts, preferring a whole glyph, then the closer reading.
    fn or_closer(self, other: Reading) -> Reading {
        let order = |r: &Reading| !r.is_whole();
        let other_first = order(&other).cmp(&order(&self)).then(other.worst.total_cmp(&self.worst)).is_lt();
        let (mut near, far) = if other_first { (other, self) } else { (self, other) };
        if near.is_whole() {
            near.whole.extend(far.whole);
        } else {
            near.lines.extend(far.lines);
            near.lines_omitted |= far.lines_omitted;
        }
        near
    }

    /// Whether `part` reads about as well with other cuts, `tolerance` being the letters' own.
    fn is_ambiguous(&self, part: &Part, tolerance: f64) -> bool {
        let cuts: Vec<usize> = self.spans.iter().map(|(_, to)| *to).collect();
        let others = self.lines.iter().filter_map(|line| {
            let steps: Vec<_> = line.iter().map(|f| f.step).collect();
            best_row(&part.borders, &steps, Some(&cuts), SAME_CUT * part.height)
        });
        others.map(|(worst, _)| worst).any(|worst| about_as_good(worst, self.worst, tolerance))
    }

    /// The matches for the chosen cuts, using the closest complete line per font.
    fn matches(&self) -> Vec<Vec<GlyphMatch>> {
        let mut lines: Vec<_> = self.lines.iter().filter_map(|line| matches_for_cuts(line, &self.spans)).collect();
        lines.sort_by(|a, b| a.worst.total_cmp(&b.worst));
        let mut faces = HashSet::new();
        let mut matches = vec![vec![]; self.spans.len()];
        for line in lines.into_iter().filter(|line| faces.insert(line.face)) {
            for (out, glyphs) in matches.iter_mut().zip(line.glyphs) {
                let mut seen = HashSet::new();
                out.extend(glyphs.into_iter().filter(|m| seen.insert(m.gid)).cloned());
            }
        }
        matches
    }

    /// The letters of a whole glyph or split reading. A split is discarded if another cut reads
    /// about as well or if every letter is a plain shape, like the bars of a drawn grid.
    fn letters(&self, s: &Search, part: &Part) -> Option<Vec<Letter>> {
        if self.is_whole() {
            return Some(vec![Letter { path: s.pieces.get(part.piece)?.path.clone(), matches: self.whole.clone() }]);
        }
        if self.is_ambiguous(part, s.tolerance) {
            return None;
        }
        let matches = self.matches();
        if matches.iter().filter_map(|ms| ms.first()).all(|m| is_plain(&s.db.outline(&m.face, m.gid))) {
            return None;
        }
        let path = |span: (usize, usize)| part.runs.iter().find(|r| (r.from, r.to) == span).map(|r| r.path.clone());
        self.spans.iter().copied().zip(matches).map(|(span, matches)| Some(Letter { path: path(span)?, matches })).collect()
    }
}

/// Collects near keys and counts the first parts whose keys all fit. Whole paths get space first.
/// The other ink reuses keys already admitted and takes a slot only for each new one.
fn near_keys(s: &Search, parts: &[Part], limit: usize, mut near: Option<&mut Near>) -> (Vec<NearKey>, usize) {
    let mut keys = vec![];
    let mut add = |key| add_near_key(&mut keys, key, limit, near.as_deref_mut());
    let path = |i: usize| s.pieces.get(i).map(|pc| &pc.path);
    for key in parts.iter().filter_map(|p| path(p.piece)).filter_map(near_key) {
        add(key);
    }
    let complete = parts
        .iter()
        .take_while(|p| {
            path(p.piece)
                .into_iter()
                .chain(p.beside.iter().filter_map(|i| path(*i)))
                .chain(p.runs.iter().map(|r| &r.path))
                .filter_map(near_key)
                .all(&mut add)
        })
        .count();
    (keys, complete)
}

/// Reports whether a key is represented, adding it when no equivalent key is present and space remains.
pub(super) fn add_near_key(keys: &mut Vec<NearKey>, key: NearKey, limit: usize, near: Option<&mut Near>) -> bool {
    if keys.iter().any(|k| k.contours == key.contours && (k.compact - key.compact).abs() <= SAME_KEY * k.compact) {
        return true;
    }
    if !near.map_or(keys.len() < limit, |near| near.admit(key)) {
        return false;
    }
    keys.push(key);
    true
}

/// A part of an image cut for reading.
struct Part {
    /// Its number among the pieces.
    piece: usize,
    /// The image's turn, radians, and the part's height across it.
    turn: f64,
    height: f64,
    /// Where a letter may start or end along the image's row: the part's sides and its cuts.
    borders: Vec<f64>,
    /// Its nonempty cuts, ordered by the border where each starts.
    runs: Vec<Run>,
    /// The fonts chosen for the part, in priority order. Empty when the image has no matched letters.
    faces: Vec<Arc<FontFace>>,
    /// The matched letters closest to it in its row, by number.
    beside: Vec<usize>,
    /// Whether the valley limit left out any possible cuts.
    limited: bool,
}

impl Part {
    /// The first face in the part's priority order that reads every letter, or the closest reading's
    /// face when the image has no matched letters.
    fn conversion_face(&self, letters: &[Letter]) -> Option<u32> {
        if self.faces.is_empty() {
            return Some(letters.first()?.matches.first()?.face.id());
        }
        self.faces.iter().map(|f| f.id()).find(|id| letters.iter().all(|l| l.matches.iter().any(|m| m.face.id() == *id)))
    }
}

/// The ink between borders `from` and `to` of a part, in document space.
struct Run {
    from: usize,
    to: usize,
    path: BezPath,
}

/// An ink group in an image, or a shape of united letters, with a part to cut.
struct Image {
    turn: f64,
    faces: Vec<Arc<FontFace>>,
    /// Its matched letters by number, each with its box turned level.
    letters: Vec<(usize, Rect)>,
}

/// Ranks faces by the number of letters they fit, then by the least summed leftover distance.
/// A face that fits a piece only as a combining mark gets no vote for that piece.
fn voted_faces<'a>(fits: impl Iterator<Item = &'a Fitted>) -> impl Iterator<Item = Arc<FontFace>> {
    let mut votes: Vec<(Arc<FontFace>, usize, f64)> = vec![];
    for FaceFit { face, residual, .. } in fits.flatten().filter(|fit| fit.character) {
        match votes.iter_mut().find(|(f, ..)| f.id() == face.id()) {
            Some(v) => {
                v.1 += 1;
                v.2 += residual;
            }
            None => votes.push((face.clone(), 1, *residual)),
        }
    }
    votes.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)));
    votes.into_iter().map(|(face, ..)| face)
}

impl Image {
    fn new(s: &Search, id: NodeId, group: Option<usize>) -> Self {
        let turn = match s.d.node(id).map(|n| &n.kind) {
            Some(NodeKind::Image(img)) => {
                let [a, b, ..] = img.xf.as_coeffs();
                b.atan2(a)
            }
            _ => 0.0,
        };
        let matched = || {
            s.pieces
                .iter()
                .zip(s.fitted)
                .enumerate()
                .filter(move |(_, (pc, fit))| pc.image == Some(id) && pc.other == group && fit.iter().any(|f| f.character))
        };
        Image {
            turn,
            faces: voted_faces(matched().map(|(_, (_, fit))| fit)).take(MAX_SHARED_FACES).collect(),
            letters: matched().map(|(i, (pc, _))| (i, level(&pc.path, turn).bounding_box())).collect(),
        }
    }

    /// The faces voted for by the letters beside a part, followed by the group's faces to fill the list.
    fn faces_for(&self, beside: &[usize], fitted: &[Fitted]) -> Vec<Arc<FontFace>> {
        let mut seen = HashSet::new();
        voted_faces(beside.iter().filter_map(|i| fitted.get(*i)))
            .chain(self.faces.iter().cloned())
            .filter(|f| seen.insert(f.id()))
            .take(MAX_SHARED_FACES)
            .collect()
    }

    /// The matched letters in the row of the part whose level box is `b`, the closest first.
    fn beside(&self, b: Rect) -> Vec<usize> {
        let mut row: Vec<(f64, usize)> = self
            .letters
            .iter()
            .filter(|(_, l)| b.y1.min(l.y1) - b.y0.max(l.y0) >= 0.5 * b.height().min(l.height()))
            .map(|(i, l)| ((l.x0 - b.x1).max(b.x0 - l.x1), *i))
            .filter(|(gap, _)| *gap <= BESIDE * b.height())
            .collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        row.into_iter().take(MAX_BESIDE).map(|(_, i)| i).collect()
    }
}

/// `path` with the turn `turn` of its image taken back, so the image's rows lie level.
pub(super) fn level(path: &BezPath, turn: f64) -> BezPath {
    Affine::rotate(-turn) * path.clone()
}

/// The parts that match nothing, cut at their narrow places, in order, up to the parts and the cuts
/// that `room` has left, and whether that left some out.
fn cut_parts(s: &Search, room: &mut Room) -> Result<(Vec<Part>, bool)> {
    let mut images: HashMap<(NodeId, Option<usize>), Image> = HashMap::new();
    let (mut out, mut truncated) = (vec![], false);
    for (piece, (pc, fit)) in s.pieces.iter().zip(s.fitted).enumerate() {
        let Some(id) = pc.image.filter(|_| fit.is_empty() && !pc.keeps_outline) else { continue };
        if room.parts == 0 {
            truncated = true;
            break;
        }
        vectorcraft_doc::cancel::check()?;
        if !pc.path.is_finite() {
            continue;
        }
        if pc.path.elements().len() > MAX_ELEMENTS {
            truncated = true;
            continue;
        }
        let image = images.entry((id, pc.other)).or_insert_with(|| Image::new(s, id, pc.other));
        let path = level(&pc.path, image.turn);
        let bounds = path.bounding_box();
        let Some((borders, limited)) = borders(&path, bounds) else {
            truncated = true;
            continue;
        };
        let spans = spans(&borders, bounds.height());
        // The parts before this one took the room.
        let Some(left) = room.runs.checked_sub(spans.len()) else {
            truncated = true;
            break;
        };
        room.runs = left;
        if spans.is_empty() {
            truncated |= limited;
            continue;
        }
        room.parts -= 1;
        let (runs, failed) = runs(&path, bounds, &borders, spans, image.turn);
        if failed {
            truncated = true;
            continue;
        }
        let beside = image.beside(bounds);
        out.push(Part {
            piece,
            turn: image.turn,
            height: bounds.height(),
            borders,
            runs,
            faces: image.faces_for(&beside, s.fitted),
            beside,
            limited,
        });
    }
    Ok((out, truncated))
}

/// Which two borders a letter may lie between, in the order of the first, a part `height` high: not
/// both sides of the part, since the whole path is matched separately.
fn spans(borders: &[f64], height: f64) -> Vec<(usize, usize)> {
    let last = borders.len().saturating_sub(1);
    let mut out = vec![];
    for (from, a) in borders.iter().enumerate() {
        for (to, b) in borders.iter().enumerate().skip(from + 1) {
            if (from, to) != (0, last) && (LETTER_WIDTH.0 * height..=LETTER_WIDTH.1 * height).contains(&(b - a)) {
                out.push((from, to));
            }
        }
    }
    out
}

/// The nonempty cuts from successful intersections, turned back into document space.
/// The flag reports whether any intersection failed, in which case the caller skips the part.
fn runs(path: &BezPath, bounds: Rect, borders: &[f64], spans: Vec<(usize, usize)>, turn: f64) -> (Vec<Run>, bool) {
    let part = PathData::from_bezpath(path);
    let (height, last) = (bounds.height(), borders.len().saturating_sub(1));
    let precision = po::DEFAULT_PRECISION.min(height * 1e-3);
    let speck = (SPECK * height).powi(2);
    let (mut out, mut failed) = (vec![], false);
    let mut contour = BezPath::new();
    for (from, to) in spans {
        let (Some(&a), Some(&b)) = (borders.get(from), borders.get(to)) else { continue };
        // Past the part's own sides, so only the cuts run through its ink.
        let (x0, x1) = (if from == 0 { a - height } else { a }, if to == last { b + height } else { b });
        let strip = craft_geom::shapes::rectangle(Rect::new(x0, bounds.y0 - height, x1, bounds.y1 + height));
        let Ok(mut ink) = po::try_boolean(&part, FillRule::EvenOdd, &strip, FillRule::NonZero, po::BoolOp::Intersect, precision) else {
            failed = true;
            continue;
        };
        ink.subpaths.retain(|sub| {
            if sub.area().abs() >= speck {
                return true;
            }
            contour.truncate(0);
            sub.to_bezpath_into(&mut contour);
            let b = contour.bounding_box();
            let reach = b.x0 - precision..=b.x1 + precision;
            !(from != 0 && reach.contains(&x0) || to != last && reach.contains(&x1))
        });
        if !ink.subpaths.is_empty() {
            out.push(Run { from, to, path: Affine::rotate(turn) * ink.to_bezpath() });
        }
    }
    (out, failed)
}

/// How much ink the level part `path` has at each of its columns, from the left, by the even-odd rule;
/// `None` for a part whose outline crosses them more than [`MAX_CROSSINGS`] times.
fn column_ink(path: &BezPath, b: Rect) -> Option<Vec<f64>> {
    let columns = (b.width() / b.height() * COLUMNS).clamp(MIN_COLUMNS, MAX_COLUMNS).round();
    ink_from(path, b.height(), b.x0, b.width() / columns, columns)
}

/// [`column_ink`] at `columns` columns `step` wide, the first starting at `x0`, of a part `height` high.
/// The elements of `path` past the one that reaches the limit are not read.
fn ink_from(path: impl IntoIterator<Item = PathEl>, height: f64, x0: f64, step: f64, columns: f64) -> Option<Vec<f64>> {
    if !step.is_finite() || step <= 0.0 {
        return Some(vec![]);
    }
    let mut crossed: Vec<Vec<f64>> = vec![vec![]; columns as usize];
    let count = std::cell::Cell::new(0usize);
    let mut cross = |a: Point, z: Point| {
        let (l, r) = if a.x <= z.x { (a, z) } else { (z, a) };
        // The columns whose middle lies from `l`, itself included, to `r`.
        let column = |x: f64| ((x - x0) / step - 0.5).ceil().clamp(0.0, columns) as usize;
        for (k, at) in crossed.iter_mut().enumerate().take(column(r.x)).skip(column(l.x)) {
            // Past the limit the part is not measured, so the rest of its columns are not visited.
            if count.get() > MAX_CROSSINGS {
                return;
            }
            count.set(count.get() + 1);
            let x = x0 + (k as f64 + 0.5) * step;
            at.push(l.y + (x - l.x) / (r.x - l.x) * (r.y - l.y));
        }
    };
    let (mut start, mut last) = (Point::ZERO, Point::ZERO);
    let within = path.into_iter().take_while(|_| count.get() <= MAX_CROSSINGS);
    kurbo::flatten(within, (height * 1e-3).max(f64::MIN_POSITIVE), |el| match el {
        PathEl::MoveTo(p) => {
            cross(last, start);
            (start, last) = (p, p);
        }
        PathEl::LineTo(p) => {
            cross(last, p);
            last = p;
        }
        PathEl::ClosePath => {
            cross(last, start);
            last = start;
        }
        _ => {}
    });
    cross(last, start);
    if count.get() > MAX_CROSSINGS {
        return None;
    }
    let ink = |mut ys: Vec<f64>| -> f64 {
        ys.sort_by(f64::total_cmp);
        ys.as_chunks::<2>().0.iter().map(|[top, bottom]| bottom - top).sum()
    };
    Some(crossed.into_iter().map(ink).collect())
}

/// A narrow place of a part's ink, as column numbers: its ends, half way up to the ink on each side,
/// and its middle, with the ink there.
struct Valley {
    left: usize,
    middle: usize,
    right: usize,
    ink: f64,
}

/// The narrow places of the columns `ink`: where it falls and rises again by `depth` or more.
fn valleys(ink: &[f64], depth: f64) -> Vec<Valley> {
    // The turning points: the most ink, the least, the most and so on, each by its column.
    let mut turns: Vec<usize> = vec![];
    let (mut most, mut least, mut falling) = (0usize, 0usize, false);
    for (k, v) in ink.iter().enumerate() {
        if *v > ink[most] {
            most = k;
        }
        if *v < ink[least] {
            least = k;
        }
        if !falling && ink[most] - v >= depth {
            turns.push(most);
            (falling, least) = (true, k);
        } else if falling && v - ink[least] >= depth {
            turns.push(least);
            (falling, most) = (false, k);
        }
    }
    if !falling {
        turns.push(most);
    }
    turns
        .windows(3)
        .step_by(2)
        .map(|w| {
            let (before, low, after) = (w[0], w[1], w[2]);
            let floor = ink[low];
            let half = |peak: usize| (floor + ink[peak]) / 2.0;
            let flat = floor + depth / 4.0;
            let left = (before..low).rev().find(|k| ink[*k] >= half(before)).map_or(before, |k| k + 1);
            let right = (low..=after).find(|k| ink[*k] >= half(after)).unwrap_or(after);
            let from = (left..low).rev().take_while(|k| ink[*k] <= flat).last().unwrap_or(low);
            let to = (low..right).take_while(|k| ink[*k] <= flat).last().unwrap_or(low);
            // Border `k` lies left of column `k`.
            Valley { left, middle: (from + to).div_ceil(2), right, ink: floor }
        })
        .collect()
}

/// The place closest to `x` with the least ink within a column of it, the columns of the part `path`,
/// `height` high, being `step` wide: `x` is the middle of a narrow place, known to a column alone.
/// `None` for a part too complex to measure ([`column_ink`]).
fn narrowest(path: &BezPath, height: f64, x: f64, step: f64) -> Option<f64> {
    let (from, fine) = (x - step, step / FINE as f64);
    let ink = ink_from(path, height, from, fine, 3.0 * FINE as f64)?;
    // The outline is flattened within this much, so ink this close is the same.
    let most = ink.iter().copied().fold(f64::INFINITY, f64::min) + height * 1e-3;
    let places = ink.iter().enumerate().filter(|(_, v)| **v <= most).map(|(k, _)| from + (k as f64 + 0.5) * fine);
    Some(places.min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs())).unwrap_or(x))
}

/// Where the letters of the level part `path` with the box `b` may start or end: its two sides and,
/// at each of its narrowest places, the middle and both ends, as a stem starts at once and two bowls
/// touch where the ink is least. The middles are measured again between the columns ([`narrowest`]):
/// a cut half a column off leaves a sliver of a stem's whole height on the next letter.
/// Also reports whether more narrow places were found. The borders are empty without a narrow
/// place. `None` means the part is too complex to measure ([`column_ink`]).
fn borders(path: &BezPath, b: Rect) -> Option<(Vec<f64>, bool)> {
    if b.width() <= 0.0 || b.height() <= 0.0 {
        return Some((vec![], false));
    }
    let ink = column_ink(path, b)?;
    let mut found = valleys(&ink, DEPTH * b.height());
    if found.is_empty() {
        return Some((vec![], false));
    }
    let limited = found.len() > MAX_VALLEYS;
    found.sort_by(|p, q| p.ink.total_cmp(&q.ink).then(p.middle.cmp(&q.middle)));
    found.truncate(MAX_VALLEYS);
    let step = b.width() / ink.len() as f64;
    let same = SAME_BORDER * b.height();
    let mut out = vec![b.x0, b.x1];
    let at = |k: usize| b.x0 + k as f64 * step;
    let middles: Vec<f64> = found.iter().map(|v| narrowest(path, b.height(), at(v.middle), step)).collect::<Option<_>>()?;
    // The middles first, so an end close to one gives way to it.
    for x in middles.into_iter().chain(found.iter().flat_map(|v| [at(v.left), at(v.right)])) {
        if !out.iter().any(|o| (o - x).abs() < same) {
            out.push(x);
        }
    }
    out.sort_by(f64::total_cmp);
    Some((out, limited))
}

/// One letter between two borders and how far it is from its glyph.
#[derive(Clone, Copy, PartialEq)]
struct Step {
    from: usize,
    to: usize,
    residual: f64,
}

/// A glyph a run fits.
#[derive(Clone)]
struct Fit {
    step: Step,
    glyph: GlyphMatch,
}

/// A line's matches for every chosen span.
struct CutMatches<'a> {
    /// The font shared by all the matches.
    face: u32,
    /// The largest residual among the best glyphs for each span.
    worst: f64,
    /// Matches grouped by span, with the closest glyph first.
    glyphs: Vec<Vec<&'a GlyphMatch>>,
}

/// Finds a line's matches when it covers all the chosen spans.
fn matches_for_cuts<'a>(line: &'a [Fit], spans: &[(usize, usize)]) -> Option<CutMatches<'a>> {
    let mut worst: f64 = 0.0;
    let mut glyphs = Vec::with_capacity(spans.len());
    for &span in spans {
        let mut found: Vec<_> = line.iter().filter(|f| (f.step.from, f.step.to) == span).map(|f| &f.glyph).collect();
        found.sort_by(|a, b| a.residual.total_cmp(&b.residual));
        worst = worst.max(found.first()?.residual);
        glyphs.push(found);
    }
    Some(CutMatches { face: line.first()?.glyph.face.id(), worst, glyphs })
}

/// The glyphs near the letter `path` in `faces`, or in every face of `index` when that is empty.
fn glyphs(s: &Search, index: &RetypeIndex, faces: &[Arc<FontFace>], turn: f64, path: &BezPath) -> Vec<GlyphMatch> {
    #[cfg(test)]
    COMPARED.set(COMPARED.get() + 1);
    let found = if faces.is_empty() {
        traced_candidates(&[index], path, s.tolerance)
    } else {
        faces.iter().flat_map(|f| traced_painted(index, index.near_matches_in(path, s.tolerance, f.id()), path, s.tolerance)).collect()
    };
    upright(&found, turn).collect()
}

/// [`glyphs`] of the run `path` between two cuts, among the outlines of each face closest to it in
/// proportion ([`RUN_OUTLINES`]). A part has a run for each two borders, and most of them are no letter: compared
/// with every outline, the runs of one word would spend the index's comparisons.
fn run_glyphs(s: &Search, index: &RetypeIndex, faces: &[Arc<FontFace>], turn: f64, path: &BezPath) -> Vec<GlyphMatch> {
    let Some(key) = near_key(path).filter(|_| s.tolerance > 0.0) else { return glyphs(s, index, faces, turn, path) };
    #[cfg(test)]
    COMPARED.set(COMPARED.get() + 1);
    let outlines = (RUN_OUTLINES / key.contours.max(1)).max(1);
    let near = if faces.is_empty() {
        let mut work = u64::MAX;
        index.near_matches_closest(path, s.tolerance, outlines.saturating_mul(index.faces().len()), &mut work).0
    } else {
        faces.iter().flat_map(|f| index.near_matches_in_closest(path, s.tolerance, f.id(), outlines)).collect()
    };
    upright(&traced_painted(index, near, path, s.tolerance), turn).collect()
}

/// Each pose of the glyphs `found` alone, read along the rows of an image turned by `turn`. A mark is
/// no letter of its own.
pub(super) fn upright(found: &[GlyphMatch], turn: f64) -> impl Iterator<Item = GlyphMatch> {
    found
        .iter()
        .filter(|m| !is_combining_mark(m.ch))
        .flat_map(|m| m.poses())
        .filter(move |m| angle_apart(m.angle, turn) <= ASKEW)
        .map(|m| GlyphMatch { alts: vec![], alt_residuals: vec![], ..m })
}

fn angle_apart(a: f64, b: f64) -> f64 {
    ((a - b + PI).rem_euclid(TAU) - PI).abs()
}

/// Are `a` and `m` glyphs of one line of type: the same font, size, turn and baseline, as far apart
/// as a line of near matches lets them be ([`super::Line::continues`])?
pub(super) fn on_one_line(a: &GlyphMatch, m: &GlyphMatch, slack: f64) -> bool {
    let along = Vec2::new(a.angle.cos(), a.angle.sin());
    a.face.id() == m.face.id()
        && (m.scale - a.scale).abs() <= a.scale * slack
        && angle_apart(m.angle, a.angle) < slack
        && (m.origin - a.origin).cross(along).abs() < a.scale * a.face.units_per_em() * 0.05
}

/// The glyphs the runs of `part` fit, by the border each run starts at. A run that no letter ends
/// before is not compared.
fn fits(s: &Search, part: &Part, index: &RetypeIndex) -> Vec<Fit> {
    let mut reached: BTreeSet<usize> = BTreeSet::from([0]);
    let mut out = vec![];
    for run in &part.runs {
        if !reached.contains(&run.from) {
            continue;
        }
        for glyph in run_glyphs(s, index, &part.faces, part.turn, &run.path) {
            reached.insert(run.to);
            out.push(Fit { step: Step { from: run.from, to: run.to, residual: glyph.residual }, glyph });
        }
    }
    out
}

/// The glyphs that set the font, size, turn and baseline `part` may be read at: those of each
/// matched letter beside it that more than half of the letters there agree with.
fn anchors(s: &Search, part: &Part, index: &RetypeIndex) -> Vec<GlyphMatch> {
    let beside: Vec<Vec<GlyphMatch>> =
        part.beside.iter().map(|i| s.pieces.get(*i).map_or_else(Vec::new, |pc| glyphs(s, index, &part.faces, part.turn, &pc.path))).collect();
    agreeing_anchors(&beside.iter().map(Vec::as_slice).collect::<Vec<_>>(), s.tolerance)
}

/// The glyph poses that agree with a majority of the neighboring letters.
fn agreeing_anchors(beside: &[&[GlyphMatch]], tolerance: f64) -> Vec<GlyphMatch> {
    // A glyph agrees with itself, so its own letter counts.
    let agreeing = |a: &GlyphMatch| beside.iter().filter(|ms| ms.iter().any(|m| on_one_line(a, m, tolerance))).count();
    beside.iter().copied().flatten().filter(|a| 2 * agreeing(a) > beside.len()).cloned().collect()
}

/// The lines starting at `first`, with every glyph agreeing with it and with one common anchor
/// when there are letters beside the part.
fn lines_from<'a>(first: &'a Fit, rest: &[&'a Fit], beside: Option<&[GlyphMatch]>, slack: f64) -> Vec<Vec<&'a Fit>> {
    let line: Vec<_> = std::iter::once(first).chain(rest.iter().copied().filter(|f| on_one_line(&first.glyph, &f.glyph, slack))).collect();
    let Some(anchors) = beside else { return vec![line] };
    let agrees = |a: &GlyphMatch, f: &Fit| on_one_line(a, &f.glyph, slack);
    let mut seen = HashSet::new();
    let mut subsets = vec![];
    for anchor in anchors.iter().filter(|a| agrees(a, first)) {
        let members: Vec<_> = line.iter().enumerate().filter(|(_, f)| agrees(anchor, f)).map(|(i, _)| i).collect();
        // This anchor admits every fit in the line. Other anchors can only admit subsets.
        if members.len() == line.len() {
            return vec![line];
        }
        if seen.insert(members.clone()) {
            subsets.push(members);
        }
    }
    subsets.into_iter().map(|members| members.into_iter().map(|i| line[i]).collect()).collect()
}

/// A whole glyph if the path fits one, otherwise the closest split reading in the faces tried for it.
fn reading_of(s: &Search, part: &Part, index: &RetypeIndex) -> Option<Reading> {
    reading_with_anchors(s, part, index, || anchors(s, part, index))
}

/// Reads a part using the supplied neighboring glyph poses when it needs anchors.
fn reading_with_anchors(s: &Search, part: &Part, index: &RetypeIndex, anchors: impl FnOnce() -> Vec<GlyphMatch>) -> Option<Reading> {
    let last = part.borders.len().checked_sub(1)?;
    let mut whole = glyphs(s, index, &part.faces, part.turn, &s.pieces.get(part.piece)?.path);
    whole.sort_by(|a, b| a.residual.total_cmp(&b.residual));
    if let Some(best) = whole.first() {
        return Some(Reading { spans: vec![(0, last)], worst: best.residual, lines: vec![], lines_omitted: false, whole });
    }
    let fits = fits(s, part, index);
    if !fits.iter().any(|f| f.step.to == last) {
        return None;
    }
    let anchors = (!part.beside.is_empty()).then(anchors);
    reading_from_fits(&part.borders, &fits, anchors.as_deref(), s.tolerance)
}

/// Finds the closest complete split reading and keeps the fits for every complete line.
fn reading_from_fits(borders: &[f64], fits: &[Fit], anchors: Option<&[GlyphMatch]>, tolerance: f64) -> Option<Reading> {
    let last = borders.len().checked_sub(1)?;
    let (first, rest) = fits.split_at(fits.partition_point(|f| f.step.from == 0));
    let mut by_face: HashMap<u32, Vec<&Fit>> = HashMap::new();
    for fit in rest {
        by_face.entry(fit.glyph.face.id()).or_default().push(fit);
    }
    let mut closest: Option<(f64, Vec<Step>)> = None;
    let mut chosen = 0;
    let mut lines = vec![];
    let mut room = MAX_SAVED_FITS;
    let candidates = first
        .iter()
        .flat_map(|f| lines_from(f, by_face.get(&f.glyph.face.id()).map_or(&[][..], Vec::as_slice), anchors, tolerance))
        .filter(|line| line.iter().any(|f| f.step.to == last));
    for line in candidates {
        let steps: Vec<_> = line.iter().map(|f| f.step).collect();
        let Some((worst, row)) = best_row(borders, &steps, None, 0.0) else { continue };
        if closest.as_ref().is_none_or(|(best, _)| worst.total_cmp(best).is_lt()) {
            closest = Some((worst, row));
            chosen = lines.len();
        }
        let Some(left) = room.checked_sub(line.len()) else {
            let (worst, row) = closest?;
            return Some(Reading { spans: row.iter().map(|l| (l.from, l.to)).collect(), worst, lines: vec![], lines_omitted: true, whole: vec![] });
        };
        room = left;
        lines.push(line);
    }
    let (worst, row) = closest?;
    let spans = row.iter().map(|l| (l.from, l.to)).collect();
    lines[..=chosen].rotate_right(1);
    let lines = lines.into_iter().map(|line| line.into_iter().cloned().collect()).collect();
    Some(Reading { spans, worst, lines, lines_omitted: false, whole: vec![] })
}

fn about_as_good(other: f64, chosen: f64, tolerance: f64) -> bool {
    other - chosen < AS_GOOD * tolerance
}

fn cuts_differ(a: f64, b: f64, same_cut: f64) -> bool {
    (a - b).abs() > same_cut
}

/// The row of `steps` (by the border each starts at) from the first of `borders` to the last whose
/// letter furthest from its glyph is closest to it, with that distance: of rows as close, the one of
/// fewest letters. With `other_than`, the borders the letters of another row end at, only a row of
/// another number of letters, or with a cut more than `same_cut` from that row's, counts.
fn best_row(borders: &[f64], steps: &[Step], other_than: Option<&[usize]>, same_cut: f64) -> Option<(f64, Vec<Step>)> {
    /// A border reached: which one, after how many letters, and whether a cut is another one.
    type At = (usize, usize, bool);
    let last = borders.len().checked_sub(1)?;
    let mut best: BTreeMap<At, (f64, Step, bool)> = BTreeMap::new();
    for step in steps {
        let (Some(end), before) = (borders.get(step.to), step.from) else { continue };
        for n in 0..last {
            // Is the cut this letter ends at, the row's `n`th, not the other row's?
            let moved = other_than.is_some_and(|o| o.get(n).and_then(|c| borders.get(*c)).is_none_or(|c| cuts_differ(*c, *end, same_cut)));
            for apart in [false, true] {
                let so_far = if n == 0 { (before == 0 && !apart).then_some(0.0) } else { best.get(&(before, n, apart)).map(|b| b.0) };
                let Some(so_far) = so_far else { continue };
                let worst = step.residual.max(so_far);
                let at = (step.to, n + 1, apart || moved);
                if best.get(&at).is_none_or(|b| worst < b.0) {
                    best.insert(at, (worst, *step, apart));
                }
            }
        }
    }
    let counts = |(border, n, apart): &At| *border == last && *n > 1 && other_than.is_none_or(|o| *apart || *n != o.len());
    let (mut at, worst) =
        best.iter().filter(|(at, _)| counts(at)).min_by(|a, b| a.1.0.total_cmp(&b.1.0).then(a.0.1.cmp(&b.0.1))).map(|(at, b)| (*at, b.0))?;
    let mut row = vec![];
    while at.1 > 0 {
        let (_, step, apart) = best.get(&at)?;
        row.push(*step);
        at = (step.from, at.1 - 1, *apart);
    }
    row.reverse();
    Some((worst, row))
}

/// Pieces whose touching letters lie apart.
pub(super) struct Separated {
    pub(super) pieces: Vec<Piece>,
    /// Which of the pieces before each one is, or is a letter of.
    pub(super) from: Vec<usize>,
    /// The glyphs each letter read from a part matches; none for the other pieces.
    pub(super) matches: Vec<Option<Vec<GlyphMatch>>>,
    /// The conversion face for each part read, by its original piece number.
    conversion_faces: HashMap<usize, u32>,
    /// The IDs of letters cut from a part.
    split_letters: HashSet<NodeId>,
    /// The pieces before whose letters all lie outside the area.
    pub(super) outside: Vec<usize>,
}

impl Separated {
    /// Returns the pieces and the IDs of the split letters. Updates `found` and `rescued` to use
    /// the new piece numbers. Each part read as letters uses one conversion face.
    pub(super) fn renumbered(self, found: &mut Vec<Vec<Vec<GlyphMatch>>>, rescued: &mut HashSet<usize>) -> (Vec<Piece>, HashSet<NodeId>) {
        let (mut parts, mut again) = (Vec::with_capacity(self.pieces.len()), HashSet::new());
        for (k, (from, matches)) in self.from.into_iter().zip(self.matches).enumerate() {
            if matches.is_some() || rescued.contains(&from) {
                again.insert(k);
            }
            parts.push(match matches {
                Some(mut ms) => {
                    let face = self.conversion_faces.get(&from).copied();
                    ms.retain(|m| Some(m.face.id()) == face);
                    vec![ms]
                }
                None => found.get_mut(from).map(std::mem::take).unwrap_or_default(),
            });
        }
        (*found, *rescued) = (parts, again);
        (self.pieces, self.split_letters)
    }
}

/// `pieces` with each part in `read` replaced by its letters. With an `area`, only split letters
/// whose centers lie inside it are kept.
pub(super) fn separated(pieces: Vec<Piece>, read: Vec<Touching>, area: Option<Rect>) -> Separated {
    // Traced pieces use ids starting at the document's next free id. Letters use ids above those pieces, or
    // above the outlines when nothing is traced.
    let mut next = pieces.iter().map(|pc| (pc.image.is_some(), pc.id.0)).max().map_or(0, |(_, id)| id).saturating_add(1);
    let mut read: HashMap<usize, Touching> = read.into_iter().map(|t| (t.piece, t)).collect();
    let mut out = Separated {
        pieces: Vec::with_capacity(pieces.len()),
        from: vec![],
        matches: vec![],
        conversion_faces: HashMap::new(),
        split_letters: HashSet::new(),
        outside: vec![],
    };
    for (i, pc) in pieces.into_iter().enumerate() {
        let Some(Touching { mut letters, conversion_face, .. }) = read.remove(&i) else {
            out.pieces.push(pc);
            out.from.push(i);
            out.matches.push(None);
            continue;
        };
        out.conversion_faces.insert(i, conversion_face);
        let split = letters.len() > 1;
        if split {
            letters.retain(|letter| letter.is_centered_in(area));
            if letters.is_empty() {
                out.outside.push(i);
            }
        }
        for (k, letter) in letters.into_iter().enumerate() {
            let id = NodeId(next);
            if split {
                out.split_letters.insert(id);
            }
            out.pieces.push(Piece {
                id,
                parent: pc.parent,
                after_barrier: pc.after_barrier && k == 0,
                path: letter.path,
                nonzero: pc.nonzero,
                filled: pc.filled,
                appearance: pc.appearance.clone(),
                opacity: pc.opacity,
                blend: pc.blend,
                keeps_outline: pc.keeps_outline,
                image: pc.image,
                other: pc.other,
                // A joined part supplies one sampled ink before the matcher finds its letters.
                sampled: pc.sampled.clone(),
            });
            out.from.push(i);
            out.matches.push(Some(letter.matches));
            next = next.saturating_add(1);
        }
    }
    out
}

#[cfg(test)]
#[path = "retype_touching_tests.rs"]
pub(super) mod tests;
