use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use craft_geom::Affine;

use crate::cmd::globaledit::{MeshEffect, Propagation};
use crate::swatch_state::Delivery;

use super::{
    Arc, Document, DrawMode, EngineError, Interaction, LastTransform, NamedStep, NodeKind, Result, Selection, Session, TOO_DEEP, Value, cmd,
    deselect_hidden, doc_sane, objects_in_range,
};
use crate::doc_state::{DocState, EditStep, kept_from, objects_only};
use crate::interaction::TextPlace;
use vectorcraft_doc::hit::HeldKeys;
use vectorcraft_doc::{Node, NodeId};
use vectorcraft_tools::meshedit::EditPoints;

pub(crate) enum EditValidation<'a> {
    /// Check an outline replacement before Global Edit applies it and snaps the result.
    GlobalEditOutline { peer: &'a Node, replacement: &'a Node },
    BeforeCommit {
        before: &'a Document,
        doc: &'a Document,
        refresh_explicit: &'a dyn Fn(Arc<Document>, Selection) -> Result<Arc<Document>>,
        commit: &'a mut bool,
    },
}

/// The change an edit makes to the document, the selection and the Repeaters whose placed samples
/// belong to it, returning the unselected objects to check.
type EditClosure<'a> = Box<dyn FnOnce(&mut Document, &mut Selection, &mut HashSet<NodeId>) -> Result<BTreeSet<NodeId>> + 'a>;

/// Checks an edit at each [`EditValidation`] stage, and refuses it with an error.
type EditValidator<'a> = &'a dyn Fn(EditValidation<'_>) -> Result<()>;

/// One callback identifies the unselected objects to check, and the other validates the edit.
struct EditChecks<U, V> {
    unselected: U,
    validate: V,
    keep_peer_profiles: bool,
}

/// Restore each Global Edit peer's own stroke `profile`, `profile_start` and
/// `brush_uses_width_profile` from `before` when a geometry-dependent cut rewrote the selected path's profile.
fn restore_peer_profiles(before: &Document, doc: &mut Document, edited: &[NodeId]) {
    use vectorcraft_doc::AppearanceItem;
    for &id in edited {
        let (Some(orig), Some(node)) = (before.node(id), doc.node_mut(id)) else { continue };
        let strokes: Vec<(Option<vectorcraft_doc::WidthProfile>, f64, bool)> = orig
            .appearance
            .items
            .iter()
            .filter_map(|it| match it {
                AppearanceItem::Stroke(st) => Some((st.profile.clone(), st.profile_start, st.brush_uses_width_profile)),
                _ => None,
            })
            .collect();
        let mut s_idx = 0;
        for it in &mut node.appearance.items {
            if let AppearanceItem::Stroke(st) = it
                && let Some((profile, profile_start, brush_uses_width_profile)) = strokes.get(s_idx)
            {
                st.profile = profile.clone();
                st.profile_start = *profile_start;
                st.brush_uses_width_profile = *brush_uses_width_profile;
                s_idx += 1;
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`Session::preview`] ran on this thread.
    static PREVIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many resize trials ran the derived geometry passes on this thread.
    static SNAP_CANDIDATE_REFRESHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`Session::preview`] has run on this thread.
#[cfg(test)]
pub(crate) fn previews_run() -> usize {
    PREVIEWS.get()
}

fn refresh_inline_layout(
    doc: &mut Arc<Document>,
    before: &Document,
    last: Option<&cmd::inline::Resolved>,
    wrap: &mut cmd::textwrap::WrapRefreshBudget,
) -> Result<(Option<cmd::inline::Resolved>, bool)> {
    let mut resolved = None;
    let mut stored_changed = false;
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let previous = doc.clone();
        let Some(measured) = cmd::inline::refresh(resolved.as_ref().or(last), before, Arc::make_mut(doc)) else { break };
        // Keep the snapshot actually measured. Resolving stored wraps can in turn change the
        // bounds seen by another inline placement.
        resolved = Some((doc.clone(), measured));
        let (changed, layout_changed) = cmd::repeater::refresh_stored_inline_wrap(&previous, Arc::make_mut(doc), wrap)?;
        stored_changed |= changed;
        if !layout_changed {
            break;
        }
    }
    Ok((resolved, stored_changed))
}

/// Refresh sampled artwork before the inline and area-text layouts that depend on its bounds, and what depends on
/// the size of the symbols it is in ([`refresh_symbol_dependents`]). Returns whether art that followed those
/// symbols was snapped back to the pixel grid.
pub(super) fn refresh_repeater_dependents(
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    inline_resolved: &mut Option<cmd::inline::Resolved>,
    before: &Document,
    placed_backdrops: &HashSet<NodeId>,
    wrap: &mut cmd::textwrap::WrapRefreshBudget,
    inputs: Option<cmd::repeater::RenderInputs>,
) -> Result<bool> {
    let same_symbol_editor = doc.symbol_edit.as_ref().is_some_and(|edit| before.symbol_edit.as_ref().is_some_and(|old| old.layer == edit.layer));
    let mut snapped = false;
    let mut previous = None;
    // Refreshed symbol and mask art can change other boundaries' paint, and rerouting can change
    // their shape. Settle samples and layouts in the same edit, bounded by the draw-depth limit.
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let baseline = previous.as_deref().unwrap_or(before);
        // Sampling needs the earlier artwork to detect invalidation. Layout has already
        // caught up and only needs to follow changes made by this pass.
        let laid_out = match cmd::repeater::refresh_backdrops(baseline, doc, placed_backdrops, wrap, inputs)? {
            Some(doc) => doc,
            None if previous.is_some() => doc.clone(),
            None => break,
        };
        let before_inline = doc.clone();
        let editing = same_symbol_editor || doc.mask_edit.is_some();
        let (resolved, stored_inline_changed) = refresh_inline_layout(doc, baseline, inline_resolved.as_ref(), wrap)?;
        if resolved.is_some() {
            *inline_resolved = resolved;
        }
        // Changing sampled scale or rotation can change the geometry of a placed
        // symbol. Refresh its dimension and connector dependents before the one
        // layout pass below, so that pass also sees any changed connector paths.
        cmd::dimension::refresh(&laid_out, Arc::make_mut(doc))?;
        let rerouted = reroute_connectors_after_art(doc, selection)?;
        snapped |= rerouted.as_ref().is_some_and(|(_, snap)| *snap);
        let route_changed = rerouted.is_some();
        let current = Arc::make_mut(doc);
        cmd::maskedit::discard_invalid_editor(current);
        wrap.refresh_layers(&laid_out, current)?;
        if !current.text_threads.is_empty() {
            cmd::fileio::reflow_edited_threads(&laid_out, current);
        }
        let mask_changed = editing && cmd::maskedit::sync(current);
        let layout_doc = doc.clone();
        // Opening the editor can resample the placed copy. Only edits within that session write back.
        let symbol_changed = same_symbol_editor && cmd::symboledit::sync_text_layout(&before_inline, &laid_out, Arc::make_mut(doc), wrap)?;
        // The samples can change the size of a symbol.
        cmd::refresh_symbol_variants(&laid_out, doc, wrap)?;
        let dependents = refresh_symbol_dependents(&laid_out, Some(&layout_doc), doc, selection, inline_resolved, wrap)?;
        snapped |= dependents.snapped;
        // The next pass samples art painted with the tiles that show a changed symbol.
        let tile_changed = cmd::tile_fit::follow_edit(&laid_out, doc);
        if !mask_changed && !symbol_changed && !stored_inline_changed && !route_changed && !dependents.changed && !tile_changed {
            break;
        }
        previous = Some(before_inline);
    }
    Ok(snapped)
}

#[cfg(test)]
pub(crate) fn snap_candidate_refreshes() -> usize {
    SNAP_CANDIDATE_REFRESHES.get()
}

/// Rebuild derived geometry and put changed path attachments back at their stops.
fn refresh_rebuilt_art(before: &Document, doc: &mut Document) -> Result<(bool, bool)> {
    let shaper_changed = cmd::shaper::refresh(before, doc)?;
    // A dimension on a generated face measures the geometry from this edit.
    let dimension_changed = cmd::dimension::refresh(before, doc)?;
    if shaper_changed {
        cmd::refresh_clips(before, doc)?;
    }
    let rebuilt = cmd::mockup::refresh(before, doc)? || shaper_changed || dimension_changed;
    let snapped = if rebuilt {
        let placed = cmd::objects_on_path::refresh(before, doc);
        cmd::keep_aligned_in(doc, &placed)
    } else {
        false
    };
    Ok((rebuilt, snapped))
}

/// Refresh art attached to paths and ports after the initial pixel-alignment pass.
fn refresh_path_attachments(
    before: &Document,
    before_sel: &Selection,
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    bound_art: Option<&mut Vec<NodeId>>,
) -> bool {
    let current = Arc::make_mut(doc);
    let placed = cmd::objects_on_path::refresh(before, current);
    let mut snapped = cmd::keep_aligned_in(current, &placed);
    if let Some(before_route) = cmd::connector::refresh(doc, Some((before, before_sel)), selection, bound_art) {
        let current = Arc::make_mut(doc);
        let placed = cmd::objects_on_path::refresh(&before_route, current);
        snapped |= cmd::keep_aligned_in(current, &placed);
    }
    snapped
}

/// Hold the turned keys and refresh a resize trial's snapped and derived geometry. Returns false
/// if it missed all required Global Edit partners or the held art exceeds the canvas.
pub(crate) fn finish_snap_candidate(
    st: &DocState,
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    required_partners: Option<&HashSet<NodeId>>,
    held_keys: Option<&HeldKeys>,
) -> Result<bool> {
    let before = &st.doc;
    let before_sel = &st.selection;
    let current = Arc::make_mut(doc);
    let spread = st
        .global_edit
        .as_ref()
        .map(|ge| cmd::globaledit::propagate(before, current, ge, [&before_sel.objects, &selection.objects], MeshEffect::None, &|_, _| Ok(())))
        .transpose()?
        .unwrap_or_default();
    if required_partners.is_some_and(|partners| !spread.edited.iter().any(|id| partners.contains(id))) {
        return Ok(false);
    }
    let held_ids = held_keys.map(|keys| keys.hold(current)).unwrap_or_default();
    #[cfg(test)]
    SNAP_CANDIDATE_REFRESHES.set(SNAP_CANDIDATE_REFRESHES.get() + 1);
    cmd::refresh_clips(before, current)?;
    cmd::refresh_pixel_aligned(before, current);
    let mut bound_art = Vec::new();
    refresh_path_attachments(before, before_sel, doc, selection, Some(&mut bound_art));
    let bound_art = bound_art.into_iter().map(|id| (id, bound_node(doc, id))).collect::<Vec<_>>();
    let (rebuilt, _) = refresh_rebuilt_art(before, Arc::make_mut(doc))?;
    let mut wrap = cmd::textwrap::WrapRefreshBudget::new();
    if rebuilt && bound_art_changed(doc, &bound_art) {
        refresh_connectors_after_art(doc, selection, &mut wrap)?;
    }
    cmd::symboledit::sync(before, Arc::make_mut(doc), &mut wrap)?;
    Ok(objects_in_range(doc, &held_ids))
}

/// Reroute connectors after rebuilt art moved their ports. Returns the document as it was before
/// the first route and whether the art that followed the routes was snapped back to the pixel grid.
fn reroute_connectors_after_art(doc: &mut Arc<Document>, selection: &mut Selection) -> Result<Option<(Arc<Document>, bool)>> {
    let Some(mut before_route) = cmd::connector::refresh(doc, None, selection, None) else { return Ok(None) };
    let first_route = before_route.clone();
    let mut remaining = None;
    let mut snapped = false;
    loop {
        let current = Arc::make_mut(doc);
        let shaper_changed = cmd::shaper::refresh(&before_route, current)?;
        let placed = cmd::objects_on_path::refresh(&before_route, current);
        snapped |= cmd::keep_aligned_in(current, &placed);
        let dim_changed = cmd::dimension::refresh(&before_route, current)?;
        if !shaper_changed && !dim_changed && placed.is_empty() {
            break;
        }
        // Each round advances at least one link in an acyclic dependency chain. Explicit
        // cycles keep their endpoints in connector::refresh. This also guards against a
        // malformed dependency that the connector graph cannot recognize.
        let budget = remaining.get_or_insert_with(|| {
            let mut count = 0;
            current.walk(|node| {
                let extras = node.extras();
                count += usize::from(
                    extras.connector.is_some() || extras.shaper.is_some() || extras.dimension.is_some() || extras.objects_on_path.is_some(),
                );
            });
            count
        });
        let Some(previous) = cmd::connector::refresh(doc, None, selection, None) else { break };
        *budget = budget.checked_sub(1).ok_or_else(|| EngineError::Other("Connector dependencies did not settle".into()))?;
        before_route = previous;
    }
    Ok(Some((first_route, snapped)))
}

fn refresh_connectors_after_art(doc: &mut Arc<Document>, selection: &mut Selection, wrap: &mut cmd::textwrap::WrapRefreshBudget) -> Result<bool> {
    let Some((first_route, snapped)) = reroute_connectors_after_art(doc, selection)? else { return Ok(false) };
    let current = Arc::make_mut(doc);
    wrap.refresh_layers(&first_route, current)?;
    if !current.text_threads.is_empty() {
        cmd::fileio::reflow_edited_threads(&first_route, current);
    }
    Ok(snapped)
}

/// What [`refresh_symbol_dependents`] did.
#[derive(Default)]
struct SymbolDependents {
    /// Whether it changed stored art or the layers.
    changed: bool,
    /// Whether art was snapped back to the pixel grid.
    snapped: bool,
}

/// Settle what depends on the size of the symbols that changed since `before`. Refresh stored routes and
/// layer attachments, then lay out type again if the first pass sees different symbols than `laid_out`,
/// if stored routes changed, or if another pass is needed. Without `laid_out`, the type is laid out for the
/// symbols of `doc`. When type changes size, attachments follow it
/// and the editing layer writes back to the symbol. Repeat if the symbols change after routing.
fn refresh_symbol_dependents(
    before: &Document,
    laid_out: Option<&Document>,
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    resolved: &mut Option<cmd::inline::Resolved>,
    wrap: &mut cmd::textwrap::WrapRefreshBudget,
) -> Result<SymbolDependents> {
    let mut done = SymbolDependents::default();
    let start = doc.clone();
    // The document with the symbols that the stored connectors are routed for.
    let mut settled: Option<Arc<Document>> = None;
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let measured = settled.as_deref().unwrap_or(before);
        let stale_layout = laid_out.filter(|laid_out| settled.is_none() && !cmd::same_symbols(laid_out, doc));
        if stale_layout.is_none() && cmd::same_symbols(measured, doc) {
            break;
        }
        let before_route = doc.clone();
        let routed = cmd::connector::refresh_stored(measured, doc, wrap)?;
        let routed_for = doc.clone();
        if routed || stale_layout.is_some() || settled.is_some() {
            done.snapped |= refresh_layer_attachments(measured, doc, selection, wrap)?;
            let layout_before = stale_layout.unwrap_or(&before_route);
            let (layout, layout_snap) = refresh_edit_text_layout(doc, resolved.as_ref(), layout_before, wrap)?;
            if layout.is_some() {
                *resolved = layout;
            }
            done.snapped |= layout_snap;
            done.snapped |= refresh_attachments_after_layout(&routed_for, doc, selection, wrap)?;
        } else {
            // The type is laid out for these symbols already.
            done.snapped |= refresh_attachments_after_layout(measured, doc, selection, wrap)?;
        }
        done.changed |= routed;
        settled = Some(routed_for);
    }
    let same_layers = start.layers.len() == doc.layers.len() && start.layers.iter().zip(&doc.layers).all(|(a, b)| Arc::ptr_eq(a, b));
    done.changed |= !same_layers || !cmd::same_symbols(&start, doc);
    Ok(done)
}

/// Put the objects on paths whose symbols have another size than in `measured` back at their stops, then
/// reroute the connectors on the layers. Returns whether art that followed was snapped back to the pixel grid.
fn refresh_layer_attachments(
    measured: &Document,
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    wrap: &mut cmd::textwrap::WrapRefreshBudget,
) -> Result<bool> {
    let before_place = doc.clone();
    let mut snapped = false;
    let placed = cmd::objects_on_path::place_resized(measured, doc);
    if !placed.is_empty() {
        let current = Arc::make_mut(doc);
        snapped |= cmd::keep_aligned_in(current, &placed);
        // Dimensions follow the objects they measure.
        snapped |= refresh_rebuilt_art(&before_place, current)?.1;
        wrap.refresh_layers(&before_place, current)?;
        if !current.text_threads.is_empty() {
            cmd::fileio::reflow_edited_threads(&before_place, current);
        }
    }
    snapped |= refresh_connectors_after_art(doc, selection, wrap)?;
    // The objects and the new routes can be in blend keys.
    refresh_blend_matches(&before_place, doc);
    Ok(snapped)
}

/// Refresh layer attachments for bounds and ports that changed since `measured`. Write any changes
/// on an editing layer back to its symbol or opacity mask.
fn refresh_attachments_after_layout(
    measured: &Document,
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    wrap: &mut cmd::textwrap::WrapRefreshBudget,
) -> Result<bool> {
    let before_route = doc.clone();
    let mut snapped = refresh_layer_attachments(measured, doc, selection, wrap)?;
    if doc.symbol_edit.is_none() && doc.mask_edit.is_none() {
        return Ok(snapped);
    }
    let doc = Arc::make_mut(doc);
    if doc.symbol_edit.is_some() {
        snapped |= cmd::symboledit::sync(&before_route, doc, wrap)?;
    }
    if doc.mask_edit.is_some() {
        cmd::maskedit::sync(doc);
    }
    Ok(snapped)
}

/// Refresh text that follows the edit. Reports whether writing the symbol back snapped its
/// geometry or rounded a painted stroke.
fn refresh_edit_text_layout(
    doc: &mut Arc<Document>,
    inline_resolved: Option<&cmd::inline::Resolved>,
    before: &Document,
    wrap: &mut cmd::textwrap::WrapRefreshBudget,
) -> Result<(Option<cmd::inline::Resolved>, bool)> {
    // Thread reflow needs the old frame contents before an invalid editing layer can disappear
    // from both snapshots. A valid editor still writes its mask art back after layout.
    if doc.mask_edit.is_some() {
        cmd::maskedit::discard_invalid_editor(Arc::make_mut(doc));
    }
    // Symbol editing: the symbol follows its art on the editing layer, before
    // inline graphics follow their symbols.
    let snapped = doc.symbol_edit.is_some() && cmd::symboledit::sync(before, Arc::make_mut(doc), wrap)?;
    // Inline graphics in text follow their symbols.
    let (mut resolved, _) = refresh_inline_layout(doc, before, inline_resolved, wrap)?;
    // The document the passes below start from, for the symbol to follow what they
    // change on its editing layer.
    let synced = doc.symbol_edit.is_some().then(|| doc.clone());
    // Text Wrap: area type follows its wrap objects; then threads re-flow.
    wrap.refresh_layers(before, Arc::make_mut(doc))?;
    // Threaded text re-flows when any of its frames changed.
    if !doc.text_threads.is_empty() {
        cmd::fileio::reflow_edited_threads(before, Arc::make_mut(doc));
    }
    // Type in no thread, frames the re-flow took out of their threads included, numbers its list
    // paragraphs from 1.
    cmd::threads::restart_unthreaded_counts(before, doc);
    // Opacity-mask editing: the mask follows the final layout on its editing layer.
    if doc.mask_edit.is_some() {
        cmd::maskedit::sync(Arc::make_mut(doc));
    }
    // Write back list numbering and reflow using the shared symbol's wrap shapes.
    // When the definition changes, its inline graphics and their threads follow.
    let editing = doc.symbol_edit.as_ref().map(|e| e.layer);
    if let Some(synced) = &synced
        && editing.is_some()
        && before.symbol_edit.as_ref().map(|e| e.layer) == editing
        && cmd::symboledit::sync_text_layout(synced, before, Arc::make_mut(doc), wrap)?
    {
        let resynced = doc.clone();
        let last = resolved.as_ref().or(inline_resolved);
        let (changed, _) = refresh_inline_layout(doc, synced, last, wrap)?;
        if changed.is_some() {
            resolved = changed;
            wrap.refresh_layers(&resynced, Arc::make_mut(doc))?;
        }
        if !doc.text_threads.is_empty() {
            cmd::fileio::reflow_edited_threads(&resynced, Arc::make_mut(doc));
        }
    }
    Ok((resolved, snapped))
}

fn bound_art_changed(doc: &Document, before: &[(NodeId, Option<Arc<Node>>)]) -> bool {
    before.iter().any(|(id, old)| match (old, doc.node(*id)) {
        (Some(old), Some(new)) => !std::ptr::eq(old.as_ref(), new),
        (None, None) => false,
        _ => true,
    })
}

fn bound_node(doc: &Document, id: NodeId) -> Option<Arc<Node>> {
    let path = doc.index_path(id)?;
    let (&index, parent) = path.split_last()?;
    let siblings = if parent.is_empty() { &doc.layers } else { doc.node_at(parent)?.children()? };
    siblings.get(index).cloned()
}

/// Did an edit of a blend's keys give the numbers of its spine's points to other points? The points of a
/// spine that is the straight lines between the keys are numbered in key order. On a spine from Replace
/// Spine with a key moved off it, the points added for keys are where the lengths of its segments put them.
fn spine_renumbered(
    old_keys: &[Arc<Node>],
    old_spec: &vectorcraft_doc::live::BlendSpec,
    keys: &[Arc<Node>],
    spec: &vectorcraft_doc::live::BlendSpec,
) -> bool {
    match (&old_spec.spine, &spec.spine) {
        (None, None) => !old_keys.iter().map(|k| k.id).eq(keys.iter().map(|k| k.id)),
        (Some(_), Some(_)) => {
            let added = vectorcraft_doc::blend::added_key_points(old_keys, old_spec);
            let now = vectorcraft_doc::blend::added_key_points(keys, spec);
            // The first edit of the spine's points stores the added ones with the numbers they have.
            !added.is_empty() && !now.is_empty() && added != now
        }
        _ => false,
    }
}

/// Save the matches worked out for keys changed since `before`, so that the edit enters history
/// with them, and keep keys on their points of the spine when others were added, removed or
/// restacked ([`vectorcraft_doc::blend::rekeyed_spec`]). A spine whose points the keys numbered anew
/// ([`spine_renumbered`]) gets a new numbering. Returns whether any blend changed.
fn refresh_blend_matches(before: &Document, doc: &mut Arc<Document>) -> bool {
    fn collect(before: &[Arc<Node>], after: &[Arc<Node>], updates: &mut Vec<(NodeId, vectorcraft_doc::live::BlendSpec)>) {
        for (_, node, old) in vectorcraft_doc::changed_nodes(before, after) {
            let Some(children) = node.children() else { continue };
            let old_children = old.and_then(|n| n.children()).map_or(&[][..], Vec::as_slice);
            collect(old_children, children, updates);
            if let (NodeKind::Blend { spec, .. }, Some(NodeKind::Blend { spec: old_spec, .. })) = (&node.kind, old.map(|n| &n.kind))
                && (old_children.len() != children.len() || old_children.iter().zip(children).any(|(a, b)| !Arc::ptr_eq(a, b)))
            {
                let rekeyed = vectorcraft_doc::blend::rekeyed_spec(old_children, old_spec, children, spec);
                let matches = vectorcraft_doc::blend::blend_matches(children, rekeyed.as_ref().unwrap_or(spec));
                let renumbered = spine_renumbered(old_children, old_spec, children, spec);
                if rekeyed.is_some() || renumbered || matches != spec.matches {
                    let mut spec = rekeyed.unwrap_or_else(|| (**spec).clone());
                    if renumbered {
                        spec.renumber_spine();
                    }
                    updates.push((node.id, vectorcraft_doc::live::BlendSpec { matches, ..spec }));
                }
            }
        }
    }

    let mut updates = vec![];
    collect(&before.layers, &doc.layers, &mut updates);
    if updates.is_empty() {
        return false;
    }
    let doc = Arc::make_mut(doc);
    for (id, updated) in updates {
        if let Some(NodeKind::Blend { spec, .. }) = doc.node_mut(id).map(|node| &mut node.kind) {
            **spec = updated;
        }
    }
    true
}

/// [`refresh_blend_matches`], and write the new matches to the symbol or opacity mask being
/// edited. Returns whether writing the symbol back snapped its geometry.
fn save_blend_matches(before: &Document, doc: &mut Arc<Document>, wrap: &mut cmd::textwrap::WrapRefreshBudget) -> Result<bool> {
    let settled = doc.symbol_edit.is_some().then(|| doc.clone());
    if !refresh_blend_matches(before, doc) {
        return Ok(false);
    }
    let doc = Arc::make_mut(doc);
    let snapped = match &settled {
        Some(settled) => cmd::symboledit::sync(settled, doc, wrap)?,
        None => false,
    };
    if doc.mask_edit.is_some() {
        cmd::maskedit::sync(doc);
    }
    Ok(snapped)
}

/// An edit to [`settle`]: the document and selection before it, and what it asks of the passes.
pub(crate) struct Edit<'a> {
    pub before: &'a Document,
    pub before_sel: &'a Selection,
    /// The objects that must stay on the canvas though the edit took them out of the selection,
    /// which Global Edit then passes the change on from alone.
    pub trimmed: Option<&'a [NodeId]>,
    pub mesh_effect: MeshEffect<'a>,
    /// The generated Repeaters whose placed samples belong to the edit.
    pub placed_backdrops: &'a HashSet<NodeId>,
    /// The blend keys the edit moves whole, with the objects in them it did not name.
    pub held_keys: Option<&'a HeldKeys>,
    /// Global Edit leaves each member its own stroke width profiles.
    pub keep_peer_profiles: bool,
}

