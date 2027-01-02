//! Rich-text editing on style runs (range replace, range styling with run splitting) and
//! character/word/paragraph navigation on plain text. Shared by the engine commands
//! (`text.editRange`, `text.setRangeStyle`) and the Type tool.

use std::ops::Range;

use vectorcraft_doc::text::{INLINE_CHAR, TypeChanges, TypeStyles};
use vectorcraft_doc::{CharStyle, ParaStyle, RubySpan, TextObject, TextRun, TypeFragment};

/// Is `s` exactly one object replacement character (an inline graphic run's text)?
pub fn is_inline_text(s: &str) -> bool {
    let mut c = s.chars();
    c.next() == Some(INLINE_CHAR) && c.next().is_none()
}

/// Total byte length of `runs`.
pub fn runs_len(runs: &[TextRun]) -> usize {
    runs.iter().map(|r| r.text.len()).sum()
}

/// Clamp `b` to `s.len()` and back to a char boundary.
pub fn floor_char(s: &str, b: usize) -> usize {
    let mut b = b.min(s.len());
    while b > 0 && !s.is_char_boundary(b) {
        b -= 1;
    }
    b
}

/// [`floor_char`] in the text of `runs`, without copying it.
pub fn floor_run_char(runs: &[TextRun], byte: usize) -> usize {
    let mut at = 0;
    for r in runs {
        if byte < at + r.text.len() {
            return at + floor_char(&r.text, byte - at);
        }
        at += r.text.len();
    }
    at
}

/// Style of the character at `byte` (the character before it when `byte` is at a run end or the
/// text end), used for inserted text.
pub fn style_at(runs: &[TextRun], byte: usize) -> CharStyle {
    run_at(runs, byte).and_then(|i| runs.get(i)).map(|r| r.style.clone()).unwrap_or_default()
}

/// The index of the run that [`style_at`] takes the style of. None: there are no runs.
fn run_at(runs: &[TextRun], byte: usize) -> Option<usize> {
    let mut off = 0;
    let mut last = None;
    for (i, r) in runs.iter().enumerate() {
        let end = off + r.text.len();
        if byte < end || (byte == end && byte == off) {
            return Some(i);
        }
        if !r.text.is_empty() {
            last = Some(i);
            if byte == end {
                return last;
            }
        }
        off = end;
    }
    last.or((!runs.is_empty()).then_some(0))
}

/// Style for text typed over `start..end` (Illustrator: the first replaced character's style, or
/// the character before the caret), without a glyph choice ([`CharStyle::glyph_alternate`]):
/// typed characters take their default glyphs. In place of the leading of an inline graphic, which
/// can make room for its art, it has that of the nearest text before the graphic, else after it,
/// and Auto when there is none.
pub fn insertion_style(runs: &[TextRun], start: usize, end: usize) -> CharStyle {
    let mut off = 0;
    // The character at `start` (not the one before it).
    let replaced = runs.iter().position(|r| {
        off += r.text.len();
        start < off
    });
    let at = replaced.filter(|_| end > start).or_else(|| run_at(runs, start));
    let Some((at, run)) = at.and_then(|i| Some((i, runs.get(i)?))) else { return CharStyle::default() };
    let mut style = run.style.clone();
    if run.inline.is_some() {
        let (before, after) = runs.split_at(at);
        let text = |r: &&TextRun| r.inline.is_none() && !r.text.is_empty();
        style.leading = before.iter().rev().find(text).or_else(|| after.iter().find(text)).and_then(|r| r.style.leading);
    }
    style.glyph_alternate = None;
    style
}

/// Whether `family` and `face_style` name the font `style` asks for. They are its family and style
/// in any case, or other names of the same face.
pub fn names_font_of(style: &CharStyle, family: &str, face_style: &str) -> bool {
    if family.eq_ignore_ascii_case(&style.font_family) && face_style.eq_ignore_ascii_case(&style.font_style) {
        return true;
    }
    let db = crate::FontDb::global();
    // A composite font resolves to its base face, which is a different font.
    let face = |family: &str, style: &str| match db.resolve(family, style) {
        Some((face, crate::FontMatch::Exact)) if db.composite_font(family).is_none() => Some(face.id()),
        _ => None,
    };
    face(family, face_style).is_some_and(|id| face(&style.font_family, &style.font_style) == Some(id))
}

