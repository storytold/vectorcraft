//! Randomize Fill Colors (`addon.color.randomFill`, Object › Plug-ins › Color Effects › Randomize
//! Fill Colors…): each selected filled path and compound path, and each one inside the selected
//! groups, gets a fill color of its own, picked at random from a seed: any color, a tint of one
//! global or spot swatch, or a gray, as one undo step.

#[cfg(test)]
mod tests;

use serde_json::{Value, json};
use vectorcraft_color::recolor::Rng;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::super::super::colorcmds::{edit_if_changed, keeping_series_paint};
use super::super::super::graph::paint_targets;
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

/// The percentage `p` gives for `key` (`default` when left out) as a fraction.
fn percent(p: &Value, key: &str, default: f64) -> Result<f32> {
    let v = number_or(p, key, default, C)?;
    if (0.0..=100.0).contains(&v) { Ok((v / 100.0) as f32) } else { Err(bad(C, format!("`{key}` must be from 0 to 100"))) }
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
    if name == "gray" {
        return Ok(Scheme::Gray(min, max));
    }
    let swatch = text_param(p, "swatch", C)?.ok_or_else(|| bad(C, "scheme tint needs a `swatch`: a global or spot color swatch"))?;
    swatch_solid(&s.doc()?.doc, swatch, Some(1.0)).map_err(|e| bad(C, e))?;
    Ok(Scheme::Tint(swatch.to_string(), min, max))
}

/// Whether the object `id` is left as it is: it, or a layer or group holding it, is hidden or
/// locked, or it is the clipping path of the group or layer holding it.
fn left_alone(d: &Document, id: NodeId) -> bool {
    let Some(line) = d.ancestry(id) else { return true };
    let nodes: Vec<&Node> = line.iter().filter_map(|id| d.node(*id)).collect();
    if nodes.len() != line.len() || nodes.iter().any(|n| !n.visible || n.locked) {
        return true;
    }
    matches!(nodes.as_slice(), [.., parent, n] if parent.clips() && parent.children().and_then(|c| c.first()).is_some_and(|c| c.id == n.id))
}

/// Add to `out` `n` when it is a filled path or compound path that is shown and unlocked, or the
/// ones inside it when it is a group or a layer. A clipping path (the first object of a clipping
/// group or clipped layer, a compound path included), a guide, type, images, symbol instances,
/// blends and envelopes are left as they are.
fn filled(n: &Node, out: &mut Vec<NodeId>) {
    if !n.visible || n.locked {
        return;
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children.iter().skip(usize::from(n.clips())) {
                filled(c, out);
            }
        }
        NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. } if !n.appearance.fill_paint().is_none() => out.push(n.id),
        _ => {}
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
        // A graph's series group stands for its marks, as for `paint.setFill`.
        let roots = paint_targets(before, &ids);
        // Art on a locked artboard is left as it is, as for the other commands that take `ids`.
        let locks = before.locked_artboards();
        let mut targets = vec![];
        for id in &roots {
            let id = before
                .parent_of(*id)
                .filter(|parent| before.node(*parent).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })))
                .unwrap_or(*id);
            if left_alone(before, id) || locks.holds_id(id) {
                continue;
            }
            let Some(n) = before.node(id) else { continue };
            filled(n, &mut targets);
        }
        let mut seen = std::collections::HashSet::new();
        targets.retain(|id| seen.insert(*id) && !locks.holds_id(*id));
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