/// What [`settle`] did beyond the edit itself.
pub(crate) struct Settled {
    /// The Global Edit members the edit reached besides the selection.
    spread: Propagation,
    snapped: bool,
    /// Released clips lost text wrap options ([`cmd::fit_released_clips`]), and type kept wrap shapes that no
    /// longer fit ([`cmd::textwrap::WrapRefreshBudget::warning`]).
    pub(crate) wrap_warnings: Vec<&'static str>,
    /// The inline graphics' cache for the settled document.
    pub inline: Option<cmd::inline::Resolved>,
}

/// Settles `doc` after `edit`: Global Edit passes it on to the other members, checking each outline
/// with `check_outline`, and what follows other art follows it ([`refresh_after_edit`]). Refuses a
/// result too deep or off the canvas, or a pattern being edited whose tile art comes to paint the
/// pattern itself. For [`Session::edit`], and for `document.patch` beneath an interaction, which
/// edits the interaction's documents itself.
pub(crate) fn settle(
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    &Edit { before, before_sel, trimmed, mesh_effect, placed_backdrops, held_keys, keep_peer_profiles }: &Edit<'_>,
    global_edit: Option<&cmd::globaledit::GlobalEdit>,
    inline: Option<&cmd::inline::Resolved>,
    check_outline: &cmd::globaledit::OutlineCheck<'_>,
) -> Result<Settled> {
    let mut spread = Propagation::default();
    // An edit that makes the canvas infinite is laid out with its limit; one that makes it
    // standard keeps the infinite limit, so the checks see what ends past the standard one.
    let _limit = vectorcraft_doc::canvas::CoordLimit::set(before.coord_limit().max(doc.coord_limit()));
    // Global Edit: the other members take what the edit changed about the one it edited.
    if let Some(ge) = global_edit {
        let selected_before = if trimmed.is_none() { before_sel.objects.as_slice() } else { &[] };
        let selected = [selected_before, selection.objects.as_slice()];
        spread = cmd::globaledit::propagate(before, Arc::make_mut(doc), ge, selected, mesh_effect, check_outline)?;
        if keep_peer_profiles {
            restore_peer_profiles(before, Arc::make_mut(doc), &spread.edited);
        }
    }
    cmd::globaledit::settle_expanded_art(before, doc, mesh_effect, &selection.objects, &spread.edited)?;
    // After Global Edit, which can take the Pathfinder effect around a copy from the other members too.
    cmd::intertwine::settle_moved_copies(before, doc);
    // The whole key moves, with the objects in it that the edit did not name. A clipping
    // group measures as its mask, so each object inside the key is checked on its own.
    let held_ids = held_keys.map(|keys| keys.hold(Arc::make_mut(doc))).unwrap_or_default();
    let (inline, snapped, wrap_warnings) = refresh_after_edit(before, before_sel, doc, selection, inline, placed_backdrops)?;
    // Art made again above can leave a Template Repeater without the source the edit kept.
    doc.recheck_template_sources()?;
    // A later edit that commits a changed copy of this document is not checked for these Repeaters.
    Arc::make_mut(doc).clear_checked_templates();
    if doc.too_deep(Some(before)) {
        // Deeper trees overflow the stack of what walks them.
        return Err(EngineError::Other(TOO_DEEP.into()));
    }
    cmd::patterncmds::check_edited_tile(before, doc)?;
    spread.created_meshes = select_created_meshes(before, doc, selection, mesh_effect);
    if !doc_sane(doc, selection)
        || !objects_in_range(doc, &spread.edited)
        || !objects_in_range(doc, &held_ids)
        || !objects_in_range(doc, trimmed.unwrap_or_default())
        || doc.breaks_pattern_placement(before)
    {
        return Err(out_of_range());
    }
    Ok(Settled { spread, snapped, wrap_warnings, inline })
}

/// The error of an edit whose result reaches past the canvas or places a pattern at coordinates that are not finite.
pub(crate) const OUT_OF_RANGE: &str = "result would exceed the canvas (coordinates out of range)";

fn out_of_range() -> EngineError {
    EngineError::Other(OUT_OF_RANGE.into())
}

fn refresh_after_edit(
    before: &Document,
    before_sel: &Selection,
    doc: &mut Arc<Document>,
    selection: &mut Selection,
    inline_resolved: Option<&cmd::inline::Resolved>,
    placed_backdrops: &HashSet<NodeId>,
) -> Result<(Option<cmd::inline::Resolved>, bool, Vec<&'static str>)> {
    // Clips keep their clipping paths, or stop clipping without them.
    cmd::refresh_clips(before, Arc::make_mut(doc))?;
    // Placed documents forget what Transform effects that are gone from around them did to their art.
    vectorcraft_render::effects::drop_stale_around(before, Arc::make_mut(doc));
    // The variants of an edited symbol take its options before their instances go on the pixel grid,
    // and its art as snapped before anything measures them.
    let mut wrap = cmd::textwrap::WrapRefreshBudget::new();
    cmd::refresh_symbol_variants(before, doc, &mut wrap)?;
    let current = Arc::make_mut(doc);
    cmd::drop_unused_variants(current);
    // Pixel-aligned objects the edit changed go back on the pixel grid.
    let mut snapped = cmd::refresh_pixel_aligned(before, current);
    // Color masks of images whose own pixels the edit replaced are made for the new ones.
    cmd::refresh_color_masks(Some(before), current);
    cmd::refresh_symbol_variants(before, doc, &mut wrap)?;
    // Objects attached to a path follow it, and dimensions follow the art they measure.
    let mut bound_art = vec![];
    snapped |= refresh_path_attachments(before, before_sel, doc, selection, Some(&mut bound_art));
    let bound_art = bound_art.into_iter().map(|id| (id, bound_node(doc, id))).collect::<Vec<_>>();
    let (rebuilt, rebuilt_snap) = refresh_rebuilt_art(before, Arc::make_mut(doc))?;
    // The edit, the first step above or a rebuilt Shaper Group can have released a clip.
    let wrap_dropped = cmd::fit_released_clips(before, doc)?;
    refresh_blend_matches(before, doc);
    snapped |= rebuilt_snap;
    let mut resolved = None;
    let synced_art = (|| -> Result<Option<Arc<Document>>> {
        if doc.symbol_edit.is_some() && rebuilt && bound_art_changed(doc, &bound_art) {
            // Route internal connectors before measuring and distributing the symbol.
            let before_route = doc.clone();
            snapped |= refresh_connectors_after_art(doc, selection, &mut wrap)?;
            refresh_blend_matches(&before_route, doc);
        }
        // Inline graphics are symbols: without any, no type changes its size with them.
        let before_layout = (!doc.symbols.is_empty()).then(|| doc.clone());
        let (layout, layout_snap) = refresh_edit_text_layout(doc, inline_resolved, before, &mut wrap)?;
        let laid_out = before_layout.is_some().then(|| doc.clone());
        resolved = layout;
        snapped |= layout_snap;
        // Type on a path goes back to its place there when its inline graphics made it another size.
        if let Some(before_layout) = &before_layout
            && !cmd::objects_on_path::resized_groups(before_layout, doc).is_empty()
        {
            snapped |= refresh_attachments_after_layout(before_layout, doc, selection, &mut wrap)?;
        }
        // Final symbol art, Shaper fills and Dimension lines can move ports.
        if doc.symbol_edit.is_some() || (rebuilt && bound_art_changed(doc, &bound_art)) {
            snapped |= refresh_attachments_after_layout(before, doc, selection, &mut wrap)?;
        }
        Ok(laid_out)
    })();
    // Asset Export: assets let go of deleted art.
    if !doc.assets.is_empty() {
        Arc::make_mut(doc).prune_assets();
    }
    // Variables: bindings let go of deleted art.
    if !doc.variables.bindings.is_empty() {
        Arc::make_mut(doc).prune_variable_bindings();
    }
    let laid_out = synced_art?;
    // The steps above can change the art of any symbol.
    cmd::refresh_symbol_variants(before, doc, &mut wrap)?;
    // Before the tiles are fitted: a new route can change the size of their art.
    snapped |= refresh_symbol_dependents(before, laid_out.as_deref(), doc, selection, &mut resolved, &mut wrap)?.snapped;
    // Before the Repeaters sample art painted with the patterns.
    cmd::tile_fit::follow_edit(before, doc);
    // A tile that fits a variant made again here can be in the art that a Repeater samples.
    for _ in 0..vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
        let before_samples = doc.clone();
        snapped |= refresh_repeater_dependents(doc, selection, &mut resolved, before, placed_backdrops, &mut wrap, None)?;
        if Arc::ptr_eq(&before_samples, doc) {
            break;
        }
        // The tiles fit the symbols of `sampled`, not those of `before`.
        let sampled = doc.clone();
        // A connector that follows a new sample can be in a blend key.
        snapped |= save_blend_matches(&before_samples, doc, &mut wrap)?;
        cmd::refresh_symbol_variants(before, doc, &mut wrap)?;
        if !cmd::tile_fit::follow_edit(&sampled, doc) {
            break;
        }
    }
    let warnings = wrap_dropped.then_some(vectorcraft_flatten::wraps::WRAPS_DROPPED).into_iter().chain(wrap.warning()).collect();
    Ok((resolved, snapped, warnings))
}

impl Session {
    /// Takes committed renames, including history inverses, as (document uid, old name, new name).
    /// Consumes the same record as [`Self::take_swatch_changes`]; keeps the newest 64 renames.
    pub fn take_swatch_renames(&mut self) -> Vec<(u64, String, String)> {
        self.swatch_renames.take_renames()
    }

    /// Enables bounded identity delivery for a frontend. Headless sessions need no subscription.
    pub fn subscribe_swatch_changes(&mut self) {
        self.swatch_renames.subscribe();
    }

    /// Takes committed identity edits after subscription. Frontends must use [`Self::take_swatch_notifications`]
    /// to detect overflow before trusting any retained identity.
    pub fn take_swatch_changes(&mut self) -> Vec<crate::swatch_state::SwatchChange> {
        self.take_swatch_notifications().0
    }

    /// Takes identity edits and whether any were lost since the last drain. After a loss,
    /// an open picker must discard its remembered link before applying retained events.
    pub fn take_swatch_notifications(&mut self) -> (Vec<crate::swatch_state::SwatchChange>, bool) {
        self.swatch_renames.take()
    }

    pub(crate) fn deliver_swatch_changes(&mut self, document: u64, edits: &[crate::swatch_state::SwatchEdit], delivery: Delivery) {
        if self.previewing || edits.is_empty() {
            return;
        }
        let mut edits: Vec<_> = if matches!(delivery, Delivery::Undo) { edits.iter().rev().map(|e| e.reversed()).collect() } else { edits.to_vec() };
        if matches!(delivery, Delivery::Commit)
            && let Some(it) = self.docs.iter_mut().find(|st| st.uid == document).and_then(|st| st.interaction.as_mut())
        {
            // A committed command can refer to identities introduced by the preview. Deliver
            // their tentative prefix first so subscribers see the same names as the command.
            // Cancel and replacement reverse this prefix along with the command's edits.
            let pending = it.swatch_edits.len().saturating_sub(it.delivered_swatch_edits.len() + edits.len());
            if pending > 0 {
                let mut ordered: Vec<_> = it.swatch_edits.iter().take(pending).cloned().collect();
                ordered.append(&mut edits);
                edits = ordered;
            }
            it.delivered_swatch_edits.extend_from_slice(&edits);
        }
        if let Some(st) = self.document_mut(document) {
            edits.iter().for_each(|edit| st.follow_swatch_edit(edit));
        }
        let history = !matches!(delivery, Delivery::Commit);
        for edit in edits {
            self.swatch_renames.push(crate::swatch_state::SwatchChange { document, edit, history });
        }
    }

