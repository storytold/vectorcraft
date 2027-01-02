//! Type in the legacy format (version 7 specification §15): text objects `type To` … `TO`, their
//! text paths (`a b c d tx ty startPt Tp`, an area's frame, one for each linked area, or the path
//! type runs along, `TP`), the modal character and paragraph attributes
//! (`Tr Tf Ts Tz Tt TA Tl Ta Ti`, and §15.4.7 and §22's letter and word spacing `TC TW`, hanging
//! punctuation `Tq`, hyphenation `Th` and tab stops `Xb Xe XB`, and §15.3.4's writing direction `Tv`,
//! Roman character rotation `TV` (the specification has the two the other way round), Kumi blocks `Ty TY`, and binding punctuation and the repeat
//! character `Tg`, and §22.6's hyphenation language `XL`), the paint style, the characters (`Tx`,
//! `Tj`, overflow `TX`; `\r` ends a paragraph), manual kerning pairs (`Tk`, overflow `TK`) and
//! discretionary hyphens (`T+`, `T-`, read as soft hyphens). The line breaking value `TG` and the
//! Japanese layout rules `Xu` (`Tu`) are not kept: a visible text object read while the value is set,
//! or with characters set while the rules are on, gives a warning. Type set in rendering modes 4 to 7
//! is a mask (§5.7): the text object clips the objects of its clipping group, in a compound path
//! together with its paths. Final-form operators (the
//! computed positions, §15.1) are skipped: the type is laid out again. Strings are decoded by the
//! encoding pairs of the current font's `TZ`, then by the file's `TE` encoding unless that `TZ`'s
//! `useDefault` is 0, else as Windows-1252; a re-encoded font `/_name` is the font its `%AI3_BeginEncoding` or `TZ` names
//! (else `name`). Strings in a composite font named `base-CMap` (CJK type) whose `TZ` gives no
//! encoding pairs are decoded by that predefined CMap instead, and the font is `base`; characters in a
//! CMap that can't be read are left out, with a warning. Strings in a
//! plain Chinese system font (SimSun, MingLiU and their kin, [`chinese_font_encoding`]) whose
//! `TZ` gives no encoding pairs and has `useDefault` 0 are in that font's own encoding, GBK or Big5.

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::AnchorKind;
use kurbo::{Affine, BezPath, ParamCurve, ParamCurveArclen};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    AppearanceItem, Burasagari, CharStyle, FillLayer, FirstBaselineMeasure, Justify, NodeKind, ParaStyle, TabAlign, TabStop, TextKind, TextObject,
    TextRun,
};
use vectorcraft_text::is_format_control;

use super::super::super::glyph_list::{letter_named, names_nothing};
use super::super::super::predefined_cmap::{self, CMapCodes, composite_font};
use super::super::super::text::UNREAD_NAMES;
use super::super::obj::V;
use super::art::path_data;
use super::containers::{FRAME_TRANSPARENCY, close, keep_frame_transparency, look_of};
use super::{BlendMode, FLIP, GState, HashSet, Kind, Node, NodeId, Reader};
use crate::latin;

/// Most characters of type read in one file, its patterns and symbols included.
const MAX_CHARS: usize = 1 << 22;
/// The warning when [`MAX_CHARS`] leaves characters out.
pub(crate) const TYPE_CUT: &str = "characters of type past VectorCraft's limits were left out";
/// Largest type size and indent read (points).
pub const MAX_SIZE: f64 = 1e4;
/// Most re-encoded fonts read in one file, for their names and for their encodings each.
const MAX_FONTS: usize = 4096;
/// Most bytes read of a font's name, since each run of type in the font holds a copy of it. A
/// PostScript name has up to 127. Longer names of re-encoded fonts stay apart ([`font_alias`]).
const MAX_FONT_NAME: usize = 256;
/// The warning when type is set in a font whose name is longer ([`MAX_FONT_NAME`]).
pub(crate) const FONT_NAMES_CUT: &str = "font names longer than 256 bytes were cut short";
/// Most tab stops read in one tab definition.
pub const MAX_TABS: usize = 1024;
/// Largest tab stop position read (points), as `text.tabs.set` takes it.
pub const MAX_TAB_POSITION: f64 = 100_000.0;
/// The language tags of the hyphenation languages 1 to 11 of `XL` (§22.6), in order; 0 is U.S.
/// English, the default language.
pub const HYPHENATION_LANGUAGES: [&str; 11] = ["en-GB", "fr", "de", "es", "nl", "it", "sv", "nb", "fi", "da", "hu"];
/// Most tab stops copied in one text object into its runs of paragraphs with the same attributes
/// while it is read, and again, counted apart, into each of its paragraphs when it has more than one
/// run and into the frames of its linked areas after the first. The runs, paragraphs and frames past
/// it take the default stops, with a warning.
pub const MAX_STORY_TABS: usize = 1 << 20;
/// The warning when [`MAX_TABS`] or [`MAX_STORY_TABS`] leaves tab stops out.
pub(super) const TABS_LEFT_OUT: &str = "tab stops past VectorCraft's limits were left out";
/// A pattern on the frame or path of type that isn't read: that fill or stroke is left out.
pub(super) const TYPE_PATH_PATTERN_LEFT_OUT: &str = "pattern fills on the frame or path of type were left out";
/// Characters are filled or stroked with a pattern that isn't read: that fill or stroke is black.
pub(super) const TYPE_PATTERN_BLACK: &str = "type painted with a pattern that couldn't be read opens in black";
/// Most values read before one operator in a re-encoding section.
const MAX_ENCODING_VALUES: usize = 1024;
/// Most text paths read in one text object (its linked areas); the frames of others are left out,
/// with a warning.
const MAX_TEXT_PATHS: usize = 4096;
/// Most frames of linked areas times characters of their story: the story is laid out again
/// through its frames when the file opens. The frames of the areas past it are left out, with a
/// warning.
const MAX_THREAD_WORK: usize = MAX_CHARS;
/// The warning when [`MAX_TEXT_PATHS`] or [`MAX_THREAD_WORK`] leaves frames of linked areas out.
pub(super) const LINKED_AREAS_LEFT_OUT: &str = "linked type areas past VectorCraft's limits were left out";
/// The warning when type set in a mask rendering mode can't be a clipping path, or not of all the
/// file clips with it: area type in wraparound text after another one in the same container
/// ([`Reader::end_wraparound`]), type in a compound path past the reader's limits ([`Reader::type_shape`]),
/// and type in linked areas that can't clip with the letters in all of them, or not without losing
/// something: the type or a frame is painted (a group used as a clipping path isn't), a limit left
/// some areas out, the art is an opacity mask's, a symbol's or a pattern's (the story flows from area
/// to area only in the document's layers), or the group of the frames would be deeper than a document
/// can hold.
pub(super) const MASK_NOT_CLIPPED: &str =
    "some type used as a mask in linked areas, wraparound text or a compound path, or outside the groups of a symbol or a pattern, doesn't clip";
/// The warning when type used as a mask doesn't clip because characters of it are in a CMap that can't be read: the art
/// shows whole rather than cut to the letters that are left.
pub(crate) const UNREAD_MASK_NOT_CLIPPED: &str = "type used as a mask doesn't clip where its characters couldn't be read";
/// The warning when paths in a compound path lose the opacity mask of a group they were in: they become one compound path,
/// which has no mask for some of its paths.
pub(crate) const PATHS_MASK_LEFT_OUT: &str = "some opacity masks of grouped paths in compound paths were left out";
/// The warning when painted type in linked areas, used as a mask, loses its opacity mask: the mask's art would be deeper than a
/// document can hold ([`Reader::unclip_deep_linked_type`]).
pub(crate) const TYPE_MASK_LEFT_OUT: &str = "some opacity masks of painted linked type used as a mask were left out (nested too deeply)";
/// The warning when a painted compound path in another one loses its opacity mask: its paths go into the outer compound
/// path, which has no mask for some of its paths.
pub(crate) const NESTED_MASK_LEFT_OUT: &str = "some opacity masks of compound paths in other compound paths were left out";
/// Longest horizontal block, in half-width characters, that a text object with vertical characters
/// opens as Tate-chu-yoko ([`settle_direction`]): the layout squeezes a block into one em of the
/// column, which suits numbers, dates and short words. VectorCraft's own limit.
const MAX_HORIZONTAL_BLOCK: usize = 8;
/// Most horizontal blocks opened as Tate-chu-yoko in one file, with the tabs that lose their Kumi
/// mark beside them ([`joined_tabs`]): each one is a run of its own.
const MAX_HORIZONTAL_BLOCKS: usize = 1 << 16;
/// Most bytes that the styles of the runs of type read in one file hold outside themselves
/// ([`style_bytes`]), its symbols, patterns and masks included: 64 for each of [`MAX_CHARS`]
/// characters, room for ordinary font and swatch names even when every character is a run of its own.
/// Those of a definition that isn't kept count too, so that no file has more copied than this.
/// Past it each new run still holds the default font's short name, counted beyond the total.
/// VectorCraft's own limit.
const MAX_STYLES: usize = MAX_CHARS * 64;
/// The warning when [`MAX_STYLES`] leaves part of a run's style out ([`TypeTotals::kept`]).
pub(super) const STYLES_LEFT_OUT: &str = "fonts, kerning, dashes, patterns and swatch links of type past VectorCraft's limits were left out";
/// The warning when `Tv` changes inside a text object and a horizontal block of it doesn't open as
/// Tate-chu-yoko: the object keeps the direction of its first character.
pub(super) const DIRECTION_CHANGE_LEFT_OUT: &str =
    "type that changes writing direction inside a text object opens in the direction of its first character";

/// The notes for text that a definition keeps with reduced attributes or without its last characters.
pub(super) const DEFINITION_TEXT_NOTES: [&str; 4] = [FONT_NAMES_CUT, TABS_LEFT_OUT, STYLES_LEFT_OUT, TYPE_CUT];
/// The warning when visible East Asian type is read while a line breaking value (`TG`) is set.
pub(super) const LINE_BREAKING_LEFT_OUT: &str = "the Line Breaking setting of legacy type was left out";
/// The warning when a visible text object has characters set with Japanese layout rules (`Xu`, `Tu`) on.
pub(super) const JAPANESE_LAYOUT_LEFT_OUT: &str = "the Japanese layout rules of legacy type were left out";
/// The warning when the transparency (`Xy`) changes between the painted characters of a visible text object.
const TRANSPARENCY_CHANGE_LEFT_OUT: &str = "type whose transparency changes inside a text object opens with that of its first characters";
/// The manual kerning range `text.setRangeStyle` takes, in 1/1000 em.
const KERNING_RANGE: (f64, f64) = (-1000.0, 10_000.0);
/// The soft hyphen a discretionary hyphen (`T+`, `T-`) is read as.
const SOFT_HYPHEN: char = '\u{ad}';
/// The characters that `T-` makes a soft hyphen.
const PRINTED_HYPHENS: [char; 2] = ['-', '\u{2010}'];

/// A text path (`Tp` … `TP`).
#[derive(Debug, Default)]
struct TextPath {
    /// `Tp`'s matrix: text space (y up) → art space.
    matrix: Option<Affine>,
    /// Where type on a path starts: a segment's index plus how far along it.
    start: f64,
    /// The frame or path, in art space, and the kind of the anchor each of its segments ends on.
    path: Option<(BezPath, Vec<AnchorKind>)>,
    /// The fill and stroke the frame or path was painted with (`F`, `S`, `B` and their closing
    /// forms): the type path's own ([`TextObject::type_path_paint`]). None for `N` and `n`.
    paint: Option<vectorcraft_doc::Appearance>,
    /// The opacity and blending mode it was painted with.
    transparency: (f32, BlendMode),
    /// The knockout shape setting it was painted with.
    knockout_shape: bool,
    /// The [`GState::set_in`] of those.
    set_in: usize,
    /// A requested fill or stroke has an unresolved pattern and no gradient replacing it.
    unread_paint: bool,
    /// The operator that painted the frame or path asked for a stroke, read or not.
    stroked: bool,
}

/// Paragraphs in a row that start with the same attributes.
#[derive(Debug)]
struct ParaRun {
    /// The attributes, as they were at the first character of each paragraph.
    style: ParaStyle,
    /// How many paragraphs.
    count: usize,
    /// [`TypeState::tabs_version`] when the last of them started.
    tabs_version: u64,
}

/// An overflow paragraph break (`(\r) TX`) read before any more type, with the state in force
/// where it was read.
#[derive(Debug)]
struct PendingBreak {
    /// `Tv` at the break.
    vertical: bool,
    /// [`TypeState::japanese_layout`] at the break.
    japanese_layout: bool,
    /// The attributes, [`TypeState::tabs_version`] and [`TypeState::tabs_cut`] of the empty paragraph
    /// the break ends, when it ends one that no character started.
    para: Option<(ParaStyle, u64, bool)>,
}

/// A text object being read.
#[derive(Debug, Default)]
pub(super) struct LegacyText {
    /// `To`'s type: 0 point type, 1 area type, 2 type on a path.
    kind: i64,
    /// [`TypeState::baseline_measure`] where it began.
    baseline_measure: FirstBaselineMeasure,
    /// Its text paths in file order: area type has one for each linked area (§15.5.3).
    paths: Vec<TextPath>,
    /// Between `Tp` and `TP`: the path read is the text path.
    in_path: bool,
    /// It has more than [`MAX_TEXT_PATHS`] text paths: the paths read past them are left out.
    past_limit: bool,
    /// The story: the characters after every text path, in file order.
    runs: Vec<TextRun>,
    /// The story uses a font whose name is cut short.
    uses_cut_font_name: bool,
    /// Characters of the story other than white space were painted with a pattern that isn't read.
    unread_paint: bool,
    /// The paragraphs' attributes, as they were at the first character of each, by runs of
    /// paragraphs with the same attributes.
    paras: Vec<ParaRun>,
    /// The tab stops that the runs in `paras` hold.
    tab_stops: usize,
    /// [`MAX_TABS`] or [`MAX_STORY_TABS`] left tab stops out.
    tabs_left_out: bool,
    /// The current paragraph's attributes are in `paras`.
    para_taken: bool,
    /// An overflow paragraph break (`(\r) TX`) not yet followed by type: the story's end.
    pending_break: Option<PendingBreak>,
    /// Characters were set in a mask rendering mode (`Tr` 4 to 7): the text object is a clipping
    /// path (§5.7).
    clips: bool,
    /// Characters were set with Japanese layout rules ([`TypeState::japanese_layout`]).
    japanese_layout: bool,
    /// Characters were set after the file's first [`TypeState::upright_roman`].
    rotation_set: bool,
    /// Characters were read by a stand-in for their CMap ([`TypeState::near_cmap`]).
    near_cmap: bool,
    /// Characters were read by their codes, as their glyph names say no letter
    /// ([`TypeState::has_unread_name`]).
    unread_name: bool,
    /// Characters were left out, as their CMap can't be read ([`TypeState::unread_cmap`]).
    unread_cmap: bool,
    /// Characters were left out so, or past [`MAX_CHARS`], in any rendering mode: the letters that stay aren't the whole
    /// mask ([`Self::unread_mask`]).
    left_out: bool,
    /// [`MAX_CHARS`] left characters out.
    cut: bool,
    /// `Tv` (true: vertical) at each character of `runs`, by how many in a row have the same.
    directions: Vec<(bool, usize)>,
    /// A manual kerning value (`Tk`, `TK`) read at the start of a line, in 1/1000 em: the space
    /// before the next character, which starts the line.
    kern_before: Option<f64>,
    /// [`MAX_STYLES`] left part of a run's style out.
    styles_left_out: bool,
    /// Characters that its paint shows in were read: they give it its transparency.
    painted: bool,
    /// Others after them have another opacity, blending mode or knockout shape.
    transparency_changes: bool,
    /// `painted`, `transparency_changes`, and the opacity, blending mode and knockout shape with their
    /// [`GState::set_in`], as they were before the last character, where that is a printed hyphen: a `T-` after it makes
    /// it a soft hyphen, which doesn't show ([`Reader::discretionary_hyphen`]).
    before_hyphen: (bool, bool, (f32, BlendMode, bool), usize),
    /// The state when it began (lock, visibility), with the transparency at its first painted
    /// characters ([`Self::take_transparency`]), and whether it began on a `%_` line.
    gs: GState,
    hidden: bool,
}

