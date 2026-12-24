//! Randomize Fill Colors (`addon.color.randomFill`, Object › Plug-ins › Color Effects › Randomize
//! Fill Colors…): each selected filled path, compound path and live compound shape, and each one inside the selected
//! groups, gets a fill color of its own, picked at random from a seed: any color, a tint of one
//! global or spot swatch, or a gray, as one undo step.

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use vectorcraft_color::recolor::Rng;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::super::super::colorcmds::{edit_if_changed, keeping_series_paint};
#[cfg(test)]
use super::super::super::graph::is_design_art;
use super::super::super::graph::{is_series_group, paint_targets, series_drawn_designs};
use super::super::super::menucmds::whole_or;
use super::super::super::paint::swatch_solid;
use super::super::super::{bad, checked_ids_or_selection, number_or, text_param};
use crate::{Result, Session};

const C: &str = "addon.color.randomFill";
/// The schemes the colors are picked from (`scheme`).
pub const SCHEMES: [&str; 3] = ["color", "tint", "gray"];

/// How each color is picked.
enum Scheme {
    /// Any color: red, green and blue each at random, in the document's color mode.
    Color,
    /// A tint of the swatch, from the least to the most (0..1).
    Tint(String, f32, f32),
    /// A gray, from the least black to the most (0..1).
    Gray(f32, f32),
}

/// The percentage `p` gives for `key` (`default` when left out).
fn percent(p: &Value, key: &str, default: f64) -> Result<f64> {
    let v = number_or(p, key, default, C)?;
    if (0.0..=100.0).contains(&v) { Ok(v) } else { Err(bad(C, format!("`{key}` must be from 0 to 100"))) }
}

/// The scheme `p` asks for, checked against the document's swatches.
fn scheme(s: &Session, p: &Value) -> Result<Scheme> {
    let name = text_param(p, "scheme", C)?.unwrap_or("color");
    if !SCHEMES.contains(&name) {
        return Err(bad(C, "`scheme` must be color, tint or gray"));
    }
    let given = |key: &str| p.get(key).is_some_and(|v| !v.is_null());
    if name == "color" && (given("min") || given("max")) {
        return Err(bad(C, "`min` and `max` go with scheme tint or gray"));
    }
    if name != "tint" && given("swatch") {
        return Err(bad(C, "`swatch` goes with scheme tint"));
    }
    if name == "color" {
        return Ok(Scheme::Color);
    }
    let (min, max) = (percent(p, "min", 0.0)?, percent(p, "max", 100.0)?);
    if min > max {
        return Err(bad(C, "`min` is greater than `max`"));
    }
    let (min, max) = ((min / 100.0) as f32, (max / 100.0) as f32);
    if name == "gray" {
        return Ok(Scheme::Gray(min, max));
    }
    let swatch = text_param(p, "swatch", C)?.ok_or_else(|| bad(C, "scheme tint needs a `swatch`: a global or spot color swatch"))?;
    let d = &s.doc()?.doc;
    swatch_solid(d, swatch, Some(1.0)).map_err(|e| bad(C, e))?;
    if let Some((base, _)) = d.swatch_link(swatch)
        && d.tint_paint(&base, 1.0).is_none()
    {
        return Err(bad(C, format!("`{swatch}` needs a global or spot base swatch `{base}`")));
    }
    Ok(Scheme::Tint(swatch.to_string(), min, max))
}

/// Whether the object `id` is left as it is: it, or a layer or group holding it, is hidden or
/// locked, or it is the clipping path of the group or layer holding it.
fn left_alone(d: &Document, id: NodeId, clips: &mut vectorcraft_doc::ClippingPathCache) -> bool {
    let Some(line) = d.ancestry(id) else { return true };
    let nodes: Vec<&Node> = line.iter().filter_map(|id| d.node(*id)).collect();
    if nodes.len() != line.len() || nodes.iter().any(|n| !n.visible || n.locked) {
        return true;
    }
    matches!(nodes.as_slice(), [.., parent, n] if clips.get(d, parent.id) == Some(n.id))
}

