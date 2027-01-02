//! Type → Threaded Text: one story flowing through frames in order: area type and type on a path,
//! in any mix. Illustrator links type objects of any shape, as long as their text is in an area or
//! along a path, not at a point (<https://helpx.adobe.com/illustrator/using/manage-text-area.html>).
//!
//! Frames are ordinary text objects holding their slice of the story; the document lists the
//! thread order. After every edit, threads whose frames changed are re-flowed ([`reflow`]).

use std::borrow::Cow;

use serde_json::{Value, json};
use vectorcraft_doc::text::{ListCounts, MAX_LIST_START, ParaList, TypeChanges, TypeStyles};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, ParaStyle, PolytonicEnds, TextKind, TextObject, TextRun, TypeFragment};
pub(super) use vectorcraft_text::thread::holds_frame_state;

use super::edit::selected_roots;
use super::typecmd::refresh_bounds;
use super::{CommandSpec, EngineError, Result, Session, bad, checked_id, cmd, finite_numbers, has_doc, has_multi, has_selection, ok, switch_or};
use crate::session::has_text_where;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "text.thread.create",
            "Create",
            ["Type", "Threaded Text"],
            None,
            "{} thread the selected area type and type on a path (and closed paths, which become area frames) in stacking order; a frame with Dynamic Text has it turned off and keeps the sizes it was drawn at → {ids, dynamicTextOff?: [id…] (the frames it was turned off on; left out when none)}",
            has_threadable_selection,
            create
        ),
        cmd!(
            "text.thread.add",
            "Thread Text",
            [],
            None,
            "{from, to?, rect?: [x, y, width, height], at?: [x, y], before?} thread area type or type on a path `from` (a click on its out port) into one more frame, put after it in its thread, or before it with `before: true` (a click on its in port: the story starts there and flows on into `from`): closed path, area type or type on a path `to`, a new rectangle `rect`, or a new frame of `from`'s kind, shape and size with its top-left at `at` (give one of the three); a frame with Dynamic Text has it turned off and keeps the sizes it was drawn at → {id, dynamicTextOff?: [id…] (the frames it was turned off on; left out when none)}; the two frames are selected",
            has_doc,
            add
        ),
        cmd!(
            "text.thread.releaseSelection",
            "Release Selection",
            ["Type", "Threaded Text"],
            None,
            "{} take the selected frames out of their threads (the story re-flows through the rest)",
            has_thread_selection,
            release
        ),
        cmd!(
            "text.thread.remove",
            "Remove Threading",
            ["Type", "Threaded Text"],
            None,
            "{} break the selected frames' threads; each frame keeps the text it shows, with its indents, bullets and numbers",
            has_thread_selection,
            remove
        ),
        cmd!(
            "text.thread.break",
            "Break Thread",
            [],
            None,
            "{id, port: \"in\"|\"out\"} break the thread of area type or type on a path `id` before it (its in port) or after it (its out port), as a double-click on that port does: the story flows into the frames before the break, and the frames after it are left empty (still threaded with each other when two or more)",
            has_doc,
            break_thread
        ),
        cmd!(
            "text.thread.setNeighbor",
            "Thread Text",
            [],
            None,
            "{id, side: \"next\"|\"previous\", neighbor: id|null} link area type or type on a path `id` to the frame that follows it (`next`) or comes before it (`previous`) in its story, or with null break that one link, as a script's `nextFrame` and `previousFrame` assignments do. Linking joins two stories: `id` must be the last frame of its story for `next` (the first for `previous`) and `neighbor` the first (the last) of another one, and the second story's text flows on after the first's. Breaking a link makes each side of it a story of its own: no text moves across the break, and the frames after it flow their own text again from their first frame, which now starts a paragraph and keeps its indents, bullets and numbers. An error, with nothing changed, for point type or other art, a frame linked to itself, a link that would make a loop or go to a frame inside a story, and a frame of either story that is hidden or locked; a link that is already there, or a break where there is no link, changes nothing and records no undo step; the selection is kept → {changed: bool, threads: [[id…]] (the stories of the frames involved, after the change, a one-frame story as [id])}",
            has_doc,
            set_neighbor
        ),
        cmd!(query "text.thread.info", "Threads", [], None, "{} → [[id…]] every thread in order", has_doc, |s, _| {
            Ok(json!(s.doc()?.doc.text_threads.iter().map(|t| t.iter().map(|i| i.0).collect::<Vec<_>>()).collect::<Vec<_>>()))
        }),
    ]
}

fn has_thread_selection(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let selected: Ids = st.selection.objects.iter().copied().collect();
    if st.doc.text_threads.iter().flatten().any(|id| selected.contains(id)) { Ok(()) } else { Err("no threaded text selected".into()) }
}

/// The text object `id` when it can be a frame of a thread: area type or type on a path.
pub(crate) fn text_of(d: &Document, id: NodeId) -> Option<&TextObject> {
    match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) if !matches!(t.kind, TextKind::Point) => Some(t),
        _ => None,
    }
}

/// Whether the object `id` can be a frame of a thread.
pub(crate) fn is_frame(d: &Document, id: NodeId) -> bool {
    text_of(d, id).is_some()
}

#[cfg(test)]
thread_local! {
    /// Tests: how many threads' stories [`reflow`] copied on this thread.
    static COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many frames [`leave_threads`] passed to [`continued_marks`] on this thread.
    static MARK_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many lookups and insertions [`Ids`] made on this thread.
    static ID_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many nodes [`restart_unthreaded_counts`] looked at on this thread.
    static COUNT_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many nodes [`walk_changed`] indexed by id on this thread.
    static COUNT_INDEXED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many times [`walk_changed`] looked at a node its look-ahead passed over on this thread.
    static COUNT_PASSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn copied_stories() -> usize {
    COPIED.with(std::cell::Cell::get)
}

/// A set of node ids, for the threaded-text commands to test whether a frame is selected, already
/// listed or in a thread in the same time however many ids the set holds.
#[derive(Clone, Default)]
struct Ids(std::collections::HashSet<NodeId>);

impl Ids {
    fn contains(&self, id: &NodeId) -> bool {
        #[cfg(test)]
        ID_LOOKS.with(|c| c.set(c.get() + 1));
        self.0.contains(id)
    }

    /// Add `id` to the set; whether it was not in it already.
    fn insert(&mut self, id: NodeId) -> bool {
        #[cfg(test)]
        ID_LOOKS.with(|c| c.set(c.get() + 1));
        self.0.insert(id)
    }
}

impl FromIterator<NodeId> for Ids {
    fn from_iter<I: IntoIterator<Item = NodeId>>(ids: I) -> Self {
        Self(ids.into_iter().collect())
    }
}

/// [`vectorcraft_text::thread::continued`] for the frames of a thread that [`leave_threads`] marks.
fn continued_marks(frames: &[&TextObject]) -> Vec<bool> {
    #[cfg(test)]
    MARK_VISITS.with(|c| c.set(c.get() + frames.len()));
    vectorcraft_text::thread::continued(frames)
}

/// Is a node of `thread` in `doc` not the same node as in `before` (changed, added or removed)?
/// [`reflow`] flows such a thread again.
pub(crate) fn frames_changed(before: &Document, doc: &Document, thread: &[NodeId]) -> bool {
    thread.iter().any(|id| match (before.node(*id), doc.node(*id)) {
        (Some(a), Some(b)) => !std::ptr::eq(a, b),
        (None, None) => false,
        _ => true,
    })
}

/// The frame `id` of `before` when `doc` no longer has it: [`reflow`] gives its text to the frames
/// that stay. A frame converted to point type keeps the text it holds and leaves the thread.
pub(crate) fn deleted_frame<'a>(before: &'a Document, doc: &Document, id: NodeId) -> Option<&'a TextObject> {
    let still_type = matches!(doc.node(id).map(|n| &n.kind), Some(NodeKind::Text(_)));
    text_of(before, id).filter(|_| !still_type)
}

/// The type that thread frame `id` gives its story in [`reflow`]: what it holds in `doc`, or what it
/// held in `before` when it was deleted since.
pub(crate) fn story_part<'a>(before: &'a Document, doc: &'a Document, id: NodeId) -> Option<&'a TextObject> {
    text_of(doc, id).or_else(|| deleted_frame(before, doc, id))
}

/// Re-flow every thread with a frame that changed between `before` and `doc` (structural sharing
/// makes "changed" a pointer comparison). Deleted frames' text flows into the remaining ones; a
/// frame that is now point type leaves its thread with the text it holds, and the other frames keep the
/// numbers and the indents they show ([`StoryEnd::pass`]). The frames of a story that had no text and
/// gets none keep their own character styles ([`own_empty_runs`]).
pub(crate) fn reflow(before: &Document, doc: &mut Document) {
    // A frame is in one thread, once: a file that lists it again (in its thread or another) would
    // copy its text into the story each time, and write the grown story back for the next thread
    // to copy again. Only its first place counts.
    let mut seen = std::collections::HashSet::new();
    // A thread that lost a frame that way is flowed again: its frames' layout was made for the
    // thread as listed (a frame left alone must lose its threaded continuation).
    let threads: Vec<(Vec<NodeId>, bool)> = std::mem::take(&mut doc.text_threads)
        .into_iter()
        .map(|t| {
            let listed = t.len();
            let t: Vec<NodeId> = t.into_iter().filter(|id| seen.insert(*id)).collect();
            let lost = t.len() != listed;
            (t, lost)
        })
        .collect();
    // The thread of `before` that each frame was in, listed when a story with no text needs it.
    let old_threads = std::cell::LazyCell::new(|| {
        let threads = before.text_threads.iter().enumerate();
        threads.flat_map(|(i, thread)| thread.iter().map(move |id| (*id, i))).collect::<std::collections::HashMap<NodeId, usize>>()
    });
    let mut kept = vec![];
    for (thread, lost) in threads {
        let changed = lost || frames_changed(before, doc, &thread);
        // When no frame changed, the thread keeps its area-type frames and their text is not copied.
        if !changed {
            let live: Vec<NodeId> = thread.into_iter().filter(|id| text_of(doc, *id).is_some()).collect();
            if live.len() >= 2 {
                kept.push(live);
            }
            continue;
        }
        #[cfg(test)]
        COPIED.with(|c| c.set(c.get() + 1));
        // Type on a path in a thread is not Dynamic Text: its frames keep the sizes it draws them
        // at, before the story is taken from them.
        if thread.iter().filter(|id| text_of(doc, **id).is_some()).count() >= 2 {
            dynamic_text_off(doc, &thread);
        }
        // The sources of the story: live frames, plus frames deleted by this edit.
        let mut sources: Vec<TextObject> = vec![];
        let mut source_ids = vec![];
        let mut restyled = vec![];
        let mut live = vec![];
        // For each source, whether a frame that is point type now came right before it.
        let mut cuts = vec![];
        let mut cut = false;
        for id in &thread {
            if let Some(t) = text_of(doc, *id) {
                restyled.push(Restyled::since(before, *id, t));
                sources.push(story_source(t));
                cuts.push(std::mem::take(&mut cut));
                source_ids.push(*id);
                live.push(*id);
            } else if let Some(old) = deleted_frame(before, doc, *id) {
                restyled.push(Restyled::default());
                sources.push(story_source(old));
                cuts.push(std::mem::take(&mut cut));
                source_ids.push(*id);
            } else {
                cut |= text_of(before, *id).is_some();
            }
        }
        if live.is_empty() {
            continue;
        }
        // A frame that is point type now took its text with it: the frames after it keep their look.
        if cuts.contains(&true) {
            keep_sources_look(doc, &source_ids, &mut sources, &restyled, &cuts);
        }
        let source_refs: Vec<&TextObject> = sources.iter().collect();
        let (later_wins, earlier_wins): (Vec<bool>, Vec<bool>) = restyled.iter().map(|r| (r.first, r.last)).unzip();
        let paras = vectorcraft_text::thread::story_paras_restyled(&source_refs, &later_wins, &earlier_wins);
        let styles = TypeStyles::of(doc);
        let mut story =
            if styles.holds_chars() { story_runs(&sources, &paras, styles) } else { sources.iter().flat_map(|t| t.runs.iter().cloned()).collect() };
        let own = own_empty_runs(before, &old_threads, &source_ids, &live, &story);
        vectorcraft_text::edit::normalize(&mut story);
        if live.len() >= 2 {
            // Threaded frames keep their size: Auto Size is off for them (as in Illustrator).
            auto_size_off(doc, &live);
            for id in &live {
                // Nor the lines a file laid one of them out in: the story is composed.
                if text_of(doc, *id).is_some_and(|t| t.source_lines.is_some())
                    && let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind)
                {
                    t.source_lines = None;
                    refresh_bounds(t);
                }
            }
        }
        let optical = if live.len() >= 2 { optical_margin(before, doc, &live) } else { None };
        let vertical = if live.len() >= 2 { thread_setting(before, doc, &live, |t| t.vertical) } else { None };
        // The story is measured in each frame with the settings the frame takes.
        let frames: Vec<TextObject> = live
            .iter()
            .filter_map(|id| text_of(doc, *id).cloned())
            .map(|mut t| {
                t.optical_margin = optical.unwrap_or(t.optical_margin);
                t.vertical = vertical.unwrap_or(t.vertical);
                t
            })
            .collect();
        let refs: Vec<&TextObject> = frames.iter().collect();
        let fragment = TypeFragment { runs: story, paras, ruby: vectorcraft_text::thread::story_ruby(&source_refs) };
        // The type a frame gets from another keeps its patterns and placed gradients where they are on the page.
        let spaces: Vec<_> = frames.iter().map(|t| t.xf).collect();
        for (id, (part, lead)) in live.iter().zip(with_own_runs(fitted_slices(&refs, &fragment, &[], (&source_refs, &spaces)), own)) {
            if let Some(t) = text_of(doc, *id)
                && let Some(next) = fitted_frame(t, part, lead, optical.unwrap_or(t.optical_margin), vertical.unwrap_or(t.vertical))
                && let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind)
            {
                **t = next;
            }
        }
        if live.len() >= 2 {
            kept.push(live);
        }
    }
    doc.text_threads = kept;
}

