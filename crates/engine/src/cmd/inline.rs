//! Inline graphics in text: document symbols placed in a run of text, flowing like a glyph
//! (beyond Illustrator; InDesign's inline anchored objects). See [`vectorcraft_doc::InlineArt`].

use serde_json::{Value, json};
use vectorcraft_doc::text::INLINE_MAX_SCALE;
use vectorcraft_doc::{Document, InlineArt, InlineMeasured, NodeId, NodeKind, TextRun};
use vectorcraft_text::edit;

use super::brushsym::current_symbol;
use super::typecmd::refresh_bounds;
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_doc, id_param, str_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "text.insertInline",
        "Insert Inline Symbol",
        ["Type"],
        None,
        "{id?: text id (default: the text the Type tool edits), at?: byte offset (default: the Type tool's selection, which it replaces; clamped to the text), symbol?: symbol name (default: the Symbols panel's current symbol), scale?: art height ÷ font size = 1 (0 < scale ≤ 100), shift?: pt raise = 0} place a document symbol inline in the text as one character (U+FFFC) that flows like a glyph: its art is scaled to `scale` × the font size tall, its vertical centre on the middle of the cap height raised by `shift`. Typing, Backspace and Delete over it remove it whole → {id, caret}",
        has_doc,
        insert_inline
    )]
}

/// Inline graphics follow their symbols: after an edit of a document that has (or had) symbols,
/// resolve the inline art of every text again, in the layers and in the art of symbols, graph
/// designs, pattern tiles and opacity masks, and lay out again the texts whose art changed (a
/// symbol's type before the type that shows that symbol inline). `last` is the document the last
/// refresh left resolved, with what it measured: when nothing the inline art depends on changed
/// since, only the layer trees that differ from its own are checked
/// ([`Document::resolve_inline_art_since`]). The composite fonts of `d` are lent when they are not
/// those of `before`: the fonts an edit brings are registered after the command. Returns what this
/// refresh measured, or `None` when neither document has symbols and nothing was checked.
pub(crate) fn refresh(last: Option<&Resolved>, before: &Document, d: &mut Document) -> Option<InlineMeasured> {
    if before.symbols.is_empty() && d.symbols.is_empty() {
        return None;
    }
    let _fonts = (d.composite_fonts[..] != before.composite_fonts[..])
        .then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
    #[cfg(test)]
    let last = last.filter(|_| !FULL_PASS.get());
    let pass = d.resolve_inline_art_since(last.map(|(doc, m)| (&**doc, m)), &mut refresh_bounds);
    #[cfg(test)]
    PASSES.with(|p| p.borrow_mut().push((pass.partial, pass.changed.clone())));
    Some(pass.measured)
}

/// A copy of `d` to measure type with before an edit ends: the type in its symbols is laid out around
/// the symbols it shows inline, each symbol after those. The symbols of `d` are left to the
/// [`refresh`] at the end of the edit, which also finds the ones whose text wrap changed.
pub(crate) fn symbols_sized(d: &Document) -> Document {
    let mut sized = d.clone();
    sized.resolve_symbols_inline_art_with(&mut refresh_bounds);
    sized
}

/// A document a [`refresh`] left resolved, and what that refresh measured.
pub(crate) type Resolved = (std::sync::Arc<Document>, InlineMeasured);

