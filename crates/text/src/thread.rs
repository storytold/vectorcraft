//! Threaded text: one story flowing through several area-type frames in order.
//!
//! Each frame keeps its own slice of the story as ordinary runs, so rendering, export and hit
//! testing need nothing special; after an edit the engine joins the slices and re-distributes them
//! with [`distribute`].

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use craft_geom::{Affine, Vec2};
use vectorcraft_doc::text::{ListCounts, ParaList, text_hash};
use vectorcraft_doc::{
    CharStyle, Document, Node, NodeId, NodeKind, ParaStyle, PolytonicEnds, RubySpan, ShownText, TextKind, TextObject, TextRun, TypeFragment,
};

use crate::edit::{floor_char, normalize, replace_text, runs_len, style_range};
use crate::hyphen::{Language, has_polytonic_letter};
use crate::{FontDb, PositionedGlyph, TextLayout, layout, repeat_base};

/// The story: every frame's runs joined in thread order.
pub fn story(frames: &[&TextObject]) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = frames.iter().flat_map(|f| f.runs.iter().cloned()).collect();
    normalize(&mut runs);
    runs
}

/// [`story`] for one type object placed by `to` to hold: the patterns and placed gradients of every
/// frame's characters stay where the document has them.
pub fn story_placed(frames: &[&TextObject], to: Affine) -> Vec<TextRun> {
    let mut runs = story(frames);
    if let Some(spaces) = PaintSpaces::of(&runs, frames) {
        spaces.place(&mut runs, 0, to);
    }
    runs
}

/// `runs`, the [`story`] that the frames `held` hold, as [`distribute`] fits it into frames: with its
/// patterns and placed gradients all in one space, so that characters are in one run when they are
/// painted alike on the page. A letter pair joins into one glyph only within a run.
pub fn runs_to_fit<'a>(runs: &'a [TextRun], held: &[&TextObject]) -> Cow<'a, [TextRun]> {
    let Some(spaces) = PaintSpaces::of(runs, held) else { return Cow::Borrowed(runs) };
    let Some(to) = spaces.fitted_in() else { return Cow::Borrowed(runs) };
    let mut fitted = runs.to_vec();
    spaces.place(&mut fitted, 0, to);
    Cow::Owned(fitted)
}

/// Keep the patterns and placed gradients of `parts` where the document has them. `parts` are the
/// slices of [`runs_to_fit`] of `runs` and `held`, each for type placed by the transform at its place
/// in `to`.
pub fn place_paints(parts: &mut [Slice], runs: &[TextRun], held: &[&TextObject], to: impl IntoIterator<Item = Affine>) {
    let Some(spaces) = PaintSpaces::of(runs, held) else { return };
    let fitted_in = spaces.fitted_in();
    let mut rest = Rest { runs, run: 0, skip: 0, raw: true, len: runs_len(runs) };
    let mut start = 0;
    for (part, to) in parts.iter_mut().zip(to) {
        let len = runs_len(&part.runs);
        match fitted_in {
            // A frame without text has the style of the story as it was fitted.
            Some(from) if len == 0 => part.runs.iter_mut().for_each(|r| {
                map_paints(&mut r.style, from, to);
            }),
            _ => {
                if fitted_in.is_some() {
                    part.runs = rest.slice(0, len);
                }
                spaces.place(&mut part.runs, start, to);
            }
        }
        rest = rest.after(len);
        start += len;
    }
}

/// The text spaces that the patterns and placed gradients of a story are in: a frame's are in its
/// own.
struct PaintSpaces {
    /// Where the text of each stretch of frames in one space ends in the story, and the transform of
    /// that space. Frames without text are left out, unless no frame has any.
    ends: Vec<(usize, Affine)>,
}

impl PaintSpaces {
    /// The spaces of `runs`, the story of `frames`, or `None` when no character has such a paint. The
    /// characters' styles can differ from the frames': a frame can take the paragraph style of the one
    /// before it.
    fn of(runs: &[TextRun], frames: &[&TextObject]) -> Option<Self> {
        if !runs.iter().any(|r| r.style.has_placed_paints()) {
            return None;
        }
        let mut ends: Vec<(usize, Affine)> = vec![];
        let mut at = 0;
        for f in frames {
            let len = runs_len(&f.runs);
            at += len;
            match ends.last_mut() {
                _ if len == 0 => {}
                Some((end, xf)) if *xf == f.xf => *end = at,
                _ => ends.push((at, f.xf)),
            }
        }
        if ends.is_empty() {
            ends.push((0, frames.first()?.xf));
        }
        Some(Self { ends })
    }

    /// The space [`runs_to_fit`] puts the story in, or `None` when all of it is in one already.
    fn fitted_in(&self) -> Option<Affine> {
        match self.ends.as_slice() {
            [(_, first), _, ..] => Some(*first),
            _ => None,
        }
    }

    /// The space of byte `at` of the story and where it ends. The end of the story is in the space of
    /// the last character.
    fn at(&self, at: usize) -> Option<(usize, Affine)> {
        let i = self.ends.partition_point(|(end, _)| *end <= at);
        self.ends.get(i).or(self.ends.last()).copied()
    }

    /// Map the paints of `runs`, the story's text from byte `start`, into the space of type placed by
    /// `to`. Text that was in that space already keeps its paints as they are, and a paint mapped to
    /// within rounding of the one beside it takes that one.
    fn place(&self, runs: &mut Vec<TextRun>, start: usize, to: Affine) {
        let (mut at, count) = (start, runs.len());
        let mut out: Vec<(TextRun, bool)> = Vec::with_capacity(runs.len());
        for mut run in runs.drain(..) {
            let len = run.text.len();
            let placed = run.style.has_placed_paints();
            let mut done = 0;
            // The story joins equal runs of frames in different spaces, whose paints differ on the page.
            while placed
                && let Some((end, from)) = self.at(at + done)
                && let Some(cut) = end.checked_sub(at).filter(|cut| (done + 1..len).contains(cut) && run.text.is_char_boundary(*cut))
            {
                let mut style = run.style.clone();
                let moved = map_paints(&mut style, from, to);
                out.push((TextRun { text: run.text[done..cut].into(), style, inline: run.inline.clone() }, moved));
                // A glyph choice is for the run's first character.
                run.style.glyph_alternate = None;
                done = cut;
            }
            let moved = self.at(at + done).is_some_and(|(_, from)| map_paints(&mut run.style, from, to));
            if done > 0 {
                run.text = run.text[done..].into();
            }
            at += len;
            out.push((run, moved));
        }
        let changed = out.len() != count || out.iter().any(|(_, moved)| *moved);
        for i in 0..out.len() {
            let (before, rest) = out.split_at_mut(i);
            let Some(((run, true), after)) = rest.split_first_mut() else { continue };
            if let Some((beside, _)) = before.last() {
                run.style.snap_placed_paints(&beside.style);
            }
            if let Some((beside, false)) = after.first() {
                run.style.snap_placed_paints(&beside.style);
            }
        }
        runs.extend(out.into_iter().map(|(run, _)| run));
        if changed {
            normalize(runs);
        }
    }
}