/// The frame `t` as [`reflow`] takes its text: with no text it has one run, in its first style. A frame without runs
/// has no style to give the story and stays without.
fn story_source(t: &TextObject) -> TextObject {
    let mut t = t.clone();
    if !t.runs.is_empty() && t.runs.iter().all(|run| run.text.is_empty()) {
        vectorcraft_text::edit::normalize(&mut t.runs);
    }
    t
}

/// One run for each of `frames`, in its first style, when none of them holds text; else nothing.
pub(super) fn empty_runs(frames: &[&TextObject]) -> Vec<TextRun> {
    let run = |t: &&TextObject| t.runs.first().filter(|_| t.runs.iter().all(|run| run.text.is_empty())).cloned();
    frames.iter().map(run).collect::<Option<Vec<_>>>().unwrap_or_default()
}

/// The run that each of the `live` frames keeps when [`reflow`] flows a story with no text, whose runs are `story`,
/// one for each frame of `sources`. The story gives every frame its first style, which would undo an edit that left
/// frames in different styles as they were. Nothing when an edit emptied the story or linked its frames, and when the
/// frames had one style in `before`: then they share the first frame's. `old_threads` has the thread of `before` that
/// each frame was in.
fn own_empty_runs(
    before: &Document,
    old_threads: &impl std::ops::Deref<Target = std::collections::HashMap<NodeId, usize>>,
    sources: &[NodeId],
    live: &[NodeId],
    story: &[TextRun],
) -> Vec<TextRun> {
    if story.len() != sources.len() || story.iter().any(|run| !run.text.is_empty()) {
        return vec![];
    }
    let old: Option<Vec<&TextObject>> = sources.iter().map(|id| text_of(before, *id)).collect();
    let old = empty_runs(&old.unwrap_or_default());
    if old.windows(2).all(|pair| pair[0] == pair[1]) {
        return vec![];
    }
    let mut was_in = sources.iter().map(|id| old_threads.get(id));
    let first = was_in.next().flatten();
    if first.is_none() || was_in.any(|thread| thread != first) {
        return vec![];
    }
    let live: std::collections::HashSet<&NodeId> = live.iter().collect();
    sources.iter().zip(story).filter(|(id, _)| live.contains(id)).map(|(_, run)| run.clone()).collect()
}

/// The slices of a story with no text, each with its frame's run of `own` ([`own_empty_runs`], [`empty_runs`]). With
/// no `own`, the slices as they are.
pub(super) fn with_own_runs(
    slices: impl Iterator<Item = (vectorcraft_text::thread::Slice, Option<char>)>,
    own: Vec<TextRun>,
) -> impl Iterator<Item = (vectorcraft_text::thread::Slice, Option<char>)> {
    let mut own = own.into_iter();
    slices.map(move |(mut part, lead)| {
        if let Some(run) = own.next() {
            part.runs = vec![run];
        }
        (part, lead)
    })
}

/// The runs of the story of `frames`, whose paragraphs have the attributes `paras`. A paragraph that
/// two frames share is in one style, so the characters of a frame that had it in another take the
/// character attributes of the one it gets (`styles`: the document's type styles).
fn story_runs(frames: &[TextObject], paras: &[ParaStyle], styles: TypeStyles) -> Vec<TextRun> {
    let mut changes = TypeChanges::new(styles.clone(), styles);
    let (mut story, mut first) = (vec![], 0);
    for t in frames {
        story.extend(runs_in_paras(t, paras.get(first..).unwrap_or_default(), &mut changes));
        first += t.paragraph_count() - 1;
    }
    story
}

/// The runs of the frame `t` when its paragraphs take the attributes `paras`: the characters of a paragraph that goes
/// to another style take the character attributes of that style. `changes` has the document's type styles.
fn runs_in_paras(t: &TextObject, paras: &[ParaStyle], changes: &mut TypeChanges) -> Vec<TextRun> {
    let mut runs = t.runs.clone();
    let names = |i: usize| (t.para_at(i).style_name.as_deref(), paras.get(i).and_then(|p| p.style_name.as_deref()));
    vectorcraft_text::edit::restyle_paragraphs(
        &mut runs,
        0,
        usize::MAX,
        names,
        |_, &(from, to), st| {
            if from == to { None } else { changes.follow(from, to, st) }
        },
    );
    runs
}

/// Gives the paragraphs of the frame `t` the attributes `paras`, and its characters what the styles of these give them
/// ([`runs_in_paras`]).
fn take_paras(t: &mut TextObject, paras: Vec<ParaStyle>, changes: &mut TypeChanges) {
    if changes.holds_chars() {
        t.runs = runs_in_paras(t, &paras, changes);
    }
    t.set_paragraph_styles(paras);
}

/// The parts that other frames of a thread hold of the first or the last paragraph of the frames in
/// `ends` (by frame, whether its first and its last paragraph count): each such frame, with whether
/// the part is its first paragraph (else its last).
pub(super) fn paragraphs_shared(d: &Document, ends: &std::collections::HashMap<NodeId, (bool, bool)>) -> Vec<(NodeId, bool)> {
    // `beside`: the frames beside one of `ends` and their paragraph counts, up to the frame the
    // paragraph starts or ends in, or to another of `ends`, whose own neighbors come after it.
    fn walk(beside: impl Iterator<Item = (NodeId, usize)>, ends: &std::collections::HashMap<NodeId, (bool, bool)>) -> Vec<NodeId> {
        let mut ids = vec![];
        for (id, paragraphs) in beside.take_while(|(id, _)| !ends.contains_key(id)) {
            ids.push(id);
            if paragraphs > 1 {
                break;
            }
        }
        ids
    }

    let mut parts = vec![];
    for thread in &d.text_threads {
        let frames: Vec<(NodeId, usize)> = thread.iter().filter_map(|id| Some((*id, text_of(d, *id)?.paragraph_count()))).collect();
        for (i, (id, _)) in frames.iter().enumerate() {
            let Some(&(first, last)) = ends.get(id) else { continue };
            if first {
                parts.extend(walk(frames.iter().copied().take(i).rev(), ends).into_iter().map(|id| (id, false)));
            }
            if last {
                parts.extend(walk(frames.iter().copied().skip(i + 1), ends).into_iter().map(|id| (id, true)));
            }
        }
    }
    parts
}

/// Distribute a story with the target frames' layout settings. `source` holds the neighboring frames
/// of a longer story that `fragment` is the text of; it is empty when `fragment` is a whole story.
/// The patterns and placed gradients of the frames `held`, whose text `fragment` is, stay where they
/// are ([`vectorcraft_text::thread::place_paints`]) in frames placed by `spaces`.
pub(super) fn fitted_slices(
    frames: &[&TextObject],
    fragment: &TypeFragment,
    source: &[&TextObject],
    (held, spaces): (&[&TextObject], &[craft_geom::Affine]),
) -> impl Iterator<Item = (vectorcraft_text::thread::Slice, Option<char>)> + use<> {
    let first = source.first();
    let place = vectorcraft_text::thread::StoryPlace::of(source);
    let counts = first.map(|t| t.list_counts()).unwrap_or_default();
    let db = vectorcraft_text::FontDb::global();
    let mut parts = match vectorcraft_text::thread::runs_to_fit(&fragment.runs, held) {
        Cow::Borrowed(_) => vectorcraft_text::thread::distribute_fragment(db, frames, fragment, place, counts),
        Cow::Owned(runs) => {
            let fitted = TypeFragment { runs, paras: fragment.paras.clone(), ruby: fragment.ruby.clone() };
            vectorcraft_text::thread::distribute_fragment(db, frames, &fitted, place, counts)
        }
    };
    vectorcraft_text::thread::place_paints(&mut parts, &fragment.runs, held, spaces.iter().copied());
    let texts: Vec<String> = parts.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    let leads = first_para_leads(&texts, &parts.iter().map(|p| p.continues).collect::<Vec<_>>(), first.and_then(|t| t.first_para_lead));
    parts.into_iter().zip(leads)
}

/// Build a replacement only when the fitted slice or its layout settings changed.
pub(super) fn fitted_frame(
    t: &TextObject,
    part: vectorcraft_text::thread::Slice,
    lead: Option<char>,
    optical: bool,
    vertical: bool,
) -> Option<TextObject> {
    let mut next = t.clone();
    next.runs = part.runs;
    next.ruby = part.ruby;
    next.set_paragraph_styles(part.paras);
    if next.runs == t.runs
        && next.ruby == t.ruby
        && next.para == t.para
        && next.paras == t.paras
        && optical == t.optical_margin
        && vertical == t.vertical
        && part.list_count == t.list_count
        && part.list_level_counts == t.list_level_counts
        && part.continues == t.first_para_continues
        && lead == t.first_para_lead
        && part.polytonic_ends == t.polytonic_ends
    {
        return None;
    }
    next.optical_margin = optical;
    next.vertical = vertical;
    next.list_count = part.list_count;
    next.list_level_counts = part.list_level_counts;
    next.first_para_continues = part.continues;
    next.first_para_lead = lead;
    next.polytonic_ends = part.polytonic_ends;
    refresh_bounds(&mut next);
    Some(next)
}

