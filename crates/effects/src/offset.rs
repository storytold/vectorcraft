//! Offset Path of the area a path fills.

use craft_geom::{Affine, FillRule, PathData, SubPath};
use craft_pathops::{DEFAULT_PRECISION, Join, PathOpsError, try_area, try_normalize, try_offset_path};
use vectorcraft_doc::Effect;

pub(crate) mod kept;

use kept::Made;
pub(crate) use kept::Values;

/// [`try_offset_path`] of the area that `rule` fills on the page. That function fills the closed
/// subpaths by the non-zero rule and insets from every one of their edges. Where that isn't what
/// shows, the outline of what `rule` fills is offset instead: under the even-odd rule, a hole can
/// wind like the shape around it, and an inset must not cut along edges inside the fill, where
/// subpaths overlap or a path crosses itself. Open subpaths are outlined as [`try_offset_path`]
/// outlines them, and a path whose outline is too complex to make or offset is offset as it is.
/// If offsetting the fill outline fails, this reports an incomplete effect when the evaluation
/// requires whole effects.
pub fn offset_filled(path: &PathData, rule: FillRule, delta: f64, join: Join, miter_limit: f64) -> Result<PathData, PathOpsError> {
    noting_incomplete(make(path, Values { rule, delta, join, miter_limit }))
}

/// [`offset_filled`] for the live effect, which gets the latest results again without making them again.
pub(crate) fn offset_filled_kept(path: &PathData, values: Values) -> Result<PathData, PathOpsError> {
    noting_incomplete(kept::kept_or(path, values, || make(path, values)))
}

/// The path of `made`, reported as an incomplete effect when it isn't the offset of all that the path
/// fills.
fn noting_incomplete(made: Made) -> Result<PathData, PathOpsError> {
    let (offset, whole) = made?;
    if !whole {
        crate::note_incomplete_effect();
    }
    Ok(offset)
}

/// The offset for [`offset_filled`] and a flag. The flag is false when the outline of what the rule
/// fills was found but could not be offset, so the path was offset as it is.
fn make(path: &PathData, Values { rule, delta, join, miter_limit }: Values) -> Made {
    // First, so that a path too complex to offset isn't swept for its outline.
    let offset = try_offset_path(path, delta, join, miter_limit)?;
    let Some(outline) = fill_outline(path, rule, delta < 0.0) else { return Ok((offset, true)) };
    Ok(try_offset_path(&outline, delta, join, miter_limit).map_or((offset, false), |filled| (filled, true)))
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
        (try_area(&closed, FillRule::NonZero).ok()? - filled).abs() <= rounding(filled)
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

/// Is an Offset Path effect in `later`, the effects after one in its list? One of 0 leaves the path as it
/// is.
pub(crate) fn offsets<'a>(later: impl IntoIterator<Item = &'a Effect>) -> bool {
    let moves = |e: &Effect| crate::util::num(&crate::merged_params(&e.id, &e.params), "offset", 10.0).abs() >= 1e-9;
    later.into_iter().any(|e| e.visible && e.id == "path.offsetPath" && moves(e))
}

/// `path`, filled by `rule`, as a Transform effect copies it when an Offset Path comes later: the outline
/// of what it fills, which [`united`] can put together with its copies. All it fills winds one way, so
/// that a part doesn't cancel the copy of another part. Without the subpaths that have no anchors, which
/// the copies leave out, so that each copy has as many subpaths as the path.
pub(crate) fn to_copy(path: PathData, rule: FillRule) -> PathData {
    let mut outline = fill_outline(&path, rule, false).or_else(|| wound_alike(&path, rule)).unwrap_or(path);
    crate::distort::drop_empty_subpaths(&mut outline);
    outline
}

/// The outline of what the even-odd rule fills in `path`, with its lines and open subpaths, when parts of
/// it wind opposite ways. `None` when none do, or when it can't be told.
fn wound_alike(path: &PathData, rule: FillRule) -> Option<PathData> {
    if rule == FillRule::NonZero {
        return None;
    }
    let (closed, open): (Vec<SubPath>, Vec<SubPath>) = path.subpaths.iter().cloned().partition(|sp| sp.closed || ends_meet(sp));
    // Parts that wind opposite ways take from each other here, as a hole does from the shape around it.
    let areas: Vec<f64> = closed.iter().map(SubPath::area).collect();
    let mixed = areas.iter().any(|a| *a > 0.0) && areas.iter().any(|a| *a < 0.0);
    let closed = PathData::new(closed);
    let filled = try_area(&closed, rule).ok()?;
    // Two measurements of a curve can differ by more than the first. A path with a hole then only gets
    // an outline that it didn't need.
    let least = if mixed { rounding(filled) } else { 1e-6 * filled };
    if filled - areas.iter().sum::<f64>().abs() <= least {
        return None;
    }
    let mut outline = try_normalize(&closed, rule).ok().filter(|outline| !outline.is_empty())?;
    outline.subpaths.extend(closed.subpaths.into_iter().filter(has_no_area));
    outline.subpaths.extend(open);
    Some(outline)
}

/// `copies`, which a Transform effect made of a path from [`to_copy`] filled by `rule`, for an Offset
/// Path that comes later. They follow each other in it, the path of `each` subpaths first, and each is
/// the one before it mapped by `m`. Copies that overlap cover one area together, and Offset Path offsets that
/// area: by the even-odd rule they would cut holes in one another, so they become the outline of all of
/// them.
pub(crate) fn united(copies: PathData, rule: FillRule, (m, each): (Affine, usize)) -> PathData {
    if rule == FillRule::NonZero {
        return copies;
    }
    if m.determinant() >= 0.0 {
        return covered(&copies).unwrap_or(copies);
    }
    // Every other copy is mirrored and winds the other way, so the non-zero rule would cancel it where it
    // overlaps the one before it.
    let mut alike = copies.clone();
    for copy in alike.subpaths.chunks_mut(each.max(1)).skip(1).step_by(2) {
        copy.iter_mut().for_each(SubPath::reverse);
    }
    covered(&alike).unwrap_or(copies)
}

/// The outline of what the closed subpaths of `path` cover together, with its open subpaths, when the
/// even-odd rule leaves holes in it. `None` when it doesn't, or when it can't be told.
fn covered(path: &PathData) -> Option<PathData> {
    let (closed, open): (Vec<SubPath>, Vec<SubPath>) = path.subpaths.iter().cloned().partition(|sp| sp.closed || ends_meet(sp));
    let closed = PathData::new(closed);
    let area = try_area(&closed, FillRule::NonZero).ok()?;
    if area - try_area(&closed, FillRule::EvenOdd).ok()? <= rounding(area) {
        return None;
    }
    let mut outline = try_normalize(&closed, FillRule::NonZero).ok()?;
    outline.subpaths.extend(closed.subpaths.into_iter().filter(has_no_area));
    outline.subpaths.extend(open);
    Some(outline)
}

/// The most that two measurements of an area of `filled` may differ by: at most the area of the smallest
/// hole that path operations keep, however large the path is.
fn rounding(filled: f64) -> f64 {
    (1e-9 * filled).min(DEFAULT_PRECISION * DEFAULT_PRECISION)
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
