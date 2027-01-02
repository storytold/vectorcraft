//! The reading order of syllables a PDF draws glyph by glyph. A left-side vowel sign is drawn
//! before the consonants it follows in the text, and a reph after them, as the Unicode Standard
//! describes for the scripts of India (rules R2, R15 and R16 of
//! <https://www.unicode.org/versions/Unicode17.0.0/core-spec/chapter-12/>), Myanmar (Table 16-4) and
//! Khmer (Figure 16-3 of <https://www.unicode.org/versions/Unicode17.0.0/core-spec/chapter-16/>).
//! [`reading_order`] undoes that for a line's characters. The character classes are those of the
//! Unicode Character Database (<https://www.unicode.org/Public/17.0.0/ucd/IndicSyllabicCategory.txt>
//! and <https://www.unicode.org/Public/17.0.0/ucd/IndicPositionalCategory.txt>).

use std::ops::Range;

const ZWJ: char = '\u{200D}';
/// The base that shows a sign without a letter.
const DOTTED_CIRCLE: char = '\u{25CC}';
const SINHALA_VIRAMA: char = '\u{0DCA}';
const MYANMAR_VIRAMA: char = '\u{1039}';
const MYANMAR_ASAT: char = '\u{103A}';
const MYANMAR_MEDIAL_YA: char = '\u{103B}';
const MYANMAR_MEDIAL_RA: char = '\u{103C}';
const MYANMAR_VOWEL_E: char = '\u{1031}';

/// The characters of a line in reading order.
pub(crate) struct ReadingOrder {
    /// For each character in reading order, its index in the order drawn.
    pub order: Vec<usize>,
    /// The syllables whose characters change places. Each keeps the same range in both orders.
    pub moved: Vec<Range<usize>>,
}

/// The syllable has more than one reading, or none.
struct Uncertain;

struct Syllable {
    order: Vec<usize>,
    end: usize,
}

/// Consonants joined by viramas.
struct Cluster {
    end: usize,
    consonants: usize,
    /// A virama that joins no consonant follows.
    dead: bool,
}

struct Line<'a> {
    chars: &'a [char],
    glyphs: &'a [usize],
}

/// Whether `text` has a character that may be drawn out of reading order.
pub(crate) fn may_move(text: &str) -> bool {
    text.chars().any(|c| left_vowel(c) || virama(c) || matches!(c, MYANMAR_MEDIAL_RA | '\u{0D4E}'))
}

/// The reading order of `chars`, which are in the order the file draws them. `glyphs`: how many
/// characters the glyph that starts at each character shows, 0 where no glyph starts. `None` when
/// the line is already in reading order, or when a sign has no consonant it certainly belongs to.
pub(crate) fn reading_order(chars: &[char], glyphs: &[usize]) -> Option<ReadingOrder> {
    certain_order(chars, glyphs).filter(|read| !read.moved.is_empty())
}

/// Whether `chars`, drawn as for [`reading_order`], are certain to be in reading order as they stand.
pub(crate) fn drawn_in_reading_order(chars: &[char], glyphs: &[usize]) -> bool {
    certain_order(chars, glyphs).is_some_and(|read| read.moved.is_empty())
}

/// Whether each sign of `chars`, drawn as for [`reading_order`], that is drawn before its consonant
/// comes after a letter it can belong to: a consonant or a dotted circle, with any nuktas and medials.
/// A glyph that starts with a left-side vowel sign counts as one, whatever it shows after the sign.
pub(crate) fn signs_follow_letters(chars: &[char], glyphs: &[usize]) -> bool {
    let line = Line { chars, glyphs };
    let drawn_first = |g: &[char]| g.first().is_some_and(|&c| left_vowel(c)) || pre_base_ra(g);
    let mut after_letter = false;
    for (i, &c) in chars.iter().enumerate() {
        if !after_letter && line.glyph_is(i, drawn_first).is_some() {
            return false;
        }
        after_letter = consonant(c) || c == DOTTED_CIRCLE || (after_letter && (nukta(c) || medial(c)));
    }
    true
}