/// Type that is not a frame of a thread is a story of its own: its first paragraph starts in it, its
/// numbered list paragraphs count from 1, and only its own text can make a paragraph polytonic Greek.
/// Each such type object that holds the state of a frame ([`holds_frame_state`]: a copy of a frame, a
/// frame taken out of its thread or moved off an editing layer, a frame converted to point type, which
/// [`reflow`] takes out of its thread) loses it and is laid out again. One that was a frame of a thread in
/// `before` keeps the look it has there ([`part_from_thread`]). The art of a symbol, pattern tile
/// or opacity mask made of a thread keeps it, also on the layer where it is edited
/// ([`frames_of_edited_art`]).
///
/// Runs after [`reflow`]. When the edit left the thread lists as they were in `before`, only the
/// nodes that changed between `before` and `doc` can hold such state, and only they are looked at;
/// otherwise every node is.
pub(crate) fn restart_unthreaded_counts(before: &Document, doc: &mut std::sync::Arc<Document>) {
    let mut stale = vec![];
    let mut visit = |n: &Node| {
        #[cfg(test)]
        COUNT_VISITS.with(|c| c.set(c.get() + 1));
        if let NodeKind::Text(t) = &n.kind
            && holds_frame_state(t)
        {
            stale.push(n.id);
        }
    };
    if before.text_threads == doc.text_threads {
        walk_changed(&before.layers, &doc.layers, &mut visit);
    } else {
        doc.walk(visit);
    }
    let mut stale = unthreaded(stale, doc);
    if !stale.is_empty() {
        let kept = frames_of_edited_art(before, doc);
        stale.retain(|id| !kept.contains(id));
    }
    if !stale.is_empty() {
        let left: std::collections::HashSet<NodeId> = before.text_threads.iter().flatten().copied().collect();
        restart_counts(&stale, &left, std::sync::Arc::make_mut(doc));
    }
}

/// The layers of `d` that hold the art of a symbol, a pattern tile or an opacity mask while it is edited.
fn editing_layers(d: &Document) -> impl Iterator<Item = NodeId> {
    let symbol = d.symbol_edit.as_ref().map(|e| e.layer);
    let pattern = d.pattern_edit.as_ref().map(|e| e.layer);
    let mask = d.mask_edit.as_ref().map(|e| e.layer);
    [symbol, pattern, mask].into_iter().flatten()
}

/// The area type and type on a path in layer `layer` of `d` that holds what only a frame of a thread has
/// ([`holds_frame_state`]).
fn frames_on(d: &Document, layer: NodeId) -> std::collections::HashSet<NodeId> {
    let mut ids = std::collections::HashSet::new();
    if let Some(layer) = d.node(layer) {
        layer.walk(&mut |n| {
            if matches!(&n.kind, NodeKind::Text(t) if !matches!(t.kind, TextKind::Point) && holds_frame_state(t)) {
                ids.insert(n.id);
            }
        });
    }
    ids
}

/// The type on the editing layers of `doc` ([`editing_layers`]) that keeps the state the art has from the
/// thread it was made of: all of it in the edit that adds the layer, and then the type that had such state
/// there in `before` without being in a thread. Type converted to point type is left out.
fn frames_of_edited_art(before: &Document, doc: &Document) -> std::collections::HashSet<NodeId> {
    let mut all = std::collections::HashSet::new();
    for layer in editing_layers(doc) {
        let mut kept = frames_on(doc, layer);
        if editing_layers(before).any(|was| was == layer) {
            let mut had = frames_on(before, layer);
            for id in before.text_threads.iter().flatten() {
                had.remove(id);
            }
            kept.retain(|id| had.contains(id));
        }
        all.extend(kept);
    }
    all
}

/// [`restart_unthreaded_counts`] over every node of `doc`, for a document that no edit has
/// checked yet (one that was just opened). Each type object it restarts is left unmeasured (no
/// cached bounds), for the measuring that follows opening to lay it out and refresh the wrap
/// shapes it gives. The type on the editing layers of `doc` ([`frames_on`]) that no thread lists stays as it
/// is: a file saved during pattern editing holds that layer.
pub(crate) fn restart_all_unthreaded_counts(doc: &mut Document) {
    let mut stale = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind
            && holds_frame_state(t)
        {
            stale.push(n.id);
        }
    });
    if stale.is_empty() {
        return;
    }
    // As in [`reflow`]: a frame counts in its thread's first place only, and a thread with fewer
    // than two area or path frames left is no thread. `seen` gets every frame that a thread lists.
    let mut seen = std::collections::HashSet::new();
    let mut threaded = std::collections::HashSet::new();
    for thread in &doc.text_threads {
        let live: Vec<NodeId> = thread.iter().copied().filter(|id| seen.insert(*id)).filter(|id| text_of(doc, *id).is_some()).collect();
        if live.len() >= 2 {
            threaded.extend(live);
        }
    }
    let edited: std::collections::HashSet<NodeId> = editing_layers(doc).flat_map(|layer| frames_on(doc, layer)).collect();
    stale.retain(|id| !threaded.contains(id) && (seen.contains(id) || !edited.contains(id)));
    for id in stale {
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            start_story(t);
        }
    }
}

/// Whether an edit gave the first or the last paragraph of a frame other attributes. The paragraph that the
/// frame shares with the frame beside it then takes them
/// ([`vectorcraft_text::thread::story_paras_restyled`]), also when its part in the frame is empty.
#[derive(Clone, Copy, Default)]
struct Restyled {
    first: bool,
    last: bool,
}

impl Restyled {
    /// What the edit made from `before` changed in `t`, the frame `id`.
    fn since(before: &Document, id: NodeId, t: &TextObject) -> Self {
        text_of(before, id).map_or_else(Self::default, |old| Self {
            first: old.para_at(0) != t.para_at(0),
            last: old.para_at(old.paragraph_count() - 1) != t.para_at(t.paragraph_count() - 1),
        })
    }
}

/// Where a story stands after some of its frames, for the frames that a change of the threads leaves with
/// the text they hold ([`StoryEnd::pass`]).
#[derive(Default)]
struct StoryEnd {
    /// The numbered list paragraphs counted at each level in this story, and those counted in the numbers
    /// that its frames show, both without the last paragraph, which the next frame counts.
    counts: ListCounts,
    shown: ListCounts,
    /// Whether the last paragraph goes on in the next frame, the attributes it has in this story, and the
    /// list it shows.
    goes_on: bool,
    para: ParaStyle,
    shown_list: Option<ParaList>,
    /// Whether a frame that left the thread came after the last frame with text.
    cut: bool,
}

/// What a frame with text takes to look as it does in the thread it was in ([`StoryEnd::pass`]).
struct FrameLook {
    /// When it starts a paragraph and a different frame came right before it: the attributes of that paragraph,
    /// for the empty paragraph that the frame with text before it ends with, and whether that frame gets a
    /// paragraph break for it ([`end_with_paragraph`]).
    start: Option<(ParaStyle, bool)>,
    /// The attributes of its paragraphs, when they change.
    paras: Option<Vec<ParaStyle>>,
}

impl StoryEnd {
    /// What keeps frame `t` looking as it does in the thread it was in, when `t` comes next in this story;
    /// `None` when `t` has no text. `cut` tells that a different frame came right before `t` in the thread.
    /// Such a frame still has the state it had in the thread ([`holds_frame_state`]), and what follows it
    /// goes on from there:
    /// - A paragraph break ends the paragraph that the frame before `t` ends inside, unless `t` goes on
    ///   inside a paragraph with the same attributes, a start number apart. The empty paragraph after the
    ///   break is the one that `t` starts.
    /// - A first paragraph that went on from a frame which is not before `t` any more starts in `t` as its
    ///   lines did: in no list and without its first-line indent ([`start_unmarked`]).
    /// - A numbered paragraph that would count from another number is given the one it shows
    ///   ([`ParaList::start`]).
    ///
    /// Before the first cut the numbers count on from frame to frame, by the text that each one holds now.
    fn pass(&mut self, t: &TextObject, cut: bool) -> Option<FrameLook> {
        self.cut |= cut;
        let text = t.plain_text();
        if text.is_empty() {
            return None;
        }
        let cut = std::mem::take(&mut self.cut);
        let own = t.paragraph_styles();
        let parted =
            cut && self.goes_on && !(t.first_para_continues && own.first().is_some_and(|first| same_paragraph_attributes(&self.para, first)));
        if parted {
            ParaList::next_marker(self.para.list, false, &mut self.counts);
            self.goes_on = false;
        }
        let starts = cut && !self.goes_on;
        let mut paras = own.clone();
        if let Some(first) = paras.first_mut().filter(|_| starts && t.first_para_continues) {
            start_unmarked(first, text.split('\n').next().unwrap_or_default(), t.vertical);
        }
        let (mut shown, mut counts) = (if cut { t.list_counts() } else { self.shown }, self.counts);
        for (i, ((piece, was), para)) in text.split('\n').zip(&own).zip(&mut paras).enumerate() {
            let shared = i == 0 && self.goes_on;
            (self.shown, self.counts) = (shown, counts);
            if cut || !shared {
                self.shown_list = was.list;
            }
            if !shared {
                self.para = para.clone();
            }
            ParaList::next_marker(self.shown_list, piece.is_empty(), &mut shown);
            ParaList::next_marker(self.para.list, piece.is_empty(), &mut counts);
            let Some(numbered) = self.para.list.filter(|l| l.number.is_some() && !shared && !piece.is_empty()) else { continue };
            let level = numbered.depth() - 1;
            if let (Some(count), Some(&number)) = (counts.0.get_mut(level), shown.0.get(level))
                && *count != number
            {
                *count = number;
                para.list = Some(numbered.starting_at(Some(number.min(MAX_LIST_START))));
                self.para.list = para.list;
            }
        }
        self.goes_on = !text.ends_with('\n');
        let start = paras.first().filter(|_| starts).map(|first| (first.clone(), parted));
        Some(FrameLook { start, paras: (paras != own).then_some(paras) })
    }
}

/// Whether the paragraphs have the same attributes apart from their list start numbers.
fn same_paragraph_attributes(a: &ParaStyle, b: &ParaStyle) -> bool {
    let without_start = |para: &ParaStyle| {
        let mut para = para.clone();
        para.list = para.list.map(|list| list.starting_at(None));
        para
    };
    without_start(a) == without_start(b)
}

/// Gives paragraph `para`, whose part `text` starts in a frame without the bullet or number and the
/// first-line indent, as it goes on from the frame before, the attributes that set that part so on its
/// own. A horizontal right-to-left paragraph has its indents mirrored only while it is in a list.
fn start_unmarked(para: &mut ParaStyle, text: &str, vertical: bool) {
    let indent = para.laid_out_left_indent();
    if para.list.is_some() && !vertical && vectorcraft_text::paragraph_is_rtl(text, para.direction) {
        (para.left_indent, para.right_indent) = (para.right_indent, indent);
    } else {
        para.left_indent = indent;
    }
    para.first_line_indent = 0.0;
    para.list = None;
}

/// Gives the empty paragraph that `t` ends with the attributes `next` of the paragraph that the next frame starts,
/// which is the same one. When `t` ends inside a paragraph (`parted`), a paragraph break ends that one first, and `t`
/// stays in the fonts that a file carries for its text.
fn end_with_paragraph(t: &mut TextObject, next: ParaStyle, parted: bool) {
    let mut paras = t.paragraph_styles();
    if !parted {
        paras.pop();
    } else if let Some(style) = t.runs.last().map(|r| r.style.clone()) {
        let in_use = !t.file_fonts_in_use().is_empty();
        t.runs.push(TextRun::new("\n", style));
        if in_use && let Some(fonts) = &mut t.file_fonts {
            fonts.text = vectorcraft_doc::text::text_hash(t.runs.iter().map(|r| r.text.as_str()));
        }
    }
    paras.push(next);
    t.set_paragraph_styles(paras);
}

