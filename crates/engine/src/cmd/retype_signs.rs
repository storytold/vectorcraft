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
/// glyph before it, and the first of the `e` glyphs that type does not draw in place then, if any. Type has to draw the
/// glyph after the sign in place too, and two gaps at least: one gap alone can be letter spacing or a kerned pair.
fn with_other_sign(l: &Line, e: usize, k: usize, signs: &Signs, system_layout: bool, budget: &mut usize) -> Option<(Line, Option<usize>)> {
    let n = l.matches.len();
    [Some(k), k.checked_sub(1)].into_iter().flatten().find_map(|at| {
        let (id, m) = (l.pieces.get(at)?, l.matches.get(at)?);
        let others = signs.get(&part_key(*id, m))?;
        // How many glyphs type has to draw: up to the one after the sign, and three at least.
        let drawn = if at + 1 == n { n.max(3) } else { (at + 2).max(3) };
        if drawn > n {
            return None;
        }
        let laid_out = e.max(drawn);
        closest_first(l, at, others).into_iter().take(MAX_TRIES).find_map(|o| {
            *budget = budget.checked_sub(laid_out)?;
            let line = with_sign(l, at, o);
            let part = line.window(laid_out)?;
            let next = part.first_mismatch(&part.probe(system_layout));
            (next.unwrap_or(laid_out) >= drawn).then(|| (line, next.filter(|k| *k < e)))
        })
    })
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