/// The reading order of `chars`, changed or not. `None` when it is not certain.
fn certain_order(chars: &[char], glyphs: &[usize]) -> Option<ReadingOrder> {
    let line = Line { chars, glyphs };
    let (mut order, mut moved) = (Vec::with_capacity(chars.len()), vec![]);
    let mut i = 0;
    while i < chars.len() {
        match line.syllable(i).ok()? {
            Some(s) => {
                if s.order.iter().copied().ne(i..s.end) {
                    moved.push(i..s.end);
                }
                order.extend(s.order);
                i = s.end;
            }
            None => {
                order.push(i);
                i += 1;
            }
        }
    }
    Some(ReadingOrder { order, moved })
}

impl Line<'_> {
    fn is(&self, i: usize, class: fn(char) -> bool) -> bool {
        self.chars.get(i).copied().is_some_and(class)
    }

    /// The characters of the glyph that starts at `i`.
    fn glyph(&self, i: usize) -> Option<Range<usize>> {
        let n = self.glyphs.get(i).copied().filter(|n| *n > 0)?;
        Some(i..i.saturating_add(n).min(self.chars.len()))
    }

    fn glyph_is(&self, i: usize, class: fn(&[char]) -> bool) -> Option<Range<usize>> {
        self.glyph(i).filter(|r| self.chars.get(r.clone()).is_some_and(class))
    }

    /// Whether the glyph that starts at `i` is drawn away from its place in the text.
    fn moves(&self, i: usize) -> bool {
        self.glyph_is(i, |g| left_sign(g) || pre_base_ra(g) || reph(g)).is_some()
    }

    fn cluster(&self, start: usize) -> Option<Cluster> {
        if !self.is(start, consonant) {
            return None;
        }
        let (mut end, mut consonants) = (start + 1, 1);
        loop {
            while self.is(end, nukta) {
                end += 1;
            }
            let mut next = end;
            let mut joiner = self.is(next, |c| c == ZWJ);
            next += usize::from(joiner);
            // A kinzi: its asat comes before the virama.
            if self.is(next, |c| c == MYANMAR_ASAT) && self.is(next + 1, |c| c == MYANMAR_VIRAMA) {
                next += 1;
            }
            if !self.is(next, virama) || self.moves(end) || self.moves(next) {
                return Some(Cluster { end, consonants, dead: false });
            }
            // Sinhala writes a visible al-lakuna without a joiner: it joins no consonant.
            let sinhala = self.is(next, |c| c == SINHALA_VIRAMA);
            next += 1;
            if self.is(next, |c| c == ZWJ) {
                joiner = true;
                next += 1;
            }
            if sinhala && !joiner {
                return Some(Cluster { end, consonants, dead: false });
            }
            if !self.is(next, consonant) || self.moves(next) {
                return Some(Cluster { end, consonants, dead: true });
            }
            end = next + 1;
            consonants += 1;
        }
    }

    /// The end of the signs from `i` that are drawn where they are read.
    fn signs(&self, mut i: usize) -> usize {
        while self.is(i, |c| vowel(c) || mark(c) || nukta(c) || medial(c) || c == SINHALA_VIRAMA) && !self.moves(i) {
            i += 1;
        }
        i
    }

    /// The syllable drawn from `start`; `None` when no syllable starts there.
    fn syllable(&self, start: usize) -> Result<Option<Syllable>, Uncertain> {
        let (mut vowel_sign, mut ra) = (None, None);
        let mut base = start;
        loop {
            let (slot, glyph) = if let Some(glyph) = self.glyph_is(base, left_sign) {
                (&mut vowel_sign, glyph)
            } else if let Some(glyph) = self.glyph_is(base, pre_base_ra) {
                (&mut ra, glyph)
            } else {
                break;
            };
            base = glyph.end;
            if slot.replace(glyph).is_some() {
                return Err(Uncertain);
            }
        }
        let Some(cluster) = self.cluster(base) else {
            // The letter that a sign with a nukta or a medial belongs to isn't certain when none is before it.
            return if base > start || self.glyph_is(base, compound_sign).is_some() { Err(Uncertain) } else { Ok(None) };
        };
        if cluster.dead {
            // R16: a visible virama keeps a left-side vowel sign after it.
            return if base > start { Err(Uncertain) } else { Ok(Some(Syllable { order: (start..cluster.end).collect(), end: cluster.end })) };
        }
        if let Some(ra) = &ra {
            // The drawing does not show which of several consonants a subjoined ra follows.
            let myanmar = self.is(ra.start, |c| c == MYANMAR_MEDIAL_RA);
            if !myanmar && cluster.consonants > 1 {
                return Err(Uncertain);
            }
        }
        let signs = self.signs(cluster.end);
        let reph = self.glyph_is(signs, reph);
        let after_reph = reph.as_ref().map_or(signs, |r| r.end);
        let end = if reph.is_some() { self.signs(after_reph) } else { signs };
        // The medials right after the consonants, with a kinzi drawn before or among them.
        let mut medials: Vec<usize> = (cluster.end..signs).chain(after_reph..end).collect();
        let others = medials.split_off(medials.iter().take_while(|&&i| self.is(i, medial)).count());
        // Table 16-4: medial ra follows medial ya and comes before medial wa and ha.
        let after_ya = medials.split_off(medials.iter().take_while(|&&i| self.is(i, |c| matches!(c, MYANMAR_ASAT | MYANMAR_MEDIAL_YA))).count());
        if let Some(sign) = &vowel_sign {
            let vowels = others.iter().filter_map(|&i| self.chars.get(i).copied()).filter(|&c| vowel(c) || virama(c));
            let vowels: Vec<char> = vowels.collect();
            let left = self.chars.get(sign.start).copied().unwrap_or_default();
            if !vowels.is_empty() && (sign.len() > 1 || !two_part_vowel(left, &vowels)) {
                return Err(Uncertain);
            }
        }
        let mut order = Vec::with_capacity(end - start);
        order.extend(reph.into_iter().flatten());
        order.extend(base..cluster.end);
        order.extend(medials);
        order.extend(ra.into_iter().flatten());
        order.extend(after_ya);
        order.extend(vowel_sign.into_iter().flatten());
        order.extend(others);
        Ok(Some(Syllable { order, end }))
    }
}

