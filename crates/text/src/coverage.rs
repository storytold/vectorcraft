//! Which grapheme clusters a font can draw. A letter typed with combining marks (`e` and U+0301) is
//! drawn with the glyph of the composed letter (`é`) in a font that has one, so the font needs no
//! glyph for the mark.

use std::collections::HashSet;

use icu_normalizer::properties::{CanonicalDecomposition, Decomposed};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use vectorcraft_doc::Digits;

use crate::FontFace;
use crate::shaper_rules::{ShaperRules, mark_class, move_meteg};

/// Does the layout need a glyph of its own for `c` (not for a control, a joiner or a variation
/// selector, nor for a character that [`is_hidden`])?
fn needs_glyph(c: char) -> bool {
    !is_hidden(c) && is_drawable(c)
}

/// Is `c` neither a control, a joiner nor a variation selector?
fn is_drawable(c: char) -> bool {
    craft::font_catalog::drawable_characters(c.encode_utf8(&mut [0; 4]), |c| c).next().is_some()
}

/// Does the shaper hide `c` in a font without a glyph for it, as it hides a Mongolian free variation
/// selector or a direction mark? It shows U+180F and the shorthand format controls. The tags of an
/// emoji flag are hidden too, but they tell which flag it is, so they need a font that has them.
pub(crate) fn is_hidden(c: char) -> bool {
    match c {
        '\u{180F}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{E0020}'..='\u{E007F}' => false,
        '\u{FFF0}'..='\u{FFF8}' => true,
        c => crate::justify::is_format_control(c),
    }
}

/// Can a font with the characters `has` leave `c` without a glyph, wherever `c` stands? The shaper
/// puts the space's glyph in the place of a hidden character. Without a space it takes the character
/// out, and one that isn't part of a letter's cluster then loses its place in the line.
pub(crate) fn hides(c: char, has: impl Fn(char) -> bool) -> bool {
    is_hidden(c) && has(' ')
}

/// Is `cluster` made only of characters that show nothing and need no glyph?
pub(crate) fn shows_nothing(cluster: &str) -> bool {
    !cluster.chars().any(needs_glyph)
}

/// Is `c`, with `next` after it, a jamo vowel or trailing consonant that composes with the jamo or
/// syllable before it? A syllable with an old trailing consonant stays in jamo.
fn is_joining_jamo(c: char, next: Option<char>) -> bool {
    let old_trailing = next.is_some_and(|next| matches!(next, '\u{11C3}'..='\u{11FF}' | '\u{D7CB}'..='\u{D7FB}'));
    matches!(c, '\u{1161}'..='\u{1175}' if !old_trailing) || matches!(c, '\u{11A8}'..='\u{11C2}')
}

/// The characters that a font with the characters `has` draws `cluster` with, a grapheme cluster of
/// several characters: its letters composed with their marks where the font has the composed letter,
/// one mark at a time and in the shaper's order, with the font's `rules`. `None` when the font still
/// lacks one of them, and for a single character.
pub(crate) fn composed(cluster: &str, rules: ShaperRules, has: impl Fn(char) -> bool) -> Option<Vec<char>> {
    composed_in_steps(cluster, rules, has, &mut vec![])
}

/// The letters to leave out of a font without layout tables, beside the characters `left_out`, so that it never draws
/// the grapheme cluster `cluster` with composed letters, also once it has more characters than now (`has`): `é` for `e`
/// and U+0301. They are letters that the font doesn't have: for `e`, U+0323 and U+0302 in a font with `ệ` it is `ẹ`,
/// without which the shaper never gets to `ệ`. Empty when the font can't draw the cluster whatever it gets, and `None`
/// when it draws the cluster now.
pub fn letters_to_leave_out(cluster: &str, left_out: &HashSet<char>, has: impl Fn(char) -> bool) -> Option<Vec<char>> {
    let parts: HashSet<char> = cluster.nfd().collect();
    let mut letters: Vec<char> = vec![];
    // The shaper takes a typed letter apart only in a font with its parts, so the cluster is looked at both ways.
    for whole in [true, false] {
        loop {
            let free = |c: char| !left_out.contains(&c) && !letters.contains(&c) && !(whole && parts.contains(&c));
            let mut steps = vec![];
            if composed_in_steps(cluster, ShaperRules::WITHOUT_TABLES, free, &mut steps).is_none() || steps.is_empty() {
                break;
            }
            let letter = steps.into_iter().rev().find(|&c| free(c) && !has(c))?;
            letters.push(letter);
        }
    }
    Some(letters)
}

