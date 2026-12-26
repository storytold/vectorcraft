//! Threaded type in the script object model: a text frame's `nextFrame`, `previousFrame` and
//! `story`, `document.stories`, and each `Story` with its frames and its text, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Story/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Stories/> describe them.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - Assigning `nextFrame` links the last frame of a story to the first frame of another story,
//!   whose text then flows on after it; `previousFrame` links the other way. Assigning `null`
//!   breaks that link, and no text moves across it. Point type, a frame of another
//!   document, the frame itself, a frame inside a story, a link that would make a loop and a hidden
//!   or locked frame in either story are refused with nothing changed. Assigning the frame that is
//!   already linked, or `null` where there is no link, changes nothing.
//! - A `Story` is the story of the frame it was read from as that frame is threaded now; when the
//!   frame is deleted, it throws `Stale story`.
//! - `document.stories` lists one story for each type object in no thread and one for each thread,
//!   in the order of their first frames in `document.textFrames`, topmost first. `index` with a string finds the first story whose
//!   first frame has that name.
//! - The text of a story of two or more frames is its frames' text in thread order. Its ranges keep
//!   their place through edits made through them, as a frame's ranges do, and through `duplicate`,
//!   `move`, `changeCaseTo`, `app.cut` and `app.paste` on the text of one of its frames. They are
//!   stale after any other change to the story's text and after File › Revert. A story of one frame
//!   gives that frame's own ranges.
//! - `areaText` and `pathText` with a `baseFrame` thread the new frame after it, or before it when
//!   `postFix` is false; `postFix` is true when it is left out.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use serde_json::json;
use vectorcraft_doc::{CharStyle, TextKind, TextObject, TextRun};
use vectorcraft_js::{Data, HostClass, HostError, HostFunction, HostMember, MemberInfo, host_ref};
use vectorcraft_text::FontDb;

use super::super::{
    Answer, Described, Doc, Host, Item, Link, NOT_FOUND, arg, boolean, class, current, doc_of, doc_ref, edit_item, find_doc, float, function, get,
    handle_of, id_of, id_parts, in_compound, item_of, item_ref, method, named, num, property, returns, text, typed, whole, with_doc,
};
use super::edits::{Whole, one_step};
use super::{
    ATTRS, How, Index, Log, PARTS, Part, STALE_RANGE, frame_ids, from_script, lists, range_ref, read_only, refuse_protected, text_of, this_frame,
    to_script, touched, usize_of, whole_span, words,
};
use crate::cmd::threads::story_of;
use crate::{DocState, Document, NodeId};

/// The error of a `Story` whose frame was deleted, or that came from an earlier run.
pub const STALE_STORY: &str = "Stale story";

/// A document's uid, the document, and the first frame of each of its stories then.
type StoryList = (u64, Weak<Document>, Rc<Vec<NodeId>>);

/// The story state of one run: the text of each story of two or more frames that a range was made
/// of, by document and the frame the `Story` was read from, and the last list of stories.
#[derive(Default)]
pub(in crate::script) struct StoryState {
    logs: RefCell<HashMap<(u64, u64), Log>>,
    list: RefCell<Option<StoryList>>,
}

/// The frames of the story `id` is a frame of, in thread order, each once, or `id` alone.
fn frames_of(st: &DocState, id: NodeId) -> Vec<NodeId> {
    let mut frames = story_of(&st.doc, id);
    let mut seen = HashSet::new();
    frames.retain(|f| seen.insert(*f));
    if frames.len() < 2 { vec![id] } else { frames }
}

/// The frames of the story `id` is a frame of, charged to the run.
pub(super) fn charged_frames(h: &Host, st: &DocState, id: NodeId) -> std::result::Result<Vec<NodeId>, HostError> {
    h.charge_call(st.doc.text_threads.len() as u64)?;
    let frames = frames_of(st, id);
    h.charge_call(frames.len() as u64)?;
    Ok(frames)
}

/// Whether type object `id` is area type or type on a path.
fn threadable(st: &DocState, id: NodeId) -> bool {
    text_of(st, id).is_some_and(|t| !matches!(t.kind, TextKind::Point))
}

// ---- nextFrame and previousFrame ----

fn neighbor(h: &Host, a: &[Data], next: bool) -> Answer {
    let item = this_frame(h, a)?;
    with_doc(h, item.doc, |_, st| {
        let frames = charged_frames(h, st, item.id)?;
        let i = frames.iter().position(|f| *f == item.id);
        let other = i.and_then(|i| if next { frames.get(i + 1) } else { i.checked_sub(1).and_then(|i| frames.get(i)) });
        Ok(other.map_or(Data::Null, |f| item_ref(h, st, *f)))
    })
}

fn next_frame(h: &Host, a: &[Data]) -> Answer {
    neighbor(h, a, true)
}

fn previous_frame(h: &Host, a: &[Data]) -> Answer {
    neighbor(h, a, false)
}

/// Assigns `nextFrame` (`next`) or `previousFrame` with `text.thread.setNeighbor`.
fn set_neighbor(h: &Host, a: &[Data], next: bool) -> Answer {
    let name = if next { "nextFrame" } else { "previousFrame" };
    let item = this_frame(h, a)?;
    let other = match arg(a, 1) {
        Data::Null => None,
        d if handle_of(d, "TextFrame").is_some() => Some(item_of(h, d)?),
        _ => return Err(HostError::Type(format!("{name} must be a TextFrame or null"))),
    };
    if other.is_some_and(|o| o.doc.uid != item.doc.uid) {
        return Err(HostError::Error(format!("{name}: the two frames are in different documents")));
    }
    let now = with_doc(h, item.doc, |_, st| {
        if !threadable(st, item.id) || other.is_some_and(|o| !threadable(st, o.id)) {
            return Err(HostError::Error(format!("{name}: only area type and type on a path can be threaded")));
        }
        let frames = charged_frames(h, st, item.id)?;
        let i = frames.iter().position(|f| *f == item.id);
        let current = i.and_then(|i| if next { frames.get(i + 1) } else { i.checked_sub(1).and_then(|i| frames.get(i)) });
        Ok(current.copied())
    })?;
    if now == other.map(|o| o.id) {
        return Ok(Data::Undefined);
    }
    let side = if next { "next" } else { "previous" };
    let params = json!({"id": item.id.0, "side": side, "neighbor": other.map(|o| o.id.0)});
    edit_item(h, item, "text.thread.setNeighbor", &params).map_err(|e| match e {
        HostError::Error(m) => HostError::Error(format!("{name}: {m}")),
        e => e,
    })?;
    Ok(Data::Undefined)
}

