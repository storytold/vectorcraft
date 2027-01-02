//! Shaping: text runs -> positioned glyphs in points (before line breaking).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use unicode_bidi::Level;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

use craft_font_cmap::CharacterMap;
use harfrust::{Direction, Feature, Tag};
use kurbo::Shape;
use skrifa::MetadataProvider;
use skrifa::instance::Size;
use vectorcraft_doc::color::Color;
use vectorcraft_doc::text::{INLINE_CHAR, MAX_AKI, MAX_TSUME};
use vectorcraft_doc::{CharStyle, Digits, InlineArt, OpticalSpacing, SourceSpacing, TextObject, TextRun};

use crate::features::{OtFeatures, ligatures_suppressed_by};
use crate::fontdb::{FontDb, FontFace};
use crate::layout::MirroredBytes;
use crate::shaper_rules::ShaperRules;

/// A shaped glyph with all character-style effects resolved, in points (y down).
#[derive(Clone, Debug)]
pub(crate) struct SGlyph {
    pub face: Arc<FontFace>,
    pub gid: u32,
    /// Byte offset of the cluster in the plain text, and its length in bytes.
    pub byte: usize,
    pub len: usize,
    pub run: usize,
    /// Advance in points (tracking, manual kerning and horizontal scale applied).
    pub adv: f64,
    /// The glyph was shaped without an advance of its own, as a mark on its cluster's letter is.
    pub mark: bool,
    /// The tracking `adv` holds after the glyph's character, in points: on the last glyph of its
    /// cluster, 0 on the others. An aligned line leaves its last character's out of its width
    /// ([`crate::layout`]).
    pub tracking: f64,
    /// Offset from the pen position, y down.
    pub dx: f64,
    pub dy: f64,
    /// Right to left: the run's manual kerning, which moves the glyph right along the baseline,
    /// outside its Character Rotation; with whole-point advances, the difference the kerning makes
    /// to the cluster's rounded advance. Left to right and in vertical type: the space before a
    /// line's first character ([`CharStyle::kerning_before`]), which moves it along the line the
    /// same way. Insert Aki ([`aki`]) adds the space before the cluster in reading order: left to
    /// right and in vertical type the Aki Left, right to left the Aki Right. A turned cluster also
    /// moves by the font's pair kerning with the character before it. 0 otherwise.
    pub kern_shift: f64,
    /// The Insert Aki `kern_shift` holds, in points, on every glyph of its cluster.
    pub aki_shift: f64,
    /// The Insert Aki Left and Right `adv` holds, in points: on the last glyph of its cluster, 0
    /// on the others. Justification does not stretch or narrow it.
    pub aki: f64,
    /// The space Tsume took before the cluster's ink, in points, on every glyph of
    /// its cluster: `dx` is that much smaller.
    pub tsume_shift: f64,
    /// The space Tsume took out of `adv`, in points: on the last glyph of its cluster, 0 on the
    /// others.
    pub tsume: f64,
    /// Outline scale (font units -> points).
    pub sx: f64,
    pub sy: f64,
    /// The em the glyph's spacing is measured in, unscaled in vertical type. In a paragraph's lines
    /// it is at the Desired glyph scaling. Mojikumi's space between characters without space of
    /// their own is a share of it.
    pub spacing_em: f64,
    /// The tracking, manual kerning, space before a line's first character and Insert Aki `adv`
    /// holds as shaped, in points: on the last glyph of its cluster, 0 on the others.
    pub spacing: f64,
    /// Baseline shift in points (positive = up).
    pub bshift: f64,
    /// Counterclockwise rotation in degrees.
    pub rotation: f64,
    /// Character Rotation turns the character about the middle of a cell of its own.
    pub turns_in_cell: bool,
    /// Placement within a turned horizontal cluster.
    pub turn: Option<Turn>,
    /// The prospective center of an unturned cluster from this glyph's pen, in points, y down.
    pub flat_turn_center: Option<kurbo::Point>,
    pub ascent: f64,
    pub descent: f64,
    pub leading: f64,
    /// Cap height and x height in points.
    pub cap: f64,
    pub xh: f64,
    /// First source character of the cluster.
    pub ch: char,
    /// Vertical type: part of a tate-chu-yoko block (set across the column, upright).
    pub tcy: Option<Tcy>,
    /// Part of a warichu block (stacked on several lines inside its line, see [`crate::layout`]).
    pub wari: Option<Wari>,
    /// Japanese composition: the space taken off before the glyph (an opening bracket after
    /// another, see [`crate::layout`]); the glyph is drawn that much earlier on the line.
    pub lead: f64,
    /// Proportional Metrics changed the glyph's advance (`palt`): it has its proportional width,
    /// and Japanese composition takes no more space off it (#966).
    pub proportional: bool,
    /// Vertical type with Proportional Metrics: what `vpal` does to the glyph when it stands
    /// upright ([`crate::layout`] applies it).
    pub vpal: Option<VAdjust>,
    /// Resolved Unicode bidi embedding level (logical source order).
    pub level: Level,
    /// An inline graphic ([`vectorcraft_doc::TextRun::inline`]) standing in for a glyph.
    pub inline: Option<InlineBox>,
    /// A word of a script written without spaces (Thai, Lao, Khmer, Myanmar) ends after the
    /// glyph's cluster, so a line may break there ([`mark_word_ends`]).
    pub word_end: bool,
    /// A letter of a Korean word kept whole (Korean Line Break Anywhere off): a CJK character
    /// here doesn't let the line break after it ([`keep_korean_words`]).
    pub keeps_word: bool,
    /// Bunri-Kinshi (Paragraph panel menu): the glyph's cluster ends with the first character of
    /// an inseparable pair, so a line may not break after it ([`keep_inseparable_pairs`]).
    pub keeps_next: bool,
    /// A word joiner, a no-break space or a non-breaking hyphen keeps the glyph's cluster on one line
    /// with what comes next, so a line may not break after it ([`mark_joined_ends`]).
    pub joins_next: bool,
    /// No Break (Character panel menu): keep this glyph on the same line as the neighbouring
    /// glyphs that have it.
    pub no_break: bool,
    /// Standard Vertical Roman Alignment (Character panel menu): in vertical type this glyph
    /// stands upright when it would otherwise lie on its side ([`crate::layout`]).
    pub vertical_roman: bool,
    /// Vertical type: the layout set this glyph's cluster upright in a cell of its own down the
    /// column.
    pub upright: bool,
    /// The glyph is of a script whose letters join (Arabic, Syriac, N'Ko, Mongolian, Adlam…),
    /// decided for the whole segment it was shaped in ([`joins`]): on a curved path it is bent
    /// along the path so its joins meet.
    pub cursive: bool,
    /// Hyphenation language of this glyph's source run (text in no language only uses user exceptions).
    pub hyphen_language: crate::hyphen::Language,
    /// The face and glyph of a hyphen added after this glyph when its own face maps neither `-`
    /// nor U+2010. `None` when its face maps either character, no face provides a drawable hyphen,
    /// or a line cannot break after this glyph with an added hyphen.
    pub hyphen: Option<(Arc<FontFace>, u32)>,
    /// A hyphen added after this glyph is drawn with a stroke color. Set with [`Self::hyphen`].
    pub hyphen_stroked: bool,
}

/// Does `script` join its letters (a cursive script, whose neighbouring glyphs touch)?
pub(crate) fn joins(script: Script) -> bool {
    matches!(
        script,
        Script::Arabic
            | Script::Syriac
            | Script::Nko
            | Script::Mongolian
            | Script::Adlam
            | Script::Mandaic
            | Script::Manichaean
            | Script::Psalter_Pahlavi
            | Script::Hanifi_Rohingya
            | Script::Sogdian
            | Script::Phags_Pa
    )
}

/// Is `script` one a Standard composer leaves unshaped: Indic (conjuncts, half forms, marks placed
/// by the font's layout tables), the joining scripts ([`joins`]: Arabic, Syriac, N'Ko, Mongolian…)
/// and Hebrew?
fn is_complex_script(script: Script) -> bool {
    joins(script)
        || matches!(
            script,
            Script::Hebrew
                | Script::Devanagari
                | Script::Bengali
                | Script::Gurmukhi
                | Script::Gujarati
                | Script::Oriya
                | Script::Tamil
                | Script::Telugu
                | Script::Kannada
                | Script::Malayalam
                | Script::Sinhala
        )
}

/// How `vpal` and the vertical kerning with it move an upright glyph in vertical type and change
/// its length down the column, in points: `advance` down the column, `dx` and `dy` in glyph space
/// (y down; `dy` is down the column once the glyph stands upright). `proportional`: `vpal` itself
/// changed the advance.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct VAdjust {
    pub advance: f64,
    pub dx: f64,
    pub dy: f64,
    pub proportional: bool,
}

/// Placement of an inline graphic's art, glyph space being points with the pen at the origin on
/// the baseline (y down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InlineBox {
    /// The art's bounds in symbol space; `None` when the symbol is missing (the box only takes
    /// up room).
    pub art: Option<kurbo::Rect>,
    /// Art -> glyph space.
    pub xf: kurbo::Affine,
    /// How far the box, raised by its run's Baseline Shift, goes above and below the baseline (0
    /// where it doesn't decide where a line goes).
    pub reach: (f64, f64),
    /// How far Character Alignment raises the box for each point the line's largest em is larger
    /// than its own (0 where `reach` is, and until layout sets it).
    pub align: f64,
}

/// A glyph's place in a tate-chu-yoko block: the block takes one em of the column, its glyphs side
/// by side across it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tcy {
    /// Laid-out distance from the block's start to this glyph's pen position.
    pub pen: f64,
    /// Distance from the block's start to the glyph in the block's own (horizontal) setting.
    pub ink: f64,
    /// Width of the block's own setting.
    pub width: f64,
    /// Horizontal scale that fits the block into one em (1 when it fits as it is).
    pub squeeze: f64,
    /// Tate-chu-yoko Settings › Up/Down of the block, in points (positive moves it up).
    pub up: f64,
    /// Tate-chu-yoko Settings › Left/Right of the block, in points (positive moves it right).
    pub right: f64,
}

/// A glyph's place in a warichu block: the block takes the length of its longest line along its
/// line, and its glyphs are set on its lines inside that length. The block's first glyph
/// advances by the whole length and the others by none, as a tate-chu-yoko block's do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Wari {
    /// The byte of the block's first glyph, which names the block.
    pub start: usize,
    /// Laid-out distance from the block's start to this glyph's pen position (0 for the block's
    /// first glyph, the block's length for the others).
    pub pen: f64,
    /// Where the glyph is drawn, from the block's start along the line.
    pub along: f64,
    /// Where the glyph is drawn across the line, from the line's baseline (y down): the
    /// baseline of the block's line the glyph is on.
    pub across: f64,
    /// The glyph's own advance on its block line, in points.
    pub advance: f64,
    /// The em of the line the block sits in: the glyph's em without its Warichu Settings Scale.
    pub em: f64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Turn {
    /// Horizontal distance from this glyph's pen to the center of the turned cell.
    pub cell: f64,
    /// Horizontal distance from this glyph's original pen to the cluster center.
    pub own: f64,
    /// Height of the rotation center above the baseline.
    pub up: f64,
    /// How far the font's pair kerning with the character before the cluster lifts it.
    pub rise: f64,
    /// This glyph's share of the turned cell, before spacing.
    pub width: f64,
    /// The part of the turned cell, from 0 to 1, that the cluster's own width covers. Its size
    /// covers the rest.
    pub along: f64,
    /// A glyph without an advance of its own, such as a mark: it turns and scales with its base.
    pub follows: bool,
}

impl Turn {
    /// Scale the cluster `k` times across before it turns: the part of the cell that its size
    /// covers stays.
    pub fn scale(&mut self, k: f64) {
        let cell = self.along * k + (1.0 - self.along);
        self.cell *= cell;
        self.width *= cell;
        self.own *= k;
        if cell > 0.0 {
            self.along *= k / cell;
        }
    }
}

impl SGlyph {
    /// Scale the glyph `k` times across, before its Character Rotation, with its horizontal placement
    /// and its advance. Insert Aki keeps its width.
    pub(crate) fn scale_across(&mut self, k: f64) {
        let aki = if self.aki.is_finite() { self.aki } else { 0.0 };
        let spacing = self.adv - aki - self.turn.map_or(0.0, |t| t.width);
        self.sx *= k;
        self.dx *= k;
        self.flat_turn_center = self.flat_turn_center.map(|center| kurbo::Point::new(center.x * k, center.y));
        if let Some(t) = &mut self.turn {
            t.scale(k);
        }
        self.adv = spacing * k + self.turn.map_or(0.0, |t| t.width) + aki;
        self.kern_shift = (self.kern_shift - self.aki_shift) * k + self.aki_shift;
        self.lead *= k;
    }

    /// How far [`Turn::rise`] lifts the glyph, in font units.
    pub(crate) fn pair_rise(&self) -> f64 {
        self.turn.filter(|_| self.sy != 0.0).map_or(0.0, |t| t.rise / self.sy)
    }

    /// A space between words. Spaces inside a tate-chu-yoko or warichu block are set with the block
    /// and take no part in justifying or breaking its line.
    pub fn is_space(&self) -> bool {
        self.inline.is_none() && self.tcy.is_none() && self.wari.is_none() && crate::is_line_space(self.ch)
    }
    /// A line may break after this glyph.
    pub fn break_after(&self) -> bool {
        self.is_space()
            || self.word_end
            || matches!(self.ch, '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' | '/' | SOFT_HYPHEN | '\u{2028}')
            || (is_cjk(self.ch) && !self.keeps_word)
    }
    /// A soft (discretionary) hyphen: invisible unless a line breaks after it.
    pub fn is_soft_hyphen(&self) -> bool {
        self.ch == SOFT_HYPHEN
    }
    /// Part of a word that may be hyphenated (letters, marks, joiners and apostrophes).
    pub fn is_letter(&self) -> bool {
        crate::hyphen::is_word_char(self.ch)
    }
    /// Vertical type, before anything else moves the glyph along the line: take its tracking,
    /// manual kerning, space before a line's first character and Insert Aki `k` times
    /// ([`upright_spacing_scale`]).
    pub fn scale_spacing(&mut self, k: f64) {
        if k == 1.0 {
            return;
        }
        self.adv += self.spacing * (k - 1.0);
        self.spacing *= k;
        self.tracking *= k;
        self.aki *= k;
        self.aki_shift *= k;
        self.kern_shift *= k;
    }
    /// Vertical type: a tate-chu-yoko glyph after its block's first, sharing that glyph's cell.
    pub fn continues_tcy(&self) -> bool {
        self.tcy.is_some_and(|t| t.pen > 0.0)
    }
    /// A tate-chu-yoko glyph after its block's first ([`Self::continues_tcy`]), or a warichu
    /// glyph after its block's first: justification and Japanese composition add or take no
    /// space before it, since its block is set as one piece.
    pub fn continues_block(&self) -> bool {
        self.continues_tcy() || self.wari.is_some_and(|w| w.pen > 0.0)
    }
}

pub(crate) const SOFT_HYPHEN: char = '\u{00AD}';

/// The nonzero glyph ID that `face` maps to `-` or U+2010, in that order.
fn hyphen_gid(face: &FontFace) -> Option<u32> {
    ['-', '\u{2010}'].into_iter().map(|c| face.glyph_for(c)).find(|&id| id != 0)
}

/// Does glyph `gid` of `face` draw anything, as the layout draws it: its COLR or SVG art, else its
/// color bitmap, else its outline? `stroked` type gives art in the text's colors a stroke. Glyph 0
/// doesn't count.
pub(crate) fn glyph_draws(db: &FontDb, face: &FontFace, gid: u32, stroked: bool) -> bool {
    gid != 0
        && match db.glyph_colour(face, gid, Color::BLACK.into(), stroked.then_some(Color::BLACK)) {
            Some(content) => content.draws(),
            None => db.glyph_image(face, gid).is_some() || !db.outline(face, gid).elements().is_empty(),
        }
}

/// If `face` maps neither `-` nor U+2010, find a drawable hyphen. Try its own soft hyphen first,
/// then the glyph for `-` or U+2010 in a style-matched fallback face, a loaded one before an
/// installed one. `stroked`: as in [`glyph_draws`].
pub(crate) fn find_hyphen(db: &FontDb, face: &Arc<FontFace>, stroked: bool) -> Option<(Arc<FontFace>, u32)> {
    if hyphen_gid(face).is_some() {
        return None;
    }
    let draws = |face: &FontFace, gid| glyph_draws(db, face, gid, stroked);
    let gid = face.glyph_for(SOFT_HYPHEN);
    if draws(face, gid) {
        return Some((Arc::clone(face), gid));
    }
    db.drawable_fallback(&['-', '\u{2010}'], face.id(), face.weight, face.italic, &draws)
}

/// The face and glyph of a hyphen added after `g`: its own face's mapped hyphen or its cached
/// drawable hyphen.
pub(crate) fn hyphen_source(g: &SGlyph) -> Option<(&Arc<FontFace>, u32)> {
    hyphen_gid(&g.face).map(|gid| (&g.face, gid)).or_else(|| g.hyphen.as_ref().map(|(face, gid)| (face, *gid)))
}

/// A visible hyphen in the size of `g` and the face of [`hyphen_source`], placed at the end of `g`'s
/// cluster (zero source length) for a line broken inside a word. Without a face that has a hyphen
/// it is glyph 0 with no advance, which the layout doesn't draw.
pub(crate) fn hyphen_glyph(g: &SGlyph) -> SGlyph {
    let mut h = SGlyph { gid: 0, adv: 0.0, mark: false, ..g.clone() };
    if let Some((face, gid)) = hyphen_source(g) {
        // The glyph's scale holds its face's units per em.
        let units = g.face.upem / face.upem;
        (h.sx, h.sy) = (g.sx * units, g.sy * units);
        h.gid = gid;
        h.adv = face.advance(gid) * h.sx;
        h.face = face.clone();
    }
    h.tracking = 0.0;
    h.spacing = 0.0;
    // Among turned letters the hyphen turns in a cell of its own, as they do.
    let (width, height) = (h.adv, h.sy * h.face.upem);
    let (sin, cos) = g.rotation.to_radians().sin_cos();
    let cell = (width * cos).abs() + (height * sin).abs();
    h.turn = (g.turns_in_cell && g.rotation != 0.0 && width > 0.0 && cell.is_finite()).then(|| Turn {
        cell: cell * 0.5,
        own: width * 0.5,
        up: h.face.cap_height() * h.sy * 0.5,
        rise: 0.0,
        width: cell,
        along: (width * cos).abs() / cell,
        follows: false,
    });
    if h.turn.is_some() {
        h.adv = cell;
    }
    h.flat_turn_center = None;
    h.dx = 0.0;
    h.dy = 0.0;
    h.kern_shift = 0.0;
    h.aki_shift = 0.0;
    h.aki = 0.0;
    h.tsume_shift = 0.0;
    h.tsume = 0.0;
    h.byte = g.byte + g.len;
    h.len = 0;
    h.ch = '-';
    h.inline = None;
    h.proportional = false;
    h.vpal = None;
    h
}