impl LegacyText {
    /// A paragraph starts, with the attributes `para` at [`TypeState::tabs_version`]
    /// `tabs_version`. When they are those of the paragraph before it, it joins that paragraph's
    /// run; else a new run starts, with the tab stops that [`MAX_STORY_TABS`] leaves room for.
    /// `tabs_cut`: the tab definition of `para` has more stops than it keeps ([`TypeState::tabs_cut`]).
    fn begin_para(&mut self, para: &mut ParaStyle, tabs_version: u64, tabs_cut: bool) {
        self.tabs_left_out |= tabs_cut;
        if let Some(run) = self.paras.last_mut() {
            // No tab definition since the run's last paragraph started: the stops are the same.
            let same = if run.tabs_version == tabs_version { same_but_tabs(&mut run.style, para) } else { run.style == *para };
            if same {
                run.count += 1;
                run.tabs_version = tabs_version;
                return;
            }
        }
        let style = within_tabs(para, &mut self.tab_stops, &mut self.tabs_left_out);
        self.paras.push(ParaRun { style, count: 1, tabs_version });
    }

    /// The next `count` characters added to `runs` were set with `Tv` `vertical`.
    fn add_direction(&mut self, vertical: bool, count: usize) {
        match self.directions.last_mut() {
            _ if count == 0 => {}
            Some((last, n)) if *last == vertical => *n += count,
            _ => self.directions.push((vertical, count)),
        }
    }

    /// Characters are added while `gs` is in force, `painted` when they show their fill or stroke. The
    /// text object takes the opacity, blending mode and knockout shape of its first painted ones, as a
    /// path takes those it is painted with. A text object with none has those of its last characters,
    /// or of its frame ([`Self::keep_frame_transparency`]). Painted ones at 0% don't show, so those of the first
    /// one after them that isn't at 0% take the place of theirs. That is a change too: the ones at 0% then show.
    /// The format's description doesn't say which count: this is VectorCraft's own rule.
    fn take_transparency(&mut self, gs: &GState, painted: bool) {
        let now = (gs.opacity, gs.blend, gs.knockout_shape);
        if !self.painted {
            self.set_look(now, gs.set_in);
            self.painted = painted;
        } else if painted && now != self.look() {
            let unseen = self.gs.opacity <= 0.0;
            self.transparency_changes |= !unseen || now.0 > 0.0;
            if unseen && now.0 > 0.0 {
                self.set_look(now, gs.set_in);
            }
        }
    }

    /// Its opacity, blending mode and knockout shape so far.
    fn look(&self) -> (f32, BlendMode, bool) {
        (self.gs.opacity, self.gs.blend, self.gs.knockout_shape)
    }

    /// Give it the opacity, blending mode and knockout shape `look`, with their [`GState::set_in`].
    fn set_look(&mut self, look: (f32, BlendMode, bool), set_in: usize) {
        (self.gs.opacity, self.gs.blend, self.gs.knockout_shape) = look;
        self.gs.set_in = set_in;
    }

    /// The most text paths that become a frame or path of it: point type has none, and type on a path has one.
    fn most_frames(&self) -> usize {
        match self.kind {
            0 => 0,
            1 => usize::MAX,
            _ => 1,
        }
    }

    /// Does it come in as area type? Area type without a frame is point type ([`placed`]).
    fn is_area(&self) -> bool {
        self.kind == 1 && self.paths.iter().any(|p| p.path.is_some())
    }

    /// How many paragraph breaks go in the story before the next character.
    fn waiting_breaks(&self) -> usize {
        usize::from(self.pending_break.is_some())
    }

    /// Is it a mask that some of its characters were left out of? They are part of the mask in any rendering mode (§5.7).
    fn unread_mask(&self) -> bool {
        self.clips && self.left_out
    }

    /// Was one of its frames, or its path, painted, with a pattern that isn't read too?
    fn paints_frame(&self) -> bool {
        self.paths.iter().filter(|p| p.path.is_some()).take(self.most_frames()).any(|p| p.paint.is_some() || p.unread_paint)
    }

    /// Put the transparency that its frames, or its path, were painted with on their fill and stroke where it isn't
    /// the text object's → whether one shows differently for it ([`FRAME_TRANSPARENCY`]). Point type has no type
    /// path to paint, and type on a path has the first one. Where no characters are painted, the text object has the
    /// opacity, blending mode and knockout shape of its first painted frame that isn't at 0%, else of its first painted
    /// one. Where all that are painted are at 0%, it has those of its first painted frame that isn't, and the characters
    /// lose their fill and stroke, as they would show with the frame's transparency. With no such frame, characters at 0%
    /// keep their fill and stroke, and the text object keeps their transparency.
    fn keep_frame_transparency(&mut self) -> bool {
        let most = self.most_frames();
        let painted = || self.paths.iter().filter(|p| p.path.is_some()).take(most).filter(|p| p.paint.is_some());
        let shown = painted().find(|p| p.transparency.0 > 0.0);
        let unseen = self.painted && self.gs.opacity <= 0.0;
        let frame = if self.painted { shown.filter(|_| unseen) } else { shown.or_else(|| painted().next()) };
        if let Some(((opacity, blend), knockout_shape, set_in)) = frame.map(|p| (p.transparency, p.knockout_shape, p.set_in)) {
            self.set_look((opacity, blend, knockout_shape), set_in);
            if unseen {
                for run in &mut self.runs {
                    (run.style.fill, run.style.stroke) = (Paint::None, Paint::None);
                }
                self.unread_paint = false;
            }
        }
        let look = (self.gs.opacity, self.gs.blend, false, self.gs.knockout_shape);
        let mut differs = false;
        for p in self.paths.iter_mut().filter(|p| p.path.is_some()).take(most) {
            differs |= p.paint.as_mut().is_some_and(|paint| keep_frame_transparency(paint, p.transparency, p.knockout_shape, look));
        }
        differs
    }
}

/// A horizontal block of a text object ([`settle_direction`]), or tabs that lose their Kumi mark
/// ([`joined_tabs`]).
struct HorizontalBlock {
    /// Its characters, by their place in the text object: a block starts and ends with one that shows.
    chars: std::ops::Range<usize>,
    /// Its length in half-width characters.
    width: usize,
    /// All of it is marked as a Kumi block already.
    kumi: bool,
    /// Its paragraph has a vertical character that shows.
    in_column: bool,
}

impl HorizontalBlock {
    /// Can the block be set across the column?
    fn fits(&self) -> bool {
        self.in_column && (self.kumi || self.width <= MAX_HORIZONTAL_BLOCK)
    }
}

/// How many horizontal blocks of a file were marked Tate-chu-yoko or unmarked ([`settle_direction`]),
/// and the [`style_bytes`] of the runs of type read in it.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct TypeTotals {
    blocks: usize,
    styles: usize,
}

impl TypeTotals {
    /// These totals with `blocks` of the text object `runs`, whose styles they count, added; None
    /// past [`MAX_HORIZONTAL_BLOCKS`] or [`MAX_STYLES`].
    fn with(self, runs: &[TextRun], blocks: &[HorizontalBlock]) -> Option<Self> {
        let count = self.blocks.saturating_add(blocks.len());
        if count > MAX_HORIZONTAL_BLOCKS {
            return None;
        }
        let (added, removed) = marked_styles(runs, blocks);
        let styles = self.styles.saturating_add(added).saturating_sub(removed);
        (added <= removed || styles <= MAX_STYLES).then_some(Self { blocks: count, styles })
    }

    /// Count one more run in `style`. False, with nothing counted, when it would take the file past
    /// [`MAX_STYLES`].
    fn count(&mut self, style: &CharStyle) -> bool {
        let styles = self.styles.saturating_add(style_bytes(style));
        let fits = styles <= MAX_STYLES;
        if fits {
            self.styles = styles;
        }
        fits
    }

    /// `style` for the characters after a run in the style `last`, counted unless it is that style:
    /// they join the run. Past [`MAX_STYLES`] it is in plain colors without dashes ([`plain_paint`]),
    /// and when that is still too much, in the default font and language too; `left_out` is then set.
    /// The default font is counted past the limit as well: its name is short.
    fn kept(&mut self, style: CharStyle, last: Option<&CharStyle>, left_out: &mut bool) -> CharStyle {
        if last == Some(&style) || self.count(&style) {
            return style;
        }
        *left_out = true;
        let plain = CharStyle { fill: plain_paint(&style.fill), stroke: plain_paint(&style.stroke), stroke_dash: None, ..style };
        if last == Some(&plain) || self.count(&plain) {
            return plain;
        }
        let CharStyle { font_family, font_style, font_version, font_postscript, language, .. } = CharStyle::default();
        let bare = CharStyle { font_family, font_style, font_version, font_postscript, language, ..plain };
        if last != Some(&bare) {
            self.styles = self.styles.saturating_add(style_bytes(&bare));
        }
        bare
    }

    /// Totals that leave room for `left` more bytes of styles.
    #[cfg(test)]
    pub(super) fn with_styles_left(left: usize) -> Self {
        Self { blocks: 0, styles: MAX_STYLES - left }
    }
}

/// `paint` as a color with no swatch: a gradient is the color of its first stop, and a pattern a gray
/// black, which is black ink alone in a CMYK file, as one that isn't read is.
fn plain_paint(paint: &Paint) -> Paint {
    let color = match paint {
        Paint::None => return Paint::None,
        Paint::Solid { color, .. } => Some(*color),
        Paint::Gradient(g) => g.gradient.stops.first().map(|s| s.color),
        Paint::Pattern { .. } => None,
    };
    Paint::solid(color.unwrap_or(Color::gray(1.0)))
}

/// The [`style_bytes`] that [`mark_kumi`] adds to `runs` for `blocks`, and those it removes: each cut
/// inside a run makes one more run in its style, and a piece that joins the run before it makes none.
fn marked_styles(runs: &[TextRun], blocks: &[HorizontalBlock]) -> (usize, usize) {
    let mut blocks = blocks.iter().peekable();
    let (mut added, mut removed): (usize, usize) = (0, 0);
    // The style of the last piece, and whether it is marked.
    let mut last: Option<(&CharStyle, bool)> = None;
    let mut at = 0;
    for run in runs {
        let end = at + run.text.chars().count();
        let mut pieces: usize = 0;
        while at < end {
            let (to, mark) = next_piece(&mut blocks, at);
            let kumi = mark.unwrap_or(run.style.tate_chu_yoko);
            if !last.is_some_and(|(style, marked)| marked == kumi && same_but_kumi(style, &run.style)) {
                pieces += 1;
            }
            last = Some((&run.style, kumi));
            at = to.map_or(end, |to| to.min(end));
        }
        let bytes = style_bytes(&run.style);
        match pieces.checked_sub(1) {
            Some(cuts) => added = added.saturating_add(cuts.saturating_mul(bytes)),
            None => removed = removed.saturating_add(bytes),
        }
    }
    (added, removed)
}

/// The piece that starts at the character `at` of a text object whose `blocks`, which are in order,
/// change their marks: the character where the next block starts or ends (None: the piece goes on to
/// the end), and the mark the piece gets (None: it keeps its own).
fn next_piece(blocks: &mut std::iter::Peekable<std::slice::Iter<'_, HorizontalBlock>>, at: usize) -> (Option<usize>, Option<bool>) {
    while blocks.next_if(|b| b.chars.end <= at).is_some() {}
    match blocks.peek() {
        Some(b) if b.chars.start <= at => (Some(b.chars.end), Some(!b.kumi)),
        next => (next.map(|b| b.chars.start), None),
    }
}

/// Are `a` and `b` the same, leaving their Kumi marks out?
fn same_but_kumi(a: &CharStyle, b: &CharStyle) -> bool {
    if a.tate_chu_yoko == b.tate_chu_yoko {
        return a == b;
    }
    // The size and the bytes tell most other styles apart without a copy.
    a.size == b.size && style_bytes(a) == style_bytes(b) && *a == CharStyle { tate_chu_yoko: a.tate_chu_yoko, ..b.clone() }
}

/// The bytes a copy of `style` holds outside itself, of the attributes the legacy format sets: its
/// font names and language, its paints and its dashes.
fn style_bytes(style: &CharStyle) -> usize {
    let names = [&style.font_version, &style.font_postscript, &style.language].into_iter().flatten();
    let names = names.chain([&style.font_family, &style.font_style]).map(String::len).sum::<usize>();
    let dashes = style.stroke_dash.as_ref().map_or(0, |d| std::mem::size_of_val(d.pattern.as_slice()));
    names + dashes + vectorcraft_doc::paint_heap_bytes(&style.fill) + vectorcraft_doc::paint_heap_bytes(&style.stroke)
}

/// Is `c` a character that shows? Not a space, a control character or a format control
/// ([`is_format_control`]), such as a soft hyphen or a variation selector.
fn shows(c: char) -> bool {
    !(c.is_whitespace() || c.is_control() || is_format_control(c))
}

/// Is `c` a format control that selects the form of the character it follows: a variation selector,
/// a Mongolian one, or a tag of an emoji flag?
fn selects_a_form(c: char) -> bool {
    predefined_cmap::variation_selector(c) || matches!(c, '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{e0020}'..='\u{e007f}')
}

/// How many half-width characters `c`, which is no format control, is as wide as: 2 for a full-width
/// East Asian character, and for one that East Asian fonts draw full-width, whatever the font: a dash
/// or an ellipsis an em wide, a symbol (`※`, `℃`, `①`, `■`). A Greek or Cyrillic letter counts as 1,
/// its width in a proportional font.
fn half_widths(c: char) -> usize {
    let full = matches!(u32::from(c),
        0x1100..=0x11FF | 0x2E80..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6
            // Tangut, Khitan, supplementary Kana, pictographs and supplementary ideographs.
            | 0x16FE0..=0x18DFF | 0x1AFF0..=0x1B2FF | 0x1F000..=0x1FAFF | 0x20000..=0x3FFFF
            // The em dash, the bar and the leaders; letterlike symbols to dingbats.
            | 0x2014..=0x2015 | 0x2025..=0x2026 | 0x203B | 0x2100..=0x27BF | 0x2900..=0x2BFF);
    if full { 2 } else { 1 }
}

/// The one writing direction (true: vertical) that a text object with the characters `runs`, set in
/// the directions `directions` ([`LegacyText::directions`]), opens in, and whether a change of
/// direction inside it is left out. `totals` are the file's so far.
///
/// Type set all in one direction keeps it. With both directions the type opens vertical and its
/// horizontal characters are marked Tate-chu-yoko: §15.3.4 gives a Kumi block of vertical type and
/// horizontal type (`0 Tv`) the same orientation. A horizontal block ends at a vertical character, a
/// tab, a forced line break (U+2028) or a paragraph's end, and the spaces around it stay in the
/// column. So a space set vertically parts two blocks, while one set horizontally between their
/// characters is part of a single block and counts toward its length. Another control character draws nothing and ends no block, whatever its direction. A Kumi
/// block that a horizontal block touches is part of it, since the layout sets the two as one block,
/// and one across a space or a control character is not. A tab with the Kumi mark loses it
/// when a newly marked block would join the characters across it ([`joined_tabs`]).
///
/// Horizontal type, in a Kumi block or not, whose only vertical characters are in Kumi blocks has no
/// column, and stays horizontal.
///
/// A block longer than [`MAX_HORIZONTAL_BLOCK`], a block in a paragraph with no vertical character
/// (a line of horizontal type) and the blocks of a text object that would take the file past
/// [`MAX_HORIZONTAL_BLOCKS`] or [`MAX_STYLES`] aren't marked, and the type then keeps the
/// direction of its first character that shows. When that is vertical, a line of horizontal type
/// marked as a Kumi block loses its mark, within the same limits. Characters that don't show
/// ([`shows`]) don't change the direction. A format control ends no block of characters without the
/// Kumi mark, and parts a Kumi block from the block after it as a space does.
fn settle_direction(runs: &mut Vec<TextRun>, directions: &[(bool, usize)], totals: &mut TypeTotals) -> (bool, bool) {
    let first = directions.first().is_some_and(|(vertical, _)| *vertical);
    if directions.len() < 2 {
        return (first, false);
    }
    let Directions { first_shown, any_horizontal, any_vertical, any_column, mut blocks } = horizontal_blocks(runs, directions);
    let first_shown = first_shown.unwrap_or(first);
    if !any_vertical {
        return (first_shown, false);
    }
    if !any_column && any_horizontal {
        return (false, true);
    }
    let mut left_out = !blocks.iter().all(HorizontalBlock::fits);
    // The blocks whose mark changes.
    blocks.retain(|b| b.fits() != b.kumi);
    let tabs = joined_tabs(runs, &blocks);
    if !tabs.is_empty() {
        blocks.extend(tabs);
        blocks.sort_by_key(|b| b.chars.start);
    }
    let mut marked = totals.with(runs, &blocks);
    if marked.is_none() {
        left_out = true;
        // The lines of horizontal type marked as Kumi blocks lose their marks all the same, within
        // the limits. The tabs keep theirs, as no block is marked beside them.
        blocks.retain(|b| b.kumi && b.width > 0);
        marked = totals.with(runs, &blocks);
    }
    if left_out && !first_shown {
        return (false, true);
    }
    if let Some(marked) = marked.filter(|_| !blocks.is_empty()) {
        *totals = marked;
        mark_kumi(runs, &blocks);
    }
    (true, left_out)
}

