//! The text a script selects: `TextRange.select` and `deSelect`, and `textSelection` of a text
//! frame, a text range and a story, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextRange/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Story/> describe them. While text is selected,
//! `selection` of its document gives the text range, as
//! <https://ai-scripting.docsforadobe.dev/jsobjref/Document/> describes it.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - One text range is selected at a time in a run: a run of characters in one text frame, or the
//!   whole text of a story of two or more frames, which is what the Type tool can select. A range
//!   that reaches over several frames and is not the whole story is refused.
//! - `select()` makes the range's text frame the only selected object. A frame that cannot be
//!   selected, such as a hidden or locked one, is refused. An empty range is an insertion point.
//! - `select(true)` joins the range to the selected text when they overlap or touch, and throws
//!   when they do not. With no characters selected in the document, it selects the range and keeps
//!   the other selected objects selected, the text frame of an insertion point included.
//! - `deSelect()` takes the range's characters out of the selected text. When it takes all of them,
//!   or an insertion point is in the range or at an end of it, no text is selected and the text
//!   frame stays selected as an object. Taking characters out of the middle, which would leave two
//!   ranges, is refused.
//! - `textSelection` lists the part of the selected text that is in the text it is read from: one
//!   text range, or none.
//! - The selected text keeps its place through the script's edits as a text range does. No text is
//!   selected any more when its range is stale, when its characters come to be in several frames
//!   and are not the whole text of the story, when a command or a step of a batch selects or
//!   deselects objects of its document, the text frame itself included, and after `app.selectTool`
//!   with a tool that cannot hold a text selection.
//! - When text selected through its story comes to be in another text frame, that frame is selected
//!   in place of the one that selecting the text selected, and the other selected objects stay
//!   selected. When that frame cannot be selected, neither the text nor the frame it was in is
//!   selected any more, also when the frame it was in was selected as an object before the text.
//!   The current layer and the default fill and stroke stay as they are. The steps
//!   of one batch act on the objects that were selected before the text moved.
//! - Selecting text changes no document and makes no undo step. The Type tool selects the text when
//!   the run ends without an error, when the text's document is the active one then.
//! - The text the person has selected in the active document when the run starts, or the insertion
//!   point there, is the selected text of the run ([`start`]). It counts toward the run's data
//!   limit. When the script does not select other text and does not end the selection, the tool
//!   has it again after the run, with the caret at the same end ([`crate::script::user_text`]).
//! - After Select All in a story, the frame the person put the caret in is the selected object
//!   until the run ends, also when the script adds text to the story. When the selected text is in
//!   another frame alone by then and is not all of the story, that frame is selected.

use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use vectorcraft_js::{Data, HostError};
use vectorcraft_text::edit::{floor_char, runs_len};

use super::super::{
    Answer, Described, Doc, Host, Item, Link, arg, boolean, command, ends_run, get, handle_of, method, named, on_doc, returns, typed, with_doc,
};
use super::edits::{Place, Whole, place_of, range_at, this_place, whole};
use super::{text_of, threads};
use crate::{Document, NodeId, Selection};

/// The error for a range the Type tool cannot select.
const SEVERAL_FRAMES: &str = "a text selection is in one text frame or is the whole story: this range is part of the text of several frames";
/// The error for a range that does not touch the selected text it is added to.
const APART: &str = "addToDocument: the range does not touch the selected text, and only one range of text can be selected";
/// The error for `deSelect` on the middle of the selected text.
const MIDDLE: &str = "deSelect: the range is in the middle of the selected text, and only one range of text can be selected";

/// The selected text for the tool, at the end of the run.
#[derive(Clone)]
pub(in crate::script) struct ToolText {
    /// The uid of its document.
    pub(in crate::script) uid: u64,
    /// The `textSelection` option of a type tool.
    pub(in crate::script) selection: Value,
    /// Whether it is the selection the person made before the run.
    pub(in crate::script) users: bool,
}