/// Kinsoku (Japanese line breaking, the strict set): a character that can't start a line —
/// closing brackets, the Japanese comma and full stop, middle dots, colons, ! and ?, the long
/// vowel mark, iteration marks and small kana.
pub(crate) fn no_line_start(c: char) -> bool {
    matches!(c,
        ')' | ']' | '}' | ',' | '.' | ':' | ';' | '!' | '?' | '»' | '’' | '”' | '‐' | '–' | '‼' | '⁇' | '⁈' | '⁉'
        | '、' | '。' | '〉' | '》' | '」' | '』' | '】' | '〕' | '〗' | '〙' | '〛' | '〟' | '〜' | '゠' | '・' | '｠'
        | 'ー' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '々' | '〻'
        | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ' | 'ゕ' | 'ゖ'
        | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ' | 'ㇰ'..='ㇿ'
        | '！' | '）' | '，' | '．' | '：' | '；' | '？' | '］' | '｝' | '～' | '｡' | '｣' | '､' | '･' | 'ｰ' | 'ｧ'..='ｯ')
}

/// Soft kinsoku: a character of [`no_line_start`] that may start a line all the same: 々, the
/// prolonged sound mark ー (JLREQ cl-10) and small kana (cl-11), as JLREQ's level 3 rules allow
/// (Appendix C.3, https://www.w3.org/TR/jlreq/#addendum_a3).
pub(crate) fn soft_line_start(c: char) -> bool {
    matches!(
        c,
        '々' | 'ー'
            | '\u{3041}'
            | '\u{3043}'
            | '\u{3045}'
            | '\u{3047}'
            | '\u{3049}'
            | '\u{3063}'
            | '\u{3083}'
            | '\u{3085}'
            | '\u{3087}'
            | '\u{308E}'
            | '\u{3095}'
            | '\u{3096}'
            | '\u{30A1}'
            | '\u{30A3}'
            | '\u{30A5}'
            | '\u{30A7}'
            | '\u{30A9}'
            | '\u{30C3}'
            | '\u{30E3}'
            | '\u{30E5}'
            | '\u{30E7}'
            | '\u{30EE}'
            | '\u{30F5}'
            | '\u{30F6}'
            | '\u{31F0}'..='\u{31FF}'
    )
}

/// Kinsoku: a character that can't end a line (opening brackets).
pub(crate) fn no_line_end(c: char) -> bool {
    matches!(
        c,
        '(' | '['
            | '{'
            | '«'
            | '‘'
            | '“'
            | '〈'
            | '《'
            | '「'
            | '『'
            | '【'
            | '〔'
            | '〖'
            | '〘'
            | '〚'
            | '〝'
            | '（'
            | '［'
            | '｛'
            | '｟'
            | '｢'
    )
}

/// Full-width punctuation for Japanese composition (JLREQ cl-01, cl-02, cl-06, cl-07).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Punct {
    /// An opening bracket: its half-em space is before the mark.
    Opening,
    /// A closing bracket, comma or full stop: its half-em space is after the mark.
    Closing,
}

pub(crate) fn punct(c: char) -> Option<Punct> {
    match c {
        '（' | '「' | '『' | '【' | '〔' | '〈' | '《' | '［' | '｛' | '〘' | '〖' | '｟' | '〝' => Some(Punct::Opening),
        '）' | '」' | '』' | '】' | '〕' | '〉' | '》' | '］' | '｝' | '〙' | '〗' | '｠' | '〟' | '、' | '。' | '，' | '．' => {
            Some(Punct::Closing)
        }
        _ => None,
    }
}

/// Is `c` of a script written without spaces between words, whose line breaks need a model of its
/// words: Thai, Lao, Khmer or Myanmar (UAX #14's class SA)?
pub(crate) fn is_unspaced_script(c: char) -> bool {
    matches!(c.script(), Script::Thai | Script::Lao | Script::Khmer | Script::Myanmar)
}

/// The byte offsets of `text` where a line may break, the start and end of `text` included: UAX
/// #14's breaks, with the words of Thai, Lao, Khmer and Myanmar text found by ICU4X's line
/// segmenter (its dictionaries on the desktop, its far smaller LSTM models on the web).
pub fn line_breaks(text: &str) -> impl Iterator<Item = usize> + '_ {
    #[cfg(not(target_arch = "wasm32"))]
    static SEGMENTER: std::sync::LazyLock<icu_segmenter::LineSegmenterBorrowed<'static>> =
        std::sync::LazyLock::new(|| icu_segmenter::LineSegmenter::new_dictionary(Default::default()));
    #[cfg(target_arch = "wasm32")]
    static SEGMENTER: std::sync::LazyLock<icu_segmenter::LineSegmenterBorrowed<'static>> =
        std::sync::LazyLock::new(|| icu_segmenter::LineSegmenter::new_auto(Default::default()));
    SEGMENTER.segment_str(text)
}

/// The byte offsets of `text` where a word of Thai, Lao, Khmer or Myanmar starts or ends: where a
/// line may break, and where the caret stops word by word, in text without spaces between words
/// ([`line_breaks`]); empty when `text` has none of those scripts. Offsets elsewhere (around
/// other text) are UAX #14's breaks.
pub(crate) fn unspaced_word_breaks(text: &str) -> Vec<usize> {
    if text.chars().any(is_unspaced_script) { line_breaks(text).collect() } else { Vec::new() }
}

/// Mark the glyphs of `sg` (shaped from `text`, which starts at byte `start` of the text the
/// glyphs index) after which a word of Thai, Lao, Khmer or Myanmar ends ([`unspaced_word_breaks`]);
/// other text keeps its own breaks.
pub(crate) fn mark_word_ends(text: &str, start: usize, sg: &mut [SGlyph]) {
    let breaks: Vec<usize> = unspaced_word_breaks(text).into_iter().map(|b| b + start).collect();
    if breaks.is_empty() {
        return;
    }
    for g in sg.iter_mut().filter(|g| g.inline.is_none() && is_unspaced_script(g.ch)) {
        g.word_end = breaks.binary_search(&(g.byte + g.len)).is_ok();
    }
}

/// Mark the glyphs of `sg` (shaped from `text`, which starts at byte `start` of the text the glyphs
/// index) whose cluster ends where a character of `text` joins what is before it to what comes next
/// ([`joined_ends`]) as [`SGlyph::joins_next`].
pub(crate) fn mark_joined_ends(text: &str, start: usize, sg: &mut [SGlyph]) {
    let ends = joined_ends(text);
    if ends.is_empty() {
        return;
    }
    for g in sg {
        g.joins_next = (g.byte + g.len).checked_sub(start).is_some_and(|end| ends.binary_search(&end).is_ok());
    }
}

/// The byte offsets of `text`, in order, where a character next to them keeps a line from breaking:
/// - before and after a word joiner (U+2060, and U+FEFF, which has the same class), also where spaces
///   come before it (rule LB11 of <https://www.unicode.org/reports/tr14/#LB11>). A line that may end
///   after a character ends after the spaces behind it too, so the place before those spaces counts
///   as well. After a forced line break, and after a zero width space and the spaces behind it, a
///   line still breaks before a word joiner (LB4, LB8).
/// - before a no-break space or a non-breaking hyphen that follows neither a space nor a hyphen
///   (LB12a, in which an en dash is not a hyphen). The combining marks on that character do not count
///   (LB9).
fn joined_ends(text: &str) -> Vec<usize> {
    let mut ends = Vec::new();
    for (at, c) in text.char_indices() {
        let before = || text.get(..at).unwrap_or_default();
        match c {
            '\u{2060}' | '\u{FEFF}' => {
                if !before().trim_end_matches(' ').ends_with('\u{200B}') {
                    let mut end = at;
                    for b in before().chars().rev().take_while(|b| !matches!(b, '\u{200B}' | '\u{2028}')) {
                        ends.push(end);
                        if !crate::is_line_space(b) {
                            break;
                        }
                        end -= b.len_utf8();
                    }
                }
                ends.push(at + c.len_utf8());
            }
            '\u{A0}' | '\u{202F}' | '\u{2011}' => {
                let lets_break = |b: char| crate::is_line_space(b) || matches!(b, '-' | '\u{2010}' | SOFT_HYPHEN | '\u{2028}');
                if before().chars().rev().find(|&b| !is_combining_mark(b)).is_some_and(|b| !lets_break(b)) {
                    ends.push(at);
                }
            }
            _ => {}
        }
    }
    ends.sort_unstable();
    ends
}

/// Korean Line Break Anywhere off: mark the letters of each Korean word of `sg` (a paragraph's
/// glyphs) as [`SGlyph::keeps_word`], so the word breaks only at its spaces and punctuation. A
/// Korean word is the run of glyphs between spaces and forced line breaks when any of them is
/// Hangul; its Han, kana and full-width letters are kept with it. Punctuation in it still lets
/// the line break after it, and runs without Hangul keep their own breaks.
pub(crate) fn keep_korean_words(sg: &mut [SGlyph]) {
    let mut start = 0;
    while start < sg.len() {
        let len = sg[start..].iter().position(|g| g.is_space() || g.ch == '\u{2028}').unwrap_or(sg.len() - start);
        let word = &mut sg[start..start + len];
        if word.iter().any(|g| g.inline.is_none() && is_hangul(g.ch)) {
            for g in word.iter_mut().filter(|g| g.inline.is_none()) {
                g.keeps_word = g.ch.is_alphanumeric();
            }
        }
        start += len + 1;
    }
}

