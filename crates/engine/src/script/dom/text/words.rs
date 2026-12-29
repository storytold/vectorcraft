//! `removeAll()` on the `words` of a text frame, a text range and a story, as the help page
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Words/> describes it.
//!
//! VectorCraft's own rules, which the help page does not state:
//! - The words are deleted, and the white space between them stays with its own attributes: spaces,
//!   tabs, forced line breaks and paragraph breaks, each paragraph with the attributes it has. The
//!   text is then what `remove()` on each word leaves.
//! - A range made before keeps its place: a word's range is empty where the word was, and a range of
//!   the white space still holds it.
//! - Ruby goes with the words it is over, and stays when some of them stay.
//! - Each frame is edited once, however many words it holds. A frame that holds none of the words is
//!   not edited, so it can be hidden or locked.

use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_doc::{RubySpan, TextObject};
use vectorcraft_js::{Data, HostError};
use vectorcraft_text::edit;

use super::super::{Answer, Host, Item, STALE_ITEM, with_doc};
use super::edits::one_step;
use super::threads::{self, StorySpan};
use super::{How, Index, STALE_RANGE, Span, edit_text, record, refuse_protected, resolve, text_of, touched};
use crate::NodeId;

/// The stretches of text one edit took out, in order: where each starts and ends in the text before
/// the edit, and how much text the ones before it held.
pub(super) struct Gaps(Vec<(usize, usize, usize)>);

impl Gaps {
    fn new(spans: impl Iterator<Item = (usize, usize)>) -> Self {
        let mut before = 0;
        let gap = |(start, end): (usize, usize)| {
            let gap = (start, end, before);
            before += end - start;
            gap
        };
        Self(spans.map(gap).collect())
    }

    pub(super) fn count(&self) -> usize {
        self.0.len()
    }

    /// Where the edit takes the offset `v`: one inside a stretch goes to where the stretch was.
    pub(super) fn moved(&self, v: usize) -> usize {
        let i = self.0.partition_point(|&(start, _, _)| start < v);
        let last = i.checked_sub(1).and_then(|i| self.0.get(i));
        last.map_or(v, |&(start, end, before)| v - before - (v.min(end) - start))
    }
}

/// The words a call deletes, and the text from the first to the last of them.
struct Cut {
    /// Where the first word starts, and the length up to the end of the last, in UTF-16 units.
    at: usize,
    units: usize,
    /// The same text in bytes.
    from: usize,
    to: usize,
    /// The white space that stays of it.
    kept: String,
    gaps: Rc<Gaps>,
}

/// The words `s..e` touches, or `None` when it touches none. The run is charged for the text read.
fn cut(h: &Host, index: &Index, s: usize, e: usize) -> std::result::Result<Option<Cut>, HostError> {
    let words = index.words.get(touched(&index.words, s, e)).unwrap_or_default();
    let (Some(&(at, _)), Some(&(_, end))) = (words.first(), words.last()) else { return Ok(None) };
    let (from, to) = (index.byte(at, false), index.byte(end, true));
    h.charge_call((to - from) as u64)?;
    let kept = white_space(&index.text[from..to]);
    Ok(Some(Cut { at, units: end - at, from, to, kept, gaps: Rc::new(Gaps::new(words.iter().copied())) }))
}

fn white_space(text: &str) -> String {
    text.chars().filter(|c| c.is_whitespace()).collect()
}

/// The parameters of the `text.editRange` that deletes the words in bytes `a..b` of the text of the
/// frame `id`, or `None` when there are none. The white space is given back in its own character and
/// paragraph attributes.
fn without_words(t: &TextObject, id: NodeId, a: usize, b: usize) -> Option<Value> {
    let text = t.plain_text();
    let part = text.get(a..b)?;
    let a = a + part.len() - part.trim_start().len();
    let part = part.trim();
    if part.is_empty() {
        return None;
    }
    let b = a + part.len();
    let kept = white_space(part);
    let mut params = json!({"id": id.0, "start": a, "end": b, "insert": kept});
    if !kept.is_empty() {
        let mut runs = edit::slice_runs(&t.runs, a, b);
        for run in &mut runs {
            run.text.retain(char::is_whitespace);
        }
        edit::normalize(&mut runs);
        params["runs"] = json!(runs);
    }
    // Paragraphs that are all alike stay so, unless a list gives them a number.
    if kept.contains('\n') && !(t.paras.is_empty() && t.para.list.is_none_or(|l| l.start.is_none())) {
        let paras: Vec<_> = t.paragraphs_in(a, b).map(|i| t.para_at(i)).collect();
        params["paras"] = json!(paras);
    }
    if !t.ruby.is_empty() {
        let mut at = a;
        let words = part.split_inclusive(char::is_whitespace).filter_map(|piece| {
            let start = at;
            at += piece.len();
            let word = piece.trim_end();
            (!word.is_empty()).then_some((start, start + word.len()))
        });
        let gaps = Gaps::new(words);
        let now = format!("{}{kept}{}", &text[..a], &text[b..]);
        let has_word = |text: &str, start: usize, end: usize| text.get(start..end).is_some_and(|base| !base.trim().is_empty());
        let moved = |r: &RubySpan| {
            let (start, end) = (gaps.moved(r.start), gaps.moved(r.end));
            let stays = has_word(&now, start, end) || !has_word(&text, r.start, r.end);
            stays.then(|| RubySpan { start, end, ..r.clone() })
        };
        let ruby: Vec<RubySpan> = t.ruby.iter().filter_map(moved).collect();
        params["ruby"] = json!(ruby);
    }
    Some(params)
}

