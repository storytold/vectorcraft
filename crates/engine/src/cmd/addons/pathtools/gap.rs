//! Measure Closest Distance: the shortest gap between the outlines of two paths or compound paths,
//! shown as the Measure & Inspect tool's measurement from the upper one to the other. The gap is
//! the pathops crate's ([`closest_points`](craft_pathops::addons::pathtools::closest_points)).

use craft_geom::{PathData, SubPath};
use craft_pathops::addons::pathtools::{self as pt, GapError};
use serde_json::{Value, json};
use vectorcraft_doc::hit::drawn_object;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_tools::addons::measure_inspect;
use vectorcraft_tools::xform::measure;

use super::super::super::edit::selected_roots_to_transform;
use super::super::super::{CommandSpec, bad, checked_ids_or_selection, checked_ids_param, cmd};
use super::bounding::whole_objects;
use crate::{EngineError, Result, Session};

/// The command.
const COMMAND: &str = "addon.pathtools.closestDistance";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.closestDistance",
        "Measure Closest Distance",
        ["Object", "Plug-ins", "Path Precision Tools"],
        None,
        "{ids?: [id, id] (default: the selection)} measure the shortest gap between the outlines of two paths or compound paths (every subpath counts; a path of one anchor is its point; strokes and effects are left out; outlines that cross, touch or come within 0.000001 pt of each other are 0 apart; a path inside the other is measured to its outline), choose the Measure & Inspect tool and show the gap as its measurement; the paths do not change and there is no undo step. It is an error when there are not exactly two paths or compound paths, when one has no anchors, or when they have more than 10,000 segments together. If the search takes more than 1,000,000 steps or cannot split a curve further, it reports \"the paths are too intricate to measure\". If a coordinate or distance is not finite, it reports \"a selected path reaches too far to measure\". → {from: [x, y] (on the path higher in the stacking order), to: [x, y], distance: pt, angle: degrees counter-clockwise, dx, dy, ids: [upper, lower]}",
        whole_objects,
        closest_distance
    )]
}

/// The subpaths of path or compound path `n`, a compound path's members' together; `None` for
/// anything else.
fn subpaths(n: &Node) -> Option<Vec<&SubPath>> {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => Some(path.subpaths.iter().collect()),
        NodeKind::Compound { children, .. } => Some(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter()).collect()),
        _ => None,
    }
}

/// How many segments the outline of `id` has, a subpath of one anchor counting as one; `None` for
/// anything but a path or compound path.
fn segments(d: &Document, id: NodeId) -> Option<usize> {
    let count = |sp: &&SubPath| if sp.anchors.is_empty() { 0 } else { sp.segment_count().max(1) };
    Some(subpaths(d.node(id)?)?.iter().map(count).sum())
}

/// The outline of path or compound path `id` where the canvas draws it (a blend can turn its
/// keys); `None` for anything else.
fn outline(d: &Document, id: NodeId) -> Option<PathData> {
    let n = drawn_object(d, id)?;
    Some(PathData::new(subpaths(&n)?.into_iter().cloned().collect()))
}

/// What the command reports for a gap that can't be measured.
fn gap_error(e: GapError) -> EngineError {
    match e {
        GapError::Empty => bad(COMMAND, "a selected path has no anchors"),
        GapError::TooComplex => bad(COMMAND, format!("the paths have more than {} segments together", pt::MAX_GAP_SEGMENTS)),
        GapError::NotFinite => bad(COMMAND, "a selected path reaches too far to measure"),
        GapError::Unresolved => bad(COMMAND, "the paths are too intricate to measure"),
    }
}

fn closest_distance(s: &mut Session, p: &Value) -> Result<Value> {
    let two_paths = || bad(COMMAND, "select two paths or compound paths");
    let roots = if p.get("ids").is_some() {
        // The ids are counted before those inside another given one are dropped.
        if checked_ids_param(s, p, "ids", COMMAND)?.len() != 2 {
            return Err(two_paths());
        }
        checked_ids_or_selection(s, p, COMMAND)?
    } else {
        let st = s.doc()?;
        if st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(Node::is_layer)) {
            return Err(two_paths());
        }
        // A path of a compound path selected on its own is measured as that path.
        selected_roots_to_transform(s)?
    };
    let d = &s.doc()?.doc;
    let mut ordered = d.paint_order(roots);
    // An id listed twice counts once.
    ordered.dedup();
    let &[lower, upper] = ordered.as_slice() else { return Err(two_paths()) };
    // The segments are counted before the outlines are copied.
    let count = segments(d, upper).zip(segments(d, lower)).map(|(a, b)| a + b).ok_or_else(two_paths)?;
    if count > pt::MAX_GAP_SEGMENTS {
        return Err(gap_error(GapError::TooComplex));
    }
    let (from, to) = outline(d, upper).zip(outline(d, lower)).ok_or_else(two_paths)?;
    let gap = pt::closest_points(&from, &to).map_err(gap_error)?;
    let view = s.last_view;
    s.select_tool(measure_inspect::ID, view)?;
    s.set_tool_option("line", &json!([gap.from.x, gap.from.y, gap.to.x, gap.to.y]));
    let (distance, angle, dx, dy) = measure(gap.from, gap.to);
    Ok(json!({
        "from": [gap.from.x, gap.from.y],
        "to": [gap.to.x, gap.to.y],
        "distance": distance,
        "angle": angle,
        "dx": dx,
        "dy": dy,
        "ids": [upper.0, lower.0],
    }))
}
