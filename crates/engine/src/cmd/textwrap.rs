//! Object → Text Wrap: area type flows around wrap objects stacked above it in the same layer.
//!
//! A wrap object carries [`TextWrap`] options (`Node::wrap`). After every edit [`refresh`]
//! resolves, for each area text object, the outlines of the wrap objects above it into
//! `TextObject::wrap` (text space); the layout engine subtracts them from each line's span.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{ChangedMasks, Document, IdMap, Node, NodeId, NodeKind, TextObject, TextWrap};
use vectorcraft_tools::builder::{is_live_paint, sources};

use super::edit::{outermost, selected_roots};
use super::typecmd::{refresh_bounds, refresh_bounds_for_first_frame};
use super::{CommandSpec, EngineError, Result, Session, bad, checked_ids_or_selection, cmd, has_selection, number_or, switch_or};
use crate::session::each_text_with;

pub const NOT_WRAPPED_AGAIN: &str =
    "Text Wrap: some type may not follow the new size of the type in the groups above it because wrapping it again would take too much work.";

/// Share the copy budget for stored-art writeback and automatic layer reflow
/// across all roots and passes of one edit. An edit that needs more is refused.
/// Follow-up passes use a separate allowance. If a pass exceeds it, the edit is kept with a warning.
pub(crate) struct WrapRefreshBudget {
    first: usize,
    again: usize,
    skipped: bool,
    /// Type in stored art kept its shapes ([`Self::keep_shapes`]).
    kept: bool,
    pass: Pass,
}

/// What stored art is resolved after.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// An edit.
    Edit,
    /// Type was only measured, in the fonts there are. Area type with another number of shapes than the
    /// wrap objects above it there give, or shapes with other options, keeps them: they were made
    /// elsewhere, as in a symbol made of type and a wrap object of two layers. So does all type in art
    /// that wraps around paths only, with no graph among them. Type with new shapes is laid out for the
    /// first frame.
    Measured,
}

impl WrapRefreshBudget {
    pub(crate) fn new() -> Self {
        Self { first: edit_limit(), again: MAX_WRAP_WORK, skipped: false, kept: false, pass: Pass::Edit }
    }

    /// The budget of one refresh after measuring type.
    pub(crate) fn after_measurement() -> Self {
        Self { first: MAX_WRAP_WORK, pass: Pass::Measured, ..Self::new() }
    }

    /// A budget with nothing left.
    #[cfg(test)]
    pub(crate) fn spent() -> Self {
        Self { first: 0, again: 0, ..Self::new() }
    }

    /// The warning for a follow-up pass that did not fit.
    pub(crate) fn warning(&self) -> Option<&'static str> {
        self.skipped.then_some(NOT_WRAPPED_AGAIN)
    }

    /// The warning for type in stored art that kept its shapes ([`Self::keep_shapes`]), and [`Self::warning`].
    pub(super) fn stored_warnings(&self) -> [Option<&'static str>; 2] {
        [self.kept.then_some(KEPT_SHAPES), self.warning()]
    }

    /// The work left for the first pass of the next refresh.
    pub(super) fn left(&self) -> usize {
        self.first
    }

    /// Record that type in stored art keeps the shapes it has, as wrapping it again takes more work than is
    /// [`Self::left`].
    pub(super) fn keep_shapes(&mut self) {
        self.kept = true;
    }

    pub(crate) fn resolve(&mut self, art: &Arc<Node>, group: bool) -> Result<Option<Arc<Node>>> {
        if self.pass == Pass::Measured && !wraps_around_measured(art) {
            return Ok(None);
        }
        let units = vectorcraft_doc::text::symbol_wrap_copy_units(art, group);
        self.charge(units, "Text Wrap: stored artwork exceeds the wrap work limit")?;
        let pass = self.pass;
        let resolve = |art: &Arc<Node>| pass.resolve(art, group);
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
        Self::fits_within(before, doc, fit_limit())
    }

    /// [`Self::fits`] with room for `limit` work.
    pub(super) fn fits_within(before: &Document, doc: &Document, limit: usize) -> bool {
        let (mut budget, mut doc) = (Self { first: limit, ..Self::new() }, doc.clone());
        let editing = doc.symbol_edit.is_some();
        (!editing || super::symboledit::sync(before, &mut doc, &mut budget).is_ok())
            && vectorcraft_doc::text::resolve_wrap_bounded(before, &mut doc, &mut budget.first).is_some()
            && (!editing || budget.first >= limit / 2)
    }

    fn charge(&mut self, units: usize, message: &str) -> Result<()> {
        self.first = self.first.checked_sub(units).ok_or_else(|| EngineError::Other(message.into()))?;
        Ok(())
    }
}

