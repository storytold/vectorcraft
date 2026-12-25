//! Document Setup (File → Document Setup): the bleed around the artboards, view options
//! (transparency grid, simulated paper, images in outline mode, substitution highlights), output
//! options and the document's typographic defaults. Every field is defaulted, so documents saved
//! before Document Setup existed load unchanged.

use craft_geom::Rect;
use serde::{Deserialize, Serialize};
use vectorcraft_color::Color;

use crate::text::ScriptMetrics;

/// Transparency grid cell size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GridSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl GridSize {
    pub const ALL: [GridSize; 3] = [GridSize::Small, GridSize::Medium, GridSize::Large];
    pub fn id(self) -> &'static str {
        match self {
            GridSize::Small => "small",
            GridSize::Medium => "medium",
            GridSize::Large => "large",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            GridSize::Small => "Small",
            GridSize::Medium => "Medium",
            GridSize::Large => "Large",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.id().eq_ignore_ascii_case(s))
    }
    /// Edge of one grid cell in screen points (the grid does not scale with the zoom).
    pub fn cell(self) -> f32 {
        match self {
            GridSize::Small => 4.0,
            GridSize::Medium => 8.0,
            GridSize::Large => 16.0,
        }
    }
}

const fn hex(v: u32) -> Color {
    Color::Rgb { r: ((v >> 16) & 0xff) as f32 / 255.0, g: ((v >> 8) & 0xff) as f32 / 255.0, b: (v & 0xff) as f32 / 255.0 }
}

/// Transparency grid colour presets (VectorCraft's own pairs). Any other pair is "Custom".
pub const GRID_COLOR_PRESETS: &[(&str, [Color; 2])] = &[
    ("Light", [hex(0xffffff), hex(0xcccccc)]),
    ("Medium", [hex(0xb3b3b3), hex(0x8c8c8c)]),
    ("Dark", [hex(0x666666), hex(0x4d4d4d)]),
    ("Red", [hex(0xffffff), hex(0xffc7c7)]),
    ("Orange", [hex(0xffffff), hex(0xffdcb8)]),
    ("Green", [hex(0xffffff), hex(0xc6efc6)]),
    ("Blue", [hex(0xffffff), hex(0xc4dcff)]),
    ("Purple", [hex(0xffffff), hex(0xe2c9ff)]),
];

/// How text is written to formats without live type (Document Setup → Type → Export).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportText {
    /// Keep text as text (editable).
    #[default]
    Editable,
    /// Write glyph outlines (exact appearance without the fonts).
    Appearance,
}

impl ExportText {
    pub fn id(self) -> &'static str {
        match self {
            ExportText::Editable => "editable",
            ExportText::Appearance => "appearance",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [ExportText::Editable, ExportText::Appearance].into_iter().find(|e| e.id().eq_ignore_ascii_case(s))
    }
}

/// Quote characters (Document Setup → Type): opening and closing double and single quotes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quotes {
    pub double: [char; 2],
    pub single: [char; 2],
}

impl Default for Quotes {
    fn default() -> Self {
        Self::ENGLISH
    }
}

impl Quotes {
    pub const ENGLISH: Self = Self { double: ['“', '”'], single: ['‘', '’'] };
    /// Double-quote pairs offered by Document Setup.
    pub const DOUBLE_CHOICES: &[[char; 2]] = &[['“', '”'], ['„', '“'], ['„', '”'], ['”', '”'], ['«', '»'], ['»', '«'], ['「', '」'], ['"', '"']];
    /// Single-quote pairs offered by Document Setup.
    pub const SINGLE_CHOICES: &[[char; 2]] = &[
        ['‘', '’'],
        ['‚', '‘'],
        ['‚', '’'],
        ['’', '’'],
        ['“', '”'],
        ['„', '“'],
        ['«', '»'],
        ['»', '«'],
        ['‹', '›'],
        ['›', '‹'],
        ['『', '』'],
        ['\'', '\''],
    ];

    /// Is `c`, after `prev`, one of these opening quotes? A typographic glyph that is also a closing
    /// quote counts only where text starts; a straight quote has no direction, so it still opens.
    fn is_open(&self, c: char, prev: Option<char>) -> bool {
        let closes = c == self.double[1] || c == self.single[1];
        (c == self.double[0] || c == self.single[0]) && (c.is_ascii() || !closes || Self::text_starts_after(prev))
    }