/// Add to `out` `n` when it is a filled path, compound path or live compound shape that is shown and unlocked, or the
/// ones inside it when it is a group or a layer. Clipping paths (including compound paths),
/// guides, type, images, symbol instances,
/// blends and envelopes are left as they are.
fn filled(n: &Node, out: &mut Vec<NodeId>) {
    if !n.visible || n.locked {
        return;
    }
    if n.is_compound_shape() {
        if !n.appearance.fill_paint().is_none() {
            out.push(n.id);
        }
        return;
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let mask = n.clipping_path_index();
            for (i, c) in children.iter().enumerate() {
                if Some(i) != mask {
                    filled(c, out);
                }
            }
        }
        NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. } if !n.appearance.fill_paint().is_none() => out.push(n.id),
        _ => {}
    }
}

/// `ids` with each graph series group replaced by the paths, compound paths and live compound shapes directly inside
/// it. A compound path or live compound shape directly in a series group is kept, and the other ids go through
/// [`paint_targets`], as for `paint.setFill`.
fn series_roots(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let is_series = |id: NodeId| doc.node(id).is_some_and(|n| is_series_group(doc, n));
    let compound = |n: &Node| matches!(n.kind, NodeKind::Compound { .. }) || n.is_compound_shape();
    let ordinary: std::collections::HashSet<NodeId> = paint_targets(doc, ids).into_iter().collect();
    let mut out = vec![];
    for id in ids {
        let Some(n) = doc.node(*id) else { continue };
        if is_series(*id) {
            out.extend(n.children().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Path { .. }) || compound(m)).map(|m| m.id));
        } else if (compound(n) && doc.parent_of(*id).is_some_and(is_series)) || ordinary.contains(id) {
            out.push(*id);
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|id| seen.insert(*id));
    out
}

/// The graph series groups among the ancestors of `targets`, each checked once.
fn cached_series_groups(doc: &Document, targets: &[NodeId]) -> HashSet<NodeId> {
    let mut groups: HashSet<NodeId> = targets.iter().filter_map(|id| doc.ancestry(*id)).flatten().collect();
    groups.retain(|id| doc.node(*id).is_some_and(|n| is_series_group(doc, n)));
    groups
}

/// [`is_design_art`] with the series groups looked up in `series_groups`.
fn cached_is_design_art(doc: &Document, id: NodeId, series_groups: &HashSet<NodeId>) -> bool {
    let Some(chain) = doc.ancestry(id) else { return false };
    let Some(at) = chain.iter().position(|a| series_groups.contains(a)) else { return false };
    match chain.len() - at {
        1 => false,
        2 => doc.node(id).is_some_and(|n| !matches!(n.kind, NodeKind::Path { .. })),
        _ => true,
    }
}