impl Pass {
    /// `art` with its Text Wrap resolved, and whether that gave type inside a group with wrap options a
    /// frame of another size. `None` when no type wraps differently.
    fn resolve(self, art: &Arc<Node>, group: bool) -> Option<(Arc<Node>, bool)> {
        let lay_out = match self {
            Self::Edit => refresh_bounds,
            Self::Measured => refresh_bounds_for_first_frame,
        };
        let mut resized = false;
        let resolved = vectorcraft_doc::text::resolve_symbol_wrap_with_context(art, group, |t, grouped| {
            resized |= refresh_frame(t, lay_out) && grouped;
        })?;
        if self == Self::Edit {
            return Some((resolved, resized));
        }
        let resolved = keep_shapes_made_elsewhere(art, resolved);
        // Type that keeps its shapes keeps its frame.
        resized &= !Arc::ptr_eq(art, &resolved);
        Some((resolved, resized))
    }
}

/// The work that [`WrapRefreshBudget::fits`] has room for.
#[cfg(not(test))]
pub(super) fn fit_limit() -> usize {
    MAX_WRAP_WORK
}

/// The work that the refreshes after an edit have room for ([`WrapRefreshBudget::new`]).
#[cfg(not(test))]
fn edit_limit() -> usize {
    MAX_WRAP_WORK
}

#[cfg(test)]
thread_local! {
    /// [`MAX_WRAP_WORK`], lowered by tests on their own thread ([`FitLimit`]).
    static FIT_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_WRAP_WORK) };
    /// The same for the refreshes after an edit ([`FitLimit::for_edits`]).
    static EDIT_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_WRAP_WORK) };
}

#[cfg(test)]
pub(super) fn fit_limit() -> usize {
    FIT_LIMIT.with(|c| c.get())
}

#[cfg(test)]
fn edit_limit() -> usize {
    EDIT_LIMIT.with(|c| c.get())
}

/// Lowers the work that [`WrapRefreshBudget::fits`] has room for on this thread until it is dropped.
#[cfg(test)]
pub(super) struct FitLimit(());

#[cfg(test)]
impl FitLimit {
    pub(super) fn set(units: usize) -> Self {
        FIT_LIMIT.with(|c| c.set(units));
        Self(())
    }

    /// [`Self::set`], and an edit whose refreshes need more is refused.
    pub(super) fn for_edits(units: usize) -> Self {
        EDIT_LIMIT.with(|c| c.set(units));
        Self::set(units)
    }
}