/// The writing directions of a text object's characters that show.
struct Directions {
    /// The first one's (true: vertical).
    first_shown: Option<bool>,
    /// One of them is horizontal, in a Kumi block or not.
    any_horizontal: bool,
    /// One of them is vertical.
    any_vertical: bool,
    /// One of them is vertical and outside of a Kumi block.
    any_column: bool,
    /// The horizontal blocks, in order, and the Kumi blocks of vertical type.
    blocks: Vec<HorizontalBlock>,
}

/// The directions `directions` of the characters `runs`, as [`settle_direction`] reads them.
fn horizontal_blocks(runs: &[TextRun], directions: &[(bool, usize)]) -> Directions {
    let mut out = Directions { first_shown: None, any_horizontal: false, any_vertical: false, any_column: false, blocks: vec![] };
    let blocks = &mut out.blocks;
    // Whether the last block goes on, where it starts in half-width characters, whether its last
    // character is in a Kumi block, and whether spaces outside of one follow that character.
    let mut open = false;
    let (mut start, mut width) = (0, 0);
    let (mut after_kumi, mut gap) = (false, false);
    // The first block of the paragraph, and whether a vertical character shows in it.
    let (mut para, mut in_column) = (0, false);
    let each_direction = directions.iter().flat_map(|&(vertical, n)| std::iter::repeat_n(vertical, n));
    let each_char = runs.iter().flat_map(|r| r.text.chars().map(|c| (c, r.style.tate_chu_yoko)));
    // A break after the last character ends its paragraph.
    let chars = each_char.zip(each_direction).chain(std::iter::once((('\n', false), false)));
    for (i, ((c, kumi), vertical)) in chars.enumerate() {
        if is_format_control(c) {
            match blocks.last_mut().filter(|b| b.chars.end == i && selects_a_form(c)) {
                // The layout ends a Kumi block at a character without its mark.
                Some(b) => {
                    b.chars.end = i + 1;
                    gap |= b.kumi && !kumi;
                }
                None => gap |= !kumi,
            }
            continue;
        }
        // A control character counts as one: the layout draws nothing for it but keeps its advance.
        width += half_widths(c);
        if shows(c) {
            out.first_shown.get_or_insert(vertical);
            out.any_horizontal |= !vertical;
            in_column |= vertical;
            out.any_column |= vertical && !kumi;
        }
        if matches!(c, '\n' | '\t' | '\u{2028}') || (vertical && !kumi && !c.is_control()) {
            open = false;
        } else if !shows(c) {
            gap |= !kumi;
        } else {
            open &= !(gap && (kumi || after_kumi));
            match blocks.last_mut().filter(|_| open) {
                Some(b) => {
                    b.chars.end = i + 1;
                    b.width = width - start;
                    b.kumi &= kumi;
                }
                None => {
                    start = width - half_widths(c);
                    blocks.push(HorizontalBlock { chars: i..i + 1, width: width - start, kumi, in_column: false });
                }
            }
            (open, after_kumi, gap) = (true, kumi, false);
        }
        if c == '\n' {
            for b in blocks.iter_mut().skip(para) {
                b.in_column = in_column;
            }
            out.any_vertical |= in_column;
            (para, in_column) = (blocks.len(), false);
        }
    }
    out
}

/// The tabs that lose their Kumi mark when the marks of `blocks`, which are in order, change in
/// `runs`: those in a stretch of marked characters that a newly marked block is in, which the layout
/// would set as one block across the tab. The marked spaces beside such a tab lose their marks too,
/// so that they stay in the column. Each range of them has a width of 0.
fn joined_tabs(runs: &[TextRun], blocks: &[HorizontalBlock]) -> Vec<HorizontalBlock> {
    let mut blocks = blocks.iter().peekable();
    let mut tabs: Vec<HorizontalBlock> = vec![];
    // How many ranges come before the marked stretch, and whether a newly marked block is in it.
    let (mut before, mut joined) = (0, false);
    // Where the marked characters that don't show start, and whether a tab is one of them.
    let mut gap: Option<(usize, bool)> = None;
    let chars = runs.iter().flat_map(|r| r.text.chars().map(|c| (c, r.style.tate_chu_yoko)));
    // A break after the last character ends its stretch.
    for (i, (c, kumi)) in chars.chain(std::iter::once(('\n', false))).enumerate() {
        while blocks.next_if(|b| b.chars.end <= i).is_some() {}
        let block = blocks.peek().filter(|b| b.chars.start <= i);
        let marked = block.map_or(kumi, |b| !b.kumi) && !matches!(c, '\n' | '\u{2028}');
        // A character that selects a form belongs to the one before it.
        if marked && block.is_none() && !shows(c) && (gap.is_some() || !selects_a_form(c)) {
            gap.get_or_insert((i, false)).1 |= c == '\t';
        } else if let Some((start, true)) = gap.take() {
            tabs.push(HorizontalBlock { chars: start..i, width: 0, kumi: true, in_column: false });
        }
        if marked {
            joined |= block.is_some();
        } else {
            if !joined {
                tabs.truncate(before);
            }
            (before, joined) = (tabs.len(), false);
        }
    }
    tabs
}

/// Mark the characters of `blocks`, which are in order, Tate-chu-yoko in `runs`, and unmark those
/// of the Kumi blocks among them.
fn mark_kumi(runs: &mut Vec<TextRun>, blocks: &[HorizontalBlock]) {
    let mut blocks = blocks.iter().peekable();
    let mut at = 0;
    for run in std::mem::take(runs) {
        let mut rest = run.text.as_str();
        while !rest.is_empty() {
            let (to, mark) = next_piece(&mut blocks, at);
            let cut = to.and_then(|to| rest.char_indices().nth(to - at)).map_or(rest.len(), |(byte, _)| byte);
            let (piece, after) = rest.split_at(cut);
            at += piece.chars().count();
            let tate_chu_yoko = mark.unwrap_or(run.style.tate_chu_yoko);
            push_run(runs, piece.to_string(), CharStyle { tate_chu_yoko, ..run.style.clone() });
            rest = after;
        }
    }
}

/// Add `text` in `style` to `runs`: to the last run when it has that style, else as a new run.
fn push_run(runs: &mut Vec<TextRun>, text: String, style: CharStyle) {
    if text.is_empty() {
        return;
    }
    match runs.last_mut() {
        Some(last) if last.inline.is_none() && last.style == style => last.text.push_str(&text),
        _ => runs.push(TextRun::new(text, style)),
    }
}

/// [`push_run`], a new run's style counted in `totals`: past [`MAX_STYLES`] the run keeps part of it
/// ([`TypeTotals::kept`]) and `left_out` is set. Characters that join the last run count nothing.
fn add_run(runs: &mut Vec<TextRun>, text: String, style: CharStyle, totals: &mut TypeTotals, left_out: &mut bool) {
    if text.is_empty() {
        return;
    }
    let last = runs.last().filter(|r| r.inline.is_none()).map(|r| &r.style);
    let style = totals.kept(style, last, left_out);
    push_run(runs, text, style);
}

/// Give the last character of `runs` (with the variation selector after it) the manual kerning
/// `kerning` (None: automatic), in a run of its own unless its run has one character, which joins
/// the run before it when their styles match. False when there is no character or the last one ends a line (a paragraph return or
/// U+2028): the kerning is at the start of a line. A new run's style is counted in `totals`, and
/// that of a run joined to another no longer is: past [`MAX_STYLES`] the character stays as it is,
/// and `left_out` is set.
fn set_last_kerning(runs: &mut Vec<TextRun>, kerning: Option<f64>, totals: &mut TypeTotals, left_out: &mut bool) -> bool {
    let Some(last) = runs.last_mut().filter(|r| r.inline.is_none()) else { return false };
    let Some(c) = last.text.chars().next_back().filter(|&c| c != '\n' && c != '\u{2028}') else { return false };
    if last.style.kerning == kerning {
        return true;
    }
    let base = last.text.chars().rev().nth(1).filter(|&b| predefined_cmap::variation_selector(c) && b != '\n');
    let own = c.len_utf8() + base.map_or(0, char::len_utf8);
    if last.text.len() > own {
        if !totals.count(&last.style) {
            *left_out = true;
            return true;
        }
        let own = last.text.split_off(last.text.len() - own);
        let style = CharStyle { kerning, ..last.style.clone() };
        runs.push(TextRun::new(own, style));
        return true;
    }
    last.style.kerning = kerning;
    if let Some(one) = runs.pop() {
        let (before, bytes) = (runs.len(), style_bytes(&one.style));
        push_run(runs, one.text, one.style);
        if runs.len() == before {
            totals.styles = totals.styles.saturating_sub(bytes);
        }
    }
    true
}

/// Are `a` and `b` the same, leaving their tab stops out?
fn same_but_tabs(a: &mut ParaStyle, b: &mut ParaStyle) -> bool {
    let (a_tabs, b_tabs) = (std::mem::take(&mut a.tabs), std::mem::take(&mut b.tabs));
    let same = a == b;
    (a.tabs, b.tabs) = (a_tabs, b_tabs);
    same
}

/// A copy of `para`, with its tab stops when `copied` (the tab stops copied so far) has room for
/// them within [`MAX_STORY_TABS`], else with the default stops and `left_out` set.
fn within_tabs(para: &ParaStyle, copied: &mut usize, left_out: &mut bool) -> ParaStyle {
    let mut style = para.clone();
    if MAX_STORY_TABS.saturating_sub(*copied) >= style.tabs.len() {
        *copied += style.tabs.len();
    } else {
        *left_out = true;
        style.tabs = Vec::new();
    }
    style
}

/// The attributes of each paragraph of the runs `runs`, in order. A paragraph keeps its tab stops
/// while `copied` (the tab stops copied so far) has room for them within [`MAX_STORY_TABS`]; the
/// paragraphs past it take the default stops, and `left_out` is set.
fn each_paragraph(runs: Vec<ParaRun>, copied: &mut usize, left_out: &mut bool) -> Vec<ParaStyle> {
    let mut each = Vec::with_capacity(runs.iter().map(|r| r.count).sum());
    for run in runs {
        let stops = run.style.tabs.len();
        let room = MAX_STORY_TABS.saturating_sub(*copied);
        let kept = room.checked_div(stops).map_or(run.count, |n| run.count.min(n));
        *copied += kept * stops;
        let bare = (kept < run.count).then(|| ParaStyle { tabs: Vec::new(), ..run.style.clone() });
        each.extend(std::iter::repeat_n(run.style, kept));
        if let Some(bare) = bare {
            *left_out = true;
            each.extend(std::iter::repeat_n(bare, run.count - kept));
        }
    }
    each
}

/// What the encoding of a font says of one code.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum NamedCode {
    /// It gives the code no name.
    #[default]
    Unnamed,
    /// Its glyph name stands for a code that shows nothing (such as `.notdef` or `controlHT`).
    Empty,
    /// The letter its glyph name says.
    Letter(char),
    /// Its glyph name says no letter ([`letter_named`]).
    Unread,
    /// It gives the code no name, but has names after a number that is no code, one of which can be its own.
    LeftOut,
}

impl NamedCode {
    /// Glyph name `name` at code `code`, read as in Windows-1252, else as [`letter_named`] has it.
    fn of(code: u8, name: &str) -> Self {
        match latin::glyph(code, name).or_else(|| letter_named(code, name)) {
            Some(c) => Self::Letter(c),
            None if names_nothing(name) => Self::Empty,
            None => Self::Unread,
        }
    }

    /// Return the letter named by the code.
    fn letter(self) -> Option<char> {
        if let Self::Letter(c) = self { Some(c) } else { None }
    }
}

/// What `encodings` say of code `b`: the first letter or unread name, skipping names like `.notdef`.
fn named_code(encodings: &[&[NamedCode]], b: u8) -> NamedCode {
    let said = |b: u8| encodings.iter().filter_map(move |names| names.get(usize::from(b)).copied());
    let named = said(b).find(|n| matches!(n, NamedCode::Letter(_) | NamedCode::Unread));
    named.or_else(|| said(b).find(|n| *n == NamedCode::LeftOut)).unwrap_or_default()
}

/// The modal type attributes of the legacy format, which last from one text object to the next.
#[derive(Debug)]
pub(super) struct TypeState {
    style: CharStyle,
    para: ParaStyle,
    /// How many tab definitions set `para`'s tab stops: paragraphs that start at the same count
    /// start with the same stops.
    tabs_version: u64,
    /// The tab definition that set `para`'s tab stops has more than [`MAX_TABS`].
    tabs_cut: bool,
    /// The active font's name is cut short.
    font_name_cut: bool,
    /// `Tr`.
    render: i64,
    /// `Tv`: vertical writing.
    vertical: bool,
    /// `TV`: Roman characters stand upright in vertical writing. None before the file's first one: they
    /// do then too, but not in a file VectorCraft wrote, and a horizontal text object that ends before
    /// the first one has no mark for it ([`Reader::end_text`]).
    upright_roman: Option<bool>,
    /// The header names VectorCraft (`%%Creator`) or its procedure set ([`crate::legacy_ai::PROCSET`]):
    /// VectorCraft's files have no vertical type.
    pub(super) own_file: bool,
    /// How the next text object measures its first baseline: by the font's metrics, unless the comment
    /// [`crate::ai_editing::BASELINES_BY_LETTERS`] stands before it.
    pub(super) baseline_measure: FirstBaselineMeasure,
    /// `TY`: a Kumi block recorded for later use, which horizontal type keeps as its mark.
    kumi_recorded: bool,
    /// A line breaking value (`TG`) was read: VectorCraft has no setting for it.
    line_breaking: bool,
    /// Japanese layout rules (`Xu`, `Tu`) are on: VectorCraft has no setting for them.
    japanese_layout: bool,
    /// The encoding strings are in, by code (`TE`).
    encoding: Vec<NamedCode>,
    /// Re-encoded fonts' original names (`%AI3_BeginEncoding: _new old`, or `TZ`'s).
    fonts: Vec<(String, FontName)>,
    /// Re-encoded fonts' own encodings (`TZ`), by the new font's name: what its encoding pairs
    /// change, by code, and whether `TE`'s encoding applies to it.
    font_encodings: Vec<(String, Vec<NamedCode>, bool)>,
    /// The new fonts' names whose `TZ` gives encoding pairs, which no composite font has.
    paired_fonts: Vec<String>,
    /// The font `Tf` set last, as the file names it.
    font: Option<String>,
    /// How strings in that font decode, when it is a composite font ([`composite_font`]).
    cmap: Option<Arc<CMapCodes>>,
    /// That font's CMap is read by a stand-in that may give other characters
    /// ([`predefined_cmap::read_by_near`]).
    near_cmap: bool,
    /// That font's CMap, when it is one that can't be read ([`predefined_cmap::unread_text`]).
    unread_cmap: Option<String>,
    /// The encoding strings in that font are in, when it is a plain Chinese font
    /// ([`chinese_font_encoding`]) whose `TZ` leaves it in its own encoding.
    multibyte: Option<&'static encoding_rs::Encoding>,
    /// The predefined CMaps read so far, by name (`None` when one couldn't be read).
    cmaps: Vec<(String, Option<Arc<CMapCodes>>)>,
    /// Between `Xb` and `XB`: the tab stops of the tab definition read so far.
    tabs: Option<Vec<TabStop>>,
    /// That definition has more than [`MAX_TABS`] stops.
    tabs_past_limit: bool,
    chars: usize,
    /// The horizontal blocks marked and the bytes of the styles in the text objects read so far,
    /// those of the definitions the file holds included ([`Reader::lend_budgets`]).
    pub(super) totals: TypeTotals,
}