/// Sets the font for inserted text and clears its glyph choice. Keeps the retained face, version
/// and variable font settings when the requested family and style name the same font
/// ([`names_font_of`]).
pub fn with_insert_font(mut style: CharStyle, family: String, face_style: String) -> CharStyle {
    style.glyph_alternate = None;
    if !names_font_of(&style, &family, &face_style) {
        style.font_family = family;
        style.font_style = face_style;
        style.file_font_id = None;
        style.font_version = None;
        style.font_postscript = None;
        style.font_axes.clear();
    }
    style
}

/// Merge adjacent runs with equal styles and drop empty runs (keeping one run so the object
/// remembers its style). Inline graphic runs never merge: each stays one [`INLINE_CHAR`]; one
/// whose text is anything else (malformed input) becomes plain text. A run with a glyph choice
/// ([`CharStyle::glyph_alternate`]) is not merged into the run before it, and loses the choice
/// when its text does not start with the character the choice is for.
pub fn normalize(runs: &mut Vec<TextRun>) {
    let first_style = runs.first().map(|r| r.style.clone());
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len());
    for mut r in runs.drain(..) {
        if r.text.is_empty() {
            continue;
        }
        if r.inline.is_some() && !is_inline_text(&r.text) {
            r.inline = None;
        }
        if r.style.glyph_alternate.as_ref().is_some_and(|c| !r.text.starts_with(c.ch)) {
            r.style.glyph_alternate = None;
        }
        match out.last_mut() {
            Some(l) if l.style == r.style && l.inline.is_none() && r.inline.is_none() && r.style.glyph_alternate.is_none() => {
                l.text.push_str(&r.text)
            }
            _ => out.push(r),
        }
    }
    if out.is_empty() {
        out.push(TextRun { text: String::new(), style: first_style.unwrap_or_default(), inline: None });
    }
    *runs = out;
}

/// Split runs so that `byte` falls on a run boundary; returns the index of the run starting at
/// `byte` (== `runs.len()` at the end).
fn split_at(runs: &mut Vec<TextRun>, byte: usize) -> usize {
    let mut off = 0;
    for i in 0..runs.len() {
        let len = runs[i].text.len();
        if byte == off {
            return i;
        }
        if byte < off + len {
            let at = floor_char(&runs[i].text, byte - off);
            let tail = runs[i].text.split_off(at);
            // A glyph choice is for the run's first character, which stays in the head.
            let style = CharStyle { glyph_alternate: None, ..runs[i].style.clone() };
            // An inline graphic is one character: a split lands before it (`at` == 0), the empty
            // head is dropped by `normalize` and the tail keeps the graphic.
            let inline = runs[i].inline.clone();
            runs.insert(i + 1, TextRun { text: tail, style, inline });
            return i + 1;
        }
        off += len;
    }
    runs.len()
}

/// Replace `start..end` of the plain text with `insert`, styled like the replaced text (see
/// [`insertion_style`]). Offsets are clamped to char boundaries. Returns the caret after the
/// insertion.
pub fn replace_range(runs: &mut Vec<TextRun>, start: usize, end: usize, insert: &str) -> usize {
    let style = insertion_style(runs, start, end);
    replace_range_styled(runs, start, end, &[TextRun { text: insert.to_string(), style, inline: None }])
}

/// Replace `start..end` with styled runs (paste with formatting). Returns the caret after them.
pub fn replace_range_styled(runs: &mut Vec<TextRun>, start: usize, end: usize, insert: &[TextRun]) -> usize {
    let plain: String = runs.iter().map(|r| r.text.as_str()).collect();
    let (mut a, mut b) = (floor_char(&plain, start), floor_char(&plain, end));
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    // Taken before the splice: deleting all of the text leaves no run for `normalize` to take the
    // style from, and the next typed text would get the default one (#2119).
    let keep = insertion_style(runs, a, b);
    let i = split_at(runs, a);
    let j = split_at(runs, b);
    runs.splice(i..j, insert.iter().cloned());
    if runs.is_empty() {
        runs.push(TextRun { text: String::new(), style: keep, inline: None });
    }
    normalize(runs);
    a + insert.iter().map(|r| r.text.len()).sum::<usize>()
}

/// Apply `f` to the character style of `start..end`, splitting runs at the range ends.
pub fn style_range(runs: &mut Vec<TextRun>, start: usize, end: usize, mut f: impl FnMut(&mut CharStyle)) {
    let plain: String = runs.iter().map(|r| r.text.as_str()).collect();
    let (mut a, mut b) = (floor_char(&plain, start), floor_char(&plain, end));
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    if a == b {
        // Empty text: style the (single, empty) run so the next typed text uses it.
        if plain.is_empty() {
            for r in runs.iter_mut() {
                f(&mut r.style);
            }
        }
        return;
    }
    let i = split_at(runs, a);
    let j = split_at(runs, b);
    for r in &mut runs[i..j] {
        f(&mut r.style);
    }
    normalize(runs);
}