/// Bunri-Kinshi: mark each glyph of `sg` (a paragraph's glyphs, shaped from `text`, which their
/// bytes index) whose cluster ends right before the second character of an inseparable pair
/// ([`inseparable`]) as [`SGlyph::keeps_next`], so a line never breaks inside the pair. A pair is
/// two neighboring source characters, whatever their fonts and styles; an inline graphic or a
/// shaped cluster holding both characters is never a pair.
pub(crate) fn keep_inseparable_pairs(text: &str, sg: &mut [SGlyph]) {
    for k in 1..sg.len() {
        let (a, b) = (&sg[k - 1], &sg[k]);
        if a.byte == b.byte || a.inline.is_some() || b.inline.is_some() || a.byte + a.len != b.byte {
            continue;
        }
        let last = text.get(a.byte..b.byte).and_then(|s| s.chars().next_back()).unwrap_or(a.ch);
        if inseparable(last, b.ch) {
            sg[k - 1].keeps_next = true;
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many texts [`keep_inseparable_sequences`] has compared with a set's sequences on this
    /// thread.
    pub(crate) static SEQUENCE_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Bunri-Kinshi with a custom Kinsoku Shori set: as [`keep_inseparable_pairs`], for the set's
/// inseparable `sequences` (each [`vectorcraft_doc::text::KINSOKU_SEQUENCE`] characters): a line
/// never breaks between two characters of one occurrence of a sequence in the paragraph's text.
/// Occurrences may overlap. The text is read once; at each place that starts a sequence, only the
/// text of each sequence length (at most [`vectorcraft_doc::text::KINSOKU_SEQUENCE`]'s end) is
/// looked up, however many sequences share a first character: at most 15 lookups for each
/// character of the paragraph. A sequence longer than a set can hold is never found.
pub(crate) fn keep_inseparable_sequences(text: &str, sg: &mut [SGlyph], sequences: &[String]) {
    let (Some(first), Some(last)) = (sg.iter().map(|g| g.byte).min(), sg.iter().map(|g| g.byte + g.len).max()) else { return };
    let Some(longest) = sequences.iter().map(|s| s.chars().count()).max() else { return };
    let longest = longest.min(*vectorcraft_doc::text::KINSOKU_SEQUENCE.end());
    let known: std::collections::HashSet<&str> = sequences.iter().map(String::as_str).collect();
    let starts: std::collections::HashSet<char> = sequences.iter().filter_map(|s| s.chars().next()).collect();
    let Some(para) = text.get(first..last) else { return };
    // The bytes (of `text`) where a character inside an occurrence starts, after its first.
    let mut inside = std::collections::HashSet::new();
    for (at, c) in para.char_indices() {
        if !starts.contains(&c) {
            continue;
        }
        let rest = &para[at..];
        // Every sequence found here is the start of the longest one found here, so that one marks
        // the characters of them all.
        let mut found = None;
        for end in rest.char_indices().take(longest).map(|(k, ch)| k + ch.len_utf8()).skip(1) {
            #[cfg(test)]
            SEQUENCE_LOOKUPS.with(|n| n.set(n.get() + 1));
            if known.contains(&rest[..end]) {
                found = Some(end);
            }
        }
        if let Some(end) = found {
            inside.extend(rest[..end].char_indices().skip(1).map(|(k, _)| first + at + k));
        }
    }
    if inside.is_empty() {
        return;
    }
    for k in 1..sg.len() {
        let (a, b) = (&sg[k - 1], &sg[k]);
        if a.byte == b.byte || a.inline.is_some() || b.inline.is_some() || a.byte + a.len != b.byte {
            continue;
        }
        if inside.contains(&b.byte) {
            sg[k - 1].keeps_next = true;
        }
    }
}

/// The characters, hanging punctuation and inseparable sequences of a built-in Kinsoku Set
/// (`base`), as a custom set named `name` holds them: New Set's starting point. A set made from
/// Hard or Soft breaks lines as that set does; one made from None is empty.
pub fn kinsoku_set_from(base: vectorcraft_doc::Kinsoku, name: &str) -> vectorcraft_doc::KinsokuSet {
    use vectorcraft_doc::Kinsoku;
    let mut set = vectorcraft_doc::KinsokuSet { name: name.to_string(), ..Default::default() };
    if base == Kinsoku::None {
        return set;
    }
    // Every character the built-in sets name is in the Basic Multilingual Plane.
    for c in (0..=0xFFFF_u32).filter_map(char::from_u32) {
        if no_line_start(c) && !(base == Kinsoku::Soft && soft_line_start(c)) {
            set.cannot_start.push(c);
        }
        if no_line_end(c) {
            set.cannot_end.push(c);
        }
        if crate::layout::is_hanging_punctuation(c) {
            set.hanging.push(c);
        }
    }
    let pairs = [('\u{2014}', '\u{2014}'), ('\u{2026}', '\u{2026}'), ('\u{2025}', '\u{2025}'), ('\u{3033}', '\u{3035}'), ('\u{3034}', '\u{3035}')];
    set.inseparable = pairs.iter().filter(|&&(a, b)| inseparable(a, b)).map(|&(a, b)| [a, b].iter().collect()).collect();
    set.normalize();
    set
}

/// Is `a` followed by `b` an inseparable pair that Bunri-Kinshi keeps on one line? VectorCraft's
/// set is the pairs W3C JLREQ lists for its class cl-08 (https://www.w3.org/TR/jlreq/#cl-08): two
/// em dashes, two horizontal ellipses, two two-dot leaders, and the upper half of a vertical kana
/// repeat mark (U+3033 or U+3034) followed by its lower half (U+3035). File writers call it to
/// report whether a paragraph's lines depend on Bunri-Kinshi.
pub fn inseparable(a: char, b: char) -> bool {
    matches!(
        (a, b),
        ('\u{2014}', '\u{2014}') | ('\u{2026}', '\u{2026}') | ('\u{2025}', '\u{2025}') | ('\u{3033}', '\u{3035}') | ('\u{3034}', '\u{3035}')
    )
}

/// Kurikaeshi Moji Shori: the last character of `text` that a repeat mark after it could stand for:
/// the last one that is neither a repeat mark, a soft return (U+2028) nor a combining voicing mark
/// (U+3099, U+309A), or None when there is none. The engine gives a threaded frame whose first
/// paragraph continues from the frame before the result for the text before it
/// (`TextObject::first_para_lead`).
pub fn repeat_base(text: &str) -> Option<char> {
    #[cfg(test)]
    REPEAT_SCANNED.with(|c| c.set(c.get() + text.len()));
    text.chars().rev().find(|&c| !matches!(c, '々' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '\u{2028}' | '\u{3099}' | '\u{309A}'))
}

#[cfg(test)]
thread_local! {
    /// Tests: how many bytes of text [`repeat_base`] was given on this thread.
    static REPEAT_SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tests: how many bytes of text [`repeat_base`] has been given on this thread.
#[cfg(test)]
pub(crate) fn repeat_scanned() -> usize {
    REPEAT_SCANNED.get()
}

/// Kurikaeshi Moji Shori: the character the repeat mark `mark` stands for after the text `before`
/// it, or None when `mark` is not a repeat mark or nothing before it fits. `lead` stands before
/// `before` (the text of a threaded paragraph in the frames before). VectorCraft's rules: the
/// repeated character is the last one before the mark that is neither a repeat mark, a soft return
/// (U+2028) nor a combining voicing mark ([`repeat_base`]); 々 repeats a Han ideograph, ゝ and ゞ a
/// hiragana and ヽ and ヾ a katakana. ゝ and ヽ give the kana without its voicing marks, and ゞ and
/// ヾ its voiced form, or the plain kana when it has none.
pub(crate) fn repeated_char(lead: Option<char>, before: &str, mark: char) -> Option<char> {
    let script = match mark {
        '々' => Script::Han,
        'ゝ' | 'ゞ' => Script::Hiragana,
        'ヽ' | 'ヾ' => Script::Katakana,
        _ => return None,
    };
    let base = repeat_base(before).or(lead)?;
    if base.script() != script || (script != Script::Han && !matches!(base as u32, 0x3041..=0x3096 | 0x30A1..=0x30F6)) {
        return None;
    }
    if script == Script::Han {
        return Some(base);
    }
    // Katakana from U+30A1 to U+30F6 lie 0x60 past their hiragana, so one table serves both.
    let shift = if script == Script::Katakana { 0x60 } else { 0 };
    let plain = unvoiced(base as u32 - shift);
    let kana = if matches!(mark, 'ゞ' | 'ヾ') { voiced(plain).unwrap_or(plain) } else { plain };
    char::from_u32(kana + shift)
}

/// The hiragana `h` (a code point) without its dakuten or handakuten.
fn unvoiced(h: u32) -> u32 {
    match h {
        0x304C..=0x3062 if h.is_multiple_of(2) => h - 1,
        0x3065 | 0x3067 | 0x3069 => h - 1,
        0x3070..=0x307D => h - (h - 0x306F) % 3,
        0x3094 => 0x3046,
        _ => h,
    }
}

/// The voiced form (with dakuten) of the plain hiragana `h`, if it has one.
fn voiced(h: u32) -> Option<u32> {
    match h {
        0x304B..=0x3061 if !h.is_multiple_of(2) => Some(h + 1),
        0x3064 | 0x3066 | 0x3068 => Some(h + 1),
        0x306F..=0x307B if (h - 0x306F).is_multiple_of(3) => Some(h + 1),
        0x3046 => Some(0x3094),
        _ => None,
    }
}

/// Is `c` Hangul: a syllable, a jamo or a compatibility jamo (full or half width)?
pub(crate) fn is_hangul(c: char) -> bool {
    c.script() == Script::Hangul
}

/// Is `c` an East Asian character: an ideograph, kana, Hangul, or their punctuation and width forms?
pub fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF)
}

/// East Asian letters by Unicode script, plus CJK punctuation, width forms and compatibility symbols.
pub fn is_east_asian_character(c: char) -> bool {
    if c.is_ascii() {
        return false;
    }
    let east_asian_letter = |script| east_asian_script(script) || matches!(script, Script::Tangut | Script::Nushu | Script::Khitan_Small_Script);
    let east_asian = |c: char| {
        is_cjk(c)
            || matches!(c as u32, 0x203B | 0xFE10..=0xFE1F | 0xFE30..=0xFE6F | 0x16FE0..=0x16FFF | 0x1D372..=0x1D376 | 0x1F200..=0x1F265)
            || east_asian_letter(c.script())
            || {
                // Shared punctuation can also belong to scripts used in ordinary Latin text.
                let mut scripts = c.script_extension().iter();
                scripts.next().is_some_and(|first| east_asian_letter(first) && scripts.all(east_asian_letter))
            }
    };
    if east_asian(c) {
        return true;
    }
    let mut found = false;
    unicode_normalization::char::decompose_compatible(c, |part| found |= east_asian(part));
    found
}

fn east_asian_script(script: Script) -> bool {
    matches!(script, Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo | Script::Yi)
}

/// The faces of a text's runs ([`FontDb::style_face`] of each run's style), each looked up the first
/// time layout asks for it and kept for the rest of that layout.
pub(crate) type RunFaces = [std::cell::OnceCell<Option<Arc<FontFace>>>];

/// The face of run `ri`, whose style is `st`: kept in `faces` when it has a place for the run,
/// otherwise looked up.
pub(crate) fn run_face(db: &FontDb, faces: &RunFaces, ri: usize, st: &CharStyle) -> Option<Arc<FontFace>> {
    match faces.get(ri) {
        Some(face) => face.get_or_init(|| db.style_face(st)).clone(),
        None => db.style_face(st),
    }
}

/// Vertical metrics (points) of style `st` in its resolved face `face`: (ascent, descent, leading).
pub(crate) fn style_metrics(face: Option<&FontFace>, st: &CharStyle) -> (f64, f64, f64) {
    let vs = st.v_scale / 100.0;
    let Some(face) = face else {
        return (st.size * 0.8 * vs, st.size * 0.2 * vs, st.effective_leading());
    };
    let k = st.size / face.upem;
    (face.ascent * k * vs, face.descent * k * vs, st.effective_leading())
}

/// Cap height and x height (points) of style `st` in its resolved face `face`.
pub(crate) fn cap_x_heights(face: Option<&FontFace>, st: &CharStyle) -> (f64, f64) {
    let vs = st.v_scale / 100.0;
    let Some(face) = face else {
        return (st.size * 0.7 * vs, st.size * 0.5 * vs);
    };
    let k = st.size / face.upem * vs;
    (face.cap_height * k, face.x_height * k)
}

/// The share of the em that tracking and manual kerning (thousandths of an em) of characters in
/// style `st` are measured in. In horizontal type that is the Horizontal Scale: they are
/// thousandths of the em as the scale draws it, so at 50% a tracking of 100 adds 0.05 em, half as
/// much as at 100%, as the page of users' `.ai` files spaces such type (and as PDF scales its
/// character and word spacing by its horizontal scaling, ISO 32000-1 §9.4.4). Baking a horizontal
/// scale of the type's transform into the Horizontal Scale then keeps the spacing. In vertical
/// type, for characters lying on their side, tate-chu-yoko and inline graphics, the em itself: 1.
/// Characters standing upright there take [`upright_spacing_scale`]. A scale that isn't a positive
/// number counts as 100%.
pub fn spacing_scale(st: &CharStyle, vertical: bool) -> f64 {
    if vertical { 1.0 } else { scale_share(st.h_scale) }
}

/// The share of the em that tracking, manual kerning, the space before a line's first character and
/// Insert Aki are measured in for a character in style `st` standing upright in vertical type
/// ([`crate::PositionedGlyph::upright`]): the Vertical Scale, which draws its height down the
/// column. A scale that isn't a positive number counts as 100%.
pub fn upright_spacing_scale(st: &CharStyle) -> f64 {
    scale_share(st.v_scale)
}

/// A scale of `percent` as a share of 1; 1 for one that isn't a positive number.
fn scale_share(percent: f64) -> f64 {
    let share = percent / 100.0;
    if share.is_finite() && share > 0.0 { share } else { 1.0 }
}

/// Shape `text[range]`, where `runs` gives each run's byte range in `text` and style, `inlines`
/// (parallel to `runs`) the inline graphic of each run that is one, and `levels` each byte's bidi
/// embedding level from `range.start` (empty: all left to right). Glyphs come out in logical
/// order, right-to-left ones shaped right to left.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shape_range(
    db: &FontDb,
    text: &str,
    range: Range<usize>,
    runs: &[(Range<usize>, &CharStyle)],
    inlines: &[Option<&InlineArt>],
    feats: &OtFeatures,
    levels: &[Level],
    out: &mut Vec<SGlyph>,
) {
    shape_runs(db, text, range, runs, inlines, &[], feats, None, levels, out);
}

/// [`shape_range`] with `faces`, parallel to `runs`, holding the face of each run
/// ([`run_face`]), and the spacing `source` the text's file set it with, while it is in use.
#[allow(clippy::too_many_arguments)]
pub(crate) fn shape_runs(
    db: &FontDb,
    text: &str,
    range: Range<usize>,
    runs: &[(Range<usize>, &CharStyle)],
    inlines: &[Option<&InlineArt>],
    faces: &RunFaces,
    feats: &OtFeatures,
    source: Option<&SourceSpacing>,
    levels: &[Level],
    out: &mut Vec<SGlyph>,
) {
    if text.get(range.clone()).is_none() || range.is_empty() {
        return;
    }
    let level_at = |i: usize| levels.get(i - range.start).copied().unwrap_or_else(Level::ltr);
    let output_start = out.len();

    // Text runs also carry attributes the shaper does not read (fill, stroke, baseline shift and
    // others). Adjacent runs that shape alike ([`shapes_alike`]) are shaped together, so that a
    // change of those attributes is not a shaping boundary: kerning pairs, contextual forms and
    // joining go on across it. Each glyph takes those attributes from its own source run, found by
    // its source byte ([`shape_segment`]).
    /// A run of text shaped together: its byte range, style and source runs, or one inline graphic.
    struct ShapeSpan<'a> {
        bytes: Range<usize>,
        st: &'a CharStyle,
        source_runs: Range<usize>,
        art: Option<&'a InlineArt>,
    }
    let mut spans: Vec<ShapeSpan<'_>> = Vec::new();
    // The runs are in order: start at the first that ends inside the range and stop past it, so
    // that each paragraph looks only at its own runs.
    let first = runs.partition_point(|(rr, _)| rr.end <= range.start);
    for (ri, (rr, st)) in runs.iter().enumerate().skip(first) {
        if rr.start >= range.end {
            break;
        }
        #[cfg(test)]
        crate::layout::count_paragraph_run();
        let a = rr.start.max(range.start);
        let b = rr.end.min(range.end);
        if a >= b || text.get(a..b).is_none() {
            continue;
        }
        let art = inlines.get(ri).copied().flatten();
        // An inline graphic is a span of its own: never merged with its neighbours.
        if art.is_none()
            && let Some(previous) = spans.last_mut()
            && previous.art.is_none()
            && previous.bytes.end == a
            && shapes_alike(previous.st, st)
        {
            previous.bytes.end = b;
            previous.source_runs.end = ri + 1;
            continue;
        }
        spans.push(ShapeSpan { bytes: a..b, st, source_runs: ri..ri + 1, art });
    }

    for ShapeSpan { bytes, st, source_runs, art } in spans {
        let a = bytes.start;
        let b = bytes.end;
        if let Some(art) = art {
            if let Some(face) = run_face(db, faces, source_runs.start, st).or_else(|| db.face_covering('a')) {
                out.push(inline_glyph(&face, st, art, source_runs.start, a..b, text, level_at(a), feats.vertical));
            }
            continue;
        }
        // A span's style is the style of its first source run.
        let Some(primary) = run_face(db, faces, source_runs.start, st) else { continue };
        let pmap = primary.character_map();
        // Split into segments by font coverage (and case, for Small Caps).
        let own_runs = runs.get(source_runs.clone()).unwrap_or_default();
        let mut seg = Segment { db, range: a..a, runs, source_runs, st, face: primary.clone(), small: false, level: level_at(a) };
        // The faces of the clusters with a character the primary face lacks. A cluster in one run
        // and the same cluster across runs can take different faces.
        let mut cache: HashMap<(&str, bool), Arc<FontFace>> = HashMap::new();
        let mut boundary = craft::font_catalog::SegmentBoundary::new(primary.id(), level_at(a));
        // A grapheme cluster (a letter and its marks, an emoji sequence) is set in one face.
        for (i, cluster) in text[a..b].grapheme_indices(true) {
            let i = a + i;
            // Digits are drawn in the style's numeral system: the font must cover that digit.
            let Some(c) = cluster.chars().next().map(|c| st.digits.map(c)) else { continue };
            let level = level_at(i);
            // Whitespace the primary font doesn't map goes to the fallback face like any other
            // character (#1844): an ideographic space set at zero width would remove an indent.
            // All Caps and Small Caps need a face with the capitals, not with the letters as typed.
            // A U+FFFD with a chosen glyph of the primary font needs no glyph of its own there.
            let face = if seg.face.id() != primary.id() && takes_unseen(&seg.face, cluster) {
                // Keep hidden characters with the fallback letters.
                seg.face.clone()
            } else if cluster_chars(cluster, st).all(|c| draws(pmap.as_ref(), c, level.is_rtl() && !feats.unshaped_complex))
                || drawn_by_choice(own_runs, i, cluster, &primary)
            {
                primary.clone()
            } else {
                let whole = !starts_inside(own_runs, |(r, _)| r.start, &(i..i + cluster.len()));
                let drawn = || cased_text(cluster, st.digits, st.all_caps || small_capital(cluster, st));
                cache.entry((cluster, whole)).or_insert_with(|| cluster_face(db, &primary, pmap.as_ref(), &drawn(), whole)).clone()
            };
            // Synthesized Small Caps shape lowercase letters separately (as smaller capitals).
            let small = small_capital(cluster, st);
            let strong_script = strong_shaping_script(c);
            // Combining marks, zero width joiners and non-joiners, and variation selectors stay
            // with the character before them.
            if boundary.advance(face.id(), level, small, strong_script, is_mark(c)) {
                if i > seg.range.start {
                    seg.range.end = i;
                    shape_segment(text, &range, &seg, feats, out);
                }
                seg = Segment { range: i..i, face, small, level, ..seg };
            }
        }
        if b > seg.range.start {
            seg.range.end = b;
            shape_segment(text, &range, &seg, feats, out);
        }
    }
    // Right-to-left segments come out of the shaper in visual order: back to logical order for
    // line breaking (the lines are put in visual order once broken).
    if levels.iter().any(|l| l.is_rtl())
        && let Some(o) = out.get_mut(output_start..)
    {
        o.sort_by_key(|g| g.byte);
    }
    if !feats.vertical {
        optical_pairs(db, text, out.get_mut(output_start..).unwrap_or_default(), runs, faces, source.and_then(|s| s.optical.as_ref()));
    }
}

/// [`CharStyle::kerning_before`] of the character at `byte` of `text` in style `st`, in points of
/// `spacing_em`: the space before it when it starts a line by itself ([`crate::edit::starts_line`]), else 0. Its
/// cluster takes the space in its advance, as manual kerning takes the space after a character,
/// and left to right (and in vertical type) its glyphs are drawn that much later on the line
/// (#5111). Right to left, the line starts at its right: the space the advance gains is already on
/// that side. A line break and a soft hyphen draw nothing at a line's start and take no space.
fn space_before(text: &str, byte: usize, st: &CharStyle, spacing_em: f64) -> f64 {
    if st.kerning_before == 0.0
        || !crate::edit::starts_line(text, byte)
        || text.get(byte..).is_some_and(|rest| rest.starts_with(['\n', '\u{2028}', SOFT_HYPHEN]))
    {
        return 0.0;
    }
    Some(st.kerning_before / 1000.0 * spacing_em).filter(|s| s.is_finite()).unwrap_or(0.0)
}

/// The space before the character at `byte` of `text` in style `st`, in points, as the layout sets
/// it ([`CharStyle::kerning_before`]): its thousandths of the em the character is set in, when it
/// starts a line by itself, else 0. For writers that place a line's first character themselves.
/// `vertical`: it lies on its side in vertical type ([`spacing_scale`]).
pub fn line_start_space(text: &str, byte: usize, st: &CharStyle, vertical: bool) -> f64 {
    let small = st.small_caps.is_some() && !st.all_caps && text.get(byte..).and_then(|s| s.chars().next()).is_some_and(char::is_lowercase);
    space_before(text, byte, st, glyph_size(st, small) * spacing_scale(st, vertical))
}

/// Insert Aki Left and Right ([`CharStyle::aki_left`], [`CharStyle::aki_right`]) of characters in
/// style `st`, in points of `spacing_em`: the space before and after each cluster in reading order,
/// each from 0 to [`MAX_AKI`] thousandths of it. Its cluster takes both in its advance.
fn aki(st: &CharStyle, spacing_em: f64) -> (f64, f64) {
    let side = |v: f64| Some(v.clamp(0.0, MAX_AKI) / 1000.0 * spacing_em).filter(|s| s.is_finite()).unwrap_or(0.0);
    (side(st.aki_left), side(st.aki_right))
}

/// The Insert Aki before and after the character at `byte` of `text` in style `st`, in points, as
/// the layout sets it ([`CharStyle::aki_left`]): its thousandths of the em the character is set in.
/// For writers that place characters themselves. `vertical`: it lies on its side in vertical type
/// ([`spacing_scale`]).
pub fn aki_space(text: &str, byte: usize, st: &CharStyle, vertical: bool) -> (f64, f64) {
    let small = st.small_caps.is_some() && !st.all_caps && text.get(byte..).and_then(|s| s.chars().next()).is_some_and(char::is_lowercase);
    aki(st, glyph_size(st, small) * spacing_scale(st, vertical))
}

/// The size characters in style `st` are shaped at: Superscript, Subscript and synthesized Small
/// Caps (`small`: a lowercase letter in them) shrink the glyphs; line metrics keep the full size.
fn glyph_size(st: &CharStyle, small: bool) -> f64 {
    let full = st.size.max(0.0);
    let (pos_scale, _) = st.position.scale_shift(full);
    let small_scale = if small { st.small_caps.unwrap_or(100.0) / 100.0 } else { 1.0 };
    full * pos_scale * small_scale
}

/// Line segments of a glyph outline in font units, cached for the current shaping pass.
type Profile = Vec<(f64, f64, f64, f64)>;
type CachedProfile = (Profile, (f64, f64));

fn outline_profile(
    db: &FontDb,
    face: &FontFace,
    gid: u32,
    cache: &mut HashMap<(u32, u32), Option<Arc<CachedProfile>>>,
) -> Option<Arc<CachedProfile>> {
    let key = (face.id(), gid);
    cache
        .entry(key)
        .or_insert_with(|| {
            let path = db.outline(face, gid);
            let bounds = path.bounding_box();
            if path.elements().is_empty()
                || path.elements().len() > 512
                || ![bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v.is_finite() && v.abs() <= 100_000.0)
            {
                return None;
            }
            let mut lines = Vec::new();
            let mut previous = None;
            let mut contour_start = None;
            kurbo::flatten(path.iter(), 2.0, |el| match el {
                kurbo::PathEl::MoveTo(p) => {
                    previous = Some(p);
                    contour_start = Some(p);
                }
                kurbo::PathEl::LineTo(p) => {
                    if let Some(a) = previous
                        && lines.len() < 8192
                    {
                        lines.push((a.x, a.y, p.x, p.y));
                    }
                    previous = Some(p);
                }
                kurbo::PathEl::ClosePath => {
                    if let Some((a, b)) = previous.zip(contour_start)
                        && lines.len() < 8192
                    {
                        lines.push((a.x, a.y, b.x, b.y));
                    }
                    previous = None;
                    contour_start = None;
                }
                _ => {}
            });
            (!lines.is_empty() && lines.len() < 8192).then(|| Arc::new((lines, (bounds.y0, bounds.y1))))
        })
        .clone()
}

/// The left and right ink edges where a horizontal slice crosses an outline.
fn profile_edges(lines: &[(f64, f64, f64, f64)], y: f64, sx: f64, sy: f64, dx: f64, dy: f64) -> Option<(f64, f64)> {
    let mut left = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    for &(x0, y0, x1, y1) in lines {
        let (a, b) = (y0 * sy + dy, y1 * sy + dy);
        if (a <= y && y < b) || (b <= y && y < a) {
            let x = (x0 + (x1 - x0) * (y - a) / (b - a)) * sx + dx;
            left = left.min(x);
            right = right.max(x);
        }
    }
    (left.is_finite() && right.is_finite()).then_some((left, right))
}

/// The ink gaps between glyph outline `a` and glyph outline `b` placed `advance` after it, at 24
/// heights between `low` and `high` where both have ink, sorted. Each outline is placed by its
/// (scale x, scale y, offset x, offset y). No gap counts more than `depth` beyond the narrowest
/// one, so the open space between the arms of an `E`, under the bar of a `T` or inside the curve
/// of an `S` counts only that far. An infinite `depth` measures every gap in full.
#[allow(clippy::too_many_arguments)]
fn ink_gaps(
    a: &[(f64, f64, f64, f64)],
    b: &[(f64, f64, f64, f64)],
    left: (f64, f64, f64, f64),
    right: (f64, f64, f64, f64),
    advance: f64,
    low: f64,
    high: f64,
    depth: f64,
) -> Vec<f64> {
    let mut gaps = Vec::new();
    if !low.is_finite() || !high.is_finite() || high <= low || !advance.is_finite() || depth.is_nan() || depth < 0.0 {
        return gaps;
    }
    for j in 0..24 {
        let y = low + (high - low) * (f64::from(j) + 0.5) / 24.0;
        if let (Some((_, ar)), Some((bl, _))) =
            (profile_edges(a, y, left.0, left.1, left.2, left.3), profile_edges(b, y, right.0, right.1, right.2, right.3))
        {
            let gap = advance + bl - ar;
            if gap.is_finite() {
                gaps.push(gap);
            }
        }
    }
    gaps.sort_by(f64::total_cmp);
    if let Some(&narrowest) = gaps.first() {
        for gap in &mut gaps {
            *gap = gap.min(narrowest + depth);
        }
    }
    gaps
}

/// The mean of `gaps`, or `None` when there are none or their sum is not finite.
fn mean_gap(gaps: &[f64]) -> Option<f64> {
    let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
    (!gaps.is_empty() && mean.is_finite()).then_some(mean)
}

/// How far an Optical pair moves toward the reference gap (1 = all the way).
const OPTICAL_PULL: f64 = 0.6;
/// How much wider than a pair's narrowest ink gap any of its gaps counts, in em.
const OPTICAL_DEPTH: f64 = 0.12;
/// The ink gap an Optical correction opens a narrower pair toward, as a fraction of the reference
/// gap. A pair opens by at most [`OPTICAL_MAX_LOOSEN`].
const OPTICAL_FLOOR: f64 = 0.3;
/// The narrowest ink gap an Optical correction tightens a pair to, as a fraction of the reference
/// gap. A pair already narrower than this is not tightened.
const OPTICAL_TIGHTEST: f64 = 0.75;
/// The most an Optical correction tightens and loosens a pair, in em.
const OPTICAL_MAX_TIGHTEN: f64 = 0.12;
const OPTICAL_MAX_LOOSEN: f64 = 0.06;
/// The reference gap of a face that has none of the reference pairs, in em.
const OPTICAL_FALLBACK_GAP: f64 = 0.08;

/// Which of a face's reference pairs an Optical pair is spaced by: two capitals by the capitals'
/// stems, two other letters by the lowercase stems, and a capital beside another letter by the
/// mean of the two.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum OpticalCase {
    Capitals,
    Lowercase,
    Mixed,
}

