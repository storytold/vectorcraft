//! Break points from craft-proof, for every language but English and those [`super::indic`] and
//! [`super::bundled`] have patterns for. The break points of an installed Language pack come first.
//! Seven languages also have rules or patterns of their own: German, Polish, Portuguese and Italian
//! (hyph-utf8's TeX patterns, embedded only when craft-proof is built with `CRAFT_I18N_DIR`),
//! Bulgarian and Turkish (syllable rules) and Russian (word-division rules). craft-proof hyphenates
//! any other word as English; those points are dropped here, so a word outside its language's
//! script, or one that neither a pack nor these rules cover, stays whole.
//!
//! Sanskrit, Nepali, Konkani, Maithili, Bhojpuri and Kashmiri, written in Devanagari, break between
//! orthographic syllables (aksharas) by craft-proof's rules ([`craft_proof::indic`]). There a pack
//! gives only its exception words, not its patterns. craft-proof loads no pattern file without a
//! pattern in it, so a file of exception words alone changes nothing.
//!
//! craft-proof keeps the patterns of a pack in memory until the installed packs change. It reads no
//! pattern file over 64 MB, and a pack's patterns give no break points for a word of more than 4,096
//! characters. The Bulgarian, Turkish and Russian rules, and those for aksharas, break such a word.

use craft_proof::PackLocale;
use craft_proof::hyphen::{Patterns, ProofLang, Source, installed_run_breaks, word_breaks_in};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::canonical_combining_class;
use unicode_script::{Script, UnicodeScript};
use vectorcraft_doc::setup::{default_script, script_index};

/// `lang`, the language craft-proof reads `tag` as, with the region and script that craft-proof
/// leaves out of Turkish, Bulgarian, Russian, Polish, Italian and the other languages it has a name
/// of its own for: `tr-CY` reads the pack for `tr-cy` before the one for `tr`. Hindi and Gujarati,
/// here only for the tags `hin` and `guj`, stay themselves in any region, as the same rules break
/// them, but not in another script (`hin-Latn`).
pub(super) fn regional(lang: ProofLang, tag: &str) -> ProofLang {
    let code = lang.code();
    let Some(rest) = tag.find(['-', '_']).and_then(|at| tag.get(at..)) else { return lang };
    // A subtag of one letter starts an extension, which holds no script: `-u-nu-latn` names digits.
    let mut subtags = rest.split(['-', '_']).take_while(|part| part.len() != 1);
    let script = subtags.find(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()));
    let own_script = match lang {
        ProofLang::Hi => script.is_none_or(|s| s.eq_ignore_ascii_case("deva")),
        ProofLang::Gu => script.is_none_or(|s| s.eq_ignore_ascii_case("gujr")),
        _ => false,
    };
    if code.is_empty() || own_script {
        return lang;
    }
    match PackLocale::new(&format!("{code}{rest}")) {
        Some(locale) if locale.as_str() != code => ProofLang::Pack(locale),
        _ => lang,
    }
}

/// The language whose rules or patterns `lang` shares: Turkish for the Turkish of Cyprus, German
/// for Swiss German ([`regional`]). Any other language is itself.
fn family(lang: ProofLang) -> ProofLang {
    let ProofLang::Pack(locale) = lang else { return lang };
    match ProofLang::from_tag(Some(locale.primary())) {
        ProofLang::Pack(_) | ProofLang::Other => lang,
        family => family,
    }
}

/// The language whose pack is read after `lang`'s own: its [`family`], or `lang` without its region
/// and what follows it (`sv` for `sv-FI` and `sv-FI-fonipa`, `sr-Latn` for `sr-Latn-RS`). `None` when
/// it has neither.
fn without_region(lang: ProofLang) -> Option<ProofLang> {
    let family = family(lang);
    if family != lang {
        return Some(family);
    }
    let ProofLang::Pack(locale) = lang else { return None };
    let tag = locale.as_str();
    let is_region = |part: &str| match part.len() {
        2 => part.bytes().all(|b| b.is_ascii_alphabetic()),
        3 => part.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    };
    let mut end = tag.find('-')?;
    for part in tag.split('-').skip(1) {
        if is_region(part) {
            return PackLocale::new(tag.get(..end)?).map(ProofLang::Pack);
        }
        // A subtag of one letter starts an extension, which holds no region.
        if part.len() == 1 {
            return None;
        }
        end += 1 + part.len();
    }
    None
}

