//! Text items of a library: type kept with its character and paragraph styles, placed as an object
//! of its own with them or without any formatting, or put into the text of a type object.
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/add-and-use-text-and-character-styles-in-libraries.html>

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::text::{INLINE_CHAR, TypeStyles};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Knockout, Node, NodeId, NodeKind, ObjectAttributes, TextObject, TextRun};
use vectorcraft_text::{FontDb, edit};

use super::super::clipboard::SwatchChoices;
use super::super::textedit::{clear_param, editing_range, editing_story, offset_given, selection_scope, text_mut, text_ref};
use super::super::textstyles::PlainType;
use super::super::typecmd::refresh_bounds;
use super::super::{EngineError, Result, Session, bad, ids_param, object_param, text_param};
use super::{DEFAULT_TEXT, LibraryText, clip, document_notes, place_center, stored_art};
use crate::Clipboard;

/// Characters of the type an item is named after.
const NAME_CHARS: usize = 32;
/// The undo step of text put into type.
const INLINE_LABEL: &str = "Place Inline";

/// Whether `n` or any of its paint rows has transparency settings.
fn has_transparency(n: &Node) -> bool {
    n.opacity != 1.0
        || n.blend != BlendMode::Normal
        || n.isolate
        || n.knockout != Knockout::Neutral
        || n.knockout_shape
        || n.extras().mask.is_some()
        || paint_rows(n).any(|i| i.opacity() != 1.0 || i.blend() != BlendMode::Normal)
}

/// The appearances of `n` itself and of its type path or area frame.
fn appearances(n: &Node) -> impl Iterator<Item = &Appearance> {
    let path = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref(),
        _ => None,
    };
    std::iter::once(&*n.appearance).chain(path)
}

/// The fills and strokes in those appearances.
fn paint_rows(n: &Node) -> impl Iterator<Item = &AppearanceItem> {
    appearances(n).flat_map(|a| a.items.iter())
}

/// The type of `n` when it is area type with wrap shapes.
fn wrapped_type(n: &Node) -> Option<&TextObject> {
    match &n.kind {
        NodeKind::Text(t) if matches!(t.kind, vectorcraft_doc::text::TextKind::Area { .. }) && !t.wrap.is_empty() => Some(t),
        _ => None,
    }
}

/// Whether wrap shapes move the lines of the text in `frames` (its type object, or the frames of the
/// threaded text in order) in a frame, or its words from one frame to another.
fn flows_around(doc: &Document, frames: &[&Node]) -> bool {
    frames.iter().any(|n| has_wrapped_lines(n)) || moves_words_between(doc, frames)
}

/// Whether the wrap shapes of the frames of a threaded text push some of its words into other frames.
/// The whole text flows again without the shapes, in the fonts reflow measures it in. When that moves
/// words, it flows again with them, and only a split that comes out as the document has it counts: a
/// file can bring a text split where no wrap shape splits it.
fn moves_words_between(doc: &Document, frames: &[&Node]) -> bool {
    if frames.len() < 2 || !frames.iter().any(|n| wrapped_type(n).is_some()) {
        return false;
    }
    // Where each frame's part of the text ends in it.
    let split = |d: &Document| -> Vec<usize> {
        let mut end = 0;
        let parts = frames.iter().filter_map(|n| text_in(d, n.id).ok().flatten());
        parts
            .map(|t| {
                end += edit::runs_len(&t.runs);
                end
            })
            .collect()
    };
    let flowed = |keep_wrap: bool| {
        let mut again = doc.clone();
        for n in frames {
            // A frame reached for a change counts as changed, so its text flows again.
            if let Some(NodeKind::Text(t)) = again.node_mut(n.id).map(|n| &mut n.kind)
                && !keep_wrap
            {
                t.wrap.clear();
            }
        }
        super::super::fileio::reflow_threads_keeping_file_fonts(doc, &mut again);
        split(&again)
    };
    let (held, plain) = (split(doc), flowed(false));
    held != plain && held.iter().zip(&plain).zip(flowed(true)).any(|((held, plain), wrapped)| *held == wrapped && held != plain)
}

