//! Mark Bounds of Each (`addon.arrange.markBounds`; Object › Plug-ins › Arrange Tools › Mark Bounds
//! of Each…): corner marks, or a rectangle, on the bounds of each selected object rather than
//! around the whole selection, stroked in a color of their own and stacked directly above the
//! object, as one undo step.

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind};
use vectorcraft_render::drawn_bounds_with;

use super::super::super::edit::selected_roots;
use super::super::super::object::choice;
use super::super::super::paint::new_color;
use super::super::super::{CommandSpec, bad, cmd, color_param, has_selection};
use super::{LEAST, LIMIT, MAX_OBJECTS, number_in};
use crate::{Result, Session};

/// The command.
pub const COMMAND: &str = "addon.arrange.markBounds";
/// The heaviest stroke (pt) the marks take, and the lightest.
const MAX_WEIGHT: f64 = 1000.0;
const MIN_WEIGHT: f64 = 0.01;
/// A side shorter than this (pt) is no side: its marks are drawn as lines along the other one.
const FLAT: f64 = 1e-9;

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.arrange.markBounds",
        "Mark Bounds of Each",
        ["Object", "Plug-ins", "Arrange Tools"],
        None,
        "{style?: \"corners\" (an L-shaped mark on each corner, its two legs running inward along the edges) | \
        \"rectangle\" (a rectangle on the bounds) (\"corners\"), bounds?: \"geometric\" (strokes not counted) | \
        \"visual\" (strokes, brush art and effects as drawn) (\"geometric\"), length?: pt 0.001..1000000 \
        (10; corners: each leg's length, at most half the side it runs along), weight?: pt 0.01..1000 (1), \
        color?: color (\"#ff0000\"; an RGB color takes the document's color mode)} draw marks on the bounds of each selected object \
        (the top-level ones, at most 20000) as new art: a group of four corner marks, or one rectangle, with no fill and the stroke given, \
        stacked directly above its object (above the outermost clip group, clipping sublayer or live object that holds it: \
        a blend, compound path, compound shape, Shaper group, Objects on Path group, Live Paint group, dimension, graph, flare, envelope, \
        mesh, repeat, intertwine, Image Trace group, generated art group, graph series, graph design copy or \
        clipping pieces group, so the clip does not hide them and the live object does not take them in; in isolation mode, \
        marks that would go outside the isolated art are an error). Selected parts of compound paths, envelopes, meshes, repeats, \
        Shaper groups and blends with a stored spine or Align to Path, and hidden Image Trace sources, are measured as the outermost \
        such live object, with one set of marks per object. Other blend keys and compound shape operands keep their own bounds. \
        A clip group is measured by its clipping path and other groups by their members together. Guides, objects without bounds \
        such as empty groups, and (for corners) objects whose sides are too short for any leg get no marks. The marks are selected; \
        one undo step, and none when nothing gets marks (an error) → {ids: [the new marks…], count}",
        has_selection,
        mark_bounds
    )]
}

/// The four corners of `r`, each with the directions its legs run in (inward), the corners that
/// fall on an earlier one left out.
fn corners(r: Rect) -> Vec<(Point, f64, f64)> {
    let mut out: Vec<(Point, f64, f64)> = vec![];
    for (x, y, sx, sy) in [(r.x0, r.y0, 1.0, 1.0), (r.x1, r.y0, -1.0, 1.0), (r.x1, r.y1, -1.0, -1.0), (r.x0, r.y1, 1.0, -1.0)] {
        let at = Point::new(x, y);
        if out.iter().all(|(p, _, _)| (p.x - at.x).abs() > FLAT || (p.y - at.y).abs() > FLAT) {
            out.push((at, sx, sy));
        }
    }
    out
}

/// The lengths of the across and down legs of the corner marks of `r`: `length`, at most half the
/// side each runs along.
fn legs(r: Rect, length: f64) -> (f64, f64) {
    (length.min(r.width() / 2.0), length.min(r.height() / 2.0))
}

/// The corner marks of `r` with legs `length` long, each at most half its side: one open path per
/// corner, a line where `r` has no width or no height.
fn corner_paths(r: Rect, length: f64) -> Vec<PathData> {
    let (lx, ly) = legs(r, length);
    corners(r)
        .into_iter()
        .filter_map(|(p, sx, sy)| {
            let across = Point::new(p.x + sx * lx, p.y);
            let down = Point::new(p.x, p.y + sy * ly);
            let points = match (lx > FLAT, ly > FLAT) {
                (true, true) => vec![across, p, down],
                (true, false) => vec![across, p],
                (false, true) => vec![p, down],
                (false, false) => return None,
            };
            Some(PathData::single(SubPath::polyline(&points, false)))
        })
        .collect()
}

/// Where the marks of object `id` go: directly above it, or above the outermost clip group,
/// clipping sublayer or live object (a blend, compound path, compound shape, Shaper group, Objects on Path group,
/// Live Paint group, dimension, graph, flare, envelope, mesh, repeat, intertwine, Image Trace group, generated art group,
/// graph series, graph design copy or clipping pieces group) that holds it at any
/// depth, which would otherwise clip them or take them in as one of its parts. A top-level layer
/// with a clipping mask holds its marks too, since nothing lies outside it. `held` keeps each
/// container's answer, so that siblings selected together look each container up once.
fn anchor(d: &Document, id: NodeId, held: &mut HashMap<NodeId, bool>) -> NodeId {
    let (mut at, mut outermost) = (id, id);
    while let Some(up) = d.parent_of(at) {
        let holds = *held.entry(up).or_insert_with(|| d.node(up).is_some_and(|n| n.clips() || !plain(n)) && d.parent_of(up).is_some());
        if holds {
            outermost = up;
        }
        at = up;
    }
    outermost
}