impl OpticalCase {
    /// The case of a pair whose characters are drawn as capitals or not (see [`drawn_as_capital`]).
    fn of(left: bool, right: bool) -> Self {
        match (left, right) {
            (true, true) => Self::Capitals,
            (false, false) => Self::Lowercase,
            _ => Self::Mixed,
        }
    }
}

/// Is `c` drawn as a capital in `style`? Capitals are, and so are the letters All Caps or Small
/// Caps turns into capitals.
fn drawn_as_capital(c: char, style: &CharStyle) -> bool {
    let turned = style.all_caps || (style.small_caps.is_some() && c.is_lowercase());
    c.is_uppercase() || (turned && c.to_uppercase().next() != Some(c))
}

/// The face's own spacing between two straight stems, in font units: the mean ink gap of `HH` for
/// [`OpticalCase::Capitals`] and of `nn` otherwise, with no gap counted more than
/// [`OPTICAL_DEPTH`] beyond the narrowest (the measure [`profile_correction`] uses). When the face
/// does not map the letter, has no outline for it, or sets it with no gap or a gap of an em or
/// more, `OO` or `oo` is used, then the other case's pairs. [`OpticalCase::Mixed`] takes the mean
/// of the capital and lowercase gaps. `None` when no reference letter gives a gap.
fn reference_gap(db: &FontDb, face: &FontFace, case: OpticalCase, cache: &mut HashMap<(u32, u32), Option<Arc<CachedProfile>>>) -> Option<f64> {
    let upem = face.units_per_em();
    let mut gap = |letters: [char; 4]| {
        letters.into_iter().filter(|&c| face.covers(c)).find_map(|c| {
            let gid = face.glyph_for(c);
            let profile = outline_profile(db, face, gid, cache)?;
            let place = (1.0, 1.0, 0.0, 0.0);
            let gaps = ink_gaps(&profile.0, &profile.0, place, place, face.advance(gid), profile.1.0, profile.1.1, OPTICAL_DEPTH * upem);
            let gap = mean_gap(&gaps)?;
            (gap > 0.0 && gap < upem).then_some(gap)
        })
    };
    match case {
        OpticalCase::Capitals => gap(['H', 'O', 'n', 'o']),
        OpticalCase::Lowercase => gap(['n', 'o', 'H', 'O']),
        OpticalCase::Mixed => {
            let capitals = gap(['H', 'O', 'n', 'o'])?;
            let lowercase = gap(['n', 'o', 'H', 'O'])?;
            Some((capitals + lowercase) / 2.0)
        }
    }
}

/// The correction to an Optical pair's advance. The pair's mean ink gap, with no gap counted more
/// than `depth` beyond the narrowest (see [`ink_gaps`]), moves part of the way ([`OPTICAL_PULL`])
/// toward `target`, the face's reference gap in the drawn size. Tightening stops where the
/// narrowest gap reaches [`OPTICAL_TIGHTEST`] of `target`, and a pair whose narrowest gap is under
/// [`OPTICAL_FLOOR`] of `target` opens toward it. The change is rounded to one font unit and
/// limited to [`OPTICAL_MAX_TIGHTEN`] and [`OPTICAL_MAX_LOOSEN`].
#[allow(clippy::too_many_arguments)]
fn profile_correction(
    a: &[(f64, f64, f64, f64)],
    b: &[(f64, f64, f64, f64)],
    left: (f64, f64, f64, f64),
    right: (f64, f64, f64, f64),
    advance: f64,
    target: f64,
    depth: f64,
    em: f64,
    upem: f64,
    low: f64,
    high: f64,
) -> Option<f64> {
    if !em.is_finite() || em <= 0.0 || !upem.is_finite() || upem <= 0.0 || !target.is_finite() || target <= 0.0 {
        return None;
    }
    let gaps = ink_gaps(a, b, left, right, advance, low, high, depth);
    let (Some(&narrowest), Some(gap)) = (gaps.first(), mean_gap(&gaps)) else { return None };
    let pulled = OPTICAL_PULL * (target - gap);
    let correction = pulled
        .max(OPTICAL_FLOOR * target - narrowest)
        .max((OPTICAL_TIGHTEST * target - narrowest).min(0.0))
        .clamp(-OPTICAL_MAX_TIGHTEN * em, OPTICAL_MAX_LOOSEN * em);
    let unit = em / upem;
    let correction = ((correction / unit).round() * unit).clamp(-OPTICAL_MAX_TIGHTEN * em, OPTICAL_MAX_LOOSEN * em);
    correction.is_finite().then_some(correction)
}

/// Does `c` take part in Optical spacing? Ideographs, kana, hangul and the fullwidth and CJK
/// punctuation forms sit on the em grid and dashes join end to end: they keep the font's spacing.
fn optical_spaces(c: char) -> bool {
    !east_asian_script(c.script())
        && !matches!(c, '\u{3000}'..='\u{303F}' | '\u{3200}'..='\u{33FF}' | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FFEF}')
        && !matches!(c, '-' | '\u{2010}'..='\u{2015}' | '\u{2E3A}' | '\u{2E3B}' | '\u{FE58}' | '\u{FE63}' | '\u{FF0D}')
}

fn source_optical_face(db: &FontDb, faces: &RunFaces, run: usize, st: &CharStyle) -> Option<u32> {
    let face = run_face(db, faces, run, st)?;
    let id = face.id();
    if st.file_font_id == Some(id) {
        return Some(id);
    }
    if st.font_version.as_deref().is_some_and(|version| version != face.version) {
        return None;
    }
    let own = match &st.font_postscript {
        Some(name) => face.postscript_names().iter().any(|alias| alias.eq_ignore_ascii_case(name)),
        None => db.resolve(&st.font_family, &st.font_style).is_some_and(|(_, m)| m == crate::FontMatch::Exact),
    };
    own.then_some(id)
}

/// Move each Optical pair part of the way toward the face's own stem spacing (see
/// [`reference_gap`] and [`profile_correction`]), measured at 24 overlapping vertical slices. The
/// mean avoids a single narrow tip deciding the entire pair, and the depth limit caps how much an
/// open side counts as space. Missing ink gives zero correction.
///
/// Left-to-right pairs drawn in their own fonts take the space the text's file has after the first
/// character (`source`) in place of a measured one. In a substitute font that space fits other
/// shapes, so the pair is measured. `faces` holds the runs' faces, as in [`shape_runs`].
fn optical_pairs(
    db: &FontDb,
    text: &str,
    glyphs: &mut [SGlyph],
    runs: &[(Range<usize>, &CharStyle)],
    faces: &RunFaces,
    source: Option<&OpticalSpacing>,
) {
    let mut cache = HashMap::new();
    // The face of each run met so far, when its font is here.
    let mut own_faces: HashMap<usize, Option<u32>> = HashMap::new();
    let mut in_own_font = |glyph: &SGlyph| {
        let own = own_faces.entry(glyph.run).or_insert_with(|| {
            let (_, st) = runs.get(glyph.run)?;
            source_optical_face(db, faces, glyph.run, st)
        });
        *own == Some(glyph.face.id())
    };
    let mut corrections: HashMap<([u64; 15], OpticalCase), Option<f64>> = HashMap::new();
    let mut references: HashMap<(u32, OpticalCase), Option<f64>> = HashMap::new();
    // The Insert Aki and Tsume a cluster's last glyph holds do not make a mark its base.
    let shaped_advances: Vec<f64> = glyphs.iter().map(|g| g.adv - g.aki + g.tsume).collect();
    for i in 0..glyphs.len().saturating_sub(1) {
        let Some((a, b)) = glyphs.get(i).zip(glyphs.get(i + 1)) else { continue };
        if a.level != b.level {
            continue;
        }
        let Some(owner) = runs.get(a.run).map(|(_, s)| *s) else { continue };
        let invisible = |ch: char| matches!(ch, SOFT_HYPHEN | '\u{2028}') || ch.is_control();
        if !owner.optical_kerning
            || a.byte == b.byte
            || invisible(a.ch)
            || invisible(b.ch)
            || text.get(a.byte..b.byte).is_some_and(|between| between.chars().skip(1).any(invisible))
            || a.rotation != 0.0
            || b.rotation != 0.0
        {
            continue;
        }
        if owner.kerning.is_some() {
            continue;
        }
        // A ligature has the space after the last of its characters.
        let retained_advance = source
            .filter(|_| !a.level.is_rtl())
            .and_then(|source| {
                let (last, _) = text.get(a.byte..b.byte)?.char_indices().next_back()?;
                source.after(a.byte + last)
            })
            .map(|space| a.adv + space / 1000.0 * a.spacing_em)
            .filter(|adv| adv.is_finite());
        if let Some(advance) = retained_advance
            && in_own_font(a)
            && in_own_font(b)
        {
            if let Some(glyph) = glyphs.get_mut(i) {
                glyph.adv = advance;
            }
            continue;
        }
        let mut start = i;
        while start > 0 && glyphs.get(start - 1).is_some_and(|g| g.byte == a.byte) {
            start -= 1;
        }
        let mut end = i + 1;
        while end + 1 < glyphs.len() && glyphs[end + 1].byte == b.byte {
            end += 1;
        }
        // A mark may precede its base inside either direction's shaped cluster.
        let advance = |k: usize| shaped_advances.get(k).copied().unwrap_or(0.0);
        let first_base = glyphs[start..=i]
            .iter()
            .enumerate()
            .max_by(|(a, _), (b, _)| advance(start + *a).total_cmp(&advance(start + *b)))
            .map_or(start, |(offset, _)| start + offset);
        let second_base = glyphs[i + 1..=end]
            .iter()
            .enumerate()
            .max_by(|(a, _), (b, _)| advance(i + 1 + *a).total_cmp(&advance(i + 1 + *b)))
            .map_or(i + 1, |(offset, _)| i + 1 + offset);
        let (left_index, right_index, target, cluster_start, cluster_end) =
            if a.level.is_rtl() { (second_base, first_base, end, i + 1, end) } else { (first_base, second_base, i, start, i) };
        let (left, right) = (&glyphs[left_index], &glyphs[right_index]);
        if left.byte == right.byte
            || left.is_space()
            || right.is_space()
            || is_mark(right.ch)
            || left.inline.is_some()
            || right.inline.is_some()
            || left.ch == '\n'
            || right.ch == '\n'
            || !optical_spaces(left.ch)
            || !optical_spaces(right.ch)
        {
            continue;
        }
        // Neither glyph is rotated, so a right-to-left manual kerning shift adds to the offset.
        // Insert Aki is measured as no space, and Tsume as taking none: the pair is spaced as it
        // would be without them, and they stay on top of that.
        let left_x = left.dx + left.kern_shift - left.aki_shift + left.tsume_shift;
        let right_x = right.dx + right.kern_shift - right.aki_shift + right.tsume_shift;
        let left_y = left.dy - left.bshift;
        let right_y = right.dy - right.bshift;
        let Some(left_style) = runs.get(left.run).map(|(_, s)| *s) else { continue };
        let em = left.sx * left.face.upem / (left_style.h_scale / 100.0);
        // The tracking shaping added: thousandths of the em as its Horizontal Scale draws it.
        let tracking = left_style.tracking / 1000.0 * em * spacing_scale(left_style, false);
        // A manual kerning value on the left glyph is part of its advance and, right to left, of
        // its offset too (it spaces the left glyph from its left neighbor): it is not taken off.
        let advance = glyphs[cluster_start..=cluster_end].iter().map(|g| g.adv - g.aki + g.tsume).sum::<f64>() - tracking;
        let key = [
            u64::from(left.face.id()),
            u64::from(left.gid),
            u64::from(right.face.id()),
            u64::from(right.gid),
            left.sx.to_bits(),
            left.sy.to_bits(),
            left_x.to_bits(),
            left_y.to_bits(),
            right.sx.to_bits(),
            right.sy.to_bits(),
            right_x.to_bits(),
            right_y.to_bits(),
            advance.to_bits(),
            em.to_bits(),
            left.face.upem.to_bits(),
        ];
        let Some(right_style) = runs.get(right.run).map(|(_, s)| *s) else { continue };
        let case = OpticalCase::of(drawn_as_capital(left.ch, left_style), drawn_as_capital(right.ch, right_style));
        let correction = *corrections.entry((key, case)).or_insert_with(|| {
            let reference = *references.entry((left.face.id(), case)).or_insert_with(|| reference_gap(db, &left.face, case, &mut cache));
            let reference = reference.map_or(OPTICAL_FALLBACK_GAP * em, |gap| gap * left.sx);
            let (Some(a), Some(b)) = (outline_profile(db, &left.face, left.gid, &mut cache), outline_profile(db, &right.face, right.gid, &mut cache))
            else {
                return None;
            };
            let low = (a.1.0 * left.sy + left_y).max(b.1.0 * right.sy + right_y);
            let high = (a.1.1 * left.sy + left_y).min(b.1.1 * right.sy + right_y);
            profile_correction(
                &a.0,
                &b.0,
                (left.sx, left.sy, left_x, left_y),
                (right.sx, right.sy, right_x, right_y),
                advance,
                reference,
                OPTICAL_DEPTH * left.face.upem * left.sx,
                em,
                left.face.upem,
                low,
                high,
            )
        });
        if let (Some(correction), Some(glyph)) = (correction, glyphs.get_mut(target))
            && !invisible(glyph.ch)
        {
            glyph.adv += correction;
        }
    }
}

/// Index in the original run list containing `byte`, limited to one coalesced shaping span.
/// Source runs are ordered and non-overlapping; partitioning keeps attribution bounded when a
/// document contains many adjacent style runs.
fn source_run_at(runs: &[(Range<usize>, &CharStyle)], span: &Range<usize>, byte: usize) -> Option<usize> {
    let source = runs.get(span.clone())?;
    let i = source.partition_point(|(range, _)| range.end <= byte);
    source.get(i).filter(|(range, _)| range.contains(&byte)).map(|_| span.start + i)
}

/// Can one glyph draw characters in styles `a` and `b`? OpenType features already apply to their
/// own character ranges during shaping, so feature-only differences do not split a cluster.
/// Horizontal type does not read Standard Vertical Roman Alignment or the tate-chu-yoko offsets.
/// The space before a line's first character ([`space_before`]), Insert Aki ([`aki`]) and Tsume
/// ([`cluster_trim`]) come from the cluster's first character, so they do not split a ligature or a
/// letter from its marks either. Warichu Settings count only on characters marked Warichu ([`warichu_alike`]).
fn drawn_alike(a: &CharStyle, b: &CharStyle, vertical: bool) -> bool {
    // Exhaustive, like `shapes_alike`: compare borrowed fields without copying feature lists.
    let CharStyle {
        // Export diagnostics do not change shaping or cluster boundaries.
        fill_source_inks: _,
        stroke_source_inks: _,
        fill_plate_source: _,
        stroke_plate_source: _,
        outlines_darken,
        font_family,
        font_style,
        file_font_id,
        font_version,
        // The name a file gave the font: type is drawn in the face of the family and style.
        font_postscript: _,
        font_axes,
        size,
        leading,
        tracking,
        kerning,
        kerning_before,
        aki_left,
        aki_right,
        tsume,
        optical_kerning,
        baseline_shift,
        h_scale,
        v_scale,
        rotation,
        fill,
        fill_opacity,
        stroke,
        stroke_opacity,
        stroke_width,
        underline,
        strikethrough,
        all_caps,
        features: _,
        style_name,
        overprint_fill,
        overprint_stroke,
        stroke_cap,
        stroke_join,
        stroke_miter_limit,
        stroke_dash,
        stroke_align,
        position,
        small_caps,
        char_align,
        char_direction,
        kashidas,
        proportional_metrics,
        tate_chu_yoko,
        tcy_up_down,
        tcy_left_right,
        standard_vertical_roman,
        // Compared by `warichu_alike`.
        warichu: _,
        warichu_lines: _,
        warichu_gap: _,
        warichu_scale: _,
        warichu_align: _,
        warichu_chars_before: _,
        warichu_chars_after: _,
        digits,
        // A mark glyph moves by its own run's values ([`shape_segment`]), so a mark keeps its
        // letter whatever they are.
        diacritic_horizontal: _,
        diacritic_vertical: _,
        font_height_reference,
        no_break,
        language,
        glyph_alternate,
        // An OpenType feature over its own characters, like `features`.
        glyph_form: _,
        // Where the language and Character Alignment came from, not how the characters look.
        new_type: _,
    } = a;
    // Keep PartialEq's non-reflexive behavior for ignored numeric fields, without cloning styles.
    let offsets = (standard_vertical_roman, tcy_up_down, tcy_left_right);
    let other_offsets = if vertical { (&b.standard_vertical_roman, &b.tcy_up_down, &b.tcy_left_right) } else { offsets };
    kerning_before == &a.kerning_before
        && aki_left == &a.aki_left
        && aki_right == &a.aki_right
        && tsume == &a.tsume
        && offsets == other_offsets
        && font_family == &b.font_family
        && font_style == &b.font_style
        && file_font_id == &b.file_font_id
        && font_version == &b.font_version
        && font_axes == &b.font_axes
        && size == &b.size
        && leading == &b.leading
        && tracking == &b.tracking
        && kerning == &b.kerning
        && optical_kerning == &b.optical_kerning
        && baseline_shift == &b.baseline_shift
        && h_scale == &b.h_scale
        && v_scale == &b.v_scale
        && rotation == &b.rotation
        && fill == &b.fill
        && fill_opacity == &b.fill_opacity
        && stroke == &b.stroke
        && stroke_opacity == &b.stroke_opacity
        && stroke_width == &b.stroke_width
        && underline == &b.underline
        && strikethrough == &b.strikethrough
        && all_caps == &b.all_caps
        && style_name == &b.style_name
        && overprint_fill == &b.overprint_fill
        && overprint_stroke == &b.overprint_stroke
        && outlines_darken == &b.outlines_darken
        && stroke_cap == &b.stroke_cap
        && stroke_join == &b.stroke_join
        && stroke_miter_limit == &b.stroke_miter_limit
        && stroke_dash == &b.stroke_dash
        && stroke_align == &b.stroke_align
        && position == &b.position
        && small_caps == &b.small_caps
        && char_align == &b.char_align
        && char_direction == &b.char_direction
        && kashidas == &b.kashidas
        && proportional_metrics == &b.proportional_metrics
        && tate_chu_yoko == &b.tate_chu_yoko
        && warichu_alike(a, b)
        && digits == &b.digits
        && font_height_reference == &b.font_height_reference
        && no_break == &b.no_break
        && language == &b.language
        && glyph_alternate == &b.glyph_alternate
}

/// Do characters in styles `a` and `b` set warichu alike: neither marked Warichu, whatever their
/// Warichu Settings (which then take no part in setting them), or both marked with the same
/// Warichu Settings?
pub(crate) fn warichu_alike(a: &CharStyle, b: &CharStyle) -> bool {
    a.warichu == b.warichu
        && (!a.warichu
            || (a.warichu_lines == b.warichu_lines
                && a.warichu_gap == b.warichu_gap
                && a.warichu_scale == b.warichu_scale
                && a.warichu_align == b.warichu_align
                && a.warichu_chars_before == b.warichu_chars_before
                && a.warichu_chars_after == b.warichu_chars_after))
}