/// The selected text of a run.
#[derive(Clone)]
pub(super) struct Held {
    /// The text range, an object the script does not have.
    range: Data,
    /// The uid of its document and the document's revert count.
    uid: u64,
    reverts: u64,
    /// The document as it was when [`settle`] last looked at the text.
    doc: Weak<Document>,
    /// The text frame the text is in, or the first one that holds text of a whole story.
    frame: NodeId,
    /// Whether selecting the text is what selected `frame`.
    own: bool,
    /// The document's selection since the text was selected or came to be in `frame`.
    objects: Selection,
    /// `frame`, `own` and `objects` as they were while the text was in other frames of the story,
    /// one entry a frame ([`step_back`]).
    past: Vec<(NodeId, bool, Selection)>,
    /// The `textSelection` option of the person's tool, for the text the person selected.
    users: Option<Value>,
}

impl Held {
    /// Whether this is the whole story the person selected, all of it, and `p` is where it is now.
    /// It goes with the frame the person put the caret in, which may hold none of the text.
    fn users_story(&self, p: &Place) -> bool {
        let w = &p.whole;
        self.users.is_some() && w.story && w.frames.len() > 1 && w.frames.contains(&self.frame) && p.start == 0 && p.end == w.index.text.len()
    }
}

/// The selected text as it is now.
pub(super) struct Picked {
    pub(super) place: Place,
    pub(super) reach: Reach,
}

/// Where the Type tool selects a range of text.
pub(super) enum Reach {
    /// Bytes `start..end` of one frame's text.
    Frame { frame: NodeId, start: usize, end: usize },
    /// The whole text of a story, with the first frame that holds text and the bytes it holds.
    Story { frame: NodeId, end: usize },
}

impl Reach {
    fn frame(&self) -> NodeId {
        match self {
            Self::Frame { frame, .. } | Self::Story { frame, .. } => *frame,
        }
    }
}

/// Where bytes `start..end` of the story's text are, charged to the run by the length of the text
/// `w` holds and the frames of its story. An insertion point is in the frame `w` is the text of,
/// or, for the text of a story, in the frame of the character before it.
fn reach(h: &Host, w: &Whole, start: usize, end: usize) -> std::result::Result<Option<Reach>, HostError> {
    h.charge_call(w.index.text.len() as u64 + w.frames.len() as u64)?;
    if start == end && !w.story {
        return Ok(start.checked_sub(w.before).map(|at| Reach::Frame { frame: w.item.id, start: at, end: at }));
    }
    let spans = with_doc(h, w.item.doc, |_, st| threads::spans_of(st, &w.frames));
    let found = if start == end {
        spans.iter().find(|(_, x, y)| *x < start && start <= *y).or(spans.first())
    } else {
        spans.iter().find(|(_, x, y)| *x <= start && end <= *y)
    };
    if let Some(&(frame, x, _)) = found {
        return Ok(Some(Reach::Frame { frame, start: start - x, end: end - x }));
    }
    let total = spans.last().map_or(0, |(_, _, y)| *y);
    let first = spans.iter().find(|(_, x, y)| x < y);
    Ok(first.filter(|_| start == 0 && end == total).map(|&(frame, x, y)| Reach::Story { frame, end: y - x }))
}

/// The objects, anchor points and segments `s` lists, which a comparison reads.
fn size(s: &Selection) -> u64 {
    let anchors: usize = s.anchors.values().map(|a| a.len()).sum();
    let segments: usize = s.segments.values().map(|a| a.len()).sum();
    (s.objects.len() + anchors + segments) as u64
}

/// Forgets the selected text when its document was closed or reverted, its frame is gone, or the
/// document's selection is another one than when the text was selected. It does not look at the
/// text, which an edit through the object model records after its command.
pub(in crate::script) fn follow(h: &Host) -> std::result::Result<(), HostError> {
    let gone = {
        let held = h.dom.text.selected.borrow();
        let Some(held) = held.as_ref() else { return Ok(()) };
        h.charge_call(size(&held.objects))?;
        let s = h.session.borrow();
        let st = s.documents().iter().find(|d| d.uid == held.uid);
        !st.is_some_and(|st| st.reverts == held.reverts && text_of(st, held.frame).is_some() && st.selection == held.objects)
    };
    if gone {
        end(h);
    }
    Ok(())
}

