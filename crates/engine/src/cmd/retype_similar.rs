//! Fonts that look like the selected outlined text, or the lettering in selected placed images, and
//! are not here (`type.retypeSimilar`): when no font the app has matches, the Retype panel offers
//! to download one of them. A table of letter shapes measured ahead of time
//! ([`vectorcraft_text::letter_shapes`]) stands in for the fonts' files, so nothing is requested.
//! These are look-alikes: the font the lettering was set in may be another one. The suggestions,
//! their order and their limits are VectorCraft's own.

use std::{cell::OnceCell, collections::BTreeSet, sync::Arc};

use kurbo::{BezPath, Line, PathEl, Point, Rect, Shape as _};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, cancel};
use vectorcraft_text::FontDb;
use vectorcraft_text::letter_shapes::{LetterShape, LetterShapes, MAX_DISTANCE};
use vectorcraft_text::retype::is_plain;

use super::super::{CommandSpec, EngineError, Result, Session, bad, cmd};
use super::{MAX_SPLIT_TOTAL_CONTOURS, Piece, image, selected_roots, split_groups_with_limit};

pub(in crate::cmd) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "type.retypeSimilar",
        "Find Similar Fonts to Download",
        [],
        None,
        "{count?: 1..50 (default 10)} the font families that are not here and whose letters look like the selected outlined text or the lettering in selected readable placed images, from a table of the Latin letters and digits of the Google Fonts, Noto and Craft Fonts families in the built-in font list; nothing is requested or downloaded and the document does not change; a compound path of several letters is split within the path limits, an outlined dot or accent goes with its outlined letter, and plain shapes (a rectangle or a triangle) and marks far smaller than the letters are left out; the letters in an image's other ink (light text on a dark badge) are compared only where the loaded fonts match enough of them, as type.retype reads them; each shape is compared with every letter of a face, upright and unturned, at any size, and a family ranks by the mean difference of its closest face (measured faces are nearest Regular and Bold, upright and italic, with duplicate letter shapes omitted) → {fonts: [{family, style (that face's own name), source (the font source's ID), likeness (1: the letters look the same, 0: the least alike listed)}], imagesNotRead (selected images not read, as type.retypeFonts lists them), truncated (selection or comparison limits left shapes uncompared, including paths left whole by splitting limits, skipped by the edge limit or too complex to measure)}, closest first; empty when no family looks alike or fewer than three different letters are selected; an error when no closed path, compound path or readable placed image is selected; similar fonts, not identified ones: the lettering may be in another font; the web build has no table, so the command is an error there; a count that is not a whole number from 1 to 50 is an error",
        super::fonts::has_searchable_text,
        retype_similar
    )]
}

/// The families listed when `count` is left out.
const DEFAULT_COUNT: usize = 10;
/// The most families one query lists.
const MAX_COUNT: usize = 50;
/// The most letters compared with the table.
const MAX_PARTS: usize = 512;
/// The most parts grouped with their marks, before plain shapes are left out.
const MAX_SCAN_PARTS: usize = 4096;
/// The budget one search has to find contours that cross: estimated flattening work, edge scans and edge comparisons.
/// The work done for a skipped path stays counted. Measuring a letter has limits of its own
/// ([`LetterShape::of_with_limit`]).
const MAX_EDGE_COMPARISONS: usize = 4_000_000;
/// A part at most this much of another one's height can be its dot or accent.
const MARK_HEIGHT: f64 = 0.4;
/// A dot or accent lies at most this much of the letter's height away from it.
const MARK_GAP: f64 = 0.5;
/// Parts less than this much of the median height are marks between letters (a period, a hyphen).
const LETTER_HEIGHT: f64 = 0.4;

/// A font that looks like the selection.
#[derive(Clone, Debug, PartialEq)]
pub struct SimilarFont {
    /// The ID of the font source that has it.
    pub source: String,
    pub family: String,
    /// The style of the face that looks most alike.
    pub style: String,
    /// 1 when its letters look the same, down to 0 for the least alike listed.
    pub likeness: f64,
}

