use std::sync::Arc;

use crate::mojikumi_names::known;

use super::char_style::CharStyle;
use super::kinsoku_set::KinsokuSet;
use super::mojikumi_set::MojikumiSet;
use super::tabs_lists::{LIST_HANGING_INDENT, ParaList, TabStop};
use super::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Justify {
    /// Align to the start of each paragraph's direction ([`ParaStyle::direction`]): left for
    /// left-to-right paragraphs, right for right-to-left ones. New type's alignment.
    Auto,
    #[default]
    Left,
    Center,
    Right,
    JustifyLeft,
    JustifyCenter,
    JustifyRight,
    JustifyAll,
}

/// Paragraph composer (Paragraph panel menu): how lines are broken, whether complex scripts (Indic,
/// Arabic, Hebrew) are shaped, and whether right-to-left text is put in reading order. `SingleLine`,
/// `EveryLine` and `Balanced` are the Middle Eastern & South Asian composers: they shape complex
/// scripts with the font's layout tables and order each horizontal line by the bidirectional
/// algorithm (UAX #9; the characters of a vertical line stay in typed order), and are what
/// documents saved before the other composers existed use. The `Standard`
/// composers break lines the same way but set a complex script glyph by glyph as the font maps its
/// characters, with no conjuncts, marks placed or joining forms: what fonts that keep a script's
/// glyphs on Latin character codes (legacy ANSI Indic fonts) need. They set each line in typed order
/// from left to right, whatever its characters are, and draw a bracket as it is typed: what text that
/// is stored in the order it is drawn needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Composer {
    /// Middle Eastern & South Asian Single-line Composer: break each line as soon as it is full.
    SingleLine,
    /// Middle Eastern & South Asian Every-line Composer: total fit over the whole paragraph
    /// (Illustrator's default): justified lines get even word spacing, ragged lines an even rag.
    #[default]
    EveryLine,
    /// Standard Single-line Composer: [`Composer::SingleLine`]'s breaks, complex scripts not shaped.
    StandardSingleLine,
    /// Standard Every-line Composer: [`Composer::EveryLine`]'s breaks, complex scripts not shaped.
    StandardEveryLine,
    /// Middle Eastern & South Asian Balanced Composer: [`Composer::EveryLine`]'s total fit, with
    /// the lines of ragged text, the last one too, as close to the same length as they can be.
    Balanced,
    /// Standard Balanced Composer: [`Composer::Balanced`]'s breaks, complex scripts not shaped.
    StandardBalanced,
}

impl Composer {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Does this composer break lines one at a time (as opposed to a total fit)?
    pub fn is_single_line(self) -> bool {
        matches!(self, Self::SingleLine | Self::StandardSingleLine)
    }

    /// Does this composer shape complex scripts and put right-to-left text in reading order
    /// ([`Composer::SingleLine`], [`Composer::EveryLine`], [`Composer::Balanced`])?
    pub fn shapes_complex_scripts(self) -> bool {
        matches!(self, Self::SingleLine | Self::EveryLine | Self::Balanced)
    }

    /// Does this composer balance the lengths of ragged lines?
    pub fn is_balanced(self) -> bool {
        matches!(self, Self::Balanced | Self::StandardBalanced)
    }

    /// The same shaping with the other line breaking (`single_line`: one line at a time).
    pub fn with_breaking(self, single_line: bool) -> Self {
        match (single_line, self.shapes_complex_scripts()) {
            (true, true) => Self::SingleLine,
            (true, false) => Self::StandardSingleLine,
            (false, true) => Self::EveryLine,
            (false, false) => Self::StandardEveryLine,
        }
    }
}

/// A paragraph's hyphenation options (Paragraph panel menu › Hyphenation…): which words automatic
/// hyphenation may break, where, and on how many lines in a row. Saved only when they differ from
/// the defaults: words longer than 5 letters, 3 letters on each side of the hyphen, no hyphen
/// limit, no hyphenation zone, and capitalized words hyphenated.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HyphenationOptions {
    /// Words Longer Than: only words with more letters than this are hyphenated.
    pub words_longer_than: u32,
    /// After First: the fewest letters a word keeps before the hyphen.
    pub after_first: u32,
    /// Before Last: the fewest letters a word keeps after the hyphen.
    pub before_last: u32,
    /// Hyphen Limit: the most consecutive lines that automatic hyphenation may end with a hyphen;
    /// 0 sets no limit.
    pub hyphen_limit: u32,
    /// Hyphenation Zone (pt): with the Single-line Composer, a line whose text before the next
    /// word already ends within this distance of its right edge breaks before that word instead
    /// of hyphenating it. 0 allows every hyphenation.
    pub zone: f64,
    /// Hyphenate Capitalized Words: when it is off, words that start with a capital letter are not
    /// hyphenated. Words in capitals only are never hyphenated.
    pub capitalized: bool,
}