/// Whether the command `id` with `params`, which gave `reply`, is one that chooses the selected
/// objects and can pick a text frame that is the only selected object already. [`follow`] sees a
/// command that changes the selection. A command that edits the objects its `ids` name is not one,
/// so an edit of the text frame keeps the text selected.
pub(in crate::script) fn selects_objects(id: &str, params: &Value, reply: &Value) -> bool {
    // The `select.` commands that keep the selected objects.
    const KEEP: [&str; 8] = [
        "select.save",
        "select.savedList",
        "select.globalEditExclude",
        "select.update",
        "select.editSaved",
        "select.markSizeReference",
        "select.clearSizeReference",
        "select.globalEditOptions",
    ];
    let on = |key: &str| params.get(key).and_then(Value::as_bool) == Some(true);
    match id {
        "layer.selectAll" | "layer.selectHighlighted" | "appearance.targetContents" | "addon.select.byArtboards" | "addon.color.select" => true,
        "object.clippingMask.editContents" | "object.clippingMask.editMask" => true,
        "object.envelope.editContents" => reply["editing"] == true,
        "layer.target" => !on("preserveSelection"),
        "document.find" | "art.find" => crate::find_selects(id, params),
        "edit.findNext" => reply["selected"] == true,
        "edit.searchSelect" => reply["matched"].as_u64().is_some_and(|matched| matched > 0),
        // It selects nothing for issues that are artboards.
        "addon.cleanup.show" => reply["ids"].as_array().is_some_and(|ids| !ids.is_empty()),
        _ => id.starts_with("select.") && !KEEP.contains(&id),
    }
}

/// [`follow`] after the command `id` ran with `params` on the active document and gave `reply`. A
/// command that selects objects leaves no text selected there, also when the objects were selected
/// already.
pub(in crate::script) fn after(h: &Host, id: &str, params: &Value, reply: &Value) -> std::result::Result<(), HostError> {
    if selects_objects(id, params, reply) {
        let uid = h.session.borrow().active().map(|st| st.uid);
        if let Some(uid) = uid {
            end_in(h, uid);
        }
    }
    // A step of a batch that ended the text selection left none selected already.
    if matches!(id, "edit.undo" | "edit.redo" | "command.batch" | "action.batch") {
        step_back(h);
    }
    follow(h)
}

/// The uid of the document text is selected in, that document's selection since then, and its
/// selections while the text was in other frames of the story, which Undo and Redo can put back.
pub(in crate::script::dom) fn rests_on(h: &Host) -> Option<(u64, Selection, Vec<Selection>)> {
    let selected = h.dom.text.selected.borrow();
    selected.as_ref().map(|held| (held.uid, held.objects.clone(), held.past.iter().map(|(_, _, objects)| objects.clone()).collect()))
}

/// No text is selected from here on.
pub(in crate::script::dom) fn end(h: &Host) {
    *h.dom.text.selected.borrow_mut() = None;
}

/// The script chose the selected objects of the document `uid`, so none of its text is selected
/// from here on.
pub(in crate::script::dom) fn end_in(h: &Host, uid: u64) {
    h.dom.text.selected.borrow_mut().take_if(|held| held.uid == uid);
    h.dom.text.objects_chosen.borrow_mut().insert(uid);
}

/// [`end_in`] the document that has text selected.
pub(in crate::script::dom) fn end_for_objects(h: &Host) {
    let uid = h.dom.text.selected.borrow().as_ref().map(|held| held.uid);
    if let Some(uid) = uid {
        end_in(h, uid);
    }
}