/// Map the patterns and placed gradients of `style` from type placed by `from` to type placed by
/// `to`, so that they stay where the document has them. Returns whether they were mapped: paints
/// already in that space, and those for type flattened to a line or a point, stay as they are.
pub fn map_paints(style: &mut CharStyle, from: Affine, to: Affine) -> bool {
    if from == to || !style.has_placed_paints() {
        return false;
    }
    let map = to.inverse() * from;
    if !map.is_finite() {
        return false;
    }
    style.transform_placed_paints(map);
    true
}

/// Every frame's ruby in story byte coordinates.
pub fn story_ruby(frames: &[&TextObject]) -> Vec<RubySpan> {
    let mut offset = 0;
    let mut ruby = Vec::new();
    for frame in frames {
        let len = runs_len(&frame.runs);
        ruby.extend(frame.ruby.iter().filter(|r| r.start < r.end && r.end <= len).map(|r| RubySpan {
            start: r.start + offset,
            end: r.end + offset,
            ..r.clone()
        }));
        offset += len;
    }
    ruby
}

/// The story's paragraph styles, one per story paragraph. A frame whose slice ends inside a
/// paragraph shares that paragraph with the next frame (its first one): the earlier frame's style
/// wins unless `later_wins[k]` says frame `k`'s first paragraph should (it was just restyled), or
/// the earlier frame's part of the paragraph is empty (its slice ends with a paragraph break).
/// An empty frame that was just restyled keeps its style against unedited empty frames after it.
pub fn story_paras(frames: &[&TextObject], later_wins: &[bool]) -> Vec<ParaStyle> {
    story_paras_restyled(frames, later_wins, &[])
}

/// [`story_paras`] that also knows which frames' last paragraph was just restyled
/// (`earlier_wins[k]`, read for frames with text). Such a frame's last paragraph keeps its style
/// against the unedited first paragraph of the frame after it, and of frames after unedited empty
/// frames, even when the frame ends with a paragraph break. When the later frame's first paragraph
/// was restyled too (`later_wins`), the later frame's style wins.
pub fn story_paras_restyled(frames: &[&TextObject], later_wins: &[bool], earlier_wins: &[bool]) -> Vec<ParaStyle> {
    let mut out: Vec<ParaStyle> = vec![];
    let mut prev_empty_tail = true;
    let mut empty_tail_restyled = false;
    let mut tail_restyled = false;
    for (k, f) in frames.iter().enumerate() {
        let text = f.plain_text();
        let restyled = later_wins.get(k).copied().unwrap_or(false);
        let mut styles = f.paragraph_styles().into_iter();
        if k > 0
            && let Some(first) = styles.next()
            && (restyled || (prev_empty_tail && !tail_restyled && !(text.is_empty() && empty_tail_restyled)))
            && let Some(last) = out.last_mut()
        {
            *last = first;
        }
        out.extend(styles);
        // An empty frame has no paragraph boundary of its own. Keep the preceding frame's
        // boundary state so another empty frame cannot replace a paragraph's edited style.
        if !text.is_empty() {
            prev_empty_tail = text.ends_with('\n') || out.is_empty();
            empty_tail_restyled = false;
            tail_restyled = earlier_wins.get(k).copied().unwrap_or(false);
        } else if restyled {
            empty_tail_restyled = true;
        }
    }
    out
}

/// How many paragraph breaks `runs` hold.
fn paragraph_breaks(runs: &[TextRun]) -> usize {
    runs.iter().map(|r| r.text.bytes().filter(|&b| b == b'\n').count()).sum()
}

/// Paragraph styles of the slice `runs` of a story starting at story paragraph `first`.
fn slice_paras(paras: &[ParaStyle], first: usize, runs: &[TextRun]) -> Vec<ParaStyle> {
    let n = 1 + paragraph_breaks(runs);
    let fallback = paras.last().cloned().unwrap_or_default();
    (first..first + n).map(|i| paras.get(i).cloned().unwrap_or_else(|| fallback.clone())).collect()
}

/// The byte boundary after the text this frame renders, including a following area-type
/// break space or paragraph break. Unlike redistribution, this does not move a ruby base
/// across the boundary: characters already rendered must not be recovered as overflow.
pub fn shown_bytes(db: &FontDb, frame: &TextObject) -> usize {
    fit(db, frame).0
}

/// Does `t` leave out text that the file it was read from shows in its frame (`shown`)? Text that the
/// file itself leaves out doesn't count, nor does white space.
fn leaves_out_shown(db: &FontDb, t: &TextObject, shown: ShownText) -> bool {
    let text = t.plain_text();
    let end = match shown {
        ShownText::Characters(chars) => text.char_indices().nth(chars).map_or(text.len(), |(at, _)| at),
        ShownText::Lines(lines) if layout(db, t).lines.len() < lines => text.len(),
        ShownText::Lines(_) => return false,
    };
    text.get(shown_bytes(db, t)..end).is_some_and(|left_out| left_out.chars().any(|c| !c.is_whitespace()))
}

