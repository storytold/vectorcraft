//! Object → Text Wrap: area type flows around wrap objects stacked above it in the same layer.
//!
//! A wrap object carries [`TextWrap`] options (`Node::wrap`). After every edit [`refresh`]
//! resolves, for each area text object, the outlines of the wrap objects above it into
//! `TextObject::wrap` (text space); the layout engine subtracts them from each line's span.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, TextWrap};
use vectorcraft_tools::builder::{is_live_paint, sources};

use super::typecmd::refresh_bounds;
use super::{CommandSpec, EngineError, Result, Session, bad, checked_ids_or_selection, cmd, has_selection, number_or, switch_or};

/// Share the copy budget for stored-art writeback and automatic layer reflow
/// across all roots and passes of one edit.
pub(crate) struct WrapRefreshBudget(usize);

impl WrapRefreshBudget {
    pub(crate) fn new() -> Self {
        Self(MAX_WRAP_WORK)
    }

    /// A budget with nothing left.
    #[cfg(test)]
    pub(crate) fn spent() -> Self {
        Self(0)
    }

    pub(crate) fn resolve(&mut self, art: &Arc<Node>, group: bool) -> Result<Option<Arc<Node>>> {
        let units = vectorcraft_doc::text::symbol_wrap_copy_units(art, group);
        self.charge(units, "Text Wrap: stored artwork exceeds the wrap work limit")?;
        Ok(vectorcraft_doc::text::resolve_symbol_wrap(art, group, refresh_bounds))
    }

    pub(crate) fn refresh_layers(&mut self, before: &Document, doc: &mut Document) -> Result<()> {
        let changed = vectorcraft_doc::text::resolve_wrap_bounded(before, doc, &mut self.0)
            .ok_or_else(|| EngineError::Other("Text Wrap: layer refresh exceeds the wrap work limit".into()))?;
        refresh_layout_bounds(doc, changed);
        Ok(())
    }

    /// Whether the refreshes after an edit of `before` to `doc` fit in one budget. They can write the
    /// art of a symbol being edited back, and reflow its layer, a second time.
    pub(crate) fn fits(before: &Document, doc: &Document) -> bool {
        let (mut budget, mut doc) = (Self::new(), doc.clone());
        let editing = doc.symbol_edit.is_some();
        (!editing || super::symboledit::sync(before, &mut doc, &mut budget).is_ok())
            && vectorcraft_doc::text::resolve_wrap_bounded(before, &mut doc, &mut budget.0).is_some()
            && (!editing || budget.0 >= MAX_WRAP_WORK / 2)
    }

    fn charge(&mut self, units: usize, message: &str) -> Result<()> {
        self.0 = self.0.checked_sub(units).ok_or_else(|| EngineError::Other(message.into()))?;
        Ok(())
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.textWrap.make",
            "Make",
            ["Object", "Text Wrap"],
            None,
            "{offset?: pt (6), invert?: bool, ids?} area type below the selected objects (same layer) wraps around them; \
             a selected type object with another selected object above it in its layer is the text to wrap, not a wrap object, and loses a wrap it had; \
             offset -1000 to 1000 (a negative one lets the text that far into them); an offset outside that range or not a number, \
             or an invert that is not true or false, is an error → {ids (the wrap objects), \
             warning? (no area type lies below any of them, or the objects have no area for text to wrap around)}",
            has_selection,
            make
        ),
        cmd!("object.textWrap.release", "Release", ["Object", "Text Wrap"], None, "{ids?} → {ids}", has_selection, release),
        cmd!(
            "object.textWrap.options",
            "Text Wrap Options…",
            ["Object", "Text Wrap"],
            None,
            "{offset?: pt, invert?: bool, ids?} set the options of the selected wrap objects, leaving out the type selected below them as Make does (offset -1000 to 1000; a negative one lets text into the objects); an offset outside that range or not a number, or an invert that is not true or false, is an error; no options → the current {offset, invert}",
            has_selection,
            options
        ),
    ]
}

/// The warning Make gives when no area type lies below any of its wrap objects in their layer.
pub const NO_AREA_TYPE_BELOW: &str = "Text Wrap: no area type lies below these objects in their layer, so no text wraps around them. Move the objects above the area type with Object › Arrange › Bring to Front. Point type does not wrap.";

/// The warning Make gives when area type lies below the wrap objects but their outlines are empty.
pub const NO_WRAP_AREA: &str = "Text Wrap: these objects have no area for text to wrap around.";

/// The Offset a wrap object takes, in points.
pub const TEXT_WRAP_OFFSET_RANGE: std::ops::RangeInclusive<f64> = -1000.0..=1000.0;

/// The options `p` gives, with `base` for an omitted `offset` or `invert`. An `offset` that is
/// not a number or lies outside [`TEXT_WRAP_OFFSET_RANGE`], or an `invert` that is not true or false,
/// is an error. `base`'s offset is kept as it is.
fn wrap_param(p: &Value, base: TextWrap, cmd: &str) -> Result<TextWrap> {
    let key = "offset";
    let given = p.get(key).is_some_and(|v| !v.is_null());
    let offset = number_or(p, key, base.offset, cmd)?;
    if given && !TEXT_WRAP_OFFSET_RANGE.contains(&offset) {
        let (lo, hi) = (TEXT_WRAP_OFFSET_RANGE.start(), TEXT_WRAP_OFFSET_RANGE.end());
        return Err(bad(cmd, format!("`{key}` must be from {lo} to {hi}")));
    }
    Ok(TextWrap { offset, invert: switch_or(p, "invert", base.invert, cmd)? })
}

/// The type objects of `ids` that lie below another of `ids` in their layer: the text Make wraps
/// when the wrap objects and the type are selected together. Make leaves them out of the wrap
/// objects, and takes the wrap off any of them that has one.
fn type_to_wrap(d: &Document, ids: &[NodeId]) -> HashSet<NodeId> {
    let wanted: HashSet<NodeId> = ids.iter().copied().collect();
    // One pass in paint order: each selected type object with its layer and place, and the place of
    // the topmost selected object other than a layer in each layer.
    let mut texts = vec![];
    let mut top: HashMap<usize, usize> = HashMap::new();
    let mut at = 0usize;
    for (layer, l) in d.layers.iter().enumerate() {
        l.walk(&mut |n| {
            if wanted.contains(&n.id) {
                match n.kind {
                    NodeKind::Layer { .. } => {}
                    NodeKind::Text(_) => {
                        texts.push((n.id, layer, at));
                        top.insert(layer, at);
                    }
                    _ => {
                        top.insert(layer, at);
                    }
                }
            }
            at += 1;
        });
    }
    texts.into_iter().filter(|(_, layer, at)| top.get(layer).is_some_and(|t| t > at)).map(|(id, _, _)| id).collect()
}

/// Whether `n` is an Image Trace object whose hidden image holds text wrap options, which a tracing
/// too large to take them leaves there.
fn image_holds_wrap(n: &Node) -> bool {
    super::is_trace_group(n) && n.children().and_then(|c| c.first()).is_some_and(|image| image.extras().wrap.is_some())
}

/// Is `n` a compound path or a live object whose text wrap stands in for that of the objects it is
/// made of, its children? A Live Paint group's are in its sources group.
fn stands_in_for_children(n: &Node) -> bool {
    matches!(
        n.kind,
        NodeKind::Compound { .. } | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. }
    )
}

/// The text wrap options that shown object `id`, without any of its own, takes along when it goes
/// from container `from` to container `to` (`None`: into no container of the document), before or
/// after the move: those of the innermost live object or compound path it leaves that has some,
/// looking out from `from` as far as the first plain group or layer. The boundary of a Repeater takes
/// none.
pub(crate) fn wrap_to_take_along(d: &Document, id: NodeId, from: NodeId, to: Option<NodeId>) -> Option<TextWrap> {
    let holder = wrap_holder_left(d, id, from, to)?;
    // The outline of a Live Paint group counts the art drawn in it, also the paths of a compound path,
    // so that art is no larger than the group was before the move.
    if is_live_paint(holder) {
        let mut at = from;
        while d.node(at).is_some_and(|n| n.visible && matches!(n.kind, NodeKind::Compound { .. })) {
            at = d.parent_of(at)?;
        }
        if at == holder.id {
            return holder.extras().wrap;
        }
    }
    wrap_from_holder(holder, std::slice::from_ref(d.node(id)?))
}

/// The text wrap options that `art`, an object or the pieces copied of one, takes along from `holder`
/// ([`wrap_holder_left`]). None when its outlines together are too large for them.
pub(crate) fn wrap_from_holder(holder: &Node, art: &[Node]) -> Option<TextWrap> {
    // An object is no larger than the compound path it was in.
    let part = matches!(holder.kind, NodeKind::Compound { .. });
    if part { holder.extras().wrap } else { holder.text_wrap_to_give(art) }
}

/// The live object or compound path whose text wrap options object `id` takes along
/// ([`wrap_to_take_along`]).
pub(crate) fn wrap_holder_left(d: &Document, id: NodeId, from: NodeId, to: Option<NodeId>) -> Option<&Node> {
    d.node(id).filter(|n| n.visible && n.extras().wrap.is_none())?;
    let stays_in = to.and_then(|to| d.ancestry(to)).unwrap_or_default();
    // The object left last, and whether it is the sources group of the Live Paint or Shaper group
    // around it.
    let (mut left, mut is_sources) = (id, false);
    for at in d.ancestry(from)?.into_iter().rev() {
        let holder = d.node(at).filter(|_| !stays_in.contains(&at))?;
        // Art drawn in a Live Paint group beside its faces and edges.
        let drawn = !is_sources && is_live_paint(holder) && d.node(left).is_some_and(|n| !super::buildcmds::is_face_or_edge(n));
        if is_sources || drawn || stands_in_for_children(holder) {
            if holder.repeater_boundary() == Some(left) {
                return None;
            }
            if holder.extras().wrap.is_some() {
                return Some(holder);
            }
            is_sources = false;
        } else {
            let around = d.parent_of(at).and_then(|p| d.node(p));
            is_sources = around.is_some_and(|p| {
                is_live_paint(p) && sources(p).is_some_and(|s| s.id == at) || super::shaper::source_group(p).is_some_and(|s| s.id == at)
            });
            if !is_sources {
                return None;
            }
        }
        left = at;
    }
    None
}

/// Object `id`, before it moves, with the text wrap options it takes along to container `to`
/// ([`wrap_to_take_along`]).
pub(crate) fn taken_to(d: &Document, id: NodeId, to: Option<NodeId>) -> Option<Cow<'_, Node>> {
    let n = d.node(id)?;
    let Some(wrap) = d.parent_of(id).and_then(|from| wrap_to_take_along(d, id, from, to)) else { return Some(Cow::Borrowed(n)) };
    let mut n = n.clone();
    n.extras_mut().wrap = Some(wrap);
    Some(Cow::Owned(n))
}

/// Give `made`, the one object that takes the place of objects `ids` where the last of them is, the
/// text wrap options they share ([`Node::take_shared_text_wrap`]), each with those it takes along
/// ([`taken_to`]).
pub(crate) fn share_wrap(d: &Document, made: &mut Node, ids: &[NodeId]) {
    let to = ids.last().and_then(|id| d.parent_of(*id));
    let taken: Vec<Cow<'_, Node>> = ids.iter().filter_map(|id| taken_to(d, *id, to)).collect();
    let sources: Vec<&Node> = taken.iter().map(Cow::as_ref).collect();
    made.take_shared_text_wrap(&sources);
}

/// [`Document::wrap`], with the text wrap options that each object of `ids` takes along to the new
/// object from a live object or compound path it leaves ([`wrap_to_take_along`]).
pub(crate) fn wrap_objects(
    d: &mut Document,
    ids: &[NodeId],
    make: impl FnOnce(Vec<Arc<Node>>) -> Node,
) -> std::result::Result<NodeId, vectorcraft_doc::DocError> {
    let to = ids.last().and_then(|id| d.parent_of(*id));
    let wraps: Vec<Option<TextWrap>> = ids.iter().map(|id| wrap_to_take_along(d, *id, d.parent_of(*id)?, to)).collect();
    d.wrap(ids, |nodes| {
        let taken = nodes.into_iter().zip(wraps).map(|(n, wrap)| if wrap.is_some() { Node::with_text_wrap(&n, wrap) } else { n });
        make(taken.collect())
    })
}

/// Take the text wrap options off the shown objects that live object or compound path `n` is made
/// of, and those drawn in a Live Paint group, so they do not come back when it is released. The live
/// objects among them lose the options they hold in the same way, with or without some of their own.
fn clear_held_wrap(n: &mut Node) {
    fn clear(c: &mut Arc<Node>) {
        let own = c.extras().wrap.is_some() || image_holds_wrap(c);
        // An object without options in it stays shared with the undo history.
        if c.visible && (own || (is_live_paint(c) || stands_in_for_children(c)) && c.holds_text_wrap()) {
            set_wrap(Arc::make_mut(c), None);
        }
    }

    let live_paint = is_live_paint(n);
    if !live_paint && !stands_in_for_children(n) {
        return;
    }
    let held_in = if live_paint { sources(n).map(|s| s.id) } else { None };
    let boundary = n.repeater_boundary();
    for c in n.children_mut().into_iter().flatten() {
        if Some(c.id) == held_in {
            Arc::make_mut(c).children_mut().into_iter().flatten().for_each(clear);
        } else if Some(c.id) != boundary {
            clear(c);
        }
    }
}