/// A glyph of a left-side vowel sign, with any marks above it.
fn left_sign(glyph: &[char]) -> bool {
    glyph.split_first().is_some_and(|(&first, rest)| left_vowel(first) && rest.iter().all(|&c| mark(c)))
}

/// A glyph of a left-side vowel sign, with any marks, nuktas and medials of its syllable.
fn compound_sign(glyph: &[char]) -> bool {
    glyph.split_first().is_some_and(|(&first, rest)| left_vowel(first) && rest.iter().all(|&c| mark(c) || nukta(c) || medial(c)))
}

/// A glyph of a subjoined ra that is drawn before its consonant: Malayalam, Myanmar and Khmer.
fn pre_base_ra(glyph: &[char]) -> bool {
    matches!(glyph, ['\u{0D4D}', '\u{0D30}'] | [MYANMAR_MEDIAL_RA] | ['\u{17D2}', '\u{179A}'])
}

/// A glyph of a reph (Myanmar: kinzi), which is drawn after the consonant it is read before.
fn reph(glyph: &[char]) -> bool {
    matches!(
        glyph,
        ['\u{0930}', '\u{094D}']
            | ['\u{09B0}' | '\u{09F0}', '\u{09CD}']
            | ['\u{0AB0}', '\u{0ACD}']
            | ['\u{0B30}', '\u{0B4D}']
            | ['\u{0CB0}', '\u{0CCD}']
            | ['\u{0D4E}']
            | ['\u{1004}' | '\u{101B}' | '\u{105A}', MYANMAR_ASAT, '\u{1039}']
    )
}

/// Whether the left-side vowel sign `left` and the signs `others` of the same syllable spell one
/// vowel: that of a two-part vowel sign ([`whole_vowel`]), or in Myanmar, which has no character
/// for such a vowel.
fn two_part_vowel(left: char, others: &[char]) -> bool {
    match left {
        MYANMAR_VOWEL_E => matches!(others, ['\u{102B}' | '\u{102C}']),
        _ => others.iter().try_fold(left, |whole, &part| whole_vowel(whole, part)).is_some(),
    }
}