/// The frames `story` of the thread `was`, in its order, are a story of their own from now on, each with the
/// text it holds and still with the state it had in the thread: gives their paragraphs the attributes, and
/// the breaks between them, that keep the look they have there ([`StoryEnd::pass`]), for [`reflow`] to count
/// the story anew. `was` may start with the frame that comes right before `story` in the thread. `flows`: whether
/// the story flows again in any case. When it does not, the empty paragraph that a frame ends with keeps its
/// attributes: changing the frame would make the story flow, and text could move between the frames. `before` is
/// the document that the edit started from, when the edit can also have restyled the frames ([`settled_paras`]).
/// Frames that stay threaded have Auto Size turned off first, so that measuring them here does not resize them.
fn keep_look(before: Option<&Document>, d: &mut Document, was: &[NodeId], story: &[NodeId], flows: bool) {
    if story.iter().filter(|id| text_of(d, **id).is_some()).count() >= 2 {
        auto_size_off(d, story);
    }
    let mut rest = was.iter();
    let cuts: Vec<bool> = story.iter().map(|id| rest.position(|w| w == id) != Some(0)).collect();
    if let Some(before) = before {
        let frame = |(id, cut): (&NodeId, &bool)| text_of(d, *id).map(|t| (*id, (t, Restyled::since(before, *id, t), *cut)));
        let (ids, frames): (Vec<NodeId>, Vec<_>) = story.iter().zip(&cuts).filter_map(frame).unzip();
        let settled = settled_paras(&frames);
        let styles = TypeStyles::of(d);
        let mut changes = TypeChanges::new(styles.clone(), styles);
        for (id, paras) in ids.into_iter().zip(settled) {
            if let Some(paras) = paras
                && let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind)
            {
                take_paras(t, paras, &mut changes);
                // The flow measures a frame only when it gives the frame something else.
                refresh_bounds(t);
            }
        }
    }
    let mut end = StoryEnd::default();
    let mut previous = None;
    for (id, cut) in story.iter().zip(cuts) {
        let Some(look) = text_of(d, *id).and_then(|t| end.pass(t, cut)) else { continue };
        if let Some((next, parted)) = look.start.filter(|(_, parted)| *parted || flows)
            && let Some(NodeKind::Text(t)) = previous.and_then(|id| d.node_mut(id)).map(|n| &mut n.kind)
        {
            end_with_paragraph(t, next, parted);
            refresh_bounds(t);
        }
        if let Some(paras) = look.paras
            && let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind)
        {
            t.set_paragraph_styles(paras);
        }
        previous = Some(*id);
    }
}

/// The attributes that [`reflow`] gives the paragraphs of each of the `frames`, as far as they change: a paragraph
/// that two frames hold takes those of the frame in which the edit restyled it. The frames are in the order of their
/// story, each with what the edit restyled in it and whether a different frame came right before it, where a
/// paragraph does not go on with its attributes.
fn settled_paras(frames: &[(&TextObject, Restyled, bool)]) -> Vec<Option<Vec<ParaStyle>>> {
    let parts = frames.chunk_by(|_, (_, _, cut)| !cut);
    parts
        .flat_map(|part| {
            let texts: Vec<&TextObject> = part.iter().map(|(t, _, _)| *t).collect();
            let (later_wins, earlier_wins): (Vec<bool>, Vec<bool>) = part.iter().map(|(_, restyled, _)| (restyled.first, restyled.last)).unzip();
            let story = vectorcraft_text::thread::story_paras_restyled(&texts, &later_wins, &earlier_wins);
            let mut first = 0;
            let settled = |t: &&TextObject| {
                let own = t.paragraph_styles();
                let paras: Vec<ParaStyle> = story.iter().skip(first).take(own.len()).cloned().collect();
                first += own.len().saturating_sub(1);
                (paras != own).then_some(paras)
            };
            texts.iter().map(settled).collect::<Vec<_>>()
        })
        .collect()
}

/// Gives the `sources` of a story that [`reflow`] flows, the text of the frames `ids` in their order, the attributes
/// and the breaks that keep the look they have ([`StoryEnd::pass`]). `restyled` and `cuts` tell for each one what the
/// edit restyled in it ([`settled_paras`]) and whether a frame that is point type now came right before it.
fn keep_sources_look(doc: &mut Document, ids: &[NodeId], sources: &mut [TextObject], restyled: &[Restyled], cuts: &[bool]) {
    let frames: Vec<_> = sources.iter().zip(restyled).zip(cuts).map(|((t, restyled), cut)| (t, *restyled, *cut)).collect();
    let settled = settled_paras(&frames);
    let styles = TypeStyles::of(doc);
    let mut changes = TypeChanges::new(styles.clone(), styles);
    for (source, paras) in sources.iter_mut().zip(settled) {
        if let Some(paras) = paras {
            take_paras(source, paras, &mut changes);
        }
    }
    let mut end = StoryEnd::default();
    let mut previous: Option<(NodeId, &mut TextObject)> = None;
    for ((id, source), cut) in ids.iter().zip(sources).zip(cuts) {
        let Some(look) = end.pass(source, *cut) else { continue };
        if let (Some((next, parted)), Some((earlier, t))) = (look.start, previous) {
            end_with_paragraph(t, next, parted);
            // The flow gives the frame that text, with the break: it stays in the fonts that a file carries for it.
            if parted
                && t.file_fonts.is_some()
                && let Some(NodeKind::Text(frame)) = doc.node_mut(earlier).map(|n| &mut n.kind)
            {
                frame.file_fonts = t.file_fonts.clone();
            }
        }
        if let Some(paras) = look.paras {
            source.set_paragraph_styles(paras);
        }
        previous = Some((*id, source));
    }
}

/// Makes `t`, which leaves its thread with the text it holds, a story of its own with the look it has in
/// the thread ([`StoryEnd::pass`]). Its caches stay as they are.
pub(crate) fn part_from_thread(t: &mut TextObject) {
    if let Some(paras) = StoryEnd::default().pass(t, true).and_then(|look| look.paras) {
        t.set_paragraph_styles(paras);
    }
    t.set_first_para_continues(false);
    t.set_list_counts(ListCounts::default());
}

/// Make `t` the start of a story, as type in no thread is, and leave it unmeasured.
fn start_story(t: &mut TextObject) {
    t.list_count = 0;
    t.list_level_counts.clear();
    t.set_first_para_continues(false);
    t.polytonic_ends = PolytonicEnds::default();
    t.cached_bounds = None;
    t.cached_baselines.clear();
}

/// Each type object in `n`, a copy that is in no document, that still has the state of a frame of a
/// thread and is not in `threaded` starts its own story and is left unmeasured, as a pasted copy of
/// it does. The type in opacity-mask art, which gives an object no bounds, stays as it is.
pub(crate) fn start_unthreaded_stories(n: &mut Node, threaded: &std::collections::HashSet<NodeId>) {
    let mut stale = holds_frame_state;
    if !has_text_where(n, &mut stale) {
        return;
    }
    let id = n.id;
    if let NodeKind::Text(t) = &mut n.kind
        && stale(t)
        && !threaded.contains(&id)
    {
        start_story(t);
    }
    for c in n.children_mut().into_iter().flatten() {
        start_unthreaded_stories(std::sync::Arc::make_mut(c), threaded);
    }
}

/// How many nodes of `before` [`walk_changed`] looks past for the next node of `after` (deleted
/// or moved nodes) before it indexes `before` by id.
const LOOKAHEAD: usize = 8;

/// Visit the nodes of `after` that are not in `before` (the same list before an edit) as the same
/// nodes. The nodes the lists share at their start and at their end are skipped by pointer, and
/// between them the lists are compared in order: a node of `after` is skipped when it is the next
/// node of `before`, or one of the [`LOOKAHEAD`] nodes after it (the ones passed over were deleted
/// or moved later). Otherwise its counterpart is the next node of `before` when that has its id,
/// the first or last node of `before` when that is the same node, a node the look-ahead passed over
/// with its id, or else the node of `before` with its id, found by an index of `before` built once.
/// The comparison carries on after the counterpart when the next nodes of both lists match there.
/// A node that is not its counterpart is visited with the nodes below it that changed, or with
/// every node below it when it has no counterpart (it is new or moved in from another list).
fn walk_changed<'a>(before: &'a [std::sync::Arc<Node>], after: &'a [std::sync::Arc<Node>], f: &mut impl FnMut(&'a Node)) {
    let same = |b: Option<&std::sync::Arc<Node>>, a: &std::sync::Arc<Node>| b.is_some_and(|b| std::sync::Arc::ptr_eq(b, a));
    let start = before.iter().zip(after).take_while(|(b, a)| std::sync::Arc::ptr_eq(b, a)).count();
    let (before, after) = (&before[start..], &after[start..]);
    let end = before.iter().rev().zip(after.iter().rev()).take_while(|(b, a)| std::sync::Arc::ptr_eq(b, a)).count();
    let (before, after) = (&before[..before.len() - end], &after[..after.len() - end]);
    let mut by_id: Option<std::collections::HashMap<NodeId, usize>> = None;
    // The nodes of `before` the look-ahead passed over, by id, for a node moved later in the list to
    // find.
    let mut passed: std::collections::HashMap<NodeId, usize> = std::collections::HashMap::new();
    let mut j = 0;
    for (i, node) in after.iter().enumerate() {
        if same(before.get(j), node) {
            j += 1;
            continue;
        }
        if let Some(k) = (j + 1..before.len().min(j + 1 + LOOKAHEAD)).find(|&k| same(before.get(k), node)) {
            for (p, b) in (j..).zip(&before[j..k]) {
                passed.entry(b.id).or_insert(p);
            }
            j = k + 1;
            continue;
        }
        let passed_over = || {
            #[cfg(test)]
            COUNT_PASSED.with(|c| c.set(c.get() + 1));
            passed.get(&node.id).copied()
        };
        let at = match before.get(j) {
            Some(b) if b.id == node.id => Some(j),
            _ if before.is_empty() => None,
            // Bring to Front and Send to Back move one node from one end of the list to the other.
            _ if same(before.first(), node) => Some(0),
            _ if same(before.last(), node) => Some(before.len() - 1),
            _ => passed_over().or_else(|| {
                by_id
                    .get_or_insert_with(|| {
                        #[cfg(test)]
                        COUNT_INDEXED.with(|c| c.set(c.get() + before.len()));
                        before.iter().enumerate().map(|(k, b)| (b.id, k)).collect()
                    })
                    .get(&node.id)
                    .copied()
            }),
        };
        let Some(at) = at else {
            node.walk(f);
            continue;
        };
        // Carry on from the counterpart when the list goes on from there (the nodes passed over
        // were deleted); a node moved from elsewhere in the list leaves the place as it is.
        if at == j || (at > j && after.get(i + 1).is_some_and(|next| same(before.get(at + 1), next))) {
            j = at + 1;
        }
        let old = &before[at];
        if std::sync::Arc::ptr_eq(old, node) {
            continue;
        }
        f(node);
        if let Some(children) = node.children() {
            walk_changed(old.children().map_or(&[][..], Vec::as_slice), children, f);
        }
    }
}

/// The ids of `stale` that are not frames of a thread in `doc`.
fn unthreaded(mut stale: Vec<NodeId>, doc: &Document) -> Vec<NodeId> {
    if stale.is_empty() {
        return stale;
    }
    let threaded: std::collections::HashSet<NodeId> = doc.text_threads.iter().flatten().copied().filter(|id| text_of(doc, *id).is_some()).collect();
    stale.retain(|id| !threaded.contains(id));
    stale
}

/// Make each type object of `stale` the start of a story ([`start_story`]), those of `left` with the look
/// they have in the thread they were in ([`part_from_thread`]), and lay it out again.
fn restart_counts(stale: &[NodeId], left: &std::collections::HashSet<NodeId>, doc: &mut Document) {
    for &id in stale {
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            if left.contains(&id) {
                part_from_thread(t);
            }
            start_story(t);
            refresh_bounds(t);
        }
    }
}

/// The Optical Margin Alignment setting that every frame of a thread with the frames `live` takes:
/// that of the first frame whose setting changed between `before` and `doc`, else the first frame's.
fn optical_margin(before: &Document, doc: &Document, live: &[NodeId]) -> Option<bool> {
    thread_setting(before, doc, live, |t| t.optical_margin)
}

/// The value of the frame setting `get` that every frame of a thread with the frames `live` takes:
/// that of the first frame whose value changed between `before` and `doc`, or the first frame's value
/// when none changed.
fn thread_setting<T: PartialEq>(before: &Document, doc: &Document, live: &[NodeId], get: impl Fn(&TextObject) -> T) -> Option<T> {
    let now = |id: &NodeId| text_of(doc, *id).map(&get);
    let changed = live.iter().find(|id| text_of(before, **id).is_some_and(|t| Some(get(t)) != now(id)));
    changed.or(live.first()).and_then(now)
}

