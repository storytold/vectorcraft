//! Retype's scan (`type.retypeScan`): where the words of the selected outlined text, or of the
//! lettering in selected placed images, lie, and the fonts that match each, for the borders the
//! Retype panel's scan mode draws on the canvas
//! (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html>).
//! The shapes are compared with the fonts as `type.retypeFonts` compares them. Shapes that lie close
//! together on one line are a word, whose font is the one that matches most of them; words next to
//! each other in one font share an area, and all the areas in one font are a group. With an `area`,
//! the shapes in it are compared as one group instead. How far apart the letters of a word and the
//! words of an area may be, and how a word's font is chosen, are VectorCraft's own.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f64::consts::PI;

use kurbo::{Affine, BezPath, Rect, Shape as _};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_text::FontDb;
use vectorcraft_text::retype::is_plain;

use super::super::{CommandSpec, Result, Session, bad, cmd};
use super::fonts::{DEFAULT_COUNT, Hit, MAX_COUNT, Ranked, RankedPieces, rank_pieces, ranking, script_param};
use super::{Piece, selected_pieces};

const C: &str = "type.retypeScan";

pub(in crate::cmd) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "type.retypeScan",
        "Scan for Words and Matching Fonts",
        [],
        None,
        "{count?: 1..96 (default 10), installed?: bool, area?: [x0,y0,x1,y1] (document points), script?: all|roman|japanese (default all, as type.retypeFonts takes it)} where the words of the selected outlined text or of the lettering in selected readable placed images lie, and the fonts that match each: the shapes are compared as type.retypeFonts compares them, those close together on one line make a word, whose font is the one matching most of its shapes, words side by side in one font share an area, and the areas in one font make a group; words are found level or turned; a word is found when one of its shapes that is not a plain one (a rectangle, a triangle) or a filled circle matches a letter's or a digit's glyph, other matching shapes join the word beside them, and when no such word is found, any shapes that match a glyph count; with area, only the shapes whose middle lies in it are compared, as one group whose area it is, and the part of an image in it is traced at its own resolution (scaled down past 67,108,864 pixels) and at a threshold of its own, light lettering on a dark ground included; on an opaque ground, the part of one tone that holds the most of the area's edge is the ground, so an area inside a light label reads the dark letters on it, and one around the label takes the label for ink; a letter the area cuts is read whole when it ends within 16 times the area's shorter side of the area, both in the image's pixels, and the part of the image that holds it is within the pixel and tracing limits, and is left out or read in part otherwise; a letter that goes on past the area on all four sides is left out; the document does not change → {groups: [{areas: [[x0,y0,x1,y1]] (the largest first), shapes (in the group), members (those shapes by their number, from 0 in paint order, the letters in an image's other ink (light ones where dark ones are read first, or dark ones where light ones are) after all the others; letters of an image that touch, and outlined letters united into one contour, count one each in shapes, and the part they make has one number), fonts: [{family, style, matched}] (the first count, ranked by the group's shapes as type.retypeFonts ranks them), more (more fonts match than count)}] (the one with the largest area first; empty when no word is found; one group, whose fonts can be empty, with area), shapes (shapes compared), truncated (shapes past the limits were left out), installed: {read, skipped} (as type.retype reports them)}; a count that is not a whole number from 1 to 96, an installed that is not true, false or null, a script that is not all, roman, japanese or null, or an area that is not four numbers with x0 < x1 and y0 < y1, is an error",
        super::fonts::has_searchable_text,
        retype_scan
    )]
}

/// Two turns this far apart or less, radians, are one: 3 degrees.
const SAME_TURN: f64 = 3.0 * PI / 180.0;
/// Shapes level with each other share this much of the lower one's height, or the lower one's
/// middle lies at most [`LEVEL_REACH`] of the taller one's height past it.
const LEVEL_OVERLAP: f64 = 0.4;
/// How far above or below a shape a mark of its line may lie (an apostrophe, a comma).
const LEVEL_REACH: f64 = 0.2;
/// The gap between two letters of a word, over their size ([`Mark::gap`]), at most.
const LETTER_GAP: f64 = 0.3;
/// The gap between two words of an area, over the size of the letters beside it, at most.
const WORD_GAP: f64 = 1.2;
/// A shape matching no glyph this many times taller than a letter is art beside it.
const ART_HEIGHT: f64 = 2.5;