fn set_next_frame(h: &Host, a: &[Data]) -> Answer {
    set_neighbor(h, a, true)
}

fn set_previous_frame(h: &Host, a: &[Data]) -> Answer {
    set_neighbor(h, a, false)
}

/// `TextFrame.story`.
fn frame_story(h: &Host, a: &[Data]) -> Answer {
    let item = this_frame(h, a)?;
    Ok(story_ref(h, item))
}

/// `TextRange.story`: the story of the range's frame.
fn range_story(h: &Host, a: &[Data]) -> Answer {
    let r = super::this_range(h, a)?;
    super::resolve(h, r)?;
    Ok(story_ref(h, r.item))
}

// ---- creating a frame threaded to another ----

/// The `baseFrame` and `postFix` arguments of `areaText` and `pathText`, checked before the frame
/// is made: the frame to thread the new one to, and whether the new one goes after it.
pub(super) fn base_frame(h: &Host, doc: Doc, base: &Data, post: &Data) -> std::result::Result<Option<(Item, bool)>, HostError> {
    if matches!(base, Data::Undefined | Data::Null) {
        return Ok(None);
    }
    if handle_of(base, "TextFrame").is_none() {
        return Err(HostError::Type("baseFrame must be a TextFrame".into()));
    }
    let item = item_of(h, base)?;
    if item.doc.uid != doc.uid {
        return Err(HostError::Error("baseFrame: the frame is in another document".into()));
    }
    let postfix = match post {
        Data::Undefined => true,
        d => boolean(d, "postFix")?,
    };
    with_doc(h, item.doc, |_, st| {
        if !threadable(st, item.id) {
            return Err(HostError::Error("baseFrame: only area type and type on a path can be threaded".into()));
        }
        let editable = st.doc.editable();
        if charged_frames(h, st, item.id)?.iter().any(|f| !editable(*f)) {
            return Err(HostError::Error("baseFrame: a frame of its story is hidden or locked".into()));
        }
        Ok(())
    })?;
    Ok(Some((item, postfix)))
}

/// Refuses a `baseFrame` for a path inside a compound path before the path is turned into type:
/// `text.thread.add` does not thread type there.
pub(super) fn check_base_path(h: &Host, path: Item) -> std::result::Result<(), HostError> {
    if in_compound(h, path) {
        return Err(HostError::Error("baseFrame: type made from a path inside a compound path cannot be threaded".into()));
    }
    Ok(())
}

/// Threads the new frame `id` after `base`, or before it when `postfix` is false.
pub(super) fn thread_new(h: &Host, base: Item, id: NodeId, postfix: bool) -> std::result::Result<(), HostError> {
    edit_item(h, base, "text.thread.add", &json!({"from": base.id.0, "to": id.0, "before": !postfix}))?;
    Ok(())
}

// ---- Story ----

pub(super) fn story_ref(h: &Host, item: Item) -> Data {
    let [high, low] = id_parts(item.id);
    host_ref("Story", &[float(h.run), float(item.doc.uid), high, low])
}

/// The frame the story `d` was read from, which must still be a type object.
fn story_of_data(h: &Host, d: &Data) -> std::result::Result<Item, HostError> {
    let Some(handle) = handle_of(d, "Story") else { return Err(HostError::Type("this is not a Story".into())) };
    let [run, uid, high, low] = handle.as_slice() else { return Err(HostError::Type("this is not a Story".into())) };
    let doc = find_doc(h, *run, *uid).ok_or_else(|| HostError::Error(STALE_STORY.into()))?;
    let id = id_of(*high, *low).ok_or_else(|| HostError::Error(STALE_STORY.into()))?;
    match with_doc(h, doc, |_, st| text_of(st, id).is_some()) {
        true => Ok(Item { doc, id }),
        false => Err(HostError::Error(STALE_STORY.into())),
    }
}

pub(super) fn this_story(h: &Host, a: &[Data]) -> std::result::Result<Item, HostError> {
    story_of_data(h, arg(a, 0))
}

fn story_frames(h: &Host, a: &[Data]) -> Answer {
    let story = this_story(h, a)?;
    with_doc(h, story.doc, |_, st| Ok(Data::Array(charged_frames(h, st, story.id)?.iter().map(|f| item_ref(h, st, *f)).collect())))
}

fn story_parent(h: &Host, a: &[Data]) -> Answer {
    let story = this_story(h, a)?;
    Ok(doc_ref(h, story.doc.uid))
}

/// The story's one frame, or `None` for a story of two or more frames.
pub(super) fn single(h: &Host, story: Item) -> std::result::Result<Option<Item>, HostError> {
    with_doc(h, story.doc, |_, st| {
        let frames = charged_frames(h, st, story.id)?;
        Ok(match frames[..] {
            [one] => Some(Item { doc: story.doc, id: one }),
            _ => None,
        })
    })
}

fn story_length(h: &Host, a: &[Data]) -> Answer {
    let story = this_story(h, a)?;
    let (index, _) = with_doc(h, story.doc, |_, st| observe(h, st, story.id))?;
    Ok(num(float(index.len() as u64)))
}

/// A range or a collection of the whole story, as `frame_class` for a story of one frame and
/// `story_class` for a longer one.
pub(super) fn story_whole(h: &Host, a: &[Data], frame_class: &str, story_class: &str) -> Answer {
    let story = this_story(h, a)?;
    if let Some(frame) = single(h, story)? {
        let (_, r) = whole_span(h, frame)?;
        return Ok(range_ref(h, frame, r.start, r.end, r.stamp, frame_class));
    }
    let (index, stamp) = with_doc(h, story.doc, |_, st| observe(h, st, story.id))?;
    Ok(span_ref(h, story, 0, index.len(), stamp, story_class))
}

