//! Text items of a library: type kept with its character and paragraph styles, placed as an object
//! of its own with them or without any formatting, or put into the text of a type object.
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/add-and-use-text-and-character-styles-in-libraries.html>

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::text::INLINE_CHAR;
use vectorcraft_doc::{CharStyle, Document, Knockout, Node, NodeId, NodeKind, ParaStyle, TextObject, TextRun};
use vectorcraft_text::{FontDb, edit};

use super::super::clipboard::SwatchChoices;
use super::super::textedit::{clear_param, editing_range, editing_story, offset_given, selection_scope, text_mut, text_ref};
use super::super::typecmd::refresh_bounds;
use super::super::{EngineError, Result, Session, bad, ids_param, object_param, text_param};
use super::{DEFAULT_TEXT, LibraryText, clip, document_notes, place_center, stored_art};
use crate::Clipboard;

/// Characters of the type an item is named after.
const NAME_CHARS: usize = 32;
/// The undo step of text put into type.
const INLINE_LABEL: &str = "Place Inline";

/// What `library.add` answers when a text item leaves an object's look behind.
pub(super) const LOSES_LOOK: &str =
    "The text was added without its object's effects, transparency, fills and strokes. Add it as a graphic to keep them.";

/// Whether type object `n`, or a group or layer around one, has a look that a text item does not keep.
fn has_look(n: &Node) -> bool {
    let type_path = matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_ref().is_some_and(|a| !a.items.is_empty()));
    let look = &n.appearance;
    let transparency = n.opacity != 1.0
        || n.blend != BlendMode::Normal
        || n.isolate
        || n.knockout != Knockout::Neutral
        || n.knockout_shape
        || n.extras().mask.is_some();
    type_path || transparency || !look.items.is_empty() || !look.effects.is_empty()
}

/// Whether `n` is on a perspective plane or has attributes of its own (a URL, a note, an image map,
/// SVG events), which a text item does not keep.
fn has_attributes(n: &Node) -> bool {
    n.extras().perspective.is_some() || n.extras().attrs.is_some()
}

/// The type `library.add` adds, and whether it leaves a look of its object behind ([`has_look`]):
/// the characters the Type tool has selected, as point type, or the type object `ids` or the
/// selection names (the one being edited at a caret, or with all its characters selected). Several
/// frames of one threaded text add the whole text in the shape of its first frame. Effects, the
/// object's own appearance and the paint of a type path stay behind.
pub(super) fn text_of(s: &mut Session, p: &Value, cmd: &str) -> Result<(LibraryText, bool)> {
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
    let loses_look = ids.iter().filter_map(|id| doc.node(*id)).any(has_look);
    let source = text_in(doc, first)?.ok_or_else(one)?;
    let empty = || bad(cmd, "the type has no characters");
    let picked = editing.filter(|_| story.is_empty()).map(|(_, a, b)| {
        let len = edit::runs_len(&source.runs);
        (a.min(b).min(len), a.max(b).min(len), len)
    });
    let (t, name) = match picked {
        Some((a, b, len)) if a < b && b - a < len => {
            let copied = Clipboard::of_type_in(doc, st.uid, first, Some(a..b)).ok_or_else(empty)?;
            let mut t = only_text(copied.nodes).ok_or_else(empty)?;
            t.vertical = source.vertical;
            (t, None)
        }
        _ if ids.len() > 1 => {
            let frames = doc.story_of(first);
            if !ids.iter().all(|id| frames.contains(id)) {
                return Err(one());
            }
            let head = frames.first().copied().unwrap_or(first);
            (threaded_text(doc, head).ok_or_else(empty)?, doc.node(head).and_then(|n| n.name.clone()))
        }
        _ => (source.clone(), doc.node(first).and_then(|n| n.name.clone())),
    };
    if !has_characters(&t) {
        return Err(empty());
    }
    let name = item_name(name.as_deref(), &t);
    Ok((stored_text(doc, t, name, cmd)?, loses_look))
}

