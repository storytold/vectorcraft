//! Smooth Bridge: the selected ends it joins.

use craft_pathops::addons::pathtools as pt;
use vectorcraft_doc::{Document, LiveShape, NodeId, NodeKind};
use vectorcraft_engine_base::params::bad;
use vectorcraft_engine_base::{EngineError, Result};

/// The command, and its undo step's name.
pub const C: &str = "addon.pathtools.bridge";
/// The arcs' radius as a percentage of the smaller circle's radius: the range.
pub const RADII: (f64, f64) = (1.0, 1000.0);
/// The gap (pt) added to the smaller circle's radius to give the arcs' radius: the range.
pub const GAPS: (f64, f64) = (0.0, 1000.0);

/// Why object `id`, which is not a circle the command bridges, is refused; `editable` says whether it can be
/// edited (not hidden or locked).
pub fn not_a_circle(d: &Document, id: NodeId, editable: bool) -> &'static str {
    // A pie spanning the whole turn, or none of it, is the whole ellipse.
    let whole = |(start, end): (f64, f64)| {
        let span = (end - start).rem_euclid(360.0);
        span < 1e-9 || 360.0 - span < 1e-9
    };
    match d.node(id).map(|n| &n.kind) {
        _ if !editable => "a selected object is hidden or locked",
        // A transform that stretches an ellipse leaves its stored width and height as they were, so one stored with
        // equal width and height gets the general message.
        Some(NodeKind::Path { live: Some(live), guide: false, clipping: false, .. }) if matches!(**live, LiveShape::Ellipse { w, h, pie, .. } if whole(pie) && w != h) => {
            "an ellipse whose width and height differ is not a circle: draw it with Shift held, or give it equal width and height"
        }
        Some(NodeKind::Compound { .. }) => "a compound path is not a circle: release it first",
        _ => "a selected object is not a circle",
    }
}

/// Remove each of `parents` that is left with nothing in it, and then each group above it left with
/// nothing in it in turn. Layers stay.
pub fn remove_emptied(d: &mut Document, parents: Vec<NodeId>) -> Result<()> {
    for parent in parents {
        let mut at = Some(parent);
        while let Some(id) = at {
            match d.node(id) {
                Some(n) if !n.is_layer() && n.children().is_some_and(|c| c.is_empty()) => {
                    at = d.parent_of(id);
                    d.remove(id)?;
                }
                _ => break,
            }
        }
    }
    Ok(())
}

/// The error for circles that arcs of `arc` can't bridge. A larger radius or gap bridges circles a
/// smaller one cannot, so it suggests one only when `bridges` says the largest allowed would.
pub fn refusal(e: pt::BridgeError, arc: pt::ArcRadius, bridges: impl FnOnce(pt::ArcRadius) -> bool) -> EngineError {
    let largest = match arc {
        pt::ArcRadius::Share(_) => pt::ArcRadius::Share(RADII.1 / 100.0),
        pt::ArcRadius::Gap(_) => pt::ArcRadius::Gap(GAPS.1),
    };
    let would = e == pt::BridgeError::TooFar && bridges(largest);
    match (e, arc, would) {
        (pt::BridgeError::Inside, ..) => bad(C, "one circle is inside the other"),
        (pt::BridgeError::TooFar, pt::ArcRadius::Share(_), true) => bad(C, "the circles are too far apart for this radius: raise the radius"),
        (pt::BridgeError::TooFar, pt::ArcRadius::Share(_), false) => bad(C, "the circles are too far apart for this radius"),
        (pt::BridgeError::TooFar, pt::ArcRadius::Gap(_), true) => bad(C, "the circles are too far apart for this gap: raise the gap"),
        (pt::BridgeError::TooFar, pt::ArcRadius::Gap(_), false) => bad(C, "the circles are too far apart for this gap"),
        (pt::BridgeError::Bad, ..) => bad(C, "select two or more circles to bridge"),
    }
}