/// [`style_range`], leaving the runs as they were when `f` changes no style of the range. Splitting
/// a run that holds a glyph choice leaves two runs [`normalize`] doesn't join, which is no change
/// to the text.
pub fn restyle_range(runs: &mut Vec<TextRun>, start: usize, end: usize, mut f: impl FnMut(&mut CharStyle)) {
    let before = runs.clone();
    let mut changed = false;
    style_range(runs, start, end, |st| {
        let old = st.clone();
        f(st);
        changed |= *st != old;
    });
    if !changed {
        *runs = before;
    }
}

/// Take Insert Aki, Tsume, tracking and manual kerning off the hyphen at `at`, written where layout drew
/// one: the drawn one has none of them. Automatic kerning stays automatic.
pub fn clear_hyphen_spacing(runs: &mut Vec<TextRun>, at: usize) {
    restyle_range(runs, at, at + 1, |s| {
        (s.aki_left, s.aki_right, s.tsume, s.tracking) = (0.0, 0.0, 0.0, 0.0);
        s.kerning = s.kerning.map(|_| 0.0);
    });
}

/// Styled copy of `start..end` (for copy/cut with formatting).
pub fn slice_runs(runs: &[TextRun], start: usize, end: usize) -> Vec<TextRun> {
    let mut out = vec![];
    let mut off = 0;
    for r in runs {
        let (rs, re) = (off, off + r.text.len());
        let (a, b) = (start.max(rs), end.min(re));
        if a < b {
            let t = &r.text[floor_char(&r.text, a - rs)..floor_char(&r.text, b - rs)];
            if t.is_empty() {
                off = re;
                continue;
            }
            let mut style = r.style.clone();
            // A glyph choice is for the run's first character.
            if floor_char(&r.text, a - rs) > 0 {
                style.glyph_alternate = None;
            }
            out.push(TextRun { text: t.to_string(), style, inline: r.inline.clone() });
        }
        off = re;
    }
    out
}

/// Replace bytes `start..end` of `t`'s text with `insert`, or with `runs` when given. Its
/// paragraph attributes and ruby follow the edit ([`TextObject::splice_paras`],
/// [`TextObject::ruby_after_replace`]). Returns the caret after the insertion.
pub fn replace_text(t: &mut TextObject, start: usize, end: usize, insert: &str, runs: Option<&[TextRun]>) -> usize {
    let plain = t.plain_text();
    let (start, end) = (floor_char(&plain, start.min(end)), floor_char(&plain, start.max(end)));
    let styled: Option<String> = runs.map(|r| r.iter().map(|r| r.text.as_str()).collect());
    let inserted = styled.as_deref().unwrap_or(insert);
    t.splice_paras(start, end, inserted);
    let caret = match runs {
        Some(r) => replace_range_styled(&mut t.runs, start, end, r),
        None => replace_range(&mut t.runs, start, end, insert),
    };
    t.ruby_after_replace(start, end, inserted.len());
    caret
}

/// Copy bytes `start..end` of `t`'s text with the attributes of the paragraphs they touch and the
/// ruby whose base characters are all among them.
pub fn copy_range(t: &TextObject, start: usize, end: usize) -> TypeFragment {
    let plain = t.plain_text();
    let (a, b) = (floor_char(&plain, start.min(end)), floor_char(&plain, start.max(end)));
    TypeFragment {
        runs: slice_runs(&t.runs, a, b),
        paras: t.paragraphs_in(a, b).map(|i| t.para_at(i).clone()).collect(),
        ruby: t
            .ruby
            .iter()
            .filter(|r| a <= r.start && r.start < r.end && r.end <= b)
            .map(|r| RubySpan { start: r.start - a, end: r.end - a, ..r.clone() })
            .collect(),
    }
}

/// Whether text stands before and after bytes `a..b` of `t` (plain text `plain`) in the paragraphs
/// they start and end in. `continues`: as [`paste_range`].
fn joins(t: &TextObject, plain: &str, a: usize, b: usize, continues: bool) -> (bool, bool) {
    let before = if a == 0 { t.first_para_continues } else { plain.as_bytes().get(a - 1) != Some(&b'\n') };
    let after = if b == plain.len() { continues } else { plain.as_bytes().get(b) != Some(&b'\n') };
    (before, after)
}

