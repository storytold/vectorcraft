//! Outlined letters whose shapes are united into one contour. Such a shape matches no glyph and has no
//! contour of its own for each letter, so it is cut and read as the touching letters of an image are
//! ([`touching`]). A shape can hold several pieces of ink, such as a word with a gap in it: each piece
//! is a whole glyph or is cut, and all of them must read in one font.
//!
//! Outlines have no pixels to blur them, so their letters must lie closer to the glyphs than traced ones
//! ([`TOLERANCE`]) when the command is given no tolerance. A piece of ink that a glyph fits whole is
//! never cut. A shape stays an outline when it reads as one glyph repeated, or without any letter or
//! digit that is more than a bar: borders, chains and dots are drawn that way too.
//!
//! A shape that does not read level is tried at the turns its straight edges give ([`turns`]), first
//! along the longer side of its box and then across it if still unread.
//! These rules are VectorCraft's own.

use std::cell::LazyCell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use craft_pathops as po;
use kurbo::{Affine, BezPath, PathEl, PathSeg, Shape};
use vectorcraft_doc::{Appearance, NodeId};
use vectorcraft_text::FontFace;
use vectorcraft_text::retype::{GlyphMatch, MAX_FACES, MAX_NEAR_KEYS, NearKey, RetypeIndex, is_plain, near_key, shape_key};

use super::super::Result;
use super::image::{self, grouped, reading_order};
use super::touching::{self, Cut, Room, Search, Touching, UnitedInk};
use super::{
    MAX_PIECES, MAX_SPLIT_CONTOURS, MAX_SPLIT_ELEMENTS, MAX_SPLIT_TOTAL_CONTOURS, Piece, candidates, paints_once, split_groups_with_limit,
    traced_candidates,
};

/// How far a united letter may lie from its glyph when the command is given no tolerance. The cut
/// takes the overlap from both letters, so none is exactly a glyph.
pub(super) const TOLERANCE: f64 = 0.02;

/// The path elements available to the level reading, and again to all turned readings together.
const MAX_TOTAL_ELEMENTS: usize = 1 << 18;

/// The path elements and contours of the shapes that can still be read.
#[derive(Clone, Copy)]
struct ShapeBudget {
    elements: usize,
    contours: usize,
}

impl ShapeBudget {
    fn new() -> Self {
        Self { elements: MAX_TOTAL_ELEMENTS, contours: MAX_SPLIT_TOTAL_CONTOURS }
    }

    /// Takes the `count` elements of one shape. `None` when they do not fit, or when one shape may not have so many.
    fn take_elements(&mut self, count: usize) -> Option<()> {
        self.elements = self.elements.checked_sub(count).filter(|_| count <= MAX_SPLIT_ELEMENTS)?;
        Some(())
    }
}

/// Two letters whose glyph has sizes this close, as a share of the size, are one glyph repeated.
const SAME_SIZE: f64 = 0.05;

/// The directions, over a quarter turn, that [`tilt`] sorts the straight edges of a shape into.
const DIRECTIONS: usize = 360;

/// The most turns [`turns`] gives.
const MAX_TURNS: usize = 4;

/// A letter's ink and the glyphs it matches.
type Letter = (BezPath, Vec<GlyphMatch>);

/// A shape read as united letters, in reading order.
pub(super) struct United {
    /// The shape's number among the pieces.
    pub(super) piece: usize,
    /// Its letters. Each matches glyphs of the same fonts.
    letters: Vec<Letter>,
    /// The ids of the fonts compared, first to last.
    order: Arc<[u32]>,
    /// How far a letter may lie from its glyph.
    tolerance: f64,
}

impl United {
    /// The letters as [`touching::separated`] takes them, matching every font they fit.
    pub(super) fn into_touching(self) -> Option<Touching> {
        let face = self.letters.first()?.1.first()?.face.id();
        Some(Touching::new(self.piece, self.letters, face))
    }

    /// How far the letters are from their closest glyphs, on average.
    fn distance(&self) -> f64 {
        let closest = self.letters.iter().map(|(_, ms)| ms.iter().map(|m| m.residual).fold(f64::INFINITY, f64::min));
        closest.sum::<f64>() / self.letters.len().max(1) as f64
    }

