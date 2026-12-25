//! Type in the legacy format (version 7 specification §15): text objects `type To` … `TO`, their
//! text paths (`a b c d tx ty startPt Tp`, an area's frame, one for each linked area, or the path
//! type runs along, `TP`), the modal character and paragraph attributes
//! (`Tr Tf Ts Tz Tt TA Tl Ta Ti`, and §15.4.7 and §22's letter and word spacing `TC TW`, hanging
//! punctuation `Tq`, hyphenation `Th` and tab stops `Xb Xe XB`, and §15.3.4's writing direction `TV`,
//! Roman character rotation `Tv`, Kumi blocks `Ty TY` and binding punctuation `Tg`, and §22.6's
//! hyphenation language `XL`), the paint style, the characters (`Tx`, `Tj`, overflow `TX`; `\r` ends
//! a paragraph), manual kerning pairs (`Tk`, overflow `TK`) and discretionary hyphens (`T+`, `T-`,
//! read as soft hyphens). The line breaking value `TG` and the Japanese layout rules `Xu` (`Tu`) are
//! not kept: a visible text object read while one is set gives a warning. Type set in rendering modes 4 to 7 is a mask (§5.7): the
//! text object clips the objects of its clipping group. Final-form operators (the
//! computed positions, §15.1) are skipped: the type is laid out again. Strings are decoded by the
//! encoding pairs of the current font's `TZ`, then by the file's `TE` encoding unless that `TZ`'s
//! `useDefault` is 0, else as Windows-1252; a re-encoded font `/_name` is the font its `%AI3_BeginEncoding` or `TZ` names
//! (else `name`). Strings in a composite font named `base-CMap` (CJK type) whose `TZ` gives no
//! encoding pairs are decoded by that predefined CMap instead, and the font is `base`. Strings in a
//! plain Chinese system font (SimSun, MingLiU and their kin, [`chinese_font_encoding`]) whose
//! `TZ` gives no encoding pairs and has `useDefault` 0 are in that font's own encoding, GBK or Big5.

use std::sync::Arc;

use craft_geom::AnchorKind;
use kurbo::{Affine, BezPath, ParamCurve, ParamCurveArclen};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    AppearanceItem, Burasagari, CharStyle, FillLayer, Justify, NodeKind, ParaStyle, TabAlign, TabStop, TextKind, TextObject, TextRun,
};

use super::super::super::predefined_cmap::{self, CMapCodes, composite_font};
use super::super::obj::V;
use super::art::path_data;
use super::containers::close;
use super::{FLIP, GState, HashSet, Kind, Node, NodeId, Reader};
use crate::latin;

