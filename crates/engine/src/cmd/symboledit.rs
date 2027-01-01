//! Symbol editing mode (Edit Symbol, a double-click on an instance or on a symbol in the Symbols
//! panel).
//!
//! The symbol's art moves onto a temporary isolated layer, placed where the instance it was
//! entered from shows it (from the panel: at the center of the active artboard, or of the view in a
//! document without artboards), where every tool and command can edit it while the rest of the
//! document is dimmed. After each edit [`sync`] writes the layer's art back into the symbol, so
//! every instance updates live. Leaving the mode
//! (`symbol.exitEditing`, Escape, the isolation bar's back button, a double-click outside the art)
//! removes the layer, and saving or exporting never writes it ([`Document::without_edit_modes`]).
//! Symbol editing is not entered while a pattern or an opacity mask is edited, and neither of those
//! is entered while a symbol is edited.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_doc::symbol_overrides::SymbolOverride;
use vectorcraft_doc::{
    Document, Node, NodeId, NodeKind, Selection, SymbolEdit, SymbolRegistration, TextKind, TextObject, TransformedMasks, TypeFragment,
};

use super::brushsym::{fit_parts, natural_size, place_xf};
use super::{EngineError, Result, Session, bad, number_or, object_param, ok};

/// The name of the undo step that enters symbol editing mode.
const ENTER: &str = "Edit Symbol";

/// How many symbol editing returns are held at once, the current one included. Entering again after
/// undoing the entry adds one, and no step limit counts them.
pub(crate) const MAX_RETURNS: usize = 32;

/// The symbol instances among the selected objects, members of selected groups included.
fn selected_instances(st: &crate::DocState) -> Vec<NodeId> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    for id in &st.selection.objects {
        if let Some(n) = st.doc.node(*id) {
            n.walk(&mut |c| {
                if matches!(c.kind, NodeKind::SymbolInstance { .. }) && seen.insert(c.id) {
                    out.push(c.id);
                }
            });
        }
    }
    out
}

/// The symbol and transform of instance `id`; an instance of a variant counts as one of its base
/// symbol ([`Document::base_symbol`]).
fn instance_of(d: &Document, id: NodeId) -> Option<(String, Affine)> {
    match &d.node(id)?.kind {
        NodeKind::SymbolInstance { symbol, xf } => Some((d.base_symbol(symbol).to_string(), *xf)),
        _ => None,
    }
}

/// Where editing places the art: the instance's own transform, or for one that flattens the art,
/// a placement at the symbol's natural size around the same point.
fn editing_xf(d: &Document, name: &str, xf: Affine) -> Affine {
    let det = xf.determinant();
    if det.is_finite() && det.abs() > 1e-12 { xf } else { place_xf(xf * Point::ZERO, natural_size(d, name), SymbolRegistration::CENTER) }
}

/// Enter symbol editing mode (`symbol.edit`).
pub(crate) fn enter(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "symbol.edit";
    let (named, artboard) = (super::recorded_text(p, "name", C)?, super::recorded_index(p, "artboard", C)?.unwrap_or(0));
    let st = s.doc()?;
    if st.doc.mask_edit.is_some() {
        return Err(bad(C, "stop editing the opacity mask first"));
    }
    if st.doc.pattern_edit.is_some() {
        return Err(bad(C, "finish editing the pattern first"));
    }
    let view_center = super::optional_point(p, "viewCenter", C)?;
    let ids = super::ids_param(p, "ids", C)?;
    let given = object_param(p, "id", C)?.map(|i| vec![i]).or_else(|| ids.filter(|v| !v.is_empty()));
    let (name, xf, instance) = match given {
        Some(ids) => {
            let symbols = ids.iter().map(|id| instance_of(&st.doc, *id)).collect::<Option<Vec<_>>>();
            let symbols = symbols.ok_or_else(|| bad(C, "select a symbol instance"))?;
            let (name, xf) = symbols.first().cloned().ok_or_else(|| bad(C, "select a symbol instance"))?;
            if symbols.iter().any(|(n, _)| *n != name) {
                return Err(bad(C, "select instances of one symbol"));
            }
            let xf = editing_xf(&st.doc, &name, xf);
            (name, xf, ids.first().copied())
        }
        None => {
            // Refused while an object of a dynamic instance's art is selected, unless `name` is given.
            if named.is_none() && st.selection.symbol_part.is_some() {
                return Err(super::brushsym::part_only());
            }
            let picked = if named.is_some() { vec![] } else { selected_instances(st) };
            let symbols: Vec<(String, Affine)> = picked.iter().filter_map(|id| instance_of(&st.doc, *id)).collect();
            match symbols.first() {
                Some((first, xf)) => {
                    if symbols.iter().any(|(n, _)| n != first) {
                        return Err(bad(C, "select instances of one symbol"));
                    }
                    (first.clone(), editing_xf(&st.doc, first, *xf), picked.first().copied())
                }
                None => {
                    let d = &st.doc;
                    let name = match named {
                        Some(n) if d.symbols.iter().any(|x| x.name == n) => d.base_symbol(n).to_string(),
                        Some(n) => return Err(bad(C, format!("no symbol named `{n}`"))),
                        None => super::brushsym::current_symbol(d).ok_or_else(|| EngineError::Other("the document has no symbols".into()))?,
                    };
                    let center = match d.artboards.get(artboard).or(d.artboards.first()) {
                        Some(a) => a.rect.center(),
                        None => view_center.unwrap_or(Point::ZERO),
                    };
                    let at = Point::new(number_or(p, "x", center.x, C)?, number_or(p, "y", center.y, C)?);
                    (name.clone(), place_xf(at, natural_size(d, &name), SymbolRegistration::CENTER), None)
                }
            }
        }
    };
    // Editing another symbol (one from the Symbols panel, or through the API): the current edit
    // ends first, once the new placement is known to be valid, so a refused switch keeps it open.
    if st.doc.symbol_edit.is_some() {
        if instance.is_some_and(|i| st.doc.symbol_edit.as_ref().is_some_and(|e| st.doc.ancestry(i).unwrap_or_default().contains(&e.layer))) {
            return Err(bad(C, "exit isolation mode first"));
        }
        let mut trial = Document::clone(&st.doc);
        let mut sel = Selection::default();
        begin(&mut trial, &mut sel, &name, xf, instance)?;
        if trial.too_deep(Some(&st.doc)) {
            return Err(EngineError::Other(crate::TOO_DEEP.into()));
        }
        if !crate::sanity::doc_sane(&trial, &sel) {
            return Err(EngineError::Other("result would exceed the canvas (coordinates out of range)".into()));
        }
        // In a batch, leaving a symbol that was only entered closes the batch's open edit. A new one takes the entry
        // below and the steps after it, so that the batch is one undo step.
        let batch = if s.batch_stash.is_some() { s.doc()?.interaction.as_ref().map(|it| it.label.clone()) } else { None };
        leave(s, &json!({}))?;
        if let Some(label) = batch {
            s.begin_interaction(&label)?;
        }
    }
    if let Some(i) = s.doc()?.isolation {
        settle(s, true)?;
        super::distortcmds::finish_edit_text(s.doc_mut()?, i);
    }
    s.end_text_edit();
    let st = s.doc_mut()?;
    // The return of an earlier entry whose step is among the redo steps this entry moves aside: Redo
    // can still enter through that step, and leaving it again without an edit gives its redo steps back.
    let saved = &st.history.symbol_edit_return;
    let outer = st.history.redo.iter().any(|e| saved.entered_by(e)).then(|| Arc::new(saved.clone()));
    let mut back = Return { redo: Arc::new(st.history.redo.clone()), before: Some(st.doc.clone()), entry: None, outer };
    // The oldest return kept lets its redo steps go: they hold the entering step of the return that goes.
    if back.chain().nth(MAX_RETURNS).is_some()
        && let Some(oldest) = back.link_mut(MAX_RETURNS - 1)
    {
        oldest.redo = Arc::default();
        oldest.outer = None;
    }
    let previous = replace_return(st, back);
    let (isolation, active_layer) = (st.isolation, st.active_layer);
    let selection = st.selection.clone();
    let layer = s.edit(ENTER, |d, sel| {
        let layer = begin(d, sel, &name, xf, instance)?;
        if let Some(e) = d.symbol_edit.as_mut() {
            e.back_isolation = isolation;
            e.back_layer = active_layer;
        }
        Ok(layer)
    });
    let st = s.doc_mut()?;
    let layer = match layer {
        Ok(layer) => layer,
        Err(err) => {
            st.history.symbol_edit_return = previous;
            return Err(err);
        }
    };
    remember_entry(st, selection);
    show_editing(s, layer)?;
    let mut out = json!({ "name": name, "layer": layer.0 });
    if let Some(i) = instance {
        out["id"] = json!(i.0);
    }
    Ok(out)
}