    /// A group rewrite can remove and recreate a name inside one edit, and a deletion or a merge can
    /// leave the name to another swatch that has it too. The actual removals identify replacements
    /// that the boundary name sets cannot distinguish.
    pub(crate) fn record_swatch_replacements<'a>(&mut self, removed: impl IntoIterator<Item = &'a String>) -> Result<()> {
        let mut removed = removed.into_iter().peekable();
        if removed.peek().is_none() {
            return Ok(());
        }
        let st = self.doc_mut()?;
        let uid = st.uid;
        let left: std::collections::HashSet<&str> = st.doc.swatches_iter().map(|w| w.name.as_str()).collect();
        let edits: Vec<_> = removed
            .filter(|name| left.contains(name.as_str()))
            .flat_map(|name| {
                [crate::swatch_state::SwatchEdit::presence(name.clone(), false), crate::swatch_state::SwatchEdit::presence(name.clone(), true)]
            })
            .collect();
        st.record_swatch_edits(&edits);
        self.deliver_swatch_changes(uid, &edits, Delivery::Commit);
        Ok(())
    }

    pub(crate) fn edit_swatch_rename<T>(
        &mut self,
        label: &str,
        from: &str,
        to: &str,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<T> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                Some((from, to)),
                None,
                MeshEffect::None,
                |d, sel, _| f(d, sel),
                EditChecks { unselected: |_: &T| None, validate: |_: EditValidation<'_>| Ok(()), keep_peer_profiles: false },
            )
        })
        .map(|(value, _, _)| value)
    }

    /// Run `f` on a mutable copy of the active document. Outside an interaction this records one
    /// undo step labelled `label`, or none when `f` leaves the document as it was; inside one it just
    /// mutates (the interaction commits later).
    pub fn edit<T>(&mut self, label: &str, f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>) -> Result<T> {
        self.edit_validated(label, f, |_| Ok(()))
    }

    /// Like [`Self::edit`], for an `f` that takes the objects `ids` apart or puts others in their place:
    /// refused when that takes the last source a Template Repeater around them can place
    /// ([`Document::keep_template_sources`]).
    pub(crate) fn edit_keeping_template_sources<T>(
        &mut self,
        label: &str,
        ids: &[NodeId],
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<T> {
        self.edit(label, |d, sel| d.keep_template_sources(ids, |d| f(d, sel)))
    }

    /// Like [`Self::edit`], except Global Edit keeps each matching peer's own stroke width profile
    /// and start offset (for geometry-dependent profile cuts such as `path.split`).
    pub(crate) fn edit_keeping_peer_profiles<T>(&mut self, label: &str, f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>) -> Result<T> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                None,
                MeshEffect::None,
                |d, sel, _| f(d, sel),
                EditChecks { unselected: |_: &T| None, validate: |_: EditValidation<'_>| Ok(()), keep_peer_profiles: true },
            )
        })
        .map(|(value, _, _)| value)
    }

    /// Like [`Self::edit`], with checks during Global Edit and before entering history.
    pub(crate) fn edit_validated<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
        validate: impl Fn(EditValidation<'_>) -> Result<()>,
    ) -> Result<T> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                None,
                MeshEffect::None,
                |d, sel, _| f(d, sel),
                EditChecks { unselected: |_: &T| None, validate, keep_peer_profiles: false },
            )
        })
        .map(|(value, _, _)| value)
    }

    /// Edit with the IDs of generated Repeaters whose placed samples belong to this edit.
    pub(crate) fn edit_with_placed_backdrops<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document, &mut Selection, &mut HashSet<NodeId>) -> Result<T>,
    ) -> Result<T> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                None,
                MeshEffect::None,
                f,
                EditChecks { unselected: |_: &T| None, validate: |_: EditValidation<'_>| Ok(()), keep_peer_profiles: false },
            )
        })
        .map(|(value, _, _)| value)
    }

    /// [`Self::edit_with_placed_backdrops`] for an edit that may change nothing: `f` also returns
    /// whether it changed the document. Without a change the selection, the revision and the undo and
    /// redo steps stay as they were.
    pub(crate) fn edit_with_placed_backdrops_if_changed<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document, &mut Selection, &mut HashSet<NodeId>) -> Result<(T, bool)>,
    ) -> Result<T> {
        let changed = std::cell::Cell::new(true);
        let validate = |stage: EditValidation<'_>| {
            if let EditValidation::BeforeCommit { commit, .. } = stage {
                *commit = changed.get();
            }
            Ok(())
        };
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                None,
                MeshEffect::None,
                |d, sel, placed| {
                    let (value, change) = f(d, sel, placed)?;
                    changed.set(change);
                    Ok(value)
                },
                EditChecks { unselected: |_: &T| None, validate, keep_peer_profiles: false },
            )
        })
        .map(|(value, _, _)| value)
    }

    /// Like an ordinary edit, also validating edited objects that need not be selected, identified by
    /// the returned value. Check them after all geometry refreshes and before keeping the edit.
    pub(crate) fn edit_with_unselected_geometry<T, I: IntoIterator<Item = NodeId>>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
        unselected: impl FnOnce(&T) -> I,
    ) -> Result<T> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                None,
                MeshEffect::None,
                |d, sel, _| f(d, sel),
                EditChecks { unselected, validate: |_: EditValidation<'_>| Ok(()), keep_peer_profiles: false },
            )
        })
        .map(|(value, _, _)| value)
    }

    /// Also report whether the passes after `f` ran snapped geometry or rounded a painted stroke.
    pub(crate) fn edit_reporting_snap<T>(
        &mut self,
        label: &str,
        effect: MeshEffect<'_>,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<(T, bool)> {
        self.edit_reporting_snap_validated(label, effect, f, |_| Ok(()))
    }

    /// [`Self::edit_reporting_snap`] with the checks of [`Self::edit_validated`].
    pub(crate) fn edit_reporting_snap_validated<T>(
        &mut self,
        label: &str,
        effect: MeshEffect<'_>,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
        validate: impl Fn(EditValidation<'_>) -> Result<()>,
    ) -> Result<(T, bool)> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                None,
                effect,
                |d, sel, _| f(d, sel),
                EditChecks { unselected: |_: &T| None, validate, keep_peer_profiles: false },
            )
        })
        .map(|(value, _, snapped)| (value, snapped))
    }

    /// Create meshes and use the same conversion settings for Global Edit peers.
    pub(crate) fn edit_with_mesh_creation<T>(
        &mut self,
        label: &str,
        settings: cmd::MeshCreate,
        requested: &[NodeId],
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<(T, Propagation)> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                None,
                MeshEffect::Create { settings, requested },
                |d, sel, _| f(d, sel),
                EditChecks { unselected: |_: &T| None, validate: |_: EditValidation<'_>| Ok(()), keep_peer_profiles: false },
            )
        })
        .map(|(value, spread, _)| (value, spread))
    }

    /// Run an edit that expands a mesh or transforms the entire mesh or its expanded pieces.
    pub(crate) fn edit_with_mesh_effect<T>(
        &mut self,
        label: &str,
        effect: MeshEffect<'_>,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<T> {
        self.edit_reporting_snap(label, effect, f).map(|(value, _)| value)
    }

    /// Record each whole object's affine transform, or identity to keep it in place.
    /// Global Edit respects recorded decisions and can transform other peers' meshes or expanded pieces.
    pub(crate) fn edit_with_mesh_transforms<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document, &mut Selection, &mut dyn FnMut(NodeId, Affine, vectorcraft_doc::Scaling)) -> Result<T>,
    ) -> Result<T> {
        self.edit_with_mesh_transforms_validated(label, f, |_| Ok(()))
    }

    /// Record whole-object transforms and validate the refreshed document.
    pub(crate) fn edit_with_mesh_transforms_validated<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document, &mut Selection, &mut dyn FnMut(NodeId, Affine, vectorcraft_doc::Scaling)) -> Result<T>,
        validate: impl Fn(EditValidation<'_>) -> Result<()>,
    ) -> Result<T> {
        let transforms = RefCell::new(BTreeMap::new());
        let track = self.doc()?.global_edit.is_some();
        let transform = |doc: &Document, id| {
            let transforms = transforms.borrow();
            if transforms.is_empty() {
                return None;
            }
            doc.ancestry(id)?.iter().rev().find_map(|id| transforms.get(id).copied())
        };
        self.edit_reporting_snap_validated(
            label,
            MeshEffect::RecordedTransforms(&transform),
            |d, sel| {
                f(d, sel, &mut |id, xf, scaling| {
                    if track {
                        transforms.borrow_mut().insert(id, (xf, scaling));
                    }
                })
            },
            validate,
        )
        .map(|(value, _)| value)
    }

    /// [`Session::edit`], with Global Edit passing the change on from the selection `f` leaves only,
    /// not from objects `f` took out of it, and with the objects `check_ids` checked for in-range
    /// geometry after the edit whether or not they stay selected. The undo step keeps the selection
    /// from before the edit.
    pub(crate) fn edit_with_trimmed_selection<T>(
        &mut self,
        label: &str,
        check_ids: &[NodeId],
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<T> {
        self.revealing(|s| {
            s.edit_unwatched(
                label,
                None,
                Some(check_ids),
                MeshEffect::None,
                |d, sel, _| f(d, sel),
                EditChecks { unselected: |_: &T| None, validate: |_: EditValidation<'_>| Ok(()), keep_peer_profiles: false },
            )
        })
        .map(|(value, _, _)| value)
    }

    /// Run the command `f` up to its first edit, which is not made: the error it is refused with
    /// before it changes the document, or Ok.
    pub(crate) fn check_before_edit(&mut self, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<()> {
        let outer = std::mem::replace(&mut self.checking_before_edit, true);
        let notes = std::mem::take(&mut self.journal_note);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        self.journal_note = notes;
        let reached_edit = !std::mem::replace(&mut self.checking_before_edit, outer);
        match result {
            Ok(Err(EngineError::Cancelled)) if reached_edit => Ok(()),
            Ok(result) => result.map(drop),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// `trimmed` is `Some` for an edit that trims the selection: Global Edit passes the change on
    /// from the selection `f` leaves only, and the listed objects are checked for in-range geometry.
    fn edit_unwatched<T, I: IntoIterator<Item = NodeId>>(
        &mut self,
        label: &str,
        rename: Option<(&str, &str)>,
        trimmed: Option<&[NodeId]>,
        mesh_effect: MeshEffect<'_>,
        f: impl FnOnce(&mut Document, &mut Selection, &mut HashSet<NodeId>) -> Result<T>,
        EditChecks { unselected, validate, keep_peer_profiles }: EditChecks<impl FnOnce(&T) -> I, impl Fn(EditValidation<'_>) -> Result<()>>,
    ) -> Result<(T, Propagation, bool)> {
        let mut value = None;
        let (spread, snapped) = self.edit_compiled_once(
            label,
            rename,
            trimmed,
            mesh_effect,
            Box::new(|doc, selection, placed| {
                let made = f(doc, selection, placed)?;
                let ids = unselected(&made).into_iter().collect();
                value = Some(made);
                Ok(ids)
            }),
            EditChecks { unselected: (), validate: &validate, keep_peer_profiles },
        )?;
        // Set by every edit that is not refused.
        value.map(|value| (value, spread, snapped)).ok_or(EngineError::Cancelled)
    }

    /// The part of [`Self::edit_unwatched`] that is the same for every edit. It has no type parameters,
    /// so the program holds it once and not once for each of the hundreds of closures it is called
    /// with. `f` returns the unselected objects to check.
    fn edit_compiled_once(
        &mut self,
        label: &str,
        rename: Option<(&str, &str)>,
        trimmed: Option<&[NodeId]>,
        mesh_effect: MeshEffect<'_>,
        f: EditClosure<'_>,
        EditChecks { unselected: (), validate, keep_peer_profiles }: EditChecks<(), EditValidator<'_>>,
    ) -> Result<(Propagation, bool)> {
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        if self.plugin_calls_open() {
            return Err(EngineError::PluginBusy);
        }
        if std::mem::take(&mut self.checking_before_edit) {
            return Err(EngineError::Cancelled);
        }
        // Taken before the typing settles, whose own edit would use them up.
        let held_keys = self.held_keys.take();
        // An edit made while typing (the Transform panel) is a step of its own: inside the typing
        // session, the next keystroke's preview would start again from before it (#1881).
        if !self.previewing && cmd::typing_in_progress(self) {
            cmd::settle_interaction(self)?;
        }
        let menu = self.menu.clone();
        let gradient_marks = self.gradient_marks();
        let previewing = self.previewing;
        let suppress_step_subject = self.suppress_step_subject;
        let appearance_item = self.active_appearance_item.clone();
        let st = self.doc_mut()?;
        st.unchanged_step = None;
        let uid = st.uid;
        let mut swatch_edits = vec![];
        let before = st.doc.clone();
        let before_sel = st.selection.clone();
        // The Global Edit members the edit reached besides the selection.
        let mut spread = Propagation::default();
        let mut snapped = false;
        let mut wrap_warnings = vec![];
        let mut commit = true;
        // Generated Repeaters whose placed samples belong to this edit.
        let mut placed_backdrops = HashSet::new();
        // Checks made without the document use its limit (an infinite canvas reaches further).
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(before.coord_limit());
        let doc = Arc::make_mut(&mut st.doc);
        doc.clear_checked_templates();
        doc.clear_clipping_records();
        let edited = f(doc, &mut st.selection, &mut placed_backdrops);
        let edit = Edit {
            before: &before,
            before_sel: &before_sel,
            trimmed,
            mesh_effect,
            placed_backdrops: &placed_backdrops,
            held_keys: held_keys.as_ref(),
            keep_peer_profiles,
        };
        let result = edited.and_then(|mut edited| {
            let settled =
                settle(&mut st.doc, &mut st.selection, &edit, st.global_edit.as_ref(), st.inline_resolved.as_ref(), &|peer, replacement| {
                    validate(EditValidation::GlobalEditOutline { peer, replacement })
                })?;
            (spread, snapped) = (settled.spread, settled.snapped);
            // Each object is measured once, however many of its points the edit names, and `settle`
            // has measured the selected ones.
            if !edited.is_empty() {
                for id in &st.selection.objects {
                    edited.remove(id);
                    if edited.is_empty() {
                        break;
                    }
                }
            }
            if !objects_in_range(&st.doc, &Vec::from_iter(edited)) {
                return Err(out_of_range());
            }
            validate(EditValidation::BeforeCommit {
                before: &before,
                doc: &st.doc,
                refresh_explicit: &|mut doc, mut selection| {
                    refresh_after_edit(&before, &before_sel, &mut doc, &mut selection, st.inline_resolved.as_ref(), &placed_backdrops)?;
                    Ok(doc)
                },
                commit: &mut commit,
            })?;
            if commit {
                st.inline_resolved = settled.inline;
                wrap_warnings = settled.wrap_warnings;
            }
            Ok(())
        });
        let r = match result {
            Ok(()) if !commit => {
                st.doc = before;
                st.selection = before_sel;
                Ok(())
            }
            Ok(()) => {
                // The clips are settled: the next edit starts from none.
                if st.doc.has_clipping_records() {
                    Arc::make_mut(&mut st.doc).clear_clipping_records();
                }
                // An edit that leaves the document as it was records no undo step. What it selected stays selected.
                let unchanged = st.settle_unchanged(&before);
                st.selection.prune(&st.doc);
                // An edit that selects what it unlocks, shows or pastes leaves locked guides out,
                // and one that selects the slices it makes leaves them out while they are locked
                // or hidden.
                let selection_filtered = deselect_hidden(&menu, &st.doc, &mut st.selection);
                // The art on a locked artboard can't stay selected, however it got there, except
                // the new art this edit made and new art still selected.
                st.protect_locked_artboards(&before_sel.objects, &before_sel.new_art, Some(&*before));
                // Symbol or opacity mask editing ended because the edit deleted its layer:
                // isolation on the layer or inside it leaves too, out of symbol editing to what it
                // was before.
                let mode_layer = before.symbol_edit.as_ref().map(|e| e.layer).or(before.mask_edit.map(|m| m.layer));
                if let Some(layer) = mode_layer
                    && st.doc.node(layer).is_none()
                    && st.isolation.is_some_and(|i| i == layer || st.doc.node(i).is_none())
                {
                    if let Some(se) = &before.symbol_edit {
                        cmd::symboledit::go_back(st, se);
                    } else {
                        st.isolation = None;
                        st.active_layer = st.doc.default_layer();
                    }
                }
                st.leave_isolation_if_gone();
                st.revision += 1;
                swatch_edits = crate::swatch_state::changes(&before, &st.doc, rename);
                // A filtered selection can leave out items the edit added, such as pasted guides.
                let suppress_subject = suppress_step_subject
                    || selection_filtered
                    || (before_sel.objects.len() <= crate::history::SUBJECT_CHECK_LIMIT
                        && spread.edited.iter().any(|id| !before_sel.objects.contains(id)));
                if let Some(it) = &mut st.interaction {
                    // Affine gestures record their matrix edit as Transform, including drag copies.
                    let affine_preview =
                        label == "Transform" && matches!(it.label.as_str(), "Move" | "Rotate" | "Scale" | "Reflect" | "Shear" | "Copy");
                    it.suppress_subject |= suppress_subject
                        || st.effect_step.is_some()
                        || (label != it.label && !affine_preview)
                        || (crate::history::names_added_objects(label) && !Arc::ptr_eq(&before, &it.doc))
                        || before_sel.objects != it.selection.objects
                        || crate::history::has_partial_picks(&before_sel);
                } else {
                    let selection = match st.history.undo.last() {
                        Some(l) if *l.selection == before_sel && l.selection.pen_endpoint.0 == before_sel.pen_endpoint.0 => l.selection.clone(),
                        _ => Arc::new(before_sel),
                    };
                    st.record_edit(
                        EditStep { label: label.to_string(), selection, gradient_marks, suppress_subject, appearance_item },
                        before,
                        unchanged,
                    );
                }
                st.record_swatch_edits(&swatch_edits);
                Ok(())
            }
            Err(e) => {
                st.doc = before;
                st.selection = before_sel;
                st.inline_resolved = st.inline_resolved.take().filter(|(measured, _)| Arc::ptr_eq(measured, &st.doc));
                cmd::globaledit::follow_history(st);
                Err(e)
            }
        };
        wrap_warnings.into_iter().for_each(|warning| self.note_settled_warning(warning));
        if !previewing {
            self.deliver_swatch_changes(uid, &swatch_edits, Delivery::Commit);
        }
        // An edit a frontend makes itself, outside a command, keeps to the shared budget too.
        if r.is_ok() && self.depth == 0 && !self.in_tool_actions {
            self.trim_histories();
        }
        r.map(|()| (spread, snapped))
    }

    /// [`Session::edit`] with the step named `template`, its `{name}` placeholder filled with `name`
    /// (a style's name). The undo step it records keeps the template and the name
    /// ([`HistoryEntry::named`]), and a frontend shows the template's translation with the name in
    /// it. An edit that records no step of its own (inside an interaction, or a later edit of an
    /// undo group) keeps neither, and neither does a step an undo group names.
    pub fn edit_named<T>(
        &mut self,
        template: &'static str,
        name: &str,
        built_in: bool,
        f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>,
    ) -> Result<T> {
        let named = NamedStep { template, name: name.to_string(), built_in };
        let step = named.label();
        // The step this edit records keeps the document as it is now.
        let now = Arc::as_ptr(&self.doc()?.doc);
        let v = self.edit(&step, f)?;
        if let Ok(st) = self.doc_mut()
            && let Some(e) = st.history.undo.last_mut()
            && Arc::as_ptr(&e.doc) == now
            && e.label == step
        {
            e.named = Some(named);
        }
        Ok(v)
    }

    /// Run `f`, an edit that applies or edits built-in effect `effect`. The undo step it records,
    /// when named after the effect, keeps the effect's id ([`crate::HistoryEntry::effect`]), so a
    /// frontend names it as the Effect menu names the effect. Run as an interaction's preview
    /// itself, not as one command of a batch the preview runs, the step the interaction records
    /// keeps it instead, while that preview is the last one. A later edit of an undo group keeps
    /// none.
    pub(crate) fn edit_effect<T>(&mut self, effect: &str, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let id = vectorcraft_render::effects::built_in_effect(effect).map(|(id, _)| id);
        let previewed = self.previewing && self.depth == 1;
        let outer = std::mem::replace(&mut self.doc_mut()?.effect_step, id);
        let v = f(self);
        if let Ok(st) = self.doc_mut() {
            st.effect_step = outer;
            if v.is_ok()
                && previewed
                && let Some(it) = &mut st.interaction
            {
                it.effect = id;
            }
        }
        v
    }

    /// Change only the selection (not an undo step).
    pub fn select(&mut self, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        self.revealing(|s| s.select_unwatched(f))
    }

    /// Deselects the hidden and locked objects. Without any selected, the selection does not count as set again
    /// ([`crate::DocState::selections`]).
    pub(crate) fn deselect_uneditable(&mut self) -> Result<()> {
        let st = self.doc()?;
        let mut kept = st.selection.clone();
        kept.deselect_uneditable(&st.doc);
        if kept != st.selection {
            self.select(|_, sel| *sel = kept)?;
        }
        Ok(())
    }

    fn select_unwatched(&mut self, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        self.active_appearance_item = None;
        let uid = self.doc()?.uid;
        self.select_document_unwatched(uid, f)
    }

    /// Change the selection in an open document without switching the active document.
    pub fn select_in_document(&mut self, uid: u64, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        if self.active().is_some_and(|st| st.uid == uid) {
            return self.select(f);
        }
        self.select_document_unwatched(uid, f)
    }

    /// Give document `uid` back a selection it had, new art included, through the selection
    /// filters as they are now: hidden or locked artwork, guides and slices are left out, as is
    /// art on a locked artboard that is not new art. Saved type paths also leave out targets hidden,
    /// locked or outside isolation, matching `select.typePath`. In the active document, outside a command and an
    /// interaction, the journal records the selection that comes back, with the current layer kept,
    /// in the open undo groups too, and the paints for new art load from it as `select.set` loads
    /// them (with New Art Has Basic Appearance on, a symbol part or an Objects on Path member does
    /// not load its paints, as `symbol.instance.selectPart` and
    /// `object.objectsOnPath.selectMember` do not), so a recorded action replays as it ran.
    pub fn restore_selection(&mut self, uid: u64, selection: Selection) -> Result<()> {
        self.restore_selection_impl(uid, selection, false)
    }

    /// [`Session::restore_selection`] after a tool or its dialog drew. A tool can finish inside a
    /// top-level command, before it switches documents. Record the restored selection while the
    /// departing document is still active, just as a tool commit records its edit before the command.
    /// The journal marks it as a restored selection, which playback skips when its objects are gone.
    pub fn restore_tool_selection(&mut self, uid: u64, selection: Selection) -> Result<()> {
        self.restore_selection_impl(uid, selection, true)
    }

    fn restore_selection_impl(&mut self, uid: u64, selection: Selection, tool_finished: bool) -> Result<()> {
        let in_batch_step = tool_finished && self.depth >= 2 && self.batch_step_prefix.is_some();
        let standalone = self.depth == 0 || (tool_finished && self.depth == 1 && !self.previewing);
        let record = self.active().is_some_and(|st| st.uid == uid && (in_batch_step || (standalone && st.interaction.is_none())));
        let st = self.document_mut(uid).ok_or(EngineError::NoDocument)?;
        let (made, layer) = (st.selection.clone(), st.active_layer);
        st.selection_record = None;
        st.selection = selection;
        st.filter_restored_selection();
        // A frame selection is journaled through select.typePath, which rejects hidden,
        // locked and isolated-out targets. Filter them before restoring or recording it.
        if st.selection.is_type_paths() {
            let locks = st.doc.locked_artboards();
            st.selection.objects.retain(|id| {
                st.doc.node(*id).is_some_and(cmd::select::has_selectable_type_path)
                    && st.doc.is_editable_with(&locks, *id)
                    && cmd::select::is_selectable(&st.doc, st.isolation, &locks, *id)
            });
            st.selection.prune(&st.doc);
        }
        let was_restoring = std::mem::replace(&mut self.restoring_selection, true);
        let restored = self.select_in_document(uid, |_, _| {});
        self.restoring_selection = was_restoring;
        restored?;
        if !record {
            return Ok(());
        }
        let Some(st) = self.document_mut(uid) else { return Ok(()) };
        if st.selection == made {
            return Ok(());
        }
        let steps = if tool_finished {
            object_steps(&st.selection, &st.doc)
        } else {
            selection_steps(&st.selection, &made, &st.doc, layer, &st.highlighted_rows())
        };
        let group = st.undo_group.as_ref().map(|_| uid);
        if in_batch_step && let Some(prefix) = &mut self.batch_step_prefix {
            prefix.extend(steps.into_iter().map(|step| (group, step)));
            return Ok(());
        }
        let loads = selection_steps_load_paints(&steps);
        let (from, grouped) = (self.journal.len(), self.undo_group_docs());
        for (id, mut params) in steps {
            if tool_finished {
                params[cmd::fileio::RESTORED_SELECTION] = Value::Bool(true);
            }
            self.journal.push((id, params));
        }
        self.journal_in_undo_groups(Some(uid), &grouped, from);
        self.load_restored_selection_paints(loads);
        Ok(())
    }

    /// Replay object picks through the live restoration filters, with any recorded new-art exemptions.
    pub(crate) fn select_recorded_objects(
        &mut self,
        ids: Vec<NodeId>,
        new_art: std::collections::HashSet<NodeId>,
        type_paths: bool,
        clear_missing: bool,
    ) -> Result<()> {
        let st = self.doc()?;
        let (uid, before) = (st.uid, (!self.restoring_selection).then(|| st.selection.objects.clone()));
        let requested = !ids.is_empty();
        let mut selection = Selection { new_art: Arc::new(new_art), ..Selection::default() };
        if type_paths {
            selection.set_type_paths(ids);
        } else {
            selection.set(ids);
        }
        if self.restoring_selection && !clear_missing && requested {
            // Check the saved selection with its own locked-artboard exemptions.
            let doc = if *st.doc.new_art.get() == *selection.new_art {
                std::borrow::Cow::Borrowed(st.doc.as_ref())
            } else {
                let doc = Document::clone(&st.doc);
                doc.new_art.set(selection.new_art.clone());
                std::borrow::Cow::Owned(doc)
            };
            selection.deselect_uneditable(&doc);
            selection.prune(&doc);
            deselect_hidden(&self.menu, &doc, &mut selection);
            if selection.objects.is_empty() {
                let command = if type_paths { "select.typePath" } else { "select.set" };
                return Err(cmd::bad(command, "none of the saved objects can be selected"));
            }
        }
        self.restore_selection(uid, selection)?;
        if let Some(before) = before {
            self.doc_mut()?.follow_selection_layer(&before);
        }
        Ok(())
    }

    fn load_restored_selection_paints(&mut self, loads: bool) {
        // Match standalone playback, which starts without a preceding command's defaults-only marker.
        self.defaults_only_ran = None;
        self.weight_given_back = None;
        self.inherit_new_art();
        if loads {
            self.load_selection_paints();
        }
    }

    /// Apply the selection filters and update the editing state of document `uid`.
    fn select_document_unwatched(&mut self, uid: u64, f: impl FnOnce(&Document, &mut Selection)) -> Result<()> {
        let menu = self.menu.clone();
        let follow_layer = !self.restoring_selection;
        let st = self.document_mut(uid).ok_or(EngineError::NoDocument)?;
        let before = st.selection.objects.clone();
        let new_art = st.selection.new_art.clone();
        let record = if st.selection_record().is_some() { st.selection_record.take() } else { None };
        let marked = st.selection.direction_handles.then(|| st.selection.clone());
        f(&st.doc, &mut st.selection);
        // Selecting what is selected already keeps the handles that Direction Handles shows.
        if let Some(marked) = &marked {
            st.selection.keep_direction_handles(marked);
        }
        if follow_layer {
            st.selection.pen_endpoint.0 = None;
        }
        // Objects this checked in the same document, kept in their order, with Lock Guides as it
        // was then and no art on a locked artboard to protect, need no check again: only the
        // objects after them are checked, by the rules `prune` and `deselect_hidden` apply to an
        // object.
        let settled = record.as_ref().is_some_and(|r| r.settled == Some(menu.guides_locked))
            && objects_only(&st.selection)
            && st.selection.new_art.is_empty()
            && st.doc.new_art.get().is_empty()
            && !st.doc.artboards.iter().any(|a| a.locked);
        if settled {
            let doc = &st.doc;
            let (kept, _) = kept_from(&before, &st.selection.objects);
            let tail = st.selection.objects.split_off(kept);
            st.selection.objects.extend(tail.into_iter().filter(|id| {
                doc.node(*id).is_some_and(|n| !n.is_ruler_guide() && !(menu.guides_locked && matches!(n.kind, NodeKind::Path { guide: true, .. })))
            }));
        } else {
            st.selection.prune(&st.doc);
            // Lock Guides locks the paths made into guides too (#1534), and Lock Slices and Hide
            // Slices keep the slices out, whatever selects them.
            deselect_hidden(&menu, &st.doc, &mut st.selection);
            // The art on a locked artboard can't be selected, whatever selects it, except new art
            // that was selected and still is.
            st.protect_locked_artboards(&before, &new_art, None);
        }
        st.record_selection(record, menu.guides_locked);
        // Explicit picks make their layer current. Automatic reselection keeps the drawing's
        // current layer and row highlights, even if only picks from another layer survive.
        if follow_layer {
            st.follow_selection_layer(&before);
        }
        st.revision += 1;
        st.selections = st.selections.wrapping_add(1);
        // Puppet Warp pins belong to the art they were placed on: another selection starts afresh.
        if st.doc.puppet.as_ref().is_some_and(|p| p.ids != st.selection.objects) {
            cmd::distortcmds::drop_puppet_pins(st);
        }
        Ok(())
    }

    // ---------- interactions (live drags) ----------

    pub(crate) fn clear_deferred_overlay_cache(&mut self) {
        self.deferred_overlay_cache = None;
    }

    /// The interaction's queued preview command, regardless of the preference at commit or overlay time.
    pub(crate) fn unapplied_interaction_preview(&self) -> Option<(String, Value)> {
        self.active().and_then(|d| {
            d.interaction
                .as_ref()
                // The public preview field also accepts deferred commands without a queue flag.
                // Applied direct commands are tracked separately and must never run twice.
                .filter(|it| it.preview_queued || (it.preview_commands.is_empty() && Arc::ptr_eq(&it.doc, &d.doc)))
                .and_then(|it| it.preview.clone())
        })
    }

    /// Keep `warning`, from an applied edit or from a preview that settling an interaction applied, for
    /// whatever collects such warnings now ([`Session::collect_settled_warnings`]). Nothing keeps it
    /// when nothing collects, so it is never reported with a later, unrelated command.
    pub(crate) fn note_settled_warning(&mut self, warning: &str) {
        if let Some(kept) = &mut self.settled_warnings
            && !kept.iter().any(|w| w == warning)
        {
            kept.push(warning.to_string());
        }
    }

    /// Collect a preview's individual warnings, falling back to its warning text.
    pub(crate) fn note_settled_preview_warnings(&mut self, reply: &Value) {
        for warning in Self::reply_warnings(reply) {
            self.note_settled_warning(warning);
        }
    }

    /// Read the warnings from `warningDetails`, skipping entries that are empty or are not text.
    /// Use `warning` when no entry remains.
    pub(crate) fn reply_warnings(reply: &Value) -> Vec<&str> {
        let details: Vec<_> =
            reply["warningDetails"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|warning| !warning.is_empty()).collect();
        if details.is_empty() { reply["warning"].as_str().into_iter().collect() } else { details }
    }

    /// Run `f`, and → its result with the warnings of the edits and of the previews that settling an
    /// interaction applied while it ran ([`Session::note_settled_warning`]). Warnings an outer `f`
    /// collects are kept for it.
    pub(crate) fn collect_settled_warnings<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> (R, Vec<String>) {
        let outer = self.settled_warnings.replace(Vec::new());
        let r = f(self);
        let settled = std::mem::replace(&mut self.settled_warnings, outer).unwrap_or_default();
        (r, settled)
    }

    /// Run `f`, the top-level command `id` with `params` from outside the tool (a panel, a menu
    /// item, an automation client), with the active document's tool drag set aside: the command
    /// runs on the document the drag started from and records its own undo step and journal entry.
    /// The drag then starts from what the command left, and its preview is applied again, so the
    /// next preview, the commit and a cancel keep the command's edit, and Undo takes back the drag's
    /// step before the command's. While the command runs, [`Session::in_interaction`] is false, so
    /// it updates Recent Colors and converts or remaps the new-art paints at once, as it does with
    /// no drag in progress.
    ///
    /// An interaction marked [`crate::Interaction::dialog`] is set aside the same way, except
    /// for a command that acts on the drawing on show ([`reads_preview`]). A save sets it aside
    /// only for a live dialog preview. An unmarked dialog preview stays on show during a save.
    /// In either case the save writes the preview's baseline and is journaled after pending file output.
    /// Outside commands that set aside the interaction use the shown selection with objects absent from the base
    /// document removed, and without a path whose selected anchors the preview renumbered. A selection of only preview
    /// objects becomes empty. The journal records that selection before the command, and records the dialog's own
    /// selection again when the command is refused or leaves that selection alone. A dialog's live preview set aside
    /// moves the Type tool's range to its characters in the base document first, when the frame it edits holds them all
    /// there, and gives new art the paints from before the preview. With New Art Has Basic Appearance off, when the
    /// preview selected other objects of the base document, new art takes their paints, as it does when the journal replays.
    /// The interaction stays as it is, and the command runs inside it, for an interaction a panel or
    /// another dialog began (it builds its preview from commands), for typing in progress
    /// ([`Session::edit`] keeps it as a step of its own), for the Quick Pen's own interaction
    /// (an edit made outside it ends the path it draws), and for a copy made with `object.transform` during a drag that
    /// copies (it copies the document as the drag's move left it), and for `document.patch`, which
    /// applies beneath the drag itself, keeping what the drag changed ([`Session::patch_beneath`]): set
    /// aside, the drag would move again what a patch wrote back as the drag had moved it. A command that settles,
    /// commits or cancels the interaction, or that hands the active tool actions to apply, gets it
    /// back first ([`Session::put_back_interaction`]), as it found it.
    pub(crate) fn outside_interaction(&mut self, id: &str, params: &Value, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        if cmd::typing_in_progress(self) {
            return f(self);
        }
        if id == cmd::patch::CMD {
            return self.patch_beneath(f);
        }
        let quick_pen = self.tool_id() == vectorcraft_tools::quickpen::ID;
        let new_art_settings = self.new_art_settings();
        let appearance_item = self.active_appearance_item.clone();
        let Some(st) = self.active_mut() else { return f(self) };
        let Some(it) = st.interaction.as_ref() else { return f(self) };
        let tool_edit = it.tool && !quick_pen;
        let outside_dialog = it.dialog && (!reads_preview(id) || (it.dialog_preview && saves_document(id)));
        if !(tool_edit || outside_dialog) {
            return f(self);
        }
        // A drag that copies: its latest preview, applied or held back by Real-time Drawing off, copies.
        let copying = it.preview.as_ref().is_some_and(|(c, p)| c == "object.transform" && p.get("copy").and_then(Value::as_bool) == Some(true));
        if copying && id == "object.transform" && params.get("copy").and_then(Value::as_bool) == Some(true) {
            return f(self);
        }
        let Some(mut interaction) = st.interaction.take() else { return f(self) };
        interaction.note_not_kept();
        let rollbacks = st.rollbacks;
        // The document and selection on show, when a preview changed them.
        let previewed = !Arc::ptr_eq(&st.doc, &interaction.doc) || st.selection != *interaction.selection;
        let shown = previewed.then(|| (st.doc.clone(), st.selection.clone()));
        let mut svg_source_targets = Vec::new();
        if previewed {
            let previous_next_id = st.doc.peek_next_id();
            if previous_next_id > interaction.doc.peek_next_id() {
                st.rollbacks += 1;
            }
            st.doc = interaction.doc.clone();
            svg_source_targets = st.take_freed_svg_source_targets(previous_next_id);
            if let Some((shown_doc, _)) = shown.as_ref().filter(|_| interaction.dialog) {
                shown_base_selection(&mut st.selection, shown_doc, &st.doc);
            } else {
                st.selection.clone_from(&interaction.selection);
            }
            st.revision += 1;
            cmd::globaledit::follow_history(st);
        }
        let new_type_shown = std::mem::replace(&mut st.new_type_attrs, interaction.new_type_attrs.clone());
        // The journal holds the dialog's base selection, so the command replays on the one it acts on.
        let reselect = (interaction.dialog && st.selection != *interaction.selection)
            .then(|| selection_steps(&st.selection, &interaction.selection, &st.doc, st.active_layer, &st.highlighted_rows()));
        let (uid, selections, state) = (st.uid, st.selections, crate::interaction::ViewState::of(st));
        let mut unmapped_text_range = false;
        if let Some((shown_doc, _)) = shown.as_ref().filter(|_| outside_dialog && interaction.dialog_preview)
            && let Some(story) = self.stored_text_place(&interaction, shown_doc)
        {
            if let Some(place) = self.text_place_in_editing_frame(&interaction.doc, story) {
                self.put_tool_text_place(place);
            } else {
                unmapped_text_range = story.1 != story.2;
            }
            interaction.text_place = self.tool_text_offsets().map(|now| (now, story));
        }
        let shown_paint = (outside_dialog && interaction.dialog_preview).then(|| self.take_off_preview_paints(&interaction)).flatten();
        // The steps of a preview can change new art's weight and leave the document as it is: a stroke at its lightest.
        let weight_set_aside =
            interaction.new_art_weight.is_some_and(|(before, after)| crate::history::turn_new_art_weight(&mut self.paint, after, before));
        if previewed
            && let Some(row) = interaction.active_appearance_item.as_ref()
            && row.before != row.after
            && appearance_item == row.after
        {
            self.active_appearance_item = row.before.clone();
        }
        let journaled = reselect.is_some();
        let journal_start = Some(self.journal.len());
        let undo_grouped = self.docs.iter().any(|d| d.uid == uid && d.undo_group.is_some());
        if previewed {
            self.sync_front_profiles();
        }
        if let Some(steps) = reselect {
            let loads = selection_steps_load_paints(&steps);
            let keep_paints = interaction.dialog_preview && self.prefs.new_art_basic;
            let (from, grouped) = (self.journal.len(), self.undo_group_docs());
            for (id, mut params) in steps {
                if keep_paints {
                    params[cmd::fileio::KEEP_NEW_ART_PAINTS] = Value::Bool(true);
                }
                self.journal.push((id, params));
            }
            self.journal_in_undo_groups(Some(uid), &grouped, from);
            if interaction.dialog_preview && !keep_paints {
                // A replay of these steps gives new art the paints of the objects they select.
                self.load_restored_selection_paints(loads);
            }
        }
        let paint = self.paint.clone();
        let field_editing = if interaction.dialog && interaction.field_preview && interaction.preview.is_none() {
            self.tool_options()["editing"].as_u64()
        } else {
            None
        };
        self.held_interaction = Some(Box::new(crate::HeldInteraction {
            uid,
            interaction,
            field_editing,
            shown,
            rollbacks,
            svg_source_targets,
            state,
            new_type_shown,
            appearance_item,
            paint,
            new_art_settings,
            shown_paint,
            weight_set_aside,
            journaled,
            journal_start,
            undo_grouped,
            refused: false,
            selections,
        }));
        let edits_range = matches!(id, "paint.setFill" | "paint.setStroke")
            && params.get("item").is_none()
            && !["id", "ids"].iter().any(|key| params.get(*key).is_some_and(|value| !value.is_null()))
            && params.get("defaultsOnly") != Some(&Value::Bool(true));
        let r =
            if unmapped_text_range && edits_range { Err(EngineError::Other(crate::tooling::TEXT_EDIT_OUTSIDE_ONE_FRAME.into())) } else { f(self) };
        if let Some(held) = self.held_interaction.as_mut().filter(|_| r.is_err()) {
            held.refused = true;
        }
        self.put_back_interaction();
        r
    }

    /// Gives new art the paints from before the previews of `it`, with those chosen since
    /// ([`crate::Interaction::last_preview_paint`]), and returns the ones on show. `None` when no preview is on show.
    fn take_off_preview_paints(&mut self, it: &crate::Interaction) -> Option<vectorcraft_tools::PaintDefaults> {
        let (before, left) = it.last_preview_paint.as_ref().filter(|_| it.preview.is_some())?;
        let mut paint = before.clone();
        take_changed_paints(&mut paint, left, &self.paint);
        Some(std::mem::replace(&mut self.paint, paint))
    }

    /// A live preview's document is on show again: follow its profiles and, when it is in front
    /// (`active`), give new art back the pattern that only that document has.
    fn sync_shown_preview(&mut self, active: bool) {
        if active {
            self.settle_new_art_patterns(true);
        }
        self.sync_front_profiles();
    }

    fn restore_drag_selection_paints(&mut self, uid: u64, it: &crate::Interaction, paint: &vectorcraft_tools::PaintDefaults) {
        // A selection command loaded the paints of the selection it made into the fill and stroke
        // proxies. The drag goes on with its own selection, so they show its paints again.
        if !it.dialog
            && self.paint != *paint
            && let Some(st) = self.active_mut().filter(|d| d.uid == uid && d.interaction.is_none())
        {
            let own = drag_selection(&it.selection, &st.doc);
            if st.selection != own {
                let made = std::mem::replace(&mut st.selection, own);
                self.inherit_new_art();
                self.load_selection_paints();
                if let Some(st) = self.active_mut() {
                    st.selection = made;
                }
            }
        }
    }

    /// Gives `start` the parts of `now` that differ from `was`; the parts that are the same keep
    /// `start`'s. The pattern lists every field, so a field added to `PaintDefaults` does not
    /// compile until it is handled here.
    fn take_paint_changes(
        start: &mut vectorcraft_tools::PaintDefaults,
        now: &vectorcraft_tools::PaintDefaults,
        was: &vectorcraft_tools::PaintDefaults,
    ) {
        let vectorcraft_tools::PaintDefaults {
            fill,
            stroke,
            places,
            stroke_width,
            appearance,
            opacity,
            blend,
            style,
            style_doc,
            inherited,
            patterns,
        } = now;
        // The same paint chosen with another place is a choice of that paint too.
        let filled = *fill != was.fill || places.fill != was.places.fill;
        let stroked = *stroke != was.stroke || places.stroke != was.places.stroke;
        start.patterns.take(patterns, &was.patterns, filled, stroked, *appearance != was.appearance);
        start.places.take(places, &was.places, filled, stroked);
        if filled {
            start.fill.clone_from(fill);
        }
        if stroked {
            start.stroke.clone_from(stroke);
        }
        if *stroke_width != was.stroke_width {
            start.stroke_width = *stroke_width;
        }
        if *appearance != was.appearance {
            start.appearance.clone_from(appearance);
        }
        if *opacity != was.opacity {
            start.opacity = *opacity;
        }
        if *blend != was.blend {
            start.blend = *blend;
        }
        if *style != was.style || *style_doc != was.style_doc {
            start.style.clone_from(style);
            start.style_doc = *style_doc;
        }
        if *inherited != was.inherited {
            start.inherited = *inherited;
        }
    }

    /// New Art Has Basic Appearance, the drawing mode and the Draw Inside target, which change how new art is drawn.
    fn new_art_settings(&self) -> (bool, crate::DrawMode, Option<NodeId>) {
        (self.prefs.new_art_basic, self.draw_mode, self.draw_inside)
    }

    /// Put back the interaction [`Session::outside_interaction`] set aside. When the command left
    /// the document and the selection as it found them, the preview on show before it is on show
    /// again, unless a dialog previews and the command changed the current layer, isolated group, paints for new art,
    /// New Art Has Basic Appearance, drawing mode or Draw Inside target.
    /// In every other case its undo baseline takes the document and gradient marks the command left,
    /// and a tool drag starts from that document and from its own selection, without the objects the command removed, hid or locked. The preview that
    /// Real-time Drawing showed is applied to it again. The warning or the error of that preview goes to
    /// the command's result ([`Session::note_settled_warning`]); a preview that fails leaves the
    /// interaction with nothing to commit. An interaction whose document the command closed ends,
    /// and so does one with anchors or segments selected on a path the command changed in more
    /// than a move, and a drag that names points by numbers the command changed ([`drag_numbers`]).
    /// When that drag joined a panel field's interaction that still shows the field's preview, only the
    /// drag ends. A document the command left an interaction of its own on keeps that one.
    /// A dialog adopts the command's paints and the selection it made, or keeps its own selection when the command left
    /// the one it was given alone ([`dialog_selection`]), and reruns its preview on its next pass.
    /// The Type tool's range in threaded type goes to the same characters in the document on show afterwards: its story
    /// positions are measured in the document the command left when the command moved the range, and a dialog's live
    /// preview on show again takes the range back to its characters there when the frame it edits holds them all.
    /// The preview of a panel field that runs outside commands as a dialog does is applied again at once. The field's
    /// interaction ends without a step when the command removes, hides or locks an object the preview names by `id` or
    /// in `ids`, or changes the story's frame list or the plain text of any frame. Before a preview, the field checks
    /// the story the Type tool is editing, or the stories of selected text if there is no active Type edit.
    pub(crate) fn put_back_interaction(&mut self) {
        let Some(held) = self.held_interaction.take() else {
            return;
        };
        let crate::HeldInteraction {
            uid,
            interaction: mut it,
            field_editing,
            shown,
            rollbacks,
            svg_source_targets,
            state,
            new_type_shown,
            appearance_item,
            paint,
            new_art_settings,
            shown_paint,
            weight_set_aside,
            journaled,
            journal_start,
            undo_grouped,
            refused,
            selections,
        } = *held;
        // A gesture of a plug-in's tool that the command ended leaves its selection and paints as they are.
        let gesture_ends = self.plugin_tool_gesture_outdated();
        if !gesture_ends {
            self.restore_drag_selection_paints(uid, &it, &paint);
        }
        // A change the command made to the new-art paints stays when the next preview or a cancel
        // puts back the paints the interaction began with (the Live Paint Bucket's colors). The
        // paints a preview took its new-art paints over from take the change as well.
        for start in std::iter::once(&mut it.paint).chain(it.inherited_preview_paint.as_mut()) {
            Self::take_paint_changes(start, &self.paint, &paint);
        }
        let active = self.active().is_some_and(|d| d.uid == uid);
        let gradient_marks = self.gradient_marks();
        let baseline_item = self.active_appearance_item.clone();
        let same_new_art_settings = self.new_art_settings() == new_art_settings;
        // Paints that the command chose for new art alone (`defaultsOnly`) stay when the dialog selects its objects again.
        // The dialog's later previews and a cancel keep them as well.
        let chosen = active && it.dialog && !refused && self.defaults_only_ran.is_some();
        it.used_defaults_only |= chosen;
        let text_place = self.active().filter(|_| active && shown.is_some() && it.dialog_preview).and_then(|st| self.stored_text_place(&it, &st.doc));
        let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid) else { return };
        if st.interaction.is_some() {
            return;
        }
        // A change the command made to the current layer, the highlighted rows or variable, or
        // isolation stays when the interaction is canceled.
        state.rebase(crate::interaction::ViewState::of(st), &mut it);
        let previewed = shown.is_some();
        // A command that was refused, or that did not set the selection, was given a dialog's selection on show without the
        // objects only the preview has. What a command that set it (Deselect) left stays.
        let selection_unset = it.dialog && (refused || st.selections == selections);
        let given = match shown.as_ref().filter(|_| selection_unset) {
            Some((shown_doc, selection)) => {
                let mut given = selection.clone();
                shown_base_selection(&mut given, shown_doc, &it.doc);
                given
            }
            None => (*it.selection).clone(),
        };
        let selection_as_given = st.selection == given;
        // A dialog previewed new art in the layer and the isolated group of before the command, and with the paints and
        // the settings of then.
        let new_art_alike = !it.dialog_preview || (same_new_art_settings && self.paint == paint && state.places_alike(st));
        if Arc::ptr_eq(&st.doc, &it.doc) && selection_as_given && new_art_alike && state.show_new_type(st, new_type_shown) {
            // The journal goes back to the dialog's base selection, as the preview on show again holds it.
            let keep_paints = self.prefs.new_art_basic || it.used_defaults_only;
            let back = (journaled && active).then(|| {
                let steps = selection_steps(&it.selection, &given, &st.doc, st.active_layer, &st.highlighted_rows());
                restoring_steps(steps, keep_paints)
            });
            if let Some((doc, selection)) = shown {
                st.doc = doc;
                it.resumed_rollbacks += st.rollbacks.saturating_sub(rollbacks);
                st.svg_source_targets.extend(svg_source_targets);
                st.selection = selection;
                st.revision += 1;
                cmd::globaledit::follow_history(st);
            }
            if let Some(paint) = shown_paint.filter(|_| active) {
                self.paint = paint;
            }
            if weight_set_aside && let Some((before, after)) = it.new_art_weight {
                crate::history::turn_new_art_weight(&mut self.paint, before, after);
            }
            let restore_item =
                previewed && active && it.active_appearance_item.as_ref().is_some_and(|row| row.before != row.after && baseline_item == row.before);
            st.interaction = Some(it);
            if restore_item {
                self.active_appearance_item = appearance_item;
            }
            if let Some(steps) = back {
                let (from, grouped) = (self.journal.len(), self.undo_group_docs());
                for step in steps {
                    self.journal.push(step);
                }
                self.journal_in_undo_groups(Some(uid), &grouped, from);
            }
            if previewed {
                if active && self.text_place_follows_preview() {
                    self.show_preview_text_place(text_place);
                }
                self.sync_shown_preview(active);
            }
            return;
        }
        let field = it.dialog && it.field_preview;
        let field_changed = field
            && match (&it.preview, field_editing) {
                (Some((_, params)), _) => field_target_changed(params, &it.doc, &st.doc),
                (None, Some(id)) => field_target_changed(&serde_json::json!({"id": id}), &it.doc, &st.doc),
                (None, None) => {
                    let ids: Vec<_> =
                        it.selection.objects.iter().filter(|&&id| matches!(it.doc.node(id).map(|n| &n.kind), Some(NodeKind::Text(_)))).collect();
                    field_target_changed(&serde_json::json!({"ids": ids}), &it.doc, &st.doc)
                }
            };
        // Path edits can change which points the drag's indices name, and text edits can change
        // which characters a field's byte offsets name. An invalid target ends the interaction.
        let numbers = drag_numbers(&*self.tool, self.tool_drag, &it, &it.doc, &it.selection, &st.doc, false);
        // A drag that joined a panel field's interaction ends alone: the field's preview names no renumbered point.
        let drag_ends_alone = numbers == DragNumbers::MovedUnderCaller;
        let ends = numbers == DragNumbers::Moved || (!drag_ends_alone && renumbered(&it.selection, &it.doc, &st.doc)) || field_changed;
        let kept_art = shown.as_ref().is_none_or(|(shown_doc, _)| Arc::ptr_eq(shown_doc, &it.doc));
        let text_place = text_place.filter(|&(frame, anchor, caret)| {
            let end = anchor.max(caret);
            let before = it.doc.story_text(frame);
            let after = st.doc.story_text(frame);
            before.as_bytes().get(..end).is_some_and(|prefix| after.as_bytes().get(..end) == Some(prefix))
        });
        self.journal_rebased_preview(&mut it, journal_start, (uid, undo_grouped, kept_art), false);
        self.restore_baseline_text_place(text_place);
        if ends {
            self.clear_deferred_overlay_cache();
            return;
        }
        it.tool_joined &= !drag_ends_alone;
        self.ended_gesture |= drag_ends_alone;
        let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid) else { return };
        let began = std::mem::replace(&mut it.doc, st.doc.clone());
        it.swatch_edits.clear();
        it.delivered_swatch_edits.clear();
        it.new_art_weight = None;
        it.repeater_last = None;
        it.suppress_subject = false;
        it.gradient_marks = gradient_marks;
        it.appearance_item_baseline = baseline_item;
        it.active_appearance_item = None;
        it.appearance_rows_changed = false;
        st.revision += 1;
        it.revision = st.revision;
        // The drag acts on the objects it began with: a selection the command made (a paste, a
        // duplicate, Select All) does not change what the drag moves. A dialog's preview acts on
        // the selection the command made, else on its own ([`dialog_selection`]), and its dialog previews again on
        // its next pass, from the values it shows then, so nothing is applied here. A panel field
        // ([`crate::Interaction::field_preview`]) waits for another value before it previews on its own, so this code
        // reapplies its last successful preview.
        let dragged = it.selection.clone();
        if it.dialog {
            it.selection = dialog_selection(&it.selection, &st.selection, &given, selection_unset, &st.doc);
            if !field {
                it.preview = None;
                it.preview_warn_on_snap = false;
                it.clear_preview_commands();
            }
        } else {
            // An unchanged selection keeps its `Arc`, by which a panel knows its own live preview.
            let kept = if gesture_ends { st.selection.clone() } else { drag_selection(&it.selection, &st.doc) };
            if kept != *it.selection {
                it.selection = Arc::new(kept);
            }
        }
        // The journal holds the selection the command left. The selection the drag or the dialog goes on with is
        // journaled after it, so its preview and the commands after it replay on the objects they act on.
        let keep_paints = self.prefs.new_art_basic || chosen;
        let reselect = (active && st.selection != *it.selection).then(|| {
            let steps = selection_steps(&it.selection, &st.selection, &st.doc, st.active_layer, &st.highlighted_rows());
            if it.dialog { restoring_steps(steps, keep_paints) } else { steps }
        });
        // Without basic or chosen paints for new art, a replay of these steps gives it the look of the dialog's objects. So
        // does a cancel.
        let inherits = it.dialog_preview && !keep_paints && reselect.is_some();
        it.used_defaults_only &= !inherits;
        if it.follows_tool() {
            it.tool_start_doc.get_or_insert_with(|| began.clone());
        }
        // The objects the drag's preview names leave out those the command removed, hid or locked.
        drop_lost_targets(&mut it, &began, &dragged);
        it.keep_preview_on_canvas();
        it.copies = None;
        it.move_box = std::sync::OnceLock::new();
        // With Real-time Drawing off a queued preview waits for the commit, as it did before the command. A field's
        // preview is applied again even when it left the document unchanged, since the command can change what it sets.
        // A gesture of a plug-in's tool ends when the command edited the document, so its preview is not applied to it.
        let again = it.preview_to_repeat().filter(|_| active && !gesture_ends && (previewed || (field && !it.preview_queued)));
        let tool_preview = it.tool_preview;
        // Without a preview to apply, the drag's own selection is on show, as a preview would leave
        // it before it acts.
        if again.is_none() && st.selection != *it.selection {
            st.selection.clone_from(&it.selection);
            st.revision += 1;
        }
        it.text_place = None;
        it.text_place_on_baseline = None;
        st.interaction = Some(it);
        self.restore_interaction_mesh_picks(uid);
        if let Some(steps) = reselect {
            let loads = selection_steps_load_paints(&steps);
            let (from, grouped) = (self.journal.len(), self.undo_group_docs());
            for step in steps {
                self.journal.push(step);
            }
            self.journal_in_undo_groups(Some(uid), &grouped, from);
            if inherits {
                self.load_restored_selection_paints(loads);
            } else if chosen {
                self.note_defaults_only();
            }
        }
        self.clear_deferred_overlay_cache();
        if let Some(((cmd, p), warn_on_snap)) = again {
            let count = self.preview_count;
            self.preview_again(&cmd, &p, warn_on_snap, tool_preview);
            // The field's gesture still holds the interaction's latest preview.
            if field {
                self.preview_count = count;
            }
        }
    }

    /// The commands run directly inside the interaction's preview ([`crate::Interaction::preview_commands`]) acted on a
    /// document that a command from outside the interaction replaced. They go into the journal at `journal_start`,
    /// before that command's selection steps and its own entry, with the preview they acted on, as one `command.batch`
    /// marked [`cmd::fileio::DISCARDED_PREVIEW`]: a replay runs them on the preview and then takes the preview off the
    /// document again, so what they did outside the document (a copy, a saved file) replays where it happened. The
    /// supplied interaction gives up its buffered commands. When journaling only the output before a save
    /// (`output_only`), the live interaction keeps the other commands and replay restores their session state.
    /// With no `journal_start` (the command took earlier entries of the document out of the journal, so the preview's
    /// own input is gone) they are dropped. When the document `uid` had an undo group open before the command
    /// (`grouped`) and still has one, the entry joins it, so canceling the group drops it with the edits it acted on.
    /// When the preview left the art as it was (`kept_art`), a save inside it dated the document under the preview, so
    /// the entry also carries [`cmd::fileio::PREVIEW_KEPT_ART`] and a replay keeps those dates.
    fn journal_rebased_preview(
        &mut self,
        it: &mut Interaction,
        journal_start: Option<usize>,
        (uid, grouped, kept_art): (u64, bool, bool),
        output_only: bool,
    ) {
        let mut direct = std::mem::take(&mut it.preview_commands);
        direct.retain(|(_, params)| params[cmd::fileio::PREVIEW_OUTPUT_RECORDED] != true);
        it.clear_preview_commands();
        let Some(journal_start) = journal_start.filter(|_| !direct.is_empty()) else { return };
        let preview = it.preview.clone().unwrap_or_else(|| direct.remove(0));
        let mut entry = preview_with_direct(preview, direct);
        if entry.0 != "command.batch" {
            entry = ("command.batch".into(), serde_json::json!({ "commands": [standalone_batch_step(entry)] }));
        }
        entry.1[cmd::fileio::DISCARDED_PREVIEW] = Value::Bool(true);
        if output_only {
            entry.1[cmd::fileio::PREVIEW_OUTPUT_ONLY] = Value::Bool(true);
        }
        if kept_art {
            entry.1[cmd::fileio::PREVIEW_KEPT_ART] = Value::Bool(true);
        }
        let last = self.journal.len();
        // Move the entries from `at` on one place later, and put the new one at `at`. The push can let the oldest
        // entries go, so `at` is taken after it.
        self.journal.push(entry.clone());
        let at = journal_start.min(last).max(self.journal.first_kept());
        for n in (at..last).rev() {
            if let Some(moved) = self.journal.get(n).cloned() {
                let moved_live = self.journal.take_live(n);
                let moved_art = self.journal.art(n).cloned();
                self.journal.replace(n + 1, moved);
                self.journal.set_live(n + 1, moved_live);
                if let Some(art) = moved_art {
                    self.journal.set_art(n + 1, art);
                }
            }
        }
        self.journal.replace(at, entry);
        // The open undo groups keep naming the same entries.
        for st in &mut self.docs {
            let Some(g) = st.undo_group.as_mut() else { continue };
            let moves = g.history_moves.iter_mut().map(|m| &mut m.entry);
            for n in g.journal.iter_mut().map(|(n, _)| n).chain(g.steps.iter_mut().map(|(n, _)| n)).chain(moves) {
                if *n >= at {
                    *n += 1;
                }
            }
            if grouped && st.uid == uid {
                let k = g.journal.partition_point(|&(n, _)| n < at);
                g.journal.insert(k, (at, None));
            }
        }
    }

    /// Record earlier file output from the active or held preview before journaling a save of the baseline.
    /// Replay the output without changing session state. Keep edits and export destinations in the interaction
    /// so a recorded action can repeat them. Journal replay skips file writes already recorded here and restores
    /// remembered settings for completed screen exports when replaying the remaining commands.
    /// An open undo group owns the output with the art it acted on.
    pub(super) fn journal_preview_output_before_save(&mut self, id: &str, at: &mut usize) {
        if !saves_document(id) {
            return;
        }
        let Some(st) = self.active.and_then(|i| self.docs.get_mut(i)) else { return };
        let held = self.held_interaction.as_mut().filter(|held| held.uid == st.uid && held.interaction.dialog_preview);
        let (it, start, grouped, rebase_at) = if let Some(held) = held {
            let Some(start) = held.journal_start else { return };
            (&mut held.interaction, start, held.undo_grouped, Some(&mut held.journal_start))
        } else {
            let Some(it) = st.interaction.as_mut().filter(|it| it.dialog_preview) else { return };
            (it, *at, st.undo_group.is_some(), None)
        };
        let written = &it.screen_exports_written;
        let Some(last) = it.preview_commands.iter().enumerate().rposition(|(index, step)| preview_file_output(step, written.contains(&index))) else {
            return;
        };
        let mut prefix = it.clone();
        prefix.preview_commands.truncate(last + 1);
        for (index, step) in it.preview_commands.iter_mut().enumerate().take(last + 1) {
            if !preview_file_output(step, written.contains(&index)) {
                continue;
            }
            let marker =
                if step.0 == "document.exportForScreens" { cmd::fileio::SCREEN_EXPORT_REMEMBER_ONLY } else { cmd::fileio::PREVIEW_OUTPUT_RECORDED };
            step.1[marker] = Value::Bool(true);
        }
        let uid = st.uid;
        // Replay the output on the preview's original selection, before the save's selection steps.
        // A later rebase of the held preview must follow the output batch so its inputs are still intact.
        if let Some(rebase_at) = rebase_at {
            *rebase_at = Some(start + 1);
        }
        // Any selection steps already belong to their undo groups. Skip them when noting the save.
        if start < *at {
            *at += 1;
        }
        self.journal_rebased_preview(&mut prefix, Some(start), (uid, grouped, false), true);
    }

    /// Cancel the active document's dialog preview, keeping journal entries for commands that read it, such as Copy.
    pub fn discard_dialog_preview(&mut self) -> Result<()> {
        let Some(st) = self.active() else { return Ok(()) };
        let Some(it) = st.interaction.as_ref().filter(|it| it.dialog_preview) else { return Ok(()) };
        if !it.preview_commands.is_empty() {
            let context = (st.uid, st.undo_group.is_some(), Arc::ptr_eq(&st.doc, &it.doc));
            // Cancel still needs the original commands to restore the preview's paint defaults.
            let mut journaled = it.clone();
            let start = self.journal.len();
            self.journal_rebased_preview(&mut journaled, Some(start), context, false);
        }
        self.cancel_interaction_with(false)
    }

    /// Runs a patch beneath the drag and refreshes a shown preview when its inputs change.
    fn patch_beneath(&mut self, f: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        let before = self.active().and_then(|st| {
            let it = st.interaction.as_ref().filter(|it| it.follows_tool())?;
            Some((it.id, it.doc.clone(), it.selection.clone(), st.doc.clone()))
        });
        let r = f(self);
        let Some((id, began, dragged, preview)) = before else { return r };
        self.journal_drag_selection(&began, &dragged);
        let shown = |it: &&Interaction| it.id == id && it.tool_preview && !it.preview_queued && !Arc::ptr_eq(&it.doc, &began);
        let Some(it) = self.active().and_then(|st| st.interaction.as_ref()).filter(shown) else { return r };
        if self.patch_preview_changed(it, &began, &dragged, &preview) || self.resize_bounds_changed() {
            self.repeat_patched_preview(&began, &dragged);
        }
        r
    }

    /// Checks for lost targets or changed canvas placement.
    fn patch_preview_changed(&self, it: &Interaction, began: &Document, dragged: &Selection, preview: &Document) -> bool {
        let Some((cmd, p)) = &it.preview else { return false };
        let edited = cmd::oncanvas::edited_objects(cmd, p, dragged);
        let guides = dragged.guides.iter().copied().filter(|_| tracks_drag_guides(cmd, p));
        if loses_editable(edited.into_iter().chain(guides), began, &it.doc) {
            return true;
        }
        let containers: Vec<_> = cmd::patch::changed_child_lists(began, preview).collect();
        let mut placed = cmd::oncanvas::edited_on_canvas(cmd, p, &it.selection);
        if self.draw_mode == DrawMode::Inside && !containers.is_empty() {
            // Draw Inside can create a clip group absent from the baseline.
            placed.extend(self.draw_inside);
        }
        placed.extend(containers);
        cmd::oncanvas::placed_anew(placed, began, &it.doc)
    }

    /// Records the remaining selection so the journal replays the drag on the same targets.
    fn journal_drag_selection(&mut self, began: &Document, dragged: &Selection) {
        let Some(st) = self.active() else { return };
        // A patch that ended the drag left its selection on show.
        let (doc, selection) = st.interaction.as_ref().map_or((&st.doc, &st.selection), |it| (&it.doc, &*it.selection));
        if !loses_editable(dragged.objects.iter().chain(&dragged.guides).copied(), began, doc) {
            return;
        }
        let mut replayed = dragged.clone();
        replayed.prune(doc);
        let steps = selection_steps(selection, &replayed, doc, st.active_layer, &st.highlighted_rows());
        let (uid, from, grouped) = (st.uid, self.journal.len(), self.undo_group_docs());
        // The patch skips loading basic paints but still runs appearance inheritance.
        for step in restoring_steps(steps, self.prefs.new_art_basic) {
            self.journal.push(step);
        }
        self.journal_in_undo_groups(Some(uid), &grouped, from);
    }

    /// Repeats the shown preview on the patched baseline or clears it if all targets are gone.
    fn repeat_patched_preview(&mut self, began: &Document, dragged: &Selection) {
        let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) else { return };
        it.keep_preview_on_canvas();
        let Some(((cmd, mut p), warn_on_snap)) = it.preview_to_repeat() else { return };
        let start = it.tool_start_doc.as_deref().unwrap_or(began);
        if drag_targets(&cmd, &mut p, start, &it.doc) && !selection_targets_lost(&cmd, &p, dragged, &it.selection) {
            self.preview_again(&cmd, &p, warn_on_snap, true);
            return;
        }
        // Queuing restores the baseline without applying the command.
        if let Err(e) = self.queue_tool_preview(cmd, p) {
            self.note_settled_warning(&e.to_string());
        }
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            clear_lost_preview(it);
        }
    }

    /// Marks the anchor that the Pen's `path.appendAnchor` added and selected as the Pen's own pick
    /// ([`Selection::pen_endpoint`]). Does nothing for another `cmd` or tool.
    pub(crate) fn mark_pen_endpoint(&mut self, cmd: &str) {
        if cmd != "path.appendAnchor" || self.tool.id() != "pen" {
            return;
        }
        if let Some(st) = self.active_mut() {
            st.selection.pen_endpoint.0 = st.selection.anchors.iter().next().and_then(|(&id, refs)| refs.first().map(|&anchor| (id, anchor)));
        }
    }

    /// Runs the preview `cmd` again on the document a command from outside the interaction left, and keeps its warning
    /// or error for that command's result. `tool_preview`: it is a preview of the tool's drag
    /// ([`crate::Interaction::tool_preview`]).
    fn preview_again(&mut self, cmd: &str, p: &Value, warn_on_snap: bool, tool_preview: bool) {
        let mut draft;
        let p = if cmd == "document.editSvgSource" && p.get("source").is_some() && p.get("recorded").is_some() {
            draft = p.clone();
            if let Some(params) = draft.as_object_mut() {
                params.remove("recorded");
            }
            &draft
        } else {
            p
        };
        match self.preview_with_snap_warning(cmd, p, warn_on_snap) {
            Ok(v) => {
                if tool_preview {
                    self.mark_pen_endpoint(cmd);
                }
                self.note_settled_preview_warnings(&v);
            }
            Err(e) => self.note_settled_warning(&e.to_string()),
        }
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.tool_preview = tool_preview;
        }
    }

    /// While a command from outside the tool runs: the interaction it set aside
    /// ([`Session::outside_interaction`]).
    pub(crate) fn holds_interaction(&self) -> bool {
        self.held_interaction.is_some()
    }

    /// [`Session::begin_interaction`] for a dialog or a panel that starts a preview → the warnings
    /// of the preview that keeping typing in progress applied, for its status bar.
    pub fn begin_interaction_warned(&mut self, label: &str) -> Result<Vec<String>> {
        let (r, settled) = self.collect_settled_warnings(|s| s.begin_interaction(label));
        r.map(|()| settled)
    }

    /// Keep typing in progress as one undo step, applying its edit first when the document does not
    /// hold it yet, and end the Type tool's typing session → the applied edit's warnings. Nothing
    /// changes when no typing is in progress.
    pub fn keep_typing(&mut self) -> Result<Vec<String>> {
        let (r, settled) = self.collect_settled_warnings(|s| if cmd::typing_in_progress(s) { cmd::settle_interaction(s) } else { Ok(()) });
        r.map(|()| settled)
    }

    /// Whether the active document has typing in progress that [`Session::keep_typing`] keeps.
    pub fn typing_in_progress(&self) -> bool {
        cmd::typing_in_progress(self)
    }

    pub fn begin_interaction(&mut self, label: &str) -> Result<()> {
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        if self.plugin_calls_open() {
            return Err(EngineError::PluginBusy);
        }
        // Typing in progress is kept first: a drag or a dialog's preview would otherwise start
        // from the snapshot taken before the typing, and drop it (#1881).
        if label != "Typing" && cmd::typing_in_progress(self) {
            cmd::settle_interaction(self)?;
        }
        // A command from outside the tool that begins an interaction during a drag joins the drag's.
        self.put_back_interaction();
        // An edit the tool computes on another thread (a Shape Builder merge) is applied first too,
        // so the snapshot the interaction previews from and goes back to holds it.
        if !self.in_interaction() {
            self.finish_tool_edit_later()?;
        }
        self.clear_deferred_overlay_cache();
        let paint = self.paint.clone();
        let gradient_marks = self.gradient_marks();
        let appearance_item_baseline = self.active_appearance_item.clone();
        let st = self.doc_mut()?;
        if st.interaction.is_some() {
            return Ok(());
        }
        static NEXT_INTERACTION_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        st.interaction = Some(Interaction {
            id: NEXT_INTERACTION_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            label: label.to_string(),
            swatch_edits: vec![],
            delivered_swatch_edits: vec![],
            effect: None,
            suppress_subject: false,
            own_centers: Default::default(),
            doc: st.doc.clone(),
            selection: Arc::new(st.selection.clone()),
            mesh_picks_before_drop: [None, None],
            active_appearance_item: None,
            preview_removed_point: None,
            appearance_item_baseline,
            appearance_rows_changed: false,
            symbol_entered: None,
            resumed_rollbacks: 0,
            kept_rollbacks: Arc::new(Interaction::NOT_KEPT.into()),
            revision: st.revision,
            preview: None,
            preview_request: None,
            preview_stroke_art: None,
            preview_warn_on_snap: false,
            preview_queued: false,
            tool_preview: false,
            tool_targets_lost: false,
            tool_start_doc: None,
            preview_commands: Vec::new(),
            origins: Vec::new(),
            replaced_effects: Vec::new(),
            preview_run: 0,
            screen_exports_written: Default::default(),
            preview_selection_changed: false,
            preview_defaults_only: false,
            tool: false,
            dialog: false,
            dialog_preview: false,
            over_dialog_preview: false,
            tool_joined: false,
            paint,
            used_defaults_only: false,
            preserve_paint_on_cancel: false,
            inherited_preview_paint: None,
            inherited_preview_paint_used: false,
            last_preview_paint: None,
            preview_paint: None,
            color_mode_paints: None,
            new_art_weight: None,
            tool_paints: false,
            deferred_color_mode: None,
            active_layer: st.active_layer,
            layer_rows: st.layer_rows.clone(),
            variables_highlight: st.variables_highlight.clone(),
            new_type_attrs: st.new_type_attrs.clone(),
            isolation: st.isolation,
            isolation_changes: st.isolation_changes,
            perspective_again: None,
            artboards_again: None,
            plane_placed: None,
            caps_lock: None,
            repeater_last: None,
            copies: None,
            preview_copied: false,
            copy_shown: false,
            move_box: std::sync::OnceLock::new(),
            keep_on_switch: false,
            field_preview: false,
            gradient_marks,
            shown_stop: None,
            text_place: None,
            text_place_on_baseline: None,
            rejected: None,
        });
        Ok(())
    }

    /// Counts each preview run or queued and each tool drag that begins or joins an interaction. A panel field's preview
    /// applied again after a command from outside it ([`Session::put_back_interaction`]) does not count.
    pub fn preview_count(&self) -> u64 {
        self.preview_count
    }

    /// Whether the preview `cmd` of a handle move, all of whose handles are on paths left out of it
    /// ([`shared_drag_handles`]), has params the command takes.
    fn check_unmoved_handles(&self, cmd: &str, params: &Value) -> Result<()> {
        let spec = cmd::find_command(cmd).ok_or_else(|| EngineError::UnknownCommand(cmd.into()))?;
        if !self.replaying {
            self.check_params(cmd, params)?;
        }
        let checked = crate::schemas::check(spec, params, self.replaying)?;
        cmd::check_handle_move(self, checked.as_ref().unwrap_or(params))
    }

    /// Re-apply `cmd` on top of the interaction snapshot (replacing the previous preview).
    pub fn preview(&mut self, cmd: &str, params: &Value) -> Result<Value> {
        self.preview_with_snap_warning(cmd, params, false)
    }

    /// Run the preview, keeping the Type tool's place in threaded type as byte positions in its story
    /// ([`Self::preview_text_place`]). During a dialog's live preview, the tool's anchor and caret move to those positions
    /// in the base document before the command runs ([`Self::move_dialog_text_place_to_base`]), and to them on show
    /// after it, when the frame it edits holds both there.
    fn preview_with_snap_warning(&mut self, cmd: &str, params: &Value, stored_snap_warning: bool) -> Result<Value> {
        self.put_back_interaction();
        let place = self.preview_text_place();
        let had_place = self.has_preview_text_place();
        self.move_dialog_text_place_to_base();
        let r = self.apply_preview(cmd, params, stored_snap_warning);
        if let Some(it) = self.active_mut().and_then(|st| {
            let shown = &st.doc;
            st.interaction.as_mut().filter(|it| Arc::ptr_eq(shown, &it.doc))
        }) {
            it.text_place = None;
            it.text_place_on_baseline = None;
            if had_place {
                self.restore_baseline_text_place(place);
            }
            return r;
        }
        self.show_preview_text_place(place);
        r
    }

    /// Puts back the new-art paints the next preview starts from, and returns the paints from before the previews that
    /// build on each other. A preview that starts from `start`, the interaction's paints or the inherited ones, begins a
    /// new run of them. `last` holds the paints before the run so far and those its last preview left: a field that no
    /// longer holds what that preview left was changed outside the previews. With `reorders_stops`, this preview or the
    /// last one gives a gradient's stops another order ([`cmd::gradient::reorders_stops`]), so this one starts from the
    /// paints before the run.
    fn start_preview_paint(
        &mut self,
        start: Option<&vectorcraft_tools::PaintDefaults>,
        last: Option<(vectorcraft_tools::PaintDefaults, vectorcraft_tools::PaintDefaults)>,
        reorders_stops: bool,
    ) -> vectorcraft_tools::PaintDefaults {
        if let Some(start) = start {
            self.paint.clone_from(start);
        } else if let Some((mut base, left)) = last {
            take_changed_paints(&mut base, &left, &self.paint);
            if reorders_stops {
                self.paint.clone_from(&base);
            }
            return base;
        }
        self.paint.clone()
    }

    fn apply_preview(&mut self, cmd: &str, params: &Value, stored_snap_warning: bool) -> Result<Value> {
        let copies = previews_copy(cmd, params);
        let (feeds_samples, by_tool) = (self.feeds_samples, self.in_tool_actions);
        self.preview_count += 1;
        #[cfg(test)]
        PREVIEWS.set(PREVIEWS.get() + 1);
        if self.script_running() {
            return Err(EngineError::Busy);
        }
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(self.active().map_or(crate::MAX_COORD, |st| st.doc.coord_limit()));
        self.journal_dropped_preview_commands();
        self.restore_preview_appearance_item();
        self.restore_preview_removed_point();
        let before_item = self.active_appearance_item.clone();
        // While the active tool paints with the chosen fill or stroke (the Live Paint Bucket, the
        // Shape Builder), paint previews of that kind change only the colors it paints with, so each
        // preview starts from the colors the interaction began with. The same applies to an
        // explicit default-only preview and to previews that follow it.
        let tool_paints = self.tool_paints(false) || self.tool_paints(true);
        let new_art_basic = self.prefs.new_art_basic;
        let discarded_swatches = self.active().and_then(|st| st.interaction.as_ref().map(|it| (st.uid, it.delivered_swatch_edits.clone())));
        self.take_back_new_art_weight();
        let (paint, restore_paint, reorders_stops, inherited, last_preview_paint, discarded_uid, freed_ids, discarded) = {
            let menu = self.menu.clone();
            let st = self.doc_mut()?;
            let Some(it) = &mut st.interaction else { return Err(EngineError::Other("no interaction in progress".into())) };
            // Undoing the previous preview counts as a change, so views redraw even when the command
            // below returns without an edit.
            let selection_changed = st.selection != *it.selection;
            if !Arc::ptr_eq(&st.doc, &it.doc) || selection_changed {
                st.revision += 1;
            }
            let undone = std::mem::replace(&mut st.doc, it.doc.clone());
            let freed_ids = undone.peek_next_id() > it.doc.peek_next_id();
            let discarded = !Arc::ptr_eq(&undone, &it.doc);
            let isolation = it.isolation;
            let isolation_changes = it.isolation_changes;
            // A batch, or a preview that changed the new-art paints (a pattern rename), started from
            // the paints the interaction began with.
            it.used_defaults_only |= cmd::asks_defaults_only(cmd, params);
            it.preserve_paint_on_cancel |= cmd == "addon.document.floodFillArtboards";
            it.tool_paints |= tool_paints;
            let restore_paint = it.tool_paints
                || cmd == "command.batch"
                || it.used_defaults_only
                || it.preview.iter().chain(&it.preview_commands).any(|(id, p)| id == "command.batch" || cmd::asks_defaults_only(id, p))
                || it.color_mode_paints.is_some()
                || (!new_art_basic
                    && it.selection.is_empty()
                    && (it.preview.is_some() || !it.preview_commands.is_empty())
                    && cmd.starts_with("paint."));
            let paint = it.paint.clone();
            let reorders_stops = cmd::gradient::reorders_stops(cmd, params) || it.preview.iter().any(|(id, p)| cmd::gradient::reorders_stops(id, p));
            let last_preview_paint = it.last_preview_paint.take().filter(|_| it.preview.is_some());
            // A preview that took the new-art paints from the art it drew puts back the paints it
            // started from, which an earlier paint preview may have set.
            let inherited = it.inherited_preview_paint.take();
            it.swatch_edits.clear();
            it.delivered_swatch_edits.clear();
            it.preview_paint = None;
            it.color_mode_paints = None;
            it.deferred_color_mode = None;
            it.plane_placed = None;
            it.perspective_again = None;
            it.artboards_again = None;
            it.repeater_last = None;
            // The effect, row remaps and subject suppression belong to this preview, not the discarded one.
            it.effect = None;
            it.suppress_subject = false;
            it.appearance_rows_changed = false;
            st.new_type_attrs.clone_from(&it.new_type_attrs);
            if selection_changed {
                st.selection.clone_from(&it.selection);
            }
            // Guides locked and slices locked or hidden during the interaction stay deselected,
            // even when the preview fails.
            deselect_hidden(&menu, &st.doc, &mut st.selection);
            // Restore scope with the previous preview, including an edit-driven exit whose root
            // survived as a cut piece or a Shaper source.
            st.restore_isolation(isolation, &undone, isolation_changes);
            cmd::globaledit::follow_history(st);
            st.take_freed_svg_source_targets(undone.peek_next_id());
            (paint, restore_paint, reorders_stops, inherited, last_preview_paint, st.uid, freed_ids, discarded)
        };
        self.restore_interaction_mesh_picks(discarded_uid);
        if let Some((uid, edits)) = discarded_swatches {
            self.deliver_swatch_changes(uid, &edits, Delivery::Undo);
        }
        let base = self.start_preview_paint(restore_paint.then_some(&paint).or(inherited.as_ref()), last_preview_paint, reorders_stops);
        self.pending_paint = None;
        // The previous preview's Assign Profile is undone with it.
        self.sync_front_profiles();
        cmd::compositefonts::sync(self);
        let filtered = self.active().and_then(|st| shared_drag_handles(cmd, params, st, self.menu.guides_locked));
        let no_handles = filtered.as_ref().is_some_and(|p| p["handles"].as_array().is_some_and(Vec::is_empty));
        // With no handle left the command does not run, so what it refuses in the params is refused here.
        let unmoved = no_handles.then(|| self.check_unmoved_handles(cmd, params));
        let params = filtered.as_ref().unwrap_or(params);
        let (rw, rewrite_error) = if cmd == "prefs.import" {
            // The journal records a preview with the commands run inside it as one `command.batch`, which refuses this
            // step. The refusal fails the preview as any other error does.
            (None, Some(cmd::bad(cmd, "`prefs.import` runs on its own, not as a preview")))
        } else if let Some((c, p)) = cmd::distortcmds::perspective_rewrite(self, cmd, params) {
            (Some((c, p, false, None)), None)
        } else {
            match cmd::bounds_rewrite(self, cmd, params) {
                Ok(rw) => (rw, None),
                Err(error) => (None, Some(error)),
            }
        };
        let request = (rw.is_some() && cmd == "object.setBounds").then(|| (cmd.to_string(), params.clone()));
        let (cmd, params, warn_on_snap, flat_warning) =
            rw.as_ref().map_or((cmd, params, stored_snap_warning, None), |(c, p, warn, flat)| (c.as_str(), p, *warn, *flat));
        // A selected object's converted appearance must not replace the current paints while
        // this tentative color-mode preview is still cancellable.
        let color_mode_paint = matches!(cmd, "file.documentColorMode" | "object.convertDocumentColorMode").then(|| self.paint.clone());
        // The command that this preview runs in, if any, keeps what its own steps replaced.
        let replaced_before = self.replaced_effects.len();
        let outer = std::mem::replace(&mut self.previewing, true);
        let rewrite_failed = rewrite_error.is_some();
        let r = if let Some(error) = rewrite_error {
            Err(error)
        } else if let Some(checked) = unmoved {
            checked.and_then(|()| cmd::ok())
        } else if warn_on_snap {
            self.execute_with(cmd, params, |s, _, p| cmd::transform_with_snap_warning(s, p, true))
        } else {
            self.execute(cmd, params)
        };
        let r = r.map(|mut reply| {
            cmd::add_flat_warning(&mut reply, flat_warning);
            reply
        });
        self.previewing = outer;
        // A step inside a batch that changed only the defaults counts as well.
        let ran_defaults_only = !rewrite_failed && self.defaults_only_ran.is_some();
        if let Some(paint) = color_mode_paint {
            self.paint = paint;
        }
        // A batch's resolved steps replace its input array; ordinary noted parameters keep
        // explicit caller values, which would discard the artboards the batch filled in.
        let resolved_steps = if cmd == "command.batch" { self.journal_note.get("commands").cloned() } else { None };
        let resolved_svg_base = if cmd == "document.editSvgSource" { self.journal_note.remove("baseSource") } else { None };
        let mut params = self.noted(params);
        if let Some(commands) = resolved_steps {
            params["commands"] = commands;
        }
        if let Some(base) = resolved_svg_base {
            params["baseSource"] = base;
        }
        let batch_paint = (r.is_ok() && cmd == "command.batch").then(|| self.paint.clone());
        // A failed preview leaves the document at the snapshot, so the new-art paints that earlier
        // previews changed (a `paint.*` preview with nothing selected) go back to the paints from
        // before them as well. A change made outside the previews stays.
        if r.is_err() {
            self.paint.clone_from(&base);
        }
        let after_paint = r.is_ok().then(|| (base, self.paint.clone()));
        let after_item = self.active_appearance_item.clone();
        let origins = self.take_preview_origins(cmd, &params);
        let replaced_effects = self.replaced_effects.split_off(replaced_before);
        // A preview advances rollbacks when it discards an earlier preview that allocated node IDs, or
        // fails after discarding an earlier preview's document change, even when the command activates
        // another document.
        if let Some(st) = self.docs.iter_mut().find(|d| d.uid == discarded_uid)
            && (freed_ids || (r.is_err() && discarded))
        {
            st.rollbacks += 1;
        }
        let st = self.doc_mut()?;
        if let Some(it) = &mut st.interaction {
            // Keep this preview's row snapshots independent of the undo baseline.
            it.active_appearance_item = Some(crate::interaction::PreviewAppearanceItem { before: before_item, after: after_item });
            it.used_defaults_only |= ran_defaults_only;
            // A width point dropped onto the same half of another leaves the profile as it was, and a
            // perspective plane with no objects on it moves alone: neither shows a copy.
            it.preview_copied = copies
                && !Arc::ptr_eq(&st.doc, &it.doc)
                && r.as_ref().is_ok_and(|reply| cmd != "perspective.plane.move" || reply["ids"].as_array().is_some_and(|ids| !ids.is_empty()));
            it.copy_shown |= it.preview_copied && !feeds_samples;
            // A failed preview leaves the document at the snapshot, so nothing is left to commit
            // (not even an earlier successful preview, which the reset above already undid).
            // If it was rejected for leaving the drawing area, record the error so committing the
            // drag alerts the user instead of silently dropping it.
            it.preview = r
                .as_ref()
                .ok()
                .filter(|result| !no_handles && !crate::command_sets::svg_source_unchanged(cmd, result))
                .map(|_| (cmd.to_string(), params));
            it.preview_request = request.filter(|_| it.preview.is_some());
            it.preview_stroke_art = r.as_ref().ok().and_then(|result| cmd::actionstudio::stroke_art(cmd, result));
            it.preview_warn_on_snap = it.preview.is_some() && warn_on_snap;
            it.preview_queued = false;
            it.tool_preview = by_tool;
            it.clear_preview_commands();
            it.note_preview_origins(origins);
            it.replaced_effects = replaced_effects;
            if r.is_err() {
                it.swatch_edits.clear();
                it.delivered_swatch_edits.clear();
                it.new_art_weight = None;
                it.rejected = r.as_ref().err().map(|e| e.to_string()).filter(|m| m == crate::interaction::OFF_DRAWING_AREA_ERR);
            } else {
                it.rejected = None;
            }
            it.last_preview_paint = after_paint;
            // After a failed preview a cancel still puts back the paints the interaction began with.
            if r.is_err() && !restore_paint && it.inherited_preview_paint.is_none() {
                it.inherited_preview_paint.clone_from(&inherited);
            }
            if r.is_ok() && !restore_paint && inherited.is_some() {
                it.inherited_preview_paint_used = true;
            }
            if it.color_mode_paints.is_some() {
                it.preview_paint = batch_paint.clone();
            }
        }
        if batch_paint.is_some() && self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.preview_paint.is_some()) {
            self.paint = paint;
        }
        if r.is_err() {
            self.restore_interaction_mesh_picks(discarded_uid);
        }
        r
    }

    /// The origins that the preview `cmd`, which just ran with `params`, gave for the Action Studio list. They
    /// are kept while recording is paused too, as it can be on again when the preview is committed.
    fn take_preview_origins(&mut self, cmd: &str, params: &Value) -> cmd::actionstudio::StepOrigins {
        let steps = std::mem::take(&mut self.step_origins);
        if cmd == "command.batch" { steps } else { cmd::actionstudio::take_origin(self, cmd, params).map(|origin| (0, origin)).into_iter().collect() }
    }

    pub fn commit_interaction(&mut self) -> Result<()> {
        // The interaction is taken below, so its starting state is read first: the commit is what
        // the previews that came before it changed.
        let before = (self.depth == 0).then(|| self.active().and_then(|st| st.interaction.as_ref().map(|it| st.layers_view_before(it)))).flatten();
        // Plug-in events wait for an open interaction only: a commit with none open ends nothing.
        let open = self.in_interaction() || self.holds_interaction();
        let r = self.commit_interaction_unwatched();
        if let Some(before) = before {
            self.reveal_since(&before);
        }
        if r.is_ok() && open {
            self.plugin_events_interaction_ended();
        }
        r
    }

    /// Restore the opening selection unless a command changed or explicitly replaced the preview selection.
    fn restore_drawing_preview_selection(&mut self) -> Result<()> {
        if self.prefs.select_newly_drawn_objects {
            return Ok(());
        }
        let Some(st) = self.active() else { return Ok(()) };
        let Some(it) = st.interaction.as_ref().filter(|it| it.tool_joined && !it.preview_commands.is_empty() && !it.preview_selection_changed) else {
            return Ok(());
        };
        if it.preview_commands.iter().any(|(id, params)| match id.as_str() {
            "select.set" | "select.storedPath" | "select.none" | "select.allOnArtboard" => true,
            // Select All of the text being edited, `editing: true`, leaves the art selection as it is.
            "select.all" => params["editing"] != true,
            "select.typePath" | "select.anchors" | "select.segments" | "select.sharedPoints" => params["mode"].is_null() || params["mode"] == "set",
            "select.anchorsMany" => {
                params["mode"] == "set"
                    || (params["mode"].is_null() && params["add"] != true)
                    || (params["mode"] == "replace" && params["items"].as_array().is_some_and(|items| !items.is_empty()))
            }
            _ => false,
        }) {
            return Ok(());
        }
        let Some((command, params)) = &it.preview else { return Ok(()) };
        if !crate::tooling::is_drawing_preview(command, params) {
            return Ok(());
        }
        let mut opening = (*it.selection).clone();
        cmd::create::drop_reshaped_picks(&mut opening, &it.doc, &st.doc);
        let (uid, made) = (st.uid, st.selection.clone());
        let keep_paints = it.preview_defaults_only;
        self.restore_selection(uid, opening)?;
        let st = self.doc_mut()?;
        if st.selection == made {
            return Ok(());
        }
        let mut steps = object_steps(&st.selection, &st.doc);
        if let Some((_, params)) = steps.first_mut().filter(|(id, _)| matches!(id.as_str(), "select.set" | "select.typePath")) {
            params[cmd::select::CLEAR_MISSING_SELECTION] = Value::Bool(true);
        } else {
            // A specialized target may be unavailable on replay. Drop the preview selection
            // before trying it, without loading ordinary object paints.
            steps.insert(0, ("select.set".into(), serde_json::json!({ "ids": [], (cmd::select::RESTORE_NEW_ART_ONLY): true })));
        }
        let loads = selection_steps_load_paints(&steps);
        if let Some(it) = &mut st.interaction {
            it.preview_commands.extend(steps.into_iter().map(|(id, mut p)| {
                p[cmd::fileio::RESTORED_SELECTION] = Value::Bool(true);
                if keep_paints {
                    p[cmd::fileio::KEEP_NEW_ART_PAINTS] = Value::Bool(true);
                }
                (id, p)
            }));
        }
        if keep_paints {
            self.note_defaults_only();
        } else {
            self.load_restored_selection_paints(loads);
        }
        Ok(())
    }

    /// Gives new art the stroke weight it had before the weight steps of the interaction in progress, which are
    /// discarded, while it has the weight they gave it.
    fn take_back_new_art_weight(&mut self) {
        let step = self.active_mut().and_then(|st| st.interaction.as_mut()).and_then(|it| it.new_art_weight.take());
        if let Some((before, after)) = step {
            crate::history::turn_new_art_weight(&mut self.paint, after, before);
        }
    }

    fn commit_interaction_unwatched(&mut self) -> Result<()> {
        self.clear_deferred_overlay_cache();
        self.decoded_images.empty();
        self.put_back_interaction();
        let field_preview = self.field_preview_open();
        if let Some(paint) = self.active().and_then(|st| st.interaction.as_ref()).and_then(|it| it.preview_paint.clone()) {
            self.paint = paint;
        }
        // A failed last preview leaves nothing to commit, so the paints an earlier preview set go too.
        if let Some(paint) = self
            .active()
            .and_then(|st| st.interaction.as_ref())
            .filter(|it| {
                it.preview.is_none() && it.preview_commands.is_empty() && (it.inherited_preview_paint.is_some() || it.inherited_preview_paint_used)
            })
            .map(|it| it.paint.clone())
        {
            self.paint = paint;
        }
        self.remember_pending_paint();
        cmd::colormgmt::commit_new_art_colors(self)?;
        self.restore_drawing_preview_selection()?;
        // The weight steps previewed give new art their weight now, before what it takes from the selection.
        if let Some((before, after)) = self.active().and_then(|st| st.interaction.as_ref()).and_then(|it| it.new_art_weight)
            && crate::history::turn_new_art_weight(&mut self.paint, before, after)
        {
            self.inherit_new_art();
        }
        let text_place =
            self.active().filter(|_| self.text_place_follows_preview()).and_then(|st| self.stored_text_place(st.interaction.as_ref()?, &st.doc));
        self.restore_baseline_text_place(text_place);
        let paint = self.paint.clone();
        let plugin_tool = vectorcraft_tools::plugin_tool::plugin_id(self.tool.id()).is_some();
        let st = self.doc_mut()?;
        let Some(mut it) = st.interaction.take() else { return Ok(()) };
        if let Some(err) = it.rejected.take() {
            return Err(EngineError::Other(err));
        }
        let mut direct = std::mem::take(&mut it.preview_commands);
        let Some(preview) = it.preview.take().or_else(|| (!direct.is_empty()).then(|| direct.remove(0))) else {
            it.note_not_kept();
            st.history.follow_current(&st.doc);
            st.note_edit_after_entry(&it.doc);
            st.history.join_swatch_edits(it.swatch_edits);
            return Ok(());
        };
        if let Some((_, after)) = &mut it.color_mode_paints {
            after.clone_from(&paint);
        }
        // Only tentative preview edits still need delivery; later command edits were delivered immediately.
        let swatch_edits: Vec<_> =
            it.swatch_edits.iter().take(it.swatch_edits.len().saturating_sub(it.delivered_swatch_edits.len())).cloned().collect();
        let uid = st.uid;
        let perspective_again = it.perspective_again.take();
        let artboards_again = it.artboards_again.take();
        let plane_placed = it.plane_placed;
        let repeater_last = it.repeater_last.take();
        let plugin_gesture = it.tool && plugin_tool;
        let by_tool = it.tool_preview;
        // Alt pressed or released during a drag of objects, of objects in perspective, of ruler guides
        // or of a width point's center turns a move into a copy or back: name it for what it did in
        // the end.
        match (it.label.as_str(), preview.0.as_str(), previews_copy(&preview.0, &preview.1)) {
            ("Move", "object.transform", true) if !plugin_gesture => it.label = "Copy".into(),
            ("Copy", "object.transform", false) if !plugin_gesture => it.label = "Move".into(),
            ("Move in Perspective", "perspective.move", true) => it.label = "Copy in Perspective".into(),
            ("Copy in Perspective", "perspective.move", false) => it.label = "Move in Perspective".into(),
            ("Move Guide", "guide.move", true) => it.label = "Copy Guide".into(),
            ("Copy Guide", "guide.move", false) => it.label = "Move Guide".into(),
            ("Width Point", "stroke.widthPoint.copy", _) => it.label = "Copy Width Point".into(),
            ("Copy Width Point", "stroke.widthPoint.set", _) => it.label = "Width Point".into(),
            // The dialog's Direction can change after its first preview.
            ("Group by Row" | "Group by Column", "addon.arrange.groupRows", _) => {
                it.label = if preview.1["direction"] == "column" { "Group by Column" } else { "Group by Row" }.into();
            }
            ("Rotate", "object.rotateBoundingBox", _) => it.label = "Rotate Bounding Box".into(),
            _ => {}
        }
        // The preview can set repeat values even if settling drops its undo step.
        // History keeps its previous Transform Again value when no step is recorded.
        let preview_replaced_doc = !Arc::ptr_eq(&it.doc, &st.doc);
        st.settle_unchanged_interaction(&it);
        let edited = !Arc::ptr_eq(&it.doc, &st.doc);
        let art_before = [(crate::action_art::document_of(st), it.doc.peek_next_id())];
        // How far a drag of direct-selected anchors moved them (`path.moveAnchors`).
        let moved = craft_geom::Vec2::new(
            preview.1.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
            preview.1.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
        );
        let stroke_before = cmd::actionstudio::StrokeSelectionSnapshot::capture(st, &it.doc, &it.selection, &preview.0);
        let stroke_art = it.preview_stroke_art;
        let origins = std::mem::take(&mut it.origins);
        let replaced_effects = std::mem::take(&mut it.replaced_effects);
        st.keep_interaction(it);
        // The drag drew an object on, or attached one to, the plane Automatic Plane Positioning
        // held: the plane is back in its place now, as view state (undoing the drag holds it again).
        // A point held again by an inference during the drag stays held.
        if plane_placed.is_some() && vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&st.doc).inferred == plane_placed {
            vectorcraft_tools::distort::perspective::PerspectiveGrid::end_positioning(Arc::make_mut(&mut st.doc));
            st.revision += 1;
        }
        let transform = if preview.0 == "object.transform" && preview_replaced_doc {
            committed_matrix_transform(&preview.1)
        } else if preview.0 == "path.moveAnchors"
            && preview_replaced_doc
            && (moved.x != 0.0 || moved.y != 0.0)
            && preview.1.get("meshPoints").and_then(Value::as_array).is_none_or(Vec::is_empty)
        {
            // A drag of direct-selected anchors (from an anchor, or from a fill with anchors
            // selected): Transform Again moves the selected anchors and the objects selected whole
            // by the same distance. A drag that ends where it began leaves the last transform, and so
            // does one that moved mesh points, whose meshes Transform Again would move whole. An empty
            // list names none, also when the drag left out meshes that were locked during it.
            let mut options = serde_json::json!({ "copy": false });
            for key in ["patterns", "interpolate", "drawn"] {
                if let Some(v) = preview.1.get(key) {
                    options[key] = v.clone();
                }
            }
            // The drag of a shape took points of its neighbors along, and so does Transform Again.
            cmd::repeat_neighbors(&st.doc, &st.selection, &preview.1, &mut options);
            Some(LastTransform::Matrix(craft_geom::Affine::translate(moved), options))
        } else if preview.0 == "object.transformEach" && preview_replaced_doc {
            Some(LastTransform::Each(cmd::menucmds::repeated_each_params(&preview.1, st.doc.coord_limit())))
        } else if cmd::repeats_artboards(&preview.0) && preview_replaced_doc {
            artboards_again.map(|again| LastTransform::Artboards(Box::new(again)))
        } else {
            None
        };
        let repeat_preview_transform = (preview.0 == "object.transform" || cmd::repeats_artboards(&preview.0)) && transform.is_some();
        if transform.is_some() || perspective_again.is_some() {
            crate::history::TransformAgain::record(st, edited, transform, perspective_again);
        }
        if preview_replaced_doc && repeater_last.is_some() {
            self.repeater_last = repeater_last;
        }
        self.deliver_swatch_changes(uid, &swatch_edits, Delivery::Commit);
        self.unwatch_effects(&replaced_effects);
        let (doc, journal, grouped) = (self.active().map(|d| d.uid), self.journal.len(), self.undo_group_docs());
        let mut entry = preview_with_direct(preview, direct);
        if repeat_preview_transform && entry.0 == "command.batch" {
            entry.1[cmd::fileio::REPEAT_COMMITTED_TRANSFORM] = Value::Bool(true);
        }
        let deselected = entry.0 == "select.none"
            || (entry.0 == "command.batch"
                && entry.1["commands"].as_array().is_some_and(|steps| steps.iter().any(|step| step["command"] == "select.none")));
        self.note_shape_drawn(&entry.0, &entry.1);
        self.journal.push(entry.clone());
        self.note_entry_art(&art_before, journal);
        // The Action Studio list records the committed edit too: the journal block in
        // `execute` was skipped while the preview's interaction was open.
        let outer = self.set_drawn_by_hand(self.drawn_by_hand | by_tool);
        self.step_origins = origins;
        let live = self.record_action_studio_after(&entry.0, &entry.1, stroke_before, stroke_art, &art_before, Vec::new());
        self.set_drawn_by_hand(outer);
        self.keep_take_back(live);
        self.journal_in_undo_groups(doc, &grouped, journal);
        if self.depth == 0 {
            self.trim_histories();
        }
        if deselected {
            self.notify_deselection();
        }
        self.keep_crop_box_for_selected();
        if self.tool_hears_commits() || (edited && field_preview) {
            self.after_command(None);
        }
        Ok(())
    }

    /// Remember the paint a live preview applied (as its interaction is kept).
    pub(crate) fn remember_pending_paint(&mut self) {
        if let Some(p) = self.pending_paint.take() {
            self.remember_paint_now(&p);
        }
    }

    fn restore_preview_appearance_item(&mut self) {
        let changed = self.active_mut().and_then(|st| st.interaction.as_mut()).and_then(|it| it.active_appearance_item.take());
        if let Some(changed) = changed
            && self.active_appearance_item == changed.after
        {
            self.active_appearance_item = changed.before;
        }
    }

    /// Select the freeform point that the preview on show removed again, as that preview is about to be undone. A
    /// selection made since stays.
    fn restore_preview_removed_point(&mut self) {
        let changed = self.active_mut().and_then(|st| st.interaction.as_mut()).and_then(|it| it.preview_removed_point.take());
        if let Some(changed) = changed
            && self.freeform_point == changed.after
        {
            self.freeform_point = changed.before;
        }
    }

    /// Journal the commands run directly in the active document's preview that a cancel or the next
    /// preview drops, after the preview they ran on, as one `command.batch` with `discard: true`: a
    /// replay runs them on that preview and cancels them, so it keeps what they changed outside the
    /// document (the clipboard), as the live session does. File output that a save journaled before
    /// itself ([`Session::journal_preview_output_before_save`]) is left out, so a replay does not write
    /// it over the saved file. Only a top-level cancel or preview journals.
    pub(crate) fn journal_dropped_preview_commands(&mut self) {
        if self.depth != 0 {
            return;
        }
        let Some(it) = self.active().and_then(|st| st.interaction.as_ref()) else { return };
        let unrecorded = it.preview_commands.iter().filter(|(_, params)| params[cmd::fileio::PREVIEW_OUTPUT_RECORDED] != true);
        let commands: Vec<_> = unrecorded.map(|(command, params)| serde_json::json!({ "command": command, "params": params })).collect();
        if commands.is_empty() {
            return;
        }
        let mut entry = serde_json::json!({ "label": it.label, "discard": true, "commands": commands });
        if let Some((command, params)) = it.preview.as_ref().filter(|_| !it.preview_queued) {
            entry["preview"] = serde_json::json!({ "command": command, "params": params });
        }
        let (from, uid) = (self.journal.len(), self.active().map(|st| st.uid));
        self.journal.push(("command.batch".into(), entry));
        // An open undo group of the document takes the entry as it takes a command run on its own,
        // so canceling a group with an edit drops it, as it drops a Copy run in the group. The entry
        // edits no document, so the groups of other documents do not take it.
        let grouped = self.undo_group_docs();
        self.journal_in_undo_groups(uid, &grouped, from);
    }

    /// Cancel a dialog's live preview on a press or before a tool begins an edit, even if the preview failed.
    /// Keep the shown selection restricted to the confirmed document ([`shown_base_selection`]).
    /// Return whether a preview was canceled so the dialog can wait for the gesture and edit to end.
    pub(crate) fn leave_dialog_preview(&mut self) -> Result<bool> {
        if self.previewing || !self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog_preview) {
            return Ok(false);
        }
        self.cancel_dialog_preview_for_tool()?;
        Ok(true)
    }

    /// Take the preview off, journal the restored selection, and load its paints before the tool acts.
    pub(crate) fn cancel_dialog_preview_for_tool(&mut self) -> Result<()> {
        let st = self.doc()?;
        let (shown, mut selection) = (st.doc.clone(), st.selection.clone());
        self.discard_dialog_preview()?;
        let st = self.doc_mut()?;
        shown_base_selection(&mut selection, &shown, &st.doc);
        if st.selection == selection {
            return Ok(());
        }
        let steps = selection_steps(&selection, &st.selection, &st.doc, st.active_layer, &st.highlighted_rows());
        let loads = selection_steps_load_paints(&steps);
        st.selection = selection;
        st.selections = st.selections.wrapping_add(1);
        let uid = st.uid;
        let (from, grouped) = (self.journal.len(), self.undo_group_docs());
        for step in steps {
            self.journal.push(step);
        }
        self.journal_in_undo_groups(Some(uid), &grouped, from);
        self.load_restored_selection_paints(loads);
        Ok(())
    }

    /// Return whether the start of a tool edit or its press canceled a dialog preview.
    pub(crate) fn tool_leaves_dialog_preview(&mut self) -> Result<bool> {
        let left = self.leave_dialog_preview()?;
        let pressed = self.press_left_dialog_preview;
        // Keep the preview suspended through release even when the tool begins an edit before it.
        if !self.pointer_held {
            self.press_left_dialog_preview = false;
        }
        Ok(left || pressed)
    }

    pub fn cancel_interaction(&mut self) -> Result<()> {
        self.cancel_interaction_with(true)
    }

    /// Give back the picks dropped by a preview when restoring the baseline of the interaction of
    /// document `uid`, if that is the active one: only those whose point layout still matches the
    /// baseline at the first drop.
    pub(crate) fn restore_interaction_mesh_picks(&mut self, uid: u64) {
        let Some(it) = self.active_mut().filter(|st| st.uid == uid).and_then(|st| st.interaction.as_mut()) else { return };
        let picks = std::mem::take(&mut it.mesh_picks_before_drop).map(|snapshot| {
            let snapshot = snapshot?;
            let renumbered = super::execute::renumbered_mesh_picks(&snapshot.doc, &it.doc, &snapshot.picks);
            let valid: std::collections::BTreeSet<_> = snapshot
                .picks
                .iter()
                .copied()
                .filter(|(id, _)| !renumbered.contains(id))
                .filter(|(id, index)| it.doc.node(*id).and_then(EditPoints::of).is_some_and(|points| *index < points.count()))
                .collect();
            Some((Arc::new(valid), snapshot.cleared))
        });
        let lender = self.lender.as_mut().or(self.returning_lender.as_mut());
        for (slot, tool) in std::iter::once(&mut self.tool).chain(lender).enumerate() {
            // A cleared selection can have moved back to the active slot with a returned tool.
            let cleared_slot = tool.held_mesh_points().and_then(|current| {
                picks
                    .iter()
                    .position(|entry| entry.as_ref().and_then(|(_, cleared)| cleared.as_ref()).is_some_and(|cleared| Arc::ptr_eq(current, cleared)))
            });
            let original_slot = picks[slot].as_ref().is_some_and(|(_, cleared)| cleared.is_none()).then_some(slot);
            if let Some((picked, _)) = cleared_slot.or(original_slot).and_then(|slot| picks[slot].as_ref()) {
                tool.keep_mesh_points(picked.clone());
            }
        }
    }

    /// Cancel the interaction in progress. With `journal_dropped`, the commands run inside its preview
    /// are journaled first ([`Session::journal_dropped_preview_commands`]); without it, the caller has
    /// journaled them.
    fn cancel_interaction_with(&mut self, journal_dropped: bool) -> Result<()> {
        let open = self.in_interaction() || self.holds_interaction();
        self.put_back_interaction();
        let text_place = self.preview_text_place().filter(|_| self.has_preview_text_place());
        if journal_dropped {
            self.journal_dropped_preview_commands();
        }
        self.restore_preview_appearance_item();
        self.restore_preview_removed_point();
        self.clear_deferred_overlay_cache();
        self.decoded_images.empty();
        self.pending_paint = None;
        // A color previewed while the active tool painted with the chosen fill or stroke is the
        // tool's color, which the cancel puts back as well, also after another tool was chosen, as
        // it does a color previewed with an explicit request to change only defaults.
        let tool_paints = self.tool_paints(false) || self.tool_paints(true);
        let used_defaults_only = self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.used_defaults_only);
        let preserve_paint = self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.preserve_paint_on_cancel);
        // With New Art Has Basic Appearance off, a preview that selected new art from an empty
        // selection gave that art's appearance to the new-art paints; after the undo nothing is
        // selected to take them from, so the cancel puts back the paints the interaction began with.
        // The cancel of a dialog's live preview always puts them back.
        if let Some(paint) =
            self.active().and_then(|st| st.interaction.as_ref()).and_then(|it| it.canceled_paint(tool_paints, self.prefs.new_art_basic))
        {
            self.paint = paint;
        } else {
            self.take_back_new_art_weight();
        }
        if let Some(on) = self.active().and_then(|st| st.interaction.as_ref()).and_then(|it| it.caps_lock) {
            self.caps_lock = on;
        }
        let menu = self.menu.clone();
        let uid = self.doc()?.uid;
        self.restore_interaction_mesh_picks(uid);
        let st = self.doc_mut()?;
        let swatch_edits = st.interaction.as_ref().map(|it| it.delivered_swatch_edits.clone()).unwrap_or_default();
        st.undo_interaction();
        // Guides locked and slices locked or hidden during the interaction stay deselected.
        deselect_hidden(&menu, &st.doc, &mut st.selection);
        self.deliver_swatch_changes(uid, &swatch_edits, Delivery::Undo);
        // A canceled preview's Assign Profile is undone with it.
        self.sync_front_profiles();
        cmd::compositefonts::sync(self);
        // With New Art Has Basic Appearance off, new art takes the appearance of the selection as
        // the document has it again, not as a preview left it. An interaction that changed only the
        // defaults by explicit request leaves the defaults it began with.
        if !used_defaults_only && !preserve_paint {
            self.inherit_new_art();
        }
        self.restore_baseline_text_place(text_place);
        if open {
            self.plugin_events_interaction_ended();
        }
        Ok(())
    }

    pub fn in_interaction(&self) -> bool {
        self.active().is_some_and(|d| d.interaction.is_some())
    }

    /// The Type tool's frame and its marked range or selection, outside a typing session or a story-wide selection.
    pub(crate) fn tool_text_offsets(&self) -> Option<TextPlace> {
        if !self.tool.wants_text() {
            return None;
        }
        let o = self.tool_options();
        if o["story"].as_array().is_some_and(|story| !story.is_empty()) || o["typing"] == true {
            return None;
        }
        let at = |value: &Value| usize::try_from(value.as_u64()?).ok();
        let (anchor, caret) = if o["composing"] == true {
            (at(&o["markedRange"]["start"])?, at(&o["markedRange"]["end"])?)
        } else {
            (at(&o["anchor"])?, at(&o["caret"])?)
        };
        Some((NodeId(o["editing"].as_u64()?), anchor, caret))
    }

    /// The Type tool's place in threaded type as byte positions in its story without the preview, while an interaction
    /// the tool did not begin is open: the positions kept after the last preview while the tool still holds the place
    /// it held then, else the tool's place measured in the document on show, where the keys moved it.
    pub fn preview_text_place(&self) -> Option<(NodeId, usize, usize)> {
        if self.in_tool_actions {
            return None;
        }
        let st = self.active()?;
        let it = st.interaction.as_ref().filter(|it| !it.tool && !it.tool_joined)?;
        let now = self.tool_text_offsets()?;
        self.stored_text_place(it, &st.doc).or_else(|| story_positions(&st.doc, now))
    }

    pub(crate) fn stored_text_place(&self, it: &Interaction, shown: &Document) -> Option<TextPlace> {
        let (held, story) = it.text_place?;
        let now = self.tool_text_offsets()?;
        if held == now { Some(story) } else { story_positions(shown, now) }
    }

    /// Whether the current preview tracks the Type tool's place in a threaded story.
    pub fn has_preview_text_place(&self) -> bool {
        self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.text_place.is_some()) && self.tool_text_offsets().is_some()
    }

    /// Whether a dialog's live preview changes the document on show and the Type tool's visible place differs from
    /// its tracked story positions.
    pub fn preview_hides_text_place(&self) -> bool {
        self.active().is_some_and(|st| st.interaction.as_ref().is_some_and(|it| it.dialog_preview && !Arc::ptr_eq(&st.doc, &it.doc)))
            && self.has_preview_text_place()
            && self.preview_text_place().is_some_and(|story| self.visible_text_place(story).is_none())
    }

    /// Whether the interaction's previews and OK move the Type tool's place to its characters on show: only a dialog's
    /// live preview does. A panel's preview keeps the frame and the offsets the tool holds. A panel's preview that takes
    /// a dialog's preview over starts with the place at its characters in the base document
    /// ([`Self::move_dialog_text_place_to_base`]). When a preview is taken off
    /// and the document without it stays on show (Cancel, a preview that changes nothing), a place the keys moved on
    /// show goes back to the same characters for either.
    fn text_place_follows_preview(&self) -> bool {
        self.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog_preview)
    }

    /// During a dialog's live preview, moves the Type tool's range to its characters in the base document when the frame
    /// it edits holds them all there, and keeps their story positions. The next preview's command runs on that document,
    /// and so does the preview of a panel that takes the dialog's preview over.
    pub fn move_dialog_text_place_to_base(&mut self) {
        let Some(st) = self.active().filter(|_| self.text_place_follows_preview()) else { return };
        let Some(it) = st.interaction.as_ref() else { return };
        if let Some(story) = self.preview_text_place()
            && let Some(place) = self.text_place_in_editing_frame(&it.doc, story)
        {
            self.put_tool_text_place(place);
            self.keep_preview_text_place(Some(story));
        }
    }

    /// During a dialog's live preview, moves the Type tool's range to the characters at `story` on show when the frame it
    /// edits holds them all there. `story` is kept with the place the tool holds then.
    fn show_preview_text_place(&mut self, story: Option<TextPlace>) {
        if let Some(story) = story
            && let Some(st) = self.active().filter(|_| self.text_place_follows_preview())
            && let Some(place) = self.text_place_in_editing_frame(&st.doc, story)
        {
            self.put_tool_text_place(place);
        }
        self.keep_preview_text_place(story);
    }

    /// The story positions `story` as offsets in the frame the Type tool edits, in `doc`, when that frame holds them all.
    fn text_place_in_editing_frame(&self, doc: &Document, story: TextPlace) -> Option<TextPlace> {
        let (frame, _, _) = self.tool_text_offsets()?;
        let (place, whole) = self.text_frame_bytes(doc, (frame, story.1, story.2), TextAffinity::Current)?;
        (whole && place.0 == frame).then_some(place)
    }

    /// The stored Type tool place mapped to the frame and offsets a preview command edits, if it fits in one frame.
    pub fn preview_text_offsets(&self) -> Option<(NodeId, usize, usize)> {
        let it = self.active()?.interaction.as_ref()?;
        it.text_place?;
        let story = self.preview_text_place()?;
        let (place, whole) = self.text_frame_bytes(&it.doc, story, TextAffinity::Current)?;
        whole.then_some(place)
    }

    /// Move the Type tool's place into the active document.
    pub(crate) fn restore_baseline_text_place(&mut self, story: Option<TextPlace>) {
        if let Some(place) = story.and_then(|story| Some(self.text_frame_bytes(&self.active()?.doc, story, TextAffinity::Current)?.0)) {
            self.put_tool_text_place(place);
        }
    }

    /// The frame and offsets of the story positions `story` ([`Self::preview_text_place`]) in the document on show, when
    /// one frame the Type tool may edit holds them all.
    pub fn text_place_on_show(&self, story: (NodeId, usize, usize)) -> Option<(NodeId, usize, usize)> {
        let (place, whole) = self.text_frame_bytes(&self.active()?.doc, story, TextAffinity::Current)?;
        whole.then_some(place)
    }

    /// Moves the Type tool's place to the story positions `story` in the document on show, for an edit of those
    /// characters after a preview that moved them is kept. Returns false and leaves the tool as it is when
    /// [`Self::text_place_on_show`] finds no frame for them.
    pub fn move_text_place_to_story(&mut self, story: (NodeId, usize, usize)) -> bool {
        let place = self.text_place_on_show(story);
        if let Some(place) = place {
            self.put_tool_text_place(place);
        }
        place.is_some()
    }

    /// Keep `story`, the place [`Self::preview_text_place`] gave before a preview, with the place the tool holds after it.
    fn keep_preview_text_place(&mut self, story: Option<TextPlace>) {
        let now = self.tool_text_offsets();
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.text_place = story.zip(now).map(|(story, now)| (now, story));
        }
    }

    /// The frame of the active document's story that holds the byte positions `story` in `doc`, which is the active
    /// document's own or its interaction's ([`frame_bytes`]), with the frames the Type tool may move to: editable, and
    /// inside the group being isolated.
    fn text_frame_bytes(&self, doc: &Document, story: TextPlace, affinity: TextAffinity) -> Option<(TextPlace, bool)> {
        let isolation = self.active()?.isolation;
        let locks = doc.locked_artboards();
        let enterable =
            |frame| doc.is_editable_with(&locks, frame) && isolation.is_none_or(|group| doc.ancestry(frame).is_some_and(|a| a.contains(&group)));
        frame_bytes(doc, story, affinity, enterable)
    }

    /// The tool's place if the stored story positions map to it in the document on show.
    pub(crate) fn visible_text_place(&self, story: TextPlace) -> Option<TextPlace> {
        let now = self.tool_text_offsets()?;
        let shown = &self.active()?.doc;
        (self.text_frame_bytes(shown, (now.0, story.1, story.2), TextAffinity::Current) == Some((now, true))).then_some(now)
    }

    /// Before an edit of the Type tool's text while a dialog's preview shows: the edit reads the document without the
    /// preview, so the tool's place moves to the same characters in that document, and the art selection the move
    /// changes is kept for [`Self::text_place_back_on_show`]. Returns true without moving when the visible place differs
    /// from the stored place or the edit cannot fit in one editable frame. A marked range or an input with
    /// `stay_in_frame` stays in the editing frame.
    pub(crate) fn text_place_to_baseline(&mut self, affinity: TextAffinity, stay_in_frame: bool) -> bool {
        let Some(story) = self.preview_text_place() else { return false };
        let Some(st) = self.active() else { return false };
        let Some(it) = st.interaction.as_ref().filter(|it| it.dialog_preview && !Arc::ptr_eq(&st.doc, &it.doc)) else { return false };
        let Some(now) = self.visible_text_place(story) else { return true };
        let Some((place, whole)) = self.text_frame_bytes(&it.doc, story, affinity) else { return true };
        if !whole || ((stay_in_frame || self.tool_composing()) && now.0 != place.0) {
            return true;
        }
        self.stage_baseline_text_place(story, now.0, place);
        false
    }

    /// Moves the Type tool's place to `place` in the document without the preview and holds `story`, its story
    /// positions. The art selection and `shown_frame`, the frame on show, are kept for [`Self::text_place_back_on_show`].
    pub(crate) fn stage_baseline_text_place(&mut self, story: TextPlace, shown_frame: NodeId, place: TextPlace) {
        let selection = self.active().map(|st| st.selection.clone());
        self.put_tool_text_place(place);
        let now = self.tool_text_offsets();
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.text_place = now.map(|now| (now, story));
            it.text_place_on_baseline = selection.map(|selection| (selection, shown_frame));
        }
    }

    /// Checks the story ranges an IME deletes against the editing frame without the preview.
    pub(crate) fn surrounding_deletion_fits_baseline(&self, before: usize, after: usize, unit: vectorcraft_tools::SurroundingUnit) -> bool {
        self.deletion_fits_baseline(TextAffinity::Current, true, |text, anchor, caret| {
            let segments: Vec<_> = text.runs.iter().map(|run| run.text.as_str()).collect();
            vectorcraft_tools::text::surrounding_byte_ranges(&segments, anchor.min(caret)..anchor.max(caret), before, after, unit)
        })
    }

    /// Checks that a deletion key at a caret removes the same bytes with and without the preview.
    pub(crate) fn key_deletion_fits_baseline(&self, affinity: TextAffinity, word: bool) -> bool {
        use vectorcraft_text::edit::{next_cluster, next_word, prev_char, prev_word};

        if self.tool_composing() || self.tool_text_offsets().is_none_or(|(_, anchor, caret)| anchor != caret) {
            return true;
        }
        self.deletion_fits_baseline(affinity, false, |text, _, caret| {
            let text = text.plain_text();
            let caret = caret.min(text.len());
            let range = match (affinity, word) {
                (TextAffinity::Before, true) => (prev_word(&text, caret), caret),
                (TextAffinity::Before, false) => (prev_char(&text, caret), caret),
                (TextAffinity::After, true) => (caret, next_word(&text, caret)),
                (TextAffinity::After, false) => (caret, next_cluster(&text, caret)),
                (TextAffinity::Current, _) => (caret, caret),
            };
            [range]
        })
    }

    /// Compares the nonempty deletion ranges in story coordinates, using the frame edited in each document.
    fn deletion_fits_baseline<const N: usize>(
        &self,
        affinity: TextAffinity,
        stay_in_frame: bool,
        ranges: impl Fn(&vectorcraft_doc::TextObject, usize, usize) -> [(usize, usize); N],
    ) -> bool {
        let Some(st) = self.active() else { return true };
        let Some(it) = st.interaction.as_ref().filter(|it| it.dialog_preview && !Arc::ptr_eq(&st.doc, &it.doc)) else { return true };
        let Some(story) = self.preview_text_place() else { return true };
        let Some(shown) = self.tool_text_offsets() else { return true };
        let Some((baseline, true)) = self.text_frame_bytes(&it.doc, story, affinity) else { return false };
        if stay_in_frame && shown.0 != baseline.0 {
            return false;
        }
        let story_ranges = |doc: &Document, (frame, anchor, caret): TextPlace| {
            let NodeKind::Text(text) = &doc.node(frame)?.kind else { return None };
            let (_, offset, _) = story_positions(doc, (frame, 0, 0))?;
            Some(ranges(text, anchor, caret).into_iter().filter(|(start, end)| start < end).map(move |(start, end)| (offset + start, offset + end)))
        };
        match (story_ranges(&st.doc, shown), story_ranges(&it.doc, baseline)) {
            (Some(shown), Some(baseline)) => shown.eq(baseline),
            _ => false,
        }
    }

    /// After an edit that leaves the preview on show, restore the art selection and map the tool's place to the
    /// same characters on show.
    pub(crate) fn text_place_back_on_show(&mut self) {
        let Some(st) = self.active() else { return };
        let Some(it) = st.interaction.as_ref() else { return };
        let Some((selection, shown_frame)) = it.text_place_on_baseline.clone() else { return };
        let story = self.tool_text_offsets().and_then(|now| story_positions(&it.doc, now)).map(|(_, a, b)| (shown_frame, a, b));
        let shown = st.doc.clone();
        let place = story.and_then(|story| Some(self.text_frame_bytes(&shown, story, TextAffinity::Current)?.0));
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.text_place_on_baseline = None;
        }
        if self.active().is_some_and(|st| st.selection != selection)
            && let Err(e) = self.select(|_, now| *now = selection)
        {
            log::warn!("restoring the selection after a Type tool edit during a preview: {e}");
        }
        if let Some(place) = place {
            self.put_tool_text_place(place);
        }
        self.keep_preview_text_place(story);
    }

    /// Record the Type tool's place after a key moves it in the document on show.
    pub(crate) fn note_text_place_moved(&mut self) {
        let Some(st) = self.active() else { return };
        let Some(it) = st.interaction.as_ref().filter(|it| it.text_place_on_baseline.is_none()) else { return };
        let Some((held, _)) = it.text_place else { return };
        let Some(now) = self.tool_text_offsets().filter(|now| *now != held) else { return };
        let story = story_positions(&st.doc, now);
        if let Some(it) = self.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.text_place = story.map(|story| (now, story));
        }
    }

    /// Move the Type tool's selection or marked range to `place`. A marked range stays in its editing frame.
    /// When the selection moves to another frame, that frame becomes selected unless it or an ancestor is selected.
    pub(crate) fn put_tool_text_place(&mut self, place: TextPlace) {
        let Some(now) = self.tool_text_offsets() else { return };
        if now == place {
            return;
        }
        let (frame, anchor, caret) = place;
        if self.tool_composing() {
            if frame == now.0 {
                self.set_tool_option("markedRange", &serde_json::json!({"start": anchor, "end": caret}));
            }
            return;
        }
        if frame == now.0 {
            self.set_tool_option("select", &serde_json::json!({"start": anchor, "end": caret}));
            return;
        }
        self.set_tool_option("textSelection", &serde_json::json!({"editing": frame.0, "anchor": anchor, "caret": caret}));
        let selected =
            self.active().is_some_and(|st| std::iter::successors(Some(frame), |id| st.doc.parent_of(*id)).any(|id| st.selection.contains(id)));
        if !selected && let Err(e) = self.select(|_, selection| selection.set([frame])) {
            log::warn!("selecting the frame that holds the Type tool's caret: {e}");
        }
    }
}