/// Whether `n` is a layer or a group with no live role, which keeps new art as an ordinary member.
fn plain(n: &Node) -> bool {
    let e = n.extras();
    matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
        && !n.is_compound_shape()
        && e.shaper.is_none()
        && e.objects_on_path.is_none()
        && e.dimension.is_none()
        && e.graph.is_none()
        && e.flare.is_none()
        && e.trace.is_none()
        && e.generated.is_none()
        && e.series_index.is_none()
        && !e.graph_design_art
        && !e.clip_pieces
        && e.live_paint_gaps.is_none()
        && !vectorcraft_tools::builder::is_live_paint(n)
}

/// The outermost live object that draws a selected part with different geometry or placement.
fn measured_object(d: &Document, id: NodeId) -> NodeId {
    let (mut at, mut measured) = (id, id);
    while let Some(up) = d.parent_of(at) {
        if let Some(n) = d.node(up) {
            let redraws = match &n.kind {
                NodeKind::Compound { .. } | NodeKind::Envelope { .. } | NodeKind::Mesh(_) | NodeKind::Repeat(_) => true,
                NodeKind::Blend { spec, .. } => {
                    (spec.spine.is_some() && !spec.no_spine) || spec.orientation == vectorcraft_doc::BlendOrientation::AlignToPath
                }
                _ => {
                    n.extras().shaper.is_some()
                        || (n.extras().trace.is_some()
                            && n.children()
                                .is_some_and(|children| children.first().is_some_and(|c| c.id == at) && n.editing_children().len() < children.len()))
                }
            };
            if redraws {
                measured = up;
            }
        }
        at = up;
    }
    measured
}

fn mark_bounds(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = COMMAND;
    let rectangle = choice(p, C, "style", &["corners", "rectangle"])? == Some("rectangle");
    let visual = choice(p, C, "bounds", &["geometric", "visual"])? == Some("visual");
    let length = number_in(p, "length", 10.0, (LEAST, LIMIT), C)?;
    let weight = number_in(p, "weight", 1.0, (MIN_WEIGHT, MAX_WEIGHT), C)?;
    let color = new_color(s, p, color_param(p, "color", C)?.unwrap_or(Color::rgb(1.0, 0.0, 0.0)));
    let roots = selected_roots(s)?;
    if roots.len() > MAX_OBJECTS {
        return Err(bad(C, "too many objects selected (at most 20000)"));
    }
    let st = s.doc()?;
    let (d, isolation) = (&st.doc, st.isolation);
    let symbols = d.symbol_boxes();
    let mut marked: Vec<(NodeId, Rect)> = Vec::with_capacity(roots.len());
    let mut held: HashMap<NodeId, bool> = HashMap::new();
    let mut measured = HashSet::new();
    let mut too_small = false;
    for id in roots {
        if d.node(id).is_none_or(|n| n.is_guide()) {
            continue;
        }
        let id = measured_object(d, id);
        if !measured.insert(id) {
            continue;
        }
        let Some(n) = d.node(id).filter(|n| !n.is_guide()) else { continue };
        let placed = matches!(n.kind, NodeKind::Blend { .. }).then(|| {
            let mut art = vectorcraft_render::effects::expand_live_deep(Some(d), n);
            art.appearance = n.appearance.clone();
            // A Pathfinder effect would combine the keys and steps in the group. Those of a blend with
            // a 3D effect combine only its faces.
            art.take_effects_as_group(n);
            art
        });
        let n = placed.as_ref().unwrap_or(n);
        let bounds = if visual { drawn_bounds_with(&symbols, n) } else { n.geometric_bounds_with(&symbols) };
        let Some(r) = bounds.filter(|r| r.width() > FLAT || r.height() > FLAT) else { continue };
        // Corner legs are at most half a side, so an object too small for any leg gets no marks.
        let (lx, ly) = legs(r, length);
        if rectangle || lx > FLAT || ly > FLAT {
            let at = anchor(d, id, &mut held);
            // Marks placed outside the isolated art could not be selected or edited there.
            if isolation.is_some_and(|iso| iso == at || !d.ancestry(at).is_some_and(|a| a.contains(&iso))) {
                return Err(bad(C, "the marks would go outside the isolated art: exit isolation mode first"));
            }
            marked.push((at, r));
        } else {
            too_small = true;
        }
    }
    if marked.is_empty() {
        if too_small {
            return Err(bad(C, "nothing to mark: the selection is too small for corner marks"));
        }
        return Err(bad(C, "nothing to mark: the selection has no bounds"));
    }
    let ap = Appearance::basic(Paint::None, Paint::solid(color), weight);
    let ids = s.edit("Mark Bounds of Each", |d, sel| {
        // Each anchor once, its objects' marks in stacking order from the back.
        let mut lists: Vec<(NodeId, Vec<Node>)> = vec![];
        let mut at: HashMap<NodeId, usize> = HashMap::new();
        let mut out = Vec::with_capacity(marked.len());
        for (anchor, r) in &marked {
            let node = if rectangle {
                let mut n = Node::path(d.alloc_id(), shapes::rectangle(*r), ap.clone());
                n.name = Some("Bounds".into());
                n
            } else {
                let children = corner_paths(*r, length).into_iter().map(|path| Arc::new(Node::path(d.alloc_id(), path, ap.clone()))).collect();
                let mut g = Node::group(d.alloc_id(), children);
                g.name = Some("Corner Marks".into());
                g
            };
            out.push(node.id);
            let k = *at.entry(*anchor).or_insert_with(|| {
                lists.push((*anchor, vec![]));
                lists.len() - 1
            });
            if let Some((_, nodes)) = lists.get_mut(k) {
                nodes.push(node);
            }
        }
        d.insert_beside(lists, false)?;
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "count": ids.len() }))
}
