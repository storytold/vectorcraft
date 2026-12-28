//! Which grapheme clusters a font can draw. A letter typed with combining marks (`e` and U+0301) is
//! drawn with the glyph of the composed letter (`é`) in a font that has one, so the font needs no
//! glyph for the mark.

use unicode_normalization::char::{canonical_combining_class, compose, decompose_canonical, is_combining_mark};

use crate::FontFace;

/// Does the layout need a glyph of its own for `c` (not for a control, a joiner or a variation selector)?
fn needs_glyph(c: char) -> bool {
    craft::font_catalog::drawable_characters(c.encode_utf8(&mut [0; 4]), |c| c).next().is_some()
}

/// Is `c`, with `next` after it, a jamo vowel or trailing consonant that composes with the jamo or
/// syllable before it? A syllable with an old trailing consonant stays in jamo.
fn is_joining_jamo(c: char, next: Option<char>) -> bool {
    let old_trailing = next.is_some_and(|next| matches!(next, '\u{11C3}'..='\u{11FF}' | '\u{D7CB}'..='\u{D7FB}'));
    matches!(c, '\u{1161}'..='\u{1175}' if !old_trailing) || matches!(c, '\u{11A8}'..='\u{11C2}')
}

/// The characters that a font with the characters `has` draws `cluster` with, a grapheme cluster of
/// several characters: its letters composed with their marks where the font has the composed letter,
/// one mark at a time and in canonical order, as the shaper does. `None` when the font still lacks
/// one of them, and for a single character.
pub(crate) fn composed(cluster: &str, has: impl Fn(char) -> bool) -> Option<Vec<char>> {
    composed_in_steps(cluster, has, &mut vec![])
}

/// The most marks after one letter that the shaper puts in canonical order.
const MAX_ORDERED_MARKS: usize = 32;

/// Appends the parts of a canonical decomposition the font can draw. Tries to split the first
/// part further before using its own glyph. Leaves the output alone if the split fails.
fn decompose_in_font(c: char, has: &impl Fn(char) -> bool, parts: &mut Vec<char>) -> bool {
    let start = parts.len();
    decompose_canonical(c, |part| parts.push(part));
    let split = parts.get(start..).and_then(|parts| {
        let (&last, prefix) = parts.split_last()?;
        match prefix {
            [] if last != c => Some((last, None)),
            [first, rest @ ..] if has(last) => Some((rest.iter().try_fold(*first, |a, &b| compose(a, b))?, Some(last))),
            _ => None,
        }
    });
    parts.truncate(start);
    let Some((a, b)) = split else { return false };
    if !(b.is_some() && decompose_in_font(a, has, parts)) {
        if !has(a) {
            return false;
        }
        parts.push(a);
    }
    parts.extend(b);
    true
}

/// [`composed`], which records the parts of decomposed characters and each composed letter in `steps`.
fn composed_in_steps(cluster: &str, has: impl Fn(char) -> bool, steps: &mut Vec<char>) -> Option<Vec<char>> {
    cluster.chars().nth(1)?;
    let has_selector =
        cluster.chars().any(|c| matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}' | '\u{180B}'..='\u{180D}' | '\u{180F}'));
    let mut parts: Vec<char> = vec![];
    for c in cluster.chars() {
        let start = parts.len();
        if has_selector || !decompose_in_font(c, &has, &mut parts) {
            parts.push(c);
        } else if let Some(added) = parts.get(start..) {
            steps.extend_from_slice(added);
        }
    }
    for marks in parts.split_mut(|&c| canonical_combining_class(c) == 0) {
        if marks.len() <= MAX_ORDERED_MARKS {
            marks.sort_by_key(|&c| canonical_combining_class(c));
        }
    }
    let mut drawn: Vec<char> = vec![];
    // The place in `drawn` of the character the next marks compose with.
    let mut base = 0;
    let mut parts = parts.into_iter().peekable();
    while let Some(c) = parts.next() {
        let class = canonical_combining_class(c);
        // A mark that stays between the two, of the same class or a higher one, keeps them apart.
        let adjacent = drawn.len() == base + 1 || drawn.last().is_some_and(|&last| canonical_combining_class(last) < class);
        if adjacent
            && let Some(letter) = drawn.get_mut(base)
            && let Some(whole) = compose(*letter, c)
            // A syllable's first two jamo compose on the way to one the font has with its last.
            && (is_joining_jamo(c, parts.peek().copied()) || (is_combining_mark(c) && !is_combining_mark(*letter) && has(whole)))
        {
            *letter = whole;
            steps.push(whole);
            continue;
        }
        drawn.push(c);
        if class == 0 {
            base = drawn.len() - 1;
        }
    }
    drawn.iter().all(|&c| !needs_glyph(c) || has(c)).then_some(drawn)
}

