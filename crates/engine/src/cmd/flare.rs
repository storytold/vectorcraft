//! Flares (the Flare tool): `shape.flare` draws a group of radial-gradient paths that keeps the
//! settings it was drawn with ([`FlareSpec`]), and `shape.editFlare` draws it again from them.

use std::sync::Arc;

use craft_geom::{Affine, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::flare::{DEFAULT_SEED, FlareSpec, json_close, part_node, parts};
use vectorcraft_doc::{Document, Node, NodeId};

use super::create::{bbox_turn, constrained_turn, count_or};
use super::oncanvas::drawing_into;
use super::{
    EngineError, Result, Session, bad, check_numbers, f64_or, f64_req, given_objects, in_range, number_at_least, number_in, number_or,
    reading_saved_step,
};

const C: &str = "shape.editFlare";

/// The values a setting of [`SETTINGS`] takes.
#[derive(Clone, Copy)]
enum Limit {
    /// Every number.
    Any,
    /// This number or more.
    AtLeast(f64),
    /// From the first number to the second.
    Range(f64, f64),
}

/// `shape.flare`'s settings besides the center, the rings' end point, the counts and the seed:
/// (key, default, the values it takes).
const SETTINGS: [(&str, f64, Limit); 9] = [
    ("diameter", 100.0, Limit::AtLeast(1.0)),
    ("opacity", 50.0, Limit::Range(0.0, 100.0)),
    ("brightness", 30.0, Limit::Range(0.0, 100.0)),
    ("growth", 20.0, Limit::Range(0.0, 1000.0)),
    ("fuzziness", 50.0, Limit::Range(0.0, 100.0)),
    ("longest", 300.0, Limit::Range(0.0, 1000.0)),
    ("rayFuzziness", 100.0, Limit::Range(0.0, 100.0)),
    ("rotation", 0.0, Limit::Any),
    ("largest", 50.0, Limit::Range(0.0, 1000.0)),
];

/// Reads a flare setting or uses its default. A live call rejects values outside its range.
/// A saved step uses the nearest limit.
fn setting(p: &Value, key: &str, default: f64, limit: Limit, cmd: &str) -> Result<f64> {
    match limit {
        Limit::Any => number_or(p, key, default, cmd),
        Limit::AtLeast(lo) => number_at_least(p, key, default, lo, cmd),
        Limit::Range(lo, hi) => number_in(p, key, default, (lo, hi), cmd),
    }
}

/// The most rays and the most rings a flare has.
const MAX_PARTS: f64 = 50.0;

/// The count of rays or rings `p` gives for `key`, as [`count_or`] reads it: from 0 to [`MAX_PARTS`].
fn part_count(p: &Value, key: &str, default: u64, cmd: &str) -> Result<u64> {
    in_range(count_or(p, key, default as f64, cmd)?, key, (0.0, MAX_PARTS), cmd).map(|n| n as u64)
}

/// `end`, the rings' end point, or an error naming `x2` or `y2` when that coordinate is not a
/// finite number (a `pathLength` so large that the end point overflows).
fn finite_end(end: Point, cmd: &str) -> Result<Point> {
    match [("x2", end.x), ("y2", end.y)].into_iter().find(|(_, v)| !v.is_finite()) {
        None => Ok(end),
        Some((key, _)) => Err(bad(cmd, format!("{key} must be a finite coordinate"))),
    }
}

/// `shape.flare`'s params `p` with every setting given: the defaults filled in, the counts
/// checked and the rings' end point as `x2`, `y2` (from `pathLength` and `direction` when `p` gives no
/// end point), with `ringSeed` when `p` gives one.
fn settings_of(p: &Value, cmd: &str) -> Result<Value> {
    let c = Point::new(f64_req(p, "cx", cmd)?, f64_req(p, "cy", cmd)?);
    check_numbers(p, &["x2", "y2", "direction", "pathLength", "seed", "ringSeed"], cmd)?;
    let seed_of = |key: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| bad(cmd, format!("`{key}` must be a whole number of at least 0, not {v}"))),
    };
    let seed = seed_of("seed")?.unwrap_or(DEFAULT_SEED);
    // Each `ringSeed` below 2^53 (what a JSON number holds exactly) places the rings anew.
    let ring_seed = match seed_of("ringSeed")? {
        Some(r) if r >= 1 << 53 => return Err(bad(cmd, format!("`ringSeed` must be below 2^53, not {r}"))),
        r => r,
    };
    let rays = part_count(p, "rays", 15, cmd)?;
    let rings = part_count(p, "rings", 10, cmd)?;
    // The end point is given whole or not at all: a lone `x2` or `y2` is refused.
    let end = match (p.get("x2").and_then(Value::as_f64), p.get("y2").and_then(Value::as_f64)) {
        (Some(x), Some(y)) => Point::new(x, y),
        (None, None) => {
            let a = f64_or(p, "direction", 45.0).to_radians();
            finite_end(c + Vec2::new(a.cos(), -a.sin()) * f64_or(p, "pathLength", 300.0), cmd)?
        }
        _ => Point::new(f64_req(p, "x2", cmd)?, f64_req(p, "y2", cmd)?),
    };
    let mut v = json!({ "cx": c.x, "cy": c.y, "x2": end.x, "y2": end.y, "rays": rays, "rings": rings, "seed": seed });
    if let Some(r) = ring_seed {
        v["ringSeed"] = json!(r);
    }
    for (key, default, limit) in SETTINGS {
        v[key] = json!(setting(p, key, default, limit, cmd)?);
    }
    Ok(v)
}

