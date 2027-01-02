//! Pattern-free English hyphenation: break long words between syllables at vowel–consonant
//! boundaries (V-CV: "ty-po", and VC-CV: "hap-pen"). A paragraph's Hyphenation options
//! ([`HyphenationOptions`]) set the shortest word that breaks, the fewest letters left before and
//! after the hyphen ([`MIN_BEFORE`] and [`MIN_AFTER`] by default), and whether capitalized words
//! break.
//!
//! Preferences › Hyphenation › Exceptions (comma separated) override the points for named words:
//! `typography` never breaks, `ty-pog-ra-phy` breaks only where the hyphens mark. See
//! [`set_hyphenation_exceptions`].
//!
//! Each run hyphenates in its own language ([`vectorcraft_doc::CharStyle::language`]). English
//! uses the rules above; eleven Indian languages and French, Spanish, Dutch, Danish, Finnish,
//! Estonian, Lithuanian, Slovak, Slovenian, Greek and Ukrainian use bundled hyph-utf8 patterns.
//! Sanskrit, Nepali, Konkani, Maithili, Bhojpuri and Kashmiri, written in Devanagari, break between
//! orthographic syllables (aksharas) by craft-proof's rules, except in the exception words of their
//! pack. Any other language uses the break points of its installed Language pack. Without them,
//! German, Polish, Portuguese, Italian, Bulgarian, Turkish and Russian use craft-proof's patterns
//! and rules (German, Polish, Portuguese and Italian only in builds that embed their patterns), and
//! the rest only break at user exceptions. Breaks at exceptions and in every language but English
//! preserve Unicode grapheme boundaries.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use craft_proof::ProofLang;
use unicode_normalization::UnicodeNormalization;
use vectorcraft_doc::HyphenationOptions;
use vectorcraft_doc::process_setting::{ProcessSetting, SavedSetting, Setter};

mod bundled;
mod indic;
mod proof;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Language {
    None,
    English,
    /// One of [`indic::TAGS`].
    Indic(u8),
    /// One of [`bundled::TAGS`].
    Bundled(u8),
    /// Greek in a paragraph in polytonic spelling ([`has_polytonic_letter`]). No tag selects it.
    PolytonicGreek,
    /// Any other language ([`proof`]).
    Proof(ProofLang),
}

impl Language {
    /// Select rules by the language tag, with `-` or `_` between its subtags; absent tags retain
    /// the English default. A region or script in the tag selects the Language pack, not the
    /// bundled rules.
    pub(crate) fn from_tag(tag: Option<&str>) -> Self {
        let tag = tag.unwrap_or("en");
        let primary = tag.split(['-', '_']).next().unwrap_or_default();
        let index = |tags: &[&str]| tags.iter().position(|t| primary.eq_ignore_ascii_case(t)).and_then(|i| u8::try_from(i).ok());
        if primary.eq_ignore_ascii_case("en") {
            return Self::English;
        }
        if let Some(i) = index(&indic::TAGS) {
            return Self::Indic(i);
        }
        if let Some(i) = index(&bundled::TAGS) {
            return Self::Bundled(i);
        }
        match ProofLang::from_tag(Some(tag)) {
            // A tag that is no language, and an empty one, which craft-proof reads as English.
            ProofLang::Other => Self::None,
            lang if lang.is_english() => Self::None,
            lang => Self::Proof(proof::regional(lang, tag)),
        }
    }

    /// Whether this is Greek as its tag selects it.
    pub(crate) fn is_greek(self) -> bool {
        matches!(self, Self::Bundled(index) if bundled::TAGS.get(usize::from(index)) == Some(&"el"))
    }
}

/// Whether `text`, a paragraph's Greek or a stretch of it, holds a letter that only polytonic
/// spelling has. The paragraph is then in polytonic spelling, and all its Greek words break at the
/// polytonic patterns ([`Language::PolytonicGreek`]), one with only an acute or no mark included.
pub(crate) fn has_polytonic_letter(text: &str) -> bool {
    bundled::has_polytonic_letter(text)
}

/// Keep combining marks, joiners and apostrophes in the same hyphenation word as their letters.
pub(crate) fn is_word_char(ch: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    ch.is_alphabetic()
        || is_apostrophe(ch)
        || matches!(ch, '\u{200c}' | '\u{200d}')
        || matches!(get_general_category(ch), GeneralCategory::NonspacingMark | GeneralCategory::SpacingMark | GeneralCategory::EnclosingMark)
}

/// Only words at least this long are hyphenated (Illustrator's default: longer than 5 letters).
pub const MIN_WORD: usize = 6;
pub const MIN_BEFORE: usize = 3;
pub const MIN_AFTER: usize = 3;

/// An exception for one word: never break it, or break only at the listed character indices.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Exception {
    Never,
    Only(Vec<usize>),
}

impl Exception {
    /// The break points in `word`, the word as it is written in the text. None falls inside a
    /// grapheme, as between a letter and its combining accent.
    fn points_in(&self, word: &str) -> Vec<usize> {
        match self {
            Self::Never => vec![],
            Self::Only(points) => {
                let mut points = normalized_points_to_word(word, points);
                indic::retain_boundaries(word, &mut points);
                points
            }
        }
    }
}

#[derive(Default)]
struct Exceptions {
    source: String,
    map: HashMap<String, Exception>,
}

fn store() -> MutexGuard<'static, ProcessSetting<Exceptions>> {
    static LOCK: OnceLock<Mutex<ProcessSetting<Exceptions>>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(ProcessSetting::new(Exceptions::default()))).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn parse_list(source: &str) -> Exceptions {
    let mut map = HashMap::new();
    for entry in source.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (word, ex) = parse_exception(entry);
        if word.is_empty() {
            continue;
        }
        map.insert(word, ex);
    }
    Exceptions { source: source.to_string(), map }
}

/// Preferences › Hyphenation › Exceptions: comma-separated words. A word with no hyphens is never
/// hyphenated; hyphens mark the only allowed break points (`ty-pog-ra-phy`). Matching is
/// case-insensitive, and a word matches in each Unicode spelling of its letters (`é` as one character
/// or as `e` and U+0301). Empty clears the list. With the `test-fonts` feature, the change waits while
/// another thread holds `test_fonts::steady_fonts`.
pub fn set_hyphenation_exceptions(source: &str) {
    set_exceptions(source, None);
}

/// [`set_hyphenation_exceptions`] by `setter`, which can take them back
/// ([`take_back_hyphenation_exceptions`]).
pub fn set_hyphenation_exceptions_by(source: &str, setter: Setter) {
    set_exceptions(source, Some(setter));
}