/// The bytes of `place` in its frame as byte positions in the frame's story in `doc` (the bytes of the frames before
/// it, then the byte in it, at most its length): none unless the story has two frames or more.
fn story_positions(doc: &Document, (id, anchor, caret): TextPlace) -> Option<TextPlace> {
    let frames = cmd::story_frames_in(doc, id);
    if frames.len() < 2 {
        return None;
    }
    let len = frames.iter().find(|(frame, _)| *frame == id)?.1;
    let start = frames.iter().take_while(|(frame, _)| *frame != id).map(|(_, len)| len).sum::<usize>();
    Some((id, start + anchor.min(len), start + caret.min(len)))
}

/// The frame preferred for a collapsed caret at a frame break.
#[derive(Clone, Copy)]
pub(crate) enum TextAffinity {
    Current,
    Before,
    After,
}

/// The byte positions `story` in the story of its frame in `doc` as a frame with an anchor and a caret in its text, and
/// whether the frame contains the whole selection or the byte on the side a deletion key reads. Among frames that
/// hold the caret and are enterable or named by `story`, prefer one that holds the whole range, then the one named by
/// `story`, then the first. Fall back to the named frame when no candidate holds the caret. Clamp both returned
/// offsets to the chosen frame. Returns none when the named frame is no longer in the document.
fn frame_bytes(
    doc: &Document,
    (id, anchor, caret): TextPlace,
    affinity: TextAffinity,
    enterable: impl Fn(NodeId) -> bool,
) -> Option<(TextPlace, bool)> {
    let frames = cmd::story_frames_in(doc, id);
    let total = frames.iter().map(|(_, len)| len).sum::<usize>();
    let required_anchor = if anchor == caret {
        match affinity {
            TextAffinity::Current => anchor,
            TextAffinity::Before => caret.saturating_sub(1),
            TextAffinity::After => caret.saturating_add(1).min(total),
        }
    } else {
        anchor
    };
    let clamped_caret = caret.min(total);
    let mut start = 0;
    let mut own = None;
    let mut found = None;
    for (frame, len) in frames {
        let span = start..=start + len;
        if frame == id {
            own = Some((frame, start, len));
        }
        if span.contains(&clamped_caret) && (frame == id || enterable(frame)) {
            let rank = (span.contains(&required_anchor), frame == id);
            if found.is_none_or(|(_, best)| rank > best) {
                found = Some(((frame, start, len), rank));
            }
        }
        start += len;
    }
    let (frame, start, len) = found.map(|(f, _)| f).or(own)?;
    let local = |at: usize| at.saturating_sub(start).min(len);
    let span = start..=start + len;
    Some(((frame, local(anchor), local(caret)), span.contains(&required_anchor) && span.contains(&caret)))
}

