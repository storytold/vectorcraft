//! Type in the script object model: the `textFrames` of a document, a layer and a group, each `TextFrame`, the `TextRange` of its
//! text with the `characters`, `words` and `paragraphs` in it, their `characterAttributes` and
//! `paragraphAttributes`, and `app.textFonts`, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItems/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextRange/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/CharacterAttributes/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextFonts/> describe them.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - A layer's or group's `textFrames` list the type directly in it, topmost first. Their `add()`,
//!   `pointText`, `areaText` and `pathText` put the new type on top of its contents. A hidden or
//!   locked layer or group throws, and so does a group that takes no new art
//!   (`create::check_art_parent`), with nothing made.
//! - Offsets and lengths count UTF-16 code units, as a JavaScript string does, so
//!   `frame.contents.length` is `frame.textRange.length`. An offset inside a surrogate pair moves
//!   out to the whole character. One item of `characters` is one code point.
//! - `contents` gives each paragraph break as `\r` and each forced line break as `\u0003`; written
//!   text may use `\r`, `\n` or `\r\n` for a paragraph break.
//! - A word is a run of characters that are not white space. A paragraph ends after its break, and
//!   a range's `words` and `paragraphs` are the whole words and paragraphs it touches. [`lists`]
//!   has the rules of its lines, insertion points and text ranges, and [`mod@words`] those of
//!   `words.removeAll()`.
//! - A range keeps its place while the script edits the frame through the object model: an edit
//!   before it moves it, an edit over one of its ends takes that end to the edge of the edit's new
//!   text, so a range the edit covers holds the new text, and an insertion at one of its ends joins
//!   it, except text that `duplicate`, `move` or `app.paste` puts there. When a member finds the
//!   frame's text different from the text the model last saw, because `vc.run` or an undo changed
//!   it, every range made before is stale and throws `Stale text range`; a change reversed before
//!   that read leaves the ranges as they were. After File › Revert every range made before is
//!   stale, even when the file read back holds the same text.
//! - The model keeps the frame's last [`MAX_EDITS`] edits, and fewer when their `words.removeAll()`
//!   deleted more than [`MAX_EDITS`] words in all; a range made before an edit that is no longer
//!   kept is stale.
//! - Setting a range's `length` moves its end and leaves the text as it is; each read of a member
//!   that gives a range gives a new object.
//! - `add` on `characters`, `words` or `paragraphs` inserts after the collection's last item, and
//!   `addBefore` before its first. An added word is kept apart from the characters next to it by a
//!   space, and an added paragraph by a paragraph break.
//! - A character attribute read on a range whose characters differ gives the first character's
//!   value; set on an empty range it changes nothing. A paragraph attribute reads the first
//!   paragraph the range touches and sets every one of them. A text range has the members of
//!   both its `characterAttributes` and its `paragraphAttributes`.
//! - `fillColor` and `strokeColor` take and give color objects as a path's do, a `SpotColor`,
//!   `GradientColor` or `PatternColor` of the text's document among them; a `NoColor` takes the
//!   paint away. A stroke color other than the one the characters have gives characters without
//!   a stroke weight 1 point.
//!   `strokeWeight` is 0 to 1000 points.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{CharStyle, Justify, TextKind, TextObject};
use vectorcraft_js::{Data, HostClass, HostError, HostFunction, HostItem, HostMember, MemberInfo, Realm, RunError, host_ref};

use super::links::Linked;
use super::resources::paint_color;
use super::{
    Answer, Described, Doc, Host, Item, Link, NOT_FOUND, ON_LOCKED_ARTBOARD, STALE_ITEM, all_editable, arg, boolean, class, colors, command, doc_of,
    doc_ref, edit_item, editable, float, frame, function, get, handle_of, id_parts, item_of, item_ref, method, named, num, number, on_doc,
    page_items, patterns, point, property, returns, text, typed, typename_of, whole, with_doc,
};
use crate::cmd::compositefonts::{hidden_family_text, hides_family, lend_active};
use crate::{DocState, Document, NodeId, NodeKind};

pub(super) mod clip;
mod edits;
mod layout;
mod lists;
pub(super) mod selection;
pub(super) mod styles;
pub(super) mod threads;
mod words;

/// The error of a text range, or of a collection of one, whose frame's text changed other than
/// through the object model.
pub const STALE_RANGE: &str = "Stale text range";
/// The most edits a frame keeps for moving its ranges, and the most words that the edits it keeps
/// deleted with `words.removeAll()`, the last edit's aside; a range made before the oldest kept edit
/// is stale.
const MAX_EDITS: usize = 100_000;
/// The most bytes the offset tables of the frames' indexes hold in a run. Past it the tables of
/// the other frames are given up; their text, generations and edits stay, and each frame's tables
/// are made again when it is next read. The lines kept ([`lists`]) have the same limit of their
/// own.
const INDEX_BUDGET: usize = 64 << 20;

/// A frame's text with the offsets of its characters, words and paragraphs, in UTF-16 units.
pub(super) struct Index {
    text: String,
    /// The UTF-16 offset of each character's start, and the text's length last.
    chars: Vec<usize>,
    /// The byte offset of each character's start, and the text's length in bytes last.
    bytes: Vec<usize>,
    words: Vec<(usize, usize)>,
    paras: Vec<(usize, usize)>,
}

impl Index {
    fn new(text: String) -> Self {
        let mut chars = Vec::with_capacity(text.len() + 1);
        let mut bytes = Vec::with_capacity(text.len() + 1);
        let (mut words, mut paras) = (Vec::new(), Vec::new());
        let (mut u, mut word, mut para) = (0, None, 0);
        for (b, c) in text.char_indices() {
            chars.push(u);
            bytes.push(b);
            if c.is_whitespace() {
                if let Some(w) = word.take() {
                    words.push((w, u));
                }
            } else if word.is_none() {
                word = Some(u);
            }
            u += c.len_utf16();
            if c == '\n' {
                paras.push((para, u));
                para = u;
            }
        }
        if let Some(w) = word {
            words.push((w, u));
        }
        paras.push((para, u));
        chars.push(u);
        bytes.push(text.len());
        Self { text, chars, bytes, words, paras }
    }

    /// The text alone, without its offset tables, for a frame whose tables were given up under
    /// [`INDEX_BUDGET`]; [`observe`] makes them again before the index is read.
    fn bare(text: String) -> Self {
        Self { text, chars: Vec::new(), bytes: Vec::new(), words: Vec::new(), paras: Vec::new() }
    }

    fn is_bare(&self) -> bool {
        self.chars.is_empty()
    }

    /// The bytes the offset tables hold.
    fn table_bytes(&self) -> usize {
        let pairs = self.words.capacity() + self.paras.capacity();
        (self.chars.capacity() + self.bytes.capacity()) * size_of::<usize>() + pairs * size_of::<(usize, usize)>()
    }

    fn len(&self) -> usize {
        self.chars.last().copied().unwrap_or(0)
    }

    /// The byte offset of UTF-16 offset `u`; inside a surrogate pair, the start of its character,
    /// or with `up` the end of it.
    fn byte(&self, u: usize, up: bool) -> usize {
        let i = self.chars.partition_point(|&c| c < u);
        match self.chars.get(i) {
            Some(&c) if c == u || up => self.bytes.get(i).copied().unwrap_or(self.text.len()),
            _ => i.checked_sub(1).and_then(|i| self.bytes.get(i)).copied().unwrap_or(0),
        }
    }

    /// The characters whose start is in `s..e`, each as a UTF-16 span.
    fn chars_in(&self, s: usize, e: usize) -> std::ops::Range<usize> {
        let count = self.chars.len().saturating_sub(1);
        let a = self.chars[..count].partition_point(|&c| c < s);
        let b = self.chars[..count].partition_point(|&c| c < e);
        a..b.max(a)
    }

    fn char_span(&self, i: usize) -> Option<(usize, usize)> {
        Some((*self.chars.get(i)?, *self.chars.get(i + 1)?))
    }
}

/// The words or paragraphs of `spans` that `s..e` touches: those it overlaps, or, for an empty
/// range, the one with a character at it, or the last one when it ends there. Only an empty range
/// touches the empty paragraph after a break at the end of the text.
fn touched(spans: &[(usize, usize)], s: usize, e: usize) -> std::ops::Range<usize> {
    if s == e {
        let i = spans.partition_point(|&(_, y)| y <= s);
        if spans.get(i).is_some_and(|&(x, _)| x <= s) {
            return i..i + 1;
        }
        return match spans.last() {
            Some(&(_, y)) if i == spans.len() && y == s => i - 1..i,
            _ => i..i,
        };
    }
    let a = spans.partition_point(|&(_, y)| y <= s);
    let b = spans.partition_point(|&(x, _)| x < e);
    a..b.max(a)
}

