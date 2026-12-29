//! Coordinates used by a path's outline and its straight fill closure.

use craft_geom::{Affine, PathData, Point, Rect, SubPath};

/// Anchor positions and the handles used by drawn segments.
pub fn control_points(sub: &SubPath) -> impl Iterator<Item = Point> + '_ {
    sub.anchors.iter().enumerate().flat_map(move |(i, a)| {
        let incoming = (sub.closed || i > 0).then_some(a.h_in);
        let outgoing = (sub.closed || i + 1 < sub.anchors.len()).then_some(a.h_out);
        [Some(a.p), incoming, outgoing].into_iter().flatten()
    })
}

/// Control bounds after transforming the coordinates used by the outline.
pub fn subpath_control_bounds(sub: &SubPath, axes: Affine) -> Option<Rect> {
    if sub.closed && axes == Affine::IDENTITY {
        return sub.anchors.control_bounds();
    }
    let mut points = control_points(sub).map(|p| if axes == Affine::IDENTITY { p } else { axes * p });
    let first = points.next()?;
    Some(points.fold(Rect::from_points(first, first), |bounds, p| bounds.union_pt(p)))
}

/// Control bounds of all the outlines in a path.
pub fn control_bounds(path: &PathData) -> Option<Rect> {
    path.subpaths.iter().filter_map(|sub| subpath_control_bounds(sub, Affine::IDENTITY)).reduce(|a, b| a.union(b))
}