/// Turn Dynamic Text off on the frames among `ids` that have it on, each keeping the sizes it is
/// drawn at ([`super::typemenu::bake_dynamic_text`]); the frames it turned off.
pub(crate) fn dynamic_text_off(doc: &mut Document, ids: &[NodeId]) -> Vec<NodeId> {
    let on: Vec<NodeId> = ids.iter().copied().filter(|id| text_of(doc, *id).is_some_and(|t| t.dynamic_text)).collect();
    for id in &on {
        if let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind) {
            super::typemenu::bake_dynamic_text(t);
        }
    }
    on
}

/// Turn Auto Size and Dynamic Text off for the frames of each thread of two or more frames, as
/// [`reflow`] does, without re-flowing the story: for a document restored from a file as it was
/// saved, so a later change to a frame's settings keeps the frame's size.
pub(crate) fn keep_frame_sizes(doc: &mut Document) {
    for thread in doc.text_threads.clone() {
        let live: Vec<NodeId> = thread.into_iter().filter(|id| text_of(doc, *id).is_some()).collect();
        if live.len() < 2 {
            continue;
        }
        dynamic_text_off(doc, &live);
        auto_size_off(doc, &live);
    }
}

/// Turn Auto Size off on the frames among `ids` that have it on, each keeping the size it has: the frames of a
/// thread do not fit their size to the text they hold.
fn auto_size_off(doc: &mut Document, ids: &[NodeId]) {
    for id in ids {
        if text_of(doc, *id).is_some_and(|t| t.area.fit == vectorcraft_doc::AreaFit::AutoHeight)
            && let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind)
        {
            t.area.fit = vectorcraft_doc::AreaFit::None;
        }
    }
}

/// Give every frame of each thread the first frame's Optical Margin Alignment setting, without
/// re-flowing the story: for a document restored from a file as it was saved.
pub(crate) fn share_optical_margin(doc: &mut Document) {
    for thread in doc.text_threads.clone() {
        let live: Vec<NodeId> = thread.into_iter().filter(|id| text_of(doc, *id).is_some()).collect();
        let Some(on) = optical_margin(doc, doc, &live) else { continue };
        for id in &live {
            if text_of(doc, *id).is_some_and(|t| t.optical_margin != on)
                && let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind)
            {
                t.optical_margin = on;
                refresh_bounds(t);
            }
        }
    }
}

/// Give every frame of each thread the first frame's writing direction, and re-flow each thread in
/// which that changes a frame, using the font binding rules for an edit to a restored document.
pub(crate) fn share_orientation(doc: &mut Document) {
    let before = doc.clone();
    for thread in doc.text_threads.clone() {
        let live: Vec<NodeId> = thread.into_iter().filter(|id| text_of(doc, *id).is_some()).collect();
        let Some(vertical) = thread_setting(doc, doc, &live, |t| t.vertical) else { continue };
        // Only the frames whose direction changes are copied, so only their threads re-flow.
        let turn: Vec<NodeId> = live.into_iter().filter(|id| text_of(doc, *id).is_some_and(|t| t.vertical != vertical)).collect();
        for id in turn {
            if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
                t.vertical = vertical;
                refresh_bounds(t);
            }
        }
    }
    super::fileio::reflow_edited_threads(&before, doc);
}

/// Mark the frames of each thread whose first paragraph continues from the frame before
/// ([`TextObject::first_para_continues`]) and those whose first or last paragraph is in polytonic
/// Greek ([`TextObject::polytonic_ends`]), without re-flowing the story: for a document restored
/// from a file as it was saved.
pub(crate) fn mark_continued(doc: &mut Document) {
    for thread in doc.text_threads.clone() {
        let live: Vec<NodeId> = thread.into_iter().filter(|id| text_of(doc, *id).is_some()).collect();
        let frames: Vec<&TextObject> = live.iter().filter_map(|id| text_of(doc, *id)).collect();
        let marks = vectorcraft_text::thread::continued(&frames);
        let texts: Vec<String> = frames.iter().map(|t| t.plain_text()).collect();
        let leads = first_para_leads(&texts, &marks, None);
        // A frame alone is no thread: its own text says what its paragraphs are in.
        let ends = if frames.len() < 2 { vec![PolytonicEnds::default(); frames.len()] } else { vectorcraft_text::thread::polytonic_ends(&frames) };
        for (((id, on), lead), ends) in live.iter().zip(marks).zip(leads).zip(ends) {
            if text_of(doc, *id).is_some_and(|t| t.first_para_continues != on || t.first_para_lead != lead || t.polytonic_ends != ends)
                && let Some(NodeKind::Text(t)) = doc.node_mut(*id).map(|n| &mut n.kind)
            {
                t.first_para_continues = on;
                t.first_para_lead = lead;
                t.polytonic_ends = ends;
                refresh_bounds(t);
            }
        }
    }
}

/// [`TextObject::first_para_lead`] for each frame of a thread, from the frames' plain `texts` and
/// whether each one's first paragraph `continues` from the frame before: the last character of
/// that paragraph in the frames before that a repeat mark could stand for, or None. One pass over
/// the frames: each frame's lead is carried forward to the next.
fn first_para_leads(texts: &[String], continues: &[bool], mut carry: Option<char>) -> Vec<Option<char>> {
    // Carry the lead forward while the paragraph continues.
    texts
        .iter()
        .enumerate()
        .map(|(k, text)| {
            #[cfg(test)]
            LEAD_SCANS.with(|c| c.set(c.get() + 1));
            let lead = carry.filter(|_| continues.get(k) == Some(&true));
            let tail = text.rsplit('\n').next().unwrap_or(text);
            // A paragraph break in this frame ends the paragraph the lead came from.
            carry = vectorcraft_text::repeat_base(tail).or(lead.filter(|_| tail.len() == text.len()));
            lead
        })
        .collect()
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`story_of`] and [`ThreadIndex::of`] went through the document's
    /// threads on this thread.
    static THREAD_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many times [`story_in`] went through a thread's frames on this thread.
    static STORY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many frame texts [`first_para_leads`] went through on this thread.
    static LEAD_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tests: how many times [`story_of`] and [`ThreadIndex::of`] have gone through the document's
/// threads on this thread.
#[cfg(test)]
pub(crate) fn thread_scans() -> usize {
    THREAD_SCANS.with(std::cell::Cell::get)
}

/// Tests: how many times [`story_in`] has gone through a thread's frames on this thread.
#[cfg(test)]
pub(crate) fn story_builds() -> usize {
    STORY_BUILDS.with(std::cell::Cell::get)
}

/// Tests: how many frame texts [`first_para_leads`] has gone through on this thread.
#[cfg(test)]
pub(crate) fn lead_scans() -> usize {
    LEAD_SCANS.with(std::cell::Cell::get)
}

/// The frames of the thread that `id` is a frame of, in thread order, each area type or type on a
/// path; empty when `id` is in no thread or the thread has fewer than two such frames.
pub(crate) fn story_of(d: &Document, id: NodeId) -> Vec<NodeId> {
    #[cfg(test)]
    THREAD_SCANS.with(|c| c.set(c.get() + 1));
    let Some(thread) = d.text_threads.iter().find(|t| t.contains(&id)) else { return vec![] };
    story_in(d, thread, id)
}

/// [`story_of`] for `id` in `thread`, the first of the document's threads that lists it.
pub(crate) fn story_in(d: &Document, thread: &[NodeId], id: NodeId) -> Vec<NodeId> {
    #[cfg(test)]
    STORY_BUILDS.with(|c| c.set(c.get() + 1));
    let frames: Vec<NodeId> = thread.iter().copied().filter(|f| text_of(d, *f).is_some()).collect();
    if frames.len() >= 2 && frames.contains(&id) { frames } else { vec![] }
}

/// A document's text threads looked up by frame, built in one pass over them, for a command that
/// asks [`ThreadIndex::threaded`] of each of many objects.
pub(crate) struct ThreadIndex<'a> {
    doc: &'a Document,
    /// Each object the threads list, with the index of the first thread that lists it.
    first: std::collections::HashMap<NodeId, usize>,
    /// Each thread's count of entries that are area type or type on a path.
    live: Vec<usize>,
}

impl<'a> ThreadIndex<'a> {
    pub(crate) fn of(doc: &'a Document) -> Self {
        #[cfg(test)]
        THREAD_SCANS.with(|c| c.set(c.get() + 1));
        let mut first = std::collections::HashMap::new();
        let mut live = Vec::with_capacity(doc.text_threads.len());
        for (i, thread) in doc.text_threads.iter().enumerate() {
            for id in thread {
                first.entry(*id).or_insert(i);
            }
            live.push(thread.iter().filter(|id| text_of(doc, **id).is_some()).count());
        }
        Self { doc, first, live }
    }

    /// Whether `id` is a frame of a thread: [`story_of`] is not empty for it.
    pub(crate) fn threaded(&self, id: NodeId) -> bool {
        self.first.get(&id).and_then(|i| self.live.get(*i)).is_some_and(|n| *n >= 2) && text_of(self.doc, id).is_some()
    }

    /// The index in the document's threads of the first thread that lists `id`.
    pub(crate) fn first_thread_index(&self, id: NodeId) -> Option<usize> {
        self.first.get(&id).copied()
    }

    /// [`story_of`] for `id`, its thread found through the index.
    pub(crate) fn story(&self, id: NodeId) -> Vec<NodeId> {
        let Some(thread) = self.first.get(&id).and_then(|i| self.doc.text_threads.get(*i)) else { return vec![] };
        story_in(self.doc, thread, id)
    }
}

/// For each frame of `ids`, the frame before it in its story ([`Document::story_of`]), as pairs of
/// that frame and the frame of `ids`, built in one pass over the document's threads for a command
/// that asks it of many frames. Only the stories of `ids` have their frames looked up.
pub(crate) fn story_links(d: &Document, ids: &[NodeId]) -> std::collections::HashSet<(NodeId, NodeId)> {
    #[cfg(test)]
    THREAD_SCANS.with(|c| c.set(c.get() + 1));
    let given: Ids = ids.iter().copied().collect();
    // A frame's story is the first thread that lists it.
    let mut first = std::collections::HashMap::new();
    for (i, thread) in d.text_threads.iter().enumerate() {
        // The threads after the stories of every frame of `ids` add none.
        if first.len() == given.0.len() {
            break;
        }
        for id in thread.iter().filter(|id| given.contains(id)) {
            first.entry(*id).or_insert(i);
        }
    }
    let stories: std::collections::BTreeSet<usize> = first.values().copied().collect();
    let mut links = std::collections::HashSet::new();
    for i in stories {
        let Some(thread) = d.text_threads.get(i) else { continue };
        let frames: Vec<NodeId> = thread.iter().copied().filter(|f| text_of(d, *f).is_some()).collect();
        links.extend(frames.windows(2).filter(|w| first.get(&w[1]) == Some(&i)).map(|w| (w[0], w[1])));
    }
    links
}

/// `ids` followed by the other frames of the threads they are in, each once, in thread order.
pub(crate) fn with_threads(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let given: Ids = ids.iter().copied().collect();
    let mut listed = given.clone();
    let mut out = ids.to_vec();
    for thread in d.text_threads.iter().filter(|t| t.iter().any(|id| given.contains(id))) {
        for id in thread {
            if text_of(d, *id).is_some() && listed.insert(*id) {
                out.push(*id);
            }
        }
    }
    out
}