/// Most characters of type read in one file.
const MAX_CHARS: usize = 1 << 22;
/// Largest type size and indent read (points).
const MAX_SIZE: f64 = 1e4;
/// Most re-encoded fonts read in one file, for their names and for their encodings each.
const MAX_FONTS: usize = 4096;
/// Most tab stops read in one tab definition.
const MAX_TABS: usize = 1024;
/// Largest tab stop position read (points), as `text.tabs.set` takes it.
const MAX_TAB_POSITION: f64 = 100_000.0;
/// Most tab stops copied in one text object into its runs of paragraphs with the same attributes
/// while it is read, and again, counted apart, into each of its paragraphs when it has more than one
/// run and into the frames of its linked areas after the first. The runs, paragraphs and frames past
/// it take the default stops, with a warning.
const MAX_STORY_TABS: usize = 1 << 20;
/// The warning when [`MAX_STORY_TABS`] leaves tab stops out.
const TABS_LEFT_OUT: &str = "tab stops past VectorCraft's limits were left out";
/// A pattern on the frame or path of type that isn't read: that fill or stroke is left out.
const TYPE_PATH_PATTERN_LEFT_OUT: &str = "pattern fills on the frame or path of type were left out";
/// Characters are filled or stroked with a pattern that isn't read: that fill or stroke is black.
const TYPE_PATTERN_BLACK: &str = "type painted with a pattern that couldn't be read opens in black";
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
const LINKED_AREAS_LEFT_OUT: &str = "linked type areas past VectorCraft's limits were left out";
/// The warning when type set in a mask rendering mode can't be a clipping path: type in wraparound
/// text or in a compound path, and type in linked areas that can't clip with the letters in all of
/// them, or not without losing something: the type or a frame is painted (a group used as a
/// clipping path isn't), a limit left some areas out, the art is an opacity mask's, a symbol's or a
/// pattern's (the story flows from area to area only in the document's layers), or the group of the
/// frames would be deeper than a document can hold.
pub(super) const MASK_NOT_CLIPPED: &str = "some type used as a mask in linked areas, wraparound text or a compound path doesn't clip";
/// The warning when `TV` changes after a text object's first character: the object keeps the
/// direction of that character.
const DIRECTION_CHANGE_LEFT_OUT: &str = "type that changes writing direction inside a text object opens in the direction of its first character";
/// The warning when a visible text object is read while a line breaking value (`TG`) is set.
const LINE_BREAKING_LEFT_OUT: &str = "the Line Breaking setting of legacy type was left out";
/// The warning when a visible text object is read while Japanese layout rules (`Xu`, `Tu`) are set.
const JAPANESE_LAYOUT_LEFT_OUT: &str = "the Japanese layout rules of legacy type were left out";
/// The manual kerning range `text.setRangeStyle` takes, in 1/1000 em.
const KERNING_RANGE: (f64, f64) = (-1000.0, 10_000.0);
/// The soft hyphen a discretionary hyphen (`T+`, `T-`) is read as.
const SOFT_HYPHEN: char = '\u{ad}';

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
    /// `TV` at the break.
    vertical: bool,
    /// The attributes and [`TypeState::tabs_version`] of the empty paragraph the break ends, when
    /// it ends one that no character started.
    para: Option<(ParaStyle, u64)>,
}

/// A text object being read.
#[derive(Debug, Default)]
pub(super) struct LegacyText {
    /// `To`'s type: 0 point type, 1 area type, 2 type on a path.
    kind: i64,
    /// Its text paths in file order: area type has one for each linked area (§15.5.3).
    paths: Vec<TextPath>,
    /// Between `Tp` and `TP`: the path read is the text path.
    in_path: bool,
    /// It has more than [`MAX_TEXT_PATHS`] text paths: the paths read past them are left out.
    past_limit: bool,
    /// The story: the characters after every text path, in file order.
    runs: Vec<TextRun>,
    /// Characters of the story other than white space were painted with a pattern that isn't read.
    unread_paint: bool,
    /// The paragraphs' attributes, as they were at the first character of each, by runs of
    /// paragraphs with the same attributes.
    paras: Vec<ParaRun>,
    /// The tab stops that the runs in `paras` hold.
    tab_stops: usize,
    /// [`MAX_STORY_TABS`] left tab stops out.
    tabs_left_out: bool,
    /// The current paragraph's attributes are in `paras`.
    para_taken: bool,
    /// An overflow paragraph break (`(\r) TX`) not yet followed by type: the story's end.
    pending_break: Option<PendingBreak>,
    /// Characters were set in a mask rendering mode (`Tr` 4 to 7): the text object is a clipping
    /// path (§5.7).
    clips: bool,
    /// `TV` at its first character: VectorCraft keeps one writing direction for each text object.
    vertical: bool,
    /// A later character was set in the other direction.
    direction_changed: bool,
    /// A manual kerning value (`Tk`, `TK`) read at the start of a line, in 1/1000 em: the space
    /// before the next character, which starts the line.
    kern_before: Option<f64>,
    /// The state when it began (lock, visibility), and whether it began on a `%_` line.
    gs: GState,
    hidden: bool,
}