    /// The letters of shape number `piece`, read with its turn `turn` taken back, where the shape has them.
    fn turned(mut self, piece: usize, turn: f64) -> Self {
        let back = Affine::rotate(turn);
        for (path, matches) in &mut self.letters {
            path.apply_affine(back);
            for m in matches {
                m.angle = (m.angle + turn + PI).rem_euclid(TAU) - PI;
                m.origin = back * m.origin;
            }
        }
        self.piece = piece;
        self
    }

    /// The font to set the letters in: of those they all fit, the one with the most of `votes`
    /// ([`super::face_votes`]), then the least distance there, then the closest to these letters. Without a
    /// vote for any of them, the [`touching::preferred_face`].
    fn font(&self, votes: &[(u32, usize, f64)]) -> Option<u32> {
        let voted = |m: &GlyphMatch| votes.iter().any(|(face, ..)| *face == m.face.id());
        if !self.letters.first()?.1.iter().any(voted) {
            return touching::preferred_face(self.letters.iter().map(|(_, ms)| ms.as_slice()), &self.order, self.tolerance);
        }
        let rank = |face: u32| {
            let (count, distance) = votes.iter().find(|(f, ..)| *f == face).map_or((0, f64::INFINITY), |v| (v.1, v.2));
            let own: f64 =
                self.letters.iter().map(|(_, ms)| ms.iter().filter(|m| m.face.id() == face).map(|m| m.residual).fold(f64::INFINITY, f64::min)).sum();
            (count, distance, own)
        };
        let faces = self.letters.first()?.1.iter().map(|m| (rank(m.face.id()), m.face.id()));
        faces.min_by(|(a, _), (b, _)| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)).then(a.2.total_cmp(&b.2))).map(|(_, face)| face)
    }
}

/// Gives each shape in `read` its letters in `found`, all in one font, and returns the shapes' numbers.
pub(super) fn into_found(read: Vec<United>, votes: &[(u32, usize, f64)], found: &mut [Vec<Vec<GlyphMatch>>]) -> HashSet<usize> {
    let mut out = HashSet::new();
    for shape in read {
        let Some((face, parts)) = shape.font(votes).zip(found.get_mut(shape.piece)) else { continue };
        *parts = shape.letters.into_iter().map(|(_, ms)| ms.into_iter().filter(|m| m.face.id() == face).collect()).collect();
        out.insert(shape.piece);
    }
    out
}

/// The slack of a line that shape `pc` starts. It uses the command's `tolerance` or the tolerance
/// of this shape's recovered letters, whichever is wider. A shape with wider slack keeps its own lines.
pub(super) fn line_slack(pc: &Piece, tolerance: f64, united: Option<f64>) -> f64 {
    united.filter(|_| pc.image.is_none()).map_or(tolerance, |u| tolerance.max(u))
}

/// Does a shape read as united letters need a line of its own to preserve how it paints?
pub(super) fn needs_own_line(pc: &Piece) -> bool {
    !paints_once(pc.opacity, pc.blend, &pc.appearance)
}

/// The lines, by index, that set part of a shape which several lines set although it does not paint its
/// overlaps as several objects do ([`paints_once`]). `united` gives the shapes read as united letters.
pub(super) fn painted_apart<'a>(lines: &[Vec<NodeId>], united: impl Iterator<Item = &'a Piece>) -> HashSet<usize> {
    let together: HashSet<NodeId> = united.filter(|pc| needs_own_line(pc)).map(|pc| pc.id).collect();
    let mut set_by: HashMap<NodeId, BTreeSet<usize>> = HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        for id in line.iter().filter(|id| together.contains(id)) {
            set_by.entry(*id).or_default().insert(i);
        }
    }
    set_by.into_values().filter(|lines| lines.len() > 1).flatten().collect()
}

/// A shape and the numbers of its pieces of ink among all of them.
struct Joined {
    piece: usize,
    ink: Range<usize>,
}