impl Default for HyphenationOptions {
    fn default() -> Self {
        Self { words_longer_than: 5, after_first: 3, before_last: 3, hyphen_limit: 0, zone: 0.0, capitalized: true }
    }
}

/// How a justified line holding a single word is set ([`JustificationOptions::single_word`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SingleWordJustify {
    /// Spread across the line, between its letters.
    #[default]
    FullJustify,
    AlignLeft,
    AlignCenter,
    AlignRight,
}

/// A paragraph's justification options (Paragraph panel menu › Justification…), in percent.
///
/// Each spacing has a Minimum, a Desired and a Maximum value (`[min, desired, max]`). Desired
/// applies to every line of the paragraph, justified or not: word spaces are that share of the
/// font's word space, each letter is followed by that share of a word space, and glyphs are that
/// wide. Justified lines may vary them between Minimum and Maximum to fill the measure. Saved only
/// when they differ from the defaults: word spacing 80/100/133, letter spacing 0/0/0, glyph
/// scaling 100/100/100, Auto Leading 120 and Full Justify.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JustificationOptions {
    /// Word Spacing, percent of the font's word space (0..1000).
    pub word_spacing: [f64; 3],
    /// Letter Spacing, percent of the font's word space added after each letter (-100..500).
    pub letter_spacing: [f64; 3],
    /// Glyph Scaling, percent of the glyphs' width (50..200).
    pub glyph_scaling: [f64; 3],
    /// Auto Leading: the leading of characters whose leading is Auto, in percent of their size
    /// (0..500).
    pub auto_leading: f64,
    /// Single Word Justification: how a justified line holding one word is set.
    pub single_word: SingleWordJustify,
}

impl JustificationOptions {
    /// Word Spacing's range (percent).
    pub const WORD_SPACING: (f64, f64) = (0.0, 1000.0);
    /// Letter Spacing's range (percent).
    pub const LETTER_SPACING: (f64, f64) = (-100.0, 500.0);
    /// Glyph Scaling's range (percent).
    pub const GLYPH_SCALING: (f64, f64) = (50.0, 200.0);
    /// Auto Leading's range (percent).
    pub const AUTO_LEADING: (f64, f64) = (0.0, 500.0);

    /// Are Desired word spacing, letter spacing and glyph scaling the defaults (nothing to change
    /// in a line's natural widths)?
    pub fn desired_is_default(&self) -> bool {
        let d = Self::default();
        self.word_spacing[1] == d.word_spacing[1] && self.letter_spacing[1] == d.letter_spacing[1] && self.glyph_scaling[1] == d.glyph_scaling[1]
    }

    /// Keeps options read from a file to what `text.setFormat` can set: a value that is not a
    /// finite number becomes its default, every value is clamped to its range, and a Minimum,
    /// Desired and Maximum out of order go back to their defaults together.
    pub fn keep_in_range(&mut self) {
        let d = Self::default();
        for (v, dv, (lo, hi)) in [
            (&mut self.word_spacing, d.word_spacing, Self::WORD_SPACING),
            (&mut self.letter_spacing, d.letter_spacing, Self::LETTER_SPACING),
            (&mut self.glyph_scaling, d.glyph_scaling, Self::GLYPH_SCALING),
        ] {
            for (x, dx) in v.iter_mut().zip(dv) {
                *x = if x.is_finite() { x.clamp(lo, hi) } else { dx };
            }
            if !(v[0] <= v[1] && v[1] <= v[2]) {
                *v = dv;
            }
        }
        let (lo, hi) = Self::AUTO_LEADING;
        self.auto_leading = if self.auto_leading.is_finite() { self.auto_leading.clamp(lo, hi) } else { d.auto_leading };
    }

    /// A paragraph's leading for characters of `size` whose leading is Auto.
    pub fn auto_leading_for(&self, size: f64) -> f64 {
        size * self.auto_leading / 100.0
    }
}

