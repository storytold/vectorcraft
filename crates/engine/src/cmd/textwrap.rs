//! Object → Text Wrap: area type flows around wrap objects stacked above it in the same layer.
//!
//! A wrap object carries [`TextWrap`] options (`Node::wrap`). After every edit [`refresh`]
//! resolves, for each area text object, the outlines of the wrap objects above it into
//! `TextObject::wrap` (text space); the layout engine subtracts them from each line's span.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, TextObject, TextWrap};

use super::typecmd::refresh_bounds;
use super::{CommandSpec, EngineError, Result, Session, bad, checked_ids_or_selection, cmd, has_selection, number_or, switch_or};

pub(super) const NOT_WRAPPED_AGAIN: &str =
    "Text Wrap: some type may not follow the new size of the type in the groups above it because wrapping it again would take too much work.";

/// Share the copy budget for stored-art writeback and automatic layer reflow
/// across all roots and passes of one edit. An edit that needs more is refused.
/// Follow-up passes use a separate allowance. If a pass exceeds it, the edit is kept with a warning.
pub(crate) struct WrapRefreshBudget {
    first: usize,
    again: usize,
    skipped: bool,
}

impl WrapRefreshBudget {
    pub(crate) fn new() -> Self {
        Self { first: MAX_WRAP_WORK, again: MAX_WRAP_WORK, skipped: false }
    }

    /// A budget with nothing left.
    #[cfg(test)]
    pub(crate) fn spent() -> Self {
        Self { first: 0, again: 0, skipped: false }
    }

    /// The warning for a follow-up pass that did not fit.
    pub(crate) fn warning(&self) -> Option<&'static str> {
        self.skipped.then_some(NOT_WRAPPED_AGAIN)
    }

    pub(crate) fn resolve(&mut self, art: &Arc<Node>, group: bool) -> Result<Option<Arc<Node>>> {
        let units = vectorcraft_doc::text::symbol_wrap_copy_units(art, group);
        self.charge(units, "Text Wrap: stored artwork exceeds the wrap work limit")?;
        let resolve = |art: &Arc<Node>| {
            let mut resized = false;
            let art = vectorcraft_doc::text::resolve_symbol_wrap_with_context(art, group, |t, grouped| {
                resized |= refresh_frame(t, refresh_bounds) && grouped;
            })?;
            Some((art, resized))
        };
        let Some((mut resolved, mut resized)) = resolve(art) else { return Ok(None) };
        // As in [`lay_out_wrapped`].
        let passes: usize = if !resized {
            0
        } else if group {
            resolved.children().into_iter().flatten().map(|child| wrap_groups(child)).sum()
        } else {
            wrap_groups(&resolved)
        };
        for _ in 0..passes {
            if !resized {
                break;
            }
            let units = vectorcraft_doc::text::symbol_wrap_copy_units(&resolved, group);
            let Some(left) = self.again.checked_sub(units) else { break };
            self.again = left;
            let Some(next) = resolve(&resolved) else {
                resized = false;
                break;
            };
            (resolved, resized) = next;
        }
        // No room for the next pass, or no pass left.
        if resized {
            self.skipped = true;
            log::warn!("{NOT_WRAPPED_AGAIN}");
        }
        Ok(Some(resolved))
    }

    pub(crate) fn refresh_layers(&mut self, before: &Document, doc: &mut Document) -> Result<()> {
        let changed = vectorcraft_doc::text::resolve_wrap_bounded(before, doc, &mut self.first)
            .ok_or_else(|| EngineError::Other("Text Wrap: layer refresh exceeds the wrap work limit".into()))?;
        self.skipped |= !lay_out_wrapped(doc, changed, &mut self.again, |_, t| refresh_bounds(t));
        Ok(())
    }

    /// Whether the refreshes after an edit of `before` to `doc` fit in one budget. They can write the
    /// art of a symbol being edited back, and reflow its layer, a second time.
    pub(crate) fn fits(before: &Document, doc: &Document) -> bool {
        let (mut budget, mut doc) = (Self::new(), doc.clone());
        let editing = doc.symbol_edit.is_some();
        (!editing || super::symboledit::sync(before, &mut doc, &mut budget).is_ok())
            && vectorcraft_doc::text::resolve_wrap_bounded(before, &mut doc, &mut budget.first).is_some()
            && (!editing || budget.first >= MAX_WRAP_WORK / 2)
    }

    fn charge(&mut self, units: usize, message: &str) -> Result<()> {
        self.first = self.first.checked_sub(units).ok_or_else(|| EngineError::Other(message.into()))?;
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
    let mut work = MAX_WRAP_WORK;
    let settled = lay_out_wrapped(doc, changed, &mut work, |_, t| super::typecmd::refresh_bounds_for_first_frame(t));
    if let Some(before) = before {
        super::fileio::reflow_threads_keeping_file_fonts(&before, doc);
    }
    (!settled).then_some(NOT_WRAPPED_AGAIN)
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
    let mut work = MAX_WRAP_WORK;
    lay_out_wrapped(doc, changed, &mut work, |_, t| refresh_bounds(t));
}