/// Keeps the edit in progress, such as a drag, as its own undo step ([`super::settle_interaction`]) before isolation mode
/// or symbol editing is entered or left, and before pattern or opacity mask editing is left. A batch goes on with its own
/// step instead when the command can make an edit (`edits`) or the batch has made one: the whole batch is one undo step.
pub(crate) fn settle(s: &mut Session, edits: bool) -> Result<()> {
    let st = s.doc()?;
    let goes_on = |it: &crate::Interaction| edits || !it.swatch_edits.is_empty() || st.edited_apart_from_modes(&it.doc, &st.doc);
    if s.batch_stash.is_some() && st.interaction.as_ref().is_some_and(goes_on) {
        return Ok(());
    }
    super::settle_interaction(s)
}

/// [`settle`] before symbol, pattern or opacity mask editing is left. Leaving is an edit, except for symbol editing that
/// was only entered: leaving then takes the entering step back.
pub(crate) fn settle_to_leave(s: &mut Session) -> Result<()> {
    let edits = !only_entered(s.doc()?);
    settle(s, edits)
}

/// Keeps the state right after entering and `selection`, the one from before it, in the open interaction, when a batch
/// or a plug-in run entered ([`crate::Interaction::symbol_entered`]).
fn remember_entry(st: &mut crate::DocState, selection: Selection) {
    if let Some(it) = &mut st.interaction {
        it.symbol_entered = Some((st.doc.clone(), selection));
    }
}

/// A group whose members editing spreads out on the layer: nothing of its own that they would lose
/// while they are edited.
fn spreads(art: &Node) -> bool {
    matches!(art.kind, NodeKind::Group { clip: false, .. })
        && art.has_default_transparency()
        && art.appearance.items.is_empty()
        && art.appearance.effects.is_empty()
}

/// Enter symbol editing for `name` inside an edit: copy its art, placed by `xf`, onto a new
/// editing layer and select it. Returns the layer. An error when the copy would hold too many copies of
/// the opacity masks the art shares.
fn begin(d: &mut Document, sel: &mut Selection, name: &str, xf: Affine, instance: Option<NodeId>) -> Result<NodeId> {
    let art =
        d.symbols.iter().find(|x| x.name == name).map(|x| x.art.clone()).ok_or_else(|| EngineError::Other(format!("no symbol named `{name}`")))?;
    super::object::check_shared_masks([&*art])?;
    let group = spreads(&art);
    let parts = match art.children() {
        Some(ch) if group => ch.clone(),
        _ => vec![art],
    };
    let layer = d.add_layer(Some(name));
    let mut ids = Vec::with_capacity(parts.len());
    for mut copy in d.reid_stored_parts(&parts) {
        copy.transform(xf, false);
        ids.push(d.insert(Some(layer), usize::MAX, copy)?);
    }
    // Type that the symbol holds without its layout gets it.
    super::typecmd::refresh_bounds_of(d, &ids);
    d.symbol_edit = Some(SymbolEdit { symbol: name.to_string(), layer, instance, xf, group, changed: false, back_isolation: None, back_layer: None });
    sel.set(ids);
    Ok(layer)
}

/// Whether the symbol being edited is as it was when editing was entered, and the document was not saved since:
/// taking the entering step back would undo what the save changed.
fn entry_is_unchanged(st: &crate::DocState) -> bool {
    st.doc.symbol_edit.as_ref().is_some_and(|e| !e.changed && !saved_in_mode(st, e.layer))
}

/// Whether the document was saved while a symbol was edited on `layer`.
fn saved_in_mode(st: &crate::DocState, layer: NodeId) -> bool {
    st.saved_doc.symbol_edit.as_ref().is_some_and(|e| e.layer == layer)
}

/// Whether the last undo step only entered the mode, so that leaving takes it back. Not when the open interaction
/// entered, nor after edits that were undone, since their redo steps hold the editing layer. The last step is the
/// entering step only when it starts from the document entering started from: a batch step that entered after other
/// edits starts from before them. Palette identity edits joined to that step must stay even when the symbol's art did
/// not change, and so must other edits made after entering that the step holds, such as those of the undo group or
/// batch that entered.
fn only_entered(st: &crate::DocState) -> bool {
    entry_is_unchanged(st)
        && st.interaction.as_ref().is_none_or(|it| it.symbol_entered.is_none())
        && st.history.redo.is_empty()
        && st.history.undo.last().is_some_and(|entry| {
            !entry.edited_after_entry
                && entry.swatch_edits.is_empty()
                && st.history.symbol_edit_return.before.as_ref().is_some_and(|before| Arc::ptr_eq(before, &entry.doc))
        })
}

/// The document and the selection from before symbol editing was entered, when nothing changed since: the entering step
/// goes from the undo steps, or the entry from the open interaction that made it.
fn take_back_entry(st: &mut crate::DocState) -> Option<(Arc<Document>, Selection)> {
    if let Some(it) = &st.interaction {
        let (entered, _) = it.symbol_entered.as_ref()?;
        if !entry_is_unchanged(st) || !it.swatch_edits.is_empty() || st.edited_apart_from_modes(entered, &st.doc) {
            return None;
        }
        let before = st.history.symbol_edit_return.before.clone()?;
        let (_, selection) = st.interaction.as_mut()?.symbol_entered.take()?;
        return Some((before, selection));
    }
    if !only_entered(st) {
        return None;
    }
    let entry = st.history.undo.pop()?;
    Some((entry.doc, Arc::unwrap_or_clone(entry.selection)))
}