    /// Does text start after `prev`: nothing, whitespace, an opening bracket or a dash?
    fn text_starts_after(prev: Option<char>) -> bool {
        prev.is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '[' | '{' | '—' | '–'))
    }

    /// A quote opens where text starts and after another opening quote. `before` is the two
    /// characters before it, the nearer one last. `quote_opened` says whether the nearer one is a
    /// quote this conversion just produced, and if so whether it opened; that settles glyphs which
    /// serve as both opening and closing quote.
    fn opens(&self, before: [Option<char>; 2], quote_opened: Option<bool>) -> bool {
        let [first, prev] = before;
        Self::text_starts_after(prev) || quote_opened.unwrap_or_else(|| prev.is_some_and(|p| self.is_open(p, first)))
    }

    /// The straight quote a typed curly quote stands for: `"` for `”` (U+201D) and nothing else.
    /// The macOS Serbian Cyrillic layout has no straight `"` and types `”` on Shift+2, so with
    /// Typographer's Quotes on, a `”` typed alone where a quote opens takes the document's opening
    /// quote ([`Quotes::opens_after`]); where a quote closes it stays `”`. `“ „` and the single
    /// quotes `‘ ’ ‚` stay as typed: that layout's apostrophe key already types `’`, as Serbian
    /// wants, and `’90s` keeps its apostrophe.
    pub fn typed_as_straight(c: char) -> Option<char> {
        (c == '”').then_some('"')
    }

    /// Does a quote typed after `before` (the two characters before it, the nearer one last, `None`
    /// at the start) open?
    pub fn opens_after(&self, before: [Option<char>; 2]) -> bool {
        self.opens(before, None)
    }

    /// `text` with straight quotes (`"` and `'`) replaced by these quotes: opening or closing by
    /// context. A `'` between two Latin, Greek, Cyrillic or Armenian letters is an apostrophe, `’`;
    /// one after the last letter of a word is a closing single quote. `before` is the two characters
    /// before `text`, the nearer one last, and is updated to its last two, so text can be converted
    /// in pieces; `next` is the character after `text`.
    pub fn apply(&self, text: &str, before: &mut [Option<char>; 2], next: Option<char>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut quote_opened = None;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            quote_opened = match c {
                '"' | '\'' => Some(self.opens(*before, quote_opened)),
                _ => None,
            };
            let r = match (c, quote_opened) {
                ('"', Some(open)) => self.double[usize::from(!open)],
                ('\'', Some(false)) if self.is_apostrophe(before[1], chars.peek().copied().or(next)) => '’',
                ('\'', Some(open)) => self.single[usize::from(!open)],
                (c, _) => c,
            };
            out.push(r);
            *before = [before[1], Some(r)];
        }
        out
    }

    /// Is a `'` between `prev` and `next` an apostrophe: between two letters, whose accents may be
    /// characters of their own? The letters are Latin, Greek, Cyrillic or Armenian ones, ligature
    /// characters (`ﬁ`) included: Japanese and other scripts go on right after a closing quote.
    /// Single quotes that are one and the same character (`'…'`) keep it.
    fn is_apostrophe(&self, prev: Option<char>, next: Option<char>) -> bool {
        // Besides the first blocks and Latin Extended Additional with Greek Extended: Cyrillic
        // Extended-C, Phonetic Extensions with their supplement, Latin Extended-C, Cyrillic
        // Extended-B, Latin Extended-D and -E, the Latin and Armenian ligatures, Latin Extended-F
        // and -G, and Cyrillic Extended-D.
        let letter = |c: char| {
            c.is_alphabetic()
                && matches!(
                    c,
                    ..'\u{590}'
                        | '\u{1c80}'..='\u{1c8f}'
                        | '\u{1d00}'..='\u{1dbf}'
                        | '\u{1e00}'..='\u{1fff}'
                        | '\u{2c60}'..='\u{2c7f}'
                        | '\u{a640}'..='\u{a69f}'
                        | '\u{a720}'..='\u{a7ff}'
                        | '\u{ab30}'..='\u{ab6f}'
                        | '\u{fb00}'..='\u{fb17}'
                        | '\u{10780}'..='\u{107bf}'
                        | '\u{1df00}'..='\u{1dfff}'
                        | '\u{1e030}'..='\u{1e08f}'
                )
        };
        self.single[0] != self.single[1] && prev.is_some_and(|c| letter(c) || matches!(c, '\u{300}'..='\u{36f}')) && next.is_some_and(letter)
    }

    /// Is `quote`, between `prev` and `next`, a closing single quote where an apostrophe belongs? A
    /// `'` typed at the end of the text closes, and a letter typed after it makes it an apostrophe.
    /// A character that also closes double quotes stays a quote.
    pub fn closed_as_apostrophe(&self, prev: Option<char>, quote: char, next: Option<char>) -> bool {
        quote == self.single[1] && quote != '’' && quote != self.double[1] && self.is_apostrophe(prev, next)
    }
}

