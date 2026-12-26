//! The lines, insertion points and text ranges of a text frame, a text range and a story, as the
//! help pages <https://ai-scripting.docsforadobe.dev/jsobjref/Lines/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/InsertionPoints/>,
//! <https://ai-scripting.docsforadobe.dev/jsobjref/InsertionPoint/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextRanges/> describe them.
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - `lines` are the whole lines the range touches, as the text is laid out now. Text that does not
//!   fit its frame is in no line. A line keeps the spaces at its end and leaves out the paragraph
//!   break or forced line break that ends it. The parts of a line on two sides of an object the
//!   text wraps around are two lines, and type on a path is one line.
//! - The empty line after a break at the end of the text belongs only to an empty range there, as
//!   the empty paragraph there does. In a story, the end of a frame whose text flows on is not a
//!   line.
//! - `insertionPoints` has one point before each character of the range and one after the last. An
//!   insertion point stays after text that is inserted at it, except text that `duplicate`, `move`
//!   or `app.paste` puts there, which goes after it. Its `characters`, `words`, `lines`,
//!   `paragraphs` and `textRanges` are those of an empty range there.
//! - `textRanges` has one text range for each character.
//! - `index` takes a number; the items have no names, so a string finds nothing.
//! - `removeAll` deletes the text from the start of the first item to the end of the last one, as
//!   one edit; text between two lines of a story that does not fit its frame goes with them. For
//!   `lines`, the break after the last line goes too when the first one follows a break or starts
//!   the text. On `words` it deletes the words alone ([`mod@super::words`]).

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use vectorcraft_doc::{Node, TextKind};
use vectorcraft_js::{Data, HostClass, HostError, MemberInfo};
use vectorcraft_text::{FontDb, LayoutStamp};

use super::super::{
    Answer, Described, Doc, Host, Link, Member, NOT_FOUND, STALE_ITEM, arg, class, function, get, method, named, num, returns, text, typed, with_doc,
};
use super::threads::{self, StorySpan};
use super::{Index, Part, Span, Spans, index_budget, range_ref, resolve, sub, text_of, touched, whole_span};
use crate::{DocState, Document, NodeId};

/// What laying out one byte of text counts toward the data a run passes: laying text out takes
/// longer than copying it.
pub(super) const LAYOUT_CHARGE: u64 = 64;

/// The items of a collection of text, looked up by their number.
pub(super) enum List<'a> {
    Characters,
    Points,
    Spans(&'a Spans),
    Lines(Rc<Lines>),
}

impl List<'_> {
    /// The UTF-16 span of item `k`.
    pub(super) fn span(&self, index: &Index, k: usize) -> Option<(usize, usize)> {
        match self {
            List::Characters => index.char_span(k),
            List::Points => index.chars.get(k).map(|&c| (c, c)),
            List::Spans(spans) => spans.get(k).copied(),
            List::Lines(lines) => Some((lines.spans.get(k)?.0, *lines.ends.get(k)?)),
        }
    }
}

/// The collection `part` of the range `s..e`, as the numbers of its items and the list to look
/// them up in. `lines` gives the lines of the whole text, and is called for `lines` alone.
pub(super) fn items(
    index: &Index,
    part: Part,
    s: usize,
    e: usize,
    lines: impl FnOnce() -> std::result::Result<Rc<Lines>, HostError>,
) -> std::result::Result<(Range<usize>, List<'_>), HostError> {
    Ok(match part {
        Part::Characters | Part::TextRanges => (index.chars_in(s, e), List::Characters),
        Part::InsertionPoints => {
            let c = index.chars_in(s, e);
            (c.start..(c.end + 1).min(index.chars.len()), List::Points)
        }
        Part::Words => (touched(&index.words, s, e), List::Spans(&index.words)),
        Part::Paragraphs => (touched(&index.paras, s, e), List::Spans(&index.paras)),
        Part::Lines => {
            let lines = lines()?;
            (lines.touched(s, e, index.len()), List::Lines(lines))
        }
    })
}

