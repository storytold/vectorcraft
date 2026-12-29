//! Coordinates used by a path's outline and its straight fill closure.

use craft_geom::{Affine, PathData, Point, Rect, SubPath};

/// Anchor positions and the handles used by drawn segments. A subpath of one anchor has none.
pub fn control_points(sub: &SubPath) -> impl Iterator<Item = Point> + '_ {
    let round = sub.closed && sub.anchors.len() > 1;
    sub.anchors.iter().enumerate().flat_map(move |(i, a)| {
        let incoming = (round || i > 0).then_some(a.h_in);
        let outgoing = (round || i + 1 < sub.anchors.len()).then_some(a.h_out);
        [Some(a.p), incoming, outgoing].into_iter().flatten()
    })
}

/// Control bounds after transforming the coordinates used by the outline.
pub fn subpath_control_bounds(sub: &SubPath, axes: Affine) -> Option<Rect> {
    if sub.closed && sub.anchors.len() > 1 && axes == Affine::IDENTITY {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed subpath of one anchor draws no segment, so its handles do not widen the bounds of a path.
    #[test]
    fn a_closed_subpath_of_one_anchor_counts_as_its_point() {
        let mut lone = SubPath::polyline(&[Point::new(5.0, 5.0)], true);
        lone.anchors[0].h_in = Point::new(-100.0, 5.0);
        lone.anchors[0].h_out = Point::new(f64::INFINITY, 5.0);
        assert_eq!(control_points(&lone).collect::<Vec<_>>(), [Point::new(5.0, 5.0)]);
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut both = square.clone();
        both.subpaths.push(lone);
        assert_eq!(control_bounds(&both), control_bounds(&square));
    }
}