impl Default for JustificationOptions {
    fn default() -> Self {
        Self {
            word_spacing: [80.0, 100.0, 133.0],
            letter_spacing: [0.0, 0.0, 0.0],
            glyph_scaling: [100.0, 100.0, 100.0],
            auto_leading: 120.0,
            single_word: SingleWordJustify::FullJustify,
        }
    }
}

/// Insert Kashidas (Paragraph panel): how long the kashidas are that lengthen the Arabic words of
/// a justified paragraph's lines. A kashida is a tatweel (U+0640) drawn between a word's last pair
/// of joined letters, at most one in each word. Short, Medium and Long kashidas are at most a quarter
/// of an em, half an em and an em long; a Stylistic kashida is a row of whole tatweels as the font
/// draws them, at most an em long.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kashida {
    /// No kashidas: justified lines widen their word spaces.
    #[default]
    None,
    Short,
    Medium,
    Long,
    Stylistic,
}

impl Kashida {
    /// The longest kashida, in ems of the letter that follows it in the text; 0 for None.
    pub fn max_em(self) -> f64 {
        match self {
            Kashida::None => 0.0,
            Kashida::Short => 0.25,
            Kashida::Medium => 0.5,
            Kashida::Long | Kashida::Stylistic => 1.0,
        }
    }
}

/// Paragraph attributes (the Paragraph panel).
///
/// Saved through [`ParaStyleFile`], which keeps files with text openable by builds from before
/// [`Justify::Auto`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "ParaStyleFile", into = "ParaStyleFile")]
pub struct ParaStyle {
    pub justify: Justify,
    pub left_indent: f64,
    pub right_indent: f64,
    pub first_line_indent: f64,
    pub space_before: f64,
    pub space_after: f64,
    pub hyphenate: bool,
    /// The limits automatic hyphenation keeps to (Paragraph panel menu › Hyphenation…).
    pub hyphenation: HyphenationOptions,
    /// Word and letter spacing, glyph scaling, Auto Leading and Single Word Justification
    /// (Paragraph panel menu › Justification…).
    pub justification: JustificationOptions,
    /// Line breaking: Single-line or Every-line Composer.
    pub composer: Composer,
    /// Tab stops (Tabs panel), sorted by position.
    pub tabs: Vec<TabStop>,
    /// Distance between implicit tab stops; None keeps the standard half-inch grid.
    pub default_tab_interval: Option<f64>,
    /// Bullets (Paragraph panel): the list the paragraph is in; None for a paragraph that is not
    /// in a list.
    pub list: Option<ParaList>,
    /// Paragraph style (Paragraph Styles panel) these attributes come from; None = Normal.
    pub style_name: Option<String>,
    /// Japanese composition: the spacing of punctuation (Paragraph panel › Mojikumi). Type made
    /// with the Type tools and `text.create` takes [`Mojikumi::LineEndHalf`]; documents from before
    /// it and imported text (already set) keep [`Mojikumi::None`].
    pub mojikumi: Mojikumi,
    /// A copy of the named custom set, carried with the paragraph and its styles.
    /// The file also stores the closest preset for older apps.
    pub mojikumi_set: Option<Arc<MojikumiSet>>,
    /// Spacing between Japanese and Latin text in thousandths of a Japanese em.
    /// Each unset side uses the selected Mojikumi set.
    pub mojikumi_before_roman: Option<u16>,
    pub mojikumi_after_roman: Option<u16>,
    /// Paragraph direction (Paragraph panel): the base direction of each paragraph for
    /// bidirectional text (UAX #9). None: from each paragraph's first strong character (Hebrew or
    /// Arabic: right to left). With a Standard [`Self::composer`] it only picks the side that
    /// [`Justify::Auto`] aligns the paragraph to. With Auto, vertical type on a path starts at the
    /// start bracket regardless of paragraph direction.
    pub direction: Option<ParaDirection>,
    /// How leading is measured (Paragraph panel menu): from baseline to baseline, or from the top
    /// of one line's ideographic em box to the next.
    pub leading_model: LeadingModel,
    /// Hanging punctuation (Paragraph panel menu › Burasagari): the Kinsoku Set's hanging
    /// punctuation ending a line may stand outside the frame. New type takes [`Burasagari::Standard`]; documents from before
    /// it and imported text keep [`Burasagari::None`], except legacy `.ai` type with binding
    /// punctuation on, which opens with [`Burasagari::Forced`].
    pub burasagari: Burasagari,
    /// Kinsoku (Paragraph panel › Kinsoku Set): which Japanese characters may not start or end a
    /// line.
    pub kinsoku: Kinsoku,
    /// A custom Kinsoku Shori set (Type › Kinsoku Shori Settings…) chosen in Kinsoku Set: a copy of
    /// the document's set of that name, which takes the place of [`Self::kinsoku`]. A paragraph
    /// with one keeps [`Kinsoku::Hard`] in `kinsoku`, which builds without custom sets read.
    pub kinsoku_set: Option<Arc<KinsokuSet>>,
    /// Kinsoku Shori Type (Paragraph panel menu): how a line keeps those characters off its start
    /// and end, by pushing them in onto the line or out to the next one. No effect without kinsoku.
    pub kinsoku_type: KinsokuShoriType,
    /// Bunri-Kinshi (Paragraph panel menu): a line never breaks inside an inseparable pair (two em
    /// dashes, two ellipses, two two-dot leaders, a vertical kana repeat mark's two halves). Kept
    /// with kinsoku None, where it has no effect. Off by default.
    pub bunri_kinshi: bool,
    /// Kurikaeshi Moji Shori (Paragraph panel menu): a repeat mark (々, ゝ, ゞ, ヽ or ヾ) that starts
    /// a line is drawn as the character it repeats, and the text keeps the mark. Off by default.
    pub kurikaeshi_moji_shori: bool,
    /// Roman Hanging Punctuation (Paragraph panel menu): quotation marks, hyphens, full stops and
    /// commas starting or ending a line hang outside the margin, and asterisks, tildes, ellipses,
    /// dashes, colons and semicolons hang by half. East Asian punctuation hangs by burasagari.
    pub roman_hanging: bool,
    /// Insert Kashidas (Paragraph panel): justified lines lengthen their Arabic words with
    /// kashidas before they widen their word spaces.
    pub kashida: Kashida,
    /// Korean Line Break Anywhere (Paragraph panel menu): a line may break between any two Hangul
    /// syllables. Off, a Korean word (the characters between spaces, when any of them is Hangul)
    /// breaks only at its spaces and punctuation, or where it is wider than the line. New type and
    /// imported text have it off; paragraphs saved before it existed open with it on, the line
    /// breaks they were laid out with.
    pub korean_line_break_anywhere: bool,
}