/// The frames among `ids` whose text ends with a paragraph break while their story goes on with text in a
/// later frame. The empty paragraph after that break is the one which that text starts, so a paragraph
/// format given to such a frame as a whole leaves it to the later frame.
pub(crate) fn ending_before_text(d: &Document, ids: &[NodeId]) -> std::collections::HashSet<NodeId> {
    let given: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
    let mut found = std::collections::HashSet::new();
    for thread in d.text_threads.iter().filter(|t| t.iter().any(|id| given.contains(id))) {
        let mut text_after = false;
        for id in thread.iter().rev() {
            let last = text_of(d, *id).and_then(|t| t.runs.iter().rev().find_map(|r| r.text.bytes().next_back()));
            if text_after && last == Some(b'\n') && given.contains(id) {
                found.insert(*id);
            }
            text_after |= last.is_some();
        }
    }
    found
}

/// After a command formatted the type objects `ids` as a whole: the empty last paragraph of each that a later
/// frame starts with text ([`ending_before_text`]) gets the attributes back that it has in `before`.
pub(crate) fn restore_shared_ends(before: &Document, d: &mut Document, ids: &[NodeId]) {
    for id in ending_before_text(before, ids) {
        let Some(old) = text_of(before, id).map(|t| t.para_at(t.paragraph_count() - 1)) else { continue };
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { continue };
        let last = t.paragraph_count() - 1;
        if t.para_at(last) != old {
            t.edit_paras(Some(last..last + 1), |p| p.clone_from(old));
            refresh_bounds(t);
        }
    }
}

/// Fit the threads of `d`, a copy of a document for a file that holds some of its art, to the frames on its
/// layers. When a thread loses frames, each run of two or more remaining neighbors stays threaded if they
/// agree on the styles of shared paragraphs. Otherwise each frame stands alone. Every frame keeps the text
/// it holds and what it shows ([`vectorcraft_text::thread::apart`] and [`vectorcraft_text::thread::alone`]).
pub(crate) fn keep_held_frames(d: &mut Document) {
    if d.text_threads.is_empty() {
        return;
    }
    let paths = d.index_paths(d.text_threads.iter().flatten().copied());
    let held = |id: &NodeId| match &d.node_at(paths.get(id)?)?.kind {
        NodeKind::Text(t) if !matches!(t.kind, TextKind::Point) => Some(t.as_ref()),
        _ => None,
    };
    let (mut threads, mut changed) = (vec![], vec![]);
    for thread in &d.text_threads {
        if thread.iter().all(|id| held(id).is_some()) {
            threads.push(thread.clone());
            continue;
        }
        let db = vectorcraft_text::FontDb::global();
        for run in thread.split(|id| held(id).is_none()) {
            let frames: Vec<&TextObject> = run.iter().filter_map(held).collect();
            let own = vectorcraft_text::thread::apart(db, &frames);
            if has_conflicting_paragraph_styles(&frames, &own) {
                changed.extend(run.iter().zip(frames).filter_map(|(id, frame)| Some((*id, vectorcraft_text::thread::alone(db, frame)?))));
            } else {
                changed.extend(run.iter().zip(own).filter_map(|(id, own)| Some((*id, own?))));
                if run.len() >= 2 {
                    threads.push(run.to_vec());
                }
            }
        }
    }
    d.text_threads = threads;
    for (id, own) in changed {
        if let Some(NodeKind::Text(t)) = paths.get(&id).and_then(|path| d.node_mut_at(path)).map(|n| &mut n.kind) {
            **t = own;
        }
    }
}

/// Whether a paragraph shared by two neighbors has different styles after taking the run out of its story.
fn has_conflicting_paragraph_styles(frames: &[&TextObject], own: &[Option<TextObject>]) -> bool {
    let shown = frames.iter().copied().zip(own).map(|(frame, own)| own.as_ref().unwrap_or(frame));
    shown.clone().zip(shown.skip(1)).any(|(a, b)| b.first_para_continues && a.paras.last().unwrap_or(&a.para) != b.para_at(0))
}

/// Every frame of `d`'s threads with its type, for [`leave_threads`] after an edit that may turn
/// some of them into other art.
pub(crate) fn frames(d: &Document) -> Vec<(NodeId, TextObject)> {
    d.text_threads.iter().flatten().filter_map(|id| Some((*id, text_of(d, *id)?.clone()))).collect()
}

/// Update the threads for each frame of `was` (from [`frames`] before the edit) that `d` no longer
/// holds as area type or type on a path under its id. When the art now at that id holds the frame's
/// type under a new id (Expand Appearance groups type with its shadows, outer glows or Crop Marks),
/// that type takes the frame's place in its thread. Otherwise (Create Outlines and Expand Appearance
/// made outlines of it) the frame leaves its thread with the text it shows, and the other frames keep
/// the text they hold, with the numbers and the indents it shows ([`keep_look`]). When a thread's last
/// frame leaves, the text it has no room for goes after the text of the last frame that stays. A thread
/// left with one frame is no longer a thread. Each frame that stays continues a paragraph
/// ([`TextObject::first_para_continues`]) only when it is still threaded and the frames before it end
/// inside one, and its first and last paragraphs are in polytonic Greek ([`TextObject::polytonic_ends`])
/// by the text of the frames that stay. A threaded frame whose marks change lays out its lines again, so
/// its thread re-flows after the edit.
pub(crate) fn leave_threads(d: &mut Document, was: &[(NodeId, TextObject)]) {
    // Each frame that left, with the type that takes its place.
    let gone: std::collections::HashMap<NodeId, (&TextObject, Option<NodeId>)> =
        was.iter().filter(|(id, _)| text_of(d, *id).is_none()).map(|(id, t)| (*id, (t, kept_type(d, *id)))).collect();
    if gone.is_empty() {
        return;
    }
    let find = |id: &NodeId| gone.get(id);
    let mut changed = vec![];
    for i in 0..d.text_threads.len() {
        let thread = d.text_threads[i].clone();
        if !thread.iter().any(|id| find(id).is_some()) {
            continue;
        }
        let keep: Vec<NodeId> = thread
            .iter()
            .filter_map(|id| match find(id) {
                Some((_, kept)) => *kept,
                None => Some(*id),
            })
            .collect();
        if let (Some((last, None)), Some(stay)) = (thread.last().and_then(find), keep.last()) {
            take_overflow(d, *stay, last);
        }
        // The thread as it was, with the type that takes a frame's place in that place.
        let old: Vec<NodeId> = thread.iter().map(|id| find(id).and_then(|(_, kept)| *kept).unwrap_or(*id)).collect();
        keep_look(None, d, &old, &keep, false);
        changed.push(keep.clone());
        d.text_threads[i] = keep;
    }
    d.text_threads.retain(|t| t.len() >= 2);
    // One pass over each changed thread: a frame left alone continues nothing, and the area type and
    // type on a path of a thread that stays take their marks in thread order.
    let mut marks: Vec<(NodeId, (bool, PolytonicEnds))> = vec![];
    for keep in &changed {
        if keep.len() < 2 {
            marks.extend(keep.iter().map(|id| (*id, Default::default())));
            continue;
        }
        let live: Vec<(NodeId, &TextObject)> = keep.iter().filter_map(|i| Some((*i, text_of(d, *i)?))).collect();
        let frames: Vec<&TextObject> = live.iter().map(|(_, f)| *f).collect();
        let mut on: std::collections::HashMap<NodeId, (bool, PolytonicEnds)> = std::collections::HashMap::new();
        for (((id, _), mark), ends) in live.iter().zip(continued_marks(&frames)).zip(vectorcraft_text::thread::polytonic_ends(&frames)) {
            let (continues, polytonic) = on.entry(*id).or_default();
            *continues |= mark;
            polytonic.first |= ends.first;
            polytonic.last |= ends.last;
        }
        marks.extend(keep.iter().map(|id| (*id, on.get(id).copied().unwrap_or_default())));
    }
    for (id, (on, ends)) in marks {
        if text_of(d, id).is_some_and(|t| t.first_para_continues != on || t.polytonic_ends != ends)
            && let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind)
        {
            t.set_first_para_continues(on);
            t.polytonic_ends = ends;
            refresh_bounds(t);
        }
    }
}

/// Cut each frame in `art`, a copy of objects of `d` under their ids, that is the last frame of a
/// thread with frames outside `art`, to the text it shows. When such a frame leaves its thread,
/// [`leave_threads`] puts the text it has no room for after the text of the last frame that stays.
pub(crate) fn keep_shown_text(d: &Document, art: &mut Node) {
    let mut inside = Ids::default();
    art.walk(&mut |n| {
        inside.insert(n.id);
    });
    let last: Ids = d
        .text_threads
        .iter()
        .filter(|t| t.iter().any(|id| !inside.contains(id)))
        .filter_map(|t| t.last().copied().filter(|id| inside.contains(id)))
        .collect();
    if !last.0.is_empty() {
        cut_to_shown(art, &last);
    }
}

/// Cut the area type and type on a path `ids` in `n` to the text each one shows.
fn cut_to_shown(n: &mut Node, ids: &Ids) {
    if ids.contains(&n.id)
        && let NodeKind::Text(t) = &mut n.kind
        && !matches!(t.kind, TextKind::Point)
    {
        let end = vectorcraft_text::thread::shown_bytes(vectorcraft_text::FontDb::global(), t);
        if end < vectorcraft_text::edit::runs_len(&t.runs) {
            let mut head = vectorcraft_text::edit::copy_range(t, 0, end);
            if head.runs.is_empty() {
                head.runs.push(vectorcraft_doc::TextRun::new("", t.first_style()));
            }
            t.polytonic_ends = vectorcraft_text::thread::polytonic_ends_of_head(t, &head.runs);
            t.runs = head.runs;
            // Shown art keeps readings over visible base glyphs, including a base that
            // continues into overflow. Selection copies still require the whole base.
            t.ruby.retain(|r| r.start < end && r.start < r.end);
            for r in &mut t.ruby {
                r.end = r.end.min(end);
            }
            t.set_paragraph_styles(head.paras);
            refresh_bounds(t);
        }
    }
    if let Some(children) = n.children_mut() {
        for c in children {
            cut_to_shown(std::sync::Arc::make_mut(c), ids);
        }
    }
}

/// The only area type or type on a path in the art at `id`.
fn kept_type(d: &Document, id: NodeId) -> Option<NodeId> {
    let mut found = vec![];
    d.node(id)?.walk(&mut |n| {
        if matches!(&n.kind, NodeKind::Text(t) if !matches!(t.kind, TextKind::Point)) {
            found.push(n.id);
        }
    });
    match found[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// Put the text that frame `from` holds beyond what it shows after the text of frame `to`.
fn take_overflow(d: &mut Document, to: NodeId, from: &TextObject) {
    // Recover only text beyond the rendered boundary. Reflow may move an entire ruby base,
    // but its visible characters have already been converted along with this frame.
    let end = vectorcraft_text::thread::shown_bytes(vectorcraft_text::FontDb::global(), from);
    if end >= vectorcraft_text::edit::runs_len(&from.runs) {
        return;
    }
    let rest = vectorcraft_text::edit::copy_range(from, end, usize::MAX);
    let mut tail = from.clone();
    tail.runs = rest.runs;
    tail.ruby = rest.ruby;
    tail.set_paragraph_styles(rest.paras);
    // The fonts a file carries for the frame draw this part of its text too.
    let in_use = !from.file_fonts_in_use().is_empty();
    tail.file_fonts = tail.file_fonts.filter(|_| in_use);
    let text = tail.plain_text();
    if let Some(fonts) = &mut tail.file_fonts {
        fonts.text = vectorcraft_doc::text::text_hash([text.as_str()]);
    }
    if let Some(head) = text_of(d, to).cloned() {
        hold_story(d, to, &[&head, &tail], head.first_para_continues);
    }
}

/// Give frame `id` the text of `parts`, frames of its thread in order, in the fonts that `d` carries
/// for it ([`super::fileio::in_story_fonts`]). `continues`: whether that text continues a paragraph of
/// the frames before `parts`.
fn hold_story(d: &mut Document, id: NodeId, parts: &[&TextObject], continues: bool) {
    let Some(was) = text_of(d, id) else { return };
    let mut next = was.clone();
    next.runs = vectorcraft_text::thread::story_placed(parts, was.xf);
    next.ruby = vectorcraft_text::thread::story_ruby(parts);
    next.set_paragraph_styles(vectorcraft_text::thread::story_paras(parts, &[]));
    next.set_first_para_continues(continues);
    let mut next = super::fileio::in_story_fonts(d, parts, was, next);
    refresh_bounds(&mut next);
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        **t = next;
    }
}

/// Take the text out of the frames `ids`, whose thread's story `parts` hold. Typing there has the
/// attributes at the start of the story, or at its end (`at_end`).
fn empty_of_story<'a>(d: &mut Document, ids: impl IntoIterator<Item = &'a NodeId>, parts: &[&TextObject], at_end: bool) {
    let mut runs = parts.iter().flat_map(|t| t.runs.iter().map(move |r| (&r.style, t.xf, !r.text.is_empty())));
    let first = runs.clone().next();
    let edge = if at_end { runs.rfind(|(.., has_text)| *has_text) } else { runs.find(|(.., has_text)| *has_text) };
    let (style, xf) = edge.or(first).map(|(style, xf, _)| (style.clone(), xf)).unwrap_or_default();
    let mut paras = vectorcraft_text::thread::story_paras(parts, &[]);
    let para = if at_end { paras.pop() } else { paras.into_iter().next() }.unwrap_or_default();
    for id in ids {
        let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
        let mut style = style.clone();
        vectorcraft_text::thread::map_paints(&mut style, xf, t.xf);
        t.runs = vec![TextRun { text: String::new(), style, inline: None }];
        t.ruby.clear();
        t.set_all_paras(para.clone());
        t.set_first_para_continues(false);
        refresh_bounds(t);
    }
}