/// Do text runs in styles `a` and `b` shape alike, so that they are shaped as one piece of text?
/// They do when they differ only in paint and stroke, underline and strikethrough, overprint, the
/// character style's name, leading, baseline shift, rotation, Character Alignment, Character
/// Direction (text is shaped apart where its bidi level changes), Kashidas, the kerning (each glyph takes its
/// run's, see [`shape_segment`]), the space before a line's first character ([`space_before`]),
/// Insert Aki ([`aki`]), Tsume ([`cluster_trim`]), the Adjust Diacritic Positions (each mark glyph takes
/// its run's), the OpenType features, the East Asian glyph form and the tracking (each run's features,
/// and the standard ligatures its tracking drops ([`ligatures_suppressed_by`]), apply to its own
/// characters, as features over a range of the one buffer).
fn shapes_alike(a: &CharStyle, b: &CharStyle) -> bool {
    // Every field is named, so that a new attribute has to be sorted into one group or the other.
    let CharStyle {
        // Export diagnostics do not change shaping or cluster boundaries.
        fill_source_inks: _,
        stroke_source_inks: _,
        fill_plate_source: _,
        stroke_plate_source: _,
        outlines_darken: _,
        font_family,
        font_style,
        file_font_id,
        font_version,
        // The name a file gave the font: type is shaped in the face of the family and style.
        font_postscript: _,
        font_axes,
        size,
        leading: _,
        // Each glyph takes its run's; past the ligature limits it also turns standard ligatures off
        // over its run's own characters, with `features`.
        tracking: _,
        kerning: _,
        kerning_before: _,
        aki_left: _,
        aki_right: _,
        tsume: _,
        optical_kerning: _,
        baseline_shift: _,
        h_scale,
        v_scale,
        rotation: _,
        fill: _,
        fill_opacity: _,
        stroke: _,
        stroke_opacity: _,
        stroke_width: _,
        underline: _,
        strikethrough: _,
        all_caps,
        // Runs with different feature lists shape as one buffer: each run's features apply to its
        // own characters only ([`shape_segment`]).
        features: _,
        style_name: _,
        overprint_fill: _,
        overprint_stroke: _,
        stroke_cap: _,
        stroke_join: _,
        stroke_miter_limit: _,
        stroke_dash: _,
        stroke_align: _,
        position,
        small_caps,
        char_align: _,
        char_direction: _,
        kashidas: _,
        proportional_metrics,
        tate_chu_yoko,
        tcy_up_down: _,
        tcy_left_right: _,
        standard_vertical_roman: _,
        // A warichu block is shaped apart from the text around it and from a block with other
        // settings: its characters are set at their own size and stacked by its settings
        // ([`warichu_alike`]).
        warichu: _,
        warichu_lines: _,
        warichu_gap: _,
        warichu_scale: _,
        warichu_align: _,
        warichu_chars_before: _,
        warichu_chars_after: _,
        digits,
        diacritic_horizontal: _,
        diacritic_vertical: _,
        font_height_reference,
        no_break,
        language,
        glyph_alternate,
        // Applied as a feature over its run's own characters, with `features`.
        glyph_form: _,
        // Where the language and Character Alignment came from, not how the characters look.
        new_type: _,
    } = a;
    *font_family == b.font_family
        && warichu_alike(a, b)
        && *font_style == b.font_style
        && *file_font_id == b.file_font_id
        && *font_version == b.font_version
        && *font_axes == b.font_axes
        && *size == b.size
        && *h_scale == b.h_scale
        && *v_scale == b.v_scale
        && *all_caps == b.all_caps
        && *position == b.position
        && *small_caps == b.small_caps
        && *proportional_metrics == b.proportional_metrics
        && *tate_chu_yoko == b.tate_chu_yoko
        && *digits == b.digits
        && *font_height_reference == b.font_height_reference
        && *no_break == b.no_break
        && *language == b.language
        // A choice applies to the first character of its source run. Even equal choices on
        // neighboring runs must shape separately so ligatures cannot absorb either character.
        && glyph_alternate.is_none()
        && b.glyph_alternate.is_none()
}

/// The characters of the text that need a glyph of their own, in the numeral system
/// `digits`: not what the layout handles itself (tab, line and paragraph breaks), joiners or
/// variation selectors.
pub fn drawn_chars(text: &str, digits: Digits) -> impl Iterator<Item = char> + '_ {
    craft::font_catalog::drawable_characters(text, move |c| digits.map(c))
}

/// The characters one face needs to draw all of `text` in style `st`, which the layout picks a face
/// by: those of [`drawn_chars`], with the capitals in place of the letters as typed for All Caps,
/// and for the lowercase letters of synthesized Small Caps.
pub fn cased_chars<'a>(text: &'a str, st: &'a CharStyle) -> impl Iterator<Item = char> + 'a {
    text.graphemes(true).flat_map(|cluster| cluster_chars(cluster, st))
}

/// The text of `runs` in the pieces it is shaped in, each with the style of its first run: adjacent
/// runs that shape alike (a change of color) are one piece, so a letter and its mark in two such
/// runs are one grapheme cluster. Inline graphics, which are drawn without a glyph, are left out.
pub fn shaped_texts(runs: &[TextRun]) -> Vec<(&CharStyle, Cow<'_, str>)> {
    shaped_pieces(runs).into_iter().filter(|p| !p.inline).map(|p| (p.st, p.text)).collect()
}

/// A piece of [`shaped_texts`], or an inline graphic.
pub(crate) struct Piece<'a> {
    /// The style of the first run in this piece.
    pub st: &'a CharStyle,
    text: Cow<'a, str>,
    /// Where the piece starts in the text of all the runs.
    start: usize,
    /// Where each run after the first starts in `text`.
    starts: Vec<usize>,
    /// Whether this piece draws an inline graphic.
    pub inline: bool,
}

/// `runs` in the pieces of [`shaped_texts`], inline graphics included.
pub(crate) fn shaped_pieces(runs: &[TextRun]) -> Vec<Piece<'_>> {
    let mut pieces: Vec<Piece<'_>> = vec![];
    let mut end = 0;
    for r in runs.iter().filter(|r| !r.text.is_empty()) {
        let start = end;
        end += r.text.len();
        let inline = r.inline.is_some();
        match pieces.last_mut() {
            Some(last) if !last.inline && !inline && shapes_alike(last.st, &r.style) => {
                last.starts.push(last.text.len());
                last.text.to_mut().push_str(&r.text);
            }
            _ => pieces.push(Piece { st: &r.style, text: Cow::Borrowed(&r.text), start, starts: vec![], inline }),
        }
    }
    pieces
}

/// Does one of `runs`, in order, start inside the grapheme cluster at `cluster` and not at its
/// start? `start` gives a run's first byte. The characters of such a cluster can be drawn apart, so
/// a face needs a glyph for each of them.
fn starts_inside<T>(runs: &[T], start: impl Fn(&T) -> usize, cluster: &Range<usize>) -> bool {
    runs.get(runs.partition_point(|r| start(r) <= cluster.start)).is_some_and(|r| start(r) < cluster.end)
}

/// The characters of `text` drawn in style `st` ([`cased_chars`]) that `face` has no glyph for (all
/// of them without a face). A letter and its marks need no glyphs of their own in a face that has
/// the composed letter: `e` and U+0301 are drawn with the glyph of `é`. A U+FFFD that starts
/// `text` and that the face draws with a chosen glyph ([`CharStyle::glyph_alternate`]) needs none.
/// The text has no paragraph, so its brackets are taken as set left to right ([`undrawn_in_text`]).
pub fn undrawn_chars(face: Option<&FontFace>, text: &str, st: &CharStyle) -> Vec<char> {
    let Some(face) = face else { return cased_chars(text, st).collect() };
    undrawn_in(face, face.character_map().as_ref(), text, &[], st, |_| false).collect()
}

impl Piece<'_> {
    /// Each grapheme cluster of the piece as typed, whether one run holds all of it, and where it starts
    /// in the text of all the runs.
    pub(crate) fn clusters(&self) -> impl Iterator<Item = (&str, bool, usize)> {
        self.text.grapheme_indices(true).map(move |(at, cluster)| {
            let whole = !starts_inside(&self.starts, |s| *s, &(at..at + cluster.len()));
            (cluster, whole, self.start + at)
        })
    }

    /// `cluster`, one of [`Self::clusters`], as the shaper reads it ([`cased_text`]).
    pub(crate) fn cased_cluster(&self, cluster: &str) -> String {
        cased_text(cluster, self.st.digits, self.st.all_caps || small_capital(cluster, self.st))
    }
}

/// [`undrawn_chars`] of each of [`shaped_texts`] of the runs of `t`, in the face that `face_of` gives for
/// its style. A letter and a mark in two runs each need a glyph, also when they are in one text. A bracket
/// set right to left needs its own glyph or that of the one that mirrors it ([`MirroredBytes`]).
pub fn undrawn_in_text(t: &TextObject, face_of: impl Fn(&CharStyle) -> Option<Arc<FontFace>>) -> Vec<char> {
    let mirrored = MirroredBytes::of(t);
    let mut undrawn = vec![];
    for Piece { st, text, start, starts, .. } in shaped_pieces(&t.runs).into_iter().filter(|p| !p.inline) {
        match face_of(st) {
            Some(face) => {
                let map = face.character_map();
                undrawn.extend(undrawn_in(&face, map.as_ref(), &text, &starts, st, |at| mirrored.holds(start + at)));
            }
            None => undrawn.extend(cased_chars(&text, st)),
        }
    }
    undrawn
}

/// [`undrawn_chars`] of `text`, whose runs after the first start at `starts`, in `face`, whose
/// character map is `map`. `mirrored` says whether a bracket at a byte of `text` is drawn as the one that
/// mirrors it.
fn undrawn_in<'a>(
    face: &'a FontFace,
    map: Option<&'a CharacterMap<'_>>,
    text: &'a str,
    starts: &'a [usize],
    st: &'a CharStyle,
    mirrored: impl Fn(usize) -> bool + 'a,
) -> impl Iterator<Item = char> {
    let has = move |c| in_face(map, c);
    text.grapheme_indices(true).flat_map(move |(at, cluster)| {
        if cluster_chars(cluster, st).all(|c| draws(map, c, mirrored(at))) || drawn_by_choice(&[(0..text.len(), st)], at, cluster, face) {
            return vec![];
        }
        let whole = !starts_inside(starts, |s| *s, &(at..at + cluster.len()));
        crate::coverage::undrawn(&cased_text(cluster, st.digits, st.all_caps || small_capital(cluster, st)), whole, Some(face), has)
    })
}

/// The grapheme clusters `runs` are shaped in, in order: how many characters each holds, and whether
/// they are drawn as capitals: in All Caps, and in synthesized Small Caps when the cluster starts
/// with a lowercase letter.
pub fn drawn_clusters(runs: &[TextRun]) -> Vec<(usize, bool)> {
    let mut clusters = vec![];
    for Piece { st, text, .. } in shaped_pieces(runs) {
        clusters.extend(text.graphemes(true).map(|cluster| (cluster.chars().count(), st.all_caps || small_capital(cluster, st))));
    }
    clusters
}

/// [`cased_chars`] of one grapheme cluster, which is drawn in capitals or as typed as a whole.
pub(crate) fn cluster_chars<'a>(cluster: &'a str, st: &CharStyle) -> impl Iterator<Item = char> + use<'a> {
    let upper = st.all_caps || small_capital(cluster, st);
    drawn_chars(cluster, st.digits).flat_map(move |c| {
        let (typed, capitals) = if upper { (None, Some(c.to_uppercase())) } else { (Some(c), None) };
        typed.into_iter().chain(capitals.into_iter().flatten())
    })
}

/// `text` as the shaper reads it: in numeral system `digits`, and in capitals when `upper`. It keeps
/// the joiners and variation selectors that [`cased_chars`] leaves out.
pub fn cased_text(text: &str, digits: Digits, upper: bool) -> String {
    let digits = text.chars().map(|c| digits.map(c));
    if upper { digits.flat_map(char::to_uppercase).collect() } else { digits.collect() }
}

/// Does synthesized Small Caps draw grapheme cluster `cluster` as smaller capitals: does it start
/// with a lowercase letter (All Caps draws every letter as a full-size capital)? A mark on its own
/// is drawn as typed.
fn small_capital(cluster: &str, st: &CharStyle) -> bool {
    st.small_caps.is_some() && !st.all_caps && cluster.chars().next().is_some_and(|c| !is_mark(c) && st.digits.map(c).is_lowercase())
}

/// Is `cluster`, at byte `at`, a U+FFFD that starts one of `runs` and is drawn in `face` with the
/// glyph chosen for it ([`CharStyle::glyph_alternate`])? U+FFFD holds the place of a glyph that no
/// character stands for. Any other character that `face` has no glyph for is drawn in a font that
/// has one, which a choice of `face` does not fit. A choice is not drawn in All Caps.
fn drawn_by_choice(runs: &[(Range<usize>, &CharStyle)], at: usize, cluster: &str, face: &FontFace) -> bool {
    const PLACEHOLDER: char = char::REPLACEMENT_CHARACTER;
    let Some((run, st)) = runs.get(runs.partition_point(|(r, _)| r.start < at)) else { return false };
    let Some(choice) = st.glyph_alternate.as_ref().filter(|_| run.start == at && !st.all_caps) else { return false };
    cluster.strip_prefix(PLACEHOLDER) == Some("") && face.draws(choice, PLACEHOLDER)
}

/// Does the face with character map `map` have a glyph for `c`? Yes for a face that cannot be read
/// (`None`); a face with an empty map has none.
fn in_face(map: Option<&CharacterMap<'_>>, c: char) -> bool {
    map.is_none_or(|m| m.map(c).is_some())
}

/// Does the face with character map `map` draw `c`, `mirrored` or not? The shaper draws a bracket that is set
/// right to left with the glyph of the one that mirrors it, so the face needs either of the two. A complex
/// script that isn't shaped is drawn with the glyphs of its own characters.
pub(crate) fn draws(map: Option<&CharacterMap<'_>>, c: char, mirrored: bool) -> bool {
    in_face(map, c) || (mirrored && crate::mirrored_char(c).is_some_and(|mirror| in_face(map, mirror)))
}

/// Is the grapheme cluster `cluster` made of hidden characters, which a line break isn't, and does
/// `face` have glyphs for them or hide them ([`crate::coverage::hides`])?
fn takes_unseen(face: &FontFace, cluster: &str) -> bool {
    let has = |c| face.covers(c);
    cluster.chars().all(|c| crate::coverage::is_hidden(c) && (has(c) || crate::coverage::hides(c, has)))
}

/// Does shaping `piece`, of a text with the bytes `mirrored`, with primary face `face` send a visible
/// character to a fallback face, because `face` has no glyph for it ([`undrawn_in_text`])? White space and
/// format controls ([`crate::justify::is_format_control`]) show nothing, so they don't count; a combining
/// mark does.
pub(crate) fn lacks_a_glyph(face: &FontFace, piece: &Piece<'_>, mirrored: &MirroredBytes) -> bool {
    let map = face.character_map();
    let mut undrawn = undrawn_in(face, map.as_ref(), &piece.text, &piece.starts, piece.st, |at| mirrored.holds(piece.start + at));
    undrawn.any(|c| !c.is_whitespace() && !crate::justify::is_format_control(c))
}

/// The face of a grapheme cluster drawn as `drawn` ([`cased_text`]) that the primary face
/// (character map `pmap`) lacks a character of. The primary face draws it when it has the letters
/// composed with their marks ([`crate::coverage`]) and the cluster is `whole`, in one run. Otherwise
/// it is the first fallback face of one of its characters that draws all of it, else any loaded face
/// that does, so that a letter's marks are shaped with it and attach to it (#4491); when there is
/// none, the face its first character takes on its own. When that face does not draw and shape all of
/// it, a web build is asked for one ([`FontDb::ask_for_cluster`]).
fn cluster_face(db: &FontDb, primary: &Arc<FontFace>, pmap: Option<&CharacterMap<'_>>, drawn: &str, whole: bool) -> Arc<FontFace> {
    let draws = |face: &FontFace, has: &dyn Fn(char) -> bool| crate::coverage::undrawn(drawn, whole, Some(face), has).is_empty();
    if draws(primary, &|c| in_face(pmap, c)) {
        return primary.clone();
    }
    let take = |face: Arc<FontFace>| {
        db.ask_for_cluster(drawn, whole, &face);
        face
    };
    let fallback = |c| db.fallback_for_style(c, primary.id(), primary.weight, primary.italic);
    let typed: Vec<char> = drawn_chars(drawn, Digits::Default).collect();
    // A face with the composed letter alone is found by that letter, and one that draws the cluster with
    // another letter on the way there, or with only some of the marks composed, by that one.
    let composes = whole && typed.len() > 1;
    let composed = typed.iter().copied().nfc().filter(|_| composes);
    let others = std::iter::once_with(|| crate::coverage::characters_of_other_fonts(drawn)).filter(|_| composes).flatten();
    let candidates = typed.iter().copied().chain(composed).chain(others);
    // Each character and each face is tried once, so that a long run of marks takes linear time.
    let mut seen = HashSet::new();
    let mut wanted = Vec::new();
    let tried = RefCell::new(HashSet::new());
    let draws_all = |face: &FontFace| tried.borrow_mut().insert(face.id()) && draws(face, &|c| face.covers(c));
    if let Some(face) = candidates.filter(|c| seen.insert(*c)).inspect(|&c| wanted.push(c)).filter_map(fallback).find(|face| draws_all(face)) {
        return take(face);
    }
    // The fonts of the single characters can each have only a part of the cluster while another
    // loaded font has all of it. Such a font has the cluster's letter in one of its forms.
    let whole_face = |c| db.loaded_fallback_matching(c, primary.id(), primary.weight, primary.italic, &draws_all);
    let letters = wanted.into_iter().enumerate().filter(|&(i, c)| typed.len() > 1 && (i == 0 || !is_mark(c)));
    if let Some(face) = letters.map(|(_, c)| c).find_map(whole_face) {
        return take(face);
    }
    let own = typed.first().copied().filter(|&c| !in_face(pmap, c)).and_then(fallback);
    take(own.unwrap_or_else(|| primary.clone()))
}

/// The glyphs of `text` without shaping: each character's own, in numeral system `digits` and in
/// capitals when `upper`, with its advance (glyph id, cluster, x advance, x and y offset). A letter
/// and its marks are drawn composed when only the composed letter has a glyph. `start` is the first
/// byte of `text` in the whole text.
fn nominal_glyphs(face: &FontFace, text: &str, start: usize, digits: Digits, upper: bool) -> Vec<(u32, u32, i32, i32, i32)> {
    let Some(font) = face.skrifa() else { return vec![] };
    let map = CharacterMap::new(&font);
    let metrics = font.glyph_metrics(Size::unscaled(), face.location());
    let has = |c| map.map(c).is_some();
    let glyph = |c: char, at: usize| {
        // Format characters (joiners, direction marks) have no glyph of their own in most
        // fonts, and the shaper hides them: draw the space's glyph with no advance.
        let (gid, advance) = if crate::justify::is_format_control(c) {
            (map.map(' ').unwrap_or_default(), 0.0)
        } else {
            let gid = map.map(c).unwrap_or_default();
            (gid, metrics.advance_width(gid).unwrap_or(face.upem as f32 * 0.5))
        };
        (gid.to_u32(), (start + at) as u32, advance.round() as i32, 0, 0)
    };
    let mut glyphs = vec![];
    for (at, cluster) in text.grapheme_indices(true) {
        let drawn = cased_text(cluster, digits, upper);
        if !drawn_chars(&drawn, Digits::Default).all(has)
            && let Some(composed) = crate::coverage::composed(&drawn, ShaperRules::of(face, &drawn), has)
        {
            // A format character would show as a glyph of the letter, so it is left out.
            glyphs.extend(composed.into_iter().filter(|&c| !crate::justify::is_format_control(c)).map(|c| glyph(c, at)));
            continue;
        }
        for (i, c) in cluster.char_indices() {
            let c = digits.map(c);
            if upper {
                glyphs.extend(c.to_uppercase().map(|c| glyph(c, at + i)));
            } else {
                glyphs.push(glyph(c, at + i));
            }
        }
    }
    glyphs
}