/// For each paragraph of the text `pasted`, whether it takes the attributes of the paragraph it
/// joins, with text that stands `before` and `after` it ([`joins`]), and not its own.
fn joined(pasted: &str, (before, after): (bool, bool)) -> Vec<bool> {
    let paragraphs = 1 + pasted.bytes().filter(|&c| c == b'\n').count();
    let last = after || (paragraphs > 1 && pasted.ends_with('\n'));
    (0..paragraphs).map(|i| (i == 0 && before) || (i + 1 == paragraphs && last)).collect()
}

/// For each paragraph of the copied text `pasted`, whether [`paste_range`] over bytes `start..end`
/// of `t` leaves its own attributes out.
pub fn joined_paragraphs(t: &TextObject, start: usize, end: usize, pasted: &str, continues: bool) -> Vec<bool> {
    let plain = t.plain_text();
    let (a, b) = (floor_char(&plain, start.min(end)), floor_char(&plain, start.max(end)));
    joined(pasted, joins(t, &plain, a, b, continues))
}

/// Replace bytes `start..end` of `t`'s text with the copied `f`. A pasted paragraph keeps its own
/// attributes unless it joins text of the paragraph it is pasted into, which keeps that
/// paragraph's: the first pasted one when text stands before it, the last one when text stands
/// after it (or, pasted after a paragraph, when it holds no text). `continues`: the last
/// paragraph of `t` goes on in the next frame of its story. Pasted ruby replaces ruby over the
/// same characters. Returns the caret after the paste.
pub fn paste_range(t: &mut TextObject, start: usize, end: usize, f: &TypeFragment, continues: bool) -> usize {
    let plain = t.plain_text();
    let (a, b) = (floor_char(&plain, start.min(end)), floor_char(&plain, start.max(end)));
    let (joins_before, joins_after) = joins(t, &plain, a, b, continues);
    // Text after a replaced range that reaches into a later paragraph keeps that paragraph's
    // attributes, unless the paste joins it to text before the range.
    let replaced = t.paragraphs_in(a, b);
    let after = (replaced.len() > 1 && joins_after).then(|| t.para_at(replaced.end - 1).clone());
    let pasted = f.text();
    let caret = replace_text(t, a, b, "", Some(&f.runs));
    // One entry per paragraph of the pasted text; any other number is not this text's.
    let joined = joined(&pasted, (joins_before, joins_after));
    if f.paras.len() == joined.len() {
        let first = t.paragraphs_in(a, a).start;
        let mut styles = t.paragraph_styles();
        for (i, ((own, copied), &joins)) in styles.iter_mut().skip(first).zip(&f.paras).zip(&joined).enumerate() {
            let last = i + 1 == joined.len();
            if !joins {
                own.clone_from(copied);
            } else if let Some(after) = after.as_ref().filter(|_| last && (i > 0 || !joins_before)) {
                own.clone_from(after);
            }
        }
        t.set_paragraph_styles(styles);
    }
    let ruby = f.ruby.iter().filter(|r| r.start < r.end && r.end <= pasted.len());
    let ruby: Vec<RubySpan> = ruby.map(|r| RubySpan { start: r.start + a, end: r.end + a, ..r.clone() }).collect();
    t.ruby.retain(|old| !ruby.iter().any(|new| new.start < old.end && old.start < new.end));
    t.ruby.extend(ruby);
    t.normalize_ruby();
    caret
}

