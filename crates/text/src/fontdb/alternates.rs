//! The alternate glyphs a face's `GSUB` table gives one character: the Glyphs panel's Show ›
//! Alternates for Current Selection. The application finds the character's default glyph in the
//! `cmap` and lists what the features that substitute one glyph for another give it, as the
//! OpenType registry describes `aalt` ([`FontFace::substitutions`] reads them).
//! <https://learn.microsoft.com/en-us/typography/opentype/spec/features_ae#tag-aalt>
//! <https://learn.microsoft.com/en-us/typography/opentype/spec/features_pt>

use craft_font_cmap::CharacterMap;
use skrifa::raw::TableProvider;
use vectorcraft_doc::GlyphChoice;

use super::FontFace;
use super::gsub::Substitution;

/// One glyph [`FontFace::alternates`] lists: its id and the feature it was found in (`aalt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphAlternate {
    pub gid: u32,
    pub feature: [u8; 4],
}

/// The Latin 1 characters that the Symbol font's own encoding has at another code than Latin 1 does, the
/// trademark sign, and the characters for private use that the Adobe Glyph List gives the serif and then the sans serif
/// registered, copyright and trademark signs of that font. Each has the sign it is and its code
/// (PostScript Language Reference, 3rd edition, appendix E.12 "Symbol Encoding Vector"). The degree and
/// plus-minus signs have the same code in both encodings.
/// <https://github.com/adobe-type-tools/agl-aglfn/blob/master/glyphlist.txt>
const SYMBOL_SIGNS: &[(char, char, u32)] = &[
    ('¬', '¬', 0xD8),
    ('®', '®', 0xD2),
    ('©', '©', 0xD3),
    ('™', '™', 0xD4),
    ('µ', 'µ', 0x6D),
    ('×', '×', 0xB4),
    ('÷', '÷', 0xB8),
    ('\u{F6DA}', '®', 0xD2),
    ('\u{F6D9}', '©', 0xD3),
    ('\u{F6DB}', '™', 0xD4),
    ('\u{F8E8}', '®', 0xE2),
    ('\u{F8E9}', '©', 0xE3),
    ('\u{F8EA}', '™', 0xE4),
];

/// The sign that `c` is in type in the Symbol font, where the installed font can need a glyph chosen for
/// it ([`FontFace::symbol_sign`]): `c` itself, or the sign that a character for private use is a form of.
pub fn symbol_sign_of(c: char) -> Option<char> {
    SYMBOL_SIGNS.iter().find(|&&(given, ..)| given == c).map(|&(_, sign, _)| sign)
}

/// Is `name` the PostScript name of a Symbol font, alone or followed by a style?
pub fn is_symbol_font_name(name: &str) -> bool {
    let base = name.split([',', '-']).next().unwrap_or_default();
    base.eq_ignore_ascii_case("Symbol") || base.eq_ignore_ascii_case("SymbolMT")
}

/// The most glyphs [`FontFace::alternates`] lists.
const MAX_ALTERNATES: usize = 1024;

/// The alternates of glyph `default` that its substitutions `subs` ([`FontFace::substitutions`])
/// list, in their order, each glyph once with the first feature that gives it: the default glyph
/// itself only when `aalt` gives it.
pub(crate) fn listed(subs: &[Substitution], default: u32) -> Vec<GlyphAlternate> {
    let mut out: Vec<GlyphAlternate> = vec![];
    for substitution in subs {
        for &gid in &substitution.glyphs {
            let wanted = gid != default || substitution.feature == *b"aalt";
            if wanted && out.len() < MAX_ALTERNATES && !out.iter().any(|a| a.gid == gid) {
                out.push(GlyphAlternate { gid, feature: substitution.feature });
            }
        }
    }
    out
}

impl FontFace {
    /// The face's alternate glyphs for `c`, from its `GSUB` table: the glyphs single substitutions
    /// (lookup type 1) and alternate substitutions (type 3, the whole set in the font's order), in
    /// extension lookups (type 7) too, put in place of `c`'s default glyph
    /// ([`FontFace::substitutions`]). `aalt` comes first, then `salt`, `ss01` to `ss20`, `swsh`,
    /// `cv01` to `cv99`, `hist`, `jalt`, `nalt`, `ornm` and `titl`; within a feature its lookups go
    /// in lookup order. A glyph found again is left out. The default glyph is listed only when
    /// `aalt` lists it. Ligatures and contextual substitutions depend on the characters around `c`
    /// and are not listed ([`crate::alternates_in_context`] lists them). Empty when the face does
    /// not map `c`, has no `GSUB` table, or the table cannot be read; glyph ids past the face's
    /// glyph count are left out.
    pub fn alternates(&self, c: char) -> Vec<GlyphAlternate> {
        let Some(default) = self.character_map().and_then(|m| m.map(c)).map(|g| g.to_u32()) else { return vec![] };
        listed(&self.substitutions(default), default)
    }