/// Deletes the words in bytes `a..b` of the text of the frame `item`, as one `text.editRange`.
fn edit_frame(h: &Host, item: Item, a: usize, b: usize) -> std::result::Result<(), HostError> {
    let params = with_doc(h, item.doc, |_, st| {
        let t = text_of(st, item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        without_words(t, item.id, a, b).ok_or_else(|| HostError::Error(STALE_RANGE.into()))
    })?;
    edit_text(h, item, "text.editRange", &params)?;
    Ok(())
}

/// `removeAll()` on the words of a frame's text.
pub(super) fn remove_all(h: &Host, r: Span) -> Answer {
    let (index, s, e, _) = resolve(h, r)?;
    if let Some(c) = cut(h, &index, s, e)? {
        edit_frame(h, r.item, c.from, c.to)?;
        record(h, r.item, &index, c.at, c.units, &c.kept, How::Cut(&c.gaps))?;
    }
    Ok(Data::Undefined)
}

/// `removeAll()` on the words of a story of two or more frames: a frame at a time from the end, as
/// [`threads::replace`] edits them, all of them or none, as one undo step. Throws `Cannot edit`, with
/// nothing changed, when a frame that holds some of the words is protected.
pub(super) fn remove_all_of_story(h: &Host, r: StorySpan) -> Answer {
    let (index, s, e, _) = threads::resolve(h, r)?;
    let Some(c) = cut(h, &index, s, e)? else { return Ok(Data::Undefined) };
    let frame = |id: NodeId| Item { doc: r.story.doc, id };
    // Whether the frame that holds bytes `x..y` of the story has some of the words before `end`.
    let holds = |x: usize, y: usize, end: usize| index.text.get(x.max(c.from)..y.min(end)).is_some_and(|text| !text.trim().is_empty());
    for (id, x, y) in threads::frame_spans(h, r.story)? {
        if holds(x, y, c.to) {
            refuse_protected(h, frame(id), "TextFrame")?;
        }
    }
    one_step(h, r.story, |h| {
        // The text before the frame that was edited last is still the text of `index`.
        let mut end = c.to;
        loop {
            let spans = threads::frame_spans(h, r.story)?;
            let Some(&(id, x, y)) = spans.iter().rev().find(|&&(_, x, y)| holds(x, y, end)) else { return Ok(()) };
            let from = x.max(c.from);
            edit_frame(h, frame(id), from - x, y.min(end) - x)?;
            end = from;
        }
    })?;
    threads::record(h, r.story, &index, c.at, c.units, &c.kept, How::Cut(&c.gaps))?;
    Ok(Data::Undefined)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::sync::Weak;

    use super::super::{How, Index, Log, MAX_EDITS};
    use super::Gaps;

    #[test]
    fn an_offset_moves_past_the_words_taken_out_before_it() {
        // "one two six" without its words.
        let gaps = Gaps::new([(0, 3), (4, 7), (8, 11)].into_iter());
        let moved: Vec<usize> = (0..=12).map(|v| gaps.moved(v)).collect();
        assert_eq!(moved, [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3]);
        assert_eq!(Gaps::new(std::iter::empty()).moved(5), 5);
    }

    /// The log gives up its oldest edits when the words taken out by those it keeps pass
    /// [`MAX_EDITS`], and always keeps the last one.
    #[test]
    fn the_edit_log_keeps_a_limited_number_of_words_taken_out() {
        let mut l = Log { doc: Weak::new(), reverts: 0, index: Rc::new(Index::new(String::new())), stamp: 0, floor: 0, edits: VecDeque::new() };
        let words = |n: usize| Rc::new(Gaps::new((0..n).map(|i| (2 * i, 2 * i + 1))));
        l.push(0, 0, 1, How::Replaced);
        l.push(0, MAX_EDITS, 0, How::Cut(&words(MAX_EDITS)));
        assert_eq!((l.edits.len(), l.floor), (2, 0));
        l.push(0, 1, 0, How::Cut(&words(1)));
        // The first edit and the one with most of the words are gone.
        assert_eq!((l.edits.len(), l.floor), (1, 2));
        l.push(0, MAX_EDITS + 1, 0, How::Cut(&words(MAX_EDITS + 1)));
        assert_eq!((l.edits.len(), l.floor), (1, 3));
    }
}
