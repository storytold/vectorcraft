//! Retype on an image that holds both dark and light lettering. [`super::image`] reads an image in one
//! ink, the first; the opaque pixels left over are its other ink. The parts of the other ink are put in
//! groups by the part of the first ink around them ([`letters`]), so the lettering of each banner is
//! read on its own. A group is lettering when enough of it matches glyphs ([`read`]). The paper
//! between letters, a label and the counter of a letter are not. Each place is read in one ink:
//! a letter with its counter is one letter ([`settled`]). Which ink is read where, and the numbers
//! below, are VectorCraft's own rules.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use kurbo::{BezPath, PathEl, Point, Rect, Shape};
use vectorcraft_doc::{Appearance, Document, Node, NodeId};
use vectorcraft_text::retype::{
    GlyphMatch, MAX_FACES, MAX_NEAR_KEYS, NEAR_WORK, NearKey, RetypeIndex, Script, is_combining_mark, near_key, shape_key,
};
use vectorcraft_text::{FontDb, FontFace};
use vectorcraft_trace as tr;

use super::super::Result;
use super::image::{Ink, InkEdges, MAX_ANCHORS, MAX_PARTS, Sampled, grouped, kept_parts, other_parts, outlines, reading_order, without_specks};
use super::{MAX_PIECES, Piece, apply_retry, face_votes, is_spent, shared_face_matches, sort_near, touching, traced_painted};

/// The share of its convex hull that a solid shape fills, at least. A bar, a disc and the counters of
/// most letters fill more; a letter with one contour and a bend fills less.
const SOLID: f64 = 0.9;

/// The minimum height in traced pixels of a letter that shows lettering, including its dot or accent.
pub(super) const LEAST_HEIGHT: f64 = 6.0;

/// The letters outside a scanned area that tell whether the solid shapes of their group in it are lettering, at most.
const MAX_AROUND: usize = 16;

/// The box checks and outline elements that finding the part around each part of one image may take.
const AROUND_WORK: usize = 100_000_000;

/// How a part lies in the crop it was traced from.
#[derive(Clone, Copy)]
pub(super) struct InCrop {
    /// Whether the crop holds all of it, and it is not all around the scanned area.
    pub(super) whole: bool,
    /// Whether what the crop cuts off of it goes on in the scanned area.
    pub(super) goes_on: bool,
    /// Whether it lies across a side of the scanned area inside the image.
    pub(super) across: bool,
    /// Whether it reaches past the scanned area on all four sides.
    pub(super) all_around: bool,
}

impl InCrop {
    /// A part of an image that is traced whole.
    pub(super) const WHOLE: Self = Self { whole: true, goes_on: false, across: false, all_around: false };
}

/// The letters in the other ink of an image, in the pixels they were traced from.
#[derive(Default)]
pub(super) struct Groups {
    /// Those inside each part of the first ink, and those inside none, in reading order.
    pub(super) groups: Vec<Vec<BezPath>>,
    /// Whether a limit left some out.
    pub(super) limited: bool,
    /// Whether a part that may be a letter goes on past a crop edge inside the image.
    pub(super) goes_on: bool,
    /// Whether a part that goes on past a crop edge may be a letter on a part of the first ink that lies all around the
    /// scanned area, and not the paper beside it ([`Beside`]), or a limit leaves that open.
    pub(super) cut_letter: bool,
    /// Whether a letter lies across a side of the scanned area, or may do so when a limit leaves that open.
    pub(super) across: bool,
    /// Whether only the scanned area was traced, so that a letter across its side is not in the groups.
    pub(super) alone: bool,
    /// Whether the area scan assigns this ink the lighter tone in the source image, if it separates two tones.
    pub(super) light: Option<bool>,
}

impl Groups {
    /// Whether this crop assigns the other ink the opposite tone from the crop that keeps the first ink.
    pub(super) fn swaps_tone(&self, previous: Option<bool>) -> bool {
        matches!((self.light, previous), (Some(light), Some(previous)) if light != previous)
    }

    /// Keeps the earlier groups if only the wider crop hits a limit, and reports parts that go on past the kept crop
    /// and a letter across a side of the scanned area.
    pub(super) fn keep_round(&mut self, other: Self, first: bool) {
        if first || self.limited || !other.limited {
            *self = other;
        } else {
            self.across |= other.across;
            self.limited = self.goes_on;
        }
    }

    /// Takes over whether a letter lies across a side of the scanned area from `margin`, the groups of a wider crop. A
    /// margin that hit a limit may lack that letter, so what these groups show counts too.
    pub(super) fn take_across(&mut self, margin: &Self) {
        self.across = margin.across || (margin.limited && self.across);
    }

    /// Whether a limit left some letters out, or the groups were traced from the area alone and its side cuts off a
    /// letter.
    pub(super) fn truncated(&self) -> bool {
        self.limited || (self.alone && self.across)
    }

    /// Keeps the letters in reading order up to the room left for the other ink.
    pub(super) fn truncate(&mut self, mut room: usize) {
        self.groups.retain_mut(|group| {
            self.limited |= group.len() > room;
            group.truncate(room);
            room -= group.len();
            !group.is_empty()
        });
    }
}

/// An ink part, in the pixels it was traced from.
struct Part {
    path: BezPath,
    bounds: Rect,
    /// Its outer contour when it has a hole, which other parts can lie in.
    outer: Option<BezPath>,
}

impl Part {
    fn new(path: BezPath) -> Self {
        let outer = holed(&path).then(|| path.subpaths().max_by(|a, b| a.area().abs().total_cmp(&b.area().abs())));
        let outer = outer.flatten().map(|contour| BezPath::from_vec(contour.to_vec()));
        Self { bounds: path.bounding_box(), outer, path }
    }

    /// Whether it is as high as a letter, at least, and more than a solid shape.
    fn may_be_letter(&self) -> bool {
        self.bounds.height() >= LEAST_HEIGHT && !is_solid_shape(&self.path)
    }
}

/// Whether `path` has more than one contour.
fn holed(path: &BezPath) -> bool {
    path.subpaths().nth(1).is_some()
}

/// A point in the ink of `path`: the middle of its widest stretch halfway down it, or halfway down
/// its first contour when `path` has no ink there, as between the dots of a colon.
pub(super) fn ink_point(path: &BezPath) -> Option<Point> {
    let halfway = |path: &BezPath| {
        let y = path.bounding_box().center().y;
        let mut xs: Vec<f64> = InkEdges::new(path).crossings(y).collect();
        xs.sort_by(f64::total_cmp);
        let widest = xs.as_chunks::<2>().0.iter().max_by(|[a, b], [c, d]| (b - a).total_cmp(&(d - c)))?;
        Some(Point::new((widest[0] + widest[1]) * 0.5, y))
    };
    halfway(path).or_else(|| halfway(&BezPath::from_vec(path.subpaths().next()?.to_vec())))
}