/// Apply `f` to the character styles of the bytes `start..end` of `runs`, a paragraph at a time: it
/// gets the byte of the first character, `key` of the paragraph's index and the style of its
/// characters, and returns their new style, or `None` to keep them. Characters of one style whose
/// paragraphs have equal keys are asked for once, and a run is split only where its characters end
/// up in different styles. The break at a paragraph's end is one of its characters. Text of no
/// bytes asks for the style it keeps. Returns whether a style changed.
pub fn restyle_paragraphs<K: PartialEq>(
    runs: &mut Vec<TextRun>,
    start: usize,
    end: usize,
    key: impl Fn(usize) -> K,
    mut f: impl FnMut(usize, &K, &CharStyle) -> Option<CharStyle>,
) -> bool {
    let mut changed = false;
    if runs_len(runs) == 0 {
        for r in runs.iter_mut() {
            if let Some(st) = f(0, &key(0), &r.style).filter(|st| *st != r.style) {
                r.style = st;
                changed = true;
            }
        }
        return changed;
    }
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len());
    let (mut off, mut para) = (0, 0);
    for mut run in std::mem::take(runs) {
        let len = run.text.len();
        let (a, b) = (floor_char(&run.text, start.saturating_sub(off)), floor_char(&run.text, end.saturating_sub(off)));
        let run_start = off;
        off += len;
        // The pieces of the run by where they end, each with its new style.
        let mut pieces: Vec<(usize, Option<CharStyle>)> = vec![];
        let mut last: Option<Option<K>> = None;
        let mut at = 0;
        while at < len {
            let line = run.text.get(at..).and_then(|s| s.find('\n')).map_or(len, |i| at + i + 1);
            let to = [a, b].into_iter().filter(|&x| x > at).fold(line, usize::min);
            let k = (a <= at && at < b).then(|| key(para));
            if last.as_ref() != Some(&k) {
                let style = k.as_ref().and_then(|k| f(run_start + at, k, &run.style)).filter(|st| *st != run.style);
                match pieces.last_mut() {
                    Some(p) if p.1 == style => p.0 = to,
                    _ => pieces.push((to, style)),
                }
                last = Some(k);
            } else if let Some(p) = pieces.last_mut() {
                p.0 = to;
            }
            para += usize::from(to == line && run.text.as_bytes().get(to - 1) == Some(&b'\n'));
            at = to;
        }
        changed |= pieces.iter().any(|(_, st)| st.is_some());
        if pieces.len() < 2 {
            if let Some((_, Some(st))) = pieces.pop() {
                run.style = st;
            }
            out.push(run);
            continue;
        }
        let mut from = 0;
        for (to, style) in pieces {
            let mut style = style.unwrap_or_else(|| run.style.clone());
            if from > 0 {
                // A glyph choice is for the run's first character.
                style.glyph_alternate = None;
            }
            out.push(TextRun::new(run.text.get(from..to).unwrap_or_default(), style));
            from = to;
        }
    }
    *runs = out;
    if changed {
        normalize(runs);
    }
    changed
}

/// The paragraph styles that the characters around an edit are in before it, so that afterwards
/// they take the character attributes of the paragraph style they are then in
/// ([`vectorcraft_doc::TextStyleDef::char_attrs`]).
pub struct ParagraphEdit {
    start: usize,
    /// The style names of the paragraph before the edited bytes, of the one whose look the inserted
    /// text takes ([`insertion_style`]), and of the one after the edited bytes.
    head: Option<String>,
    sampled: Option<String>,
    tail: Option<String>,
}

impl ParagraphEdit {
    /// Before bytes `start..end` of `t`'s text are replaced.
    pub fn of(t: &TextObject, start: usize, end: usize) -> Self {
        let plain = t.plain_text();
        let (a, b) = (floor_char(&plain, start.min(end)), floor_char(&plain, start.max(end)));
        let name = |i: usize| t.para_at(i).style_name.clone();
        let paras = t.paragraphs_in(a, b);
        // Text typed at the start of a paragraph takes the look of the break before it.
        let sampled = if a == b { t.paragraphs_in(prev_char(&plain, a), a).start } else { paras.start };
        Self { start: a, head: name(paras.start), sampled: name(sampled), tail: name(paras.end - 1) }
    }

    /// `st`, the look sampled for text put in place of the edited bytes, in the paragraph the text goes
    /// into: at the start of a paragraph the look comes from the one before. `styles` is called only
    /// where the two are in different styles.
    pub fn inserted(&self, st: CharStyle, styles: impl FnOnce() -> TypeStyles) -> CharStyle {
        follow_insertion_style(st, self.sampled.as_deref(), self.head.as_deref(), styles)
    }