#[cfg(test)]
impl Drop for FitLimit {
    fn drop(&mut self) {
        FIT_LIMIT.with(|c| c.set(MAX_WRAP_WORK));
        EDIT_LIMIT.with(|c| c.set(MAX_WRAP_WORK));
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
        cmd!("object.textWrap.release", "Release", ["Object", "Text Wrap"], None, "{ids?} → {ids}", has_selected_wrap, release),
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
pub(crate) fn stands_in_for_children(n: &Node) -> bool {
    matches!(
        n.kind,
        NodeKind::Compound { .. } | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. }
    )
}

/// The text wrap options that shown object `id`, without any of its own, takes along when it goes
/// from container `from` to container `to` (`None`: into no container of the document), before or
/// after the move: those of the innermost live object or compound path it leaves that has some,
/// looking out from `from` as far as the first plain group, layer or hidden object. The boundary of a
/// Repeater takes none, and neither does a guide that leaves artwork ([`Node::gives_text_wrap_to`]).
pub(crate) fn wrap_to_take_along(d: &Document, id: NodeId, from: NodeId, to: Option<NodeId>) -> Option<TextWrap> {
    wrap_to_take_along_among(d, id, from, to, &mut HashMap::new())
}

/// [`wrap_to_take_along`] for one of several objects that leave together. `outlines` keeps the size of
/// the outline of each object they leave, so that it is measured once.
pub(crate) fn wrap_to_take_along_among(
    d: &Document,
    id: NodeId,
    from: NodeId,
    to: Option<NodeId>,
    outlines: &mut HashMap<NodeId, usize>,
) -> Option<TextWrap> {
    use vectorcraft_doc::text::{MAX_TAKEN_WRAP, wrap_outline_units};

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
    // An object is no larger than the compound path it was in, so it is not measured.
    if matches!(holder.kind, NodeKind::Compound { .. }) {
        return holder.extras().wrap;
    }
    let units = wrap_outline_units(d.node(id)?);
    let fits = units <= MAX_TAKEN_WRAP || units <= *outlines.entry(holder.id).or_insert_with(|| wrap_outline_units(holder));
    holder.extras().wrap.filter(|_| fits)
}

/// The text wrap options that whole object `art` takes along from `holder` ([`wrap_holder_left`]). None
/// when its outline is too large for them. Pieces of an object are measured together instead
/// ([`Node::text_wrap_to_give`]): each has its own ends, so they can be larger than the object.
pub(crate) fn wrap_from_holder(holder: &Node, art: &Node) -> Option<TextWrap> {
    // An object is no larger than the compound path it was in.
    let part = matches!(holder.kind, NodeKind::Compound { .. });
    if part { holder.extras().wrap } else { holder.text_wrap_to_give([art]) }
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
                // The paths of a Live Paint group are artwork beside a guide drawn in it, also while its faces
                // and edges are hidden.
                let paints_art = || is_live_paint(holder) && sources(holder).is_some_and(|s| !s.holds_only_guides());
                let takes = |n: &&Node| holder.gives_text_wrap_to(n) && !(n.holds_only_guides() && paints_art());
                return d.node(id).filter(takes).map(|_| holder);
            }
            // Type does not wrap around what a hidden object holds, so the options of an object around
            // that one do not apply to it.
            if !holder.visible {
                return None;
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

/// Whether an object in container `from` leaves a live object or compound path when it goes to
/// container `to` (`None`: into no container of the document), before or after the move. The type of
/// the layer can then wrap around what these hid from it: the outline of the object and the options
/// on it and in it.
pub(crate) fn leaves_live_object(d: &Document, from: NodeId, to: Option<NodeId>) -> bool {
    let stays_in = to.and_then(|to| d.ancestry(to)).unwrap_or_default();
    let hides = |n: &Node| stands_in_for_children(n) || is_live_paint(n) || n.extras().shaper.is_some();
    d.ancestry(from).unwrap_or_default().iter().any(|at| !stays_in.contains(at) && d.node(*at).is_some_and(hides))
}

/// [`leaves_live_object`] for objects of `d` that leave together for container `to`. Each container they are
/// in is read once.
pub(crate) struct Leaving<'a> {
    d: &'a Document,
    to: Option<NodeId>,
    known: IdMap<bool>,
}

impl<'a> Leaving<'a> {
    /// For objects of `d` that go to container `to` (`None`: into no container of the document), before the move.
    pub(crate) fn new(d: &'a Document, to: Option<NodeId>) -> Self {
        Self { d, to, known: IdMap::default() }
    }
    /// The container of object `id`, and whether the object leaves a live object or compound path with it.
    /// `None` for a top-level layer.
    pub(crate) fn from(&mut self, id: NodeId) -> Option<(NodeId, bool)> {
        let from = self.d.parent_of(id)?;
        let live = *self.known.entry(from).or_insert_with(|| {
            #[cfg(test)]
            CONTAINERS_LEFT.with(|c| c.set(c.get() + 1));
            leaves_live_object(self.d, from, self.to)
        });
        Some((from, live))
    }
    /// The container of object `id` when the object leaves a live object or compound path with it. An object
    /// for which this is `None` takes no text wrap options along ([`wrap_to_take_along`]).
    pub(crate) fn live_from(&mut self, id: NodeId) -> Option<NodeId> {
        self.from(id).and_then(|(from, live)| live.then_some(from))
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many containers [`Leaving`] read on this thread.
    pub(crate) static CONTAINERS_LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
/// ([`taken_to`]). Returns whether the outline limit drops the options.
#[must_use = "a command warns when the outline limit drops the options"]
pub(crate) fn share_wrap(d: &Document, made: &mut Node, ids: &[NodeId]) -> bool {
    let to = ids.last().and_then(|id| d.parent_of(*id));
    let taken: Vec<Cow<'_, Node>> = ids.iter().filter_map(|id| taken_to(d, *id, to)).collect();
    let sources: Vec<&Node> = taken.iter().map(Cow::as_ref).collect();
    made.take_shared_text_wrap(&sources)
}

/// [`Document::wrap`], with the text wrap options that each object of `ids` takes along to the new
/// object from a live object or compound path it leaves ([`wrap_to_take_along`]).
pub(crate) fn wrap_objects(
    d: &mut Document,
    ids: &[NodeId],
    make: impl FnOnce(Vec<Arc<Node>>) -> Node,
) -> std::result::Result<NodeId, vectorcraft_doc::DocError> {
    let to = ids.last().and_then(|id| d.parent_of(*id));
    let mut leaving = Leaving::new(d, to);
    let mut outlines = HashMap::new();
    let wraps: Vec<_> = ids.iter().map(|id| wrap_to_take_along_among(d, *id, leaving.live_from(*id)?, to, &mut outlines)).collect();
    d.wrap(ids, |nodes| {
        let taken = nodes.into_iter().zip(wraps).map(|(n, wrap)| if wrap.is_some() { Node::with_text_wrap(&n, wrap) } else { n });
        make(taken.collect())
    })
}

/// Take the text wrap options off the shown objects that live object or compound path `n` is made
/// of, and those drawn in a Live Paint group, so they do not come back when it is released. The live
/// objects among them lose the options they hold in the same way, with or without some of their own.
/// The faces and edges of a Live Paint group keep theirs.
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
        } else if Some(c.id) != boundary && !(live_paint && super::buildcmds::is_face_or_edge(c)) {
            clear(c);
        }
    }
}