fn set_exceptions(source: &str, setter: Option<Setter>) {
    let list = parse_list(source);
    #[cfg(any(test, feature = "test-fonts"))]
    let _change = crate::test_fonts::font_change();
    let mut held = store();
    held.set(list, setter);
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// This time, for [`take_back_hyphenation_exceptions`] of those that `setter` sets from now on.
pub fn save_hyphenation_exceptions(setter: Setter) -> SavedSetting {
    store().save(setter, |saved| store().close(saved))
}

/// Takes back the exceptions that the setter of `saved` set since ([`ProcessSetting::take_back`]) →
/// whether others are in force now.
pub fn take_back_hyphenation_exceptions(saved: &SavedSetting) -> bool {
    // Checked first, so that a rollback with nothing to take back does not wait for the fonts.
    if !store().is_set_since(saved) {
        return false;
    }
    #[cfg(any(test, feature = "test-fonts"))]
    let _change = crate::test_fonts::font_change();
    let mut held = store();
    let changed = held.take_back(saved);
    if changed {
        CHANGES.fetch_add(1, Ordering::Relaxed);
    }
    changed
}

/// Runs `change`, which makes craft-proof read other Language packs, and has type laid out again
/// with their break points: [`crate::layout_inputs`] changes. With the `test-fonts` feature, the
/// change waits while another thread holds `test_fonts::steady_fonts`.
pub fn change_language_packs(change: impl FnOnce()) {
    #[cfg(any(test, feature = "test-fonts"))]
    let _change = crate::test_fonts::font_change();
    change();
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

/// How many times the exceptions were set or taken back and [`change_language_packs`] has run.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// A number that changes whenever the hyphenation exceptions are set
/// ([`set_hyphenation_exceptions`]) or taken back ([`take_back_hyphenation_exceptions`]), or the
/// Language packs change ([`change_language_packs`]).
pub(crate) fn generation() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

/// The last string passed to [`set_hyphenation_exceptions`] and not taken back (empty when none).
pub fn hyphenation_exceptions() -> String {
    store().get().source.clone()
}

fn parse_exception(entry: &str) -> (String, Exception) {
    // Illustrator: bare word = never break; hyphens mark the only allowed breaks. No other syntax.
    if !entry.contains('-') {
        return (normalize_word(entry), Exception::Never);
    }
    let mut word = String::new();
    let mut points = Vec::new();
    let mut n = 0;
    for ch in entry.chars() {
        if ch == '-' {
            points.push(n);
        } else {
            word.push(ch);
            n += normalized(ch).count();
        }
    }
    points.retain(|&p| p > 0 && p < n);
    points.dedup();
    (normalize_word(&word), Exception::Only(points))
}

/// Exception points count chars of the normalized word ([`normalize_word`]), which can have more
/// chars ('İ' becomes 'i' + U+0307, and 'é' becomes 'e' + U+0301), so map each point back to the
/// char index in `word` it falls before. Points inside the chars that one char becomes are dropped;
/// a point at the end of the word is kept.
fn normalized_points_to_word(word: &str, pts: &[usize]) -> Vec<usize> {
    let mut out = Vec::with_capacity(pts.len());
    let mut at = 0;
    let mut len = 0;
    for (i, ch) in word.chars().enumerate() {
        if pts.contains(&at) {
            out.push(i);
        }
        at += normalized(ch).count();
        len = i + 1;
    }
    if pts.contains(&at) {
        out.push(len);
    }
    out
}

/// The chars that `c` becomes in a [`normalize_word`]: lowercase and decomposed (NFD).
fn normalized(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase().nfd()
}

/// `word` as the exceptions are looked up: lowercase and decomposed (NFD), so that every Unicode
/// spelling of its letters is the same word.
fn normalize_word(word: &str) -> String {
    word.chars().flat_map(char::to_lowercase).nfd().collect()
}

/// Look the word up under the preferences lock. Only the matched [`Exception`] is cloned, never
/// the whole list.
#[cfg(not(test))]
fn exception_for(word: &str) -> Option<Exception> {
    store().get().map.get(&normalize_word(word)).cloned()
}

/// Unit tests read only their own thread's list: tests running in parallel set the process-wide
/// one.
#[cfg(test)]
fn exception_for(word: &str) -> Option<Exception> {
    TEST_OVERRIDE.with(|c| c.borrow().as_ref().and_then(|e| e.map.get(&normalize_word(word)).cloned()))
}

fn is_vowel(c: char) -> bool {
    matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u' | 'y') || (c.is_alphabetic() && !c.is_ascii())
}

/// Consonant pairs that stay together at the start of a syllable ("gra-phy", "tea-cher").
fn onset_pair(a: char, b: char) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    matches!(
        (a, b),
        ('c' | 's' | 't' | 'p' | 'w' | 'g', 'h')
            | ('b' | 'c' | 'd' | 'f' | 'g' | 'k' | 'p' | 't', 'r')
            | ('b' | 'c' | 'f' | 'g' | 'k' | 'p' | 's', 'l')
            | ('q', 'u')
    )
}

/// Whether text in `language` (as in [`language_has_patterns`]) breaks at the hyphenation patterns
/// of an installed Language pack. In a language where this is false, a pack changes nothing (English
/// and those with patterns bundled here) or only the words it lists as exceptions (the others broken
/// between aksharas: [`language_breaks_change_with_a_pack`]).
pub fn language_reads_pack_patterns(language: Option<&str>) -> bool {
    matches!(Language::from_tag(language), Language::Proof(lang) if proof::reads_pack_patterns(lang))
}

/// Whether installing or removing a Language pack can change where text in `language` (as in
/// [`language_has_patterns`]) breaks: by the pack's patterns ([`language_reads_pack_patterns`]) or
/// by its exception words.
pub fn language_breaks_change_with_a_pack(language: Option<&str>) -> bool {
    matches!(Language::from_tag(language), Language::Proof(_))
}

/// Whether the Language pack for `language` is known to have hyphenation patterns before the pack
/// index says so: German, Polish, Portuguese and Italian.
pub fn language_pack_has_patterns(language: Option<&str>) -> bool {
    matches!(Language::from_tag(language), Language::Proof(lang) if proof::is_pattern_language(lang))
}

/// Whether text in `language` (a [`vectorcraft_doc::CharStyle::language`]: a BCP 47 tag, `None` for
/// the default, English: USA) has break points without a Language pack.
pub fn language_has_patterns(language: Option<&str>) -> bool {
    match Language::from_tag(language) {
        Language::None => false,
        Language::Proof(lang) => proof::available(lang),
        Language::English | Language::Indic(_) | Language::Bundled(_) | Language::PolytonicGreek => true,
    }
}

/// Language-specific break points as character indices. Exceptions, and the points of every language
/// but English, are filtered to whole graphemes. The paragraph's length options count a letter and the
/// combining marks that compose with it as one letter, and every Unicode character in English and
/// the Indian languages. `word` is read by itself: a Greek word breaks as in a paragraph of its own.
pub fn hyphen_points_for_language(word: &str, opts: &HyphenationOptions, language: Option<&str>) -> Vec<usize> {
    points_for(word, opts, Language::from_tag(language))
}

/// Allowed hyphenation points in `word`, as char indices (a hyphen goes *before* the char), with
/// the default Hyphenation options.
pub fn hyphen_points(word: &str) -> Vec<usize> {
    hyphen_points_with(word, &HyphenationOptions::default())
}

/// Allowed hyphenation points in `word`, as char indices (a hyphen goes *before* the char), within
/// a paragraph's Hyphenation options: words with more letters than Words Longer Than, at least
/// After First letters before the hyphen and Before Last after it (at least 1 each), and no word
/// that starts with a capital, or has one after an apostrophe, when Hyphenate Capitalized Words is
/// off. Words in capitals stay whole. Words containing non-letters (other than apostrophes, which
/// count as letters only inside a word) are not hyphenated. Preferences exceptions override the
/// pattern and these options for a matching word.
pub fn hyphen_points_with(word: &str, opts: &HyphenationOptions) -> Vec<usize> {
    hyphen_points_in(word, opts, true)
}

/// Compatibility helper selecting English rules (`true`) or exceptions only (`false`).
/// Use [`hyphen_points_for_language`] to select a language's patterns by its tag.
pub fn hyphen_points_in(word: &str, opts: &HyphenationOptions, patterns: bool) -> Vec<usize> {
    points_for(word, opts, if patterns { Language::English } else { Language::None })
}

/// Apply exceptions first, then language rules and paragraph limits, protecting the clusters of
/// exceptions and of every language but English.
pub(crate) fn points_for(word: &str, opts: &HyphenationOptions, language: Language) -> Vec<usize> {
    let whole_graphemes = !matches!(language, Language::None | Language::English);
    if let Some(ex) = exception_for(word) {
        return ex.points_in(word);
    }
    // Apostrophes around a word are quotation marks: neither the rules nor the limits count them.
    let inner = word.trim_matches(is_apostrophe);
    if inner.len() < word.len() {
        let lead = word.chars().take_while(|&c| is_apostrophe(c)).count();
        return points_for(inner, opts, language).into_iter().map(|p| p + lead).collect();
    }
    let mut points = language_points(word, opts, language);
    // An exception, or an acronym, keeps its own rule next to an apostrophe ("l’argentine", "l’UNICEF").
    if word.contains(is_apostrophe) {
        let mut at = 0;
        for part in word.split(is_apostrophe) {
            let n = part.chars().count();
            let own = match exception_for(part) {
                Some(ex) => Some(ex.points_in(part)),
                None => (n > 1 && all_capitals(part)).then(Vec::new),
            };
            if let Some(own) = own {
                points.retain(|&p| p <= at || p >= at + n);
                points.extend(own.into_iter().filter(|&p| p < n).map(|p| at + p));
            }
            at += n + 1;
        }
        points.sort_unstable();
        if whole_graphemes {
            indic::retain_boundaries(word, &mut points);
        }
    }
    points
}

/// An apostrophe, a single closing quotation mark, the modifier letter apostrophe (U+02BC) or a
/// Greek psili by itself (U+1FBF), which the bundled Greek patterns name as an elision mark.
pub(crate) fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '’' | 'ʼ' | '\u{1fbf}')
}

/// Whether every letter of `word` is a capital. Combining marks and apostrophes have no case, so a
/// decomposed capital ("O" + U+0308) counts by its letter and "L’HYPHÉNATION" is all capitals.
fn all_capitals(word: &str) -> bool {
    word.chars().filter(|&c| !unicode_normalization::char::is_combining_mark(c) && !is_apostrophe(c)).all(is_capital)
}

/// Whether `c` is a capital. A Greek capital with an iota below or beside it ("ᾍ" in "ᾍδης") is a
/// titlecase letter in Unicode, and its decomposed spelling starts with a capital.
fn is_capital(c: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    c.is_uppercase() || matches!(get_general_category(c), GeneralCategory::TitlecaseLetter)
}

/// The index in `word` of the character each letter starts at, as the paragraph limits count letters.
/// A letter and the combining marks that compose with it are one, so both spellings of a word have
/// the same limits. The languages with bundled patterns take theirs from [`bundled::letters`], and
/// English and the Indian languages count every character.
fn letter_starts(chars: &[char]) -> Vec<usize> {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    let mut start = 0;
    let mut starts = Vec::with_capacity(chars.len());
    for group in chars.chunk_by(|_, c| is_combining_mark(*c)) {
        // No more than the characters written: some composed ones only have a decomposed NFC.
        let count = group.iter().copied().nfc().count().min(group.len());
        starts.extend(std::iter::repeat_n(start, count));
        start += group.len();
    }
    starts
}