impl ParaStyle {
    /// The attributes a text object saved without `para` reads with: the defaults, with Korean
    /// Line Break Anywhere on, as a saved paragraph without that field reads.
    pub(crate) fn omitted() -> Self {
        Self { korean_line_break_anywhere: true, ..Self::default() }
    }

    /// Keeps the indents and the space before and after to -[`crate::MAX_COORD`] to
    /// [`crate::MAX_COORD`], and the tab stop positions to 0 to 100,000 pt, the range
    /// `text.tabs.set` takes. A value outside its range becomes the nearer end, and one that is
    /// not a number becomes 0.
    pub fn keep_spacing_in_range(&mut self) {
        let within = |v: f64, lo: f64, hi: f64| if v.is_nan() { 0.0 } else { v.clamp(lo, hi) };
        for v in [&mut self.left_indent, &mut self.right_indent, &mut self.first_line_indent, &mut self.space_before, &mut self.space_after] {
            *v = within(*v, -crate::MAX_COORD, crate::MAX_COORD);
        }
        for t in &mut self.tabs {
            t.position = within(t.position, 0.0, 100_000.0);
        }
    }

    /// Multiplies the paragraph's distances by the scale of its type: the ones along its lines
    /// (indents, tab stops and the distance between implicit ones, the hyphenation zone) by `along`,
    /// and the space before and after by `between`. A list level's own indent has a fixed size, so
    /// the left indent takes the rest of what the level's text moves by.
    pub(super) fn scale_lengths(&mut self, along: f64, between: f64) {
        let near = super::round_drawn_length;
        let level = self.list.map_or(0.0, |l| l.level_indent());
        // Round the effective distance before removing the retained list contribution.
        // An across-line-only scale must leave the stored indent exactly as it was.
        if along != 1.0 {
            self.left_indent = near((self.left_indent + level) * along) - level;
        }
        let interval = near(self.tab_interval() * along);
        self.default_tab_interval = (interval != super::DEFAULT_TAB_INTERVAL).then_some(interval);
        for v in [&mut self.right_indent, &mut self.first_line_indent, &mut self.hyphenation.zone] {
            *v = near(*v * along);
        }
        for v in [&mut self.space_before, &mut self.space_after] {
            *v = near(*v * between);
        }
        for tab in &mut self.tabs {
            tab.position = near(tab.position * along);
        }
    }