/// The fonts found and whether any shapes were left out by the search limits.
#[derive(Debug)]
pub struct SimilarResult {
    pub fonts: Vec<SimilarFont>,
    pub truncated: bool,
}

/// A search for fonts like the selection, made away from its session, so the app can run it off
/// the UI thread. A cancel ([`vectorcraft_doc::cancel`]) stops it.
pub struct SimilarSearch {
    /// The document as it was, and what was selected in it.
    content: Arc<Document>,
    roots: Vec<NodeId>,
    /// The part of the selection it compares, in document space; all of it when `None`.
    area: Option<Rect>,
    /// The shapes it compares, by their number among those in `area`; every shape when empty.
    members: BTreeSet<usize>,
}

impl SimilarSearch {
    /// The search for the selection of the active document of `s`.
    pub fn prepare(s: &Session) -> Result<Self> {
        Self::prepare_in(s, None, &[])
    }

    /// [`Self::prepare`] for part of the selection: the shapes whose middle lies in `area`, as
    /// `type.retypeScan`'s `area` takes them, and the `members` of a group that command found with the
    /// same `area`, which numbers the shapes in it. With no members, every shape in `area`, or every one for
    /// `None`, but those in an image's other ink that [`Self::pieces`] leaves out.
    pub fn prepare_in(s: &Session, area: Option<Rect>, members: &[usize]) -> Result<Self> {
        Ok(SimilarSearch { content: s.doc()?.doc.clone(), roots: selected_roots(s)?, area, members: members.iter().copied().collect() })
    }

    /// The shapes compared, and whether shapes past the limits were left out. Without members, the
    /// shapes in an image's other ink count where the fonts of `db` show that they are letters, as in
    /// the scan ([`super::fonts::rank_pieces`]), and a shape across the edge of the area counts whole when a
    /// letter read from it is centered in the area.
    pub(super) fn pieces(&self, db: &FontDb) -> Result<(Vec<Piece>, bool)> {
        let (pieces, mut truncated, _) = super::retype_pieces_in(&self.content, &self.roots, Some(image::DEFAULT_THRESHOLD), self.area)?;
        let read;
        let members = if !self.members.is_empty() {
            &self.members
        } else if pieces.iter().any(|pc| pc.other.is_some() || !super::inks::is_centered_in(pc, self.area)) {
            let ranked = super::fonts::rank_pieces(db, &self.content, (pieces.clone(), truncated), None, false, None, self.area)?;
            truncated = ranked.limited;
            // A shape centered in the area counts whole when none of the letters it reads as does.
            read = ranked.from.into_iter().chain(ranked.outside).collect::<BTreeSet<usize>>();
            &read
        } else {
            return Ok((pieces, truncated));
        };
        // The scan numbers the shapes in this order too ([`super::fonts::RankedPieces::from`]).
        let compared = pieces.into_iter().enumerate().filter(|(i, _)| members.contains(i)).map(|(_, pc)| pc).collect();
        Ok((compared, truncated))
    }

    /// The families like the selection that are not here, the closest first, at most `count`.
    pub fn run(&self, count: usize) -> Result<SimilarResult> {
        self.run_in(count, FontDb::global(), table()?)
    }

    /// [`Self::run`] with the fonts of `db` here and the letter shapes of `table`.
    fn run_in(&self, count: usize, db: &FontDb, table: &LetterShapes) -> Result<SimilarResult> {
        let (pieces, pieces_truncated) = self.pieces(db)?;
        let (letters, letters_truncated) = letters(&pieces)?;
        let (found, shapes_truncated) = table.similar(&letters, count, &|face| !db.has_family(&face.family))?;
        let likeness = |distance: f64| (1.0 - distance / MAX_DISTANCE).clamp(0.0, 1.0);
        let fonts = found
            .into_iter()
            .map(|s| SimilarFont {
                source: s.face.source.clone(),
                family: s.face.family.clone(),
                style: s.face.style.clone(),
                likeness: likeness(s.distance),
            })
            .collect();
        Ok(SimilarResult { fonts, truncated: pieces_truncated || letters_truncated || shapes_truncated })
    }
}