/// The shapes of `s` that match nothing and read as united letters, and whether a limit left some
/// unread. If `room` has no cuttable parts or extra piece slots, eligible shapes count as unread.
/// With `any_paint`, shapes with a stroke and those that keep their outline are read too. `faces`
/// supplies the fonts, compared [`MAX_FACES`] at a time. A shape that does not read level is tried in both
/// directions along the longer side of its box. The directions across it are tried while it is still unread.
/// It keeps the reading whose letters lie closest to their glyphs.
pub(super) fn read(s: &Search, room: &mut Room, any_paint: bool, faces: impl FnOnce() -> Vec<Arc<FontFace>>) -> Result<(Vec<United>, bool)> {
    #[cfg(test)]
    super::reading_starts();
    let mut level_budget = ShapeBudget::new();
    let mut indexes = GlyphIndexes::default();
    if s.tolerance.is_nan() || s.tolerance <= 0.0 || room.pieces == 0 || room.parts == 0 {
        return read_level(s, room, any_paint, &mut level_budget, &mut indexes, faces);
    }
    let faces = LazyCell::new(faces);
    let (mut out, mut limited) = read_level(s, room, any_paint, &mut level_budget, &mut indexes, || faces.to_vec())?;
    // Only the readings kept take places of the command's pieces.
    let left = room.pieces;
    let level: HashSet<usize> = out.iter().map(|u| u.piece).collect();
    let mut closest: HashMap<usize, United> = HashMap::new();
    // The shapes read at a turn, and whether a limit cut those readings short.
    let (mut tried, mut short) = (HashSet::new(), false);
    let mut skipped = HashSet::new();
    let mut budget = ShapeBudget::new();
    for nth in 0..MAX_TURNS {
        vectorcraft_doc::cancel::check()?;
        let already_read = |piece: usize| level.contains(&piece) || (nth >= MAX_TURNS / 2 && closest.contains_key(&piece));
        let (at, pieces) = turned_pieces(s, any_paint, already_read, nth, budget, &mut skipped);
        if pieces.is_empty() {
            continue;
        }
        tried.extend(at.iter().map(|(piece, _)| *piece));
        if room.parts == 0 {
            short = true;
            continue;
        }
        let fitted: Vec<touching::Fitted> = vec![vec![]; pieces.len()];
        room.pieces = MAX_PIECES;
        let search = Search { pieces: &pieces, fitted: &fitted, ..*s };
        let reading = read_level(&search, room, any_paint, &mut budget, &mut indexes, || faces.to_vec());
        room.pieces = left;
        let (read, cut) = reading?;
        short |= cut;
        for united in read {
            if let Some(&(piece, turn)) = at.get(united.piece) {
                keep_closest(&mut closest, united.turned(piece, turn));
            }
        }
    }
    skipped.retain(|piece| !closest.contains_key(piece));
    short |= !skipped.is_empty();
    tried.extend(skipped);
    // A limit of the level reading does not count once the turned readings read every shape it left. With
    // `any_paint` a limit may have left fonts out that a shape read has too.
    let unread = |piece: usize| !level.contains(&piece) && !closest.contains_key(&piece);
    limited &= any_paint || closest.is_empty() || eligible_shapes(s, any_paint).any(|(piece, _)| unread(piece));
    limited |= short && (any_paint || tried.iter().any(|piece| !closest.contains_key(piece)));
    let mut turned: Vec<United> = closest.into_values().collect();
    turned.sort_by_key(|u| u.piece);
    for united in turned {
        match room.pieces.checked_sub(united.letters.len().saturating_sub(1)) {
            Some(left) => {
                room.pieces = left;
                out.push(united);
            }
            None => limited = true,
        }
    }
    out.sort_by_key(|u| u.piece);
    Ok((out, limited))
}

/// Puts `united` in `closest`, by its shape, unless the reading of the shape there is as close to its glyphs.
fn keep_closest(closest: &mut HashMap<usize, United>, united: United) {
    match closest.entry(united.piece) {
        Entry::Occupied(mut kept) => {
            if united.distance() < kept.get().distance() {
                kept.insert(united);
            }
        }
        Entry::Vacant(free) => {
            free.insert(united);
        }
    }
}