/// The text objects in `nodes`, art of `d`, that hide text which the file `d` was read from shows
/// ([`vectorcraft_doc::Document::text_shown`]), such as type in a fallback font with wider letters
/// (#6332). Hidden objects are left out.
pub fn hiding_shown_text<'a>(db: &FontDb, d: &Document, nodes: impl IntoIterator<Item = &'a Node>) -> Vec<NodeId> {
    fn find(db: &FontDb, d: &Document, n: &Node, ids: &mut Vec<NodeId>) {
        if !n.visible {
            return;
        }
        if let (NodeKind::Text(t), Some(shown)) = (&n.kind, d.text_shown.get(&n.id))
            && leaves_out_shown(db, t, *shown)
        {
            ids.push(n.id);
        }
        n.children().into_iter().flatten().for_each(|c| find(db, d, c, ids));
    }
    let mut ids = vec![];
    if !d.text_shown.is_empty() {
        nodes.into_iter().for_each(|n| find(db, d, n, &mut ids));
    }
    ids
}

/// The warning that `count` text objects hide text that their file shows ([`hiding_shown_text`]),
/// without their ids; `None` for none.
pub fn hidden_text_note(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 text object no longer fits its frame: text that the file shows at the end of the frame is hidden".into()),
        n => Some(format!("{n} text objects no longer fit their frames: text that the file shows at the end of each frame is hidden")),
    }
}