impl Default for TypeState {
    fn default() -> Self {
        Self {
            style: CharStyle::default(),
            para: ParaStyle::default(),
            tabs_version: 0,
            tabs_cut: false,
            render: 0,
            vertical: false,
            upright_roman: None,
            own_file: false,
            baseline_measure: FirstBaselineMeasure::Font,
            kumi_recorded: false,
            line_breaking: false,
            japanese_layout: false,
            encoding: vec![NamedCode::Unnamed; 256],
            fonts: vec![],
            font_encodings: vec![],
            paired_fonts: vec![],
            font: None,
            font_name_cut: false,
            cmap: None,
            near_cmap: false,
            unread_cmap: None,
            multibyte: None,
            cmaps: vec![],
            tabs: None,
            tabs_past_limit: false,
            chars: 0,
            totals: TypeTotals::default(),
        }
    }
}

impl TypeState {
    /// The state that the reader of a definition in this file starts with: the file's encodings, font
    /// names and CMaps and what is counted toward its limits, lent until [`Self::take_back`], and the
    /// default type attributes. The attributes of this state stay as they are.
    pub(super) fn lend(&mut self) -> Self {
        let mut lent = Self { own_file: self.own_file, ..Self::default() };
        lent.swap_file_tables(self);
        lent.totals = self.totals;
        lent
    }

    /// Take back from `lent` what [`Self::lend`] lent it, with the fonts and encodings it added and
    /// the characters it read.
    pub(super) fn take_back(&mut self, lent: &mut Self) {
        self.swap_file_tables(lent);
        self.totals = lent.totals;
    }

    /// Swap what holds for all the type of a file with `other`: the encodings, the font names, the CMaps
    /// and the count of characters.
    fn swap_file_tables(&mut self, other: &mut Self) {
        use std::mem::swap;
        swap(&mut self.encoding, &mut other.encoding);
        swap(&mut self.fonts, &mut other.fonts);
        swap(&mut self.font_encodings, &mut other.font_encodings);
        swap(&mut self.paired_fonts, &mut other.paired_fonts);
        swap(&mut self.cmaps, &mut other.cmaps);
        swap(&mut self.chars, &mut other.chars);
    }

    /// Older files VectorCraft wrote hold no vertical type. In those files, `Tv` marks whether
    /// Roman characters stand upright.
    fn set_direction(&mut self, on: bool) {
        if self.own_file {
            self.upright_roman = Some(on);
        } else {
            self.vertical = on;
        }
    }

    /// `%AI3_BeginEncoding: _new old` (`line` the comment).
    pub(super) fn encoding_comment(&mut self, line: &str) {
        let Some((_, names)) = line.split_once(':') else { return };
        let mut words = names.split_whitespace();
        if let (Some(new), Some(old)) = (words.next(), words.next()) {
            self.font_names(new.trim_start_matches('/'), old.trim_start_matches('/'));
        }
    }

    /// Re-encoded font `new` is font `old`. The first statement for a name is used.
    fn font_names(&mut self, new: &str, old: &str) {
        let new = font_alias(new);
        if self.fonts.len() < MAX_FONTS && !self.fonts.iter().any(|(n, _)| *n == new) {
            self.fonts.push((new.into_owned(), FontName::new(old)));
        }
    }

    /// A string's bytes, in the current font.
    fn decode(&self, bytes: &[u8]) -> String {
        if let Some(cmap) = &self.cmap {
            return cmap.decode(bytes);
        }
        if let Some(encoding) = self.multibyte {
            let (text, errors) = encoding.decode_without_bom_handling(bytes);
            // A string with bytes that aren't valid in the encoding and no character of more than
            // one byte decodes byte by byte, below. Bytes that do make a pair are read as that character.
            // GBK's euro sign is also the single byte 0x80, the one such byte outside ASCII; Big5 has none.
            let paired = || {
                let single_euros = if encoding == encoding_rs::GBK { bytes.iter().filter(|&&b| b == 0x80).count() } else { 0 };
                text.chars().any(|c| !c.is_ascii() && c != '€' && c != char::REPLACEMENT_CHARACTER) || text.matches('€').count() > single_euros
            };
            if !errors || paired() {
                // `\r` ends a paragraph, as below; it is one byte in GBK and Big5.
                return text.replace('\r', "\n");
            }
        }
        let encodings = self.encodings();
        bytes
            .iter()
            .map(|&b| {
                if b == b'\r' {
                    return '\n';
                }
                let named = named_code(&encodings, b).letter();
                // A 0x03 that no encoding names is a forced line break.
                named.unwrap_or_else(|| if b == 3 { '\u{2028}' } else { latin::decode(b) })
            })
            .collect()
    }

    /// The encodings of strings in the current font, by code: the font's own (`TZ`), then `TE`'s; empty
    /// for one that doesn't apply.
    fn encodings(&self) -> [&[NamedCode]; 2] {
        let own = self.font.as_ref().and_then(|f| self.font_encodings.iter().find(|(n, _, _)| n == f));
        match own {
            Some((_, names, true)) => [names, &self.encoding],
            Some((_, names, false)) => [names, &[]],
            None => [&[], &self.encoding],
        }
    }

    /// Does string `bytes`, in the current font, show a code whose glyph name says no letter, or one that may
    /// have a name that was left out ([`Self::decode`] gives another letter for it)?
    fn has_unread_name(&self, bytes: &[u8]) -> bool {
        if self.cmap.is_some() || self.multibyte.is_some() {
            return false;
        }
        let encodings = self.encodings();
        bytes.iter().filter(|b| **b != b'\r').any(|&b| match named_code(&encodings, b) {
            NamedCode::Unread | NamedCode::LeftOut => true,
            NamedCode::Unnamed | NamedCode::Empty | NamedCode::Letter(_) => false,
        })
    }

    /// How strings in a font with predefined CMap `cmap` decode; `None` when the CMap can't be read.
    fn cmap_codes(&mut self, cmap: &str) -> Option<Arc<CMapCodes>> {
        if let Some((_, codes)) = self.cmaps.iter().find(|(n, _)| n == cmap) {
            return codes.clone();
        }
        let codes = predefined_cmap::codes(cmap).map(Arc::new);
        self.cmaps.push((cmap.to_string(), codes.clone()));
        codes
    }
}

/// The name of a font type is set in, as the reader keeps it.
#[derive(Clone, Debug)]
struct FontName {
    /// The whole name, as [`font_name`] reads it.
    name: String,
    /// A composite font's base name, its CMap's name, and whether the base name is cut.
    /// They come from the whole name, since the CMap is at its end ([`composite_font`]).
    composite: Option<(String, String, bool)>,
    /// A plain Chinese system font's encoding ([`chinese_font_encoding`]), from the whole name too,
    /// since its end says which fonts have none.
    chinese: Option<&'static encoding_rs::Encoding>,
    /// Is the whole name longer than is read?
    full_cut: bool,
}

impl FontName {
    fn new(name: &str) -> Self {
        Self {
            name: font_name(name).to_string(),
            composite: composite_font(name).map(|(base, cmap)| (font_name(base).to_string(), cmap.to_string(), base.len() > MAX_FONT_NAME)),
            chinese: chinese_font_encoding(name),
            full_cut: name.len() > MAX_FONT_NAME,
        }
    }

    /// The font of `name` in a `Tf`, a name that no `TZ` or encoding comment gives a font: the name
    /// without the `_` a re-encoded font's name starts with, which counts toward the bytes read.
    fn unlisted(name: &str) -> Self {
        let whole = name.trim_start_matches('_');
        let read = font_name(name).trim_start_matches('_');
        let font = Self::new(whole);
        Self { name: read.to_string(), full_cut: read.len() < whole.len(), ..font }
    }
}

/// The font name `name` as it is read: its first [`MAX_FONT_NAME`] bytes, to the end of a character.
pub(crate) fn font_name(name: &str) -> &str {
    name.get(..name.floor_char_boundary(MAX_FONT_NAME)).unwrap_or(name)
}

/// The name `name` of a re-encoded font as the reader looks it up: past [`MAX_FONT_NAME`] bytes, the
/// part of it that is read and a hash of all of it, so that two long names that start alike stay
/// apart and comparing names takes a bounded time.
fn font_alias(name: &str) -> Cow<'_, str> {
    use std::hash::{Hash, Hasher};
    if name.len() <= MAX_FONT_NAME {
        return Cow::Borrowed(name);
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut hash);
    Cow::Owned(format!("{} {:016x}", font_name(name), hash.finish()))
}

/// The encoding of a plain Chinese system font, by its PostScript name: GBK for the Simplified
/// Chinese families (SimSun, SimHei, Microsoft YaHei and their kin), Big5 for the Traditional ones
/// (MingLiU, DFKaiShu, Microsoft JhengHei, LiGothic and their kin). Such a font sets the bytes of
/// a string in its own encoding, two to a character outside ASCII, so they aren't one character
/// each in `TE`'s encoding or Windows-1252 (#9375). `None` for any other font, for the Extension B
/// and G faces (`SimSun-ExtB`), whose characters lie outside both encodings, and for a name that
/// ends in a CMap [`composite_font`] doesn't read (`SimSun-Identity-H`), whose codes are the CMap's.
fn chinese_font_encoding(name: &str) -> Option<&'static encoding_rs::Encoding> {
    const GBK: [&str; 10] = ["simsun", "nsimsun", "simhei", "simkai", "kaiti", "simfang", "fangsong", "microsoftyahei", "dengxian", "stsong"];
    // `STSongti-TC` is the Traditional face of a family whose other names start with a GBK one.
    const BIG5: [&str; 9] = ["mingliu", "pmingliu", "dfkaishu", "dfkaisb", "microsoftjhenghei", "ligothic", "lisung", "biaukai", "stsongtitc"];
    let extension = |part: &str| part.eq_ignore_ascii_case("ExtB") || part.eq_ignore_ascii_case("ExtG");
    if name.split(|c: char| !c.is_ascii_alphanumeric()).any(extension) || name.ends_with("-H") || name.ends_with("-V") {
        return None;
    }
    let key: String = name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
    if BIG5.iter().any(|f| key.starts_with(f)) {
        Some(encoding_rs::BIG5)
    } else if GBK.iter().any(|f| key.starts_with(f)) {
        Some(encoding_rs::GBK)
    } else {
        None
    }
}

/// Encoding pairs (§3.3.1): codes, each followed by the glyph names from it on, into `table`
/// ([`NamedCode::of`]). Names after a number that is no code are left out: the codes that no pair names are
/// then [`NamedCode::LeftOut`], unless the number is a whole one past the last code. Did they give any code
/// a name?
fn encoding_pairs(table: &mut [NamedCode], vals: &[V]) -> bool {
    let mut code: Option<usize> = None;
    let (mut no_code, mut left_out) = (false, false);
    let mut named = false;
    for v in vals {
        match v {
            V::Num(n) => {
                let whole = *n >= 0.0 && n.fract() == 0.0;
                code = (whole && *n < 256.0).then_some(*n as usize);
                no_code = !whole;
            }
            V::Name(name) => {
                left_out |= no_code;
                if let Some(c) = code {
                    if let (Some(slot), Ok(b)) = (table.get_mut(c), u8::try_from(c)) {
                        *slot = NamedCode::of(b, name);
                        named = true;
                    }
                    code = Some(c + 1);
                }
            }
            _ => {}
        }
    }
    if left_out {
        let unnamed = table.iter_mut().filter(|slot| **slot == NamedCode::Unnamed);
        unnamed.for_each(|slot| *slot = NamedCode::LeftOut);
    }
    named
}

/// An operator's `N` operands, the last `N` values before it, when each is a finite number.
fn nums<const N: usize>(vals: &[V]) -> Option<[f64; N]> {
    let operands = vals.get(vals.len().checked_sub(N)?..)?;
    let mut out = [0.0; N];
    for (o, v) in out.iter_mut().zip(operands) {
        *o = v.num().filter(|n| n.is_finite())?;
    }
    Some(out)
}

/// A flag operand: 0 or 1.
fn flag(v: f64) -> Option<bool> {
    match v {
        0.0 => Some(false),
        1.0 => Some(true),
        _ => None,
    }
}