/// The unread shapes of `s` that [`read_level`] looks for united letters in, each with the
/// `nth` of its [`turns`] taken back, and the number and that turn of each. The shapes that `budget` has no
/// room for go into `skipped`.
fn turned_pieces(
    s: &Search,
    any_paint: bool,
    already_read: impl Fn(usize) -> bool,
    nth: usize,
    mut budget: ShapeBudget,
    skipped: &mut HashSet<usize>,
) -> (Vec<(usize, f64)>, Vec<Piece>) {
    // Reserve space in this copy before rotating. The reading charges the shared budget.
    let turned = eligible_shapes(s, any_paint).filter(|(piece, _)| !already_read(*piece)).filter_map(|(piece, pc)| {
        let count = pc.path.elements().len();
        if count > MAX_SPLIT_ELEMENTS {
            return None;
        }
        let Some(elements) = budget.elements.checked_sub(count) else {
            skipped.insert(piece);
            return None;
        };
        let Some(contours) = contours_left(&pc.path, budget.contours) else {
            skipped.insert(piece);
            return None;
        };
        let turn = turns(&pc.path).get(nth).copied().flatten()?;
        budget = ShapeBudget { elements, contours };
        Some(((piece, turn), Piece { path: touching::level(&pc.path, turn), ..pc.clone() }))
    });
    turned.unzip()
}

/// The turns in radians along the longer side of the box with its [`tilt`] taken back, then across it.
/// Each axis has two directions. Turns near level leave an empty slot.
fn turns(path: &BezPath) -> [Option<f64>; MAX_TURNS] {
    let tilt = tilt(path);
    let bounds = touching::level(path, tilt).bounding_box();
    let mut ordered = [tilt, tilt + PI, tilt - FRAC_PI_2, tilt + FRAC_PI_2];
    if bounds.height() > bounds.width() {
        ordered.rotate_left(MAX_TURNS / 2);
    }
    ordered.map(|turn| (turn.abs() > touching::ASKEW).then_some(turn))
}

/// How far, radians, the straight edges of `path` are turned from level or upright, within an eighth of a turn
/// either way: the direction, over a quarter turn, that half their length at least shares. 0 when there is none.
fn tilt(path: &BezPath) -> f64 {
    // The length of the edges in each direction, and that length times how far past the direction each edge is.
    let mut found = [(0.0f64, 0.0f64); DIRECTIONS];
    let mut total = 0.0;
    for edge in path.segments() {
        let PathSeg::Line(line) = edge else { continue };
        let along = line.p1 - line.p0;
        let length = along.hypot();
        if !(length.is_finite() && length > 0.0) {
            continue;
        }
        let at = along.atan2().rem_euclid(FRAC_PI_2) / FRAC_PI_2 * DIRECTIONS as f64;
        let direction = (at as usize).min(DIRECTIONS - 1);
        found[direction].0 += length;
        found[direction].1 += length * (at - direction as f64);
        total += length;
    }
    // Edges on both sides of a direction's end share it with those of the directions next to it.
    let around = |k: usize| {
        let near = [(k + DIRECTIONS - 1, -1.0), (k, 0.0), (k + 1, 1.0)].map(|(i, step)| (found[i % DIRECTIONS], step));
        let length: f64 = near.iter().map(|((length, _), _)| length).sum();
        let past: f64 = near.iter().map(|((length, past), step)| past + length * step).sum();
        (length, past)
    };
    let most = (0..DIRECTIONS).map(|k| (k, around(k))).max_by(|(_, (a, _)), (_, (b, _))| a.total_cmp(b));
    let Some((k, (length, past))) = most.filter(|(_, (length, _))| *length > 0.0 && 2.0 * length >= total) else { return 0.0 };
    let angle = (k as f64 + past / length) / DIRECTIONS as f64 * FRAC_PI_2;
    if angle > FRAC_PI_4 { angle - FRAC_PI_2 } else { angle }
}