/// Before a call of the script that may read the selected objects or act on them: when the selected
/// text came to be in another text frame, [`current`] selects that frame. Only the text of a story
/// can move to another frame, and it is looked at once for each change of its document. Text the
/// person selected keeps the frame the person selected until the run ends ([`for_tool`]), so a
/// script that does not read it is not charged for it again.
pub(in crate::script::dom) fn settle(h: &Host) -> std::result::Result<(), HostError> {
    let uid = {
        let mut selected = h.dom.text.selected.borrow_mut();
        let moves = |held: &&mut Held| held.users.is_none() && handle_of(&held.range, "StoryRange").is_some();
        let Some(held) = selected.as_mut().filter(moves) else { return Ok(()) };
        let s = h.session.borrow();
        let Some(st) = s.documents().iter().find(|d| d.uid == held.uid) else { return Ok(()) };
        if std::ptr::eq(held.doc.as_ptr(), Arc::as_ptr(&st.doc)) {
            return Ok(());
        }
        held.doc = Arc::downgrade(&st.doc);
        held.uid
    };
    current(h, uid).map(|_| ())
}

/// Selects `frame`, which the text of `held` is in now, in place of the frame that selecting the
/// text selected. When `frame` cannot be selected, neither the text nor the frame it was in is
/// selected any more, also when that frame was selected as an object before the text. The journal
/// holds the change, and the current layer, the default fill and stroke and the other selected
/// objects stay as they are. → whether the text is still selected.
fn follow_to(h: &Host, doc: Doc, held: Held, frame: NodeId) -> std::result::Result<bool, HostError> {
    let item = with_doc(h, doc, |_, st| super::super::item_ref(h, st, frame));
    let selectable = match super::super::selection_ids(h, doc, &item) {
        Err(e) if ends_run(&e) => return Err(e),
        r => r.is_ok(),
    };
    h.charge_call(size(&held.objects))?;
    // A frame in a selected group is selected with it.
    let own = selectable && with_doc(h, doc, |_, st| !st.selection.contains_object(&st.doc, frame));
    let mut selection = held.objects.clone();
    if held.own || !selectable {
        selection.remove(held.frame);
    }
    if own {
        selection.add(frame);
    }
    let objects = {
        let mut s = h.session.borrow_mut();
        // This loads the paints of the selected objects as the default ones.
        let paint = s.paint.clone();
        let restored = s.restore_selection(held.uid, selection);
        s.paint = paint;
        restored.map_err(|e| HostError::Error(e.to_string()))?;
        let Some(st) = s.document_mut(held.uid) else { return Ok(false) };
        st.selection.clone()
    };
    let Held { range, uid, reverts, doc: seen, mut past, users, .. } = held;
    past.retain(|(f, ..)| *f != held.frame && *f != frame);
    past.push((held.frame, held.own, held.objects));
    *h.dom.text.selected.borrow_mut() = selectable.then_some(Held { range, uid, reverts, doc: seen, frame, own, objects, past, users });
    Ok(selectable)
}

/// After Undo or Redo, on its own or as a step of a batch: the step may give the document the
/// selection it had while the selected text was in another frame, which that text then still goes
/// with. [`settle`] looks at the text next.
fn step_back(h: &Host) {
    let mut selected = h.dom.text.selected.borrow_mut();
    let Some(held) = selected.as_mut() else { return };
    let s = h.session.borrow();
    let Some(st) = s.documents().iter().find(|d| d.uid == held.uid).filter(|st| st.selection != held.objects) else { return };
    if let Some(i) = held.past.iter().position(|(_, _, objects)| *objects == st.selection) {
        let (frame, own, objects) = held.past.remove(i);
        let left = (std::mem::replace(&mut held.frame, frame), std::mem::replace(&mut held.own, own), std::mem::replace(&mut held.objects, objects));
        held.past.push(left);
    }
}