/// Where `add` puts text without a `relativeObject`: the start of the first item with `before`, the
/// end of the last one otherwise, or that end of the range `s..e` when it has no items. Also whether
/// the place is the end of a range.
pub(super) fn edge(index: &Index, items: &Range<usize>, list: &List<'_>, (s, e): (usize, usize), before: bool) -> (usize, bool) {
    let span = |k: usize| list.span(index, k);
    if before {
        (items.clone().next().and_then(span).map_or(s, |(x, _)| x), false)
    } else {
        (items.clone().next_back().and_then(span).map_or(e, |(_, y)| y), true)
    }
}

/// The text `removeAll` deletes from a collection other than words: from the start of the first item
/// to the end of the last one, and for whole lines the break after them. `None` for an empty
/// collection.
pub(super) fn removed(index: &Index, items: &Range<usize>, list: &List<'_>) -> Option<(usize, usize)> {
    let last = items.end.checked_sub(1).filter(|k| *k >= items.start)?;
    let (from, _) = list.span(index, items.start)?;
    let (_, to) = list.span(index, last)?;
    if let List::Lines(lines) = list
        && ends_with_break(&index.text[..index.byte(from, false)])
    {
        return Some((from, lines.spans.get(last)?.1));
    }
    Some((from, to))
}

/// Whether text ends at a paragraph break or a forced line break, or is empty.
fn ends_with_break(before: &str) -> bool {
    before.is_empty() || before.ends_with(['\n', '\u{2028}'])
}

/// The lines of a frame's or a story's text, in UTF-16 units.
pub(super) struct Lines {
    /// The start of each line, and of the text after it: the break that ends the line is before it.
    spans: Vec<(usize, usize)>,
    /// The end of each line without the break that ends it.
    ends: Vec<usize>,
    /// Whether the last line is type on a path, which has no empty line after a break at its end.
    path_last: bool,
}

impl Lines {
    /// The lines of the text of `frames`, which `index` holds one after the other.
    fn new(index: &Index, frames: &[FrameLines]) -> Self {
        let text = index.text.as_str();
        let mut laid = Vec::with_capacity(frames.iter().map(|f| f.lines.len()).sum());
        let mut at = 0;
        for f in frames {
            let stop = at + f.bytes;
            laid.extend(f.lines.iter().enumerate().map(|(i, &(s, e))| {
                // Where the frame's next line starts. The text after its last line does not fit it.
                let next = f.lines.get(i + 1).map(|n| at + n.0);
                (at + s, at + e, next, stop, f.on_path)
            }));
            at = stop;
        }
        let units = |b: usize| index.chars.get(index.bytes.partition_point(|&x| x < b)).copied().unwrap_or(index.len());
        let mut out = Self { spans: Vec::with_capacity(laid.len()), ends: Vec::with_capacity(laid.len()), path_last: false };
        let mut from = 0;
        for (i, &(s, e, next, stop, on_path)) in laid.iter().enumerate() {
            let s = s.clamp(from, text.len().max(from));
            let e = e.clamp(s, text.len().max(s));
            // The line is laid out with a forced line break that ends it, and type on a path with
            // either break. The breaks inside type on a path do not end its line.
            let inner = text.get(s..e).and_then(|line| line.chars().next_back());
            let inner = inner.filter(|c| matches!(c, '\n' | '\u{2028}')).map_or(0, char::len_utf8);
            // The paragraph break after the line, when it is in the same frame.
            let broken = inner == 0 && !on_path && e < stop && text.get(e..).is_some_and(|rest| rest.starts_with('\n'));
            let reach = next.map_or(e + usize::from(broken), |n| n.clamp(s, text.len().max(s)));
            // A line that takes no text is one only at the end of the text, after a break.
            if reach == s && (i + 1 < laid.len() || s < text.len() || !ends_with_break(text)) {
                continue;
            }
            out.spans.push((units(s), units(reach)));
            out.ends.push(units((e - inner).min(reach)));
            out.path_last = on_path;
            from = reach;
        }
        out
    }

    /// The lines that `s..e` touches in text of `len` units. An empty range after the last line is
    /// in that line only when the line ends the text, or is type on a path that reaches the text's
    /// end; otherwise the text there is not laid out.
    fn touched(&self, s: usize, e: usize, len: usize) -> Range<usize> {
        let after_last = s == e && self.spans.last().is_some_and(|&(_, reach)| reach <= s);
        if after_last && (s < len || !(self.path_last || self.ends.last() == Some(&s))) {
            return self.spans.len()..self.spans.len();
        }
        touched(&self.spans, s, e)
    }