/// Whether removing resolved wrap shapes moves the lines of area type.
fn has_wrapped_lines(n: &Node) -> bool {
    let Some(t) = wrapped_type(n) else { return false };
    let lines = |t: &TextObject| {
        vectorcraft_text::layout(FontDb::global(), t).lines.iter().map(|l| (l.start, l.end, l.x0, l.x1, l.baseline, l.region)).collect::<Vec<_>>()
    };
    let wrapped = lines(t);
    let mut plain = t.clone();
    plain.wrap.clear();
    wrapped != lines(&plain)
}

/// How to tell whether a text has something a text item does not keep.
enum Has {
    /// From one of its type objects, or a group or layer around one.
    Object(fn(&Node) -> bool),
    /// From all of its frames in the document, in order.
    Text(fn(&Document, &[&Node]) -> bool),
}

/// All that a text item does not keep, in the words of a message. Attributes are a URL, a note, an
/// image map, SVG events and the like.
const LOSSES: [(&str, Has); 9] = [
    ("effects", Has::Object(|n| appearances(n).any(|a| !a.effects.is_empty() || a.items.iter().any(|i| !i.effects().is_empty())))),
    ("transparency", Has::Object(has_transparency)),
    ("fills", Has::Object(|n| paint_rows(n).any(AppearanceItem::is_fill))),
    ("strokes", Has::Object(|n| paint_rows(n).any(|i| !i.is_fill()))),
    ("perspective", Has::Object(|n| n.extras().perspective.is_some())),
    ("flow around wrap objects", Has::Text(flows_around)),
    ("text wrap", Has::Object(|n| n.extras().wrap.is_some())),
    ("slice options", Has::Object(|n| n.extras().slice.is_some())),
    ("attributes (such as a URL or note)", Has::Object(|n| n.extras().attrs.as_deref().is_some_and(|attrs| *attrs != ObjectAttributes::default()))),
];

/// The names of all that a text item does not keep, as `library.add` and Save list them.
pub const TEXT_ITEM_LOSSES: [&str; LOSSES.len()] = {
    let mut names = [""; LOSSES.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = LOSSES[i].0;
        i += 1;
    }
    names
};

/// Which of the [`LOSSES`] `nodes` have: the type objects of a text, in the order of its frames, with
/// or without the groups and layers around them.
fn left_behind(doc: &Document, nodes: &[&Node]) -> Vec<&'static str> {
    let _fonts = (!doc.composite_fonts.is_empty()).then(|| FontDb::global().lend_document_composite_fonts(&doc.composite_fonts));
    let frames: Vec<&Node> = nodes.iter().copied().filter(|n| matches!(n.kind, NodeKind::Text(_))).collect();
    let lost = |has: &Has| match has {
        Has::Object(has) => nodes.iter().any(|n| has(n)),
        Has::Text(has) => has(doc, &frames),
    };
    LOSSES.iter().filter(|(_, has)| lost(has)).map(|(name, _)| *name).collect()
}

