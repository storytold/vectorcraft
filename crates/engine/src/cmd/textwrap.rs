//! Object → Text Wrap: area type flows around wrap objects stacked above it in the same layer.
//!
//! A wrap object carries [`TextWrap`] options (`Node::wrap`). After every edit [`refresh`]
//! resolves, for each area text object, the outlines of the wrap objects above it into
//! `TextObject::wrap` (text space); the layout engine subtracts them from each line's span.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, TextWrap};

use super::typecmd::{refresh_bounds, refresh_bounds_for_first_frame};
use super::{CommandSpec, EngineError, Result, Session, bad, checked_ids_or_selection, cmd, has_selection, number_or, switch_or};
use crate::session::each_text_where;

/// Share the copy budget for stored-art writeback and automatic layer reflow
/// across all roots and passes of one edit.
pub(crate) struct WrapRefreshBudget(usize, Pass);

/// What stored art is resolved after.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// An edit.
    Edit,
    /// Type was only measured, in the fonts there are. Area type with another number of shapes than the
    /// wrap objects above it there give, or shapes with other options, keeps them: they were made
    /// elsewhere, as in a symbol made of type and a wrap object of two layers. So does all type in art
    /// that wraps around paths only. Type with new shapes is laid out for the first frame.
    Measured,
}

impl WrapRefreshBudget {
    pub(crate) fn new() -> Self {
        Self(MAX_WRAP_WORK, Pass::Edit)
    }

    /// The budget of one refresh after measuring type.
    pub(crate) fn after_measurement() -> Self {
        Self(MAX_WRAP_WORK, Pass::Measured)
    }

    /// A budget with nothing left.
    #[cfg(test)]
    pub(crate) fn spent() -> Self {
        Self(0, Pass::Edit)
    }

    pub(crate) fn resolve(&mut self, art: &Arc<Node>, group: bool) -> Result<Option<Arc<Node>>> {
        if self.1 == Pass::Measured && !wraps_around_measured(art) {
            return Ok(None);
        }
        let units = vectorcraft_doc::text::symbol_wrap_copy_units(art, group);
        self.charge(units, "Text Wrap: stored artwork exceeds the wrap work limit")?;
        Ok(match self.1 {
            Pass::Edit => vectorcraft_doc::text::resolve_symbol_wrap(art, group, refresh_bounds),
            Pass::Measured => vectorcraft_doc::text::resolve_symbol_wrap(art, group, refresh_bounds_for_first_frame)
                .map(|resolved| keep_shapes_made_elsewhere(art, resolved)),
        })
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

/// Set the text wrap options of `n`. The hidden image of an Image Trace object loses the ones it
/// holds, so they do not come back after these.
fn set_wrap(n: &mut Node, wrap: Option<TextWrap>) {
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

/// Whether a wrap object in `art` holds more than paths: fonts don't change the outlines of paths, so
/// art that wraps around nothing else keeps its shapes when type is measured.
fn wraps_around_measured(art: &Node) -> bool {
    let mut found = false;
    art.walk(&mut |object| {
        if object.extras().wrap.is_some() {
            object.walk(&mut |n| found |= !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. }));
        }
    });
    found
}

/// `resolved`, the art `art` with new wrap shapes, with the type of `art` where its shapes were made
/// elsewhere ([`Pass::Measured`]). `art` itself when that leaves nothing new.
fn keep_shapes_made_elsewhere(art: &Arc<Node>, mut resolved: Arc<Node>) -> Arc<Node> {
    if Arc::ptr_eq(art, &resolved) {
        return resolved;
    }
    if let (NodeKind::Text(old), NodeKind::Text(new)) = (&art.kind, &resolved.kind) {
        let same = old.wrap.iter().map(|shape| shape.wrap).eq(new.wrap.iter().map(|shape| shape.wrap));
        return if same { resolved } else { art.clone() };
    }
    let (Some(old), Some(new)) = (art.children(), resolved.children()) else { return resolved };
    let kept: Vec<_> = old.iter().zip(new).map(|(old, new)| keep_shapes_made_elsewhere(old, new.clone())).collect();
    if kept.iter().zip(old).all(|(kept, old)| Arc::ptr_eq(kept, old)) {
        return art.clone();
    }
    if let Some(children) = Arc::make_mut(&mut resolved).children_mut() {
        *children = kept;
    }
    resolved
}

/// What a refresh after measuring says when it leaves wrap shapes as they were.
const KEPT_SHAPES: &str = "Text Wrap kept its saved shapes because rebuilding them would copy too many outlines.";

/// [`refresh_stored_after_measurement`] with `before`, the document before its type was measured
/// (`None`: its stored art has no wrap object), then [`refresh_after_measurement`]. A thread flows again
/// when an inline graphic in one of its frames takes another size. One warning for both.
pub(crate) fn refresh_all_after_measurement(before: Option<&Document>, doc: &mut Document) -> Option<&'static str> {
    let stored = before.and_then(|before| {
        let measured = (!doc.text_threads.is_empty()).then(|| doc.clone());
        let warning = refresh_stored_after_measurement(before, doc);
        let text = super::threads::text_of;
        if let Some(measured) = measured
            && doc.text_threads.iter().flatten().any(|id| text(&measured, *id) != text(doc, *id))
        {
            super::fileio::reflow_threads_keeping_file_fonts(&measured, doc);
        }
        warning
    });
    let layers = refresh_after_measurement(doc);
    stored.or(layers)
}

