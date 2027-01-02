//! Signs that a font draws exactly like a common one and sets in another place.
//!
//! Inter draws the hyphen (U+2010) like the hyphen-minus, closer to the glyph before it and with a smaller
//! advance. The shape alone does not tell them apart, but the glyphs beside it lie where only the right sign
//! puts them. Where type stops drawing a line in place, the other signs that the shapes there fit are tried
//! before the line splits. These rules are VectorCraft's own.

use std::collections::HashMap;

use vectorcraft_text::retype::GlyphMatch;

use super::{Line, PartKey, draws_as_far, part_key, whole_spaces};

/// The signs that a shape can be, by the glyph it is on its line ([`super::Others::signs`]).
type Signs = HashMap<PartKey, Vec<GlyphMatch>>;

/// The most signs tried for one shape.
const MAX_TRIES: usize = 4;

/// The most signs in a row that change together.
const MAX_RUN: usize = 16;

/// How many glyphs are laid out to try other signs on `lines`, at most.
pub(super) fn budget(lines: &[Line]) -> usize {
    lines.iter().map(|l| l.matches.len()).sum::<usize>().saturating_mul(16).saturating_add(256)
}

/// Line `l`, not tracked yet, with the signs that untracked type draws in place. It stays as it is when a tracking
/// draws more of it, or as much of it at a whole number of 1/1000 em: that is letter spacing.
pub(super) fn read(l: Line, signs: &Signs, system_layout: bool, budget: &mut usize) -> Line {
    if !l.pieces.iter().zip(&l.matches).any(|(id, m)| signs.contains_key(&part_key(*id, m))) {
        return l;
    }
    let n = l.matches.len();
    let Some(miss) = l.first_mismatch(&l.probe(system_layout)) else { return l };
    let mut other = l.clone();
    if go_on(&mut other, n, Some(miss), signs, system_layout, budget) == Some(miss) {
        return l;
    }
    // What the measure of one line takes at most.
    let mut room = l.text.chars().count().saturating_add(n.saturating_mul(393));
    let tracked = l.clone().tracked(system_layout, &mut room);
    let spaced = tracked.tracking != 0.0 && tracked.tracking.fract() == 0.0;
    let stays = draws_as_far(&tracked, &other, system_layout) && (spaced || !draws_as_far(&other, &tracked, system_layout));
    if stays { l } else { other }
}

/// Goes on from `miss`, the first of the first `e` glyphs of `l` that its type does not draw in place: as long as another
/// sign there makes type draw more of them, `l` takes it. Returns the first glyph that type does not draw in place then.
pub(super) fn go_on(l: &mut Line, e: usize, mut miss: Option<usize>, signs: &Signs, system_layout: bool, budget: &mut usize) -> Option<usize> {
    while let Some(k) = miss
        && let Some((other, next)) = with_other_sign(l, e, k, signs, system_layout, budget)
    {
        *l = other;
        miss = next;
    }
    miss
}

/// Line `l` with another sign as glyph `k`, the first of its first `e` glyphs that type does not draw in place, or as the
/// glyph before it, and the first of the `e` glyphs that type does not draw in place then, if any.
fn with_other_sign(l: &Line, e: usize, k: usize, signs: &Signs, system_layout: bool, budget: &mut usize) -> Option<(Line, Option<usize>)> {
    [Some(k), k.checked_sub(1)].into_iter().flatten().find_map(|at| {
        let others = signs_at(l, at, signs)?;
        closest_first(l, at, others).into_iter().take(MAX_TRIES).find_map(|o| with_signs_from(l, e, at, o, signs, system_layout, budget))
    })
}

/// The other signs that glyph `at` of `l` can be.
fn signs_at<'s>(l: &Line, at: usize, signs: &'s Signs) -> Option<&'s Vec<GlyphMatch>> {
    signs.get(&part_key(*l.pieces.get(at)?, l.matches.get(at)?))
}