fn story_text_range(h: &Host, a: &[Data]) -> Answer {
    story_whole(h, a, "TextRange", "StoryRange")
}

fn story_characters(h: &Host, a: &[Data]) -> Answer {
    story_whole(h, a, "Characters", "StoryCharacters")
}

fn story_words(h: &Host, a: &[Data]) -> Answer {
    story_whole(h, a, "Words", "StoryWords")
}

fn story_paragraphs(h: &Host, a: &[Data]) -> Answer {
    story_whole(h, a, "Paragraphs", "StoryParagraphs")
}

// ---- the text of a story of two or more frames ----

/// Each of `frames`, in thread order, with the bytes of the story's text it holds.
pub(super) fn spans_of(st: &DocState, frames: &[NodeId]) -> Vec<(NodeId, usize, usize)> {
    let mut at = 0;
    let span = |f: &NodeId| {
        let n: usize = text_of(st, *f).map_or(0, |t| t.runs.iter().map(|r| r.text.len()).sum());
        at += n;
        (*f, at - n, at)
    };
    frames.iter().map(span).collect()
}

/// The frames of the story and the text of each, in thread order.
pub(super) fn story_text(st: &DocState, frames: &[NodeId]) -> String {
    frames.iter().filter_map(|f| text_of(st, *f)).flat_map(|t| t.runs.iter().map(|r| r.text.as_str())).collect()
}

/// The story's index and its generation now, read again when its document changed. The stories
/// read from the frames of one story share one index of its text while the document is unchanged.
pub(super) fn observe(h: &Host, st: &DocState, anchor: NodeId) -> std::result::Result<(Rc<Index>, u64), HostError> {
    if text_of(st, anchor).is_none() {
        return Err(HostError::Error(STALE_STORY.into()));
    }
    let mut logs = h.dom.text.stories.logs.borrow_mut();
    let key = (st.uid, anchor.0);
    let now = Arc::as_ptr(&st.doc);
    let current = |l: &Log| std::ptr::eq(l.doc.as_ptr(), now) && l.reverts == st.reverts;
    if !logs.get(&key).is_some_and(current) {
        let frames = charged_frames(h, st, anchor)?;
        // Another frame of the same story read at this state of the document has the same text;
        // a frame listed in two threads can belong to another story, so its frames must match.
        let mut shared = None;
        if frames.len() > 1 {
            h.charge_call(frames.len() as u64)?;
            if let Some((f, l)) =
                frames.iter().filter(|f| **f != anchor).find_map(|f| logs.get(&(st.uid, f.0)).filter(|l| current(l)).map(|l| (*f, l)))
                && charged_frames(h, st, f)? == frames
            {
                shared = Some(l.index.clone());
            }
        }
        let index = match shared {
            Some(index) => index,
            None => {
                let text = story_text(st, &frames);
                // Joining the frames' text costs its length, as rebuilding the index does elsewhere.
                h.charge_call(text.len() as u64)?;
                match logs.get(&key) {
                    Some(l) if l.reverts == st.reverts && l.index.text == text => l.index.clone(),
                    _ => Rc::new(Index::new(text)),
                }
            }
        };
        match logs.get_mut(&key) {
            Some(l) => {
                if l.reverts != st.reverts || index.text != l.index.text {
                    l.stamp += 1;
                    l.floor = l.stamp;
                    l.edits.clear();
                }
                l.index = index;
                l.doc = Arc::downgrade(&st.doc);
                l.reverts = st.reverts;
            }
            None => {
                logs.insert(key, Log { doc: Arc::downgrade(&st.doc), reverts: st.reverts, index, stamp: 0, floor: 0, edits: VecDeque::new() });
            }
        }
    }
    let l = logs.get(&key).ok_or_else(|| HostError::Error(STALE_STORY.into()))?;
    Ok((l.index.clone(), l.stamp))
}

/// A range of a story: the frame the story was read from, its span in UTF-16 units and the
/// generation it was made at.
#[derive(Clone, Copy)]
pub(super) struct StorySpan {
    pub(super) story: Item,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) stamp: u64,
}

const STORY_PARTS: [(&str, Part); 6] = [
    ("StoryCharacters", Part::Characters),
    ("StoryWords", Part::Words),
    ("StoryParagraphs", Part::Paragraphs),
    ("StoryLines", Part::Lines),
    ("StoryInsertionPoints", Part::InsertionPoints),
    ("StoryTextRanges", Part::TextRanges),
];

pub(super) fn span_ref(h: &Host, story: Item, s: usize, e: usize, stamp: u64, class: &str) -> Data {
    let [high, low] = id_parts(story.id);
    host_ref(class, &[float(h.run), float(story.doc.uid), high, low, float(s as u64), float(e as u64), float(stamp)])
}

/// The story span `d` names, when it is an object of one of `classes`.
pub(super) fn span_of(h: &Host, d: &Data, classes: &[&str]) -> std::result::Result<StorySpan, HostError> {
    let handle = classes.iter().find_map(|c| handle_of(d, c));
    let Some(&[run, uid, high, low, s, e, stamp]) = handle.as_deref() else {
        return Err(HostError::Type(format!("this is not a {}", classes.first().copied().unwrap_or("TextRange"))));
    };
    let story = story_of_data(h, &host_ref("Story", &[run, uid, high, low])).map_err(|_| HostError::Error(STALE_RANGE.into()))?;
    let (Some(start), Some(end), Some(stamp)) = (usize_of(s), usize_of(e), whole(stamp)) else { return Err(HostError::Error(STALE_RANGE.into())) };
    Ok(StorySpan { story, start, end, stamp })
}

fn this_span(h: &Host, a: &[Data]) -> std::result::Result<StorySpan, HostError> {
    span_of(h, arg(a, 0), &["StoryRange"])
}