/// How many bytes of `probe`'s runs fit in it (whole lines; a following break space or paragraph
/// break stays with the line that ends there, but on a path, where a space with no room
/// overflows as any character does, it starts the next frame), and for area type that overflows,
/// where its first line that does not fit starts.
fn fit(db: &FontDb, probe: &TextObject) -> (usize, Option<usize>) {
    #[cfg(test)]
    FIT_BYTES.set(FIT_BYTES.get() + runs_len(&probe.runs));
    let lay = layout(db, probe);
    let text: String = probe.runs.iter().map(|r| r.text.as_str()).collect();
    if !lay.overflow {
        return (text.len(), None);
    }
    let mut end = lay.lines.last().map_or(0, |l| l.end);
    if lay.on_path {
        return (end, None);
    }
    let unplaced = end;
    let bytes = text.as_bytes();
    while end < bytes.len() && bytes[end] == b' ' {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'\n' {
        end += 1;
    }
    (end, Some(unplaced))
}

#[cfg(test)]
thread_local! {
    /// The bytes of text [`fit`] has laid out on this thread ([`fit_bytes`]).
    static FIT_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes of text [`fit`] has laid out on this thread.
#[cfg(test)]
fn fit_bytes() -> usize {
    FIT_BYTES.get()
}

#[cfg(test)]
thread_local! {
    /// The bytes of frames' own text copied on this thread to measure them ([`probe_copied`]).
    static PROBE_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes of frames' own text copied on this thread to measure them.
#[cfg(test)]
fn probe_copied() -> usize {
    PROBE_COPIED.get()
}

/// A copy of `frame` to measure text in, its own text counted as copied ([`probe_copied`]).
fn copy_to_measure(frame: &TextObject) -> TextObject {
    #[cfg(test)]
    PROBE_COPIED.set(PROBE_COPIED.get() + runs_len(&frame.runs));
    frame.clone()
}

/// The fewest bytes of story a frame is measured with before the measured text grows.
const MIN_MEASURE: usize = 512;

/// What is left of a story while [`distribute_continuing_levels`] hands it out, `len` bytes
/// borrowed from the story's runs: the runs from `run` on, the first of them without its first
/// `skip` bytes. While `raw` they are all the runs given (`run` and `skip` are 0), empty runs
/// included. Once a frame has taken a share they are the story after it as
/// [`crate::edit::slice_runs`] cuts it: no empty runs, and a run cut after its first character
/// without its glyph choice.
#[derive(Clone, Copy)]
struct Rest<'a> {
    runs: &'a [TextRun],
    run: usize,
    skip: usize,
    raw: bool,
    len: usize,
}

impl<'a> Rest<'a> {
    /// The runs' pieces in order: each piece's text, its run and whether the run was cut before it.
    fn pieces(self) -> impl Iterator<Item = (&'a str, &'a TextRun, bool)> {
        self.runs.get(self.run..).unwrap_or_default().iter().enumerate().filter_map(move |(k, r)| {
            let at = if k == 0 { self.skip } else { 0 };
            let text = r.text.get(at..)?;
            (self.raw || !text.is_empty()).then_some((text, r, at > 0))
        })
    }

    /// A piece's style: its run's, without the glyph choice when the run was cut before it.
    fn style(r: &TextRun, cut: bool) -> CharStyle {
        let mut style = r.style.clone();
        if cut {
            style.glyph_alternate = None;
        }
        style
    }

    /// [`crate::edit::slice_runs`] of the rest's runs.
    fn slice(self, start: usize, end: usize) -> Vec<TextRun> {
        let mut out = vec![];
        let mut off = 0;
        for (text, r, cut) in self.pieces() {
            let (rs, re) = (off, off + text.len());
            if rs >= end {
                break;
            }
            let (a, b) = (start.max(rs), end.min(re));
            if a < b {
                let from = floor_char(text, a - rs);
                let t = &text[from..floor_char(text, b - rs)];
                if !t.is_empty() {
                    out.push(TextRun { text: t.to_string(), style: Self::style(r, cut || from > 0), inline: r.inline.clone() });
                }
            }
            off = re;
        }
        out
    }

    /// The rest's runs before byte `end`, which follows a paragraph break, as a frame is measured
    /// with them: every run that starts before it (an empty one too, while the runs are the ones
    /// given), the last one cut there.
    fn before(self, end: usize) -> Vec<TextRun> {
        let mut out = vec![];
        let mut off = 0;
        for (text, r, cut) in self.pieces() {
            if off >= end {
                break;
            }
            let t = text.get(..end - off).unwrap_or(text);
            out.push(TextRun { text: t.to_string(), style: Self::style(r, cut), inline: r.inline.clone() });
            off += text.len();
        }
        out
    }

    /// [`crate::edit::style_at`] of the rest's runs.
    fn style_at(self, byte: usize) -> CharStyle {
        let mut off = 0;
        let mut last = None;
        let mut first = None;
        for (text, r, cut) in self.pieces() {
            first = first.or(Some((r, cut)));
            let end = off + text.len();
            if byte < end || (byte == end && byte == off) {
                return Self::style(r, cut);
            }
            if !text.is_empty() {
                last = Some((r, cut));
                if byte == end {
                    return Self::style(r, cut);
                }
            }
            off = end;
        }
        last.or(first).map(|(r, cut)| Self::style(r, cut)).unwrap_or_default()
    }

    /// The end of the first paragraph break at or after byte `from`, or None when the rest has no
    /// break there.
    fn break_after(self, from: usize) -> Option<usize> {
        let mut off = 0;
        for (text, _, _) in self.pieces() {
            let at = from.saturating_sub(off);
            if let Some(i) = text.as_bytes().get(at..).and_then(|b| b.iter().position(|&b| b == b'\n')) {
                return Some(off + at + i + 1);
            }
            off += text.len();
        }
        None
    }

    /// All of the rest's runs.
    fn all(self) -> Vec<TextRun> {
        if self.raw { self.runs.to_vec() } else { self.slice(0, self.len) }
    }

    /// The rest after its first `n` bytes, as a slice of the story: the run that byte falls in
    /// cut there (back to a character boundary, as [`crate::edit::slice_runs`] cuts it).
    fn after(self, n: usize) -> Self {
        let mut run = self.run;
        let mut at = self.skip + n;
        while let Some(r) = self.runs.get(run)
            && at >= r.text.len()
            && run + 1 < self.runs.len()
        {
            at -= r.text.len();
            run += 1;
        }
        let skip = self.runs.get(run).map_or(0, |r| floor_char(&r.text, at));
        let cut_back = at - skip;
        Self { runs: self.runs, run, skip, raw: false, len: self.len + cut_back - n }
    }
}

/// How many bytes of `rest` fit in `frame`, measured as `probe` makes the frame for some runs (with
/// their paragraph styles, the list counts and the continuation mark). `no_rtl`: no paragraph of
/// the rest resolves right to left on its own (no character [`crate::layout::starts_bidi`] holds
/// and no right-to-left Character Direction).
///
/// Area type without Shrink Text to Fit is first measured with the whole paragraphs of the rest
/// that end at or after byte `want`, and then with twice as many bytes each time, while the rest
/// goes on past them. The layout places lines in order and stops at the first line that does not
/// fit, and each paragraph is shaped and broken on its own text. So when that line starts before
/// the last paragraph break measured, the frame holds the same bytes with the whole rest. Lines
/// aligned to the center, the bottom or justified vertically move by the space the placed lines
/// leave, and a frame that is not a plain rectangle flows them again from there. A pass that places
/// less text than the one before is undone, so no pass places more text than the final layout; when
/// that layout stops before the last paragraph break measured, every pass stopped at the same line
/// as with the whole rest.
///
/// Type on a path is measured the same way when its line starts at the start bracket whatever text
/// follows: no Dynamic Text, Optical Margin Alignment or Roman Hanging Punctuation, the first
/// paragraph aligned Left, Justify Left, Justify All or Auto, and no right-to-left text (`no_rtl`, and
/// the first paragraph's direction not right to left) unless the type is vertical. Each glyph's step
/// along the path then depends only on the glyphs before it, so when the first glyph that does not
/// fit comes before the last paragraph break measured, the path holds the same bytes with the whole
/// rest. A line aligned to the center or the right, or Auto right to left, starts where the width of
/// all its glyphs puts it, and a glyph's advance can be negative (negative tracking), so a shorter
/// text can start further along than the whole rest does; such type is measured with the whole rest.
///
/// Other type, and a rest that ends first, is measured with the whole rest.
fn fit_rest(db: &FontDb, probe: impl Fn(Vec<TextRun>) -> TextObject, frame: &TextObject, rest: Rest<'_>, mut want: usize, no_rtl: bool) -> usize {
    let on_path = matches!(frame.kind, TextKind::OnPath { .. });
    let by_paragraph = match frame.kind {
        TextKind::Area { .. } => frame.area.fit.min_scale().is_none(),
        TextKind::OnPath { .. } => path_starts_at_bracket(&probe(Vec::new()), no_rtl),
        _ => false,
    };
    if by_paragraph {
        while let Some(end) = rest.break_after(want.saturating_sub(1)).filter(|&end| end < rest.len) {
            let (n, unplaced) = fit(db, &probe(rest.before(end)));
            let first_out = if on_path { Some(n) } else { unplaced };
            if first_out.is_some_and(|u| u + 1 < end) {
                return n;
            }
            want = end.saturating_mul(2);
        }
    }
    fit(db, &probe(rest.all())).0
}

/// Whether type on a path made as `head` (the frame with its first paragraph's style) places its
/// line from the start bracket, glyph by glyph, whatever text follows: see [`fit_rest`].
fn path_starts_at_bracket(head: &TextObject, no_rtl: bool) -> bool {
    use vectorcraft_doc::{Justify, ParaDirection};
    let para = head.para_at(0);
    !head.dynamic_text
        && !head.optical_margin
        && !para.roman_hanging
        && matches!(para.justify, Justify::Auto | Justify::Left | Justify::JustifyLeft | Justify::JustifyAll)
        && (head.vertical || (no_rtl && para.direction != Some(ParaDirection::RightToLeft)))
}

/// The end of the last character of `runs` that makes its paragraph resolve right to left
/// ([`crate::layout::starts_bidi`], or a run with the right-to-left Character Direction); 0 when
/// there is none.
fn rtl_end(runs: &[TextRun]) -> usize {
    let mut off = 0;
    let mut end = 0;
    for r in runs {
        if r.style.char_direction == Some(vectorcraft_doc::ParaDirection::RightToLeft) && !r.text.is_empty() {
            end = off + r.text.len();
        } else if let Some((i, c)) = r.text.char_indices().rev().find(|&(_, c)| crate::layout::starts_bidi(c)) {
            end = off + i + c.len_utf8();
        }
        off += r.text.len();
    }
    end
}

/// A frame's share of a story: its runs, ruby, paragraphs' styles (one per paragraph) and the
/// numbered list paragraphs counted before its first one, at level 1 and at the levels past it
/// ([`TextObject::list_count`], [`TextObject::list_level_counts`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    pub runs: Vec<TextRun>,
    pub paras: Vec<ParaStyle>,
    /// Ruby rebased to this frame's text.
    pub ruby: Vec<RubySpan>,
    pub list_count: u32,
    pub list_level_counts: Vec<u32>,
    /// The first paragraph continues from the frame before
    /// ([`TextObject::first_para_continues`]).
    pub continues: bool,
    /// Whether the first and the last paragraph are in polytonic Greek, their parts in other frames
    /// counted ([`TextObject::polytonic_ends`]).
    pub polytonic_ends: PolytonicEnds,
}

impl Slice {
    /// The list counts the slice's frame starts from ([`TextObject::list_counts`]).
    pub fn list_counts(&self) -> ListCounts {
        ListCounts::from_parts(self.list_count, &self.list_level_counts)
    }
}

/// The counts of numbered list paragraphs at each level after the paragraphs of `runs` (styles
/// `paras`, one per paragraph) but the last one, counted on from `counts` as the layout counts them
/// ([`vectorcraft_doc::text::ParaList::next_marker`]). A slice's last paragraph also starts the
/// next frame, which counts it.
fn count_list_paragraphs(runs: &[TextRun], paras: &[ParaStyle], mut counts: ListCounts) -> ListCounts {
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    let mut pieces: Vec<&str> = text.split('\n').collect();
    pieces.pop();
    for (piece, para) in pieces.iter().zip(paras) {
        vectorcraft_doc::text::ParaList::next_marker(para.list, piece.is_empty(), &mut counts);
    }
    counts
}

/// Whether the frame after one whose share ends with byte `before` starts inside a paragraph: it
/// does unless that byte is a paragraph break. After an empty share (`None`) it takes `was`, the
/// mark of the frame with the empty share.
fn continues_after(before: Option<u8>, was: bool) -> bool {
    before.map_or(was, |b| b != b'\n')
}

/// For each of `frames` in thread order, whether its first paragraph continues from the frames
/// before it ([`TextObject::first_para_continues`]): the text of those frames is not empty and
/// does not end with a paragraph break.
pub fn continued(frames: &[&TextObject]) -> Vec<bool> {
    let mut on = false;
    frames
        .iter()
        .map(|f| {
            let this = on;
            on = continues_after(f.runs.iter().rev().find_map(|r| r.text.bytes().last()), on);
            this
        })
        .collect()
}

/// The paragraphs of the text of `runs`, by index, whose Greek holds a letter that only polytonic
/// spelling has ([`has_polytonic_letter`]). One pass over the runs, and none past their languages
/// when no run is in Greek. Neighboring Greek runs are read as one text, as the layout reads them.
fn polytonic_paragraphs<'a>(runs: impl Iterator<Item = &'a TextRun> + Clone) -> HashSet<usize> {
    let greek = |r: &TextRun| Language::from_tag(r.style.language.as_deref()).is_greek();
    let mut found = HashSet::new();
    if !runs.clone().any(greek) {
        return found;
    }
    let mut paragraph = 0;
    let mut stretch = String::new();
    let mut end_stretch = |stretch: &mut String, paragraph: usize| {
        if has_polytonic_letter(stretch) {
            found.insert(paragraph);
        }
        stretch.clear();
    };
    for r in runs {
        let greek = greek(r);
        for (k, piece) in r.text.split('\n').enumerate() {
            if k > 0 {
                end_stretch(&mut stretch, paragraph);
                paragraph += 1;
            }
            if greek {
                stretch.push_str(piece);
            } else if !piece.is_empty() {
                end_stretch(&mut stretch, paragraph);
            }
        }
    }
    end_stretch(&mut stretch, paragraph);
    found
}

