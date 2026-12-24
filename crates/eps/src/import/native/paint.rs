//! How type is painted, letter by letter: filled, stroked or both, whatever the colors. The page's type
//! is a text object's only where that can draw each of its letters as the page does.

use super::{Affine, Arc, Node, NodeKind, PageLine, Point, Rect, ligature_letters, steps};
use crate::import::graphics::STROKED_FILL;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use vectorcraft_doc::TextObject;

/// How a letter is painted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Inks {
    pub filled: bool,
    pub stroked: bool,
}

impl Inks {
    pub const FILL: Inks = Inks { filled: true, stroked: false };
    pub const STROKE: Inks = Inks { filled: false, stroked: true };
    pub const BOTH: Inks = Inks { filled: true, stroked: true };

    /// Only what `self` and `other` both have.
    pub fn and(self, other: Inks) -> Inks {
        Inks { filled: self.filled && other.filled, stroked: self.stroked && other.stroked }
    }
}

/// Can type whose letters are painted `made` be what the page draws painted `drawn`?
pub(super) fn can_draw(made: &[Inks], drawn: &[Inks]) -> bool {
    made.len() == drawn.len() && made.iter().zip(drawn).all(|(made, drawn)| made.and(*drawn) == *drawn)
}

/// How many letters `c` is: a ligature is as many as it stands for ([`ligature_letters`]), so words
/// written with and without one have as many.
fn letters_in(c: char) -> usize {
    ligature_letters(c).map_or(1, |letters| letters.chars().count())
}

/// The paint of each run of `t`, the type of `n`: its characters' or the object's, with the byte the
/// run ends at.
fn run_inks(n: &Node, t: &TextObject) -> Vec<(usize, Inks)> {
    let (filled, stroked) = (n.appearance.has_visible_fill(), n.appearance.painted_strokes().next().is_some());
    let mut end = 0;
    let inks = |r: &vectorcraft_doc::TextRun| {
        end += r.text.len();
        (end, Inks { filled: filled || !r.style.fill.is_none(), stroked: stroked || r.style.has_stroke() })
    };
    t.runs.iter().map(inks).collect()
}

/// What going once through the runs and the text of `t` costs.
fn walk_cost(t: &TextObject) -> usize {
    t.runs.iter().fold(1, |cost, r| cost.saturating_add(r.text.len()).saturating_add(1))
}

/// The paint of the letters of each word of the made type `n`, in the first `visible` bytes of `t`, the
/// type it shows, as it shows them ([`super::shown_text`]). None past `budget`.
pub(super) fn made_paint(n: &Node, t: &TextObject, visible: usize, budget: &mut usize) -> Option<Vec<Vec<Inks>>> {
    *budget = budget.checked_sub(walk_cost(t))?;
    let mut words: Vec<Vec<Inks>> = vec![];
    let (mut byte, mut inside) = (0, false);
    for (r, (_, inks)) in t.runs.iter().zip(run_inks(n, t)) {
        for c in r.text.chars() {
            if byte >= visible {
                return Some(words);
            }
            byte += c.len_utf8();
            if c.is_whitespace() {
                inside = false;
                continue;
            }
            if !inside {
                words.push(vec![]);
                inside = true;
            }
            let letters = if r.style.all_caps { c.to_uppercase().map(letters_in).sum() } else { letters_in(c) };
            if let Some(word) = words.last_mut() {
                word.extend(std::iter::repeat_n(inks, letters));
            }
        }
    }
    Some(words)
}

/// A character of a word of the page.
struct Letter {
    word: usize,
    byte: usize,
    inks: Inks,
    /// How many letters it is ([`letters_in`]).
    letters: usize,
    /// Where it is drawn in its piece's text space: its advance, a line high.
    place: Option<Rect>,
}