/// The path `n` holds when it is a closed one, which Create makes an area-type frame.
fn closed_path(n: &Node) -> Option<&craft_geom::PathData> {
    match &n.kind {
        NodeKind::Path { path, .. } if path.subpaths.first().is_some_and(|s| s.closed) => Some(path),
        _ => None,
    }
}

/// The attributes of the last paragraph of `t`. An empty frame threaded after `t` has them too, so that the story keeps
/// them when that paragraph is empty.
fn last_para(t: &TextObject) -> &ParaStyle {
    t.para_at(t.paragraph_count() - 1)
}

/// A closed path converted to an empty area-type frame with the attributes `style` and `para`.
fn frame_from_path(n: &Node, style: vectorcraft_doc::CharStyle, para: ParaStyle, system_layout: bool) -> Option<Node> {
    let path = closed_path(n)?;
    let mut t = TextObject::point(craft_geom::Point::ZERO, "", style);
    t.set_all_paras(para);
    t.set_new_frame(path.clone());
    t.xf = craft_geom::Affine::IDENTITY;
    t.system_layout = system_layout;
    refresh_bounds(&mut t);
    Some(Node::new(n.id, NodeKind::Text(Box::new(t))))
}

/// Whether Create can thread the objects `ids`: at least two, all of them frames or closed paths,
/// and a frame among them.
fn can_thread(d: &Document, ids: &[NodeId]) -> bool {
    let ok = |i: &NodeId| is_frame(d, *i) || d.node(*i).is_some_and(|n| closed_path(n).is_some());
    ids.len() >= 2 && ids.iter().any(|i| is_frame(d, *i)) && ids.iter().all(ok)
}

/// Why Create is off, or refused, for objects it cannot thread.
const NOT_THREADABLE: &str = "select area type and closed paths (at least one area type object)";

/// Create is enabled for a selection it can thread ([`can_thread`]).
fn has_threadable_selection(s: &Session) -> std::result::Result<(), String> {
    has_multi(s)?;
    let ids = selected_roots(s).map_err(|e| e.to_string())?;
    let st = s.active().ok_or("no document open")?;
    if can_thread(&st.doc, &ids) { Ok(()) } else { Err(NOT_THREADABLE.into()) }
}

fn create(s: &mut Session, _: &Value) -> Result<Value> {
    const C: &str = "text.thread.create";
    let ids = selected_roots(s)?;
    let d = &s.doc()?.doc;
    if !can_thread(d, &ids) {
        return Err(bad(C, NOT_THREADABLE));
    }
    let style = ids.iter().find_map(|i| text_of(d, *i)).map(|t| t.first_style()).unwrap_or_default();
    let out = ids.clone();
    // The frames that lose Dynamic Text: those of the new thread and the threads it takes in.
    let off: Vec<u64> = with_threads(d, &ids).into_iter().filter(|i| text_of(d, *i).is_some_and(|t| t.dynamic_text)).map(|i| i.0).collect();
    let paths: Ids = ids.iter().filter(|i| text_of(d, **i).is_none()).copied().collect();
    s.edit("Thread Text", |d, _| {
        // Existing threads containing any of these frames merge into the new one, keeping order:
        // each frame takes in the first thread not yet taken in that lists it.
        let mut threads: Vec<Option<Vec<NodeId>>> = std::mem::take(&mut d.text_threads).into_iter().map(Some).collect();
        let mut listing: std::collections::HashMap<NodeId, Vec<usize>> = std::collections::HashMap::new();
        for (i, t) in threads.iter().enumerate() {
            for id in t.iter().flatten() {
                listing.entry(*id).or_default().push(i);
            }
        }
        let mut order: Vec<NodeId> = vec![];
        let mut listed = Ids::default();
        for id in &ids {
            let thread = listing.get(id).and_then(|at| at.iter().find_map(|i| threads[*i].take()));
            match thread {
                Some(thread) => {
                    for x in thread {
                        if listed.insert(x) {
                            order.push(x);
                        }
                    }
                }
                None => {
                    if listed.insert(*id) {
                        order.push(*id);
                    }
                }
            }
        }
        d.text_threads = threads.into_iter().flatten().collect();
        // A path before the first text keeps the defaults: the story starts with the attributes of that text.
        let mut para = ParaStyle::default();
        for id in &order {
            if let Some(t) = text_of(d, *id) {
                para = last_para(t).clone();
            } else if paths.contains(id) {
                let n = d.node(*id).ok_or(EngineError::NoNode(*id))?;
                let f = frame_from_path(n, style.clone(), para.clone(), d.setup.system_layout).ok_or_else(|| bad(C, "not a closed path"))?;
                *d.node_mut(*id).ok_or(EngineError::NoNode(*id))? = f;
            }
        }
        d.text_threads.push(order);
        // Force a re-flow of the new thread on this edit.
        touch(d, ids[0]);
        Ok(())
    })?;
    let mut reply = json!({ "ids": out.iter().map(|i| i.0).collect::<Vec<_>>() });
    if !off.is_empty() {
        reply["dynamicTextOff"] = json!(off);
    }
    Ok(reply)
}

/// `text.thread.add`: the loaded text of a port, placed.
fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.thread.add";
    let given = |k: &str| p.get(k).filter(|v| !v.is_null());
    let from = checked_id(s, given("from").unwrap_or(&Value::Null), C)?;
    let before = switch_or(p, "before", false, C)?;
    let d = &s.doc()?.doc;
    let src = text_of(d, from).ok_or_else(|| bad(C, "`from` must be area type or type on a path"))?;
    // A new frame takes the style `from` is drawn in: threading turns its Dynamic Text off.
    let style = vectorcraft_text::drawn(src).first_style();
    // The frame to thread into: an existing object (`to`), or a new one beside `from`.
    let (to, new) = match (given("to"), given("rect"), given("at")) {
        (Some(v), None, None) => {
            let to = checked_id(s, v, C)?;
            let parent = d.parent_of(to).and_then(|i| d.node(i));
            let frame = text_of(d, to).is_some() || d.node(to).is_some_and(|n| closed_path(n).is_some());
            if to == from || !frame || parent.is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
                return Err(bad(C, "`to` must be a closed path, area type or type on a path other than `from`"));
            }
            if d.text_threads.iter().any(|t| t.contains(&to)) {
                return Err(bad(C, "`to` is already threaded"));
            }
            (to, None)
        }
        (None, Some(v), None) => {
            let [x, y, w, h] = finite_numbers(v)
                .filter(|[_, _, w, h]| *w > 0.0 && *h > 0.0)
                .ok_or_else(|| bad(C, "`rect` must be [x, y, width, height] with a positive size"))?;
            let frame = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, w, h));
            (NodeId(0), Some(empty_frame(src, style.clone(), TextKind::Area { frame }, craft_geom::Affine::translate((x, y)))))
        }
        (None, None, Some(v)) => {
            let [x, y] = finite_numbers(v).ok_or_else(|| bad(C, "`at` must be [x, y]"))?;
            let shape = match &src.kind {
                TextKind::Area { frame } => frame,
                TextKind::OnPath { path, .. } => path,
                TextKind::Point => return Err(bad(C, "`from` must be area type or type on a path")),
            };
            let b = shape.bounds().map(|b| src.xf.transform_rect_bbox(b)).ok_or_else(|| bad(C, "`from` has an empty frame"))?;
            let xf = craft_geom::Affine::translate((x - b.x0, y - b.y0)) * src.xf;
            (NodeId(0), Some(empty_frame(src, style.clone(), src.kind.clone(), xf)))
        }
        _ => return Err(bad(C, "give one of `to`, `rect` or `at`")),
    };
    let appearance = d.node(from).map(|n| n.appearance.clone());
    // The frames that lose Dynamic Text: those of `from`'s thread and `to`.
    let off: Vec<u64> = with_threads(d, &[from, to]).into_iter().filter(|i| text_of(d, *i).is_some_and(|t| t.dynamic_text)).map(|i| i.0).collect();
    let id = s.edit("Thread Text", |d, sel| {
        let to = match new {
            Some(t) => {
                let (parent, idx, _) = d.position(from).ok_or(EngineError::NoNode(from))?;
                let id = d.alloc_id();
                let mut n = Node::new(id, NodeKind::Text(Box::new(t)));
                if let Some(a) = appearance {
                    n.appearance = a;
                }
                d.insert(parent, idx + 1, n)?;
                id
            }
            None => {
                if text_of(d, to).is_none() {
                    let para = text_of(d, from).map(|t| last_para(t).clone()).unwrap_or_default();
                    let n = d.node(to).ok_or(EngineError::NoNode(to))?;
                    let f = frame_from_path(n, style, para, d.setup.system_layout).ok_or_else(|| bad(C, "not a closed path"))?;
                    *d.node_mut(to).ok_or(EngineError::NoNode(to))? = f;
                }
                to
            }
        };
        match d.text_threads.iter_mut().find(|t| t.contains(&from)) {
            Some(t) => {
                let at = t.iter().position(|x| *x == from).map_or(t.len(), |i| if before { i } else { i + 1 });
                t.insert(at, to);
            }
            None if before => d.text_threads.push(vec![to, from]),
            None => d.text_threads.push(vec![from, to]),
        }
        // Force a re-flow of the thread on this edit: the edit leaves existing area type `to`
        // unchanged.
        touch(d, to);
        sel.set([from, to]);
        Ok(to)
    })?;
    let mut reply = json!({ "id": id.0 });
    if !off.is_empty() {
        reply["dynamicTextOff"] = json!(off);
    }
    Ok(reply)
}

/// An empty frame of `kind` (area type or type on a path) placed by `xf`, with the type options and the last paragraph's
/// attributes of `src`.
fn empty_frame(src: &TextObject, style: vectorcraft_doc::CharStyle, kind: TextKind, xf: craft_geom::Affine) -> TextObject {
    let mut t = src.clone();
    t.runs = vec![TextRun { text: String::new(), style, inline: None }];
    t.ruby.clear();
    t.set_all_paras(last_para(src).clone());
    t.dynamic_text = false;
    t.fitted = None;
    // Paint is stored in document coordinates even though the frame is in text space.
    let placement = craft_geom::Affine::translate(xf.translation() - src.xf.translation());
    t.transform_type_path_paint(placement, &vectorcraft_doc::Scaling::default());
    if let Some(ap) = t.type_path_paint.as_deref_mut() {
        for item in &mut ap.items {
            if let vectorcraft_color::Paint::Pattern { xf, .. } = item.paint_mut() {
                *xf = placement * *xf;
            }
        }
    }
    t.kind = kind;
    // The frame is new, whichever way the lines of `src` are measured.
    t.cap_height_lines = matches!(t.kind, TextKind::Area { .. });
    t.xf = xf;
    refresh_bounds(&mut t);
    t
}

