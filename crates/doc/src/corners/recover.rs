//! Recover expanded round corners whose straight sides and circular controls reproduce exactly.

use craft_geom::corners::{cut_corners, path_corners};
use craft_geom::kurbo::CubicBez;
use craft_geom::{Anchor, AnchorKind, PathData, Point, SubPath};

#[derive(Clone, Copy)]
struct Round {
    corner: Point,
    radius: f64,
}

/// Recover only single-cubic circular cuts bracketed by straight tangent segments. A subpath is
/// kept only when cutting the recovered corners reproduces every segment in its original order.
pub(super) fn recover_rounds(path: &PathData) -> Option<(PathData, Vec<f64>)> {
    let mut subpaths = Vec::with_capacity(path.subpaths.len());
    let mut radii = Vec::new();
    let mut recovered = false;
    for subpath in &path.subpaths {
        if let Some((base, cuts)) = recover_subpath(subpath) {
            radii.extend(cuts);
            subpaths.push(base);
            recovered = true;
        } else {
            radii.resize(radii.len() + subpath.anchors.len(), 0.0);
            subpaths.push(subpath.clone());
        }
    }
    recovered.then(|| (PathData::new(subpaths), radii))
}

fn recover_subpath(subpath: &SubPath) -> Option<(SubPath, Vec<f64>)> {
    let n = subpath.anchors.len();
    if n < 4 {
        return None;
    }
    let cuts: Vec<_> = (0..n).map(|segment| recover_segment(subpath, segment)).collect();
    if !cuts.iter().any(Option::is_some) {
        return None;
    }
    let closing = subpath.closed && cuts[n - 1].is_some();
    // A recovered closing cut must be the first corner. cut_corners starts the resulting
    // contour at that cut's end, which is the original subpath's first anchor.
    let order = if closing { n - 1 } else { 0 };
    let mut anchors = Vec::with_capacity(n);
    let mut radii = Vec::with_capacity(n);
    let mut skip = false;
    for index in (0..n).map(|i| (i + order) % n) {
        if skip {
            skip = false;
            continue;
        }
        let (anchor, radius) = if let Some(round) = cuts[index] {
            skip = true;
            (Anchor::corner(round.corner), round.radius)
        } else {
            (subpath.anchors[index], 0.0)
        };
        anchors.push(anchor);
        radii.push(radius);
    }
    let base = SubPath::new(anchors, subpath.closed);
    let (recut, _) = cut_corners(&PathData::single(base.clone()), &radii, &[]);
    let rebuilt = recut.subpaths.first()?;
    let segments = subpath.segment_count();
    if rebuilt.segment_count() != segments {
        return None;
    }
    // Keep the drawn indices so existing anchor and segment selections still name the
    // same ends after the recovered outline becomes live.
    let matches = (0..segments).all(|i| same_curve(subpath.segment(i), rebuilt.segment(i)));
    matches.then_some((base, radii))
}

fn recover_segment(subpath: &SubPath, i: usize) -> Option<Round> {
    let segments = subpath.segment_count();
    if i >= segments || (!subpath.closed && (i == 0 || i + 1 == segments)) || subpath.segment_is_line(i) {
        return None;
    }
    let (before, after) = ((i + segments - 1) % segments, (i + 1) % segments);
    if !subpath.segment_is_line(before) || !subpath.segment_is_line(after) {
        return None;
    }
    let next = (i + 1) % subpath.anchors.len();
    if subpath.anchors[i].kind != AnchorKind::Corner || subpath.anchors[next].kind != AnchorKind::Corner {
        return None;
    }
    let arc = subpath.segment(i);
    let start = subpath.segment(before).p0;
    let end = subpath.segment(after).p3;
    let incoming = arc.p0 - start;
    let outgoing = end - arc.p3;
    let u = incoming / incoming.hypot();
    let v = outgoing / outgoing.hypot();
    let cross = u.cross(v);
    if !cross.is_finite() || cross.abs() < 1e-6 || (arc.p1 - arc.p0).dot(u) <= 0.0 || (arc.p3 - arc.p2).dot(v) <= 0.0 {
        return None;
    }

    // The two tangent rays meet at the uncut corner. A circular cut meets both sides
    // at the same distance from it.
    let between = arc.p3 - arc.p0;
    let setback_in = between.cross(v) / cross;
    let setback_out = u.cross(between) / cross;
    let tolerance = curve_tolerance(arc);
    if !(setback_in > tolerance
        && setback_out > tolerance
        && (setback_in - setback_out).abs() <= tolerance
        && incoming.hypot() > tolerance
        && outgoing.hypot() > tolerance)
    {
        return None;
    }
    let corner = arc.p0 + u * setback_in;
    let trial = PathData::single(SubPath::polyline(&[start, corner, end], false));
    let radius = path_corners(&trial).first()?.radius_at_setback((setback_in + setback_out) * 0.5);
    if !radius.is_finite() || radius <= tolerance {
        return None;
    }
    // The same cutter used for live edits validates both circular handle lengths and direction.
    // This rejects arbitrary cubic curves that merely meet the neighbouring lines tangentially.
    let (recut, _) = cut_corners(&trial, &[0.0, radius, 0.0], &[]);
    let trial = recut.subpaths.first()?;
    (trial.segment_count() == 3 && same_curve(arc, trial.segment(1))).then_some(Round { corner, radius })
}

fn curve_tolerance(curve: CubicBez) -> f64 {
    let points = [curve.p0, curve.p1, curve.p2, curve.p3];
    let size = points.iter().map(|p| curve.p0.distance(*p)).fold(0.0, f64::max);
    let magnitude = points.iter().map(|p| p.x.abs().max(p.y.abs())).fold(0.0, f64::max);
    size * 1e-9 + magnitude * f64::EPSILON * 64.0
}

fn same_curve(original: CubicBez, recut: CubicBez) -> bool {
    if original == recut {
        return true;
    }
    let tolerance = curve_tolerance(original);
    // Refuse ambiguous matches for cuts too small to distinguish at these coordinates.
    if !(tolerance.is_finite() && tolerance <= original.p0.distance(original.p3) * 1e-5) {
        return false;
    }
    [original.p0, original.p1, original.p2, original.p3]
        .into_iter()
        .zip([recut.p0, recut.p1, recut.p2, recut.p3])
        .all(|(a, b)| a.distance(b) <= tolerance)
}
