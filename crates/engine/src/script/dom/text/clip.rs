//! `app.copy()`, `app.cut()` and `app.paste()` while text of the active document is selected, by the
//! script or by the person before the run ([`super::selection`]), by the rules of Copy, Cut and
//! Paste in the Type tool. The help page <https://ai-scripting.docsforadobe.dev/jsobjref/Application/>
//! says only that they copy and cut the current selection to the clipboard and paste the clipboard
//! into the document.
//!
//! VectorCraft's own rules, which the help page does not state:
//! - Copy takes the selected characters with their character and paragraph attributes. Cut takes
//!   them out of the text too, and leaves an insertion point there. At an insertion point both do
//!   nothing, and the clipboard keeps what it holds.
//! - Paste puts the clipboard's text in place of the selected characters, or at the insertion
//!   point, and leaves an insertion point after it. Text that was copied as characters keeps its
//!   attributes, unless the `pasteTextFormatting` preference is `plain`. With `plain`, and for the
//!   text of type that was copied as objects, the pasted text takes the attributes of the text it
//!   is put into and has no inline graphics, and nothing is pasted when no text is left.
//! - A pasted paragraph that joins text already there takes that paragraph's attributes, by the
//!   rules of [`edit::paste_range`]. Ruby is copied only with all the characters it is over.
//! - Text copied from another document that keeps its attributes brings the symbols of its inline
//!   graphics, patterns, swatches, character and paragraph styles, composite fonts and Kinsoku sets
//!   it uses, by the rules of `edit.paste`, as in the Type tool (`text.paste`). Text pasted into the
//!   document it was copied from does too when the document has lost one of them since.
//! - A text range that starts or ends at the insertion point does not take the pasted text in.
//! - The clipboard holds one copy, the last one. Art other than type, artboards and ruler guides
//!   are pasted as `edit.paste` does, which ends the text selection.
//! - Cut and Paste refuse a whole story when one of the text frames that hold its text is hidden,
//!   locked or on a locked artboard.
//! - An insertion point that would be in a text frame that cannot be selected is at the start or
//!   the end of the text of the frame that was edited.
//! - The current layer, the highlighted Layers panel rows and the default fill and stroke stay as
//!   they are when the insertion point comes to be in another text frame, which is then selected in
//!   place of the one before.

use std::collections::HashSet;

use serde_json::json;
use vectorcraft_doc::TypeFragment;
use vectorcraft_doc::text::INLINE_CHAR;
use vectorcraft_js::HostError;
use vectorcraft_text::edit;

use super::super::{Host, Item, edit_item, ends_run, restore_layer, with_doc};
use super::edits::{Whole, copied, note, pasted, whole};
use super::selection::{Others, Picked, Reach, current, hold};
use super::threads::spans_of;
use super::{How, STALE_RANGE, refuse_protected, text_of};
use crate::{Clipboard, NodeId};

type Done<T> = std::result::Result<T, HostError>;

/// The text that takes the place of the selected characters.
enum With {
    /// Text that takes the attributes of the text around it.
    Plain(String),
    /// Text with its own attributes, at the size it has in the document.
    Styled(TypeFragment),
    /// The clipboard's characters, which are this text, with the resources they use (`text.paste`).
    Clipboard(String),
}

/// The selected text of the active document.
fn picked(h: &Host) -> Done<Option<Picked>> {
    let uid = h.session.borrow().active().map(|st| st.uid);
    uid.map_or(Ok(None), |uid| current(h, uid))
}

/// The selected characters as a Copy in the Type tool takes them, charged to the run by their
/// length. `None` at an insertion point.
fn taken(h: &Host, q: &Picked) -> Done<Option<Clipboard>> {
    h.charge_call((q.place.end - q.place.start) as u64)?;
    Ok(with_doc(h, q.place.whole.item.doc, |_, st| match q.reach {
        Reach::Frame { frame, start, end } => Clipboard::of_type(st, frame, Some(start..end)),
        Reach::Story { frame, .. } => Clipboard::of_type(st, frame, None),
    }))
}

/// Puts `clip` on the clipboard, which counts as a Copy of the run.
fn fill(h: &Host, clip: Clipboard) {
    let mut s = h.session.borrow_mut();
    s.clipboard = clip;
    s.note_copy();
    h.copied.set(true);
    h.copy_svg_refused.set(s.clipboard_svg_refused());
}

/// Selects the insertion point at byte `at` of the text of `w`'s story: in the text frame `w` is
/// the text of while it holds that place, else in the frame of the character before it. When that
/// frame cannot be selected, the insertion point is at the end of the text of `edited` that is
/// nearer to the place. The current layer, the highlighted Layers panel rows and the default fill
/// and stroke stay as they are when the insertion point comes to be in another frame.
fn caret(h: &Host, w: &Whole, at: usize, edited: Item) -> Done<()> {
    let (layer, rows) = with_doc(h, w.item.doc, |_, st| (st.active_layer, st.highlighted_rows()));
    let mut now = whole(h, w.item, w.story)?;
    if !now.story && !(now.before..=now.before + now.index.text.len()).contains(&at) {
        now = whole(h, w.item, true)?;
    }
    // Selecting a frame loads its paints as the default ones.
    let paint = h.session.borrow().paint.clone();
    let held = match hold(h, &now, at, at, Others::Follow) {
        Err(e) if !ends_run(&e) => whole(h, edited, false).and_then(|last| {
            let at = at.clamp(last.before, last.before + last.index.text.len());
            hold(h, &last, at, at, Others::Follow)
        }),
        held => held,
    };
    h.session.borrow_mut().paint = paint;
    held?;
    restore_layer(h, w.item.doc.uid, layer, &rows)
}