/// The most marks after one letter that the shaper puts in canonical order.
const MAX_ORDERED_MARKS: usize = 32;

/// Appends the parts of `c`'s canonical decomposition that the font can draw, and splits the first
/// part further where the font has those parts too. Returns false and appends nothing when the font
/// cannot draw `c` in parts, and for the Indic letters that the font's `rules` keep whole.
fn decompose_in_font(c: char, rules: ShaperRules, has: &impl Fn(char) -> bool, parts: &mut Vec<char>) -> bool {
    if !rules.splits_indic && matches!(c, '\u{0931}' | '\u{09DC}' | '\u{09DD}' | '\u{0B94}') {
        return false;
    }
    let (first, last) = match CanonicalDecomposition::new().decompose(c) {
        Decomposed::Default => return false,
        Decomposed::Singleton(first) => (first, None),
        Decomposed::Expansion(first, last) => (first, Some(last)),
    };
    if last.is_some_and(|last| !has(last)) {
        return false;
    }
    if !decompose_in_font(first, rules, has, parts) {
        if !has(first) {
            return false;
        }
        parts.push(first);
    }
    parts.extend(last);
    true
}

/// The characters of `cluster`, each taken apart where a font with the characters `has` and `rules`
/// can draw its parts, with the marks in the shaper's order. The parts are also added to `steps`.
fn ordered_parts(cluster: &str, rules: ShaperRules, has: impl Fn(char) -> bool, steps: &mut Vec<char>) -> Vec<char> {
    let characters: Vec<char> = cluster.chars().collect();
    let mut parts: Vec<char> = vec![];
    // A letter and its marks. The shaper takes none of them apart when a variation selector is among them.
    for letter in characters.chunk_by(|_, &next| is_combining_mark(next)) {
        let has_selector = letter.iter().any(|c| matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}'));
        for &c in letter {
            let start = parts.len();
            if has_selector || !decompose_in_font(c, rules, &has, &mut parts) {
                parts.push(c);
            } else if let Some(added) = parts.get(start..) {
                steps.extend_from_slice(added);
            }
        }
    }
    // Only the shaper of Hebrew text moves a meteg.
    let is_hebrew = parts.iter().any(|&c| is_hebrew_letter(c));
    for marks in parts.split_mut(|&c| mark_class(c) == 0) {
        if marks.len() <= MAX_ORDERED_MARKS {
            marks.sort_by_key(|&c| mark_class(c));
            if is_hebrew {
                move_meteg(marks);
            }
        }
    }
    parts
}

/// Whether `c` is a letter of the Hebrew script, a ligature or a presentation form included.
fn is_hebrew_letter(c: char) -> bool {
    matches!(c, '\u{05D0}'..='\u{05EA}' | '\u{05EF}'..='\u{05F2}' | '\u{FB1D}' | '\u{FB1F}'..='\u{FB28}' | '\u{FB2A}'..='\u{FB4F}')
}