/// Set the text wrap options of `n`. The hidden image of an Image Trace object loses the ones it
/// holds, and with none to set so do the objects of a live object or compound path
/// ([`clear_held_wrap`]), so they do not come back after these.
pub(super) fn set_wrap(n: &mut Node, wrap: Option<TextWrap>) {
    if wrap.is_none() {
        clear_held_wrap(n);
    }
    if image_holds_wrap(n) {
        if let Some(image) = n.children_mut().and_then(|c| c.first_mut()) {
            Arc::make_mut(image).extras_mut().wrap = None;
        }
        n.set_trace_wrap_left(false);
    }
    n.extras_mut().wrap = wrap;
}

/// Clear the Image Trace record when Make, Release, or Options changes its hidden image's wrap options.
fn clear_source_wrap_record(d: &mut Document, id: NodeId) {
    let traced = |g: &Node| g.extras().trace.is_some() && g.children().and_then(|c| c.first()).is_some_and(|image| image.id == id);
    if let Some(tracing) = d.parent_of(id)
        && d.node(tracing).is_some_and(traced)
        && let Some(tracing) = d.node_mut(tracing)
    {
        tracing.set_trace_wrap_left(false);
    }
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
                let n = d.node_mut(*id).ok_or(EngineError::NoNode(*id))?;
                let replaced = n.extras().wrap != Some(w);
                set_wrap(n, Some(w));
                if replaced {
                    clear_source_wrap_record(d, *id);
                }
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

/// Whether `n` is a wrap object, which Release takes the wrap off.
fn is_wrap_object(n: &Node) -> bool {
    n.extras().wrap.is_some() || image_holds_wrap(n)
}

/// Why Release is off, or refused, for objects that wrap no text.
const NO_WRAP_OBJECT: &str = "Text Wrap: select a wrap object";

/// Release is enabled for a selection with a wrap object in it, a compound path standing for its
/// selected parts as it does for the command.
fn has_selected_wrap(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let roots = selected_roots(s).map_err(|e| e.to_string())?;
    let found = roots.iter().any(|id| st.doc.node(*id).is_some_and(is_wrap_object));
    if found { Ok(()) } else { Err(NO_WRAP_OBJECT.into()) }
}

/// Release checks the outermost objects. A missing ID passes so the command can report it.
pub(crate) fn can_release(s: &Session, ids: &[NodeId]) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    let targets = outermost(&st.doc, ids.to_vec());
    if targets.iter().any(|id| st.doc.node(*id).is_none_or(is_wrap_object)) { Ok(()) } else { Err(NO_WRAP_OBJECT.into()) }
}