/// Leave symbol editing mode (`symbol.exitEditing`); a no-op outside it. `object.exitIsolation` runs
/// it too while a symbol is edited. Isolation and the current layer go back to what they were
/// before. When nothing changed since editing was entered, the entering step is taken back instead of
/// a step being added, so the document and its redo steps are as they were. Otherwise leaving is an
/// edit ([`leave_by_edit`]), and ruler guides and art outside the symbol that changed meanwhile stay in
/// the document.
pub(crate) fn leave(s: &mut Session, _: &Value) -> Result<Value> {
    let Some(se) = s.doc()?.doc.symbol_edit.clone() else { return ok() };
    settle_to_leave(s)?;
    super::distortcmds::finish_edit_text(s.doc_mut()?, se.layer);
    s.end_text_edit();
    let st = s.doc_mut()?;
    // Saved while editing: the saved file holds no editing layer, so leaving keeps it saved.
    let saved_here = saved_in_mode(st, se.layer);
    let clean = !st.is_dirty();
    let mut outer = Return::default();
    if let Some((before, selection)) = take_back_entry(st) {
        let now = std::mem::replace(&mut st.doc, before);
        st.take_freed_svg_source_targets(now.peek_next_id());
        // What changed outside the undo history while editing (the current symbol and brush, the
        // perspective grid's view, export settings, the grid preferences) stays as it is now.
        if st.doc.unknown != now.unknown || st.doc.export_settings != now.export_settings || st.doc.grid != now.grid {
            let back = Arc::as_ptr(&st.doc);
            let d = Arc::make_mut(&mut st.doc);
            d.unknown = now.unknown.clone();
            d.export_settings = now.export_settings.clone();
            d.grid = now.grid.clone();
            // A bookmark on the restored state stays on it, and an interaction that started there made no edit.
            if let Some(it) = &mut st.interaction
                && std::ptr::eq(Arc::as_ptr(&it.doc), back)
            {
                it.doc = st.doc.clone();
            }
            st.history.rebind_bookmarks(back, &st.doc);
        }
        st.selection = selection;
        st.selection.prune(&st.doc);
        let back = replace_return(st, Return::default());
        st.history.redo = Arc::unwrap_or_clone(back.redo);
        outer = back.outer.map(Arc::unwrap_or_clone).unwrap_or_default();
        st.revision += 1;
        st.rollbacks += 1;
        st.symbol_entries_taken_back.push(st.doc.peek_next_id()..now.peek_next_id());
    } else {
        leave_by_edit(s)?;
        if saved_here && clean {
            s.doc_mut()?.mark_saved();
        }
    }
    leave_editing_to(s, &se, outer)?;
    let st = s.doc_mut()?;
    st.choose_isolation(st.isolation);
    Ok(json!({ "name": se.symbol }))
}

/// [`Session::edit`] with a step that leaves symbol editing when `leaving`. The redo steps saved on
/// entry go before the step is counted against the history's memory budget; a failed edit keeps them.
pub(crate) fn edit_out<T>(s: &mut Session, leaving: bool, label: &str, f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>) -> Result<T> {
    if !leaving {
        return s.edit(label, f);
    }
    let back = replace_return(s.doc_mut()?, Return::default());
    let r = s.edit(label, f);
    if r.is_err() {
        s.doc_mut()?.history.symbol_edit_return = back;
    }
    r
}

/// Leaves symbol editing by an edit. In an open undo group or the open edit of a batch ([`settle`]) it is part of that
/// step. Otherwise it joins the step of the last edit made in the mode: one Undo takes that edit back and returns to the
/// mode, and a bookmark on the state before leaving moves to the state after it. Without an edit made in the mode it is a
/// step of its own.
fn leave_by_edit(s: &mut Session) -> Result<()> {
    let st = s.doc_mut()?;
    let joins = st.interaction.is_none() && st.undo_group.is_none() && st.history.undo.last().is_some_and(|e| e.edited_symbol(&st.doc));
    let steps = st.history.undo.len();
    // The history's limits apply once the two steps are one.
    let hold = joins.then(|| st.history.mark());
    let left = edit_out(s, true, "Exit Symbol Editing Mode", |d, sel| {
        finish(d, sel);
        Ok(())
    });
    if let Some(hold) = hold {
        let st = s.doc_mut()?;
        if st.history.undo.len() > steps {
            st.history.join_newest(&st.doc);
        }
        st.history.release(&hold, crate::history::Holds::new(&st.doc, st.interaction.as_ref(), st.undo_group.as_ref()));
    }
    left
}

/// Leave symbol editing inside an edit (no-op when not editing): drop the editing layer and select
/// the instance editing was entered from. The symbol already holds the layer's art ([`sync`]).
pub(crate) fn finish(d: &mut Document, sel: &mut Selection) {
    let Some(se) = d.symbol_edit.take() else { return };
    let _ = d.remove_edit_layer(se.layer);
    match se.instance.filter(|i| d.node(*i).is_some()) {
        Some(i) => sel.set([i]),
        None => sel.clear(),
    }
}

/// Makes `back` the return of `st` and gives the one before it. An open interaction keeps that one, for a preview that
/// is taken back ([`crate::Interaction::symbol_return`]).
fn replace_return(st: &mut crate::DocState, back: Return) -> Return {
    let previous = std::mem::replace(&mut st.history.symbol_edit_return, back);
    if let Some(it) = &mut st.interaction {
        it.symbol_return.get_or_insert_with(|| previous.clone());
    }
    previous
}

/// The redo steps entering symbol editing mode cleared, which leaving without an edit gives back,
/// and the state and step that entered the mode. Copies of the document's state share the redo steps.
#[derive(Clone, Debug, Default)]
pub(crate) struct Return {
    /// The redo steps displaced by entering symbol editing.
    pub(crate) redo: Arc<Vec<crate::HistoryEntry>>,
    /// The state that the entering step started from.
    pub(crate) before: Option<Arc<Document>>,
    /// The original serial of the entering step, once recorded.
    pub(crate) entry: Option<u64>,
    /// The return of an earlier entry whose step was among the redo steps displaced here. Leaving
    /// without an edit puts it back, so redoing that entry and leaving it again without an edit
    /// gives its own redo steps back.
    pub(crate) outer: Option<Arc<Return>>,
}

impl Return {
    /// This return and the returns it holds ([`Return::outer`]), innermost first.
    pub(crate) fn chain(&self) -> impl Iterator<Item = &Return> {
        std::iter::successors(Some(self), |r| r.outer.as_deref())
    }

    /// Returns the documents held by the redo steps and the starting state of each return in the chain.
    pub(crate) fn documents(&self) -> impl Iterator<Item = &Arc<Document>> {
        self.chain().flat_map(|back| back.redo.iter().map(|e| &e.doc).chain(&back.before))
    }

    /// Lets the redo steps of the outermost return of the chain go, from link `first` on (0 is this
    /// one) → whether any did. The return keeps the state its entry started from, so leaving that
    /// entry again without an edit still takes its step back, and drops the returns it holds, whose
    /// entering steps were among those redo steps.
    pub(crate) fn drop_outermost_redo(&mut self, first: usize) -> bool {
        let Some(depth) = self.chain().enumerate().skip(first).filter(|(_, r)| !r.redo.is_empty()).map(|(i, _)| i).last() else { return false };
        let Some(outer) = self.link_mut(depth) else { return false };
        outer.redo = Arc::default();
        outer.outer = None;
        true
    }