/// The letter shapes of the Google Fonts, Noto and Craft Fonts families in the built-in font list, read once.
/// `crates/text/examples/letter_shapes.rs` writes them.
#[cfg(not(target_arch = "wasm32"))]
fn table() -> Result<&'static LetterShapes> {
    static TABLE: std::sync::OnceLock<Option<LetterShapes>> = std::sync::OnceLock::new();
    let read = || {
        let mut bytes = vec![];
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&include_bytes!("../../data/letter-shapes.bin.gz")[..]), &mut bytes).ok()?;
        LetterShapes::from_bytes(&bytes)
    };
    TABLE.get_or_init(read).as_ref().ok_or_else(|| EngineError::Other("the table of letter shapes can't be read".into()))
}

#[cfg(target_arch = "wasm32")]
fn table() -> Result<&'static LetterShapes> {
    Err(EngineError::Other("Similar fonts to download are not available on the web".into()))
}

/// A shape of the selection that may be a letter.
struct Part {
    path: BezPath,
    bounds: Rect,
    nonzero: bool,
    plain: bool,
    traced: bool,
}

/// Whether two nonparallel edges meet within both finite segments.
fn edges_cross(a: Line, b: Line) -> bool {
    let (r, s) = (a.p1 - a.p0, b.p1 - b.p0);
    let offset = b.p0 - a.p0;
    let det = r.cross(s);
    det != 0.0 && (0.0..=1.0).contains(&(offset.cross(s) / det)) && (0.0..=1.0).contains(&(offset.cross(r) / det))
}

/// Rejoin contours whose outlines cross and whose bounds overlap by at least half the narrower one's width. The letters
/// of a joined script cross in a narrower strip where they connect, so they stay apart. If the edge
/// budget stops the search, discard the compound path's groups and report the limit.
fn join_overlapping_groups(mut groups: Vec<BezPath>, edge_budget: &mut usize) -> Result<(Vec<BezPath>, bool)> {
    groups.retain(BezPath::is_finite);
    let bounds: Vec<_> = groups.iter().map(|path| path.bounding_box()).collect();
    let outlines = vec![OnceCell::new(); groups.len()];
    let edges = |i: usize, edge_budget: &mut usize| -> Result<_> {
        if let Some(edges) = outlines[i].get() {
            return Ok(Some(edges));
        }
        let estimate = groups[i].elements().len().saturating_mul(8);
        let Some(remaining) = edge_budget.checked_sub(estimate) else {
            return Ok(None);
        };
        *edge_budget = remaining;
        cancel::check()?;
        Ok(Some(outlines[i].get_or_init(|| {
            let mut edges = Vec::new();
            let (mut start, mut last) = (Point::ZERO, Point::ZERO);
            let mut push = |from, to| {
                if from != to {
                    edges.push((Line::new(from, to), Rect::from_points(from, to)));
                }
            };
            let b = bounds[i];
            kurbo::flatten(&groups[i], (b.width().max(b.height()) * 0.002).max(f64::MIN_POSITIVE), |el| match el {
                PathEl::MoveTo(p) => {
                    push(last, start);
                    (start, last) = (p, p);
                }
                PathEl::LineTo(p) => {
                    push(last, p);
                    last = p;
                }
                PathEl::ClosePath => {
                    push(last, start);
                    last = start;
                }
                _ => {}
            });
            push(last, start);
            edges
        })))
    };
    let mut parents: Vec<_> = (0..groups.len()).collect();
    let root = |parents: &[usize], mut i: usize| {
        while parents[i] != i {
            i = parents[i];
        }
        i
    };
    let mut candidates = Vec::new();
    for (i, a) in bounds.iter().enumerate() {
        cancel::check()?;
        'pairs: for (j, b) in bounds[..i].iter().enumerate() {
            let overlap = a.intersect(*b);
            if overlap.height() > 0.0 && overlap.width() > 0.0 && overlap.width() >= a.width().min(b.width()) * 0.5 {
                cancel::check()?;
                let (left, right) = (root(&parents, j), root(&parents, i));
                if left == right {
                    continue;
                }
                let Some(a_edges) = edges(i, edge_budget)? else {
                    return Ok((vec![], true));
                };
                let Some(b_edges) = edges(j, edge_budget)? else {
                    return Ok((vec![], true));
                };
                let scan = a_edges.len() + b_edges.len();
                if scan > *edge_budget {
                    return Ok((vec![], true));
                }
                *edge_budget -= scan;
                candidates.clear();
                candidates.extend(b_edges.iter().filter(|(_, b)| b.overlaps(overlap)).map(|&(line, _)| line));
                for &(line, b) in a_edges {
                    cancel::check()?;
                    if !b.overlaps(overlap) {
                        continue;
                    }
                    for &other in &candidates {
                        if *edge_budget == 0 {
                            return Ok((vec![], true));
                        }
                        *edge_budget -= 1;
                        if edge_budget.is_multiple_of(1024) {
                            cancel::check()?;
                        }
                        if edges_cross(line, other) {
                            parents[left.max(right)] = left.min(right);
                            continue 'pairs;
                        }
                    }
                }
            }
        }
    }
    // Append in the original order, keeping each glyph at its first group's position.
    for i in 0..groups.len() {
        cancel::check()?;
        let first = root(&parents, i);
        if first != i {
            let path = std::mem::take(&mut groups[i]);
            groups[first].extend(path);
        }
    }
    Ok((groups.into_iter().enumerate().filter_map(|(i, path)| (parents[i] == i).then_some(path)).collect(), false))
}