/// [`read`] of the shapes as they lie: only a row of letters turned by at most [`touching::ASKEW`] is read.
fn read_level(
    s: &Search,
    room: &mut Room,
    any_paint: bool,
    budget: &mut ShapeBudget,
    indexes: &mut GlyphIndexes,
    faces: impl FnOnce() -> Vec<Arc<FontFace>>,
) -> Result<(Vec<United>, bool)> {
    // A letter cut from its neighbor is never exactly a glyph.
    if s.tolerance.is_nan() || s.tolerance <= 0.0 {
        return Ok((vec![], false));
    }
    if room.pieces == 0 || room.parts == 0 {
        vectorcraft_doc::cancel::check()?;
        return Ok((vec![], eligible_shapes(s, any_paint).next().is_some()));
    }
    let (shapes, mut ink, mut limited) = shapes(s, any_paint, budget)?;
    if shapes.is_empty() {
        return Ok((vec![], limited));
    }
    let faces = faces();
    let (whole, complete) = whole_glyphs(&Search { pieces: &ink, fitted: &[], ..*s }, &shapes, &faces, indexes)?;
    limited |= !complete;
    let shapes: Vec<Joined> = shapes.into_iter().filter(|shape| whole.get(shape.ink.clone()).is_some_and(can_read)).collect();
    // Only the ink of the shapes that can still read is cut.
    let open: HashSet<usize> = shapes.iter().flat_map(|shape| shape.ink.clone()).collect();
    for (k, pc) in ink.iter_mut().enumerate() {
        pc.keeps_outline = !open.contains(&k);
    }
    let fitted: Vec<touching::Fitted> = whole.iter().map(|w| touching::fitted(std::slice::from_ref(&w.upright))).collect();
    let order: Arc<[u32]> = faces.iter().map(|f| f.id()).collect();
    let search = Search { pieces: &ink, fitted: &fitted, ..*s };
    let verified: Vec<_> = whole.iter().map(|w| w.upright.as_slice()).collect();
    let unread = |cut: &HashMap<usize, Cut>| unread_ink(&search, &shapes, &whole, cut);
    let united = UnitedInk { verified: &verified, unread: &unread };
    let (cut, cut_limited) = touching::read_cuts(&search, room, Some(united), None, || faces)?;
    limited |= cut_limited;
    let cut: HashMap<usize, Cut> = cut.into_iter().map(|c| (c.piece(), c)).collect();
    let mut out = vec![];
    for shape in shapes {
        vectorcraft_doc::cancel::check()?;
        let Some(letters) = read_shape(&search, &shape, &whole, &cut) else {
            limited |= cuts_limited(&search, &shape, &whole, &cut);
            continue;
        };
        limited |= any_paint && fonts_limited(&shape, &whole, &cut);
        match room.pieces.checked_sub(letters.len().saturating_sub(1)) {
            Some(left) => {
                room.pieces = left;
                out.push(United { piece: shape.piece, letters, order: order.clone(), tolerance: s.tolerance });
            }
            None => limited = true,
        }
    }
    Ok((out, limited))
}

/// The unmatched outlines eligible for splitting, before normalizing their ink.
fn eligible_shapes<'a>(s: &Search<'a>, any_paint: bool) -> impl Iterator<Item = (usize, &'a Piece)> {
    s.pieces.iter().zip(s.fitted).enumerate().filter_map(move |(piece, (pc, fit))| {
        // Type strokes each letter, also where the shape has no edge between two.
        let painted = || !pc.keeps_outline && matches!(pc.appearance.stroke_paint(), vectorcraft_color::Paint::None);
        let read = pc.image.is_none() && fit.is_empty() && (any_paint || painted());
        (read && pc.path.is_finite() && !is_plain(&pc.path)).then_some((piece, pc))
    })
}

/// The shapes that may be united letters, the ink of them all, and whether a limit left some out.
fn shapes(s: &Search, any_paint: bool, budget: &mut ShapeBudget) -> Result<(Vec<Joined>, Vec<Piece>, bool)> {
    let (mut out, mut all, mut limited) = (vec![], vec![], false);
    for (piece, pc) in eligible_shapes(s, any_paint) {
        vectorcraft_doc::cancel::check()?;
        let count = pc.path.elements().len();
        if budget.take_elements(count).is_none() {
            limited = true;
            continue;
        }
        let Some(ink) = ink_of(pc, &mut budget.contours).filter(|ink| all.len() + ink.len() <= MAX_PIECES) else {
            limited = true;
            continue;
        };
        let from = all.len();
        all.extend(ink.into_iter().map(|path| Piece {
            id: pc.id,
            parent: None,
            after_barrier: false,
            path,
            nonzero: false,
            filled: true,
            appearance: Appearance::default(),
            opacity: 1.0,
            blend: vectorcraft_color::BlendMode::Normal,
            keeps_outline: false,
            // The ink of one shape is read together, as the letters of one image are.
            image: Some(pc.id),
            other: None,
            sampled: None,
        }));
        if all.len() > from {
            out.push(Joined { piece, ink: from..all.len() });
        }
    }
    Ok((out, all, limited))
}

/// What is left of `contours` once those of `path` are taken. `None` when they do not fit, or are too many.
fn contours_left(path: &BezPath, contours: usize) -> Option<usize> {
    let count = path.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
    contours.checked_sub(count).filter(|_| count <= MAX_SPLIT_CONTOURS)
}