/// The language rules' points within the paragraph limits, before any exception.
fn language_points(word: &str, opts: &HyphenationOptions, language: Language) -> Vec<usize> {
    if matches!(language, Language::None) {
        return vec![];
    }
    let c: Vec<char> = word.chars().collect();
    let n = c.len();
    let longer_than = usize::try_from(opts.words_longer_than).unwrap_or(usize::MAX);
    if n <= longer_than || !c.iter().all(|&ch| is_word_char(ch)) {
        return vec![];
    }
    // A capitalised run like "NASA" or a proper name stays whole only when all caps.
    if all_capitals(word) {
        return vec![];
    }
    // A capital after an apostrophe starts a name too ("l’Argentine").
    if !opts.capitalized && word.split(is_apostrophe).any(|part| part.starts_with(is_capital)) {
        return vec![];
    }
    let (letters, starts) = match language {
        Language::Bundled(_) | Language::PolytonicGreek => {
            let (letters, starts) = bundled::letters(&c);
            (letters, Some(starts))
        }
        Language::Proof(_) => (vec![], Some(letter_starts(&c))),
        Language::None | Language::English | Language::Indic(_) => (vec![], None),
    };
    let starts = starts.as_deref();
    let length = starts.map_or(n, <[usize]>::len);
    if length <= longer_than {
        return vec![];
    }
    let before = usize::try_from(opts.after_first).unwrap_or(usize::MAX).max(1);
    let after = usize::try_from(opts.before_last).unwrap_or(usize::MAX).max(1);
    let own = match language {
        Language::Indic(index) => Some(indic::points(word, usize::from(index))),
        Language::Bundled(index) => Some(bundled::points(&letters, starts.unwrap_or_default(), usize::from(index))),
        Language::PolytonicGreek => Some(bundled::polytonic_greek_points(&letters, starts.unwrap_or_default())),
        Language::Proof(lang) => Some(proof::points(word, lang)),
        Language::None | Language::English => None,
    };
    if let Some(mut points) = own {
        points.retain(|p| {
            let first = starts.map_or(*p, |starts| starts.partition_point(|start| start < p));
            first >= before && length.saturating_sub(first) >= after
        });
        indic::retain_boundaries(word, &mut points);
        return points;
    }
    let v: Vec<bool> = c.iter().map(|&x| is_vowel(x)).collect();
    let mut out = vec![];
    for i in before..=n.saturating_sub(after) {
        if !c[i].is_alphabetic() || !c[i - 1].is_alphabetic() {
            continue;
        }
        let ok = if v[i - 1] && !v[i] {
            // V-CV: a single consonant (or an onset pair) followed by a vowel starts the syllable.
            (i + 1 < n && v[i + 1]) || (i + 2 < n && onset_pair(c[i], c[i + 1]) && v[i + 2])
        } else if !v[i - 1] && !v[i] {
            // VC-CV: split a consonant cluster after the first consonant unless it's an onset pair.
            i >= 2 && v[i - 2] && i + 1 < n && v[i + 1] && !onset_pair(c[i - 1], c[i])
        } else {
            false
        };
        if ok {
            out.push(i);
        }
    }
    out
}

/// `word` with `-` at every hyphenation point (for tests and diagnostics).
pub fn hyphenate_word(word: &str) -> String {
    let pts = hyphen_points(word);
    let mut s = String::with_capacity(word.len() + pts.len());
    for (i, ch) in word.chars().enumerate() {
        if pts.contains(&i) {
            s.push('-');
        }
        s.push(ch);
    }
    s
}

