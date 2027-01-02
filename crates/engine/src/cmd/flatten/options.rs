use std::collections::HashSet;

use vectorcraft_doc::{NodeId, Selection};
use vectorcraft_flatten::{
    Applied, Plan, Targets, apply, apply_with_repeat_placement, can_hold_group_effects, flattened_clip_layers, group_clip_layers,
    group_flattened_layers, needs_selected_repeat_placement, open_knockout_groups, place_selected_repeat_sources, plan, plan_placed_sources,
    remove_emptied_groups, see_through_clip_layers,
};
use vectorcraft_render::effects::stroke::trims_inner_lobes;

use super::super::pathops::with_trim_param;
use super::super::rasterfx;
use super::super::textwrap_results::{WRAPS_DROPPED, fit_flattened_wraps, with_dropped};
use super::super::variablecmds::settle_typing;
use super::report::target_roots;
use super::{Document, EngineError, FlattenOptions, Node, NodeKind, Result, Session, Value, bad, json, switch_or};

const SELECT_OBJECTS: &str = "Flatten Transparency: select objects to flatten";

pub(super) fn flatten(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.flattenTransparency";
    let o = s.flatten_options(p).map_err(|m| bad(C, m))?;
    // A call that fails on its params leaves the typing in progress.
    switch_or(p, "trimInnerStrokeLobes", trims_inner_lobes(), C)?;
    let targets = target_roots(s, p)?;
    let doc = &s.doc()?.doc;
    if targets.roots.is_empty()
        && (targets.clip_layers.is_empty()
            || rasterfx::on_deep_stack(doc, || see_through_clip_layers(doc, &targets.clip_layers, &o, None))?.is_empty())
    {
        return Err(EngineError::Other(SELECT_OBJECTS.into()));
    }
    // The plan is made of the document with the typed text, which the edit applies it to.
    settle_typing(s)?;
    let targets = target_roots(s, p)?;
    let st = s.doc()?;
    let revision = st.revision;
    let current = st.current_layer().and_then(|id| st.doc.ancestry(id)).unwrap_or_default();
    let mut applied = Applied::default();
    let mut out = with_trim_param(s, p, C, |s| flatten_targets(s, targets, o, &mut applied))?;
    // A current sublayer that went into the flat art leaves the layer around it current.
    let st = s.doc_mut()?;
    if !current.is_empty() && st.current_layer().is_none() {
        st.active_layer = current.into_iter().rev().find(|id| st.doc.node(*id).is_some_and(Node::is_layer)).or_else(|| st.doc.default_layer());
    }
    // Planning can encounter a fallback even when there is no edit to apply.
    if s.doc()?.revision == revision
        && let Some(fields) = out.as_object_mut()
    {
        fields.remove("warning");
        fields.remove("warningDetails");
    }
    // A placed document whose file can't be read stays linked, also when nothing else changes, and so
    // does clipping type that can't become outlines.
    let noted = applied.left_warnings();
    if !noted.is_empty() {
        let mut details = out["warningDetails"].as_array().cloned().unwrap_or_default();
        details.extend(noted.into_iter().map(Value::from));
        out["warning"] = json!(details.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "));
        out["warningDetails"] = json!(details);
    }
    Ok(out)
}

/// Plan and apply the flattening using the current trimming setting. `applied` takes what is left to
/// report ([`Applied`]). Planning draws the art, so that of a document that draws deep runs on a deep stack
/// ([`rasterfx::on_deep_stack`]).
fn flatten_targets(s: &mut Session, Targets { roots: named, clip_layers }: Targets, mut o: FlattenOptions, applied: &mut Applied) -> Result<Value> {
    (o.in_layers, o.whole_effects) = (true, true);
    let mut src = s.doc()?.doc.clone();
    o.target_clip_layers = clip_layers;
    let clip_layers = if o.target_clip_layers.is_empty() {
        vec![]
    } else {
        rasterfx::on_deep_stack(&src, || flattened_clip_layers(&src, &o.target_clip_layers, &named, &o, None))?
    };
    let mut roots = named.clone();
    if !clip_layers.is_empty() {
        let groups;
        (roots, groups) = group_clip_layers(std::sync::Arc::make_mut(&mut src), roots, &clip_layers);
        o.clip_layer_groups = groups.into_iter().map(|(group, _)| group).collect();
    }
    if roots.is_empty() {
        return Err(EngineError::Other(SELECT_OBJECTS.into()));
    }
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let contours = rasterfx::contour_counts();
    let left_out = rasterfx::LeftOut::so_far();
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    // Opening the knockout groups plans their objects too.
    let open_and_plan = || -> Result<_> {
        let (roots, opened) = open_knockout_groups(&src, roots.clone(), &o)?;
        let place_sources = needs_selected_repeat_placement(&src, &roots, &o);
        let planned = if place_sources { None } else { Some(plan(&src, &roots, &o, true, None)?.with_art_of_kept_layers(&src, &o)) };
        Ok((roots, opened, planned))
    };
    let (roots, mut opened, planned) = rasterfx::on_deep_stack(&src, open_and_plan)?;
    let planning_warnings = |d: &Document, planned: &Plan| {
        let drawn = rasterfx::undecoded_warning(failed)
            .into_iter()
            .chain(rasterfx::rasterize_band_warning(band_fallbacks))
            .chain(rasterfx::contour_warnings(contours))
            .chain(rasterfx::uncut_strokes_warning(uncut_before));
        let mut warnings = drawn.map(str::to_owned).collect::<Vec<_>>();
        // The objects that are not flattened keep their effects.
        if planned.flat.iter().flat_map(|f| &f.roots).any(|id| d.node(*id).is_some_and(|n| can_hold_group_effects(d, n))) {
            rasterfx::note_left_out(left_out, &mut warnings);
        }
        if planned.mixes_spots(None) {
            warnings.push(super::SPOTS_IN_PROCESS.into());
        }
        warnings
    };
    let mut warnings = planned.as_ref().map_or_else(Vec::new, |planned| planning_warnings(&src, planned));
    // For a plan that changes nothing; applying one counts what the opened files leave.
    applied.unread = planned.iter().flat_map(|p| &p.work).fold(0, |sum: usize, k| sum.saturating_add(k.unread));
    let options = serde_json::to_value(&o).unwrap_or_default();
    if let Some(p) = planned.as_ref().filter(|p| p.flat.is_empty() && !p.work.iter().any(|k| k.changes)) {
        // The clip groups of clipping layers are in `src` alone.
        let mut kept = if clip_layers.is_empty() { p.kept.clone() } else { named };
        kept.sort_by_key(|id| src.index_path(*id));
        let ids: Vec<u64> = kept.iter().map(|i| i.0).collect();
        return Ok(json!({ "ids": ids, "rasterized": 0, "vector": 0, "options": options }));
    }
    type Flattened = (Vec<NodeId>, usize, usize, Vec<NodeId>);
    let flatten = |d: &mut Document, sel: &mut Selection, placed: &mut HashSet<NodeId>| -> Result<(Flattened, bool)> {
        let before = d.clone();
        let threaded = crate::cmd::threads::frames(d);
        // The same groups, with the same ids, as in `src`, which the plan is made of.
        group_clip_layers(d, vec![], &clip_layers);
        let out = if let Some(mut planned) = planned {
            group_flattened_layers(d, &mut planned, &o)?;
            apply(d, sel, planned, &o, placed, applied)?
        } else {
            // The selected source roots become their placed copies before the plan measures or
            // replaces artwork. Keep all placements in the same bounded expansion operation.
            let mut expansion = crate::cmd::patterncmds::RepeatExpansion::new(placed);
            let roots = place_selected_repeat_sources(d, roots, &mut opened, &o, &mut expansion)?;
            let art: &Document = d;
            let plan_here = || plan_placed_sources(art, &roots, &o, true).map(|plan| plan.with_art_of_kept_layers(art, &o));
            let mut planned = rasterfx::on_deep_stack(art, plan_here)?;
            warnings = planning_warnings(d, &planned);
            group_flattened_layers(d, &mut planned, &o)?;
            let (ids, vector, rasterized) = apply_with_repeat_placement(d, sel, planned, &o, &mut expansion, applied)?;
            let mut linked = expansion.into_linked();
            if !linked.is_empty() {
                let mut surviving = HashSet::new();
                for layer in &d.layers {
                    vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| {
                        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                            surviving.insert(n.id);
                        }
                    });
                }
                linked.retain(|id| surviving.contains(id));
            }
            (ids, vector, rasterized, linked)
        };
        remove_emptied_groups(d, &opened)?;
        rasterfx::refuse_without_inks(failed)?;
        // Frames of threaded text that were outlined or flattened leave their threads with the
        // text they show.
        crate::cmd::threads::leave_threads(d, &threaded);
        applied.wrap_dropped |= fit_flattened_wraps(&before, d, &out.0, &applied.covered)?;
        // Type that can't become outlines stays as it is.
        let changed = !before.same_outside_layers(d) || !crate::cmd::plugin::same_art(&before.layers, &d.layers);
        Ok((out, changed))
    };
    let ((ids, vector, rasterized, linked), wrap_dropped) =
        with_dropped(|| s.edit_with_placed_backdrops_if_changed("Flatten Transparency", flatten))?;
    applied.wrap_dropped |= wrap_dropped;
    let mut out = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "rasterized": rasterized, "vector": vector, "options": options });
    if !linked.is_empty() {
        crate::cmd::patterncmds::report_linked_sampled_symbols(&mut out, &linked);
        if let Some(warning) = out["warning"].as_str() {
            warnings.push(warning.to_owned());
        }
    }
    warnings.extend(crate::cmd::bristle_strokes::warning(&src).map(str::to_owned));
    warnings.extend(applied.wrap_dropped.then(|| WRAPS_DROPPED.to_owned()));
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    Ok(out)
}