/// Document and character languages: the name, the BCP 47 tag text is shaped in (so that fonts use
/// their language's forms, OpenType `locl`) and the quote characters each uses (choosing a
/// language in Document Setup also picks its quotes). The first is the default.
pub const LANGUAGES: &[(&str, &str, Quotes)] = &[
    ("English: USA", "en-US", Quotes::ENGLISH),
    ("English: UK", "en-GB", Quotes { double: ['“', '”'], single: ['‘', '’'] }),
    // The quotes of Canadian English, Brazilian Portuguese and Nynorsk: CLDR (`delimiters` in
    // en_CA.xml, pt.xml and nn.xml of https://github.com/unicode-org/cldr/blob/main/common/main/),
    // which inherit them (`↑↑↑`) from en.xml, root.xml and no.xml.
    ("English: Canadian", "en-CA", Quotes::ENGLISH),
    ("German", "de", Quotes { double: ['„', '“'], single: ['‚', '‘'] }),
    ("German: Swiss", "de-CH", Quotes { double: ['«', '»'], single: ['‹', '›'] }),
    ("French", "fr", Quotes { double: ['«', '»'], single: ['‹', '›'] }),
    // «…» outside, “…” inside: Office québécois de la langue française
    // (https://vitrinelinguistique.oqlf.gouv.qc.ca/23363/la-ponctuation/guillemets/generalites-sur-les-guillemets).
    // CLDR's fr_CA.xml has the inner pair the other way round (”…“).
    ("French: Canadian", "fr-CA", Quotes { double: ['«', '»'], single: ['“', '”'] }),
    ("Italian", "it", Quotes { double: ['«', '»'], single: ['‘', '’'] }),
    ("Spanish", "es", Quotes { double: ['«', '»'], single: ['‘', '’'] }),
    ("Catalan", "ca", Quotes { double: ['«', '»'], single: ['‘', '’'] }),
    ("Portuguese", "pt", Quotes { double: ['«', '»'], single: ['‘', '’'] }),
    ("Portuguese: Brazilian", "pt-BR", Quotes::ENGLISH),
    ("Dutch", "nl", Quotes { double: ['“', '”'], single: ['‘', '’'] }),
    ("Danish", "da", Quotes { double: ['»', '«'], single: ['›', '‹'] }),
    ("Swedish", "sv", Quotes { double: ['”', '”'], single: ['’', '’'] }),
    ("Finnish", "fi", Quotes { double: ['”', '”'], single: ['’', '’'] }),
    ("Norwegian", "nb", Quotes { double: ['«', '»'], single: ['‘', '’'] }),
    ("Norwegian: Nynorsk", "nn", Quotes { double: ['«', '»'], single: ['‘', '’'] }),
    // The quotes of Icelandic, Estonian, Latvian, Lithuanian, Slovak, Slovenian, Hungarian,
    // Romanian, Greek and Ukrainian: CLDR (`delimiters` in is.xml, et.xml, lv.xml, lt.xml, sk.xml,
    // sl.xml, hu.xml, ro.xml, el.xml and uk.xml of
    // https://github.com/unicode-org/cldr/blob/main/common/main/). lv.xml has none of its own
    // (`↑↑↑`, inherited) and takes root's, and so do the closing double quotes of hu.xml and ro.xml.
    ("Icelandic", "is", Quotes { double: ['„', '“'], single: ['‚', '‘'] }),
    ("Estonian", "et", Quotes { double: ['„', '“'], single: ['‚', '‘'] }),
    ("Latvian", "lv", Quotes::ENGLISH),
    ("Lithuanian", "lt", Quotes { double: ['„', '“'], single: ['„', '“'] }),
    ("Polish", "pl", Quotes { double: ['„', '”'], single: ['‚', '’'] }),
    ("Czech", "cs", Quotes { double: ['„', '“'], single: ['‚', '‘'] }),
    ("Slovak", "sk", Quotes { double: ['„', '“'], single: ['‚', '‘'] }),
    ("Slovenian", "sl", Quotes { double: ['„', '“'], single: ['‚', '‘'] }),
    ("Hungarian", "hu", Quotes { double: ['„', '”'], single: ['»', '«'] }),
    ("Romanian", "ro", Quotes { double: ['„', '”'], single: ['«', '»'] }),
    ("Greek", "el", Quotes { double: ['«', '»'], single: ['“', '”'] }),
    ("Ukrainian", "uk", Quotes { double: ['«', '»'], single: ['„', '“'] }),
    ("Russian", "ru", Quotes { double: ['«', '»'], single: ['„', '“'] }),
    // „…“ at either level: CLDR (https://github.com/unicode-org/cldr/blob/main/common/main/bg.xml,
    // `delimiters`). Shaped as `bg`, fonts draw their Bulgarian forms (`locl` for `BGR`, #5945).
    ("Bulgarian", "bg", Quotes { double: ['„', '“'], single: ['„', '“'] }),
    // „…” outside, ’…’ inside: Pravopis srpskoga jezika (Matica srpska, 2010, ISBN
    // 978-86-7946-079-0, т. 168, pp. 133–135) and CLDR
    // (https://github.com/unicode-org/cldr/blob/main/common/main/sr.xml, `delimiters`).
    ("Serbian: Cyrillic", "sr-Cyrl", Quotes { double: ['„', '”'], single: ['’', '’'] }),
    ("Serbian: Latin", "sr-Latn", Quotes { double: ['„', '”'], single: ['’', '’'] }),
    // „…“ outside, ‚…‘ inside: CLDR (https://github.com/unicode-org/cldr/blob/main/common/main/hr.xml,
    // `delimiters`).
    ("Croatian", "hr", Quotes { double: ['„', '“'], single: ['‚', '‘'] }),
    ("Turkish", "tr", Quotes { double: ['“', '”'], single: ['‘', '’'] }),
    ("Japanese", "ja", Quotes { double: ['「', '」'], single: ['『', '』'] }),
    ("Chinese", "zh", Quotes { double: ['“', '”'], single: ['‘', '’'] }),
    ("Hindi", "hi", Quotes::ENGLISH),
    ("Marathi", "mr", Quotes::ENGLISH),
    ("Gujarati", "gu", Quotes::ENGLISH),
    ("Bengali", "bn", Quotes::ENGLISH),
    ("Punjabi", "pa", Quotes::ENGLISH),
    ("Tamil", "ta", Quotes::ENGLISH),
    ("Telugu", "te", Quotes::ENGLISH),
    ("Kannada", "kn", Quotes::ENGLISH),
    ("Malayalam", "ml", Quotes::ENGLISH),
    ("Odia", "or", Quotes::ENGLISH),
    ("Assamese", "as", Quotes::ENGLISH),
    ("Sanskrit", "sa", Quotes::ENGLISH),
    ("Urdu", "ur", Quotes::ENGLISH),
    // “…” outside, ‘…’ inside: CLDR gives these no delimiters of their own (`↑↑↑`, inherited), so
    // they take root's (https://github.com/unicode-org/cldr/blob/main/common/main/root.xml,
    // `delimiters`): sa.xml, ne.xml, as.xml, kok.xml and sd.xml (Arabic script; sd_Deva.xml for
    // Devanagari inherits too) in https://github.com/unicode-org/cldr/blob/main/common/main/.
    ("Nepali", "ne", Quotes::ENGLISH),
    ("Konkani", "kok", Quotes::ENGLISH),
    ("Sindhi", "sd", Quotes::ENGLISH),
];

