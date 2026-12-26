use std::collections::HashSet;

use vectorcraft_flatten::{
    LeftArt, Plan, Targets, apply, apply_with_repeat_placement, can_hold_group_effects, group_clip_layers, group_flattened_layers,
    needs_selected_repeat_placement, place_selected_repeat_sources, plan, plan_placed_sources, see_through_clip_layers, unread_warning,
};
use vectorcraft_render::effects::stroke::trims_inner_lobes;

use super::super::pathops::with_trim_param;
use super::super::rasterfx;
use super::super::textwrap_results::drop_costly_wraps;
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
    if targets.roots.is_empty() && see_through_clip_layers(&s.doc()?.doc, &targets.clip_layers, &o)?.is_empty() {
        return Err(EngineError::Other(SELECT_OBJECTS.into()));
    }
    // The plan is made of the document with the typed text, which the edit applies it to.
    settle_typing(s)?;
    let targets = target_roots(s, p)?;
    let st = s.doc()?;
    let revision = st.revision;
    let current = st.current_layer().and_then(|id| st.doc.ancestry(id)).unwrap_or_default();
    let mut left = LeftArt::default();
    let mut out = with_trim_param(s, p, C, |s| flatten_targets(s, targets, o, &mut left))?;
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
    // A placed document whose file can't be read stays linked, also when nothing else changes.
    if let Some(warning) = unread_warning(left.unread) {
        let mut details = out["warningDetails"].as_array().cloned().unwrap_or_default();
        details.push(json!(warning));
        out["warning"] = json!(details.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "));
        out["warningDetails"] = json!(details);
    }
    Ok(out)
}

/// Plan and apply the flattening using the current trimming setting. `left` takes what the outline
/// options leave as it is.
fn flatten_targets(s: &mut Session, Targets { roots: named, clip_layers }: Targets, mut o: FlattenOptions, left: &mut LeftArt) -> Result<Value> {
    o.in_layers = true;
    let mut src = s.doc()?.doc.clone();
    let clip_layers = see_through_clip_layers(&src, &clip_layers, &o)?;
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
    let effects_left_out = vectorcraft_render::effects::group_effects_left_out();
    let uncut_before = vectorcraft_render::addons::halftone::uncut_strokes();
    let place_sources = needs_selected_repeat_placement(&src, &roots, &o);
    let planned = if place_sources { None } else { Some(plan(&src, &roots, &o, true, None)?.with_art_of_kept_layers(&src, &o)) };
    let planning_warnings = |d: &Document, planned: &Plan| {
        let drawn =
            [rasterfx::undecoded_warning(failed), rasterfx::rasterize_band_warning(band_fallbacks), rasterfx::uncut_strokes_warning(uncut_before)];
        let mut warnings = drawn.into_iter().flatten().map(str::to_owned).collect::<Vec<_>>();
        // The objects that are not flattened keep their effects.
        if planned.flat.iter().flat_map(|f| &f.roots).any(|id| d.node(*id).is_some_and(|n| can_hold_group_effects(d, n))) {
            rasterfx::note_group_effects(effects_left_out, &mut warnings);
        }
        warnings
    };
    let mut warnings = planned.as_ref().map_or_else(Vec::new, |planned| planning_warnings(&src, planned));
    // For a plan that changes nothing; applying one counts what the opened files leave.
    left.unread = planned.iter().flat_map(|p| &p.work).fold(0, |sum: usize, k| sum.saturating_add(k.unread));
    let options = serde_json::to_value(&o).unwrap_or_default();
    if let Some(p) = planned.as_ref().filter(|p| p.flat.is_empty() && !p.work.iter().any(|k| k.changes)) {
        // The clip groups of clipping layers are in `src` alone.
        let mut kept = if clip_layers.is_empty() { p.kept.clone() } else { named };
        kept.sort_by_key(|id| src.index_path(*id));
        let ids: Vec<u64> = kept.iter().map(|i| i.0).collect();
        return Ok(json!({ "ids": ids, "rasterized": 0, "vector": 0, "options": options }));
    }
    let (ids, vector, rasterized, linked) = s.edit_with_placed_backdrops("Flatten Transparency", |d, sel, placed| {
        let before = d.clone();
        let threaded = crate::cmd::threads::frames(d);
        // The same groups, with the same ids, as in `src`, which the plan is made of.
        group_clip_layers(d, vec![], &clip_layers);
        let out = if let Some(mut planned) = planned {
            group_flattened_layers(d, &mut planned, &o)?;
            apply(d, sel, planned, &o, placed, left)?
        } else {
            // The selected source roots become their placed copies before the plan measures or
            // replaces artwork. Keep all placements in the same bounded expansion operation.
            let mut expansion = crate::cmd::patterncmds::RepeatExpansion::new(placed);
            let roots = place_selected_repeat_sources(d, roots, &o, &mut expansion)?;
            let mut planned = plan_placed_sources(d, &roots, &o, true)?.with_art_of_kept_layers(d, &o);
            warnings = planning_warnings(d, &planned);
            group_flattened_layers(d, &mut planned, &o)?;
            let (ids, vector, rasterized) = apply_with_repeat_placement(d, sel, planned, &o, &mut expansion, left)?;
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
        // Frames of threaded text that were outlined or flattened leave their threads with the
        // text they show.
        crate::cmd::threads::leave_threads(d, &threaded);
        drop_costly_wraps(&before, d, &out.0);
        Ok(out)
    })?;
    let mut out = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "rasterized": rasterized, "vector": vector, "options": options });
    if !linked.is_empty() {
        crate::cmd::patterncmds::report_linked_sampled_symbols(&mut out, &linked);
        if let Some(warning) = out["warning"].as_str() {
            warnings.push(warning.to_owned());
        }
    }
    warnings.extend(crate::cmd::bristle_strokes::warning(&src).map(str::to_owned));
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    Ok(out)
}