pub(super) fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let scheme = scheme(s, p)?;
    let mut rng = Rng::new(whole_or(p, "seed", 0, C)?);
    let ids = checked_ids_or_selection(s, p, C)?;
    if ids.is_empty() {
        return Ok(json!({ "count": 0 }));
    }
    let model = s.doc()?.doc.color_mode.model();
    // A run that gives every object the fill it has records no undo step.
    let count = edit_if_changed(s, "Randomize Fill Colors", |before, d| {
        // Art on a locked artboard is left as it is, as for the other commands that take `ids`.
        let locks = before.locked_artboards();
        // A nested member stands for the outermost compound path or live compound shape after each ancestor is checked.
        let mut resolved = vec![];
        let mut clips = vectorcraft_doc::ClippingPathCache::default();
        for id in &ids {
            let Some(chain) = before.ancestry(*id) else { continue };
            let mut target = None;
            let mut blocked = false;
            let mut parent: Option<&Node> = None;
            let mut layer_object_checked = false;
            for ancestor in &chain {
                let Some(n) = before.node(*ancestor) else {
                    blocked = true;
                    break;
                };
                if !n.visible || n.locked || parent.and_then(|p| clips.get(before, p.id)) == Some(n.id) {
                    blocked = true;
                    break;
                }
                if !layer_object_checked && (n.is_ruler_guide() || !n.is_layer()) {
                    layer_object_checked = true;
                    if !n.is_ruler_guide() && locks.holds(n) {
                        blocked = true;
                        break;
                    }
                }
                if matches!(n.kind, NodeKind::Compound { .. }) || n.is_compound_shape() {
                    target.get_or_insert(*ancestor);
                }
                parent = Some(n);
            }
            if !blocked {
                resolved.push(target.unwrap_or(*id));
            }
        }
        // A graph's series group stands for its marks, as for `paint.setFill`.
        let roots = series_roots(before, &resolved);
        let mut targets = vec![];
        for id in &roots {
            let id = *id;
            if left_alone(before, id, &mut clips) || locks.holds_id(id) {
                continue;
            }
            let Some(n) = before.node(id) else { continue };
            filled(n, &mut targets);
        }
        let series_groups = cached_series_groups(before, &targets);
        let mut seen = std::collections::HashSet::new();
        let compound_groups: HashSet<NodeId> = targets
            .iter()
            .filter_map(|id| {
                let n = before.node(*id)?;
                if !(matches!(n.kind, NodeKind::Compound { .. }) || n.is_compound_shape()) || n.extras().graph_design_art {
                    return None;
                }
                before.parent_of(*id).filter(|p| series_groups.contains(p))
            })
            .collect();
        let mut drawn_designs = HashMap::new();
        // The series groups whose compounds are marks: the series draws no compound design, so the graph made none of
        // them from one. Only a design the series draws can have made a compound. Each series is checked once.
        let compound_marks: HashSet<NodeId> = compound_groups
            .iter()
            .copied()
            .filter(|group| {
                let Some(index) = before.node(*group).and_then(|g| g.extras().series_index).and_then(|i| usize::try_from(i).ok()) else {
                    return false;
                };
                let graph = before.parent_of(*group).and_then(|p| before.node(p));
                graph.is_some_and(|graph| {
                    let Some(spec) = graph.extras().graph.as_deref() else { return false };
                    let drawn = drawn_designs.entry(graph.id).or_insert_with(|| series_drawn_designs(spec));
                    let (marker, column) = drawn(index);
                    ![column, marker].into_iter().flatten().any(|name| {
                        before.graph_designs.iter().any(|design| {
                            design.name == name && (matches!(design.art.kind, NodeKind::Compound { .. }) || design.art.is_compound_shape())
                        })
                    })
                })
            })
            .collect();
        // A compound directly in a series group is one of the series' marks unless the graph drew it from a design;
        // the rest of the series' art below its top level is design art.
        let series_compound = |id: NodeId| {
            let Some(n) = before.node(id) else { return false };
            if !(matches!(n.kind, NodeKind::Compound { .. }) || n.is_compound_shape()) || n.extras().graph_design_art {
                return false;
            }
            before.parent_of(id).is_some_and(|p| compound_marks.contains(&p))
        };
        targets.retain(|id| seen.insert(*id) && !locks.holds_id(*id) && (series_compound(*id) || !cached_is_design_art(before, *id, &series_groups)));
        let count = keeping_series_paint(d, &roots, |d| {
            let mut count = 0;
            for id in &targets {
                let paint = match &scheme {
                    Scheme::Color => Paint::solid(Color::rgb(rng.range(0.0, 1.0), rng.range(0.0, 1.0), rng.range(0.0, 1.0)).in_model(model)),
                    Scheme::Tint(swatch, lo, hi) => swatch_solid(d, swatch, Some(rng.range(*lo, *hi))).map_err(|e| bad(C, e))?,
                    Scheme::Gray(lo, hi) => Paint::solid(Color::gray(rng.range(*lo, *hi))),
                };
                if let Some(n) = d.node_mut(*id)
                    && n.appearance.fill_paint() != paint
                {
                    n.appearance.set_fill(paint);
                    count += 1;
                }
            }
            Ok(count)
        })?;
        Ok((count, count > 0))
    })?;
    Ok(json!({ "count": count }))
}
