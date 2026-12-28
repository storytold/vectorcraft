//! `TextRange.changeCaseTo`, `duplicate` and `move`, for the ranges of a text frame and of a story
//! of two or more frames, as the help page <https://ai-scripting.docsforadobe.dev/jsobjref/TextRange/>
//! describes them.
//!
//! VectorCraft's own rules, which the help page does not state:
//! - `changeCaseTo` runs Type › Change Case on the range's characters. The words and sentences
//!   around the range decide its capitals, as they do for characters the Type tool selects.
//! - `duplicate` and `move` put the text, with its attributes, before or after a text range or a
//!   text frame of the same document: `PLACEBEFORE` and `PLACEATBEGINNING` at its start,
//!   `PLACEAFTER`, `PLACEATEND` or no location at its end. An insertion point can be the relative
//!   object too, and every location is then the point itself. `duplicate` without a relative object
//!   puts the copy directly after the range. No space or paragraph break is added.
//! - Both give the range of the text in its new place. The range they were called on keeps its text
//!   after `duplicate`, and is empty, where the text was, after `move`. A range that starts or ends
//!   at the place does not take the text in, and a range the place is inside does, also the range
//!   that is duplicated. When the new text flows out of the text frame it was put into, the result
//!   is a range of the frame's story. As after other edits, a frame's ranges are stale once text
//!   flows into or out of the frame, and a story's ranges once its text is edited through a frame's
//!   range, or the other way around.
//! - The paragraph after the place, and the one after the text a move takes away, keep their own
//!   attributes.
//! - Moving a range to its own start or end changes nothing, and a place inside it is refused.
//! - A call on the text of a text frame is refused when a frame it edits is hidden, locked or on a
//!   locked artboard, and one on a story's text when such a frame holds some of the text whose case
//!   changes or that moves, or takes the text put into the story. Text put after a paragraph break
//!   that ends the story goes past such a frame that has no room for it into the empty frame after
//!   it. The story flows through its other frames even when they are protected, as after its
//!   `contents` is set.

use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_doc::{ParaStyle, TypeFragment};
use vectorcraft_js::{Data, HostError};
use vectorcraft_text::thread::{StoryPlace, distribute_fragment, joins_later};
use vectorcraft_text::{FontDb, edit};

use super::super::{
    Answer, CROSS_DOCUMENT, Described, Doc, Host, Item, Link, arg, command, edit_item_with, handle_of, item_of, method, named, returns, with_doc,
};
use super::lists::{LAYOUT_CHARGE, this_point, this_story_point};
use super::threads::{self, charged_frames, spans_of, story_text};
use super::{How, Index, STALE_RANGE, range_ref, refuse_protected, text_of, text_placement};
use crate::{DocState, NodeId};

/// The text of a text frame, or of a story of two or more frames, as it is now.
pub(super) struct Whole {
    /// The text frame, or the frame the story was read from.
    pub(super) item: Item,
    /// Whether it is the text of the story, not of one frame.
    pub(super) story: bool,
    /// The frames of the story `item` is a frame of, in thread order.
    pub(super) frames: Vec<NodeId>,
    pub(super) index: Rc<Index>,
    /// The generation of the ranges made of it now.
    stamp: u64,
    /// The bytes of the story's text before this text.
    pub(super) before: usize,
}

/// A range of a [`Whole`], as bytes of the story's text.
pub(super) struct Place {
    pub(super) whole: Whole,
    pub(super) start: usize,
    pub(super) end: usize,
}

pub(super) fn whole(h: &Host, item: Item, story: bool) -> std::result::Result<Whole, HostError> {
    with_doc(h, item.doc, |_, st| {
        let (index, stamp) = if story { threads::observe(h, st, item.id)? } else { super::observe(h, st, item.id)? };
        let frames = charged_frames(h, st, item.id)?;
        let before = if story { 0 } else { spans_of(st, &frames).iter().find(|(f, ..)| *f == item.id).map_or(0, |(_, x, _)| *x) };
        Ok(Whole { item, story, frames, index, stamp, before })
    })
}

