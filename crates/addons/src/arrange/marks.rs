//! The corner marks and dimension lines around an object's box.

use std::collections::HashMap;

use craft_geom::{PathData, Point, Rect, SubPath};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

/// A side shorter than this (pt) is no side: its marks are drawn as lines along the other one.
pub const FLAT: f64 = 1e-9;

/// The four corners of `r`, each with the directions its legs run in (inward), the corners that
/// fall on an earlier one left out.
pub fn corners(r: Rect) -> Vec<(Point, f64, f64)> {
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
pub fn legs(r: Rect, length: f64) -> (f64, f64) {
    (length.min(r.width() / 2.0), length.min(r.height() / 2.0))
}

/// The corner marks of `r` with legs `length` long, each at most half its side: one open path per
/// corner, a line where `r` has no width or no height.
pub fn corner_paths(r: Rect, length: f64) -> Vec<PathData> {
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
pub fn anchor(d: &Document, id: NodeId, held: &mut HashMap<NodeId, bool>) -> NodeId {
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
pub fn measured_object(d: &Document, id: NodeId) -> NodeId {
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