/// [`TextObject::polytonic_ends`] of each of `frames`, the frames of a thread in order, from the
/// text they hold.
pub fn polytonic_ends(frames: &[&TextObject]) -> Vec<PolytonicEnds> {
    let polytonic = polytonic_paragraphs(frames.iter().flat_map(|f| &f.runs));
    let mut first = 0;
    frames
        .iter()
        .map(|f| {
            let last = first + paragraph_breaks(&f.runs);
            let ends = PolytonicEnds { first: polytonic.contains(&first), last: polytonic.contains(&last) };
            first = last;
            ends
        })
        .collect()
}

/// [`TextObject::polytonic_ends`] of a copy of `frame` that holds only `head`, the start of its
/// text: the paragraph `head` ends in keeps the spelling it has in the whole text of `frame`.
pub fn polytonic_ends_of_head(frame: &TextObject, head: &[TextRun]) -> PolytonicEnds {
    let ends = frame.polytonic_ends;
    let last = paragraph_breaks(head);
    let marked = (last == 0 && ends.first) || (last == paragraph_breaks(&frame.runs) && ends.last);
    PolytonicEnds { first: ends.first, last: marked || polytonic_paragraphs(frame.runs.iter()).contains(&last) }
}

/// Whether text put at the end of a frame is in one paragraph with text of `later`, the frames
/// after it that keep their text: the first character they hold is not a paragraph break.
pub fn joins_later<'a>(later: impl IntoIterator<Item = &'a TextObject>) -> bool {
    later.into_iter().flat_map(|t| &t.runs).find_map(|r| r.text.bytes().next()).is_some_and(|b| b != b'\n')
}

/// Whether type `t` holds what only a frame of a thread has: a first paragraph that goes on from the frame
/// before ([`TextObject::first_para_continues`]) or the character a repeat mark there would stand for
/// ([`TextObject::first_para_lead`]), numbered list paragraphs counted before it, or a first or last
/// paragraph marked as polytonic Greek ([`TextObject::polytonic_ends`]). Type that starts a story can
/// carry the polytonic Greek marks alone.
pub fn holds_frame_state(t: &TextObject) -> bool {
    t.first_para_continues
        || t.first_para_lead.is_some()
        || t.list_count != 0
        || !t.list_level_counts.is_empty()
        || t.polytonic_ends != PolytonicEnds::default()
}