/// The characters of the grapheme cluster `cluster` that a font with the characters `has` lacks: none
/// when it draws the cluster with composed letters ([`composed`]). `whole` is false for a cluster
/// drawn in several styles, whose characters each need a glyph of their own.
pub(crate) fn undrawn(cluster: &str, whole: bool, has: impl Fn(char) -> bool) -> Vec<char> {
    let lacking: Vec<char> = cluster.chars().filter(|&c| needs_glyph(c) && !has(c)).collect();
    if lacking.is_empty() || (whole && composed(cluster, has).is_some()) { vec![] } else { lacking }
}

impl FontFace {
    /// The characters of `cluster`, a grapheme cluster in the numeral system and case it is drawn in
    /// ([`crate::cased_text`]), that the face has no glyph for: none when it has the letters composed
    /// with their marks and the cluster is `whole`, in one style.
    pub fn undrawn_in_cluster(&self, cluster: &str, whole: bool) -> Vec<char> {
        let map = self.character_map();
        undrawn(cluster, whole, |c| map.as_ref().is_some_and(|m| m.map(c).is_some()))
    }

    /// The parts of decomposed characters and the letters composed along the way when the face draws
    /// `cluster` by composition. For `ê` and U+0323, these can be `e`, U+0302, `ẹ`, and `ệ`.
    /// A font subset needs these characters to repeat the composition.
    /// This includes compositions when every typed character already has a glyph.
    /// Empty when no composition steps are needed or the face cannot draw the cluster.
    pub fn composed_in_cluster(&self, cluster: &str) -> Vec<char> {
        if cluster.chars().nth(1).is_none() {
            return vec![];
        }
        let map = self.character_map();
        let has = |c| map.as_ref().is_some_and(|m| m.map(c).is_some());
        let mut steps = vec![];
        if composed_in_steps(cluster, has, &mut steps).is_some() { steps } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a font with the characters `font` draws `cluster` with.
    fn drawn(font: &str, cluster: &str) -> Option<String> {
        composed(cluster, |c| font.contains(c)).map(|drawn| drawn.into_iter().collect())
    }

    #[test]
    fn marks_compose_with_their_letter_only_into_letters_the_font_has() {
        for (font, cluster, expected) in [
            ("eé", "e\u{301}", Some("é")),
            ("e", "e\u{301}", None),
            // The mark below comes first: ẹ, then ệ.
            ("eẹệ", "e\u{302}\u{323}", Some("ệ")),
            // The shaper never gets to ệ without ẹ.
            ("eệ", "e\u{302}\u{323}", None),
            ("eê\u{323}", "e\u{323}\u{302}", Some("ê\u{323}")),
            ("eê\u{302}ế", "ê\u{301}", Some("ế")),
            ("ỚƠỢ\u{301}", "Ớ\u{323}", Some("Ợ\u{301}")),
            ("eêẹệ\u{302}", "ê\u{323}\u{FE0F}", None),
            // A mark of the same class before it keeps the second mark from the letter.
            ("eē\u{301}", "e\u{301}\u{304}", None),
            // A joiner keeps the letter and the mark apart.
            ("eé", "e\u{200D}\u{301}", None),
            ("eé", "e\u{301}\u{200D}", Some("é\u{200D}")),
            // Hangul jamo, with and without the syllable that lacks its last consonant.
            ("한", "\u{1112}\u{1161}\u{11AB}", Some("한")),
            ("하", "\u{1112}\u{1161}\u{11AB}", None),
            ("하\u{11AB}", "\u{1112}\u{1161}\u{11AB}", None),
            // An old trailing consonant.
            ("하\u{11C3}", "\u{1112}\u{1161}\u{11C3}", None),
            // One character is drawn as itself or not at all.
            ("e\u{301}", "é", None),
        ] {
            assert_eq!(drawn(font, cluster).as_deref(), expected, "{cluster:?} in a font with {font:?}");
        }
    }

    #[test]
    fn composition_steps_include_the_parts_of_a_decomposed_letter() {
        let mut steps = vec![];
        let drawn = composed_in_steps("ê\u{323}", |c| "eêẹệ\u{302}".contains(c), &mut steps);
        assert_eq!(drawn, Some(vec!['ệ']));
        assert_eq!(steps, ['e', '\u{302}', 'ẹ', 'ệ']);
    }

    /// The shaper leaves a longer run of marks in the order it was typed.
    #[test]
    fn only_a_short_run_of_marks_is_put_in_order() {
        let typed = |accents: usize| format!("e{}\u{323}", "\u{301}".repeat(accents));
        assert_eq!(drawn("eẹ\u{301}", &typed(31)), Some(format!("ẹ{}", "\u{301}".repeat(31))));
        assert_eq!(drawn("eẹ\u{301}", &typed(32)), None);
    }

    #[test]
    fn a_cluster_in_several_styles_needs_a_glyph_for_each_character() {
        let has = |c| "eé".contains(c);
        assert_eq!(undrawn("e\u{301}", true, has), Vec::<char>::new());
        assert_eq!(undrawn("e\u{301}", false, has), ['\u{301}']);
        assert_eq!(undrawn("a\u{301}\u{200D}", true, has), ['a', '\u{301}'], "a joiner needs no glyph");
    }
}
