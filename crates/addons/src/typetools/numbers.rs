//! The numbers that Number Text writes, and where it writes them.

use craft_geom::Rect;
use vectorcraft_doc::{CharStyle, NodeId, TextObject, TextRun};
use vectorcraft_text::edit;
use vectorcraft_text::retype::is_combining_mark;

/// The byte ranges of `text` a number replaces: each run of ASCII digits, with any `.` or `,`
/// followed by more digits inside it, and a `-` before it that does not follow a letter or digit.
pub fn number_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let signed = i > 0 && b[i - 1] == b'-' && !text[..i - 1].chars().rev().find(|c| !is_combining_mark(*c)).is_some_and(char::is_alphanumeric);
        let start = if signed { i - 1 } else { i };
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        while i + 1 < b.len() && matches!(b[i], b'.' | b',') && b[i + 1].is_ascii_digit() {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        out.push((start, i));
    }
    out
}

/// `ids` in rows (top to bottom, each row left to right) or columns (left to right, each top to
/// bottom), by the centres of `bounds`. Objects whose centres are within half the median height
/// (width for columns) of a row's first object share its row.
pub fn by_position(ids: Vec<(NodeId, Rect)>, rows: bool) -> Vec<NodeId> {
    let along = |r: &Rect| if rows { r.center().y } else { r.center().x };
    let across = |r: &Rect| if rows { r.center().x } else { r.center().y };
    let mut sizes: Vec<f64> = ids.iter().map(|(_, r)| if rows { r.height() } else { r.width() }).collect();
    sizes.sort_by(f64::total_cmp);
    let n = sizes.len();
    let median = match n {
        0 | 1 => 0.0,
        _ if n.is_multiple_of(2) => (sizes[n / 2 - 1] + sizes[n / 2]) / 2.0,
        _ => sizes[n / 2],
    };
    let tolerance = median / 2.0;
    let mut ids = ids;
    ids.sort_by(|a, b| along(&a.1).total_cmp(&along(&b.1)));
    let mut out = Vec::with_capacity(ids.len());
    let mut row: Vec<(NodeId, Rect)> = vec![];
    for item in ids {
        if row.first().is_some_and(|first| along(&item.1) - along(&first.1) > tolerance) {
            row.sort_by(|a, b| across(&a.1).total_cmp(&across(&b.1)));
            out.extend(row.drain(..).map(|(id, _)| id));
        }
        row.push(item);
    }
    row.sort_by(|a, b| across(&a.1).total_cmp(&across(&b.1)));
    out.extend(row.into_iter().map(|(id, _)| id));
    out
}

/// One replacement in a text: its start and end bytes and the number that goes there.
pub type Edit = (usize, usize, String);

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// How many times Make Numbers Sequence has gone over a type object's text or style runs on this
    /// thread: once to build the text an object would read, and once for each part of the object it
    /// changes, however many numbers the text holds.
    static TEXT_PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The passes over text that this thread has counted ([`note_text_pass`]).
#[cfg(any(test, feature = "test-access"))]
pub fn text_passes() -> u64 {
    TEXT_PASSES.get()
}

/// Counts one pass over a type object's text or style runs.
#[cfg(any(test, feature = "test-access"))]
pub fn note_text_pass() {
    TEXT_PASSES.set(TEXT_PASSES.get().saturating_add(1));
}

/// Makes `changes` (from the last to the first, as the command finds them) in `t`, with the
/// paragraphs, style runs and ruby that replacing each range by itself with
/// [`edit::replace_range`] would give, in one pass over each.
pub fn apply(t: &mut TextObject, changes: &[Edit]) {
    if changes.len() < 2 || !t.ruby.is_empty() || t.runs.iter().any(|r| r.inline.is_some()) || {
        let text = t.plain_text();
        changes.iter().any(|(a, b, n)| n.contains('\n') || text.get(*a..*b).is_none_or(|s| s.contains('\n')))
    } {
        // One change (a whole text), one that adds or removes paragraphs, or text with ruby or
        // inline art, whose spans each replacement moves or drops in turn.
        for (a, b, n) in changes {
            #[cfg(any(test, feature = "test-access"))]
            note_text_pass();
            t.splice_paras(*a, *b, n);
            edit::replace_range(&mut t.runs, *a, *b, n);
            t.ruby_after_replace(*a, *b, n.len());
        }
        return;
    }
    // Changes inside paragraphs leave every paragraph's style where it is: one splice sets the
    // paragraph list as each of them would.
    if let Some((a, b, n)) = changes.first() {
        t.splice_paras(*a, *b, n);
    }
    replace_runs(&mut t.runs, changes);
}

/// The runs with each range of `changes` replaced by its number in the style of the range's first
/// character, without a glyph choice, as [`edit::replace_range`] gives it.
fn replace_runs(runs: &mut Vec<TextRun>, changes: &[Edit]) {
    #[cfg(any(test, feature = "test-access"))]
    note_text_pass();
    let old = std::mem::take(runs);
    let mut out: Vec<TextRun> = Vec::with_capacity(old.len());
    let mut pending = changes.iter().rev().peekable();
    // Where the run starts and where the last replaced range ends.
    let (mut off, mut cut) = (0, 0);
    for r in old {
        let (start, end) = (off, off + r.text.len());
        off = end;
        // The run's style without a glyph choice, for pieces that start inside it and numbers.
        let plain = CharStyle { glyph_alternate: None, ..r.style.clone() };
        // A piece of the run from `a` to `b`: one that starts inside it has no glyph choice.
        let piece = |out: &mut Vec<TextRun>, a: usize, b: usize| {
            let style = if a == start { &r.style } else { &plain };
            push(out, r.text.get(a - start..b - start).unwrap_or_default(), style);
        };
        let mut pos = start.max(cut).min(end);
        while let Some((a, b, n)) = pending.next_if(|(a, _, _)| *a < end) {
            if pos < *a {
                piece(&mut out, pos, *a);
            }
            push(&mut out, n, &plain);
            cut = *b;
            pos = cut.min(end);
        }
        if pos < end {
            piece(&mut out, pos, end);
        }
    }
    edit::normalize(&mut out);
    *runs = out;
}

/// Adds `text` in `style` to the end of `out`, onto the last run when it has the same style, so a
/// style is copied once for each change of style rather than once for each number.
fn push(out: &mut Vec<TextRun>, text: &str, style: &CharStyle) {
    match out.last_mut() {
        Some(last) if last.style == *style && last.inline.is_none() && style.glyph_alternate.is_none() => last.text.push_str(text),
        _ => out.push(TextRun { text: text.to_string(), style: style.clone(), inline: None }),
    }
}