/// Set the text wrap options of `n`. The hidden image of an Image Trace object loses the ones it
/// holds, and with none to set so do the objects of a live object or compound path
/// ([`clear_held_wrap`]), so they do not come back after these.
fn set_wrap(n: &mut Node, wrap: Option<TextWrap>) {
    if wrap.is_none() {
        clear_held_wrap(n);
    }
    if image_holds_wrap(n)
        && let Some(image) = n.children_mut().and_then(|c| c.first_mut())
    {
        Arc::make_mut(image).extras_mut().wrap = None;
    }
    n.extras_mut().wrap = wrap;
}

fn make(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = checked_ids_or_selection(s, p, "object.textWrap.make")?;
    let w = wrap_param(p, TextWrap::default(), "object.textWrap.make")?;
    let (objects, text, changed) = {
        let d = &s.doc()?.doc;
        let text = type_to_wrap(d, &ids);
        let objects: Vec<NodeId> = ids.iter().copied().filter(|i| !text.contains(i)).collect();
        for id in &objects {
            if d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Layer { .. })) {
                return Err(EngineError::Other("layers can't be wrap objects".into()));
            }
        }
        let changed = objects.iter().any(|i| d.node(*i).is_some_and(|n| n.extras().wrap != Some(w) || image_holds_wrap(n)))
            || text.iter().any(|i| d.node(*i).is_some_and(|n| n.extras().wrap.is_some()));
        (objects, text, changed)
    };
    if changed {
        s.edit("Make Text Wrap", |d, _| {
            for id in &objects {
                set_wrap(d.node_mut(*id).ok_or(EngineError::NoNode(*id))?, Some(w));
            }
            for id in &text {
                d.node_mut(*id).ok_or(EngineError::NoNode(*id))?.extras_mut().wrap = None;
            }
            Ok(())
        })?;
    }
    let mut out = json!({ "ids": objects.iter().map(|i| i.0).collect::<Vec<_>>() });
    let mut wraps = false;
    vectorcraft_doc::text::wrap_source_objects(&s.doc()?.doc, &objects, |_, sources| wraps |= sources.iter().any(|n| objects.contains(&n.id)));
    if !wraps {
        let text_below = vectorcraft_doc::text::has_area_type_below(&s.doc()?.doc, &objects);
        out["warning"] = json!(if text_below { NO_WRAP_AREA } else { NO_AREA_TYPE_BELOW });
    }
    Ok(out)
}

fn release(s: &mut Session, p: &Value) -> Result<Value> {
    let ids: Vec<NodeId> = {
        let d = &s.doc()?.doc;
        checked_ids_or_selection(s, p, "object.textWrap.release")?
            .into_iter()
            .filter(|i| d.node(*i).is_some_and(|n| n.extras().wrap.is_some() || image_holds_wrap(n)))
            .collect()
    };
    if ids.is_empty() {
        return Err(EngineError::Other("Text Wrap: select a wrap object".into()));
    }
    s.edit("Release Text Wrap", |d, _| {
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                set_wrap(n, None);
            }
        }
        Ok(())
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

fn options(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = checked_ids_or_selection(s, p, "object.textWrap.options")?;
    // The type selected below the wrap objects is the text they wrap, as in Make.
    let (ids, current) = {
        let d = &s.doc()?.doc;
        let text = type_to_wrap(d, &ids);
        let ids: Vec<NodeId> = ids.into_iter().filter(|i| !text.contains(i)).collect();
        let current = ids.iter().find_map(|i| d.node(*i).and_then(|n| n.extras().wrap)).unwrap_or_default();
        (ids, current)
    };
    if ["offset", "invert"].iter().all(|k| super::given(p, k).is_none()) {
        return Ok(json!({ "offset": current.offset, "invert": current.invert }));
    }
    let w = wrap_param(p, current, "object.textWrap.options")?;
    let changed = {
        let d = &s.doc()?.doc;
        let differs = |n: &Node| !matches!(n.kind, NodeKind::Layer { .. }) && (n.extras().wrap != Some(w) || image_holds_wrap(n));
        ids.iter().any(|i| d.node(*i).is_some_and(differs))
    };
    if !changed {
        return Ok(json!({ "offset": w.offset, "invert": w.invert }));
    }
    s.edit("Text Wrap Options", |d, _| {
        for id in &ids {
            if let Some(n) = d.node_mut(*id)
                && !matches!(n.kind, NodeKind::Layer { .. })
            {
                set_wrap(n, Some(w));
            }
        }
        Ok(())
    })?;
    Ok(json!({ "offset": w.offset, "invert": w.invert }))
}

/// Limit the anchors, subpaths and shapes copied into area type from a file's wrap objects, with the
/// work of finding where the members of clipping paths overlap.
pub(super) const MAX_WRAP_WORK: usize = vectorcraft_doc::text::MAX_WRAP_WORK;

/// A wrap object can contain type. Its saved outline may have been measured in a different
/// font. Resolve it after the text and its inline graphics have their bounds for the first
/// frame. Only a thread whose wrap changed should lose its saved split.
pub(crate) fn refresh_after_measurement(doc: &mut Document) -> Option<&'static str> {
    let units = vectorcraft_doc::text::wrap_copy_units(doc);
    if units == 0 {
        let has_saved_wrap = doc.layers.iter().any(|layer| {
            let mut saved = false;
            layer.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    saved |= matches!(t.kind, vectorcraft_doc::text::TextKind::Area { .. }) && !t.wrap.is_empty();
                }
            });
            saved
        });
        if !has_saved_wrap {
            return None;
        }
    }
    if units > MAX_WRAP_WORK {
        return Some("Text Wrap kept its saved shapes because rebuilding them would copy too many outlines.");
    }
    let before = (!doc.text_threads.is_empty()).then(|| doc.clone());
    let changed = vectorcraft_doc::text::resolve_wrap(None, doc);
    if changed.is_empty() {
        return None;
    }
    for id in changed {
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            super::typecmd::refresh_bounds_for_first_frame(t);
        }
    }
    if let Some(before) = before {
        super::fileio::reflow_threads_keeping_file_fonts(&before, doc);
    }
    None
}

/// Whether the area type of `doc` has the shapes the wrap objects in `doc` give it, as large and in
/// the same place but for the rounding of objects moved together. False for type copied without its
/// wrap object or with one of another layer, and when there is nothing to resolve or too much of it.
pub(crate) fn wrapped_as_stored(doc: &Document) -> bool {
    if !(1..=MAX_WRAP_WORK).contains(&vectorcraft_doc::text::wrap_copy_units(doc)) {
        return false;
    }
    let near = |a: Option<craft_geom::Rect>, b: Option<craft_geom::Rect>| match (a, b) {
        (Some(a), Some(b)) => [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= 1e-6),
        (a, b) => a.is_none() && b.is_none(),
    };
    let mut resolved = doc.clone();
    let changed = vectorcraft_doc::text::resolve_wrap(None, &mut resolved);
    changed.into_iter().all(|id| match (doc.node(id).map(|n| &n.kind), resolved.node(id).map(|n| &n.kind)) {
        (Some(NodeKind::Text(stored)), Some(NodeKind::Text(now))) => {
            stored.wrap.len() == now.wrap.len()
                && stored.wrap.iter().zip(&now.wrap).all(|(a, b)| a.wrap == b.wrap && near(a.path.bounds(), b.path.bounds()))
        }
        _ => false,
    })
}

/// Re-resolve the wrap shapes of every area text object (called after each edit).
pub(crate) fn refresh(before: &Document, doc: &mut Document) {
    let changed = vectorcraft_doc::text::resolve_wrap(Some(before), doc);
    refresh_layout_bounds(doc, changed);
}