/// The selected text of the document `uid` as it is now. When text the script selected came to be
/// in another text frame, that frame is selected first ([`follow_to`]).
pub(super) fn current(h: &Host, uid: u64) -> std::result::Result<Option<Picked>, HostError> {
    follow(h)?;
    let Some(held) = h.dom.text.selected.borrow().clone().filter(|held| held.uid == uid) else { return Ok(None) };
    let place = match place_of(h, &held.range) {
        Ok(place) => place,
        Err(e) if ends_run(&e) => return Err(e),
        // The range is stale.
        Err(_) => {
            end(h);
            return Ok(None);
        }
    };
    let Some(reach) = reach(h, &place.whole, place.start, place.end)? else {
        end(h);
        return Ok(None);
    };
    if reach.frame() != held.frame && held.users.is_none() && !follow_to(h, place.whole.item.doc, held, reach.frame())? {
        return Ok(None);
    }
    Ok(Some(Picked { place, reach }))
}

/// What selecting text does with the objects selected already.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Others {
    /// They are deselected.
    Drop,
    /// They stay selected.
    Keep,
    /// They stay selected, without the frame that only the text selected until now selected.
    Follow,
}

/// Selects bytes `start..end` of the story's text `w` is of and the text frame, and does what
/// `others` says with the objects selected already.
pub(super) fn hold(h: &Host, w: &Whole, start: usize, end: usize, others: Others) -> std::result::Result<(), HostError> {
    let doc = w.item.doc;
    let Some(reach) = reach(h, w, start, end)? else { return Err(HostError::Error(SEVERAL_FRAMES.into())) };
    let range = range_at(h, w, start, end)?;
    let frame = reach.frame();
    let item = with_doc(h, doc, |_, st| super::super::item_ref(h, st, frame));
    let mut own = true;
    let mut past = Vec::new();
    if others == Others::Drop {
        let ids = super::super::selection_ids(h, doc, &item)?;
        super::super::set_selection(h, doc, ids)?;
    } else {
        let last = h.dom.text.selected.borrow().as_ref().filter(|held| held.uid == doc.uid).map(|held| (held.frame, held.own));
        // The frame that text is selected in already can be selected through a group it is in.
        let same = last.filter(|(f, _)| *f == frame);
        if same.is_some() || with_doc(h, doc, |_, st| st.selection.objects.contains(&frame)) {
            own = same.is_some_and(|(_, own)| own);
        } else {
            super::super::selection_ids(h, doc, &item)?;
            // Text that moves to another frame of a selected group keeps the group selected.
            own = others == Others::Keep || with_doc(h, doc, |_, st| !st.selection.contains_object(&st.doc, frame));
            if own {
                on_doc(h, doc.uid, false, |h| command(h, "select.add", &json!({"ids": [frame.0]})))?;
            }
        }
        // The text joined to or left of the selected text in the same frame keeps its past frames.
        if others == Others::Follow
            && last.is_some_and(|(f, _)| f == frame)
            && let Some(held) = h.dom.text.selected.borrow_mut().as_mut()
        {
            past = std::mem::take(&mut held.past);
        }
        if let Some((f, true)) = last.filter(|(f, _)| others == Others::Follow && *f != frame) {
            on_doc(h, doc.uid, false, |h| command(h, "select.remove", &json!({"ids": [f.0]})))?;
        }
    }
    let (objects, reverts, now) = with_doc(h, doc, |_, st| (st.selection.clone(), st.reverts, Arc::downgrade(&st.doc)));
    h.charge_call(size(&objects))?;
    *h.dom.text.selected.borrow_mut() = Some(Held { range, uid: doc.uid, reverts, doc: now, frame, own, objects, past, users: None });
    Ok(())
}

/// Starts the run with the text the person has selected in the active document: `option`, the
/// tool's `textSelection`. The run has no text selected when that text cannot be read.
pub(in crate::script) fn start(h: &Host) -> std::result::Result<(), HostError> {
    let Some((uid, option)) = h.dom.text.users.borrow_mut().take() else { return Ok(()) };
    match start_with(h, uid, option) {
        Err(e) if ends_run(&e) => Err(e),
        _ => Ok(()),
    }
}