    /// Spacing before and after Latin text, in thousandths of a Japanese em. BetaGumi's own spacing
    /// is the one next to a letter ([`Self::mojikumi_digit_spacing`]).
    pub fn mojikumi_roman_spacing(&self) -> (u16, u16) {
        let preset = match self.mojikumi {
            Mojikumi::None | Mojikumi::YakumonoZenkaku | Mojikumi::GyomatsuYakumonoZenkakuOrHankaku | Mojikumi::TsumeGumi => 0,
            Mojikumi::BetaGumi => 125,
            Mojikumi::LineEndHalf | Mojikumi::YakumonoHankaku | Mojikumi::GyomatsuYakumonoHankaku | Mojikumi::GyomatsuYakumonoZenkaku => 250,
        };
        (self.mojikumi_before_roman.unwrap_or(preset).min(1000), self.mojikumi_after_roman.unwrap_or(preset).min(1000))
    }

    /// Spacing before and after a Latin digit: as [`Self::mojikumi_roman_spacing`], without BetaGumi's
    /// own spacing.
    pub fn mojikumi_digit_spacing(&self) -> (u16, u16) {
        let (before, after) = self.mojikumi_roman_spacing();
        let digit = |own: Option<u16>, spacing| if own.is_none() && self.mojikumi == Mojikumi::BetaGumi { 0 } else { spacing };
        (digit(self.mojikumi_before_roman, before), digit(self.mojikumi_after_roman, after))
    }

    /// The paragraph style attributes as a reusable text-style definition, including defaults
    /// omitted by saved paragraph JSON but understood by paraStyle.apply.
    pub fn style_attrs(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut attrs = match serde_json::to_value(self) {
            Ok(serde_json::Value::Object(attrs)) => attrs,
            _ => serde_json::Map::new(),
        };
        if attrs.remove("justify_auto") == Some(serde_json::Value::Bool(true)) {
            attrs.insert("justify".into(), serde_json::Value::String("Auto".into()));
        }
        attrs.remove("style_name");
        for (key, value) in [
            ("hyphenation", serde_json::json!(self.hyphenation)),
            ("justification", serde_json::json!(self.justification)),
            ("composer", serde_json::json!(self.composer)),
            ("tabs", serde_json::json!(self.tabs)),
            ("default_tab_interval", serde_json::json!(self.default_tab_interval)),
            ("list", serde_json::json!(self.list)),
            ("mojikumi", serde_json::json!(self.mojikumi)),
            ("mojikumi_set", serde_json::json!(self.mojikumi_set)),
            ("mojikumi_before_roman", serde_json::json!(self.mojikumi_before_roman)),
            ("mojikumi_after_roman", serde_json::json!(self.mojikumi_after_roman)),
            ("direction", serde_json::json!(self.direction)),
            ("leading_model", serde_json::json!(self.leading_model)),
            ("burasagari", serde_json::json!(self.burasagari)),
            ("kinsoku", serde_json::json!(self.kinsoku)),
            ("kinsoku_set", serde_json::json!(self.kinsoku_set)),
            ("kinsoku_type", serde_json::json!(self.kinsoku_type)),
            ("bunri_kinshi", serde_json::json!(self.bunri_kinshi)),
            ("kurikaeshi_moji_shori", serde_json::json!(self.kurikaeshi_moji_shori)),
            ("roman_hanging", serde_json::json!(self.roman_hanging)),
            ("kashida", serde_json::json!(self.kashida)),
            ("korean_line_break_anywhere", serde_json::json!(self.korean_line_break_anywhere)),
        ] {
            attrs.insert(key.into(), value);
        }
        attrs
    }

    /// The implicit tab grid, falling back for invalid saved distances.
    pub fn tab_interval(&self) -> f64 {
        self.default_tab_interval.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(super::DEFAULT_TAB_INTERVAL)
    }

    /// Does kinsoku apply: a custom set, or a Kinsoku Set other than None?
    pub fn kinsoku_on(&self) -> bool {
        self.kinsoku_set.is_some() || self.kinsoku != Kinsoku::None
    }