/// The pieces of ink of `pc` in reading order, each one letter or several united ones, under the
/// even-odd rule. `None` when the shape is too complex. Its contours are taken from `contours`.
fn ink_of(pc: &Piece, contours: &mut usize) -> Option<Vec<BezPath>> {
    *contours = contours_left(&pc.path, *contours)?;
    // Its contours apart, so letters of their own paint what the shape paints.
    let rule = if pc.nonzero { FillRule::NonZero } else { FillRule::EvenOdd };
    let ink = po::try_normalize(&PathData::from_bezpath(&pc.path), rule).ok()?.to_bezpath();
    if ink.elements().is_empty() {
        return Some(vec![]);
    }
    // The shape's own contours are counted already.
    let mut room = MAX_SPLIT_CONTOURS;
    let (mut groups, limited) = split_groups_with_limit(&ink, &mut room);
    if limited {
        return None;
    }
    if groups.is_empty() {
        groups.push(ink);
    }
    keep_contours(&pc.path, &mut groups);
    Some(reading_order(grouped(groups)))
}

/// Keep contour order and segments where an isolated group paints the same ink under even-odd fill.
fn keep_contours(path: &BezPath, ink: &mut [BezPath]) {
    let original = vectorcraft_text::retype::clusters(path);
    let boxes: Vec<_> = original.iter().map(Shape::bounding_box).collect();
    for part in ink {
        let b = part.bounding_box();
        let rounding = 1e-6 * b.width().max(b.height()).max(1.0);
        let same_box = |a: kurbo::Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().all(|d| d.abs() <= rounding);
        let Some((i, a)) = boxes.iter().copied().enumerate().find(|&(_, a)| same_box(a)) else { continue };
        if boxes.iter().enumerate().any(|(j, c)| j != i && a.x0 <= c.x1 && c.x0 <= a.x1 && a.y0 <= c.y1 && c.y0 <= a.y1) {
            continue;
        }
        let rule = FillRule::EvenOdd;
        let before = PathData::from_bezpath(&original[i]);
        let after = PathData::from_bezpath(part);
        // Moving an outline by the rounding changes its area by at most this much.
        let room = rounding * original[i].perimeter(rounding);
        let area = |op| po::try_boolean(&before, rule, &after, rule, op, rounding).map(|ink| ink.to_bezpath().area().abs());
        // Two outlines that differ by rounding alone leave slivers between them, which a checked operation refuses. So the
        // areas are compared too: each outline's own, what both paint and what one of them paints.
        if let (Ok(whole), Ok(own), Ok(both), Ok(one)) =
            (po::try_area(&before, rule), po::try_area(&after, rule), area(po::BoolOp::Intersect), area(po::BoolOp::Xor))
            && (whole - own).abs() <= room
            && (whole - both).abs() <= room
            && one <= room
        {
            part.clone_from(&original[i]);
        }
    }
}

/// What a piece of ink is as one glyph.
#[derive(Clone, Default)]
struct Whole {
    /// Some glyph fits it, perhaps turned, or with the distance a traced letter may have: it is not cut.
    fits: bool,
    /// The upright glyphs within the tolerance, the closest first.
    upright: Vec<GlyphMatch>,
    /// A limit kept it from being compared with every font.
    unknown: bool,
}

/// Can a shape with the pieces of ink `ink` read as united letters: is one left to cut, and is every
/// other one a letter?
fn can_read(ink: &[Whole]) -> bool {
    ink.iter().any(|w| !w.fits) && ink.iter().all(|w| !w.unknown && (!w.fits || !w.upright.is_empty()))
}

/// The indexes [`GlyphIndexes`] keeps, each of [`MAX_FACES`] fonts at most.
const KEPT_INDEXES: usize = 4;

/// The glyphs that whole pieces of ink are compared with. A turn leaves the keys of a shape about as they
/// are, so the readings of one shape at several turns share them.
#[derive(Default)]
struct GlyphIndexes {
    exact: BTreeSet<u64>,
    near: Vec<NearKey>,
    /// The indexes of the first groups of fonts, built when they are first read.
    first: Vec<RetypeIndex>,
}