fn start_with(h: &Host, uid: u64, option: Value) -> std::result::Result<(), HostError> {
    let index = h.session.borrow().documents().iter().position(|d| d.uid == uid);
    let (Some(index), Some(frame)) = (index, option["editing"].as_u64().map(NodeId)) else { return Ok(()) };
    let doc = Doc { index, uid };
    let item = Item { doc, id: frame };
    let mut w = whole(h, item, false)?;
    h.charge_call(w.index.text.len() as u64)?;
    let (start, end) = if option.get("story").is_some() && w.frames.len() > 1 {
        w = whole(h, item, true)?;
        (0, w.index.text.len())
    } else {
        // After Select All the caret is past the end of the text.
        let at = |k: &str| w.before + floor_char(&w.index.text, option[k].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0));
        let (anchor, caret) = (at("anchor"), at("caret"));
        (anchor.min(caret), anchor.max(caret))
    };
    let range = range_at(h, &w, start, end)?;
    let (objects, reverts, now) = with_doc(h, doc, |_, st| (st.selection.clone(), st.reverts, Arc::downgrade(&st.doc)));
    h.charge_call(size(&objects))?;
    let own = objects.objects == [frame];
    *h.dom.text.selected.borrow_mut() = Some(Held { range, uid, reverts, doc: now, frame, own, objects, past: Vec::new(), users: Some(option) });
    Ok(())
}

/// Selects the text of `p`, or with `add` joins it to the selected text of its document.
fn choose(h: &Host, p: &Place, add: bool) -> Answer {
    let held = if add { current(h, p.whole.item.doc.uid)? } else { None };
    // An insertion point has no characters to keep selected.
    let (start, end, others) = match held.map(|q| q.place).filter(|q| q.start < q.end) {
        None => (p.start, p.end, if add { Others::Keep } else { Others::Drop }),
        Some(q) if q.whole.frames != p.whole.frames || p.start > q.end || q.start > p.end => return Err(HostError::Error(APART.into())),
        Some(q) => (p.start.min(q.start), p.end.max(q.end), Others::Follow),
    };
    hold(h, &p.whole, start, end, others)?;
    Ok(Data::Undefined)
}

/// `select(addToDocument?)`.
fn select(h: &Host, a: &[Data]) -> Answer {
    let add = match arg(a, 1) {
        Data::Undefined => false,
        d => boolean(d, "addToDocument")?,
    };
    choose(h, &this_place(h, a)?, add)
}

/// `deSelect()`.
fn deselect(h: &Host, a: &[Data]) -> Answer {
    let p = this_place(h, a)?;
    let Some(Picked { place: q, .. }) = current(h, p.whole.item.doc.uid)? else { return Ok(Data::Undefined) };
    if q.whole.frames != p.whole.frames {
        return Ok(Data::Undefined);
    }
    if p.start <= q.start && q.end <= p.end {
        end_in(h, p.whole.item.doc.uid);
        return Ok(Data::Undefined);
    }
    if p.start == p.end || p.end <= q.start || q.end <= p.start {
        return Ok(Data::Undefined);
    }
    let (start, end) = match (p.start <= q.start, q.end <= p.end) {
        (true, _) => (p.end, q.end),
        (_, true) => (q.start, p.start),
        _ => return Err(HostError::Error(MIDDLE.into())),
    };
    hold(h, &q.whole, start, end, Others::Follow)?;
    Ok(Data::Undefined)
}

/// The part of the selected text that is in `p`, as a list of one text range or none.
fn part_in(h: &Host, p: &Place) -> Answer {
    let Some(Picked { place: q, reach }) = current(h, p.whole.item.doc.uid)? else { return Ok(Data::Array(Vec::new())) };
    let (start, end) = (p.start.max(q.start), p.end.min(q.end));
    // An insertion point between two frames is in one of them.
    let here = if q.start == q.end { start == end && (p.whole.story || p.whole.item.id == reach.frame()) } else { start < end };
    if q.whole.frames != p.whole.frames || !here {
        return Ok(Data::Array(Vec::new()));
    }
    Ok(Data::Array(vec![range_at(h, &p.whole, start, end)?]))
}

/// `TextFrame.textSelection` and `TextRange.textSelection`.
fn text_selection(h: &Host, a: &[Data]) -> Answer {
    part_in(h, &place_of(h, arg(a, 0))?)
}