/// The area and the length of the convex hull of `points`.
pub(super) fn hull_size(mut points: Vec<Point>) -> (f64, f64) {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    // One side of the hull, from the first point to the last.
    let side = |points: &mut dyn Iterator<Item = Point>| {
        let mut out: Vec<Point> = vec![];
        for p in points {
            while let [.., a, b] = out.as_slice() {
                if (*b - *a).cross(p - *b) > 0.0 {
                    break;
                }
                out.pop();
            }
            out.push(p);
        }
        out
    };
    let mut hull = side(&mut points.iter().copied());
    hull.extend(side(&mut points.iter().rev().copied()));
    let edges = || hull.iter().zip(hull.iter().cycle().skip(1));
    // Measured from a point of the hull, so the area of a small shape far from the origin is not lost to rounding.
    let from = hull.first().copied().unwrap_or_default();
    let twice: f64 = edges().map(|(a, b)| (*a - from).cross(*b - from)).sum();
    (twice.abs() * 0.5, edges().map(|(a, b)| a.distance(*b)).sum())
}

/// Is `path` a solid shape: one contour that fills nearly all of its convex hull ([`SOLID`])? A bar,
/// a dot, a triangle or the counter of a letter is one, and shows no lettering by itself.
pub(super) fn is_solid_shape(path: &BezPath) -> bool {
    if holed(path) {
        return false;
    }
    let bounds = path.bounding_box();
    let fine = bounds.width().max(bounds.height()) * 0.002;
    if !(fine.is_finite() && fine > 0.0) {
        return true;
    }
    let mut points = vec![];
    kurbo::flatten(path.iter(), fine, |el| {
        if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
            points.push(p);
        }
    });
    path.area().abs() >= SOLID * hull_size(points).0
}

/// The number of the smallest of `holders` around each of `parts`, if any. `None` when that takes
/// more than `work`, which it comes out of.
fn around(parts: &[Part], holders: &[Part], work: &mut usize) -> Result<Option<Vec<Option<usize>>>> {
    let holders: Vec<(usize, Rect, &BezPath)> = holders.iter().enumerate().filter_map(|(i, p)| Some((i, p.bounds, p.outer.as_ref()?))).collect();
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        vectorcraft_doc::cancel::check()?;
        let mut smallest: Option<(f64, usize)> = None;
        if let Some(at) = ink_point(&part.path) {
            for (i, bounds, outer) in &holders {
                let near = bounds.contains(at) && smallest.is_none_or(|(area, _)| bounds.area() < area);
                let Some(left) = work.checked_sub(if near { outer.elements().len() + 1 } else { 1 }) else { return Ok(None) };
                *work = left;
                if near && outer.winding(at) != 0 {
                    smallest = Some((bounds.area(), *i));
                }
            }
        }
        out.push(smallest.map(|(_, i)| i));
    }
    Ok(Some(out))
}

/// Whether two or more letters made of `parts` lie directly in one of the parts `grounds`: one that is more
/// than a solid shape, and another at least half as high, which may be a bar, as an I is. `None` when a
/// limit leaves that open.
pub(super) fn has_lettered_ground(parts: Vec<BezPath>, grounds: Vec<BezPath>) -> Result<Option<bool>> {
    let parts: Vec<Part> = parts.into_iter().map(Part::new).collect();
    let grounds: Vec<Part> = grounds.into_iter().map(Part::new).collect();
    let mut work = AROUND_WORK;
    let Some(held) = around(&parts, &grounds, &mut work)? else { return Ok(None) };
    let mut by_ground: BTreeMap<usize, Vec<BezPath>> = BTreeMap::new();
    for (part, ground) in parts.into_iter().zip(held) {
        if let Some(ground) = ground {
            by_ground.entry(ground).or_default().push(part.path);
        }
    }
    let (mut room, mut limited) = (MAX_PARTS, false);
    for parts in by_ground.into_values().filter(|parts| parts.len() > 1) {
        vectorcraft_doc::cancel::check()?;
        let (parts, cut) = kept_parts(parts, room)?;
        limited |= cut;
        room -= parts.len();
        let letters: Vec<Part> = without_specks(grouped(parts)).into_iter().map(Part::new).collect();
        let highest = letters.iter().filter(|part| part.may_be_letter()).map(|part| part.bounds.height()).fold(0.0, f64::max);
        if highest > 0.0 && letters.iter().filter(|part| part.bounds.height() * 2.0 >= highest).count() > 1 {
            return Ok(Some(true));
        }
    }
    Ok((!limited).then_some(false))
}

/// Whether `raster` has pixels without paint.
fn has_clear_pixels(raster: &tr::Raster) -> bool {
    raster.rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 128)
}

/// What a part of the other ink that goes on past a crop edge is, beside a part of the first ink that lies all
/// around the scanned area.
#[derive(Clone, Copy, PartialEq)]
enum Beside {
    /// The paper beside that ink: it holds a corner of the crop.
    Paper,
    /// A solid shape ([`is_solid_shape`]), as a cell of a ruled grid is. It may be a letter such as an I when
    /// other letters lie on that ink.
    Solid,
    /// A shape that may be a letter by itself.
    Letter,
}

impl Beside {
    /// `inside` is the crop without its outermost pixels.
    fn of(part: &Part, inside: Rect) -> Self {
        let corners = [inside.x0, inside.x1].into_iter().flat_map(|x| [inside.y0, inside.y1].map(|y| Point::new(x, y)));
        // A letter can leave the crop by two sides that meet and not hold the corner between them.
        if corners.into_iter().any(|corner| part.path.winding(corner) != 0) {
            Beside::Paper
        } else if is_solid_shape(&part.path) {
            Beside::Solid
        } else {
            Beside::Letter
        }
    }
}