/// `frames`, neighboring frames of a story in order, as a story of their own in which each shows what it
/// shows now: for each frame, the type that takes its place, or `None` when it stays as it is.
///
/// A paragraph that goes on from a frame before `frames` ([`TextObject::first_para_continues`]) has its
/// first line and its list marker there, so here it gets the indents of its later lines and leaves its
/// list. Each frame sets its part of a list paragraph without a direction of its own by the text in the
/// frame, so the indents of two frames differ where one part runs right to left and the other doesn't. A
/// repeat mark drawn as a character of the frames before becomes that character, as wide as the mark and
/// drawn in its place ([`TextObject::first_para_lead`]). A numbered list paragraph counted on from a frame
/// before `frames` is given the number it shows ([`ParaList::start`]). [`TextObject::polytonic_ends`] stays
/// as it is.
pub fn apart(db: &FontDb, frames: &[&TextObject]) -> Vec<Option<TextObject>> {
    if !frames.iter().any(|t| holds_frame_state(t)) {
        return vec![None; frames.len()];
    }
    // Whether the paragraph that the frames so far end in started before the first of them, whether the
    // character that a repeat mark after them repeats is there too, and the numbered list paragraphs
    // counted before that paragraph.
    let mut outside = frames.first().is_some_and(|t| t.first_para_continues);
    let mut repeats_outside = outside;
    let mut counts = ListCounts::default();
    let one = |(t, continues): (&&TextObject, bool)| {
        let text = t.plain_text();
        let before = counts;
        let paras = paragraphs_apart(t, &text, &mut outside, &mut counts);
        let repeat = if repeats_outside { drawn_repeat(db, t, &text) } else { None };
        repeats_outside &= repeat.is_none() && repeat_base(&text).is_none();
        if repeat.is_none() && t.first_para_continues == continues && t.list_counts() == before && t.paragraph_styles() == paras {
            return None;
        }
        let mut own = (*t).clone();
        own.set_paragraph_styles(paras);
        own.set_list_counts(before);
        own.set_first_para_continues(continues);
        Some(if let Some(repeat) = repeat { with_repeat(db, t, own, repeat) } else { own })
    };
    frames.iter().zip(continued(frames)).map(one).collect()
}

/// Frame `t` of a story as a story of its own that shows what the frame shows now ([`apart`]), or `None` when it
/// stays as it is.
pub fn alone(db: &FontDb, t: &TextObject) -> Option<TextObject> {
    apart(db, &[t]).pop().flatten()
}

/// The attributes that [`apart`] gives the paragraphs of frame `t`, whose text is `text`. `outside` is whether
/// the paragraph that the frames before it end in started before all of them, and `counts` the numbered list
/// paragraphs they count before that paragraph. Both are returned for the next frame.
fn paragraphs_apart(t: &TextObject, text: &str, outside: &mut bool, counts: &mut ListCounts) -> Vec<ParaStyle> {
    let mut paras = t.paragraph_styles();
    let (mut shown, mut own) = (t.list_counts(), *counts);
    for (i, (piece, para)) in text.split('\n').zip(&mut paras).enumerate() {
        let list = para.list;
        if i == 0 && *outside {
            (para.left_indent, para.right_indent) = layout::later_line_indents(t, piece);
            para.first_line_indent = 0.0;
            para.list = None;
        }
        // The next frame counts the last paragraph of this one again.
        *counts = own;
        ParaList::next_marker(list, piece.is_empty(), &mut shown);
        ParaList::next_marker(para.list, piece.is_empty(), &mut own);
        let Some(list) = para.list.as_mut().filter(|list| list.number.is_some() && !piece.is_empty()) else { continue };
        let level = list.depth() - 1;
        if own.0[level] != shown.0[level] {
            list.start = Some(shown.0[level]);
            own.0[level] = shown.0[level];
        }
    }
    *outside &= !text.contains('\n');
    paras
}

/// The repeat mark of frame `t`, whose text is `text`, that Kurikaeshi Moji Shori draws as a character of the
/// frames before it ([`TextObject::first_para_lead`]): its bytes, with the combining voicing mark drawn with it,
/// and the character drawn. It is the first such mark with nothing that a mark can repeat before it in `t`. With
/// the character in its place, the marks after it repeat that one.
fn drawn_repeat(db: &FontDb, t: &TextObject, text: &str) -> Option<(Range<usize>, char)> {
    t.first_para_lead.filter(|_| t.para_at(0).kurikaeshi_moji_shori)?;
    let marks = text.find(|c: char| repeat_base(c.encode_utf8(&mut [0; 4])).is_some()).unwrap_or(text.len());
    if marks == 0 {
        return None;
    }
    let lay = layout(db, t);
    let (at, drawn) = *lay.repeat_marks.iter().find(|(at, _)| *at < marks)?;
    Some((at..at + glyph_at(&lay, at)?.len, drawn))
}

/// The glyph of the character at byte `at` of type laid out as `lay`. The glyphs of a list marker have no length.
fn glyph_at(lay: &TextLayout, at: usize) -> Option<&PositionedGlyph> {
    lay.glyphs.iter().find(|g| g.byte == at && g.len > 0)
}

/// `own`, which holds the text of `t`, with the character `drawn` in place of the repeat mark at `mark`
/// ([`drawn_repeat`]). It is set in the font that draws the mark, also in one that the type's file carried
/// ([`TextObject::file_fonts_in_use`]), and the type keeps the spacing its file set it with
/// ([`TextObject::source_spacing_in_use`]). In `t` it takes the width and the place of the mark's own glyph, so it gets
/// that width here ([`as_wide`]), which leaves the text after it where it is in `t`, and that place ([`in_place`]).
fn with_repeat(db: &FontDb, t: &TextObject, mut own: TextObject, (mark, drawn): (Range<usize>, char)) -> TextObject {
    replace_text(&mut own, mark.start, mark.end, drawn.encode_utf8(&mut [0; 4]), None);
    if !t.file_fonts_in_use().is_empty()
        && let Some(fonts) = &mut own.file_fonts
    {
        fonts.text = text_hash(own.runs.iter().map(|r| r.text.as_str()));
    }
    if let Some(spacing) = t.source_spacing_in_use() {
        let text = t.plain_text();
        let last = text.get(mark.clone()).and_then(|mark| mark.char_indices().next_back()).map_or(0, |(at, _)| at);
        let optical = spacing.optical.as_ref().map(|o| o.with_one_character(&mark, mark.start + last, drawn.len_utf8()));
        own.keep_source_spacing(optical, spacing.separate);
    }
    let (Some(width), Some(place)) = (width_at(db, t, mark.start), place_at(db, t, mark.start)) else { return own };
    let at = mark.start..mark.start + drawn.len_utf8();
    in_place(db, as_wide(db, own, &at, width), &at, width, place)
}

