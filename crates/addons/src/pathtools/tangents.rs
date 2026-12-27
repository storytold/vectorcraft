//! Common Tangents: the outline of an object it starts from.

use craft_geom::kurbo::Affine;
use craft_pathops::addons::pathtools as pt;
use vectorcraft_doc::{Document, LiveShape, NodeId, NodeKind};
use vectorcraft_engine_base::params::bad;
use vectorcraft_engine_base::{EngineError, Result};

/// The command's id.
pub const COMMON_TANGENTS: &str = "addon.pathtools.commonTangents";

/// The outline of path `id` as the geometry takes it: a point for a path of one anchor, an exact
/// ellipse for a whole live ellipse of 4 anchors, else the path's one closed convex subpath.
pub fn outline_of(d: &Document, id: NodeId) -> Result<pt::Outline> {
    const C: &str = COMMON_TANGENTS;
    let n = d.node(id).ok_or(EngineError::NoNode(id))?;
    let NodeKind::Path { path, live, .. } = &n.kind else { return Err(bad(C, "select two closed paths")) };
    let [sp] = path.subpaths.as_slice() else { return Err(bad(C, "select two closed paths")) };
    if sp.anchors.len() == 1
        && let Some(only) = sp.anchors.first()
    {
        return pt::Outline::point(only.p).map_err(refusal);
    }
    // Other anchor counts are drawn as curves fitted to the ellipse's bounds, which stray from the
    // exact ellipse, so those are measured as drawn.
    if let Some(LiveShape::Ellipse { w, h, pie, xf, anchors: 4 }) = live.as_deref() {
        let span = (pie.1 - pie.0).rem_euclid(360.0);
        if span < 1e-9 || 360.0 - span < 1e-9 {
            let unit = *xf * Affine::new([w / 2.0, 0.0, 0.0, h / 2.0, w / 2.0, h / 2.0]);
            return pt::Outline::ellipse(unit).map_err(refusal);
        }
    }
    pt::Outline::convex(sp).map_err(refusal)
}

fn refusal(e: pt::OutlineError) -> EngineError {
    bad(
        COMMON_TANGENTS,
        match e {
            pt::OutlineError::Open => "a selected path is open",
            pt::OutlineError::NotConvex => "a selected path is not convex",
            pt::OutlineError::Empty => "a selected path has no area",
            pt::OutlineError::TooComplex => "a selected path has more than 10000 segments",
        },
    )
}