/// The quotes of a [`LANGUAGES`] entry (case-insensitive).
pub fn language_quotes(language: &str) -> Option<Quotes> {
    LANGUAGES.iter().find(|(l, _, _)| l.eq_ignore_ascii_case(language)).map(|(_, _, q)| *q)
}

/// The BCP 47 tag of the [`LANGUAGES`] entry named or tagged `language` (case-insensitive), the
/// default's included (`en-US`): what a document's language ([`DocSetup::language`]) is written
/// as in an exported file. `None` for a language not in the list.
pub fn language_tag(language: &str) -> Option<&'static str> {
    LANGUAGES.iter().find(|(n, t, _)| n.eq_ignore_ascii_case(language) || t.eq_ignore_ascii_case(language)).map(|(_, t, _)| *t)
}

/// The [`LANGUAGES`] entry named or tagged `language` (case-insensitive) as a character's
/// language ([`crate::CharStyle::language`]) stores it: its tag, or `None` for the default (the
/// first entry); `Err` for a language not in the list.
pub fn char_language(language: &str) -> Result<Option<&'static str>, String> {
    let i = LANGUAGES
        .iter()
        .position(|(n, t, _)| n.eq_ignore_ascii_case(language) || t.eq_ignore_ascii_case(language))
        .ok_or_else(|| format!("unknown language `{language}` (one of {})", LANGUAGES.iter().map(|(n, _, _)| *n).collect::<Vec<_>>().join(", ")))?;
    Ok(LANGUAGES.get(i).filter(|_| i > 0).map(|(_, t, _)| *t))
}

/// The name of the language a character's stored `language` tag stands for: the default's for
/// none, `None` for a tag not in [`LANGUAGES`] (from a file).
pub fn char_language_name(language: Option<&str>) -> Option<&'static str> {
    match language {
        None => LANGUAGES.first().map(|(n, _, _)| *n),
        Some(tag) => LANGUAGES.iter().find(|(_, t, _)| t.eq_ignore_ascii_case(tag)).map(|(n, _, _)| *n),
    }
}

/// The transparency flattener preset Document Setup uses unless another is chosen.
pub const DEFAULT_FLATTENER: &str = "Medium Resolution";

/// Background Contents (New Document): what shows behind the art on the artboards, and what
/// raster exports put there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Background {
    #[default]
    Transparent,
    /// A white artboard background (not an object): raster exports are opaque white there.
    White,
}

impl Background {
    pub const ALL: [Background; 2] = [Background::Transparent, Background::White];
    pub fn id(self) -> &'static str {
        match self {
            Background::Transparent => "transparent",
            Background::White => "white",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id().eq_ignore_ascii_case(s))
    }
}

/// Largest bleed on any side, in points (1 inch).
pub const MAX_BLEED: f64 = 72.0;
/// Largest superscript or subscript size, and the farthest its baseline moves either way, in
/// percent of the font size.
pub const MAX_SCRIPT: f64 = 500.0;
/// Largest synthesized small capitals size, in percent of the font size.
pub const MAX_SMALL_CAPS: f64 = 200.0;