/// Puts `with` in place of the selected characters with one `text.editRange` or `text.paste`, and
/// leaves an insertion point after it. Text with its own attributes that is in the place already is
/// not edited.
fn replace(h: &Host, q: &Picked, with: With) -> Done<()> {
    let w = &q.place.whole;
    let doc = w.item.doc;
    let (frame, a, b, others) = match q.reach {
        Reach::Frame { frame, start, end } => (frame, start, end, Vec::new()),
        Reach::Story { frame, end } => {
            let spans = with_doc(h, doc, |_, st| spans_of(st, &w.frames));
            let others: Vec<NodeId> = spans.into_iter().filter(|&(f, x, y)| f != frame && x < y).map(|(f, ..)| f).collect();
            (frame, 0, end, others)
        }
    };
    for id in std::iter::once(frame).chain(others.iter().copied()) {
        refuse_protected(h, Item { doc, id }, "TextFrame")?;
    }
    let inserted = match &with {
        With::Plain(text) | With::Clipboard(text) => text.clone(),
        With::Styled(f) => f.text(),
    };
    let command = if matches!(with, With::Clipboard(_)) { "text.paste" } else { "text.editRange" };
    // The whole story, put back over itself.
    let same = !others.is_empty() && matches!(&with, With::Styled(f) if *f == copied(h, &q.place));
    let clear: Vec<u64> = others.iter().map(|f| f.0).collect();
    let step = with_doc(h, doc, |_, st| match with {
        With::Styled(f) => pasted(st, &w.frames, frame, (a, b), f, &others),
        With::Plain(text) => {
            let t = text_of(st, frame)?;
            let mut after = t.clone();
            edit::replace_text(&mut after, a, b, &text, None);
            Some((json!({"id": frame.0, "start": a, "end": b, "insert": text, "clear": clear}), !others.is_empty() || after != *t))
        }
        With::Clipboard(_) => Some((json!({"id": frame.0, "start": a, "end": b, "clear": clear}), true)),
    });
    let (params, changed) = step.ok_or_else(|| HostError::Error(STALE_RANGE.into()))?;
    let edited = Item { doc, id: frame };
    if changed && !same {
        // Pasted text can flow into the later frames of a story.
        let type_now = || with_doc(h, doc, |_, st| w.frames.iter().map(|f| text_of(st, *f).cloned()).collect::<Option<Vec<_>>>());
        // `text.paste` alone knows whether the type changes.
        let was = (command == "text.paste" && others.is_empty()).then(type_now).flatten();
        edit_item(h, edited, command, &params)?;
        if was.is_none() || was != type_now() {
            // A range that starts or ends at an insertion point does not take the pasted text in.
            let how = if q.place.start == q.place.end { How::Placed } else { How::Replaced };
            note(h, w, q.place.start, q.place.end - q.place.start, &inserted, how)?;
        }
    }
    caret(h, w, q.place.start + inserted.len(), edited)
}

/// Copies the selected characters. → false when no text is selected.
pub(in crate::script::dom) fn copy(h: &Host) -> Done<bool> {
    let Some(q) = picked(h)? else { return Ok(false) };
    if let Some(clip) = taken(h, &q)? {
        fill(h, clip);
    }
    Ok(true)
}

/// Cuts the selected characters. The clipboard takes them once they are out of the text. → false
/// when no text is selected.
pub(in crate::script::dom) fn cut(h: &Host) -> Done<bool> {
    let Some(q) = picked(h)? else { return Ok(false) };
    if let Some(clip) = taken(h, &q)? {
        replace(h, &q, With::Plain(String::new()))?;
        fill(h, clip);
    }
    Ok(true)
}

/// Pastes the clipboard's text into the selected text, charged to the run by the length of both
/// before the text is made. → false when no text is selected or the clipboard does not hold type
/// alone.
pub(in crate::script::dom) fn paste(h: &Host) -> Done<bool> {
    let Some(q) = picked(h)? else { return Ok(false) };
    let (length, styled) = {
        let s = h.session.borrow();
        if !s.clipboard.artboards.is_empty() || !s.clipboard.guides.is_empty() {
            return Ok(false);
        }
        (s.clipboard.text_len(), s.clipboard.type_range.clone().filter(|_| s.prefs.paste_text_formatting != "plain"))
    };
    let Some(length) = length else { return Ok(false) };
    if length == 0 {
        return Ok(true);
    }
    h.charge_call((length + q.place.whole.index.text.len()) as u64)?;
    let with = match styled {
        None => {
            // Inline graphics have no text, and the Type tool takes no other control characters.
            let taken = |c: &char| *c != INLINE_CHAR && (!c.is_control() || matches!(c, '\n' | '\t'));
            let text: String = h.session.borrow().clipboard.text().unwrap_or_default().chars().filter(taken).collect();
            if text.is_empty() {
                return Ok(true);
            }
            With::Plain(text)
        }
        Some(f) if with_doc(h, q.place.whole.item.doc, |s, st| s.clipboard.type_brings_resources(st)) => With::Clipboard(f.text()),
        Some(f) => with_doc(h, q.place.whole.item.doc, |_, st| {
            let mut f = TypeFragment::clone(&f);
            st.doc.resolve_runs_inline(&mut f.runs);
            // A paragraph keeps its link to a paragraph style the document has.
            let names: HashSet<&str> = st.doc.para_styles.iter().map(|s| s.name.as_str()).collect();
            for para in &mut f.paras {
                para.style_name.take_if(|name| !names.contains(name.as_str()));
            }
            With::Styled(f)
        }),
    };
    replace(h, &q, with)?;
    Ok(true)
}