/// The `count` param: how many fonts to list for each group.
pub(super) fn count_param(p: &Value) -> Result<usize> {
    match p.get("count") {
        None | Some(Value::Null) => Ok(DEFAULT_COUNT),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_COUNT).contains(n))
            .ok_or_else(|| bad(C, "`count` must be a whole number from 1 to 96")),
    }
}

/// The `area` param: the part of the document compared, in points.
pub(super) fn area_param(p: &Value) -> Result<Option<Rect>> {
    let v = match p.get("area") {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    let numbers: Option<Vec<f64>> = v.as_array().and_then(|a| a.iter().map(|n| n.as_f64().filter(|n| n.is_finite())).collect());
    match numbers.as_deref() {
        Some(&[x0, y0, x1, y1]) if x0 < x1 && y0 < y1 => Ok(Some(Rect::new(x0, y0, x1, y1))),
        _ => Err(bad(C, "`area` must be [x0, y0, x1, y1] with x0 < x1 and y0 < y1")),
    }
}

/// A compared shape, as the words are found from it.
struct Mark {
    /// Its box in the document.
    bounds: Rect,
    /// Which turn it reads at, and its box turned level.
    turn: usize,
    level: Rect,
    /// A shape many fonts draw alike: a rectangle, a triangle ([`is_plain`]).
    plain: bool,
    /// It matches a letter's or a digit's glyph and is neither plain nor a disc ([`is_disc`]): it
    /// makes its shapes a word. A dot matches a period, and is as likely a circle that is no text.
    letter: bool,
    /// The fonts with a glyph for it that is not a combining mark, by rank, with the leftover distance.
    fonts: Vec<(usize, f64)>,
}

impl Mark {
    /// The gap between `self` and `other` across their line, over their size; negative when they
    /// overlap. `None` when they are on no line together.
    fn gap(&self, other: &Mark) -> Option<f64> {
        if self.turn != other.turn {
            return None;
        }
        let (tall, low) = if self.level.height() >= other.level.height() { (self, other) } else { (other, self) };
        let (t, l) = (tall.level, low.level);
        let down = t.y1.min(l.y1) - t.y0.max(l.y0);
        let reach = LEVEL_REACH * t.height();
        let middle = l.center().y;
        if down < LEVEL_OVERLAP * l.height() && !(t.y0 - reach..=t.y1 + reach).contains(&middle) {
            return None;
        }
        // Art behind, around or struck through the letters is none of them.
        if (t.union(l) == t || t.union(l) == l) && t != l {
            return None;
        }
        let across = t.x1.min(l.x1) - t.x0.max(l.x0);
        if (tall.plain || low.plain) && across > 0.5 * t.width().min(l.width()) {
            return None;
        }
        if tall.fonts.is_empty() && !low.fonts.is_empty() && t.height() > ART_HEIGHT * l.height() {
            return None;
        }
        // Three times a small mark's own size bounds what a tall letter beside it reaches over.
        let size = t.height().min(3.0 * l.width().max(l.height())).max(0.5 * t.width().min(l.width()));
        let gap = -across / size;
        gap.is_finite().then_some(gap)
    }
}

/// Calls `f` with the shapes whose gap is at most `most`, two at a time.
fn each_near(marks: &[Mark], most: f64, mut f: impl FnMut(usize, usize)) -> Result<()> {
    for (i, a) in marks.iter().enumerate() {
        vectorcraft_doc::cancel::check()?;
        for (j, b) in marks.iter().enumerate().skip(i + 1) {
            if a.gap(b).is_some_and(|gap| gap <= most) {
                f(i, j);
            }
        }
    }
    Ok(())
}

/// Sets of numbers from 0, joined two at a time.
struct Sets(Vec<usize>);

impl Sets {
    fn new(n: usize) -> Self {
        Sets((0..n).collect())
    }

    /// The number that stands for the set holding `i`.
    fn of(&mut self, mut i: usize) -> usize {
        while let Some(&up) = self.0.get(i)
            && up != i
        {
            let above = self.0.get(up).copied().unwrap_or(up);
            if let Some(slot) = self.0.get_mut(i) {
                *slot = above;
            }
            i = above;
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.of(a), self.of(b));
        // The lower number stands for both, so the sets do not depend on the order of the joins.
        if let Some(slot) = self.0.get_mut(a.max(b)) {
            *slot = a.min(b);
        }
    }
}

/// How far apart two turns are; half a turn is none, as a line reads along the same way.
fn turn_apart(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(PI);
    d.min(PI - d)
}

/// The turn each shape reads at, by number, and the turns, level first. A shape whose glyphs fit it
/// at several turns (an o, a Z that is a turned N) reads at the turn of the nearest shape without
/// that doubt that is one of its own, else level when it can, and a shape without a glyph at the
/// turn of the nearest one without doubt.
fn turns(angles: &[Vec<f64>], bounds: &[Rect]) -> (Vec<usize>, Vec<f64>) {
    let mut turns = vec![0.0];
    // The turn that is one of `of`, added when there is none yet.
    let mut known = |of: &[f64]| -> usize {
        let fits = |turn: f64| of.iter().any(|a| turn_apart(*a, turn) <= SAME_TURN);
        turns.iter().position(|t| fits(*t)).unwrap_or_else(|| {
            turns.push(of.first().copied().unwrap_or(0.0));
            turns.len() - 1
        })
    };
    let sure: Vec<(usize, f64, kurbo::Point)> = angles
        .iter()
        .zip(bounds)
        .filter_map(|(a, b)| match a[..] {
            [only] => Some((known(&[only]), only, b.center())),
            _ => None,
        })
        .collect();
    let mut found = Vec::with_capacity(angles.len());
    for (a, b) in angles.iter().zip(bounds) {
        let at = b.center();
        let nearest = sure
            .iter()
            .filter(|(_, turn, _)| a.is_empty() || a.iter().any(|a| turn_apart(*a, *turn) <= SAME_TURN))
            .min_by(|p, q| p.2.distance_squared(at).total_cmp(&q.2.distance_squared(at)));
        found.push(match nearest {
            _ if a.len() == 1 => known(a),
            Some((turn, ..)) => *turn,
            None if a.is_empty() => 0,
            None => known(a),
        });
    }
    (found, turns)
}

/// The compared shapes of `pieces` with the fonts of `ranked` that match each.
fn marks(pieces: &[Piece], ranked: &[Ranked]) -> Vec<Mark> {
    let at: HashMap<usize, usize> = pieces.iter().enumerate().map(|(i, pc)| (Hit::address(&pc.path), i)).collect();
    let mut fonts: Vec<Vec<(usize, f64)>> = vec![vec![]; pieces.len()];
    let mut angles: Vec<Vec<f64>> = vec![vec![]; pieces.len()];
    let mut letters = vec![false; pieces.len()];
    for (r, font) in ranked.iter().enumerate() {
        for hit in font.hits().iter().filter(|h| h.character) {
            let Some(&i) = at.get(&hit.shape) else { continue };
            fonts[i].push((r, hit.residual));
            letters[i] |= hit.letter;
            for a in &hit.angles {
                if !angles[i].iter().any(|b| turn_apart(*a, *b) <= SAME_TURN) {
                    angles[i].push(*a);
                }
            }
        }
    }
    let bounds: Vec<Rect> = pieces.iter().map(|pc| pc.path.bounding_box()).collect();
    let (turn_of, turns) = turns(&angles, &bounds);
    let mut out = Vec::with_capacity(pieces.len());
    for ((((pc, fonts), letter), bounds), turn) in pieces.iter().zip(fonts).zip(letters).zip(bounds).zip(turn_of) {
        let level = match turns.get(turn) {
            Some(t) if *t != 0.0 => (Affine::rotate(-t) * &pc.path).bounding_box(),
            _ => bounds,
        };
        let plain = is_plain(&pc.path);
        out.push(Mark { bounds, turn, level, plain, letter: letter && !plain && !is_disc(&pc.path), fonts });
    }
    out
}

/// Is `path` a filled circle, or close to one: as wide as it is high to within a tenth, with the
/// area of a circle in its box to within a twentieth? In some scripts a digit or a vowel is one.
fn is_disc(path: &BezPath) -> bool {
    let (b, area) = (path.bounding_box(), path.area().abs());
    let round = 0.25 * PI * b.width() * b.height();
    (b.width() - b.height()).abs() <= 0.1 * b.width().max(b.height()) && (area - round).abs() <= 0.05 * round
}

/// The font of a word: the one matching most of its shapes, and of those that match as many, the
/// best ranked of the ones about as close as the closest. With `any_glyph` unset, `None` for a word
/// without a [`Mark::letter`].
fn word_font(marks: &[Mark], word: &[usize], any_glyph: bool) -> Option<usize> {
    if !any_glyph && !word.iter().any(|i| marks[*i].letter) {
        return None;
    }
    let mut by_font: BTreeMap<usize, (usize, f64)> = BTreeMap::new();
    for (r, residual) in word.iter().flat_map(|i| &marks[*i].fonts) {
        let sum = by_font.entry(*r).or_default();
        sum.0 += 1;
        sum.1 += residual;
    }
    let most = by_font.values().map(|(n, _)| *n).max()?;
    let means: Vec<(usize, f64)> = by_font.iter().filter(|(_, (n, _))| *n == most).map(|(r, (n, sum))| (*r, sum / *n as f64)).collect();
    let closest = means.iter().map(|(_, m)| *m).fold(f64::INFINITY, f64::min);
    // Exact matches leave rounding only, and a traced letter's distance varies by about half.
    let margin = (0.5 * closest).max(0.003);
    means.into_iter().find(|(_, m)| *m <= closest + margin).map(|(r, _)| r)
}

/// All the areas in one font.
#[derive(Default)]
struct Group {
    areas: Vec<Rect>,
    shapes: Vec<usize>,
}

/// Each word without a font, with the font of a word beside it: every such pair once, in the order of their shapes.
/// `word_of` gives the word of each of `marks`, and `font` the words that have one.
fn beside(marks: &[Mark], word_of: &[usize], font: &BTreeMap<usize, usize>) -> Result<Vec<(usize, usize)>> {
    let (mut found, mut seen) = (vec![], HashSet::new());
    each_near(marks, WORD_GAP, |i, j| {
        let (a, b) = (word_of[i], word_of[j]);
        let pair = match (font.get(&a), font.get(&b)) {
            (Some(f), None) => (b, *f),
            (None, Some(f)) => (a, *f),
            _ => return,
        };
        if seen.insert(pair) {
            found.push(pair);
        }
    })?;
    Ok(found)
}

/// The words of `marks` as groups of one font each, the one with the largest area first.
fn groups(marks: &[Mark]) -> Result<Vec<Group>> {
    let mut words = Sets::new(marks.len());
    each_near(marks, LETTER_GAP, |i, j| words.join(i, j))?;
    let word_of: Vec<usize> = (0..marks.len()).map(|i| words.of(i)).collect();
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, w) in word_of.iter().enumerate() {
        members.entry(*w).or_default().push(i);
    }
    // The font of each word with a letter, by the number that stands for the word; of every word with
    // a matching shape when none has a letter.
    let fonts_of =
        |any_glyph: bool| -> BTreeMap<usize, usize> { members.iter().filter_map(|(w, m)| Some((*w, word_font(marks, m, any_glyph)?))).collect() };
    let mut font = fonts_of(false);
    if font.is_empty() {
        font = fonts_of(true);
    }
    // A word without one (an I, a dash) takes the font of the word beside it when that font has its shapes.
    for (w, f) in beside(marks, &word_of, &font)? {
        if members.get(&w).is_some_and(|m| m.iter().all(|i| marks[*i].fonts.iter().any(|(r, _)| *r == f))) {
            font.entry(w).or_insert(f);
        }
    }
    let mut areas = Sets::new(marks.len());
    for (i, w) in word_of.iter().enumerate() {
        areas.join(i, *w);
    }
    each_near(marks, WORD_GAP, |i, j| {
        if let (Some(a), Some(b)) = (font.get(&word_of[i]), font.get(&word_of[j]))
            && a == b
        {
            areas.join(i, j);
        }
    })?;
    let mut by_font: BTreeMap<usize, (BTreeMap<usize, Rect>, Vec<usize>)> = BTreeMap::new();
    for (i, mark) in marks.iter().enumerate() {
        let Some(f) = font.get(&word_of[i]) else { continue };
        let (boxes, shapes) = by_font.entry(*f).or_default();
        boxes.entry(areas.of(i)).and_modify(|b| *b = b.union(mark.bounds)).or_insert(mark.bounds);
        shapes.push(i);
    }
    let mut groups: Vec<Group> = by_font
        .into_values()
        .map(|(boxes, shapes)| {
            let mut areas: Vec<Rect> = boxes.into_values().collect();
            areas.sort_by(larger);
            Group { areas, shapes }
        })
        .collect();
    groups.sort_by(|a, b| match (a.areas.first(), b.areas.first()) {
        (Some(a), Some(b)) => larger(a, b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    });
    Ok(groups)
}

/// The larger area first, then the upper, then the one further left.
fn larger(a: &Rect, b: &Rect) -> std::cmp::Ordering {
    b.area().total_cmp(&a.area()).then(a.y0.total_cmp(&b.y0)).then(a.x0.total_cmp(&b.x0))
}

/// The fonts of `ranked` that match shapes of each of `groups`, ranked by those shapes alone: the
/// first `count` of each, and whether more match.
fn group_fonts(groups: &[Group], pieces: &[Piece], ranked: &[Ranked], count: usize) -> Vec<(Vec<Value>, bool)> {
    let mut group_of: HashMap<usize, usize> = HashMap::new();
    for (g, group) in groups.iter().enumerate() {
        for i in &group.shapes {
            if let Some(pc) = pieces.get(*i) {
                group_of.insert(Hit::address(&pc.path), g);
            }
        }
    }
    let mut lists: Vec<Vec<(&Ranked, usize, f64)>> = groups.iter().map(|_| vec![]).collect();
    for font in ranked {
        let mut sums: BTreeMap<usize, (usize, f64, bool)> = BTreeMap::new();
        for hit in font.hits() {
            if let Some(g) = group_of.get(&hit.shape) {
                let sum = sums.entry(*g).or_default();
                *sum = (sum.0 + 1, sum.1 + hit.residual, sum.2 || hit.character);
            }
        }
        for (g, (matched, residual, character)) in sums {
            if character && let Some(list) = lists.get_mut(g) {
                list.push((font, matched, residual / matched as f64));
            }
        }
    }
    lists
        .into_iter()
        .map(|mut list| {
            list.sort_by(|a, b| ranking((a.0.face(), a.1, a.2), (b.0.face(), b.1, b.2)));
            let more = list.len() > count;
            list.truncate(count);
            (list.iter().map(|(r, matched, _)| json!({"family": r.face().family, "style": r.face().style, "matched": matched})).collect(), more)
        })
        .collect()
}

fn retype_scan(s: &mut Session, p: &Value) -> Result<Value> {
    retype_scan_in(s, p, FontDb::global())
}

/// [`retype_scan`] with the fonts of `db`.
fn retype_scan_in(s: &mut Session, p: &Value, db: &FontDb) -> Result<Value> {
    let count = count_param(p)?;
    let area = area_param(p)?;
    let script = script_param(C, p)?;
    let search_installed = super::installed::wanted(C, p)?;
    let roots = super::selected_roots(s)?;
    let threshold = super::image::threshold_param(C, &Value::Null)?;
    let traced = super::installed::traced_in(s, &roots, threshold, area);
    let handed = super::installed::handed(s, C, script);
    let d = &s.doc()?.doc;
    let has_image = roots.iter().any(|id| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_))));
    let (pieces, truncated) = match traced {
        Some((pieces, truncated, _)) => (pieces, truncated),
        None if has_image || area.is_some() => {
            let (pieces, truncated, _) = super::retype_pieces_in(d, &roots, Some(threshold), area)?;
            (pieces, truncated)
        }
        None => selected_pieces(s)?,
    };
    let RankedPieces { pieces, from, mut ranked, installed: found, limited } = rank_pieces(db, d, pieces, script, search_installed, handed, area)?;
    ranked.retain(Ranked::listed);
    ranked.sort_by(|a, b| {
        let of = |r: &Ranked| (r.hits().len(), r.hits().iter().map(|h| h.residual).sum::<f64>() / r.hits().len().max(1) as f64);
        let ((n, mean), (m, other)) = (of(a), of(b));
        ranking((a.face(), n, mean), (b.face(), m, other))
    });
    let groups = match area {
        Some(area) => vec![Group { areas: vec![area], shapes: (0..pieces.len()).collect() }],
        None => groups(&marks(&pieces, &ranked))?,
    };
    let fonts = group_fonts(&groups, &pieces, &ranked, count);
    let corners = |r: &Rect| json!([r.x0, r.y0, r.x1, r.y1]);
    // A shape read as letters that touch is one member, as the search for similar fonts takes it.
    let members = |g: &Group| g.shapes.iter().filter_map(|i| from.get(*i).copied()).collect::<BTreeSet<usize>>();
    Ok(json!({
        "groups": groups.iter().zip(fonts).map(|(g, (fonts, more))| json!({
            "areas": g.areas.iter().map(corners).collect::<Vec<_>>(),
            "shapes": g.shapes.len(),
            "members": members(g),
            "fonts": fonts,
            "more": more,
        })).collect::<Vec<_>>(),
        "shapes": pieces.len(),
        "truncated": truncated || limited,
        "installed": found.json(),
    }))
}

#[cfg(test)]
#[path = "retype_scan_tests.rs"]
mod tests;