/// The paint of the letters of each word of `line`, the words of the page's object `o`: their
/// characters', their piece's, or a stroke that comes as art ([`outline_letters`]). None past `budget`.
pub(super) fn page_paint(o: &[Arc<Node>], line: &PageLine, budget: &mut usize) -> Option<Vec<Vec<Inks>>> {
    let mut letters: Vec<Letter> = vec![];
    // The letters of each piece, in `letters`.
    let mut spans = vec![0..0; o.len()];
    let mut words = line.words.iter().zip(&line.starts).zip(&line.pieces).enumerate().peekable();
    for (piece, n) in o.iter().enumerate() {
        let NodeKind::Text(t) = &n.kind else { continue };
        *budget = budget.checked_sub(walk_cost(t))?;
        let first = letters.len();
        let mut runs = run_inks(n, t).into_iter().peekable();
        while let Some((word, (((text, _), start), _))) = words.next_if(|(_, (_, at))| **at == piece) {
            for (i, c) in text.char_indices() {
                let byte = start + i;
                while runs.next_if(|(end, _)| *end <= byte).is_some() {}
                let inks = runs.peek().map_or(Inks::default(), |(_, inks)| *inks);
                letters.push(Letter { word, byte, inks, letters: letters_in(c), place: None });
            }
        }
        spans[piece] = first..letters.len();
    }
    if o.iter().any(|n| !matches!(n.kind, NodeKind::Text(_))) {
        outline_letters(o, &mut letters, &spans, budget)?;
    }
    let mut paint = vec![vec![]; line.words.len()];
    for letter in letters {
        paint[letter.word].extend(std::iter::repeat_n(letter.inks, letter.letters));
    }
    Some(paint)
}

/// Where each of `letters`, those of `t`, is drawn.
fn place_letters(t: &TextObject, letters: &mut [Letter]) {
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    // Each cluster by the byte it starts at.
    let mut clusters: BTreeMap<usize, Rect> = BTreeMap::new();
    for g in &layout.glyphs {
        let size = t.runs.get(g.run).map_or(0.0, |r| r.style.size);
        let r = Rect::new(g.origin.x, g.origin.y - size, g.origin.x + g.advance, g.origin.y + 0.25 * size);
        clusters.entry(g.byte).and_modify(|b| *b = b.union(r)).or_insert(r);
    }
    for letter in letters {
        letter.place = clusters.range(..=letter.byte).next_back().map(|(_, r)| *r).filter(|r| r.is_finite());
    }
}

/// The points of each contour of the art `n`, or the corners of its box if it has none.
fn contours(n: &Node) -> Vec<Vec<Point>> {
    let mut found = vec![];
    n.walk(&mut |n| {
        for s in n.path_data().into_iter().flat_map(|path| &path.subpaths) {
            found.push(s.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]).collect::<Vec<_>>());
        }
    });
    found.retain(|points| !points.is_empty());
    if found.is_empty()
        && let Some(b) = n.geometric_bounds().or_else(|| n.visual_bounds())
    {
        found.push(vec![Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)]);
    }
    found
}

/// The letters of a piece, to find those a contour is near.
struct Spread {
    piece: usize,
    /// From the page to the piece's text space, and back.
    back: Affine,
    xf: Affine,
    /// Its letters by where they start along the line.
    by_start: Vec<(f64, usize)>,
    /// How wide the widest is.
    widest: f64,
    /// The box round them, on the page.
    around: Rect,
}

impl Spread {
    /// Of the letters `span`, those of `t`, the object's piece `piece`. None without a letter placed.
    fn of(piece: usize, t: &TextObject, letters: &[Letter], span: std::ops::Range<usize>) -> Option<Spread> {
        let back = t.xf.inverse();
        let places = || span.clone().filter_map(|i| letters[i].place.map(|r| (i, r)));
        let around = places().map(|(_, r)| r).reduce(|a, b| a.union(b)).filter(|_| back.is_finite())?;
        let mut by_start: Vec<(f64, usize)> = places().map(|(i, r)| (r.x0, i)).collect();
        by_start.sort_by(|a, b| a.0.total_cmp(&b.0));
        let widest = places().map(|(_, r)| r.width()).fold(0.0, f64::max);
        Some(Spread { piece, back, xf: t.xf, by_start, widest, around: t.xf.transform_rect_bbox(around) })
    }

    /// The letters that may meet the box `ink` in text space.
    fn near(&self, ink: Rect) -> &[(f64, usize)] {
        let first = self.by_start.partition_point(|(x, _)| *x < ink.x0 - self.widest);
        let end = self.by_start.partition_point(|(x, _)| *x <= ink.x1);
        self.by_start.get(first..end).unwrap_or_default()
    }
}

/// A place on the page as a key: its steps along and down the page, and the piece of the letter there.
type Taken = (i64, i64, usize);