/// All the text of the thread that starts with frame `head` of `doc`, in the shape of that frame;
/// `None` when it has no characters.
fn threaded_text(doc: &Document, head: NodeId) -> Option<TextObject> {
    let mut t = text_in(doc, head).ok()??.clone();
    // Only the characters of the copy are taken, so it needs no source document.
    let all = Clipboard::of_type_in(doc, 0, head, None)?.type_range?;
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
    t.first_para_continues = false;
    t.first_para_lead = None;
    t.list_count = 0;
    t.list_level_counts.clear();
    t.wrap.clear();
    t.type_path_paint = None;
    measure(doc, &mut t);
    let kept = Clipboard::gather(doc, vec![Node::new(NodeId(1), NodeKind::Text(Box::new(t)))]);
    let art = stored_art(&kept, doc.color_mode, "the type draws nothing", cmd)?;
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
    // The text's own look and that of the groups and layers it is in.
    let around: Vec<&Node> = frames.iter().filter_map(|id| doc.ancestry(*id)).flatten().filter_map(|id| doc.node(id)).collect();
    let look = around.iter().any(|n| has_look(n));
    let attributes = around.iter().any(|n| has_attributes(n));
    let shown = |n: &Node| n.visible && !matches!(n.kind, NodeKind::Layer { template: true, .. } | NodeKind::Layer { printable: false, .. });
    let hidden = !around.iter().all(|n| shown(n));
    let head = frames.first().copied().unwrap_or(first);
    let t = if frames.len() > 1 { threaded_text(doc, head) } else { text_in(doc, head)?.cloned() };
    let t = t.ok_or_else(|| bad(cmd, "the text item has no characters: type some before saving it"))?;
    if look {
        warnings.push("the text item does not keep the effects, transparency, fills and strokes of its object, groups and layers".into());
    }
    if attributes {
        warnings.push("the text item does not keep the perspective and attributes, such as a URL or note, of its object, groups and layers".into());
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
    let mut doc = vectorcraft_format::load(&bytes).map_err(|e| bad(C, format!("the text can't be read: {e}")))?;
    let mut rewrapped_designs = BTreeSet::new();
    let read_warnings = measure_all(&mut doc, Some(&mut rewrapped_designs));
    let mut t = only_text(Clipboard::from_document(&doc).nodes).ok_or_else(damaged)?;
    if t.runs.iter().all(|r| r.text.is_empty()) {
        return Err(damaged());
    }
    // Measured in the fonts it is placed with, for the center it is placed on.
    let plain = place == "withoutStyles";
    if plain {
        strip_styles(&mut t);
        measure(&s.doc()?.doc, &mut t);
    } else {
        measure(&doc, &mut t);
    }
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
        let t = text_mut(d, id).ok_or(EngineError::NoNode(id))?;
        let near = if a == b { a.saturating_sub(1) } else { a };
        let copied = t.fragment_from_document_at(copied, near);
        let at = edit::paste_range(t, a, b, &copied, continues);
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

/// Give all the text of `t` the default character and paragraph attributes and no styles, with
/// Dynamic Text, which sets the sizes of the characters, off. In a scaled object they show at the
/// default size. Its inline symbols and ruby stay.
fn strip_styles(t: &mut TextObject) {
    let mut f = t.fragment_to_document(edit::copy_range(t, 0, usize::MAX));
    let mut runs: Vec<TextRun> = vec![];
    for r in f.runs {
        match runs.last_mut() {
            Some(last) if last.inline.is_none() && r.inline.is_none() => last.text.push_str(&r.text),
            _ => runs.push(TextRun { style: CharStyle::default(), ..r }),
        }
    }
    f.runs = runs;
    f.paras = vec![ParaStyle::default()];
    // In a scaled object the attributes are stored so that they show at the default sizes.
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