/// Resolve Text Wrap in the art of `doc`'s symbols, graph designs and patterns and in opacity masks
/// where measuring the type of `before` changed a wrap object or area type. That art and the layers
/// share [`MAX_WRAP_WORK`], the layers first: the first art past it and what comes after it keep their
/// shapes. So does type with shapes made elsewhere ([`Pass::Measured`]). Art whose shapes stay is still
/// shared.
pub(crate) fn refresh_stored_after_measurement(before: &Document, doc: &mut Document) -> Option<&'static str> {
    if !super::repeater::stored_art_has_wrap(doc) {
        return None;
    }
    refresh_stored_within(before, doc, left_by_layers(doc, MAX_WRAP_WORK))
}

/// What the wrap work of `doc`'s layers leaves of `most`.
fn left_by_layers(doc: &Document, most: usize) -> usize {
    most.saturating_sub(vectorcraft_doc::text::wrap_copy_units(doc))
}

/// [`refresh_stored_after_measurement`] for a clipboard, whose layers keep the shapes of their type: all
/// of the limit is for the stored art.
pub(crate) fn refresh_stored_alone_after_measurement(before: &Document, doc: &mut Document) -> Option<&'static str> {
    refresh_stored_within(before, doc, MAX_WRAP_WORK)
}

/// [`refresh_stored_after_measurement`] with room for `most` of the work, all of it for the stored art.
fn refresh_stored_within(before: &Document, doc: &mut Document, most: usize) -> Option<&'static str> {
    if !super::repeater::stored_art_has_wrap(doc) {
        return None;
    }
    let mut budget = WrapRefreshBudget(most, Pass::Measured);
    let mut resolved: Option<Document> = None;
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let wrapped = super::repeater::refresh_stored_inline_wrap(resolved.as_ref().unwrap_or(before), doc, &mut budget);
        if matches!(wrapped, Ok((_, false))) {
            return None;
        }
        // A symbol whose type has new lines can have another size, which its inline graphics take.
        let snapshot = doc.clone();
        doc.resolve_inline_art_with(&mut refresh_bounds_for_first_frame);
        if wrapped.is_err() {
            return Some(KEPT_SHAPES);
        }
        resolved = Some(snapshot);
    }
    None
}

/// Resolves Text Wrap in the art that one command adds to a document, within one [`MAX_WRAP_WORK`].
/// A call that exceeds the limit restores all its art, and later calls keep their shapes.
pub(crate) struct AddedWrap {
    budget: WrapRefreshBudget,
    /// Says that the call that exceeded the limit kept all its shapes.
    pub(crate) warning: Option<&'static str>,
}

impl AddedWrap {
    pub(crate) fn new() -> Self {
        Self { budget: WrapRefreshBudget::after_measurement(), warning: None }
    }

    /// Resolve Text Wrap in art added to `doc`'s symbols, graph designs or patterns, once its type is
    /// measured: a library or a file gives the shapes that its own fonts made. `added` calls its closure
    /// on that art in the document it is handed. Art that measuring would leave ([`Pass::Measured`])
    /// keeps its shapes. If this call exceeds the limit, restore all its art and set a warning so
    /// inline layout sees the same symbol sizes as before the call.
    pub(crate) fn resolve(&mut self, doc: &mut Document, added: impl Fn(&mut Document, &mut dyn FnMut(&mut Arc<Node>))) {
        let mut wraps = false;
        added(doc, &mut |art| vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| wraps |= n.extras().wrap.is_some()));
        if !wraps || self.warning.is_some() {
            return;
        }
        let snapshot = doc.clone();
        let mut before = snapshot.clone();
        // Type that is another node than in `doc` counts as changed.
        added(&mut before, &mut |art| {
            each_text_where(art, &mut |_| true, &mut |_| {});
        });
        if super::repeater::refresh_stored_inline_wrap(&before, doc, &mut self.budget).is_err() {
            *doc = snapshot;
            self.warning = Some(KEPT_SHAPES);
        }
    }
}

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
        return Some(KEPT_SHAPES);
    }
    let before = (!doc.text_threads.is_empty()).then(|| doc.clone());
    let changed = vectorcraft_doc::text::resolve_wrap(None, doc);
    if changed.is_empty() {
        return None;
    }
    for id in changed {
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            refresh_bounds_for_first_frame(t);
        }
    }
    if let Some(before) = before {
        super::fileio::reflow_threads_keeping_file_fonts(&before, doc);
    }
    None
}