/// Are Japanese layout rules on after `prop cjkLayout cjkRoman cjkCjk Xu` (§15.3.4)? `prop`
/// (Proportional CJK) and `cjkLayout` (Japanese Layout Rules) are flags: with both 0 no rule is in
/// force, whatever the two spacing values. None when an operand is not a number, or when neither
/// flag is 1 and one of them is not 0.
fn layout_rules_on(vals: &[V]) -> Option<bool> {
    let [prop, layout, _, _] = nums::<4>(vals)?;
    match (flag(prop), flag(layout)) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

impl Reader<'_> {
    /// `[encodingPairs TE`: codes, each followed by the glyph names from it on (§3.3.1).
    pub(super) fn te(&mut self, vals: &[V]) {
        encoding_pairs(&mut self.type_state.encoding, vals);
    }

    /// `[encodingPairs newFontName oldFontName direction fontScript useDefault TZ`, with a Multiple
    /// Master weight vector `[w0 … wn]` after it, and without the encoding pairs or the direction
    /// in some versions (§3.3.1): the new font's own encoding pairs, which strings in it are
    /// decoded by first. `useDefault` 1 (or no number after the names) decodes the codes the pairs
    /// leave out by `TE`'s encoding, and 0 leaves `TE`'s encoding out for the font. The font names
    /// are the last two names; only numbers and the weight vector follow them. The first `TZ` for
    /// a font is used.
    pub(super) fn tz(&mut self, vals: &[V]) {
        let mut names = vals.iter().enumerate().filter_map(|(i, v)| if let V::Name(n) = v { Some((i, n)) } else { None }).rev();
        let (Some((old_at, old)), Some((new_at, new))) = (names.next(), names.next()) else { return };
        if new_at + 1 != old_at {
            return;
        }
        let tail = vals.get(old_at + 1..).unwrap_or_default();
        let weights = matches!(tail.last(), Some(V::Arr(_)));
        let numbers = tail.get(..tail.len() - usize::from(weights)).unwrap_or_default();
        if !numbers.iter().all(|v| matches!(v, V::Num(_))) {
            return;
        }
        let te = !matches!(numbers.last(), Some(V::Num(n)) if *n == 0.0);
        let st = &mut self.type_state;
        st.font_names(new, old);
        let new = font_alias(new);
        if st.font_encodings.iter().any(|(n, _, _)| *n == new) || st.font_encodings.len() >= MAX_FONTS {
            return;
        }
        // The pairs start after the `[` that opens them.
        let pairs = vals.get(..new_at).unwrap_or_default();
        let pairs = pairs.iter().rposition(|v| matches!(v, V::Mark)).map_or(pairs, |m| pairs.get(m + 1..).unwrap_or_default());
        let mut table = vec![NamedCode::Unnamed; 256];
        if encoding_pairs(&mut table, pairs) {
            st.paired_fonts.push(new.to_string());
        }
        st.font_encodings.push((new.into_owned(), table, te));
    }

    /// What is between `%AI3_BeginEncoding` and `%AI3_EndEncoding` (§3.3): its `TZ` is read, and
    /// every other operator is skipped with its operands.
    pub(super) fn encoding_section(&mut self, section: &[u8]) {
        let mut lex = super::Lexer::new(section);
        let mut vals: Vec<V> = Vec::new();
        let mut marks: Vec<usize> = Vec::new();
        // `[`s past the value limit, which are not kept: as many `]`s after them are skipped.
        let mut dropped: usize = 0;
        while let Some(t) = lex.next_token() {
            let v = match t.tok {
                super::Tok::Num(n) => V::Num(n),
                super::Tok::Name(n) => V::Name(super::obj::text(n)),
                super::Tok::Str(s) | super::Tok::Hex(s) => V::Str(s),
                super::Tok::Word(b"[") => {
                    // Each `[` kept is a value, so the open arrays are no more than the values.
                    if vals.len() >= MAX_ENCODING_VALUES {
                        dropped = dropped.saturating_add(1);
                        continue;
                    }
                    marks.push(vals.len());
                    V::Mark
                }
                super::Tok::Word(b"]") => {
                    if dropped > 0 {
                        dropped -= 1;
                        continue;
                    }
                    let Some(m) = marks.pop() else { continue };
                    let items: Vec<V> = vals.split_off(m.min(vals.len())).into_iter().skip(1).collect();
                    V::Arr(items)
                }
                super::Tok::Word(w) => {
                    if w == b"TZ" {
                        self.tz(&vals);
                    }
                    vals.clear();
                    marks.clear();
                    dropped = 0;
                    continue;
                }
                _ => continue,
            };
            if vals.len() < MAX_ENCODING_VALUES {
                vals.push(v);
            }
        }
    }

    /// Is a text object's path being read (so the path painted is its frame or path)?
    pub(super) fn in_text_path(&self) -> bool {
        self.text.as_ref().is_some_and(|t| t.in_path)
    }

    /// `type To`: a text object begins. Art with type isn't read as a brush's. One before it that has no `TO` is left
    /// out, so a pattern or a symbol with it isn't whole.
    pub(super) fn begin_text(&mut self, vals: &[V], hidden: bool) {
        self.end_path_quietly();
        let unended = self.text.is_some();
        if self.in_brush_art || (unended && self.pattern.is_some()) {
            self.unreadable("type in a pattern", false);
        }
        if unended {
            self.left_out_of_symbol();
        }
        let kind = nums::<1>(vals).map_or(0, |[k]| k as i64);
        // A tab definition left open by an earlier text object (an `Xb` with no `XB`) ends here.
        self.type_state.tabs = None;
        let baseline_measure = std::mem::take(&mut self.type_state.baseline_measure);
        self.text = Some(LegacyText { kind, baseline_measure, gs: self.gs.clone(), hidden, ..LegacyText::default() });
    }

    /// `a b c d tx ty startPt Tp`: the text path begins.
    pub(super) fn begin_text_path(&mut self, vals: &[V]) {
        self.end_path_quietly();
        let Some(t) = self.text.as_mut() else { return };
        // Seven operands, or the matrix alone.
        let (m, start) = match vals.len() {
            7 => (vals.get(..6).and_then(nums::<6>), vals.get(6).and_then(V::num)),
            6 => (nums::<6>(vals), None),
            _ => (None, None),
        };
        let matrix = m.map(Affine::new).filter(|m| {
            let det = m.determinant();
            det.is_finite() && det.abs() > 1e-12
        });
        let start = start.filter(|s| s.is_finite() && *s >= 0.0).unwrap_or(0.0);
        t.past_limit |= t.paths.len() >= MAX_TEXT_PATHS;
        if !t.past_limit {
            t.paths.push(TextPath { matrix, start, ..TextPath::default() });
        }
        t.in_path = true;
    }

    /// The path painted with `op` (or `TP`, ending the text path, with none): the text path's
    /// frame or path. Lowercase operators close its last subpath. A fill or stroke it is painted
    /// with is the type path's own. Pending gradient paint belongs to this path and is consumed here.
    /// Missing gradients invalidate symbol art; unresolved patterns mark the frame unread.
    pub(super) fn text_path(&mut self, op: Option<&str>) {
        let mut path = std::mem::take(&mut self.path);
        let kinds = std::mem::take(&mut self.path_kinds);
        if op.and_then(|op| op.chars().next()).is_some_and(|c| c.is_ascii_lowercase()) {
            close(&mut path);
        }
        let (fill, stroke) = match op.map(str::to_ascii_lowercase).as_deref() {
            Some("f") => (true, false),
            Some("s") => (false, true),
            Some("b") => (true, true),
            _ => (false, false),
        };
        if let Some(i) = self.instance.take() {
            self.set_instance(&i);
        }
        let (fill_paint, stroke_paint) = (self.pending_fill.take().and_then(Result::ok), self.pending_stroke.take().and_then(Result::ok));
        let missing = self.symbol.as_mut().map_or((false, false), |h| (std::mem::take(&mut h.missing_fill), std::mem::take(&mut h.missing_stroke)));
        self.end_path_quietly();
        if path.elements().is_empty() {
            return;
        }
        if (missing.0 && fill) || (missing.1 && stroke) {
            self.left_out_of_symbol();
        }
        // A pattern that isn't read leaves its fill or stroke out of the type path.
        let unread_fill = fill && self.pending_unread_fill && fill_paint.is_none();
        let unread_stroke = stroke && self.pending_unread_stroke && stroke_paint.is_none();
        let unread = unread_fill || unread_stroke;
        self.gs.used_by_art();
        let gs = self.gs.clone();
        let mut items = vec![];
        if fill && !unread_fill {
            items.push(AppearanceItem::Fill(FillLayer { overprint: gs.overprint_fill, ..FillLayer::new(fill_paint.unwrap_or(gs.fill.clone())) }));
        }
        if stroke && !unread_stroke {
            items.push(AppearanceItem::Stroke(self.stroke_layer(stroke_paint.unwrap_or(gs.stroke.clone()), &gs)));
        }
        if let Some(p) = self.text.as_mut().filter(|t| !t.past_limit).and_then(|t| t.paths.last_mut())
            && p.path.is_none()
            && !path.elements().is_empty()
        {
            p.path = Some((path, kinds));
            p.paint = (!items.is_empty()).then(|| vectorcraft_doc::Appearance { items, ..Default::default() });
            (p.transparency, p.knockout_shape, p.set_in) = ((gs.opacity, gs.blend), gs.knockout_shape, gs.set_in);
            p.unread_paint = unread;
            p.stroked = stroke;
        }
    }

    /// Add the current stroke to the text path's saved appearance after a gradient fill
    /// (`1 BB` or `2 BB`), keeping its fill and any stroke already present. Close the saved path's
    /// last subpath first when `close_path` is true (`2 BB`); preserve its closure for `1 BB`. A
    /// stroke whose pattern isn't read is left out, and the text path is marked as having unread paint.
    pub(super) fn stroke_text_path(&mut self, close_path: bool) {
        let gs = self.gs.clone();
        let stroke = self.stroke_layer(gs.stroke.clone(), &gs);
        let unread = self.pending_unread_stroke;
        // The path was painted (with paint that was read, or a fill whose pattern was left out)
        // without a stroke, read or left out.
        if let Some(p) = self.text.as_mut().filter(|t| !t.past_limit).and_then(|t| t.paths.last_mut())
            && p.path.is_some()
            && (p.paint.is_some() || p.unread_paint)
            && !p.stroked
        {
            self.gs.used_by_art();
            p.stroked = true;
            if close_path && let Some((path, _)) = p.path.as_mut() {
                close(path);
            }
            if unread {
                p.unread_paint = true;
            } else {
                p.paint.get_or_insert_with(Default::default).items.push(AppearanceItem::Stroke(stroke));
            }
        }
    }

    /// `TP`.
    pub(super) fn end_text_path(&mut self) {
        self.text_path(None);
        if let Some(t) = self.text.as_mut() {
            t.in_path = false;
        }
    }

    /// A character or paragraph attribute. An attribute whose operands are missing, are not
    /// numbers, or are flags other than 0 and 1 stays as it was.
    pub(super) fn text_attr(&mut self, w: &str, vals: &[V]) {
        let st = &mut self.type_state;
        let n0 = nums::<1>(vals).map(|[v]| v);
        match w {
            // `render Tr`: a mode from 0 to 9 (§15.4.5.1).
            "Tr" => {
                if let Some(v) = n0.filter(|v| v.fract() == 0.0 && (0.0..=9.0).contains(v)) {
                    st.render = v as i64;
                }
            }
            "Tf" => {
                // `/name size Tf`, or `/name size ascent descent Tf`.
                let Some(at) = vals.iter().position(|v| matches!(v, V::Name(_))) else { return };
                if let Some(V::Name(name)) = vals.get(at) {
                    let alias = font_alias(name);
                    st.font = Some(alias.to_string());
                    let full = st.fonts.iter().find(|(new, _)| *new == alias).map_or_else(|| FontName::unlisted(name), |(_, old)| old.clone());
                    // A font whose `TZ` gives encoding pairs is re-encoded, which a composite font
                    // can't be; a `TZ` without pairs only names the font.
                    let reencoded = st.paired_fonts.iter().any(|new| *new == alias);
                    // Only a `TZ` with `useDefault` 0 leaves the strings in the font's own encoding:
                    // with 1, as this crate's writer gives fonts that aren't TrueType, they are in `TE`'s.
                    let own_encoding = !reencoded && st.font_encodings.iter().any(|(n, _, te)| *n == alias && !te);
                    let composite = full.composite.as_ref().filter(|_| !reencoded);
                    let (name, cut, cmap, multibyte) = match composite {
                        Some((base, cmap, cut)) => (base.as_str(), *cut, st.cmap_codes(cmap), None),
                        None => (full.name.as_str(), full.full_cut, None, full.chinese.filter(|_| own_encoding)),
                    };
                    st.near_cmap = composite.is_some_and(|(_, cmap, _)| predefined_cmap::read_by_near(cmap));
                    st.unread_cmap = composite.filter(|_| cmap.is_none()).map(|(_, cmap, _)| cmap.clone());
                    st.font_name_cut = cut;
                    st.cmap = cmap;
                    st.multibyte = multibyte;
                    // The installed face of that PostScript name, as type from a text document
                    // takes it; else the name split into a family and style.
                    // Without one, a family and style that are another installed font's keep the name.
                    let (family, style, version, postscript) = super::super::super::text::document_font_kept(name, None, None);
                    st.style.font_family = family;
                    st.style.font_style = style;
                    st.style.font_version = version;
                    st.style.font_postscript = postscript;
                }
                if let Some(size) = vals.get(at + 1).and_then(V::num).filter(|s| s.is_finite() && *s > 0.0) {
                    st.style.size = size.min(MAX_SIZE);
                }
            }
            "Ts" => {
                if let Some(v) = n0 {
                    st.style.baseline_shift = v.clamp(-MAX_SIZE, MAX_SIZE);
                }
            }
            "Tz" => {
                // `parallelScale perpendicularScale Tz`; before version 7, `scale Tz`.
                let scale = |v: f64| v.clamp(1.0, 10_000.0);
                let scales = match vals.len() {
                    2 => nums::<2>(vals),
                    1 => n0.map(|h| [h, 100.0]),
                    _ => None,
                };
                if let Some([h, v]) = scales {
                    (st.style.h_scale, st.style.v_scale) = (scale(h), scale(v));
                }
            }
            "Tt" => {
                if let Some(v) = n0 {
                    st.style.tracking = v.clamp(-10_000.0, 10_000.0);
                }
            }
            "TA" => {
                if let Some(auto) = n0.and_then(flag) {
                    st.style.kerning = if auto { None } else { Some(0.0) };
                }
            }
            "Tl" => {
                // `leading paragraphLeading Tl`; before version 7, `leading Tl`.
                let leading = match vals.len() {
                    2 => nums::<2>(vals),
                    1 => n0.map(|l| [l, 0.0]),
                    _ => None,
                };
                if let Some([l, before]) = leading {
                    let l = l.clamp(0.0, MAX_SIZE);
                    // The automatic leading, 120% of the size, stays automatic.
                    st.style.leading = if (l - st.style.size * 1.2).abs() < 1e-3 { None } else { Some(l) };
                    st.para.space_before = before.clamp(-MAX_SIZE, MAX_SIZE);
                }
            }
            "Ta" => {
                let justify = match n0 {
                    Some(0.0) => Some(Justify::Left),
                    Some(1.0) => Some(Justify::Center),
                    Some(2.0) => Some(Justify::Right),
                    Some(3.0) => Some(Justify::JustifyLeft),
                    Some(4.0) => Some(Justify::JustifyAll),
                    _ => None,
                };
                if let Some(j) = justify {
                    st.para.justify = j;
                }
            }
            "Ti" => {
                if let Some(i) = nums::<3>(vals) {
                    let [first, left, right] = i.map(|v| v.clamp(-MAX_SIZE, MAX_SIZE));
                    (st.para.first_line_indent, st.para.left_indent, st.para.right_indent) = (first, left, right);
                }
            }
            // `min opt max TC` (letter spacing) and `min opt max TW` (word spacing), in percent of
            // a space's width, as the paragraph's Justification options take them.
            "TC" | "TW" => {
                if let Some(v) = nums::<3>(vals) {
                    let j = &mut st.para.justification;
                    if w == "TC" {
                        j.letter_spacing = v;
                    } else {
                        j.word_spacing = v;
                    }
                    j.keep_in_range();
                }
            }
            // `hangingQuotes Tq`.
            "Tq" => {
                if let Some(on) = n0.and_then(flag) {
                    st.para.roman_hanging = on;
                }
            }
            // `bindrepeat Tg` (§15.3.4): 1 and 3 turn binding punctuation on, and 0 and 2 turn it
            // off; 2 and 3 turn the repeat character on, and 0 and 1 turn it off. VectorCraft's own
            // mapping opens binding punctuation as Burasagari's Force setting when on and as no
            // Burasagari when off, and the repeat character as Kurikaeshi Moji Shori.
            "Tg" => {
                let (binding, repeat) = match n0 {
                    Some(0.0) => (false, false),
                    Some(1.0) => (true, false),
                    Some(2.0) => (false, true),
                    Some(3.0) => (true, true),
                    _ => return,
                };
                st.para.burasagari = if binding { Burasagari::Forced } else { Burasagari::None };
                st.para.kurikaeshi_moji_shori = repeat;
            }
            // `hyphenate limitHyphLines minLeadHyphen minTailHyphen maxHyphLines Th`, kept to the
            // ranges `text.setFormat` takes.
            "Th" => {
                let Some([on, limit, lead, tail, max]) = nums::<5>(vals) else { return };
                let (Some(on), Some(limit)) = (flag(on), flag(limit)) else { return };
                let letters = |v: f64, lo: f64, hi: f64| v.round().clamp(lo, hi) as u32;
                st.para.hyphenate = on;
                let h = &mut st.para.hyphenation;
                h.after_first = letters(lead, 1.0, 15.0);
                h.before_last = letters(tail, 1.0, 15.0);
                h.hyphen_limit = if limit { letters(max, 0.0, 25.0) } else { 0 };
            }
            // `Tv`: 0 horizontal writing, 1 vertical. The specification (§15.3.4) gives this meaning to
            // `TV`; the files use the two operators the other way round, and so do the procedures that
            // version 8 files define for them.
            "Tv" => {
                if let Some(on) = n0.and_then(flag) {
                    st.set_direction(on);
                }
            }
            // `TV`: in vertical writing, 1 rotates Roman characters 90 degrees clockwise and 0 keeps
            // them upright.
            "TV" => {
                if let Some(on) = n0.and_then(flag) {
                    st.upright_roman = Some(!on);
                }
            }
            // `kumi Ty`: 1 begins a Kumi block and 0 ends it.
            "Ty" => {
                if let Some(on) = n0.and_then(flag) {
                    st.style.tate_chu_yoko = on;
                }
            }
            // `kumi TY`: as `Ty`, for a block that does not appear in the set text.
            "TY" => {
                if let Some(on) = n0.and_then(flag) {
                    st.kumi_recorded = on;
                }
            }
            // A tab definition (§22.6): `numDots numTabs Xb` begins it, each
            // `leader decimal tabType tabPosition Xe` describes one tab stop, and `XB` ends it. The
            // stops it describes replace the paragraph's tab stops, sorted by position, one stop at
            // each position; a definition with none (or whose descriptions were all skipped) leaves
            // the default stops. The dot-leader distance, the count and the two reserved operands are
            // not read. A description whose type is not 1 to 4 (left, center, right, decimal) or
            // whose position is not a number from 0 to [`MAX_TAB_POSITION`] is skipped, and so is one
            // outside a tab definition or past the first [`MAX_TABS`] of one, which type and paragraphs set
            // with that definition have a warning for. A text object's `To` ends a definition that an earlier
            // object left open.
            "Xb" => (st.tabs, st.tabs_past_limit) = (Some(vec![]), false),
            "Xe" => {
                let Some(tabs) = st.tabs.as_mut() else { return };
                let Some([kind, position]) = nums::<2>(vals) else { return };
                let align = match kind {
                    1.0 => TabAlign::Left,
                    2.0 => TabAlign::Center,
                    3.0 => TabAlign::Right,
                    4.0 => TabAlign::Decimal,
                    _ => return,
                };
                if !(0.0..=MAX_TAB_POSITION).contains(&position) {
                    return;
                }
                if tabs.len() >= MAX_TABS {
                    st.tabs_past_limit = true;
                } else {
                    tabs.push(TabStop { position, align, leader: String::new(), align_on: '.' });
                }
            }
            "XB" => {
                if let Some(mut tabs) = st.tabs.take() {
                    tabs.sort_by(|a, b| a.position.total_cmp(&b.position));
                    tabs.dedup_by(|a, b| (a.position - b.position).abs() < 1e-6);
                    st.para.tabs = tabs;
                    st.tabs_cut = st.tabs_past_limit;
                    st.tabs_version = st.tabs_version.wrapping_add(1);
                }
            }
            // `languageID XL` (§22.6), the hyphenation language: 0 U.S. English (the default
            // language, none), then U.K. English, French, German, Spanish, Dutch, Italian, Swedish,
            // Norwegian, Finnish, Danish and Hungarian, as the Character panel's language tags.
            "XL" => match n0 {
                Some(0.0) => st.style.language = None,
                Some(id) if id.fract() == 0.0 && (1.0..=11.0).contains(&id) => {
                    st.style.language = HYPHENATION_LANGUAGES.get(id as usize - 1).map(|t| t.to_string());
                }
                _ => {}
            },
            // `linebreak TG` and `prop cjkLayout cjkRoman cjkCjk Xu` (`Tu` the same, §22.6). Either
            // one is set only when its operands are numbers.
            "TG" => st.line_breaking |= n0.is_some(),
            "Xu" | "Tu" => st.japanese_layout = layout_rules_on(vals).unwrap_or(st.japanese_layout),
            _ => {}
        }
    }

    /// `(…) Tx` (`Tj`, overflow `TX`): characters in the current style and paint.
    pub(super) fn text_body(&mut self, w: &str, vals: &[V]) {
        let Some(bytes) = vals.iter().rev().find_map(|v| if let V::Str(s) = v { Some(s.clone()) } else { None }) else { return };
        let Some(t) = self.text.as_mut() else { return };
        // Control codes are the same characters in the stand-in.
        t.near_cmap |= self.type_state.near_cmap && bytes.iter().any(|b| !b.is_ascii_control());
        t.unread_name |= self.type_state.unread_cmap.is_none() && self.type_state.has_unread_name(&bytes);
        let decoded = match &self.type_state.unread_cmap {
            Some(cmap) => {
                let (text, left_out) = predefined_cmap::unread_text(cmap, &bytes);
                // Render mode 3 paints nothing and doesn't make the text object a mask.
                t.unread_cmap |= left_out && self.type_state.render != 3;
                t.left_out |= left_out;
                t.clips |= left_out && (4..=7).contains(&self.type_state.render);
                text
            }
            None => self.type_state.decode(&bytes),
        };
        self.add_chars(w == "TX", decoded);
    }

    /// `autoKern kernValue Tk` (`TK` in overflow text): the space between the character before it
    /// and the character after it. With `autoKern` 0 the pair takes `kernValue` in 1/1000 em as
    /// manual kerning, kept to the range `text.setRangeStyle` takes; with 1 the pair takes the
    /// automatic kerning. The value is the kerning after the character before it; at the start of
    /// a line it is the space before the character after it. Operands that are missing, are not
    /// numbers, or a flag other than 0 and 1 leave the type as it was, and so does a `Tk` outside a
    /// text object.
    pub(super) fn text_kern(&mut self, vals: &[V]) {
        let Some([auto, value]) = nums::<2>(vals) else { return };
        let Some(auto) = flag(auto) else { return };
        let Some(t) = self.text.as_mut() else { return };
        let kerning = (!auto).then(|| value.clamp(KERNING_RANGE.0, KERNING_RANGE.1));
        let line_start = t.pending_break.is_some() || !set_last_kerning(&mut t.runs, kerning, &mut self.type_state.totals, &mut t.styles_left_out);
        if line_start {
            t.kern_before = kerning;
        }
    }

    /// `T+` (a discretionary hyphen that doesn't print) or `T-` (`printed`: the character before it
    /// is a discretionary hyphen that prints, §15.4.10.1): a soft hyphen, which shows as a hyphen
    /// only where a line breaks at it. A printed hyphen character (`-` or U+2010) before `T-`
    /// becomes the soft hyphen; else one is added.
    pub(super) fn discretionary_hyphen(&mut self, printed: bool) {
        let Some(t) = self.text.as_mut() else { return };
        if printed
            && t.pending_break.is_none()
            && let Some(last) = t.runs.last_mut()
            && last.inline.is_none()
            && last.text.ends_with(PRINTED_HYPHENS)
        {
            last.text.pop();
            last.text.push(SOFT_HYPHEN);
            // The character no longer shows, so the type doesn't take its transparency.
            let (painted, changes, look, set_in) = t.before_hyphen;
            (t.painted, t.transparency_changes) = (painted, changes);
            if painted {
                t.set_look(look, set_in);
            }
            return;
        }
        self.add_chars(false, SOFT_HYPHEN.to_string());
    }

    /// Characters in the current style and paint (`overflow`: read by `TX`).
    fn add_chars(&mut self, overflow: bool, decoded: String) {
        self.note_cut_type(overflow, &decoded);
        let st = &mut self.type_state;
        let Some(t) = self.text.as_mut() else { return };
        if decoded.is_empty() {
            return;
        }
        // Overflow text ending the story with a paragraph break (`(\r) TX`) adds no paragraph.
        if overflow && decoded == "\n" {
            if t.pending_break.is_none() {
                let para = (!t.para_taken).then(|| (st.para.clone(), st.tabs_version, st.tabs_cut));
                t.pending_break = Some(PendingBreak { vertical: st.vertical, japanese_layout: st.japanese_layout, para });
            }
            return;
        }
        // As many characters as the file's allowance has left, after the break read before them.
        let breaks = t.waiting_breaks();
        let room = MAX_CHARS.saturating_sub(st.chars + breaks);
        if room == 0 {
            return;
        }
        let decoded: String = decoded.chars().take(room).collect();
        st.chars += breaks + decoded.chars().count();
        t.uses_cut_font_name |= st.font_name_cut;
        t.tabs_left_out |= st.tabs_cut;
        // A break read before these characters keeps the direction, layout rules and paragraph
        // attributes it was read with, and is the story's first character when nothing came before it.
        let brk = t.pending_break.take();
        if let Some(b) = &brk {
            t.add_direction(b.vertical, 1);
            t.japanese_layout |= b.japanese_layout;
        }
        t.add_direction(st.vertical, decoded.chars().count());
        self.gs.used_by_art();
        let gs = &self.gs;
        let mut style = st.style.clone();
        style.tate_chu_yoko |= st.kumi_recorded && !st.vertical;
        style.standard_vertical_roman = st.upright_roman.unwrap_or(!st.own_file);
        // Characters in modes 4 to 7 make the whole text object the mask, not each run (§5.7); 7
        // paints nothing, nor does 3 (invisible).
        t.clips |= (4..=7).contains(&st.render);
        t.japanese_layout |= st.japanese_layout;
        t.rotation_set |= st.upright_roman.is_some();
        let (fill, stroke) = match st.render {
            0 | 4 => (true, false),
            1 | 5 => (false, true),
            2 | 6 => (true, true),
            _ => (false, false),
        };
        let painted = |text: &str| (fill || stroke) && text.chars().any(shows);
        if let Some(before) = decoded.strip_suffix(PRINTED_HYPHENS) {
            if !before.is_empty() {
                t.take_transparency(gs, painted(before));
            }
            t.before_hyphen = (t.painted, t.transparency_changes, t.look(), t.gs.set_in);
        }
        t.take_transparency(gs, painted(&decoded));
        // A pattern that isn't read leaves its fill or stroke black: the state still has the paint
        // set before it. A gray black (`0 g`) is black ink alone in a CMYK file; which model the
        // file has isn't settled until its end.
        let (unread_fill, unread_stroke) = (fill && self.pending_unread_fill, stroke && self.pending_unread_stroke);
        t.unread_paint |= (unread_fill || unread_stroke) && decoded.chars().any(|c| !c.is_whitespace());
        let paint = |painted: bool, unread: bool, set: &Paint| match (painted, unread) {
            (false, _) => Paint::None,
            (true, true) => Paint::solid(Color::gray(1.0)),
            (true, false) => set.clone(),
        };
        style.fill = paint(fill, unread_fill, &gs.fill);
        style.stroke = paint(stroke, unread_stroke, &gs.stroke);
        style.stroke_width = if stroke { gs.line_width() } else { 0.0 };
        (style.stroke_cap, style.stroke_join, style.stroke_miter_limit, style.stroke_dash) = (gs.cap, gs.join, gs.miter, gs.dash.clone());
        style.keep_stroke_in_range();
        (style.overprint_fill, style.overprint_stroke) = (gs.overprint_fill, gs.overprint_stroke);
        let mut text = String::new();
        if let Some(brk) = brk {
            if let Some((mut para, tabs_version, tabs_cut)) = brk.para {
                t.begin_para(&mut para, tabs_version, tabs_cut);
            }
            text.push('\n');
            t.para_taken = false;
        }
        // Where the characters start in `text`, after a break read before them.
        let at = text.len();
        for c in decoded.chars() {
            if c != '\n' && !t.para_taken {
                t.begin_para(&mut st.para, st.tabs_version, st.tabs_cut);
                t.para_taken = true;
            }
            text.push(c);
            if c == '\n' {
                if !t.para_taken {
                    t.begin_para(&mut st.para, st.tabs_version, st.tabs_cut);
                }
                t.para_taken = false;
            }
        }
        // Kerning read at the start of the line is the space before its first character; a
        // paragraph break there leaves no character for it.
        let first = predefined_cmap::with_selectors(&decoded).next().filter(|&(c, _)| c != '\n');
        if let (Some(k), Some((c, selector))) = (t.kern_before.take(), first) {
            let end = at + c.len_utf8() + selector.map_or(0, char::len_utf8);
            let (rest, after) = (text.split_off(end), CharStyle { kerning_before: k, ..style.clone() });
            let own = text.split_off(at);
            add_run(&mut t.runs, text, style.clone(), &mut st.totals, &mut t.styles_left_out);
            add_run(&mut t.runs, own, after, &mut st.totals, &mut t.styles_left_out);
            add_run(&mut t.runs, rest, style, &mut st.totals, &mut t.styles_left_out);
            return;
        }
        add_run(&mut t.runs, text, style, &mut st.totals, &mut t.styles_left_out);
    }

    /// A text object just added has a fill or stroke whose pattern isn't read, on its frame or path
    /// or on its characters: `warning` says how it opens where it shows. The type is kept rather than
    /// replaced by page art, which would match only its frame or path and drop the characters.
    /// `on_hidden_line`: it is on `%_` lines; `hidden_object`: its own state hides it, whatever an
    /// `Xw` inside the text object set for the art after it.
    fn unread_type_paint(&mut self, on_hidden_line: bool, hidden_object: bool, warning: &str) {
        // In a pattern tile or an opacity mask, the art is incomplete as it is for a path.
        if self.pattern.is_some() {
            self.unsupported.insert("pattern fills".into());
        } else if (on_hidden_line && !self.in_mask()) || hidden_object || !self.containers_show() {
            self.hidden_unread.insert("pattern fills".into());
        } else if !self.defer_to_mask("pattern fills") {
            // A symbol's art without a pattern it has in the file is not a complete definition.
            self.left_out_of_symbol();
            self.warn(warning);
        }
    }

    /// Does the text object `t` come in? One without characters does only when its frame or path is painted, and
    /// gets an empty run in the current style. One left out whose characters were a mask clips nothing, with a
    /// warning.
    fn keeps_text(&mut self, t: &mut LegacyText) -> bool {
        if !t.runs.is_empty() {
            return true;
        }
        if !t.paints_frame() {
            if t.unread_mask() {
                self.note_unclipped(true, t.is_area());
            }
            return false;
        }
        let style = self.type_state.style.clone();
        t.runs.push(TextRun::new("", self.type_state.totals.kept(style, None, &mut t.styles_left_out)));
        true
    }

    /// Type used as a mask doesn't clip, as some of its characters were left out (`unread`) or for one of the
    /// reasons of [`Self::type_unclipped`]. As a multi-layer mask it masks nothing. `area`: it is area type.
    fn note_unclipped(&mut self, unread: bool, area: bool) {
        self.note_unclipped_multi_mask(area);
        if unread {
            self.skipped += 1;
            self.warn_once_shown(UNREAD_MASK_NOT_CLIPPED);
        } else {
            self.type_unclipped();
        }
    }

    /// `TO`: the text object ends. Area type with several linked areas becomes one frame for each
    /// area, threaded in file order: the first frame holds the story, and the flow from area to
    /// area (final-form, §15.1) is laid out again. The frames are added last to first, so the
    /// object's dictionary that follows names the first one ([`Reader::each_linked_frame`]).
    /// Point type is read at its first text path; area type and type on a path at the first one
    /// that has a frame or path (else at the first one, as point type). Patterns that aren't read,
    /// on a frame or path or on characters, are reported by [`Self::unread_type_paint`]. Every frame
    /// has the text object's opacity, blending mode and knockout shape
    /// ([`LegacyText::take_transparency`]), which its own fill and stroke show with too
    /// ([`LegacyText::keep_frame_transparency`]).
    pub(super) fn end_text(&mut self, hidden: bool) -> Result<(), String> {
        let Some(mut t) = self.text.take() else { return Ok(()) };
        // A copy on `%_` lines is not the type the document shows, but the art of an enabled opacity mask on them shapes
        // what shows, and a pattern's art is written on them.
        let shows = !(t.hidden || hidden) || self.in_mask() || self.pattern.is_some();
        if t.unread_cmap && shows {
            self.warn_once_shown(super::super::super::text::UNREAD_CMAP);
        }
        if t.cut && shows {
            self.warn_once_shown(TYPE_CUT);
        }
        if !self.keeps_text(&mut t) {
            return Ok(());
        }
        let frame_differs = t.keep_frame_transparency();
        let to_doc = self.space();
        let chars: usize = t.runs.iter().map(|r| r.text.chars().count()).sum();
        let most = (MAX_THREAD_WORK / chars.max(1)).max(1);
        let all_areas = t.paths.iter().filter(|p| p.path.is_some()).count();
        let areas: Vec<&TextPath> = t.paths.iter().filter(|p| p.path.is_some()).take(most).collect();
        let picked: Vec<(i64, Option<&TextPath>)> = match t.kind {
            1 if areas.len() > 1 => areas.into_iter().map(|p| (1, Some(p))).collect(),
            0 => vec![(0, t.paths.first())],
            kind => vec![(kind, areas.first().copied().or(t.paths.first()))],
        };
        // Each frame or path keeps the fill and stroke it was painted with.
        let placed: Vec<(Affine, TextKind, Option<vectorcraft_doc::Appearance>, bool)> = picked
            .into_iter()
            .map(|(kind, p)| {
                let (m, kind) = placed(kind, p);
                (m, kind, p.and_then(|p| p.paint.clone()), p.is_some_and(|p| p.unread_paint))
            })
            .collect();
        let areas_left_out = t.kind == 1 && (t.past_limit || all_areas > placed.len());
        let (vertical, direction_left_out) = settle_direction(&mut t.runs, &t.directions, &mut self.type_state.totals);
        // Horizontal type set before the file's first `TV` has no mark for upright Roman characters.
        if !vertical && !t.rotation_set {
            for run in &mut t.runs {
                run.style.standard_vertical_roman = false;
            }
        }
        if shows {
            let line_breaking = self.type_state.line_breaking
                && t.runs.iter().any(|run| (t.clips || run_paints(run)) && run.text.chars().any(vectorcraft_text::is_east_asian_character));
            let notes = [
                (areas_left_out, LINKED_AREAS_LEFT_OUT),
                (direction_left_out, DIRECTION_CHANGE_LEFT_OUT),
                (line_breaking, LINE_BREAKING_LEFT_OUT),
                (t.japanese_layout, JAPANESE_LAYOUT_LEFT_OUT),
                (t.transparency_changes, TRANSPARENCY_CHANGE_LEFT_OUT),
                (frame_differs, FRAME_TRANSPARENCY),
                (t.unread_name, UNREAD_NAMES),
            ];
            for (_, note) in notes.into_iter().filter(|(applies, _)| *applies) {
                self.warn_once_shown(note);
            }
            if t.near_cmap {
                self.warn_once_shown(super::super::super::text::NEAR_CMAP);
            }
        }
        // A story that ends with a paragraph break has an empty last paragraph, which no character
        // started: it takes the attributes in force at the overflow break that ends it, else here.
        if !t.para_taken {
            match t.pending_break.take().and_then(|b| b.para) {
                Some((mut para, tabs_version, tabs_cut)) => t.begin_para(&mut para, tabs_version, tabs_cut),
                None => t.begin_para(&mut self.type_state.para, self.type_state.tabs_version, self.type_state.tabs_cut),
            }
        }
        let mut paras = std::mem::take(&mut t.paras);
        if paras.is_empty() {
            paras.push(ParaRun { style: self.type_state.para.clone(), count: 1, tabs_version: 0 });
        }
        let last_para = paras.last().map(|r| r.style.clone()).unwrap_or_default();
        // The frames after the first are in the style of the story's last run.
        let last_style = t.runs.last().filter(|_| placed.len() > 1).map(|r| r.style.clone()).unwrap_or_default();
        let mut story = Some((std::mem::take(&mut t.runs), paras));
        // The tab stops copied into the paragraphs and frames.
        let mut copied = 0;
        let mut nodes = Vec::with_capacity(placed.len());
        for (m, kind, paint, unread) in placed {
            let mut obj = TextObject::point(kurbo::Point::ZERO, "", CharStyle::default());
            // Point type has no type path to paint.
            obj.type_path_paint = paint.filter(|_| !matches!(kind, TextKind::Point)).map(Box::new);
            obj.kind = kind;
            obj.cap_height_lines = matches!(obj.kind, TextKind::Area { .. });
            obj.area.first_baseline_measure = t.baseline_measure;
            obj.vertical = vertical;
            obj.xf = to_doc * m * FLIP;
            match story.take() {
                Some((runs, paras)) => {
                    obj.runs = runs;
                    // Paragraphs that all have the same attributes share one copy of them.
                    match <[ParaRun; 1]>::try_from(paras) {
                        Ok([one]) => obj.set_all_paras(one.style),
                        Err(paras) => obj.set_paragraph_styles(each_paragraph(paras, &mut copied, &mut t.tabs_left_out)),
                    }
                }
                None => {
                    let style = self.type_state.totals.kept(last_style.clone(), None, &mut t.styles_left_out);
                    obj.runs = vec![TextRun::new("", style)];
                    obj.set_all_paras(within_tabs(&last_para, &mut copied, &mut t.tabs_left_out));
                }
            }
            // The story of linked areas is all in the first frame, which places its patterns.
            super::ops::place_character_patterns(&mut obj.runs, obj.xf.inverse());
            self.type_in_layer |= matches!(obj.kind, TextKind::Area { .. });
            let mut node = self.new_node(NodeKind::Text(Box::new(obj)), &t.gs);
            node.opacity = t.gs.opacity;
            node.blend = t.gs.blend;
            node.knockout_shape = t.gs.knockout_shape;
            nodes.push((node, unread));
        }
        let notes = [(t.tabs_left_out, TABS_LEFT_OUT), (t.styles_left_out, STYLES_LEFT_OUT), (t.uses_cut_font_name, FONT_NAMES_CUT)];
        for (_, note) in notes.into_iter().filter(|(applies, _)| *applies && shows) {
            self.warn_once_shown(note);
        }
        let frames: Vec<NodeId> = nodes.iter().map(|(n, _)| n.id).collect();
        self.no_linked_type_in_tile(frames.len() > 1 || areas_left_out);
        // Type used as a mask clips the objects of its clipping group, as a `W` path does. The frames
        // of linked areas are one mask: they become one clipping path when the container around them
        // closes ([`Reader::group_linked_type`]). The art of opacity masks, symbols and patterns is
        // outside the layers, where the story isn't laid out through its frames: they don't clip there.
        // Type masks can move out of visible wraparound text when it ends ([`Reader::end_wraparound`]).
        // Type in a compound path, or in groups in one, is one clipping path with its paths when the
        // compound path ends ([`Reader::type_shape`]), where the frames of linked areas are one part. The
        // frames up to the clipping group or opacity mask's art are checked, a group in either included.
        let mut around = self.frames.iter().rev().take_while(|f| !matches!(f.kind, Kind::Clip | Kind::Mask | Kind::Layer(_)));
        let in_compound = around.any(|f| matches!(f.kind, Kind::Compound));
        let one_clip = frames.len() == 1 || !(self.in_mask() || self.symbol.is_some() || self.pattern.is_some());
        // Right in the art of a symbol or a pattern, outside its groups, type clips only as a mask over several layers.
        let has_place = self.defines_multi_mask() || !self.right_in_definition();
        let can_clip = one_clip && !areas_left_out && has_place && (!in_compound || self.in_plain_compound());
        let clips = t.clips && !t.unread_mask() && can_clip;
        if t.clips && !clips {
            self.note_unclipped(t.unread_mask(), t.is_area());
        }
        if clips && let [first, _, ..] = frames.as_slice() {
            self.linked_clips.extend(frames.iter().map(|id| (*id, *first)));
        }
        if clips && let [only] = frames.as_slice() {
            self.note_carried_look(*only, t.gs.set_in);
        }
        // Type alone in a clipping group in a compound path is one of its parts too ([`Reader::is_type_part`]), and type that
        // doesn't clip goes beside the paths ([`Reader::beside_type`]).
        let mut outer = self.frames.iter().rev().take_while(|f| !matches!(f.kind, Kind::Mask | Kind::Layer(_)));
        if outer.any(|f| matches!(f.kind, Kind::Compound)) {
            self.type_looks.extend(nodes.iter().map(|(n, _)| (n.id, look_of(n))));
        }
        for (node, unread) in nodes.into_iter().rev() {
            if clips && let Some(f) = self.frames.last_mut() {
                f.clips.push(f.children.len());
            }
            self.add(node, t.hidden || hidden)?;
            if unread {
                self.skip_if(!t.gs.hidden);
                self.miss_pattern(t.hidden || hidden);
                self.unread_type_paint(t.hidden || hidden, t.gs.hidden, TYPE_PATH_PATTERN_LEFT_OUT);
            }
        }
        if t.unread_paint {
            self.skip_if(!t.gs.hidden);
            self.miss_pattern(t.hidden || hidden);
            self.unread_type_paint(t.hidden || hidden, t.gs.hidden, TYPE_PATTERN_BLACK);
        }
        if frames.len() > 1 {
            self.doc.text_threads.push(frames);
        }
        Ok(())
    }

    /// Mark a pattern's tile as not read when a text object just read in it has `linked` areas: their
    /// frames would be threaded, and type in a tile has no threads.
    fn no_linked_type_in_tile(&mut self, linked: bool) {
        if linked && self.pattern.is_some() {
            self.unreadable("type in a pattern", false);
        }
    }

    /// Note that the characters `decoded` of the text object being read are more than the file may still have
    /// ([`MAX_CHARS`]), after the break that waits for them. A pattern's tile is then not read, as it would repeat a part of
    /// its type. A paragraph break alone in `overflow` text ends the story and isn't one of its characters.
    fn note_cut_type(&mut self, overflow: bool, decoded: &str) {
        let Some(t) = self.text.as_mut() else { return };
        let room = MAX_CHARS.saturating_sub(self.type_state.chars + t.waiting_breaks());
        let ends_story = overflow && decoded == "\n";
        if ends_story || decoded.chars().count() <= room {
            return;
        }
        if self.pattern.is_some() {
            self.unreadable("type in a pattern", false);
        } else {
            t.cut = true;
            t.left_out = true;
            t.clips |= (4..=7).contains(&self.type_state.render);
        }
    }

    /// The frames after the first of the threaded text object just read, whose first frame is the last
    /// object ([`Reader::end_text`]); none after any other object. The object's own dictionary can hold
    /// threads too, in its opacity mask's art, so its thread isn't always the last one read. Threads
    /// are read in the order of their first frames' ids.
    pub(super) fn other_linked_frames(&self) -> &[NodeId] {
        let last = self.frames.last().filter(|_| self.after_object).and_then(|fr| fr.children.last());
        let threads = &self.doc.text_threads;
        last.and_then(|n| threads.binary_search_by_key(&Some(n.id), |t| t.first().copied()).ok())
            .and_then(|k| threads.get(k)?.split_first())
            .map_or(&[], |(_, rest)| rest)
    }

    /// Call `f` on the other frames of the threaded text object just read
    /// ([`Reader::other_linked_frames`]): the opacity mask and text wrap of the object's dictionary
    /// apply to every frame.
    pub(super) fn each_linked_frame(&mut self, mut f: impl FnMut(&mut Node)) {
        let rest: HashSet<NodeId> = self.other_linked_frames().iter().copied().collect();
        let Some(fr) = self.frames.last_mut() else { return };
        for n in fr.children.iter_mut().rev().skip(1).take(rest.len()).filter(|n| rest.contains(&n.id)) {
            f(n);
        }
    }
}

