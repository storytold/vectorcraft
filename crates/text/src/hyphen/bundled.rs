//! Break points from the bundled hyph-utf8 patterns for French, Spanish, Dutch, Danish, Finnish,
//! Estonian, Lithuanian, Slovak, Slovenian, Greek and Ukrainian, matched by craft-proof's pattern
//! reader. A Greek word of text in polytonic spelling has patterns of its own ([`polytonic_points`]).
//! Provenance and licenses: `crates/text/patterns/README.md`. Only bundled, trusted pattern data is
//! parsed.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use craft_proof::hyphen::Patterns;
use craft_proof::hyphen::patterns::MAX_WORD_CHARS;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use super::indic::Node;

pub(super) const TAGS: [&str; 11] = ["fr", "es", "nl", "da", "fi", "et", "lt", "sk", "sl", "el", "uk"];

/// The pattern file of each language of [`TAGS`], the letters its spelling uses that no pattern
/// names, and the fewest letters before and after a break. A word with any other letter stays whole.
/// The letter counts are the file's `hyphenmins` for typesetting. The Finnish and Lithuanian files
/// give none for typesetting and take 2 and 2, which are the Lithuanian file's for generation.
const SOURCES: [(&str, &str, (usize, usize)); TAGS.len()] = [
    (include_str!("../../patterns/hyph-fr.tex"), "ëùüÿæ", (2, 2)),
    (include_str!("../../patterns/hyph-es.tex"), "ü", (2, 2)),
    (include_str!("../../patterns/hyph-nl.tex"), "áàâíóôú", (2, 2)),
    (include_str!("../../patterns/hyph-da.tex"), "é", (2, 2)),
    (include_str!("../../patterns/hyph-fi-x-school.tex"), "å", (2, 2)),
    (include_str!("../../patterns/hyph-et.tex"), "", (2, 3)),
    (include_str!("../../patterns/hyph-lt.tex"), "", (2, 2)),
    (include_str!("../../patterns/hyph-sk.tex"), "ĺ", (2, 3)),
    (include_str!("../../patterns/hyph-sl.tex"), "", (2, 2)),
    // One accent (monotonic). `polytonic_points` takes the words of text with the marks of the older
    // spelling.
    (include_str!("../../patterns/hyph-el-monoton.tex"), "", (1, 1)),
    // Its patterns with a hyphen in them (`-'8ї8`) are read as exception words. Each has a digit, so no
    // word matches one.
    (include_str!("../../patterns/hyph-uk.tex"), "", (2, 2)),
];

/// One language's patterns, parsed the first time a word needs them.
fn patterns(index: usize) -> Option<&'static Patterns> {
    static PATTERNS: [OnceLock<Patterns>; SOURCES.len()] = [const { OnceLock::new() }; SOURCES.len()];
    let (tex, letters, _) = SOURCES.get(index)?;
    Some(PATTERNS.get(index)?.get_or_init(|| {
        let mut patterns = Patterns::parse(tex);
        patterns.add_letters(letters.chars());
        patterns
    }))
}

/// The letters of `word` as the patterns spell them (lowercase, composed, `'` for `’` and `ʼ`), each
/// with the index in `word` of the character it starts at. A letter is composed in lowercase, because
/// some have no composed capital (`ὔ`). `İ` keeps the dot of its lowercase (`i` + U+0307), a letter
/// none of these languages uses. The marks of a Greek letter compose in any order: Unicode has a
/// character for a breathing or a diaeresis followed by an accent, and keeps the two in the order
/// they are written in.
pub(super) fn letters(word: &[char]) -> (Vec<char>, Vec<usize>) {
    let (mut letters, mut starts) = (Vec::with_capacity(word.len()), Vec::with_capacity(word.len()));
    let mut spelled: Vec<char> = vec![];
    let mut start = 0;
    for group in word.chunk_by(|_, c| is_combining_mark(*c)) {
        spelled.clear();
        spelled.extend(group.iter().flat_map(|c| c.to_lowercase()).nfd());
        if let Some(('\u{370}'..='\u{3ff}', marks)) = spelled.split_first_mut() {
            marks.sort_by_key(|mark| !matches!(mark, '\u{308}' | '\u{313}' | '\u{314}'));
        }
        for letter in spelled.iter().copied().nfc() {
            letters.push(if super::is_apostrophe(letter) { '\'' } else { letter });
            starts.push(start);
        }
        start += group.len();
    }
    (letters, starts)
}

/// Break points of one run of letters: its exception word's, else its patterns'. `None` when it has
/// a letter the language doesn't use. At least `before` letters stay before a break and `after` after it.
fn run_points(patterns: &Patterns, run: &[char], (before, after): (usize, usize)) -> Option<Vec<usize>> {
    let mut points = match patterns.exception(&run.iter().collect::<String>()) {
        Some(points) => points.to_vec(),
        None => patterns.points(run)?,
    };
    points.retain(|&p| p >= before && run.len().saturating_sub(p) >= after);
    Some(points)
}