/// The script `c` is shaped in: Japanese and Chinese text mixes Han, Hiragana, Katakana and
/// Bopomofo, shaped together (splitting them would cost a shaper call per change of script).
fn shaping_script(c: char) -> Script {
    match c.script() {
        Script::Hiragana | Script::Katakana | Script::Bopomofo => Script::Han,
        s => s,
    }
}

fn strong_shaping_script(c: char) -> Option<Script> {
    let script = shaping_script(c);
    (!matches!(script, Script::Common | Script::Inherited)).then_some(script)
}

/// Reports whether the text shares one shaping script and bidirectional level.
pub fn has_single_ligature_segment(text: &str) -> bool {
    let mut scripts = text.graphemes(true).filter_map(|cluster| cluster.chars().next()).filter(|&c| !is_mark(c)).filter_map(strong_shaping_script);
    let first = scripts.next();
    scripts.all(|script| first == Some(script))
        && crate::layout::para_bidi(text, None)
            .is_none_or(|bidi| bidi.levels.first().is_none_or(|first| bidi.levels.iter().all(|level| level == first)))
}

/// The synthetic glyph of an inline graphic run (`range` = its one character).
///
/// The art is scaled uniformly to `scale` x the font size tall, its left edge on the pen and its
/// vertical centre on the middle of the cap height raised by the inline's shift (see
/// [`InlineArt`]). Its advance is the scaled art width plus tracking, its character's manual
/// kerning, the space before it at a line's start ([`space_before`]) and its Insert Aki ([`aki`]).
/// Right to left in horizontal type the manual kerning also moves the art right by the value, as it
/// moves a letter's glyph, and Insert Aki moves it as it moves a letter's glyph. The art doesn't take the run's Horizontal Scale; the tracking and the
/// kerning do, as after a letter ([`spacing_scale`]). The glyph's ascent and descent grow to the
/// art's extent so a tall graphic opens up its line. A missing symbol takes a square of the same
/// height and draws nothing.
#[allow(clippy::too_many_arguments)]
fn inline_glyph(
    face: &Arc<FontFace>,
    st: &CharStyle,
    art: &InlineArt,
    run: usize,
    range: Range<usize>,
    text: &str,
    level: Level,
    vertical: bool,
) -> SGlyph {
    let size = if st.size.is_finite() { st.size.max(0.0) } else { 0.0 };
    let vs = if st.v_scale.is_finite() { st.v_scale / 100.0 } else { 1.0 };
    let km = size / face.upem;
    let (ascent, descent, cap, xh) = (face.ascent * km * vs, face.descent * km * vs, face.cap_height * km * vs, face.x_height * km * vs);
    let h = art.safe_scale() * size;
    let mid = cap * 0.5 + art.safe_shift();
    let bshift = if st.baseline_shift.is_finite() { st.baseline_shift } else { 0.0 };
    let art_bounds = art.bounds.filter(|b| b.height() > 1e-9 && b.width().is_finite() && b.height().is_finite());
    let (xf, width, drawn) = match art_bounds {
        Some(b) if h > 0.0 => {
            let k = h / b.height();
            let xf = kurbo::Affine::translate((0.0, -mid)) * kurbo::Affine::scale(k) * kurbo::Affine::translate((-b.x0, -(b.y0 + b.y1) * 0.5));
            (xf, b.width() * k, Some(b))
        }
        _ => (kurbo::Affine::IDENTITY, h, None),
    };
    let spacing_em = size * spacing_scale(st, vertical);
    let tracking = Some(st.tracking / 1000.0 * spacing_em).filter(|t| t.is_finite()).unwrap_or(0.0);
    let manual_kern = st.kerning.map(|v| v / 1000.0 * spacing_em).filter(|k| k.is_finite()).unwrap_or(0.0);
    let before = space_before(text, range.start, st, spacing_em);
    let (aki_left, aki_right) = aki(st, spacing_em);
    let adv = width + tracking + manual_kern + before + aki_left + aki_right;
    let aki_shift = if level.is_rtl() && !vertical { aki_right } else { aki_left };
    SGlyph {
        face: face.clone(),
        gid: 0,
        byte: range.start,
        len: range.len().max(1),
        run,
        adv: if adv.is_finite() { adv } else { 0.0 },
        mark: false,
        tracking: if adv.is_finite() { tracking } else { 0.0 },
        dx: 0.0,
        dy: 0.0,
        kern_shift: if level.is_rtl() && !vertical { manual_kern } else { before } + aki_shift,
        aki_shift,
        aki: if adv.is_finite() { aki_left + aki_right } else { 0.0 },
        tsume_shift: 0.0,
        tsume: 0.0,
        // Not used to draw (the art has its own transform), but they make the glyph's em box
        // its run's em: Character Alignment and Top-to-Top leading treat an inline graphic as a
        // character of its run's size, whatever its scale (see `layout::glyph_em`).
        sx: if km.is_finite() { km * vs } else { 0.0 },
        sy: if km.is_finite() { km * vs } else { 0.0 },
        spacing_em,
        spacing: if adv.is_finite() { adv - width } else { 0.0 },
        bshift,
        rotation: 0.0,
        turns_in_cell: false,
        turn: None,
        flat_turn_center: None,
        ascent: ascent.max(mid + h * 0.5),
        descent: descent.max(h * 0.5 - mid),
        leading: st.effective_leading(),
        cap,
        xh,
        ch: text.get(range.clone()).and_then(|s| s.chars().next()).unwrap_or(INLINE_CHAR),
        tcy: None,
        wari: None,
        lead: 0.0,
        proportional: false,
        vpal: None,
        // U+FFFC is a bidi neutral (ON): its level, resolved from its neighbours, places it in
        // RTL text like any other glyph once the line is reordered.
        level,
        inline: Some(InlineBox { art: drawn, xf, reach: (h * 0.5 + mid + bshift, h * 0.5 - mid - bshift), align: 0.0 }),
        word_end: false,
        keeps_word: false,
        keeps_next: false,
        joins_next: false,
        no_break: st.no_break,
        vertical_roman: false,
        upright: false,
        cursive: false,
        hyphen_language: crate::hyphen::Language::None,
        hyphen: None,
        hyphen_stroked: false,
    }
}

/// A piece of text shaped in one go: one face and, for Small Caps, one case, in runs that shape
/// alike ([`shapes_alike`]).
#[derive(Clone)]
struct Segment<'a> {
    db: &'a FontDb,
    range: Range<usize>,
    /// All the runs, and the indices of those the piece's shaping span takes in.
    runs: &'a [(Range<usize>, &'a CharStyle)],
    source_runs: Range<usize>,
    /// The style of the span's first run, which the others shape alike with.
    st: &'a CharStyle,
    face: Arc<FontFace>,
    /// Lowercase letters drawn as synthesized small capitals.
    small: bool,
    level: Level,
}

/// A segment shaped in one style: each glyph's id, cluster, x advance and x and y offset (font
/// units), whether `palt` gave it another advance, and what `vpal` does to it.
#[derive(Default)]
struct Shaped {
    raw: Vec<(u32, u32, i32, i32, i32)>,
    proportional: Vec<bool>,
    vpal: Vec<Option<VAdjust>>,
    /// Each glyph's own character (cluster at character level), when harakat are styled apart
    /// from their letters and the character-level pass matches ([`crate::harakat`]); empty
    /// otherwise (glyphs keep their shaping-cluster start).
    chars: Vec<u32>,
    /// Advance and offsets without pair kerning, for Tsume and rotated cells.
    unkerned: Vec<(i32, i32, i32)>,
}

/// The features that turn the whole-text features `base` into `own` over the clusters `range`, put
/// after `base` so that they win there: each feature of `own` that `base` lacks or has with
/// another value, and each of `base` that `own` leaves out, back at the value the shaper has
/// without it (on for the default features, off for the rest).
fn ranged_features(base: &[Feature], own: &[Feature], range: Range<usize>, out: &mut Vec<Feature>) {
    const ON_BY_DEFAULT: [&[u8; 4]; 10] = [b"kern", b"liga", b"clig", b"rlig", b"calt", b"apkn", b"vkrn", b"vapk", b"ccmp", b"locl"];
    for f in own.iter().filter(|f| !base.iter().any(|b| b.tag == f.tag && b.value == f.value)) {
        out.push(feature_over(f.tag, f.value, &range));
    }
    for b in base.iter().filter(|b| !own.iter().any(|f| f.tag == b.tag)) {
        let default = ON_BY_DEFAULT.iter().any(|t| Tag::new(t) == b.tag);
        out.push(feature_over(b.tag, u32::from(default), &range));
    }
}

/// The feature `tag` at `value` over the clusters `range`, its end left out. harfrust's
/// `Feature::new` stores an exclusive end one cluster short and then applies it as exclusive, so
/// a range that ends in a one-byte character would miss it: it is given an inclusive end.
fn feature_over(tag: Tag, value: u32, range: &Range<usize>) -> Feature {
    Feature::new(tag, value, range.start..=range.end)
}

/// The font's pair kerning, along the line and down the column, turned off over the clusters
/// `range`; no features for an empty range.
fn pair_kerning_off(range: &Range<usize>) -> Vec<Feature> {
    let tags: &[&[u8; 4]] = if range.is_empty() { &[] } else { &[b"kern", b"apkn", b"vkrn", b"vapk"] };
    tags.iter().map(|t| feature_over(Tag::new(t), 0, range)).collect()
}

/// Is `c` a combining mark, a variation selector or a joiner: a part of the character before it?
pub fn is_mark(c: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    matches!(get_general_category(c), GeneralCategory::NonspacingMark | GeneralCategory::SpacingMark | GeneralCategory::EnclosingMark)
        || matches!(c, '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}')
}

/// Give each soft hyphen of `text`, which starts at source byte `start`, a glyph of its own in `glyphs`
/// (glyph ID, cluster, advances and offsets, in drawing order). The shaper draws a soft hyphen as the
/// space's glyph, but in a face without a space it takes the glyph out, and the character after it can
/// take its cluster: lines could not end there. A soft hyphen inside a ligature stays part of it.
fn keep_soft_hyphens(glyphs: &mut Vec<(u32, u32, i32, i32, i32, i32)>, face: &FontFace, text: &str, start: usize, rtl: bool) {
    if !text.contains(SOFT_HYPHEN) || face.glyph_for(' ') != 0 {
        return;
    }
    // From the last on, so that the character after each one has its glyph.
    for (i, hyphen) in text.rmatch_indices(SOFT_HYPHEN) {
        let after = i + hyphen.len();
        let (Ok(at), Ok(next)) = (u32::try_from(start + i), u32::try_from(start + after)) else { continue };
        let first_of = |cluster: u32| glyphs.partition_point(|g| if rtl { g.1 > cluster } else { g.1 < cluster });
        let (place, next_place) = (first_of(at), first_of(next));
        let taken = glyphs.get(place).is_some_and(|g| g.1 == at);
        let next_starts = after >= text.len() || glyphs.get(next_place).is_some_and(|g| g.1 == next);
        if taken == next_starts {
            continue;
        }
        let mut moved = 0;
        for g in glyphs.iter_mut().skip(place).take_while(|g| g.1 == at) {
            g.1 = next;
            moved += 1;
        }
        // Right to left, the character after it is drawn before it.
        glyphs.insert(if rtl { place + moved } else { place }, (0, at, 0, 0, 0, 0));
    }
}

/// The hyphenation language of the run at `run`, set in `st`. `last` keeps the run asked for last and
/// its language, so that a run's language tag is read once and not for each of its glyphs.
fn run_language(last: &mut Option<(usize, crate::hyphen::Language)>, run: usize, st: &CharStyle) -> crate::hyphen::Language {
    match *last {
        Some((of, language)) if of == run => language,
        _ => last.insert((run, crate::hyphen::Language::from_tag(st.language.as_deref()))).1,
    }
}

/// The most pieces ending in turned characters that are shaped as one buffer. Longer text is shaped
/// apart after a turned character, where no pair kerning applies.
const MAX_TURNED_PIECES: usize = 64;