    fn table_bytes(&self) -> usize {
        self.spans.capacity() * size_of::<(usize, usize)>() + self.ends.capacity() * size_of::<usize>()
    }
}

/// The lines of one frame as it was laid out, in bytes of its own text.
#[derive(Clone)]
struct FrameLines {
    /// The frame then: an edit of it puts another node in its place.
    node: Weak<Node>,
    lines: Rc<Vec<(usize, usize)>>,
    /// The length of the frame's text.
    bytes: usize,
    on_path: bool,
}

/// The lines of one text as they were last laid out, and what they were laid out from.
struct Kept {
    doc: Weak<Document>,
    ids: Vec<NodeId>,
    stamp: LayoutStamp,
    frames: Vec<FrameLines>,
    lines: Rc<Lines>,
}

impl Kept {
    fn table_bytes(&self) -> usize {
        let frame = |f: &FrameLines| size_of::<FrameLines>() + size_of::<Node>() + f.lines.capacity() * size_of::<(usize, usize)>();
        size_of::<Self>() + self.lines.table_bytes() + self.frames.iter().map(frame).sum::<usize>()
    }
}

/// The lines a run keeps, by document, the first frame of the text and whether the text is a story
/// of two or more frames, with the bytes they hold.
#[derive(Default)]
pub(super) struct LineState {
    kept: HashMap<(u64, u64, bool), Kept>,
    bytes: usize,
}

impl LineState {
    fn take(&mut self, key: (u64, u64, bool)) -> Option<Kept> {
        let kept = self.kept.remove(&key)?;
        self.bytes -= kept.table_bytes();
        Some(kept)
    }

    /// Keeps `kept`; when the lines would then hold more than [`index_budget`], the others go.
    /// `kept` stays even when it alone holds more, so that a loop over its lines lays it out once.
    fn keep(&mut self, key: (u64, u64, bool), kept: Kept) {
        self.take(key);
        self.bytes += kept.table_bytes();
        if self.bytes > index_budget() {
            self.kept.clear();
            self.bytes = kept.table_bytes();
        }
        self.kept.insert(key, kept);
    }
}