/// Returns `bleed` with each side kept to 0–[`MAX_BLEED`] points; a side that isn't finite becomes 0.
pub fn bleed_in_range(bleed: [f64; 4]) -> [f64; 4] {
    bleed.map(|b| if b.is_finite() { b.clamp(0.0, MAX_BLEED) } else { 0.0 })
}

/// File → Document Setup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DocSetup {
    /// Bleed beyond every artboard edge in points: top, bottom, left, right.
    pub bleed: [f64; 4],
    /// Show Images in Outline Mode.
    pub outline_images: bool,
    /// The Highlight Substituted Fonts value older builds kept in Document Setup. Files keep it as
    /// they were saved; the screen follows Preferences › Type › Highlight Substituted Fonts.
    pub highlight_substituted_fonts: bool,
    /// Highlight glyphs the font lacks (drawn from a fallback font).
    pub highlight_substituted_glyphs: bool,
    /// Transparency grid cell size.
    pub grid_size: GridSize,
    /// Transparency grid colours; the first is also the simulated paper colour.
    pub grid_colors: [Color; 2],
    /// Simulate Colored Paper: artboards show the paper colour and art is multiplied onto it.
    pub simulate_paper: bool,
    /// Transparency flattener preset for output that can't keep transparency (None =
    /// [`DEFAULT_FLATTENER`]).
    pub flattener_preset: Option<String>,
    /// Discard White Overprint in Output.
    pub discard_white_overprint: bool,
    /// Document language (one of [`LANGUAGES`]).
    pub language: String,
    pub quotes: Quotes,
    /// Use Typographer's Quotes: typed straight quotes become [`DocSetup::quotes`].
    pub typographers_quotes: bool,
    pub superscript: ScriptMetrics,
    pub subscript: ScriptMetrics,
    /// Synthesized small capitals, percent of the font size.
    pub small_caps_size: f64,
    pub export_text: ExportText,
    /// Background Contents chosen in New Document.
    pub background: Background,
    /// Character panel menu › System Layout: every text object advances by whole points. Off by
    /// default and for documents from before it, and saved only when on.
    /// <https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/turn-fractional-character-widths-off-or-on.html>
    #[serde(default, rename = "systemLayout", skip_serializing_if = "crate::skip::is_default")]
    pub system_layout: bool,
    /// Align New Objects to Pixel Grid (New Document › Advanced Options, Transform panel menu):
    /// paths and compound paths drawn from then on are pixel-aligned. Objects already in the
    /// document, and objects pasted, duplicated or placed, keep their own setting. Off by default
    /// and for documents from before it, and saved only when on.
    /// <https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/pixel-preview-mode-for-web-graphics.html>
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub align_new_objects_to_pixel_grid: bool,
    /// Don't Fill Open Paths: a path that is not closed draws, prints and exports without its fills,
    /// which the object keeps (see [`crate::open_fills`]). Off by default and for documents from
    /// before it, and saved only when on.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub dont_fill_open_paths: bool,
}

impl Default for DocSetup {
    fn default() -> Self {
        Self {
            bleed: [0.0; 4],
            outline_images: false,
            highlight_substituted_fonts: true,
            highlight_substituted_glyphs: false,
            grid_size: GridSize::Medium,
            grid_colors: GRID_COLOR_PRESETS[0].1,
            simulate_paper: false,
            flattener_preset: None,
            discard_white_overprint: true,
            language: LANGUAGES[0].0.to_string(),
            quotes: Quotes::ENGLISH,
            typographers_quotes: true,
            superscript: ScriptMetrics::DEFAULT,
            subscript: ScriptMetrics::DEFAULT,
            small_caps_size: 70.0,
            export_text: ExportText::Editable,
            background: Background::Transparent,
            system_layout: false,
            align_new_objects_to_pixel_grid: false,
            dont_fill_open_paths: false,
        }
    }
}