/// How the letters of `pieces` look: compound paths of several letters split, dots and accents put
/// with their letters, and what says nothing about a font left out. A compound path whose groups
/// cannot be resolved within the edge budget is skipped and reported as truncated.
fn letters(pieces: &[Piece]) -> Result<(Vec<LetterShape>, bool)> {
    letters_with_edge_budget(pieces, MAX_EDGE_COMPARISONS)
}

fn letters_with_edge_budget(pieces: &[Piece], mut edge_budget: usize) -> Result<(Vec<LetterShape>, bool)> {
    let mut budget = MAX_SPLIT_TOTAL_CONTOURS;
    let mut parts: Vec<Part> = vec![];
    let mut truncated = false;
    'pieces: for piece in pieces {
        cancel::check()?;
        let from_image = piece.image.is_some();
        let (groups, split_limited) = if from_image { (vec![], false) } else { split_groups_with_limit(&piece.path, &mut budget) };
        truncated |= split_limited;
        let whole = groups.is_empty().then(|| piece.path.clone());
        let (groups, join_limited) = join_overlapping_groups(groups, &mut edge_budget)?;
        if join_limited {
            truncated = true;
            continue;
        }
        for path in groups.into_iter().chain(whole) {
            let bounds = path.bounding_box();
            if bounds.width() > 0.0 && bounds.height() > 0.0 && path.is_finite() {
                if parts.len() == MAX_SCAN_PARTS {
                    truncated = true;
                    break 'pieces;
                }
                let plain = is_plain(&path);
                parts.push(Part { path, bounds, nonzero: piece.nonzero, plain, traced: from_image });
            }
        }
    }
    let mut parts = with_marks(parts)?;
    // Before the median height: a page's frames and bars are no letters.
    parts.retain(|p| !p.plain);
    let mut heights: Vec<f64> = parts.iter().map(|p| p.bounds.height()).collect();
    heights.sort_by(f64::total_cmp);
    let median = heights.get(heights.len() / 2).copied().unwrap_or_default();
    let mut out = vec![];
    for (at, part) in parts.iter().filter(|p| p.bounds.height() >= median * LETTER_HEIGHT).enumerate() {
        if at == MAX_PARTS {
            truncated = true;
            break;
        }
        cancel::check()?;
        let (shape, limited) = LetterShape::of_with_limit(&part.path, part.nonzero);
        truncated |= limited;
        out.extend(shape);
    }
    Ok((out, truncated))
}