    /// After the edit, which left the caret at `caret`: the characters before it, after it and, with
    /// `plain`, the inserted ones (their look came from the text around them, not with them) follow
    /// the style of the paragraph they are in now. Their character styles and overrides stay. Text
    /// that `plain` leaves empty keeps the look that type typed in it takes, which follows too.
    /// Without character attributes in a paragraph style of `styles`, nothing changes.
    pub fn follow(self, t: &mut TextObject, caret: usize, plain: bool, styles: &TypeStyles) {
        if !styles.holds_chars() {
            return;
        }
        let text = t.plain_text();
        let (start, caret) = (floor_char(&text, self.start), floor_char(&text, caret));
        let first = text.get(..start).and_then(|s| s.rfind('\n')).map_or(0, |i| i + 1);
        let last = text.get(caret..).and_then(|s| s.find('\n')).map_or(text.len(), |i| caret + i + 1);
        let mut changes = TypeChanges::new(styles.clone(), styles.clone());
        let inserted = (start, if plain { caret } else { start }, self.sampled, plain && text.is_empty());
        let TextObject { runs, para, paras, .. } = t;
        for (a, b, from, empty) in [(first, start, self.head, false), inserted, (caret, last, self.tail, false)] {
            if a >= b && !empty {
                continue;
            }
            let from = from.as_deref();
            let now = |i: usize| paras.get(i).or(paras.last()).unwrap_or(&*para).style_name.as_deref();
            restyle_paragraphs(runs, a, b, now, |_, to, st| if *to == from { None } else { changes.follow(from, *to, st) });
        }
    }
}

/// `st`, the look of text in the paragraph style `from`, in the paragraph style `to`. `styles` is called
/// only where the two differ.
fn follow_insertion_style(st: CharStyle, from: Option<&str>, to: Option<&str>, styles: impl FnOnce() -> TypeStyles) -> CharStyle {
    if from == to {
        return st;
    }
    let styles = styles();
    if !styles.holds_chars() {
        return st;
    }
    TypeChanges::new(styles.clone(), styles).follow(from, to, &st).unwrap_or(st)
}

/// The look of text typed over `start..end` of `t`'s text: [`insertion_style`]'s, in the style of the
/// paragraph the text goes into ([`ParagraphEdit::inserted`]).
pub fn typed_style(t: &TextObject, start: usize, end: usize, styles: impl FnOnce() -> TypeStyles) -> CharStyle {
    ParagraphEdit::of(t, start, end).inserted(insertion_style(&t.runs, start, end), styles)
}

/// The look of text that `type.insert` adds after all of `t`'s text: the last run's, and after a last
/// paragraph break, where the text starts an empty paragraph, in the style of that paragraph.
pub fn appended_style(t: &TextObject, styles: impl FnOnce() -> TypeStyles) -> CharStyle {
    let own = t.runs.last().map_or_else(CharStyle::default, |run| run.style.clone());
    if t.paras.len() < 2 || !t.runs.iter().rev().find(|run| !run.text.is_empty()).is_some_and(|run| run.text.ends_with('\n')) {
        return own;
    }
    // The last break belongs to the paragraph just before the final empty one.
    let last = t.paragraph_count() - 1;
    let from = t.para_at(last - 1).style_name.as_deref();
    let to = t.para_at(last).style_name.as_deref();
    follow_insertion_style(own, from, to, styles)
}

/// [`replace_text`] with plain text, whose characters, and those the edit moves into another
/// paragraph, follow the paragraph style they are then in ([`ParagraphEdit`]).
pub fn replace_plain(t: &mut TextObject, start: usize, end: usize, insert: &str, styles: &TypeStyles) -> usize {
    let edit = ParagraphEdit::of(t, start, end);
    let caret = replace_text(t, start, end, insert, None);
    edit.follow(t, caret, true, styles);
    caret
}

/// What [`replace_styled`] puts in the place of the bytes it replaces.
#[derive(Default)]
pub struct Replacement<'a> {
    /// The text, in the look of the text around it, when there are no `runs`.
    pub insert: &'a str,
    pub runs: Option<&'a [TextRun]>,
    /// The attributes of each paragraph the new text is in. Without them, a split paragraph's new
    /// one continues its style and a merge keeps the first paragraph's.
    pub paras: Option<Vec<ParaStyle>>,
    /// All the ruby of the text after the edit. Without it, the ruby moves with the text.
    pub ruby: Option<Vec<RubySpan>>,
}

/// The edit `text.editRange` makes: [`replace_text`] with `new`, after which the characters follow
/// the paragraph style they are then in, those of `new.runs` excepted ([`ParagraphEdit`]). The Type
/// tool keeps its session's text by the same edit.
pub fn replace_styled(t: &mut TextObject, start: usize, end: usize, new: Replacement<'_>, styles: &TypeStyles) -> usize {
    let edit = ParagraphEdit::of(t, start, end);
    let caret = replace_text(t, start, end, new.insert, new.runs);
    if let Some(paras) = new.paras {
        let first = t.paragraphs_in(edit.start, edit.start).start;
        let mut own = t.paragraph_styles();
        for (own, mut given) in own.iter_mut().skip(first).zip(paras) {
            given.keep_spacing_in_range();
            *own = given;
        }
        t.set_paragraph_styles(own);
    }
    // No runs bring no look of their own.
    edit.follow(t, caret, new.runs.is_none_or(<[TextRun]>::is_empty), styles);
    if let Some(ruby) = new.ruby {
        t.ruby = ruby;
        t.normalize_ruby();
    }
    caret
}