/// Lay out with `lay_out` the type `changed`, whose wrap shapes [`vectorcraft_doc::text::resolve_wrap`]
/// just set. That can fit the frame of type in a wrap group, and the group's outline has that frame,
/// so the type below the group is wrapped and laid out again, until no such frame changes. Each pass
/// settles at least one wrap group, so there are no more passes than wrap groups: in a damaged file
/// where two objects have one id, a frame can change in every pass. Wrapping again is charged to
/// `work`. When a pass does not fit in what is left, or a frame still changes in the last one, the type
/// keeps the shapes it has and the result is false.
pub(super) fn lay_out_wrapped(
    doc: &mut Document,
    mut changed: Vec<NodeId>,
    work: &mut usize,
    mut lay_out: impl FnMut(NodeId, &mut TextObject),
) -> bool {
    let mut passes: Option<usize> = None;
    loop {
        let in_wrap_group = |id: &NodeId| doc.ancestry(*id).is_some_and(|around| around.into_iter().any(|n| doc.node(n).is_some_and(is_wrap_group)));
        let grouped: HashSet<NodeId> = changed.iter().copied().filter(in_wrap_group).collect();
        let before = (!grouped.is_empty()).then(|| doc.clone());
        let mut resized = false;
        for id in changed {
            if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
                resized |= refresh_frame(t, |t| lay_out(id, t)) && grouped.contains(&id);
            }
        }
        let Some(before) = before.filter(|_| resized) else { return true };
        let left = passes.unwrap_or_else(|| doc.layers.iter().map(|layer| wrap_groups(layer)).sum());
        passes = left.checked_sub(1);
        let Some(next) = passes.and_then(|_| vectorcraft_doc::text::resolve_wrap_bounded(&before, doc, work)) else {
            log::warn!("{NOT_WRAPPED_AGAIN}");
            return false;
        };
        changed = next;
    }
}

/// Lay out `t` with `lay_out`. True when that gave its frame another size.
fn refresh_frame(t: &mut TextObject, lay_out: impl FnOnce(&mut TextObject)) -> bool {
    let frame = t.bounds();
    lay_out(t);
    t.bounds() != frame
}

fn is_wrap_group(n: &Node) -> bool {
    n.extras().wrap.is_some() && matches!(n.kind, NodeKind::Group { .. })
}