/// Makes each of `threads` exactly one thread, in its order, as `document.patch` does: the threads
/// its frames were in lose them, and one left with fewer than two frames is no thread; a list of
/// one frame takes it out of its thread. Every frame must be area type or type on a path, in one list at most. The
/// stories of the threads this changes flow again ([`reflow`]). What is cut out of one thread, a frame alone or frames
/// that stay in their order, keeps the look it has there ([`keep_look`], [`restart_unthreaded_counts`]); joined stories
/// count their lists through. `before` is the document without the changes that the patch already made to `d`.
pub(crate) fn set_threads(before: &Document, d: &mut Document, threads: &[Vec<NodeId>]) -> std::result::Result<(), String> {
    let mut listed = std::collections::HashSet::new();
    for id in threads.iter().flatten() {
        if text_of(d, *id).is_none() {
            return Err(format!("{} can't be threaded: only area type and type on a path can", id.0));
        }
        if !listed.insert(*id) {
            return Err(format!("{} is in more than one thread", id.0));
        }
    }
    let changed: Vec<Vec<NodeId>> = d.text_threads.iter().filter(|t| t.iter().any(|id| listed.contains(id))).cloned().collect();
    for thread in &mut d.text_threads {
        thread.retain(|id| !listed.contains(id));
    }
    d.text_threads.extend(threads.iter().filter(|t| t.len() >= 2).cloned());
    d.text_threads.retain(|t| t.len() >= 2);
    // The thread each frame was in, and its place there.
    let places: std::collections::HashMap<NodeId, (usize, usize)> =
        changed.iter().enumerate().flat_map(|(i, t)| t.iter().enumerate().map(move |(at, id)| (*id, (i, at)))).collect();
    let in_order = |w: &[NodeId]| matches!((places.get(&w[0]), places.get(&w[1])), (Some(a), Some(b)) if a.0 == b.0 && a.1 < b.1);
    // The old thread from the frame before the part, or from its first frame if it starts the thread.
    let thread_of = |t: &[NodeId]| {
        let &(i, at) = places.get(t.first()?)?;
        changed.get(i)?.get(at.saturating_sub(1)..)
    };
    let parts: Vec<(&[NodeId], Vec<NodeId>)> =
        d.text_threads.iter().filter(|t| t.windows(2).all(in_order)).filter_map(|t| Some((thread_of(t)?, t.clone()))).collect();
    for (was, part) in &parts {
        keep_look(Some(before), d, was, part, true);
    }
    for id in changed.iter().chain(threads).flatten() {
        touch(d, *id);
    }
    Ok(())
}

/// Give a node a fresh allocation so [`reflow`] sees its thread as changed.
fn touch(d: &mut Document, id: NodeId) {
    if let Some(n) = d.node_mut(id) {
        let copy = n.clone();
        *n = copy;
    }
}

fn release(s: &mut Session, _: &Value) -> Result<Value> {
    let ids: Ids = selected_roots(s)?.into_iter().collect();
    s.edit("Release Threaded Text", |d, _| {
        // The released frames' text joins the rest of the story (they become empty).
        for i in 0..d.text_threads.len() {
            let thread = d.text_threads[i].clone();
            let (out, keep): (Vec<NodeId>, Vec<NodeId>) = thread.iter().partition(|id| ids.contains(id));
            if out.is_empty() {
                continue;
            }
            let sources: Vec<TextObject> = thread.iter().filter_map(|id| text_of(d, *id).cloned()).collect();
            let parts: Vec<&TextObject> = sources.iter().collect();
            empty_of_story(d, &out, &parts, false);
            // The first frame that stays holds the whole story, and the others none, for the
            // re-flow to share it out among them once.
            empty_of_story(d, keep.iter().skip(1), &parts, true);
            if let Some(first) = keep.first() {
                // It starts the story, also when it is left alone and so out of a thread: no list paragraphs are
                // counted before it.
                if let Some(NodeKind::Text(t)) = d.node_mut(*first).map(|n| &mut n.kind) {
                    t.set_list_counts(ListCounts::default());
                }
                hold_story(d, *first, &parts, false);
            }
            d.text_threads[i] = keep;
        }
        d.text_threads.retain(|t| t.len() >= 2);
        Ok(())
    })?;
    ok()
}

fn remove(s: &mut Session, _: &Value) -> Result<Value> {
    let ids: Ids = selected_roots(s)?.into_iter().collect();
    s.edit("Remove Threading", |d, _| {
        let (gone, kept): (Vec<Vec<NodeId>>, Vec<Vec<NodeId>>) =
            std::mem::take(&mut d.text_threads).into_iter().partition(|t| t.iter().any(|i| ids.contains(i)));
        d.text_threads = kept;
        // Each frame is a story of its own now, with the text it holds and the look it has.
        for id in gone.iter().flatten() {
            if text_of(d, *id).is_some_and(holds_frame_state)
                && let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind)
            {
                part_from_thread(t);
                refresh_bounds(t);
            }
        }
        Ok(())
    })?;
    ok()
}

/// `text.thread.break`: a double-click on a threaded port. The thread is split there; the whole
/// story moves into the frames before the split, and the frames after it are emptied, staying
/// threaded with each other when two or more remain.
fn break_thread(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.thread.break";
    let id = checked_id(s, p.get("id").unwrap_or(&Value::Null), C)?;
    let before = match p.get("port").and_then(Value::as_str) {
        Some("in") => true,
        Some("out") => false,
        _ => return Err(bad(C, "`port` must be \"in\" or \"out\"")),
    };
    let d = &s.doc()?.doc;
    let thread = d.text_threads.iter().find(|t| t.contains(&id)).cloned().unwrap_or_default();
    let at = thread.iter().position(|x| *x == id).map(|i| if before { i } else { i + 1 });
    let Some(at) = at.filter(|at| *at > 0 && *at < thread.len()) else {
        return Err(bad(C, if before { "no frame comes before `id` in a thread" } else { "no frame comes after `id` in a thread" }));
    };
    let (head, tail) = (thread[..at].to_vec(), thread[at..].to_vec());
    s.edit("Break Thread", |d, _| {
        let sources: Vec<TextObject> = thread.iter().filter_map(|id| text_of(d, *id).cloned()).collect();
        let parts: Vec<&TextObject> = sources.iter().collect();
        // Every frame but the first holds nothing, for the re-flow to share the story out among
        // the first part's frames once.
        empty_of_story(d, head.iter().skip(1).chain(&tail), &parts, true);
        if let Some(first) = head.first() {
            hold_story(d, *first, &parts, false);
        }
        if let Some(i) = d.text_threads.iter().position(|t| *t == thread) {
            d.text_threads.splice(i..=i, [head, tail]);
        }
        d.text_threads.retain(|t| t.len() >= 2);
        Ok(())
    })?;
    ok()
}

/// The frames of the story `id` is a frame of, in thread order: its thread's area type and type on
/// a path, each once, or `id` alone when it is in no thread.
fn chain_of(d: &Document, id: NodeId) -> Vec<NodeId> {
    let mut frames = story_of(d, id);
    let mut seen = Ids::default();
    frames.retain(|f| seen.insert(*f));
    if frames.len() < 2 { vec![id] } else { frames }
}

fn chain_ids(chains: &[&[NodeId]]) -> Value {
    json!(chains.iter().filter(|c| !c.is_empty()).map(|c| c.iter().map(|i| i.0).collect::<Vec<_>>()).collect::<Vec<_>>())
}

/// `text.thread.setNeighbor`: link a frame to the frame after or before it, or break that link.
fn set_neighbor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.thread.setNeighbor";
    let id = checked_id(s, p.get("id").unwrap_or(&Value::Null), C)?;
    let next = match p.get("side").and_then(Value::as_str) {
        Some("next") => true,
        Some("previous") => false,
        _ => return Err(bad(C, "`side` must be \"next\" or \"previous\"")),
    };
    let neighbor = match p.get("neighbor") {
        None => return Err(bad(C, "missing `neighbor` (an id, or null to break the link)")),
        Some(Value::Null) => None,
        Some(v) => Some(checked_id(s, v, C)?),
    };
    let d = &s.doc()?.doc;
    if text_of(d, id).is_none() {
        return Err(bad(C, "`id` must be area type or type on a path"));
    }
    let locked = |frames: &[NodeId]| {
        let editable = d.editable();
        frames.iter().any(|f| !editable(*f))
    };
    let chain = chain_of(d, id);
    let Some(n) = neighbor else {
        // Break the link on that side: the frames before it and the frames after it.
        let i = chain.iter().position(|f| *f == id).unwrap_or(0);
        let at = if next { i + 1 } else { i };
        if at == 0 || at >= chain.len() {
            return Ok(json!({"changed": false, "threads": chain_ids(&[&chain])}));
        }
        if locked(&chain) {
            return Err(bad(C, "a frame of the story is hidden or locked"));
        }
        let (head, tail) = (chain[..at].to_vec(), chain[at..].to_vec());
        let cut: Ids = chain.iter().copied().collect();
        s.edit("Break Thread", |d, _| {
            d.text_threads.retain(|t| !t.iter().any(|f| cut.contains(f)));
            for part in [&head, &tail] {
                if part.len() >= 2 {
                    d.text_threads.push(part.clone());
                }
            }
            // The first frame after the break starts its story, which keeps the look it has and flows
            // again on this edit.
            keep_look(None, d, &chain, &tail, true);
            if let Some(f) = tail.first() {
                touch(d, *f);
            }
            // The frames before the break flow again when their last paragraph is in polytonic Greek:
            // the letter that makes it so can be in a frame after the break.
            if let Some(f) = head.last()
                && text_of(d, *f).is_some_and(|t| t.polytonic_ends.last)
            {
                touch(d, *f);
            }
            if let Some(NodeKind::Text(t)) = tail.first().and_then(|f| d.node_mut(*f)).map(|n| &mut n.kind)
                && t.first_para_continues
            {
                t.set_first_para_continues(false);
                refresh_bounds(t);
            }
            Ok(())
        })?;
        return Ok(json!({"changed": true, "threads": chain_ids(&[&head, &tail])}));
    };
    if n == id {
        return Err(bad(C, "a frame cannot be linked to itself"));
    }
    if text_of(d, n).is_none() {
        return Err(bad(C, "`neighbor` must be area type or type on a path"));
    }
    // `first` is to flow into `second`.
    let (first, second) = if next { (id, n) } else { (n, id) };
    let (a, b) = if next { (chain, chain_of(d, n)) } else { (chain_of(d, n), chain) };
    if a.contains(&second) {
        if a.windows(2).any(|w| w == [first, second]) {
            return Ok(json!({"changed": false, "threads": chain_ids(&[&a])}));
        }
        return Err(bad(C, "the two frames are already in one story: the link would make a loop or reorder it"));
    }
    if a.last() != Some(&first) {
        return Err(bad(C, format!("frame {} already has a next frame: break that link first", first.0)));
    }
    if b.first() != Some(&second) {
        return Err(bad(C, format!("frame {} already has a previous frame: break that link first", second.0)));
    }
    if locked(&a) || locked(&b) {
        return Err(bad(C, "a frame of either story is hidden or locked"));
    }
    let joined: Vec<NodeId> = a.iter().chain(&b).copied().collect();
    let affected: Ids = joined.iter().copied().collect();
    s.edit("Thread Text", |d, _| {
        d.text_threads.retain(|t| !t.iter().any(|f| affected.contains(f)));
        d.text_threads.push(joined.clone());
        // Force a re-flow of the joined story on this edit.
        touch(d, first);
        Ok(())
    })?;
    Ok(json!({"changed": true, "threads": chain_ids(&[&joined])}))
}

#[cfg(test)]
mod tests;