fn release(s: &mut Session, p: &Value) -> Result<Value> {
    let ids: Vec<NodeId> = {
        let d = &s.doc()?.doc;
        checked_ids_or_selection(s, p, "object.textWrap.release")?.into_iter().filter(|i| d.node(*i).is_some_and(is_wrap_object)).collect()
    };
    if ids.is_empty() {
        return Err(EngineError::Other(NO_WRAP_OBJECT.into()));
    }
    s.edit("Release Text Wrap", |d, _| {
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                set_wrap(n, None);
            }
            clear_source_wrap_record(d, *id);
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
                let replaced = n.extras().wrap != Some(w);
                set_wrap(n, Some(w));
                if replaced {
                    clear_source_wrap_record(d, *id);
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({ "offset": w.offset, "invert": w.invert }))
}

/// Limit the anchors, subpaths and shapes copied into area type from a file's wrap objects, with the
/// work of finding where the members of clipping paths overlap.
pub(super) const MAX_WRAP_WORK: usize = vectorcraft_doc::text::MAX_WRAP_WORK;

/// Whether a wrap object in `art` holds more than paths, or a graph: fonts don't change the outlines of
/// paths, so art that wraps around nothing else keeps its shapes when type is measured. A graph can be
/// drawn again with another design.
fn wraps_around_measured(art: &Node) -> bool {
    let mut found = false;
    art.walk(&mut |object| {
        if object.extras().wrap.is_some() {
            object.walk(&mut |n| {
                let paths = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. });
                found |= !paths || n.extras().graph.is_some();
            });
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
pub const KEPT_SHAPES: &str = "Text Wrap kept its saved shapes because rebuilding them would copy too many outlines.";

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
    let mut budget = WrapRefreshBudget { first: most, ..WrapRefreshBudget::after_measurement() };
    let mut resolved: Option<Document> = None;
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let wrapped = super::repeater::refresh_stored_inline_wrap(resolved.as_ref().unwrap_or(before), doc, &mut budget);
        if matches!(wrapped, Ok((_, false))) {
            return budget.warning();
        }
        // A symbol whose type has new lines can have another size, which its inline graphics take.
        let snapshot = doc.clone();
        doc.resolve_inline_art_with(&mut refresh_bounds_for_first_frame);
        if wrapped.is_err() {
            return Some(KEPT_SHAPES);
        }
        resolved = Some(snapshot);
    }
    budget.warning()
}

/// Record the graph designs whose measured art changes during a wrap refresh.
pub(crate) fn track_rewrapped_designs<T>(
    doc: &mut Document,
    names: &mut std::collections::BTreeSet<String>,
    refresh: impl FnOnce(&mut Document) -> T,
) -> T {
    let measured: Vec<_> = doc.graph_designs.iter().map(|g| Arc::clone(&g.art)).collect();
    let result = refresh(doc);
    names.extend(doc.graph_designs.iter().zip(&measured).filter(|(g, art)| !Arc::ptr_eq(&g.art, art)).map(|(g, _)| g.name.clone()));
    result
}

/// Resolves Text Wrap in the art that one command adds to a document, within one [`MAX_WRAP_WORK`].
/// A call that exceeds the limit restores all its art, and later calls keep their shapes.
pub(crate) struct AddedWrap {
    /// The work left for the calls, and for art that the command adds outside the lists of the document.
    pub(crate) budget: WrapRefreshBudget,
    /// The work for wrapping the added art around inline graphics once [`Self::warning`] is set, which the
    /// refreshes at the end of an edit have a [`MAX_WRAP_WORK`] of their own for.
    pub(crate) inline: WrapRefreshBudget,
    /// Says that the call that exceeded the limit kept all its shapes.
    pub(crate) warning: Option<&'static str>,
}

impl AddedWrap {
    pub(crate) fn new() -> Self {
        Self { budget: WrapRefreshBudget::after_measurement(), inline: WrapRefreshBudget::after_measurement(), warning: None }
    }

    /// What the reply of the command says of the calls so far: [`Self::warning`], or that type kept wrap
    /// shapes that no longer fit ([`WrapRefreshBudget::stored_warnings`]).
    pub(crate) fn note(&self) -> Option<&'static str> {
        self.warning.or_else(|| self.budget.stored_warnings().into_iter().flatten().next())
    }

    /// Resolve Text Wrap in art added to `doc`'s symbols, graph designs or patterns, once its type is
    /// measured: a library or a file gives the shapes that its own fonts made. `added` calls its closure
    /// on that art in the document it is handed. Art that measuring would leave ([`Pass::Measured`])
    /// keeps its shapes. If this call exceeds the limit, restore all its art and set a warning so
    /// inline layout sees the same symbol sizes as before the call.
    pub(crate) fn resolve(&mut self, doc: &mut Document, added: impl Fn(&mut Document, &mut dyn FnMut(&mut Arc<Node>))) {
        self.resolve_with_inline(doc, added, true);
    }

    /// Resolve comparison art whose inline sizes are known without looking up symbol definitions.
    pub(crate) fn resolve_sized(&mut self, doc: &mut Document, added: impl Fn(&mut Document, &mut dyn FnMut(&mut Arc<Node>))) {
        self.resolve_with_inline(doc, added, false);
    }

    fn resolve_with_inline(&mut self, doc: &mut Document, added: impl Fn(&mut Document, &mut dyn FnMut(&mut Arc<Node>)), size_inline: bool) {
        let (mut wraps, mut inline) = (false, false);
        added(doc, &mut |art| {
            vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
                wraps |= n.extras().wrap.is_some();
                if let NodeKind::Text(t) = &n.kind {
                    inline |= t.runs.iter().any(|run| run.inline.is_some());
                }
            });
        });
        if !wraps || self.warning.is_some() {
            return;
        }
        let snapshot = doc.clone();
        let mut before = snapshot.clone();
        // Type that is another node than in `doc` counts as changed.
        let mut masks = ChangedMasks::default();
        added(&mut before, &mut |art| {
            each_text_with(art, &mut masks, &mut |_| true, &mut |_| {});
        });
        // Inline graphics take the sizes of symbols whose wrapping settled in the previous pass.
        // Every wrap pass spends from this import's budget.
        for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            if size_inline && inline {
                let sized = super::inline::symbols_sized(doc);
                let bounds = sized.inline_bounds();
                let mut masks = ChangedMasks::default();
                added(doc, &mut |art| {
                    bounds.resolve_tree_with(art, &mut refresh_bounds_for_first_frame, &mut masks);
                });
            }
            match super::repeater::refresh_stored_inline_wrap(&before, doc, &mut self.budget) {
                Ok((_, false)) => return,
                Ok(_) => before = doc.clone(),
                Err(_) => {
                    *doc = snapshot;
                    self.warning = Some(KEPT_SHAPES);
                    return;
                }
            }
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
    let mut work = MAX_WRAP_WORK;
    let settled = lay_out_wrapped(doc, changed, &mut work, |_, t| refresh_bounds_for_first_frame(t));
    if let Some(before) = before {
        super::fileio::reflow_threads_keeping_file_fonts(&before, doc);
    }
    (!settled).then_some(NOT_WRAPPED_AGAIN)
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