    /// Lets go of the returns held past the first `keep` of the chain (this return counts as one).
    pub(crate) fn cut_after(&mut self, keep: usize) {
        if let Some(last) = keep.checked_sub(1).and_then(|i| self.link_mut(i))
            && last.outer.is_some()
        {
            last.outer = None;
        }
    }

    /// The return `depth` links into the chain (0 is this one), unshared so it can change.
    fn link_mut(&mut self, depth: usize) -> Option<&mut Return> {
        let mut link = self;
        for _ in 0..depth {
            link = Arc::make_mut(link.outer.as_mut()?);
        }
        Some(link)
    }

    /// Moves the state each return of the chain started from from `was` to its replacement `now`.
    pub(crate) fn rebind(&mut self, was: *const Document, now: &Arc<Document>) {
        let from = |r: &Return| r.before.as_ref().is_some_and(|b| std::ptr::eq(Arc::as_ptr(b), was));
        let Some(last) = self.chain().enumerate().filter(|(_, r)| from(r)).map(|(i, _)| i).last() else { return };
        let mut link = self;
        for depth in 0..=last {
            if from(link) {
                link.before = Some(now.clone());
            }
            if depth == last {
                break;
            }
            let Some(outer) = link.outer.as_mut() else { break };
            link = Arc::make_mut(outer);
        }
    }
}

/// Isolate the editing layer `layer` and draw into it.
fn show_editing(s: &mut Session, layer: NodeId) -> Result<()> {
    let st = s.doc_mut()?;
    st.choose_isolation(Some(layer));
    st.active_layer = Some(layer);
    st.revision += 1;
    Ok(())
}

/// Return to the document after leaving the editing session `se`: to the isolation and current
/// layer from before it, while they are still there.
pub(crate) fn leave_editing(s: &mut Session, se: &SymbolEdit) -> Result<()> {
    leave_editing_to(s, se, Return::default())
}

/// [`leave_editing`] with `back` as the symbol editing return afterwards: the return of an earlier
/// entry that leaving without an edit gives back, else the default.
fn leave_editing_to(s: &mut Session, se: &SymbolEdit, back: Return) -> Result<()> {
    let st = s.doc_mut()?;
    st.history.symbol_edit_return = back;
    st.prune_bookmarks();
    go_back(st, se);
    st.revision += 1;
    Ok(())
}

/// Out of the editing session `se`: the isolation and current layer from before it, else none and
/// the default layer.
pub(crate) fn go_back(st: &mut crate::DocState, se: &SymbolEdit) {
    st.isolation = se.back_isolation.filter(|i| st.doc.node(*i).is_some());
    st.active_layer = se.back_layer.filter(|l| st.doc.node(*l).is_some_and(|n| n.is_layer())).or_else(|| st.doc.default_layer());
}

/// After undo or redo, isolation follows the restored document into or out of symbol editing
/// (`was` is the editing session before, if any), so it never names a layer that is gone. A group
/// isolated inside the symbol's art stays isolated while it is there.
pub(crate) fn follow_history(st: &mut crate::DocState, was: Option<&SymbolEdit>) {
    match st.doc.symbol_edit.as_ref().map(|e| e.layer) {
        Some(layer) => {
            let inside = st.isolation.is_some_and(|i| i != layer && st.doc.ancestry(i).is_some_and(|a| a.contains(&layer)));
            if !inside {
                st.isolation = Some(layer);
            }
            st.active_layer = Some(layer);
        }
        None => {
            // Out of the mode: isolation on the editing layer or inside it, and a current layer
            // that is gone, go back to what they were before it.
            let Some(was) = was else { return };
            let gone = |id: Option<NodeId>| id.is_some_and(|i| i == was.layer || st.doc.node(i).is_none());
            if gone(st.isolation) || gone(st.active_layer) {
                go_back(st, was);
            }
        }
    }
}

/// The object at `path` (child indices, paint order) among `nodes` and the groups they hold.
fn at_path<'a>(nodes: &'a [Arc<Node>], path: &[u32]) -> Option<&'a Node> {
    let (first, rest) = path.split_first()?;
    let mut n: &Node = nodes.get(*first as usize)?;
    for i in rest {
        n = n.children()?.get(*i as usize)?;
    }
    Some(n)
}

/// The path of object `id` among `nodes` and the groups they hold, at most `depth` levels down.
fn path_of(nodes: &[Arc<Node>], id: NodeId, depth: usize) -> Option<Vec<u32>> {
    if depth == 0 {
        return None;
    }
    for (i, n) in nodes.iter().enumerate() {
        let i = u32::try_from(i).ok()?;
        if n.id == id {
            return Some(vec![i]);
        }
        if let Some(mut p) = n.children().and_then(|ch| path_of(ch, id, depth - 1)) {
            p.insert(0, i);
            return Some(p);
        }
    }
    None
}

/// Appearance changes to objects of a symbol's art follow those objects through an edit of the
/// editing layer: `old` and `new` are the layer's objects before and after with whether the
/// symbol's art is a group of them (else it is the one object). A change to an object the edit
/// removed is dropped. `root_kept` says that the art's one object became the group itself.
fn follow_paths(overrides: &mut Vec<SymbolOverride>, old: (&[Arc<Node>], bool), new: (&[Arc<Node>], bool), root_kept: bool) {
    let depth = vectorcraft_doc::symbol_overrides::MAX_PATH_DEPTH + 1;
    overrides.retain_mut(|o| {
        // The art's own group stays the art's root.
        if (old.1 || root_kept) && o.path.is_empty() {
            return true;
        }
        let on_layer: Vec<u32> = if old.1 { o.path.clone() } else { std::iter::once(0).chain(o.path.iter().copied()).collect() };
        let moved = at_path(old.0, &on_layer).and_then(|obj| path_of(new.0, obj.id, depth)).and_then(|p| match new.1 {
            true => Some(p),
            false => p.split_first().filter(|(first, _)| **first == 0).map(|(_, rest)| rest.to_vec()),
        });
        match moved {
            Some(p) => {
                o.path = p;
                true
            }
            None => false,
        }
    });
}

/// The symbol instances of a symbol's art whose own art took their place, under their ids, in an edit
/// of that art, each with its path in the art before it. `old`, `new` and `root_kept` are those of
/// [`follow_paths`].
fn expanded_instances(old: (&[Arc<Node>], bool), new: &[Arc<Node>], root_kept: bool) -> Vec<(Vec<u32>, Arc<Node>)> {
    fn collect(nodes: &[Arc<Node>], at: &mut Vec<u32>, out: &mut Vec<(Vec<u32>, Arc<Node>)>) {
        for (i, n) in (0_u32..).zip(nodes) {
            at.push(i);
            match &n.kind {
                NodeKind::SymbolInstance { .. } => out.push((at.clone(), n.clone())),
                NodeKind::Group { .. } | NodeKind::Layer { .. } => collect(n.children().map_or(&[], Vec::as_slice), at, out),
                _ => {}
            }
            at.pop();
        }
    }
    let mut found = vec![];
    collect(old.0, &mut vec![], &mut found);
    if found.is_empty() {
        return found;
    }
    let mut art = HashSet::new();
    for n in new {
        n.walk(&mut |m| {
            if !matches!(m.kind, NodeKind::SymbolInstance { .. }) {
                art.insert(m.id);
            }
        });
    }
    found.retain(|(_, n)| root_kept || art.contains(&n.id));
    if !old.1 {
        // The one object is the art's root.
        for (path, _) in &mut found {
            path.remove(0);
        }
    }
    found
}