/// Does type `n` paint its characters, or its frame?
pub(super) fn is_painted(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    t.type_path_paint.is_some() || t.runs.iter().any(run_paints)
}

fn run_paints(run: &TextRun) -> bool {
    !(run.style.fill.is_none() && run.style.stroke.is_none())
}

/// A text object of type `kind` on text path `p` (none: at the origin): the matrix from text space
/// (y up) to art space, and the kind of type with its frame or path in text space (y down).
fn placed(kind: i64, p: Option<&TextPath>) -> (Affine, TextKind) {
    let m = p.and_then(|p| p.matrix).unwrap_or(Affine::IDENTITY);
    // Art space → text space (y down).
    let to_text = FLIP * m.inverse();
    let kind = match (kind, p.and_then(|p| p.path.as_ref().map(|path| (path, p.start)))) {
        (1, Some(((path, kinds), _))) => TextKind::Area { frame: path_data(&(to_text * path.clone()), kinds) },
        (2, Some(((path, kinds), start))) => {
            TextKind::OnPath { path: path_data(&(to_text * path.clone()), kinds), start: start_fraction(path, start), end: None }
        }
        _ => TextKind::Point,
    };
    (m, kind)
}

/// Where type on `path` starts (`index.fraction`: a segment and how far along it, §15.5.2), as a
/// fraction of its length.
fn start_fraction(path: &BezPath, start: f64) -> f64 {
    const ACCURACY: f64 = 1e-3;
    let segments: Vec<kurbo::PathSeg> = path.segments().collect();
    let lengths: Vec<f64> = segments.iter().map(|s| s.arclen(ACCURACY)).collect();
    let total: f64 = lengths.iter().sum();
    if !(total.is_finite() && total > 0.0 && start.is_finite()) {
        return 0.0;
    }
    let index = start.floor().max(0.0) as usize;
    let Some(seg) = segments.get(index) else { return 1.0 };
    let before: f64 = lengths.iter().take(index).sum();
    let along = seg.subsegment(0.0..(start - start.floor()).clamp(0.0, 1.0)).arclen(ACCURACY);
    ((before + along) / total).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::Dash;

    use super::*;

    /// The characters of a text object's runs, each with whether it is marked Tate-chu-yoko.
    type Marks = Vec<(String, bool)>;

    /// Settle the direction of a text object in `style` with the characters `parts`, each set with
    /// `Tv` its flag: its runs, and what [`settle_direction`] gives.
    fn settled(parts: &[(&str, bool)], style: &CharStyle, totals: &mut TypeTotals) -> (Marks, (bool, bool)) {
        let mut t = LegacyText::default();
        for (text, vertical) in parts {
            push_run(&mut t.runs, text.to_string(), style.clone());
            t.add_direction(*vertical, text.chars().count());
        }
        let direction = settle_direction(&mut t.runs, &t.directions, totals);
        (t.runs.into_iter().map(|r| (r.text, r.style.tate_chu_yoko)).collect(), direction)
    }

    const MIXED: [(&str, bool); 3] = [("A", true), ("1", false), ("B", true)];

    /// The runs of [`MIXED`] with its block marked, and without.
    fn mixed_runs() -> (Marks, Marks) {
        (vec![("A".into(), false), ("1".into(), true), ("B".into(), false)], vec![("A1B".into(), false)])
    }

    /// The reader of a definition has the file's font names and goes on from its count of characters,
    /// with the default attributes. Both come back with what it added, and the file's attributes stay.
    #[test]
    fn a_definition_borrows_the_fonts_and_the_count_of_characters() {
        let mut file = TypeState { chars: 5, render: 1, ..TypeState::default() };
        file.font_names("_A", "Arial");
        let mut lent = file.lend();
        assert_eq!((lent.chars, lent.fonts.len(), lent.render), (5, 1, 0));
        lent.chars = 9;
        lent.font_names("_B", "Courier");
        file.take_back(&mut lent);
        assert_eq!((file.chars, file.fonts.len(), file.render), (9, 2, 1));
    }

    /// A tile whose type has more characters than the file may still have isn't read. The paragraph break that
    /// ends a story as overflow text takes no room.
    #[test]
    fn a_tile_whose_type_would_be_cut_is_not_read() {
        for (left, overflow, text, unread) in [(2, false, "Hi", 0), (1, false, "Hi", 1), (0, true, "\n", 0), (0, true, "H", 1)] {
            let mut reader = Reader::new(b"");
            reader.pattern = Some(super::super::types::PatternHead::default());
            reader.type_state.chars = MAX_CHARS - left;
            reader.begin_text(&[V::Num(0.0)], false);
            reader.add_chars(overflow, text.to_string());
            assert_eq!(reader.unsupported.len(), unread, "{text:?} in room for {left}");
        }
    }

    /// A paragraph break read as overflow text takes room once characters follow it in the story, and those that
    /// have no room after it are left out, with a warning.
    #[test]
    fn a_break_between_characters_counts_toward_the_allowance() {
        for (left, story, warnings) in [(3, "A\nB", vec![]), (2, "A", vec![TYPE_CUT])] {
            let mut reader = Reader::new(b"");
            reader.open(Kind::Group, false).expect("open");
            reader.type_state.chars = MAX_CHARS - left;
            reader.begin_text(&[V::Num(0.0)], false);
            for (overflow, text) in [(false, "A"), (true, "\n"), (false, "B")] {
                reader.add_chars(overflow, text.to_string());
            }
            reader.end_text(false).expect("within the limits");
            let NodeKind::Text(text) = &reader.frames[0].children[0].kind else { panic!("type") };
            assert_eq!(text.plain_text(), story, "{left}");
            assert_eq!(reader.type_state.chars, MAX_CHARS - left + story.len(), "{left}");
            assert_eq!(reader.warnings, warnings, "{left}");
        }
    }

    /// Type used as a mask that is cut at the allowance clips nothing, with a warning, also when none of its
    /// characters have room. The letters that stay aren't the whole mask.
    #[test]
    fn a_mask_cut_at_the_allowance_does_not_clip() {
        let cut = vec![TYPE_CUT, UNREAD_MASK_NOT_CLIPPED];
        for (left, texts, clips, warnings) in [(3, 1, 1, vec![]), (2, 1, 0, cut.clone()), (0, 0, 0, cut)] {
            let mut reader = Reader::new(b"");
            reader.open(Kind::Group, false).expect("open");
            reader.type_state.chars = MAX_CHARS - left;
            reader.type_state.render = 7;
            reader.begin_text(&[V::Num(0.0)], false);
            reader.add_chars(false, "ABC".to_string());
            reader.end_text(false).expect("within the limits");
            let group = &reader.frames[0];
            assert_eq!((group.children.len(), group.clips.len()), (texts, clips), "{left}");
            assert_eq!(reader.warnings, warnings, "{left}");
        }
    }

    /// The most horizontal blocks marked in a file counts those of all its text objects.
    #[test]
    fn the_block_limit_adds_up_over_text_objects() {
        let (marked, unmarked) = mixed_runs();
        let style = CharStyle::default();
        let mut totals = TypeTotals { blocks: MAX_HORIZONTAL_BLOCKS - 2, styles: 0 };
        for left in [1, 0] {
            assert_eq!(settled(&MIXED, &style, &mut totals), (marked.clone(), (true, false)), "{left}");
            assert_eq!(totals.blocks, MAX_HORIZONTAL_BLOCKS - left);
        }
        let full = totals;
        assert_eq!(settled(&MIXED, &style, &mut totals), (unmarked, (true, true)));
        // Horizontal type first: the object stays horizontal.
        let first = settled(&[("1", false), ("A", true)], &style, &mut totals);
        assert_eq!(first, (vec![("1A".to_string(), false)], (false, true)));
        assert_eq!(totals, full);
        // A tab that loses its Kumi mark beside a block counts as one more, and keeps the mark when
        // there is no room for both.
        for (room, marks) in [(2, [("A", false), ("1", true), ("\tB", false)]), (1, [("A1", false), ("\t", true), ("B", false)])] {
            totals.blocks = MAX_HORIZONTAL_BLOCKS - room;
            let kumi = CharStyle { tate_chu_yoko: true, ..style.clone() };
            let mut runs = vec![TextRun::new("A1", style.clone()), TextRun::new("\t", kumi), TextRun::new("B", style.clone())];
            assert_eq!(settle_direction(&mut runs, &[(true, 1), (false, 1), (true, 2)], &mut totals), (true, room == 1));
            assert_eq!(runs.iter().map(|r| (r.text.as_str(), r.style.tate_chu_yoko)).collect::<Vec<_>>(), marks);
        }
    }

    /// The styles copied into the runs of horizontal blocks stop at the file's total, however few
    /// blocks they are.
    #[test]
    fn the_styles_copied_for_blocks_stop_at_a_total() {
        let (marked, unmarked) = mixed_runs();
        let style = CharStyle { font_family: "x".repeat(MAX_FONT_NAME), ..CharStyle::default() };
        let each = style_bytes(&style);
        assert!(each >= MAX_FONT_NAME, "{each}");
        // A block inside a run cuts it twice.
        let mut totals = TypeTotals { blocks: 0, styles: MAX_STYLES - 2 * each };
        assert_eq!(settled(&MIXED, &style, &mut totals), (marked, (true, false)));
        assert_eq!(totals, TypeTotals { blocks: 1, styles: MAX_STYLES });
        assert_eq!(settled(&MIXED, &style, &mut totals), (unmarked.clone(), (true, true)));
        // A block that is a whole run copies nothing.
        let mut runs = vec![TextRun::new("A", style.clone()), TextRun::new("1", CharStyle { size: 9.0, ..style.clone() })];
        assert_eq!(settle_direction(&mut runs, &[(true, 1), (false, 1)], &mut totals), (true, false));
        assert_eq!(runs.iter().map(|r| r.style.tate_chu_yoko).collect::<Vec<_>>(), [false, true]);
        assert_eq!(totals, TypeTotals { blocks: 2, styles: MAX_STYLES });
        // Past the total, a line of horizontal type marked as a Kumi block loses its mark. It joins the
        // run before it, whose style alone stays counted.
        let kumi = CharStyle { tate_chu_yoko: true, ..style.clone() };
        let mut runs = vec![TextRun::new("A1\n", style.clone()), TextRun::new("Phone", kumi)];
        assert_eq!(settle_direction(&mut runs, &[(true, 1), (false, 1), (true, 1), (false, 5)], &mut totals), (true, true));
        assert_eq!(runs.iter().map(|r| (r.text.as_str(), r.style.tate_chu_yoko)).collect::<Vec<_>>(), [("A1\nPhone", false)]);
        assert_eq!(totals, TypeTotals { blocks: 3, styles: MAX_STYLES - each });
        // Default fonts counted past the total don't stop a block that copies nothing.
        let mut totals = TypeTotals { blocks: 0, styles: MAX_STYLES + 1 };
        let mut runs = vec![TextRun::new("A", style.clone()), TextRun::new("1", CharStyle { size: 9.0, ..style.clone() })];
        assert_eq!(settle_direction(&mut runs, &[(true, 1), (false, 1)], &mut totals), (true, false));
        assert_eq!(runs.iter().map(|r| r.style.tate_chu_yoko).collect::<Vec<_>>(), [false, true]);
        assert_eq!(totals, TypeTotals { blocks: 1, styles: MAX_STYLES + 1 });
        // Many blocks with room for half of them: none is marked.
        let many = "1\t".repeat(100);
        let room = TypeTotals::with_styles_left(100 * each);
        let mut totals = room;
        let (runs, direction) = settled(&[("A", true), (&many, false)], &style, &mut totals);
        assert_eq!((runs.len(), direction, totals), (1, (true, true), room));
        // The paints and dashes count as well.
        let plain = style_bytes(&CharStyle::default());
        let stops = vec![GradientStop::new(0.5, Color::BLACK); 100];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let dash = Dash { pattern: vec![1.0; 10], ..Dash::default() };
        for (style, least) in [
            (CharStyle { fill: gradient.clone(), ..CharStyle::default() }, 100 * size_of::<GradientStop>()),
            (CharStyle { stroke: gradient, ..CharStyle::default() }, 100 * size_of::<GradientStop>()),
            (CharStyle { stroke_dash: Some(dash), ..CharStyle::default() }, 10 * size_of::<f64>()),
        ] {
            assert!(style_bytes(&style) >= plain + least, "{least}");
        }
    }

    /// Marking horizontal blocks counts the styles of the runs there are after it: a piece cut from a
    /// run that joins the run before it counts nothing, also when the file's total is reached.
    #[test]
    fn blocks_that_join_a_kumi_block_count_the_runs_that_stay() {
        let style = CharStyle { font_family: "x".repeat(MAX_FONT_NAME), ..CharStyle::default() };
        let kumi = CharStyle { tate_chu_yoko: true, ..style.clone() };
        let other = CharStyle { size: 9.0, ..style.clone() };
        let each = style_bytes(&style);
        let (a, b, block) = (TextRun::new("A", style.clone()), TextRun::new("B", style.clone()), TextRun::new("12", kumi.clone()));
        for (parts, directions, expected) in [
            // The digit after the Kumi block is cut from the run it is in, and joins the block.
            (vec![("A", &style), ("1", &kumi), ("2B", &style)], [(true, 1), (false, 2), (true, 1)], vec![a.clone(), block.clone(), b.clone()]),
            // The digit before it is.
            (vec![("A1", &style), ("2", &kumi), ("B", &style)], [(true, 1), (false, 2), (true, 1)], vec![a.clone(), block, b]),
            // One in another style joins nothing.
            (
                vec![("A", &style), ("1", &kumi), ("2B", &other)],
                [(true, 1), (false, 2), (true, 1)],
                vec![
                    a,
                    TextRun::new("1", kumi.clone()),
                    TextRun::new("2", CharStyle { size: 9.0, ..kumi.clone() }),
                    TextRun::new("B", other.clone()),
                ],
            ),
        ] {
            let read: Vec<TextRun> = parts.iter().map(|(text, style)| TextRun::new(*text, (*style).clone())).collect();
            let after = expected.len() * each;
            // Room for the runs that stay and no more.
            let start = MAX_STYLES - after;
            let (mut runs, mut totals) = (read.clone(), TypeTotals { blocks: 0, styles: start + read.len() * each });
            assert_eq!(settle_direction(&mut runs, &directions, &mut totals), (true, false), "{parts:?}");
            assert_eq!(runs, expected);
            assert_eq!((totals.blocks, totals.styles), (1, start + after), "{parts:?}");
        }
    }

    /// Past the file's total a run keeps the part of its style there is room for: first its font with
    /// plain colors, then the colors alone. What it gives up isn't counted.
    #[test]
    fn a_style_past_the_total_keeps_its_plain_part() {
        let named = |name: &str| Paint::Solid { color: Color::gray(0.25), swatch: Some(name.repeat(100)), tint: 0.5 };
        let style = CharStyle {
            font_family: "x".repeat(MAX_FONT_NAME),
            size: 9.0,
            kerning: Some(20.0),
            fill: named("f"),
            stroke: named("s"),
            stroke_dash: Some(Dash { pattern: vec![1.0; 10], ..Dash::default() }),
            ..CharStyle::default()
        };
        let color = Paint::solid(Color::gray(0.25));
        let plain = CharStyle { fill: color.clone(), stroke: color, stroke_dash: None, ..style.clone() };
        let (all, some) = (style_bytes(&style), style_bytes(&plain));
        assert!(all > some, "{all} {some}");
        let bare = CharStyle { font_family: CharStyle::default().font_family, ..plain.clone() };
        for (room, expected) in [(all, &style), (all - 1, &plain), (some, &plain), (some - 1, &bare)] {
            // Characters that join the last run count nothing, whichever part of the style it kept.
            let (mut runs, mut totals, mut left_out) = (vec![], TypeTotals::with_styles_left(room), false);
            for c in ["a", "b", "c"] {
                add_run(&mut runs, c.into(), style.clone(), &mut totals, &mut left_out);
            }
            assert_eq!(runs, [TextRun::new("abc", expected.clone())], "{room}");
            assert_eq!((totals.styles, left_out), (MAX_STYLES - room + style_bytes(expected), room < all), "{room}");
        }
        // Nor does type kerned one character at a time, once each character has joined the last run.
        let unkerned = CharStyle { kerning: None, ..style.clone() };
        let (mut runs, mut totals, mut left_out) = (vec![], TypeTotals::with_styles_left(2 * all), false);
        for c in ["a", "b", "c", "d"] {
            add_run(&mut runs, c.into(), unkerned.clone(), &mut totals, &mut left_out);
            assert!(set_last_kerning(&mut runs, Some(20.0), &mut totals, &mut left_out), "{c}");
        }
        assert_eq!(runs, [TextRun::new("abcd", style.clone())]);
        assert_eq!((totals.styles, left_out), (MAX_STYLES - all, false));
        // A gradient is its first stop's color, a pattern black, and no paint stays none.
        let stops = vec![GradientStop::new(0.0, Color::gray(0.5)), GradientStop::new(1.0, Color::BLACK)];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        assert_eq!(plain_paint(&gradient), Paint::solid(Color::gray(0.5)));
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        assert_eq!(plain_paint(&pattern), Paint::solid(Color::gray(1.0)));
        assert_eq!(plain_paint(&Paint::None), Paint::None);
    }

    /// Four characters that East Asian fonts draw full-width fit in a block, and five do not:
    /// supplementary Kana and symbols too. Of Latin, Greek and Cyrillic letters eight fit.
    #[test]
    fn a_full_width_character_counts_as_two() {
        for c in ['\u{3042}', '\u{1b000}', '\u{20000}', '※', '℃', '①', 'Ⅳ', '→', '■', '★', '—', '…'] {
            let (style, mut totals) = (CharStyle::default(), TypeTotals::default());
            let (four, five) = (c.to_string().repeat(4), c.to_string().repeat(5));
            let fits = settled(&[("A", true), (&four, false)], &style, &mut totals);
            assert_eq!(fits, (vec![("A".to_string(), false), (four, true)], (true, false)), "{c}");
            let long = settled(&[("A", true), (&five, false)], &style, &mut totals);
            assert_eq!(long, (vec![(format!("A{five}"), false)], (true, true)), "{c}");
        }
        for c in ['a', '1', 'é', '°', 'Ω', 'Я', '\u{ff71}'] {
            let eight = c.to_string().repeat(8);
            let fits = settled(&[("A", true), (&eight, false)], &CharStyle::default(), &mut TypeTotals::default());
            assert_eq!(fits, (vec![("A".to_string(), false), (eight, true)], (true, false)), "{c}");
        }
    }

    /// A variation selector or a tag is marked with the character it follows, whatever direction it
    /// is set in.
    #[test]
    fn a_variation_selector_stays_in_the_block_of_its_character() {
        for c in ['\u{180b}', '\u{180f}', '\u{fe00}', '\u{e0067}', '\u{e0100}'] {
            let selector = c.to_string();
            let parts = [("A", true), ("1", false), (selector.as_str(), true), ("B", true)];
            let block = settled(&parts, &CharStyle::default(), &mut TypeTotals::default());
            let runs = vec![("A".to_string(), false), (format!("1{c}"), true), ("B".to_string(), false)];
            assert_eq!(block, (runs, (true, false)), "{c:?}");
            // One without the mark after a Kumi block parts it from the digits after it.
            let kumi = CharStyle { tate_chu_yoko: true, ..CharStyle::default() };
            let mut runs = vec![TextRun::new("1234", kumi), TextRun::new(format!("{c}56789B"), CharStyle::default())];
            let direction = settle_direction(&mut runs, &[(true, 5), (false, 5), (true, 1)], &mut TypeTotals::default());
            assert_eq!(direction, (true, false), "{c:?}");
            let runs: Marks = runs.into_iter().map(|r| (r.text, r.style.tate_chu_yoko)).collect();
            let marked = [("1234".to_string(), true), (c.to_string(), false), ("56789".to_string(), true), ("B".to_string(), false)];
            assert_eq!(runs, marked, "{c:?}");
        }
    }

    /// A soft hyphen or another format control set in the other direction is no block, ends none
    /// and changes no direction, and inside a block it has no width.
    #[test]
    fn characters_with_no_width_set_no_direction() {
        for c in [SOFT_HYPHEN, '\u{34f}', '\u{61c}', '\u{200b}', '\u{fe00}', '\u{feff}', '\u{e0100}'] {
            let (style, mut totals) = (CharStyle::default(), TypeTotals::default());
            let c = c.to_string();
            let alone = settled(&[("A", true), (&c, false), ("B", true)], &style, &mut totals);
            assert_eq!(alone, (vec![(format!("A{c}B"), false)], (true, false)));
            let vertical = settled(&[(&c, true), ("Body", false)], &style, &mut totals);
            assert_eq!(vertical, (vec![(format!("{c}Body"), false)], (false, false)));
            let after = settled(&[("Body", false), (&c, true)], &style, &mut totals);
            assert_eq!(after, (vec![(format!("Body{c}"), false)], (false, false)));
            // The digits on both sides are one block, which is too long.
            let long = settled(&[("1234", false), (&c, true), ("56789", false), ("A", true)], &style, &mut totals);
            assert_eq!(long, (vec![(format!("1234{c}56789A"), false)], (false, true)));
            assert_eq!(totals, TypeTotals::default());
            let eight = format!("12/3{c}1/98");
            let inside = settled(&[("A", true), (&eight, false)], &style, &mut totals);
            assert_eq!(inside, (vec![("A".to_string(), false), (eight, true)], (true, false)));
        }
    }
}