/// The parts of `raster` in the ink that `ink` is not, with `first` those in `ink`. Both inks together have
/// at most [`MAX_ANCHORS`] anchors; `None` when the other ink has more.
fn parts_in_other_ink(raster: &tr::Raster, ink: Ink, first: &[BezPath], traced: Option<Vec<BezPath>>) -> Result<Option<Vec<BezPath>>> {
    if ink.threshold == 0 {
        return Ok(Some(vec![]));
    }
    let taken: usize = first.iter().map(|p| p.elements().len()).sum();
    match MAX_ANCHORS.checked_sub(taken) {
        None | Some(0) => Ok(None),
        Some(left) => match traced {
            Some(parts) => Ok((parts.iter().map(|p| p.segments().count()).sum::<usize>() <= left).then_some(parts)),
            None => Ok(other_parts(raster, ink, left)?.map(outlines)),
        },
    }
}

/// The letters of `raster` in the ink that `ink` is not, with `first` the parts in `ink`. Those inside
/// one part of `first` are a group. A part with two or more shapes of the first ink directly in it that
/// may be letters is paper or a label and is left out. A free-standing group stays clear of the
/// raster edge. Each group needs a whole letter at least [`LEAST_HEIGHT`] high that is more than a
/// solid shape ([`is_solid_shape`]), so dots and stems join before this check. `keep` tells how the part
/// with a box lies in `raster`: whole parts are read, and those that can continue into a wider crop or lie
/// across a side of the scanned area are reported.
pub(super) fn letters(raster: &tr::Raster, ink: Ink, first: &[BezPath], keep: impl Fn(Rect) -> InCrop) -> Result<Groups> {
    letters_within(raster, ink, first, keep, AROUND_WORK)
}

/// [`letters`], with at most `work` steps to find the part around each part ([`around`]).
pub(super) fn letters_within(raster: &tr::Raster, ink: Ink, first: &[BezPath], keep: impl Fn(Rect) -> InCrop, work: usize) -> Result<Groups> {
    letters_inner(raster, ink, first, None, keep, work)
}

/// [`letters`] with the other ink already traced in the pixels of `raster`.
pub(super) fn letters_from_outlines(
    raster: &tr::Raster,
    ink: Ink,
    first: &[BezPath],
    traced: Vec<BezPath>,
    keep: impl Fn(Rect) -> InCrop,
) -> Result<Groups> {
    letters_inner(raster, ink, first, Some(traced), keep, AROUND_WORK)
}

/// Whether one of `letters` shows that they are lettering: it is at least [`LEAST_HEIGHT`] high and more than a
/// solid shape.
fn show_lettering(letters: &[BezPath]) -> bool {
    letters.iter().any(|p| p.bounding_box().height() >= LEAST_HEIGHT && !is_solid_shape(p))
}

/// Whether a hole in one of `first`, the parts of the first ink, lies across a side of the scanned area. It may be
/// a letter in the other ink.
fn hole_across(first: &[BezPath], keep: impl Fn(Rect) -> InCrop) -> bool {
    first.iter().filter(|part| keep(part.bounding_box()).across).any(|part| {
        let contours: Vec<Rect> = part.subpaths().map(|contour| contour.bounding_box()).collect();
        let outer = contours.iter().map(|b| b.area()).fold(0.0, f64::max);
        contours.iter().any(|b| b.area() < outer && keep(*b).across)
    })
}