/// How an edit the model made changes the ranges made before it.
#[derive(Clone, Copy)]
enum How<'a> {
    /// New text takes the place of the removed text.
    Replaced,
    /// Only these stretches of the replaced text are taken out, and the rest of it stays.
    Cut(&'a Rc<words::Gaps>),
    /// `duplicate`, `move` or `app.paste` put the text there: a range that starts or ends at the
    /// place does not take it in.
    Placed,
    /// Every character stays, and only these change their length: the place of each in the new
    /// text, and its length before and after.
    Resized(&'a [(usize, usize, usize)]),
}

struct Edit {
    stamp: u64,
    at: usize,
    removed: usize,
    inserted: usize,
    /// [`How::Placed`].
    placed: bool,
    /// The words the edit took out of the replaced text, when the rest of it stays ([`How::Cut`]).
    gaps: Option<Rc<words::Gaps>>,
    /// The number of words this edit and the ones before it took out that way.
    words: usize,
}

impl Edit {
    /// Where the edit takes the range `s..e`.
    fn carry(&self, s: usize, e: usize) -> (usize, usize) {
        if let Some(gaps) = &self.gaps {
            return (gaps.moved(s), gaps.moved(e));
        }
        if self.placed {
            let shifted = |v: usize| v + self.inserted;
            return if e <= self.at {
                (s, e)
            } else if s >= self.at {
                (shifted(s), shifted(e))
            } else {
                (s, shifted(e))
            };
        }
        let moved = |v: usize| v - self.removed + self.inserted;
        let start = if s <= self.at {
            s
        } else if s >= self.at + self.removed {
            moved(s)
        } else {
            self.at
        };
        // An end inside the removed text goes to the end of the new text.
        let end = if e < self.at || (e == self.at && self.removed > 0) {
            e
        } else if e >= self.at + self.removed {
            moved(e)
        } else {
            self.at + self.inserted
        };
        (start, end)
    }
}

/// What the object model knows of one frame's text: the document it was read from and its revert
/// count then, the text, the edits made through the model, and the oldest range generation still
/// valid.
struct Log {
    doc: Weak<Document>,
    reverts: u64,
    index: Rc<Index>,
    stamp: u64,
    floor: u64,
    edits: VecDeque<Edit>,
}

impl Log {
    /// Records an edit the model made: `removed` units at `at` replaced by `inserted` units, as `how`
    /// says. Past [`MAX_EDITS`] edits, or as many words taken out with [`How::Cut`], the oldest edits
    /// are dropped, and ranges made before them go stale.
    fn push(&mut self, at: usize, removed: usize, inserted: usize, how: How<'_>) {
        let (placed, gaps) = match how {
            How::Resized(characters) => {
                for &(place, before, after) in characters {
                    self.push(at + place, before, after, How::Replaced);
                }
                return;
            }
            How::Placed => (true, None),
            How::Replaced => (false, None),
            How::Cut(gaps) => (false, Some(gaps.clone())),
        };
        self.stamp += 1;
        let count = |e: &Edit| e.gaps.as_ref().map_or(0, |g| g.count());
        let before = self.edits.back().map_or(0, |e| e.words);
        let words = before + gaps.as_ref().map_or(0, |g| g.count());
        self.edits.push_back(Edit { stamp: self.stamp, at, removed, inserted, placed, gaps, words });
        while self.edits.len() > MAX_EDITS || (self.edits.len() > 1 && self.edits.front().is_some_and(|e| words - e.words + count(e) > MAX_EDITS)) {
            let Some(dropped) = self.edits.pop_front() else { break };
            self.floor = dropped.stamp;
        }
    }
}

/// A document's uid, the document, and the ids of its type objects then.
type FrameList = (u64, Weak<Document>, Rc<Vec<NodeId>>);

/// Word or paragraph spans, in UTF-16 units.
type Spans = [(usize, usize)];

/// The text state of one run.
#[derive(Default)]
pub(in crate::script) struct TextState {
    frames: RefCell<HashMap<(u64, u64), Log>>,
    /// A document's uid, the document, and the ids of its type objects, topmost first.
    list: RefCell<Option<FrameList>>,
    /// The fonts `app.textFonts` lists, read once a run; a font that type names, or a script names by its
    /// PostScript name, is added at the end when the list lacks it.
    fonts: RefCell<Option<Vec<ListedFont>>>,
    stories: threads::StoryState,
    /// The number of text range objects made, which numbers the next one.
    made: Cell<u64>,
    /// The span of each range object, by its number, whose `length` the script set.
    resized: RefCell<HashMap<u64, (usize, usize, u64)>>,
    /// The bytes the offset tables of the frames' indexes hold ([`INDEX_BUDGET`]).
    table_bytes: Cell<usize>,
    /// The lines of the texts whose lines the script read.
    lines: RefCell<lists::LineState>,
    /// The styles the run's style objects name.
    styles: styles::StyleState,
    /// The text that is selected in the run.
    selected: RefCell<Option<selection::Held>>,
    /// The text the person has selected, until the first slice reads it ([`selection::start`]): the
    /// uid of its document and the tool's `textSelection` option.
    pub(in crate::script) users: RefCell<Option<(u64, Value)>>,
    /// The uids of the documents the script chose the selected objects of ([`selection::end_in`]).
    pub(in crate::script) objects_chosen: RefCell<HashSet<u64>>,
    /// The selected text at the end of the script, as [`selection::for_tool`] gives it.
    pub(in crate::script) tool_selection: RefCell<Option<selection::ToolText>>,
}

/// Puts `index` in the log of frame `key` and keeps the offset tables of all the frames within
/// [`INDEX_BUDGET`], giving up the tables of other frames first.
fn set_index(state: &TextState, frames: &mut HashMap<(u64, u64), Log>, key: (u64, u64), index: Index) {
    let mut total = state.table_bytes.get() + index.table_bytes();
    if let Some(l) = frames.get_mut(&key) {
        total -= l.index.table_bytes();
        l.index = Rc::new(index);
    }
    let budget = index_budget();
    for (k, l) in frames.iter_mut() {
        if total <= budget {
            break;
        }
        if *k != key && !l.index.is_bare() {
            total -= l.index.table_bytes();
            l.index = Rc::new(Index::bare(l.index.text.clone()));
        }
    }
    state.table_bytes.set(total);
}

/// [`INDEX_BUDGET`], or in tests the bytes a test set.
fn index_budget() -> usize {
    #[cfg(test)]
    if let Some(n) = crate::script::TEST_INDEX_BUDGET.with(std::cell::Cell::get) {
        return n;
    }
    INDEX_BUDGET
}

fn text_of(st: &DocState, id: NodeId) -> Option<&TextObject> {
    match &st.doc.node(id)?.kind {
        NodeKind::Text(t) => Some(t),
        _ => None,
    }
}

fn same_text(t: &TextObject, s: &str) -> bool {
    let mut rest = s;
    for r in &t.runs {
        match rest.strip_prefix(r.text.as_str()) {
            Some(after) => rest = after,
            None => return false,
        }
    }
    rest.is_empty()
}

/// The frame's index and its generation now, read again when its document changed. After File ›
/// Revert every earlier range goes stale, even when the file read back holds the same text.
fn observe(h: &Host, st: &DocState, id: NodeId) -> std::result::Result<(Rc<Index>, u64), HostError> {
    let t = text_of(st, id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
    let mut frames = h.dom.text.frames.borrow_mut();
    let key = (st.uid, id.0);
    let now = Arc::as_ptr(&st.doc);
    let fresh = match frames.get_mut(&key) {
        Some(l) if std::ptr::eq(l.doc.as_ptr(), now) && l.reverts == st.reverts => None,
        Some(l) => {
            let changed = l.reverts != st.reverts || !same_text(t, &l.index.text);
            if changed {
                l.stamp += 1;
                l.floor = l.stamp;
                l.edits.clear();
            }
            l.doc = Arc::downgrade(&st.doc);
            l.reverts = st.reverts;
            changed.then(|| t.plain_text())
        }
        None => {
            let l = Log {
                doc: Arc::downgrade(&st.doc),
                reverts: st.reverts,
                index: Rc::new(Index::bare(String::new())),
                stamp: 0,
                floor: 0,
                edits: VecDeque::new(),
            };
            frames.insert(key, l);
            Some(t.plain_text())
        }
    };
    // Tables given up under the budget are made again from the text the log keeps, and the run is
    // charged for the text it reads again.
    let fresh = match fresh {
        Some(text) => Some(text),
        None => match frames.get(&key).filter(|l| l.index.is_bare()) {
            Some(l) => {
                h.charge_call(l.index.text.len() as u64)?;
                Some(l.index.text.clone())
            }
            None => None,
        },
    };
    if let Some(text) = fresh {
        set_index(&h.dom.text, &mut frames, key, Index::new(text));
    }
    let l = frames.get(&key).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
    Ok((l.index.clone(), l.stamp))
}

/// A text range: its frame, its span in UTF-16 units and the generation it was made at.
#[derive(Clone, Copy)]
struct Span {
    item: Item,
    start: usize,
    end: usize,
    stamp: u64,
}

/// The span and index of `r` now.
fn resolve(h: &Host, r: Span) -> std::result::Result<(Rc<Index>, usize, usize, u64), HostError> {
    with_doc(h, r.item.doc, |_, st| {
        let (index, stamp) = observe(h, st, r.item.id)?;
        let frames = h.dom.text.frames.borrow();
        let l = frames.get(&(st.uid, r.item.id.0)).ok_or_else(|| HostError::Error(STALE_RANGE.into()))?;
        if r.stamp < l.floor || r.stamp > l.stamp {
            return Err(HostError::Error(STALE_RANGE.into()));
        }
        let (mut s, mut e) = (r.start, r.end);
        let from = l.edits.partition_point(|x| x.stamp <= r.stamp);
        for x in l.edits.range(from..) {
            (s, e) = x.carry(s, e);
        }
        let len = index.len();
        let e = e.min(len);
        Ok((index, s.min(e), e, stamp))
    })
}

/// Runs command `id` with `params` on the text frame of `item`. Throws `Cannot edit`, with nothing
/// changed, when the frame or a layer or group it is in is hidden or locked, or the frame is on a
/// locked artboard.
fn edit_text(h: &Host, item: Item, id: &str, params: &Value) -> std::result::Result<Data, HostError> {
    refuse_protected(h, item, "TextFrame")?;
    edit_item(h, item, id, params)
}

/// Throws `Cannot edit` for the `class` object of `item` when it or a layer or group it is in is
/// hidden or locked, or it is on a locked artboard.
pub(super) fn refuse_protected(h: &Host, item: Item, class: &str) -> std::result::Result<(), HostError> {
    let (ok, on_locked) = with_doc(h, item.doc, |_, st| (editable(&st.doc, item.id), super::on_locked_artboard(h, st, item.id)));
    if !ok {
        return Err(HostError::Error(format!("Cannot edit {class} {}: it, or a layer or group it is in, is hidden or locked", item.id.0)));
    }
    if on_locked {
        return Err(HostError::Error(format!("Cannot edit {class} {}: it is on a locked artboard", item.id.0)));
    }
    Ok(())
}

/// Records an edit the model made to the frame: `removed` units at `at` replaced by `inserted`,
/// which with [`How::Cut`] is what stays of them. When the text is not what that edit gives, every
/// earlier range goes stale.
fn record(h: &Host, item: Item, before: &Index, at: usize, removed: usize, inserted: &str, how: How<'_>) -> std::result::Result<(), HostError> {
    with_doc(h, item.doc, |_, st| {
        let t = text_of(st, item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let now = t.plain_text();
        let (a, b) = (before.byte(at, false), before.byte(at + removed, true));
        let expected = before.text.len() - (b - a) + inserted.len() == now.len()
            && now.as_bytes().starts_with(&before.text.as_bytes()[..a])
            && now.as_bytes().ends_with(&before.text.as_bytes()[b..])
            && now.get(a..a + inserted.len()) == Some(inserted);
        let mut frames = h.dom.text.frames.borrow_mut();
        let l = frames.get_mut(&(st.uid, item.id.0)).ok_or_else(|| HostError::Error(STALE_RANGE.into()))?;
        if expected && l.reverts == st.reverts {
            l.push(at, removed, inserted.encode_utf16().count(), how);
        } else {
            l.stamp += 1;
            l.floor = l.stamp;
            l.edits.clear();
        }
        l.doc = Arc::downgrade(&st.doc);
        l.reverts = st.reverts;
        set_index(&h.dom.text, &mut frames, (st.uid, item.id.0), Index::new(now));
        Ok(())
    })
}

// ---- handles ----

fn usize_of(n: f64) -> Option<usize> {
    whole(n).and_then(|v| usize::try_from(v).ok())
}

/// A new object of `class` for the span `s..e` of the frame `item` at generation `stamp`. Each
/// object is numbered, so setting one range's `length` leaves every other range as it is. The
/// first five numbers are the frame's page item handle, so a range goes stale with its frame,
/// after `file.revert` too.
fn range_ref(h: &Host, item: Item, s: usize, e: usize, stamp: u64, class: &str) -> Data {
    let [high, low] = id_parts(item.id);
    let reverts = h.session.borrow().documents().get(item.doc.index).map_or(0, |d| d.reverts);
    let made = &h.dom.text.made;
    made.set(made.get() + 1);
    host_ref(
        class,
        &[float(h.run), float(item.doc.uid), high, low, float(reverts), float(s as u64), float(e as u64), float(stamp), float(made.get())],
    )
}

/// The span `d` names, when it is an object of one of `classes`.
fn span_of(h: &Host, d: &Data, classes: &[&str]) -> std::result::Result<Span, HostError> {
    span_and_number(h, d, classes).map(|(span, _)| span)
}

/// The span `d` names and the number of its object, when it is an object of one of `classes`.
fn span_and_number(h: &Host, d: &Data, classes: &[&str]) -> std::result::Result<(Span, u64), HostError> {
    let handle = classes.iter().find_map(|c| handle_of(d, c));
    let Some(&[run, uid, high, low, reverts, s, e, stamp, number]) = handle.as_deref() else {
        return Err(HostError::Type(format!("this is not a {}", classes.first().copied().unwrap_or("TextRange"))));
    };
    let frame = item_of(h, &host_ref("TextFrame", &[run, uid, high, low, reverts])).map_err(|_| HostError::Error(STALE_RANGE.into()))?;
    let (Some(start), Some(end), Some(stamp), Some(number)) = (usize_of(s), usize_of(e), whole(stamp), whole(number)) else {
        return Err(HostError::Error(STALE_RANGE.into()));
    };
    let (start, end, stamp) = h.dom.text.resized.borrow().get(&number).copied().unwrap_or((start, end, stamp));
    Ok((Span { item: frame, start, end, stamp }, number))
}

/// The text frame `this` names.
pub(super) fn this_frame(h: &Host, a: &[Data]) -> std::result::Result<Item, HostError> {
    if handle_of(arg(a, 0), "TextFrame").is_none() {
        return Err(HostError::Type("this is not a TextFrame".into()));
    }
    item_of(h, arg(a, 0))
}

/// The whole text of the frame as a span.
fn whole_span(h: &Host, item: Item) -> std::result::Result<(Rc<Index>, Span), HostError> {
    with_doc(h, item.doc, |_, st| {
        let (index, stamp) = observe(h, st, item.id)?;
        let len = index.len();
        Ok((index, Span { item, start: 0, end: len, stamp }))
    })
}

fn this_range(h: &Host, a: &[Data]) -> std::result::Result<Span, HostError> {
    span_of(h, arg(a, 0), &["TextRange"])
}

/// Fails when `d` is not a text range, or is a stale one.
pub(super) fn check_range(h: &Host, d: &Data) -> std::result::Result<(), HostError> {
    resolve(h, span_of(h, d, &["TextRange"])?).map(|_| ())
}

/// The span of `this`: a text range, or a text frame's whole text.
fn this_text(h: &Host, a: &[Data], class: &str) -> std::result::Result<Span, HostError> {
    if handle_of(arg(a, 0), "TextFrame").is_some() {
        return Ok(whole_span(h, item_of(h, arg(a, 0))?)?.1);
    }
    span_of(h, arg(a, 0), &[class])
}

// ---- contents ----

/// The model's text as `contents` gives it.
fn to_script(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' => '\r',
            '\u{2028}' => '\u{3}',
            c => c,
        })
        .collect()
}

/// Text a script wrote, as the model keeps it.
fn from_script(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\r' => '\n',
            '\u{3}' => '\u{2028}',
            c => c,
        })
        .collect()
}

fn read_contents(h: &Host, r: Span) -> Answer {
    let (index, s, e, _) = resolve(h, r)?;
    let (a, b) = (index.byte(s, false), index.byte(e, true));
    Ok(text(to_script(&index.text[a..b])))
}