/// The objects of a flare drawn with the settings `v`, transformed by `xf`. A new flare's parts
/// (`old` None) get new ids and take the document's Align New Objects to Pixel Grid. A flare drawn
/// again from its parts `old` keeps, for each part, the id, pixel-aligned property and
/// bounding-box angle of the old part it replaces (the same kind of part, counted in order: the
/// second ring replaces the second ring); a part that replaces none gets a new id and the first
/// old part's property and angle.
fn part_nodes(d: &mut Document, v: &Value, xf: Affine, old: Option<&[Arc<Node>]>) -> Vec<Arc<Node>> {
    let mut seen: Vec<&str> = vec![];
    parts(v)
        .into_iter()
        .map(|part| {
            let name = part.0;
            let nth = seen.iter().filter(|n| **n == name).count();
            seen.push(name);
            let replaced = old.and_then(|old| old.iter().filter(|c| c.name.as_deref() == Some(name)).nth(nth));
            let id = replaced.map_or_else(|| d.alloc_id(), |c| c.id);
            let mut n = part_node(id, part, Affine::IDENTITY, false);
            match old {
                None => super::object::align_new_object(d, &mut n),
                Some(old) => n.extras_mut().pixel_aligned = replaced.or(old.first()).is_some_and(|c| c.extras().pixel_aligned),
            }
            if xf != Affine::IDENTITY {
                n.transform(xf, false);
            }
            if let Some(like) = replaced.or(old.and_then(|old| old.first())) {
                n.bbox_angle = like.bbox_angle;
            }
            Arc::new(n)
        })
        .collect()
}

/// `shape.flare`: a flare group that keeps its settings. Its bounding box is turned with rays at
/// General › Constrain Angle ([`constrained_turn`]).
pub(super) fn flare(s: &mut Session, p: &Value) -> Result<Value> {
    let v = settings_of(p, "shape.flare")?;
    let turn = bbox_turn(constrained_turn(s, f64_or(&v, "rotation", 0.0)));
    let parent = s.doc()?.target_parent()?;
    let id = drawing_into(s, parent, |s, art| {
        s.edit("Flare", |d, sel| {
            let children = part_nodes(d, &v, Affine::IDENTITY, None);
            let gid = d.alloc_id();
            let mut g = Node::group(gid, children);
            g.name = Some("Flare".into());
            g.extras_mut().flare = Some(Box::new(FlareSpec::new(v)));
            if turn != 0.0 {
                g.turn_boxes(turn);
            }
            art.store(d, &mut g);
            d.insert(parent, usize::MAX, g)?;
            sel.set([gid]);
            Ok(gid)
        })
    })?;
    Ok(json!({ "id": id.0 }))
}

/// The settings of flare `id`: a group drawn by the Flare tool whose parts are still the ones its
/// settings draw, in place ([`FlareSpec::draws`]). A flare whose parts were edited, distorted,
/// removed or added to, or whose art was flattened to a line, is no longer one.
pub fn flare_settings(d: &Document, id: NodeId) -> Option<FlareSpec> {
    let n = d.node(id)?;
    let spec = n.extras().flare.as_deref()?;
    // Settings a file holds are read as `shape.flare` reads those of a saved step: one past its limit counts as the
    // limit, which is what the flare is drawn with.
    let params = reading_saved_step(true, || settings_of(&spec.params, "shape.flare")).ok()?;
    let spec = FlareSpec { params, transform: spec.transform };
    spec.draws(n).then_some(spec)
}

/// The flares `shape.editFlare` changes: those `p` names, else the selected flares. Each must be a
/// flare that can be edited.
fn flares_to_edit(s: &Session, p: &Value) -> Result<Vec<(NodeId, FlareSpec)>> {
    let given = given_objects(s, p, C)?;
    let d = &s.doc()?.doc;
    let flare = |id: NodeId| flare_settings(d, id).filter(|_| d.is_editable(id)).map(|spec| (id, spec));
    let flares: Vec<(NodeId, FlareSpec)> = match &given {
        Some(ids) => ids.iter().map(|id| flare(*id)).collect::<Option<Vec<_>>>().unwrap_or_default(),
        None => s.doc()?.selection.objects.iter().filter_map(|id| flare(*id)).collect(),
    };
    if flares.is_empty() {
        return Err(EngineError::Other("select a flare".into()));
    }
    Ok(flares)
}

