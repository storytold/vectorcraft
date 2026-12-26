//! Break points from the bundled hyph-utf8 patterns for French, Spanish, Dutch, Danish, Finnish,
//! Estonian, Lithuanian, Slovak, Slovenian, Greek and Ukrainian, matched by craft-proof's pattern
//! reader. Provenance and licenses: `crates/text/patterns/README.md`. Only bundled, trusted pattern
//! data is parsed.

use std::sync::OnceLock;

use craft_proof::hyphen::Patterns;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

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
    // One accent (monotonic). A word with the breathings and accents of the older spelling stays whole.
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

/// The letters of `word` as the patterns spell them (composed, lowercase, `'` for `’` and `ʼ`), each
/// with the index in `word` of the character it starts at. `İ` keeps the dot of its lowercase (`i` +
/// U+0307), a letter none of these languages uses.
fn letters(word: &str) -> (Vec<char>, Vec<usize>) {
    let chars: Vec<char> = word.chars().collect();
    let (mut letters, mut starts) = (Vec::with_capacity(chars.len()), Vec::with_capacity(chars.len()));
    let mut start = 0;
    for group in chars.chunk_by(|_, c| is_combining_mark(*c)) {
        for c in group.iter().copied().nfc() {
            for letter in c.to_lowercase() {
                letters.push(if super::is_apostrophe(letter) { '\'' } else { letter });
                starts.push(start);
            }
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

/// Character-index candidates for one language, before the paragraph's limits. French, Greek and
/// Ukrainian patterns read an apostrophe as a letter (`au-jour-d'hui`, `бур'-ян`); in the other
/// languages the letters on each side of one hyphenate by themselves (`pro-gram-ma's`).
pub(super) fn points(word: &str, index: usize) -> Vec<usize> {
    let (Some(patterns), Some(&(_, _, sides))) = (patterns(index), SOURCES.get(index)) else { return vec![] };
    let (letters, starts) = letters(word);
    let mut points = run_points(patterns, &letters, sides);
    if points.is_none() && letters.contains(&'\'') {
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