    /// The name Kinsoku Set shows: the custom set's, or None, Hard or Soft.
    pub fn kinsoku_name(&self) -> &str {
        match (&self.kinsoku_set, self.kinsoku) {
            (Some(set), _) => &set.name,
            (None, Kinsoku::None) => "None",
            (None, Kinsoku::Hard) => "Hard",
            (None, Kinsoku::Soft) => "Soft",
        }
    }

    /// The left indent the layout sets the paragraph at: its left indent, and for a paragraph in a
    /// list at a level past the first, [`ParaList::level_indent`] more.
    pub fn laid_out_left_indent(&self) -> f64 {
        self.left_indent + self.list.map_or(0.0, |l| l.level_indent())
    }

    /// Gives a paragraph that joins a list the hanging indent ([`LIST_HANGING_INDENT`]), when its
    /// left and first-line indents are both 0.
    pub fn add_list_indent(&mut self) {
        if self.left_indent == 0.0 && self.first_line_indent == 0.0 {
            self.left_indent = LIST_HANGING_INDENT;
            self.first_line_indent = -LIST_HANGING_INDENT;
        }
    }

    /// Takes the hanging indent [`ParaStyle::add_list_indent`] gives from a paragraph that leaves
    /// its list: both indents become 0 when they are exactly that indent, and stay otherwise.
    pub fn remove_list_indent(&mut self) {
        if self.left_indent == LIST_HANGING_INDENT && self.first_line_indent == -LIST_HANGING_INDENT {
            self.left_indent = 0.0;
            self.first_line_indent = 0.0;
        }
    }

    /// The leading of characters styled `st` in this paragraph, as the layout sets it: their own
    /// leading, or for Auto leading the paragraph's Justification › Auto Leading share of their
    /// size (exactly [`CharStyle::effective_leading`] at the default 120%, or when the share is
    /// not a finite number).
    pub fn effective_leading(&self, st: &CharStyle) -> f64 {
        let auto = self.justification.auto_leading;
        if st.leading.is_some() || auto == JustificationOptions::default().auto_leading {
            return st.effective_leading();
        }
        let l = self.justification.auto_leading_for(st.size);
        if l.is_finite() { l } else { st.effective_leading() }
    }
}

/// [`ParaStyle`] as saved. [`Justify::Auto`] is written as the alignment it has in the paragraph
/// direction (`Right` for right to left, else `Left`) with `justify_auto` set: builds without Auto
/// read the alignment and ignore the flag, and builds with it read Auto back.
#[derive(Serialize, Deserialize)]
struct ParaStyleFile {
    #[serde(default)]
    justify: Justify,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    justify_auto: bool,
    #[serde(default)]
    left_indent: f64,
    #[serde(default)]
    right_indent: f64,
    #[serde(default)]
    first_line_indent: f64,
    #[serde(default)]
    space_before: f64,
    #[serde(default)]
    space_after: f64,
    #[serde(default)]
    hyphenate: bool,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    hyphenation: HyphenationOptions,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    justification: JustificationOptions,
    #[serde(default, skip_serializing_if = "Composer::is_default")]
    composer: Composer,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tabs: Vec<TabStop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_tab_interval: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list: Option<ParaList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style_name: Option<String>,
    #[serde(default, skip_serializing_if = "Mojikumi::is_none")]
    mojikumi: Mojikumi,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mojikumi_set: Option<Arc<MojikumiSet>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mojikumi_before_roman: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mojikumi_after_roman: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direction: Option<ParaDirection>,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    leading_model: LeadingModel,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    burasagari: Burasagari,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    kinsoku: Kinsoku,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kinsoku_set: Option<Arc<KinsokuSet>>,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    kinsoku_type: KinsokuShoriType,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    bunri_kinshi: bool,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    kurikaeshi_moji_shori: bool,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    roman_hanging: bool,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    kashida: Kashida,
    /// Written only when off: a paragraph saved without it was laid out breaking between Hangul
    /// syllables.
    #[serde(default = "crate::yes", skip_serializing_if = "crate::skip::is_true")]
    korean_line_break_anywhere: bool,
}