/// Shape `seg` and append its glyphs to `out`. Each glyph takes the tracking, kerning, baseline
/// shift, rotation and leading of its own source run. The font's kerning pairs apply after the
/// characters with automatic kerning: the manual value replaces the font's pair after its
/// character, and a character before it with automatic kerning keeps the font's pair with it
/// (except before a character that All Caps or Small Caps sets as several letters, such as ß as
/// SS). Character Rotation turns off the font's pair after a character in horizontal type in the
/// same way. A cluster that would take in characters of runs with different drawing attributes (a
/// ligature, a base with its marks) is not formed, except for paint-only harakat differences.
fn shape_segment(text: &str, context: &Range<usize>, seg: &Segment, feats: &OtFeatures, out: &mut Vec<SGlyph>) {
    let Segment { db, range, runs, source_runs, st, face, small, level } = seg;
    let (range, small) = (range.clone(), *small);
    #[cfg(test)]
    crate::layout::count_layout_work(range.len());
    // The source runs the segment's bytes lie in (a span can hold many segments).
    let span = runs.get(source_runs.clone()).unwrap_or_default();
    let first = span.partition_point(|(r, _)| r.end <= range.start);
    let last = span.partition_point(|(r, _)| r.start < range.end).max(first);
    let source_runs = &(source_runs.start + first..source_runs.start + last);
    let text_seg = &text[range.clone()];
    // The segment's script: that of its first character of a script of its own.
    let first_script = text_seg.chars().map(|c| c.script()).find(|s| !matches!(s, Script::Common | Script::Inherited));
    // A Standard composer sets a complex script glyph by glyph (no layout tables, nominal glyphs).
    // shortcut: decided for the whole segment by its first strong script, as `cursive` is; segments
    // already split where the script changes.
    let unshaped = feats.unshaped_complex && first_script.is_some_and(is_complex_script);
    // Unshaped letters don't join, so they are not bent along a path as joined ones are.
    let cursive = first_script.is_some_and(joins) && !unshaped;
    let full = st.size.max(0.0);
    // Superscript/subscript and small capitals shrink the glyphs; line metrics keep the full size.
    let (_, pos_shift) = st.position.scale_shift(full);
    let size = glyph_size(st, small);
    let k = size / face.upem;
    let km = full / face.upem;
    let hs = st.h_scale / 100.0;
    let vs = st.v_scale / 100.0;
    // The em the tracking and manual kerning are thousandths of: in horizontal type, as the
    // Horizontal Scale draws it ([`spacing_scale`]; the runs shaped together share the scale). In
    // vertical type the layout scales them once it knows which characters stand upright.
    let spacing_em = size * spacing_scale(st, feats.vertical);
    let ascent = face.ascent * km * vs;
    let descent = face.descent * km * vs;
    let cap = face.cap_height * km * vs;
    let xh = face.x_height * km * vs;
    let upper = st.all_caps || small;
    let first_char = |byte: usize| text[byte..].chars().next().unwrap_or(' ');
    // The source run of the character at `byte`: its index and style.
    let run_at = |byte: usize| {
        let i = source_run_at(runs, source_runs, byte).unwrap_or(source_runs.start);
        (i, runs.get(i).map_or(*st, |(_, s)| *s))
    };
    // The starts of the source runs inside the segment.
    let boundaries = || runs.get(source_runs.clone()).unwrap_or_default().iter().map(|(r, _)| r.start).filter(|&b| b > range.start && b < range.end);
    // Shape the pieces of the segment between the bytes `at` (ascending, inside it) on their own.
    let shape_apart = |at: Vec<usize>, out: &mut Vec<SGlyph>| {
        let ends = at.iter().copied().chain([range.end]);
        for (start, end) in std::iter::once(range.start).chain(at.iter().copied()).zip(ends) {
            shape_segment(text, context, &Segment { range: start..end, ..seg.clone() }, feats, out);
        }
    };
    // The characters of a stacked warichu block turn in the block.
    let uses_turn_cell = |s: &CharStyle| !feats.vertical && !feats.pen_rotation && (!s.warichu || feats.warichu_in_line);
    let turns = |s: &CharStyle| s.rotation != 0.0 && uses_turn_cell(s);
    let manual = |byte: usize| run_at(byte).1.kerning.is_some();
    let mixed_kerning = boundaries().any(|b| manual(b) != manual(range.start));
    let optical = |byte: usize| run_at(byte).1.optical_kerning;
    let mode_boundaries: Vec<usize> = boundaries().filter(|&b| !feats.vertical && optical(b - 1) && !optical(b)).collect();
    if !mode_boundaries.is_empty() {
        return shape_apart(mode_boundaries, out);
    }
    let turned = |byte: usize| turns(run_at(byte).1);
    let turn_ends = || boundaries().filter(|&b| turned(b - 1) && !turned(b));
    let mut manual_ends: Vec<usize> = boundaries().filter(|&b| manual(b - 1) && !manual(b)).collect();
    // The shaper reads the whole buffer for each kerning range of `shape_pairs`.
    manual_ends.extend(turn_ends().skip(MAX_TURNED_PIECES - 1).step_by(MAX_TURNED_PIECES));
    manual_ends.sort_unstable();
    manual_ends.dedup();
    if !manual_ends.is_empty() {
        return shape_apart(manual_ends, out);
    }
    // Harakat styled apart from their letters (paint only), and harakat and Hebrew points with
    // diacritic positions of their own: shaped with them, each glyph then takes its own
    // character's run ([`crate::harakat`]).
    let mark_boundaries: Vec<usize> = boundaries()
        .filter(|&b| {
            let (before, after) = (run_at(b - 1).1, run_at(b).1);
            before != after
                && (crate::harakat::paint_only_mark_boundary(text, b, before, after)
                    || crate::harakat::diacritic_mark_boundary(text, b, before, after))
        })
        .collect();
    // The face's mark classes, read once when any of the segment's runs moves its marks.
    let moves_marks =
        runs.get(source_runs.clone()).unwrap_or_default().iter().any(|(_, s)| s.diacritic_horizontal != 0.0 || s.diacritic_vertical != 0.0);
    let diacritic_classes = if moves_marks { crate::harakat::mark_classes(face) } else { None };
    // Source run starts are sorted. Reuse their classification when checking cluster splits.
    let styled_marks = !mark_boundaries.is_empty();
    let char_level = std::cell::Cell::new(false);

    // Runs that differ only in their OpenType feature lists, or in whether their tracking drops
    // standard ligatures, are shaped as one buffer: the features of each run apply to its own
    // characters only (a feature with a range of clusters, which here are source bytes), over those
    // of `base_style`, whose features apply to the whole segment. So a feature or an alternate
    // (`salt=2`) on one letter of an Arabic word leaves the joining, ligatures and kerning of the
    // whole word to the shaper, as the same text without it.
    // `variant` makes a style's features and `base` is what it makes for `base_style`.
    let run_features = |variant: &dyn Fn(&CharStyle) -> Vec<Feature>, base_style: &CharStyle, base: &[Feature]| {
        let mut ranged = Vec::new();
        let same_features = |s: &CharStyle| {
            s.features == base_style.features
                && s.glyph_form == base_style.glyph_form
                && ligatures_suppressed_by(s.tracking) == ligatures_suppressed_by(base_style.tracking)
        };
        for (r, run_style) in runs.get(source_runs.clone()).unwrap_or_default() {
            let (a, b) = (r.start.max(range.start), r.end.min(range.end));
            if a < b && !same_features(run_style) {
                let own = variant(&CharStyle {
                    features: run_style.features.clone(),
                    glyph_form: run_style.glyph_form,
                    tracking: run_style.tracking,
                    ..base_style.clone()
                });
                ranged_features(base, &own, a..b, &mut ranged);
            }
        }
        ranged
    };
    let needs_own_widths = runs.get(source_runs.clone()).unwrap_or_default().iter().any(|(_, s)| s.tsume > 0.0 || turns(s));
    let has_turn_cells = runs.get(source_runs.clone()).unwrap_or_default().iter().any(|(_, s)| uses_turn_cell(s));
    // Shape the segment as if all of it were in `st`, with the features `more` on top.
    let shape_in = |st: &CharStyle, more: &[Feature]| {
        // A BCP 47 tag is short ASCII; anything else (a file may hold anything) is shaped without one.
        let language = st
            .language
            .as_deref()
            .filter(|l| l.len() <= 35 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .and_then(|l| l.parse::<harfrust::Language>().ok());
        let mut shaped = Shaped::default();
        let Shaped { raw, proportional, vpal, chars, unkerned } = &mut shaped;
        let shaping = (!unshaped).then(|| face.hb().zip(face.shaping())).flatten();
        let hb_shaped = shaping.map(|(hb, shaping)| {
            let shaper = shaping.shaper.shaper(&hb).instance(shaping.instance.as_ref()).build();
            // The baseline and character-level pass use exactly the same resolved features.
            // Alternate positioning passes still resolve their own features, with `more` last.
            let with_more = |variant: &dyn Fn(&CharStyle) -> Vec<Feature>| {
                let mut resolved = variant(st);
                resolved.extend(run_features(variant, st, &resolved));
                resolved.extend(more.iter().cloned());
                resolved
            };
            let along_features = with_more(&|s| feats.resolve(s));
            // gid, cluster, x and y advance, x and y offset.
            let shape = |feats: &[Feature], direction: Direction| {
                let input = craft::font_catalog::RunInput {
                    text: text_seg,
                    source_start: range.start,
                    pre_context: text.get(context.start..range.start).unwrap_or_default(),
                    post_context: text.get(range.end..context.end).unwrap_or_default(),
                    direction,
                    language: language.as_ref(),
                    features: feats,
                    character_clusters: char_level.get(),
                    uppercase: upper,
                };
                let mut glyphs = craft::font_catalog::shape_run(
                    &shaper,
                    &input,
                    |c| st.digits.map(c),
                    |shaper, direction, script, language, features| face.shape_plan(shaper, direction, script, language, features),
                )
                // HarfRust clusters are u32; a run beyond that source offset cannot be represented.
                .unwrap_or_default()
                .into_iter()
                .map(|g| (g.glyph_id, g.cluster, g.x_advance, g.y_advance, g.x_offset, g.y_offset))
                .collect::<Vec<_>>();
                keep_soft_hyphens(&mut glyphs, face, text_seg, range.start, direction == Direction::RightToLeft);
                glyphs
            };
            let along = if level.is_rtl() { Direction::RightToLeft } else { Direction::LeftToRight };
            *raw = shape(&along_features, along).into_iter().map(|(g, c, xa, _, xo, yo)| (g, c, xa, xo, yo)).collect();
            let raw = &*raw;
            let same_glyphs = |v: &[(u32, u32, i32, i32, i32, i32)]| v.len() == raw.len() && v.iter().zip(raw).all(|(a, b)| a.0 == b.0);
            // The same shaping at character level names each glyph's own character (kept only when
            // it sets the same glyphs alike, each character in its glyph's cluster).
            if let Some(classes) = styled_marks.then(|| crate::harakat::mark_classes(face)).flatten()
                // Without a mark glyph, no glyph can take a later character's paint. Avoid
                // reshaping; the original clusters already give the conservative ownership.
                && raw.iter().any(|g| classes.get(skrifa::GlyphId::new(g.0)) == 3)
            {
                char_level.set(true);
                let by_char = shape(&along_features, along);
                char_level.set(false);
                *chars = crate::harakat::own_chars(raw, &by_char, range.end, text, |gid| classes.get(skrifa::GlyphId::new(gid)) == 3);
            }
            // Runs shaped together may differ in their glyph form, and a width form turns `palt` off.
            if feats.proportional(st) || runs.get(source_runs.clone()).unwrap_or_default().iter().any(|(_, s)| feats.proportional(s)) {
                // `palt` is positioning only: the same glyphs set on their full widths tell which
                // advances it changed (kerning and the rest change both alike).
                let full = shape(&with_more(&|s| feats.resolve_fixed_width(s)), along);
                if same_glyphs(&full) {
                    *proportional = full.iter().zip(raw).map(|(a, b)| a.2 != b.2).collect();
                }
            }
            let features_on = along_features.iter().any(|f| f.value != 0);
            if needs_own_widths || (has_turn_cells && centers_need_own_widths(face, raw, features_on)) {
                // Shape without pair kerning to get the glyphs' own advances and offsets.
                let mut bare = along_features.clone();
                bare.extend([b"kern", b"apkn"].map(|t| feature_over(Tag::new(t), 0, &range)));
                let bare = shape(&bare, along);
                if same_glyphs(&bare) {
                    *unkerned = bare.iter().map(|g| (g.2, g.4, g.5)).collect();
                }
            }
            if feats.proportional_vertical(st) {
                // `vpal` adjusts heights, which only top-to-bottom shaping applies: the same glyphs set
                // top to bottom with it (and the vertical kerning that goes with it, `vkrn` and `vapk`)
                // and without either tell how it moves each and changes its advance down the column
                // (y up, advances negative). Which advances `vpal` itself changed comes from setting
                // them with it alone.
                let ttb = |proportional, kerning| shape(&with_more(&|s| feats.resolve_vertical(s, proportional, kerning)), Direction::TopToBottom);
                let (with, without, alone) = (ttb(true, true), ttb(false, false), ttb(true, false));
                if same_glyphs(&with) && same_glyphs(&without) && same_glyphs(&alone) {
                    *vpal = with
                        .iter()
                        .zip(&without)
                        .zip(&alone)
                        .map(|((a, b), c)| {
                            let adj = VAdjust {
                                advance: f64::from(b.3 - a.3) * k * vs,
                                dx: f64::from(a.4 - b.4) * k * hs,
                                dy: -f64::from(a.5 - b.5) * k * vs,
                                proportional: c.3 != b.3,
                            };
                            (adj != VAdjust::default()).then_some(adj)
                        })
                        .collect();
                }
            }
        });
        if hb_shaped.is_none() {
            // Fallback: nominal glyphs and hmtx advances, no shaping (also a complex script under a
            // Standard composer).
            raw.extend(nominal_glyphs(face, text_seg, range.start, st.digits, upper));
        }
        shaped
    };
    // `shape_in` without the font's pairs after turned characters. A pair needs its feature on both of
    // its characters, so the text is taken in pieces that end where turned characters do, each with
    // the pairs up to its first turned character. Two neighbors would pair with each other: every
    // second piece has its pairs in a shaping of its own, and what kerning moves is added up.
    let shape_pairs = |st: &CharStyle, more: &[Feature]| {
        let ends: Vec<usize> = turn_ends().chain([range.end]).collect();
        let starts = || std::iter::once(range.start).chain(boundaries());
        let mut pieces = Vec::with_capacity(ends.len());
        let mut turns_at = starts().filter(|&b| turned(b)).peekable();
        let mut start = range.start;
        for &end in &ends {
            // The first turned character keeps its pair with the one before it in the piece, if any.
            let first = turns_at.peek().copied().filter(|&b| b < end);
            while turns_at.next_if(|&b| b < end).is_some() {}
            let off = first.map_or(end, |b| if b == start { b } else { b + first_char(b).len_utf8() });
            pieces.push((start, off.min(end), end));
            start = end;
        }
        let with_pairs_of = |parity: usize| {
            let mut features = more.to_vec();
            for (i, &(start, off, end)) in pieces.iter().enumerate() {
                let range = if i % 2 == parity { off..end } else { start..end };
                features.extend(pair_kerning_off(&range));
            }
            shape_in(st, &features)
        };
        let mut shaped = with_pairs_of(0);
        if pieces.len() > 1 {
            let other = with_pairs_of(1);
            if shaped.unkerned.len() == shaped.raw.len() && other.raw.len() == shaped.raw.len() {
                for ((g, o), &(advance, dx, dy)) in shaped.raw.iter_mut().zip(&other.raw).zip(&shaped.unkerned) {
                    g.2 += o.2 - advance;
                    g.3 += o.3 - dx;
                    g.4 += o.4 - dy;
                }
            }
        }
        shaped
    };
    let first_optical = if optical(range.start) { Some(range.start) } else { boundaries().find(|&b| optical(b)) };
    let Shaped { raw, proportional, vpal, chars, unkerned } = if let Some(first) = first_optical.filter(|_| !feats.vertical) {
        // The pair entering Optical keeps the left character's font kerning. Subsequent
        // Optical pairs use outline spacing, so font pair features stop at its second character.
        let optical_off = if first == range.start {
            first
        } else {
            text.get(first..range.end).and_then(|s| s.chars().next()).map_or(range.end, |c| first + c.len_utf8())
        };
        let first_manual = if manual(range.start) { Some(range.start) } else { boundaries().find(|&b| manual(b)) };
        if let Some(start) = first_manual.filter(|&b| b > range.start)
            && upper
            && first_char(start).to_uppercase().nth(1).is_some()
        {
            return shape_apart(vec![start], out);
        }
        let manual_off = first_manual.map_or(range.end, |start| {
            if start == range.start {
                start
            } else {
                text.get(start..range.end).and_then(|s| s.chars().next()).map_or(range.end, |c| start + c.len_utf8())
            }
        });
        let more = pair_kerning_off(&(optical_off.min(manual_off)..range.end));
        shape_pairs(&CharStyle { kerning: None, ..run_at(range.start).1.clone() }, &more)
    } else if mixed_kerning {
        // A font's kerning pair applies after a character with automatic kerning and not after one
        // with manual kerning. The segment is shaped apart where manual kerning ends, so each piece
        // is text with automatic kerning followed by text with manual kerning. A piece is shaped
        // with the font's kerning on, and off (`kern`, and the `apkn`, `vkrn` and `vapk` that
        // `OtFeatures` turns off with it) from the second character with manual kerning on: a
        // pair is applied only when both of its glyphs have the feature on.
        let first = boundaries().find(|&b| manual(b)).unwrap_or(range.end);
        // A first character with manual kerning that All Caps or Small Caps sets as several letters
        // (ß as SS) gives them one cluster, which a feature range cannot split, so the font's
        // kerning between them would stay on: it is shaped apart from the text before it.
        if upper && first_char(first).to_uppercase().nth(1).is_some() {
            return shape_apart(vec![first], out);
        }
        let off = text.get(first..range.end).and_then(|s| s.chars().next()).map_or(range.end, |c| first + c.len_utf8());
        shape_pairs(&CharStyle { kerning: None, ..(*st).clone() }, &pair_kerning_off(&(off..range.end)))
    } else {
        // The span's first run may lie outside the segment (a span split by font, case, script
        // or direction): the kerning mode is that of the segment's own runs.
        shape_pairs(run_at(range.start).1, &[])
    };
    let mut cluster_starts: Vec<usize> = raw.iter().map(|r| r.1 as usize).collect();
    cluster_starts.sort_unstable();
    cluster_starts.dedup();
    // A glyph is drawn in one style: where a cluster would take in characters of runs in different
    // styles, the runs are shaped apart, as runs that do not shape alike are.
    // Except at harakat styled apart only in paint ([`crate::harakat`]), feature-only boundaries,
    // and, in horizontal type, settings that vertical type alone reads.
    let inside_clusters: Vec<usize> = boundaries()
        .filter(|&b| cluster_starts.binary_search(&b).is_err() && !drawn_alike(run_at(b - 1).1, run_at(b).1, feats.vertical))
        .filter(|b| mark_boundaries.binary_search(b).is_err())
        .collect();
    if !inside_clusters.is_empty() {
        return shape_apart(inside_clusters, out);
    }
    // A run's chosen character that the font joins with the characters after it in the run (an f
    // with a chosen glyph in a `fi` ligature) is shaped apart from them, so the choice is drawn.
    // A character that starts a longer grapheme (a letter with combining marks, a Hangul syllable
    // of jamo) stays whole.
    let ligated: Vec<usize> = runs
        .get(source_runs.clone())
        .unwrap_or_default()
        .iter()
        .filter(|(r, s)| {
            let ch = first_char(r.start);
            s.glyph_alternate.as_ref().is_some_and(|c| face.draws(c, ch)) && !upper && s.digits.map(ch) == ch && range.contains(&r.start)
        })
        .map(|(r, _)| {
            let grapheme = text.get(r.start..).and_then(|s| s.graphemes(true).next()).map_or(0, str::len);
            (r.start + first_char(r.start).len_utf8(), r.start + grapheme, r.end)
        })
        .filter(|&(b, grapheme_end, end)| b == grapheme_end && b < end && b < range.end && cluster_starts.binary_search(&b).is_err())
        .map(|(b, ..)| b)
        .collect();
    if !ligated.is_empty() {
        return shape_apart(ligated, out);
    }
    let n = raw.len();
    // Cluster end: the next larger cluster value in the segment, else the segment end.
    let cluster_end = |cl: usize| cluster_starts.get(cluster_starts.partition_point(|&c| c <= cl)).copied().unwrap_or(range.end);
    // A glyph chosen for the run's first character replaces the one glyph shaped for it alone,
    // drawn as typed (not All Caps, Small Caps or another numeral system), in the face the choice
    // names.
    let chosen_at = |gi: usize| {
        let cl = raw[gi].1 as usize;
        let (run, gst) = run_at(cl);
        let ch = first_char(cl);
        let last_in_cluster = gi + 1 == n || raw[gi + 1].1 as usize != cl;
        let alone = last_in_cluster && (gi == 0 || raw[gi - 1].1 as usize != cl) && cluster_end(cl).saturating_sub(cl) == ch.len_utf8();
        gst.glyph_alternate
            .as_ref()
            .filter(|c| alone && !upper && gst.digits.map(ch) == ch && runs.get(run).is_some_and(|(r, _)| r.start == cl) && face.draws(c, ch))
    };
    // The font's positioning (pair kerning, mark placement) was applied to the default glyph, not
    // to the chosen one: a character drawn with another glyph is shaped apart from its neighbors.
    let mut chosen_apart: Vec<usize> = (0..n)
        .filter(|&gi| chosen_at(gi).is_some_and(|c| c.gid != raw[gi].0))
        .flat_map(|gi| {
            let cl = raw[gi].1 as usize;
            [cl, cl + first_char(cl).len_utf8()]
        })
        .filter(|&b| b > range.start && b < range.end)
        .collect();
    if !chosen_apart.is_empty() {
        chosen_apart.sort_unstable();
        chosen_apart.dedup();
        return shape_apart(chosen_apart, out);
    }
    let mut hyphen_run = None;
    let (mut first, mut start) = (out.len(), 0);
    for (gi, &(gid, cl, xa, xo, yo)) in raw.iter().enumerate() {
        let cl = cl as usize;
        let (run, gst) = run_at(cl);
        let hyphen_language = run_language(&mut hyphen_run, run, gst);
        // A glyph of a harakat styled apart takes its own character's run (paint and diacritic
        // positions only).
        let (run, run_st) = match chars.get(gi).map(|&c| run_at(c as usize)) {
            Some((own, own_st)) if crate::harakat::paint_only(gst, own_st) => (own, own_st),
            _ => (run, gst),
        };
        // A mark glyph (GDEF class 3) moves by its run's Adjust Diacritic Positions, thousandths
        // of the em it is set in: right and up for positive values.
        let (mut dx, mut dy) = (xo as f64 * k * hs, -(yo as f64) * k * vs);
        if let Some(classes) = &diacritic_classes
            && classes.get(skrifa::GlyphId::new(gid)) == 3
        {
            dx += run_st.diacritic_horizontal / 1000.0 * size * hs;
            dy -= run_st.diacritic_vertical / 1000.0 * size * vs;
        }
        let end = cluster_end(cl);
        let last_in_cluster = gi + 1 == n || raw[gi + 1].1 as usize != cl;
        let ch = first_char(cl);
        let mut adv = xa as f64 * k * hs;
        // The glyph's own width, without the font's pair kerning and before the tracking, manual
        // kerning and Insert Aki after it: what Tsume measures.
        let mut own = unkerned.get(gi).map_or(adv, |&(u, ..)| f64::from(u) * k * hs);
        // The chosen glyph takes its own advance.
        let chosen = chosen_at(gi);
        let gid = match chosen {
            Some(c) => {
                let wider = (face.advance(c.gid) - face.advance(gid)) * k * hs;
                adv += wider;
                own += wider;
                c.gid
            }
            None => gid,
        };
        let mut kern_shift = 0.0;
        let (mut tracked, mut spacing) = (0.0, 0.0);
        let (mut aki_shift, mut aki_in_adv) = (0.0, 0.0);
        let invisible = ch == SOFT_HYPHEN || ch == '\u{2028}';
        let mark = adv == 0.0;
        if invisible {
            adv = 0.0;
        } else {
            let manual_kern = gst.kerning.map(|v| v / 1000.0 * spacing_em).unwrap_or(0.0);
            let before = space_before(text, cl, gst, spacing_em);
            let (aki_left, aki_right) = aki(gst, spacing_em);
            // Manual kerning spaces a character from the next one in reading order. Right to left,
            // that one is drawn to its left: the cluster's glyphs move right along the baseline by
            // the value, so that the space its last glyph's advance gains is at the cluster's left.
            // The space before a line's first character moves them the other way. Insert Aki moves
            // them past the space before them in reading order: Aki Left, or right to left Aki Right.
            if level.is_rtl() && !feats.vertical {
                aki_shift = aki_right;
                kern_shift = manual_kern + aki_shift;
            } else {
                aki_shift = aki_left;
                kern_shift = before + aki_shift;
            }
            if last_in_cluster {
                tracked = gst.tracking / 1000.0 * spacing_em;
                aki_in_adv = aki_left + aki_right;
                spacing = tracked + manual_kern + before + aki_in_adv;
                adv += spacing;
            }
        }
        out.push(SGlyph {
            face: face.clone(),
            gid,
            byte: cl,
            len: end.saturating_sub(cl).max(1),
            run,
            adv,
            mark,
            tracking: tracked,
            dx,
            dy,
            kern_shift,
            aki_shift,
            aki: aki_in_adv,
            tsume_shift: 0.0,
            tsume: 0.0,
            sx: k * hs,
            sy: k * vs,
            spacing_em,
            spacing,
            bshift: gst.baseline_shift + pos_shift,
            rotation: gst.rotation,
            turns_in_cell: uses_turn_cell(gst),
            turn: None,
            flat_turn_center: None,
            ascent,
            descent,
            leading: gst.effective_leading(),
            cap,
            xh,
            ch,
            tcy: None,
            wari: None,
            lead: 0.0,
            proportional: proportional.get(gi).copied().unwrap_or(false),
            vpal: vpal.get(gi).copied().flatten(),
            level: *level,
            inline: None,
            word_end: false,
            keeps_word: false,
            keeps_next: false,
            joins_next: false,
            no_break: gst.no_break,
            vertical_roman: gst.standard_vertical_roman,
            upright: false,
            cursive,
            hyphen_language,
            hyphen: None,
            hyphen_stroked: false,
        });
        if last_in_cluster {
            let glyphs = &mut out[first..];
            let turn_cell = uses_turn_cell(gst)
                && !invisible
                && !ch.is_control()
                && !crate::justify::is_format_control(ch)
                && unicode_general_category::get_general_category(ch) != unicode_general_category::GeneralCategory::Format;
            let bare = |i: usize, g: &SGlyph| {
                let at = start + i;
                let (_, _, xa, xo, yo) = raw[at];
                let (a, x, y) = unkerned.get(at).copied().unwrap_or((xa, xo, yo));
                let advance = if i == gi - start { own } else { f64::from(a) * k * hs };
                (advance, g.dx + (f64::from(x) - f64::from(xo)) * k * hs, g.dy - (f64::from(y) - f64::from(yo)) * k * vs)
            };
            let known = !unkerned.is_empty();
            if !(turn_cell && turn_cluster(db, glyphs, bare, known, gst.tsume, size * vs)) && !invisible && gst.tsume > 0.0 {
                let last = gi - start;
                let (left, right) = cluster_trim(db, glyphs, |i, g| (if i == last { own } else { g.adv }, g.dx), gst.tsume);
                for g in glyphs.iter_mut() {
                    g.dx -= left;
                    g.tsume_shift = left;
                }
                if let Some(g) = glyphs.last_mut() {
                    g.adv -= left + right;
                    g.tsume = left + right;
                }
            }
            first = out.len();
            start = gi + 1;
        }
    }
}

/// Do the turning centers of the unturned glyphs in `raw` (glyph ID, cluster, advance and offsets)
/// need their widths without the font's pair kerning? They do for a glyph with a width that the font
/// moves from its pen, and for one whose width is not the font's own when it shares its cluster or
/// when features that can change widths are on (`features_on`). Any other change of a width is pair
/// kerning, which the font's own width leaves out.
fn centers_need_own_widths(face: &FontFace, raw: &[(u32, u32, i32, i32, i32)], features_on: bool) -> bool {
    raw.chunk_by(|a, b| a.1 == b.1).any(|cluster| {
        let compares = features_on || cluster.len() > 1;
        cluster.iter().any(|&(gid, _, advance, dx, dy)| {
            advance != 0 && (dx != 0 || dy != 0 || (compares && (face.advance(gid) - f64::from(advance)).abs() >= 1.0))
        })
    })
}

/// Set the cluster center and project the cell when the cluster turns. `metrics` gives each glyph's
/// advance and offsets without the font's pair kerning when they are `known`, else as shaped. The
/// pair kerning with the character before a turned cluster moves its cell, and what it adds to the
/// advance follows the cell.
fn turn_cluster(
    db: &FontDb,
    glyphs: &mut [SGlyph],
    metrics: impl Fn(usize, &SGlyph) -> (f64, f64, f64),
    known: bool,
    tsume: f64,
    height: f64,
) -> bool {
    let Some(first) = glyphs.first() else { return false };
    let (_, own_dx, own_dy) = metrics(0, first);
    let (pair_shift, pair_drop) = (first.dx - own_dx, first.dy - own_dy);
    let (sin, cos) = first.rotation.to_radians().sin_cos();
    let up = first.face.cap_height() * first.sy * 0.5;
    let (left, right) = cluster_trim(
        db,
        glyphs,
        |i, g| {
            let (advance, dx, _) = metrics(i, g);
            (advance, dx)
        },
        tsume,
    );
    let width = match &*glyphs {
        // The advance of an unturned glyph may hold the font's pair kerning.
        [g] if g.rotation == 0.0 && !known => g.face.advance(g.gid) * g.sx,
        _ => glyphs.iter().enumerate().map(|(i, g)| metrics(i, g).0).sum::<f64>(),
    } - left
        - right;
    let cell = (width * cos).abs() + (height * sin).abs();
    if !(width > 0.0 && cell.is_finite()) {
        return false;
    }
    if first.rotation == 0.0 {
        let mut pen = 0.0;
        for g in glyphs {
            g.flat_turn_center = Some(kurbo::Point::new(pair_shift + width * 0.5 - pen, pair_drop - up));
            pen += g.adv;
        }
        return false;
    }
    // Several letters in one cluster, such as ß as SS, also have a pair between them: it is left out.
    let one_letter = glyphs.iter().enumerate().filter(|&(i, g)| metrics(i, g).0 != 0.0).count() == 1;
    let pair_advance = if one_letter { glyphs.iter().enumerate().map(|(i, g)| g.adv - g.spacing - metrics(i, g).0).sum::<f64>() } else { 0.0 };
    let along = (width * cos).abs() / cell;
    let (mut pen, mut placed) = (0.0, 0.0);
    let last = glyphs.len() - 1;
    for (i, g) in glyphs.iter_mut().enumerate() {
        let (own, dx, dy) = metrics(i, g);
        let (trim, kerned) = if i == last { (left + right, pair_advance) } else { (0.0, 0.0) };
        let advance = own - trim;
        let share = (advance / width) * cell;
        g.turn = Some(Turn { cell: cell * 0.5 - placed, own: width * 0.5 - pen, up, rise: -pair_drop, width: share, along, follows: own == 0.0 });
        g.dx = dx - left;
        g.dy = dy;
        g.kern_shift += pair_shift;
        g.adv = share + g.spacing + kerned;
        pen += advance;
        placed += share;
    }
    true
}

/// What Tsume ([`CharStyle::tsume`], `tsume` percent) takes off the left and right of one cluster:
/// its share of the blank space between the cluster's own width and its ink on each side. `glyphs`
/// are in the order they are drawn along the line, and `metrics` gives each one's own advance and
/// x offset. The ink is what a glyph paints ([`painted_box`]). Zero for a cluster without ink or
/// with a width that is not positive.
fn cluster_trim(db: &FontDb, glyphs: &[SGlyph], metrics: impl Fn(usize, &SGlyph) -> (f64, f64), tsume: f64) -> (f64, f64) {
    if tsume <= 0.0 {
        return (0.0, 0.0);
    }
    let (mut pen, mut ink): (f64, Option<(f64, f64)>) = (0.0, None);
    for (i, g) in glyphs.iter().enumerate() {
        let (advance, dx) = metrics(i, g);
        if let Some(b) = painted_box(db, g) {
            let (a, b) = (pen + dx + b.x0 * g.sx, pen + dx + b.x1 * g.sx);
            let (lo, hi) = (a.min(b), a.max(b));
            ink = Some(ink.map_or((lo, hi), |(l, h)| (l.min(lo), h.max(hi))));
        }
        pen += advance;
    }
    ink.and_then(|ink| tsume_shares(ink, pen, tsume)).unwrap_or_default()
}

/// What Tsume `tsume` (percent) takes off before and after ink running from `lo` to `hi` along a
/// cell running from 0 to `length`: its share of the blank space on each side, inside the cell.
/// `None` when the ink or the cell is not finite, or the cell's length is not positive.
pub(crate) fn tsume_shares((lo, hi): (f64, f64), length: f64, tsume: f64) -> Option<(f64, f64)> {
    let share = if tsume.is_nan() { 0.0 } else { tsume.clamp(0.0, MAX_TSUME) / 100.0 };
    if !(lo.is_finite() && hi.is_finite() && length.is_finite() && length > 0.0) {
        return None;
    }
    Some((lo.clamp(0.0, length) * share, (length - hi).clamp(0.0, length) * share))
}

/// The box of what glyph `g` paints, in font units (y down, as outlines are), as the layout draws
/// it: its COLR or SVG art, else its color bitmap, else its outline. `None` for a glyph that paints
/// nothing: a space, a control or format character, or art, an image or an outline that is empty
/// or not finite.
pub(crate) fn painted_box(db: &FontDb, g: &SGlyph) -> Option<kurbo::Rect> {
    if g.inline.is_some() || g.is_soft_hyphen() || g.ch.is_control() || g.ch == '\u{2028}' || crate::justify::is_format_control(g.ch) {
        return None;
    }
    let b = match db.colour_content(&g.face, g.gid, vectorcraft_doc::color::Color::BLACK) {
        Some(crate::colr::ColourContent::Art(art)) => art.geometric_bounds(),
        Some(crate::colr::ColourContent::Image(image)) => Some(image.xf.transform_rect_bbox(image.rect())),
        None => {
            let outline = db.outline(&g.face, g.gid);
            (!outline.elements().is_empty()).then(|| outline.bounding_box())
        }
    };
    b.filter(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) && (b.width() > 0.0 || b.height() > 0.0))
}