/// Whether `n` or its subtree (opacity masks included) holds an instance of one of the symbols
/// `names` with appearance changes.
fn holds_changed_instance(n: &Node, names: &[String]) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        found |= matches!(&m.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains(symbol)) && !m.extras().symbol_overrides.is_empty();
    });
    found
}

/// Apply `f` to the appearance changes of each instance of the symbols `names` in `n` and its
/// subtree (opacity masks included), copying only the shared nodes on the way to one.
fn each_changed_instance(n: &mut Node, names: &[String], f: &mut dyn FnMut(&mut Vec<SymbolOverride>)) {
    if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains(symbol)) && !n.extras().symbol_overrides.is_empty() {
        f(&mut n.extras_mut().symbol_overrides);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut())
        && holds_changed_instance(&mask.art, names)
    {
        each_changed_instance(Arc::make_mut(&mut mask.art), names, f);
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds_changed_instance(c, names) {
            each_changed_instance(Arc::make_mut(c), names, f);
        }
    }
}

/// Each instance's appearance changes to objects of symbol `name`'s art follow those objects after
/// its art changed from `old` outside symbol editing (a graph in it drawn again): a change to an
/// object that is no longer there is dropped ([`follow_objects`]). Art that was one object and is now
/// a group with that object's id is the same object: a change to it stays on the whole art.
pub(crate) fn follow_art_change(d: &mut Document, name: &str, old: &Arc<Node>) {
    let Some(new) = d.symbols.iter().find(|s| s.name == name).map(|s| s.art.clone()) else { return };
    let parts = |art: &Arc<Node>| match (&art.kind, art.children()) {
        (NodeKind::Group { .. }, Some(ch)) => (ch.to_vec(), true),
        _ => (vec![art.clone()], false),
    };
    let same_id = old.id == new.id;
    let (old, new) = (parts(old), parts(&new));
    follow_objects(d, name, (&old.0, old.1), (&new.0, new.1), same_id && !old.1 && new.1);
}

/// Each instance's appearance changes to objects of symbol `name`'s art follow those objects
/// through an edit of the editing layer (see [`follow_paths`]), and keep only the changes the art
/// still draws ([`fit_parts`]). A fill on a nested instance that the edit expanded becomes a tint of
/// its art ([`vectorcraft_doc::symbol_overrides::follow_expanded`]). That covers the instances on the
/// layers and in the art of the document's other symbols, graph designs, pattern tiles (the tiles
/// pattern editing's Cancel puts back included) and brushes, opacity-mask art included.
/// The editing layer holds no instance of the symbol, since [`sync`] refuses one. The instances of the
/// symbol's variants and the variants' replaced nested instances follow the objects too.
fn follow_objects(d: &mut Document, name: &str, old: (&[Arc<Node>], bool), new: (&[Arc<Node>], bool), root_kept: bool) {
    for (variant, mut v) in d.symbol_variants().into_iter().filter(|(_, v)| v.of == name) {
        let before = v.swaps.clone();
        v.swaps.retain_mut(|swap| {
            let mut at = vec![SymbolOverride { path: std::mem::take(&mut swap.path), ..Default::default() }];
            follow_paths(&mut at, old, new, root_kept);
            at.pop().map(|o| swap.path = o.path).is_some()
        });
        v.swaps.sort_by(|a, b| a.path.cmp(&b.path));
        if v.swaps != before {
            d.set_symbol_variant(&variant, Some(&v));
        }
    }
    let names = d.symbol_family(name);
    let art = d.symbols.iter().find(|s| s.name == name).filter(|s| s.dynamic).map(|s| s.art.clone());
    let expanded = expanded_instances(old, new.0, root_kept);
    let mut follow = |o: &mut Vec<SymbolOverride>| {
        for (path, inst) in &expanded {
            vectorcraft_doc::symbol_overrides::follow_expanded(o, path, inst);
        }
        follow_paths(o, old, new, root_kept);
        match &art {
            Some(art) => fit_parts(o, art),
            None => o.clear(),
        }
    };
    let symbols = d.symbols.iter_mut().filter(|s| s.name != name).map(|s| &mut s.art);
    let trees = d.layers.iter_mut().chain(symbols).chain(d.graph_designs.iter_mut().map(|g| &mut g.art));
    let patterns = d.patterns.iter_mut().chain(d.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()));
    for root in trees.chain(patterns.flat_map(|p| &mut p.art)) {
        if holds_changed_instance(root, &names) {
            each_changed_instance(Arc::make_mut(root), &names, &mut follow);
        }
    }
    // The default brushes hold no instances, so only a stored library can change. A stored entry
    // whose art holds no changed instance, or that does not parse, is stored again as it was read;
    // a changed one is merged into its entry, which keeps the fields the brush definition does not read.
    let Some(stored) = d.unknown.get(vectorcraft_brush::DOC_KEY).and_then(Value::as_array).cloned() else { return };
    let mut changed = false;
    let lib: Vec<Value> = stored
        .into_iter()
        .map(|raw| {
            let Ok(mut b) = vectorcraft_brush::Brush::from_json(raw.clone()) else { return raw };
            if !b.art().into_iter().any(|n| holds_changed_instance(n, &names)) {
                return raw;
            }
            let base = serde_json::to_value(&b).unwrap_or_default();
            for art in b.art_mut() {
                if holds_changed_instance(art, &names) {
                    each_changed_instance(art, &names, &mut follow);
                }
            }
            changed = true;
            super::swatch::merge_stored(raw, &base, serde_json::to_value(&b).unwrap_or_default())
        })
        .collect();
    if changed {
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), Value::Array(lib));
    }
}