/// Keep direct conversions first and append requested peers that became meshes at their mapped clicks.
fn select_created_meshes(before: &Document, doc: &Document, selection: &mut Selection, mesh_effect: MeshEffect<'_>) -> Vec<NodeId> {
    let MeshEffect::Create { requested, .. } = mesh_effect else { return vec![] };
    let direct = std::mem::take(&mut selection.objects);
    selection.set(direct.into_iter().chain(requested.iter().copied()).filter(|id| {
        doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Mesh(_))) && before.node(*id).is_some_and(|n| !matches!(n.kind, NodeKind::Mesh(_)))
    }));
    selection.objects.clone()
}

/// Copy into `target` each field of `now` that differs from `left`. The pattern lists every field,
/// so a field added to `PaintDefaults` does not compile until it is handled here.
fn take_changed_paints(
    target: &mut vectorcraft_tools::PaintDefaults,
    left: &vectorcraft_tools::PaintDefaults,
    now: &vectorcraft_tools::PaintDefaults,
) {
    let vectorcraft_tools::PaintDefaults { fill, stroke, places, stroke_width, appearance, opacity, blend, style, style_doc, inherited, patterns } =
        now;
    // The same paint chosen with another place is a choice of that paint too.
    let filled = left.fill != *fill || left.places.fill != places.fill;
    let stroked = left.stroke != *stroke || left.places.stroke != places.stroke;
    target.patterns.take(patterns, &left.patterns, filled, stroked, left.appearance != *appearance);
    target.places.take(places, &left.places, filled, stroked);
    if filled {
        target.fill.clone_from(fill);
    }
    if stroked {
        target.stroke.clone_from(stroke);
    }
    if left.stroke_width != *stroke_width {
        target.stroke_width = *stroke_width;
    }
    if left.appearance != *appearance {
        target.appearance.clone_from(appearance);
    }
    if left.opacity != *opacity {
        target.opacity = *opacity;
    }
    if left.blend != *blend {
        target.blend = *blend;
    }
    if left.style != *style || left.style_doc != *style_doc {
        target.style.clone_from(style);
        target.style_doc = *style_doc;
    }
    if left.inherited != *inherited {
        target.inherited = *inherited;
    }
}