/// `lang` without its script, when that is the one the language is written in by default
/// ([`default_script`]), so that its packs without a script serve it too: `sa` for `sa-Deva`, `sa-IN`
/// for `sa-Deva-IN`, `sr` for `sr-Cyrl` and `kok-gom` for `kok-gom-Deva`. `None` for another script
/// (`ks-Deva`, as `ks` is Arabic letters) and a tag without one.
fn without_default_script(lang: ProofLang) -> Option<ProofLang> {
    let ProofLang::Pack(locale) = lang else { return None };
    let primary = locale.primary();
    let mut subtags: Vec<&str> = locale.as_str().split('-').collect();
    let at = script_index(&subtags)?;
    if subtags.get(at).copied() != default_script(primary) {
        return None;
    }
    subtags.remove(at);
    PackLocale::new(&subtags.join("-")).map(ProofLang::Pack)
}

/// The languages whose packs are read after `lang`'s own, in order: without the region, without the
/// script when it is the language's default, and without both.
fn fallbacks(lang: ProofLang) -> impl Iterator<Item = ProofLang> {
    let bare = without_default_script(lang);
    [without_region(lang), bare, bare.and_then(without_region)].into_iter().flatten()
}

/// The pattern file of a pattern language, `None` for any other language.
fn patterns(lang: ProofLang) -> Option<&'static Patterns> {
    match family(lang) {
        ProofLang::De => Some(Patterns::de()),
        ProofLang::Pl => Some(Patterns::pl()),
        ProofLang::Pt => Some(Patterns::pt()),
        ProofLang::It => Some(Patterns::it()),
        _ => None,
    }
}

/// Whether the language has break points in this build without a Language pack: the rule languages
/// and those broken between aksharas always, the pattern languages when their patterns are embedded.
pub(super) fn available(lang: ProofLang) -> bool {
    matches!(family(lang), ProofLang::Bg | ProofLang::Tr | ProofLang::Ru)
        || craft_proof::indic::Script::of(lang).is_some()
        || patterns(lang).is_some_and(|p| !p.is_empty())
}

/// Whether the language is one of the four that hyph-utf8 patterns hyphenate, which are known to be
/// in its Language pack before the pack index is read.
pub(super) fn is_pattern_language(lang: ProofLang) -> bool {
    patterns(lang).is_some()
}

/// Whether [`points`] takes break points from the patterns of an installed Language pack. In the
/// languages it breaks between aksharas, such as Sanskrit, Nepali and Konkani, craft-proof reads
/// only a pack's exception words.
pub(super) fn reads_pack_patterns(lang: ProofLang) -> bool {
    craft_proof::indic::Script::of(lang).is_none()
}

/// A Latin letter or a combining mark.
fn latin(c: char) -> bool {
    matches!(c.script(), Script::Latin | Script::Inherited) && c != '\u{200c}' && c != '\u{200d}'
}

/// A Cyrillic letter, as craft-proof's Russian rules read them.
fn cyrillic(c: char) -> bool {
    matches!(c, '\u{0400}'..='\u{052F}') && c.is_alphabetic()
}