/// The width that the character at byte `at` of `t` takes on its line. Point type breaks no line and justifies none.
fn width_at(db: &FontDb, t: &TextObject, at: usize) -> Option<f64> {
    let line = TextObject { kind: TextKind::Point, ..t.clone() };
    glyph_at(&layout(db, &line), at).map(|g| g.advance)
}

/// Where the character at byte `at` of `t` is drawn, from its pen.
fn place_at(db: &FontDb, t: &TextObject, at: usize) -> Option<Vec2> {
    glyph_at(&layout(db, t), at).map(|g| g.xf.translation() - g.origin.to_vec2())
}

/// `t` with the style of its text at bytes `at` changed by `edit`. The rest keeps the spacing of its file
/// ([`TextObject::source_spacing_in_use`]).
fn restyled(t: &TextObject, at: &Range<usize>, edit: impl Fn(&mut CharStyle)) -> TextObject {
    let mut next = t.clone();
    style_range(&mut next.runs, at.start, at.end, edit);
    if let Some(spacing) = t.source_spacing_in_use() {
        next.keep_source_spacing(spacing.optical.clone(), spacing.separate);
    }
    next
}

/// `v` without the rounding errors of the measures it comes from.
fn rounded(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// `t` with the manual kerning that makes its character at bytes `at` `width` wide. An aligned line counts the
/// kerning after its last character in its length, and leaves the tracking there out, so a line of this character
/// alone stays where it is too.
fn as_wide(db: &FontDb, t: TextObject, at: &Range<usize>, width: f64) -> TextObject {
    if width_at(db, &t, at.start).is_none_or(|own| (own - width).abs() < 1e-6) {
        return t;
    }
    let kerned = |by: f64| restyled(&t, at, |s| s.kerning = Some(s.kerning.unwrap_or(0.0) + by));
    let (Some(plain), Some(wider)) = (width_at(db, &kerned(0.0), at.start), width_at(db, &kerned(1000.0), at.start)) else { return t };
    let by = rounded((width - plain) / (wider - plain) * 1000.0);
    // Type with no size has no em to kern by.
    if by.is_finite() { kerned(by) } else { t }
}

/// `t` with its character at bytes `at`, `width` wide, drawn at `place` from its pen: a baseline shift moves it across
/// its line, and space before it along the line ([`CharStyle::kerning_before`]). Layout sets that space only before a
/// character that starts a line by itself. Where the line wraps before it, the character is drawn without the space
/// and keeps it in its style, so that a file with no place for the space is written with the warning about it.
fn in_place(db: &FontDb, t: TextObject, at: &Range<usize>, width: f64, place: Vec2) -> TextObject {
    let moved = |up: f64, along: f64| {
        let next = restyled(&t, at, |s| {
            s.baseline_shift += up;
            s.kerning_before += along;
        });
        as_wide(db, next, at, width)
    };
    let Some(own) = place_at(db, &t, at.start) else { return t };
    let gap = place - own;
    if gap.hypot() < 1e-6 {
        return t;
    }
    // How far a baseline shift of one point moves it, and a space of one em.
    let (Some(up), Some(em)) = (place_at(db, &moved(1.0, 0.0), at.start), place_at(db, &moved(0.0, 1000.0), at.start)) else { return t };
    let (up, em) = (up - own, em - own);
    // The space does nothing after a wrap: the em of the character that ends at `at.end`, along the line.
    let em = if em.hypot() > 1e-6 { em } else { Vec2::new(-up.y, up.x) * crate::edit::style_at(&t.runs, at.end).size };
    // The shares of the two that add up to the gap.
    let area = up.cross(em);
    let (raise, space) = (rounded(gap.cross(em) / area), rounded(up.cross(gap) / area * 1000.0));
    // Type with no size has no em to move it by.
    if raise.is_finite() && space.is_finite() { moved(raise, space) } else { t }
}

/// The story `runs` (with paragraph styles `paras`, one per story paragraph; empty = each
/// frame's own) split across `frames` in order (the last frame takes any overflow). Empty slices
/// keep one empty run carrying the style at the split, so typing there has a style. A paragraph
/// split between frames has its style in both, and each slice that starts inside a paragraph is
/// marked as continuing it ([`Slice::continues`]). Each frame's numbered list paragraphs are counted
/// on from the frames before it, at each level. Each frame's share is measured with that mark and
/// those counts.
pub fn distribute(db: &FontDb, frames: &[&TextObject], runs: &[TextRun], paras: &[ParaStyle]) -> Vec<Slice> {
    distribute_continuing_levels(db, frames, runs, paras, false, ListCounts::default())
}

/// [`distribute`] for `runs` that follow text before them: the first frame's share is measured,
/// and marked, as continuing a paragraph when `continued` is set, and its numbered list paragraphs
/// at level 1 are counted on from `list_count` ([`distribute_continuing_levels`] takes the counts
/// of every level).
pub fn distribute_continuing(
    db: &FontDb,
    frames: &[&TextObject],
    runs: &[TextRun],
    paras: &[ParaStyle],
    continued: bool,
    list_count: u32,
) -> Vec<Slice> {
    distribute_continuing_levels(db, frames, runs, paras, continued, ListCounts::from_parts(list_count, &[]))
}

/// [`distribute_continuing`] with the first frame's numbered list paragraphs counted on from
/// `counts` at each level.
pub fn distribute_continuing_levels(
    db: &FontDb,
    frames: &[&TextObject],
    runs: &[TextRun],
    paras: &[ParaStyle],
    continued: bool,
    counts: ListCounts,
) -> Vec<Slice> {
    distribute_ruby(db, frames, (runs, paras, &[]), StoryPlace { continued, ..Default::default() }, counts)
}

/// Where a fragment stands in its story: whether its first paragraph continues from the text before
/// it, and whether its first and last paragraphs are in polytonic Greek by text around the fragment.
/// The default is a whole story.
#[derive(Clone, Copy, Debug, Default)]
pub struct StoryPlace {
    pub continued: bool,
    pub polytonic_ends: PolytonicEnds,
}

impl StoryPlace {
    /// The place of the text of `frames`, neighbors in one thread.
    pub fn of(frames: &[&TextObject]) -> Self {
        Self {
            continued: frames.first().is_some_and(|t| t.first_para_continues),
            polytonic_ends: PolytonicEnds {
                first: frames.first().is_some_and(|t| t.polytonic_ends.first),
                last: frames.last().is_some_and(|t| t.polytonic_ends.last),
            },
        }
    }
}

/// Distribute copied story text with its annotations. Ruby base characters stay together when
/// they would otherwise straddle a frame boundary; the last frame keeps any overflow.
pub fn distribute_fragment(db: &FontDb, frames: &[&TextObject], fragment: &TypeFragment, place: StoryPlace, counts: ListCounts) -> Vec<Slice> {
    distribute_ruby(db, frames, (&fragment.runs, &fragment.paras, &fragment.ruby), place, counts)
}

fn ruby_slice(ruby: &[RubySpan], start: usize, end: usize) -> Vec<RubySpan> {
    ruby.iter()
        .filter(|r| start <= r.start && r.start < r.end && r.end <= end)
        .map(|r| RubySpan { start: r.start - start, end: r.end - start, ..r.clone() })
        .collect()
}

fn distribute_ruby(
    db: &FontDb,
    frames: &[&TextObject],
    (runs, paras, ruby): (&[TextRun], &[ParaStyle], &[RubySpan]),
    place: StoryPlace,
    mut counts: ListCounts,
) -> Vec<Slice> {
    let story_len = runs_len(runs);
    let mut polytonic = polytonic_paragraphs(runs.iter());
    if place.polytonic_ends.first {
        polytonic.insert(0);
    }
    if place.polytonic_ends.last {
        polytonic.insert(paragraph_breaks(runs));
    }
    // A split must be a character boundary, including when a fragment bypasses story_ruby.
    // Discard malformed annotations before either layout or redistribution reads them.
    let ruby = if ruby.is_empty() {
        Vec::new()
    } else {
        let text: String = runs.iter().map(|r| r.text.as_str()).collect();
        ruby.iter().filter(|r| r.start < r.end && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)).cloned().collect()
    };
    let ruby = ruby.as_slice();
    let mut story_rest = Rest { runs, run: 0, skip: 0, raw: true, len: story_len };
    // Where the story's right-to-left text ends ([`rtl_end`]), read once, for type on a path.
    let story_rtl_end = std::cell::OnceCell::new();
    // Once the story is used up, what is left is one empty run with the style there.
    let mut used_up: Option<TextRun> = None;
    let mut out = Vec::with_capacity(frames.len());
    let mut next_para = 0;
    let mut continues = place.continued;
    let mut want = MIN_MEASURE;
    for (i, f) in frames.iter().enumerate() {
        let first_para = next_para;
        // A frame is measured with whole paragraphs of the rest: with the fragment's last one, or up
        // to a paragraph break, with no text in the last one.
        let mut polytonic_ends = PolytonicEnds { first: polytonic.contains(&next_para), last: place.polytonic_ends.last };
        let empty_story: [TextRun; 1];
        let rest = match used_up.clone() {
            Some(empty) => {
                empty_story = [empty];
                Rest { runs: &empty_story, run: 0, skip: 0, raw: true, len: 0 }
            }
            None => story_rest,
        };
        let len = rest.len;
        let own = [f.para.clone()];
        let (paras, first_para) = if paras.is_empty() { (&own[..], 0) } else { (paras, first_para) };
        let offset = story_len - len;
        let n = if i + 1 == frames.len() {
            len
        } else {
            // The frame without its own text, copied once and then for each measurement.
            let mut base = copy_to_measure(f);
            base.runs = Vec::new();
            base.paras = Vec::new();
            // The share it takes isn't the text its file laid out: it is composed.
            base.source_lines = None;
            let probe = |runs: Vec<TextRun>| {
                let mut probe = copy_to_measure(&base);
                let styles = slice_paras(paras, first_para, &runs);
                probe.ruby = ruby_slice(ruby, offset, offset + runs_len(&runs));
                probe.runs = runs;
                probe.set_paragraph_styles(styles);
                probe.set_list_counts(counts);
                probe.first_para_continues = continues;
                probe.polytonic_ends = polytonic_ends;
                probe
            };
            // The rest is the story after its first `story_len - len` bytes.
            let no_rtl = len == 0
                || (matches!(f.kind, TextKind::OnPath { .. })
                    && !f.vertical
                    && *story_rtl_end.get_or_init(|| rtl_end(runs)) <= story_len.saturating_sub(len));
            fit_rest(db, probe, f, rest, want, no_rtl)
        };
        // Do not orphan the part of a reading whose base would move into the next frame.
        let mut n = n;
        while let Some(before) =
            ruby.iter().filter(|r| r.start < offset + n && offset + n < r.end && r.end <= story_len).map(|r| r.start.saturating_sub(offset)).min()
        {
            if before >= n {
                break;
            }
            n = before;
        }
        want = n.saturating_mul(2).max(MIN_MEASURE);
        let mut head = rest.slice(0, n);
        if head.is_empty() {
            head.push(TextRun { text: String::new(), style: rest.style_at(n), inline: None });
        }
        if used_up.is_none() {
            if n >= len {
                used_up = Some(TextRun { text: String::new(), style: rest.style_at(len), inline: None });
            } else {
                story_rest = story_rest.after(n);
            }
        }
        let head_paras = slice_paras(paras, first_para, &head);
        next_para += head_paras.len().saturating_sub(1);
        polytonic_ends.last = polytonic.contains(&next_para);
        let next_counts = count_list_paragraphs(&head, &head_paras, counts);
        let starts_continued = continues;
        continues = continues_after(head.iter().rev().find_map(|r| r.text.bytes().last()), continues);
        let (list_count, list_level_counts) = counts.parts();
        out.push(Slice {
            ruby: ruby_slice(ruby, offset, offset + n),
            runs: head,
            paras: head_paras,
            list_count,
            list_level_counts,
            continues: starts_continued,
            polytonic_ends,
        });
        counts = next_counts;
    }
    out
}

#[cfg(test)]
mod tests;