/// [`replace_plain`] of each of the byte ranges `edits` of `t`'s text, in ascending order. They go
/// in that order so that characters joined to an earlier paragraph follow its style from their own
/// one. From the last edit back they would pass through the styles of the paragraphs between, and an
/// override equal to one of those would be taken for the style's value. The inserted texts hold no
/// paragraph break: after one, each edit would hand the first paragraph's style on to the next.
pub fn replace_plain_each(t: &mut TextObject, edits: &[(usize, usize, &str)], styles: &TypeStyles) {
    let plain = t.plain_text();
    let mut done = 0;
    let mut places = Vec::with_capacity(edits.len());
    for &(start, end, insert) in edits {
        // Bytes an earlier range already took are not there to replace.
        let a = floor_char(&plain, start).max(done);
        done = floor_char(&plain, end).max(a);
        places.push((a, done, insert));
    }
    // Text left empty keeps the look of its first character, as after one deletion of all of it.
    if places.iter().all(|p| p.2.is_empty()) && places.iter().map(|(a, b, _)| b - a).sum::<usize>() == plain.len() {
        replace_plain(t, 0, plain.len(), "", styles);
        return;
    }
    let (mut removed, mut added) = (0, 0);
    for (a, b, insert) in places {
        replace_plain(t, a - removed + added, b - removed + added, insert, styles);
        removed += b - a;
        added += insert.len();
    }
}

// ---------- navigation on plain text ----------

pub fn prev_char(s: &str, i: usize) -> usize {
    let i = floor_char(s, i);
    s[..i].char_indices().next_back().map(|(k, _)| k).unwrap_or(0)
}

pub fn next_char(s: &str, i: usize) -> usize {
    let i = floor_char(s, i);
    s[i..].chars().next().map(|c| i + c.len_utf8()).unwrap_or(s.len())
}

/// Does the character at byte `i` of `s` start a line by itself: the first character of the text,
/// of a paragraph, or after a forced line break (U+2028)?
pub fn starts_line(s: &str, i: usize) -> bool {
    i == 0 || s.get(..i).is_some_and(|before| before.ends_with(['\n', '\u{2028}']))
}

/// The character whose kerning the Type tool's caret at byte `i` of `s` sets (the Kerning field,
/// Alt+arrows, Reset Tracking and Kerning), and whether that kerning is the space before it
/// ([`vectorcraft_doc::CharStyle::kerning_before`]) or after it
/// ([`vectorcraft_doc::CharStyle::kerning`]). Inside a line it is the space after the character
/// before the caret. At the start of a line ([`starts_line`]) no character on the line comes before
/// the caret, so it is the space before the character after it (#5111). None at the start of an
/// empty line, where no character follows either.
pub fn caret_kerning_target(s: &str, i: usize) -> Option<(Range<usize>, bool)> {
    let i = floor_char(s, i);
    if !starts_line(s, i) {
        return Some((prev_char(s, i)..i, false));
    }
    let c = s.get(i..)?.chars().next()?;
    (c != '\n' && c != '\u{2028}').then(|| (i..i + c.len_utf8(), true))
}

/// The start of the grapheme cluster before `i` (Left arrow): a Thai consonant with its vowel and
/// tone marks, an accented letter or an emoji sequence is passed over whole.
pub fn prev_cluster(s: &str, i: usize) -> usize {
    use unicode_segmentation::GraphemeCursor;
    let i = floor_char(s, i);
    GraphemeCursor::new(i, s.len(), true).prev_boundary(s, 0).ok().flatten().unwrap_or(0)
}

/// The end of the grapheme cluster at `i` (Right arrow, Delete): see [`prev_cluster`].
pub fn next_cluster(s: &str, i: usize) -> usize {
    use unicode_segmentation::GraphemeCursor;
    let i = floor_char(s, i);
    GraphemeCursor::new(i, s.len(), true).next_boundary(s, 0).ok().flatten().unwrap_or(s.len())
}

/// Where each grapheme cluster of `s` starts, in order: the places [`next_cluster`] stops at, read in
/// one pass.
pub fn cluster_starts(s: &str) -> impl Iterator<Item = usize> + '_ {
    use unicode_segmentation::UnicodeSegmentation;
    s.grapheme_indices(true).map(|(i, _)| i)
}