/// The place of the text range `d`, or of all the text of the text frame `d`.
pub(super) fn place_of(h: &Host, d: &Data) -> std::result::Result<Place, HostError> {
    let (item, story, (index, s, e, _)) = if handle_of(d, "StoryRange").is_some() {
        let r = threads::span_of(h, d, &["StoryRange"])?;
        (r.story, true, threads::resolve(h, r)?)
    } else {
        let r = if handle_of(d, "TextFrame").is_some() { super::whole_span(h, item_of(h, d)?)?.1 } else { super::span_of(h, d, &["TextRange"])? };
        (r.item, false, super::resolve(h, r)?)
    };
    let whole = whole(h, item, story)?;
    let (start, end) = (whole.before + index.byte(s, false), whole.before + index.byte(e, true));
    Ok(Place { whole, start, end })
}

/// The place of the insertion point `d` of a text frame or of a story, after text inserted at it.
/// `None` for another object.
fn point_place(h: &Host, d: &Data) -> std::result::Result<Option<Place>, HostError> {
    let this = std::slice::from_ref(d);
    let (whole, at) = if handle_of(d, "InsertionPoint").is_some() {
        let p = this_point(h, this)?;
        (whole(h, p.item, false)?, p.start)
    } else if handle_of(d, "StoryInsertionPoint").is_some() {
        let (p, _) = this_story_point(h, this)?;
        (whole(h, p.story, true)?, p.start)
    } else {
        return Ok(None);
    };
    let at = whole.before + whole.index.byte(at, true);
    Ok(Some(Place { whole, start: at, end: at }))
}

/// The place of the text range `this`.
pub(super) fn this_place(h: &Host, a: &[Data]) -> std::result::Result<Place, HostError> {
    match arg(a, 0) {
        d if handle_of(d, "TextFrame").is_some() => Err(HostError::Type("this is not a TextRange".into())),
        d => place_of(h, d),
    }
}