/// `parts` as a list in a sentence: "a", "a and b", "a, b and c".
fn listed(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What `library.add` answers when the text item leaves something of its type objects `nodes` behind
/// ([`left_behind`]). For text in several frames, the warning advises adding all of them as a graphic.
fn loss_warning(doc: &Document, nodes: &[&Node]) -> Option<String> {
    let parts = left_behind(doc, nodes);
    if parts.is_empty() {
        return None;
    }
    let lost = listed(&parts);
    Some(if parts.contains(&"flow around wrap objects") {
        if nodes.len() == 1 {
            format!(
                "The text item does not keep its object's {lost}. Add it together with the wrap objects as a graphic to keep its look and settings."
            )
        } else {
            format!(
                "The text item does not keep its object's {lost}. Add all frames of the text together with the wrap objects as a graphic to keep its look and settings."
            )
        }
    } else if nodes.len() == 1 {
        format!("The text item does not keep its object's {lost}. Add it as a graphic to keep its look and settings.")
    } else {
        format!("The text item does not keep its object's {lost}. Add all frames of the text as a graphic to keep its look and settings.")
    })
}

/// The type `library.add` adds, and a warning of what it leaves behind of its object ([`loss_warning`]):
/// the characters the Type tool has selected, as point type, or the type object `ids` or the
/// selection names (the one being edited at a caret, or with all its characters selected). Several
/// frames of one threaded text add the whole text in the shape of its first frame. Effects, the
/// object's own appearance and the paint of a type path stay behind, and so do its perspective, text
/// wrap, flow around wrap objects, slice options and attributes.
pub(super) fn text_of(s: &mut Session, p: &Value, cmd: &str) -> Result<(LibraryText, Option<String>)> {
    let given = ids_param(p, "ids", cmd)?;
    let editing = if given.is_none() { editing_range(s)? } else { None };
    let story = if editing.is_some() { editing_story(s) } else { vec![] };
    let st = s.doc()?;
    // The item is measured in its fonts: names still as the document's file gave them are looked up in
    // a copy.
    let mut found = Cow::Borrowed(&*st.doc);
    if !found.unresolved_fonts.is_empty() {
        let _fonts = vectorcraft_text::FontWait::current().waiting().enter();
        Session::resolve_fonts_if_read(found.to_mut());
    }
    let doc = &*found;
    let mut ids = match (given, editing) {
        (Some(ids), _) => ids,
        (None, Some(_)) if !story.is_empty() => story.clone(),
        (None, Some((id, ..))) => vec![id],
        (None, None) => st.selection.objects.clone(),
    };
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    let one = || bad(cmd, "a text item holds one text: select one type object, or frames of one threaded text");
    let first = *ids.first().ok_or_else(one)?;
    for id in &ids {
        if text_in(doc, *id)?.is_none() {
            return Err(one());
        }
    }
    // Several frames add the whole text, those of its frames that are not named too.
    let frames = if ids.len() > 1 { doc.story_of(first) } else { vec![first] };
    if !ids.iter().all(|id| frames.contains(id)) {
        return Err(one());
    }
    let warning = loss_warning(doc, &frames.iter().filter_map(|id| doc.node(*id)).collect::<Vec<_>>());
    let source = text_in(doc, first)?.ok_or_else(one)?;
    let empty = || bad(cmd, "the type has no characters");
    let picked = editing.filter(|_| story.is_empty()).map(|(_, a, b)| {
        let len = edit::runs_len(&source.runs);
        (a.min(b).min(len), a.max(b).min(len), len)
    });
    let (t, name) = match picked {
        Some((a, b, len)) if a < b && b - a < len => {
            let copied = Clipboard::of_type_in(doc, Some(st), first, Some(a..b)).ok_or_else(empty)?;
            let mut t = only_text(copied.nodes).ok_or_else(empty)?;
            t.vertical = source.vertical;
            (t, None)
        }
        _ if ids.len() > 1 => {
            let head = frames.first().copied().unwrap_or(first);
            (threaded_text(doc, head).ok_or_else(empty)?, doc.node(head).and_then(|n| n.name.clone()))
        }
        _ => (source.clone(), doc.node(first).and_then(|n| n.name.clone())),
    };
    if !has_characters(&t) {
        return Err(empty());
    }
    let name = item_name(name.as_deref(), &t);
    Ok((stored_text(doc, t, name, cmd)?, warning))
}

/// All the text of the thread that starts with frame `head` of `doc`, in the shape of that frame;
/// `None` when it has no characters.
fn threaded_text(doc: &Document, head: NodeId) -> Option<TextObject> {
    let mut t = text_in(doc, head).ok()??.clone();
    // Only the characters of the copy are taken, so it needs no source document.
    let all = Clipboard::of_type_in(doc, None, head, None)?.type_range?;
    let all = t.fragment_from_document((*all).clone());
    t.runs = all.runs;
    t.ruby = all.ruby;
    t.set_paragraph_styles(all.paras);
    t.file_fonts = None;
    Some(t)
}

/// Type `t` of `doc` as the text item called `name`, without what the type has from its place in the
/// document and without the paint of its path.
fn stored_text(doc: &Document, mut t: TextObject, name: String, cmd: &str) -> Result<LibraryText> {
    t.set_first_para_continues(false);
    t.polytonic_ends = Default::default();
    t.list_count = 0;
    t.list_level_counts.clear();
    t.wrap.clear();
    t.type_path_paint = None;
    measure(doc, &mut t);
    let mut kept = Clipboard::gather(doc, vec![Node::new(NodeId(1), NodeKind::Text(Box::new(t)))]);
    kept.source_profiles = Some(super::super::colormgmt::effective_profiles(doc));
    let art = stored_art(&kept, &[], doc.color_mode, "the type draws nothing", cmd)?;
    Ok(LibraryText { name, data: art.data, thumbnail: art.thumbnail })
}

/// Whether type `t` has characters.
fn has_characters(t: &TextObject) -> bool {
    t.runs.iter().any(|r| !r.text.is_empty())
}

/// Whether `doc` is what a library keeps of a text item: one type object with characters.
pub(super) fn is_text_item(doc: &Document) -> bool {
    only_text(Clipboard::from_document(doc).nodes).is_some_and(|t| has_characters(&t))
}

/// The text of `doc`, which `library.editText` opened, as the text item called `name`, with a note
/// in `warnings` for each thing the item does not keep. The document must hold one text: a type
/// object, or the frames of one threaded text. Guides, type without characters and the groups and
/// layers around the text do not count.
pub(super) fn edited_text(doc: &Document, name: String, warnings: &mut Vec<String>, cmd: &str) -> Result<LibraryText> {
    let mut texts = vec![];
    let mut other = false;
    doc.walk(|n| match &n.kind {
        // The members of a compound path or an Intertwine group count: they can all be guides.
        NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } | NodeKind::Intertwine { .. } => {}
        NodeKind::Text(t) => {
            if has_characters(t) {
                texts.push(n.id);
            }
        }
        _ => other |= !n.is_guide(),
    });
    let first = *texts.first().ok_or_else(|| bad(cmd, "the text item has no characters: type some before saving it"))?;
    let frames = doc.story_of(first);
    if other || texts.iter().any(|id| !frames.contains(id)) {
        return Err(bad(cmd, "a text item holds one text: delete the other objects, or save the document to a file of its own"));
    }
    // The frames of the text with the groups and layers they are in.
    let around: Vec<&Node> = frames.iter().filter_map(|id| doc.ancestry(*id)).flatten().filter_map(|id| doc.node(id)).collect();
    let lost = left_behind(doc, &around);
    let shown = |n: &Node| n.visible && !matches!(n.kind, NodeKind::Layer { template: true, .. } | NodeKind::Layer { printable: false, .. });
    let hidden = !around.iter().all(|n| shown(n));
    let head = frames.first().copied().unwrap_or(first);
    let t = if frames.len() > 1 { threaded_text(doc, head) } else { text_in(doc, head)?.cloned() };
    let t = t.ok_or_else(|| bad(cmd, "the text item has no characters: type some before saving it"))?;
    if !lost.is_empty() {
        let lost = listed(&lost);
        warnings.push(format!("the text item does not keep the {lost} of its object, groups and layers"));
    }
    if hidden {
        warnings.push("the text, which is hidden or does not print in the document, shows and prints as a text item".into());
    }
    document_notes(doc, "text item", warnings);
    stored_text(doc, t, name, cmd)
}

