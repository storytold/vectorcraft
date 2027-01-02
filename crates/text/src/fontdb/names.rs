use craft::font_catalog::LocalizedName;

use super::{Arc, MetadataProvider, StringId};

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct SysFallback {
    pub(super) enabled: bool,
    pub(super) misses: std::collections::HashSet<char>,
    /// Counts the scans of the font folders: a search that a scan overtook doesn't record its miss.
    pub(super) scans: u64,
    /// Characters that went on to read every cataloged font file (and found nothing, or a face).
    /// Each such search checks every file and can read many, so only [`MAX_FILE_SEARCHES`] are made
    /// per scan.
    pub(super) file_searches: u32,
    /// Searches for shaping faces when no loaded face covers the character or the loaded choice
    /// lacks shaping, counted separately from [`Self::file_searches`].
    pub(super) shaping_searches: u32,
    /// The scripts of [`SHAPED_SCRIPTS`] that no installed font lists in its `GSUB` table, found by
    /// a shaping search.
    pub(super) unshaped_scripts: std::collections::HashSet<unicode_script::Script>,
    /// The characters a shaping search found no font for, though one lists their script.
    pub(super) unshaped: std::collections::HashSet<char>,
    /// What the font files searched so far cover.
    pub(super) coverage: super::file_coverage::KeptCoverage,
}

#[cfg(not(target_arch = "wasm32"))]
impl SysFallback {
    /// The font files changed: what no font was found for is looked for again, and a search under
    /// way records nothing.
    pub(super) fn forget_misses(&mut self) {
        self.scans = self.scans.wrapping_add(1);
        self.misses.clear();
        self.unshaped_scripts.clear();
        self.unshaped.clear();
    }
}

/// The most characters searched for in the font files themselves between two scans of the font
/// folders. Real text has a few uncovered characters; a document of thousands of distinct
/// private-use code points would check every cataloged file for each.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const MAX_FILE_SEARCHES: u32 = 1024;

/// Fonts made for Thai, tried first (when installed) for Thai the font in use lacks: Windows
/// (Leelawadee UI; Tahoma before Windows 8), macOS (Thonburi, Sukhumvit Set) and Linux (Noto,
/// TLWG).
pub const THAI_FAMILIES: &[&str] = &[
    "Leelawadee UI",
    "Leelawadee",
    "Tahoma",
    "Thonburi",
    "Sukhumvit Set",
    "Noto Sans Thai",
    "Noto Sans Thai UI",
    "Noto Sans Thai Looped",
    "Waree",
    "Loma",
    "Garuda",
];

/// The families tried first for character `c`, in a script whose text only fonts made for it set
/// well (Thai, Lao, Khmer, Myanmar, Devanagari, Tamil); none for other characters.
pub(super) fn script_families(c: char) -> &'static [&'static str] {
    use unicode_script::{Script, UnicodeScript};
    match c.script() {
        Script::Thai => THAI_FAMILIES,
        Script::Lao => &["Lao UI", "Leelawadee UI", "Lao Sangam MN", "Noto Sans Lao", "Noto Sans Lao UI", "Phetsarath OT"],
        Script::Khmer => &["Khmer UI", "Khmer Sangam MN", "Noto Sans Khmer", "Noto Sans Khmer UI", "Khmer OS"],
        Script::Myanmar => &["Myanmar Text", "Myanmar Sangam MN", "Noto Sans Myanmar", "Noto Sans Myanmar UI", "Padauk"],
        Script::Devanagari => &[
            "Nirmala UI",
            "Kohinoor Devanagari",
            "Devanagari Sangam MN",
            "Noto Sans Devanagari",
            "Noto Sans Devanagari UI",
            "Lohit Devanagari",
            "Mangal",
        ],
        Script::Gujarati => &["Gujarati Sangam MN", "GujaratiMT", "Nirmala UI", "Shruti", "Noto Sans Gujarati", "Noto Sans Gujarati UI"],
        Script::Tamil => &["Nirmala UI", "Tamil Sangam MN", "Tamil MN", "Noto Sans Tamil", "Noto Sans Tamil UI", "Lohit Tamil", "Latha"],
        _ => &[],
    }
}

/// The scripts whose text needs shaping, with their OpenType `GSUB` script tags: fallback prefers a
/// face whose `GSUB` table lists one of the tags over a face that only maps the characters.
pub(super) const SHAPED_SCRIPTS: &[(unicode_script::Script, &[&[u8; 4]])] = {
    use unicode_script::Script;
    &[
        (Script::Thai, &[b"thai"]),
        (Script::Lao, &[b"lao "]),
        (Script::Khmer, &[b"khmr"]),
        (Script::Myanmar, &[b"mym2", b"mymr"]),
        (Script::Devanagari, &[b"dev2", b"deva"]),
        (Script::Gujarati, &[b"gjr2", b"gujr"]),
        (Script::Tamil, &[b"tml2", b"taml"]),
    ]
};