impl LegacyText {
    /// A paragraph starts, with the attributes `para` at [`TypeState::tabs_version`]
    /// `tabs_version`. When they are those of the paragraph before it, it joins that paragraph's
    /// run; else a new run starts, with the tab stops that [`MAX_STORY_TABS`] leaves room for.
    fn begin_para(&mut self, para: &mut ParaStyle, tabs_version: u64) {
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

/// Give the last character of `runs` (with the variation selector after it) the manual kerning
/// `kerning` (None: automatic), in a run of its own unless its run has one character, which joins
/// the run before it when their styles match. False when there is no character or the last one ends a paragraph: the kerning is at
/// the start of a line.
fn set_last_kerning(runs: &mut Vec<TextRun>, kerning: Option<f64>) -> bool {
    let Some(last) = runs.last_mut().filter(|r| r.inline.is_none()) else { return false };
    let Some(c) = last.text.chars().next_back().filter(|&c| c != '\n') else { return false };
    if last.style.kerning == kerning {
        return true;
    }
    let base = last.text.chars().rev().nth(1).filter(|&b| predefined_cmap::variation_selector(c) && b != '\n');
    let own = c.len_utf8() + base.map_or(0, char::len_utf8);
    if last.text.len() > own {
        let own = last.text.split_off(last.text.len() - own);
        let style = CharStyle { kerning, ..last.style.clone() };
        runs.push(TextRun::new(own, style));
        return true;
    }
    last.style.kerning = kerning;
    if let Some(one) = runs.pop() {
        push_run(runs, one.text, one.style);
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

/// The modal type attributes of the legacy format, which last from one text object to the next.
#[derive(Debug)]
pub(super) struct TypeState {
    style: CharStyle,
    para: ParaStyle,
    /// How many tab definitions set `para`'s tab stops: paragraphs that start at the same count
    /// start with the same stops.
    tabs_version: u64,
    /// `Tr`.
    render: i64,
    /// `TV`: vertical writing.
    vertical: bool,
    /// `TY`: a Kumi block recorded for later use, which horizontal type keeps as its mark.
    kumi_recorded: bool,
    /// A line breaking value (`TG`) was read: VectorCraft has no setting for it.
    line_breaking: bool,
    /// Japanese layout rules (`Xu`, `Tu`) were read: VectorCraft has no setting for them.
    japanese_layout: bool,
    /// The encoding strings are in, by code (`TE`); None where it says nothing.
    encoding: Vec<Option<char>>,
    /// Re-encoded fonts' original names (`%AI3_BeginEncoding: _new old`, or `TZ`'s).
    fonts: Vec<(String, String)>,
    /// Re-encoded fonts' own encodings (`TZ`), by the new font's name: what its encoding pairs
    /// change, by code (None where they say nothing), and whether `TE`'s encoding applies to it.
    font_encodings: Vec<(String, Vec<Option<char>>, bool)>,
    /// The new fonts' names whose `TZ` gives encoding pairs, which no composite font has.
    paired_fonts: Vec<String>,
    /// The font `Tf` set last, as the file names it.
    font: Option<String>,
    /// How strings in that font decode, when it is a composite font ([`composite_font`]).
    cmap: Option<Arc<CMapCodes>>,
    /// The encoding strings in that font are in, when it is a plain Chinese font
    /// ([`chinese_font_encoding`]) whose `TZ` leaves it in its own encoding.
    multibyte: Option<&'static encoding_rs::Encoding>,
    /// The predefined CMaps read so far, by name (`None` when one couldn't be read).
    cmaps: Vec<(String, Option<Arc<CMapCodes>>)>,
    /// Between `Xb` and `XB`: the tab stops of the tab definition read so far.
    tabs: Option<Vec<TabStop>>,
    chars: usize,
}

impl Default for TypeState {
    fn default() -> Self {
        Self {
            style: CharStyle::default(),
            para: ParaStyle::default(),
            tabs_version: 0,
            render: 0,
            vertical: false,
            kumi_recorded: false,
            line_breaking: false,
            japanese_layout: false,
            encoding: vec![None; 256],
            fonts: vec![],
            font_encodings: vec![],
            paired_fonts: vec![],
            font: None,
            cmap: None,
            multibyte: None,
            cmaps: vec![],
            tabs: None,
            chars: 0,
        }
    }
}

impl TypeState {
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
        if self.fonts.len() < MAX_FONTS && !self.fonts.iter().any(|(n, _)| n == new) {
            self.fonts.push((new.to_string(), old.to_string()));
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
        let own = self.font.as_ref().and_then(|f| self.font_encodings.iter().find(|(n, _, _)| n == f));
        let (own, te) = own.map_or((None, true), |(_, e, te)| (Some(e.as_slice()), *te));
        bytes
            .iter()
            .map(|&b| {
                if b == b'\r' {
                    return '\n';
                }
                own.and_then(|e| e.get(usize::from(b)).copied().flatten())
                    .or_else(|| if te { self.encoding.get(usize::from(b)).copied().flatten() } else { None })
                    .unwrap_or_else(|| latin::decode(b))
            })
            .collect()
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

/// Encoding pairs (§3.3.1): codes, each followed by the glyph names from it on, into `table`.
fn encoding_pairs(table: &mut [Option<char>], vals: &[V]) {
    let mut code: Option<usize> = None;
    for v in vals {
        match v {
            V::Num(n) if n.is_finite() && (0.0..256.0).contains(n) => code = Some(*n as usize),
            V::Name(name) => {
                if let Some(c) = code {
                    if let (Some(slot), Ok(b)) = (table.get_mut(c), u8::try_from(c)) {
                        *slot = latin::glyph(b, name);
                    }
                    code = Some(c + 1);
                }
            }
            _ => {}
        }
    }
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
        if st.font_encodings.iter().any(|(n, _, _)| n == new) || st.font_encodings.len() >= MAX_FONTS {
            return;
        }
        // The pairs start after the `[` that opens them.
        let pairs = vals.get(..new_at).unwrap_or_default();
        let pairs = pairs.iter().rposition(|v| matches!(v, V::Mark)).map_or(pairs, |m| pairs.get(m + 1..).unwrap_or_default());
        let mut table = vec![None; 256];
        encoding_pairs(&mut table, pairs);
        if pairs.iter().any(|v| matches!(v, V::Name(_))) {
            st.paired_fonts.push(new.clone());
        }
        st.font_encodings.push((new.clone(), table, te));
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

    /// `type To`: a text object begins.
    pub(super) fn begin_text(&mut self, vals: &[V], hidden: bool) {
        self.end_path_quietly();
        if self.pattern.is_some() {
            self.unreadable("type in a pattern", false);
        }
        let kind = nums::<1>(vals).map_or(0, |[k]| k as i64);
        // A tab definition left open by an earlier text object (an `Xb` with no `XB`) ends here.
        self.type_state.tabs = None;
        self.text = Some(LegacyText { kind, gs: self.gs.clone(), hidden, ..LegacyText::default() });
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
            t.paths.push(TextPath { matrix, start, path: None, paint: None, unread_paint: false, stroked: false });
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
        let (fill_paint, stroke_paint) = (self.pending_fill.take(), self.pending_stroke.take());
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
                    st.font = Some(name.clone());
                    let full =
                        st.fonts.iter().find(|(new, _)| new == name).map_or_else(|| name.trim_start_matches('_').to_string(), |(_, old)| old.clone());
                    // A font whose `TZ` gives encoding pairs is re-encoded, which a composite font
                    // can't be; a `TZ` without pairs only names the font.
                    let reencoded = st.paired_fonts.contains(name);
                    // Only a `TZ` with `useDefault` 0 leaves the strings in the font's own encoding:
                    // with 1, as this crate's writer gives fonts that aren't TrueType, they are in `TE`'s.
                    let own_encoding = !reencoded && st.font_encodings.iter().any(|(n, _, te)| n == name && !te);
                    let (name, cmap, multibyte) = match composite_font(&full).filter(|_| !reencoded) {
                        Some((base, cmap)) => (base, st.cmap_codes(cmap), None),
                        None => (full.as_str(), None, chinese_font_encoding(&full).filter(|_| own_encoding)),
                    };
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
            // off. VectorCraft's own mapping opens it on as Burasagari's Force setting and off as no
            // Burasagari. The repeat character (2 and 3) is not kept.
            "Tg" => {
                let burasagari = match n0 {
                    Some(1.0 | 3.0) => Some(Burasagari::Forced),
                    Some(0.0 | 2.0) => Some(Burasagari::None),
                    _ => None,
                };
                if let Some(b) = burasagari {
                    st.para.burasagari = b;
                }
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
            // `direction TV` (§15.3.4): 0 horizontal, 1 vertical.
            "TV" => {
                if let Some(on) = n0.and_then(flag) {
                    st.vertical = on;
                }
            }
            // `rotation Tv`: in vertical writing, 0 rotates Roman characters 90 degrees clockwise and
            // 1 keeps them upright.
            "Tv" => {
                if let Some(on) = n0.and_then(flag) {
                    st.style.standard_vertical_roman = on;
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
            // outside a tab definition or past the first [`MAX_TABS`] of one. A text object's `To`
            // ends a definition that an earlier object left open.
            "Xb" => st.tabs = Some(vec![]),
            "Xe" => {
                let Some(tabs) = st.tabs.as_mut().filter(|t| t.len() < MAX_TABS) else { return };
                let Some([kind, position]) = nums::<2>(vals) else { return };
                let align = match kind {
                    1.0 => TabAlign::Left,
                    2.0 => TabAlign::Center,
                    3.0 => TabAlign::Right,
                    4.0 => TabAlign::Decimal,
                    _ => return,
                };
                if (0.0..=MAX_TAB_POSITION).contains(&position) {
                    tabs.push(TabStop { position, align, leader: String::new(), align_on: '.' });
                }
            }
            "XB" => {
                if let Some(mut tabs) = st.tabs.take() {
                    tabs.sort_by(|a, b| a.position.total_cmp(&b.position));
                    tabs.dedup_by(|a, b| (a.position - b.position).abs() < 1e-6);
                    st.para.tabs = tabs;
                    st.tabs_version = st.tabs_version.wrapping_add(1);
                }
            }
            // `languageID XL` (§22.6), the hyphenation language: 0 U.S. English (the default
            // language, none), then U.K. English, French, German, Spanish, Dutch, Italian, Swedish,
            // Norwegian, Finnish, Danish and Hungarian, as the Character panel's language tags.
            "XL" => {
                const TAGS: [&str; 11] = ["en-GB", "fr", "de", "es", "nl", "it", "sv", "nb", "fi", "da", "hu"];
                match n0 {
                    Some(0.0) => st.style.language = None,
                    Some(id) if id.fract() == 0.0 && (1.0..=11.0).contains(&id) => {
                        st.style.language = TAGS.get(id as usize - 1).map(|t| t.to_string());
                    }
                    _ => {}
                }
            }
            // `linebreak TG` and `prop cjkLayout cjkRoman cjkCjk Xu` (`Tu` the same, §22.6). Either
            // one is set only when its operands are numbers.
            "TG" => st.line_breaking |= n0.is_some(),
            "Xu" | "Tu" => st.japanese_layout |= nums::<4>(vals).is_some(),
            _ => {}
        }
    }

    /// `(…) Tx` (`Tj`, overflow `TX`): characters in the current style and paint.
    pub(super) fn text_body(&mut self, w: &str, vals: &[V]) {
        let Some(bytes) = vals.iter().rev().find_map(|v| if let V::Str(s) = v { Some(s.clone()) } else { None }) else { return };
        if self.text.is_none() {
            return;
        }
        let decoded = self.type_state.decode(&bytes);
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
        let line_start = t.pending_break.is_some() || !set_last_kerning(&mut t.runs, kerning);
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
            && last.text.ends_with(['-', '\u{2010}'])
        {
            last.text.pop();
            last.text.push(SOFT_HYPHEN);
            return;
        }
        self.add_chars(false, SOFT_HYPHEN.to_string());
    }

    /// Characters in the current style and paint (`overflow`: read by `TX`).
    fn add_chars(&mut self, overflow: bool, decoded: String) {
        let st = &mut self.type_state;
        let Some(t) = self.text.as_mut() else { return };
        if decoded.is_empty() {
            return;
        }
        // Overflow text ending the story with a paragraph break (`(\r) TX`) adds no paragraph.
        if overflow && decoded == "\n" {
            if t.pending_break.is_none() {
                let para = (!t.para_taken).then(|| (st.para.clone(), st.tabs_version));
                t.pending_break = Some(PendingBreak { vertical: st.vertical, para });
            }
            return;
        }
        // As many characters as the file's allowance has left.
        let room = MAX_CHARS.saturating_sub(st.chars);
        if room == 0 {
            return;
        }
        let decoded: String = decoded.chars().take(room).collect();
        st.chars += decoded.chars().count();
        // A break read before these characters keeps the direction and paragraph attributes it was
        // read with, and is the story's first character when nothing came before it.
        let brk = t.pending_break.take();
        if t.runs.is_empty() {
            t.vertical = brk.as_ref().map_or(st.vertical, |b| b.vertical);
        }
        t.direction_changed |= st.vertical != t.vertical || brk.as_ref().is_some_and(|b| b.vertical != t.vertical);
        self.gs.used_by_art();
        let gs = &self.gs;
        let mut style = st.style.clone();
        style.tate_chu_yoko |= st.kumi_recorded && !t.vertical;
        // Characters in modes 4 to 7 make the whole text object the mask, not each run (§5.7); 7
        // paints nothing, nor does 3 (invisible).
        t.clips |= (4..=7).contains(&st.render);
        let (fill, stroke) = match st.render {
            0 | 4 => (true, false),
            1 | 5 => (false, true),
            2 | 6 => (true, true),
            _ => (false, false),
        };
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
            if let Some((mut para, tabs_version)) = brk.para {
                t.begin_para(&mut para, tabs_version);
            }
            text.push('\n');
            t.para_taken = false;
        }
        // Where the characters start in `text`, after a break read before them.
        let at = text.len();
        for c in decoded.chars() {
            if c != '\n' && !t.para_taken {
                t.begin_para(&mut st.para, st.tabs_version);
                t.para_taken = true;
            }
            text.push(c);
            if c == '\n' {
                if !t.para_taken {
                    t.begin_para(&mut st.para, st.tabs_version);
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
            push_run(&mut t.runs, text, style.clone());
            push_run(&mut t.runs, own, after);
            push_run(&mut t.runs, rest, style);
            return;
        }
        push_run(&mut t.runs, text, style);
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
        } else if (on_hidden_line && !self.in_mask()) || hidden_object || !self.shown() {
            self.hidden_unread.insert("pattern fills".into());
        } else if !self.defer_to_mask("pattern fills") {
            // A symbol's art without a pattern it has in the file is not a complete definition.
            self.left_out_of_symbol();
            self.warn(warning);
        }
    }

    /// `TO`: the text object ends. Area type with several linked areas becomes one frame for each
    /// area, threaded in file order: the first frame holds the story, and the flow from area to
    /// area (final-form, §15.1) is laid out again. The frames are added last to first, so the
    /// object's dictionary that follows names the first one ([`Reader::each_linked_frame`]).
    /// Point type is read at its first text path; area type and type on a path at the first one
    /// that has a frame or path (else at the first one, as point type). Patterns that aren't read,
    /// on a frame or path or on characters, are reported by [`Self::unread_type_paint`].
    pub(super) fn end_text(&mut self, hidden: bool) -> Result<(), String> {
        let Some(mut t) = self.text.take() else { return Ok(()) };
        if t.runs.is_empty() {
            return Ok(());
        }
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
        if areas_left_out {
            self.warn(LINKED_AREAS_LEFT_OUT);
        }
        if t.direction_changed {
            self.warn(DIRECTION_CHANGE_LEFT_OUT);
        }
        // A copy on `%_` lines is not the type the document shows.
        if !(t.hidden || hidden) {
            if self.type_state.line_breaking {
                self.warn(LINE_BREAKING_LEFT_OUT);
            }
            if self.type_state.japanese_layout {
                self.warn(JAPANESE_LAYOUT_LEFT_OUT);
            }
        }
        let mut paras = std::mem::take(&mut t.paras);
        if paras.is_empty() {
            paras.push(ParaRun { style: self.type_state.para.clone(), count: 1, tabs_version: 0 });
        }
        let last_para = paras.last().map(|r| r.style.clone()).unwrap_or_default();
        let last_style = t.runs.last().map(|r| r.style.clone()).unwrap_or_default();
        let mut story = Some((std::mem::take(&mut t.runs), paras));
        // The tab stops copied into the paragraphs and frames.
        let mut copied = 0;
        let mut nodes = Vec::with_capacity(placed.len());
        for (m, kind, paint, unread) in placed {
            let mut obj = TextObject::point(kurbo::Point::ZERO, "", last_style.clone());
            // Point type has no type path to paint.
            obj.type_path_paint = paint.filter(|_| !matches!(kind, TextKind::Point)).map(Box::new);
            obj.kind = kind;
            obj.vertical = t.vertical;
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
                None => obj.set_all_paras(within_tabs(&last_para, &mut copied, &mut t.tabs_left_out)),
            }
            // The story of linked areas is all in the first frame, which places its patterns.
            super::ops::place_character_patterns(&mut obj.runs, obj.xf.inverse());
            nodes.push((self.new_node(NodeKind::Text(Box::new(obj)), &t.gs), unread));
        }
        if t.tabs_left_out {
            self.warn(TABS_LEFT_OUT);
        }
        let frames: Vec<NodeId> = nodes.iter().map(|(n, _)| n.id).collect();
        // Type used as a mask clips the objects of its clipping group, as a `W` path does. The frames
        // of linked areas are one mask: they become one clipping path when the container around them
        // closes ([`Reader::group_linked_type`]), whose paint would not be drawn, so painted ones
        // don't clip. The art of opacity masks, symbols and patterns is outside the layers, where the
        // story isn't laid out through its frames: they don't clip there. Wraparound text and compound
        // paths don't clip their objects with type, so type in those doesn't clip either. The frames up
        // to the clipping group or opacity mask's art are checked, a group in either included.
        let in_wrap_or_compound = self
            .frames
            .iter()
            .rev()
            .take_while(|f| !matches!(f.kind, Kind::Clip | Kind::Mask | Kind::Layer(_)))
            .any(|f| matches!(f.kind, Kind::Wrap | Kind::Compound));
        let one_clip = frames.len() == 1
            || !(self.in_mask() || self.symbol.is_some() || self.pattern.is_some() || nodes.iter().any(|(n, unread)| *unread || is_painted(n)));
        let clips = t.clips && one_clip && !areas_left_out && !in_wrap_or_compound;
        if t.clips && !clips {
            self.warn(MASK_NOT_CLIPPED);
        }
        if clips && let [first, _, ..] = frames.as_slice() {
            self.linked_clips.extend(frames.iter().map(|id| (*id, *first)));
        }
        for (node, unread) in nodes.into_iter().rev() {
            if clips && let Some(f) = self.frames.last_mut() {
                f.clips.push(f.children.len());
            }
            self.add(node, t.hidden || hidden)?;
            if unread {
                self.unread_type_paint(t.hidden || hidden, t.gs.hidden, TYPE_PATH_PATTERN_LEFT_OUT);
            }
        }
        if t.unread_paint {
            self.unread_type_paint(t.hidden || hidden, t.gs.hidden, TYPE_PATTERN_BLACK);
        }
        if frames.len() > 1 {
            self.doc.text_threads.push(frames);
        }
        Ok(())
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
fn is_painted(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    t.type_path_paint.is_some() || t.runs.iter().any(|r| !(r.style.fill.is_none() && r.style.stroke.is_none()))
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