/// `library.use` of the text item `data` (`{data}`), as its `place` param says.
pub(super) fn use_text(s: &mut Session, p: &Value, data: &Value) -> Result<Value> {
    const C: &str = "library.use";
    let place = text_param(p, "place", C)?.unwrap_or("copy");
    if !matches!(place, "copy" | "withoutStyles" | "inline") {
        return Err(bad(C, "`place` must be copy, withoutStyles or inline"));
    }
    let damaged = || bad(C, "the library item is damaged");
    let bytes = data.get("data").and_then(Value::as_str).and_then(vectorcraft_format::base64_decode).ok_or_else(damaged)?;
    let vectorcraft_format::NativeFile { mut doc, depth_notes: mut read_warnings, .. } =
        vectorcraft_format::load_file(&bytes).map_err(|e| bad(C, format!("the text can't be read: {e}")))?;
    let mut rewrapped_designs = BTreeSet::new();
    read_warnings.extend(measure_all(&mut doc, Some(&mut rewrapped_designs)));
    let mut t = only_text(Clipboard::from_document(&doc).nodes).ok_or_else(damaged)?;
    if t.runs.iter().all(|r| r.text.is_empty()) {
        return Err(damaged());
    }
    // Measured in the fonts it is placed with, for the center it is placed on.
    let plain = if place == "withoutStyles" {
        let into = &s.doc()?.doc;
        let plain = PlainType::of(into).at_document_size();
        strip_styles(&mut t, &plain);
        measure(into, &mut t);
        Some(Arc::new(plain))
    } else {
        measure(&doc, &mut t);
        None
    };
    let mut kept = Clipboard::gather(&doc, vec![Node::new(NodeId(1), NodeKind::Text(Box::new(t)))]);
    kept.rewrapped_designs = rewrapped_designs;
    kept.read_warnings = read_warnings;
    kept.unformatted = plain;
    let mut r = if place == "inline" {
        place_inline(s, p, &kept)?
    } else {
        let center = place_center(s, p)?;
        super::super::edit::place_clip(s, &kept, center)?
    };
    r["kind"] = json!("text");
    Ok(r)
}