/// Is one of `taken`, letters of another piece than `piece`, in the box `at` of its text space? None
/// past `budget`.
fn taken_there(taken: &BTreeSet<Taken>, s: &Spread, at: Rect, budget: &mut usize) -> Option<bool> {
    let b = s.xf.transform_rect_bbox(at);
    for &(x, y, piece) in taken.range((steps(b.x0, PLACE), i64::MIN, 0)..=(steps(b.x1, PLACE), i64::MAX, usize::MAX)) {
        *budget = budget.checked_sub(1)?;
        if piece != s.piece && at.contains(s.back * Point::new(x as f64 * PLACE, y as f64 * PLACE)) {
            return Some(true);
        }
    }
    Some(false)
}

/// The steps of [`Taken`], in points.
const PLACE: f64 = 0.01;

/// A stroke round type can come as the outlines of its letters, art of the object `o`: it is the stroke
/// of the letters it is drawn over. Each contour of the art is that of the letters whose middle it
/// covers, or of the one it covers most of when it covers no middle. Of letters in one place, in pieces
/// one over the other, it is that of the last piece before the art that has none there yet, else of the
/// first after it. A rule along the letters is none. `spans`: the letters of each piece. None past
/// `budget`.
fn outline_letters(o: &[Arc<Node>], letters: &mut [Letter], spans: &[Range<usize>], budget: &mut usize) -> Option<()> {
    let mut spreads: Vec<Spread> = vec![];
    for (piece, (n, span)) in o.iter().zip(spans).enumerate() {
        if let NodeKind::Text(t) = &n.kind
            && !span.is_empty()
        {
            *budget = budget.checked_sub(walk_cost(t))?;
            place_letters(t, &mut letters[span.clone()]);
            spreads.extend(Spread::of(piece, t, letters, span.clone()));
        }
    }
    // The fill of outlines whose stroke is the node after it is no stroke of its own.
    let is_stroke = |i: usize| !matches!(o[i].kind, NodeKind::Text(_)) && o[i].name.as_deref() != Some(STROKED_FILL);
    for art in (0..o.len()).filter(|&i| is_stroke(i)) {
        // The pieces before the art, the last first, and those after it.
        let before = spreads.partition_point(|s| s.piece < art);
        let mut taken: BTreeSet<Taken> = BTreeSet::new();
        for points in contours(&o[art]) {
            *budget = budget.checked_sub(points.len().checked_add(spreads.len())?)?;
            let drawn = box_round(points.iter().copied());
            let mut covers = false;
            let mut most: Option<(f64, usize, Point, usize)> = None;
            for s in spreads[..before].iter().rev().chain(&spreads[before..]) {
                if drawn.x0 > s.around.x1 || drawn.x1 < s.around.x0 || drawn.y0 > s.around.y1 || drawn.y1 < s.around.y0 {
                    continue;
                }
                let ink = box_round(points.iter().map(|p| s.back * *p));
                *budget = budget.checked_sub(points.len().checked_add(s.near(ink).len())?)?;
                for &(_, i) in s.near(ink) {
                    let Some(at) = letters[i].place else { continue };
                    // On the letter's line: over half as high as the lower of the two.
                    let high = ink.y1.min(at.y1) - ink.y0.max(at.y0);
                    let wide = ink.x1.min(at.x1) - ink.x0.max(at.x0);
                    let rule = ink.height() < 0.1 * at.height() && ink.width() > 2.0 * at.height();
                    if high < 0.5 * ink.height().min(at.height()) || wide < 0.0 || rule {
                        continue;
                    }
                    let middle = at.center();
                    let over = ink.x0 <= middle.x && middle.x <= ink.x1;
                    covers |= over;
                    if letters[i].inks == Inks::BOTH || taken_there(&taken, s, at, budget)? {
                        continue;
                    }
                    let place = s.xf * middle;
                    if over {
                        letters[i].inks = Inks::BOTH;
                        taken.insert((steps(place.x, PLACE), steps(place.y, PLACE), s.piece));
                    } else if most.is_none_or(|(w, ..)| wide > w) {
                        most = Some((wide, i, place, s.piece));
                    }
                }
            }
            if let Some((_, i, place, piece)) = most.filter(|_| !covers) {
                letters[i].inks = Inks::BOTH;
                taken.insert((steps(place.x, PLACE), steps(place.y, PLACE), piece));
            }
        }
    }
    Some(())
}

/// The box round `points`, not finite when one isn't.
fn box_round(points: impl Iterator<Item = Point>) -> Rect {
    points.map(|p| Rect::from_points(p, p)).reduce(|a, b| a.union(b)).unwrap_or_default()
}