/// The vowel sign that `left` and `part` decompose, by its canonical decomposition in
/// <https://www.unicode.org/Public/17.0.0/ucd/UnicodeData.txt>.
pub(crate) fn whole_vowel(left: char, part: char) -> Option<char> {
    Some(match (left, part) {
        ('\u{09C7}', '\u{09BE}') => '\u{09CB}',
        ('\u{09C7}', '\u{09D7}') => '\u{09CC}',
        ('\u{0B47}', '\u{0B56}') => '\u{0B48}',
        ('\u{0B47}', '\u{0B3E}') => '\u{0B4B}',
        ('\u{0B47}', '\u{0B57}') => '\u{0B4C}',
        ('\u{0BC6}', '\u{0BBE}') => '\u{0BCA}',
        ('\u{0BC7}', '\u{0BBE}') => '\u{0BCB}',
        ('\u{0BC6}', '\u{0BD7}') => '\u{0BCC}',
        ('\u{0D46}', '\u{0D3E}') => '\u{0D4A}',
        ('\u{0D47}', '\u{0D3E}') => '\u{0D4B}',
        ('\u{0D46}', '\u{0D57}') => '\u{0D4C}',
        ('\u{0DD9}', SINHALA_VIRAMA) => '\u{0DDA}',
        ('\u{0DD9}', '\u{0DCF}') => '\u{0DDC}',
        ('\u{0DDC}', SINHALA_VIRAMA) => '\u{0DDD}',
        ('\u{0DD9}', '\u{0DDF}') => '\u{0DDE}',
        _ => return None,
    })
}

/// `Indic_Positional_Category` Left, among dependent vowels.
fn left_vowel(c: char) -> bool {
    matches!(
        c,
        '\u{093F}'
            | '\u{094E}'
            | '\u{09BF}'
            | '\u{09C7}'..='\u{09C8}'
            | '\u{0A3F}'
            | '\u{0ABF}'
            | '\u{0B47}'
            | '\u{0BC6}'..='\u{0BC8}'
            | '\u{0D46}'..='\u{0D48}'
            | '\u{0DD9}'
            | '\u{0DDB}'
            | MYANMAR_VOWEL_E
            | '\u{1084}'
            | '\u{17C1}'..='\u{17C3}'
    )
}

/// Consonants, and the independent vowels that take signs in Myanmar and Khmer.
fn consonant(c: char) -> bool {
    matches!(
        c,
        '\u{0915}'..='\u{0939}'
            | '\u{0958}'..='\u{095F}'
            | '\u{0978}'..='\u{097F}'
            | '\u{0995}'..='\u{09B9}'
            | '\u{09DC}'..='\u{09DF}'
            | '\u{09F0}'..='\u{09F1}'
            | '\u{0A15}'..='\u{0A39}'
            | '\u{0A59}'..='\u{0A5E}'
            | '\u{0A95}'..='\u{0AB9}'
            | '\u{0AF9}'
            | '\u{0B15}'..='\u{0B39}'
            | '\u{0B5C}'..='\u{0B5F}'
            | '\u{0B71}'
            | '\u{0B95}'..='\u{0BB9}'
            | '\u{0C15}'..='\u{0C39}'
            | '\u{0C58}'..='\u{0C5A}'
            | '\u{0C95}'..='\u{0CB9}'
            | '\u{0CDE}'
            | '\u{0D15}'..='\u{0D3A}'
            | '\u{0D9A}'..='\u{0DC6}'
            | '\u{1000}'..='\u{102A}'
            | '\u{103F}'
            | '\u{1050}'..='\u{1055}'
            | '\u{105A}'..='\u{105D}'
            | '\u{1061}'
            | '\u{1065}'..='\u{1066}'
            | '\u{106E}'..='\u{1070}'
            | '\u{1075}'..='\u{1081}'
            | '\u{108E}'
            | '\u{1780}'..='\u{17B3}'
    )
}

/// Signs that belong to the consonant before them: nuktas, and the Khmer consonant shifters and
/// robat.
fn nukta(c: char) -> bool {
    matches!(
        c,
        '\u{093C}'
            | '\u{09BC}'
            | '\u{0A3C}'
            | '\u{0ABC}'
            | '\u{0AFD}'..='\u{0AFF}'
            | '\u{0B3C}'
            | '\u{0C3C}'
            | '\u{0CBC}'
            | '\u{17C9}'..='\u{17CA}'
            | '\u{17CC}'
    )
}