/// Copy dependent text layout and connector routes into the existing symbol tree and resolve wrap against
/// the shared artwork. The editing layer measures outlines and samples Repeater boundaries in
/// its own coordinates.
pub(crate) fn sync_text_layout(
    before: &Document,
    previous_art: &Document,
    d: &mut Document,
    wrap: &mut super::textwrap::WrapRefreshBudget,
) -> Result<bool> {
    fn updated(stored: &Arc<Node>, old: &Arc<Node>, edited: &Arc<Node>, inv: Affine) -> Option<Arc<Node>> {
        if Arc::ptr_eq(old, edited) {
            return None;
        }
        let mut copy = None;
        if let (NodeKind::Text(stored_text), NodeKind::Text(old_text), NodeKind::Text(text)) = (&stored.kind, &old.kind, &edited.kind)
            && old_text != text
        {
            let mut text = text.clone();
            // The editing layer's paint is in editor space. An unchanged paint keeps the definition's;
            // a changed one maps back by `inv` as [`sync`] maps the layer's art (`Node::transform`).
            if old_text.type_path_paint == text.type_path_paint {
                text.type_path_paint.clone_from(&stored_text.type_path_paint);
            } else {
                text.transform_type_path_paint(inv, &false.into());
            }
            text.xf = stored_text.xf;
            if text.wrap != stored_text.wrap {
                text.wrap.clone_from(&stored_text.wrap);
                super::typecmd::refresh_bounds(&mut text);
            }
            if text != *stored_text {
                let mut node = (**stored).clone();
                node.kind = NodeKind::Text(text);
                copy = Some(node);
            }
        }
        if old.extras().connector.is_some()
            && let (Some(old_path), Some(path)) = (old.path_data(), edited.path_data())
            && (old_path != path || old.extras().connector != edited.extras().connector)
        {
            let node = copy.get_or_insert_with(|| (**stored).clone());
            if let Some(stored_path) = node.path_data_mut() {
                *stored_path = path.clone();
                stored_path.transform(inv);
                // Editor copies have fresh IDs. Routing can remove a binding,
                // but a retained binding still uses the definition's target ID.
                node.extras_mut().connector = node.extras().connector.zip(edited.extras().connector).map(|(mut stored, edited)| {
                    stored.start = stored.start.filter(|_| edited.start.is_some());
                    stored.end = stored.end.filter(|_| edited.end.is_some());
                    stored.keep_copied_route = edited.keep_copied_route;
                    stored
                });
            }
        }
        // The ruler guides of a sublayer lie above its art, past the last stored child.
        if let (Some(stored_children), Some(old_children), Some(edited_children)) = (stored.children(), old.children(), edited.children()) {
            for (i, ((child, old), edited)) in stored_children.iter().zip(old_children).zip(edited_children).enumerate() {
                if let Some(child) = updated(child, old, edited, inv)
                    && let Some(children) = copy.get_or_insert_with(|| (**stored).clone()).children_mut()
                {
                    children[i] = child;
                }
            }
        }
        if let (Some(stored_mask), Some(old_mask), Some(edited_mask)) = (&stored.extras().mask, &old.extras().mask, &edited.extras().mask)
            && let Some(art) = updated(&stored_mask.art, &old_mask.art, &edited_mask.art, inv)
            && let Some(mask) = copy.get_or_insert_with(|| (**stored).clone()).extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
        copy.map(Arc::new)
    }

    let Some(edit) = &d.symbol_edit else { return Ok(false) };
    let Some(index) = d.symbols.iter().position(|s| s.name == edit.symbol) else { return Ok(false) };
    let (Some(old), Some(edited)) = (before.node(edit.layer).and_then(Node::children), d.node(edit.layer).and_then(Node::children)) else {
        return Ok(false);
    };
    let old = old.iter().filter(|n| !n.is_ruler_guide());
    let edited = edited.iter().filter(|n| !n.is_ruler_guide());
    let stored = &d.symbols[index].art;
    let inv = edit.xf.inverse();
    let new = if edit.group {
        let mut new = None;
        for (i, ((child, old), edited)) in stored.children().into_iter().flatten().zip(old).zip(edited).enumerate() {
            if let Some(child) = updated(child, old, edited, inv)
                && let Some(children) = new.get_or_insert_with(|| (**stored).clone()).children_mut()
            {
                children[i] = child;
            }
        }
        new.map(Arc::new)
    } else {
        old.zip(edited).next().and_then(|(old, edited)| updated(stored, old, edited, inv))
    };
    let art_changed = new.is_some() || !previous_art.symbols.iter().any(|symbol| symbol.name == edit.symbol && Arc::ptr_eq(&symbol.art, stored));
    if !art_changed {
        return Ok(false);
    }
    let candidate = new.as_ref().unwrap_or(stored);
    // The first symbol sync already resolved this definition. A fresh wrap pass is needed
    // when the editing-layer layout supplied text changes or a new wrap source outline.
    let wrapped = match &new {
        Some(new) => wrap.resolve(new, edit.group)?,
        None => None,
    };
    let reflowed = reflow_definition_threads(d, wrapped.as_ref().unwrap_or(candidate));
    let Some(new) = reflowed.or(wrapped).or(new) else { return Ok(false) };
    d.symbols[index].art = new;
    if let Some(edit) = &mut d.symbol_edit {
        edit.changed = true;
    }
    super::brushsym::derive_variants(d, wrap)?;
    Ok(true)
}

/// Use the editing layer's story when distributing text among definition frames. The two
/// copies can use different wrap outlines, so copying individual slices can leave text overset.
fn reflow_definition_threads(doc: &Document, art: &Arc<Node>) -> Option<Arc<Node>> {
    if doc.text_threads.is_empty() {
        return None;
    }
    let mut stored = HashMap::new();
    art.walk(&mut |node| {
        if let NodeKind::Text(t) = &node.kind
            && !matches!(t.kind, TextKind::Point)
        {
            stored.insert(node.id, t.as_ref());
        }
    });
    let mut updates = HashMap::new();
    // A thread can cross the editing layer. Reflow each uninterrupted run of frames that the
    // definition owns, using its existing continuation and keeping its text within those frames.
    let spans = doc.text_threads.iter().flat_map(|ids| ids.split(|id| !stored.contains_key(id)));
    for ids in spans.filter(|ids| ids.len() >= 2) {
        let Some(source): Option<Vec<_>> = ids
            .iter()
            .map(|id| match &doc.node(*id)?.kind {
                NodeKind::Text(t) => Some(t.as_ref()),
                _ => None,
            })
            .collect()
        else {
            continue;
        };
        let targets: Vec<_> = ids.iter().map(|id| stored[id]).collect();
        // A frame of the definition has the text space of its copy on the editing layer.
        let spaces: Vec<_> = source.iter().map(|t| t.xf).collect();
        // Fonts the file carries that the editing layer's frames keep measure and draw the definition's.
        let (fitted, fonts) = super::fileio::fit_in_edited_fonts(doc, &source, |fonts| {
            let mut runs = vectorcraft_text::thread::story(&source);
            super::fileio::name_story_fonts(&mut runs, fonts);
            // The frames of a story with no text can differ in style, and the definition's take each one's.
            let mut own = super::threads::empty_runs(&source);
            super::fileio::name_story_fonts(&mut own, fonts);
            let fragment = TypeFragment {
                runs,
                paras: vectorcraft_text::thread::story_paras(&source, &[]),
                ruby: vectorcraft_text::thread::story_ruby(&source),
            };
            ids.iter()
                .zip(&targets)
                .zip(super::threads::with_own_runs(super::threads::fitted_slices(&targets, &fragment, &source, (&source, &spaces)), own))
                .filter_map(|((id, t), (part, lead))| Some((*id, super::threads::fitted_frame(t, part, lead, t.optical_margin, t.vertical)?)))
                .collect()
        });
        for (id, mut next) in fitted {
            if !fonts.is_empty() {
                let Some(bound) = super::fileio::fitted_in_story_fonts(doc, stored[&id], next, &fonts) else { continue };
                next = bound;
            }
            updates.insert(id, next);
        }
    }
    replace_thread_frames(art, &mut updates)
}

fn replace_thread_frames(art: &Arc<Node>, updates: &mut HashMap<NodeId, TextObject>) -> Option<Arc<Node>> {
    if updates.is_empty() {
        return None;
    }
    if let Some(text) = updates.remove(&art.id) {
        let mut node = (**art).clone();
        node.kind = NodeKind::Text(Box::new(text));
        return Some(Arc::new(node));
    }
    let mut copy = None;
    for (i, child) in art.children().into_iter().flatten().enumerate() {
        if let Some(child) = replace_thread_frames(child, updates)
            && let Some(children) = copy.get_or_insert_with(|| (**art).clone()).children_mut()
        {
            children[i] = child;
        }
    }
    copy.map(Arc::new)
}

