//! Offset Path of the area a path fills.

use craft_geom::{FillRule, PathData, SubPath};
use craft_pathops::{DEFAULT_PRECISION, Join, PathOpsError, try_area, try_normalize, try_offset_path};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, StrokeAlign};

/// [`try_offset_path`] of the area that `rule` fills on the page. That function fills the closed
/// subpaths by the non-zero rule and insets from every one of their edges. Where that isn't what
/// shows, the outline of what `rule` fills is offset instead: under the even-odd rule, a hole can
/// wind like the shape around it, and an inset must not cut along edges inside the fill, where
/// subpaths overlap or a path crosses itself. Open subpaths are outlined as [`try_offset_path`]
/// outlines them, and a path whose outline is too complex to make or offset is offset as it is.
pub fn offset_filled(path: &PathData, rule: FillRule, delta: f64, join: Join, miter_limit: f64) -> Result<PathData, PathOpsError> {
    // First, so that a path too complex to offset isn't swept for its outline.
    let offset = try_offset_path(path, delta, join, miter_limit)?;
    let Some(outline) = fill_outline(path, rule, delta < 0.0) else { return Ok(offset) };
    Ok(try_offset_path(&outline, delta, join, miter_limit).unwrap_or(offset))
}

/// The outline of what `rule` fills in `path`, with the open subpaths, when the non-zero rule fills
/// another area or, for an `inset`, some of the path's edges don't show. `None` when neither is so,
/// or when it can't be told.
pub(crate) fn fill_outline(path: &PathData, rule: FillRule, inset: bool) -> Option<PathData> {
    // Growing covers the edges inside the fill.
    if rule == FillRule::NonZero && !inset {
        return None;
    }
    let (closed, open): (Vec<SubPath>, Vec<SubPath>) = path.subpaths.iter().cloned().partition(|sp| sp.closed || ends_meet(sp));
    let closed = PathData::new(closed);
    if closed.is_empty() {
        return None;
    }
    let same_area = rule == FillRule::NonZero || {
        let filled = try_area(&closed, rule).ok()?;
        // At most the area of the smallest hole that path operations keep, however large the path is.
        let rounding = (1e-9 * filled).min(DEFAULT_PRECISION * DEFAULT_PRECISION);
        (try_area(&closed, FillRule::NonZero).ok()? - filled).abs() <= rounding
    };
    if same_area && !inset {
        return None;
    }
    let mut outline = try_normalize(&closed, rule).ok()?;
    if outline.is_empty() {
        return None;
    }
    // Edges that don't show are not in the outline: it has fewer subpaths or is shorter. It is
    // refitted, so its length can differ a little from that of the same edges in the path.
    let all_show = outline.subpaths.len() >= closed.subpaths.len() && closed.length() <= outline.length() * (1.0 + 1e-3);
    if same_area && all_show {
        return None;
    }
    if !inset {
        // The outline leaves out a closed line and other subpaths with next to no area, which grow into
        // a band all the same.
        outline.subpaths.extend(closed.subpaths.into_iter().filter(has_no_area));
    }
    outline.subpaths.extend(open);
    Some(outline)
}

/// `path`, filled by `rule`, and the rule to use for it once a Transform effect copies it and an
/// Offset Path comes later. Copies that overlap cover one area together, and would leave holes there by
/// the even-odd rule, so the path becomes one that the non-zero rule fills alike.
pub(crate) fn area_to_copy(path: PathData, rule: FillRule) -> (PathData, FillRule) {
    (fill_outline(&path, rule, false).unwrap_or(path), FillRule::NonZero)
}

/// The rule that Offset Path fills the path of an object by once a Transform effect of the object made
/// copies in it: [`area_to_copy`]'s, when `effects` make any.
pub(crate) fn rule_after(effects: &[Effect], rule: FillRule) -> FillRule {
    if rule == FillRule::EvenOdd && crate::geometry_makes_copies(effects) { FillRule::NonZero } else { rule }
}

/// The fill rule for the path of an object with appearance `a` and its geometry effects applied. It
/// becomes [`rule_after`] when that changes nothing in how the path paints: strokes along its center
/// don't look at the rule.
pub(crate) fn applied_rule(a: &Appearance, rule: FillRule) -> FillRule {
    let centered = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.align == StrokeAlign::Center);
    if a.items.iter().filter(|i| crate::paints(i)).all(centered) { rule_after(&a.effects, rule) } else { rule }
}

/// Whether [`try_normalize`] leaves out the closed subpath `sp` because it is a line or too thin.
fn has_no_area(sp: &SubPath) -> bool {
    let path = PathData::single(sp.clone());
    // A subpath that crosses itself can have parts that wind both ways.
    sp.area().abs() <= DEFAULT_PRECISION * path.length() && try_normalize(&path, FillRule::NonZero).is_ok_and(|outline| outline.is_empty())
}

/// Whether [`try_offset_path`] takes the open subpath `sp` for a closed one.
fn ends_meet(sp: &SubPath) -> bool {
    sp.anchors.len() > 2 && sp.anchors.first().zip(sp.anchors.last()).is_some_and(|(a, b)| a.p.distance(b.p) < 1e-6)
}