/// Part of a word: a letter, digit or mark (Thai vowel and tone marks, combining accents), an
/// underscore or an apostrophe.
fn is_word_char(c: char) -> bool {
    use unicode_general_category::{GeneralCategory as G, get_general_category};
    c.is_alphanumeric() || matches!(c, '_' | '\'' | '’') || matches!(get_general_category(c), G::NonspacingMark | G::SpacingMark | G::EnclosingMark)
}

/// Is byte `b` of `s` (with `breaks`, its [`crate::shape::unspaced_word_breaks`]) a boundary
/// between two words of Thai, Lao, Khmer or Myanmar, which no space separates?
fn inner_word_break(s: &str, breaks: &[usize], b: usize) -> bool {
    use crate::shape::is_unspaced_script;
    breaks.binary_search(&b).is_ok()
        && s.get(b..).and_then(|t| t.chars().next()).is_some_and(is_unspaced_script)
        && s.get(..b).and_then(|t| t.chars().next_back()).is_some_and(is_unspaced_script)
}

/// Start of the previous word (Cmd/Alt+Left). Thai (Lao, Khmer, Myanmar) words end where their
/// script's word boundaries are, spaces or not.
pub fn prev_word(s: &str, i: usize) -> usize {
    let i = floor_char(s, i);
    let breaks = crate::shape::unspaced_word_breaks(s);
    let chars: Vec<(usize, char)> = s[..i].char_indices().collect();
    let mut k = chars.len();
    while k > 0 && !is_word_char(chars[k - 1].1) {
        k -= 1;
    }
    let end = k;
    while k > 0 && is_word_char(chars[k - 1].1) && !(k < end && inner_word_break(s, &breaks, chars[k].0)) {
        k -= 1;
    }
    chars.get(k).map(|c| c.0).unwrap_or(i)
}

/// End of the next word (Cmd/Alt+Right): see [`prev_word`].
pub fn next_word(s: &str, i: usize) -> usize {
    let i = floor_char(s, i);
    let breaks = crate::shape::unspaced_word_breaks(s);
    let mut it = s[i..].char_indices().peekable();
    while it.peek().is_some_and(|(_, c)| !is_word_char(*c)) {
        it.next();
    }
    let start = it.peek().map(|(k, _)| i + k);
    while it.peek().is_some_and(|(k, c)| is_word_char(*c) && !(Some(i + k) != start && inner_word_break(s, &breaks, i + k))) {
        it.next();
    }
    it.peek().map(|(k, _)| i + k).unwrap_or(s.len())
}

/// The word (or run of spaces / single punctuation) at `i` (double-click selection).
pub fn word_at(s: &str, i: usize) -> Range<usize> {
    let i = floor_char(s, i);
    let (next, prev) = (s[i..].chars().next(), s[..i].chars().next_back());
    // At a word's end, the word wins over the following space or punctuation.
    let (c, at) = match (next, prev) {
        (Some(n), Some(p)) if !is_word_char(n) && is_word_char(p) => (p, i - p.len_utf8()),
        (Some(n), _) => (n, i),
        (None, Some(p)) => (p, i - p.len_utf8()),
        (None, None) => return i..i,
    };
    let class = |c: char| {
        if is_word_char(c) {
            0
        } else if c.is_whitespace() && c != '\n' {
            1
        } else {
            2
        }
    };
    let k = class(c);
    if k == 2 {
        return at..at + c.len_utf8();
    }
    // Thai (Lao, Khmer, Myanmar) words also end where their script's word boundaries are.
    let breaks = if k == 0 { crate::shape::unspaced_word_breaks(s) } else { vec![] };
    let mut a = at;
    for (p, d) in s[..at].char_indices().rev() {
        if class(d) != k || inner_word_break(s, &breaks, a) {
            break;
        }
        a = p;
    }
    let mut b = at;
    for (p, d) in s[at..].char_indices() {
        if class(d) != k || (b > at && inner_word_break(s, &breaks, b)) {
            break;
        }
        b = at + p + d.len_utf8();
    }
    a..b
}

/// The paragraph containing `i`, excluding its `\n` (triple-click selection).
pub fn paragraph_at(s: &str, i: usize) -> Range<usize> {
    let i = floor_char(s, i);
    let a = s[..i].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let b = s[i..].find('\n').map(|p| i + p).unwrap_or(s.len());
    a..b
}