/// Lays out the text frame `id`. The run is charged for it by the length of the text.
fn lay_out(h: &Host, st: &DocState, id: NodeId, node: &Arc<Node>) -> std::result::Result<FrameLines, HostError> {
    let t = text_of(st, id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
    let bytes = t.runs.iter().map(|r| r.text.len()).sum();
    h.charge_call(LAYOUT_CHARGE * (bytes as u64 + 16))?;
    let layout = vectorcraft_text::layout(FontDb::global(), t);
    Ok(FrameLines {
        node: Arc::downgrade(node),
        lines: Rc::new(layout.lines.iter().map(|l| (l.start, l.end)).collect()),
        bytes,
        on_path: matches!(t.kind, TextKind::OnPath { .. }),
    })
}

/// The lines of the text of `ids`, the frames of one text in order, whose index is `index`. While
/// they are kept, a frame is laid out again only after it, the fonts, the hyphenation exceptions or
/// the Language packs changed. A frame's own lines and its story's are kept apart.
fn lines_of(h: &Host, doc: Doc, ids: &[NodeId], index: &Index) -> std::result::Result<Rc<Lines>, HostError> {
    let Some(first) = ids.first() else { return Err(HostError::Error(STALE_ITEM.into())) };
    with_doc(h, doc, |_, st| {
        let _fonts = FontDb::global().lend_document_composite_fonts(&st.doc.composite_fonts);
        let stamp = LayoutStamp::now();
        let key = (st.uid, first.0, ids.len() > 1);
        let mut state = h.dom.text.lines.borrow_mut();
        // Lines laid out in other fonts, or with other hyphenation exceptions, are given up.
        if state.kept.get(&key).is_some_and(|k| k.stamp != stamp) {
            state.take(key);
        }
        if let Some(k) = state.kept.get(&key)
            && std::ptr::eq(k.doc.as_ptr(), Arc::as_ptr(&st.doc))
            && k.ids == ids
        {
            return Ok(k.lines.clone());
        }
        let nodes: Vec<&Arc<Node>> = ids.iter().filter_map(|id| st.doc.node_arc(*id)).collect();
        if nodes.len() != ids.len() {
            return Err(HostError::Error(STALE_ITEM.into()));
        }
        let mut known: HashMap<*const Node, FrameLines> = HashMap::new();
        let mut lines = None;
        if let Some(k) = state.take(key) {
            let same = k.frames.iter().map(|f| f.node.as_ptr()).eq(nodes.iter().map(|n| Arc::as_ptr(n)));
            lines = same.then_some(k.lines);
            known = k.frames.into_iter().map(|f| (f.node.as_ptr(), f)).collect();
        }
        let mut frames = Vec::with_capacity(ids.len());
        for (id, node) in ids.iter().zip(nodes) {
            frames.push(match known.get(&Arc::as_ptr(node)) {
                Some(f) => f.clone(),
                None => lay_out(h, st, *id, node)?,
            });
        }
        let lines = match lines {
            Some(lines) => lines,
            None => {
                h.charge_call(frames.iter().map(|f| f.lines.len() as u64 + 1).sum())?;
                Rc::new(Lines::new(index, &frames))
            }
        };
        state.keep(key, Kept { doc: Arc::downgrade(&st.doc), ids: ids.to_vec(), stamp, frames, lines: lines.clone() });
        Ok(lines)
    })
}

/// The text of the lines that `r`, a frame's `Lines` collection, holds, from the start of the first
/// to the end of the last, with `breaks` past the break that ends the last. `None` when it holds
/// none.
pub(super) fn whole_lines(h: &Host, r: Span, breaks: bool) -> std::result::Result<Option<Span>, HostError> {
    let (index, s, e, stamp) = resolve(h, r)?;
    let lines = frame_lines(h, r, &index)?;
    let items = lines.touched(s, e, index.len());
    let Some(last) = items.end.checked_sub(1).filter(|k| *k >= items.start) else { return Ok(None) };
    let end = if breaks { lines.spans.get(last).map(|&(_, reach)| reach) } else { lines.ends.get(last).copied() };
    let ends = lines.spans.get(items.start).zip(end);
    Ok(ends.map(|(&(start, _), end)| Span { item: r.item, start, end, stamp }))
}

/// The lines of the text of the frame of `r`.
pub(super) fn frame_lines(h: &Host, r: Span, index: &Index) -> std::result::Result<Rc<Lines>, HostError> {
    lines_of(h, r.item.doc, &[r.item.id], index)
}

/// The lines of the story of `r`, from its first frame to its last.
pub(super) fn story_lines(h: &Host, r: StorySpan, index: &Index) -> std::result::Result<Rc<Lines>, HostError> {
    let ids = with_doc(h, r.story.doc, |_, st| threads::charged_frames(h, st, r.story.id))?;
    lines_of(h, r.story.doc, &ids, index)
}

/// `index(itemKey)`: the item `at` gives for a number. The items have no names.
pub(super) fn by_key(h: &Host, a: &[Data], at: Member) -> Answer {
    match arg(a, 1) {
        Data::Number(_) => match at(h, a)? {
            Data::Undefined => Err(HostError::Error(NOT_FOUND.into())),
            d => Ok(d),
        },
        Data::String(_) => {
            // The collection's own checks come first.
            at(h, &[arg(a, 0).clone(), num(0.0)])?;
            Err(HostError::Error(NOT_FOUND.into()))
        }
        _ => Err(HostError::Type("give an index".into())),
    }
}

// ---- the lists of a frame and of a range ----

fn lines(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "Lines")
}

fn insertion_points(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "InsertionPoints")
}

fn text_ranges(h: &Host, a: &[Data]) -> Answer {
    sub(h, a, "TextRanges")
}

/// `lines`, `insertionPoints` and `textRanges` of `TextFrame` and `TextRange`.
pub(super) fn members(l: &Link) -> Vec<Described> {
    named(vec![
        ("lines", get(l, lines), collection("Lines")),
        ("insertionPoints", get(l, insertion_points), collection("InsertionPoints")),
        ("textRanges", get(l, text_ranges), collection("TextRanges")),
    ])
}

fn collection(t: &str) -> MemberInfo {
    MemberInfo { collection: true, ..typed(t) }
}