/// Viramas and the invisible stackers of Myanmar and Khmer.
fn virama(c: char) -> bool {
    matches!(
        c,
        '\u{094D}'
            | '\u{09CD}'
            | '\u{0A4D}'
            | '\u{0ACD}'
            | '\u{0B4D}'
            | '\u{0BCD}'
            | '\u{0C4D}'
            | '\u{0CCD}'
            | '\u{0D4D}'
            | SINHALA_VIRAMA
            | '\u{1039}'
            | '\u{17D2}'
    )
}

/// The Myanmar signs that come before a syllable's vowel.
fn medial(c: char) -> bool {
    matches!(c, MYANMAR_ASAT..='\u{103E}' | '\u{105E}'..='\u{1060}' | '\u{1082}')
}

/// Dependent vowel signs.
fn vowel(c: char) -> bool {
    left_vowel(c)
        || matches!(
            c,
            '\u{093A}'..='\u{093B}'
                | '\u{093E}'..='\u{094C}'
                | '\u{094F}'
                | '\u{0955}'..='\u{0957}'
                | '\u{0962}'..='\u{0963}'
                | '\u{09BE}'..='\u{09CC}'
                | '\u{09D7}'
                | '\u{09E2}'..='\u{09E3}'
                | '\u{0A3E}'..='\u{0A4C}'
                | '\u{0ABE}'..='\u{0ACC}'
                | '\u{0AE2}'..='\u{0AE3}'
                | '\u{0B3E}'..='\u{0B4C}'
                | '\u{0B55}'..='\u{0B57}'
                | '\u{0B62}'..='\u{0B63}'
                | '\u{0BBE}'..='\u{0BCC}'
                | '\u{0BD7}'
                | '\u{0C3E}'..='\u{0C4C}'
                | '\u{0C55}'..='\u{0C56}'
                | '\u{0C62}'..='\u{0C63}'
                | '\u{0CBE}'..='\u{0CCC}'
                | '\u{0CD5}'..='\u{0CD6}'
                | '\u{0CE2}'..='\u{0CE3}'
                | '\u{0D3E}'..='\u{0D4C}'
                | '\u{0D57}'
                | '\u{0D62}'..='\u{0D63}'
                | '\u{0DCF}'..='\u{0DDF}'
                | '\u{0DF2}'..='\u{0DF3}'
                | '\u{102B}'..='\u{1035}'
                | '\u{1056}'..='\u{1059}'
                | '\u{1062}'
                | '\u{1067}'..='\u{1068}'
                | '\u{1071}'..='\u{1074}'
                | '\u{1083}'..='\u{1086}'
                | '\u{109C}'..='\u{109D}'
                | '\u{17B6}'..='\u{17C5}'
                | '\u{17C8}'
        )
}