/// Whether `a` and `b`, an editing layer's art before and after an edit
/// ([`Document::edit_layer_art`]), are the same objects. A sublayer that holds ruler guides is a
/// new copy without them each time, so sublayers are compared by what they are and hold.
fn same_art(a: &[Arc<Node>], b: &[Arc<Node>]) -> bool {
    let emptied = |n: &Node| {
        let mut n = n.clone();
        if let Some(ch) = n.children_mut() {
            ch.clear();
        }
        n
    };
    let same = |a: &Arc<Node>, b: &Arc<Node>| {
        Arc::ptr_eq(a, b)
            || a.is_layer()
                && b.is_layer()
                && same_art(a.children().map_or(&[], Vec::as_slice), b.children().map_or(&[], Vec::as_slice))
                && emptied(a) == emptied(b)
    };
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

/// Put the ruler guides on sublayer `from` and on its sublayers back above the art of `to`, the
/// same sublayer after its art was replaced by art without guides. Does nothing when there are none.
fn put_guides_back(from: &Node, to: &mut Arc<Node>) {
    if !from.holds_ruler_guides() {
        return;
    }
    let (Some(held), Some(ch)) = (from.children(), Arc::make_mut(to).children_mut()) else { return };
    for (from, to) in held.iter().filter(|c| !c.is_ruler_guide()).zip(ch.iter_mut()) {
        put_guides_back(from, to);
    }
    ch.extend(held.iter().filter(|c| c.is_ruler_guide()).cloned());
}

/// Write the editing layer's art back into the symbol (called after every edit, with the document
/// as it was before); each instance of a dynamic symbol keeps its appearance changes to the objects
/// the art still has. Leaves the mode when the symbol or the layer is gone. Refuses art that holds
/// an instance of the symbol itself. Reports whether pixel alignment moved geometry or rounded a painted stroke.
pub(crate) fn sync(before: &Document, d: &mut Document, wrap: &mut super::textwrap::WrapRefreshBudget) -> Result<bool> {
    let Some(snapped) = write_back(before, d, wrap)? else { return Ok(false) };
    // Before connectors, wrapped type and dimensions measure the instances of the symbol's variants.
    super::brushsym::derive_variants(d, wrap)?;
    Ok(snapped)
}

/// The symbol being edited in `d` when [`sync`] has yet to write the art of its editing layer back: the
/// layer's art changed since `before`, and the symbol's own art did not.
pub(super) fn waits_for_sync(before: &Document, d: &Document) -> Option<String> {
    let edit = d.symbol_edit.as_ref()?;
    before.symbol_edit.as_ref().filter(|b| b.layer == edit.layer)?;
    let art = |d: &Document| d.symbols.iter().find(|s| s.name == edit.symbol).map(|s| s.art.clone());
    if !Arc::ptr_eq(&art(before)?, &art(d)?) {
        return None;
    }
    let (old, new) = (before.edit_layer_art(edit.layer)?, d.edit_layer_art(edit.layer)?);
    (!same_art(&old, &new)).then(|| edit.symbol.clone())
}

/// [`sync`] without the art of the symbol's variants. `None` when it writes nothing back.
pub(super) fn write_back(before: &Document, d: &mut Document, wrap: &mut super::textwrap::WrapRefreshBudget) -> Result<Option<bool>> {
    let Some(se) = d.symbol_edit.clone() else { return Ok(None) };
    // The layer's art: ruler guides on it and on its sublayers are not part of the symbol.
    let art = d.edit_layer_art(se.layer);
    let (Some(art), Some(index)) = (art, d.symbols.iter().position(|x| x.name == se.symbol)) else {
        d.symbol_edit = None;
        let _ = d.remove_edit_layer(se.layer);
        return Ok(None);
    };
    // Entering, and edits that left the layer's art alone, write nothing.
    let (old, old_group) = match before.symbol_edit.as_ref().filter(|b| b.layer == se.layer) {
        None => return Ok(None),
        Some(b) => match before.edit_layer_art(se.layer) {
            // Turning on Align to Pixel Grid writes the art back too, so the layer shows it snapped.
            Some(old) if same_art(&old, &art) && (before.symbol_pixel_aligned(&se.symbol) || !d.symbol_pixel_aligned(&se.symbol)) => {
                return Ok(None);
            }
            old => (old.unwrap_or_default(), b.group),
        },
    };
    if art.iter().any(|n| d.art_holds_symbol(n, &se.symbol)) {
        return Err(EngineError::Other("a symbol can't hold an instance of itself".into()));
    }
    let inv = se.xf.inverse();
    let mut masks = TransformedMasks::default();
    // The gradients that effects fit to the shapes they make keep their look in the symbol.
    let drawn = Node::group(se.layer, art.clone());
    let drawn = vectorcraft_render::effects::pinned_as_drawn(d, &drawn).unwrap_or(drawn);
    let parts: Vec<Arc<Node>> = drawn
        .children()
        .into_iter()
        .flatten()
        .map(|n| {
            let mut n = (**n).clone();
            n.transform_with(inv, false, &mut masks);
            Arc::new(n)
        })
        .collect();
    // Once the layer's objects make a group, later edits give that group its members.
    let (new_art, group) = if se.group {
        let mut g = (*d.symbols[index].art).clone();
        if let Some(ch) = g.children_mut() {
            *ch = parts;
        }
        (g, true)
    } else {
        match <[Arc<Node>; 1]>::try_from(parts) {
            Ok([one]) => (Arc::unwrap_or_clone(one), false),
            Err(parts) => {
                let id = d.alloc_id();
                (Node::group(id, parts), true)
            }
        }
    };
    d.symbols[index].art = Arc::new(new_art);
    follow_objects(d, &se.symbol, (&old, old_group), (&art, group), false);
    // A pixel-aligned symbol stores its art on the pixel grid while it is edited too, and the
    // editing layer shows the snapped art.
    let (stored_changed, snapped) = if d.symbol_pixel_aligned(&se.symbol) { super::object::snap_symbol_art(d, &se.symbol) } else { (false, false) };
    if stored_changed {
        let stored = &d.symbols[index].art;
        let snapped: Vec<Arc<Node>> = if group { stored.children().map(|c| c.to_vec()).unwrap_or_default() } else { vec![stored.clone()] };
        let mut snapped = snapped.into_iter().map(|n| {
            let mut n = (*n).clone();
            n.transform_with(se.xf, false, &mut masks);
            Arc::new(n)
        });
        if let Some(ch) = d.node_mut(se.layer).and_then(Node::children_mut) {
            for c in ch.iter_mut().filter(|c| !c.is_ruler_guide()) {
                if let Some(mut n) = snapped.next() {
                    put_guides_back(c, &mut n);
                    *c = n;
                }
            }
        }
    }
    let art = &mut d.symbols[index].art;
    if let Some(wrapped) = wrap.resolve(art, group)? {
        *art = wrapped;
    }
    if let Some(e) = d.symbol_edit.as_mut() {
        e.changed = true;
        e.group = group;
    }
    Ok(Some(snapped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Symbol};

    #[test]
    fn review_symbol_writeback_reflows_the_story_with_definition_wrap() {
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.add_layer(Some("Editing"));
        let story = "word ".repeat(14);
        let first = doc.alloc_id();
        let second = doc.alloc_id();
        let frame = |id, text, x, height| {
            let mut t = TextObject::point(Point::new(x, 0.0), text, Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, height)) };
            Node::new(id, NodeKind::Text(Box::new(t)))
        };
        let first_frame = frame(first, "", 0.0, 32.0);
        let second_frame = frame(second, "", 170.0, 150.0);
        let mut obstacle = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 105.0, 40.0)), Appearance::default_art());
        obstacle.extras_mut().wrap = Some(Default::default());
        let root = Node::group(doc.alloc_id(), vec![Arc::new(first_frame.clone()), Arc::new(second_frame.clone()), Arc::new(obstacle.clone())]);
        doc.symbols.push(Symbol { name: "Threaded".into(), dynamic: false, art: Arc::new(root) });
        let xf = Affine::rotate(0.35);
        obstacle.transform(Affine::translate((0.0, 100.0)), false);
        for mut part in [first_frame, second_frame, obstacle] {
            part.transform(xf, false);
            doc.insert(Some(layer), usize::MAX, part).unwrap();
        }
        doc.symbol_edit = Some(SymbolEdit {
            symbol: "Threaded".into(),
            layer,
            instance: None,
            xf,
            group: true,
            changed: false,
            back_isolation: None,
            back_layer: None,
        });
        doc.text_threads.push(vec![first, second]);
        let before = doc.clone();
        let Some(NodeKind::Text(t)) = doc.node_mut(first).map(|n| &mut n.kind) else { panic!("frame") };
        t.runs = TextObject::point(Point::ZERO, &story, Default::default()).runs;
        super::super::textwrap::refresh(&before, &mut doc);
        super::super::threads::reflow(&before, &mut doc);
        let plain = |node: &Node| match &node.kind {
            NodeKind::Text(t) => t.plain_text(),
            _ => panic!("text frame"),
        };
        assert!(!plain(doc.node(first).unwrap()).is_empty(), "the first editing frame has space");
        assert!(sync_text_layout(&before, &before, &mut doc, &mut crate::cmd::textwrap::WrapRefreshBudget::new()).unwrap());
        let stored = doc.symbols[0].art.children().unwrap();
        assert!(plain(&stored[0]).is_empty(), "the definition's first frame is fully wrapped");
        assert_eq!(plain(&stored[1]), story, "the second frame receives the entire story");
        assert!(!plain(doc.node(first).unwrap()).is_empty(), "the editing layer keeps its own split");
    }

    /// The frames of a story with no text give the symbol's art each their own font, not the first frame's.
    #[test]
    fn symbol_writeback_keeps_the_fonts_of_an_empty_storys_frames() {
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.add_layer(Some("Editing"));
        let (first, second) = (doc.alloc_id(), doc.alloc_id());
        let frame = |id, x, family: &str, style: &str| {
            let mut t = TextObject::point(Point::new(x, 0.0), "", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0)) };
            t.runs[0].style.font_family = family.into();
            t.runs[0].style.font_style = style.into();
            Node::new(id, NodeKind::Text(Box::new(t)))
        };
        let frames = |style| [frame(first, 0.0, "Source Sans 3", style), frame(second, 150.0, "Source Serif 4", style)];
        let art = Arc::new(Node::group(doc.alloc_id(), frames("Regular").map(Arc::new).to_vec()));
        for part in frames("Bold") {
            doc.insert(Some(layer), usize::MAX, part).unwrap();
        }
        doc.text_threads.push(vec![first, second]);
        let written = reflow_definition_threads(&doc, &art).expect("the art takes the edited style");
        let fonts: Vec<_> = written
            .children()
            .unwrap()
            .iter()
            .map(|node| match &node.kind {
                NodeKind::Text(t) => (t.runs.len(), t.runs[0].style.font_family.clone(), t.runs[0].style.font_style.clone()),
                _ => panic!("text frame"),
            })
            .collect();
        assert_eq!(fonts, [(1, "Source Sans 3".into(), "Bold".into()), (1, "Source Serif 4".into(), "Bold".into())]);
    }

    #[test]
    fn symbol_writeback_keeps_type_path_paint_in_symbol_space() {
        use vectorcraft_color::{Color, Gradient, GradientGeom, GradientPaint, Paint};
        let ramp = GradientPaint {
            geom: Some(GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(100.0, 0.0), aspect: 1.0, focal: None }),
            ..GradientPaint::new(Gradient::default())
        };
        let gradient = |ap: &Appearance| match ap.fill().map(|f| &f.paint) {
            Some(Paint::Gradient(g)) => (**g).clone(),
            _ => panic!("gradient fill"),
        };
        // An area text frame with a placed gradient on its type path, edited in a turned and moved
        // editor. `recolor` changes the paint on the editing layer as well as the text.
        let run = |recolor: bool| {
            let mut doc = Document::new(300.0, 200.0);
            let layer = doc.add_layer(Some("Editing"));
            let id = doc.alloc_id();
            let mut t = TextObject::point(Point::ZERO, "word", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::Gradient(Box::new(ramp.clone())), Paint::None, 0.0)));
            let frame = Node::new(id, NodeKind::Text(Box::new(t)));
            doc.symbols.push(Symbol { name: "Painted".into(), dynamic: false, art: Arc::new(frame.clone()) });
            let xf = Affine::translate((40.0, 10.0)) * Affine::rotate(0.35);
            let mut part = frame;
            part.transform(xf, false);
            doc.insert(Some(layer), usize::MAX, part).unwrap();
            doc.symbol_edit = Some(SymbolEdit {
                symbol: "Painted".into(),
                layer,
                instance: None,
                xf,
                group: false,
                changed: false,
                back_isolation: None,
                back_layer: None,
            });
            let before = doc.clone();
            let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("frame") };
            t.runs = TextObject::point(Point::ZERO, "word word word", Default::default()).runs;
            if recolor {
                let Some(Paint::Gradient(g)) = t.type_path_paint.as_deref_mut().and_then(|ap| ap.fill_mut()).map(|f| &mut f.paint) else {
                    panic!("editor gradient")
                };
                g.gradient.stops[0].color = Color::rgb8(255, 0, 0);
            }
            assert!(sync_text_layout(&before, &before, &mut doc, &mut crate::cmd::textwrap::WrapRefreshBudget::new()).unwrap());
            let NodeKind::Text(stored) = &doc.symbols[0].art.kind else { panic!("definition text") };
            gradient(stored.type_path_paint.as_deref().expect("definition paint"))
        };
        assert_eq!(run(false), ramp, "an unchanged paint keeps the definition's gradient");
        let recolored = run(true);
        assert_eq!(recolored.gradient.stops[0].color, Color::rgb8(255, 0, 0), "the edited color reaches the definition");
        let geom = recolored.geom.expect("placed gradient");
        let near = |a: Point, b: Point| (a - b).hypot() < 1e-9;
        assert!(near(geom.start, Point::new(0.0, 0.0)) && near(geom.end, Point::new(100.0, 0.0)), "the gradient stays in symbol space: {geom:?}");
    }
}