// ---- InsertionPoint ----

/// The empty range at the insertion point `this`, after text inserted at it.
pub(super) fn this_point(h: &Host, a: &[Data]) -> std::result::Result<Span, HostError> {
    let r = super::span_of(h, arg(a, 0), &["InsertionPoint"])?;
    let (_, _, at, stamp) = super::resolve(h, r)?;
    Ok(Span { item: r.item, start: at, end: at, stamp })
}

fn point_list(h: &Host, a: &[Data], class: &str) -> Answer {
    let p = this_point(h, a)?;
    Ok(range_ref(h, p.item, p.start, p.end, p.stamp, class))
}

fn point_characters(h: &Host, a: &[Data]) -> Answer {
    point_list(h, a, "Characters")
}

fn point_words(h: &Host, a: &[Data]) -> Answer {
    point_list(h, a, "Words")
}

fn point_paragraphs(h: &Host, a: &[Data]) -> Answer {
    point_list(h, a, "Paragraphs")
}

fn point_lines(h: &Host, a: &[Data]) -> Answer {
    point_list(h, a, "Lines")
}

fn point_text_ranges(h: &Host, a: &[Data]) -> Answer {
    point_list(h, a, "TextRanges")
}

/// `InsertionPoint.parent`: the text of the point's frame.
fn point_parent(h: &Host, a: &[Data]) -> Answer {
    let p = this_point(h, a)?;
    let (_, r) = whole_span(h, p.item)?;
    Ok(range_ref(h, r.item, r.start, r.end, r.stamp, "TextRange"))
}

fn point_story(h: &Host, a: &[Data]) -> Answer {
    Ok(threads::story_ref(h, this_point(h, a)?.item))
}

fn point_typename(h: &Host, a: &[Data]) -> Answer {
    this_point(h, a)?;
    Ok(text("InsertionPoint"))
}

// ---- the lists of a story of two or more frames ----

fn story_lines_list(h: &Host, a: &[Data]) -> Answer {
    threads::story_whole(h, a, "Lines", "StoryLines")
}

fn story_insertion_points(h: &Host, a: &[Data]) -> Answer {
    threads::story_whole(h, a, "InsertionPoints", "StoryInsertionPoints")
}

fn story_text_ranges(h: &Host, a: &[Data]) -> Answer {
    threads::story_whole(h, a, "TextRanges", "StoryTextRanges")
}

/// `lines`, `insertionPoints` and `textRanges` of `Story`.
pub(super) fn story_members(l: &Link) -> Vec<Described> {
    named(vec![
        ("lines", get(l, story_lines_list), collection("*")),
        ("insertionPoints", get(l, story_insertion_points), collection("*")),
        ("textRanges", get(l, story_text_ranges), collection("*")),
    ])
}

fn span_lines(h: &Host, a: &[Data]) -> Answer {
    threads::span_part(h, a, "StoryLines")
}

fn span_insertion_points(h: &Host, a: &[Data]) -> Answer {
    threads::span_part(h, a, "StoryInsertionPoints")
}

fn span_text_ranges(h: &Host, a: &[Data]) -> Answer {
    threads::span_part(h, a, "StoryTextRanges")
}

/// `lines`, `insertionPoints` and `textRanges` of the range of a story of two or more frames.
pub(super) fn span_members(l: &Link) -> Vec<Described> {
    named(vec![
        ("lines", get(l, span_lines), collection("StoryLines")),
        ("insertionPoints", get(l, span_insertion_points), collection("StoryInsertionPoints")),
        ("textRanges", get(l, span_text_ranges), collection("StoryTextRanges")),
    ])
}

/// The empty range at the insertion point `this` of a story, after text inserted at it.
pub(super) fn this_story_point(h: &Host, a: &[Data]) -> std::result::Result<(StorySpan, usize), HostError> {
    let r = threads::span_of(h, arg(a, 0), &["StoryInsertionPoint"])?;
    let (index, _, at, stamp) = threads::resolve(h, r)?;
    Ok((StorySpan { start: at, end: at, stamp, ..r }, index.len()))
}

fn story_point_list(h: &Host, a: &[Data], class: &str) -> Answer {
    let (p, _) = this_story_point(h, a)?;
    Ok(threads::span_ref(h, p.story, p.start, p.end, p.stamp, class))
}