/// Whether a composed letter is one of polytonic Greek only (the Greek Extended block): with a
/// breathing, a grave, a circumflex, an iota subscript, a breve or a macron. Unicode composes a
/// letter with only an acute to its monotonic form (`ά`, U+03AC), also from its Greek Extended twin
/// (U+1F71).
fn is_polytonic(letter: char) -> bool {
    matches!(letter, '\u{1f00}'..='\u{1fff}')
}

/// Whether an `ι` after `letter` can be its iota written beside it (`ἀρετῆισι` for `ἀρετῇσι`): after an
/// eta, an omega or an alpha with a circumflex or a breathing (`ἄισματα` for `ᾄσματα`). The two are one
/// syllable.
fn takes_iota_beside(letter: char) -> bool {
    let mut decomposed = std::iter::once(letter).nfd();
    match decomposed.next() {
        Some('η' | 'ω') => true,
        Some('α') => decomposed.any(|c| matches!(c, '\u{313}' | '\u{314}' | '\u{342}')),
        _ => false,
    }
}

/// Break points of a Greek word in polytonic spelling, `None` when it has a letter that no pattern
/// names. The file's 158 characters are more than craft-proof's reader holds, so the matcher of the
/// Indic patterns reads them. The file asks for one letter on each side of a break, which every point
/// inside a word leaves. It is made for Modern Greek and has no pattern for most iotas written beside
/// their vowel, so the points between the two are left out here.
fn polytonic_points(word: &[char]) -> Option<Vec<usize>> {
    static PATTERNS: OnceLock<(Node, BTreeSet<char>)> = OnceLock::new();
    let (patterns, letters) = PATTERNS.get_or_init(|| {
        let patterns = Node::parse(include_str!("../../patterns/hyph-el-polyton.tex"));
        let mut letters = BTreeSet::new();
        patterns.add_letters_to(&mut letters);
        (patterns, letters)
    });
    if word.len() > MAX_WORD_CHARS || !word.iter().all(|c| letters.contains(c)) {
        return None;
    }
    let mut points = patterns.points(&word.iter().collect::<String>());
    points.retain(|&p| word.get(p) != Some(&'ι') || !p.checked_sub(1).and_then(|i| word.get(i)).is_some_and(|&c| takes_iota_beside(c)));
    Some(points)
}

/// Whether `text` holds a Greek letter with a mark that only polytonic spelling has: a breathing, a
/// grave, a circumflex, an iota subscript, a breve or a macron, composed with the letter or after it,
/// also where no character has the letter with all its marks. A mark that stands by itself, such as
/// the koronis (`᾽`) typed for an apostrophe, is no letter.
pub(super) fn has_polytonic_letter(text: &str) -> bool {
    let mut greek = false;
    text.nfd().any(|c| {
        if is_combining_mark(c) {
            return greek && matches!(c, '\u{300}' | '\u{304}' | '\u{306}' | '\u{313}' | '\u{314}' | '\u{342}' | '\u{345}');
        }
        greek = matches!(c, '\u{370}'..='\u{3ff}') && c.is_alphabetic();
        false
    })
}

/// Character-index candidates for a Greek word of a paragraph in polytonic spelling, whatever its own
/// marks, before the paragraph's limits. `letters` and `starts` are the word's, from [`letters`].
pub(super) fn polytonic_greek_points(letters: &[char], starts: &[usize]) -> Vec<usize> {
    polytonic_points(letters).unwrap_or_default().into_iter().filter_map(|p| starts.get(p).copied()).collect()
}

/// Character-index candidates for one language, before the paragraph's limits. French, Greek and
/// Ukrainian patterns read an apostrophe as a letter (`au-jour-d'hui`, `бур'-ян`); in the other
/// languages the letters on each side of one hyphenate by themselves (`pro-gram-ma's`). `letters` and
/// `starts` are the word's, from [`letters`].
pub(super) fn points(letters: &[char], starts: &[usize], index: usize) -> Vec<usize> {
    let (Some(patterns), Some(&(_, _, sides))) = (patterns(index), SOURCES.get(index)) else { return vec![] };
    let polytonic = TAGS.get(index) == Some(&"el") && letters.iter().copied().any(is_polytonic);
    let mut points = if polytonic { polytonic_points(letters) } else { run_points(patterns, letters, sides) };
    if points.is_none() && !polytonic && letters.contains(&'\'') {
        let mut from = 0;
        points = letters
            .split(|&c| c == '\'')
            .map(|run| {
                let at = from;
                from += run.len() + 1;
                Some(run_points(patterns, run, sides)?.into_iter().map(move |p| p + at).collect::<Vec<_>>())
            })
            .collect::<Option<Vec<_>>>()
            .map(|runs| runs.concat());
    }
    let mut points = points.unwrap_or_default();
    // Dutch drops the diaeresis of a syllable that starts a line (`coördinatie`, `co-ordinatie`). A
    // break here adds a hyphen and changes no letter, so there is none before such a syllable.
    if TAGS.get(index) == Some(&"nl") {
        points.retain(|&p| !letters.get(p).is_some_and(|c| matches!(c, 'ä' | 'ë' | 'ï' | 'ö' | 'ü')));
    }
    points.into_iter().filter_map(|p| starts.get(p).copied()).collect()
}