/// Whether command `id` with `params`, previewed by a drag, leaves what it drags in place and adds a
/// copy: `copy`, `objects` of a perspective plane's move, or the Width tool's own copy command.
pub(crate) fn previews_copy(id: &str, params: &Value) -> bool {
    id == "stroke.widthPoint.copy"
        || params.get("copy").and_then(Value::as_bool) == Some(true)
        || (id == "perspective.plane.move" && params.get("objects").and_then(Value::as_str) == Some("copy"))
}

/// Commands that can run on the drawing on show. Place adds art to the baseline. The `file.save*`
/// commands use the drawing on show in a panel field gesture and the baseline in a dialog's live preview.
fn reads_preview(id: &str) -> bool {
    id == "edit.copy" || (id.starts_with("file.") && !matches!(id, "file.documentColorMode" | "file.place"))
}

/// Whether command `id` writes the document to a file. During any dialog's live preview it runs
/// on the document without the preview, whose values the dialog has not confirmed, and the journal
/// records it as a step of its own.
fn saves_document(id: &str) -> bool {
    matches!(id, "document.save" | "file.saveAs" | "file.saveCopy" | "file.saveAsTemplate")
}

/// Whether a journal entry belongs to the tentative preview. A save of a dialog's baseline
/// is recorded on its own so it survives preview replacement and cancellation. An undo group begins
/// or ends as its command runs, so its entry keeps its place in the journal.
pub(super) fn journals_in_preview(it: &Interaction, id: &str, typing: bool) -> bool {
    // `document.patch` changes the document the interaction started from, beneath its preview.
    !["text.rescanFonts", cmd::patch::CMD].contains(&id)
        && !id.starts_with("edit.undoGroup.")
        && !typing
        && !(it.dialog_preview && saves_document(id))
}