/// Whether all wrapped type of `doc` is known to have the shapes the wrap objects give it now. False also
/// when there is too much of it to tell, or some of it in stored art or opacity masks.
pub(crate) fn wrapped_now(doc: &Document) -> bool {
    !super::repeater::stored_art_has_wrap(doc) && (vectorcraft_doc::text::wrap_copy_units(doc) == 0 || wrapped_as_stored(doc))
}

/// Re-resolve the wrap shapes of every area text object (called after each edit). False when some type
/// keeps shapes that no longer fit ([`lay_out_wrapped`]).
pub(crate) fn refresh(before: &Document, doc: &mut Document) -> bool {
    let changed = vectorcraft_doc::text::resolve_wrap(Some(before), doc);
    let mut work = MAX_WRAP_WORK;
    lay_out_wrapped(doc, changed, &mut work, |_, t| refresh_bounds(t))
}

/// [`refresh`] after measuring the type of `before` again. The type on the layers keeps its shapes when
/// the layers that changed would take more than [`MAX_WRAP_WORK`]. The other layers are not wrapped
/// again, so they don't count.
pub(crate) fn refresh_layers_after_measurement(before: &Document, doc: &mut Document) -> Option<&'static str> {
    if vectorcraft_doc::text::changed_wrap_copy_units(before, doc) > MAX_WRAP_WORK {
        return Some(KEPT_SHAPES);
    }
    (!refresh(before, doc)).then_some(NOT_WRAPPED_AGAIN)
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
        super::WrapRefreshBudget { first, again, ..super::WrapRefreshBudget::new() }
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

    /// Group looks once at each container that its objects are in, for the text wrap options and the live objects
    /// they leave: twice at the layer here, and at nothing for each object.
    #[test]
    fn group_reads_each_container_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let ids: Vec<u64> = (0..20)
            .map(|i| s.execute("shape.rectangle", &json!({"x": 10 * i, "y": 50, "width": 8, "height": 80})).unwrap()["id"].as_u64().unwrap())
            .collect();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        super::CONTAINERS_LEFT.set(0);
        s.execute("object.group", &json!({})).unwrap();
        assert_eq!(super::CONTAINERS_LEFT.get(), 2);
    }

    /// The objects of one selection that leave a compound path take its text wrap options along, and those
    /// beside it take none.
    #[test]
    fn only_the_objects_that_leave_a_live_object_take_its_wrap() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let mut rectangle =
            |x: i32| s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": 30, "height": 80})).unwrap()["id"].as_u64().unwrap();
        let (beside, parts) = (rectangle(0), [rectangle(100), rectangle(150), rectangle(200)]);
        s.execute("select.set", &json!({"ids": parts})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        let st = s.doc().unwrap();
        let compound = st.selection.objects[0];
        s.execute("object.textWrap.make", &json!({"ids": [compound.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        let layer = d.layers[0].id;
        let members: Vec<NodeId> = d.children(Some(compound)).unwrap().iter().map(|n| n.id).collect();
        let mut leaving = super::Leaving::new(d, Some(layer));
        assert_eq!(leaving.live_from(NodeId(beside)), None);
        assert_eq!(members.iter().map(|id| leaving.live_from(*id)).collect::<Vec<_>>(), [Some(compound); 3]);
        assert!(super::wrap_to_take_along(d, members[0], compound, Some(layer)).is_some());
        let mut staying = super::Leaving::new(d, Some(compound));
        assert_eq!(staying.live_from(members[0]), None, "it stays in the compound path");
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

    /// A document with two symbols of area type below a wrap object, and the same document with a wider
    /// wrap shape in the type of each symbol than the 100 points its wrap object gives it.
    fn symbols_with_stale_wraps() -> (vectorcraft_doc::Document, vectorcraft_doc::Document) {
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
        (before, measured)
    }

    /// An opacity mask that objects of a symbol and a pattern share is wrapped once for all of them, for the
    /// work of one, and they go on sharing it.
    #[test]
    fn a_shared_opacity_mask_is_wrapped_once_for_its_objects() {
        use std::sync::Arc;
        use vectorcraft_doc::{Node, OpacityMask, PatternDef};

        let (_, mut doc) = symbols_with_stale_wraps();
        let mask = OpacityMask::new(Node::clone(&doc.symbols[0].art), true);
        let each = vectorcraft_doc::text::symbol_wrap_copy_units(&mask.art, true);
        let mut masked = || Arc::new(Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))));
        let (symbol, tile) = (masked(), vec![masked(), masked()]);
        doc.symbols[0].art = symbol;
        doc.patterns.push(PatternDef::new("Marks", tile));

        let budget = super::WrapRefreshBudget { first: 2 * each - 1, ..super::WrapRefreshBudget::after_measurement() };
        let mut wrap = super::AddedWrap { budget, ..super::AddedWrap::new() };
        let tile = doc.patterns.len() - 1;
        wrap.resolve(&mut doc, |doc, art| {
            art(&mut doc.symbols[0].art);
            doc.patterns[tile].art.iter_mut().for_each(art);
        });
        assert_eq!((wrap.warning, wrap.budget.first), (None, each - 1));
        let art = |n: &Arc<Node>| n.extras().mask.as_deref().unwrap().art.clone();
        let wrapped = art(&doc.symbols[0].art);
        assert_eq!([0, 1].map(|i| Arc::ptr_eq(&art(&doc.patterns[tile].art[i]), &wrapped)), [true; 2]);
        let NodeKind::Text(text) = &wrapped.children().unwrap()[0].kind else { panic!("expected area type") };
        assert_eq!(text.wrap[0].path.bounds().unwrap().width().round(), 100.0);
    }

    /// Text Wrap beside a Repeater that samples its backdrop, in an opacity mask that the objects of a pattern
    /// share, is resolved with the sample for the work of one mask.
    #[test]
    fn wrap_beside_a_sampled_repeater_in_a_shared_mask_is_charged_once() {
        use std::sync::Arc;
        use vectorcraft_doc::repeater::BackdropMode;
        use vectorcraft_doc::{Appearance, Node, OpacityMask, PatternDef, RepeatKind, RepeatSpec};

        let (_, before) = symbols_with_stale_wraps();
        let mut doc = before.clone();
        let mut square = || {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            Arc::new(Node::path(doc.alloc_id(), path, Appearance::default_art()))
        };
        let mut repeat = RepeatSpec::repeater(vec![square()], square());
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.backdrop.colorizer = BackdropMode::BackdropContent;
        let mut stack = doc.symbols[0].art.children().unwrap().clone();
        stack.push(Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(repeat))));
        let mask = OpacityMask::new(Node::group(doc.alloc_id(), stack), true);
        let each = vectorcraft_doc::text::symbol_wrap_copy_units(&mask.art, true);
        let mut masked = || Arc::new(Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))));
        let tile = vec![masked(), masked()];
        doc.patterns.push(PatternDef::new("Marks", tile));
        let mut doc = Arc::new(doc);

        let mut wrap = budget_with(2 * each - 1, super::MAX_WRAP_WORK);
        crate::cmd::repeater::refresh_backdrops(&before, &mut doc, &std::collections::HashSet::new(), &mut wrap, None).unwrap();
        assert_eq!(wrap.first, each - 1);
        let arts: Vec<_> = doc.pattern("Marks").unwrap().art.iter().map(|n| &n.extras().mask.as_deref().unwrap().art).cloned().collect();
        assert!(Arc::ptr_eq(&arts[0], &arts[1]));
        let [frame, _, repeater] = arts[0].children().unwrap().as_slice() else { panic!("expected three objects") };
        let NodeKind::Text(text) = &frame.kind else { panic!("expected area type") };
        assert_eq!(text.wrap[0].path.bounds().unwrap().width().round(), 100.0);
        let NodeKind::Repeat(repeat) = &repeater.kind else { panic!("expected a Repeater") };
        let RepeatKind::Repeater(grid) = &repeat.kind else { panic!("expected a Repeater") };
        assert!(grid.backdrop.sample.is_some());
    }

    /// The layers and stored art share the work: the symbol past the limit keeps its shapes, and is
    /// the one it was.
    #[test]
    fn measured_art_past_the_wrap_limit_keeps_its_shapes() {
        use std::sync::Arc;
        let (before, measured) = symbols_with_stale_wraps();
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
        let budget = super::WrapRefreshBudget { first: 2 * each - 1, ..super::WrapRefreshBudget::after_measurement() };
        let mut wrap = super::AddedWrap { budget, ..super::AddedWrap::new() };
        for (i, warning) in [None, Some(super::KEPT_SHAPES)].into_iter().enumerate() {
            wrap.resolve(&mut added, |doc, art| art(&mut doc.symbols[i].art));
            assert_eq!(wrap.warning, warning, "symbol {i}");
        }
        assert_eq!(shapes(&added), (100.0, 300.0));
        assert_eq!(wrap.budget.first, each - 1);

        let mut added = measured.clone();
        let budget = super::WrapRefreshBudget { first: 2 * each - 1, ..super::WrapRefreshBudget::after_measurement() };
        let mut wrap = super::AddedWrap { budget, ..super::AddedWrap::new() };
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
        budget.keep_shapes();
        assert_eq!(budget.stored_warnings(), [Some(super::KEPT_SHAPES), Some(super::NOT_WRAPPED_AGAIN)]);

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

    fn headline(s: &mut Session) -> u64 {
        run(s, "text.create", json!({"x": 140, "y": 200, "text": "HH", "size": 90}))["id"].as_u64().unwrap()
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
}
