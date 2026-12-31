//! What the fill of an open path covers when a Pathfinder operation takes the path. The Pathfinder panel's
//! Divide and the live effect both close the open paths that have an area, and cut along the others.

use craft_geom::{FillRule, PathData, SubPath};
use craft_pathops as po;

/// Whether `sp` fills no area under `rule` once closed. One that is too complex to measure counts as
/// one with an area ([`fills_nothing`]).
pub fn subpath_without_area(sp: &SubPath, rule: FillRule) -> bool {
    // A point or a straight two-anchor line needs no area measurement.
    if sp.anchors.len() < 2 || (sp.anchors.len() == 2 && sp.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p)) {
        return true;
    }
    // The signed-area test alone only holds for nonzero: evenodd can fill nothing where the
    // signed area is not zero (a contour traced twice).
    !(rule == FillRule::NonZero && po::encloses_area(sp)) && fills_nothing(&PathData::single(sp.clone()), rule)
}

/// Whether `path` fills no area with its open subpaths closed, as the Shape Modes fill it. A path with
/// invalid coordinates fills nothing. One that cannot be measured for another reason, such as one that
/// crosses itself too often, does not count as one that fills nothing.
pub fn fills_nothing(path: &PathData, rule: FillRule) -> bool {
    po::try_area(path, rule).map_or_else(|e| e == po::PathOpsError::NonFinite, |area| area <= 0.0)
}

/// Closes `sp` when it is open, as a fill does: with a straight line when its ends are apart, or by
/// joining the two end anchors into one when they meet.
pub(crate) fn close_outline(sp: &mut SubPath) {
    let (Some(&first), Some(&last)) = (sp.anchors.first(), sp.anchors.last()) else { return };
    if sp.closed || sp.anchors.len() < 2 {
        return;
    }
    sp.closed = true;
    let joined = first.p.distance(last.p) <= 1e-6 && sp.anchors.len() > 2;
    if joined {
        sp.anchors.pop();
    } else if let Some(end) = sp.anchors.last_mut() {
        // A handle that points past an end would bend the closing line.
        end.h_out = last.p;
    }
    if let Some(start) = sp.anchors.first_mut() {
        start.h_in = if joined { last.h_in } else { first.p };
    }
}

/// Closes the open subpaths of `path`, a filled operand of Divide, as the fill does, without the handles
/// that point past their ends: those that fill an area under `rule`, such as one that crosses itself and
/// whose signed area is zero, and those that are too complex to measure. One that fills nothing, such as a
/// line or an evenodd contour traced twice, stays an open cutter. If every subpath is open and their
/// measured fill area is zero, they all stay open. If the combined area cannot be measured, each subpath is
/// checked on its own. An open subpath with any non-finite anchor or handle, including an unused end
/// handle, stays open and unchanged.
pub fn close_filled(path: &mut PathData, rule: FillRule) {
    if path.subpaths.iter().all(|sp| sp.closed) {
        return;
    }
    let mut filled = path.clone();
    for sp in &mut filled.subpaths {
        if !sp.closed && sp.anchors.iter().all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
            close_outline(sp);
        }
    }
    if path.subpaths.len() > 1 && path.subpaths.iter().all(|sp| !sp.closed) && po::try_area(&filled, rule).is_ok_and(|area| area <= 0.0) {
        return;
    }
    for (sub, closed) in path.subpaths.iter_mut().zip(filled.subpaths) {
        if !sub.closed && closed.closed && !subpath_without_area(&closed, rule) {
            *sub = closed;
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::Point;

    use super::*;

    /// A fill closes an open path with a straight line, whatever handles its ends have.
    #[test]
    fn handles_past_the_ends_of_an_open_path_do_not_bend_its_closing_edge() {
        for (points, area) in [(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)][..], 100.0), (&[(0.0, 0.0), (0.0, 10.0)], 0.0)] {
            let points: Vec<Point> = points.iter().map(|&(x, y)| Point::new(x, y)).collect();
            let mut path = PathData::single(SubPath::polyline(&points, false));
            path.subpaths[0].anchors.first_mut().unwrap().h_in = Point::new(-20.0, 0.0);
            path.subpaths[0].anchors.last_mut().unwrap().h_out = Point::new(-20.0, 10.0);
            close_filled(&mut path, FillRule::NonZero);
            assert_eq!(path.subpaths[0].closed, area > 0.0, "{path:?}");
            if area > 0.0 {
                assert!((po::area(&path, FillRule::NonZero) - area).abs() < 1e-6, "{path:?}");
            }
        }
    }

    #[test]
    fn a_non_finite_unused_handle_keeps_a_filled_path_open() {
        let points = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)];
        let mut path = PathData::single(SubPath::polyline(&points, false));
        path.subpaths[0].anchors[0].h_in = Point::new(f64::NAN, 0.0);

        close_filled(&mut path, FillRule::NonZero);

        assert!(!path.subpaths[0].closed);
        assert!(path.subpaths[0].anchors[0].h_in.x.is_nan());
    }

    #[test]
    fn evenodd_contours_cancel_with_different_unused_handles() {
        let points = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)];
        let first = SubPath::polyline(&points, false);
        let mut second = first.clone();
        second.anchors[0].h_in = Point::new(-20.0, 0.0);
        second.anchors[2].h_out = Point::new(-20.0, 10.0);
        let original = PathData::new(vec![first, second]);
        let mut path = original.clone();

        close_filled(&mut path, FillRule::EvenOdd);

        assert_eq!(path, original);
    }

    /// The two ends of an open path that meet become one anchor, which keeps the curve that runs into it.
    #[test]
    fn a_curve_back_to_the_start_of_an_open_path_keeps_its_shape_when_closed() {
        let points = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0)].map(|(x, y)| Point::new(x, y));
        let mut path = PathData::single(SubPath::polyline(&points, false));
        path.subpaths[0].anchors[3].h_in = Point::new(-10.0, 10.0);
        let area = path.subpaths[0].area().abs();
        assert!((area - 50.0).abs() > 1.0, "the curve changes the area: {area}");
        close_filled(&mut path, FillRule::NonZero);
        let closed = &path.subpaths[0];
        assert!(closed.closed && closed.anchors.len() == 3, "{closed:?}");
        assert!((closed.area().abs() - area).abs() < 1e-9, "{closed:?}");
    }
}