/// Signs that follow the vowel of a syllable: bindus, visargas, tone and stress marks.
fn mark(c: char) -> bool {
    matches!(
        c,
        '\u{0900}'..='\u{0903}'
            | '\u{0951}'..='\u{0952}'
            | '\u{0981}'..='\u{0983}'
            | '\u{09FE}'
            | '\u{0A01}'..='\u{0A03}'
            | '\u{0A51}'
            | '\u{0A70}'
            | '\u{0A81}'..='\u{0A83}'
            | '\u{0B01}'..='\u{0B03}'
            | '\u{0B82}'
            | '\u{0C00}'..='\u{0C04}'
            | '\u{0C81}'..='\u{0C83}'
            | '\u{0D00}'..='\u{0D03}'
            | '\u{0D81}'..='\u{0D83}'
            | '\u{1036}'..='\u{1038}'
            | '\u{1063}'..='\u{1064}'
            | '\u{1069}'..='\u{106D}'
            | '\u{1087}'..='\u{108D}'
            | '\u{108F}'
            | '\u{109A}'..='\u{109B}'
            | '\u{17C6}'..='\u{17C7}'
            | '\u{17CB}'
            | '\u{17CE}'..='\u{17D0}'
            | '\u{17DD}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text read from glyphs drawn in this order, each given as the characters it shows.
    fn read(drawn: &[&str]) -> Option<String> {
        let chars: Vec<char> = drawn.iter().flat_map(|g| g.chars()).collect();
        let glyphs: Vec<usize> = drawn.iter().flat_map(|g| g.chars().enumerate().map(|(i, _)| if i == 0 { g.chars().count() } else { 0 })).collect();
        reading_order(&chars, &glyphs).map(|r| r.order.iter().filter_map(|&i| chars.get(i)).collect())
    }

    /// Each row: the glyphs in the order drawn, then the text they spell.
    #[test]
    fn signs_are_read_after_the_consonants_they_are_drawn_before() {
        for (drawn, text) in [
            // Devanagari: a consonant, a conjunct drawn as one glyph, a half form, a nukta, a bindu.
            (vec!["\u{093F}", "\u{0915}"], "\u{0915}\u{093F}"),
            (vec!["\u{093F}", "\u{0924}\u{094D}\u{0930}"], "\u{0924}\u{094D}\u{0930}\u{093F}"),
            (vec!["\u{093F}", "\u{0938}\u{094D}", "\u{0925}"], "\u{0938}\u{094D}\u{0925}\u{093F}"),
            (vec!["\u{093F}", "\u{0915}", "\u{093C}"], "\u{0915}\u{093C}\u{093F}"),
            (vec!["\u{093F}", "\u{0915}", "\u{0902}"], "\u{0915}\u{093F}\u{0902}"),
            (vec!["\u{093F}\u{0902}", "\u{0915}"], "\u{0915}\u{093F}\u{0902}"),
            // R16: the sign stands after a visible virama, and moves over the consonant after it only.
            (vec!["\u{0924}", "\u{094D}", "\u{093F}", "\u{0930}"], "\u{0924}\u{094D}\u{0930}\u{093F}"),
            // Bengali, Tamil and Sinhala vowels in two parts.
            (vec!["\u{09C7}", "\u{0995}", "\u{09BE}"], "\u{0995}\u{09C7}\u{09BE}"),
            (vec!["\u{0BC6}", "\u{0B95}", "\u{0BBE}"], "\u{0B95}\u{0BC6}\u{0BBE}"),
            (vec!["\u{0DD9}", "\u{0D9A}", "\u{0DCA}"], "\u{0D9A}\u{0DD9}\u{0DCA}"),
            // A subjoined ra drawn first: Malayalam, Khmer, and Myanmar with medial wa.
            (vec!["\u{0D46}", "\u{0D4D}\u{0D30}", "\u{0D15}"], "\u{0D15}\u{0D4D}\u{0D30}\u{0D46}"),
            (vec!["\u{17C1}", "\u{17D2}\u{179A}", "\u{1785}"], "\u{1785}\u{17D2}\u{179A}\u{17C1}"),
            (vec!["\u{1031}", "\u{103C}", "\u{1000}", "\u{103D}"], "\u{1000}\u{103C}\u{103D}\u{1031}"),
        ] {
            assert_eq!(read(&drawn).as_deref(), Some(text), "{drawn:?}");
        }
    }

    #[test]
    fn a_reph_is_read_before_the_consonants_it_is_drawn_after() {
        for (drawn, text) in [
            (vec!["\u{0915}", "\u{0930}\u{094D}"], "\u{0930}\u{094D}\u{0915}"),
            (vec!["\u{0915}", "\u{093E}", "\u{0930}\u{094D}", "\u{0902}"], "\u{0930}\u{094D}\u{0915}\u{093E}\u{0902}"),
            (vec!["\u{093F}", "\u{0915}", "\u{0930}\u{094D}"], "\u{0930}\u{094D}\u{0915}\u{093F}"),
            // Myanmar kinzi.
            (vec!["\u{1000}", "\u{1004}\u{103A}\u{1039}"], "\u{1004}\u{103A}\u{1039}\u{1000}"),
            // Vowel sign E follows the medial wa drawn after the kinzi, and a kinzi in one glyph with
            // its consonant.
            (vec!["\u{1031}", "\u{1000}", "\u{1004}\u{103A}\u{1039}", "\u{103D}"], "\u{1004}\u{103A}\u{1039}\u{1000}\u{103D}\u{1031}"),
            (vec!["\u{1031}", "\u{1004}\u{103A}\u{1039}\u{1000}"], "\u{1004}\u{103A}\u{1039}\u{1000}\u{1031}"),
        ] {
            assert_eq!(read(&drawn).as_deref(), Some(text), "{drawn:?}");
        }
    }

    #[test]
    fn an_uncertain_or_unmoved_line_has_no_other_order() {
        for drawn in [
            // Nothing to move.
            vec!["\u{0915}", "\u{0915}"],
            vec!["\u{0915}\u{093F}", "\u{0915}"],
            vec!["\u{0930}\u{094D}", "\u{0915}"],
            vec!["A"],
            vec![],
            // No consonant after the sign.
            vec!["\u{0915}", "\u{093F}"],
            vec!["\u{093F}", " ", "\u{0915}"],
            // Two signs before one consonant.
            vec!["\u{093F}", "\u{093F}", "\u{0915}"],
            // A visible virama after the consonant.
            vec!["\u{093F}", "\u{0915}", "\u{094D}"],
            // A second vowel that makes no two-part vowel with the first.
            vec!["\u{093F}", "\u{0915}", "\u{0941}"],
            // Khmer has one character for this vowel, U+17C4.
            vec!["\u{17C1}", "\u{1780}", "\u{17B6}"],
            // The ra may follow either consonant.
            vec!["\u{17D2}\u{179A}", "\u{1780}", "\u{17D2}\u{1799}"],
        ] {
            assert_eq!(read(&drawn), None, "{drawn:?}");
        }
        // One uncertain syllable leaves the whole line as drawn.
        assert_eq!(read(&["\u{093F}", "\u{0915}", "\u{093F}"]), None);
    }

    /// Consonants alone, and a sign in one glyph with the consonant before it, are in reading order.
    /// A sign in a glyph of its own is not, before a consonant or with none after it.
    #[test]
    fn a_line_in_reading_order_is_told_from_an_uncertain_one() {
        let (ka, sign) = ('\u{0915}', '\u{093F}');
        for (chars, glyphs, in_order) in [
            (vec![ka, ka], vec![1, 1], true),
            (vec![ka, sign], vec![2, 0], true),
            (vec![ka, sign], vec![1, 1], false),
            (vec![sign, ka], vec![1, 1], false),
        ] {
            assert_eq!(drawn_in_reading_order(&chars, &glyphs), in_order, "{chars:?} as {glyphs:?}");
        }
    }

    /// A sign after a consonant can belong to it. A sign at the start of the text, after a space or
    /// after another vowel sign has no letter before it. A glyph that joins the sign to its consonant
    /// has no sign to place.
    #[test]
    fn a_sign_after_a_letter_is_told_from_one_without() {
        for (drawn, follow) in [
            (vec!['\u{0915}', '\u{093F}', '\u{0915}'], true),
            (vec!['\u{1000}', MYANMAR_MEDIAL_RA, MYANMAR_VOWEL_E], true),
            (vec![DOTTED_CIRCLE, '\u{093F}'], true),
            (vec!['\u{093F}', '\u{0915}'], false),
            (vec!['\u{093C}', '\u{093F}'], false),
            (vec!['\u{0915}', ' ', '\u{093F}', '\u{0915}'], false),
            (vec!['\u{0915}', '\u{0941}', '\u{093F}'], false),
        ] {
            assert_eq!(signs_follow_letters(&drawn, &vec![1; drawn.len()]), follow, "{drawn:?}");
        }
        assert!(signs_follow_letters(&['\u{0915}', '\u{093F}'], &[2, 0]));
        // A glyph of a sign with a nukta after it is drawn before its consonant too.
        let with_nukta = ['\u{093F}', '\u{093C}', '\u{0915}', '\u{093F}', '\u{0915}'];
        assert!(!signs_follow_letters(&with_nukta, &[2, 0, 1, 1, 1]));
        assert!(signs_follow_letters(&with_nukta[2..], &[1, 1, 1]));
        // Which letter it belongs to isn't certain, and it is no text in reading order as it stands.
        assert!(!drawn_in_reading_order(&with_nukta[..3], &[2, 0, 1]));
        assert!(reading_order(&with_nukta[..3], &[2, 0, 1]).is_none());
    }

    #[test]
    fn only_the_syllables_that_change_are_reported_as_moved() {
        // Ka, then the sign and Ka, then Ka.
        let chars = ['\u{0915}', '\u{093F}', '\u{0915}', '\u{0915}'];
        let read = reading_order(&chars, &[1; 4]).expect("the sign has a consonant");
        assert_eq!(read.order, [0, 2, 1, 3]);
        assert_eq!(read.moved.len(), 1);
        assert_eq!(read.moved[0], 1..3);
    }
}