/// Direct file output still to record. For screen exports, use the buffered write outcome.
fn preview_file_output((id, params): &(String, Value), screen_export_written: bool) -> bool {
    if params[cmd::fileio::PREVIEW_OUTPUT_RECORDED] == true {
        return false;
    }
    let names = |key| params.get(key).and_then(Value::as_str).is_some_and(|value| !value.is_empty());
    match id.as_str() {
        "document.exportForScreens" => screen_export_written && params[cmd::fileio::SCREEN_EXPORT_REMEMBER_ONLY] != true,
        "assets.export" => true, // The document's export settings can supply the folder.
        "assets.export3D" => names("folder"),
        "file.package" => params.get("folder").is_some_and(Value::is_string),
        "file.info.saveTemplate" => names("path") || names("name"),
        "file.print" => names("path"),
        // Library, preset and other saves or exports given a destination write a file there.
        id if id.contains("export") || id.contains("save") || id.contains("Save") => names("path") || names("folder"),
        _ => false,
    }
}

/// The selection on show in a dialog's preview `shown`, as a command from outside the dialog acts
/// on it in the base document `base`: without the objects the preview made, and without a path
/// whose selected anchors or segments are numbered in a shape the preview changed in more than a
/// move (Set Corners recut it), since those numbers can name other points in `base`.
fn shown_base_selection(selection: &mut Selection, shown: &Document, base: &Document) {
    selection.prune(base);
    let recut: Vec<_> = selection
        .anchors
        .keys()
        .chain(selection.segments.keys())
        .copied()
        .filter(|&id| {
            let path = |d: &Document| d.node(id).and_then(|n| n.path_data()).map(|p| p.subpaths.clone());
            match (path(shown), path(base)) {
                (Some(now), Some(was)) => !moved_whole(&was, &now),
                (now, was) => now.is_some() != was.is_some(),
            }
        })
        .collect();
    for id in recut {
        selection.direction_handles = false;
        selection.objects.retain(|o| *o != id);
        selection.anchors.remove(&id);
        selection.segments.remove(&id);
    }
    selection.prune(base);
}

/// The journal entries `steps`, which select the objects of an interaction again after a change made from outside it. With
/// `keep_paints`, a replay keeps the new-art paints that the change left: New Art Has Basic Appearance is on, or the
/// change chose paints for new art alone. Without it, new art takes the look of those objects, in the session and in a
/// replay.
fn restoring_steps(mut steps: Vec<(String, Value)>, keep_paints: bool) -> Vec<(String, Value)> {
    for (_, params) in &mut steps {
        params[cmd::fileio::RESTORED_SELECTION] = Value::Bool(true);
        if keep_paints {
            params[cmd::fileio::KEEP_NEW_ART_PAINTS] = Value::Bool(true);
        }
    }
    steps
}

/// The selection a dialog previews on after a command from outside it left `left` selected in `doc`: that one, or the
/// dialog's `own` without what is gone, hidden or locked when the command left the selection it was `given` alone, since
/// the preview can have put other objects in place of the dialog's. Such a command did not set the selection (`unset`),
/// and at most what is gone, hidden or locked left it. An unchanged selection keeps its `Arc`, which tells the dialog
/// that its preview acts on the same objects.
fn dialog_selection(own: &Arc<Selection>, left: &Selection, given: &Selection, unset: bool, doc: &Document) -> Arc<Selection> {
    if *left == **own {
        return own.clone();
    }
    let left_alone = unset && (left == given || *left == drag_selection(given, doc));
    let next = if left_alone { drag_selection(own, doc) } else { left.clone() };
    if next == **own { own.clone() } else { Arc::new(next) }
}

/// Keeps the drag selection without objects or guides that are gone, hidden, or locked.
pub(crate) fn drag_selection(began: &Selection, doc: &Document) -> Selection {
    let mut selection = began.clone();
    selection.prune(doc);
    let editable = doc.editable();
    let held: Vec<_> = selection.objects.iter().copied().filter(|&id| !editable(id)).collect();
    selection.remove_all(held);
    selection
}

/// Filters object targets that disappeared or stopped being editable during the drag.
fn drag_targets(cmd: &str, params: &mut Value, began: &Document, doc: &Document) -> bool {
    let (was, now) = (began.editable(), doc.editable());
    let keep = |id: NodeId| now(id) || !was(id);
    let mut named = cmd::oncanvas::drag_object_keys(cmd).iter().filter_map(|key| params.get(*key).and_then(Value::as_u64).map(NodeId));
    !named.any(|id| !keep(id)) && retain_drag_items(params, keep)
}

/// Filters per-object entries and reports whether required lists still have targets.
pub(crate) fn retain_drag_items(params: &mut Value, keep: impl Fn(NodeId) -> bool) -> bool {
    let Some(params) = params.as_object_mut() else { return true };
    let mut left = true;
    for (key, value) in params {
        let Some(list) = value.as_array_mut().filter(|list| !list.is_empty()) else { continue };
        list.retain(|item| {
            let id = if key == "ids" { item.as_u64() } else { item.get("id").and_then(Value::as_u64) };
            id.map(NodeId).is_none_or(&keep)
        });
        // Joined anchors and mesh points can move alongside the selection.
        left &= !list.is_empty() || matches!(key.as_str(), "with" | "meshPoints");
    }
    left
}

fn tracks_drag_guides(cmd: &str, p: &Value) -> bool {
    match cmd {
        "guide.move" => p.get("index").is_none(),
        "object.move" | "object.transform" | "object.setBounds" => p["ids"].is_null() && p["objects"] != false,
        "path.moveAnchors" => true,
        "text.reshapeArea" | "text.reshapePath" => p["guides"].is_array(),
        _ => false,
    }
}

/// Checks the selection a preview uses when it doesn't name its targets.
fn selection_targets_lost(cmd: &str, p: &Value, began: &Selection, now: &Selection) -> bool {
    if cmd == "guide.move" && p.get("index").is_none() {
        return began.has_objects_or_guides() && !now.has_objects_or_guides();
    }
    if !p["id"].is_null() || p["ids"].as_array().is_some_and(|ids| !ids.is_empty()) {
        return false;
    }
    match cmd {
        "object.setBounds" | "object.distort" | "object.repeat.options" => !began.objects.is_empty() && now.objects.is_empty(),
        "object.transform" | "object.move" => began.has_objects_or_guides() && !now.has_objects_or_guides(),
        "path.moveAnchors" => {
            began.has_objects_or_guides()
                && !now.has_objects_or_guides()
                && ["with", "meshPoints"].iter().all(|key| p.get(*key).and_then(Value::as_array).is_none_or(Vec::is_empty))
        }
        _ => false,
    }
}

fn clear_lost_preview(it: &mut Interaction) {
    it.tool_targets_lost |= it.tool_preview;
    it.preview = None;
    it.preview_request = None;
    it.preview_queued = false;
    it.preview_warn_on_snap = false;
    it.clear_preview_commands();
}

/// Drops unavailable targets from both the original request and the resolved preview.
pub(crate) fn drop_lost_targets(it: &mut Interaction, began: &Document, dragged: &Selection) {
    let start = it.tool_start_doc.as_deref().unwrap_or(began);
    let lost = |(cmd, p): &mut (String, Value)| {
        !drag_targets(cmd, p, start, &it.doc) || (it.tool_preview && selection_targets_lost(cmd, p, dragged, &it.selection))
    };
    if it.preview_request.as_mut().is_some_and(lost) || it.preview.as_mut().is_some_and(lost) {
        clear_lost_preview(it);
    }
}

/// Whether an editable target was removed, hidden, or locked.
fn loses_editable(ids: impl IntoIterator<Item = NodeId>, began: &Document, doc: &Document) -> bool {
    let (was, now) = (began.editable(), doc.editable());
    ids.into_iter().any(|id| was(id) && !now(id))
}

/// Leave locked or hidden paths out of a shared handle preview and its journal entry. An entry that names no handle
/// stays, so that the command refuses it.
fn shared_drag_handles(cmd: &str, params: &Value, st: &DocState, guides_locked: bool) -> Option<Value> {
    if cmd != "path.moveHandles" || params["shared"] != true {
        return None;
    }
    let list = params["handles"].as_array()?;
    let editable = st.editable_in_isolation();
    // The path of a handle that exists. The command takes those of a path alone, not of type on a path.
    let named = |h: &Value| {
        let index = |key: &str| h[key].as_u64().and_then(|v| usize::try_from(v).ok());
        let id = NodeId(h["id"].as_u64()?);
        let si = if h["subpath"].is_null() { 0 } else { index("subpath")? };
        let vectorcraft_doc::NodeKind::Path { path, .. } = &st.doc.node(id)?.kind else { return None };
        let anchors = &path.subpaths.get(si)?.anchors;
        (index("anchor")? < anchors.len() && matches!(h["which"].as_str(), Some("in" | "out"))).then_some(id)
    };
    let keep = |h: &Value| named(h).is_none_or(|id| editable(id) && !cmd::select::locked_guide_path(&st.doc, id, guides_locked));
    if list.iter().all(keep) {
        return None;
    }
    let mut params = params.clone();
    params["handles"] = Value::Array(list.iter().filter(|h| keep(h)).cloned().collect());
    Some(params)
}

/// Whether an object a field preview names by `id` or in `ids` is missing, loses editability, or belongs to a text story
/// with a different frame list or different plain text in any frame.
fn field_target_changed(params: &Value, began: &Document, doc: &Document) -> bool {
    let plain_text = |d: &Document, id| match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t.plain_text()),
        _ => None,
    };
    let ids = params.get("ids").and_then(Value::as_array).into_iter().flatten();
    let (was, now) = (began.editable(), doc.editable());
    params.get("id").into_iter().chain(ids).filter_map(Value::as_u64).map(NodeId).any(|id| {
        if doc.node(id).is_none() || (!now(id) && was(id)) {
            return true;
        }
        if !matches!(began.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
            return false;
        }
        let frames = began.story_of(id);
        frames != doc.story_of(id) || frames.into_iter().any(|frame| plain_text(began, frame) != plain_text(doc, frame))
    })
}

/// Whether a path with anchors or segments in `selection` is other in `doc` than in `began`, the document an
/// interaction began from ([`path_renumbered`]).
fn renumbered(selection: &Selection, began: &Document, doc: &Document) -> bool {
    selection.anchors.keys().chain(selection.segments.keys()).any(|&id| path_renumbered(id, began, doc))
}

/// Whether the path or type outline `id` differs between `doc` and `began` by more than a
/// move: its anchors added, removed, put in another order (Reverse Path Direction) or reshaped, or a
/// subpath opened or closed. A path moved as a whole keeps its numbers.
fn path_renumbered(id: NodeId, began: &Document, doc: &Document) -> bool {
    fn path(d: &Document, id: NodeId) -> Option<std::borrow::Cow<'_, craft_geom::PathData>> {
        let node = d.node(id)?;
        if matches!(&node.kind, NodeKind::Text(_)) && node.extras().perspective.is_some() {
            return None;
        }
        vectorcraft_tools::direct::editable_path(node)
    }
    match (path(began, id), path(doc, id)) {
        (Some(was), Some(now)) => !moved_whole(&was.subpaths, &now.subpaths),
        (was, now) => was.is_some() != now.is_some(),
    }
}

/// Whether the path or the blend's spine `id`, whose points or segments a press names by number, has
/// other numbers in `doc` than in `began`, or is in only one of them.
pub(crate) fn pressed_art_renumbered(id: NodeId, began: &Document, doc: &Document) -> bool {
    path_renumbered(id, began, doc) || spine_numbers_changed(id, began, doc)
}