fn story_point_characters(h: &Host, a: &[Data]) -> Answer {
    story_point_list(h, a, "StoryCharacters")
}

fn story_point_words(h: &Host, a: &[Data]) -> Answer {
    story_point_list(h, a, "StoryWords")
}

fn story_point_paragraphs(h: &Host, a: &[Data]) -> Answer {
    story_point_list(h, a, "StoryParagraphs")
}

fn story_point_lines(h: &Host, a: &[Data]) -> Answer {
    story_point_list(h, a, "StoryLines")
}

fn story_point_text_ranges(h: &Host, a: &[Data]) -> Answer {
    story_point_list(h, a, "StoryTextRanges")
}

/// `InsertionPoint.parent` in a story: the story's whole text.
fn story_point_parent(h: &Host, a: &[Data]) -> Answer {
    let (p, len) = this_story_point(h, a)?;
    Ok(threads::span_ref(h, p.story, 0, len, p.stamp, "StoryRange"))
}

fn story_point_story(h: &Host, a: &[Data]) -> Answer {
    Ok(threads::story_ref(h, this_story_point(h, a)?.0.story))
}

fn story_point_typename(h: &Host, a: &[Data]) -> Answer {
    this_story_point(h, a)?;
    Ok(text("InsertionPoint"))
}

// ---- classes ----

/// The classes of the lists and of an insertion point, of a frame's text and of a story's.
pub(super) fn classes(l: &Link) -> Vec<HostClass> {
    let list = |name: &'static str, parent: &str, item: &str, [typename, length, up, index, at]: [Member; 5], remove_all: Option<Member>| {
        let mut members = named(vec![
            ("typename", get(l, typename), typed("string")),
            ("length", get(l, length), typed("number")),
            ("parent", get(l, up), typed(parent)),
            ("index", method(l, index), returns(item, &[("itemKey", "*")])),
        ]);
        members.extend(remove_all.map(|f| ("removeAll".to_string(), method(l, f), returns("undefined", &[]))));
        class(name, None, members, Some(function(l, at)))
    };
    let frame: [Member; 5] = [super::part_typename, super::part_length, super::part_parent, super::part_index, super::part_at];
    let story: [Member; 5] = [threads::part_typename, threads::part_length, threads::part_parent, threads::part_index, threads::part_at];
    let point = named(vec![
        ("typename", get(l, point_typename), typed("string")),
        ("parent", get(l, point_parent), typed("TextRange")),
        ("story", get(l, point_story), typed("Story")),
        ("characters", get(l, point_characters), collection("Characters")),
        ("words", get(l, point_words), collection("Words")),
        ("paragraphs", get(l, point_paragraphs), collection("Paragraphs")),
        ("lines", get(l, point_lines), collection("Lines")),
        ("textRanges", get(l, point_text_ranges), collection("TextRanges")),
    ]);
    let story_point = named(vec![
        ("typename", get(l, story_point_typename), typed("string")),
        ("parent", get(l, story_point_parent), typed("StoryRange")),
        ("story", get(l, story_point_story), typed("Story")),
        ("characters", get(l, story_point_characters), collection("StoryCharacters")),
        ("words", get(l, story_point_words), collection("StoryWords")),
        ("paragraphs", get(l, story_point_paragraphs), collection("StoryParagraphs")),
        ("lines", get(l, story_point_lines), collection("StoryLines")),
        ("textRanges", get(l, story_point_text_ranges), collection("StoryTextRanges")),
    ]);
    vec![
        list("Lines", "TextRange", "TextRange", frame, Some(super::part_remove_all)),
        list("InsertionPoints", "TextRange", "InsertionPoint", frame, None),
        list("TextRanges", "TextRange", "TextRange", frame, Some(super::part_remove_all)),
        class("InsertionPoint", None, point, None),
        list("StoryLines", "StoryRange", "StoryRange", story, Some(threads::part_remove_all)),
        list("StoryInsertionPoints", "StoryRange", "StoryInsertionPoint", story, None),
        list("StoryTextRanges", "StoryRange", "StoryRange", story, Some(threads::part_remove_all)),
        class("StoryInsertionPoint", None, story_point, None),
    ]
}