/// The place of `relativeObject`: a text range, a text frame's whole text, or an insertion point.
fn relative_place(h: &Host, d: &Data) -> std::result::Result<Place, HostError> {
    if let Some(place) = point_place(h, d)? {
        return Ok(place);
    }
    place_of(h, d).map_err(|e| match e {
        HostError::Type(_) => HostError::Type("relativeObject must be a TextRange or a TextFrame".into()),
        e => e,
    })
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Throws `Cannot edit` when a frame that holds some of bytes `a..b` of the story's text is hidden,
/// locked or on a locked artboard. The text of one frame `w` is checked as that frame.
fn check(h: &Host, w: &Whole, a: usize, b: usize) -> std::result::Result<(), HostError> {
    if !w.story {
        return refuse_protected(h, w.item, "TextFrame");
    }
    let spans = with_doc(h, w.item.doc, |_, st| spans_of(st, &w.frames));
    for &(id, _, _) in spans.iter().filter(|(_, x, y)| x < y && *x < b && a < *y) {
        refuse_protected(h, Item { doc: w.item.doc, id }, "TextFrame")?;
    }
    Ok(())
}

/// The frame that takes `f` put at byte `at` of the story's text, and the byte its text starts at:
/// the frame `w` is the text of or, for a story, the one [`frame_at`] finds. When a paragraph break
/// ends the story's text there, that frame is hidden, locked or on a locked artboard, and no part of
/// `f` would flow back into it ([`flows_back`]), the empty frame after it takes `f` when it can be
/// edited, as [`threads::replace`] puts text. Throws `Cannot edit` when the frame that takes `f`
/// cannot be edited.
fn receiver(h: &Host, w: &Whole, at: usize, f: &TypeFragment) -> std::result::Result<(NodeId, usize), HostError> {
    let doc = w.item.doc;
    let editable = |id: NodeId| refuse_protected(h, Item { doc, id }, "TextFrame");
    let spans = with_doc(h, doc, |_, st| spans_of(st, &w.frames));
    let found = if w.story { frame_at(&spans, &w.index.text, at) } else { spans.iter().find(|(id, ..)| *id == w.item.id) };
    let &(id, x, y) = found.ok_or_else(|| HostError::Error(STALE_RANGE.into()))?;
    let Err(refused) = editable(id) else { return Ok((id, x)) };
    let ends_at_break = x < at && at == y && w.index.text.as_bytes().get(at - 1) == Some(&b'\n');
    let next = spans.iter().skip_while(|(f, ..)| *f != id).nth(1).filter(|_| w.story && ends_at_break);
    let Some(&(next, start, _)) = next.filter(|(next, ..)| editable(*next).is_ok()) else { return Err(refused) };
    if flows_back(h, doc, [id, next], f)? { Err(refused) } else { Ok((next, start)) }
}

/// Whether some of `f` flows back into the frame `id`, whose text ends with a paragraph break, when
/// it is put into the empty frame `next` after it. The run is charged for laying the text out.
fn flows_back(h: &Host, doc: Doc, [id, next]: [NodeId; 2], f: &TypeFragment) -> std::result::Result<bool, HostError> {
    with_doc(h, doc, |_, st| {
        let (t, next) = text_of(st, id).zip(text_of(st, next)).ok_or_else(|| HostError::Error(STALE_RANGE.into()))?;
        let len = edit::runs_len(&t.runs);
        h.charge_call(LAYOUT_CHARGE * (len + f.text().len()) as u64)?;
        // `f` as `next` stores it: the story flows with the sizes its frames store.
        let mut after = next.clone();
        let end = edit::paste_range(&mut after, 0, 0, &next.fragment_from_document(f.clone()), false);
        let mut all = edit::copy_range(t, 0, len);
        all.append(edit::copy_range(&after, 0, end));
        let fonts = FontDb::global();
        let _fonts = fonts.lend_document_composite_fonts(&st.doc.composite_fonts);
        let parts = distribute_fragment(fonts, &[t, next], &all, StoryPlace::of(&[t, next]), t.list_counts());
        Ok(parts.first().is_some_and(|part| edit::runs_len(&part.runs) > len))
    })
}

/// The frame of `spans` that takes text put at byte `at` of the story's `text`: the one that holds
/// the character before it, the next one with text when a paragraph break ends that frame there, as
/// [`threads::replace`] puts text, or the first frame at the start of the text.
fn frame_at<'a>(spans: &'a [(NodeId, usize, usize)], text: &str, at: usize) -> Option<&'a (NodeId, usize, usize)> {
    let next = || spans.iter().find(|(_, x, y)| *x == at && at < *y);
    let after_break = at.checked_sub(1).is_some_and(|i| text.as_bytes().get(i) == Some(&b'\n'));
    let before = spans.iter().find(|(_, x, y)| *x < at && at <= *y).or(spans.first());
    if after_break { next().or(before) } else { before }
}

/// Runs `f`, whose commands edit `item`'s document, as one change and one undo step.
pub(super) fn one_step<T>(h: &Host, item: Item, f: impl FnOnce(&Host) -> std::result::Result<T, HostError>) -> std::result::Result<T, HostError> {
    edit_item_with(h, item, |h| {
        h.session.borrow_mut().begin_undo_group();
        let r = f(h);
        h.session.borrow_mut().end_undo_group(false);
        r
    })
}

/// Records for the ranges of `w`, its text as it was before the edit, that `removed` bytes at byte
/// `at` of the story's text became `inserted`. A frame that did not hold those bytes records
/// nothing: its ranges are stale when the edit changed its text all the same. The ranges of the
/// story `w` is a frame of record the edit too.
pub(super) fn note(h: &Host, w: &Whole, at: usize, removed: usize, inserted: &str, how: How<'_>) -> std::result::Result<(), HostError> {
    if !w.story {
        threads::record_from_frame(h, w, at, removed, inserted, how)?;
    }
    let text = &w.index.text;
    let Some(at) = at.checked_sub(w.before) else { return Ok(()) };
    let (Some(kept), Some(gone)) = (text.get(..at), text.get(at..at + removed)) else { return Ok(()) };
    let record = if w.story { threads::record } else { super::record };
    record(h, w.item, &w.index, units(kept), units(gone), inserted, how)
}