/// The `GSUB` script tags of character `c`'s script, when it is one of [`SHAPED_SCRIPTS`]; empty
/// for other characters.
pub(super) fn script_gsub_tags(c: char) -> &'static [&'static [u8; 4]] {
    use unicode_script::UnicodeScript;
    let script = c.script();
    SHAPED_SCRIPTS.iter().find(|(shaped, _)| *shaped == script).map_or(&[], |(_, tags)| *tags)
}

/// Families tried (when installed) for characters the loaded fonts lack: CJK, symbols, emoji.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SYSTEM_FALLBACKS: &[&str] = &[
    "Helvetica Neue",
    "Arial",
    "Segoe UI",
    "Noto Sans",
    "DejaVu Sans",
    "PingFang SC",
    "Hiragino Sans",
    "Hiragino Kaku Gothic ProN",
    "Apple SD Gothic Neo",
    "Heiti SC",
    "STHeiti",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "Noto Sans CJK SC",
    "Noto Sans CJK JP",
    "Arial Unicode MS",
    "Apple Symbols",
    "Segoe UI Symbol",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Noto Emoji",
    "Segoe UI Emoji",
    "Apple Color Emoji",
    "Noto Color Emoji",
];

pub(super) fn name(font: &skrifa::FontRef<'_>, ids: &[StringId]) -> Option<String> {
    ids.iter().find_map(|id| font.localized_strings(*id).english_or_first().map(|s| s.to_string()).filter(|s| !s.is_empty()))
}

/// The most distinct legacy family (and style) names of a font used as keys.
pub(super) const MAX_LEGACY_NAMES: usize = 64;

/// The most distinct family names, with their languages, kept of a face ([`family_names`]).
const MAX_FAMILY_NAMES: usize = 128;

/// Records can share their encoded bytes, so a small table names many long strings: stop at this
/// many records or decoded bytes (real fonts have a few dozen short names per id).
const MAX_NAME_RECORDS: usize = 1024;
const MAX_NAME_BYTES: usize = 1 << 20;

/// Every localized string of `id`, with its language.
pub(super) fn localized(font: &skrifa::FontRef<'_>, id: StringId) -> Vec<(Option<String>, String)> {
    let mut bytes = 0usize;
    font.localized_strings(id)
        .take(MAX_NAME_RECORDS)
        .map(|s| (s.language().map(str::to_owned), s.to_string()))
        .take_while(|(_, s)| {
            bytes = bytes.saturating_add(s.len());
            bytes <= MAX_NAME_BYTES
        })
        .filter(|(_, s)| !s.is_empty())
        .collect()
}

/// Whether a name-table language tag is English (Illustrator's "Show Font Names in English").
fn is_english_lang(lang: Option<&str>) -> bool {
    lang.is_some_and(|l| {
        let l = l.to_ascii_lowercase();
        l == "en" || l == "eng" || l.starts_with("en-") || l.starts_with("en_")
    })
}

/// The language of a tag without its region, and whether it is Chinese in Simplified characters:
/// `zh-CN` and `zh-Hans` are one language, `zh-TW` and `zh-Hant` another.
fn written_language(tag: &str) -> (String, bool) {
    let language = tag.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
    (language, craft_i18n::han(tag) == Some(craft_i18n::Han::Simplified))
}

/// How far a name's language tag is from the interface language `wanted`: 0 the same
/// [`written_language`], whatever its region (a font tags its typographic and legacy names with
/// different ones), 1 Chinese in the other characters. `None` for another language.
fn language_distance(tag: &str, wanted: &str) -> Option<u8> {
    let ((language, simplified), (wanted_language, wanted_simplified)) = (written_language(tag), written_language(wanted));
    (language == wanted_language).then_some(u8::from(simplified != wanted_simplified))
}

/// The label of a family with the English name `english` and the names `names`, for Preferences ›
/// Type › Show Font Names in English (off), in the interface language `language`: the first name
/// nearest that language ([`language_distance`]), which can be the same as the English one. For an
/// English interface, or without such a name, the first name whose language isn't English, then any
/// that differs from `english` and isn't plain ASCII. `None` when the font has no other name.
pub(super) fn pick_native_label(english: &str, language: &str, names: &[LocalizedName]) -> Option<String> {
    let is_other = |n: &LocalizedName| !n.name.eq_ignore_ascii_case(english);
    let nearest = || {
        names
            .iter()
            .filter_map(|n| Some((language_distance(n.language.as_deref()?, language)?, n)))
            .min_by_key(|(distance, _)| *distance)
            .map(|(_, n)| n)
    };
    (!is_english_lang(Some(language)))
        .then(nearest)
        .flatten()
        .or_else(|| names.iter().find(|n| is_other(n) && !is_english_lang(n.language.as_deref())))
        .or_else(|| names.iter().find(|n| is_other(n) && !n.name.is_ascii()))
        .map(|n| n.name.clone())
}

