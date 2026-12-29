//! Editing a top object envelope by the anchors of its outline. The content maps onto the outline
//! as it is after each edit, and the envelope stays a top object envelope.

use std::collections::BTreeSet;

use super::envelope::{EnvelopeKind, H_LEFT, H_RIGHT};
use super::mesh::{Coons, top_object_subpath};
use super::{Affine, Node, NodeKind, PathData, Point, SubPath, Vec2};

/// The fewest anchors [`remove_outline_anchors`] leaves in the outline the content maps onto.
pub const MIN_OUTLINE_ANCHORS: usize = 3;

/// The outline whose anchors and handles the canvas edits on envelope `n`: a top object's path.
/// `None` for other nodes and while the envelope's contents are edited.
pub fn envelope_outline(n: &Node) -> Option<&PathData> {
    match &n.kind {
        NodeKind::Envelope { kind, editing: false, .. } => match &**kind {
            EnvelopeKind::TopObject { path, .. } => Some(path),
            EnvelopeKind::Mesh { .. } | EnvelopeKind::Warp { .. } => None,
        },
        _ => None,
    }
}

/// The subpath and anchor of `path` that number `index` names: an outline's anchors are numbered
/// from 0 through its subpaths in order. `None` past the last one.
pub fn outline_anchor(path: &PathData, mut index: usize) -> Option<(usize, usize)> {
    for (si, sp) in path.subpaths.iter().enumerate() {
        if index < sp.anchors.len() {
            return Some((si, index));
        }
        index -= sp.anchors.len();
    }
    None
}

/// Resolve sorted anchor numbers to subpath and anchor pairs in one walk of the subpaths.
/// Numbers past the last anchor are skipped.
pub fn outline_anchor_pairs(path: &PathData, indexes: &BTreeSet<usize>) -> Vec<(usize, usize)> {
    let mut pairs = vec![];
    let mut indexes = indexes.iter().copied().peekable();
    let mut start = 0;
    for (si, sp) in path.subpaths.iter().enumerate() {
        let end = start + sp.anchors.len();
        while let Some(i) = indexes.next_if(|i| *i < end) {
            pairs.push((si, i - start));
        }
        if indexes.peek().is_none() {
            break;
        }
        start = end;
    }
    pairs
}

/// Does anchor `index` of `sp` have handle `handle`? The straight segment that closes an open
/// subpath has none.
fn has_outline_handle(sp: &SubPath, index: usize, handle: usize) -> bool {
    index < sp.anchors.len()
        && match handle {
            H_RIGHT => sp.closed || index + 1 < sp.anchors.len(),
            H_LEFT => sp.closed || index > 0,
            _ => false,
        }
}

/// The handles of anchor `index` as offsets, in the order a mesh point's are numbered: [`H_RIGHT`]
/// leads to the next anchor and [`H_LEFT`] to the one before. The other two and handles on the
/// straight closing segment of an open subpath are always zero.
pub fn outline_handles(sp: &SubPath, index: usize) -> [Vec2; 4] {
    let mut h = [Vec2::ZERO; 4];
    if let Some(a) = sp.anchors.get(index) {
        if has_outline_handle(sp, index, H_RIGHT) {
            h[H_RIGHT] = a.h_out - a.p;
        }
        if has_outline_handle(sp, index, H_LEFT) {
            h[H_LEFT] = a.h_in - a.p;
        }
    }
    h
}

/// Place the end of handle `handle` of anchor `index` ([`outline_handles`]) at `at`. A smooth
/// anchor's other handle stays in line at its length if present, and `independent` makes the anchor
/// a corner and leaves the other handle alone. False, changing nothing, for a handle an outline's
/// anchor doesn't have, including those on the straight closing segment of an open subpath.
pub fn set_outline_handle(sp: &mut SubPath, index: usize, handle: usize, at: Point, independent: bool) -> bool {
    if !has_outline_handle(sp, index, handle) {
        return false;
    }
    let out = handle == H_RIGHT;
    let other = if out { H_LEFT } else { H_RIGHT };
    let has_other = has_outline_handle(sp, index, other);
    let Some(a) = sp.anchors.get_mut(index) else { return false };
    // A handle already there leaves the other one as it is stored.
    let end = if out { a.h_out } else { a.h_in };
    if end != at || (independent && a.kind != craft_geom::AnchorKind::Corner) {
        if has_other || independent {
            a.set_handle(out, at, independent);
        } else if out {
            a.h_out = at;
        } else {
            a.h_in = at;
        }
    }
    true
}