/// A new range of bytes `a..b` of the story's text: a range of `w`'s text when it holds them now,
/// else one of its story.
pub(super) fn range_at(h: &Host, w: &Whole, a: usize, b: usize) -> Answer {
    let mut now = whole(h, w.item, w.story)?;
    if !now.story && (a < now.before || b > now.before + now.index.text.len()) {
        now = whole(h, w.item, true)?;
    }
    let at = |byte: usize| byte.checked_sub(now.before).and_then(|n| now.index.text.get(..n)).map(units);
    let (Some(s), Some(e)) = (at(a), at(b)) else { return Err(HostError::Error(STALE_RANGE.into())) };
    Ok(if now.story { threads::span_ref(h, now.item, s, e, now.stamp, "StoryRange") } else { range_ref(h, now.item, s, e, now.stamp, "TextRange") })
}

// ---- changeCaseTo ----

/// `changeCaseTo(type)`: Type › Change Case on the range's characters, a frame at a time from the
/// last one.
fn change_case(h: &Host, a: &[Data]) -> Answer {
    let p = this_place(h, a)?;
    let case = match arg(a, 1) {
        Data::String(s) if s == "CaseChangeType.LOWERCASE" => "lower",
        Data::String(s) if s == "CaseChangeType.SENTENCECASE" => "sentence",
        Data::String(s) if s == "CaseChangeType.TITLECASE" => "title",
        Data::String(s) if s == "CaseChangeType.UPPERCASE" => "upper",
        _ => return Err(HostError::Type("type must be a CaseChangeType value".into())),
    };
    if p.start == p.end {
        return Ok(Data::Undefined);
    }
    let w = &p.whole;
    check(h, w, p.start, p.end)?;
    let story = |h: &Host| with_doc(h, w.item.doc, |_, st| story_text(st, &w.frames));
    let was = story(h);
    h.charge_call(was.len() as u64)?;
    one_step(h, w.item, |h| {
        // An edit leaves the text before it in the story as it is, so `start` and each earlier
        // `end` stay in place while the frames flow again.
        let mut end = p.end;
        while end > p.start {
            let spans = with_doc(h, w.item.doc, |_, st| Ok::<_, HostError>(spans_of(st, &charged_frames(h, st, w.item.id)?)))?;
            let Some(&(f, x, _)) = spans.iter().find(|(_, x, y)| *x < end && end <= *y) else { return Err(HostError::Error(STALE_RANGE.into())) };
            let from = p.start.max(x);
            command(h, "type.changeCase", &json!({"case": case, "id": f.0, "start": from - x, "end": end - x}))?;
            end = from;
        }
        Ok(())
    })?;
    let now = story(h);
    if now == was {
        return Ok(Data::Undefined);
    }
    let (Some(old), Some(new)) = (was.get(p.start..p.end), (now.len() + p.end).checked_sub(was.len()).and_then(|end| now.get(p.start..end))) else {
        return Err(HostError::Error(STALE_RANGE.into()));
    };
    let resized = resized(old, new);
    note(h, w, p.start, p.end - p.start, new, resized.as_deref().map_or(How::Replaced, How::Resized))?;
    Ok(Data::Undefined)
}

/// The characters whose length in UTF-16 units changed when the case of `old` changed to give
/// `new`: for each, its place in `new` and its length before and after. `None` when `new` is not
/// `old` in another case.
fn resized(old: &str, mut new: &str) -> Option<Vec<(usize, usize, usize)>> {
    let (mut out, mut at) = (vec![], 0);
    for c in old.chars() {
        if c.is_ascii() && new.starts_with(|n: char| n.is_ascii()) {
            new = new.get(1..)?;
            at += 1;
            continue;
        }
        let cased = [c.to_uppercase().to_string(), c.to_lowercase().to_string(), c.to_string()];
        let (length, rest) = cased.iter().find_map(|s| Some((units(s), new.strip_prefix(s.as_str())?)))?;
        if length != c.len_utf16() {
            out.push((at, c.len_utf16(), length));
        }
        at += length;
        new = rest;
    }
    new.is_empty().then_some(out)
}

// ---- duplicate and move ----