/// The text a script gives as `contents`: a string, or a number as `String(number)` writes it.
fn contents_of(value: &Data) -> std::result::Result<String, HostError> {
    match value {
        Data::String(v) => Ok(from_script(v)),
        Data::Number(n) => Ok(vectorcraft_js::number_to_string(*n)),
        _ => Err(HostError::Type("contents must be a string or a number".into())),
    }
}

/// Replaces the text of `r` with `value`, as one `text.editRange`.
fn write_contents(h: &Host, r: Span, value: &Data) -> Answer {
    let insert = contents_of(value)?;
    let (index, s, e, _) = resolve(h, r)?;
    let (a, b) = (index.byte(s, false), index.byte(e, true));
    if index.text[a..b] == insert {
        return Ok(Data::Undefined);
    }
    let (s, e) = (index.text[..a].encode_utf16().count(), index.text[..b].encode_utf16().count());
    edit_text(h, r.item, "text.editRange", &json!({"id": r.item.id.0, "start": a, "end": b, "insert": insert}))?;
    record(h, r.item, &index, s, e - s, &insert, How::Replaced)?;
    Ok(Data::Undefined)
}

fn frame_contents(h: &Host, a: &[Data]) -> Answer {
    let (_, r) = whole_span(h, this_frame(h, a)?)?;
    read_contents(h, r)
}

fn frame_set_contents(h: &Host, a: &[Data]) -> Answer {
    let (_, r) = whole_span(h, this_frame(h, a)?)?;
    write_contents(h, r, arg(a, 1))
}

fn range_contents(h: &Host, a: &[Data]) -> Answer {
    read_contents(h, this_range(h, a)?)
}

fn range_set_contents(h: &Host, a: &[Data]) -> Answer {
    write_contents(h, this_range(h, a)?, arg(a, 1))
}

// ---- TextFrame ----

fn frame_kind(h: &Host, a: &[Data]) -> Answer {
    let item = this_frame(h, a)?;
    with_doc(h, item.doc, |_, st| {
        let t = text_of(st, item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        Ok(text(match t.kind {
            TextKind::Point => "TextType.POINTTEXT",
            TextKind::Area { .. } => "TextType.AREATEXT",
            TextKind::OnPath { .. } => "TextType.PATHTEXT",
        }))
    })
}

fn frame_orientation(h: &Host, a: &[Data]) -> Answer {
    let item = this_frame(h, a)?;
    with_doc(h, item.doc, |_, st| {
        let t = text_of(st, item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        Ok(text(if t.vertical { "TextOrientation.VERTICAL" } else { "TextOrientation.HORIZONTAL" }))
    })
}

fn frame_range(h: &Host, a: &[Data]) -> Answer {
    let item = this_frame(h, a)?;
    let (_, r) = whole_span(h, item)?;
    Ok(range_ref(h, item, r.start, r.end, r.stamp, "TextRange"))
}

fn sub(h: &Host, a: &[Data], class: &str) -> Answer {
    let r = this_text(h, a, "TextRange")?;
    let (_, s, e, stamp) = resolve(h, r)?;
    Ok(range_ref(h, r.item, s, e, stamp, class))
}

fn characters(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "Characters")
}

fn words(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "Words")
}

fn paragraphs(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "Paragraphs")
}

fn character_attributes(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "CharacterAttributes")
}

fn paragraph_attributes(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "ParagraphAttributes")
}

/// The id a command's result, as the command gave it, holds under `ids` (the first) or `id`. It is
/// read from the JSON, where an id above 2^53 is still exact.
fn result_id(v: &Value) -> Option<NodeId> {
    v.get("ids").and_then(|ids| ids.get(0)).or_else(|| v.get("id")).and_then(Value::as_u64).map(NodeId)
}

fn new_ref(h: &Host, doc: Doc, id: Option<NodeId>) -> Answer {
    let id = id.ok_or_else(|| HostError::Error("the command made no object".into()))?;
    let s = h.session.borrow();
    let st = s.documents().iter().find(|d| d.uid == doc.uid).ok_or_else(|| HostError::Error(super::STALE_DOCUMENT.into()))?;
    Ok(item_ref(h, st, id))
}

/// `createOutline()`: Type › Create Outlines for the frame alone. → the group of outlines, or
/// `null` when the type has nothing to outline and the command removed it.
fn frame_outline(h: &Host, a: &[Data]) -> Answer {
    let item = this_frame(h, a)?;
    refuse_protected(h, item, "TextFrame")?;
    let (_, r) = on_doc(h, item.doc.uid, true, |h| {
        command(h, "select.set", &json!({"ids": [item.id.0]}))?;
        super::command_value(h, "type.createOutlines", &json!({}))
    })?;
    match result_id(&r) {
        Some(id) => new_ref(h, item.doc, Some(id)),
        None => Ok(Data::Null),
    }
}

/// Converts area type to point type (`area` false) or point type to area type.
fn convert(h: &Host, a: &[Data], to_area: bool) -> Answer {
    let item = this_frame(h, a)?;
    let kind_ok = with_doc(h, item.doc, |_, st| {
        text_of(st, item.id).map(|t| if to_area { matches!(t.kind, TextKind::Point) } else { matches!(t.kind, TextKind::Area { .. }) })
    });
    match kind_ok {
        None => return Err(HostError::Error(STALE_ITEM.into())),
        Some(false) => return Err(HostError::Error(format!("the text frame is not {} type", if to_area { "point" } else { "area" }))),
        Some(true) => {}
    }
    refuse_protected(h, item, "TextFrame")?;
    let id = if to_area { "type.convertToAreaType" } else { "type.convertToPointType" };
    let (_, r) = on_doc(h, item.doc.uid, true, |h| super::command_value(h, id, &json!({"ids": [item.id.0]})))?;
    new_ref(h, item.doc, result_id(&r).or(Some(item.id)))
}

fn frame_to_point(h: &Host, a: &[Data]) -> Answer {
    convert(h, a, false)
}

fn frame_to_area(h: &Host, a: &[Data]) -> Answer {
    convert(h, a, true)
}

// ---- TextRange ----

fn range_parent(h: &Host, a: &[Data]) -> Answer {
    let r = this_range(h, a)?;
    resolve(h, r)?;
    Ok(with_doc(h, r.item.doc, |_, st| item_ref(h, st, r.item.id)))
}

fn range_start(h: &Host, a: &[Data]) -> Answer {
    let (_, s, _, _) = resolve(h, this_range(h, a)?)?;
    Ok(num(float(s as u64)))
}

fn range_end(h: &Host, a: &[Data]) -> Answer {
    let (_, _, e, _) = resolve(h, this_range(h, a)?)?;
    Ok(num(float(e as u64)))
}

fn range_length(h: &Host, a: &[Data]) -> Answer {
    let (_, s, e, _) = resolve(h, this_range(h, a)?)?;
    Ok(num(float((e - s) as u64)))
}

/// Setting `length` moves the range's end to that many UTF-16 units after its start; the text
/// does not change. A length that is not a whole number from 0 to the units left in the frame
/// throws.
fn range_set_length(h: &Host, a: &[Data]) -> Answer {
    let (r, number) = span_and_number(h, arg(a, 0), &["TextRange"])?;
    let (index, s, _, stamp) = resolve(h, r)?;
    let n = super::number(arg(a, 1), "length")?;
    let left = index.len() - s;
    let Some(n) = usize_of(n).filter(|n| *n <= left) else {
        return Err(HostError::Range(format!("length must be a whole number from 0 to {left}")));
    };
    // An end inside a surrogate pair moves out to the end of its character.
    let end = s + n;
    let end = index.chars.get(index.chars.partition_point(|&c| c < end)).copied().unwrap_or(end);
    h.dom.text.resized.borrow_mut().insert(number, (s, end, stamp));
    Ok(Data::Undefined)
}

/// `remove()`: deletes the range's text.
fn range_remove(h: &Host, a: &[Data]) -> Answer {
    write_contents(h, this_range(h, a)?, &text(""))
}

/// `getParagraphLength()`: the length of the first paragraph the range touches, its break included.
fn range_paragraph_length(h: &Host, a: &[Data]) -> Answer {
    let (index, s, e, _) = resolve(h, this_range(h, a)?)?;
    let p = touched(&index.paras, s, e).next().and_then(|i| index.paras.get(i)).map_or(0, |(x, y)| y - x);
    Ok(num(float(p as u64)))
}

/// `getTextRunLength()`: the length from the range's start to the end of the run of characters
/// with one style it starts in, within the range.
fn range_run_length(h: &Host, a: &[Data]) -> Answer {
    let r = this_range(h, a)?;
    let (index, s, e, _) = resolve(h, r)?;
    let b = index.byte(s, false);
    let run_end = with_doc(h, r.item.doc, |_, st| {
        let t = text_of(st, r.item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let mut at = 0;
        for run in &t.runs {
            at += run.text.len();
            if at > b {
                return Ok(at);
            }
        }
        Ok(at)
    })?;
    let u = index.text[..run_end.min(index.text.len())].encode_utf16().count();
    Ok(num(float((u.min(e).max(s) - s) as u64)))
}

// ---- collections of a range ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Characters,
    Words,
    Paragraphs,
    Lines,
    InsertionPoints,
    TextRanges,
}

const PARTS: [(&str, Part); 6] = [
    ("Characters", Part::Characters),
    ("Words", Part::Words),
    ("Paragraphs", Part::Paragraphs),
    ("Lines", Part::Lines),
    ("InsertionPoints", Part::InsertionPoints),
    ("TextRanges", Part::TextRanges),
];

fn part_of(d: &Data) -> Option<Part> {
    PARTS.iter().find(|(c, _)| handle_of(d, c).is_some()).map(|(_, p)| *p)
}

fn this_part(h: &Host, a: &[Data]) -> std::result::Result<(Span, Part), HostError> {
    let part = part_of(arg(a, 0)).ok_or_else(|| HostError::Type("this is not a collection of text".into()))?;
    Ok((span_of(h, arg(a, 0), &PARTS.map(|(c, _)| c))?, part))
}

fn part_length(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    let (index, s, e, _) = resolve(h, r)?;
    let (items, _) = lists::items(&index, part, s, e, || lists::frame_lines(h, r, &index))?;
    Ok(num(float(items.len() as u64)))
}

fn part_parent(h: &Host, a: &[Data]) -> Answer {
    let (r, _) = this_part(h, a)?;
    let (_, s, e, stamp) = resolve(h, r)?;
    Ok(range_ref(h, r.item, s, e, stamp, "TextRange"))
}

fn part_at(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let Some(i) = usize_of(*n) else { return Ok(Data::Undefined) };
    let (index, s, e, stamp) = resolve(h, r)?;
    let (items, list) = lists::items(&index, part, s, e, || lists::frame_lines(h, r, &index))?;
    let Some(k) = items.start.checked_add(i).filter(|k| *k < items.end) else { return Ok(Data::Undefined) };
    let class = if part == Part::InsertionPoints { "InsertionPoint" } else { "TextRange" };
    Ok(list.span(&index, k).map_or(Data::Undefined, |(x, y)| range_ref(h, r.item, x, y, stamp, class)))
}

/// `index(itemKey)`.
fn part_index(h: &Host, a: &[Data]) -> Answer {
    lists::by_key(h, a, part_at)
}

/// `removeAll()`: deletes the text of every item, as one edit.
fn part_remove_all(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    if part == Part::Words {
        return words::remove_all(h, r);
    }
    let (index, s, e, stamp) = resolve(h, r)?;
    let (items, list) = lists::items(&index, part, s, e, || lists::frame_lines(h, r, &index))?;
    match lists::removed(&index, &items, &list) {
        Some((start, end)) => write_contents(h, Span { item: r.item, start, end, stamp }, &text("")),
        None => Ok(Data::Undefined),
    }
}

/// Where `add` puts its text: before or after the relative object.
fn text_placement(d: &Data) -> std::result::Result<bool, HostError> {
    match d {
        Data::Undefined => Ok(true),
        Data::String(s) if s == "ElementPlacement.PLACEBEFORE" || s == "ElementPlacement.PLACEATBEGINNING" => Ok(false),
        Data::String(s) if s == "ElementPlacement.PLACEAFTER" || s == "ElementPlacement.PLACEATEND" => Ok(true),
        _ => Err(HostError::Type("insertionLocation must be PLACEBEFORE, PLACEAFTER, PLACEATBEGINNING or PLACEATEND".into())),
    }
}