/// The span and index of `r` now.
pub(super) fn resolve(h: &Host, r: StorySpan) -> std::result::Result<(Rc<Index>, usize, usize, u64), HostError> {
    with_doc(h, r.story.doc, |_, st| {
        let (index, stamp) = observe(h, st, r.story.id)?;
        let logs = h.dom.text.stories.logs.borrow();
        let l = logs.get(&(st.uid, r.story.id.0)).ok_or_else(|| HostError::Error(STALE_RANGE.into()))?;
        if r.stamp < l.floor || r.stamp > l.stamp {
            return Err(HostError::Error(STALE_RANGE.into()));
        }
        let (mut s, mut e) = (r.start, r.end);
        let from = l.edits.partition_point(|x| x.stamp <= r.stamp);
        for x in l.edits.range(from..) {
            (s, e) = x.carry(s, e);
        }
        let e = e.min(index.len());
        Ok((index, s.min(e), e, stamp))
    })
}

/// Records an edit the model made to the story: `removed` units at `at` replaced by `inserted`,
/// which with [`How::Cut`] is what stays of them. When the text is not what that edit gives, every
/// earlier range goes stale. The ranges of the same story read from its other frames record the edit
/// too, when they knew the text before it.
pub(super) fn record(
    h: &Host,
    story: Item,
    before: &Index,
    at: usize,
    removed: usize,
    inserted: &str,
    how: How<'_>,
) -> std::result::Result<(), HostError> {
    with_doc(h, story.doc, |_, st| {
        if text_of(st, story.id).is_none() {
            return Err(HostError::Error(STALE_STORY.into()));
        }
        let frames = charged_frames(h, st, story.id)?;
        let now = story_text(st, &frames);
        let (a, b) = (before.byte(at, false), before.byte(at + removed, true));
        let expected = before.text.len() - (b - a) + inserted.len() == now.len()
            && now.as_bytes().starts_with(&before.text.as_bytes()[..a])
            && now.as_bytes().ends_with(&before.text.as_bytes()[b..])
            && now.get(a..a + inserted.len()) == Some(inserted);
        let members: HashSet<u64> = frames.iter().map(|f| f.0).collect();
        let index = Rc::new(Index::new(now));
        let inserted = inserted.encode_utf16().count();
        let mut logs = h.dom.text.stories.logs.borrow_mut();
        let mut found = false;
        for (&(uid, anchor), l) in logs.iter_mut() {
            if uid != st.uid || !members.contains(&anchor) {
                continue;
            }
            let own = anchor == story.id.0;
            let current = l.reverts == st.reverts;
            if !own {
                // The logs of one story mostly share one index, whose text is not compared again.
                let shared = std::ptr::eq(&*l.index, before);
                let edits = if let How::Resized(characters) = how { characters.len() } else { 1 };
                h.charge_call(if shared { edits } else { edits + l.index.text.len() } as u64)?;
                if !shared && l.index.text != before.text {
                    // Its ranges are stale, also when a later step of the same edit gives the
                    // story the text they were made of again.
                    l.stamp += 1;
                    l.floor = l.stamp;
                    l.edits.clear();
                    continue;
                }
                if !expected || !current {
                    continue;
                }
            }
            found |= own;
            if expected && current {
                l.push(at, removed, inserted, how);
            } else {
                l.stamp += 1;
                l.floor = l.stamp;
                l.edits.clear();
            }
            l.index = index.clone();
            l.doc = Arc::downgrade(&st.doc);
            l.reverts = st.reverts;
        }
        if found { Ok(()) } else { Err(HostError::Error(STALE_RANGE.into())) }
    })
}

/// Records for the ranges of the story, when the script has read any, an edit made through a range
/// of one of its frames: `w` is that frame's text before the edit, whose `removed` bytes at byte
/// `at` of the story's text became `inserted`. The frames can flow again, so the text of `w`'s
/// frame need not be what the edit gives. An edit that leaves the story's text as it was leaves the
/// ranges where they are.
pub(super) fn record_from_frame(h: &Host, w: &Whole, at: usize, removed: usize, inserted: &str, how: How<'_>) -> std::result::Result<(), HostError> {
    let doc = w.item.doc;
    if w.frames.len() < 2 {
        return Ok(());
    }
    h.charge_call(w.frames.len() as u64)?;
    let read: Vec<(NodeId, Rc<Index>)> = {
        let logs = h.dom.text.stories.logs.borrow();
        w.frames.iter().filter_map(|f| logs.get(&(doc.uid, f.0)).map(|l| (*f, l.index.clone()))).collect()
    };
    if read.is_empty() {
        return Ok(());
    }
    let now = with_doc(h, doc, |_, st| story_text(st, &w.frames));
    h.charge_call(now.len() as u64)?;
    let units = |s: &str| s.encode_utf16().count();
    // The logs of one story mostly share one index, whose text is looked at once.
    let mut seen: Option<Rc<Index>> = None;
    let mut recorded = false;
    for (id, index) in read {
        if seen.as_ref().is_some_and(|s| Rc::ptr_eq(s, &index)) {
            continue;
        }
        // A frame listed in two threads can belong to another story.
        if with_doc(h, doc, |_, st| charged_frames(h, st, id))? != w.frames {
            continue;
        }
        let was = &index.text;
        h.charge_call(was.len() as u64)?;
        // Whether it is the text right before the edit, not one the story had earlier.
        let knew = was.get(w.before..w.before + w.index.text.len()) == Some(w.index.text.as_str());
        let parts = was.get(..at).zip(was.get(at..at + removed)).zip(was.get(at + removed..));
        let parts = parts.filter(|((kept, _), rest)| knew && now.strip_prefix(*kept).and_then(|n| n.strip_prefix(inserted)) == Some(*rest));
        match parts {
            // The ranges read from the other frames of the story record it with these.
            Some(((kept, gone), _)) if *was != now && !recorded => {
                record(h, Item { doc, id }, &index, units(kept), units(gone), inserted, how)?;
                recorded = true;
            }
            Some(_) => {}
            // The story changed in another way since. Its ranges go stale now, as a later step of the
            // same edit can give the story the text they were made of again.
            None => {
                let mut logs = h.dom.text.stories.logs.borrow_mut();
                for f in &w.frames {
                    if let Some(l) = logs.get_mut(&(doc.uid, f.0)).filter(|l| Rc::ptr_eq(&l.index, &index)) {
                        l.stamp += 1;
                        l.floor = l.stamp;
                        l.edits.clear();
                    }
                }
            }
        }
        seen = Some(index);
    }
    Ok(())
}