#[cfg(test)]
mod optical_tests {
    use super::*;

    fn box_profile(left: f64, right: f64) -> Profile {
        vec![(left, 0.0, left, 100.0), (right, 0.0, right, 100.0)]
    }

    #[test]
    fn optical_side_profiles_tighten_loosen_and_stay_bounded() {
        // 100 pt in a 1000-unit font: one font unit is 0.1 pt; the reference gap is 8 pt.
        let a = box_profile(0.0, 80.0);
        let b = box_profile(0.0, 20.0);
        let place = (1.0, 1.0, 0.0, 0.0);
        let correct = |a: &[(f64, f64, f64, f64)], advance: f64, target: f64| {
            profile_correction(a, &b, place, place, advance, target, 5.0, 100.0, 1000.0, 0.0, 100.0)
        };
        assert_eq!(correct(&a, 120.0, 8.0), Some(-12.0), "a 40 pt gap tightens by at most 0.12 em");
        assert_eq!(correct(&a, 60.0, 8.0), Some(6.0), "overlapping ink loosens by at most 0.06 em");
        assert_eq!(correct(&a, 88.0, 8.0), Some(0.0), "the reference gap itself is left alone");
        assert!((correct(&a, 98.0, 8.0).unwrap() - -6.0).abs() < 1e-9, "a pair moves 0.6 of the way toward the reference");
        assert!((correct(&a, 84.0, 8.0).unwrap() - 2.4).abs() < 1e-9, "a tight pair opens 0.6 of the way");
        assert_eq!(correct(&a, 88.0, 0.0), None);
        assert_eq!(profile_correction(&a, &b, place, place, 120.0, 8.0, 5.0, 100.0, 1000.0, 100.0, 100.0), None);
        assert_eq!(profile_correction(&[], &b, place, place, 120.0, 8.0, 5.0, 100.0, 1000.0, 0.0, 100.0), None);
        assert_eq!(profile_correction(&a, &b, place, place, 120.0, 8.0, f64::NAN, 100.0, 1000.0, 0.0, 100.0), None, "no depth");
        assert_eq!(profile_correction(&a, &b, place, place, 120.0, 8.0, -1.0, 100.0, 1000.0, 0.0, 100.0), None, "a negative depth");

        // A right side slanting from x 60 at the bottom to x 100 at the top: the top nearly
        // touches. The floor opens the narrowest gap to at least 0.3 of the reference.
        let slanted = vec![(0.0, 0.0, 0.0, 100.0), (60.0, 0.0, 100.0, 100.0)];
        let correction = correct(&slanted, 100.0, 20.0).unwrap();
        let narrowest = ink_gaps(&slanted, &b, place, place, 100.0, 0.0, 100.0, 5.0)[0];
        assert!(correction > 1.0, "the narrowest gap opens: {correction}");
        assert!(narrowest + correction >= 0.3 * 20.0 - 0.1, "{narrowest} + {correction}");
    }

    /// An `E`: a stem with three arms reaching 60 pt to the right, beside a plain stem. The space
    /// between the arms is open, not a gap between the letters, so the pair is not closed up.
    fn e_profile() -> Profile {
        let mut e = vec![(0.0, 0.0, 0.0, 100.0)];
        let mut y = 0.0;
        for (arm_top, gap_top) in [(10.0, 45.0), (55.0, 90.0), (100.0, 100.0)] {
            e.extend([(80.0, y, 80.0, arm_top), (20.0, arm_top, 20.0, gap_top)]);
            y = gap_top;
        }
        e
    }

    #[test]
    fn open_sides_count_only_to_the_depth_limit() {
        let e = e_profile();
        let stem = box_profile(0.0, 20.0);
        let place = (1.0, 1.0, 0.0, 0.0);
        // The arm tips sit 10 pt from the stem, the font's own 10 pt stem gap.
        let full = ink_gaps(&e, &stem, place, place, 90.0, 0.0, 100.0, f64::INFINITY);
        let limited = ink_gaps(&e, &stem, place, place, 90.0, 0.0, 100.0, 5.0);
        assert_eq!((full[0], limited[0]), (10.0, 10.0), "the arm tips are the narrowest gap either way");
        assert_eq!(full.last(), Some(&70.0), "between the arms the full gap reaches the stem");
        assert_eq!(limited.last(), Some(&15.0), "the limited gap stops 5 pt past the narrowest");

        let correction = profile_correction(&e, &stem, place, place, 90.0, 10.0, 5.0, 100.0, 1000.0, 0.0, 100.0).unwrap();
        assert!(correction >= -0.3 * 10.0, "an E beside a stem tightens by at most 0.03 em: {correction}");
        assert!(10.0 + correction >= 0.75 * 10.0 - 0.1, "its arms stay at least 0.75 of the stem gap away: {correction}");
        let deep = profile_correction(&e, &stem, place, place, 90.0, 10.0, f64::INFINITY, 100.0, 1000.0, 0.0, 100.0).unwrap();
        assert!(deep < correction, "counting the whole open side would close the pair further: {deep} {correction}");
    }

    #[test]
    fn tightening_stops_at_three_quarters_of_the_reference() {
        // A side slanting from 20 pt off the next stem at the bottom to 60 pt at the top, against
        // a 20 pt reference: the pull alone would close the narrowest gap to about 9 pt.
        let slanted = vec![(0.0, 0.0, 0.0, 100.0), (40.0, 0.0, 0.0, 100.0)];
        let stem = box_profile(0.0, 20.0);
        let place = (1.0, 1.0, 0.0, 0.0);
        let narrowest = ink_gaps(&slanted, &stem, place, place, 60.0, 0.0, 100.0, f64::INFINITY)[0];
        let correction = profile_correction(&slanted, &stem, place, place, 60.0, 20.0, f64::INFINITY, 100.0, 1000.0, 0.0, 100.0).unwrap();
        assert!(correction < 0.0, "the pair tightens: {correction}");
        assert!((narrowest + correction - 0.75 * 20.0).abs() <= 0.1, "{narrowest} + {correction}");
        let tight = profile_correction(&slanted, &stem, place, place, 50.0, 20.0, f64::INFINITY, 100.0, 1000.0, 0.0, 100.0).unwrap();
        assert_eq!(tight, 0.0, "a pair already under 0.75 of the reference is not tightened");
    }

    #[test]
    fn capitals_lowercase_and_mixed_pairs_take_their_own_reference() {
        let plain = CharStyle::default();
        let case = |a: char, b: char, style: &CharStyle| OpticalCase::of(drawn_as_capital(a, style), drawn_as_capital(b, style));
        assert_eq!(case('H', 'E', &plain), OpticalCase::Capitals);
        assert_eq!(case('n', 'o', &plain), OpticalCase::Lowercase);
        assert_eq!(case('1', '.', &plain), OpticalCase::Lowercase);
        assert_eq!(case('T', 'o', &plain), OpticalCase::Mixed);
        assert_eq!(case('o', 'T', &plain), OpticalCase::Mixed);
        let all_caps = CharStyle { all_caps: true, ..CharStyle::default() };
        let small_caps = CharStyle { small_caps: Some(70.0), ..CharStyle::default() };
        assert_eq!(case('T', 'o', &all_caps), OpticalCase::Capitals, "All Caps draws lowercase letters as capitals");
        assert_eq!(case('e', 'r', &small_caps), OpticalCase::Capitals, "so does Small Caps");
        assert_eq!(case('1', 'e', &all_caps), OpticalCase::Mixed, "a digit is not a capital");
        assert_eq!(case('\u{1C5}', 'H', &all_caps), OpticalCase::Capitals, "All Caps draws a titlecase letter as a capital");
        assert_eq!(case('\u{1C5}', 'H', &small_caps), OpticalCase::Mixed, "Small Caps leaves a titlecase letter as it is");
    }

    /// The reference gap for `case`, in font units, of a face whose `letters` are boxes set the
    /// given ink gap (thousandths of an em) apart.
    fn boxes_reference(letters: &[(char, f64)], case: OpticalCase) -> Option<f64> {
        let glyphs: Vec<crate::FileGlyph> = letters
            .iter()
            .map(|&(ch, gap)| crate::FileGlyph {
                ch,
                outline: kurbo::Shape::to_path(&kurbo::Rect::new(gap / 2.0, 0.0, gap / 2.0 + 50.0, 700.0), 0.1),
                advance: 50.0 + gap,
            })
            .collect();
        let info = crate::FileFontInfo { family: "Boxes".into(), style: "Regular".into(), postscript: "Boxes-Regular".into(), ..Default::default() };
        let blob = vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, crate::build_file_font(&info, &glyphs).unwrap());
        let db = FontDb::with_font_dirs(vec![]);
        let face = db.keep_file_font(&blob).unwrap();
        reference_gap(&db, &face, case, &mut HashMap::new())
    }

    #[test]
    fn the_reference_gap_follows_the_case_and_falls_back_to_the_letters_the_face_has() {
        // The face has 2000 units per em: two for each thousandth.
        let both = [('H', 100.0), ('n', 60.0)];
        assert_eq!(boxes_reference(&both, OpticalCase::Capitals), Some(200.0));
        assert_eq!(boxes_reference(&both, OpticalCase::Lowercase), Some(120.0));
        assert_eq!(boxes_reference(&both, OpticalCase::Mixed), Some(160.0), "the mean of the two");
        let round = [('O', 80.0), ('n', 60.0)];
        assert_eq!(boxes_reference(&round, OpticalCase::Capitals), Some(160.0), "O stands in for H");
        assert_eq!(boxes_reference(&[('H', 100.0), ('o', 80.0)], OpticalCase::Lowercase), Some(160.0), "o stands in for n");
        for gap in [-10.0, 1000.0] {
            let odd = [('H', gap), ('O', 80.0), ('n', 60.0)];
            assert_eq!(boxes_reference(&odd, OpticalCase::Capitals), Some(160.0), "an H set {gap} apart is passed over");
        }
        for case in [OpticalCase::Capitals, OpticalCase::Lowercase, OpticalCase::Mixed] {
            assert_eq!(boxes_reference(&[('n', 60.0)], case), Some(120.0), "a face without capitals: {case:?}");
            assert_eq!(boxes_reference(&[('H', 100.0)], case), Some(200.0), "a face without lowercase: {case:?}");
            assert_eq!(boxes_reference(&[('x', 60.0)], case), None, "a face with no reference letter: {case:?}");
        }
    }

    #[test]
    fn ideographs_kana_fullwidth_forms_and_dashes_keep_the_font_spacing() {
        for c in ['日', 'カ', 'な', '한', '、', 'Ｗ', '-', '\u{2014}', '\u{FF0D}'] {
            assert!(!optical_spaces(c), "{c:?}");
        }
        for c in ['A', 'v', '7', '.', 'Ω', 'Ж', 'א', 'ب', 'क'] {
            assert!(optical_spaces(c), "{c:?}");
        }
    }
}