/// The family's names in every language the font has them in: the typographic ones, then the legacy
/// ones (which can name a single weight) of the languages those leave out, with the English family
/// name for the English name of a weight. Each name once in a [`written_language`], at most
/// [`MAX_FAMILY_NAMES`]. A face and its named instances share the list.
pub(super) fn family_names(font: &skrifa::FontRef<'_>) -> Arc<[LocalizedName]> {
    let key = |language: &Option<String>| language.as_deref().map(written_language);
    let mut names = localized(font, StringId::TYPOGRAPHIC_FAMILY_NAME);
    let named: std::collections::HashSet<_> = names.iter().map(|(language, _)| key(language)).collect();
    let legacy = localized(font, StringId::FAMILY_NAME);
    // Beside an English typographic name, the English legacy ones name a single weight. Another
    // language that repeats one has the English name of the family.
    let english = |(language, _): &&(Option<String>, String)| is_english_lang(language.as_deref());
    let family = names.iter().find(english).map(|(_, name)| name.clone());
    let weights: std::collections::HashSet<String> = legacy.iter().filter(english).map(|(_, name)| name.clone()).collect();
    names.extend(legacy.into_iter().filter(|(language, _)| !named.contains(&key(language))).map(|(language, name)| match &family {
        Some(family) if weights.contains(&name) => (language, family.clone()),
        _ => (language, name),
    }));
    let mut seen = std::collections::HashSet::new();
    names.retain(|(language, name)| seen.insert((key(language), name.clone())));
    names.truncate(MAX_FAMILY_NAMES);
    names.into_iter().map(|(language, name)| LocalizedName { language, name }).collect()
}

/// Every localized string of `id`.
pub(super) fn all_names(font: &skrifa::FontRef<'_>, id: StringId) -> Vec<String> {
    localized(font, id).into_iter().map(|(_, s)| s).collect()
}

/// `s` lowercased, without anything but letters and digits.
pub(super) fn norm_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase)
}

pub(super) fn norm(s: &str) -> String {
    norm_chars(s).collect()
}

/// Whether `a` and `b` are the same name as [`norm`] writes them. A name without letters and digits is
/// the same only as itself.
pub(super) fn same_name(a: &str, b: &str) -> bool {
    if norm_chars(a).next().is_none() { a == b } else { norm_chars(a).eq(norm_chars(b)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Devanagari takes a font made for it, not whichever face covering it loaded first.
    #[test]
    fn devanagari_prefers_fonts_made_for_it() {
        assert_eq!(script_families('ह').first(), Some(&"Nirmala UI"));
        assert!(script_families('ह').contains(&"Noto Sans Devanagari"));
        assert!(script_families('a').is_empty());
        assert_eq!(script_gsub_tags('क'), &[b"dev2", b"deva"]);
        assert!(script_gsub_tags('a').is_empty());
    }

    /// Gujarati takes a font that draws it (macOS Gujarati Sangam MN, Windows Nirmala UI or Shruti).
    #[test]
    fn gujarati_prefers_fonts_made_for_it() {
        assert_eq!(script_families('ગ').first(), Some(&"Gujarati Sangam MN"));
        assert!(script_families('ગ').contains(&"Nirmala UI"));
    }

    /// Tamil takes a font made for it, not whichever face covering it loaded first.
    #[test]
    fn tamil_prefers_fonts_made_for_it() {
        assert_eq!(script_families('த').first(), Some(&"Nirmala UI"));
        assert!(script_families('த').contains(&"Noto Sans Tamil"));
        assert!(script_families('ௐ').contains(&"Noto Sans Tamil"));
    }

    #[test]
    fn a_name_table_of_many_records_is_cut_short() {
        let many: Vec<(u16, &str)> = (0..2000).map(|_| (1, "Short")).collect();
        let name = crate::test_fonts::name_table(&many).unwrap_or_default();
        let font = crate::fontdb::sfnt_of(&[(b"name", &name)]).unwrap_or_default();
        let font = skrifa::FontRef::new(&font).unwrap();
        assert_eq!(localized(&font, StringId::FAMILY_NAME).len(), MAX_NAME_RECORDS);
    }
}