/// The text `add`'s `relativeObject` names: a text range, the whole text of a text frame, or the
/// empty range at an insertion point.
fn relative_span(h: &Host, rel: &Data) -> std::result::Result<Span, HostError> {
    if handle_of(rel, "TextFrame").is_some() {
        Ok(whole_span(h, item_of(h, rel)?)?.1)
    } else if handle_of(rel, "InsertionPoint").is_some() {
        lists::this_point(h, std::slice::from_ref(rel))
    } else if handle_of(rel, "TextRange").is_some() {
        span_of(h, rel, &["TextRange"])
    } else {
        // A range of a removed frame keeps its own error.
        span_of(h, rel, &["TextRange"]).map_err(|e| match e {
            HostError::Error(m) if m == STALE_RANGE => HostError::Error(m),
            _ => HostError::Type("relativeObject must be a TextRange or a TextFrame".into()),
        })
    }
}

/// What goes before and after `contents`, added to a collection of `part` at byte `b` of `text`: a
/// space on each side of a word that touches another character that is not white space, and a
/// paragraph break on each side of a paragraph that touches another paragraph.
fn kept_apart(part: Part, text: &str, b: usize, contents: &str) -> (&'static str, &'static str) {
    let (prev, next) = (text[..b].chars().next_back(), text[b..].chars().next());
    match part {
        Part::Characters | Part::Lines | Part::InsertionPoints | Part::TextRanges => ("", ""),
        Part::Words => {
            let apart = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace());
            let lead = if apart(prev) && !contents.starts_with(char::is_whitespace) { " " } else { "" };
            let trail = if apart(next) && !contents.ends_with(char::is_whitespace) { " " } else { "" };
            (lead, trail)
        }
        Part::Paragraphs => (
            if prev.is_some_and(|c| c != '\n') && !contents.starts_with('\n') { "\n" } else { "" },
            // At the end of a paragraph's text, the break after that text ends the added paragraph.
            if next.is_some() && !contents.ends_with('\n') && !(next == Some('\n') && prev.is_some_and(|c| c != '\n')) { "\n" } else { "" },
        ),
    }
}

/// `add(contents, relativeObject?, insertionLocation?)` and, with `before`, `addBefore(contents)`:
/// inserts `contents` after the collection's last item (`addBefore`: before its first item), or
/// before or after `relativeObject`, a text range, an insertion point or the text frame of the same
/// frame, as one `text.editRange`, with the space or break [`kept_apart`] gives. → the range of `contents`.
fn part_add(h: &Host, a: &[Data], before: bool) -> Answer {
    let (r, part) = this_part(h, a)?;
    let contents = contents_of(arg(a, 1))?;
    let (index, s, e, _) = resolve(h, r)?;
    // The place, and whether it is the end of a range, which rounds up to a character boundary.
    let (at, after) = if before || matches!(arg(a, 2), Data::Undefined) {
        let (items, list) = lists::items(&index, part, s, e, || lists::frame_lines(h, r, &index))?;
        lists::edge(&index, &items, &list, (s, e), before)
    } else {
        let target = relative_span(h, arg(a, 2))?;
        if target.item.doc.uid != r.item.doc.uid || target.item.id != r.item.id {
            return Err(HostError::Error("relativeObject must be text of the same text frame".into()));
        }
        let (_, ts, te, _) = resolve(h, target)?;
        if text_placement(arg(a, 3))? { (te, true) } else { (ts, false) }
    };
    // A place inside a character (between the two halves of a surrogate pair) moves to its edge.
    let b = index.byte(at, after);
    let at = index.text[..b].encode_utf16().count();
    if contents.is_empty() {
        let (_, stamp) = with_doc(h, r.item.doc, |_, st| observe(h, st, r.item.id))?;
        return Ok(range_ref(h, r.item, at, at, stamp, "TextRange"));
    }
    let (lead, trail) = kept_apart(part, &index.text, b, &contents);
    let insert = format!("{lead}{contents}{trail}");
    edit_text(h, r.item, "text.editRange", &json!({"id": r.item.id.0, "start": b, "end": b, "insert": insert}))?;
    record(h, r.item, &index, at, 0, &insert, How::Replaced)?;
    let (_, stamp) = with_doc(h, r.item.doc, |_, st| observe(h, st, r.item.id))?;
    let start = at + lead.encode_utf16().count();
    Ok(range_ref(h, r.item, start, start + contents.encode_utf16().count(), stamp, "TextRange"))
}

fn part_add_after(h: &Host, a: &[Data]) -> Answer {
    part_add(h, a, false)
}

fn part_add_before(h: &Host, a: &[Data]) -> Answer {
    part_add(h, a, true)
}

// ---- character attributes ----

#[derive(Clone, Copy)]
enum Attr {
    Size,
    Leading,
    AutoLeading,
    Tracking,
    BaselineShift,
    HorizontalScale,
    VerticalScale,
    Rotation,
    Underline,
    StrikeThrough,
    TextFont,
    FillColor,
    StrokeColor,
    StrokeWeight,
}

impl Attr {
    /// Whether this is the color of the fill (`true`) or of the stroke, or `None` when it is no
    /// color.
    fn color_of_fill(self) -> Option<bool> {
        match self {
            Self::FillColor => Some(true),
            Self::StrokeColor => Some(false),
            _ => None,
        }
    }
}

const ATTRS: [(&str, Attr); 14] = [
    ("size", Attr::Size),
    ("leading", Attr::Leading),
    ("autoLeading", Attr::AutoLeading),
    ("tracking", Attr::Tracking),
    ("baselineShift", Attr::BaselineShift),
    ("horizontalScale", Attr::HorizontalScale),
    ("verticalScale", Attr::VerticalScale),
    ("rotation", Attr::Rotation),
    ("underline", Attr::Underline),
    ("strikeThrough", Attr::StrikeThrough),
    ("textFont", Attr::TextFont),
    ("fillColor", Attr::FillColor),
    ("strokeColor", Attr::StrokeColor),
    ("strokeWeight", Attr::StrokeWeight),
];

/// The styles of the characters in bytes `a..b`, effective as the Character panel shows them, with
/// the paragraph they are in: one entry for each run and paragraph the range covers. For an empty
/// range, the style of the character before it, or of the first one. With `first`, only the first
/// entry.
fn styles_in(t: &TextObject, a: usize, b: usize, first: bool) -> std::result::Result<Vec<(CharStyle, usize)>, HostError> {
    let mut out = Vec::new();
    let (mut at, mut para) = (0, 0);
    let effective = |s: &CharStyle| t.effective_char_style(s).ok_or_else(|| HostError::Error("the text's transform cannot be measured".into()));
    for run in &t.runs {
        let end = at + run.text.len();
        let bytes = run.text.as_bytes();
        let breaks = |from: usize, to: usize| bytes.get(from - at..to - at).map_or(0, |s| s.iter().filter(|&&c| c == b'\n').count());
        if a == b && at < a.max(1) && a <= end {
            let lo = a.saturating_sub(1).max(at);
            out.push((effective(&run.style)?, para + breaks(at, lo)));
            break;
        }
        if a < end && at < b {
            let (lo, hi) = (a.max(at), b.min(end));
            let style = effective(&run.style)?;
            let mut p = para + breaks(at, lo);
            out.push((style.clone(), p));
            if first {
                return Ok(out);
            }
            for (k, _) in bytes.get(lo - at..hi - at).unwrap_or_default().iter().enumerate().filter(|&(_, &c)| c == b'\n') {
                p += 1;
                if lo + k + 1 < hi {
                    out.push((style.clone(), p));
                }
            }
        }
        para += bytes.iter().filter(|&&c| c == b'\n').count();
        at = end;
    }
    if out.is_empty()
        && let Some(r) = t.runs.first()
    {
        out.push((effective(&r.style)?, 0));
    }
    Ok(out)
}

/// The bytes in `a..b` whose characters have auto leading, each stretch with the leading its
/// characters' auto leading sets them with, in document points; touching stretches with the same
/// leading are one.
fn auto_leading_spans(t: &TextObject, a: usize, b: usize) -> std::result::Result<Vec<(usize, usize, f64)>, HostError> {
    let mut out: Vec<(usize, usize, f64)> = Vec::new();
    let mut push = |from: usize, to: usize, leading: f64| match out.last_mut() {
        Some(last) if last.1 == from && same(&num(last.2), &num(leading)) => last.1 = to,
        _ => out.push((from, to, leading)),
    };
    let (mut at, mut para) = (0, 0);
    for run in &t.runs {
        let end = at + run.text.len();
        let bytes = run.text.as_bytes();
        if a < end && at < b {
            let style = t.effective_char_style(&run.style).ok_or_else(|| HostError::Error("the text's transform cannot be measured".into()))?;
            if style.leading.is_none() {
                let (lo, hi) = (a.max(at), b.min(end));
                let auto = |p: usize| t.para_at(p).justification.auto_leading_for(style.size);
                let mut p = para + bytes.get(..lo - at).unwrap_or_default().iter().filter(|&&c| c == b'\n').count();
                let mut from = lo;
                for (k, _) in bytes.get(lo - at..hi - at).unwrap_or_default().iter().enumerate().filter(|&(_, &c)| c == b'\n') {
                    let to = lo + k + 1;
                    push(from, to, auto(p));
                    p += 1;
                    from = to;
                }
                if from < hi {
                    push(from, hi, auto(p));
                }
            }
        }
        para += bytes.iter().filter(|&&c| c == b'\n').count();
        at = end;
    }
    Ok(out)
}

fn same(a: &Data, b: &Data) -> bool {
    match (a, b) {
        (Data::Number(x), Data::Number(y)) => (x - y).abs() < 1e-9,
        _ => a == b,
    }
}

/// The family and style of each run of `t` that a font from its file draws ([`vectorcraft_text::FontDb::file_faces`]),
/// each once. `t` is type of the document `doc`, whose composite fonts can take the place of a font from the file.
/// Empty for an `attr` other than the font, and when `doc` has no composite font with the family name of a run.
fn carried_fonts<'t>(attr: Attr, t: &'t TextObject, doc: &Document) -> HashSet<(&'t str, &'t str)> {
    if !matches!(attr, Attr::TextFont) || t.file_fonts.is_none() || !t.runs.iter().any(|r| hides_family(doc, &r.style.font_family)) {
        return HashSet::new();
    }
    let db = vectorcraft_text::FontDb::global();
    let _fonts = db.lend_document_composite_fonts(&doc.composite_fonts);
    let faces = db.file_faces(t);
    let carried = t.runs.iter().zip(&faces).filter(|(_, face)| face.is_some());
    carried.map(|(r, _)| (r.style.font_family.as_str(), r.style.font_style.as_str())).collect()
}

/// What `attr` reads as in the document `st` for characters of `t` in style `s`, in its paragraph `para`.
/// `carried` is [`carried_fonts`] of `t`.
fn attr_value(h: &Host, attr: Attr, t: &TextObject, (s, para): (&CharStyle, usize), st: &DocState, carried: &HashSet<(&str, &str)>) -> Data {
    let in_file_font = || s.file_font_id.is_some() || carried.contains(&(s.font_family.as_str(), s.font_style.as_str()));
    match attr {
        Attr::Size => num(s.size),
        Attr::Leading => num(s.leading.unwrap_or_else(|| t.para_at(para).justification.auto_leading_for(s.size))),
        Attr::AutoLeading => Data::Bool(s.leading.is_none()),
        Attr::Tracking => num(s.tracking),
        Attr::BaselineShift => num(s.baseline_shift),
        Attr::HorizontalScale => num(s.h_scale),
        Attr::VerticalScale => num(s.v_scale),
        Attr::Rotation => num(s.rotation),
        Attr::Underline => Data::Bool(s.underline),
        Attr::StrikeThrough => Data::Bool(s.strikethrough),
        Attr::TextFont if in_file_font() => font_ref(h, &s.font_family, &s.font_style, None),
        Attr::TextFont => font_in(h, st, &s.font_family, &s.font_style),
        Attr::FillColor => colors::of_paint(&s.fill),
        Attr::StrokeColor => colors::of_paint(&s.stroke),
        Attr::StrokeWeight => num(s.stroke_width * crate::inspect::char_stroke_scale(t)),
    }
}