/// The settings `old` changed as `p` asks (`shape.editFlare`'s params). The center and the end
/// point `p` gives are in the document, where the flare is now drawn, which `xf` maps from where
/// it was drawn.
fn edited(old: &Value, p: &Value, xf: Affine) -> Result<Value> {
    let mut v = old.clone();
    let inv = xf.inverse();
    let point = |kx: &str, ky: &str| -> Result<Option<Point>> {
        if p.get(kx).is_none_or(Value::is_null) && p.get(ky).is_none_or(Value::is_null) {
            return Ok(None);
        }
        // A point that leaves the finite range where the flare was drawn is refused, not stored.
        let q = inv * Point::new(f64_req(p, kx, C)?, f64_req(p, ky, C)?);
        match [(kx, q.x), (ky, q.y)].into_iter().find(|(_, v)| !v.is_finite()) {
            None => Ok(Some(q)),
            Some((key, _)) => Err(bad(C, format!("{key} must be a finite coordinate"))),
        }
    };
    let c = point("cx", "cy")?;
    let end = point("x2", "y2")?;
    if let Some(c) = c {
        v["cx"] = json!(c.x);
        v["cy"] = json!(c.y);
    }
    let centre = Point::new(f64_or(&v, "cx", 0.0), f64_or(&v, "cy", 0.0));
    let old_end = Point::new(f64_or(&v, "x2", centre.x), f64_or(&v, "y2", centre.y));
    let end = match end {
        Some(e) => e,
        None if p.get("pathLength").is_some_and(|l| !l.is_null()) || p.get("direction").is_some_and(|a| !a.is_null()) => {
            // The path length and the direction are where the flare is drawn now; the direction is
            // measured counter-clockwise from 3 o'clock, as `shape.flare` takes it.
            let (c, e) = (xf * centre, xf * old_end);
            let d = e - c;
            let a = number_or(p, "direction", (-d.y).atan2(d.x).to_degrees(), C)?.to_radians();
            finite_end(inv * (c + Vec2::new(a.cos(), -a.sin()) * number_or(p, "pathLength", d.hypot(), C)?), C)?
        }
        // Moving the center leaves the rings' end point where it is.
        None => old_end,
    };
    v["x2"] = json!(end.x);
    v["y2"] = json!(end.y);
    for (key, _, limit) in SETTINGS {
        if p.get(key).is_some_and(|x| !x.is_null()) {
            v[key] = json!(setting(p, key, 0.0, limit, C)?);
        }
    }
    for key in ["rays", "rings"] {
        if p.get(key).is_some_and(|x| !x.is_null()) {
            v[key] = json!(part_count(p, key, 0, C)?);
        }
    }
    settings_of(&v, C)
}

/// `shape.editFlare`: draw the flares again with the settings `p` changes, each in its place and
/// transformed as it has been since it was drawn, as one undo step.
pub(super) fn edit_flare(s: &mut Session, p: &Value) -> Result<Value> {
    let mut numbers: Vec<&str> = SETTINGS.iter().map(|(key, ..)| *key).collect();
    numbers.extend(["cx", "cy", "x2", "y2", "pathLength", "direction", "rays", "rings"]);
    check_numbers(p, &numbers, C)?;
    let flares = flares_to_edit(s, p)?;
    let mut changed: Vec<(NodeId, FlareSpec)> = vec![];
    for (id, spec) in &flares {
        let v = edited(&spec.params, p, spec.transform)?;
        if !json_close(&v, &spec.params, 1e-9) {
            changed.push((*id, FlareSpec { params: v, transform: spec.transform }));
        }
    }
    let ids: Vec<u64> = flares.iter().map(|(id, _)| id.0).collect();
    // Nothing changes: no undo step.
    if changed.is_empty() {
        return Ok(json!({ "ids": ids }));
    }
    let edited_ids: Vec<NodeId> = changed.iter().map(|(id, _)| *id).collect();
    s.edit("Edit Flare", |d, _| {
        for (id, spec) in changed {
            let old: Vec<Arc<Node>> = d.node(id).and_then(Node::children).cloned().unwrap_or_default();
            let children = part_nodes(d, &spec.params, spec.transform, Some(&old));
            let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
            if let Some(ch) = n.children_mut() {
                *ch = children;
            }
            n.extras_mut().flare = Some(Box::new(spec));
        }
        if !crate::sanity::objects_in_range(d, &edited_ids) {
            return Err(EngineError::Other("result would exceed the canvas (coordinates out of range)".into()));
        }
        Ok(())
    })?;
    Ok(json!({ "ids": ids }))
}