/// Whether the letters of `word` are of the language's script, and the sources of points that come
/// from the language's own rules or patterns. A language that only a pack hyphenates has no such
/// source, and the pack's patterns name its letters. A Cyrillic word is checked composed, as
/// craft-proof hyphenates it: `и` + U+0306 is `й`, while a stress mark, which composes with
/// nothing, is not a letter. The zero-width joiner and non-joiner are letters of a language broken
/// between aksharas.
fn fits(lang: ProofLang, word: &str) -> Option<&'static [Source]> {
    let all_latin = || word.chars().all(|c| latin(c) || super::is_apostrophe(c));
    let all_cyrillic = || word.nfc().all(|c| cyrillic(c) || super::is_apostrophe(c));
    let (fits, own): (bool, &'static [Source]) = match family(lang) {
        ProofLang::De | ProofLang::Pl | ProofLang::Pt | ProofLang::It => (all_latin(), &[Source::Patterns, Source::Dictionary]),
        ProofLang::Tr => (all_latin(), &[Source::Rules]),
        ProofLang::Bg => (all_cyrillic(), &[Source::Rules]),
        ProofLang::Ru => (all_cyrillic(), &[Source::Heuristic]),
        _ => match craft_proof::indic::Script::of(lang) {
            Some(script) => (word.chars().all(|c| script.is_letter(c) || super::is_apostrophe(c)), &[Source::Rules]),
            None => (true, &[]),
        },
    };
    fits.then_some(own)
}

/// Character-index candidates for one language, before the paragraph's limits; empty when the
/// word isn't in the language's script, or when neither an installed pack nor the language's own
/// rules give it any. The letters on each side of an apostrophe hyphenate by themselves. Letters
/// that the patterns of a pack don't cover are left to the packs of the [`fallbacks`], and then to the
/// language's own rules. So are, in a language broken between aksharas, the words that are no
/// exception word of a pack.
pub(super) fn points(word: &str, lang: ProofLang) -> Vec<usize> {
    let Some(own) = fits(lang, word) else { return vec![] };
    let mut out = vec![];
    let mut start = 0;
    for part in word.split(super::is_apostrophe) {
        let of_packs = pack_points(part, lang).or_else(|| fallbacks(lang).find_map(|next| pack_points(part, next)));
        let points = of_packs.unwrap_or_else(|| own_points(part, family(lang), own));
        out.extend(points.into_iter().map(|p| start + p));
        start += part.chars().count() + 1;
    }
    out
}

/// The break points that the installed pack for `lang` gives `part`, `None` when it doesn't know the
/// word. [`installed_run_breaks`] looks a word up composed, so it finds no exception word written with
/// a letter that Unicode decomposes (U+0958 to U+095F). In a language broken between aksharas, such a
/// word is looked up as it is written. A word of another script is not: craft-proof would look it up
/// in its English dictionary.
fn pack_points(part: &str, lang: ProofLang) -> Option<Vec<usize>> {
    installed_run_breaks(part, lang).or_else(|| {
        let script = craft_proof::indic::Script::of(lang)?;
        if !part.chars().all(|c| script.is_letter(c)) {
            return None;
        }
        let (points, source) = word_breaks_in(part, lang);
        (source == Source::Dictionary).then_some(points)
    })
}

/// The break points craft-proof gives `part` from one of the sources in `own`. Between aksharas, those
/// before a dead consonant are left out; a break that a pack marks there ([`pack_points`]) stays.
fn own_points(part: &str, lang: ProofLang, own: &[Source]) -> Vec<usize> {
    if own.is_empty() {
        return vec![];
    }
    let (mut points, source) = word_breaks_in(part, lang);
    if !own.contains(&source) {
        return vec![];
    }
    if craft_proof::indic::Script::of(lang).is_some() {
        let chars: Vec<char> = part.chars().collect();
        points.retain(|&p| !chars.get(p..).is_some_and(starts_with_dead_consonant));
    }
    points
}

/// Whether a zero-width non-joiner shows a virama in the consonants that `rest` of a word starts
/// with. A line that starts there starts with a consonant without a vowel (`श्रीमा-न्‌को`).
fn starts_with_dead_consonant(rest: &[char]) -> bool {
    // The canonical combining classes of the nuktas and the viramas of every script.
    const NUKTA: u8 = 7;
    const VIRAMA: u8 = 9;
    let mut after = rest.iter().copied().skip(1).filter(|&c| canonical_combining_class(c) != NUKTA);
    while after.next().is_some_and(|c| canonical_combining_class(c) == VIRAMA) {
        match after.next() {
            Some('\u{200c}') => return true,
            // A joiner comes before the consonant that the virama joins.
            Some('\u{200d}') => _ = after.next(),
            _ => {}
        }
    }
    false
}