impl GlyphIndexes {
    /// Drops the indexes unless they hold the glyphs that shapes with the keys `exact` and `near` could match.
    fn look_for(&mut self, exact: BTreeSet<u64>, near: Vec<NearKey>) {
        let held = exact.is_subset(&self.exact) && near.iter().all(|key| touching::add_near_key(&mut self.near, *key, 0, None));
        if !held {
            *self = Self { exact, near, first: vec![] };
        }
    }

    fn build(&self, s: &Search, faces: &[Arc<FontFace>]) -> RetypeIndex {
        RetypeIndex::build_near_in(s.db, faces.to_vec(), &self.exact, &self.near, s.script)
    }
}

/// What each of `s.pieces`, the ink of `shapes`, is as one glyph in `faces`, and whether no limit left
/// any of them unknown. `indexes` holds the glyphs of the first fonts for the next reading of the same shapes.
fn whole_glyphs(s: &Search, shapes: &[Joined], faces: &[Arc<FontFace>], indexes: &mut GlyphIndexes) -> Result<(Vec<Whole>, bool)> {
    let mut out = vec![Whole::default(); s.pieces.len()];
    let exact_keys: BTreeSet<u64> = s.pieces.iter().filter_map(|pc| shape_key(&pc.path)).collect();
    let mut keys = vec![];
    for (pc, whole) in s.pieces.iter().zip(&mut out) {
        whole.unknown = near_key(&pc.path).is_some_and(|key| !touching::add_near_key(&mut keys, key, MAX_NEAR_KEYS, None));
    }
    let tolerance = s.tolerance.max(image::DEFAULT_TOLERANCE);
    indexes.look_for(exact_keys, keys);
    for (n, group) in faces.chunks(MAX_FACES).enumerate() {
        if n < KEPT_INDEXES && n == indexes.first.len() {
            let index = indexes.build(s, group);
            indexes.first.push(index);
        }
        let built;
        let index = match indexes.first.get(n) {
            Some(index) => index,
            None => {
                built = indexes.build(s, group);
                &built
            }
        };
        let work = index.near_work_left();
        for (pc, whole) in s.pieces.iter().zip(&mut out) {
            vectorcraft_doc::cancel::check()?;
            let mut found = candidates(&[index], &pc.path, true, false, Some(false), 0.0);
            if !whole.unknown && !index.near_work_is_spent() {
                found.extend(traced_candidates(&[index], &pc.path, tolerance));
            }
            whole.fits |= !found.is_empty();
            whole.upright.extend(touching::upright(&found, 0.0).filter(|m| m.residual <= s.tolerance));
            // The comparison that spends the last of the work may have stopped early.
            whole.unknown |= index.near_work_is_spent();
        }
        // Each reading has the whole allowance.
        index.give_back_near_work(work.saturating_sub(index.near_work_left()));
    }
    for whole in &mut out {
        whole.upright.sort_by(|a, b| a.residual.total_cmp(&b.residual));
    }
    let complete = shapes.iter().all(|shape| out.get(shape.ink.clone()).is_some_and(|ink| ink.iter().all(|w| !w.unknown)));
    Ok((out, complete))
}

/// Uses the closest cuts when they share a font. Otherwise, compares complete readings in each
/// font common to the pieces of ink and rejects competing cuts.
fn read_shape(s: &Search, shape: &Joined, whole: &[Whole], cut: &HashMap<usize, Cut>) -> Option<Vec<Letter>> {
    let preferred = letters(s, shape, whole, cut, None);
    if preferred.is_some() || shape.ink.len() == 1 {
        return preferred;
    }
    let mut common: Option<BTreeSet<u32>> = None;
    for k in shape.ink.clone() {
        let faces: BTreeSet<_> = if whole[k].fits { whole[k].upright.iter().map(|m| m.face.id()).collect() } else { cut.get(&k)?.faces().collect() };
        common = Some(match common {
            Some(before) => before.intersection(&faces).copied().collect(),
            None => faces,
        });
    }
    let distance = |letters: &[Letter]| -> f64 { letters.iter().filter_map(|(_, ms)| ms.first()).map(|m| m.residual).sum() };
    let mut readings: Vec<_> = common?.into_iter().filter_map(|face| letters(s, shape, whole, cut, Some(face)).map(|ls| (face, ls))).collect();
    let complete = readings.iter().map(|(face, _)| *face).collect::<BTreeSet<_>>();
    readings.sort_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)));
    let mut readings = readings.into_iter();
    let (face, mut closest) = readings.next()?;
    let ambiguous = complete.len() > 1
        && shape.ink.clone().filter(|k| !whole[*k].fits).filter_map(|k| cut.get(&k)).any(|c| c.has_competing_cuts(face, &complete, s.tolerance));
    if ambiguous {
        return None;
    }
    for (_, other) in readings {
        if closest.iter().map(|(path, _)| path).eq(other.iter().map(|(path, _)| path)) {
            for ((_, matches), (_, more)) in closest.iter_mut().zip(other) {
                matches.extend(more);
            }
        }
    }
    Some(closest)
}