/// Whether the area type on the layers of `doc` has the shapes the wrap objects there give it, as
/// large and in the same place but for the rounding of objects moved together. False for type copied
/// without its wrap object or with one of another layer, and when there is nothing to resolve or too
/// much of it.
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
        let mut too_little = super::WrapRefreshBudget(8, super::Pass::Edit);
        let unchanged = staged.clone();
        assert!(too_little.refresh_layers(&before, &mut staged).is_err());
        assert_eq!(staged.node(text), unchanged.node(text));
        let mut budget = super::WrapRefreshBudget(9, super::Pass::Edit);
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
        let mut budget = super::WrapRefreshBudget(9 + 2 * (4 + 1 + 1), super::Pass::Edit);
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

    /// The layers and stored art share the work: the symbol past the limit keeps its shapes, and is
    /// the one it was.
    #[test]
    fn measured_art_past_the_wrap_limit_keeps_its_shapes() {
        use std::sync::Arc;
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let (frame, source) = (NodeId(area_type(&mut s)), NodeId(ellipse(&mut s)));
        s.execute("object.textWrap.make", &json!({"ids": [source.0]})).unwrap();
        let mut before = (*s.doc().unwrap().doc).clone();
        // The wrap object of the symbols is the ellipse grouped with type measured inside the ellipse's
        // box, so the shape is as wide as the ellipse.
        let mut ellipse = before.node(source).unwrap().clone();
        let wrap = ellipse.extras_mut().wrap.take();
        let mut label = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Label", Default::default());
        label.cached_bounds = Some(craft_geom::Rect::new(190.0, 140.0, 210.0, 160.0));
        let label = vectorcraft_doc::Node::new(before.alloc_id(), NodeKind::Text(Box::new(label)));
        let mut object = vectorcraft_doc::Node::group(before.alloc_id(), vec![Arc::new(ellipse), Arc::new(label)]);
        object.extras_mut().wrap = wrap;
        let stack = vec![Arc::new(before.node(frame).unwrap().clone()), Arc::new(object)];
        let art = Arc::new(vectorcraft_doc::Node::group(before.alloc_id(), stack));
        for name in ["First", "Second"] {
            before.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: art.clone(), dynamic: false });
        }
        // Each symbol's type has a wider shape than the one its ellipse gives it.
        let mut measured = before.clone();
        for symbol in &mut measured.symbols {
            let frame = &mut Arc::make_mut(&mut symbol.art).children_mut().unwrap()[0];
            let NodeKind::Text(text) = &mut Arc::make_mut(frame).kind else { panic!("expected area type") };
            text.wrap[0].path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 100.0, 300.0, 200.0));
        }
        let shapes = |doc: &vectorcraft_doc::Document| {
            let width = |symbol: &vectorcraft_doc::Symbol| {
                let NodeKind::Text(text) = &symbol.art.children().unwrap()[0].kind else { panic!("expected area type") };
                text.wrap[0].path.bounds().unwrap().width().round()
            };
            (width(&doc.symbols[0]), width(&doc.symbols[1]))
        };
        let layers = vectorcraft_doc::text::wrap_copy_units(&measured);
        let each = vectorcraft_doc::text::symbol_wrap_copy_units(&measured.symbols[0].art, true);
        assert!(layers > 0 && each > 0);
        let within = |doc: &mut vectorcraft_doc::Document, most| super::refresh_stored_within(&before, doc, super::left_by_layers(&measured, most));
        let mut room = measured.clone();
        assert_eq!(within(&mut room, layers + 2 * each), None);
        assert_eq!(shapes(&room), (100.0, 100.0));
        let mut full = measured.clone();
        assert_eq!(within(&mut full, layers + 2 * each - 1), Some(super::KEPT_SHAPES));
        assert_eq!(shapes(&full), (100.0, 300.0));
        assert!(Arc::ptr_eq(&full.symbols[1].art, &measured.symbols[1].art));
        // The symbols that one command adds share the work too.
        let mut added = measured.clone();
        let mut wrap = super::AddedWrap { budget: super::WrapRefreshBudget(2 * each - 1, super::Pass::Measured), warning: None };
        for (i, warning) in [None, Some(super::KEPT_SHAPES)].into_iter().enumerate() {
            wrap.resolve(&mut added, |doc, art| art(&mut doc.symbols[i].art));
            assert_eq!(wrap.warning, warning, "symbol {i}");
        }
        assert_eq!(shapes(&added), (100.0, 300.0));

        let mut added = measured.clone();
        let mut wrap = super::AddedWrap { budget: super::WrapRefreshBudget(2 * each - 1, super::Pass::Measured), warning: None };
        wrap.resolve(&mut added, |doc, art| doc.symbols.iter_mut().for_each(|s| art(&mut s.art)));
        assert_eq!(wrap.warning, Some(super::KEPT_SHAPES));
        for (added, measured) in added.symbols.iter().zip(&measured.symbols) {
            assert!(Arc::ptr_eq(&added.art, &measured.art));
        }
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
            let mut budget = super::WrapRefreshBudget::spent();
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
