//! Match, group and sort: which objects a command pairs, and the rows and overlaps it groups.

pub mod artboard_guides;
pub mod marks;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, OrientedBox};

/// The params the engine's `scaling` and `transform_patterns` read: Scale Strokes & Effects `strokes`, Scale
/// Corners `corners`, and the `patterns` value of the command's params `p`. Without it they take the
/// preference, and the journal entry records the value, so a replay always has it.
pub fn scaling_params(p: &Value, strokes: bool, corners: bool) -> Value {
    let mut q = json!({ "strokes": strokes, "corners": corners });
    if let Some(v) = p.get("patterns").filter(|v| v.is_boolean()) {
        q["patterns"] = v.clone();
    }
    with_art_strokes(p, q)
}

/// Forward the checked `symbolArtStrokes` switch from `p` when supplied. Otherwise `scaling`
/// takes the preference for a fresh command and defaults to false on replay.
pub fn with_art_strokes(p: &Value, mut q: Value) -> Value {
    if let Some(v) = p.get("symbolArtStrokes") {
        q["symbolArtStrokes"] = v.clone();
    }
    q
}

/// The sets of two or more of `items` (each in the order given) whose rects overlap or touch,
/// chains included, among items of the same key (parent). A sweep along x: only the rects still
/// open where each one starts are compared with it.
pub fn overlapping<K: PartialEq>(items: &[(K, Rect)]) -> Vec<Vec<usize>> {
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    let mut up: Vec<usize> = (0..items.len()).collect();
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|a, b| items[*a].1.x0.total_cmp(&items[*b].1.x0));
    let mut open: Vec<usize> = vec![];
    for i in order {
        let (key, r) = (&items[i].0, items[i].1);
        open.retain(|&j| items[j].1.x1 >= r.x0);
        for &j in &open {
            let (k, o) = (&items[j].0, items[j].1);
            if k == key && o.y0 <= r.y1 && r.y0 <= o.y1 {
                let (a, b) = (root(&mut up, i), root(&mut up, j));
                up[a] = b;
            }
        }
        open.push(i);
    }
    let mut sets: Vec<Vec<usize>> = vec![vec![]; items.len()];
    for i in 0..items.len() {
        let r = root(&mut up, i);
        sets[r].push(i);
    }
    sets.retain(|s| s.len() > 1);
    sets.sort_by_key(|s| s.first().copied());
    sets
}

/// The rows of `items` (each a key and an extent `(start, end)` along the axis across the rows): the sets of
/// two or more (each in the order given) among items of the same key whose extents overlap, chains included.
/// Extents that only touch stay apart. Sorted by start, then by end, each item joins its key's open row when it
/// starts before that row ends, so the rows come out in order along the axis, and an extent with no length at
/// another's start stays apart from it whatever their order. Adding 0.0 turns -0.0 into 0.0, which
/// `total_cmp` would otherwise order first.
pub fn rows_of<K: Eq + std::hash::Hash + Copy>(items: &[(K, (f64, f64))]) -> Vec<Vec<usize>> {
    let items: Vec<(K, (f64, f64))> = items.iter().map(|(k, (start, end))| (*k, (start + 0.0, end + 0.0))).collect();
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|a, b| items[*a].1.0.total_cmp(&items[*b].1.0).then(items[*a].1.1.total_cmp(&items[*b].1.1)));
    let mut rows: Vec<Vec<usize>> = vec![];
    // Each key's open row: its index in `rows` and where it ends.
    let mut open: HashMap<K, (usize, f64)> = HashMap::new();
    for i in order {
        let (key, (start, end)) = items[i];
        match open.get_mut(&key) {
            Some((row, until)) if start < *until => {
                if let Some(r) = rows.get_mut(*row) {
                    r.push(i);
                }
                *until = until.max(end);
            }
            _ => {
                open.insert(key, (rows.len(), end));
                rows.push(vec![i]);
            }
        }
    }
    rows.retain(|r| r.len() > 1);
    for r in &mut rows {
        r.sort_unstable();
    }
    rows
}

/// An object Sort Objects sorts: its layer or group, its place in it, its box as
/// `object.setBounds` measures it and its opacity (%).
pub struct Sorted {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub slot: usize,
    pub b: OrientedBox,
    pub opacity: f64,
}

/// Attribute `key` (one of the sort command's keys) of `o`, the `i`th of the objects in stacking order.
pub fn attribute(key: &str, o: &Sorted, i: usize) -> f64 {
    let r = o.b.rect;
    // The top-left corner where `object.setBounds` places it (reference point 0).
    let corner = o.b.to_doc() * Point::new(r.x0, r.y0);
    match key {
        "width" => r.width(),
        "height" => r.height(),
        "area" => r.width() * r.height(),
        "x" => corner.x,
        "y" => corner.y,
        "opacity" => o.opacity,
        _ => i as f64,
    }
}