/// Run `f` on a top object's outline `path` (moving anchors and handles, without adding or
/// removing any) and keep its `corners` on the anchors they lie on, so that moving an anchor
/// doesn't make the content jump to other corners. Corners found between two anchors, and those
/// of an edit after which another subpath is the outline, are found from the outline again.
/// `frame` is the axes they are found in ([`super::CornerAxes::frame`]).
pub fn reshape_outline<T, E>(
    path: &mut PathData,
    corners: &mut Option<[u32; 4]>,
    frame: Option<Affine>,
    f: impl FnOnce(&mut PathData) -> Result<T, E>,
) -> Result<T, E> {
    let (before, mapped) = (path.clone(), top_object_subpath(path));
    let r = f(path)?;
    if *path != before {
        *corners = Coons::top_object_corners(&before, *corners, frame).filter(|_| top_object_subpath(path) == mapped);
    }
    Ok(r)
}

/// Remove the anchors `gone` ([`outline_anchor`] numbers; those past the last one are skipped) of
/// a top object's outline `path`, joining their neighbors without opening it. The `corners` stay
/// on the anchors they lie on; when one of those is removed, all four are found from the outline
/// again. False, changing nothing, when fewer than [`MIN_OUTLINE_ANCHORS`] anchors would be left
/// in the outline the content maps onto. Another subpath left with one anchor is removed. `frame` as
/// for [`reshape_outline`].
pub fn remove_outline_anchors(path: &mut PathData, corners: &mut Option<[u32; 4]>, frame: Option<Affine>, gone: &BTreeSet<usize>) -> bool {
    let Some(mapped) = top_object_subpath(path) else { return false };
    let mut of = vec![vec![]; path.subpaths.len()];
    for (si, ai) in outline_anchor_pairs(path, gone) {
        if let Some(v) = of.get_mut(si) {
            v.push(ai);
        }
    }
    let gone_mapped = of.get(mapped).cloned().unwrap_or_default();
    let enough = |path: &PathData| {
        let sp = top_object_subpath(path).and_then(|i| path.subpaths.get(i));
        sp.is_some_and(|sp| sp.anchors.len() >= MIN_OUTLINE_ANCHORS)
    };
    if path.subpaths.get(mapped).is_none_or(|sp| sp.anchors.len() < gone_mapped.len() + MIN_OUTLINE_ANCHORS) {
        return false;
    }
    if of.iter().all(Vec::is_empty) {
        return true;
    }
    let kept = Coons::top_object_corners(path, *corners, frame).filter(|c| !c.iter().any(|i| gone_mapped.contains(&(*i as usize))));
    let mut at = mapped;
    let mut left = path.clone();
    // The last subpath first, so the indexes still to come stay valid.
    for (si, gone) in of.iter().enumerate().rev().filter(|(_, v)| !v.is_empty()) {
        let Some(sp) = left.subpaths.get_mut(si) else { continue };
        craft_pathops::remove_anchors(sp, gone);
        if sp.anchors.len() < 2 {
            left.subpaths.remove(si);
            at -= usize::from(si < mapped);
        }
    }
    // Another subpath can be the largest now.
    if !enough(&left) {
        return false;
    }
    let shifted = |i: u32| i - gone_mapped.iter().filter(|g| **g < i as usize).count() as u32;
    *corners = kept.filter(|_| top_object_subpath(&left) == Some(at)).map(|c| c.map(shifted));
    *path = left;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Anchor, AnchorKind};

    fn closed(pts: &[(f64, f64)]) -> SubPath {
        SubPath::new(pts.iter().map(|p| Anchor::corner(Point::from(*p))).collect(), true)
    }

    /// A 100 × 50 box with an anchor on its top side at x = 30.
    fn outline() -> PathData {
        PathData::single(closed(&[(0.0, 0.0), (30.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)]))
    }

    #[test]
    fn anchor_numbers_across_subpaths() {
        let path = PathData::new(vec![closed(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]), outline().subpaths[0].clone()]);
        assert_eq!(outline_anchor_pairs(&path, &BTreeSet::from([0, 2, 3, 7, 8])), [(0, 0), (0, 2), (1, 0), (1, 4)]);
    }

    fn move_by(path: &mut PathData, corners: &mut Option<[u32; 4]>, index: usize, d: Vec2) {
        let r: Result<(), ()> = reshape_outline(path, corners, None, |p| {
            let (si, ai) = outline_anchor(p, index).unwrap();
            p.anchor_mut(si, ai).unwrap().translate(d);
            Ok(())
        });
        r.unwrap();
    }

    /// Dragging the top left corner far inside makes the anchor at x = 30 the one nearest the box's
    /// top left. The content's corner stays on the dragged anchor, whichever way the outline runs.
    #[test]
    fn a_moved_corner_keeps_its_corner_of_the_content() {
        for reversed in [false, true] {
            let mut path = outline();
            if reversed {
                path.reverse();
            }
            let index = path.anchors().position(|(.., a)| a.p == Point::ZERO).unwrap();
            let mut corners = None;
            move_by(&mut path, &mut corners, index, Vec2::new(40.0, 20.0));
            let at = Coons::from_top_object(&path, corners).unwrap().corners();
            assert_eq!(at, [(40.0, 20.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)].map(Point::from), "reversed {reversed}");
            assert_ne!(Coons::from_top_object(&path, None).unwrap().corners()[0], at[0], "found from the outline it would move");
        }
    }

    /// Stored corners that run against a clockwise outline stay on their anchors.
    #[test]
    fn corners_that_run_against_a_clockwise_outline_keep_their_anchors() {
        let at = Coons::from_top_object(&outline(), Some([3, 2, 1, 0])).unwrap().corners();
        assert_eq!(at, [(100.0, 50.0), (100.0, 0.0), (30.0, 0.0), (0.0, 0.0)].map(Point::from));
        // Corners with a number no anchor has are found from the outline.
        assert_eq!(Coons::top_object_corners(&outline(), Some([999, 3, 2, 1]), None), Some([0, 2, 3, 4]));
    }

    /// The four box corners run counterclockwise, but the crossings give the outline positive signed area.
    #[test]
    fn inferred_corners_against_the_patch_direction_are_not_kept() {
        let mut path = PathData::single(closed(&[
            (0.0, 0.0),
            (80.0, 50.0),
            (0.0, 100.0),
            (50.0, 20.0),
            (100.0, 100.0),
            (20.0, 50.0),
            (100.0, 0.0),
            (50.0, 80.0),
        ]));
        assert!(path.subpaths[0].signed_area() > 0.0);
        let mut corners = None;
        let at = Coons::from_top_object(&path, corners).unwrap().corners();
        assert_eq!(at, [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(Point::from));
        assert_eq!(Coons::top_object_corners(&path, None, None), None);
        move_by(&mut path, &mut corners, 0, Vec2::new(0.0, 0.01));
        let moved = Coons::from_top_object(&path, corners).unwrap().corners();
        for (a, b) in at.iter().zip(moved) {
            assert!(a.distance(b) <= 0.01 + 1e-9, "{a:?} moved to {b:?}");
        }
    }

    /// An edit that moves nothing leaves corners that were found from the outline that way, and so
    /// does one that makes another subpath the outline.
    #[test]
    fn corners_are_kept_only_for_the_outline_an_edit_moves() {
        let (mut path, mut corners) = (outline(), None);
        move_by(&mut path, &mut corners, 1, Vec2::ZERO);
        assert_eq!(corners, None);
        let mut two = PathData::new(vec![closed(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]), outline().subpaths[0].clone()]);
        move_by(&mut two, &mut corners, 5, Vec2::new(0.0, -5.0));
        assert_eq!(corners, Some([0, 2, 3, 4]), "counted along the outline's own subpath");
        move_by(&mut two, &mut corners, 2, Vec2::new(2000.0, 2000.0));
        assert_eq!((top_object_subpath(&two), corners), (Some(0), None));
    }

    /// Removing an anchor keeps the corners after it on their anchors; removing a corner has all
    /// four found again; too few anchors left changes nothing.
    #[test]
    fn removed_anchors_keep_the_other_corners() {
        let (mut path, mut corners) = (outline(), None);
        assert!(remove_outline_anchors(&mut path, &mut corners, None, &BTreeSet::from([1])));
        assert_eq!((path.anchor_count(), corners), (4, Some([0, 1, 2, 3])));
        assert!(path.is_closed());
        assert!(remove_outline_anchors(&mut path, &mut corners, None, &BTreeSet::from([2])));
        assert_eq!((path.anchor_count(), corners), (3, None));
        let triangle = path.clone();
        assert!(!remove_outline_anchors(&mut path, &mut corners, None, &BTreeSet::from([0])));
        assert_eq!(path, triangle);
        // The box loses so much area that a curve between two anchors is the largest subpath.
        let mut arc = SubPath::new(vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(100.0, 0.0))], true);
        (arc.anchors[0].h_out, arc.anchors[1].h_in) = (Point::new(0.0, 30.0), Point::new(100.0, 30.0));
        let mut two = PathData::new(vec![closed(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (100.0, 50.0), (0.0, 50.0)]), arc]);
        assert_eq!(top_object_subpath(&two), Some(0));
        let before = two.clone();
        assert!(!remove_outline_anchors(&mut two, &mut None, None, &BTreeSet::from([3, 4])));
        assert_eq!(two, before);
        // A smaller subpath goes once one anchor is left of it, and the outline keeps its corners.
        let mut two = PathData::new(vec![closed(&[(5.0, 5.0), (9.0, 5.0), (9.0, 9.0)]), outline().subpaths[0].clone()]);
        assert!(remove_outline_anchors(&mut two, &mut corners, None, &BTreeSet::from([0, 2, 4])));
        assert_eq!((two.subpaths.len(), two.anchor_count(), corners), (1, 4, Some([0, 1, 2, 3])));
    }

    /// A smooth anchor's other handle stays in line and keeps its length; `independent` leaves it
    /// alone and makes the anchor a corner; an outline's anchor has no third or fourth handle.
    #[test]
    fn outline_handles_turn_like_a_paths() {
        let smooth = Anchor::smooth(Point::ZERO, Point::new(10.0, 0.0));
        let mut sp = SubPath::new(vec![smooth], true);
        assert!(set_outline_handle(&mut sp, 0, H_RIGHT, Point::new(0.0, 20.0), false));
        let a = sp.anchors[0];
        assert!(a.h_in.distance(Point::new(0.0, -10.0)) < 1e-9 && a.kind == AnchorKind::Smooth);
        sp.anchors[0] = smooth;
        assert!(set_outline_handle(&mut sp, 0, H_LEFT, Point::new(0.0, 20.0), true));
        let a = sp.anchors[0];
        assert_eq!((a.h_in, a.h_out, a.kind), (Point::new(0.0, 20.0), smooth.h_out, AnchorKind::Corner));
        assert!(!set_outline_handle(&mut sp, 0, 2, Point::ZERO, false));
    }

    #[test]
    fn open_outline_has_no_handles_on_its_closing_segment() {
        let anchors = [0.0, 30.0, 60.0].map(|x| Anchor::smooth(Point::new(x, 0.0), Point::new(x + 10.0, 0.0)));
        for closed in [false, true] {
            let mut sp = SubPath::new(anchors.to_vec(), closed);
            for (i, a) in anchors.iter().enumerate() {
                let handles = outline_handles(&sp, i);
                for (handle, end) in [(H_RIGHT, a.h_out), (H_LEFT, a.h_in)] {
                    let present = closed || (handle == H_RIGHT && i < 2) || (handle == H_LEFT && i > 0);
                    assert_eq!(handles[handle], if present { end - a.p } else { Vec2::ZERO });
                }
            }
            for (i, a) in anchors.iter().enumerate() {
                for handle in [H_RIGHT, H_LEFT] {
                    let before = sp.clone();
                    let present = closed || (handle == H_RIGHT && i < 2) || (handle == H_LEFT && i > 0);
                    let at = a.p + Vec2::new(0.0, 20.0);
                    assert_eq!(set_outline_handle(&mut sp, i, handle, at, false), present);
                    if !present {
                        assert_eq!(sp, before);
                    } else {
                        let moved = sp.anchors[i];
                        assert_eq!(if handle == H_RIGHT { moved.h_out } else { moved.h_in }, at);
                        if !closed && i == 0 {
                            assert_eq!(moved.h_in, a.h_in);
                        }
                        if !closed && i == 2 {
                            assert_eq!(moved.h_out, a.h_out);
                        }
                    }
                }
            }
        }
    }

    /// The patch of a turned, mirrored or sheared top object is its patch before, transformed: the
    /// content goes with it (#16208). The outlines have their corners on anchors, inside curves and
    /// sides, two on one anchor, and on the closing segment of an open path.
    #[test]
    fn a_turned_outline_takes_its_patch_along() {
        let open = |pts: &[(f64, f64)]| SubPath { closed: false, ..closed(pts) };
        let outlines = [
            ("slanted box", closed(&[(10.0, 0.0), (90.0, 20.0), (120.0, 80.0), (0.0, 60.0)])),
            ("octagon", closed(&[(30.0, 0.0), (70.0, 0.0), (100.0, 30.0), (100.0, 70.0), (70.0, 100.0), (30.0, 100.0), (0.0, 70.0), (0.0, 30.0)])),
            ("oval", craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 160.0, 70.0)).subpaths[0].clone()),
            ("triangle", closed(&[(50.0, 0.0), (100.0, 80.0), (0.0, 80.0)])),
            ("pennant", closed(&[(0.0, 0.0), (300.0, 20.0), (0.0, 40.0)])),
            ("open", open(&[(50.0, 0.0), (100.0, 60.0), (0.0, 60.0)])),
        ];
        let turns = [
            ("mirrored", Affine::FLIP_X),
            ("rotated 90", Affine::rotate(std::f64::consts::FRAC_PI_2)),
            ("rotated 180", Affine::rotate(std::f64::consts::PI)),
            ("rotated and halved", Affine::scale(0.5) * Affine::rotate(0.5)),
            ("sheared", Affine::skew(0.7, 0.0)),
        ];
        let places = || (0..=8).flat_map(|v| (0..=8).map(move |u| (f64::from(u) / 8.0, f64::from(v) / 8.0)));
        for (shape, sp) in outlines {
            for (turn, a) in turns {
                let EnvelopeKind::TopObject { mut path, corners, axes: Some(mut axes) } = EnvelopeKind::top_object(PathData::single(sp.clone()))
                else {
                    panic!("a new top object has corner axes")
                };
                let before = Coons::from_top_object(&path, None).unwrap();
                let stretch = Affine::scale_non_uniform(2.0, 0.7);
                let back = a.inverse() * stretch * a;
                for (step, to) in [(a, a), (a, a * a), (a.inverse(), a), (stretch, stretch * a), (a.inverse(), back)] {
                    axes = axes.turned(step);
                    path.transform(step);
                    let after = Coons::from_top_object_in(&path, corners, axes.frame()).unwrap();
                    for (u, v) in places() {
                        let off = after.eval(u, v).distance(to * before.eval(u, v));
                        assert!(off < 1e-6, "{shape}, {turn}: ({u}, {v}) is {off} pt off");
                    }
                }
            }
        }
    }
}