/// The `text.setRangeStyle` parameter for `attr` set to `v`, and the value it reads as after in
/// the document `st`.
fn attr_param(
    h: &Host,
    attr: Attr,
    name: &str,
    v: &Data,
    first: (&TextObject, &CharStyle, usize),
    st: &DocState,
) -> std::result::Result<(Value, Data), HostError> {
    let finite = || number(v, name);
    Ok(match attr {
        Attr::Size => {
            let n = finite()?;
            if !(0.1..=1296.0).contains(&n) {
                return Err(HostError::Range("size must be from 0.1 to 1296 points".into()));
            }
            (json!({"size": n}), num(n))
        }
        Attr::Leading => {
            let n = finite()?;
            if !(0.1..=5000.0).contains(&n) {
                return Err(HostError::Range("leading must be from 0.1 to 5000 points".into()));
            }
            (json!({"leading": n}), num(n))
        }
        Attr::AutoLeading => {
            if boolean(v, name)? {
                (json!({"leading": "auto"}), Data::Bool(true))
            } else {
                let (t, s, para) = first;
                let n = s.leading.unwrap_or_else(|| t.para_at(para).justification.auto_leading_for(s.size));
                (json!({"leading": n}), Data::Bool(false))
            }
        }
        Attr::Tracking => {
            let n = finite()?;
            if !(-1000.0..=10_000.0).contains(&n) {
                return Err(HostError::Range("tracking must be from -1000 to 10000".into()));
            }
            (json!({"tracking": n}), num(n))
        }
        Attr::BaselineShift => {
            let n = finite()?;
            if n.abs() > 1296.0 {
                return Err(HostError::Range("baselineShift must be from -1296 to 1296 points".into()));
            }
            (json!({"baselineShift": n}), num(n))
        }
        Attr::HorizontalScale | Attr::VerticalScale => {
            let n = finite()?;
            if !(1.0..=10_000.0).contains(&n) {
                return Err(HostError::Range(format!("{name} must be from 1 to 10000 percent")));
            }
            let key = if matches!(attr, Attr::HorizontalScale) { "hScale" } else { "vScale" };
            (json!({ key: n }), num(n))
        }
        Attr::Rotation => {
            let n = finite()?;
            if n.abs() > 360.0 {
                return Err(HostError::Range("rotation must be from -360 to 360 degrees".into()));
            }
            (json!({"rotation": n}), num(n))
        }
        Attr::Underline => {
            let b = boolean(v, name)?;
            (json!({"underline": b}), Data::Bool(b))
        }
        Attr::StrikeThrough => {
            let b = boolean(v, name)?;
            (json!({"strikethrough": b}), Data::Bool(b))
        }
        Attr::TextFont => {
            let ListedFont { family, style, composite } = font_of(h, v)?;
            let composite = (composite.is_some() && hides_family(&st.doc, &family)).then_some(st.uid);
            (json!({"font": family, "style": style}), font_ref(h, &family, &style, composite))
        }
        Attr::FillColor | Attr::StrokeColor => {
            let color = colors::assigned(v, name)?;
            let given = color.map_or_else(|| json!("none"), |c| colors::param(&c));
            // The paint reads back as the text's document stores it: an RGB color in a CMYK document as CMYK.
            let paint = color.map_or(Paint::None, |c| Paint::solid(crate::cmd::newart::stored_color_in(&st.doc, c)));
            let key = if matches!(attr, Attr::FillColor) { "fill" } else { "stroke" };
            (json!({ key: given }), colors::of_paint(&paint))
        }
        Attr::StrokeWeight => {
            let n = finite()?;
            if !(0.0..=1000.0).contains(&n) {
                return Err(HostError::Range("strokeWeight must be from 0 to 1000 points".into()));
            }
            (json!({"strokeWidth": n}), num(n))
        }
    })
}

/// The span of `this` for a character or paragraph attribute: a text range, its
/// `characterAttributes` or `paragraphAttributes`, or a text frame's whole text.
fn attr_span(h: &Host, a: &[Data], class: &str) -> std::result::Result<Span, HostError> {
    if handle_of(arg(a, 0), "TextRange").is_some() {
        return this_range(h, a);
    }
    this_text(h, a, class)
}