fn refresh_layout_bounds(doc: &mut Document, changed: Vec<NodeId>) {
    for id in changed {
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            refresh_bounds(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::NodeKind;

    use crate::{NodeId, Session};

    fn lines(s: &Session, id: u64) -> Vec<(f64, f64)> {
        let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(NodeId(id)).map(|n| n.kind.clone()) else { panic!() };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.iter().map(|l| l.avail).collect()
    }

    /// The baseline and the span of each line: an object as wide as the frame moves lines down and
    /// leaves their spans as they are.
    fn placed_lines(s: &Session, id: u64) -> Vec<(f64, (f64, f64))> {
        let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(NodeId(id)).map(|n| n.kind.clone()) else { panic!() };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.iter().map(|l| (l.baseline, l.avail)).collect()
    }

    /// Invalid explicit ids must not turn a requested multi-object edit into a partial one.
    #[test]
    fn text_wrap_commands_reject_malformed_target_lists_without_editing() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();

        let before = s.doc().unwrap().history.undo.len();
        for command in ["object.textWrap.make", "object.textWrap.release", "object.textWrap.options"] {
            for ids in [json!([id, "invalid"]), json!([id, 99999]), json!({"not": "an array"})] {
                let e = s.execute(command, &json!({"ids": ids, "offset": 12})).unwrap_err().to_string();
                assert!(e.contains("id") || e.contains("array"), "{command}: {e}");
                assert_eq!(s.doc().unwrap().history.undo.len(), before, "{command} added history on error");
                assert!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.is_none());
                assert!(s.doc().unwrap().doc.node(NodeId(other)).unwrap().extras().wrap.is_none());
            }
        }

        s.execute("object.textWrap.make", &json!({"ids": [id]})).unwrap();
        assert!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.is_some());
        assert!(s.doc().unwrap().doc.node(NodeId(other)).unwrap().extras().wrap.is_none());
        s.execute("object.textWrap.options", &json!({"ids": [id], "offset": 12})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.unwrap().offset, 12.0);
        s.execute("object.textWrap.release", &json!({"ids": [id]})).unwrap();
        assert!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.is_none());
    }

    #[test]
    fn area_type_wraps_around_objects_above_and_follows_edits() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let text = "word ".repeat(200);
        let t = s.execute("text.create", &json!({"x": 0, "y": 0, "text": text, "size": 12, "area": {"width": 400, "height": 400}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let plain = lines(&s, t);
        assert!(plain.iter().all(|l| l.1 > 300.0));
        // A square over the left half of the frame: lines next to it start right of it (+6 pt offset).
        let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 50, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        let wrapped = lines(&s, t);
        assert!(wrapped.iter().any(|l| l.0 >= 205.0), "{wrapped:?}");
        assert!(wrapped.iter().filter(|l| l.0 < 1.0).count() >= 2);
        // Moving the wrap object away re-flows the text.
        s.execute("object.move", &json!({"dx": 500, "dy": 0})).unwrap();
        assert!(lines(&s, t).iter().all(|l| l.0 < 1.0));
        s.execute("object.move", &json!({"dx": -500, "dy": 0})).unwrap();
        // Options round-trip; Invert Wrap keeps text inside the object only.
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap()["offset"], json!(6.0));
        s.execute("object.textWrap.options", &json!({"invert": true, "offset": 0})).unwrap();
        let inside = lines(&s, t);
        assert!(inside.iter().all(|l| l.1 <= 200.0 + 1e-6), "{inside:?}");
        // Release: back to the plain layout.
        s.execute("object.textWrap.release", &json!({})).unwrap();
        assert_eq!(lines(&s, t), plain);
        // Objects below the text don't wrap it.
        let below = s.execute("shape.rectangle", &json!({"x": 0, "y": 50, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [below]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        s.execute("object.arrange.sendToBack", &json!({})).unwrap();
        assert_eq!(lines(&s, t), plain);
    }

    /// Make Clipping Mask with a group on top clips to where the members overlap, and text wraps
    /// around the clip group by that overlap: the lines beside it run on over the rest of each
    /// member, and moving the clip group moves them.
    #[test]
    fn text_wraps_a_clip_group_by_where_its_clipping_members_overlap() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = area_type(&mut s);
        let mut rectangle = |x: i32, width: i32| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": width, "height": 100})).unwrap()["id"].as_u64().unwrap()
        };
        // The members cover the whole width of the frame and share x 200 to 250.
        let (art, left, right) = (rectangle(0, 400), rectangle(0, 250), rectangle(200, 200));
        s.execute("select.set", &json!({"ids": [left, right]})).unwrap();
        let mask = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
        let clip = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [clip]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        // The lines that start at the left edge of the frame and end 6 pt before `x`.
        let up_to = |s: &Session, x: f64| lines(s, t).iter().filter(|l| l.0 < 1.0 && (l.1 - (x - 6.0)).abs() < 0.01).count();
        assert!(up_to(&s, 200.0) >= 2, "{:?}", lines(&s, t));
        s.execute("object.move", &json!({"dx": 100, "dy": 0})).unwrap();
        assert_eq!(up_to(&s, 200.0), 0);
        assert!(up_to(&s, 300.0) >= 2, "{:?}", lines(&s, t));
    }

    /// Text Wrap on the clipping path itself goes around where its members overlap for as long as it
    /// is the clipping path. After Release Clipping Mask it goes around the members again.
    #[test]
    fn text_wraps_a_clipping_path_with_its_own_options_by_the_overlap() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = area_type(&mut s);
        let mut rectangle = |x: i32, width: i32| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": width, "height": 100})).unwrap()["id"].as_u64().unwrap()
        };
        // The members cover x 100 to 400 and share x 200 to 250.
        let (art, left, right) = (rectangle(0, 400), rectangle(100, 150), rectangle(200, 200));
        s.execute("select.set", &json!({"ids": [left, right]})).unwrap();
        let mask = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids": [mask]})).unwrap();
        // The lines that start at the left edge of the frame and end 6 pt before `x`.
        let up_to = |s: &Session, x: f64| lines(s, t).iter().filter(|l| l.0 < 1.0 && (l.1 - (x - 6.0)).abs() < 0.01).count();
        assert!(up_to(&s, 100.0) >= 2, "{:?}", lines(&s, t));
        s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        assert_eq!(up_to(&s, 100.0), 0, "{:?}", lines(&s, t));
        assert!(up_to(&s, 200.0) >= 2, "{:?}", lines(&s, t));
        s.execute("object.clippingMask.release", &json!({})).unwrap();
        assert_eq!(up_to(&s, 200.0), 0, "{:?}", lines(&s, t));
        assert!(up_to(&s, 100.0) >= 2, "{:?}", lines(&s, t));
    }

    fn empty_clip_group(s: &mut Session) -> u64 {
        let mut rectangle = |x: i32, width: i32| {
            s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": width, "height": 100})).unwrap()["id"].as_u64().unwrap()
        };
        let (art, left, right) = (rectangle(0, 400), rectangle(0, 100), rectangle(200, 100));
        s.execute("select.set", &json!({"ids": [left, right]})).unwrap();
        let mask = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap()
    }

    #[test]
    fn make_warns_when_clipping_members_share_no_area() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = area_type(&mut s);
        let plain = lines(&s, t);
        assert!(!plain.is_empty());
        let clip = empty_clip_group(&mut s);
        let out = s.execute("object.textWrap.make", &json!({"ids": [clip]})).unwrap();
        assert_eq!(out["warning"], json!(super::NO_WRAP_AREA));
        assert_eq!(lines(&s, t), plain);
    }

    #[test]
    fn measurement_refresh_clears_saved_wrap_when_clipping_members_share_no_area() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = NodeId(area_type(&mut s));
        let clip = empty_clip_group(&mut s);
        s.execute("object.textWrap.make", &json!({"ids": [clip]})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected area type") };
        text.wrap.push(vectorcraft_doc::text::WrapShape {
            path: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 50.0, 100.0, 150.0)),
            member_ends: vec![],
            wrap: vectorcraft_doc::TextWrap::default(),
        });
        assert_eq!(vectorcraft_doc::text::wrap_copy_units(doc), 0);
        assert_eq!(super::refresh_after_measurement(doc), None);
        let NodeKind::Text(text) = &doc.node(t).unwrap().kind else { panic!("expected area type") };
        assert!(text.wrap.is_empty());
    }

    /// A negative offset from Text Wrap Options lets the lines beside a wrap object run that far
    /// into it, the options report it, and one undo puts back the offset before it.
    #[test]
    fn text_wrap_options_negative_offset_reflows_and_round_trips() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = s
            .execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(200), "size": 12, "area": {"width": 400, "height": 400}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": -50, "y": 50, "width": 250, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        let beside = |s: &Session| lines(s, t).into_iter().filter(|l| l.0 > 1.0).map(|l| l.0).collect::<Vec<_>>();
        assert!(!beside(&s).is_empty() && beside(&s).iter().all(|x| (x - 206.0).abs() < 1e-6), "{:?}", beside(&s));
        assert_eq!(s.execute("object.textWrap.options", &json!({"offset": -20})).unwrap()["offset"], json!(-20.0));
        assert!(!beside(&s).is_empty() && beside(&s).iter().all(|x| (x - 180.0).abs() < 1e-6), "{:?}", beside(&s));
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap()["offset"], json!(-20.0));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap()["offset"], json!(6.0));
        assert!(beside(&s).iter().all(|x| (x - 206.0).abs() < 1e-6), "{:?}", beside(&s));
        // An offset of -1000 lets the text through the whole object.
        assert_eq!(s.execute("object.textWrap.options", &json!({"offset": -1000})).unwrap()["offset"], json!(-1000.0));
        assert!(lines(&s, t).iter().all(|l| l.0 < 1.0 && l.1 > 300.0));
    }

    /// An offset that is not a number or lies outside -1000 to 1000 pt, or an invert that is not
    /// true or false, is an error for Make and Options, and leaves the options and the history as
    /// they were. A null is refused the same way. Omitted values take the default, and the range's
    /// ends are accepted.
    #[test]
    fn text_wrap_commands_refuse_bad_offsets_and_inverts_without_editing() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let wrap = |s: &Session| s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap;
        let undo = |s: &Session| s.doc().unwrap().history.undo.len();
        let refused = [
            (json!({"offset": "12"}), "`offset` must be a number"),
            (json!({"offset": true}), "`offset` must be a number"),
            (json!({"offset": [12]}), "`offset` must be a number"),
            (json!({"offset": {"pt": 12}}), "`offset` must be a number"),
            (json!({"offset": 1000.5}), "`offset` must be from -1000 to 1000"),
            (json!({"offset": -1000.5}), "`offset` must be from -1000 to 1000"),
            (json!({"offset": 5000}), "`offset` must be from -1000 to 1000"),
            (json!({"offset": 12, "invert": "true"}), "`invert` must be true or false"),
            (json!({"offset": 12, "invert": 1}), "`invert` must be true or false"),
            (json!({"offset": null}), "`offset` must be a number, not null"),
            (json!({"offset": 12, "invert": null}), "`invert` must be true or false"),
            (json!({"invert": "false"}), "`invert` must be true or false"),
        ];
        let start = undo(&s);
        for (p, msg) in &refused {
            let e = s.execute("object.textWrap.make", p).unwrap_err().to_string();
            assert!(e.contains(msg), "make {p}: {e}");
            assert!(wrap(&s).is_none(), "make {p} made a wrap");
            assert_eq!(undo(&s), start, "make {p} added history");
        }
        // Omitted values: Make's 6 pt default.
        s.execute("object.textWrap.make", &json!({})).unwrap();
        assert_eq!(wrap(&s), Some(vectorcraft_doc::TextWrap { offset: 6.0, invert: false }));
        s.execute("object.textWrap.options", &json!({"offset": 40, "invert": true})).unwrap();
        let before = undo(&s);
        for (p, msg) in &refused {
            let e = s.execute("object.textWrap.options", p).unwrap_err().to_string();
            assert!(e.contains(msg), "options {p}: {e}");
            assert_eq!(wrap(&s), Some(vectorcraft_doc::TextWrap { offset: 40.0, invert: true }), "options {p}");
            assert_eq!(undo(&s), before, "options {p} added history");
        }
        // No options read the current ones without an undo step; one left out keeps its value.
        assert_eq!(s.execute("object.textWrap.options", &json!({})).unwrap(), json!({"offset": 40.0, "invert": true}));
        assert_eq!(undo(&s), before);
        assert_eq!(s.execute("object.textWrap.options", &json!({"invert": false})).unwrap(), json!({"offset": 40.0, "invert": false}));
        // The range's ends are accepted by both commands.
        for (command, offset) in
            [("object.textWrap.options", 1000), ("object.textWrap.options", -1000), ("object.textWrap.make", 1000), ("object.textWrap.make", -1000)]
        {
            s.execute(command, &json!({ "offset": offset })).unwrap();
            assert_eq!(wrap(&s).unwrap().offset, f64::from(offset), "{command} {offset}");
        }
        // A stored offset outside the range (from a file) is kept when only Invert Wrap changes.
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(NodeId(id)).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 5000.0, invert: false });
        assert_eq!(s.execute("object.textWrap.options", &json!({"invert": true})).unwrap(), json!({"offset": 5000.0, "invert": true}));
    }

    fn wrap_of(s: &Session, id: u64) -> Option<vectorcraft_doc::TextWrap> {
        s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap
    }

    fn area_type(s: &mut Session) -> u64 {
        s.execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap()
    }

    #[test]
    fn releasing_one_wrap_reuses_the_other_shapes_when_a_rebuild_exceeds_the_budget() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let text = NodeId(area_type(&mut s));
        let first = s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        let middle = ellipse(&mut s);
        let last = s.execute("shape.rectangle", &json!({"x": 240, "y": 150, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids":[first,middle,last]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let mut staged = (*before).clone();
        staged.node_mut(NodeId(middle)).unwrap().extras_mut().wrap = None;
        let mut rebuilt = staged.clone();
        super::refresh(&before, &mut rebuilt);
        // Three cached shapes each have one copied subpath and one shared anchor chunk.
        let mut too_little = super::WrapRefreshBudget(8);
        let unchanged = staged.clone();
        assert!(too_little.refresh_layers(&before, &mut staged).is_err());
        assert_eq!(staged.node(text), unchanged.node(text));
        let mut budget = super::WrapRefreshBudget(9);
        assert!(vectorcraft_doc::text::changed_wrap_copy_units(&before, &staged) > budget.0);
        budget.refresh_layers(&before, &mut staged).unwrap();
        assert_eq!(budget.0, 0);
        assert_eq!(staged.node(text), rebuilt.node(text));
        let NodeKind::Text(text) = &staged.node(text).unwrap().kind else { panic!("expected area type") };
        assert_eq!(text.wrap.len(), 2);
    }

    #[test]
    fn releasing_wraps_can_reuse_one_layer_and_rebuild_another() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let text = NodeId(area_type(&mut s));
        let first = s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        let middle = ellipse(&mut s);
        let last = s.execute("shape.rectangle", &json!({"x": 240, "y": 150, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids":[first,middle,last]})).unwrap();
        let other = NodeId(area_type(&mut s));
        let extra = s.execute("shape.rectangle", &json!({"x": 20, "y": 50, "width": 50, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.edit("Create a separate wrap stack", |doc, _| {
            let above = doc.add_layer(Some("Other"));
            for id in [other, NodeId(extra)] {
                let mut node = std::sync::Arc::unwrap_or_clone(doc.remove(id)?);
                node.extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 0.0, invert: false });
                doc.insert(Some(above), usize::MAX, node)?;
            }
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let mut staged = (*before).clone();
        for id in [NodeId(middle), other] {
            staged.node_mut(id).unwrap().extras_mut().wrap = None;
        }
        let mut expected = staged.clone();
        super::refresh(&before, &mut expected);

        // The first layer retains three cached records to remove one. The second
        // rebuilds one four-anchor outline and copies it to its newly exposed frame.
        let mut budget = super::WrapRefreshBudget(9 + 2 * (4 + 1 + 1));
        assert!(vectorcraft_doc::text::changed_wrap_copy_units(&before, &staged) > budget.0);
        let NodeKind::Text(frame) = &staged.node(other).unwrap().kind else { panic!("expected area type") };
        assert!(frame.wrap.is_empty());
        budget.refresh_layers(&before, &mut staged).unwrap();
        assert_eq!(staged.node(text), expected.node(text));
        assert_eq!(staged.node(other), expected.node(other));
        let NodeKind::Text(frame) = &staged.node(other).unwrap().kind else { panic!("expected area type") };
        assert_eq!(frame.wrap.len(), 1);
        assert_eq!(budget.0, 0);
    }

    #[test]
    fn text_only_edits_keep_cached_wrap_at_zero_budget() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width":600,"height":600})).unwrap();
        let frame = NodeId(area_type(&mut s));
        let source = NodeId(ellipse(&mut s));
        s.execute("object.textWrap.make", &json!({"ids":[source.0]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        for edit in ["text", "frame", "source", "cache"] {
            let mut staged = (*before).clone();
            let node = staged.node_mut(frame).unwrap();
            let NodeKind::Text(text) = &mut node.kind else { panic!("expected area type") };
            match edit {
                "text" => text.runs[0].text.push_str(" edited"),
                "frame" => text.xf *= craft_geom::Affine::translate((5.0, 0.0)),
                "cache" => text.wrap.clear(),
                _ => staged.node_mut(source).unwrap().extras_mut().wrap.as_mut().unwrap().offset += 1.0,
            }
            let snapshot = staged.clone();
            let mut budget = super::WrapRefreshBudget(0);
            assert_eq!(budget.refresh_layers(&before, &mut staged).is_ok(), edit == "text", "{edit}");
            assert!(std::sync::Arc::ptr_eq(&staged.layers[0], &snapshot.layers[0]));
        }
    }

    fn ellipse(s: &mut Session) -> u64 {
        s.execute("shape.ellipse", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap()
    }

    /// Make with the wrap object and the area type below it selected together wraps the type: the
    /// type is the text to wrap, not another wrap object (#3211).
    #[test]
    fn make_with_the_area_type_selected_wraps_it() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = area_type(&mut s);
        let plain = lines(&s, t);
        let c = ellipse(&mut s);
        s.execute("select.set", &json!({"ids": [c, t]})).unwrap();
        let r = s.execute("object.textWrap.make", &json!({})).unwrap();
        assert_eq!(r, json!({"ids": [c]}), "{r}");
        assert!(wrap_of(&s, c).is_some());
        assert!(wrap_of(&s, t).is_none(), "the area type became a wrap object");
        assert_ne!(lines(&s, t), plain, "the area type did not wrap");
        // Make again with the same options changes nothing and records no undo step.
        let steps = s.doc().unwrap().history.undo.len();
        assert_eq!(s.execute("object.textWrap.make", &json!({})).unwrap(), json!({"ids": [c]}));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        // Text Wrap Options with both still selected sets the wrap object's options only, and the
        // type keeps wrapping; the same options again record no undo step.
        let wrapped = lines(&s, t);
        assert_eq!(s.execute("object.textWrap.options", &json!({"offset": 30})).unwrap()["offset"], json!(30.0));
        assert_eq!(wrap_of(&s, c).map(|w| w.offset), Some(30.0));
        assert!(wrap_of(&s, t).is_none(), "Options made the area type a wrap object");
        assert_ne!(lines(&s, t), wrapped, "the type did not follow the new offset");
        assert_ne!(lines(&s, t), plain);
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("object.textWrap.options", &json!({"offset": 30})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        s.execute("edit.undo", &json!({})).unwrap();
        // One undo takes the wrap off again.
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(wrap_of(&s, c).is_none());
        assert_eq!(lines(&s, t), plain);
    }

    /// Make with the object below the area type warns that no text wraps. After Bring to Front,
    /// Make with both selected wraps the type, and the type that the first Make made a wrap object
    /// is the text to wrap again (#3211).
    #[test]
    fn make_warns_when_the_object_is_below_the_type_and_wraps_after_bring_to_front() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let c = ellipse(&mut s);
        let t = area_type(&mut s);
        let plain = lines(&s, t);
        s.execute("select.set", &json!({"ids": [c, t]})).unwrap();
        let r = s.execute("object.textWrap.make", &json!({})).unwrap();
        assert_eq!(r["warning"], json!(super::NO_AREA_TYPE_BELOW), "{r}");
        assert_eq!(lines(&s, t), plain);
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        s.execute("object.arrange.bringToFront", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [c, t]})).unwrap();
        let r = s.execute("object.textWrap.make", &json!({})).unwrap();
        assert!(r.get("warning").is_none(), "{r}");
        assert!(wrap_of(&s, t).is_none(), "the area type is still a wrap object");
        assert_ne!(lines(&s, t), plain, "the area type did not wrap");
    }

    /// Point type below a wrap object does not wrap, so Make warns.
    #[test]
    fn make_warns_over_point_type() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let p = s.execute("text.create", &json!({"x": 0, "y": 100, "text": "point type", "size": 12})).unwrap()["id"].as_u64().unwrap();
        let r = s.execute("shape.rectangle", &json!({"x": 0, "y": 80, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [r, p]})).unwrap();
        let out = s.execute("object.textWrap.make", &json!({})).unwrap();
        assert_eq!(out["warning"], json!(super::NO_AREA_TYPE_BELOW), "{out}");
        assert!(wrap_of(&s, r).is_some());
        assert!(wrap_of(&s, p).is_none(), "the point type became a wrap object");
    }

    /// Adds an object above area type and gives its id.
    type Add = fn(&mut Session) -> u64;

    fn run(s: &mut Session, id: &str, p: serde_json::Value) -> serde_json::Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }

    fn headline(s: &mut Session) -> u64 {
        run(s, "text.create", json!({"x": 140, "y": 200, "text": "HH", "size": 90}))["id"].as_u64().unwrap()
    }

    /// The objects above the lowest one of the first layer, bottom to top, and the text wrap options
    /// in them, each with its object's id.
    fn above_type(s: &Session) -> (Vec<u64>, Vec<(u64, vectorcraft_doc::TextWrap)>) {
        let (mut ids, mut wraps) = (vec![], vec![]);
        for n in s.doc().unwrap().doc.layers[0].children().unwrap().iter().skip(1) {
            ids.push(n.id.0);
            n.walk(&mut |c| wraps.extend(c.extras().wrap.map(|w| (c.id.0, w))));
        }
        (ids, wraps)
    }

    /// A command that makes other art of one object leaves its text wrap on that art, once, so the
    /// area type below still wraps. One undo restores the object and the lines around it. Without a
    /// text wrap, the art has none.
    #[test]
    fn art_made_from_a_wrap_object_keeps_its_text_wrap() {
        let shadow = json!({"effect": "stylize.dropShadow", "params": {"x": 5, "y": 5, "blur": 0, "opacity": 100}});
        let cases: [(&str, Add, Option<serde_json::Value>, &str, serde_json::Value); 10] = [
            ("type", headline, None, "type.createOutlines", json!({})),
            ("type", headline, None, "object.expand", json!({})),
            ("reshaped type", headline, Some(json!({"effect": "path.offsetPath", "params": {"offset": 2}})), "effect.expandAppearance", json!({})),
            ("type with a shadow", headline, Some(shadow.clone()), "effect.expandAppearance", json!({})),
            ("a path with a shadow", ellipse, Some(shadow), "effect.expandAppearance", json!({})),
            (
                "a group with crop marks",
                |s| {
                    let id = ellipse(s);
                    run(s, "select.set", json!({"ids": [id]}));
                    run(s, "object.group", json!({}))["id"].as_u64().unwrap()
                },
                Some(json!({"effect": "cropMarks", "item": null})),
                "effect.expandAppearance",
                json!({}),
            ),
            ("a stroked path", ellipse, None, "object.path.outlineStroke", json!({})),
            (
                "a gradient fill",
                |s| {
                    let id = ellipse(s);
                    let stops = json!([{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#004080"}]);
                    run(s, "select.set", json!({"ids": [id]}));
                    run(s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
                    id
                },
                None,
                "object.expand",
                json!({"object": false, "stroke": false, "steps": 8}),
            ),
            (
                "an instance",
                |s| {
                    let id = ellipse(s);
                    run(s, "symbol.new", json!({"ids": [id], "name": "Dot"}))["id"].as_u64().unwrap()
                },
                None,
                "symbol.breakLink",
                json!({}),
            ),
            ("an image of one object", ellipse, None, "object.rasterize", json!({"ppi": 72})),
        ];
        for (what, add, effect, command, p) in cases {
            for wrap in [None, Some(vectorcraft_doc::TextWrap { offset: 9.0, invert: false })] {
                let name = format!("{what}, {command}, {wrap:?}");
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                let t = area_type(&mut s);
                let plain = lines(&s, t);
                let id = add(&mut s);
                run(&mut s, "select.set", json!({"ids": [id]}));
                if let Some(effect) = effect.clone() {
                    run(&mut s, "effect.apply", effect);
                }
                if let Some(w) = wrap {
                    run(&mut s, "object.textWrap.make", json!({"offset": w.offset, "invert": w.invert}));
                }
                let (art, around) = (above_type(&s), lines(&s, t));
                assert_eq!(art, (vec![id], wrap.map(|w| (id, w)).into_iter().collect()), "{name}");
                assert_eq!(around != plain, wrap.is_some(), "{name}: before");

                run(&mut s, command, p.clone());
                let (ids, wraps) = above_type(&s);
                let [made] = ids.as_slice() else { panic!("{name}: one object, got {ids:?}") };
                assert_eq!(wraps, wrap.map(|w| (*made, w)).into_iter().collect::<Vec<_>>(), "{name}");
                assert_eq!(lines(&s, t) != plain, wrap.is_some(), "{name}: after");

                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), (art, around), "{name}: undone");
            }
        }
    }

    /// A closed path of `anchors` corners.
    fn zigzag(anchors: usize) -> craft_geom::PathData {
        use craft_geom::{PathData, Point, SubPath};

        let corners: Vec<Point> = (0..anchors).map(|i| Point::new(i as f64 * 0.05, if i % 2 == 0 { 0.0 } else { 5.0 })).collect();
        PathData::single(SubPath::polyline(&corners, true))
    }

    /// Break Link gives the instance's text wrap to the symbol's art. Art too large to take it keeps
    /// the text wrap it has in the symbol. The group around the art of a see-through instance has the
    /// text wrap, and the art in it has none.
    #[test]
    fn symbol_art_too_large_for_the_text_wrap_of_its_instance_keeps_its_own() {
        use craft_geom::Affine;
        use vectorcraft_doc::{Appearance, Node, Symbol, TextWrap, text::MAX_TAKEN_WRAP};

        let (outer, own) = (TextWrap { offset: 9.0, invert: true }, TextWrap::default());
        for (anchors, opacity, expected) in [(100, 1.0, outer), (100, 0.5, outer), (MAX_TAKEN_WRAP, 1.0, own), (MAX_TAKEN_WRAP, 0.5, own)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            s.edit("Add", |d, sel| {
                let mut art = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                art.extras_mut().wrap = Some(own);
                d.symbols.push(Symbol { name: "Big".into(), dynamic: false, art: std::sync::Arc::new(art) });
                let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Big".into(), xf: Affine::IDENTITY });
                instance.extras_mut().wrap = Some(outer);
                instance.opacity = opacity;
                let layer = d.default_layer();
                sel.set([d.insert(layer, 0, instance)?]);
                Ok(())
            })
            .unwrap();
            run(&mut s, "symbol.breakLink", json!({}));
            let made = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
            let name = format!("{anchors} anchors, opacity {opacity}");
            assert_eq!(made.children().map(Vec::len), (opacity < 1.0).then_some(1), "{name}");
            let mut wraps = vec![];
            made.walk(&mut |n| wraps.extend(n.extras().wrap.map(|w| (n.id, w))));
            assert_eq!(wraps, [(made.id, expected)], "{name}");
        }
    }

    /// Expand Appearance of an instance of art with a text wrap of its own: art made of the instance
    /// keeps the art's options and drops the instance's. An image that replaces the instance has the
    /// instance's options, or none when the instance has none. An instance that stays, with the image
    /// of its shadow below it, leaves its options on the group of the two.
    #[test]
    fn an_expanded_instance_has_the_text_wrap_of_its_art_or_of_the_instance_when_an_image_replaces_it() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, AppearanceItem, Effect, FillLayer, Node, Symbol, TextWrap};

        let (outer, own) = (TextWrap { offset: 9.0, invert: true }, TextWrap::default());
        let cases = [
            ("path.offsetPath", json!({"offset": 2}), false, vec![own]),
            ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0}), true, vec![own]),
            ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0}), false, vec![outer]),
            ("blur.gaussian", json!({"radius": 3}), true, vec![outer]),
            ("blur.gaussian", json!({"radius": 3}), false, vec![outer]),
        ];
        for (effect, params, on_fill, expected) in cases {
            for wrap in [Some(outer), None] {
                let name = format!("{effect}, on the fill: {on_fill}, instance {wrap:?}");
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 600, "height": 600}));
                s.edit("Add", |d, sel| {
                    let mut art = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(150.0, 100.0, 250.0, 200.0)), Appearance::default_art());
                    art.extras_mut().wrap = Some(own);
                    d.symbols.push(Symbol { name: "Dot".into(), dynamic: false, art: std::sync::Arc::new(art) });
                    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
                    instance.extras_mut().wrap = wrap;
                    let effects = vec![Effect { id: effect.into(), params: params.clone(), visible: true }];
                    if on_fill {
                        let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
                        fill.effects = effects;
                        instance.appearance.items.push(AppearanceItem::Fill(fill));
                    } else {
                        instance.appearance.effects = effects;
                    }
                    let layer = d.default_layer();
                    sel.set([d.insert(layer, 0, instance)?]);
                    Ok(())
                })
                .unwrap();
                run(&mut s, "effect.expandAppearance", json!({}));
                let mut wraps = vec![];
                s.doc().unwrap().doc.layers[0].children().unwrap()[0].walk(&mut |n| wraps.extend(n.extras().wrap));
                let expected: Vec<_> = expected.iter().copied().filter(|w| *w == own || wrap.is_some()).collect();
                assert_eq!(wraps, expected, "{name}");
            }
        }
    }

    /// Expand Appearance makes one path of each of three fills and strokes. When their outlines
    /// together are past the limit, neither the group of them nor a path in it has the text wrap.
    #[test]
    fn expanded_art_past_the_outline_limit_has_no_text_wrap() {
        use vectorcraft_doc::{Appearance, Node, TextWrap, text::MAX_TAKEN_WRAP};

        for (anchors, wrapped) in [(100, true), (MAX_TAKEN_WRAP / 2, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let mut look = Appearance::default_art();
            look.items.push(look.items[0].clone());
            s.edit("Add", |d, sel| {
                let mut n = Node::path(d.alloc_id(), zigzag(anchors), look);
                n.extras_mut().wrap = Some(TextWrap::default());
                let layer = d.default_layer();
                sel.set([d.insert(layer, 0, n)?]);
                Ok(())
            })
            .unwrap();
            run(&mut s, "effect.expandAppearance", json!({}));
            let made = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
            assert_eq!(made.children().map(Vec::len), Some(3), "{anchors} anchors");
            let mut wraps = vec![];
            made.walk(&mut |n| wraps.extend(n.extras().wrap.map(|_| n.id)));
            assert_eq!(wraps, wrapped.then_some(made.id).into_iter().collect::<Vec<_>>(), "{anchors} anchors");
        }
    }

    /// Expand Appearance of a group whose Transform effect copies its shadow with it makes a group of
    /// each copy. The group around the copies has the text wrap and the copies have none, so Release
    /// on it gives the type its lines back. When the copies are past the limit together and each one is
    /// under it, none of them has the text wrap either.
    #[test]
    fn expanded_copies_of_a_group_have_its_text_wrap_once() {
        use vectorcraft_doc::{Appearance, Effect, Node, TextWrap, text::MAX_TAKEN_WRAP};

        let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let wrap = TextWrap::default();
        for (anchors, wrapped) in [(100, true), (MAX_TAKEN_WRAP / 2, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let t = area_type(&mut s);
            let plain = placed_lines(&s, t);
            s.edit("Add", |d, sel| {
                let path = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(path)]);
                group.extras_mut().wrap = Some(wrap);
                group.appearance.effects = vec![
                    effect("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0})),
                    effect("distort.transform", json!({"moveV": 100, "copies": 2})),
                ];
                let layer = d.default_layer();
                sel.set([d.insert(layer, 1, group)?]);
                Ok(())
            })
            .unwrap();
            assert_ne!(placed_lines(&s, t), plain, "{anchors} anchors: before");

            run(&mut s, "effect.expandAppearance", json!({}));
            let (ids, wraps) = above_type(&s);
            let [made] = ids.as_slice() else { panic!("{anchors} anchors: one object, got {ids:?}") };
            assert_eq!(s.doc().unwrap().doc.node(NodeId(*made)).unwrap().children().map(Vec::len), Some(3), "{anchors} anchors");
            assert_eq!(wraps, wrapped.then_some((*made, wrap)).into_iter().collect::<Vec<_>>(), "{anchors} anchors");
            assert_eq!(placed_lines(&s, t) != plain, wrapped, "{anchors} anchors: after");
            if wrapped {
                run(&mut s, "object.textWrap.release", json!({"ids": [made]}));
                assert_eq!(placed_lines(&s, t), plain, "{anchors} anchors: released");
            }
        }
    }

    /// The image Rasterize makes of several objects has no text wrap: none of them is the one it
    /// stands for.
    #[test]
    fn an_image_of_several_wrap_objects_has_no_text_wrap() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        let t = area_type(&mut s);
        let plain = lines(&s, t);
        let (a, b) = (ellipse(&mut s), headline(&mut s));
        run(&mut s, "select.set", json!({"ids": [a, b]}));
        run(&mut s, "object.textWrap.make", json!({}));
        assert_ne!(lines(&s, t), plain);
        run(&mut s, "object.rasterize", json!({"ppi": 72}));
        let (ids, wraps) = above_type(&s);
        assert_eq!((ids.len(), wraps), (1, vec![]));
        assert_eq!(lines(&s, t), plain);
    }

    const WRAP: vectorcraft_doc::TextWrap = vectorcraft_doc::TextWrap { offset: 9.0, invert: false };
    const OTHER: vectorcraft_doc::TextWrap = vectorcraft_doc::TextWrap { offset: 2.0, invert: false };

    /// A new document with area type at the bottom, that type and its lines.
    fn type_page() -> (Session, u64, Vec<(f64, f64)>) {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        let t = area_type(&mut s);
        let plain = lines(&s, t);
        (s, t, plain)
    }

    fn square(s: &mut Session) -> u64 {
        run(s, "shape.rectangle", json!({"x": 20, "y": 110, "width": 60, "height": 60}))["id"].as_u64().unwrap()
    }

    /// Selects `ids` and runs `command`, giving the object it reports as `id` or first in `ids`.
    fn apply(s: &mut Session, ids: &[u64], command: &str, p: &serde_json::Value) -> Option<u64> {
        run(s, "select.set", json!({ "ids": ids }));
        let r = run(s, command, p.clone());
        r["id"].as_u64().or_else(|| r["ids"][0].as_u64())
    }

    fn wrap_each(s: &mut Session, wraps: &[(u64, Option<vectorcraft_doc::TextWrap>)]) {
        for (id, wrap) in wraps {
            if let Some(w) = wrap {
                run(s, "object.textWrap.make", json!({"ids": [id], "offset": w.offset, "invert": w.invert}));
            }
        }
    }

    /// The commands that make a live object or compound path of one or more objects: each with its
    /// params and the command that releases what it makes.
    fn live_commands() -> Vec<(&'static str, serde_json::Value, &'static str)> {
        vec![
            ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20}), "object.envelope.release"),
            ("object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}), "object.envelope.release"),
            ("object.repeat.radial", json!({"instances": 4}), "object.repeat.release"),
            ("object.repeat.grid", json!({"rows": 2, "cols": 2}), "object.repeat.release"),
            ("object.repeat.mirror", json!({}), "object.repeat.release"),
            ("livePaint.make", json!({}), "livePaint.release"),
            ("object.compoundPath.make", json!({}), "object.compoundPath.release"),
        ]
    }

    /// [`live_commands`] and those that need two objects.
    fn live_commands_of_two() -> Vec<(&'static str, serde_json::Value, &'static str)> {
        let mut commands = live_commands();
        commands.push(("object.blend.make", json!({"steps": 2}), "object.blend.release"));
        commands.push(("object.intertwine.make", json!({}), "object.intertwine.release"));
        commands
    }

    /// A live object or compound path made of one wrap object is the wrap object in its place, and
    /// Release leaves the options on the object where they began, with the lines of the type below as
    /// they were. One undo reverts each. Without a text wrap, neither command gives one.
    #[test]
    fn a_live_object_takes_the_text_wrap_of_its_source_and_release_gives_it_back() {
        for (command, p, release) in live_commands() {
            for wrap in [None, Some(WRAP)] {
                let name = format!("{command}, {wrap:?}");
                let (mut s, t, plain) = type_page();
                let id = ellipse(&mut s);
                wrap_each(&mut s, &[(id, wrap)]);
                let (before, around) = (above_type(&s), lines(&s, t));
                assert_eq!(around != plain, wrap.is_some(), "{name}: before");

                apply(&mut s, &[id], command, &p);
                let (ids, wraps) = above_type(&s);
                let [made] = ids[..] else { panic!("{name}: one object, got {ids:?}") };
                assert_eq!(wraps, wrap.map(|w| (made, w)).into_iter().collect::<Vec<_>>(), "{name}");
                let live = lines(&s, t);
                assert_eq!(live != plain, wrap.is_some(), "{name}: made");
                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), (before.clone(), around.clone()), "{name}: undone");
                run(&mut s, "edit.redo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), ((ids.clone(), wraps.clone()), live.clone()), "{name}: redone");

                apply(&mut s, &[made], release, &json!({}));
                assert_eq!((above_type(&s).1, lines(&s, t)), (before.1, around), "{name}: released");
                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), ((ids, wraps), live), "{name}: release undone");
            }
        }
    }

    /// A live object or compound path made of several objects has their text wrap options when they
    /// are the same. When they differ, or one object has none, it has none itself and the objects in
    /// it keep theirs. Release leaves the options and the lines of the type below as they began.
    #[test]
    fn a_live_object_takes_the_text_wrap_that_all_its_sources_have() {
        for (command, p, release) in live_commands_of_two() {
            for pair in [[Some(WRAP), Some(WRAP)], [Some(WRAP), Some(OTHER)], [Some(WRAP), None], [None, Some(WRAP)]] {
                let name = format!("{command}, {pair:?}");
                let (mut s, t, plain) = type_page();
                let sources = [ellipse(&mut s), square(&mut s)];
                wrap_each(&mut s, &[(sources[0], pair[0]), (sources[1], pair[1])]);
                let (own, around) = (above_type(&s).1, lines(&s, t));
                assert_ne!(around, plain, "{name}: before");

                apply(&mut s, &sources, command, &p);
                let (ids, wraps) = above_type(&s);
                let [made] = ids[..] else { panic!("{name}: one object, got {ids:?}") };
                let same = pair[0] == pair[1];
                assert_eq!(wraps, if same { vec![(made, WRAP)] } else { own.clone() }, "{name}");
                assert_eq!(lines(&s, t) != plain, same, "{name}: made");

                apply(&mut s, &[made], release, &json!({}));
                assert_eq!((above_type(&s).1, lines(&s, t)), (own, around), "{name}: released");
            }
        }
    }

    /// Release gives the objects the text wrap options the live object or compound path has then: those
    /// set since it was made, and none after Release Text Wrap.
    #[test]
    fn release_gives_the_text_wrap_a_live_object_was_given_since() {
        for (command, p, release) in live_commands_of_two() {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            apply(&mut s, &sources, command, &p);
            let made = above_type(&s).0[0];

            run(&mut s, "object.textWrap.options", json!({"ids": [made], "offset": 20}));
            apply(&mut s, &[made], release, &json!({}));
            let changed = vectorcraft_doc::TextWrap { offset: 20.0, ..WRAP };
            assert_eq!(above_type(&s).1, sources.map(|id| (id, changed)), "{command}");
            assert_ne!(lines(&s, t), plain, "{command}");

            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "object.textWrap.release", json!({"ids": [made]}));
            assert_eq!(lines(&s, t), plain, "{command}: no text wrap");
            apply(&mut s, &[made], release, &json!({}));
            assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain), "{command}: released without a text wrap");
        }
    }

    /// The result of a Pathfinder command, an expanded compound shape and a new symbol's instance
    /// have the text wrap options that all the objects they are made of have, also when these are the
    /// members of one group, and none when the options differ or one object has none.
    #[test]
    fn a_combined_object_takes_the_text_wrap_that_all_its_sources_have() {
        let commands = ["object.pathfinder.unite", "object.pathfinder.divide", "object.compoundShape.expand", "symbol.new"];
        for command in commands {
            for pair in [[Some(WRAP), Some(WRAP)], [Some(WRAP), Some(OTHER)], [Some(WRAP), None], [None, None]] {
                for grouped in [false, true] {
                    let name = format!("{command}, {pair:?}, grouped {grouped}");
                    let (mut s, t, plain) = type_page();
                    let mut sources = vec![ellipse(&mut s), square(&mut s)];
                    wrap_each(&mut s, &[(sources[0], pair[0]), (sources[1], pair[1])]);
                    if command == "object.compoundShape.expand" {
                        apply(&mut s, &sources, "object.compoundShape.make", &json!({}));
                        sources = above_type(&s).0;
                    } else if grouped {
                        apply(&mut s, &sources, "object.group", &json!({}));
                        sources = above_type(&s).0;
                    }
                    let before = (above_type(&s), lines(&s, t));
                    assert_eq!(before.1 != plain, pair[0].is_some(), "{name}: before");

                    apply(&mut s, &sources, command, &json!({}));
                    let (ids, wraps) = above_type(&s);
                    let [made] = ids[..] else { panic!("{name}: one object, got {ids:?}") };
                    let shared = pair[0].filter(|_| pair[0] == pair[1]);
                    assert_eq!(wraps, shared.map(|w| (made, w)).into_iter().collect::<Vec<_>>(), "{name}");
                    assert_eq!(lines(&s, t) != plain, shared.is_some(), "{name}: after");
                    run(&mut s, "edit.undo", json!({}));
                    assert_eq!((above_type(&s), lines(&s, t)), before, "{name}: undone");
                }
            }
        }
    }

    /// Break Link gives the objects of a symbol the text wrap options of the instance, changed or not,
    /// when they share options, and else leaves them theirs.
    #[test]
    fn break_link_gives_the_objects_of_a_symbol_their_text_wrap_back() {
        let both = [Some(WRAP), Some(WRAP)];
        let one = [Some(WRAP), None];
        for (pair, changed, wraps) in [(both, None, vec![WRAP, WRAP]), (both, Some(OTHER), vec![OTHER, OTHER]), (one, Some(OTHER), vec![WRAP])] {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &[(sources[0], pair[0]), (sources[1], pair[1])]);
            let instance = apply(&mut s, &sources, "symbol.new", &json!({})).unwrap();
            wrap_each(&mut s, &[(instance, changed)]);
            apply(&mut s, &[instance], "symbol.breakLink", &json!({}));
            let released: Vec<_> = above_type(&s).1.into_iter().map(|(_, w)| w).collect();
            assert_eq!(released, wraps, "{pair:?}, {changed:?}");
            assert_ne!(lines(&s, t), plain, "{pair:?}, {changed:?}");
        }
    }

    /// Break Link leaves objects that share text wrap options theirs when their outlines are together
    /// past the outline limit, as it does one object that large. Up to the limit they take the
    /// instance's.
    #[test]
    fn break_link_leaves_shared_text_wrap_past_the_outline_limit() {
        use std::sync::Arc;

        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, Symbol, text::MAX_TAKEN_WRAP};

        // The square has 4 anchors and 1 subpath, and the zigzag 1 subpath.
        for (anchors, expected) in [(MAX_TAKEN_WRAP - 6, OTHER), (MAX_TAKEN_WRAP - 5, WRAP)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            s.edit("Add", |d, sel| {
                let mut members = vec![];
                for path in [shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), zigzag(anchors)] {
                    let mut n = Node::path(d.alloc_id(), path, Appearance::default_art());
                    n.extras_mut().wrap = Some(WRAP);
                    members.push(Arc::new(n));
                }
                let art = Node::group(d.alloc_id(), members);
                d.symbols.push(Symbol { name: "Pair".into(), dynamic: false, art: Arc::new(art) });
                let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
                instance.extras_mut().wrap = Some(OTHER);
                let layer = d.default_layer();
                sel.set([d.insert(layer, 0, instance)?]);
                Ok(())
            })
            .unwrap();
            run(&mut s, "symbol.breakLink", json!({}));
            let mut wraps = vec![];
            s.doc().unwrap().doc.layers[0].children().unwrap()[0].walk(&mut |n| wraps.extend(n.extras().wrap));
            assert_eq!(wraps, [expected, expected], "{anchors} anchors");
        }
    }

    /// Release Text Wrap on an envelope takes the options off the objects of a live object or compound
    /// path in it too, whether that one had options of its own or not.
    #[test]
    fn a_released_text_wrap_does_not_come_back_from_a_nested_live_object() {
        for (command, p) in
            [("object.blend.make", json!({"steps": 2})), ("object.compoundPath.make", json!({})), ("object.intertwine.make", json!({}))]
        {
            for inner_wrap in [Some(WRAP), None] {
                let name = format!("{command}, {inner_wrap:?}");
                let (mut s, t, plain) = type_page();
                let sources = [ellipse(&mut s), square(&mut s)];
                wrap_each(&mut s, &[(sources[0], Some(WRAP)), (sources[1], Some(OTHER))]);
                let inner = apply(&mut s, &sources, command, &p).unwrap();
                let made = apply(&mut s, &[inner], "object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 20})).unwrap();
                wrap_each(&mut s, &[(made, Some(WRAP)), (inner, inner_wrap)]);
                let held: Vec<_> = [(made, Some(WRAP)), (inner, inner_wrap), (sources[0], Some(WRAP)), (sources[1], Some(OTHER))]
                    .into_iter()
                    .filter_map(|(id, wrap)| Some((id, wrap?)))
                    .collect();
                assert_eq!(above_type(&s).1, held, "{name}");
                run(&mut s, "object.textWrap.release", json!({"ids": [made]}));
                assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain), "{name}: text wrap released");
            }
        }
    }

    /// A piece copied out of an Intertwine group with Direct Selection has the group's text wrap
    /// options when the piece is within the outline limit, also when its path is past it. Pieces that
    /// are past it together, and a copy of that whole path, have none.
    #[test]
    fn a_small_piece_of_a_large_path_takes_the_text_wrap_of_the_group_it_leaves() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        let anchors = MAX_TAKEN_WRAP + 2;
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        let large = s
            .edit("Add", |d, _| {
                let large = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                let id = large.id.0;
                let small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                let mut group = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(large), Arc::new(small)] });
                group.extras_mut().wrap = Some(WRAP);
                let layer = d.default_layer();
                d.insert(layer, 0, group)?;
                Ok(id)
            })
            .unwrap();
        run(&mut s, "select.anchors", json!({"id": large, "anchors": [[0, 0], [0, 1], [0, 2], [0, 3]], "mode": "set"}));
        run(&mut s, "edit.copy", json!({}));
        let copied = |s: &Session| s.clipboard.nodes.iter().map(|n| (n.path_data().unwrap().anchors().count(), n.extras().wrap)).collect::<Vec<_>>();
        assert_eq!(copied(&s), [(4, Some(WRAP))]);
        // All but two anchors: a piece from anchor 9,001 to 17,999, and one from 18,001 round to 8,999.
        let rest: Vec<[usize; 2]> = (0..anchors).filter(|a| ![9_000, 18_000].contains(a)).map(|a| [0, a]).collect();
        run(&mut s, "select.anchors", json!({"id": large, "anchors": rest, "mode": "set"}));
        run(&mut s, "edit.copy", json!({}));
        assert_eq!(copied(&s), [(8_999, None), (11_001, None)]);
        apply(&mut s, &[large], "edit.copy", &json!({}));
        assert_eq!(copied(&s), [(anchors, None)]);
    }

    /// Release Text Wrap on a live object or compound path takes the options off the objects in it
    /// too, so Release does not bring them back.
    #[test]
    fn a_released_text_wrap_does_not_come_back_with_the_objects() {
        for (command, p, release) in live_commands_of_two() {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &[(sources[0], Some(WRAP)), (sources[1], Some(OTHER))]);
            apply(&mut s, &sources, command, &p);
            let made = above_type(&s).0[0];
            wrap_each(&mut s, &[(made, Some(WRAP))]);
            assert_eq!(above_type(&s).1, [(made, WRAP), (sources[0], WRAP), (sources[1], OTHER)], "{command}");
            run(&mut s, "object.textWrap.release", json!({"ids": [made]}));
            assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain.clone()), "{command}: text wrap released");
            apply(&mut s, &[made], release, &json!({}));
            assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain), "{command}: released");
        }
    }

    /// A path moved out of a compound path, an Intertwine group or a Live Paint group in the Layers
    /// panel has the text wrap options it gave that object, and so has a copy of its row and a pasted
    /// copy. An Intertwine group left with one member gives them to that member.
    #[test]
    fn an_object_taken_out_of_a_live_object_has_its_text_wrap() {
        for (command, alone) in [("object.compoundPath.make", false), ("object.intertwine.make", true), ("livePaint.make", false)] {
            for copy in [false, true] {
                let (mut s, t, plain) = type_page();
                let sources = [ellipse(&mut s), square(&mut s)];
                wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
                apply(&mut s, &sources, command, &json!({}));
                let made = above_type(&s).0[0];
                assert_eq!(above_type(&s).1, [(made, WRAP)], "{command}");
                let row = json!({"ids": [sources[1]], "target": made, "place": "above", "copy": copy});
                let out = run(&mut s, "layer.move", row)["ids"][0].as_u64().unwrap();
                let rest = if alone && !copy { sources[0] } else { made };
                assert_eq!(above_type(&s), (vec![rest, out], vec![(rest, WRAP), (out, WRAP)]), "{command}, copy {copy}");
                assert_ne!(lines(&s, t), plain, "{command}, copy {copy}");
            }
        }

        let (mut s, _, _) = type_page();
        let sources = [ellipse(&mut s), square(&mut s)];
        wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
        apply(&mut s, &sources, "object.compoundPath.make", &json!({}));
        let made = above_type(&s).0[0];
        apply(&mut s, &sources[..1], "edit.copy", &json!({}));
        run(&mut s, "edit.paste", json!({}));
        let (ids, wraps) = above_type(&s);
        assert_eq!((ids.len(), wraps), (2, ids.iter().map(|id| (*id, WRAP)).collect()));
        assert_eq!(ids[0], made);
    }

    /// A path of a compound path in an Intertwine group takes the text wrap options that the Intertwine
    /// group has when it leaves both, in the Layers panel or in a new group. One that stays in the
    /// Intertwine group takes none, so Release Text Wrap on that group leaves none behind.
    #[test]
    fn an_object_that_leaves_nested_live_objects_takes_their_text_wrap() {
        let nested = || {
            let (mut s, t, plain) = type_page();
            let sources = [ellipse(&mut s), square(&mut s), ellipse(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            let compound = apply(&mut s, &sources[..2], "object.compoundPath.make", &json!({})).unwrap();
            let group = apply(&mut s, &[compound, sources[2]], "object.intertwine.make", &json!({})).unwrap();
            assert_eq!(above_type(&s), (vec![group], vec![(group, WRAP)]));
            (s, t, plain, sources, compound, group)
        };

        let (mut s, t, plain, sources, _, group) = nested();
        run(&mut s, "layer.move", json!({"ids": [sources[1]], "target": group, "place": "above"}));
        assert_eq!(above_type(&s), (vec![group, sources[1]], vec![(group, WRAP), (sources[1], WRAP)]));
        assert_ne!(lines(&s, t), plain);

        let (mut s, _, _, _, compound, group) = nested();
        let outside = square(&mut s);
        let made = apply(&mut s, &[compound, outside], "object.group", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![group, made], vec![(group, WRAP), (compound, WRAP)]));

        let (mut s, t, plain, sources, compound, group) = nested();
        run(&mut s, "layer.move", json!({"ids": [sources[1]], "target": compound, "place": "above"}));
        assert_eq!(above_type(&s).1, [(group, WRAP)]);
        run(&mut s, "object.textWrap.release", json!({"ids": [group]}));
        assert_eq!((above_type(&s).1, lines(&s, t)), (vec![], plain));
    }

    /// A member of an Intertwine group that a command combines with an object outside the group takes the
    /// group's text wrap options along, so what the command makes has them: on itself, or on the objects
    /// in the group that Make Opacity Mask makes.
    #[test]
    fn a_member_combined_with_an_object_outside_takes_the_text_wrap_of_its_group() {
        let commands = ["object.compoundPath.make", "livePaint.make", "object.pathfinder.unite", "symbol.new", "transparency.makeOpacityMask"];
        for command in commands {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s), ellipse(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            let group = apply(&mut s, &sources, "object.intertwine.make", &json!({})).unwrap();
            assert_eq!(above_type(&s), (vec![group], vec![(group, WRAP)]), "{command}: before");
            let outside = ellipse(&mut s);
            wrap_each(&mut s, &[(outside, Some(WRAP))]);
            let mut combined = vec![sources[1], outside];
            if command == "transparency.makeOpacityMask" {
                combined.push(square(&mut s));
            }

            apply(&mut s, &combined, command, &json!({}));
            let (ids, wraps) = above_type(&s);
            let [_, made] = ids[..] else { panic!("{command}: the group and one object, got {ids:?}") };
            let on = if command == "transparency.makeOpacityMask" { combined[..2].to_vec() } else { vec![made] };
            let expected: Vec<_> = std::iter::once(group).chain(on).map(|id| (id, WRAP)).collect();
            assert_eq!(wraps, expected, "{command}");
            if command == "symbol.new" {
                apply(&mut s, &[made], "symbol.breakLink", &json!({}));
                let released: Vec<_> = above_type(&s).1.into_iter().map(|(_, w)| w).collect();
                assert_eq!(released, [WRAP; 3], "{command}: the group and both objects of the symbol");
            }
        }
    }

    /// A blend that takes more keys and a path that joins a Live Paint group take the text wrap options
    /// of the Intertwine group they leave. The members that stay take none.
    #[test]
    fn a_blend_or_path_that_joins_others_takes_the_text_wrap_of_the_group_it_leaves() {
        let page = || {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s), ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            (s, sources)
        };

        let (mut s, sources) = page();
        let blend = apply(&mut s, &sources[..2], "object.blend.make", &json!({"steps": 2})).unwrap();
        let group = apply(&mut s, &[blend, sources[2], sources[3]], "object.intertwine.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![group], vec![(group, WRAP)]));
        let outside = ellipse(&mut s);
        let made = apply(&mut s, &[blend, outside], "object.blend.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![group, made], vec![(group, WRAP), (made, WRAP)]));

        let (mut s, sources) = page();
        let group = apply(&mut s, &sources, "object.intertwine.make", &json!({})).unwrap();
        let outside = ellipse(&mut s);
        let target = apply(&mut s, &[outside], "livePaint.make", &json!({})).unwrap();
        apply(&mut s, &[sources[1], target], "livePaint.merge", &json!({}));
        assert_eq!(above_type(&s), (vec![group, target], vec![(group, WRAP), (sources[1], WRAP)]));
    }

    /// A path past the outline limit has the text wrap options of the compound path it leaves.
    #[test]
    fn a_large_path_takes_the_text_wrap_of_the_compound_path_it_leaves() {
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 600, "height": 600}));
        ellipse(&mut s);
        let small = ellipse(&mut s);
        let large = s
            .edit("Add", |d, _| {
                let n = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                let layer = d.default_layer();
                Ok(d.insert(layer, 2, n)?)
            })
            .unwrap()
            .0;
        wrap_each(&mut s, &[(small, Some(WRAP)), (large, Some(WRAP))]);
        let compound = apply(&mut s, &[small, large], "object.compoundPath.make", &json!({})).unwrap();
        assert_eq!(above_type(&s).1, [(compound, WRAP)]);
        run(&mut s, "layer.move", json!({"ids": [large], "target": compound, "place": "above"}));
        assert_eq!(above_type(&s).1, [(compound, WRAP), (large, WRAP)]);
    }

    /// Make Compound Path of a wrapped clip group takes its text wrap options, and none when the paths
    /// it holds are past the outline limit, which its clipping path is not.
    #[test]
    fn a_compound_path_of_a_large_clip_group_has_no_text_wrap() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        for (anchors, takes) in [(100, true), (MAX_TAKEN_WRAP, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            s.edit("Add", |d, sel| {
                let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                mask.set_clipping_path(true);
                let content = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
                group.extras_mut().wrap = Some(WRAP);
                let layer = d.default_layer();
                sel.set([d.insert(layer, 0, group)?]);
                Ok(())
            })
            .unwrap();
            let made = run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap();
            let mut wraps = vec![];
            s.doc().unwrap().doc.layers[0].children().unwrap()[0].walk(&mut |n| wraps.extend(n.extras().wrap.map(|w| (n.id.0, w))));
            assert_eq!(wraps, if takes { vec![(made, WRAP)] } else { vec![] }, "{anchors} anchors");
        }
    }

    /// A path drawn in a Live Paint group has the group's text wrap options when it is copied out of it.
    /// The faces of the group take none.
    #[test]
    fn a_path_drawn_in_a_live_paint_group_takes_its_text_wrap() {
        let (mut s, _, _) = type_page();
        let path = ellipse(&mut s);
        let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        run(&mut s, "object.isolate", json!({"id": group}));
        let drawn = square(&mut s);
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.parent_of(NodeId(drawn)), Some(NodeId(group)));
        let face = vectorcraft_tools::builder::faces(d.node(NodeId(group)).unwrap())[0].id.0;
        for (id, wrap) in [(drawn, Some(WRAP)), (face, None)] {
            apply(&mut s, &[id], "edit.copy", &json!({}));
            let copied: Vec<_> = s.clipboard.nodes.iter().map(|n| n.extras().wrap).collect();
            assert_eq!(copied, [wrap], "object {id}");
        }
    }

    /// A path past the outline limit drawn in a Live Paint group, by itself or in a compound path, has the
    /// group's text wrap options when it moves out: the group's outline counted the path before the move.
    #[test]
    fn a_large_path_moved_out_of_a_live_paint_group_takes_its_text_wrap() {
        use std::sync::Arc;

        use craft_geom::{FillRule, Rect, shapes};
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        for (command, in_compound) in [
            ("layer.move", false),
            ("layer.move", true),
            ("node.move", false),
            ("node.move", true),
            ("layer.collectInNew", false),
            ("object.arrange.sendToCurrentLayer", false),
        ] {
            let (mut s, _, _) = type_page();
            let path = ellipse(&mut s);
            let group = apply(&mut s, &[path], "livePaint.make", &json!({})).unwrap();
            let large = s
                .edit("Add", |d, _| {
                    let mut n = Node::path(d.alloc_id(), zigzag(MAX_TAKEN_WRAP), Appearance::default_art());
                    let id = n.id.0;
                    if in_compound {
                        let small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                        let children = vec![Arc::new(small), Arc::new(n)];
                        n = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
                    }
                    d.insert(Some(NodeId(group)), usize::MAX, n)?;
                    Ok(id)
                })
                .unwrap();
            wrap_each(&mut s, &[(group, Some(WRAP))]);
            assert_eq!(wrap_of(&s, large), None, "{command}, in a compound path {in_compound}: before");
            let layer = s.doc().unwrap().doc.layers[0].id.0;
            let p = match command {
                "layer.move" => json!({"ids": [large], "target": group, "place": "above"}),
                "node.move" => json!({"id": large, "parent": layer}),
                "layer.collectInNew" => json!({ "ids": [large] }),
                _ => json!({}),
            };
            apply(&mut s, &[large], command, &p);
            let around = s.doc().unwrap().doc.ancestry(NodeId(large)).unwrap();
            assert!(!around.contains(&NodeId(group)), "{command}, in a compound path {in_compound}: moved out");
            assert_eq!([large, group].map(|id| wrap_of(&s, id)), [Some(WRAP); 2], "{command}, in a compound path {in_compound}");
        }
    }

    /// Release Compound Shape gives the members the options set on the shape, and leaves them theirs
    /// when it has none.
    #[test]
    fn releasing_a_compound_shape_gives_its_text_wrap_to_the_members() {
        for shape in [None, Some(OTHER)] {
            let (mut s, _, _) = type_page();
            let sources = [ellipse(&mut s), square(&mut s)];
            wrap_each(&mut s, &sources.map(|id| (id, Some(WRAP))));
            apply(&mut s, &sources, "object.compoundShape.make", &json!({}));
            let made = above_type(&s).0[0];
            wrap_each(&mut s, &[(made, shape)]);
            apply(&mut s, &[made], "object.compoundShape.release", &json!({}));
            assert_eq!(above_type(&s).1, sources.map(|id| (id, shape.unwrap_or(WRAP))), "{shape:?}");
        }
    }

    /// The boundary of a Repeater does not count among the objects it repeats, and keeps its own text
    /// wrap options through Make and Release.
    #[test]
    fn a_repeater_takes_the_text_wrap_of_its_shapes_and_not_of_its_boundary() {
        for boundary_wrap in [None, Some(OTHER)] {
            let (mut s, t, plain) = type_page();
            let dot = run(&mut s, "shape.rectangle", json!({"x": 160, "y": 110, "width": 20, "height": 20}))["id"].as_u64().unwrap();
            let boundary = ellipse(&mut s);
            wrap_each(&mut s, &[(dot, Some(WRAP)), (boundary, boundary_wrap)]);
            let before = (above_type(&s), lines(&s, t));
            let made = apply(&mut s, &[dot, boundary], "object.repeater.make", &json!({ "boundary": boundary })).unwrap();
            let kept = boundary_wrap.map(|w| (boundary, w));
            assert_eq!(above_type(&s).1, std::iter::once((made, WRAP)).chain(kept).collect::<Vec<_>>(), "{boundary_wrap:?}");
            assert_ne!(lines(&s, t), plain, "{boundary_wrap:?}");
            apply(&mut s, &[made], "object.repeat.release", &json!({}));
            assert_eq!((above_type(&s), lines(&s, t)), before, "{boundary_wrap:?}: released");
        }
    }

    /// Make with Top Object takes the text wrap options of the content. Those of the path on top go
    /// with it, and the path Release makes of the envelope's shape has none.
    #[test]
    fn an_envelope_from_a_top_object_takes_the_text_wrap_of_its_content() {
        let (mut s, t, plain) = type_page();
        let (content, top) = (ellipse(&mut s), square(&mut s));
        wrap_each(&mut s, &[(content, Some(WRAP)), (top, Some(OTHER))]);
        let made = apply(&mut s, &[content, top], "object.envelope.makeWithTopObject", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![made], vec![(made, WRAP)]));
        assert_ne!(lines(&s, t), plain);
        apply(&mut s, &[made], "object.envelope.release", &json!({}));
        let (ids, wraps) = above_type(&s);
        assert_eq!((ids.len(), wraps), (2, vec![(content, WRAP)]));
    }

    /// A blend released with an opacity of its own leaves a group around its keys. The keys have the
    /// blend's text wrap, and the group has none.
    #[test]
    fn the_group_a_blend_leaves_has_no_text_wrap_beside_its_keys() {
        let (mut s, t, plain) = type_page();
        let keys = [ellipse(&mut s), square(&mut s)];
        wrap_each(&mut s, &keys.map(|id| (id, Some(WRAP))));
        let around = lines(&s, t);
        let made = apply(&mut s, &keys, "object.blend.make", &json!({"steps": 2})).unwrap();
        apply(&mut s, &[made], "transparency.set", &json!({"opacity": 50}));
        assert_ne!(lines(&s, t), plain);
        apply(&mut s, &[made], "object.blend.release", &json!({}));
        let (ids, wraps) = above_type(&s);
        assert_eq!((ids.len(), wraps), (1, keys.map(|id| (id, WRAP)).to_vec()));
        assert_eq!(lines(&s, t), around);
    }

    /// Keys past the outline limit do not take the blend's text wrap on Release and keep their own. The
    /// group that a see-through blend leaves around them has none either.
    #[test]
    fn the_group_a_blend_leaves_around_large_keys_has_no_text_wrap() {
        use std::sync::Arc;

        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Node, text::MAX_TAKEN_WRAP};

        for (anchors, takes) in [(100, true), (MAX_TAKEN_WRAP + 1, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            let (small, large) = s
                .edit("Add", |d, sel| {
                    let mut small = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 20.0, 10.0, 30.0)), Appearance::default_art());
                    small.extras_mut().wrap = Some(OTHER);
                    let large = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    let ids = (small.id.0, large.id.0);
                    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
                    let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(small), Arc::new(large)], spec });
                    blend.extras_mut().wrap = Some(WRAP);
                    blend.opacity = 0.5;
                    let layer = d.default_layer();
                    sel.set([d.insert(layer, 0, blend)?]);
                    Ok(ids)
                })
                .unwrap();
            run(&mut s, "object.blend.release", json!({}));
            let group = &s.doc().unwrap().doc.layers[0].children().unwrap()[0];
            assert!(matches!(group.kind, NodeKind::Group { .. }), "{anchors} anchors");
            let mut wraps = vec![];
            group.walk(&mut |n| wraps.extend(n.extras().wrap.map(|w| (n.id.0, w))));
            assert_eq!(wraps, if takes { vec![(small, WRAP), (large, WRAP)] } else { vec![(small, OTHER)] }, "{anchors} anchors");
        }
    }

    /// A blend that takes more keys keeps its own text wrap options. The keys of another blend it
    /// takes have that blend's options, and Release gives them all those of the blend.
    #[test]
    fn a_blend_that_takes_more_keys_keeps_its_text_wrap() {
        let (mut s, _, _) = type_page();
        let keys = [ellipse(&mut s), square(&mut s)];
        let more = [square(&mut s), ellipse(&mut s)];
        wrap_each(&mut s, &keys.map(|id| (id, Some(WRAP))));
        wrap_each(&mut s, &more.map(|id| (id, Some(OTHER))));
        let first = apply(&mut s, &keys, "object.blend.make", &json!({"steps": 2})).unwrap();
        let second = apply(&mut s, &more, "object.blend.make", &json!({"steps": 2})).unwrap();
        assert_eq!(above_type(&s).1, [(first, WRAP), (second, OTHER)]);
        let made = apply(&mut s, &[first, second], "object.blend.make", &json!({})).unwrap();
        assert_eq!(above_type(&s).1, [(made, WRAP), (more[0], OTHER), (more[1], OTHER)]);
        apply(&mut s, &[made], "object.blend.release", &json!({}));
        assert_eq!(above_type(&s).1, [keys[0], keys[1], more[0], more[1]].map(|id| (id, WRAP)));
    }

    /// Merge Live Paint keeps the text wrap options of the group that takes the others. The paths of
    /// another group have the options that group had, and Release leaves them on those paths.
    #[test]
    fn the_paths_of_a_merged_live_paint_group_keep_its_text_wrap() {
        let (mut s, _, _) = type_page();
        let paths = [ellipse(&mut s), square(&mut s)];
        let target = apply(&mut s, &paths[..1], "livePaint.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(paths[1], Some(WRAP))]);
        let joined = apply(&mut s, &paths[1..], "livePaint.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![target, joined], vec![(joined, WRAP)]));
        apply(&mut s, &[target, joined], "livePaint.merge", &json!({}));
        assert_eq!(above_type(&s), (vec![target], vec![(paths[1], WRAP)]));
        apply(&mut s, &[target], "livePaint.release", &json!({}));
        assert_eq!(above_type(&s).1, [(paths[1], WRAP)]);
    }

    /// A compound path of the paths of a wrapped group has the group's text wrap options, and Release
    /// All Containers gives them to its paths.
    #[test]
    fn the_paths_of_a_compound_path_take_its_text_wrap_from_release_all_containers() {
        let (mut s, t, plain) = type_page();
        let paths = [ellipse(&mut s), square(&mut s)];
        let group = apply(&mut s, &paths, "object.group", &json!({})).unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        assert_ne!(lines(&s, t), plain);
        let compound = apply(&mut s, &[group], "object.compoundPath.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![compound], vec![(compound, WRAP)]));
        apply(&mut s, &[compound], "addon.cleanup.releaseAll", &json!({"groups": false, "clipGroups": false}));
        assert_eq!(above_type(&s), (paths.to_vec(), paths.map(|id| (id, WRAP)).to_vec()));
        assert_ne!(lines(&s, t), plain);
    }

    /// A path past the outline limit, larger than the live object made of it, keeps its text wrap
    /// options inside, so Release gives them back. The live object has none.
    #[test]
    fn a_source_past_the_outline_limit_keeps_its_text_wrap_inside() {
        use vectorcraft_doc::{Appearance, Node, text::MAX_TAKEN_WRAP};

        // One unit of the outline is its subpath.
        for (anchors, taken) in [(MAX_TAKEN_WRAP - 1, true), (MAX_TAKEN_WRAP, false)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 600, "height": 600}));
            ellipse(&mut s);
            let id = s
                .edit("Add", |d, _| {
                    let mut n = Node::path(d.alloc_id(), zigzag(anchors), Appearance::default_art());
                    n.extras_mut().wrap = Some(WRAP);
                    let layer = d.default_layer();
                    Ok(d.insert(layer, 1, n)?)
                })
                .unwrap()
                .0;
            let made = apply(&mut s, &[id], "object.repeat.mirror", &json!({})).unwrap();
            assert_eq!(above_type(&s), (vec![made], vec![(if taken { made } else { id }, WRAP)]), "{anchors} anchors");
            apply(&mut s, &[made], "object.repeat.release", &json!({}));
            assert_eq!(above_type(&s), (vec![id], vec![(id, WRAP)]), "{anchors} anchors: released");
        }
    }

    /// A rectangle beside [`square`].
    fn beside(s: &mut Session) -> u64 {
        run(s, "shape.rectangle", json!({"x": 200, "y": 110, "width": 60, "height": 60}))["id"].as_u64().unwrap()
    }

    /// Are these the same lines, to a hundredth of a point? Type measures the union of a group's
    /// members and each of several objects alone.
    fn near(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01)
    }

    /// The commands that take group `id` apart, with their params.
    fn release_commands(id: u64) -> [(&'static str, serde_json::Value); 5] {
        [
            ("object.ungroup", json!({"includeClipGroups": true})),
            ("addon.cleanup.deepUngroup", json!({"includeClipGroups": true})),
            ("addon.cleanup.releaseAll", json!({})),
            ("layer.releaseToLayers", json!({ "id": id })),
            ("layer.releaseToLayers", json!({"id": id, "build": true})),
        ]
    }

    /// Ungroup, Deep Ungroup, Release All Containers and Release to Layers give the text wrap options of
    /// a group to its members, also to one that has other options, and the lines of the type below stay
    /// where they were. Build gives them to each member in the lowest layer that holds it. A group
    /// without options leaves the members theirs. One undo restores the group and the lines.
    #[test]
    fn the_members_of_a_group_taken_apart_have_its_text_wrap() {
        for case in 0..release_commands(0).len() {
            for (first, wrap) in [(None, Some(WRAP)), (Some(OTHER), Some(WRAP)), (Some(OTHER), None), (None, None)] {
                let (mut s, t, plain) = type_page();
                let members = [square(&mut s), beside(&mut s)];
                wrap_each(&mut s, &[(members[0], first)]);
                let group = apply(&mut s, &members, "object.group", &json!({})).unwrap();
                wrap_each(&mut s, &[(group, wrap)]);
                let (command, p) = &release_commands(group)[case];
                let name = format!("{command} {p}, {first:?} in {wrap:?}");
                let before = (above_type(&s), lines(&s, t));
                assert_eq!(before.1 != plain, first.or(wrap).is_some(), "{name}: before");

                apply(&mut s, &[group], command, p);
                let (made, mut wraps) = above_type(&s);
                let mut expected = match wrap {
                    Some(w) => members.map(|id| (id, w)).to_vec(),
                    None => first.map(|w| (members[0], w)).into_iter().collect(),
                };
                if p.get("build").is_some() {
                    // The lowest layer holds a copy of the first member alone.
                    let copy = s.doc().unwrap().doc.node(NodeId(made[0])).unwrap().children().unwrap()[0].id.0;
                    assert!(!members.contains(&copy), "{name}");
                    match wrap {
                        Some(_) => expected[0].0 = copy,
                        None => wraps.retain(|(id, _)| *id != copy),
                    }
                }
                assert_eq!(wraps, expected, "{name}");
                assert!(s.doc().unwrap().doc.node(NodeId(group)).is_none(), "{name}: the group is left");
                assert!(near(&lines(&s, t), &before.1), "{name}: {:?} for {:?}", lines(&s, t), before.1);
                run(&mut s, "edit.undo", json!({}));
                assert_eq!((above_type(&s), lines(&s, t)), before, "{name}: undone");
            }
        }
    }

    /// Type wraps around the clipping path of a clip group with text wrap options. When the group is
    /// taken apart, the clipping path alone has the options, and the art it clipped has none, not even
    /// those it had in the group, so the lines stay where they were.
    #[test]
    fn the_clipping_path_of_a_clip_group_taken_apart_has_its_text_wrap() {
        for case in 0..release_commands(0).len() {
            let (mut s, t, plain) = type_page();
            let art = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 40, "width": 300, "height": 200}))["id"].as_u64().unwrap();
            wrap_each(&mut s, &[(art, Some(OTHER))]);
            let path = square(&mut s);
            let clip = apply(&mut s, &[art, path], "object.clippingMask.make", &json!({})).unwrap();
            wrap_each(&mut s, &[(clip, Some(WRAP))]);
            let (command, p) = &release_commands(clip)[case];
            let before = (above_type(&s), lines(&s, t));
            assert_eq!(before.0, (vec![clip], vec![(clip, WRAP), (art, OTHER)]), "{command} {p}: before");
            assert_ne!(before.1, plain, "{command} {p}: before");

            apply(&mut s, &[clip], command, p);
            let (made, wraps) = above_type(&s);
            let lowest = if p.get("build").is_some() {
                // The lowest layer holds a copy of the clipping path alone.
                s.doc().unwrap().doc.node(NodeId(made[0])).unwrap().children().unwrap()[0].id.0
            } else {
                path
            };
            assert_eq!(wraps, [(lowest, WRAP)], "{command} {p}");
            assert!(near(&lines(&s, t), &before.1), "{command} {p}: {:?} for {:?}", lines(&s, t), before.1);
            run(&mut s, "edit.undo", json!({}));
            assert_eq!((above_type(&s), lines(&s, t)), before, "{command} {p}: undone");
        }
    }

    /// A clip group with a hidden clipping path has no text wrap options to give, so the art it clipped
    /// keeps its own in the layers that Build makes, the top one included.
    #[test]
    fn build_leaves_clipped_art_its_text_wrap_when_the_clipping_path_is_hidden() {
        let (mut s, _, _) = type_page();
        let (art, above, path) = (beside(&mut s), ellipse(&mut s), square(&mut s));
        wrap_each(&mut s, &[(art, Some(OTHER))]);
        let clip = apply(&mut s, &[art, above, path], "object.clippingMask.make", &json!({})).unwrap();
        wrap_each(&mut s, &[(clip, Some(WRAP))]);
        s.edit("Hide", |d, _| {
            d.node_mut(NodeId(path)).unwrap().visible = false;
            Ok(())
        })
        .unwrap();

        run(&mut s, "layer.releaseToLayers", json!({"id": clip, "build": true}));
        let wraps: Vec<_> = above_type(&s).1.into_iter().map(|(_, w)| w).collect();
        assert_eq!((wrap_of(&s, art), wraps), (Some(OTHER), vec![OTHER; 2]));
    }

    /// Area type in a group with text wrap options does not wrap around the objects above it in the group.
    /// Release to Layers leaves the lines of the type, and of the copies that Build makes, as they were.
    #[test]
    fn area_type_released_to_layers_keeps_its_lines() {
        for clip in [false, true] {
            for build in [false, true] {
                let name = format!("clip {clip}, build {build}");
                let (mut s, _, _) = type_page();
                let inside = area_type(&mut s);
                let around = lines(&s, inside);
                let (middle, top) = (beside(&mut s), square(&mut s));
                let make = if clip { "object.clippingMask.make" } else { "object.group" };
                let group = apply(&mut s, &[inside, middle, top], make, &json!({})).unwrap();
                wrap_each(&mut s, &[(group, Some(WRAP))]);
                assert_eq!(lines(&s, inside), around, "{name}: before");

                run(&mut s, "layer.releaseToLayers", json!({"id": group, "build": build}));
                let mut type_ids = vec![];
                for n in s.doc().unwrap().doc.layers[0].children().unwrap().iter().skip(1) {
                    n.walk(&mut |c| type_ids.extend(matches!(c.kind, NodeKind::Text(_)).then_some(c.id.0)));
                }
                // The clipping path goes below the type, so the lowest layer holds it alone.
                assert_eq!(type_ids.len(), if !build { 1 } else { 3 - usize::from(clip) }, "{name}");
                for id in type_ids {
                    assert_eq!(lines(&s, id), around, "{name}: type {id}");
                }
            }
        }
    }

    /// Deep Ungroup and Release All Containers on nested groups give each object the options of the
    /// outermost group that has some, which are the ones type uses. Ungroup gives them to the group inside.
    #[test]
    fn nested_groups_taken_apart_leave_the_outermost_text_wrap() {
        for outer in [Some(WRAP), None] {
            let (mut s, t, _) = type_page();
            let paths = [square(&mut s), beside(&mut s)];
            let last = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 250, "width": 60, "height": 60}))["id"].as_u64().unwrap();
            let inner = apply(&mut s, &paths, "object.group", &json!({})).unwrap();
            wrap_each(&mut s, &[(inner, Some(OTHER))]);
            let group = apply(&mut s, &[inner, last], "object.group", &json!({})).unwrap();
            wrap_each(&mut s, &[(group, outer)]);
            let around = lines(&s, t);

            let inside = outer.unwrap_or(OTHER);
            let rest = outer.map(|w| (last, w));
            apply(&mut s, &[group], "object.ungroup", &json!({}));
            assert_eq!(above_type(&s), (vec![inner, last], [(inner, inside)].into_iter().chain(rest).collect()), "{outer:?}: Ungroup");
            assert!(near(&lines(&s, t), &around), "{outer:?}: Ungroup");
            run(&mut s, "edit.undo", json!({}));

            for command in ["addon.cleanup.deepUngroup", "addon.cleanup.releaseAll"] {
                apply(&mut s, &[group], command, &json!({}));
                let all: Vec<_> = paths.map(|id| (id, inside)).into_iter().chain(rest).collect();
                assert_eq!(above_type(&s), (vec![paths[0], paths[1], last], all), "{outer:?}: {command}");
                assert!(near(&lines(&s, t), &around), "{outer:?}: {command}");
                run(&mut s, "edit.undo", json!({}));
            }
        }
    }

    /// Deep Ungroup leaves a clip group inside a group whole, with the outer group's text wrap options and
    /// its art as it was. With clip groups included, the clipping path has the options and the art none.
    #[test]
    fn deep_ungroup_gives_a_clip_group_inside_the_outer_text_wrap() {
        for clips in [false, true] {
            let (mut s, t, plain) = type_page();
            let art = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 40, "width": 300, "height": 200}))["id"].as_u64().unwrap();
            wrap_each(&mut s, &[(art, Some(OTHER))]);
            let path = square(&mut s);
            let clip = apply(&mut s, &[art, path], "object.clippingMask.make", &json!({})).unwrap();
            let last = beside(&mut s);
            let group = apply(&mut s, &[clip, last], "object.group", &json!({})).unwrap();
            wrap_each(&mut s, &[(group, Some(WRAP))]);
            let around = lines(&s, t);
            assert_ne!(around, plain, "clips {clips}: before");

            apply(&mut s, &[group], "addon.cleanup.deepUngroup", &json!({ "includeClipGroups": clips }));
            let expected = if clips {
                (vec![path, art, last], vec![(path, WRAP), (last, WRAP)])
            } else {
                (vec![clip, last], vec![(clip, WRAP), (art, OTHER), (last, WRAP)])
            };
            assert_eq!(above_type(&s), expected, "clips {clips}");
            assert!(near(&lines(&s, t), &around), "clips {clips}: {:?} for {around:?}", lines(&s, t));
        }
    }

    /// Release Shaper Group gives the group's text wrap options to the original shapes, also to one that
    /// has others. Remove from Shaper Group gives them to the shape it takes out while the group keeps
    /// them, and so does the Layers panel for a shape without its own.
    #[test]
    fn the_shapes_of_a_shaper_group_take_its_text_wrap() {
        let (mut s, t, plain) = type_page();
        let shapes = [0, 50].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 50, "width": 100, "height": 100}))["id"].as_u64().unwrap());
        let scribble = json!({"ids": shapes, "points": [[65, 70], [85, 90], [65, 110], [85, 130]]});
        let group = run(&mut s, "shaper.scribble", scribble)["id"].as_u64().unwrap();
        wrap_each(&mut s, &[(group, Some(WRAP))]);
        run(&mut s, "layer.move", json!({"ids": [shapes[1]], "target": group, "place": "above"}));
        assert_eq!(above_type(&s), (vec![group, shapes[1]], vec![(group, WRAP), (shapes[1], WRAP)]), "the Layers panel");
        run(&mut s, "edit.undo", json!({}));

        wrap_each(&mut s, &[(shapes[1], Some(OTHER))]);
        let before = (above_type(&s), lines(&s, t));
        assert_eq!(before.0, (vec![group], vec![(group, WRAP), (shapes[1], OTHER)]));

        apply(&mut s, &[group], "shaper.release", &json!({}));
        assert_eq!(above_type(&s), (shapes.to_vec(), shapes.map(|id| (id, WRAP)).to_vec()));
        assert_ne!(lines(&s, t), plain);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((above_type(&s), lines(&s, t)), before, "undone");

        run(&mut s, "shaper.releaseSource", json!({"source": shapes[1]}));
        assert_eq!(above_type(&s), (vec![group, shapes[1]], vec![(group, WRAP), (shapes[1], WRAP)]));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((above_type(&s), lines(&s, t)), before, "undone");
    }

    /// Release to Layers on a group in an Intertwine group takes the members out of both, with the text
    /// wrap options of the Intertwine group.
    #[test]
    fn a_group_released_to_layers_from_a_live_object_takes_its_text_wrap() {
        let (mut s, t, plain) = type_page();
        let members = [square(&mut s), beside(&mut s)];
        let group = apply(&mut s, &members, "object.group", &json!({})).unwrap();
        let others = [ellipse(&mut s), ellipse(&mut s)];
        wrap_each(&mut s, &[group, others[0], others[1]].map(|id| (id, Some(WRAP))));
        let live = apply(&mut s, &[group, others[0], others[1]], "object.intertwine.make", &json!({})).unwrap();
        assert_eq!(above_type(&s), (vec![live], vec![(live, WRAP)]));
        run(&mut s, "layer.releaseToLayers", json!({ "id": group }));
        assert_eq!(members.map(|id| wrap_of(&s, id)), [Some(WRAP); 2]);
        run(&mut s, "object.textWrap.release", json!({"ids": [live]}));
        assert_ne!(lines(&s, t), plain);
    }

    #[test]
    fn text_flows_on_both_sides_of_a_centred_object() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let t = s
            .execute("text.create", &json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let r = s.execute("shape.ellipse", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        s.execute("object.textWrap.make", &json!({})).unwrap();
        let Some(NodeKind::Text(tx)) = s.doc().unwrap().doc.node(NodeId(t)).map(|n| n.kind.clone()) else { panic!() };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &tx);
        // Beside the circle each line band holds two lines: left of it and right of it.
        let beside: Vec<_> = lay.lines.iter().filter(|l| l.baseline > 120.0 && l.baseline < 180.0).collect();
        assert!(
            beside.iter().any(|l| l.avail.1 < 150.0) && beside.iter().any(|l| l.avail.0 > 250.0),
            "{:?}",
            beside.iter().map(|l| l.avail).collect::<Vec<_>>()
        );
        let left = beside.iter().find(|l| l.avail.1 < 150.0).unwrap();
        assert!(beside.iter().any(|l| l.avail.0 > 250.0 && (l.baseline - left.baseline).abs() < 1e-9), "same baseline on both sides");
        // Reading order: the right-hand line follows the left-hand one.
        let li = lay.lines.iter().position(|l| std::ptr::eq(l, *left)).unwrap();
        assert!(lay.lines[li + 1].avail.0 > 250.0);
    }
}