#[cfg(test)]
thread_local! {
    /// Per-thread list so unit tests don't race the process-wide preferences store.
    static TEST_OVERRIDE: std::cell::RefCell<Option<Exceptions>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with Preferences › Hyphenation › Exceptions applied on this thread only (tests).
#[cfg(test)]
pub(crate) fn with_hyphenation_exceptions_for_test(source: &str, f: impl FnOnce()) {
    TEST_OVERRIDE.with(|c| *c.borrow_mut() = Some(parse_list(source)));
    f();
    TEST_OVERRIDE.with(|c| *c.borrow_mut() = None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_proof::hyphen::Patterns;

    /// Paragraph options that let every point through: words of any length, one letter each side.
    fn open() -> HyphenationOptions {
        HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() }
    }

    /// Bulgarian, Turkish and Russian break by their own syllable rules in every build, with
    /// regional tags too.
    #[test]
    fn rule_languages_break_by_their_own_rules() {
        for (tags, word, points) in [
            (["bg", "bg-BG"], "планина", vec![3, 5]),
            (["tr", "TR-cy"], "öğrenci", vec![2, 5]),
            (["tr", "tr-TR"], "kardeş", vec![3]),
            (["ru", "ru-RU"], "родина", vec![2, 4]),
            (["ru", "RU"], "сестра", vec![3]),
        ] {
            for tag in tags {
                assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word}");
            }
        }
        // Capitals keep their points.
        assert_eq!(hyphen_points_for_language("Родина", &open(), Some("ru")), vec![2, 4]);
    }

    /// German, Polish, Portuguese and Italian break at their own TeX patterns when craft-proof
    /// embeds them, and not at all otherwise (two letters on each side, as TeX's defaults keep).
    #[test]
    fn pattern_languages_break_at_their_own_patterns() {
        // The packed smoke run must not pass by taking the no-data branch.
        let expect_patterns = std::env::var_os("VECTORCRAFT_EXPECT_PROOF_PATTERNS").is_some();
        let open = || HyphenationOptions { after_first: 2, before_last: 2, ..open() };
        for (tags, patterns, word, points) in [
            (["de", "de-CH"], Patterns::de(), "Silbentrennung", vec![3, 6, 10]),
            (["pl", "pl-PL"], Patterns::pl(), "kobieta", vec![2, 5]),
            (["pt", "pt-BR"], Patterns::pt(), "computador", vec![3, 5, 7]),
            (["it", "it-CH"], Patterns::it(), "montagna", vec![3, 5]),
        ] {
            for tag in tags {
                let got = hyphen_points_for_language(word, &open(), Some(tag));
                if patterns.is_empty() {
                    assert!(!expect_patterns, "{tag}: patterns were not embedded for the packed test");
                    assert!(got.is_empty(), "{tag}: {word}: no patterns embedded, no English fallback: {got:?}");
                } else {
                    assert_eq!(got, points, "{tag}: {word}");
                }
            }
        }
        // A letter outside the language's patterns sends craft-proof to a general syllable
        // heuristic, which isn't the language's own: the word stays whole.
        for (tag, word) in [("de", "Søndergaard"), ("pl", "Müllerowa"), ("pt", "Łódzkaliano"), ("it", "Łódzkaliano")] {
            assert!(hyphen_points_for_language(word, &open(), Some(tag)).is_empty(), "{tag}: {word}");
        }
    }

    /// A word outside its language's script stays whole: craft-proof would hyphenate it as English.
    #[test]
    fn other_scripts_in_a_language_get_no_english_points() {
        for (tag, word) in [("ru", "typography"), ("bg", "typography"), ("ru", "Москваcity"), ("bg", "ёжикова"), ("tr", "родина")]
        {
            assert!(hyphen_points_for_language(word, &open(), Some(tag)).is_empty(), "{tag}: {word}");
        }
        // A combining stress mark in a Russian word, and a joiner in a German one.
        assert!(hyphen_points_for_language("моло\u{301}ко", &open(), Some("ru")).is_empty());
        assert!(hyphen_points_for_language("Silben\u{200d}trennung", &open(), Some("de")).is_empty());
        for tag in ["ca", "sv", "nb", "hr", "cs", "sr", "sa", "ur", "x-none", "zz"] {
            assert!(hyphen_points_for_language("typography", &open(), Some(tag)).is_empty(), "{tag}");
            assert!(hyphen_points_for_language("родина", &open(), Some(tag)).is_empty(), "{tag}");
        }
    }

    /// French, Spanish, Dutch, Danish and Finnish break at their bundled patterns in every build,
    /// with regional tags too, and never leave a single letter on a side.
    #[test]
    fn bundled_languages_break_at_their_own_patterns() {
        for (tags, word, points) in [
            (["fr", "fr-CA"], "typographie", vec![2, 4, 7]),
            (["fr", "FR-fr"], "Hyphénation", vec![2, 5, 7]),
            (["fr", "fr-CH"], "école", vec![]),
            (["es", "es-MX"], "tipografía", vec![2, 4, 7]),
            (["es", "es-ES"], "desarrollo", vec![2, 4, 7]),
            (["nl", "nl-BE"], "boekhandel", vec![4, 7]),
            // An exception word of the Dutch file.
            (["nl", "nl-NL"], "ministersportefeuille", vec![2, 5, 9, 12, 14, 19]),
            (["da", "da-DK"], "arbejde", vec![2, 5]),
            (["da", "DA"], "københavn", vec![2, 5]),
            (["fi", "fi-FI"], "työpöytä", vec![3, 6]),
            // The patterns give a-pu-a and o-me-na.
            (["fi", "fi-FI"], "apua", vec![]),
            (["fi", "fi-FI"], "omena", vec![3]),
        ] {
            for tag in tags {
                assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word}");
            }
        }
        // Letters of the languages that no pattern names, and ones the languages don't use.
        for (tag, word, points) in [
            ("fr", "capharnaüm", vec![2, 6]),
            ("fr", "israëlien", vec![2, 5]),
            ("fr", "haÿssien", vec![4]),
            ("fr", "præsidium", vec![3, 5]),
            ("es", "lingüística", vec![3, 7, 9]),
            ("nl", "áltijd", vec![2]),
            ("nl", "àpropos", vec![4]),
            ("nl", "château", vec![3]),
            ("nl", "níemand", vec![3]),
            ("nl", "vóórkomen", vec![4, 6]),
            ("nl", "dépôthouder", vec![2, 5, 8]),
            ("nl", "búitengewoon", vec![3, 6, 8]),
            ("da", "allé", vec![2]),
            ("fi", "ålandilainen", vec![4, 6, 9]),
        ] {
            assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word}");
        }
        for tag in bundled::TAGS {
            // "İ" lowercases to "i" and a combining dot, so it is not the "i" of the patterns.
            for word in ["Łódzkaliano", "съезд", "typographİe", "typographI\u{307}e", "typo\u{200d}graphy", "", "a", "'", "’’"] {
                assert!(hyphen_points_for_language(word, &open(), Some(tag)).is_empty(), "{tag}: {word}");
            }
        }
    }

    /// Estonian, Lithuanian, Slovak, Slovenian, Greek and Ukrainian break at their bundled patterns,
    /// with regional tags too, and leave the letters their pattern file asks for on each side.
    #[test]
    fn estonian_to_ukrainian_break_at_their_own_patterns() {
        for (tags, word, points) in [
            (["et", "et-EE"], "sõnaraamat", vec![2, 4, 7]),
            (["et", "ET"], "raamatukogu", vec![3, 5, 7]),
            // The patterns give ar-vu-ti; three letters stay after a break.
            (["et", "et-EE"], "arvuti", vec![2]),
            (["lt", "lt-LT"], "vaikas", vec![3]),
            (["lt", "LT"], "žodynas", vec![2, 4]),
            (["sk", "sk-SK"], "Slovensko", vec![3, 6]),
            (["sk", "sk-SK"], "počítač", vec![2, 4]),
            // An exception word of the Slovak file, me-tó-da, with three letters after a break.
            (["sk", "SK"], "metóda", vec![2]),
            // A letter no Slovak pattern names.
            (["sk", "sk-SK"], "stĺpček", vec![4]),
            (["sl", "sl-SI"], "knjižnica", vec![4, 7]),
            (["sl", "SL"], "Ljubljana", vec![3, 7]),
            (["el", "el-GR"], "άνθρωπος", vec![2, 5]),
            (["el", "EL-cy"], "σχολείο", vec![3, 6]),
            (["uk", "uk-UA"], "українська", vec![4, 6]),
            (["uk", "UK"], "словник", vec![4]),
        ] {
            for tag in tags {
                assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word}");
            }
        }
        // A letter the language does not use keeps the word whole.
        for (tag, word) in [("et", "arvutiq"), ("lt", "vaikasx"), ("sk", "počítačq"), ("sl", "knjižnicać"), ("el", "σχολείοq"), ("uk", "словникы")]
        {
            assert!(hyphen_points_for_language(word, &open(), Some(tag)).is_empty(), "{tag}: {word}");
        }
        // Capitals, which Greek writes without accents, stay whole; one capital keeps the points.
        assert!(hyphen_points_for_language("ΑΝΘΡΩΠΟΣ", &open(), Some("el")).is_empty());
        assert_eq!(hyphen_points_for_language("Άνθρωπος", &open(), Some("el")), vec![2, 5]);
        // The paragraph's own limits still apply: σχο-λεί-ο keeps the point with three letters on each side.
        assert_eq!(hyphen_points_for_language("σχολείο", &HyphenationOptions::default(), Some("el")), vec![3]);
    }

    /// A Greek word with a mark of the polytonic spelling breaks at the polytonic patterns, whether its
    /// letters are composed or carry combining marks, and never between a letter and its marks.
    #[test]
    fn polytonic_greek_breaks_at_its_own_patterns() {
        for (word, points) in [
            ("ἄνθρωπος", vec![2, 5]),
            ("Ἄνθρωπος", vec![2, 5]),
            ("ἑλληνικὴ", vec![2, 4, 6]),
            ("σχολεῖο", vec![3, 6]),
            ("ᾠδή", vec![1]),
            ("Πύῤῥος", vec![3]),
            ("ἀϋπνία", vec![1, 2, 5]),
            // Breathings next to the acute of the monotonic spelling.
            ("ἐλευθερία", vec![1, 4, 6, 8]),
            ("ἄνθρωπός", vec![2, 5]),
            // The apostrophe of an elision stays with the vowel after it.
            ("ἀπ’ὅλα", vec![4]),
            // The same elision written with a psili by itself.
            ("ἀπ\u{1fbf}ὅλα", vec![4]),
            // Combining marks, in the canonical order and not.
            ("α\u{313}\u{301}νθρωπος", vec![4, 7]),
            ("σχολει\u{342}ο", vec![3, 7]),
            ("ω\u{313}\u{345}δή", vec![3]),
            ("ω\u{345}\u{313}δή", vec![3]),
            ("α\u{301}\u{313}νθρωπος", vec![4, 7]),
            ("ά\u{313}νθρωπος", vec![3, 6]),
            ("Α\u{301}\u{313}νθρωπος", vec![4, 7]),
            ("τω\u{342}\u{314}δε", vec![4]),
            // Capitals that have no composed character.
            ("Υ\u{313}\u{301}μμες", vec![4]),
            ("Ω\u{342}τα", vec![2]),
            // An iota written beside its vowel, and the same word with it below.
            ("ἀρετῆισι", vec![1, 3, 6]),
            ("ἀρετῇσι", vec![1, 3, 5]),
            ("Ἅιδης", vec![2]),
            ("ἄισματα", vec![2, 5]),
            // The two spellings divide ντ in their own ways.
            ("παντὸς", vec![3]),
            ("πάντων", vec![2]),
            // An acute by itself, also from the Greek Extended block, is monotonic.
            ("άνθρωπος", vec![2, 5]),
            ("\u{1f71}νθρωπος", vec![2, 5]),
        ] {
            for tag in ["el", "el-GR", "EL_cy"] {
                assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word}");
            }
        }
        // The paragraph's own limits still apply.
        assert_eq!(hyphen_points_for_language("ἄνθρωπος", &HyphenationOptions::default(), Some("el")), vec![5]);
        // An acute written before a diaeresis is monotonic too.
        assert_eq!(hyphen_points_for_language("προ\u{390}σταμαι", &open(), Some("el")), vec![3, 4, 7]);
        for word in ["προι\u{301}\u{308}σταμαι", "προι\u{308}\u{301}σταμαι"] {
            assert_eq!(hyphen_points_for_language(word, &open(), Some("el")), vec![3, 6, 9], "{word}");
        }
    }

    /// The paragraph's limits count a letter with its combining marks as one, so a decomposed word
    /// keeps the break points its composed spelling keeps.
    #[test]
    fn paragraph_limits_count_a_letter_with_its_marks_once() {
        let d = HyphenationOptions::default();
        let limits =
            |longer: u32, first: u32, last: u32| HyphenationOptions { words_longer_than: longer, after_first: first, before_last: last, ..d.clone() };
        for (tag, composed, marked, opts) in [
            // Three letters are not longer than five.
            ("el", "ᾠδή", "ω\u{313}\u{345}δη\u{301}", d.clone()),
            // ἄν-θρω-πός leaves two letters before a break or three after it.
            ("el", "ἄνθρωπός", "ἄνθρωπο\u{301}ς", limits(0, 3, 4)),
            ("el", "ἄνθρωπός", "α\u{313}\u{301}νθρωπός", limits(0, 3, 4)),
            // hy-phén has six letters.
            ("fr", "hyphén", "hyphe\u{301}n", limits(6, 1, 1)),
            // чай-ник has six letters, three on each side.
            ("ru", "чайник", "чаи\u{306}ник", limits(6, 1, 1)),
            ("ru", "чайник", "чаи\u{306}ник", limits(0, 4, 1)),
        ] {
            assert!(!hyphen_points_for_language(composed, &open(), Some(tag)).is_empty(), "{tag}: {composed} has break points");
            for word in [composed, marked] {
                assert_eq!(hyphen_points_for_language(word, &opts, Some(tag)), Vec::<usize>::new(), "{tag}: {word}");
            }
        }
        // Points within the limits stay, at the character their letter starts at.
        assert_eq!(hyphen_points_for_language("чаи\u{306}ник", &d, Some("ru")), vec![4]);
        assert_eq!(hyphen_points_for_language("α\u{313}\u{301}νθρωπος", &d, Some("el")), vec![7]);
    }

    /// A polytonic word stays whole with a mark or a letter that no pattern names, a breve and a macron
    /// included, with fewer than two letters, and past the pattern reader's limit.
    #[test]
    fn polytonic_greek_words_that_stay_whole() {
        assert_eq!(hyphen_points_for_language("καλὸς", &open(), Some("el")), vec![2]);
        for word in ["κ\u{1fb0}λὸς", "κα\u{306}λὸς", "κα\u{304}λὸς", "κα\u{323}λὸς", "καλὸςq", "ἀπ’ὅλαq", "", "ὦ", "ω\u{313}\u{342}"]
        {
            assert!(hyphen_points_for_language(word, &open(), Some("el")).is_empty(), "{word}");
        }
        assert!(hyphen_points_for_language(&"ὁδός".repeat(2000), &open(), Some("el")).is_empty());
    }

    /// In a paragraph in polytonic spelling a word with only an acute, or with no mark, breaks at the
    /// polytonic patterns, composed or not, within the paragraph's limits. By itself it breaks at the
    /// monotonic ones.
    #[test]
    fn a_greek_word_breaks_by_the_spelling_of_its_paragraph() {
        for (word, alone, in_polytonic) in [
            ("λέγοντες", vec![2, 4], vec![2, 5]),
            ("λε\u{301}γοντες", vec![3, 5], vec![3, 6]),
            ("πάντων", vec![2], vec![3]),
            ("οντότητα", vec![1, 4, 6], vec![2, 4, 6]),
            ("άνθρωπος", vec![2, 5], vec![2, 5]),
        ] {
            assert_eq!(hyphen_points_for_language(word, &open(), Some("el")), alone, "{word} alone");
            assert_eq!(points_for(word, &open(), Language::PolytonicGreek), in_polytonic, "{word} in polytonic text");
        }
        assert_eq!(points_for("λέγοντες", &HyphenationOptions::default(), Language::PolytonicGreek), vec![5]);
        assert!(points_for("ΛΕΓΟΝΤΕΣ", &open(), Language::PolytonicGreek).is_empty(), "capitals");
    }

    /// Text is in polytonic spelling by one letter that only that spelling has, composed or with its
    /// marks in any order. An acute, a diaeresis, another script and a sign that stands by itself do
    /// not make it so.
    #[test]
    fn one_letter_puts_greek_text_in_polytonic_spelling() {
        for text in ["λέγοντες ἔχοντες", "καλὸς", "λόγῳ", "ε\u{313}\u{301}χω", "ε\u{301}\u{313}χω", "και τοῦ", "ά\u{304}", "\u{1fbc}"]
        {
            assert!(has_polytonic_letter(text), "{text}");
        }
        for text in ["", "λέγοντες έχοντες", "λ\u{1f73}γοντες", "λε\u{301}γοντες", "προΐσταμαι", "père", "αλλ\u{1fbd} εγώ", "α \u{300}"]
        {
            assert!(!has_polytonic_letter(text), "{text}");
        }
    }

    /// `ᾍ`, one character in titlecase, is a capital as its decomposed spelling is: a word in capitals
    /// stays whole, and one that starts with it follows Hyphenate Capitalized Words.
    #[test]
    fn a_greek_capital_with_an_iota_is_a_capital() {
        let lowercase_only = HyphenationOptions { capitalized: false, ..open() };
        for (mixed, capitals, points) in [
            ("\u{1f8d}δης", "\u{1f8d}ΔΗΣ", vec![1]),
            // The same words with combining marks.
            ("Α\u{314}\u{301}\u{345}δης", "Α\u{314}\u{301}\u{345}ΔΗΣ", vec![4]),
        ] {
            assert_eq!(hyphen_points_for_language(mixed, &open(), Some("el")), points, "{mixed}");
            assert!(hyphen_points_for_language(mixed, &lowercase_only, Some("el")).is_empty(), "{mixed}");
            assert!(hyphen_points_for_language(capitals, &open(), Some("el")).is_empty(), "{capitals}");
        }
    }

    /// Latvian, Hungarian, Romanian and Icelandic have no bundled patterns: without a Language pack a
    /// word stays whole, and an exception still marks its break points.
    #[test]
    fn languages_without_bundled_patterns_take_exceptions() {
        for tag in ["lv", "hu", "ro", "is"] {
            assert!(!language_has_patterns(Some(tag)), "{tag}");
            assert!(hyphen_points_for_language("tipografija", &open(), Some(tag)).is_empty(), "{tag}");
        }
        with_exceptions("tipo-grafija", || {
            for tag in ["lv", "hu", "ro", "is"] {
                assert_eq!(hyphen_points_for_language("tipografija", &open(), Some(tag)), vec![4], "{tag}");
            }
        });
    }

    /// French, Greek and Ukrainian patterns read an apostrophe; in the other languages the letters on
    /// each side of one break as words of their own. A decomposed word breaks as its composed spelling.
    #[test]
    fn bundled_languages_take_apostrophes_and_decomposed_letters() {
        for (tag, word, points) in [
            ("fr", "aujourd'hui", vec![2, 6]),
            ("fr", "aujourd’hui", vec![2, 6]),
            ("fr", "l’hyphénation", vec![4, 7, 9]),
            ("fr", "d’une", vec![]),
            // A quotation mark takes no part: `publi-que` would leave a mute syllable by itself.
            ("fr", "publique’", vec![2]),
            ("fr", "'montagnes'", vec![4]),
            ("fr", "hyphe\u{301}nation", vec![2, 6, 8]),
            ("nl", "programma's", vec![3, 7]),
            ("nl", "programma’s", vec![3, 7]),
            ("nl", "'programma", vec![4, 8]),
            ("es", "tipografi\u{301}a", vec![2, 4, 7]),
            // Ukrainian keeps the apostrophe with the letter before it, in each of its three characters.
            ("uk", "бур'ян", vec![4]),
            ("uk", "бур’ян", vec![4]),
            ("uk", "бурʼян", vec![4]),
            ("uk", "здоров’я", vec![3]),
            ("uk", "Украі\u{308}нська", vec![4, 7]),
            ("el", "α\u{301}νθρωπος", vec![3, 6]),
            // A psili by itself is an elision mark in monotonic spelling too.
            ("el", "απ’όλους", vec![4]),
            ("el", "απ\u{1fbf}όλους", vec![4]),
        ] {
            assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word}");
        }
        assert!(!has_polytonic_letter("απ\u{1fbf}όλους"), "a psili by itself makes no paragraph polytonic");
        for word in ["БУР'ЯН", "БУР’ЯН", "БУРʼЯН"] {
            assert!(hyphen_points_for_language(word, &open(), Some("uk")).is_empty(), "all capitals: {word}");
        }
    }

    /// Dutch writes `co-ordinatie` for a broken `coördinatie`: with only a hyphen to add, there is
    /// no break before a letter with a diaeresis, composed or not.
    #[test]
    fn dutch_words_do_not_break_before_a_diaeresis() {
        for (word, points) in
            [("coördinatie", vec![4, 6, 8]), ("coo\u{308}rdinatie", vec![5, 7, 9]), ("patiënten", vec![2, 6]), ("tweeëntwintig", vec![6, 10])]
        {
            assert_eq!(hyphen_points_for_language(word, &open(), Some("nl")), points, "{word}");
        }
    }

    /// The paragraph's limits and the Preferences exceptions apply to the bundled languages.
    #[test]
    fn limits_and_exceptions_apply_in_the_bundled_languages() {
        let d = HyphenationOptions::default();
        assert_eq!(hyphen_points_for_language("typographie", &d, Some("fr")), vec![4, 7]);
        assert_eq!(hyphen_points_for_language("Typographie", &d, Some("fr")), vec![4, 7]);
        assert!(hyphen_points_for_language("TYPOGRAPHIE", &d, Some("fr")).is_empty(), "all capitals");
        assert!(hyphen_points_for_language("typographie", &HyphenationOptions { words_longer_than: 11, ..d.clone() }, Some("fr")).is_empty());
        assert_eq!(hyphen_points_for_language("l’Argentine", &d, Some("fr")), vec![4, 7]);
        assert!(hyphen_points_for_language("L’ARGENTINE", &d, Some("fr")).is_empty(), "all capitals");
        let lowercase_only = HyphenationOptions { capitalized: false, ..d.clone() };
        for word in ["Typographie", "l’Argentine", "'Typographie'"] {
            assert!(hyphen_points_for_language(word, &lowercase_only, Some("fr")).is_empty(), "{word}");
        }
        assert_eq!(hyphen_points_for_language("l’argentine", &lowercase_only, Some("fr")), vec![4, 7]);
        with_exceptions("typographie, desar-rollo", || {
            assert!(hyphen_points_for_language("typographie", &d, Some("fr")).is_empty());
            assert_eq!(hyphen_points_for_language("desarrollo", &d, Some("es")), vec![5]);
        });
        // An exception's points stay where the letter limits and the capitals rule allow none.
        with_exceptions("t-ypographie", || {
            assert_eq!(hyphen_points_for_language("TYPOGRAPHIE", &d, Some("fr")), vec![1]);
        });
        // Quotation marks around a word count toward no limit and don't hide an exception.
        assert_eq!(hyphen_points_for_language("'typographie'", &d, Some("fr")), vec![5, 8]);
        assert!(hyphen_points_for_language("’typographie’", &HyphenationOptions { words_longer_than: 11, ..d.clone() }, Some("fr")).is_empty());
        assert_eq!(hyphen_points_for_language("'typography'", &d, Some("en-US")), vec![5, 8]);
        with_exceptions("desar-rollo", || {
            assert_eq!(hyphen_points_for_language("'desarrollo'", &d, Some("es")), vec![6]);
        });
        // Nor does an elided article: an exception and an acronym keep their own rule after one.
        with_exceptions("argentine, typo-graphie", || {
            assert!(hyphen_points_for_language("l’argentine", &d, Some("fr")).is_empty());
            assert_eq!(hyphen_points_for_language("l’Typographie", &d, Some("fr")), vec![6]);
        });
        // A point an exception marks between a letter and its combining accent is dropped.
        with_exceptions("hyphe-\u{301}-nation", || {
            for tag in bundled::TAGS {
                assert_eq!(hyphen_points_for_language("hyphe\u{301}nation", &d, Some(tag)), vec![6], "{tag}");
                assert_eq!(hyphen_points_for_language("l’hyphe\u{301}nation", &d, Some(tag)), vec![8], "{tag}");
            }
        });
        assert!(hyphen_points_for_language("l’UNICEF", &d, Some("fr")).is_empty());
        assert!(hyphen_points_for_language("d'INTERPOL", &d, Some("fr")).is_empty());
        // A word past the pattern reader's limit stays whole.
        assert!(hyphen_points_for_language(&"ti".repeat(5000), &d, Some("es")).is_empty());
    }

    /// A decomposed word breaks as its composed spelling does, at the matching characters, and a
    /// decomposed all-capitals word stays whole as the composed one does.
    #[test]
    fn decomposed_words_break_as_composed_ones() {
        for tag in ["ru", "bg"] {
            let composed = hyphen_points_for_language("чайник", &open(), Some(tag));
            assert!(!composed.is_empty(), "{tag}");
            // `и` + U+0306 is `й`: points after it move one character on.
            let shifted: Vec<usize> = composed.iter().map(|&p| if p >= 3 { p + 1 } else { p }).collect();
            assert_eq!(hyphen_points_for_language("чаи\u{306}ник", &open(), Some(tag)), shifted, "{tag}");
        }
        assert!(hyphen_points_for_language("ÖĞRENCİ", &open(), Some("tr")).is_empty());
        assert!(hyphen_points_for_language("O\u{308}ĞRENCİ", &open(), Some("tr")).is_empty(), "decomposed capitals");
        assert_eq!(hyphen_points_for_language("o\u{308}ğrenci", &open(), Some("tr")), vec![3, 6]);
    }

    /// The paragraph's limits and the Preferences exceptions apply to the new languages as they
    /// do to English.
    #[test]
    fn limits_and_exceptions_apply_in_the_rule_languages() {
        let d = HyphenationOptions::default();
        // 3 letters each side by default: "ро-ди-на" keeps neither point, "сес-тра" keeps its one.
        assert!(hyphen_points_for_language("родина", &d, Some("ru")).is_empty());
        assert_eq!(hyphen_points_for_language("сестра", &d, Some("ru")), vec![3]);
        assert!(hyphen_points_for_language("сестра", &HyphenationOptions { words_longer_than: 6, ..d.clone() }, Some("ru")).is_empty());
        assert!(hyphen_points_for_language("Сестра", &HyphenationOptions { capitalized: false, ..d.clone() }, Some("ru")).is_empty());
        assert!(hyphen_points_for_language("СЕСТРА", &d, Some("ru")).is_empty(), "all capitals");
        assert!(hyphen_points_for_language("", &open(), Some("ru")).is_empty());
        assert!(hyphen_points_for_language("я", &open(), Some("ru")).is_empty());
        with_exceptions("родина, kar-deş", || {
            assert!(hyphen_points_for_language("родина", &open(), Some("ru")).is_empty());
            assert_eq!(hyphen_points_for_language("kardeş", &d, Some("tr")), vec![3], "marked points ignore the limits");
        });
        with_exceptions("ро-дина", || {
            assert_eq!(hyphen_points_for_language("родина", &open(), Some("ru")), vec![2]);
        });
    }

    fn with_exceptions(source: &str, f: impl FnOnce()) {
        with_hyphenation_exceptions_for_test(source, f);
    }

    /// Languages with break points accept regional tags; unknown languages have no patterns.
    #[test]
    fn supported_languages_have_break_points() {
        for l in [None, Some("en-US"), Some("en-GB"), Some("EN-gb"), Some("en")] {
            assert!(language_has_patterns(l), "{l:?}");
        }
        for l in [Some("ca"), Some("sv"), Some("hr"), Some("cs"), Some("nb"), Some("fil"), Some("eng"), Some("x-unknown"), Some(""), Some("é")] {
            assert!(!language_has_patterns(l), "{l:?}");
        }
        for l in ["bg", "tr", "ru", "BG-bg", "tr-CY", "ru-RU", "FR-ca", "es-419"] {
            assert!(language_has_patterns(Some(l)), "{l}");
        }
        for l in bundled::TAGS {
            assert!(language_has_patterns(Some(l)), "{l}");
        }
        for (l, embedded) in [("de", Patterns::de()), ("pl", Patterns::pl()), ("pt", Patterns::pt()), ("it", Patterns::it())] {
            assert_eq!(language_has_patterns(Some(l)), !embedded.is_empty(), "{l}");
        }
        for tag in indic::TAGS {
            assert!(language_has_patterns(Some(tag)));
            assert!(language_has_patterns(Some(&format!("{}-IN", tag.to_uppercase()))));
        }
    }

    /// Every bundled language preserves vowel-sign syllables and applies length/margin limits.
    #[test]
    fn indic_patterns_preserve_syllables_and_respect_options() {
        let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
        for (tag, syllable) in [
            ("hi", "कि"),
            ("mr", "कि"),
            ("gu", "કિ"),
            ("bn", "কি"),
            ("pa", "ਕਿ"),
            ("ta", "கி"),
            ("te", "కి"),
            ("kn", "ಕಿ"),
            ("ml", "കി"),
            ("or", "କି"),
            ("as", "কি"),
        ] {
            let word = syllable.repeat(4);
            let points = hyphen_points_for_language(&word, &opts, Some(tag));
            assert_eq!(points, vec![2, 4, 6], "{tag}: {word}");
            assert_eq!(hyphen_points_for_language(&word, &opts, Some(&format!("{}-IN", tag.to_uppercase()))), points);
            let longer = HyphenationOptions { words_longer_than: 8, ..opts.clone() };
            assert!(hyphen_points_for_language(&word, &longer, Some(tag)).is_empty());
            let margins = HyphenationOptions { after_first: 3, before_last: 3, ..opts.clone() };
            assert_eq!(hyphen_points_for_language(&word, &margins, Some(tag)), vec![4]);
            assert!(hyphen_points_for_language(&word, &opts, Some("zz")).is_empty());
        }
    }

    /// Automatic points and explicit exceptions cannot split a conjunct or attached mark.
    #[test]
    fn indic_conjuncts_marks_joiners_and_exceptions_stay_whole() {
        use unicode_segmentation::UnicodeSegmentation;
        let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
        for (tag, conjunct) in [
            ("hi", "क्षि"),
            ("mr", "क्षि"),
            ("gu", "ક્ષિ"),
            ("bn", "ক্ষি"),
            ("pa", "ਕ੍ਕਿ"),
            ("ta", "க்கி"),
            ("te", "క్షి"),
            ("kn", "ಕ್ಷಿ"),
            ("ml", "ക്ഷി"),
            ("or", "କ୍ଷି"),
            ("as", "ক্ষি"),
        ] {
            let points = hyphen_points_for_language(&conjunct.repeat(3), &opts, Some(tag));
            if tag == "ta" {
                // Tamil patterns permit breaks after pulli, and prohibit the other boundaries
                // in this synthetic word. The conservative conjunct guard drops those breaks.
                assert!(points.is_empty(), "{tag}: {conjunct}: {points:?}");
            } else {
                assert_eq!(points, vec![4, 8], "{tag}: {conjunct}");
            }
        }
        for word in ["अक्षरअक्षर", "क्\u{200d}षक्\u{200d}ष", "क्\u{200c}षक्\u{200c}ष", "किंकिंकिं", "क़िक़िक़ि", "কিকিকি", "किकि123कि"]
        {
            let points = hyphen_points_for_language(word, &opts, Some("hi"));
            let boundaries: Vec<_> = word.grapheme_indices(true).map(|(b, _)| word[..b].chars().count()).collect();
            assert!(points.iter().all(|p| boundaries.contains(p)), "{word}: {points:?}");
        }
        with_exceptions("क-ि-क्-ष-क-ि", || {
            assert_eq!(hyphen_points_for_language("किक्षकि", &opts, Some("hi")), vec![2, 5]);
        });
        with_exceptions("किकिकिकि", || {
            assert!(hyphen_points_for_language("किकिकिकि", &opts, Some("hi")).is_empty());
        });
    }

    /// Every language takes break points from an installed pack's patterns but English, the
    /// languages with patterns bundled here and the others that break between aksharas. Before the
    /// index is read, only four languages' packs are known to have patterns.
    #[test]
    fn a_language_without_bundled_patterns_or_akshara_rules_reads_a_packs_patterns() {
        for tag in ["de", "de-CH", "PL-pl", "pt", "pt-PT", "pt_BR", "it"] {
            assert!(language_reads_pack_patterns(Some(tag)), "{tag}");
            assert!(language_pack_has_patterns(Some(tag)), "{tag}");
        }
        for tag in ["bg", "tr-TR", "ru", "sv", "ca-ES", "sr-Latn", "is", "lv", "hu-HU", "ro", "ar", "ks", "sa-Latn"] {
            assert!(language_reads_pack_patterns(Some(tag)), "{tag}");
            assert!(!language_pack_has_patterns(Some(tag)), "{tag}");
        }
        for tag in [None, Some("en-US"), Some("en_GB"), Some("hi"), Some("bn-IN"), Some("x-none"), Some("")] {
            assert!(!language_reads_pack_patterns(tag), "{tag:?}");
            assert!(!language_pack_has_patterns(tag), "{tag:?}");
        }
        // The languages broken between aksharas when written in Devanagari.
        for tag in ["sa", "ne", "kok", "mai", "bho", "ks-Deva"] {
            assert!(!language_reads_pack_patterns(Some(tag)), "{tag}");
            assert!(!language_pack_has_patterns(Some(tag)), "{tag}");
        }
        for tag in bundled::TAGS {
            assert!(!language_reads_pack_patterns(Some(tag)), "{tag}");
        }
    }

    /// A tag's subtags may be separated by `_` too.
    #[test]
    fn a_tag_with_underscores_selects_its_language() {
        assert_eq!(hyphen_points_for_language("kardeş", &open(), Some("tr_TR")), vec![3]);
        assert_eq!(hyphen_points_for_language("किकिकिकि", &open(), Some("hi_IN")), vec![2, 4, 6]);
        assert_eq!(hyphen_points_for_language("typography", &HyphenationOptions::default(), Some("en_US")), vec![4, 7]);
    }

    /// A word in capitals stays whole with an apostrophe in it, as it does without one.
    #[test]
    fn capitals_with_an_apostrophe_stay_whole() {
        for word in ["ANKARA'DAN", "ANKARA’DAN"] {
            assert!(hyphen_points_for_language(word, &open(), Some("tr")).is_empty(), "{word}");
        }
        assert_eq!(hyphen_points_for_language("Ankara’dan", &open(), Some("tr")), vec![2, 4]);
    }

    /// Sanskrit, Nepali, Konkani, Maithili, Bhojpuri and Kashmiri, written in Devanagari, break
    /// between aksharas with no pack, in any region.
    #[test]
    fn devanagari_languages_without_patterns_break_between_aksharas() {
        for (tags, word, points) in [
            (["sa", "SA-IN"], "धर्मक्षेत्रे", vec![1, 4, 8]),
            // The last letter has no vowel, so it stays with the syllable before it.
            (["sa", "sa-Deva"], "संस्कृतम्", vec![2, 6]),
            (["ne", "ne_NP"], "नेपाली", vec![2, 4]),
            // Vowels written as letters of their own.
            (["ne", "ne-IN"], "आउनु", vec![1, 2]),
            (["kok", "kok-IN"], "कोंकणी", vec![3, 4]),
            (["mai", "mai-IN"], "मैथिली", vec![2, 4]),
            (["bho", "bho-IN"], "भोजपुरी", vec![2, 3, 5]),
            (["ks-Deva", "ks-Deva-IN"], "कॉशुर", vec![2, 4]),
        ] {
            for tag in tags {
                assert!(language_has_patterns(Some(tag)), "{tag}");
                assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word}");
            }
        }
        // Three-letter codes of languages whose bundled patterns only the two-letter code selects.
        for tag in ["hin", "hin-IN", "hin-Deva-IN", "hin-IN-u-nu-latn", "guj-IN", "mar-IN"] {
            assert!(language_has_patterns(Some(tag)), "{tag}");
            assert!(!language_reads_pack_patterns(Some(tag)), "{tag}");
        }
        for tag in ["hin-Latn", "guj-Latn-IN"] {
            assert!(!language_has_patterns(Some(tag)), "{tag}");
            assert!(language_reads_pack_patterns(Some(tag)), "{tag}");
        }
        assert_eq!(hyphen_points_for_language("किकिकिकि", &open(), Some("hin-IN")), vec![2, 4, 6]);
    }

    /// No break falls inside an akshara or next to a joiner, and a word with a letter of another
    /// script stays whole.
    #[test]
    fn aksharas_and_words_of_other_scripts_stay_whole() {
        for (word, points) in [
            // A conjunct as it is, with a non-joiner and with a joiner.
            ("क्षकि", vec![3]),
            ("क्\u{200c}षकि", vec![4]),
            ("क्\u{200d}षकि", vec![4]),
            // The same non-joiner after a consonant that closes a syllable: it takes no break before it.
            ("श्रीमान्\u{200c}को", vec![4]),
            // At the end of the word it stays with the syllable before it, which keeps its break.
            ("श्रीमान्\u{200c}", vec![4]),
            // In a conjunct of three, with a nukta and a joiner.
            ("किक\u{93c}्\u{200d}त्\u{200c}रकि", vec![10]),
            // A non-joiner between two aksharas.
            ("कि\u{200c}किकि", vec![5]),
            // A stored nukta, and the letters that hold one.
            ("क\u{93c}िक\u{93c}ि", vec![3]),
            ("\u{958}ि\u{958}ि", vec![2]),
            // The letters on each side of an apostrophe break by themselves.
            ("किकि’किकि", vec![2, 7]),
            ("वाक्", vec![]),
            ("", vec![]),
            ("क", vec![]),
        ] {
            for tag in ["sa", "ne", "kok"] {
                assert_eq!(hyphen_points_for_language(word, &open(), Some(tag)), points, "{tag}: {word:?}");
            }
        }
        // The virama of another script, in a language that only its three-letter code brings here.
        assert_eq!(hyphen_points_for_language("উদ্\u{200c}যাপন", &open(), Some("ben")), vec![6, 7]);
        for word in ["typography", "किकिकिabc", "कিকিকি", "ॐकिकिकि", "родина"] {
            for tag in ["sa", "ne", "kok", "mai", "bho", "ks-Deva"] {
                assert!(hyphen_points_for_language(word, &open(), Some(tag)).is_empty(), "{tag}: {word}");
            }
        }
        // Another script in the tag, and Kashmiri with none, which is written in Arabic letters.
        for tag in ["sa-Latn", "kok-Latn", "ne-Latn", "hin-Latn", "guj-Latn-IN", "ks", "ks-Arab"] {
            assert!(!language_has_patterns(Some(tag)), "{tag}");
            for word in ["किकिकिकि", "typography"] {
                assert!(hyphen_points_for_language(word, &open(), Some(tag)).is_empty(), "{tag}: {word}");
            }
        }
    }

    /// The paragraph's limits and the Preferences exceptions apply between aksharas.
    #[test]
    fn limits_and_exceptions_apply_between_aksharas() {
        let d = HyphenationOptions::default();
        let word = "धर्मक्षेत्रे";
        assert_eq!(hyphen_points_for_language(word, &d, Some("sa")), vec![4, 8]);
        assert!(hyphen_points_for_language(word, &HyphenationOptions { words_longer_than: 12, ..d.clone() }, Some("sa")).is_empty());
        assert_eq!(hyphen_points_for_language(word, &HyphenationOptions { after_first: 5, ..d.clone() }, Some("sa")), vec![8]);
        assert_eq!(hyphen_points_for_language(word, &HyphenationOptions { before_last: 5, ..d.clone() }, Some("sa")), vec![4]);
        assert!(hyphen_points_for_language("नेपाली", &d, Some("ne")).is_empty(), "two letters on a side");
        with_exceptions("धर्म-क्षेत्रे, नेपाली", || {
            assert_eq!(hyphen_points_for_language(word, &d, Some("sa")), vec![4]);
            assert!(hyphen_points_for_language("नेपाली", &open(), Some("ne")).is_empty());
        });
        // Points marked after a virama and before a vowel sign.
        with_exceptions("धर्-मक्षेत्रे, न-ेपाली", || {
            assert!(hyphen_points_for_language(word, &d, Some("sa")).is_empty());
            assert!(hyphen_points_for_language("नेपाली", &open(), Some("ne")).is_empty());
        });
    }

    /// A pack changes where type breaks in every language but English and those with patterns
    /// bundled here.
    #[test]
    fn a_pack_changes_the_breaks_of_languages_without_bundled_patterns() {
        for tag in ["de", "tr", "sv", "ks", "sa", "ne-NP", "kok", "ks-Deva"] {
            assert!(language_breaks_change_with_a_pack(Some(tag)), "{tag}");
        }
        for tag in [None, Some("en-GB"), Some("hi"), Some("mr-IN"), Some("fr"), Some("x-none"), Some("")] {
            assert!(!language_breaks_change_with_a_pack(tag), "{tag:?}");
        }
    }

    /// #394: a language without break points leaves words whole, but the Exceptions list is the
    /// user's own and applies in every language.
    #[test]
    fn a_language_without_break_points_keeps_only_the_exceptions() {
        let opts = HyphenationOptions::default();
        assert_eq!(hyphen_points_in("typography", &opts, true), vec![4, 7]);
        assert!(hyphen_points_in("typography", &opts, false).is_empty());
        with_exceptions("ty-pog-ra-phy, happen", || {
            assert_eq!(hyphen_points_in("typography", &opts, false), vec![2, 5, 7]);
            assert!(hyphen_points_in("happen", &opts, false).is_empty());
        });
    }

    /// #394 Preferences › Hyphenation › Exceptions contract (parse + override).
    #[test]
    fn hyphenation_exceptions_override_the_pattern() {
        let pattern = hyphen_points("typography");
        assert_eq!(pattern, vec![4, 7], "pattern: typo-gra-phy");

        // Bare word: never break (case-insensitive).
        with_exceptions("typography", || {
            assert!(hyphen_points("typography").is_empty());
            assert!(hyphen_points("Typography").is_empty(), "case-insensitive");
        });

        // Hyphens mark the only allowed breaks (stricter than the pattern).
        with_exceptions("typo-graphy", || {
            assert_eq!(hyphen_points("typography"), vec![4], "only the marked break");
            assert_eq!(hyphenate_word("typography"), "typo-graphy");
        });

        // Comma-separated list; empty / whitespace entries ignored.
        with_exceptions("  , typography , hap-pen ,  ", || {
            assert!(hyphen_points("typography").is_empty());
            assert_eq!(hyphen_points("happen"), vec![3]);
            assert!(!hyphen_points("hyphenation").is_empty(), "unlisted words still use the pattern");
        });

        assert_eq!(hyphen_points("typography"), pattern, "override cleared");
    }

    /// Exception break points are char indices into the word itself, even when lowercasing
    /// changes the char count ('İ' lowercases to 'i' + U+0307).
    #[test]
    fn exception_points_index_the_original_word() {
        with_exceptions("İs-tan-bul", || {
            assert_eq!(hyphen_points("İstanbul"), vec![2, 5]);
            assert_eq!(hyphenate_word("İstanbul"), "İs-tan-bul");
            assert_eq!(hyphenate_word("İSTANBUL"), "İS-TAN-BUL");
        });
    }

    /// An exception applies to its word in either Unicode spelling, with its marks at the same
    /// letters: qa as U+0958, which normalization always writes as two characters, or as ka and a
    /// nukta, and é as one character or as e and U+0301.
    #[test]
    fn exceptions_match_every_unicode_spelling_of_a_word() {
        let (one, two) = ("\u{958}ि\u{958}ि\u{958}ि", "क\u{93c}िक\u{93c}िक\u{93c}ि");
        for listed in ["\u{958}ि\u{958}ि-\u{958}ि", "क\u{93c}िक\u{93c}ि-क\u{93c}ि"] {
            with_exceptions(listed, || {
                for tag in ["sa", "hi"] {
                    assert_eq!(hyphen_points_for_language(one, &open(), Some(tag)), vec![4], "{tag}: {listed}");
                    assert_eq!(hyphen_points_for_language(two, &open(), Some(tag)), vec![6], "{tag}: {listed}");
                }
            });
        }
        for listed in ["ré-sumé", "re\u{301}-sume\u{301}"] {
            with_exceptions(listed, || {
                assert_eq!(hyphen_points("Résumé"), vec![2], "{listed}");
                assert_eq!(hyphen_points("Re\u{301}sume\u{301}"), vec![3], "{listed}");
            });
        }
        // A point marked between a letter and its accent is dropped, also where only one of the accents is composed.
        with_exceptions("re-\u{301}sumé", || {
            for word in ["résumé", "re\u{301}sumé", "re\u{301}sume\u{301}"] {
                assert!(hyphen_points(word).is_empty(), "{word:?}");
            }
        });
        // Without a mark the word never breaks, whatever the order of the marks on a letter.
        with_exceptions("typogr\u{1ea1}\u{308}phy", || {
            assert!(hyphen_points("typogra\u{308}\u{323}phy").is_empty());
        });
    }

    /// The default Hyphenation options are the limits of [`hyphen_points`]: words of 6 letters or
    /// more, 3 letters on each side of the hyphen.
    #[test]
    fn default_hyphenation_options_keep_the_default_limits() {
        let d = HyphenationOptions::default();
        assert_eq!((d.words_longer_than as usize + 1, d.after_first as usize, d.before_last as usize), (MIN_WORD, MIN_BEFORE, MIN_AFTER));
        for w in ["typography", "happen", "hyphenation", "language", "aromatic", "Language", "short"] {
            assert_eq!(hyphen_points_with(w, &d), hyphen_points(w), "{w}");
        }
    }

    /// Paragraph panel menu › Hyphenation…: Words Longer Than, After First, Before Last and
    /// Hyphenate Capitalized Words limit where a word breaks.
    #[test]
    fn hyphenation_options_limit_the_points() {
        let opts = |f: &dyn Fn(&mut HyphenationOptions)| {
            let mut o = HyphenationOptions::default();
            f(&mut o);
            o
        };
        // An 8-letter word breaks by default, and not when only longer words may.
        assert_eq!(hyphen_points("language"), vec![3]);
        assert!(hyphen_points_with("language", &opts(&|o| o.words_longer_than = 10)).is_empty());
        assert!(hyphen_points_with("language", &opts(&|o| o.words_longer_than = 8)).is_empty());
        assert_eq!(hyphen_points_with("language", &opts(&|o| o.words_longer_than = 7)), vec![3]);
        // After First and Before Last: "aro-ma-tic" by default, nothing with 4 and 4, "a-ro-ma-tic" with 1 and 1.
        assert_eq!(hyphen_points("aromatic"), vec![3, 5]);
        assert!(hyphen_points_with("aromatic", &opts(&|o| (o.after_first, o.before_last) = (4, 4))).is_empty());
        assert_eq!(hyphen_points_with("aromatic", &opts(&|o| (o.after_first, o.before_last) = (1, 1))), vec![1, 3, 5]);
        // 0 letters on either side still leaves the hyphen inside the word.
        assert_eq!(hyphen_points_with("aromatic", &opts(&|o| (o.after_first, o.before_last) = (0, 0))), vec![1, 3, 5]);
        // Capitalized words.
        assert_eq!(hyphen_points("Language"), vec![3]);
        assert!(hyphen_points_with("Language", &opts(&|o| o.capitalized = false)).is_empty());
        assert_eq!(hyphen_points_with("language", &opts(&|o| o.capitalized = false)), vec![3]);
    }

    /// Process-wide store used by `prefs.set` / restore. Each change makes envelopes measure type
    /// again, and caches of layouts lay type out again. The guard holds back other tests' changes
    /// until the last assertion.
    #[test]
    fn set_hyphenation_exceptions_round_trips_the_source_string() {
        let _steady = crate::test_fonts::steady_fonts(&crate::FontDb::with_font_dirs(vec![]));
        let inputs = crate::layout_inputs();
        set_hyphenation_exceptions("typography, hap-pen");
        assert_eq!(hyphenation_exceptions(), "typography, hap-pen");
        let changed = crate::layout_inputs();
        assert_ne!(changed, inputs, "the layout inputs change with the exceptions");
        set_hyphenation_exceptions("");
        assert!(hyphenation_exceptions().is_empty());
        assert_ne!(crate::layout_inputs(), changed, "and again when they are cleared");
    }
}