/// The color object of the first character in bytes `a..b` of `item`, naming the Spot, Gradient or
/// Pattern it is painted with.
fn read_color(h: &Host, item: Item, (a, b): (usize, usize), fill: bool) -> Answer {
    let paint = with_doc(h, item.doc, |_, st| {
        let t = text_of(st, item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let first = styles_in(t, a, b, true)?.into_iter().next();
        Ok::<_, HostError>(first.map(|(s, _)| patterns::on_page_from(if fill { &s.fill } else { &s.stroke }, t.xf)))
    })?;
    paint.map_or(Ok(Data::Undefined), |p| paint_color(h, item.doc, &p))
}

/// Paints the characters in `bytes` of `item` with `color`, keeping matching paints in place.
/// A range with no characters (`empty`) changes nothing.
fn write_color(h: &Host, item: Item, bytes: (usize, usize), empty: bool, fill: bool, color: &Linked) -> Answer {
    if empty || bytes.0 == bytes.1 {
        return Ok(Data::Undefined);
    }
    let (start, end) = bytes;
    let paint = with_doc(h, item.doc, |_, st| {
        let t = text_of(st, item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let mut at = 0;
        for run in &t.runs {
            let next = at + run.text.len();
            if at >= end {
                break;
            }
            if start.max(at) < end.min(next) {
                let now = if fill { &run.style.fill } else { &run.style.stroke };
                if let Some(paint) = color.params(h, item.doc, now, t.xf)? {
                    return Ok::<_, HostError>(Some(paint));
                }
            }
            at = next;
        }
        Ok(None)
    })?;
    if let Some(paint) = paint {
        let key = if fill { "fill" } else { "stroke" };
        edit_text(h, item, "text.setRangeStyle", &json!({"id": item.id.0, "start": start, "end": end, key: paint, "keepSame": true}))?;
    }
    Ok(Data::Undefined)
}

fn read_attr(h: &Host, a: &[Data], attr: Attr) -> Answer {
    let r = attr_span(h, a, "CharacterAttributes")?;
    let (index, s, e, _) = resolve(h, r)?;
    let (ba, bb) = (index.byte(s, false), index.byte(e, true));
    if let Some(fill) = attr.color_of_fill() {
        return read_color(h, r.item, (ba, bb), fill);
    }
    with_doc(h, r.item.doc, |_, st| {
        let t = text_of(st, r.item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let carried = carried_fonts(attr, t, &st.doc);
        Ok(styles_in(t, ba, bb, true)?.first().map_or(Data::Undefined, |(style, p)| attr_value(h, attr, t, (style, *p), st, &carried)))
    })
}

fn write_attr(h: &Host, a: &[Data], attr: Attr, name: &str) -> Answer {
    let r = attr_span(h, a, "CharacterAttributes")?;
    let (index, s, e, _) = resolve(h, r)?;
    let (ba, bb) = (index.byte(s, false), index.byte(e, true));
    if let Some(fill) = attr.color_of_fill()
        && let Some(color) = Linked::assigned(h, r.item.doc, arg(a, 1))?
    {
        return write_color(h, r.item, (ba, bb), s == e, fill, &color);
    }
    let (param, unchanged, fixed) = with_doc(h, r.item.doc, |_, st| {
        let t = text_of(st, r.item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        let styles = styles_in(t, ba, bb, false)?;
        let first = styles.first().map(|(s, p)| (s.clone(), *p)).unwrap_or_else(|| (CharStyle::default(), 0));
        let (param, wants) = attr_param(h, attr, name, arg(a, 1), (t, &first.0, first.1), st)?;
        let carried = carried_fonts(attr, t, &st.doc);
        // A leading set on characters with auto leading fixes it even where auto gives that value.
        let has = |style: &CharStyle, p: usize| {
            (!matches!(attr, Attr::Leading) || style.leading.is_some()) && same(&attr_value(h, attr, t, (style, p), st, &carried), &wants)
        };
        // An empty range changes nothing, also one inside a character that `ba..bb` widens to it.
        let unchanged = s == e || ba == bb || styles.iter().all(|(style, p)| has(style, *p));
        if let Attr::TextFont = attr
            && s != e
            && ba != bb
        {
            let font = font_of(h, arg(a, 1))?;
            // The composite font of another document has the name that the type may have already, and is another font.
            let of_another = font.composite.is_some_and(|uid| uid != st.uid);
            if !unchanged || of_another {
                refuse_other_font(&st.doc, &font, name)?;
            }
        }
        let fixed = match (attr, &wants) {
            (Attr::AutoLeading, Data::Bool(false)) if !unchanged => Some(auto_leading_spans(t, ba, bb)?),
            _ => None,
        };
        if let Some(bad) = fixed.iter().flatten().map(|(_, _, l)| *l).find(|l| !(0.1..=5000.0).contains(l)) {
            return Err(HostError::Range(format!("autoLeading cannot be turned off: the auto leading here is {bad} points, outside 0.1 to 5000")));
        }
        Ok::<_, HostError>((param, unchanged, fixed))
    })?;
    if unchanged {
        return Ok(Data::Undefined);
    }
    if let Some(spans) = fixed {
        // Each character with auto leading keeps the leading it is set with now.
        super::atomically(h, |h| {
            for (start, end, leading) in &spans {
                let p = json!({"id": r.item.id.0, "start": start, "end": end, "leading": leading});
                edit_text(h, r.item, "text.setRangeStyle", &p)?;
            }
            Ok(())
        })?;
        return Ok(Data::Undefined);
    }
    let mut p = param;
    if let Some(o) = p.as_object_mut() {
        o.insert("id".into(), json!(r.item.id.0));
        o.insert("start".into(), json!(ba));
        o.insert("end".into(), json!(bb));
    }
    let answer = edit_text(h, r.item, "text.setRangeStyle", &p)?;
    if let Attr::TextFont = attr {
        let wants = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        font_applied(h, r.item, (ba, bb), (&wants("font"), &wants("style")), &answer)?;
    }
    Ok(Data::Undefined)
}

/// Fails, after the font is set, when `text.setRangeStyle` warned that the font is not available
/// or when characters in bytes `a..b` kept another font because Missing Glyph Protection is on.
fn font_applied(h: &Host, item: Item, (a, b): (usize, usize), (family, style): (&str, &str), answer: &Data) -> std::result::Result<(), HostError> {
    if let Data::Object(o) = answer
        && let Some((_, Data::String(w))) = o.iter().find(|(k, _)| k == "warning")
    {
        return Err(HostError::Error(format!("textFont: {w}")));
    }
    let kept = with_doc(h, item.doc, |_, st| {
        let Some(t) = text_of(st, item.id) else { return 0 };
        let mut at = 0;
        let mut kept = 0;
        for run in &t.runs {
            let end = at + run.text.len();
            let other = !run.style.font_family.eq_ignore_ascii_case(family) || !run.style.font_style.eq_ignore_ascii_case(style);
            if other && a < end && at < b {
                kept += run.text.get(a.max(at) - at..b.min(end) - at).map_or(0, |s| s.chars().count());
            }
            at = end;
        }
        kept
    });
    match kept {
        0 => Ok(()),
        n @ 1 => Err(HostError::Error(format!(
            "textFont: the font has no glyph for {n} character, which keeps its font because Missing Glyph Protection is enabled"
        ))),
        n => Err(HostError::Error(format!(
            "textFont: the font has no glyph for {n} characters, which keep their font because Missing Glyph Protection is enabled"
        ))),
    }
}

// ---- paragraph attributes ----

#[derive(Clone, Copy)]
enum ParaAttr {
    Justification,
    FirstLineIndent,
    LeftIndent,
    RightIndent,
    SpaceBefore,
    SpaceAfter,
}

const PARA_ATTRS: [(&str, ParaAttr); 6] = [
    ("justification", ParaAttr::Justification),
    ("firstLineIndent", ParaAttr::FirstLineIndent),
    ("leftIndent", ParaAttr::LeftIndent),
    ("rightIndent", ParaAttr::RightIndent),
    ("spaceBefore", ParaAttr::SpaceBefore),
    ("spaceAfter", ParaAttr::SpaceAfter),
];

const JUSTIFICATIONS: [(&str, &str); 7] = [
    ("LEFT", "left"),
    ("CENTER", "center"),
    ("RIGHT", "right"),
    ("FULLJUSTIFYLASTLINELEFT", "justifyLeft"),
    ("FULLJUSTIFYLASTLINECENTER", "justifyCenter"),
    ("FULLJUSTIFYLASTLINERIGHT", "justifyRight"),
    ("FULLJUSTIFY", "justifyAll"),
];

/// The text of paragraph `i` of `index`, its break included.
fn para_text(index: &Index, i: usize) -> &str {
    index.paras.get(i).and_then(|&(x, y)| index.text.get(index.byte(x, false)..index.byte(y, false))).unwrap_or_default()
}

/// The value of `attr` in paragraph `i` of `t`, whose text `index` holds. Auto alignment reads as
/// the side it aligns to: right in a right-to-left paragraph, left otherwise.
fn para_value(attr: ParaAttr, t: &TextObject, index: &Index, i: usize) -> Data {
    let p = t.para_at(i);
    match attr {
        ParaAttr::Justification => text(format!(
            "Justification.{}",
            match p.justify {
                Justify::Auto if vectorcraft_text::paragraph_is_rtl(para_text(index, i), p.direction) => "RIGHT",
                Justify::Auto | Justify::Left => "LEFT",
                Justify::Center => "CENTER",
                Justify::Right => "RIGHT",
                Justify::JustifyLeft => "FULLJUSTIFYLASTLINELEFT",
                Justify::JustifyCenter => "FULLJUSTIFYLASTLINECENTER",
                Justify::JustifyRight => "FULLJUSTIFYLASTLINERIGHT",
                Justify::JustifyAll => "FULLJUSTIFY",
            }
        )),
        ParaAttr::FirstLineIndent => num(p.first_line_indent),
        ParaAttr::LeftIndent => num(p.left_indent),
        ParaAttr::RightIndent => num(p.right_indent),
        ParaAttr::SpaceBefore => num(p.space_before),
        ParaAttr::SpaceAfter => num(p.space_after),
    }
}

/// The command and parameter that set `attr` to `v`, and the value it reads as after.
fn para_param(attr: ParaAttr, name: &str, v: &Data) -> std::result::Result<(&'static str, Value, Data), HostError> {
    if let ParaAttr::Justification = attr {
        let found = match v {
            Data::String(s) => s.strip_prefix("Justification.").and_then(|m| JUSTIFICATIONS.iter().find(|(k, _)| *k == m)),
            _ => None,
        };
        let (_, value) = found.ok_or_else(|| HostError::Type("justification must be a Justification value".into()))?;
        return Ok(("text.setStyle", json!({"justify": value}), v.clone()));
    }
    let n = number(v, name)?;
    if n.abs() > 1296.0 {
        return Err(HostError::Range(format!("{name} must be from -1296 to 1296 points")));
    }
    let key = match attr {
        ParaAttr::FirstLineIndent => "firstLineIndent",
        ParaAttr::LeftIndent => "leftIndent",
        ParaAttr::RightIndent => "rightIndent",
        ParaAttr::SpaceBefore => "spaceBefore",
        _ => "spaceAfter",
    };
    Ok(("text.setFormat", json!({ key: n }), num(n)))
}

/// The paragraphs a range touches, by number, and the bytes from the first one's start to the last
/// one's start, which select exactly those paragraphs for `text.setFormat` and `text.setStyle`.
fn para_range(index: &Index, s: usize, e: usize) -> (std::ops::Range<usize>, usize, usize) {
    let paras = touched(&index.paras, s, e);
    let start = |i: usize| index.paras.get(i).map_or(index.text.len(), |&(x, _)| index.byte(x, false));
    let (ba, bb) = (start(paras.start), start(paras.end.saturating_sub(1).max(paras.start)));
    (paras, ba, bb)
}

fn read_para(h: &Host, a: &[Data], attr: ParaAttr) -> Answer {
    let r = attr_span(h, a, "ParagraphAttributes")?;
    let (index, s, e, _) = resolve(h, r)?;
    let (paras, _, _) = para_range(&index, s, e);
    with_doc(h, r.item.doc, |_, st| {
        let t = text_of(st, r.item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        Ok(para_value(attr, t, &index, paras.start))
    })
}

fn write_para(h: &Host, a: &[Data], attr: ParaAttr, name: &str) -> Answer {
    let r = attr_span(h, a, "ParagraphAttributes")?;
    let (id, param, wants) = para_param(attr, name, arg(a, 1))?;
    let (index, s, e, _) = resolve(h, r)?;
    let (paras, ba, bb) = para_range(&index, s, e);
    let unchanged = with_doc(h, r.item.doc, |_, st| {
        let t = text_of(st, r.item.id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
        // An explicit alignment replaces Auto even where Auto aligns to the same side.
        let auto = |i: usize| matches!(attr, ParaAttr::Justification) && t.para_at(i).justify == Justify::Auto;
        Ok::<_, HostError>(paras.clone().all(|i| !auto(i) && same(&para_value(attr, t, &index, i), &wants)))
    })?;
    if unchanged {
        return Ok(Data::Undefined);
    }
    let mut p = param;
    if let Some(o) = p.as_object_mut() {
        o.insert("id".into(), json!(r.item.id.0));
        o.insert("start".into(), json!(ba));
        o.insert("end".into(), json!(bb));
    }
    edit_text(h, r.item, id, &p)?;
    Ok(Data::Undefined)
}

// ---- TextFrames ----

fn doc_text_frames_impl(h: &Host, a: &[Data]) -> Answer {
    let doc = doc_of(h, arg(a, 0), "Document")?;
    Ok(host_ref("TextFrames", &[float(h.run), float(doc.uid)]))
}

/// `document.textFrames`.
pub(super) fn doc_text_frames(link: &Link) -> HostMember {
    get(link, doc_text_frames_impl)
}

/// The ids of the document's type objects, topmost first as `pageItems` lists them, kept while the
/// document is unchanged. Building the list again counts the page items it looks through against
/// the run's host-call allowance.
fn frame_ids(h: &Host, st: &DocState) -> std::result::Result<Rc<Vec<NodeId>>, HostError> {
    if let Some((uid, doc, ids)) = &*h.dom.text.list.borrow()
        && *uid == st.uid
        && std::ptr::eq(doc.as_ptr(), Arc::as_ptr(&st.doc))
    {
        return Ok(ids.clone());
    }
    let all = page_items(h, st)?;
    h.charge_call(all.len() as u64)?;
    let ids: Vec<NodeId> = all.iter().copied().filter(|i| text_of(st, *i).is_some()).collect();
    let ids = Rc::new(ids);
    *h.dom.text.list.borrow_mut() = Some((st.uid, Arc::downgrade(&st.doc), ids.clone()));
    Ok(ids)
}

/// The document and the layer or group (`None`: the whole document) a `TextFrames` lists.
fn frames_scope(h: &Host, a: &[Data]) -> std::result::Result<(Doc, Option<NodeId>), HostError> {
    super::layers::text_scope(h, arg(a, 0))
}

fn frames_doc(h: &Host, a: &[Data]) -> std::result::Result<Doc, HostError> {
    Ok(frames_scope(h, a)?.0)
}

/// The type objects a `TextFrames` of `container` lists: the document's ([`frame_ids`]), or those
/// directly in a layer or group, topmost first.
fn listed(h: &Host, st: &DocState, container: Option<NodeId>) -> std::result::Result<Rc<Vec<NodeId>>, HostError> {
    match container {
        None => frame_ids(h, st),
        Some(c) => super::layers::text_list(h, st, c),
    }
}

fn frames_length(h: &Host, a: &[Data]) -> Answer {
    let (doc, c) = frames_scope(h, a)?;
    Ok(num(float(with_doc(h, doc, |_, st| listed(h, st, c).map(|l| l.len()))? as u64)))
}

fn frames_parent(h: &Host, a: &[Data]) -> Answer {
    let (doc, c) = frames_scope(h, a)?;
    Ok(with_doc(h, doc, |_, st| c.map_or_else(|| doc_ref(h, st.uid), |c| item_ref(h, st, c))))
}

fn frames_at(h: &Host, a: &[Data]) -> Answer {
    let (doc, c) = frames_scope(h, a)?;
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let Some(i) = usize_of(*n) else { return Ok(Data::Undefined) };
    with_doc(h, doc, |_, st| Ok(listed(h, st, c)?.get(i).map_or(Data::Undefined, |id| item_ref(h, st, *id))))
}

fn frames_by_name(h: &Host, a: &[Data]) -> Answer {
    let (doc, c) = frames_scope(h, a)?;
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("give a name, as a string".into())) };
    with_doc(h, doc, |_, st| {
        let ids = listed(h, st, c)?;
        h.charge_call(ids.len() as u64)?;
        let id = ids.iter().find(|i| st.doc.node(**i).and_then(|n| n.name.as_deref()) == Some(name.as_str()));
        id.map(|id| item_ref(h, st, *id)).ok_or_else(|| HostError::Error(NOT_FOUND.into()))
    })
}

fn frames_index(h: &Host, a: &[Data]) -> Answer {
    match arg(a, 1) {
        Data::String(_) => frames_by_name(h, a),
        Data::Number(_) => match frames_at(h, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            d => Ok(d),
        },
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// `textFrames[key]`: a position, or a name as `getByName` reads it.
fn frames_key(h: &Host, a: &[Data]) -> Answer {
    super::at_key(a, |a| frames_at(h, a), |a| frames_by_name(h, a))
}

/// `TextOrientation` as `text.create`'s `vertical`, `undefined` horizontal.
fn vertical_of(d: &Data) -> std::result::Result<bool, HostError> {
    match d {
        Data::Undefined => Ok(false),
        Data::String(s) if s == "TextOrientation.HORIZONTAL" => Ok(false),
        Data::String(s) if s == "TextOrientation.VERTICAL" => Ok(true),
        _ => Err(HostError::Type("orientation must be a TextOrientation value".into())),
    }
}

/// Makes point type at `anchor` (script coordinates; `None`: the origin) with `text.create`, on
/// top of the contents of `container` when there is one.
fn point_text(h: &Host, (doc, container): (Doc, Option<NodeId>), anchor: Option<[f64; 2]>, vertical: bool) -> Answer {
    let at = with_doc(h, doc, |_, st| Ok::<_, HostError>(frame(st)?.to_document(h.dom.coords.get(), anchor.unwrap_or([0.0, 0.0]))))?;
    let mut params = json!({"x": at.x, "y": at.y, "text": "", "vertical": vertical});
    if let Some(c) = container {
        check_open(h, doc, c)?;
        if let Some(o) = params.as_object_mut() {
            o.insert("parent".into(), json!(c.0));
        }
    }
    let (_, r) = on_doc(h, doc.uid, true, |h| super::command_value(h, "text.create", &params))?;
    new_ref(h, doc, result_id(&r))
}

/// The error for a layer or group that takes no new type.
const SHUT_CONTAINER: &str = "the layer or group is hidden or locked";

/// `add()`: empty point type at the origin.
fn frames_add(h: &Host, a: &[Data]) -> Answer {
    point_text(h, frames_scope(h, a)?, None, false)
}

/// `pointText(anchor, orientation?)`.
fn frames_point_text(h: &Host, a: &[Data]) -> Answer {
    let scope = frames_scope(h, a)?;
    let anchor = point(arg(a, 1), "anchor")?;
    point_text(h, scope, Some(anchor), vertical_of(arg(a, 2))?)
}

/// Turns the path argument 1 names into area type or type on a path with `text.createInPath`, on top
/// of the contents of the collection's layer or group when there is one. Type on a path takes its
/// start and end from the T values given; one that is not on the path leaves the path as it was.
fn in_path(h: &Host, a: &[Data], on_path: bool) -> Answer {
    let (doc, container) = frames_scope(h, a)?;
    if handle_of(arg(a, 1), "PathItem").is_none() {
        return Err(HostError::Type("textPath must be a PathItem".into()));
    }
    let path = item_of(h, arg(a, 1))?;
    if path.doc.uid != doc.uid {
        return Err(HostError::Error(super::CROSS_DOCUMENT.into()));
    }
    let places = if on_path { layout::path_values(h, path, arg(a, 2), arg(a, 3))? } else { None };
    refuse_protected(h, path, "PathItem")?;
    let (orientation, base) = if on_path { (4, 5) } else { (2, 3) };
    let vertical = vertical_of(arg(a, orientation))?;
    let base = threads::base_frame(h, doc, arg(a, base), arg(a, base + 1))?;
    if base.is_some() {
        threads::check_base_path(h, path)?;
    }
    let mode = if on_path { "onPath" } else { "area" };
    let mut params = json!({"path": path.id.0, "mode": mode, "text": "", "vertical": vertical});
    if let Some(c) = container {
        check_open(h, doc, c)?;
        params["parent"] = json!(c.0);
    }
    // The new type takes its start and end and is threaded after or before the base frame when there
    // is one, and type that cannot take them or be threaded is not made.
    let id = super::atomically(h, |h| {
        let (_, r) = on_doc(h, doc.uid, true, |h| super::command_value(h, "text.createInPath", &params))?;
        let id = result_id(&r);
        if let Some(places) = places {
            layout::set_path_values(h, &new_ref(h, doc, id)?, places)?;
        }
        if let (Some((base, postfix)), Some(id)) = (base, id) {
            threads::thread_new(h, base, id, postfix)?;
        }
        Ok(id)
    })?;
    new_ref(h, doc, id)
}

/// Refuses a hidden or locked layer or group as the place for new type.
fn check_open(h: &Host, doc: Doc, container: NodeId) -> std::result::Result<(), HostError> {
    if with_doc(h, doc, |_, st| st.doc.is_editable(container)) { Ok(()) } else { Err(HostError::Error(SHUT_CONTAINER.into())) }
}

/// `areaText(textPath, orientation?, baseFrame?, postFix?)`.
fn frames_area_text(h: &Host, a: &[Data]) -> Answer {
    in_path(h, a, false)
}

/// `pathText(textPath, startTValue?, endTValue?, orientation?, baseFrame?, postFix?)`.
fn frames_path_text(h: &Host, a: &[Data]) -> Answer {
    in_path(h, a, true)
}

/// `removeAll()`: deletes every type object the collection lists in one command; a hidden or
/// locked one, or one on a locked artboard, stops it first, as `PageItems.removeAll()` does, and
/// so does an image the deletion would leave first in an ordinary group named as a tracing.
fn frames_remove_all(h: &Host, a: &[Data]) -> Answer {
    let (doc, c) = frames_scope(h, a)?;
    let (ids, refused, on_locked, released, tracing) = with_doc(h, doc, |_, st| {
        let ids = listed(h, st, c)?;
        let ok = |id: &NodeId| editable(&st.doc, *id) && st.doc.node(*id).is_some_and(all_editable);
        let refused: Vec<u64> = ids.iter().filter(|i| !ok(i)).map(|i| i.0).take(20).collect();
        let locks = st.doc.locked_artboards();
        let on_locked: Vec<u64> = ids.iter().filter(|i| locks.holds_id(**i)).map(|i| i.0).take(20).collect();
        // Type that clips a group or layer releases its mask, so the object above it is not made
        // the clipping path.
        let released = super::masks_cleared_by(&st.doc, &ids);
        // So would deleting the type above an image in an ordinary group named as a tracing.
        let tracing = super::release_makes_tracing(&st.doc, &released, &ids) || super::removal_makes_tracing(&st.doc, &ids);
        Ok::<_, HostError>((ids, refused, on_locked, released, tracing))
    })?;
    if !refused.is_empty() {
        let list = refused.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        return Err(HostError::Error(format!("cannot delete hidden or locked type: {list}")));
    }
    if !on_locked.is_empty() {
        let list = on_locked.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        return Err(HostError::Error(format!("{ON_LOCKED_ARTBOARD}: {list}")));
    }
    // A group named as a tracing, cleared or released with an image left first, would become one.
    if tracing {
        return Err(HostError::Error(super::NOT_A_TRACING.into()));
    }
    if !ids.is_empty() {
        let params = json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()});
        super::atomically(h, |h| on_doc(h, doc.uid, true, |h| super::clear_releasing(h, &released, &params)))?;
    }
    Ok(Data::Undefined)
}

// ---- fonts ----

/// A font of the run's list.
#[derive(Clone)]
struct ListedFont {
    family: String,
    style: String,
    /// For a composite font, the uid of its document. `None` for an installed font, for one that its file carries and
    /// for one that is not installed, also when a composite font has the same family name.
    composite: Option<u64>,
}

impl ListedFont {
    fn is(&self, family: &str, style: &str, composite: Option<u64>) -> bool {
        self.composite == composite && self.family.eq_ignore_ascii_case(family) && self.style.eq_ignore_ascii_case(style)
    }
}

/// Refuses `font` as `name` of type of the document `doc` when its name gives another font there: for an
/// installed font, a composite font of `doc`, and for a composite font that `doc` does not have, an installed
/// font or one that a document uses from a file of its own. A composite font is the one of its name in `doc`.
fn refuse_other_font(doc: &Document, font: &ListedFont, name: &str) -> std::result::Result<(), HostError> {
    let family = &font.family;
    let available = || {
        let db = vectorcraft_text::FontDb::global();
        let _fonts = db.lend_document_composite_fonts(&doc.composite_fonts);
        db.has_family(family)
    };
    let other = match (font.composite.is_some(), hides_family(doc, family)) {
        (false, true) => hidden_family_text(family),
        (true, false) if available() => format!("`{family}` is a composite font that the document does not have, and another font has the same name"),
        _ => return Ok(()),
    };
    Err(HostError::Error(format!("{name}: {other}")))
}

/// The font of `list` whose family and style, joined by a space, are `name` in any case. It is the composite font
/// of the active document when that has one of the family's name, also when `list` has only an installed font of
/// the name or none. Without one, a composite font of another document counts only when no other font has the name.
/// For a composite font that its document has no more, it is the font that the name gives without it.
fn listed_by_name(h: &Host, list: &[ListedFont], name: &str) -> Option<ListedFont> {
    let s = h.session.borrow();
    let active = s.active().map(|st| st.uid);
    let db = vectorcraft_text::FontDb::global();
    let _fonts = lend_active(&s, db);
    let own = s.active().map(composites_of).unwrap_or_default();
    list.iter()
        .chain(&own)
        .filter(|f| format!("{} {}", f.family, f.style).eq_ignore_ascii_case(name))
        .map(|f| {
            let composite = if s.active().is_some_and(|st| hides_family(&st.doc, &f.family)) {
                active
            } else {
                let has = |uid: u64| s.documents().iter().any(|st| st.uid == uid && hides_family(&st.doc, &f.family));
                f.composite.filter(|uid| has(*uid) && !db.has_family(&f.family))
            };
            (f, composite)
        })
        .min_by_key(|&(_, composite)| (composite.is_none() || composite != active, composite.is_some()))
        .map(|(f, composite)| ListedFont { composite, ..f.clone() })
}

/// The composite fonts of the document `st`, each in the one style that type set in it names.
fn composites_of(st: &DocState) -> Vec<ListedFont> {
    let listed = |f: &vectorcraft_doc::CompositeFont| ListedFont { family: f.name.clone(), style: "Regular".into(), composite: Some(st.uid) };
    st.doc.composite_fonts.iter().map(listed).collect()
}

/// The run's font list, read once. It starts with the composite fonts of the document that is active then, which
/// take the place of the installed fonts that they hide.
fn with_fonts<T>(h: &Host, f: impl FnOnce(&mut Vec<ListedFont>) -> T) -> T {
    let mut fonts = h.dom.text.fonts.borrow_mut();
    let list = fonts.get_or_insert_with(|| {
        let db = vectorcraft_text::FontDb::global();
        let s = h.session.borrow();
        let _fonts = lend_active(&s, db);
        let mut v = s.active().map(composites_of).unwrap_or_default();
        // A composite font has no styles here, so the loop adds only the other families.
        for family in db.menu_family_list().iter() {
            for style in db.styles(family) {
                v.push(ListedFont { family: family.clone(), style, composite: None });
            }
        }
        v
    });
    f(list)
}

/// A `TextFont` for `family` and `style`, of the composite font of the document with the uid `composite` when one
/// is given ([`ListedFont::composite`]), added to the run's list when it is not there.
fn font_ref(h: &Host, family: &str, style: &str, composite: Option<u64>) -> Data {
    let i = with_fonts(h, |list| match list.iter().position(|f| f.is(family, style, composite)) {
        Some(i) => i,
        None => {
            list.push(ListedFont { family: family.to_string(), style: style.to_string(), composite });
            list.len() - 1
        }
    });
    host_ref("TextFont", &[float(h.run), float(i as u64)])
}

/// The `TextFont` of type of the document `st` that names `family` and `style`.
fn font_in(h: &Host, st: &DocState, family: &str, style: &str) -> Data {
    font_ref(h, family, style, hides_family(&st.doc, family).then_some(st.uid))
}

/// The listed font of the `TextFont` `d`.
fn font_of(h: &Host, d: &Data) -> std::result::Result<ListedFont, HostError> {
    let Some(&[run, i]) = handle_of(d, "TextFont").as_deref() else { return Err(HostError::Type("textFont must be a TextFont".into())) };
    if whole(run) != Some(h.run) {
        return Err(HostError::Error("Stale text font".into()));
    }
    usize_of(i).and_then(|i| with_fonts(h, |list| list.get(i).cloned())).ok_or_else(|| HostError::Error("Stale text font".into()))
}

fn fonts_length(h: &Host, _: &[Data]) -> Answer {
    Ok(num(float(with_fonts(h, |l| l.len()) as u64)))
}

fn fonts_at(h: &Host, a: &[Data]) -> Answer {
    let Data::Number(n) = arg(a, 1) else { return Ok(Data::Undefined) };
    let Some(i) = usize_of(*n) else { return Ok(Data::Undefined) };
    let found = with_fonts(h, |l| i < l.len());
    Ok(if found { host_ref("TextFont", &[float(h.run), float(i as u64)]) } else { Data::Undefined })
}

/// `textFonts.getByName(name)`: the PostScript name of a bundled or installed face, or of one that a document uses
/// from a file of its own, then the family and style with a space.
fn fonts_by_name(h: &Host, a: &[Data]) -> Answer {
    font_named(h, a, false)
}

/// The font [`fonts_by_name`] gives. For `name in app.textFonts` (`probe`), a font that the run's list does not
/// have gives `true` and is not added to it.
fn font_named(h: &Host, a: &[Data], probe: bool) -> Answer {
    let Data::String(name) = arg(a, 1) else { return Err(HostError::Type("give a name, as a string".into())) };
    if name.len() > super::MAX_TEXT_BYTES {
        return Err(HostError::Range(super::NAME_TOO_LONG.into()));
    }
    let postscript = vectorcraft_text::FontDb::global().find_postscript(name).map(|f| ListedFont {
        family: f.family.clone(),
        style: f.style.clone(),
        composite: None,
    });
    let (font, unlisted_probe) = with_fonts(h, |list| {
        h.charge_call(list.len() as u64)?;
        let font = postscript.or_else(|| listed_by_name(h, list, name)).ok_or_else(|| HostError::Error(NOT_FOUND.into()))?;
        let unlisted_probe = probe && !list.iter().any(|f| f.is(&font.family, &font.style, font.composite));
        Ok::<_, HostError>((font, unlisted_probe))
    })?;
    Ok(if unlisted_probe { Data::Bool(true) } else { font_ref(h, &font.family, &font.style, font.composite) })
}

fn fonts_index(h: &Host, a: &[Data]) -> Answer {
    match arg(a, 1) {
        Data::String(_) => fonts_by_name(h, a),
        Data::Number(_) => match fonts_at(h, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            d => Ok(d),
        },
        _ => Err(HostError::Type("give a name or an index".into())),
    }
}

/// `app.textFonts[key]`: a position, or a name as `getByName` reads it.
fn fonts_key(h: &Host, a: &[Data]) -> Answer {
    super::at_key(a, |a| fonts_at(h, a), |a| font_named(h, a, super::probing(a)))
}

fn font_family(h: &Host, a: &[Data]) -> Answer {
    Ok(text(font_of(h, arg(a, 0))?.family))
}

fn font_style(h: &Host, a: &[Data]) -> Answer {
    Ok(text(font_of(h, arg(a, 0))?.style))
}

/// The font's PostScript name, or its family and style joined by a hyphen and without their spaces when the font
/// is not installed. An installed font gives its own also when a composite font hides it, and a composite font that
/// of its Kanji part's font in the document it was read from. A composite font that is gone counts as not installed.
fn font_name(h: &Host, a: &[Data]) -> Answer {
    use vectorcraft_text::{FontDb, FontMatch};

    let ListedFont { family, style, composite } = font_of(h, arg(a, 0))?;
    let name_among = |fonts: &[vectorcraft_doc::CompositeFont]| {
        let db = FontDb::global();
        let _fonts = db.lend_document_composite_fonts(fonts);
        db.resolve(&family, &style).filter(|(_, found)| *found != FontMatch::Missing).map(|(face, _)| face.postscript_name())
    };
    let name = match composite {
        None => name_among(&[]),
        Some(uid) => {
            let s = h.session.borrow();
            let of = s.documents().iter().find(|st| st.uid == uid && hides_family(&st.doc, &family));
            of.and_then(|st| name_among(&st.doc.composite_fonts))
        }
    };
    Ok(text(name.unwrap_or_else(|| format!("{family}-{style}").replace(' ', ""))))
}

fn app_text_fonts_impl(_: &Host, _: &[Data]) -> Answer {
    Ok(host_ref("TextFonts", &[]))
}

/// `app.textFonts`.
pub(super) fn app_text_fonts(link: &Link) -> HostMember {
    get(link, app_text_fonts_impl)
}

fn app_ref(_: &Host, _: &[Data]) -> Answer {
    Ok(host_ref("Application", &[]))
}

/// A font's `parent`, `app`, once the font is checked.
fn font_parent(h: &Host, a: &[Data]) -> Answer {
    font_of(h, arg(a, 0))?;
    Ok(host_ref("Application", &[]))
}

// ---- classes ----

fn range_typename(h: &Host, a: &[Data]) -> Answer {
    resolve(h, this_range(h, a)?)?;
    Ok(text("TextRange"))
}

fn part_typename(h: &Host, a: &[Data]) -> Answer {
    let (r, part) = this_part(h, a)?;
    resolve(h, r)?;
    Ok(text(PARTS.iter().find(|(_, p)| *p == part).map_or("Characters", |(c, _)| c)))
}

fn char_attrs_typename(h: &Host, a: &[Data]) -> Answer {
    resolve(h, span_of(h, arg(a, 0), &["CharacterAttributes"])?)?;
    Ok(text("CharacterAttributes"))
}

fn para_attrs_typename(h: &Host, a: &[Data]) -> Answer {
    resolve(h, span_of(h, arg(a, 0), &["ParagraphAttributes"])?)?;
    Ok(text("ParagraphAttributes"))
}

fn frames_typename(h: &Host, a: &[Data]) -> Answer {
    frames_doc(h, a)?;
    Ok(text("TextFrames"))
}

fn font_typename(h: &Host, a: &[Data]) -> Answer {
    font_of(h, arg(a, 0))?;
    Ok(text("TextFont"))
}

/// A member listed on the help pages that a script cannot set yet. Assigning it throws, after the
/// read's own checks of `this`.
fn read_only(link: &Link, g: super::Member, class: &'static str, name: &'static str) -> HostMember {
    let message = format!("{class}.{name} cannot be set yet");
    let get = function(link, g);
    let read = get.clone();
    HostMember::Property {
        get,
        set: Rc::new(move |a: Vec<Data>| {
            read(a.into_iter().take(1).collect())?;
            Err(HostError::Error(message.clone()))
        }),
    }
}

/// The type `reflect` gives for character attribute `attr`.
fn attr_type(attr: Attr) -> &'static str {
    match attr {
        Attr::AutoLeading | Attr::Underline | Attr::StrikeThrough => "boolean",
        Attr::TextFont => "TextFont",
        Attr::FillColor | Attr::StrokeColor => "Color",
        _ => "number",
    }
}

/// The type `reflect` gives for paragraph attribute `attr`.
fn para_type(attr: ParaAttr) -> &'static str {
    match attr {
        ParaAttr::Justification => "Justification",
        _ => "number",
    }
}

fn attr_members(link: &Link) -> Vec<Described> {
    let mut out = Vec::new();
    for (name, attr) in ATTRS {
        let l = link.clone();
        let g: HostFunction = Rc::new(move |a: Vec<Data>| {
            let h = super::current(&l)?;
            h.charge_call(16 + a.iter().map(super::data_size).sum::<u64>())?;
            read_attr(&h, &a, attr)
        });
        let l = link.clone();
        let s: HostFunction = Rc::new(move |a: Vec<Data>| {
            let h = super::current(&l)?;
            h.charge_call(16 + a.iter().map(super::data_size).sum::<u64>())?;
            write_attr(&h, &a, attr, name)
        });
        out.push((name.to_string(), HostMember::Property { get: g, set: s }, typed(attr_type(attr))));
    }
    out
}

fn para_members(link: &Link) -> Vec<Described> {
    let mut out = Vec::new();
    for (name, attr) in PARA_ATTRS {
        let l = link.clone();
        let g: HostFunction = Rc::new(move |a: Vec<Data>| {
            let h = super::current(&l)?;
            h.charge_call(16 + a.iter().map(super::data_size).sum::<u64>())?;
            read_para(&h, &a, attr)
        });
        let l = link.clone();
        let s: HostFunction = Rc::new(move |a: Vec<Data>| {
            let h = super::current(&l)?;
            h.charge_call(16 + a.iter().map(super::data_size).sum::<u64>())?;
            write_para(&h, &a, attr, name)
        });
        out.push((name.to_string(), HostMember::Property { get: g, set: s }, typed(para_type(attr))));
    }
    out
}

/// The enumerations type uses.
const ENUMS: &[(&str, &[&str])] = &[
    ("TextType", &["AREATEXT", "PATHTEXT", "POINTTEXT"]),
    ("TextOrientation", &["HORIZONTAL", "VERTICAL"]),
    ("TextAntialias", &["CRISP", "NONE", "SHARP", "STRONG"]),
    (
        "Justification",
        &["CENTER", "FULLJUSTIFY", "FULLJUSTIFYLASTLINECENTER", "FULLJUSTIFYLASTLINELEFT", "FULLJUSTIFYLASTLINERIGHT", "LEFT", "RIGHT"],
    ),
    ("CaseChangeType", &["LOWERCASE", "SENTENCECASE", "TITLECASE", "UPPERCASE"]),
];

/// Adds the enumerations type uses to `realm`.
pub(super) fn install_enums(realm: &mut Realm) -> std::result::Result<(), RunError> {
    for (name, members) in ENUMS {
        let items = members.iter().map(|m| (m.to_string(), HostItem::Value(text(format!("{name}.{m}"))))).collect();
        realm.define_host_object(name, items)?;
    }
    Ok(())
}

/// The classes of type, `TextFrame` among them, which inherits from `PageItem`.
pub(super) fn classes(l: &Link) -> Vec<HostClass> {
    let collection = |t: &str| MemberInfo { collection: true, ..typed(t) };
    let mut frame = named(vec![
        ("kind", get(l, frame_kind), typed("TextType")),
        ("contents", property(l, frame_contents, frame_set_contents), typed("string")),
        ("textRange", get(l, frame_range), typed("TextRange")),
        ("characters", get(l, characters), collection("Characters")),
        ("words", get(l, words), collection("Words")),
        ("paragraphs", get(l, paragraphs), collection("Paragraphs")),
        ("orientation", read_only(l, frame_orientation, "TextFrame", "orientation"), typed("TextOrientation")),
        super::paths::text_path::frame_member(l),
        ("createOutline", method(l, frame_outline), returns("GroupItem", &[])),
        ("convertAreaObjectToPointObject", method(l, frame_to_point), returns("TextFrame", &[])),
        ("convertPointObjectToAreaObject", method(l, frame_to_area), returns("TextFrame", &[])),
    ]);
    frame.extend(super::variables::item_members(l, "TextFrame"));
    frame.extend(threads::frame_members(l));
    frame.extend(layout::frame_members(l));
    frame.push(selection::member(l));
    frame.extend(lists::members(l));
    let mut range = named(vec![
        ("typename", get(l, range_typename), typed("string")),
        ("parent", get(l, range_parent), typed("*")),
        ("contents", property(l, range_contents, range_set_contents), typed("string")),
        ("start", read_only(l, range_start, "TextRange", "start"), typed("number")),
        ("end", read_only(l, range_end, "TextRange", "end"), typed("number")),
        ("characterOffset", read_only(l, range_start, "TextRange", "characterOffset"), typed("number")),
        ("length", property(l, range_length, range_set_length), typed("number")),
        ("characters", get(l, characters), collection("Characters")),
        ("words", get(l, words), collection("Words")),
        ("paragraphs", get(l, paragraphs), collection("Paragraphs")),
        ("characterAttributes", get(l, character_attributes), typed("CharacterAttributes")),
        ("paragraphAttributes", get(l, paragraph_attributes), typed("ParagraphAttributes")),
        ("getParagraphLength", method(l, range_paragraph_length), returns("number", &[("charIndex", "number")])),
        ("getTextRunLength", method(l, range_run_length), returns("number", &[("charIndex", "number")])),
        ("remove", method(l, range_remove), returns("undefined", &[])),
    ]);
    range.extend(attr_members(l));
    range.extend(edits::members(l));
    range.extend(selection::range_members(l));
    range.push(threads::range_member(l));
    range.extend(para_members(l));
    range.extend(styles::range_members(l));
    range.extend(lists::members(l));
    range.extend(["kerning", "getLocalCharOverridesJSON", "getLocalParaOverridesJSON"].into_iter().map(|m| super::later(l, "TextRange", m)));
    let part = |name: &'static str| {
        let members = named(vec![
            ("typename", get(l, part_typename), typed("string")),
            ("length", get(l, part_length), typed("number")),
            ("parent", get(l, part_parent), typed("TextRange")),
            ("index", method(l, part_index), returns("TextRange", &[("itemKey", "*")])),
            ("add", method(l, part_add_after), returns("TextRange", &[("contents", "string"), ("relativeObject", "TextRange")])),
            ("addBefore", method(l, part_add_before), returns("TextRange", &[("contents", "string")])),
            ("removeAll", method(l, part_remove_all), returns("undefined", &[])),
        ]);
        class(name, None, members, Some(function(l, part_at)))
    };
    let mut chars = named(vec![("typename", get(l, char_attrs_typename), typed("string"))]);
    chars.extend(attr_members(l));
    let mut paras = named(vec![("typename", get(l, para_attrs_typename), typed("string"))]);
    paras.extend(para_members(l));
    let stories = threads::classes(l);
    let mut out = vec![
        class("TextFrame", Some("PageItem"), frame, None),
        class("TextRange", None, range, None),
        part("Characters"),
        part("Words"),
        part("Paragraphs"),
        class("CharacterAttributes", None, chars, None),
        class("ParagraphAttributes", None, paras, None),
        class(
            "TextFrames",
            None,
            named(vec![
                ("typename", get(l, frames_typename), typed("string")),
                ("length", get(l, frames_length), typed("number")),
                ("parent", get(l, frames_parent), typed("*")),
                ("index", method(l, frames_index), returns("TextFrame", &[("itemKey", "*")])),
                ("getByName", method(l, frames_by_name), returns("TextFrame", &[("name", "string")])),
                ("add", method(l, frames_add), returns("TextFrame", &[])),
                ("pointText", method(l, frames_point_text), returns("TextFrame", &[("anchor", "Array"), ("orientation", "TextOrientation")])),
                (
                    "areaText",
                    method(l, frames_area_text),
                    returns("TextFrame", &[("textPath", "PathItem"), ("orientation", "TextOrientation"), ("baseFrame", "TextFrame")]),
                ),
                (
                    "pathText",
                    method(l, frames_path_text),
                    returns(
                        "TextFrame",
                        &[
                            ("textPath", "PathItem"),
                            ("startTValue", "number"),
                            ("endTValue", "number"),
                            ("orientation", "TextOrientation"),
                            ("baseFrame", "TextFrame"),
                        ],
                    ),
                ),
                ("removeAll", method(l, frames_remove_all), returns("undefined", &[])),
            ]),
            Some(function(l, frames_key)),
        ),
        class(
            "TextFonts",
            None,
            named(vec![
                ("typename", typename_of("TextFonts"), typed("string")),
                ("length", get(l, fonts_length), typed("number")),
                ("parent", get(l, app_ref), typed("Application")),
                ("index", method(l, fonts_index), returns("number", &[("itemKey", "*")])),
                ("getByName", method(l, fonts_by_name), returns("TextFont", &[("name", "string")])),
            ]),
            Some(function(l, fonts_key)),
        ),
        class(
            "TextFont",
            None,
            named(vec![
                ("typename", get(l, font_typename), typed("string")),
                ("name", get(l, font_name), typed("string")),
                ("family", get(l, font_family), typed("string")),
                ("style", get(l, font_style), typed("string")),
                ("parent", get(l, font_parent), typed("Application")),
            ]),
            None,
        ),
    ];
    out.extend(lists::classes(l));
    out.extend(styles::classes(l));
    out.extend(stories);
    out
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::sync::Weak;

    use super::{How, Index, Log, MAX_EDITS, touched};

    #[test]
    fn the_edit_log_keeps_the_last_edits_and_drops_only_older_ones() {
        let mut l = Log { doc: Weak::new(), reverts: 0, index: Rc::new(Index::new(String::new())), stamp: 0, floor: 0, edits: VecDeque::new() };
        for _ in 0..MAX_EDITS {
            l.push(0, 0, 1, How::Replaced);
        }
        assert_eq!((l.edits.len(), l.floor), (MAX_EDITS, 0));
        l.push(0, 0, 1, How::Replaced);
        // Only the first edit is dropped: a range made after it still moves through every later edit.
        assert_eq!((l.edits.len(), l.floor), (MAX_EDITS, 1));
        assert_eq!(l.edits.front().map(|x| x.stamp), Some(2));
    }

    #[test]
    fn index_counts_utf16_units_and_splits_words_and_paragraphs() {
        let i = Index::new("a\u{1F600}b c\nd".into());
        assert_eq!(i.len(), 8);
        assert_eq!(i.chars, vec![0, 1, 3, 4, 5, 6, 7, 8]);
        assert_eq!(i.byte(2, false), 1);
        assert_eq!(i.byte(2, true), 5);
        assert_eq!(i.words, vec![(0, 4), (5, 6), (7, 8)]);
        assert_eq!(i.paras, vec![(0, 7), (7, 8)]);
        assert_eq!(i.chars_in(1, 4), 1..3);
    }

    #[test]
    fn only_an_empty_range_touches_the_empty_paragraph_at_the_end() {
        let i = Index::new("a\n".into());
        assert_eq!(i.paras, vec![(0, 2), (2, 2)]);
        assert_eq!(touched(&i.paras, 0, 2), 0..1);
        assert_eq!(touched(&i.paras, 0, 1), 0..1);
        assert_eq!(touched(&i.paras, 2, 2), 1..2);
        assert_eq!(touched(&i.paras, 1, 1), 0..1);
        let e = Index::new(String::new());
        assert_eq!(touched(&e.paras, 0, 0), 0..1);
        assert_eq!(touched(&e.words, 0, 0), 0..0);
    }
}