impl From<ParaStyle> for ParaStyleFile {
    fn from(p: ParaStyle) -> Self {
        let justify_auto = p.justify == Justify::Auto;
        let justify = match p.justify {
            Justify::Auto if p.direction == Some(ParaDirection::RightToLeft) => Justify::Right,
            Justify::Auto => Justify::Left,
            j => j,
        };
        let ParaStyle {
            left_indent,
            right_indent,
            first_line_indent,
            space_before,
            space_after,
            hyphenate,
            hyphenation,
            justification,
            composer,
            tabs,
            default_tab_interval,
            list,
            style_name,
            mojikumi,
            mojikumi_set,
            mojikumi_before_roman,
            mojikumi_after_roman,
            direction,
            leading_model,
            burasagari,
            kinsoku,
            kinsoku_set,
            kinsoku_type,
            bunri_kinshi,
            kurikaeshi_moji_shori,
            roman_hanging,
            kashida,
            korean_line_break_anywhere,
            ..
        } = p;
        Self {
            justify,
            justify_auto,
            left_indent,
            right_indent,
            first_line_indent,
            space_before,
            space_after,
            hyphenate,
            hyphenation,
            justification,
            composer,
            tabs,
            default_tab_interval,
            list,
            style_name,
            mojikumi: mojikumi_set.as_ref().map_or(mojikumi, |set| known(set.base).unwrap_or(set.base)),
            mojikumi_set,
            mojikumi_before_roman,
            mojikumi_after_roman,
            direction,
            leading_model,
            burasagari,
            kinsoku,
            kinsoku_set,
            kinsoku_type,
            bunri_kinshi,
            kurikaeshi_moji_shori,
            roman_hanging,
            kashida,
            korean_line_break_anywhere,
        }
    }
}

impl From<ParaStyleFile> for ParaStyle {
    fn from(f: ParaStyleFile) -> Self {
        let justify = if f.justify_auto { Justify::Auto } else { f.justify };
        let mut justification = f.justification;
        justification.keep_in_range();
        let ParaStyleFile {
            left_indent,
            right_indent,
            first_line_indent,
            space_before,
            space_after,
            hyphenate,
            hyphenation,
            composer,
            tabs,
            default_tab_interval,
            list,
            style_name,
            mojikumi,
            mojikumi_set,
            mojikumi_before_roman,
            mojikumi_after_roman,
            direction,
            leading_model,
            burasagari,
            kinsoku,
            kinsoku_set,
            kinsoku_type,
            bunri_kinshi,
            kurikaeshi_moji_shori,
            roman_hanging,
            kashida,
            korean_line_break_anywhere,
            ..
        } = f;
        // A set whose saved name can't name a custom set (None, Hard or Soft, say) is read as no set:
        // the paragraph keeps its Kinsoku Set. A paragraph with a custom set keeps Hard, so one read
        // with None or Soft (a paragraph style written before custom sets, applied over one) has no
        // custom set.
        let kinsoku_set = kinsoku_set.filter(|s| !s.name.is_empty() && kinsoku == Kinsoku::Hard);
        Self {
            justify,
            left_indent,
            right_indent,
            first_line_indent,
            space_before,
            space_after,
            hyphenate,
            hyphenation,
            justification,
            composer,
            tabs,
            default_tab_interval,
            list,
            style_name,
            mojikumi: mojikumi_set.as_ref().map_or(mojikumi, |set| set.base),
            mojikumi_set,
            mojikumi_before_roman,
            mojikumi_after_roman,
            direction,
            leading_model,
            burasagari,
            kinsoku,
            kinsoku_set,
            kinsoku_type,
            bunri_kinshi,
            kurikaeshi_moji_shori,
            roman_hanging,
            kashida,
            korean_line_break_anywhere,
        }
    }
}

/// A paragraph's base direction ([`ParaStyle::direction`]), or the direction characters are set
/// in ([`CharStyle::char_direction`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParaDirection {
    LeftToRight,
    RightToLeft,
}

/// How a paragraph's leading is measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeadingModel {
    /// From one line's baseline to the next's: a line's leading is the space above it, and area
    /// type's first baseline follows Area Type Options › First Baseline.
    #[default]
    RomanBaseline,
    /// From the top of one line's ideographic em box (the right side, in vertical type) to the
    /// next's: a line's leading is the space below it, and area type's first line touches the top
    /// of the frame. Japanese layout's usual model.
    EmBoxTop,
}