/// The pieces of ink of the `shapes` that do not read with the readings in `cut`.
fn unread_ink(s: &Search, shapes: &[Joined], whole: &[Whole], cut: &HashMap<usize, Cut>) -> HashSet<usize> {
    shapes.iter().filter(|shape| read_shape(s, shape, whole, cut).is_none()).flat_map(|shape| shape.ink.clone()).collect()
}

/// Whether the cut or font limits may leave part of this shape unread.
fn cuts_limited(s: &Search, shape: &Joined, whole: &[Whole], cut: &HashMap<usize, Cut>) -> bool {
    shape.ink.clone().filter_map(|k| cut.get(&k)).any(|c| c.limited() && (shape.ink.len() > 1 || c.letters(s, None).is_none()))
        || fonts_limited(shape, whole, cut)
}

/// Whether a font that matches every whole glyph is skipped for any cut piece.
fn fonts_limited(shape: &Joined, whole: &[Whole], cut: &HashMap<usize, Cut>) -> bool {
    let mut uncut = whole[shape.ink.clone()].iter().filter(|w| w.fits);
    uncut.next().is_some_and(|first| {
        first.upright.iter().any(|m| {
            let face = m.face.id();
            shape.ink.clone().filter_map(|k| cut.get(&k)).any(|c| !c.tried(face))
                && uncut.clone().all(|w| w.upright.iter().any(|m| m.face.id() == face))
        })
    })
}

/// The whole and cut letters of the shape, with matches in the fonts that read all of them as lettering.
fn letters(s: &Search, shape: &Joined, whole: &[Whole], cut: &HashMap<usize, Cut>, face: Option<u32>) -> Option<Vec<Letter>> {
    let mut out: Vec<Letter> = vec![];
    let mut divided = false;
    for k in shape.ink.clone() {
        if whole[k].fits {
            let glyphs = whole[k].upright.iter().filter(|m| face.is_none_or(|face| m.face.id() == face)).cloned().collect();
            out.push((s.pieces.get(k)?.path.clone(), glyphs));
        } else {
            let letters = cut.get(&k)?.letters(s, face)?;
            divided |= letters.len() > 1;
            out.extend(letters);
        }
    }
    if !divided {
        return None;
    }
    let first: HashSet<u32> = out.first()?.1.iter().map(|m| m.face.id()).collect();
    let faces: HashSet<u32> = first.into_iter().filter(|face| is_lettering(s, &out, *face)).collect();
    for (_, ms) in &mut out {
        ms.retain(|m| faces.contains(&m.face.id()));
    }
    (!faces.is_empty()).then_some(out)
}

/// Are `letters` all glyphs of the font `face`, with a letter or digit among them that is more than a
/// bar, and not one glyph repeated at one size?
fn is_lettering(s: &Search, letters: &[Letter], face: u32) -> bool {
    let glyphs = |letter: &Letter| letter.1.iter().filter(|m| m.face.id() == face).cloned().collect::<Vec<_>>();
    let letters: Vec<Vec<GlyphMatch>> = letters.iter().map(glyphs).collect();
    let Some((first, rest)) = letters.split_first() else { return false };
    if letters.iter().any(Vec::is_empty) {
        return false;
    }
    let repeats = |a: &GlyphMatch, b: &GlyphMatch| a.gid == b.gid && (a.scale - b.scale).abs() <= SAME_SIZE * a.scale;
    let repeated = first.iter().any(|a| rest.iter().all(|ms| ms.iter().any(|b| repeats(a, b))));
    let character = |m: &GlyphMatch| m.ch.is_alphanumeric() && !is_plain(&s.db.outline(&m.face, m.gid));
    !repeated && letters.iter().flatten().any(character)
}

#[cfg(test)]
#[path = "retype_united_tests.rs"]
mod tests;