/// Line `l` with `sign` as its glyph `at`, and the first of its first `e` glyphs that type does not draw in place then, if
/// any. Type has to draw the glyph after the sign in place too, and two gaps at least: one gap alone can be letter
/// spacing or a kerned pair. When it stops at the glyph after the sign, that glyph becomes another sign too, the same one
/// first, so several signs in a row are read.
fn with_signs_from(
    l: &Line,
    e: usize,
    at: usize,
    sign: &GlyphMatch,
    signs: &Signs,
    system_layout: bool,
    budget: &mut usize,
) -> Option<(Line, Option<usize>)> {
    let n = l.matches.len();
    // How many glyphs type has to draw when glyph `last` is the last sign: up to the one after it, and three at least.
    let drawn = |last: usize| (last + 2).min(n).max(3);
    if drawn(at) > n {
        return None;
    }
    let mut miss_of = |line: &Line, last: usize| -> Option<Option<usize>> {
        let laid_out = e.max(drawn(last));
        *budget = budget.checked_sub(laid_out)?;
        let part = line.window(laid_out)?;
        Some(part.first_mismatch(&part.probe(system_layout)))
    };
    let (line, next) = check_sign(with_sign(l, at, sign), at, MAX_RUN, signs, &drawn, &mut miss_of)?;
    Some((line, next.filter(|k| *k < e)))
}

/// `line`, whose glyph `last` was just set to another sign, when type draws the glyph after it in place too, and the
/// first glyph that type does not draw in place then. When that is the glyph after the sign, each other sign that it can
/// be is tried the same way, for a row of `room` changed signs at most.
fn check_sign(
    line: Line,
    last: usize,
    room: usize,
    signs: &Signs,
    drawn: &impl Fn(usize) -> usize,
    miss_of: &mut impl FnMut(&Line, usize) -> Option<Option<usize>>,
) -> Option<(Line, Option<usize>)> {
    let next = miss_of(&line, last)?;
    let Some(after) = next.filter(|k| *k < drawn(last)) else { return Some((line, next)) };
    let room = room.checked_sub(1).filter(|room| *room > 0 && after == last + 1)?;
    let gid = line.matches.get(last)?.gid;
    let mut others = closest_first(&line, after, signs_at(&line, after, signs)?);
    others.sort_by_key(|o| o.gid != gid);
    others.into_iter().take(MAX_TRIES).find_map(|o| check_sign(with_sign(&line, after, o), after, room, signs, drawn, miss_of))
}

/// `others`, the signs that glyph `at` of `l` can be, in the order of how far they set the glyphs beside them from where
/// they are.
fn closest_first<'o>(l: &Line, at: usize, others: &'o [GlyphMatch]) -> Vec<&'o GlyphMatch> {
    let (dir, tracking) = (l.dir(), l.tracking_pt());
    let gap = |a: Option<&GlyphMatch>, b: Option<&GlyphMatch>| {
        let (Some(a), Some(b)) = (a, b) else { return 0.0 };
        ((b.origin - a.origin).dot(dir) - a.face.advance(a.gid) * a.scale - tracking).abs()
    };
    let before = at.checked_sub(1).and_then(|k| l.matches.get(k));
    let apart = |o: &GlyphMatch| gap(before, Some(o)) + gap(Some(o), l.matches.get(at + 1));
    let mut ordered: Vec<(f64, &GlyphMatch)> = others.iter().map(|o| (apart(o), o)).collect();
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
    ordered.into_iter().map(|(_, o)| o).collect()
}

/// Line `l` with `sign` as its glyph `at`, its spaces before and after that glyph read again from the gaps.
fn with_sign(l: &Line, at: usize, sign: &GlyphMatch) -> Line {
    let mut line = l.clone();
    if let Some(m) = line.matches.get_mut(at) {
        *m = sign.clone();
    }
    line.refit();
    // The spaces before each glyph.
    let mut spaces = vec![0usize; line.matches.len()];
    let mut glyph = 0;
    for c in l.text.chars() {
        if c != ' ' {
            glyph += 1;
        } else if let Some(before) = spaces.get_mut(glyph) {
            *before += 1;
        }
    }
    for (k, pair) in line.matches.windows(2).enumerate().filter(|(k, _)| *k == at || *k + 1 == at) {
        if let ([a, b], Some(before)) = (pair, spaces.get_mut(k + 1)) {
            let end = a.origin + line.dir() * (a.face.advance(a.gid) * a.scale);
            *before = whole_spaces(line.gap_in_spaces(end, b));
        }
    }
    line.text = line.matches.iter().zip(spaces).flat_map(|(m, n)| std::iter::repeat_n(' ', n).chain([m.ch])).collect();
    line
}