/// Whether one of the groups `unread`, which are not read, is lettering with a letter `across` a side of the scanned
/// area. The parts are grouped first, since the side can pass between a dot and its stem. At most [`MAX_PARTS`] parts are
/// grouped, whole groups at a time. A group past that counts when one of its parts lies across a side, which comes with it.
fn letter_across(unread: Vec<(bool, Vec<BezPath>)>, across: impl Fn(Rect) -> bool) -> Result<bool> {
    let mut room = MAX_PARTS;
    for (crossing, parts) in unread {
        vectorcraft_doc::cancel::check()?;
        // The box of a group with such a letter lies across the side too.
        if !parts.iter().map(|p| p.bounding_box()).reduce(|a, b| a.union(b)).is_some_and(&across) {
            continue;
        }
        let Some(left) = room.checked_sub(parts.len()) else {
            if crossing {
                return Ok(true);
            }
            continue;
        };
        room = left;
        let letters = without_specks(grouped(parts));
        if show_lettering(&letters) && letters.iter().any(|p| across(p.bounding_box())) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether one of the solid shapes that the crop cuts off, with these middles, lies on one of the `lettered` parts of
/// `first`, whose letters show that it may be a letter too. Cut off, it is a notch in the part it lies on: the one with
/// the smallest box around its middle. `true` when looking for those parts takes more than `work` steps.
fn solid_beside_letters(first: &[Part], lettered: &HashSet<usize>, solids: &[Point], work: usize) -> Result<bool> {
    if lettered.is_empty() || solids.is_empty() {
        return Ok(false);
    }
    if solids.len().saturating_mul(first.len()) > work {
        return Ok(true);
    }
    for middle in solids {
        vectorcraft_doc::cancel::check()?;
        let holders = first.iter().enumerate().filter(|(_, part)| part.bounds.contains(*middle));
        let smallest = holders.min_by(|(_, a), (_, b)| a.bounds.area().total_cmp(&b.bounds.area()));
        if smallest.is_some_and(|(i, _)| lettered.contains(&i)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn letters_inner(
    raster: &tr::Raster,
    ink: Ink,
    first: &[BezPath],
    traced: Option<Vec<BezPath>>,
    keep: impl Fn(Rect) -> InCrop,
    mut work: usize,
) -> Result<Groups> {
    // An opaque image shows letters in the other ink only in the holes of the first ink.
    let readable = first.iter().any(holed) || has_clear_pixels(raster);
    // On a part all around the area, a letter that the crop cuts off is no hole but a notch.
    if !readable && !first.iter().any(|part| keep(part.bounding_box()).all_around) {
        return Ok(Groups::default());
    }
    let limited = || Ok(Groups { limited: readable, across: hole_across(first, &keep), cut_letter: true, ..Groups::default() });
    let Some(others) = parts_in_other_ink(raster, ink, first, traced)? else { return limited() };
    if others.is_empty() {
        return Ok(Groups::default());
    }
    let others: Vec<Part> = others.into_iter().map(Part::new).collect();
    let inside = Rect::new(1.0, 1.0, f64::from(raster.width) - 1.0, f64::from(raster.height) - 1.0);
    if !readable {
        let cut_letter = others.iter().any(|part| keep(part.bounds).goes_on && Beside::of(part, inside) == Beside::Letter);
        return Ok(Groups { cut_letter, ..Groups::default() });
    }
    let first: Vec<Part> = first.iter().cloned().map(Part::new).collect();
    let (Some(held), Some(grounds)) = (around(&first, &others, &mut work)?, around(&others, &first, &mut work)?) else { return limited() };
    // One such shape may be an uneven counter: whether the part around it is a glyph tells.
    let (mut lettered_once, mut paper) = (HashSet::new(), HashSet::new());
    for i in first.iter().zip(held).filter_map(|(part, held)| held.filter(|_| part.may_be_letter())) {
        if !lettered_once.insert(i) {
            paper.insert(i);
        }
    }
    let (mut out, mut cropped) = (Groups::default(), false);
    // The middles of the solid shapes that the crop cuts off.
    let mut solids = vec![];
    let mut by_ground: BTreeMap<Option<usize>, Vec<BezPath>> = BTreeMap::new();
    // The groups with a part across a side of the scanned area.
    let mut crossing = HashSet::new();
    // In an opaque crop the parts on no ground are its paper. Among clear pixels they may be light letters.
    let clear = has_clear_pixels(raster);
    for (i, (part, ground)) in others.into_iter().zip(grounds).enumerate() {
        let loose_at_edge = ground.is_none() && !inside.contains_rect(part.bounds);
        cropped |= loose_at_edge;
        if paper.contains(&i) {
            continue;
        }
        let lies = keep(part.bounds);
        let beside = (lies.goes_on || loose_at_edge).then(|| Beside::of(&part, inside));
        if lies.goes_on {
            out.goes_on = true;
            out.cut_letter |= beside == Some(Beside::Letter);
            solids.extend((beside == Some(Beside::Solid)).then(|| part.bounds.center()));
            // Such a letter is reported also when the crop does not hold all of it.
            out.across |= clear && lies.across && beside != Some(Beside::Paper) && part.may_be_letter();
        }
        // Paper with a clear hole or corner is in no group.
        if lies.whole && beside != Some(Beside::Paper) {
            if lies.across {
                crossing.insert(ground);
            }
            by_ground.entry(ground).or_default().push(part.path);
        }
    }
    // The groups that are not read, or only in part.
    let mut unread = vec![];
    if cropped {
        unread.extend(by_ground.remove(&None).filter(|_| clear).map(|parts| (crossing.contains(&None), parts)));
    }
    let mut room = MAX_PARTS.saturating_sub(first.iter().filter(|part| keep(part.bounds).whole).count());
    // The parts of the first ink all around the area with letters on them.
    let mut lettered = HashSet::new();
    for (ground, parts) in by_ground {
        vectorcraft_doc::cancel::check()?;
        if !out.across && parts.len() > room {
            unread.push((crossing.contains(&ground), parts.clone()));
        }
        // Limit the raw parts by whole rows so grouping has bounded work and keeps dots with stems.
        let (parts, cut) = kept_parts(parts, room)?;
        out.limited |= cut;
        // A group that holds no letter takes its room too: grouping its parts is the work this limits.
        room = room.saturating_sub(parts.len());
        let letters = without_specks(grouped(parts));
        if show_lettering(&letters) {
            out.across |= letters.iter().any(|p| keep(p.bounding_box()).across);
            lettered.extend(ground.filter(|i| first.get(*i).is_some_and(|part| keep(part.bounds).all_around)));
            out.groups.push(reading_order(letters));
        }
    }
    // A letter across the side of the area is reported also when its group does not fit.
    out.across = out.across || letter_across(unread, |b| keep(b).across)?;
    out.cut_letter = out.cut_letter || solid_beside_letters(&first, &lettered, &solids, work)?;
    // From the top of the image, as the letters of each.
    out.groups.sort_by_cached_key(|letters| {
        let top = letters.iter().map(|p| p.bounding_box().y0).fold(f64::INFINITY, f64::min);
        // A float past the ends of the range takes the end.
        top as i64
    });
    Ok(out)
}

/// The letters of `group`, a group of the other ink, to read for a scan of `area`: those centered in it, and
/// after them the parts that lie across its edge, which may be touching letters with one centered in it. When
/// all of those centered in it are solid shapes, as the I of TI is, which show no lettering by themselves, the
/// closest letters around them, at most [`MAX_AROUND`], come last: [`read`] judges the group by them and
/// leaves them out.
pub(super) fn in_area(group: Vec<BezPath>, area: Rect) -> Vec<BezPath> {
    let (mut read, around): (Vec<BezPath>, Vec<BezPath>) = group.into_iter().partition(|path| area.contains(path.bounding_box().center()));
    let show_none = read.iter().all(is_solid_shape);
    let (across, around): (Vec<BezPath>, Vec<BezPath>) = around.into_iter().partition(|path| super::lies_across(path.bounding_box(), area));
    let held = |paths: &[BezPath]| paths.iter().map(|path| path.bounding_box()).reduce(|a, b| a.union(b));
    let middle = held(&read).or_else(|| held(&across)).map(|held| held.center());
    read.extend(across);
    if let Some(middle) = middle.filter(|_| show_none) {
        let off = |path: &BezPath| path.bounding_box().center().distance_squared(middle);
        let mut around: Vec<(f64, BezPath)> = around.into_iter().map(|path| (off(&path), path)).collect();
        around.sort_by(|a, b| a.0.total_cmp(&b.0));
        read.extend(around.into_iter().take(MAX_AROUND).map(|(_, path)| path));
    }
    read
}

/// The pieces of group `group` of the letters in the other ink of image `n`, held by `parent`. They
/// take their ids once the command has all its pieces ([`add`]).
pub(super) fn pieces_of(
    n: &Node,
    parent: Option<NodeId>,
    group: usize,
    letters: impl Iterator<Item = BezPath>,
    appearance: &Appearance,
) -> Vec<Piece> {
    letters
        .enumerate()
        .map(|(k, path)| Piece {
            id: n.id,
            parent,
            after_barrier: k == 0,
            path,
            nonzero: false,
            filled: true,
            appearance: appearance.clone(),
            opacity: n.opacity,
            blend: n.blend,
            keeps_outline: false,
            image: Some(n.id),
            other: Some(group),
            sampled: None,
        })
        .collect()
}

/// Whether `pc` is centered in `area`, when one is given.
pub(super) fn is_centered_in(pc: &Piece, area: Option<Rect>) -> bool {
    area.is_none_or(|area| area.contains(pc.path.bounding_box().center()))
}

/// `next`, the letters in the other ink of one more image, to put after `others`, those of the images before
/// it. When these and the `first` pieces in the first ink are more than [`MAX_PIECES`], the letters around the
/// `area` ([`in_area`]) go from both, so that they take no slot from one in it. `places` is as [`add`] takes it.
/// Returns the remaining letters from `next` and whether any letters were removed.
pub(super) fn with_room(
    mut next: Vec<Piece>,
    first: usize,
    others: &mut Vec<Piece>,
    places: &mut [(usize, usize)],
    area: Option<Rect>,
) -> (Vec<Piece>, bool) {
    let total = others.len() + next.len();
    if area.is_none() || first + total <= MAX_PIECES {
        return (next, false);
    }
    next.retain(|pc| is_centered_in(pc, area));
    let mut letters = std::mem::take(others).into_iter();
    for (_, count) in places {
        let before = others.len();
        others.extend(letters.by_ref().take(*count).filter(|pc| is_centered_in(pc, area)));
        *count = others.len() - before;
    }
    let removed = others.len() + next.len() < total;
    (next, removed)
}

/// The first `room` of `others`, letters in the other ink, and whether that leaves some out. The letters
/// kept of a group that loses some are painted with the color of their own pixels.
pub(super) fn first_of(mut others: Vec<Piece>, room: usize) -> (Vec<Piece>, bool) {
    let of = |pc: &Piece| -> Group { (pc.image, pc.other) };
    let Some(group) = others.get(room).map(of) else { return (others, false) };
    others.truncate(room);
    let start = others.iter().rposition(|pc| of(pc) != group).map_or(0, |last| last + 1);
    let kept = others.get_mut(start..).unwrap_or_default();
    if let Some(appearance) = Sampled::appearance(kept.iter().filter_map(|pc| pc.sampled.as_ref())) {
        for pc in kept {
            pc.appearance = appearance.clone();
        }
    }
    (others, true)
}

/// Gives the pieces centered in the area first claim on the room, keeping the selected pieces in
/// their input order. An empty source map means the retained pieces use their original numbers.
fn first_for_read(mut others: Vec<Piece>, room: usize, area: Option<Rect>) -> (Vec<Piece>, Vec<usize>, bool) {
    if area.is_none() || others.len() <= room {
        let (others, cut) = first_of(others, room);
        return (others, vec![], cut);
    }

    let mut inside = others.iter().filter(|pc| is_centered_in(pc, area)).count().min(room);
    let mut context = room - inside;
    let mut from = Vec::with_capacity(room);
    let mut i = 0;
    others.retain(|pc| {
        let slots = if is_centered_in(pc, area) { &mut inside } else { &mut context };
        let keep = *slots > 0;
        if keep {
            *slots -= 1;
            from.push(i);
        }
        i += 1;
        keep
    });
    (others, from, true)
}

/// Puts the letters in the other ink, `others`, into `pieces`, their ids from `next` on. `places` holds,
/// for each image, how many of the pieces in the first ink come before its letters, and how many of
/// `others` those are; any more come last. `true` when [`MAX_PIECES`] left some out.
pub(super) fn add(pieces: &mut Vec<Piece>, others: Vec<Piece>, places: &[(usize, usize)], next: u64) -> bool {
    let (others, cut) = first_of(others, MAX_PIECES.saturating_sub(pieces.len()));
    let mut all = Vec::with_capacity(pieces.len() + others.len());
    let mut others = others.into_iter().enumerate().map(|(k, pc)| Piece { id: NodeId(next.saturating_add(k as u64)), ..pc });
    let mut first = std::mem::take(pieces).into_iter();
    let mut before = 0;
    for (at, count) in places {
        all.extend(first.by_ref().take(at.saturating_sub(before)));
        all.extend(others.by_ref().take(*count));
        before = *at;
    }
    all.extend(first);
    all.extend(others);
    *pieces = all;
    cut
}

/// `pieces` without the letters in the other ink, and those letters, each in the order they have.
pub(super) fn split(pieces: Vec<Piece>) -> (Vec<Piece>, Vec<Piece>) {
    pieces.into_iter().partition(|pc| pc.other.is_none())
}

/// What is left of the near matching allowance for the other ink.
pub(super) struct Near {
    /// Slots for distinct keys whose shapes have yet to be admitted.
    keys: usize,
    admitted: Vec<NearKey>,
    pub(super) work: u64,
}

impl Near {
    /// What is left with `keys` near keys looked up in `indexes`, the first of which has the glyphs
    /// compared first.
    pub(super) fn left(keys: &[NearKey], indexes: &[RetypeIndex]) -> Self {
        let work = indexes.first().filter(|_| !keys.is_empty()).map_or(NEAR_WORK, RetypeIndex::near_work_left);
        Self { keys: MAX_NEAR_KEYS.saturating_sub(keys.len()), admitted: keys.to_vec(), work }
    }

    /// Reuses an admitted key or takes a slot for a new one.
    pub(super) fn admit(&mut self, key: NearKey) -> bool {
        self.slot(key).is_some()
    }

    /// The slot of an admitted key, or a new one for another key. `None` when none is left.
    fn slot(&mut self, key: NearKey) -> Option<usize> {
        if let Some(slot) = self.admitted.iter().position(|admitted| *admitted == key) {
            return Some(slot);
        }
        self.keys = self.keys.checked_sub(1)?;
        self.admitted.push(key);
        Some(self.admitted.len() - 1)
    }
}

/// What the letters in the other ink are compared with.
pub(super) struct Search<'a> {
    pub(super) db: &'a FontDb,
    pub(super) d: &'a Document,
    /// The shapes in the first ink, and the outlined ones.
    pub(super) first: &'a [Piece],
    /// Whether each of `first` matches a glyph.
    pub(super) read: &'a [bool],
    /// Only the characters of this script are compared.
    pub(super) script: Option<Script>,
    pub(super) tolerance: f64,
    /// Only letters centered in it count, when given.
    pub(super) area: Option<Rect>,
}

/// The lettering read in the other ink.
#[derive(Default)]
pub(super) struct OtherInk {
    pub(super) pieces: Vec<Piece>,
    /// Which of the pieces given each one is, or, for letters that touch, is a letter of.
    pub(super) from: Vec<usize>,
    /// The glyphs each piece matches, as `type.retype` has them.
    pub(super) found: Vec<Vec<Vec<GlyphMatch>>>,
    /// The glyphs of every font compared that each piece matches, `None` for one that matches none.
    pub(super) matches: Vec<Option<Vec<GlyphMatch>>>,
    /// The pieces matched in the faces of the pieces beside them, by number.
    pub(super) rescued: HashSet<usize>,
    /// The ids of the letters read from one part.
    pub(super) split_letters: HashSet<NodeId>,
    /// How many pieces each face fits ([`face_votes`]).
    pub(super) votes: Vec<(u32, usize, f64)>,
    pub(super) indexes: Vec<RetypeIndex>,
    /// The shapes in the first ink that are the inside of one of these letters, by number.
    pub(super) hidden: HashSet<usize>,
    /// Whether a limit left some unread.
    pub(super) limited: bool,
    /// How many of the comparisons given reading them took.
    pub(super) used: u64,
}

/// Reads the letters `others` in the other ink, matched with the fonts `faces` gives, [`MAX_FACES`]
/// at a time, and with those of the letters beside them, and cut where they touch. The comparisons and
/// the cuts come out of what the first ink left of the command's limits, `near` and `cuts`.
pub(super) fn read(s: &Search, others: Vec<Piece>, near: Near, cuts: touching::Room, faces: impl FnOnce() -> Vec<Arc<FontFace>>) -> Result<OtherInk> {
    read_in(s, others, near, cuts, faces, matched)
}

/// [`read`] for a list of fonts: each letter is compared with every font, also past the ones that match it.
pub(super) fn read_for_list(
    s: &Search,
    others: Vec<Piece>,
    near: Near,
    cuts: touching::Room,
    faces: impl FnOnce() -> Vec<Arc<FontFace>>,
) -> Result<OtherInk> {
    read_in(s, others, near, cuts, faces, matched_in_all)
}

/// Gives centered parts the first cuts while keeping the same piece numbers and matched neighbors in both passes.
fn cut_in_area(
    s: &touching::Search,
    area: Option<Rect>,
    room: &mut touching::Room,
    near: &mut Near,
    faces: Vec<Arc<FontFace>>,
) -> Result<(Vec<touching::Touching>, bool)> {
    let centered = |pc: &Piece| is_centered_in(pc, area);
    let needs_priority = area.is_some()
        && s.pieces
            .iter()
            .zip(s.fitted)
            .filter(|(pc, fit)| pc.image.is_some() && !pc.keeps_outline && fit.is_empty())
            .map(|(pc, _)| pc)
            .skip_while(|pc| centered(pc))
            .any(centered);
    if !needs_priority {
        return touching::read_with_near(s, room, Some(near), || faces);
    }

    // The outline flag skips cutting without hiding a matched neighbor.
    let mut pieces = s.pieces.to_vec();
    for pc in &mut pieces {
        pc.keeps_outline |= !centered(pc);
    }
    let inside = touching::Search { pieces: &pieces, ..*s };
    let (mut read, limited) = touching::read_with_near(&inside, room, Some(near), || faces.clone())?;
    for (pc, original) in pieces.iter_mut().zip(s.pieces) {
        pc.keeps_outline = original.keeps_outline || centered(original);
    }
    let outside = touching::Search { pieces: &pieces, ..*s };
    let (more, cut) = touching::read_with_near(&outside, room, Some(near), || faces)?;
    read.extend(more);
    Ok((read, limited || cut))
}

/// [`read`], the letters matched whole as `matched` does.
fn read_in(
    s: &Search,
    others: Vec<Piece>,
    mut near: Near,
    cuts: touching::Room,
    faces: impl FnOnce() -> Vec<Arc<FontFace>>,
    matched: impl FnOnce(&Search, &[Piece], &mut Near, &[Arc<FontFace>]) -> Result<Matched>,
) -> Result<OtherInk> {
    #[cfg(test)]
    super::reading_starts();
    let (all, mut cuts) = (others.len(), cuts);
    let (others, source, cut) = first_for_read(others, cuts.take(all), s.area);
    if others.is_empty() {
        return Ok(OtherInk { limited: cut, ..OtherInk::default() });
    }
    // The keys looked up for the cuts of the first ink take their slots.
    for key in cuts.near_keys() {
        near.admit(*key);
    }
    // Their ids go past those of the letters cut from the parts of the first ink.
    let last = s.first.iter().chain(&others).filter(|pc| pc.image.is_some()).map(|pc| pc.id.0).max().unwrap_or(0);
    let numbered = others.into_iter().enumerate().map(|(k, pc)| Piece { id: NodeId(last.saturating_add(1 + k as u64)), ..pc });
    let others: Vec<Piece> = numbered.collect();
    let faces = faces();
    let given = near.work;
    let (indexes, mut found, admitted, share, mut limited) = matched(s, &others, &mut near, &faces)?;
    limited |= cut;
    let votes = face_votes(&found);
    let build = |set: Vec<Arc<FontFace>>, keys: &[NearKey]| {
        let keys: Vec<_> = keys.iter().copied().filter(|key| admitted.contains(key)).collect();
        RetypeIndex::build_near_in(s.db, set, &BTreeSet::new(), &keys, s.script).with_near_work(share)
    };
    let (mut rescued, remaining) = shared_face_matches(&others, &mut found, build, s.tolerance, s.tolerance);
    if let Some(remaining) = remaining {
        near.work -= share - remaining;
        limited |= !admitted.is_empty() && remaining == 0;
    }
    let fitted: Vec<touching::Fitted> = found.iter().map(|parts| touching::fitted(parts)).collect();
    let search = touching::Search { db: s.db, d: s.d, pieces: &others, fitted: &fitted, script: s.script, tolerance: s.tolerance };
    let (apart, cut) = cut_in_area(&search, s.area, &mut cuts, &mut near, faces)?;
    limited |= cut;
    // Letters outside the area stay until [`settled`] has judged their group by them.
    let separated = touching::separated(others, apart, None);
    // The letters cut from a part keep the glyphs of one font for the type, and of every font for the list.
    let (from, every) = (separated.from.clone(), separated.matches.clone());
    let (pieces, split_letters) = separated.renumbered(&mut found, &mut rescued);
    let votes = if votes.is_empty() { face_votes(&found) } else { votes };
    // A letter is listed when its own middle lies in the area, wherever that of the part it was cut from lies.
    // The letters around those only tell whether the group is lettering ([`in_area`]).
    let listed: Vec<bool> = pieces.iter().map(|pc| is_centered_in(pc, s.area)).collect();
    let (kept, hidden) = settled(s, &pieces, &found, &listed)?;
    // The indexes hold the comparisons kept back for them.
    let left = indexes.iter().map(RetypeIndex::near_work_left).fold(near.work, u64::saturating_add);
    let used = given.saturating_sub(left);
    let mut out = OtherInk { votes, indexes, split_letters, hidden, limited, used, ..OtherInk::default() };
    // A group starts a line, and so does the letter after one that is left out.
    let (mut last, mut barrier) = (None, true);
    for (i, ((((mut pc, from), every), parts), kept)) in pieces.into_iter().zip(from).zip(every).zip(found).zip(kept).enumerate() {
        if !kept || listed.get(i) != Some(&true) {
            barrier = true;
            continue;
        }
        let group = (pc.image, pc.other);
        pc.after_barrier = barrier || last != Some(group);
        (last, barrier) = (Some(group), false);
        if rescued.contains(&i) {
            out.rescued.insert(out.pieces.len());
        }
        out.pieces.push(pc);
        out.from.push(source.get(from).copied().unwrap_or(from));
        out.matches.push(every.or_else(|| parts.first().cloned()));
        out.found.push(parts);
    }
    Ok(out)
}

/// The indexes and glyphs that [`matched`] gives, the near keys and comparisons a further index
/// may use, and whether a limit left some letters unread.
type Matched = (Vec<RetypeIndex>, Vec<Vec<Vec<GlyphMatch>>>, Vec<NearKey>, u64, bool);

/// The glyphs of `faces` that each of `others` matches whole. Only new near keys take slots.
/// `near.work` is shared out between the indexes, one for each [`MAX_FACES`] fonts and one more.
/// The indexes given back are the first and those with glyphs of a letter that the ones before
/// them have none of.
fn matched(s: &Search, others: &[Piece], near: &mut Near, faces: &[Arc<FontFace>]) -> Result<Matched> {
    let keys = others.iter().filter_map(|pc| shape_key(&pc.path)).collect();
    let (near_keys, mut limited) = admitted_keys(s, others, near);
    let sets = faces.chunks(MAX_FACES);
    let share = near.work / (sets.len() as u64 + 1);
    let tolerance = if near_keys.is_empty() { 0.0 } else { s.tolerance };
    let mut indexes: Vec<RetypeIndex> = vec![];
    let mut found: Vec<Vec<Vec<GlyphMatch>>> = vec![vec![]; others.len()];
    for faces in sets {
        if !indexes.is_empty() && found.iter().all(|parts| !parts.is_empty()) {
            break;
        }
        let index = RetypeIndex::build_near_in(s.db, faces.iter().cloned(), &keys, &near_keys, s.script).with_near_work(share);
        let mut fits = indexes.is_empty();
        for (pc, parts) in others.iter().zip(&mut found).filter(|(_, parts)| parts.is_empty()) {
            vectorcraft_doc::cancel::check()?;
            let ms = candidates(&[&index], &pc.path, tolerance);
            if !ms.is_empty() {
                fits = true;
                parts.push(ms);
            }
        }
        if fits {
            indexes.push(index);
        } else {
            limited |= tolerance > 0.0 && index.near_work_is_spent();
            near.work -= share - index.near_work_left();
        }
    }
    if indexes.len() > 1 {
        match_in_every(&indexes, others, &mut found, tolerance)?;
    }
    // The retained indexes keep their remaining comparisons for matching in a line's face.
    near.work -= share * indexes.len() as u64;
    limited |= tolerance > 0.0 && indexes.iter().any(RetypeIndex::near_work_is_spent);
    Ok((indexes, found, near_keys, share, limited))
}

/// The piece numbers, with those centered in the area first and each set in input order.
fn piece_order(others: &[Piece], area: Option<Rect>) -> Vec<usize> {
    let numbers = 0..others.len();
    if area.is_none() {
        return numbers.collect();
    }
    let (mut centered, nearby): (Vec<_>, Vec<_>) = numbers.partition(|&i| is_centered_in(&others[i], area));
    centered.extend(nearby);
    centered
}

/// The near keys of `others` that take a slot of `near`, and whether some find none.
fn admitted_keys(s: &Search, others: &[Piece], near: &mut Near) -> (Vec<NearKey>, bool) {
    let (mut keys, mut slots, mut limited) = (vec![], HashSet::new(), false);
    if s.tolerance > 0.0 {
        for key in piece_order(others, s.area).into_iter().filter_map(|i| near_key(&others[i].path)) {
            match near.slot(key) {
                Some(slot) if slots.insert(slot) => keys.push(key),
                Some(_) => {}
                None => limited = true,
            }
        }
    }
    (keys, limited)
}

/// [`matched`] with the glyphs of every font of `faces` for each letter, the closest first ([`sort_near`]).
/// The one index given back is of the first fonts.
fn matched_in_all(s: &Search, others: &[Piece], near: &mut Near, faces: &[Arc<FontFace>]) -> Result<Matched> {
    let keys = others.iter().filter_map(|pc| shape_key(&pc.path)).collect();
    let (near_keys, mut limited) = admitted_keys(s, others, near);
    let sets = faces.chunks(MAX_FACES);
    let share = near.work / (sets.len() as u64 + 1);
    let tolerance = if near_keys.is_empty() { 0.0 } else { s.tolerance };
    let mut indexes: Vec<RetypeIndex> = vec![];
    let mut every: Vec<Vec<GlyphMatch>> = vec![vec![]; others.len()];
    let order = piece_order(others, s.area);
    for faces in sets {
        let index = RetypeIndex::build_near_in(s.db, faces.iter().cloned(), &keys, &near_keys, s.script).with_near_work(share);
        for &i in &order {
            vectorcraft_doc::cancel::check()?;
            every[i].extend(candidates(&[&index], &others[i].path, tolerance));
        }
        limited |= tolerance > 0.0 && index.near_work_is_spent();
        if indexes.is_empty() {
            near.work -= share;
            indexes.push(index);
        } else {
            near.work -= share - index.near_work_left();
        }
    }
    let parts = |mut matches: Vec<GlyphMatch>| {
        sort_near(&mut matches);
        if matches.is_empty() { vec![] } else { vec![matches] }
    };
    Ok((indexes, every.into_iter().map(parts).collect(), near_keys, share, limited))
}

/// Matches each of `others` again in all of `indexes`: a letter that matched in one set of fonts can take
/// the font the letters beside it matched in. An index without comparisons left doesn't give its near
/// matches again, so the ones in `found` then stay, among the new ones ([`apply_retry`]).
pub(super) fn match_in_every(indexes: &[RetypeIndex], others: &[Piece], found: &mut [Vec<Vec<GlyphMatch>>], tolerance: f64) -> Result<()> {
    let every: Vec<&RetypeIndex> = indexes.iter().collect();
    for (pc, parts) in others.iter().zip(found) {
        vectorcraft_doc::cancel::check()?;
        let ms = candidates(&every, &pc.path, tolerance);
        if ms.is_empty() {
            continue;
        }
        let earlier = std::mem::replace(parts, vec![ms]);
        if tolerance > 0.0 && indexes.iter().any(is_spent) {
            apply_retry(parts, earlier, true);
        }
    }
    Ok(())
}

/// The painted exact fits first, then the near fits of other glyphs.
fn candidates(indexes: &[&RetypeIndex], path: &BezPath, tolerance: f64) -> Vec<GlyphMatch> {
    let mut exact: Vec<_> = indexes.iter().flat_map(|ix| traced_painted(ix, ix.all_matches(path), path, 0.0)).collect();
    if tolerance > 0.0 {
        let id = |m: &GlyphMatch| (m.face.id(), m.gid);
        let already: HashSet<_> = exact.iter().map(id).collect();
        let near = indexes.iter().flat_map(|ix| traced_painted(ix, ix.near_matches(path, tolerance), path, tolerance));
        exact.extend(near.filter(|m| !already.contains(&id(m))));
    }
    exact
}

/// The shapes of one ink, to find the one around a point.
struct Places<'a> {
    pieces: &'a [Piece],
    bounds: Vec<Rect>,
}

impl<'a> Places<'a> {
    fn new(pieces: &'a [Piece]) -> Self {
        Self { pieces, bounds: pieces.iter().map(|pc| pc.path.bounding_box()).collect() }
    }

    /// The number and the size of the smallest shape around `at` in `image`, smaller than `below`,
    /// of those that `among` takes.
    fn around(&self, at: Point, image: Option<NodeId>, below: f64, among: impl Fn(usize) -> bool) -> Option<(usize, f64)> {
        let holds = |i: usize, bounds: &Rect| {
            bounds.area() < below
                && bounds.contains(at)
                && among(i)
                && self.pieces.get(i).is_some_and(|pc| pc.image == image && pc.path.subpaths().any(|contour| contour.winding(at) != 0))
        };
        let held = self.bounds.iter().enumerate().filter(|(i, bounds)| holds(*i, bounds));
        held.map(|(i, bounds)| (i, bounds.area())).min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// The image of a letter in the other ink, and the number of its group there.
type Group = (Option<NodeId>, Option<usize>);

/// How many letters of a group are left, how many of them are read, and whether one shows lettering.
#[derive(Default)]
struct Tally {
    all: usize,
    read: usize,
    lettering: bool,
}

impl Tally {
    fn add(&mut self, read: bool, lettering: bool) {
        self.all += 1;
        self.read += usize::from(read);
        self.lettering |= lettering;
    }

    fn is_lettering(&self) -> bool {
        self.lettering && 2 * self.read >= self.all
    }
}

/// Which of the letters `others` in the other ink are kept, given the glyphs `found` for each, and the
/// shapes of `s.first` that are the inside of one of them.
///
/// Of a letter in one ink and what lies in it in the other, one is read. Inside a letter of the first
/// ink nothing else is. Inside a letter of the other ink, a solid shape is its counter, and
/// a shape that is not solid and matches a glyph is the letter instead. A group is then kept when at
/// least half of what is left of it matches glyphs, including a letter or digit whose whole path
/// has multiple contours or bends away from its hull. A dotted i counts here, and a solid counter
/// on its own does not.
///
/// `listed` tells which of `others` the result can hold. What lies in any other stays. The listed letters
/// that show lettering by themselves keep their group, whatever is read of the others.
/// Unread shapes across the area's edge do not count in the nearby-letter vote.
fn settled(s: &Search, others: &[Piece], found: &[Vec<Vec<GlyphMatch>>], listed: &[bool]) -> Result<(Vec<bool>, HashSet<usize>)> {
    let is_read = |i: usize| found.get(i).is_some_and(|parts| parts.iter().flatten().any(|m| !is_combining_mark(m.ch)));
    let first_read = |i: usize| s.read.get(i).copied().unwrap_or(false);
    let (first, places) = (Places::new(s.first), Places::new(others));
    let mut kept = vec![true; others.len()];
    for (i, pc) in others.iter().enumerate().filter(|(i, _)| is_read(*i)) {
        vectorcraft_doc::cancel::check()?;
        let Some(at) = ink_point(&pc.path) else { continue };
        let letter = first.around(at, pc.image, f64::INFINITY, first_read);
        // A shape between the two that is no letter, as a badge in a ring, holds lettering of its own.
        if letter.is_some_and(|(_, size)| first.around(at, pc.image, size, |k| !first_read(k)).is_none()) {
            kept[i] = false;
        }
    }
    // The solid shapes in the letters of the other ink, each with its letter.
    let mut inside: Vec<(usize, usize)> = vec![];
    let images: HashSet<Option<NodeId>> = others.iter().map(|pc| pc.image).collect();
    for (k, pc) in s.first.iter().enumerate().filter(|(_, pc)| images.contains(&pc.image)) {
        vectorcraft_doc::cancel::check()?;
        let Some(at) = ink_point(&pc.path) else { continue };
        let Some((i, _)) = places.around(at, pc.image, f64::INFINITY, |i| kept.get(i) == Some(&true) && is_read(i)) else { continue };
        if is_solid_shape(&pc.path) {
            inside.push((k, i));
        } else if first_read(k) {
            kept[i] = false;
        }
    }
    let is_character = |i: usize| found.get(i).is_some_and(|parts| parts.iter().flatten().any(|m| m.ch.is_alphanumeric()));
    // Each group has a tally for listed letters and one that also considers nearby letters.
    let mut groups: HashMap<Group, (Tally, Tally)> = HashMap::new();
    for (i, pc) in others.iter().enumerate().filter(|(i, _)| kept.get(*i) == Some(&true)) {
        let (own, all) = groups.entry((pc.image, pc.other)).or_default();
        let (read, lettering) = (is_read(i), is_character(i) && !is_solid_shape(&pc.path));
        if listed.get(i) == Some(&true) {
            own.add(read, lettering);
        }
        if read || !s.area.is_some_and(|area| super::lies_across(pc.path.bounding_box(), area)) {
            all.add(read, lettering);
        }
    }
    for (pc, kept) in others.iter().zip(&mut kept) {
        *kept &= groups.get(&(pc.image, pc.other)).is_some_and(|(own, all)| own.is_lettering() || all.is_lettering());
    }
    let is_listed = |i: usize| kept.get(i) == Some(&true) && listed.get(i) == Some(&true);
    let hidden = inside.into_iter().filter(|(_, i)| is_listed(*i)).map(|(k, _)| k).collect();
    Ok((kept, hidden))
}