/// The frames of the story in thread order, each with the bytes of the story's text it holds.
pub(super) fn frame_spans(h: &Host, story: Item) -> std::result::Result<Vec<(NodeId, usize, usize)>, HostError> {
    with_doc(h, story.doc, |_, st| {
        if text_of(st, story.id).is_none() {
            return Err(HostError::Error(STALE_STORY.into()));
        }
        Ok(spans_of(st, &charged_frames(h, st, story.id)?))
    })
}

/// Whether the frame `id`, whose text ends with a paragraph break, shows some of the text that `add`
/// puts at the byte it is given, after that break, as the paragraph the empty frame `next` holds.
/// The run is charged for laying out the text and the `length` bytes added.
fn has_room(
    h: &Host,
    doc: Doc,
    [id, next]: [NodeId; 2],
    length: usize,
    add: impl FnOnce(&mut TextObject, usize),
) -> std::result::Result<bool, HostError> {
    with_doc(h, doc, |_, st| {
        let (t, next) = text_of(st, id).zip(text_of(st, next)).ok_or_else(|| HostError::Error(STALE_STORY.into()))?;
        let len = vectorcraft_text::edit::runs_len(&t.runs);
        h.charge_call(lists::LAYOUT_CHARGE * (len + length) as u64)?;
        let mut probe = t.clone();
        let mut paras = probe.paragraph_styles();
        if let Some(last) = paras.last_mut() {
            *last = next.para_at(0).clone();
        }
        probe.set_paragraph_styles(paras);
        add(&mut probe, len);
        let _fonts = FontDb::global().lend_document_composite_fonts(&st.doc.composite_fonts);
        Ok(vectorcraft_text::thread::shown_bytes(FontDb::global(), &probe) > len)
    })
}

/// The place in `spans`, a story's frames in thread order, of the frame that new text at byte `at`
/// of the story's text goes into: the one that holds the character before it, or, when a paragraph
/// break ends that frame's text there, the one that holds the character after it. When that break
/// ends the story's text, the next frame is empty, and it takes the text only when it is not
/// protected itself and the first is protected and has no room for the text, so that the text does
/// not flow back into a protected frame. `length` and `add` are those of [`has_room`]. `None` for a
/// story without frames.
pub(super) fn taking(
    h: &Host,
    doc: Doc,
    spans: &[(NodeId, usize, usize)],
    at: usize,
    length: usize,
    add: impl FnOnce(&mut TextObject, usize),
) -> std::result::Result<Option<usize>, HostError> {
    let Some(i) = spans.iter().position(|(_, x, y)| *x < at && at <= *y) else { return Ok((!spans.is_empty()).then_some(0)) };
    let breaks = |t: &TextObject| t.runs.iter().rfind(|r| !r.text.is_empty()).is_some_and(|r| r.text.ends_with('\n'));
    if spans[i].2 != at || i + 1 == spans.len() || !with_doc(h, doc, |_, st| text_of(st, spans[i].0).is_some_and(breaks)) {
        return Ok(Some(i));
    }
    if let Some(next) = spans.iter().position(|(_, x, y)| *x == at && at < *y) {
        return Ok(Some(next));
    }
    // With no text after the break, the frame after it is empty.
    let pair = [spans[i].0, spans[i + 1].0];
    let protected = |id: NodeId| refuse_protected(h, Item { doc, id }, "TextFrame").is_err();
    let past = protected(pair[0]) && !protected(pair[1]) && !has_room(h, doc, pair, length, add)?;
    Ok(Some(if past { i + 1 } else { i }))
}

/// Replaces bytes `a..b` of the story's text with `insert`, a frame at a time from the end, with
/// `text.editRange`: the frames before the one an edit changes keep their text, so `a` stays in
/// place while the frames after it flow again. New text goes into the frame [`taking`] gives, in the
/// character style of the character before it. Throws `Cannot edit`, with nothing changed, when a
/// frame that holds some of the text or takes it in is protected as for an edit of its own text.
pub(super) fn replace(h: &Host, story: Item, a: usize, b: usize, insert: &str) -> std::result::Result<(), HostError> {
    replace_in(h, story, a, b, insert, false)
}

/// Takes bytes `a..b` out of the story's text, as [`replace`] does, after the caller checked the
/// frames that held them: a frame they flowed into since may be protected.
pub(super) fn take_out(h: &Host, story: Item, a: usize, b: usize) -> std::result::Result<(), HostError> {
    replace_in(h, story, a, b, "", true)
}

/// [`replace`], with no check of the frames when they are `checked`.
fn replace_in(h: &Host, story: Item, a: usize, mut b: usize, insert: &str, mut checked: bool) -> std::result::Result<(), HostError> {
    let added = |style: CharStyle| [TextRun { text: insert.into(), style, inline: None }];
    loop {
        let spans = frame_spans(h, story)?;
        // The style of the character before new text that goes into the frame after it.
        let mut style = None;
        let target = if b > a {
            spans.iter().find(|(_, x, y)| *x < b && b <= *y)
        } else {
            let i = taking(h, story.doc, &spans, a, insert.len(), |t, at| {
                let runs = added(vectorcraft_text::edit::insertion_style(&t.runs, at, at));
                vectorcraft_text::edit::replace_text(t, at, at, insert, Some(&runs));
            })?;
            let ending = spans.iter().find(|(_, x, y)| *x < a && a <= *y);
            let target = i.and_then(|i| spans.get(i));
            if let (Some(&(id, ..)), Some(&(f, ..))) = (ending, target)
                && id != f
            {
                style = with_doc(h, story.doc, |_, st| {
                    let t = text_of(st, id)?;
                    let len = vectorcraft_text::edit::runs_len(&t.runs);
                    Some(vectorcraft_text::edit::insertion_style(&t.runs, len, len))
                });
            }
            target
        };
        let Some(&(f, x, _)) = target else { return Err(HostError::Error(STALE_RANGE.into())) };
        if !checked {
            for &(id, _, _) in spans.iter().filter(|&&(id, x, y)| id == f || (x < y && x < b && a < y)) {
                refuse_protected(h, Item { doc: story.doc, id }, "TextFrame")?;
            }
            checked = true;
        }
        let item = Item { doc: story.doc, id: f };
        if x <= a {
            let mut params = json!({"id": f.0, "start": a - x, "end": b - x, "insert": insert});
            if let Some(style) = style {
                params["runs"] = json!([{"text": insert, "style": style}]);
            }
            edit_item(h, item, "text.editRange", &params)?;
            return Ok(());
        }
        edit_item(h, item, "text.editRange", &json!({"id": f.0, "start": 0, "end": b - x, "insert": ""}))?;
        b = x;
    }
}