/// Put the text of `kept`, its formatting and the styles and other resources it uses included, into
/// a type object: `id` at `start`..`end`, else the one the Type tool edits, over its selection or at
/// its caret, which the journal records as `selectedText` for a replay. The range is replaced and the caret goes after the text. The text takes the scale of
/// the object, so it keeps its size in the document. While the Type tool edits another frame of the same threaded text,
/// text put in at a caret moves the tool's caret with the characters around it ([`keep_editing_place`]).
fn place_inline(s: &mut Session, p: &Value, kept: &Clipboard) -> Result<Value> {
    const C: &str = "library.use";
    let recorded = crate::cmd::given(p, "selectedText").cloned();
    if recorded.as_ref().is_some_and(|r| ["id", "start", "end"].iter().any(|k| r.get(*k).and_then(Value::as_u64).is_none())) {
        return Err(bad(C, "`selectedText` must be {id, start, end, clear?}"));
    }
    let p = recorded.as_ref().unwrap_or(p);
    let scope = selection_scope(s);
    let id = object_param(p, "id", C)?
        .or(scope.map(|(id, ..)| id))
        .ok_or_else(|| bad(C, "put the Type tool's caret in a type object first, or give `id`"))?;
    text_ref(s, id)?;
    let (start, end) = (offset_given(p, "start", C)?, offset_given(p, "end", C)?);
    let caret = scope.filter(|(edited, ..)| *edited == id);
    let ranged = start.is_some() || end.is_some();
    let clear = match caret {
        // After Select All in threaded text the whole text is replaced.
        Some((.., true)) if !ranged && crate::cmd::given(p, "clear").is_none() => {
            super::super::threads::story_of(&s.doc()?.doc, id).into_iter().filter(|f| *f != id).collect()
        }
        _ => clear_param(s, p, id, C)?,
    };
    kept.check_paste_masks(s.doc()?, 1)?;
    // Typing in progress is an undo step of its own.
    if super::super::edit::typing_in_progress(s) {
        s.set_tool_option("commitTyping", &Value::Bool(true));
        super::super::edit::settle_interaction(s)?;
    }
    let len = edit::runs_len(&text_ref(s, id)?.runs);
    let (a, b) = match (start, end) {
        (None, None) => caret.map_or((len, len), |(_, a, b, _)| (a, b)),
        (a, b) => {
            let either = a.or(b).unwrap_or(len);
            (a.unwrap_or(either), b.unwrap_or(either))
        }
    };
    let (a, b) = (a.min(b).min(len), a.max(b).min(len));
    if caret.is_some() && recorded.is_none() {
        // A replay has no Type tool to read the place from; an action leaves it out.
        let mut place = json!({ "id": id.0, "start": a, "end": b });
        if !clear.is_empty() {
            place["clear"] = json!(clear.iter().map(|f| f.0).collect::<Vec<_>>());
        }
        s.note_journal("selectedText", place);
    }
    let choices = SwatchChoices::parse(INLINE_LABEL, &json!({}))?;
    let (converted, _) = super::super::colormgmt::paste_profiles(kept, &s.doc()?.doc, None, true, false);
    let kept = converted.as_ref().unwrap_or(kept);
    // Where the text of `id` starts in its story once the frames in `clear` are empty.
    let frames = super::super::panelcmds::story_frames(s, id);
    let story_start: usize = frames.iter().take_while(|(f, _)| *f != id).filter(|(f, _)| !clear.contains(f)).map(|(_, n)| n).sum();
    let elsewhere = if a == b && clear.is_empty() { editing_elsewhere(s, id, &frames) } else { None };
    let (at, warnings) = s.edit(INLINE_LABEL, |d, _| {
        let mut imported = kept.try_import_into(d, &choices, false)?;
        let _fonts = (!d.composite_fonts.is_empty()).then(|| FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        imported.lay_out_added(d, &mut super::super::textwrap::AddedWrap::new());
        let mut node = kept.nodes.first().cloned().ok_or_else(|| bad(C, "the library item is damaged"))?;
        imported.apply(&mut node, d);
        let NodeKind::Text(text) = &node.kind else { return Err(bad(C, "the library item is damaged")) };
        let copied = text.fragment_to_document(edit::copy_range(text, 0, usize::MAX));
        for other in &clear {
            let t = text_mut(d, *other).ok_or(EngineError::NoNode(*other))?;
            let len = edit::runs_len(&t.runs);
            edit::replace_text(t, 0, len, "", None);
            refresh_bounds(t);
        }
        // The last paragraph goes on in the later frames of the story, unless their text went.
        let later = d.story_of(id).into_iter().skip_while(|f| *f != id).skip(1).filter_map(|f| match &d.node(f)?.kind {
            NodeKind::Text(t) => Some(&**t),
            _ => None,
        });
        let continues = vectorcraft_text::thread::joins_later(later);
        let styles = TypeStyles::of(d);
        let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
        let near = if a == b { a.saturating_sub(1) } else { a };
        let copied = t.fragment_from_document_at(copied, near);
        let around = edit::ParagraphEdit::of(t, a, b);
        let at = edit::paste_range(t, a, b, &copied, continues);
        around.follow(t, at, false, &styles);
        refresh_bounds(t);
        let mut warnings = Vec::new();
        for warning in kept.read_warnings.iter().cloned().chain(imported.warnings) {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        Ok((at, warnings))
    })?;
    if let Some(editing) = elsewhere {
        keep_editing_place(s, id, editing, &frames, (story_start + a, at.saturating_sub(a)));
    }
    // Threaded text flows on in the edit: the caret goes to the frame its place is in.
    let at = story_start + at;
    let (frame, local) = story_place(s, id, at);
    if caret.is_some() {
        super::super::panelcmds::select_story_range(s, id, at, at)?;
    } else if recorded.is_some() {
        // A replay selects the frame the caret went to.
        super::super::panelcmds::keep_changed_selection(s, id, at.saturating_sub(1), 1, false)?;
    }
    let mut out = json!({ "id": frame.0, "caret": local });
    super::Imported::warn(&warnings, &mut out);
    Ok(out)
}

/// The frame the Type tool edits, its anchor and its caret, when that is another of the `frames` of the story of `id`.
/// `None` after Select All in threaded text, whose selection is no range in one frame.
fn editing_elsewhere(s: &Session, id: NodeId, frames: &[(NodeId, usize)]) -> Option<(NodeId, usize, usize)> {
    let (edited, start, end, story) = selection_scope(s)?;
    if edited == id || story || !frames.iter().any(|(f, _)| *f == edited) {
        return None;
    }
    let options = s.tool_options();
    let at = |k: &str| options.get(k).and_then(Value::as_u64);
    Some(if at("anchor") > at("caret") { (edited, end, start) } else { (edited, start, end) })
}

/// After `len` bytes went into the story of `id` at its byte `put`, the anchor and caret of `editing`
/// ([`editing_elsewhere`]) move with the characters around them, from their places in the frames as they were
/// (`before`). The Type tool goes on editing the same frame, so the selection stays as it is: a place whose
/// characters flowed out of that frame goes to the frame's nearer end.
fn keep_editing_place(
    s: &mut Session,
    id: NodeId,
    (edited, anchor, caret): (NodeId, usize, usize),
    before: &[(NodeId, usize)],
    (put, len): (usize, usize),
) {
    let after = super::super::panelcmds::story_frames(s, id);
    let start_of = |frames: &[(NodeId, usize)]| frames.iter().take_while(|(f, _)| *f != edited).map(|(_, n)| n).sum::<usize>();
    let (old_start, start) = (start_of(before), start_of(&after));
    let held = after.iter().find(|(f, _)| *f == edited).map_or(0, |(_, n)| *n);
    let last = anchor.max(caret);
    let moved = |at: usize| {
        // Text put in right after the selected characters stays out of the selection.
        let after_range = anchor != caret && at == last;
        let at = old_start + at;
        let passes = if after_range { put < at } else { put <= at };
        (if passes { at + len } else { at }).saturating_sub(start).min(held)
    };
    s.set_tool_option("select", &json!({"start": moved(anchor), "end": moved(caret)}));
}

/// The frame that holds byte `at` of the story of type object `id`, and the byte's place in it. A
/// byte between two frames is in `id` when that is one of them, else in the first, as
/// [`select_story_range`](super::super::panelcmds::select_story_range) puts the caret.
fn story_place(s: &Session, id: NodeId, at: usize) -> (NodeId, usize) {
    let (mut start, mut found) = (0, None);
    for (frame, len) in super::super::panelcmds::story_frames(s, id) {
        if (start..=start + len).contains(&at) && (found.is_none() || frame == id) {
            found = Some((frame, at - start));
        }
        start += len;
    }
    found.unwrap_or((id, at))
}

/// The type object `id` of `d`; `None` when it is another object, an error when there is none.
fn text_in(d: &Document, id: NodeId) -> Result<Option<&TextObject>> {
    Ok(match &d.node(id).ok_or(EngineError::NoNode(id))?.kind {
        NodeKind::Text(t) => Some(t),
        _ => None,
    })
}

/// The type of `nodes` when they are one type object.
fn only_text(nodes: Vec<Node>) -> Option<TextObject> {
    let mut nodes = nodes.into_iter();
    match (nodes.next().map(|n| n.kind), nodes.next()) {
        (Some(NodeKind::Text(t)), None) => Some(*t),
        _ => None,
    }
}

/// Measure all the type of `d`, the document of a library item, in the fonts `d` holds: a file does
/// not keep its measurements. Return warnings and optionally record designs whose wrap changed.
pub(super) fn measure_all(d: &mut Document, rewrapped_designs: Option<&mut BTreeSet<String>>) -> Vec<String> {
    let fonts = d.composite_fonts.clone();
    let _fonts = FontDb::global().lend_document_composite_fonts(&fonts);
    Session::measure_and_wrap_text(d, false, rewrapped_designs)
}

/// Lay out `t`, type of `d`, in the composite fonts `d` holds.
fn measure(d: &Document, t: &mut TextObject) {
    let _fonts = (!d.composite_fonts.is_empty()).then(|| FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
    refresh_bounds(t);
}

/// Give all the text of `t` the attributes `plain`, but for its paints ([`PlainType::unpainted`]), and
/// no styles, with Dynamic Text, which sets the sizes of the characters, off. In a scaled object they
/// show at the size of `plain`. Its inline symbols and ruby stay.
fn strip_styles(t: &mut TextObject, plain: &PlainType) {
    let mut f = t.fragment_to_document(edit::copy_range(t, 0, usize::MAX));
    let mut runs: Vec<TextRun> = vec![];
    for r in f.runs {
        match runs.last_mut() {
            Some(last) if last.inline.is_none() && r.inline.is_none() => last.text.push_str(&r.text),
            _ => runs.push(TextRun { style: plain.unpainted(), ..r }),
        }
    }
    f.runs = runs;
    f.paras = vec![plain.para.clone()];
    // In a scaled object the attributes are stored so that they show at the sizes of `plain`.
    let f = t.fragment_from_document(f);
    t.runs = f.runs;
    t.ruby = f.ruby;
    t.set_all_paras(f.paras.into_iter().next().unwrap_or_default());
    t.dynamic_text = false;
    t.file_fonts = None;
}

/// The name of the item of type `t`: its object's `name`, else its first line that shows something,
/// up to [`NAME_CHARS`] characters, else "Text".
fn item_name(name: Option<&str>, t: &TextObject) -> String {
    let words = |line: &str| {
        let shown = line.chars().filter(|c| *c != INLINE_CHAR).map(|c| if c.is_control() { ' ' } else { c });
        shown.collect::<String>().trim().to_string()
    };
    let text = t.plain_text();
    let line = || text.split(['\n', '\u{2028}']).map(words).find(|l| !l.is_empty()).map(|l| l.chars().take(NAME_CHARS).collect::<String>());
    let mut name = name.map(words).filter(|n| !n.is_empty()).or_else(line).unwrap_or_else(|| DEFAULT_TEXT.to_string());
    clip(&mut name);
    name
}