#[cfg(test)]
thread_local! {
    /// Each [`refresh`] on this thread that checked the document: whether it checked only the
    /// changed layer trees, and the ids of the texts in the layers that changed.
    pub(crate) static PASSES: std::cell::RefCell<Vec<(bool, Vec<NodeId>)>> = const { std::cell::RefCell::new(vec![]) };
    /// Set: every [`refresh`] on this thread takes the full pass.
    pub(crate) static FULL_PASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn insert_inline(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.insertInline";
    let tool = s.tool_options();
    let editing = tool.get("editing").and_then(Value::as_u64).map(NodeId);
    let id = match p.get("id") {
        None | Some(Value::Null) => editing.ok_or_else(|| bad(C, "give `id` (no text is being edited)"))?,
        Some(_) => id_param(p, "id").ok_or_else(|| bad(C, "`id` must be a node id"))?,
    };
    let doc = &s.doc()?.doc;
    let NodeKind::Text(t) = &doc.node(id).ok_or(EngineError::NoNode(id))?.kind else {
        return Err(bad(C, format!("node {} is not text", id.0)));
    };
    let len = edit::runs_len(&t.runs);
    let from_tool = editing == Some(id);
    // Where the graphic goes in text `len` bytes long.
    let range = |len: usize| -> Result<(usize, usize)> {
        Ok(match p.get("at") {
            None | Some(Value::Null) if from_tool => {
                let g = |k: &str| tool.get(k).and_then(Value::as_u64).map_or(len, |v| (v as usize).min(len));
                let (x, y) = (g("start"), g("end"));
                (x.min(y), x.max(y))
            }
            None | Some(Value::Null) => (len, len),
            Some(v) => {
                let at = v.as_u64().ok_or_else(|| bad(C, "`at` must be a byte offset"))?.min(len as u64) as usize;
                (at, at)
            }
        })
    };
    let (mut a, mut b) = range(len)?;
    let symbol = match str_param(p, "symbol") {
        Some(n) if doc.symbols.iter().any(|s| s.name == n) => doc.base_symbol(n).to_string(),
        Some(n) => return Err(bad(C, format!("no symbol named `{n}`"))),
        None if p.get("symbol").is_some_and(|v| !v.is_null()) => return Err(bad(C, "`symbol` must be a symbol name")),
        None => current_symbol(doc).ok_or_else(|| EngineError::Other("the document has no symbols".into()))?,
    };
    let scale = match p.get("scale") {
        None | Some(Value::Null) => 1.0,
        Some(v) => v
            .as_f64()
            .filter(|k| k.is_finite() && *k > 0.0 && *k <= INLINE_MAX_SCALE)
            .ok_or_else(|| bad(C, "`scale` must be a number in (0, 100]"))?,
    };
    let shift = match p.get("shift") {
        None | Some(Value::Null) => 0.0,
        Some(v) => v.as_f64().filter(|k| k.is_finite() && k.abs() <= 1e5).ok_or_else(|| bad(C, "`shift` must be a number of points"))?,
    };
    // A typing session ends first: the insertion is a step of its own. Typing that Real-time
    // Drawing off left unapplied is applied first, and the caret is read in the typed text.
    let typing = tool.get("typing").and_then(Value::as_bool) == Some(true);
    if typing && from_tool {
        s.set_tool_option("commitTyping", &Value::Bool(true));
        super::settle_interaction(s)?;
        let NodeKind::Text(t) = &s.doc()?.doc.node(id).ok_or(EngineError::NoNode(id))?.kind else {
            return Err(bad(C, format!("node {} is not text", id.0)));
        };
        (a, b) = range(edit::runs_len(&t.runs))?;
    }
    let caret = s.edit("Insert Inline Symbol", |d, _| {
        let mut art = InlineArt { scale, baseline_shift: shift, ..InlineArt::new(symbol.clone()) };
        art.bounds = d.inline_art_bounds(&symbol);
        let styles = vectorcraft_doc::text::TypeStyles::of(d);
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(id)) };
        let around = edit::ParagraphEdit::of(t, a, b);
        let style = edit::insertion_style(&t.runs, a, b);
        // The paragraph styles and the ruby follow the text, as `text.editRange` moves them.
        let caret = edit::replace_text(t, a, b, "", Some(&[TextRun::inline(art, style)]));
        around.follow(t, caret, true, &styles);
        refresh_bounds(t);
        Ok(caret)
    })?;
    if from_tool {
        s.set_tool_option("select", &json!({"start": caret, "end": caret}));
    }
    Ok(json!({"id": id.0, "caret": caret}))
}