/// Join each outlined dot and accent to the nearest far taller outlined part right above or below it.
/// The letters traced from images are already grouped.
fn with_marks(parts: Vec<Part>) -> Result<Vec<Part>> {
    let mut heights: Vec<_> = parts.iter().filter(|p| !p.plain && !p.traced).map(|p| p.bounds.height()).collect();
    heights.sort_by(f64::total_cmp);
    let quartile = (heights.len() * 3 / 4).min(heights.len().saturating_sub(1));
    let max_plain_height = 2.0 * heights.get(quartile).copied().unwrap_or(f64::INFINITY);
    let letter_of = |mark: &Rect| {
        let near = |(at, part): (usize, &Part)| {
            let b = part.bounds;
            if part.traced || (part.plain && (b.width() > b.height() * 0.5 || b.height() > max_plain_height)) {
                return None;
            }
            let gap = (b.y0 - mark.y1).max(mark.y0 - b.y1);
            let beside = b.x1.min(mark.x1) - b.x0.max(mark.x0);
            let fits = mark.height() <= b.height() * MARK_HEIGHT && beside >= mark.width() * 0.5 && (0.0..=b.height() * MARK_GAP).contains(&gap);
            fits.then_some((at, gap))
        };
        parts.iter().enumerate().filter_map(near).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(at, _)| at)
    };
    let mut letters = Vec::with_capacity(parts.len());
    for part in &parts {
        cancel::check()?;
        letters.push(if part.traced { None } else { letter_of(&part.bounds) });
    }
    // A mark's letter is far taller than the mark, so following the letters ends at one that is no mark.
    let root = |mut at: usize| {
        while let Some(letter) = letters.get(at).copied().flatten() {
            at = letter;
        }
        at
    };
    let mut out: Vec<(usize, Part)> = vec![];
    let mut marks: Vec<(usize, Part)> = vec![];
    for (at, part) in parts.into_iter().enumerate() {
        let letter = root(at);
        if letter == at { out.push((at, part)) } else { marks.push((letter, part)) }
    }
    for (letter, mark) in marks {
        cancel::check()?;
        if let Some((_, part)) = out.iter_mut().find(|(at, _)| *at == letter) {
            part.path.extend(mark.path);
            part.bounds = part.bounds.union(mark.bounds);
            part.plain = false;
        }
    }
    Ok(out.into_iter().map(|(_, part)| part).collect())
}

/// The `count` param.
fn count_param(p: &Value) -> Result<usize> {
    match p.get("count") {
        None | Some(Value::Null) => Ok(DEFAULT_COUNT),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_COUNT).contains(n))
            .ok_or_else(|| bad("type.retypeSimilar", "`count` must be a whole number from 1 to 50")),
    }
}

fn retype_similar(s: &mut Session, p: &Value) -> Result<Value> {
    let count = count_param(p)?;
    let SimilarResult { fonts, truncated } = SimilarSearch::prepare(s)?.run(count)?;
    let not_read = super::fonts::selected_images_not_read(s, None)?;
    let row = |f: &SimilarFont| json!({"family": f.family, "style": f.style, "source": f.source, "likeness": (f.likeness * 100.0).round() / 100.0});
    Ok(json!({ "fonts": fonts.iter().map(row).collect::<Vec<_>>(), "imagesNotRead": not_read, "truncated": truncated }))
}

#[cfg(test)]
#[path = "retype_similar_tests.rs"]
mod tests;
