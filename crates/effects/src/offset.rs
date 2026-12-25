//! Offset Path of the area a path fills.

use craft_geom::{FillRule, PathData, SubPath};
use craft_pathops::{DEFAULT_PRECISION, Join, PathOpsError, try_area, try_normalize, try_offset_path};

/// [`try_offset_path`] of the area that `rule` fills on the page. That function fills the closed
/// subpaths by the non-zero rule and insets from every one of their edges. Where that isn't what
/// shows, the outline of what `rule` fills is offset instead: under the even-odd rule, a hole can
/// wind like the shape around it, and an inset must not cut along edges inside the fill, where
/// subpaths overlap or a path crosses itself. Open subpaths are outlined as [`try_offset_path`]
/// outlines them.
pub fn offset_filled(path: &PathData, rule: FillRule, delta: f64, join: Join, miter_limit: f64) -> Result<PathData, PathOpsError> {
    // First, so that a path too complex to offset isn't swept for its outline.
    let offset = try_offset_path(path, delta, join, miter_limit)?;
    match fill_outline(path, rule, delta < 0.0)? {
        Some(outline) => try_offset_path(&outline, delta, join, miter_limit),
        None => Ok(offset),
    }
}

/// The outline of what `rule` fills in `path`, with the open subpaths, when the non-zero rule fills
/// another area or, for an `inset`, some of the path's edges don't show. `None` when neither is so.
fn fill_outline(path: &PathData, rule: FillRule, inset: bool) -> Result<Option<PathData>, PathOpsError> {
    // Growing covers the edges inside the fill.
    if rule == FillRule::NonZero && !inset {
        return Ok(None);
    }
    let (closed, open): (Vec<SubPath>, Vec<SubPath>) = path.subpaths.iter().cloned().partition(|sp| sp.closed || ends_meet(sp));
    let closed = PathData::new(closed);
    if closed.is_empty() {
        return Ok(None);
    }
    let same_area = rule == FillRule::NonZero || {
        let filled = try_area(&closed, rule)?;
        // At most the area of the smallest hole that path operations keep, however large the path is.
        let rounding = (1e-9 * filled).min(DEFAULT_PRECISION * DEFAULT_PRECISION);
        (try_area(&closed, FillRule::NonZero)? - filled).abs() <= rounding
    };
    if same_area && !inset {
        return Ok(None);
    }
    let mut outline = try_normalize(&closed, rule)?;
    // Edges that don't show are not in the outline: it has fewer subpaths or is shorter. It is
    // refitted, so its length can differ a little from that of the same edges in the path.
    let all_show = outline.subpaths.len() >= closed.subpaths.len() && closed.length() <= outline.length() * (1.0 + 1e-3);
    if same_area && all_show {
        return Ok(None);
    }
    outline.subpaths.extend(open);
    Ok(Some(outline))
}

/// Whether [`try_offset_path`] takes the open subpath `sp` for a closed one.
fn ends_meet(sp: &SubPath) -> bool {
    sp.anchors.len() > 2 && sp.anchors.first().zip(sp.anchors.last()).is_some_and(|(a, b)| a.p.distance(b.p) < 1e-6)
}