/// How many groups with wrap options `n` is and holds.
fn wrap_groups(n: &Node) -> usize {
    usize::from(is_wrap_group(n)) + n.children().into_iter().flatten().map(|c| wrap_groups(c)).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::NodeKind;

    use crate::{NodeId, Session};

    include!("../tests/support/cmd/textwrap/tests.rs");

    fn budget_with(first: usize, again: usize) -> super::WrapRefreshBudget {
        super::WrapRefreshBudget { first, again, skipped: false }
    }

    /// The baseline and the span of each line: an object as wide as the frame moves lines down and
    /// leaves their spans as they are.
    fn placed_lines(s: &Session, id: u64) -> Vec<(f64, (f64, f64))> {
        let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(NodeId(id)).map(|n| n.kind.clone()) else { panic!() };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.iter().map(|l| (l.baseline, l.avail)).collect()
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
        let mut too_little = budget_with(8, 0);
        let unchanged = staged.clone();
        assert!(too_little.refresh_layers(&before, &mut staged).is_err());
        assert_eq!(staged.node(text), unchanged.node(text));
        let mut budget = budget_with(9, 0);
        assert!(vectorcraft_doc::text::changed_wrap_copy_units(&before, &staged) > budget.first);
        budget.refresh_layers(&before, &mut staged).unwrap();
        assert_eq!(budget.first, 0);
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
        let mut budget = budget_with(9 + 2 * (4 + 1 + 1), 0);
        assert!(vectorcraft_doc::text::changed_wrap_copy_units(&before, &staged) > budget.first);
        let NodeKind::Text(frame) = &staged.node(other).unwrap().kind else { panic!("expected area type") };
        assert!(frame.wrap.is_empty());
        budget.refresh_layers(&before, &mut staged).unwrap();
        assert_eq!(staged.node(text), expected.node(text));
        assert_eq!(staged.node(other), expected.node(other));
        let NodeKind::Text(frame) = &staged.node(other).unwrap().kind else { panic!("expected area type") };
        assert_eq!(frame.wrap.len(), 1);
        assert_eq!(budget.first, 0);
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

    /// Area type below a group with a text wrap. The group holds Auto Size type and, above it, a
    /// rectangle with a text wrap that stands clear of it.
    fn auto_size_type_in_a_wrap_group(s: &mut Session) {
        run(s, "file.new", json!({"width": 600, "height": 600}));
        area_type(s);
        let words = json!({"x": 100, "y": 50, "text": "word ".repeat(30), "size": 12, "area": {"width": 100, "height": 100}});
        let auto = run(s, "text.create", words)["id"].as_u64().unwrap();
        run(s, "select.set", json!({"ids": [auto]}));
        run(s, "text.areaOptions", json!({"fit": "autoHeight"}));
        let rectangle = run(s, "shape.rectangle", json!({"x": 500, "y": 0, "width": 50, "height": 500}))["id"].as_u64().unwrap();
        run(s, "object.textWrap.make", json!({"ids": [rectangle]}));
        run(s, "select.set", json!({"ids": [auto, rectangle]}));
        let group = run(s, "object.group", json!({}))["id"].as_u64().unwrap();
        run(s, "object.textWrap.make", json!({"ids": [group]}));
    }

    /// `doc` with the rectangle of [`auto_size_type_in_a_wrap_group`] moved over the Auto Size type,
    /// and no type wrapped again.
    fn rectangle_moved_over_the_type(doc: &vectorcraft_doc::Document) -> vectorcraft_doc::Document {
        let mut rectangles = vec![];
        for layer in &doc.layers {
            layer.walk(&mut |n| {
                if n.extras().wrap.is_some() && !matches!(n.kind, NodeKind::Group { .. }) {
                    rectangles.push(n.id);
                }
            });
        }
        let [rectangle] = rectangles.as_slice() else { panic!("one rectangle, got {rectangles:?}") };
        let mut moved = doc.clone();
        moved.node_mut(*rectangle).unwrap().transform(craft_geom::Affine::translate((-400.0, 0.0)), false);
        moved
    }

    /// The passes that wrap the type in stored art again share one allowance across all the art of an
    /// edit. Art they no longer fit for keeps the shapes of its first pass, and the edit is not refused.
    #[test]
    fn wrapping_stored_art_again_takes_from_one_allowance() {
        let mut s = Session::new();
        auto_size_type_in_a_wrap_group(&mut s);
        let moved = rectangle_moved_over_the_type(&s.doc().unwrap().doc);
        let art = std::sync::Arc::new(vectorcraft_doc::Node::group(NodeId(0), moved.layers[0].children().unwrap().clone()));
        let first = vectorcraft_doc::text::symbol_wrap_copy_units(&art, true);
        let mut budget = super::WrapRefreshBudget::new();
        let settled = budget.resolve(&art, true).unwrap().unwrap();
        let again = super::MAX_WRAP_WORK - budget.again;
        assert_eq!(budget.first, super::MAX_WRAP_WORK - first);
        assert_eq!(budget.warning(), None);
        assert!(again > 0);
        assert!(budget.resolve(&settled, true).unwrap().is_none());

        // Room for the first pass of four roots and for wrapping two of them again.
        let mut budget = budget_with(4 * first, 2 * again);
        let roots: Vec<_> = (0..4).map(|_| budget.resolve(&art, true).unwrap().unwrap()).collect();
        assert_eq!((budget.first, budget.again), (0, 0));
        assert_eq!(budget.warning(), Some(super::NOT_WRAPPED_AGAIN));
        let unsettled: Vec<bool> = roots.iter().map(|root| super::WrapRefreshBudget::new().resolve(root, true).unwrap().is_some()).collect();
        assert_eq!(unsettled, [false, false, true, true]);
    }

    /// Auto Size type outside every wrap group can grow without another pass. The wrap options of the
    /// group whose members are the stack do not count.
    #[test]
    fn stored_auto_size_type_beside_a_wrap_group_uses_only_the_first_allowance() {
        use std::sync::Arc;

        let mut s = Session::new();
        auto_size_type_in_a_wrap_group(&mut s);
        let moved = rectangle_moved_over_the_type(&s.doc().unwrap().doc);
        let mut roots = moved.layers[0].children().unwrap().clone();
        let group_at = roots.iter().position(|n| super::is_wrap_group(n)).unwrap();
        let auto = Arc::make_mut(&mut roots[group_at]).children_mut().unwrap().remove(0);
        let height = |node: &vectorcraft_doc::Node| {
            let NodeKind::Text(t) = &node.kind else { panic!("expected Auto Size type") };
            t.bounds().unwrap().height()
        };
        let before = height(&auto);
        roots.insert(group_at, auto);
        let mut art = vectorcraft_doc::Node::group(NodeId(0), roots);
        art.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        let art = Arc::new(art);
        let mut budget = super::WrapRefreshBudget::new();
        let resolved = budget.resolve(&art, true).unwrap().unwrap();
        assert!(height(&resolved.children().unwrap()[group_at]) > before);
        assert_eq!(budget.again, super::MAX_WRAP_WORK);
    }

    /// The passes that wrap the type of a layer again take from the same allowance. Without room for
    /// them the type below the group keeps the shapes of the first pass, and the edit is not refused.
    #[test]
    fn wrapping_a_layer_again_takes_from_the_allowance_for_it() {
        let mut s = Session::new();
        auto_size_type_in_a_wrap_group(&mut s);
        let before = s.doc().unwrap().doc.clone();
        let moved = rectangle_moved_over_the_type(&before);
        let first = vectorcraft_doc::text::changed_wrap_copy_units(&before, &moved);
        // The type objects that wrap differently when the finished document is resolved again.
        let unsettled = |doc: &vectorcraft_doc::Document| vectorcraft_doc::text::resolve_wrap(None, &mut doc.clone()).len();
        let mut doc = moved.clone();
        let mut budget = budget_with(first, super::MAX_WRAP_WORK);
        budget.refresh_layers(&before, &mut doc).unwrap();
        assert_eq!((budget.first, unsettled(&doc)), (0, 0));
        let again = super::MAX_WRAP_WORK - budget.again;
        assert!(again > 0);

        for (room, left) in [(again, 0), (again - 1, 1)] {
            let mut doc = moved.clone();
            let mut budget = budget_with(first, room);
            budget.refresh_layers(&before, &mut doc).unwrap();
            assert_eq!(unsettled(&doc), left, "room for {room} of {again}");
            assert_eq!(budget.warning(), (left != 0).then_some(super::NOT_WRAPPED_AGAIN));
        }
    }

    /// The type wrapped again reports whether there was room for it.
    #[test]
    fn laying_out_wrapped_type_reports_that_it_was_not_wrapped_again() {
        let mut s = Session::new();
        auto_size_type_in_a_wrap_group(&mut s);
        let before = s.doc().unwrap().doc.clone();
        for (room, settled) in [(super::MAX_WRAP_WORK, true), (0, false)] {
            let mut doc = rectangle_moved_over_the_type(&before);
            let changed = vectorcraft_doc::text::resolve_wrap(None, &mut doc);
            assert_eq!(changed.len(), 2);
            let mut work = room;
            assert_eq!(super::lay_out_wrapped(&mut doc, changed, &mut work, |_, t| super::refresh_bounds(t)), settled);
        }
    }

    /// In a damaged file with two type objects of one id in a wrap group, each pass gives the first the
    /// shapes of the other in turn. The passes stop, and the type below may not follow the last frame.
    #[test]
    fn type_that_changes_in_every_pass_is_reported_as_not_wrapped_again() {
        use std::sync::Arc;

        let mut s = Session::new();
        auto_size_type_in_a_wrap_group(&mut s);
        let mut damaged = rectangle_moved_over_the_type(&s.doc().unwrap().doc);
        let roots = damaged.layers[0].children().unwrap();
        let group = roots.iter().find(|n| super::is_wrap_group(n)).unwrap().id;
        let members = damaged.children_mut(Some(group)).unwrap();
        // The copy stands clear of the rectangle, so its shapes give the type its first frame.
        let mut copy = (*members[0]).clone();
        assert!(matches!(copy.kind, NodeKind::Text(_)));
        copy.transform(craft_geom::Affine::translate((1000.0, 0.0)), false);
        members.insert(1, Arc::new(copy));

        let art = Arc::new(vectorcraft_doc::Node::group(NodeId(0), damaged.layers[0].children().unwrap().clone()));
        let mut budget = super::WrapRefreshBudget::new();
        assert!(budget.resolve(&art, true).unwrap().is_some());
        assert_eq!(budget.warning(), Some(super::NOT_WRAPPED_AGAIN));

        let changed = vectorcraft_doc::text::resolve_wrap(None, &mut damaged);
        let mut work = super::MAX_WRAP_WORK;
        assert!(!super::lay_out_wrapped(&mut damaged, changed, &mut work, |_, t| super::refresh_bounds(t)));
        assert!(work > 0, "the passes ran out, not the work");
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
}