/// [`composed`], which records the parts of decomposed characters and each composed letter in `steps`.
fn composed_in_steps(cluster: &str, rules: ShaperRules, has: impl Fn(char) -> bool, steps: &mut Vec<char>) -> Option<Vec<char>> {
    cluster.chars().nth(1)?;
    let mut drawn: Vec<char> = vec![];
    // The place in `drawn` of the character the next marks compose with.
    let mut base = 0;
    let mut parts = ordered_parts(cluster, rules, &has, steps).into_iter().peekable();
    while let Some(c) = parts.next() {
        let class = mark_class(c);
        // A mark that stays between the two, of the same class or a higher one, keeps them apart.
        let adjacent = drawn.len() == base + 1 || drawn.last().is_some_and(|&last| mark_class(last) < class);
        if adjacent
            && let Some(letter) = drawn.get_mut(base)
            && let Some(whole) = rules.compose(*letter, c)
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

/// The characters that some font draws `cluster` with and that are not typed in it, for finding such a
/// font: the parts of its letters, then the letters composed from a letter and any of its marks. A
/// font without `ẹ` draws `e`, U+0323 and U+0301 with `é` and U+0323.
pub(crate) fn characters_of_other_fonts(cluster: &str) -> Vec<char> {
    let mut found = ordered_parts(cluster, ShaperRules::ANY_FONT, |_| true, &mut vec![]);
    let mut composed: Vec<char> = vec![];
    // The letters that the next mark can compose with.
    let mut letters: Vec<char> = vec![];
    for &c in &found {
        if !is_combining_mark(c) {
            letters = vec![c];
            continue;
        }
        let made: Vec<char> = letters.iter().filter_map(|&letter| ShaperRules::ANY_FONT.compose(letter, c)).collect();
        for letter in made {
            if !letters.contains(&letter) {
                letters.push(letter);
                composed.push(letter);
            }
        }
    }
    found.extend(composed);
    found
}

/// The characters of the grapheme cluster `cluster` that a font with the characters `has` lacks: none
/// when it draws the cluster with composed letters ([`composed`]), as the shaper does in `face` when
/// the font is a face. `whole` is false for a cluster drawn in several styles, whose characters each
/// need a glyph of their own.
pub(crate) fn undrawn(cluster: &str, whole: bool, face: Option<&FontFace>, has: impl Fn(char) -> bool) -> Vec<char> {
    if shows_nothing(cluster) {
        return cluster.chars().filter(|&c| is_drawable(c) && !has(c) && !hides(c, &has)).collect();
    }
    let lacking: Vec<char> = cluster.chars().filter(|&c| needs_glyph(c) && !has(c)).collect();
    let composes = || composed(cluster, face.map_or_else(ShaperRules::default, |face| ShaperRules::of(face, cluster)), &has).is_some();
    if lacking.is_empty() || (whole && composes()) { vec![] } else { lacking }
}

impl FontFace {
    /// Does the face have a glyph that draws `c`: its own, or where it is `mirrored`
    /// ([`crate::MirroredBytes`]) that of the character that mirrors it?
    pub fn draws_char(&self, c: char, mirrored: bool) -> bool {
        self.covers(c) || (mirrored && crate::mirrored_char(c).is_some_and(|mirror| self.covers(mirror)))
    }

    /// The characters of `cluster`, a grapheme cluster in the numeral system and case it is drawn in
    /// ([`crate::cased_text`]), that the face has no glyph for: none when the cluster is `whole`, in
    /// one style, and the face draws its letters composed with their marks or taken apart.
    /// Characters that show nothing are left out when the face has a space or they share a cluster
    /// with a letter. A bracket is left out where it is `mirrored` ([`crate::MirroredBytes`]) and the face
    /// has the one that mirrors it.
    pub fn undrawn_in_cluster(&self, cluster: &str, whole: bool, mirrored: bool) -> Vec<char> {
        let map = self.character_map();
        let bracket = mirrored && map.is_some() && cluster.chars().any(|c| crate::mirrored_char(c).is_some());
        if bracket && crate::shape::drawn_chars(cluster, Digits::Default).all(|c| crate::shape::draws(map.as_ref(), c, true)) {
            return vec![];
        }
        undrawn(cluster, whole, Some(self), |c| map.as_ref().is_some_and(|m| m.map(c).is_some()))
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
        if composed_in_steps(cluster, ShaperRules::of(self, cluster), has, &mut steps).is_some() { steps } else { vec![] }
    }

    /// Does the face draw `cluster` with a part beside its first character: a combining mark that doesn't
    /// compose with its letter, or a jamo vowel or trailing consonant of a syllable that stays in jamo? No
    /// when the face lacks a character of the cluster.
    pub(crate) fn leaves_parts_apart(&self, cluster: &str) -> bool {
        let is_part = |c: char| is_combining_mark(c) || matches!(c, '\u{1160}'..='\u{11FF}' | '\u{D7B0}'..='\u{D7FB}');
        if !cluster.chars().skip(1).any(is_part) {
            return false;
        }
        let map = self.character_map();
        let has = |c| map.as_ref().is_some_and(|m| m.map(c).is_some());
        let drawn = composed(cluster, ShaperRules::of(self, cluster), has);
        drawn.is_some_and(|drawn| drawn.iter().skip(1).any(|&c| needs_glyph(c) && is_part(c)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a font with the characters `font` draws `cluster` with.
    fn drawn(font: &str, cluster: &str) -> Option<String> {
        composed(cluster, ShaperRules::default(), |c| font.contains(c)).map(|drawn| drawn.into_iter().collect())
    }

    /// A font that lacks a letter and its marks is kept from drawing them composed by a letter it doesn't have, one on
    /// the way to the composed letter when it has that one. Nothing is left out for characters that no font draws
    /// composed, and nothing helps when the font has each letter on the way.
    #[test]
    fn letters_left_out_keep_a_font_from_composing_a_cluster() {
        for (font, cluster, letters) in [
            ("B", "e\u{301}", Some("é")),
            ("Bé", "e\u{301}", None),
            ("B", "ê\u{301}", Some("ế")),
            ("B", "e\u{302}\u{323}", Some("ệ")),
            // Without ẹ, the font never gets to its ệ.
            ("Bệ", "e\u{323}\u{302}", Some("ẹ")),
            ("Bẹ", "e\u{323}\u{302}", Some("ệ")),
            ("Bẹệ", "e\u{323}\u{302}", None),
            // The letter typed is not one that the font needs.
            ("Bệ", "ẹ\u{302}", None),
            // The mark below stays apart from é, and the font lacks it.
            ("Bé", "e\u{331}\u{301}", Some("")),
            ("B", "\u{1112}\u{1161}\u{11AB}", Some("한")),
            ("한", "\u{1112}\u{1161}\u{11AB}", None),
            ("B", "\u{5D1}\u{5BC}", Some("\u{FB31}")),
            ("B", "é", Some("")),
            ("B", "\u{915}\u{93C}", Some("")),
        ] {
            let left_out: HashSet<char> = cluster.chars().collect();
            let found = letters_to_leave_out(cluster, &left_out, |c| font.contains(c));
            assert_eq!(found.map(|found| found.into_iter().collect::<String>()).as_deref(), letters, "{cluster:?} in a font with {font:?}");
        }
    }

    /// A letter typed in composed form is also drawn by its parts, in a font that has them.
    #[test]
    fn letters_left_out_count_the_parts_of_a_typed_letter() {
        let (cluster, left_out) = ("ẹ\u{302}", HashSet::from(['ẹ', '\u{302}']));
        let letters = letters_to_leave_out(cluster, &left_out, |_| false).expect("the font is empty");
        // A font with `e` and U+0323 takes ẹ apart and draws ê with the mark below.
        assert_eq!(letters, ['ệ', 'ê']);
        let without: HashSet<char> = left_out.iter().copied().chain(letters).collect();
        assert_eq!(composed(cluster, ShaperRules::WITHOUT_TABLES, |c| !without.contains(&c)), None);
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
            // The selector follows a joiner, so it leaves the letter before the joiner alone.
            ("eêẹ\u{302}", "ê\u{323}\u{200D}\u{FE0F}", Some("ẹ\u{302}\u{200D}\u{FE0F}")),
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
        let rules = ShaperRules::default();
        let drawn = composed_in_steps("ê\u{323}", rules, |c| "eêẹệ\u{302}".contains(c), &mut steps);
        assert_eq!(drawn, Some(vec!['ệ']));
        assert_eq!(steps, ['e', '\u{302}', 'ẹ', 'ệ']);
        // The angstrom sign is drawn as Å in a font without the ring.
        steps.clear();
        assert_eq!(composed_in_steps("\u{212B}\u{301}", rules, |c| "\u{C5}\u{1FA}".contains(c), &mut steps), Some(vec!['\u{1FA}']));
        assert_eq!(steps, ['\u{C5}', '\u{1FA}']);
    }

    #[test]
    fn other_fonts_are_found_by_the_letters_that_only_some_of_the_marks_compose() {
        for (cluster, letters) in [
            ("e\u{323}\u{302}", "ẹêệ"),
            ("ê\u{323}", "e\u{302}ẹệ"),
            // Å composes although Ạ comes first.
            ("\u{212B}\u{323}", "AÅẠ"),
            ("\u{9AF}\u{9BC}", "\u{9DF}"),
            ("\u{5E9}\u{5BC}\u{5C1}", "\u{FB2A}\u{FB49}\u{FB2C}"),
        ] {
            let found = characters_of_other_fonts(cluster);
            assert_eq!(letters.chars().filter(|c| !found.contains(c)).collect::<String>(), "", "{cluster:?} finds {found:?}");
        }
    }

    /// A font that has only the characters `characters`, and the layout tables `tables`.
    fn font(characters: &str, tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        use write_fonts::tables::cmap::Cmap;
        use write_fonts::types::{GlyphId, Tag};
        let cmap = Cmap::from_mappings(characters.chars().zip((1..).map(GlyphId::new))).unwrap();
        let count = characters.chars().count() as u16;
        let mut head = vec![0; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut hhea = vec![0; 36];
        // One advance width, for all glyphs.
        hhea[35] = 1;
        let mut hmtx = vec![0, 100, 0, 0];
        hmtx.resize(4 + 2 * usize::from(count), 0);
        let maxp = [&[0, 0, 0x50, 0][..], &(count + 1).to_be_bytes()].concat();
        let mut builder = write_fonts::FontBuilder::new();
        builder.add_table(&cmap).unwrap();
        for (tag, bytes) in [(b"head", head), (b"hhea", hhea), (b"hmtx", hmtx), (b"maxp", maxp)] {
            builder.add_raw(Tag::new(tag), bytes);
        }
        for (tag, bytes) in tables {
            builder.add_raw(Tag::new(tag), bytes.clone());
        }
        builder.build()
    }

    /// A GSUB or GPOS table whose only script is `script`, with the feature `feature` or none, and no
    /// lookups.
    fn layout_table(script: &[u8; 4], feature: Option<&[u8; 4]>) -> Vec<u8> {
        let count = u8::from(feature.is_some());
        let features = 28 + 2 * count;
        let mut table = vec![0, 1, 0, 0, 0, 10, 0, features, 0, features + 2 + 10 * count];
        // The script list with one record, and the script with its default language.
        table.extend([0, 1]);
        table.extend(script);
        table.extend([0, 8, 0, 4, 0, 0]);
        table.extend([0, 0, 0xFF, 0xFF, 0, count]);
        table.extend(feature.iter().flat_map(|_| [0, 0]));
        // The feature list, and the feature without lookups.
        table.extend([0, count]);
        table.extend(feature.iter().flat_map(|tag| [tag[0], tag[1], tag[2], tag[3], 0, 8, 0, 0, 0, 0]));
        table.extend([0, 0]);
        table
    }

    /// Does the shaper draw `cluster` without a missing glyph in the font `bytes`?
    fn shapes(bytes: &[u8], cluster: &str) -> bool {
        let font = harfrust::FontRef::from_index(bytes, 0).unwrap();
        let data = harfrust::ShaperData::new(&font);
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(cluster);
        buffer.guess_segment_properties();
        let shaped = data.shaper(&font).build().shape(buffer, harfrust::ShapeOptions::new());
        assert!(!shaped.glyph_infos().is_empty());
        shaped.glyph_infos().iter().all(|glyph| glyph.glyph_id != 0)
    }

    #[test]
    fn a_font_draws_the_clusters_that_the_shaper_draws_in_it() {
        for (characters, cluster, drawable) in [
            ("eé", "e\u{301}", true),
            ("e", "e\u{301}", false),
            ("\u{C5}\u{1FA}", "\u{212B}\u{301}", true),
            // The shaper never gets to Ǻ without Å.
            ("\u{1FA}\u{301}", "\u{212B}\u{301}", false),
            // A variation selector keeps the letter whole.
            ("eẹệ\u{302}", "ê\u{323}\u{FE0F}", false),
            ("eẹệ\u{302}", "ê\u{323}\u{E0100}", false),
            // A Mongolian selector, unlike the others, lets the shaper take the letter apart.
            ("eẹệ\u{302}\u{180B}", "ê\u{323}\u{180B}", true),
            // The shaper hides it and other characters that show nothing, but not U+180F or U+1BCA0.
            ("a ", "a\u{1BCA0}", false),
            ("eẹệ\u{302}", "ê\u{323}\u{180B}", true),
            ("a ", "a\u{180B}", true),
            ("a ", "a\u{34F}", true),
            ("a ", "a\u{180F}", false),
            // These Indic letters stay whole.
            ("\u{930}\u{93C}\u{93F}", "\u{931}\u{93F}", false),
            ("\u{9A1}\u{9BC}\u{9BF}", "\u{9DC}\u{9BF}", false),
            ("\u{9A2}\u{9BC}\u{9BF}", "\u{9DD}\u{9BF}", false),
            ("\u{B92}\u{BD7}\u{B82}", "\u{B94}\u{B82}", false),
            // The shaper moves U+0331 before the hiriq after a Hebrew letter alone. Here it stays, and keeps U+0323 from the e.
            ("eẹ\u{5B7}\u{5B4}\u{331}", "e\u{5B7}\u{5B4}\u{331}\u{323}", false),
        ] {
            assert_eq!(shapes(&font(characters, &[]), cluster), drawable, "the shaper, {cluster:?} in a font with {characters:?}");
            assert_eq!(drawn(characters, cluster).is_some(), drawable, "{cluster:?} in a font with {characters:?}");
        }
    }

    /// The scripts and features in a font's tables decide how the shaper composes some letters.
    #[test]
    fn a_font_composes_letters_as_its_tables_select() {
        let gsub = |script| vec![(b"GSUB", layout_table(script, None))];
        let gpos = |feature| vec![(b"GPOS", layout_table(b"hebr", feature))];
        let morx = || vec![(b"morx", vec![0, 2, 0, 0, 0, 0, 0, 0])];
        let (rra, rra_parts) = ("\u{931}\u{93F}", "\u{930}\u{93C}\u{93F}");
        let (yya, yya_parts) = ("\u{9DF}\u{9BF}", "\u{9AF}\u{9BC}\u{9BF}");
        // The shin dot composes before the dagesh.
        let (shin, shin_parts) = ("\u{FB2A}\u{FB2C}", "\u{5E9}\u{5BC}\u{5C1}");
        for (tables, characters, cluster, drawable) in [
            (vec![], rra_parts, rra, false),
            (gsub(b"dev2"), rra_parts, rra, false),
            (gsub(b"DFLT"), rra_parts, rra, true),
            (gsub(b"latn"), rra_parts, rra, true),
            (gsub(b"dev3"), rra_parts, rra, true),
            (morx(), rra_parts, rra, true),
            (vec![(b"morx", vec![0])], rra_parts, rra, false),
            (vec![], yya, yya_parts, true),
            (gsub(b"beng"), yya, yya_parts, true),
            (gsub(b"DFLT"), yya, yya_parts, false),
            (morx(), yya, yya_parts, false),
            (vec![], shin, shin_parts, true),
            (vec![], "\u{FB49}\u{FB2C}", shin_parts, false),
            // Yod with hiriq has a form, but not with a meteg between them.
            (vec![], "\u{5B7}\u{FB1D}", "\u{5D9}\u{5B7}\u{5B4}", true),
            (vec![], "\u{5B7}\u{5BD}\u{FB1D}", "\u{5D9}\u{5B7}\u{5B4}\u{5BD}", false),
            (gpos(None), shin, shin_parts, true),
            (gpos(Some(b"mark")), shin, shin_parts, false),
            (vec![(b"GSUB", layout_table(b"hebr", Some(b"mark")))], shin, shin_parts, false),
        ] {
            let bytes = font(characters, &tables);
            let rules = ShaperRules::in_font(&skrifa::FontRef::new(&bytes).unwrap(), cluster);
            let names: Vec<_> = tables.iter().map(|(tag, _)| String::from_utf8_lossy(*tag)).collect();
            assert_eq!(shapes(&bytes, cluster), drawable, "the shaper, {cluster:?} in {characters:?} with {names:?}");
            assert_eq!(composed(cluster, rules, |c| characters.contains(c)).is_some(), drawable, "{cluster:?} in {characters:?} with {names:?}");
        }
        let mut tables = gsub(b"dev2");
        tables.extend(morx());
        let bytes = font(rra_parts, &tables);
        let rules = ShaperRules::in_font(&skrifa::FontRef::new(&bytes).unwrap(), rra);
        assert!(composed(rra, rules, |c| rra_parts.contains(c)).is_none());
    }

    /// A font without a space loses the place of a character that shows nothing and stands alone.
    #[test]
    fn a_character_that_shows_nothing_needs_a_font_with_a_space() {
        assert_eq!(undrawn("\u{200B}", true, None, |c| "a ".contains(c)), Vec::<char>::new());
        assert_eq!(undrawn("\u{200B}", true, None, |c| c == 'a'), ['\u{200B}']);
        assert_eq!(undrawn("a\u{180B}", false, None, |c| c == 'a'), Vec::<char>::new());
        // The tags of a flag tell which one it is.
        assert_eq!(undrawn("\u{1F3F4}\u{E0067}", true, None, |c| "\u{1F3F4} ".contains(c)), ['\u{E0067}']);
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
        assert_eq!(undrawn("e\u{301}", true, None, has), Vec::<char>::new());
        assert_eq!(undrawn("e\u{301}", false, None, has), ['\u{301}']);
        assert_eq!(undrawn("a\u{301}\u{200D}", true, None, has), ['a', '\u{301}'], "a joiner needs no glyph");
    }
}