fn write_contents(h: &Host, r: StorySpan, value: &Data) -> Answer {
    let Data::String(v) = value else { return Err(HostError::Type("contents must be a string".into())) };
    let insert = from_script(v);
    let (index, s, e, _) = resolve(h, r)?;
    let (a, b) = (index.byte(s, false), index.byte(e, true));
    if index.text[a..b] == insert {
        return Ok(Data::Undefined);
    }
    let (s, e) = (index.text[..a].encode_utf16().count(), index.text[..b].encode_utf16().count());
    one_step(h, r.story, |h| replace(h, r.story, a, b, &insert))?;
    record(h, r.story, &index, s, e - s, &insert, How::Replaced)?;
    Ok(Data::Undefined)
}

fn span_contents(h: &Host, a: &[Data]) -> Answer {
    let (index, s, e, _) = resolve(h, this_span(h, a)?)?;
    let (x, y) = (index.byte(s, false), index.byte(e, true));
    Ok(text(to_script(&index.text[x..y])))
}

fn span_set_contents(h: &Host, a: &[Data]) -> Answer {
    write_contents(h, this_span(h, a)?, arg(a, 1))
}

fn span_remove(h: &Host, a: &[Data]) -> Answer {
    write_contents(h, this_span(h, a)?, &text(""))
}

fn span_start(h: &Host, a: &[Data]) -> Answer {
    let (_, s, _, _) = resolve(h, this_span(h, a)?)?;
    Ok(num(float(s as u64)))
}

fn span_end(h: &Host, a: &[Data]) -> Answer {
    let (_, _, e, _) = resolve(h, this_span(h, a)?)?;
    Ok(num(float(e as u64)))
}

fn span_length(h: &Host, a: &[Data]) -> Answer {
    let (_, s, e, _) = resolve(h, this_span(h, a)?)?;
    Ok(num(float((e - s) as u64)))
}

fn span_story(h: &Host, a: &[Data]) -> Answer {
    let r = this_span(h, a)?;
    resolve(h, r)?;
    Ok(story_ref(h, r.story))
}

fn span_paragraph_length(h: &Host, a: &[Data]) -> Answer {
    let (index, s, e, _) = resolve(h, this_span(h, a)?)?;
    let p = touched(&index.paras, s, e).next().and_then(|i| index.paras.get(i)).map_or(0, |(x, y)| y - x);
    Ok(num(float(p as u64)))
}

pub(super) fn span_part(h: &Host, a: &[Data], class: &str) -> Answer {
    let r = this_span(h, a)?;
    let (_, s, e, stamp) = resolve(h, r)?;
    Ok(span_ref(h, r.story, s, e, stamp, class))
}

fn span_characters(h: &Host, a: &[Data]) -> Answer {
    span_part(h, a, "StoryCharacters")
}

fn span_words(h: &Host, a: &[Data]) -> Answer {
    span_part(h, a, "StoryWords")
}

fn span_paragraphs(h: &Host, a: &[Data]) -> Answer {
    span_part(h, a, "StoryParagraphs")
}

fn this_part(h: &Host, a: &[Data]) -> std::result::Result<(StorySpan, Part), HostError> {
    let part = STORY_PARTS.iter().find(|(c, _)| handle_of(arg(a, 0), c).is_some()).map(|(_, p)| *p);
    let part = part.ok_or_else(|| HostError::Type("this is not a collection of text".into()))?;
    Ok((span_of(h, arg(a, 0), &STORY_PARTS.map(|(c, _)| c))?, part))
}

pub(super) fn part_typename(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    resolve(h, r)?;
    Ok(text(PARTS.iter().find(|(_, p)| *p == part).map_or("Characters", |(c, _)| c)))
}

fn span_typename(h: &Host, a: &[Data]) -> Answer {
    resolve(h, this_span(h, a)?)?;
    Ok(text("TextRange"))
}

fn story_typename(h: &Host, a: &[Data]) -> Answer {
    this_story(h, a)?;
    Ok(text("Story"))
}

pub(super) fn part_length(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    let (index, s, e, _) = resolve(h, r)?;
    let (items, _) = lists::items(&index, part, s, e, || lists::story_lines(h, r, &index))?;
    Ok(num(float(items.len() as u64)))
}

pub(super) fn part_parent(h: &Host, a: &[Data]) -> Answer {
    let (r, _) = this_part(h, a)?;
    let (_, s, e, stamp) = resolve(h, r)?;
    Ok(span_ref(h, r.story, s, e, stamp, "StoryRange"))
}

pub(super) fn part_at(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let Some(i) = usize_of(*n) else { return Ok(Data::Undefined) };
    let (index, s, e, stamp) = resolve(h, r)?;
    let (items, list) = lists::items(&index, part, s, e, || lists::story_lines(h, r, &index))?;
    let Some(k) = items.start.checked_add(i).filter(|k| *k < items.end) else { return Ok(Data::Undefined) };
    let class = if part == Part::InsertionPoints { "StoryInsertionPoint" } else { "StoryRange" };
    Ok(list.span(&index, k).map_or(Data::Undefined, |(x, y)| span_ref(h, r.story, x, y, stamp, class)))
}

/// `index(itemKey)`.
pub(super) fn part_index(h: &Host, a: &[Data]) -> Answer {
    lists::by_key(h, a, part_at)
}

/// `removeAll()`: deletes the text of every item.
pub(super) fn part_remove_all(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    if part == Part::Words {
        return words::remove_all_of_story(h, r);
    }
    let (index, s, e, stamp) = resolve(h, r)?;
    let (items, list) = lists::items(&index, part, s, e, || lists::story_lines(h, r, &index))?;
    match lists::removed(&index, &items, &list) {
        Some((start, end)) => write_contents(h, StorySpan { start, end, stamp, ..r }, &text("")),
        None => Ok(Data::Undefined),
    }
}