/// What a command from outside the tool did to the numbers by which the tool's drag names points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DragNumbers {
    /// They name the same points, or no drag of the tool is in the interaction.
    Hold,
    /// They name others, and the interaction is the drag's own or its latest preview is. Or the latest preview,
    /// also a caller's, names points that have other numbers now.
    Moved,
    /// They name others. The drag joined an interaction a caller began, whose latest preview is not the drag's.
    MovedUnderCaller,
}

/// The [`DragNumbers`] in `doc` of the drag that `tool` began in `it`, or joined it with (`tool_drag`,
/// [`Session::tool_drag`]). The drag began from the document `began` with `selection`, and names points of
/// paths ([`path_renumbered`]; the selected ones when its preview [`edits_picked_points`]), of meshes and envelopes
/// ([`mesh_drag_renumbered`]) or of a blend's spine ([`spine_drag_renumbered`]). `replaced`: `doc` comes from a
/// `document.patch`, which replaces whole objects.
pub(crate) fn drag_numbers(
    tool: &dyn vectorcraft_tools::Tool,
    tool_drag: Option<u64>,
    it: &Interaction,
    began: &Document,
    selection: &Selection,
    doc: &Document,
    replaced: bool,
) -> DragNumbers {
    // The latest preview runs again on `doc`, whoever made it. A dialog previews anew from its own values instead.
    let preview = it.preview.as_ref();
    let runs_again = !it.dialog || it.field_preview;
    let picks = preview.is_some_and(|(cmd, params)| edits_picked_points(cmd, params));
    if (runs_again && ((picks && renumbered(selection, began, doc)) || preview_paths_renumbered(preview, began, selection, doc)))
        || mesh_drag_renumbered(vec![], preview, began, doc, replaced)
        || spine_drag_renumbered(None, preview, began, doc)
    {
        return DragNumbers::Moved;
    }
    if !it.tool && tool_drag != Some(it.id) {
        return DragNumbers::Hold;
    }
    let moved = tool.dragged_paths().into_iter().any(|id| path_renumbered(id, began, doc))
        || mesh_drag_renumbered(tool.dragged_meshes(), None, began, doc, replaced)
        || spine_drag_renumbered(tool.dragged_spine(), None, began, doc);
    match (moved, it.tool || (it.tool_preview && preview.is_some())) {
        (false, _) => DragNumbers::Hold,
        (true, true) => DragNumbers::Moved,
        (true, false) => DragNumbers::MovedUnderCaller,
    }
}

/// Whether the preview `cmd` acts on the anchors and segments selected when the drag began. One that draws a
/// rectangle or sets a gradient does not, nor does one that moves the objects in `ids`.
fn edits_picked_points(cmd: &str, params: &Value) -> bool {
    match cmd {
        "path.moveAnchors" => true,
        "object.transform" | "object.move" | "object.nudge" => params.get("ids").is_none_or(Value::is_null),
        _ => false,
    }
}

/// Whether `doc` gives other numbers than `began` to the points of a path that `preview` names by index.
fn preview_paths_renumbered(preview: Option<&(String, Value)>, began: &Document, selection: &Selection, doc: &Document) -> bool {
    preview.is_some_and(|(cmd, params)| previewed_paths(cmd, params, began, selection).into_iter().any(|id| path_renumbered(id, began, doc)))
}

/// The paths whose anchors, handles, segments or corners the preview names by index.
fn previewed_paths(cmd: &str, params: &Value, doc: &Document, selection: &Selection) -> Vec<NodeId> {
    let id = |p: &Value| p.get("id").and_then(Value::as_u64).map(NodeId);
    let has = |p: &Value, key| p.get(key).is_some_and(|v| !v.is_null());
    let items = |key| params.get(key).and_then(Value::as_array).into_iter().flatten();
    let targets = || cmd::named_ids(params).ok().flatten().unwrap_or_else(|| selection.objects.clone());
    match cmd {
        // Without explicit corners, the selected anchors of a target pick them.
        "object.setLiveShape" => {
            let picked = |id: &NodeId| selection.anchors.contains_key(id);
            if has(params, "items") {
                return items("items").filter_map(|p| id(p).filter(|id| has(p, "corners") || picked(id))).collect();
            }
            return targets().into_iter().filter(|id| has(params, "corners") || picked(id)).collect();
        }
        "addon.pathtools.cornerSet" | "addon.pathtools.cornerRemove" => {
            if has(params, "items") {
                return items("items").filter(|p| has(p, "anchors") || has(params, "anchors")).filter_map(id).collect();
            }
            if !has(params, "anchors") {
                return vec![];
            }
            return vectorcraft_addons::pathtools::paths_under(doc, &targets());
        }
        "path.moveHandles" => return items("handles").chain(items("follow")).filter_map(id).collect(),
        "text.reshapeArea" if has(params, "items") => return items("items").filter_map(id).collect(),
        "dimension.create" => {
            use vectorcraft_doc::dimension::DimensionSource;
            return params
                .get("source")
                .and_then(|source| serde_json::from_value::<DimensionSource>(source.clone()).ok())
                .filter(|source| !matches!(source, DimensionSource::Circle { .. } | DimensionSource::Extent { .. }))
                .map_or_else(Vec::new, |source| source.nodes());
        }
        _ => {}
    }
    let single = match cmd {
        "text.reshapeArea" | "text.reshapePath" => has(params, "anchors"),
        "text.setPathHandle" => has(params, "anchor"),
        "path.reshape" => has(params, "focal"),
        "shape.curvatureCircle" => has(params, "segment"),
        "path.quickPen" => has(params, "subpath") || has(params, "keep") || has(params, "connect"),
        _ if cmd.starts_with("path.") || cmd.starts_with("addon.p") => {
            has(params, "subpath") || has(params, "anchor") || params.get("segment").and_then(Value::as_u64).is_some()
        }
        _ => false,
    };
    let with = match cmd {
        "path.setHandle" | "path.reshapeSegment" => &["with", "follow"][..],
        "path.insertAnchor" | "path.removeAnchor" | "path.editSegment" | "path.moveAnchors" | "object.nudge" => &["with"],
        _ => &[],
    };
    id(params)
        .filter(|_| single)
        .into_iter()
        .chain(with.iter().copied().flat_map(items).filter_map(id))
        .chain(params.get("connect").filter(|_| cmd == "path.quickPen").and_then(id))
        .collect()
}

/// Whether the subpaths `now` are the subpaths `was` moved by one offset: the same number of each,
/// each opened or closed as before, every anchor of the same kind, and every anchor and handle
/// offset alike.
pub(crate) fn moved_whole(was: &[craft_geom::SubPath], now: &[craft_geom::SubPath]) -> bool {
    if was.len() != now.len() || was.iter().zip(now).any(|(a, b)| a.closed != b.closed || a.anchors.len() != b.anchors.len()) {
        return false;
    }
    let mut pairs = was.iter().zip(now).flat_map(|(a, b)| a.anchors.iter().zip(b.anchors.iter()));
    let Some((a0, b0)) = pairs.next() else { return true };
    let (dx, dy) = (b0.p.x - a0.p.x, b0.p.y - a0.p.y);
    let alike = |a: craft_geom::Point, b: craft_geom::Point| (b.x - a.x - dx).abs() <= craft_geom::EPS && (b.y - a.y - dy).abs() <= craft_geom::EPS;
    std::iter::once((a0, b0)).chain(pairs).all(|(a, b)| a.kind == b.kind && alike(a.p, b.p) && alike(a.h_in, b.h_in) && alike(a.h_out, b.h_out))
}

/// The meshes and envelopes whose points the drag preview `cmd` names by index.
fn previewed_meshes(cmd: &str, params: &Value) -> Vec<NodeId> {
    let list = match cmd {
        "object.mesh.slidePoint" | "object.mesh.movePoint" | "object.mesh.movePoints" => "items",
        "path.moveAnchors" | "object.nudge" => "meshPoints",
        _ => return vec![],
    };
    let items = params.get(list).and_then(Value::as_array).into_iter().flatten();
    std::iter::once(params).chain(items).filter_map(|p| p.get("id")?.as_u64()).map(NodeId).collect()
}

/// Whether a mesh or an envelope whose points a drag with the latest `preview` names by index has other
/// rows or columns (or other numbers of anchors in its top object's outline) in `doc` than in `began`, the
/// document the drag began from, or points to edit in only one of them. The tool gives
/// the meshes it drags points of (`dragged`) from the press on, before the drag's first preview.
/// After a second press during a drag, the preview can still name points of another mesh.
/// A mesh a patch put in its place (`replaced`) can have its points in another order in as many rows and columns, so
/// then its points must also be where they were, or all moved alike.
fn mesh_drag_renumbered(mut dragged: Vec<NodeId>, preview: Option<&(String, Value)>, began: &Document, doc: &Document, replaced: bool) -> bool {
    use vectorcraft_tools::meshedit::EditPoints;
    fn points(d: &Document, id: NodeId) -> Option<EditPoints<'_>> {
        d.node(id).and_then(EditPoints::of)
    }
    if let Some((cmd, p)) = preview {
        dragged.extend(previewed_meshes(cmd, p));
    }
    dragged.into_iter().any(|id| match (points(began, id), points(doc, id)) {
        (Some(was), Some(now)) => {
            if replaced {
                !mesh_moved_whole(&was, &now)
            } else {
                was.layout() != now.layout()
            }
        }
        (was, now) => was.is_some() != now.is_some(),
    })
}

/// Whether the layout is the same and all points moved by the same offset.
fn mesh_moved_whole(was: &vectorcraft_tools::meshedit::EditPoints<'_>, now: &vectorcraft_tools::meshedit::EditPoints<'_>) -> bool {
    use vectorcraft_tools::meshedit::EditPoints;
    match (was, now) {
        (EditPoints::Outline(was), EditPoints::Outline(now)) => moved_whole(&was.subpaths, &now.subpaths),
        (EditPoints::Grid(was), EditPoints::Grid(now)) if (was.rows, was.cols, was.points.len()) == (now.rows, now.cols, now.points.len()) => {
            let mut pairs = was.points.iter().zip(&now.points);
            let Some((a, b)) = pairs.next() else { return true };
            let offset = b.p - a.p;
            pairs.all(|(a, b)| (b.p - a.p - offset).hypot() <= craft_geom::EPS)
        }
        _ => false,
    }
}

/// Whether the points of the blend's spine that a drag with the latest `preview` names by number have other numbers
/// in `doc` than in `began`, the document the drag began from, or the blend is gone. The tool gives the blend whose
/// spine it drags (`dragged`), also when the drag has no preview. After a second press during a drag, the preview can
/// still name another blend.
fn spine_drag_renumbered(dragged: Option<NodeId>, preview: Option<&(String, Value)>, began: &Document, doc: &Document) -> bool {
    let previewed = preview.filter(|(cmd, _)| cmd.starts_with("object.blend.spine."));
    let previewed = previewed.and_then(|(_, params)| params.get("id")?.as_u64()).map(NodeId);
    dragged.into_iter().chain(previewed).any(|id| spine_numbers_changed(id, began, doc))
}

/// Whether the points of blend `id`'s spine have other numbers in `doc` than in `began`, or only one of them has it.
fn spine_numbers_changed(id: NodeId, began: &Document, doc: &Document) -> bool {
    let numbers = |d: &Document| vectorcraft_tools::direct::SpineNumbers::of(d, id);
    match (numbers(began), numbers(doc)) {
        (Some(was), Some(now)) => !was.hold(&now),
        (was, now) => was.is_some() != now.is_some(),
    }
}

/// The journal entries that select `selection` again in `doc` after `made`, the selection a
/// command left with `layer` current and `rows` highlighted in the Layers panel ([`object_steps`]).
/// When selecting the objects would make another layer current, `layer.setCurrent` makes `layer`
/// current again, as the drag leaves it, and `layer.highlight` gives back the highlighted rows.
fn selection_steps(
    selection: &Selection,
    made: &Selection,
    doc: &Document,
    layer: Option<vectorcraft_doc::NodeId>,
    rows: &[vectorcraft_doc::NodeId],
) -> Vec<(String, Value)> {
    let mut steps = object_steps(selection, doc);
    // Object picks can clear the highlights before a layer target makes its layer current.
    // Restore the rows whenever the object picks cross layers, even with a layer target.
    let selects = selection
        .objects
        .last()
        .filter(|_| selection.objects != made.objects)
        .and_then(|id| doc.layer_containing(*id))
        .filter(|l| doc.is_editable(*l));
    let mut current = selection.target.filter(|t| doc.node(*t).is_some_and(Node::is_layer)).or(selects).or(layer);
    if selects.is_some_and(|s| Some(s) != layer) && !rows.is_empty() {
        let ids: Vec<u64> = rows.iter().map(|r| r.0).collect();
        steps.push(("layer.highlight".into(), serde_json::json!({ "ids": ids, "mode": "set" })));
        current = rows.last().and_then(|r| doc.layer_containing(*r)).or(current);
    }
    if let Some(layer) = layer.filter(|l| Some(*l) != current) {
        steps.push(("layer.setCurrent".into(), serde_json::json!({ "id": layer.0, "keepRows": true })));
    }
    steps
}

/// The journal entries that select `selection` in `doc`: its slices with `object.slice.select`,
/// its object target with `layer.target`, its symbol part with
/// `symbol.instance.selectPart`, its Objects on Path member with
/// `object.objectsOnPath.selectMember`), or its objects in their order (`select.set`), the anchors
/// picked on paths (`select.anchorsMany`) and its segments (`select.segments`); after its objects
/// or its object target, its layer target (`layer.target` with `preserveSelection`), ruler guides (`guide.select`) and its key object, key guide or key anchor
/// (`select.key`).
fn object_steps(selection: &Selection, doc: &Document) -> Vec<(String, Value)> {
    use serde_json::json;
    let layer_target = selection.target.filter(|&id| doc.node(id).is_some_and(|n| n.is_layer()));
    let object_target = selection.target.filter(|&id| layer_target.is_none() && selection.objects == [id]);
    let json_refs = |refs: &mut dyn Iterator<Item = &(usize, usize)>| Value::Array(refs.map(|&(a, b)| json!([a, b])).collect());
    let mut steps = if !selection.slices.is_empty() {
        let slices: Vec<u64> = selection.slices.iter().map(|id| id.0).collect();
        vec![("object.slice.select".into(), json!({ "slices": slices }))]
    } else if let Some(t) = object_target {
        vec![("layer.target".to_string(), json!({ "id": t.0 }))]
    } else if let Some(part) = &selection.symbol_part {
        vec![("symbol.instance.selectPart".into(), json!({ "id": part.instance.0, "path": part.path }))]
    } else if let Some(member) = selection.on_path_member {
        vec![("object.objectsOnPath.selectMember".into(), json!({ "member": member.0 }))]
    } else {
        let ids: Vec<u64> = selection.objects.iter().map(|id| id.0).collect();
        let command = if selection.is_type_paths() { "select.typePath" } else { "select.set" };
        vec![(command.to_string(), json!({ "ids": ids }))]
    };
    let selects_objects = steps.first().is_some_and(|(id, _)| matches!(id.as_str(), "select.set" | "select.typePath"));
    if object_target.is_some() || selects_objects {
        let anchors: Vec<Value> = selection
            .objects
            .iter()
            .filter_map(|id| {
                let refs = selection.anchors.get(id)?;
                Some(json!({ "id": id.0, "anchors": json_refs(&mut refs.iter()) }))
            })
            .collect();
        if !anchors.is_empty() {
            let mut params = json!({ "items": anchors, "mode": "replace" });
            if selection.direction_handles {
                params["directionHandles"] = json!(true);
            }
            steps.push(("select.anchorsMany".into(), params));
        }
    }
    if selects_objects {
        for (id, refs) in &selection.segments {
            let mut params = json!({ "id": id.0, "segments": json_refs(&mut refs.iter()), "mode": "add" });
            if let Some(endpoints) = cmd::select::recorded_segment_endpoints(doc, *id, refs) {
                params[cmd::select::RECORDED_SEGMENT_ENDPOINTS] = endpoints;
            }
            steps.push(("select.segments".into(), params));
        }
    }
    if !selection.new_art.is_empty() {
        let mut new_art: Vec<_> = selection.new_art.iter().map(|id| id.0).collect();
        new_art.sort_unstable();
        if let Some((_, params)) = steps.first_mut().filter(|(id, _)| matches!(id.as_str(), "select.set" | "select.typePath")) {
            params[cmd::select::RESTORED_NEW_ART] = json!(new_art);
        } else {
            let ids: Vec<_> = selection.objects.iter().map(|id| id.0).collect();
            let params = json!({ "ids": ids, (cmd::select::RESTORED_NEW_ART): new_art, (cmd::select::RESTORE_NEW_ART_ONLY): true });
            steps.insert(0, ("select.set".into(), params));
        }
    }
    // Targeting a layer during replay must preserve the separately recorded art and point picks.
    if let Some(t) = layer_target {
        steps.push(("layer.target".into(), json!({ "id": t.0, "preserveSelection": true })));
    }
    if !selection.guides.is_empty() {
        let indexes = cmd::guide_indexes(doc, &selection.guides);
        steps.push(("guide.select".into(), json!({ "indexes": indexes, "toggle": true })));
    }
    if let Some((id, (s, i))) = selection.key_anchor {
        steps.push(("select.key".into(), json!({ "id": id.0, "anchor": [s, i] })));
    } else if let Some(g) = selection.key_guide.and_then(|g| cmd::guide_indexes(doc, &[g]).first().copied()) {
        steps.push(("select.key".into(), json!({ "guide": g })));
    } else if let Some(key) = selection.key {
        steps.push(("select.key".into(), json!({ "id": key.0 })));
    }
    steps
}

/// Symbol parts and Objects on Path members do not load paints on replay.
fn selection_steps_load_paints(steps: &[(String, Value)]) -> bool {
    steps.iter().any(|(id, params)| cmd::select::loads_paints(id, params))
}

/// Record the resolved preview options, omitting its targets so Transform Again uses the
/// current selection and omitting Draw Behind so its copies are placed above. A given
/// `repeaterExtent` is recorded as whether it applied, and without it each Repeater follows its own choice again.
pub(crate) fn committed_matrix_transform(params: &Value) -> Option<LastTransform> {
    let matrix = cmd::matrix_param(params, "matrix")?;
    let mut options = params.clone();
    if let Some(options) = options.as_object_mut() {
        for key in ["matrix", "ids", "drawBehind", "repeaterExtentDefault"] {
            options.remove(key);
        }
    }
    if let Some(on) = cmd::repeater_extent_option(&options) {
        options["repeaterExtent"] = serde_json::json!(on && cmd::can_resize_repeater_extent(matrix));
    }
    Some(LastTransform::Matrix(matrix, options))
}

/// The journal entry for `preview` and the commands run directly inside it after it, `direct`: the preview alone, or
/// one `command.batch` that runs the preview's steps and then each direct command. A lone output
/// already recorded before a save also needs a batch for its step flag.
fn preview_with_direct(mut preview: (String, Value), direct: Vec<(String, Value)>) -> (String, Value) {
    if direct.is_empty() && preview.1[cmd::fileio::PREVIEW_OUTPUT_RECORDED] != true {
        preview
    } else if preview.0 == "command.batch" {
        // Artboards are resolved in the preview's steps. Its execution restrictions must
        // also stay with those steps, rather than apply to appended standalone commands.
        let file_access = preview.1.get("fileAccess").cloned();
        let require_save_path = preview.1.get("requireSavePath").cloned();
        if let Some(commands) = preview.1.get_mut("commands").and_then(Value::as_array_mut) {
            for step in commands.iter_mut().filter_map(Value::as_object_mut) {
                if file_access == Some(Value::Bool(false)) {
                    step.insert("fileAccess".into(), Value::Bool(false));
                }
                if require_save_path == Some(Value::Bool(true)) {
                    step.insert("requireSavePath".into(), Value::Bool(true));
                }
            }
            commands.extend(direct.into_iter().map(standalone_batch_step));
        }
        if let Some(options) = preview.1.as_object_mut() {
            for key in ["artboard", "fileAccess", "requireSavePath"] {
                options.remove(key);
            }
        }
        preview
    } else {
        let commands: Vec<_> = std::iter::once(preview).chain(direct).map(standalone_batch_step).collect();
        ("command.batch".into(), serde_json::json!({ "commands": commands }))
    }
}

/// Preserve standalone paint updates and targets when converting to a batch step. Batch Fit to Artwork
/// Bounds otherwise uses the Artboard tool's selection, while the standalone command uses board 0.
fn standalone_batch_step((command, mut params): (String, Value)) -> Value {
    if command == "artboard.fitToArt" && params.get("index").is_none() && params.get("indices").is_none() {
        if params.is_null() {
            params = serde_json::json!({});
        }
        if let Some(o) = params.as_object_mut() {
            o.insert("index".into(), serde_json::json!(0));
        }
    }
    let restored = params.as_object_mut().and_then(|p| p.remove(cmd::fileio::RESTORED_SELECTION));
    let keep_paints = params.as_object_mut().and_then(|p| p.remove(cmd::fileio::KEEP_NEW_ART_PAINTS));
    let output_recorded = params.as_object_mut().and_then(|p| p.remove(cmd::fileio::PREVIEW_OUTPUT_RECORDED));
    let mut step = serde_json::json!({ "command": command, "params": params, "standalonePaints": true });
    if let Some(restored) = restored {
        step[cmd::fileio::RESTORED_SELECTION] = restored;
    }
    if let Some(keep_paints) = keep_paints {
        step[cmd::fileio::KEEP_NEW_ART_PAINTS] = keep_paints;
    }
    if let Some(output_recorded) = output_recorded {
        step[cmd::fileio::PREVIEW_OUTPUT_RECORDED] = output_recorded;
    }
    step
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{EngineError, Session};

    #[test]
    fn an_edit_returns_its_value_and_keeps_only_a_change() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        let start = s.doc().unwrap().doc.title.clone();
        let mut edit = |title: &str, end: fn() -> super::Result<(i32, bool)>| {
            let value = s.edit_with_placed_backdrops_if_changed("Rename", |doc, _, _| {
                doc.title = title.to_owned();
                end()
            });
            let st = s.doc().unwrap();
            (value.ok(), st.doc.title.clone(), st.history.undo.len() - steps)
        };
        assert_eq!(edit("Unchanged", || Ok((7, false))), (Some(7), start.clone(), 0));
        assert_eq!(edit("Refused", || Err(EngineError::Cancelled)), (None, start, 0));
        assert_eq!(edit("Changed", || Ok((8, true))), (Some(8), "Changed".to_owned(), 1));
    }

    #[test]
    fn reply_warnings_skips_empty_and_non_string_details() {
        let reply = json!({"warning": "Fallback", "warningDetails": ["", 42, "First", null, "Second"]});
        assert_eq!(Session::reply_warnings(&reply), ["First", "Second"]);

        let reply = json!({"warning": "Fallback", "warningDetails": ["", false]});
        assert_eq!(Session::reply_warnings(&reply), ["Fallback"]);
    }

    /// A paint chosen again as a swatch, with only its place changed, is taken whole: its place does not go to
    /// the other paint that the target has.
    #[test]
    fn a_paint_chosen_with_another_place_is_taken_with_the_place() {
        use vectorcraft_color::Paint;
        use vectorcraft_tools::{PaintDefaults, SwatchPlace};
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: craft_geom::Affine::IDENTITY };
        for what in ["an interaction's start", "changed paints"] {
            for fill in [true, false] {
                let mut start = PaintDefaults::for_mode(vectorcraft_doc::ColorMode::Rgb);
                let mut was = start.clone();
                start.choose_placed(fill, pattern("Bars"), None);
                was.choose_placed(fill, pattern("Dots"), None);
                let mut now = was.clone();
                now.choose_placed(fill, pattern("Dots"), Some(SwatchPlace::Pattern));
                let other = start.shown(!fill);
                if what == "changed paints" {
                    super::take_changed_paints(&mut start, &was, &now);
                } else {
                    Session::take_paint_changes(&mut start, &now, &was);
                }
                assert_eq!(start.shown(fill), pattern("Dots"), "{what}, fill {fill}");
                assert_eq!(start.swatch_place(fill), Some(SwatchPlace::Pattern), "{what}, fill {fill}");
                assert_eq!(start.shown(!fill), other, "{what}, fill {fill}: the other paint stays");
            }
        }
    }

    /// The output batch joins the group that drew its art as soon as it is inserted, before the save is journaled.
    /// Cancel drops those entries, so replay leaves the drawing and the files already written by the live session.
    #[test]
    fn preview_output_before_save_leaves_the_journal_with_its_canceled_undo_group() {
        let dir = vectorcraft_testkit::TempDir::new("group-preview-output");
        let export = dir.join("selection.svg");
        let save = dir.join("drawing.svg");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 30, "height": 30})).unwrap();
        let drawn = s.doc().unwrap().selection.objects[0];
        s.begin_interaction("Move").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        s.preview("object.move", &json!({"ids": [drawn.0], "dx": 37, "dy": 0})).unwrap();
        s.execute("document.exportSelection", &json!({"path": export})).unwrap();

        // Exercise insertion separately from the save's own journal bookkeeping.
        let mut at = s.journal.len();
        s.journal_preview_output_before_save("file.saveCopy", &mut at);
        s.execute("file.saveCopy", &json!({"path": save})).unwrap();
        s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
        let exported = std::fs::read(&export).unwrap();
        let saved = std::fs::read(&save).unwrap();

        assert!(s.doc().unwrap().doc.node(drawn).is_none());
        let mut replayed = Session::new();
        for (id, params) in s.journal.iter() {
            replayed.replay(id, params).unwrap();
        }
        assert_eq!(replayed.doc().unwrap().doc, s.doc().unwrap().doc);
        assert_eq!(std::fs::read(&export).unwrap(), exported);
        assert_eq!(std::fs::read(&save).unwrap(), saved);
    }
}