/// The text of `p` with its attributes, at the size it has in the document.
pub(super) fn copied(h: &Host, p: &Place) -> TypeFragment {
    with_doc(h, p.whole.item.doc, |_, st| {
        let mut all = TypeFragment::default();
        for (f, x, y) in spans_of(st, &p.whole.frames) {
            let (a, b) = (p.start.max(x), p.end.min(y));
            if a < b
                && let Some(t) = text_of(st, f)
            {
                all.append(t.fragment_to_document(edit::copy_range(t, a - x, b - x)));
            }
        }
        all
    })
}

/// The `text.editRange` params that put `f` in place of bytes `a..b` of the text of `frame`, one of
/// the story's `frames`, and take the text out of the frames `clear`, and whether that changes the
/// type. The attributes of its paragraphs join the text around it as those of type pasted there do.
pub(super) fn pasted(
    st: &DocState,
    frames: &[NodeId],
    frame: NodeId,
    (a, b): (usize, usize),
    f: TypeFragment,
    clear: &[NodeId],
) -> Option<(Value, bool)> {
    let t = text_of(st, frame)?;
    // The last paragraph goes on in the later frames that keep their text.
    let later = frames.iter().skip_while(|f| **f != frame).skip(1).filter(|f| !clear.contains(f)).filter_map(|f| text_of(st, *f));
    let continues = joins_later(later);
    let f = t.fragment_from_document_at(f, if a == b { a.saturating_sub(1) } else { a });
    let mut after = t.clone();
    let end = edit::paste_range(&mut after, a, b, &f, continues);
    let changed = !clear.is_empty() || after != *t;
    let paras: Vec<_> = after.paragraphs_in(a, end).map(|i| after.para_at(i)).collect();
    let clear: Vec<u64> = clear.iter().map(|f| f.0).collect();
    Some((json!({"id": frame.0, "start": a, "end": b, "runs": f.runs, "paras": paras, "ruby": after.ruby, "clear": clear}), changed))
}

/// Puts `f` at byte `at` of the story's text, in the frame `id` that takes text there and whose text
/// starts at byte `x` ([`receiver`]), with `text.editRange` ([`pasted`]).
fn insert(h: &Host, w: &Whole, (id, x): (NodeId, usize), at: usize, f: TypeFragment) -> std::result::Result<(), HostError> {
    let params = with_doc(h, w.item.doc, |_, st| {
        let at = at.checked_sub(x)?;
        pasted(st, &w.frames, id, (at, at), f, &[]).map(|(params, _)| params)
    });
    command(h, "text.editRange", &params.ok_or_else(|| HostError::Error(STALE_RANGE.into()))?)?;
    Ok(())
}

/// The attributes of the paragraph that holds the character at byte `at` of the text of `w`'s
/// story, at the size they have in the document, when byte `from` starts a paragraph and `keeps` is
/// true for the text in `from..at` and that character.
fn kept_style(h: &Host, w: &Whole, from: usize, at: usize, keeps: impl FnOnce(&str, char) -> bool) -> Option<ParaStyle> {
    with_doc(h, w.item.doc, |_, st| {
        let text = story_text(st, &w.frames);
        let starts = from == 0 || text.as_bytes().get(from - 1) == Some(&b'\n');
        let next = text.get(at..)?.chars().next()?;
        if !starts || !keeps(text.get(from..at)?, next) {
            return None;
        }
        let (f, x, _) = spans_of(st, &w.frames).into_iter().find(|(_, x, y)| *x <= at && at < *y)?;
        let t = text_of(st, f)?;
        let i = t.paragraphs_in(at - x, at - x).start;
        let own = TypeFragment { paras: vec![t.para_at(i).clone()], ..TypeFragment::default() };
        t.fragment_to_document(own).paras.pop()
    })
}