/// Where the text `rel`, `add`'s `relativeObject`, is in the story of `r`, whose index is `index`:
/// a range or an insertion point of the story, or a text range, insertion point or text frame of one
/// of its frames.
fn relative(h: &Host, r: StorySpan, index: &Index, rel: &Data) -> std::result::Result<(usize, usize), HostError> {
    let other = || HostError::Error("relativeObject must be text of the same story".into());
    let point = handle_of(rel, "StoryInsertionPoint").is_some();
    if point || handle_of(rel, "StoryRange").is_some() {
        let t = if point { lists::this_story_point(h, std::slice::from_ref(rel))?.0 } else { span_of(h, rel, &["StoryRange"])? };
        if t.story.doc.uid != r.story.doc.uid {
            return Err(other());
        }
        with_doc(h, r.story.doc, |_, st| {
            let same = charged_frames(h, st, r.story.id)? == charged_frames(h, st, t.story.id)?;
            if same { Ok(()) } else { Err(other()) }
        })?;
        let (_, s, e, _) = resolve(h, t)?;
        return Ok((s, e));
    }
    let t = super::relative_span(h, rel)?;
    if t.item.doc.uid != r.story.doc.uid {
        return Err(other());
    }
    let (_, s, e, _) = super::resolve(h, t)?;
    let start = with_doc(h, r.story.doc, |_, st| {
        let frames = charged_frames(h, st, r.story.id)?;
        let i = frames.iter().position(|f| *f == t.item.id).ok_or_else(other)?;
        Ok::<_, HostError>(story_text(st, &frames[..i]).len())
    })?;
    let start = index.text[..start].encode_utf16().count();
    Ok((start + s, start + e))
}

/// `add(contents, relativeObject?, insertionLocation?)` and, with `before`, `addBefore(contents)`,
/// as [`super::part_add`] adds them to a frame's text. [`replace`] chooses the frame it goes into.
/// → the range of `contents`.
fn part_add(h: &Host, a: &[Data], before: bool) -> Answer {
    let (r, part) = this_part(h, a)?;
    let contents = super::contents_of(arg(a, 1))?;
    let (index, s, e, _) = resolve(h, r)?;
    let (at, after) = if before || matches!(arg(a, 2), Data::Undefined) {
        let (items, list) = lists::items(&index, part, s, e, || lists::story_lines(h, r, &index))?;
        lists::edge(&index, &items, &list, (s, e), before)
    } else {
        let (x, y) = relative(h, r, &index, arg(a, 2))?;
        if super::text_placement(arg(a, 3))? { (y, true) } else { (x, false) }
    };
    // A place inside a character (between the two halves of a surrogate pair) moves to its edge.
    let b = index.byte(at, after);
    let at = index.text[..b].encode_utf16().count();
    let mut start = at;
    if !contents.is_empty() {
        let (lead, trail) = super::kept_apart(part, &index.text, b, &contents);
        let insert = format!("{lead}{contents}{trail}");
        replace(h, r.story, b, b, &insert)?;
        record(h, r.story, &index, at, 0, &insert, How::Replaced)?;
        start += lead.encode_utf16().count();
    }
    let (_, stamp) = with_doc(h, r.story.doc, |_, st| observe(h, st, r.story.id))?;
    Ok(span_ref(h, r.story, start, start + contents.encode_utf16().count(), stamp, "StoryRange"))
}

fn part_add_after(h: &Host, a: &[Data]) -> Answer {
    part_add(h, a, false)
}

fn part_add_before(h: &Host, a: &[Data]) -> Answer {
    part_add(h, a, true)
}

// ---- Stories ----

fn doc_stories_impl(h: &Host, a: &[Data]) -> Answer {
    let doc = doc_of(h, arg(a, 0), "Document")?;
    Ok(host_ref("Stories", &[float(h.run), float(doc.uid)]))
}

/// `document.stories`.
pub(in crate::script::dom) fn doc_stories(link: &Link) -> HostMember {
    get(link, doc_stories_impl)
}

/// The first frame of each story of the document in paint order, kept while the document is
/// unchanged.
fn heads(h: &Host, st: &DocState) -> std::result::Result<Rc<Vec<NodeId>>, HostError> {
    if let Some((uid, doc, ids)) = &*h.dom.text.stories.list.borrow()
        && *uid == st.uid
        && std::ptr::eq(doc.as_ptr(), Arc::as_ptr(&st.doc))
    {
        return Ok(ids.clone());
    }
    let ids = frame_ids(h, st)?;
    h.charge_call(ids.len() as u64 + st.doc.text_threads.iter().map(|t| t.len() as u64).sum::<u64>())?;
    // A frame listed by an earlier thread belongs to that one, as `story_of` finds it.
    let (mut threaded, mut first) = (HashSet::new(), HashSet::new());
    let mut seen = HashSet::new();
    for thread in &st.doc.text_threads {
        let live: Vec<NodeId> = thread.iter().copied().filter(|f| threadable(st, *f) && seen.insert(*f)).collect();
        if live.len() >= 2 {
            first.insert(live[0]);
            threaded.extend(live);
        }
    }
    let heads: Vec<NodeId> = ids.iter().copied().filter(|id| !threaded.contains(id) || first.contains(id)).collect();
    let heads = Rc::new(heads);
    *h.dom.text.stories.list.borrow_mut() = Some((st.uid, Arc::downgrade(&st.doc), heads.clone()));
    Ok(heads)
}

fn stories_doc(h: &Host, a: &[Data]) -> std::result::Result<Doc, HostError> {
    doc_of(h, arg(a, 0), "Stories")
}

fn stories_length(h: &Host, a: &[Data]) -> Answer {
    let doc = stories_doc(h, a)?;
    let n = with_doc(h, doc, |_, st| heads(h, st).map(|l| l.len()))?;
    Ok(num(float(n as u64)))
}

fn stories_typename(h: &Host, a: &[Data]) -> Answer {
    stories_doc(h, a)?;
    Ok(text("Stories"))
}