    /// The glyphs no character maps (its `cmap` gives no character for them), by glyph id, without
    /// `.notdef`: the positional forms, alternates and ligatures the `GSUB` table reaches and any
    /// other glyph of the font. Read once for the face.
    pub fn unencoded_glyphs(&self) -> std::sync::Arc<[u32]> {
        self.unencoded
            .get_or_init(|| {
                let Some(font) = self.metadata() else { return std::sync::Arc::from([]) };
                let mapped: std::collections::HashSet<u32> = CharacterMap::new(&font).mappings().map(|(_, g)| g.to_u32()).collect();
                let count = font.maxp().map_or(0, |m| u32::from(m.num_glyphs()));
                (1..count).filter(|g| !mapped.contains(g)).collect()
            })
            .clone()
    }

    /// Is glyph `gid` one no character maps and no feature reaches, whose name does not give it
    /// to another letter than `c` (`a.salt` for `a` in a font with no `salt`; `A.salt` is not
    /// `a`'s)? Such a glyph is not among [`Self::alternates`], yet it can be drawn for `c` as a
    /// glyph choice ([`Self::choice`]).
    pub fn is_unlisted_alternate(&self, c: char, gid: u32) -> bool {
        self.unencoded_glyphs().binary_search(&gid).is_ok()
            && self.feature_reaching(gid).is_none()
            && self.name_owner(gid).is_none_or(|owner| owner == c)
    }

    /// The character a glyph's name says it belongs to: the one whose glyph carries the name up
    /// to its first `.` (`A` for `A.salt`, `s` for `s.ss1`; the lowest character when several map
    /// that glyph). `None` when the glyph has no name, or no character maps a glyph of that name.
    pub fn name_owner(&self, gid: u32) -> Option<char> {
        let base = self.glyph_name(gid)?;
        let base = base.split('.').next().unwrap_or_default();
        let names = self.named_chars.get_or_init(|| {
            let Some(map) = self.character_map() else { return Default::default() };
            let mut by_char: Vec<(char, u32)> = map.mappings().filter_map(|(c, g)| Some((char::from_u32(c)?, g.to_u32()))).collect();
            by_char.sort_unstable();
            let mut out = std::collections::HashMap::new();
            for (c, g) in by_char {
                if let Some(name) = self.glyph_name(g) {
                    out.entry(name).or_insert(c);
                }
            }
            out
        });
        names.get(base).copied()
    }

    /// How many glyphs the face has (its `maxp` table; 0 when it can't be read).
    pub fn glyph_count(&self) -> u32 {
        self.metadata().and_then(|f| f.maxp().ok()).map_or(0, |m| u32::from(m.num_glyphs()))
    }

    /// Does this face draw `choice` for character `c`? It does when the choice is for `c`, names
    /// this face's PostScript name and version, and its glyph id is one of the face's glyphs.
    pub fn draws(&self, choice: &GlyphChoice, c: char) -> bool {
        choice.ch == c && choice.version == self.version && choice.gid < self.glyph_count() && choice.font == self.postscript_name()
    }

    /// `c` drawn with glyph `gid` of this face ([`CharStyle::glyph_alternate`]).
    ///
    /// [`CharStyle::glyph_alternate`]: vectorcraft_doc::CharStyle::glyph_alternate
    pub fn choice(&self, c: char, gid: u32) -> GlyphChoice {
        GlyphChoice { ch: c, gid, font: self.postscript_name(), version: self.version.clone() }
    }

    /// The glyph of `c` in a Symbol font whose character map is by the font's own codes and draws another
    /// sign for `c`, or none. Such a map (platform 3, encoding 0) has the code `n` at U+F000 plus `n`, and
    /// a character up to U+00FF selects the glyph of the code with its number: `µ` (U+00B5) the glyph of
    /// code B5, which is the proportional sign, while the font's own micro sign has the code 6D. For a
    /// serif or sans serif form of a sign, the choice is that form's glyph for the sign
    /// ([`symbol_sign_of`]), also in a Symbol font with a Unicode map that has the form. In a font without
    /// the glyph, it is that of another form of the sign. `None` for every other font, for a character that
    /// shows its own sign already, and for a sign the font has no glyph for.
    pub fn symbol_sign(&self, c: char) -> Option<GlyphChoice> {
        let asked = SYMBOL_SIGNS.iter().find(|&&(given, ..)| given == c)?;
        if !is_symbol_font_name(&self.postscript_name()) {
            return None;
        }
        let map = self.character_map()?;
        let &(_, sign, _) = asked;
        let forms = SYMBOL_SIGNS.iter().filter(|&&(_, of, _)| of == sign);
        let gid = std::iter::once(asked).chain(forms).find_map(|&(given, _, code)| if map.is_symbol() { map.map(code) } else { map.map(given) })?;
        (map.map(sign) != Some(gid)).then(|| self.choice(sign, gid.to_u32()))
    }
}