/// Gives the paragraph that holds the character at byte `at` of the text of `w`'s story the
/// attributes `style` ([`kept_style`]), when an edit gave it others.
fn keep_style(h: &Host, w: &Whole, at: usize, style: Option<ParaStyle>) -> std::result::Result<(), HostError> {
    let Some(style) = style else { return Ok(()) };
    let params = with_doc(h, w.item.doc, |_, st| {
        let (f, x, _) = spans_of(st, &w.frames).into_iter().find(|(_, x, y)| *x <= at && at < *y)?;
        let (t, at) = (text_of(st, f)?, at - x);
        let own = t.para_at(t.paragraphs_in(at, at).start);
        let paras = t.fragment_from_document_at(TypeFragment { paras: vec![style], ..TypeFragment::default() }, at).paras;
        (paras.first() != Some(own)).then(|| json!({"id": f.0, "start": at, "end": at, "insert": "", "paras": paras}))
    });
    if let Some(params) = params {
        command(h, "text.editRange", &params)?;
    }
    Ok(())
}

/// `duplicate(relativeObject?, insertionLocation?)` and, with `moves`, `move(relativeObject,
/// insertionLocation?)`. → the range of the text in its new place.
fn transfer(h: &Host, a: &[Data], moves: bool) -> Answer {
    let from = this_place(h, a)?;
    let relative = match arg(a, 1) {
        Data::Undefined if moves => return Err(HostError::Type("move needs a relative object".into())),
        Data::Undefined if !matches!(arg(a, 2), Data::Undefined) => {
            return Err(HostError::Type("duplicate needs a relative object for an insertionLocation".into()));
        }
        Data::Undefined => None,
        d => Some(relative_place(h, d)?),
    };
    let after = text_placement(arg(a, 2))?;
    let to = relative.as_ref().unwrap_or(&from);
    let at = if after { to.end } else { to.start };
    let (from_text, to_text) = (&from.whole, &to.whole);
    if to_text.item.doc.uid != from_text.item.doc.uid {
        return Err(HostError::Error(CROSS_DOCUMENT.into()));
    }
    let same_story = to_text.frames.contains(&from_text.item.id);
    let length = from.end - from.start;
    if moves && same_story && (from.start..=from.end).contains(&at) {
        if at == from.start || at == from.end {
            return range_at(h, from_text, from.start, from.end);
        }
        return Err(HostError::Error("a text range cannot move into its own text".into()));
    }
    if length == 0 {
        return range_at(h, to_text, at, at);
    }
    if moves {
        check(h, from_text, from.start, from.end)?;
    }
    h.charge_call((length + to_text.index.text.len()) as u64)?;
    let fragment = copied(h, &from);
    let inserted = fragment.text();
    let taker = receiver(h, to_text, at, &fragment)?;
    one_step(h, from_text.item, |h| {
        let style = kept_style(h, to_text, at, at, |_, next| next != '\n' || inserted.ends_with('\n'));
        insert(h, to_text, taker, at, fragment)?;
        keep_style(h, to_text, at + inserted.len(), style)?;
        note(h, to_text, at, 0, &inserted, How::Placed)?;
        if moves {
            let start = if same_story && at <= from.start { from.start + inserted.len() } else { from.start };
            let now = whole(h, from_text.item, from_text.story)?;
            let style = kept_style(h, &now, start, start + length, |gone, _| gone.contains('\n'));
            threads::take_out(h, from_text.item, start, start + length)?;
            keep_style(h, &now, start, style)?;
            note(h, &now, start, length, "", How::Replaced)?;
        }
        Ok(())
    })?;
    let at = if moves && same_story && at >= from.end { at - length } else { at };
    range_at(h, to_text, at, at + inserted.len())
}

fn duplicate(h: &Host, a: &[Data]) -> Answer {
    transfer(h, a, false)
}

fn move_to(h: &Host, a: &[Data]) -> Answer {
    transfer(h, a, true)
}

/// The members of a text range this module adds.
pub(super) fn members(l: &Link) -> Vec<Described> {
    let place = [("relativeObject", "*"), ("insertionLocation", "ElementPlacement")];
    named(vec![
        ("changeCaseTo", method(l, change_case), returns("undefined", &[("type", "CaseChangeType")])),
        ("duplicate", method(l, duplicate), returns("TextRange", &place)),
        ("move", method(l, move_to), returns("TextRange", &place)),
    ])
}