/// `Story.textSelection`.
fn story_selection(h: &Host, a: &[Data]) -> Answer {
    let story: Item = threads::this_story(h, a)?;
    let long = threads::single(h, story)?.is_none();
    let whole = whole(h, story, long)?;
    let (start, end) = (whole.before, whole.before + whole.index.text.len());
    part_in(h, &Place { whole, start, end })
}

/// The selected text of the document `uid`, which its `selection` gives, when some is selected.
pub(in crate::script::dom) fn selected_range(h: &Host, uid: u64) -> std::result::Result<Option<Data>, HostError> {
    match current(h, uid)? {
        Some(Picked { place: q, .. }) => range_at(h, &q.whole, q.start, q.end).map(Some),
        None => Ok(None),
    }
}

/// `selection = range` of `doc`: selects the text range `d` as `select()` does. `None` when `d` is
/// not a text range.
pub(in crate::script::dom) fn assign(h: &Host, doc: Doc, d: &Data) -> Option<Answer> {
    if ["TextRange", "StoryRange"].iter().all(|c| handle_of(d, c).is_none()) {
        return None;
    }
    Some(place_of(h, d).and_then(|p| {
        if p.whole.item.doc.uid != doc.uid {
            return Err(HostError::Error("Cannot select text of another document".into()));
        }
        choose(h, &p, false)
    }))
}

/// The selected text at the end of the run.
pub(in crate::script) fn for_tool(h: &Host) -> std::result::Result<Option<ToolText>, HostError> {
    let Some(uid) = h.dom.text.selected.borrow().as_ref().map(|held| held.uid) else { return Ok(None) };
    let Some(Picked { place, reach }) = current(h, uid)? else { return Ok(None) };
    let Some(held) = h.dom.text.selected.borrow().clone() else { return Ok(None) };
    let w = &place.whole;
    let story = || json!(w.frames.iter().map(|f| f.0).collect::<Vec<_>>());
    let all = held.users_story(&place);
    let (frame, users) = (held.frame, held.users.clone());
    if !all && reach.frame() != frame && !follow_to(h, w.item.doc, held, reach.frame())? {
        return Ok(None);
    }
    let selection = match (&users, reach) {
        // The person's whole story: the caret stays in the frame the person put it in, at the end
        // of its text or past it, as after Select All.
        (Some(option), _) if all => {
            let len = with_doc(h, w.item.doc, |_, st| text_of(st, frame).map_or(0, |t| runs_len(&t.runs)));
            let caret = option["caret"].as_u64().unwrap_or(0).max(len as u64);
            json!({"editing": frame.0, "anchor": 0, "caret": caret, "story": story()})
        }
        (Some(option), Reach::Frame { frame, start, end }) if option["anchor"].as_u64() > option["caret"].as_u64() => {
            json!({"editing": frame.0, "anchor": end, "caret": start})
        }
        (_, Reach::Frame { frame, start, end }) => json!({"editing": frame.0, "anchor": start, "caret": end}),
        (_, Reach::Story { frame, end }) => json!({"editing": frame.0, "anchor": 0, "caret": end, "story": story()}),
    };
    Ok(Some(ToolText { uid, selection, users: users.is_some() }))
}

/// `textSelection` of `TextFrame`, `TextRange` and the range of a story.
pub(super) fn member(l: &Link) -> Described {
    ("textSelection".into(), get(l, text_selection), typed("Array"))
}

/// `Story.textSelection`.
pub(super) fn story_member(l: &Link) -> Described {
    ("textSelection".into(), get(l, story_selection), typed("Array"))
}

/// The members of a text range this module adds.
pub(super) fn range_members(l: &Link) -> Vec<Described> {
    let mut members = named(vec![
        ("select", method(l, select), returns("undefined", &[("addToDocument", "boolean")])),
        ("deSelect", method(l, deselect), returns("undefined", &[])),
    ]);
    members.push(member(l));
    members
}