impl DocSetup {
    /// `artboard` grown by the bleed.
    pub fn bleed_rect(&self, artboard: Rect) -> Rect {
        crate::marks::outset(artboard, self.bleed)
    }
    pub fn has_bleed(&self) -> bool {
        self.bleed.iter().any(|b| *b > 0.0)
    }
    /// The simulated paper colour.
    pub fn paper(&self) -> Color {
        self.grid_colors[0]
    }
    /// The name of the grid colour preset in use, or "Custom".
    pub fn grid_colors_name(&self) -> &'static str {
        GRID_COLOR_PRESETS.iter().find(|(_, c)| *c == self.grid_colors).map_or("Custom", |(n, _)| n)
    }
    /// The flattener preset in use.
    pub fn flattener(&self) -> &str {
        self.flattener_preset.as_deref().unwrap_or(DEFAULT_FLATTENER)
    }
    /// Moves the bleed and the type proportions into the ranges Document Setup takes, each to the
    /// nearer end: the bleed by [`bleed_in_range`], superscript and subscript sizes to
    /// 1–[`MAX_SCRIPT`] and positions to ±[`MAX_SCRIPT`], the small caps size to
    /// 1–[`MAX_SMALL_CAPS`].
    pub fn keep_in_range(&mut self) {
        self.bleed = bleed_in_range(self.bleed);
        for m in [&mut self.superscript, &mut self.subscript] {
            // `clamp` passes NaN through, so a non-finite value falls back to the default first.
            if !m.size.is_finite() {
                m.size = ScriptMetrics::DEFAULT.size;
            }
            if !m.position.is_finite() {
                m.position = ScriptMetrics::DEFAULT.position;
            }
            m.size = m.size.clamp(1.0, MAX_SCRIPT);
            m.position = m.position.clamp(-MAX_SCRIPT, MAX_SCRIPT);
        }
        if !self.small_caps_size.is_finite() {
            self.small_caps_size = DocSetup::default().small_caps_size;
        }
        self.small_caps_size = self.small_caps_size.clamp(1.0, MAX_SMALL_CAPS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document's language is written by its tag, the default's included (#3644).
    #[test]
    fn document_languages_have_their_tags() {
        assert_eq!(language_tag(&DocSetup::default().language), Some("en-US"));
        assert_eq!(language_tag("French"), Some("fr"));
        assert_eq!(language_tag("german: swiss"), Some("de-CH"));
        assert_eq!(language_tag("sr-latn"), Some("sr-Latn"));
        assert_eq!((language_tag("Klingon"), language_tag("")), (None, None));
    }

    /// Characters store a language of the list by its tag, the default as none.
    #[test]
    fn char_languages_are_stored_by_tag() {
        assert_eq!(char_language("Turkish"), Ok(Some("tr")));
        assert_eq!(char_language("MR"), Ok(Some("mr")));
        assert_eq!(char_language("Assamese"), Ok(Some("as")));
        assert_eq!(char_language("Sanskrit"), Ok(Some("sa")));
        assert_eq!(char_language("english: usa"), Ok(None));
        assert_eq!(char_language("en-US"), Ok(None));
        assert!(char_language("Klingon").is_err() && char_language("").is_err());
        assert_eq!(
            (char_language_name(None), char_language_name(Some("gu")), char_language_name(Some("x-unknown"))),
            (Some("English: USA"), Some("Gujarati"), None)
        );
        // Serbian in either script, and Croatian.
        assert_eq!(char_language("Serbian: Cyrillic"), Ok(Some("sr-Cyrl")));
        assert_eq!(char_language("sr-latn"), Ok(Some("sr-Latn")));
        assert_eq!(char_language("Croatian"), Ok(Some("hr")));
        // Bulgarian (#5945), by name or tag.
        assert_eq!(char_language("Bulgarian"), Ok(Some("bg")));
        assert_eq!(char_language("BG"), Ok(Some("bg")));
        assert_eq!(char_language_name(Some("bg")), Some("Bulgarian"));
        assert_eq!(char_language_name(Some("sr-Cyrl")), Some("Serbian: Cyrillic"));
        // Sanskrit, Nepali, Assamese, Konkani (a three-letter tag) and Sindhi, by name or tag.
        for (name, tag) in [("Sanskrit", "sa"), ("Nepali", "ne"), ("Assamese", "as"), ("Konkani", "kok"), ("Sindhi", "sd")] {
            assert_eq!((char_language(name), char_language(&tag.to_uppercase())), (Ok(Some(tag)), Ok(Some(tag))), "{name}");
            assert_eq!(char_language_name(Some(tag)), Some(name));
        }
        assert_eq!((char_language("Greek"), char_language("EL")), (Ok(Some("el")), Ok(Some("el"))));
        assert_eq!((char_language("ukrainian"), char_language_name(Some("uk"))), (Ok(Some("uk")), Some("Ukrainian")));
        // Every entry has a tag of its own, and a name of its own.
        for (i, (n, t, _)) in LANGUAGES.iter().enumerate() {
            assert!(LANGUAGES.iter().skip(i + 1).all(|(n2, t2, _)| n2 != n && t2 != t), "{n} {t}");
        }
    }

    /// Canadian English and French, Brazilian Portuguese and Nynorsk have entries of their own, found
    /// by name or tag, with their quotes; the languages they are variants of keep their names, tags
    /// and quotes.
    #[test]
    fn regional_languages_stand_beside_their_languages() {
        for (name, tag, expected) in [
            ("English: Canadian", "en-CA", "“a ‘b’ c”"),
            ("French: Canadian", "fr-CA", "«a “b” c»"),
            ("Portuguese: Brazilian", "pt-BR", "“a ‘b’ c”"),
            ("Norwegian: Nynorsk", "nn", "«a ‘b’ c»"),
            ("English: UK", "en-GB", "“a ‘b’ c”"),
            ("French", "fr", "«a ‹b› c»"),
            ("Portuguese", "pt", "«a ‘b’ c»"),
            ("Norwegian", "nb", "«a ‘b’ c»"),
        ] {
            assert_eq!((char_language(name), char_language(&tag.to_uppercase())), (Ok(Some(tag)), Ok(Some(tag))), "{name}");
            assert_eq!((char_language_name(Some(tag)), language_tag(name)), (Some(name), Some(tag)));
            let quotes = language_quotes(name).unwrap();
            assert_eq!(quoted(quotes, "\"a 'b' c\""), expected, "{name}");
            assert!(Quotes::DOUBLE_CHOICES.contains(&quotes.double) && Quotes::SINGLE_CHOICES.contains(&quotes.single), "{name}: {quotes:?}");
        }
        assert_eq!(LANGUAGES.first().map(|(name, tag, _)| (*name, *tag)), Some(("English: USA", "en-US")));
    }

    /// Straight quotes become the language's: opening or closing by what comes before, inner
    /// quotes as single ones, and the context carried across pieces converted apart.
    #[test]
    fn quotes_open_and_close_by_context() {
        assert_eq!(quoted(Quotes::ENGLISH, "\"Hi,\" it's 'x'"), "“Hi,” it’s ‘x’");
        let german = language_quotes("german").unwrap();
        let mut before = [None, Some('(')];
        assert_eq!(german.apply("\"a\"", &mut before, None), "„a“");
        assert_eq!(before, [Some('a'), Some('“')]);
        // Serbian closes high (”), with ’ on both sides of an inner quote; Croatian as German.
        for name in ["Serbian: Cyrillic", "Serbian: Latin"] {
            assert_eq!(quoted(language_quotes(name).unwrap(), "\"a 'b' c\""), "„a ’b’ c”", "{name}");
        }
        assert_eq!(quoted(language_quotes("croatian").unwrap(), "\"a 'b' c\""), "„a ‚b‘ c“");
        // Sanskrit, Nepali, Assamese, Konkani and Sindhi take CLDR root's quotes.
        for name in ["Sanskrit", "Nepali", "Assamese", "Konkani", "Sindhi"] {
            assert_eq!(quoted(language_quotes(name).unwrap(), "\"a 'b' c\""), "“a ‘b’ c”", "{name}");
        }
        // Hungarian and Romanian point the inner pair opposite ways; Lithuanian has one pair.
        for (name, expected) in
            [("Hungarian", "„a »b« c”"), ("Romanian", "„a «b» c”"), ("Lithuanian", "„a „b“ c“"), ("Greek", "«a “b” c»"), ("Ukrainian", "«a „b“ c»")]
        {
            assert_eq!(quoted(language_quotes(name).unwrap(), "\"a 'b' c\""), expected, "{name}");
        }
        // Only a typed `”` stands for a straight quote; the other curly quotes stay as typed.
        assert_eq!(Quotes::typed_as_straight('”'), Some('"'));
        assert!(['“', '„', '‘', '’', '‚', '"', '\'', '«', '»', '「', 'a'].iter().all(|&c| Quotes::typed_as_straight(c).is_none()));
        // A quote opens at the start and after a space, and closes after a letter.
        assert!(Quotes::ENGLISH.opens_after([None, None]) && Quotes::ENGLISH.opens_after([Some('a'), Some(' ')]));
        assert!(!Quotes::ENGLISH.opens_after([Some(' '), Some('a')]));
        // Bulgarian: „…“ at either level, as CLDR has it.
        assert_eq!(quoted(language_quotes("bulgarian").unwrap(), "\"a 'b' c\""), "„a „b“ c“");
        // Converting in pieces keeps the context.
        let mut before = [None; 2];
        let a = Quotes::ENGLISH.apply("\"", &mut before, None);
        let b = Quotes::ENGLISH.apply("\"", &mut before, None);
        assert_eq!((a.as_str(), b.as_str()), ("“", "“"));
        // Also where the opening double quote is the closing single one: it opens where text starts.
        let shared = Quotes { double: ['»', '«'], single: ['«', '»'] };
        let mut before = [None; 2];
        let typed: String = ["\"", "'", "a", "'", "\""].iter().map(|piece| shared.apply(piece, &mut before, None)).collect();
        assert_eq!(typed, "»«a»«");
    }

    /// `text`, all the text there is, with its straight quotes replaced by `quotes`.
    fn quoted(quotes: Quotes, text: &str) -> String {
        quotes.apply(text, &mut [None; 2], None)
    }

    /// A `'` between two letters is `’` in every language, inside a single quotation too, and one
    /// after the last letter of a word closes.
    #[test]
    fn an_apostrophe_between_letters_is_not_a_closing_quote() {
        for (name, text, expected) in [
            ("Ukrainian", "бур'ян і \"сім'я\"", "бур’ян і «сім’я»"),
            ("Ukrainian", "'бур'ян'", "„бур’ян“"),
            // A stress mark of its own between the letter and the apostrophe.
            ("Ukrainian", "а\u{301}'я", "а\u{301}’я"),
            ("French", "l'eau 'non' d'or", "l’eau ‹non› d’or"),
            ("French: Canadian", "l'eau 'non' d'or", "l’eau “non” d’or"),
            ("German", "Geht's 'gut'?", "Geht’s ‚gut‘?"),
            ("German", "'Guten\nMorgen'", "‚Guten\nMorgen‘"),
            ("Bulgarian", "'a \"b\" c'", "„a „b“ c“"),
            ("English: USA", "it's 'x'", "it’s ‘x’"),
            // Japanese sets no space after a closing quote.
            ("Japanese", "\"'東京'と言った\"", "「『東京』と言った」"),
            // Ligature characters are letters, on either side.
            ("French", "d'\u{fb01}l", "d’\u{fb01}l"),
            ("French", "o\u{fb00}'a", "o\u{fb00}’a"),
            // So are the letters of the smaller Latin and Cyrillic blocks.
            ("French", "d'\u{1d00}", "d’\u{1d00}"),
            ("French", "д'\u{1c80}", "д’\u{1c80}"),
        ] {
            assert_eq!(quoted(language_quotes(name).unwrap(), text), expected, "{name}: {text}");
        }
        // Where the text ends at the quote, the character after it decides.
        let ukrainian = language_quotes("Ukrainian").unwrap();
        for (next, expected) in [(Some('я'), "’"), (Some(' '), "“"), (None, "“")] {
            assert_eq!(ukrainian.apply("'", &mut [Some('у'), Some('р')], next), expected, "before {next:?}");
        }
        // A closing quote typed before its next letter counts as an apostrophe, unless it also closes
        // double quotes.
        assert!(ukrainian.closed_as_apostrophe(Some('р'), '“', Some('я')));
        assert!(!ukrainian.closed_as_apostrophe(Some('р'), '“', Some(' ')));
        assert!(!ukrainian.closed_as_apostrophe(Some('р'), '»', Some('я')));
        assert!(!language_quotes("Bulgarian").unwrap().closed_as_apostrophe(Some('р'), '“', Some('я')));
        // Straight single quotes stay straight.
        let straight = Quotes { double: ['«', '»'], single: ['\'', '\''] };
        assert_eq!(quoted(straight, "it's 'x'"), "it's 'x'");
    }

    /// Document Setup's quote menus offer the quotes of a language, also single quotes that other
    /// languages use as double quotes.
    #[test]
    fn a_languages_quotes_are_choices() {
        for (name, double, single) in [
            ("Greek", ['«', '»'], ['“', '”']),
            ("Bulgarian", ['„', '“'], ['„', '“']),
            ("Romanian", ['„', '”'], ['«', '»']),
            ("Hungarian", ['„', '”'], ['»', '«']),
        ] {
            assert_eq!(language_quotes(name), Some(Quotes { double, single }), "{name}");
            assert!(Quotes::DOUBLE_CHOICES.contains(&double), "{name}: {double:?}");
            assert!(Quotes::SINGLE_CHOICES.contains(&single), "{name}: {single:?}");
        }
    }

    #[test]
    fn closing_quote_equal_to_other_kinds_opening_quote_still_closes() {
        let q = Quotes { double: ['”', '”'], single: ['‘', '’'] };
        assert_eq!(quoted(q, "'\"a\"'"), "‘”a”’");
        let q = Quotes { double: ['"', '"'], single: ['‘', '’'] };
        assert_eq!(quoted(q, "'\"a\"'"), "‘\"a\"’");
        assert_eq!(quoted(q, "\"'a'\""), "\"‘a’\"");
    }

    #[test]
    fn bleed_grows_the_artboard() {
        let s = DocSetup { bleed: [9.0, 9.0, 4.0, 2.0], ..Default::default() };
        assert_eq!(s.bleed_rect(Rect::new(0.0, 0.0, 100.0, 50.0)), Rect::new(-4.0, -9.0, 102.0, 59.0));
        assert!(s.has_bleed() && !DocSetup::default().has_bleed());
    }

    #[test]
    fn keep_in_range_replaces_non_finite_type_values() {
        let mut s = DocSetup::default();
        s.superscript.size = f64::NAN;
        s.superscript.position = f64::INFINITY;
        s.subscript.size = f64::NEG_INFINITY;
        s.subscript.position = f64::NAN;
        s.small_caps_size = f64::NAN;
        s.keep_in_range();
        for v in [s.superscript.size, s.superscript.position, s.subscript.size, s.subscript.position, s.small_caps_size] {
            assert!(v.is_finite(), "{v}");
        }
    }

    #[test]
    fn presets_and_defaults() {
        let d = DocSetup::default();
        assert_eq!(d.grid_colors_name(), "Light");
        assert_eq!(d.flattener(), "Medium Resolution");
        assert_eq!(Background::parse("WHITE"), Some(Background::White));
        assert_eq!(GridSize::parse("LARGE"), Some(GridSize::Large));
        assert_eq!(ExportText::parse("appearance"), Some(ExportText::Appearance));
        // A partial setup fills in the rest.
        let s: DocSetup = serde_json::from_str(r#"{"bleed":[1,2,3,4]}"#).unwrap();
        assert_eq!(s, DocSetup { bleed: [1.0, 2.0, 3.0, 4.0], ..DocSetup::default() });
    }
}