/// How Japanese punctuation is spaced (JLREQ 3.1). Full-width punctuation is half a glyph and half
/// a space: an opening bracket's space before it, a closing bracket's, a comma's or a full stop's
/// after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mojikumi {
    /// Every character takes its full advance.
    #[default]
    None,
    /// Consecutive punctuation shares one half-em space (JLREQ 3.1.4), and a closing bracket,
    /// comma or full stop ending a line is set half width.
    LineEndHalf,
    /// YakumonoHankaku: every opening and closing bracket, comma and full stop is set half width,
    /// a middle dot loses a quarter em on each side, and a quarter em separates Japanese and Latin
    /// letters or digits.
    YakumonoHankaku,
    /// GyomatsuYakumonoHankaku: punctuation keeps its full width, except that an opening bracket
    /// starting a line is set flush with the line's start, a closing bracket, comma or full stop
    /// ending a line is set half width and a middle dot ending a line loses the quarter em after
    /// it; a quarter em separates Japanese and Latin letters or digits.
    GyomatsuYakumonoHankaku,
    /// GyomatsuYakumonoZenkaku: punctuation keeps its full width at a line's end too; a quarter em
    /// separates Japanese and Latin letters or digits.
    GyomatsuYakumonoZenkaku,
    /// YakumonoZenkaku: punctuation keeps its full width, with no added space between Japanese and
    /// Latin text.
    YakumonoZenkaku,
    /// GyomatsuYakumonoZenkakuOrHankaku: a closing bracket, comma or full stop ending a line keeps
    /// its full width where the line has room for it and is set half width where it has not, an
    /// opening bracket starting a line is set flush, and no space is added between Japanese and
    /// Latin text. The space around punctuation inside a line follows [`Mojikumi::pair_spacing`],
    /// as with the two sets below.
    GyomatsuYakumonoZenkakuOrHankaku,
    /// TsumeGumi: punctuation is set half width without the space around it, except an eighth of an
    /// em after a full stop inside a line that no middle dot or closing mark follows, and no space is
    /// added between Japanese and Latin text.
    TsumeGumi,
    /// BetaGumi: as GyomatsuYakumonoZenkakuOrHankaku, with an eighth of an em between Japanese and
    /// Latin letters, a full stop that keeps an eighth of an em after it unless a middle dot or a
    /// closing mark follows, and brackets that close up before commas do.
    BetaGumi,
}

impl Mojikumi {
    pub fn is_none(&self) -> bool {
        *self == Mojikumi::None
    }
}

/// Which Japanese characters may not start or end a line (kinsoku shori).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kinsoku {
    /// No kinsoku: a line may break between any two characters that allow a break.
    None,
    /// Closing brackets, commas, full stops, iteration marks, the prolonged sound mark, small
    /// kana and the like don't start a line; opening brackets don't end one.
    #[default]
    Hard,
    /// As Hard, except that 々, the prolonged sound mark ー and small kana may start a line
    /// (JLREQ's level 3 line-breaking rules, Appendix C.3).
    Soft,
}

/// How a line keeps the characters [`Kinsoku`] rules out of its start and end (Kinsoku Shori
/// Type). Pushing in sets the characters that would start the next line (or that an opening
/// bracket ending this line would pull with it) on this line, with the line's gaps next to CJK
/// characters closed to make room, each by the same share of the em of the character before it
/// and by at most a tenth of that em; pushing out moves the character before them to the next
/// line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KinsokuShoriType {
    /// Push in when the line can close up enough, else push out.
    PushInFirst,
    /// Push out, unless that would leave the line more than an em short (of the character before
    /// the break): then push in when the line can close up enough.
    PushOutFirst,
    /// Always push out; never push in.
    #[default]
    PushOutOnly,
}

/// Hanging punctuation (burasagari): hanging punctuation ending a line stands outside the line's
/// measure, in the space its punctuation spacing gives it (half width with Line-end Punctuation
/// Half Width). With the built-in Kinsoku Sets that is an East Asian comma or full stop
/// (、。，．､｡), and closing brackets and Latin punctuation don't hang; a custom Kinsoku Set hangs
/// the characters in its hanging category. Shown as None / Regular / Force.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Burasagari {
    /// A comma or full stop that doesn't fit goes to the next line with the character before it.
    #[default]
    None,
    /// Hanging punctuation that doesn't fit hangs outside the line; punctuation that fits stays
    /// inside.
    Standard,
    /// Hanging punctuation ending a line always hangs, and the rest of the line fills the measure.
    Forced,
}

/// Area Type Options "First Baseline" offset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirstBaseline {
    /// The tallest glyph ascent touches the frame top (Illustrator's default).
    #[default]
    Ascent,
    CapHeight,
    XHeight,
    /// The first line's leading.
    Leading,
    /// The top of the first line's ideographic em box touches the frame top.
    EmBoxHeight,
    /// Exactly `first_baseline_min` below the top.
    Fixed,
}