fn stories_parent(h: &Host, a: &[Data]) -> Answer {
    let doc = stories_doc(h, a)?;
    Ok(doc_ref(h, doc.uid))
}

fn stories_at(h: &Host, a: &[Data]) -> Answer {
    let doc = stories_doc(h, a)?;
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let Some(i) = usize_of(*n) else { return Ok(Data::Undefined) };
    let id = with_doc(h, doc, |_, st| heads(h, st).map(|l| l.get(i).copied()))?;
    Ok(id.map_or(Data::Undefined, |id| story_ref(h, Item { doc, id })))
}

/// `stories.index(key)`: by number, or by the name of a story's first frame.
fn stories_index(h: &Host, a: &[Data]) -> Answer {
    let doc = stories_doc(h, a)?;
    match arg(a, 1) {
        Data::Number(_) => match stories_at(h, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            d => Ok(d),
        },
        Data::String(name) => {
            let id = with_doc(h, doc, |_, st| {
                let list = heads(h, st)?;
                h.charge_call(list.len() as u64)?;
                Ok::<_, HostError>(list.iter().copied().find(|i| st.doc.node(*i).and_then(|n| n.name.as_deref()) == Some(name.as_str())))
            })?;
            id.map(|id| story_ref(h, Item { doc, id })).ok_or_else(|| HostError::Error(NOT_FOUND.into()))
        }
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

// ---- classes ----

/// A member of the range of a story of two or more frames that is not available yet: reading or
/// assigning it throws, after the check that the range is still there, and `reflect` leaves it out.
fn range_later(link: &Link, name: &'static str) -> Described {
    let message = format!("TextRange.{name} is not available yet");
    let l = link.clone();
    let f: HostFunction = Rc::new(move |a: Vec<Data>| {
        let h = current(&l)?;
        h.charge_call(16)?;
        resolve(&h, this_span(&h, &a)?)?;
        Err(HostError::Error(message.clone()))
    });
    (name.to_string(), HostMember::Unavailable(f), MemberInfo { unavailable: true, ..MemberInfo::default() })
}

/// The members of `TextFrame` this module adds.
pub(super) fn frame_members(l: &Link) -> Vec<Described> {
    named(vec![
        ("nextFrame", property(l, next_frame, set_next_frame), typed("TextFrame")),
        ("previousFrame", property(l, previous_frame, set_previous_frame), typed("TextFrame")),
        ("story", get(l, frame_story), typed("Story")),
    ])
}

/// `TextRange.story`.
pub(super) fn range_member(l: &Link) -> Described {
    ("story".into(), get(l, range_story), typed("Story"))
}

/// `Story`, `Stories` and the range and collections of the text of a story of two or more frames.
pub(super) fn classes(l: &Link) -> Vec<HostClass> {
    let collection = |t: &str| MemberInfo { collection: true, ..typed(t) };
    let mut story = named(vec![
        ("typename", get(l, story_typename), typed("string")),
        ("parent", get(l, story_parent), typed("Document")),
        ("length", get(l, story_length), typed("number")),
        ("textFrames", get(l, story_frames), typed("Array")),
        ("textRange", get(l, story_text_range), typed("*")),
        ("characters", get(l, story_characters), collection("*")),
        ("words", get(l, story_words), collection("*")),
        ("paragraphs", get(l, story_paragraphs), collection("*")),
    ]);
    story.push(super::selection::story_member(l));
    story.extend(lists::story_members(l));
    let mut range = named(vec![
        ("typename", get(l, span_typename), typed("string")),
        ("parent", get(l, span_story), typed("Story")),
        ("story", get(l, span_story), typed("Story")),
        ("contents", property(l, span_contents, span_set_contents), typed("string")),
        ("start", read_only(l, span_start, "TextRange", "start"), typed("number")),
        ("end", read_only(l, span_end, "TextRange", "end"), typed("number")),
        ("characterOffset", read_only(l, span_start, "TextRange", "characterOffset"), typed("number")),
        ("length", read_only(l, span_length, "TextRange", "length"), typed("number")),
        ("characters", get(l, span_characters), collection("StoryCharacters")),
        ("words", get(l, span_words), collection("StoryWords")),
        ("paragraphs", get(l, span_paragraphs), collection("StoryParagraphs")),
        ("getParagraphLength", method(l, span_paragraph_length), returns("number", &[])),
        ("remove", method(l, span_remove), returns("undefined", &[])),
    ]);
    range.extend(super::edits::members(l));
    range.extend(super::selection::range_members(l));
    range.extend(lists::span_members(l));
    range.extend(
        [
            "characterAttributes",
            "paragraphAttributes",
            "kerning",
            "characterStyles",
            "paragraphStyles",
            "getTextRunLength",
            "getLocalCharOverridesJSON",
            "getLocalParaOverridesJSON",
        ]
        .into_iter()
        .chain(ATTRS.iter().map(|(n, _)| *n))
        .map(|m| range_later(l, m)),
    );
    let part = |name: &'static str| {
        let members = named(vec![
            ("typename", get(l, part_typename), typed("string")),
            ("length", get(l, part_length), typed("number")),
            ("parent", get(l, part_parent), typed("StoryRange")),
            ("index", method(l, part_index), returns("StoryRange", &[("itemKey", "*")])),
            ("add", method(l, part_add_after), returns("StoryRange", &[("contents", "string"), ("relativeObject", "*")])),
            ("addBefore", method(l, part_add_before), returns("StoryRange", &[("contents", "string")])),
            ("removeAll", method(l, part_remove_all), returns("undefined", &[])),
        ]);
        class(name, None, members, Some(function(l, part_at)))
    };
    vec![
        class("Story", None, story, None),
        class("StoryRange", None, range, None),
        part("StoryCharacters"),
        part("StoryWords"),
        part("StoryParagraphs"),
        class(
            "Stories",
            None,
            named(vec![
                ("typename", get(l, stories_typename), typed("string")),
                ("length", get(l, stories_length), typed("number")),
                ("parent", get(l, stories_parent), typed("Document")),
                ("index", method(l, stories_index), returns("number", &[("itemKey", "*")])),
            ]),
            Some(function(l, stories_at)),
        ),
    ]
}
