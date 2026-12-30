//! Cutting the shapes of a nested clip group to what its clipping path shows, for the Pathfinder
//! effects that take the members of a clip group as the canvas shows them ([`OwnPaint::for_op`]).

use craft_geom::{BezPath, FillRule, ParamCurve, PathData, Point, Rect, Shape, SubPath};
use craft_pathops as po;
use craft_pathops::addons::pathtools;
use vectorcraft_doc::path_outline::control_points;
use vectorcraft_doc::{Document, Node, NodeKind};
use vectorcraft_three_d::{spend_boolean_work, spend_geometry_work};

use super::{
    ON_SHAPES_ONLY, OwnPaint, PATHFINDER_EFFECT_PRECISION, PATHFINDER_MAX_SEGMENTS, geometry, has_no_points, reshapes, shape_node, shaped_leaf,
    shows_shape, top_painting_fill,
};
use crate::reshape::SymbolNodes;

/// How closely the paths that [`cut_to_clip`] gives follow the ones it cuts, in points: the finest
/// precision of a Pathfinder effect.
const CLIP_PRECISION: f64 = *PATHFINDER_EFFECT_PRECISION.start();

/// Leave of the leaves of clip group or clipping layer `n`, those of `out` from `start` on, what its
/// clipping path shows. Those with a place up to `clip_top` ([`OwnPaint::order`]) are the clipping path's
/// own: one without a fill, its own or one of `n`, is taken out, as it is no shape by itself and a stroke
/// adds no area. The others are cut to the region that the clipping path clips to
/// ([`crate::clip::clip_outline`]), and one that it hides is taken out. A clipping path of more than
/// [`PATHFINDER_MAX_SEGMENTS`] segments stops the operation, as a shape does, and so does one that the
/// steps for 3D geometry leave without its region. `cropped_before` is
/// [`OwnPaint::crop_to`] before `n`.
pub(super) fn keep_shown(
    doc: Option<&Document>,
    n: &Node,
    (start, clip_top): (usize, usize),
    cropped_before: Option<(usize, Node)>,
    nodes: &SymbolNodes,
    paint: &OwnPaint,
    out: &mut Vec<Node>,
) {
    let mut unfilled = paint.unfilled.take();
    let mut shows = false;
    if nodes.spent() {
        return;
    }
    let region = ClipRegion::of(n.clipping_path().map(|c| &**c));
    // Once the steps for 3D geometry are spent, a region of several parts is empty, as if it hid the art.
    if !spend_geometry_work(0) || region.segments.len() > PATHFINDER_MAX_SEGMENTS {
        return nodes.spend();
    }
    if !nodes.charge_count(region.pass() as u64) {
        return;
    }
    // The own fills and strokes of `n` can have changed the order of the leaves, but not their places. A
    // path that they added has the place 0.
    paint.retain_from(start, out, |place, l| {
        if (1..=clip_top).contains(&place) {
            let filled = is_filled(l);
            // For the region of a clipping path, the fills of the groups around `n` can still mark it.
            let waits = !filled && ON_SHAPES_ONLY.get();
            if waits {
                unfilled.insert(place);
            }
            shows |= filled && !has_no_points(l);
            return filled || waits;
        }
        if has_no_points(l) {
            return true;
        }
        cut_to_clip(doc, l, &region, nodes, paint);
        shows |= !has_no_points(l) && !unfilled.contains(&place);
        // The effects of its fills and strokes can leave nothing of it, which takes part without area.
        shows_shape(l)
    });
    paint.unfilled.set(unfilled);
    // The clipping path is in front of the art it clips, so Crop crops to it. A clip group around this one
    // puts its own in this place, and one that hides all of this one takes it back.
    if paint.crops
        && shows
        && let Some(clip) = n.clipping_path()
    {
        paint.crop_to.set(Some((paint.last.get(), shape_node(clip.id, region.path, region.rule, Default::default()))));
    } else {
        paint.crop_to.set(cropped_before);
    }
}

/// Count the segments of `shapes`, the leaves of a clipping path, in `nodes` when there are several:
/// these are combined to one outline.
pub(super) fn charge_outline(shapes: &[Node], nodes: &SymbolNodes) {
    if shapes.len() > 1 {
        let segments: usize = shapes.iter().filter_map(geometry).map(|(path, _)| segments_of(&path)).sum();
        nodes.charge_count(segments as u64);
    }
}

/// Take the clipping paths that no fill paints out of `out`, the leaves of one member, where
/// [`keep_shown`] left them for the fills of the groups around.
pub(super) fn drop_unfilled(paint: &OwnPaint, out: &mut Vec<Node>) {
    let unfilled = paint.unfilled.take();
    if !unfilled.is_empty() {
        paint.retain_from(0, out, |place, l| !unfilled.contains(&place) || is_filled(l));
    }
}

/// Does a fill paint leaf `l`? The shapes that a stroke is drawn as have a fill, but are none.
pub(super) fn is_filled(l: &Node) -> bool {
    top_painting_fill(&l.appearance).is_some() && !l.extras().shape_source.is_some_and(|s| s.stroke)
}

/// The region a clipping path clips to, for [`cut_to_clip`].
struct ClipRegion {
    path: PathData,
    rule: FillRule,
    /// Its bounds, `None` when it clips by nothing.
    bounds: Option<Rect>,
    /// Is it an upright rectangle, which shows a path inside its bounds whole?
    upright: bool,
    /// The bounds of each segment of `path`.
    segments: Vec<Rect>,
    /// `path`, for the tests of a point in it.
    outline: BezPath,
    /// Are all its coordinates finite?
    finite: bool,
}

/// Is every coordinate that the outline of `p` uses finite? With `lines`, for Divide, which cuts with open
/// paths, the unused end handles of an open path count too.
pub(super) fn is_finite(p: &PathData, lines: bool) -> bool {
    if lines {
        return p.subpaths.iter().flat_map(|sp| &sp.anchors).all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite());
    }
    p.subpaths.iter().flat_map(control_points).all(Point::is_finite)
}

/// The segments of `p`.
fn segments_of(p: &PathData) -> usize {
    p.subpaths.iter().map(|sp| sp.segment_count()).sum()
}

/// Close `sp` when it is open, as a fill does: with a straight line when its ends are apart, or by
/// joining the two end anchors into one when they meet.
fn close_outline(sp: &mut SubPath) {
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

impl ClipRegion {
    fn of(clip: Option<&Node>) -> Self {
        let outline = clip.and_then(crate::clip::clip_outline);
        let (mut path, rule) = outline.map(|(bp, rule)| (PathData::from_bezpath(&bp), rule)).unwrap_or_default();
        path.subpaths.iter_mut().for_each(close_outline);
        let bounds = path.bounds();
        let upright = matches!(path.subpaths.as_slice(), [sp] if sp.segment_count() == 4 && (0..4).all(|i| sp.segment_is_line(i)))
            && bounds.is_some_and(|b| b.area() > 0.0 && (path.subpaths[0].area().abs() - b.area()).abs() <= 1e-9 * b.area());
        let segments = path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(|i| sp.segment(i).bounding_box())).collect();
        let (outline, finite) = (path.to_bezpath(), is_finite(&path, false));
        ClipRegion { path, rule, bounds, upright, segments, outline, finite }
    }

    /// What one pass over the outline counts for in the budget of an operation: far less than cutting
    /// a path to it.
    fn pass(&self) -> usize {
        self.segments.len() / 16
    }

    /// `path` for an operation with a shape inside `bounds`: each run of segments that stays on one side
    /// of `bounds` is one straight line on that side, and a contour that this leaves without area is left
    /// out. No line comes near `bounds`, so the region is the same there.
    fn around(&self, bounds: Rect) -> PathData {
        // Farther than the tolerance of an operation, which can move a line.
        let b = bounds.inflate(1.0, 1.0);
        // One bit for each side of `b` that a segment stays on, none when it can reach `b`.
        let sides_of = |s: &Rect| [s.x1 < b.x0, s.x0 > b.x1, s.y1 < b.y0, s.y0 > b.y1].into_iter().fold(0u8, |bits, on| (bits << 1) | u8::from(on));
        let mut segments = self.segments.iter().map(sides_of);
        let contour = |sp: &SubPath| {
            let sides: Vec<u8> = segments.by_ref().take(sp.segment_count()).collect();
            let mut anchors = vec![];
            // The sides that every segment of the run before an anchor stays on.
            let mut run = 0;
            for (a, &next) in sp.anchors.iter().zip(&sides) {
                if run & next != 0 {
                    run &= next;
                    continue;
                }
                let mut a = *a;
                if run != 0 {
                    a.h_in = a.p;
                }
                if next != 0 {
                    a.h_out = a.p;
                }
                anchors.push(a);
                run = next;
            }
            if run != 0
                && let Some(first) = anchors.first_mut()
            {
                first.h_in = first.p;
            }
            (anchors.len() > 2 || sides.contains(&0)).then(|| SubPath::new(anchors, true))
        };
        PathData::new(self.path.subpaths.iter().filter_map(contour).collect())
    }
}

/// Cut leaf `l` to what `region` shows of it, or leave it without points when that is nothing. The
/// effects that its fills and strokes share reshape it first ([`shaped_leaf`]), and a gradient fitted to
/// `l` stays where it is. A contour is cut as a line when it encloses no area, as a straight line does,
/// or when it is open and [`OwnPaint::lines`] is set, and as the area it fills otherwise. When the
/// region's outline can cross `l`, the segments of `l` and those of the outline within its bounds count
/// in `nodes`, and for an area so do all the segments of the outline it is cut with
/// ([`ClipRegion::around`]). So does each pass over the region's outline. `l` stays whole past that
/// budget, that of the effects or the steps left for 3D geometry, which stops the operation, and when a
/// coordinate is not finite.
fn cut_to_clip(doc: Option<&Document>, l: &mut Node, region: &ClipRegion, nodes: &SymbolNodes, paint: &OwnPaint) {
    if reshapes(&l.appearance.items) {
        let mut count = paint.segments.get();
        *l = shaped_leaf(doc, l.clone(), &mut count);
        paint.segments.set(count);
        // Past that budget the effects are still on `l`.
        if count > PATHFINDER_MAX_SEGMENTS {
            return nodes.spend();
        }
    }
    let Some((path, rule)) = geometry(l) else { return };
    // The region itself, as a fill of the clip group paints it.
    if path == region.path && rule == region.rule {
        return;
    }
    // An operation closes an open contour with a straight line, which stays within these bounds.
    let Some(reach) = path.bounds().filter(|_| region.finite && is_finite(&path, paint.lines)) else { return };
    let within = region.bounds.filter(|b| b.overlaps(reach));
    if region.upright && within.is_some_and(|b| b.contains_rect(reach)) {
        return;
    }
    if within.is_some() && !nodes.charge_count(region.pass() as u64) {
        return;
    }
    // Where no segment of the region's outline is within its bounds, `l` is inside or outside as a whole.
    let near = if within.is_some() { region.segments.iter().filter(|b| b.overlaps(reach)).count() } else { 0 };
    if within.is_some() && near == 0 && craft_geom::hit::fill_contains(&region.outline, region.rule, reach.center()) {
        return;
    }
    let mut shown = vec![];
    if near > 0 {
        if !nodes.charge_count((segments_of(&path) + near) as u64) {
            return;
        }
        // An area that can't be measured counts as an area.
        let flat = |sp: &SubPath| {
            if sp.closed && sp.area().abs() > CLIP_PRECISION * CLIP_PRECISION {
                return false;
            }
            po::try_area(&PathData::single(sp.closed_for_fill()), rule).is_ok_and(|a| a <= 0.0)
        };
        let (drawn, areas): (Vec<SubPath>, Vec<SubPath>) = path.subpaths.into_iter().partition(|sp| (paint.lines && !sp.closed) || flat(sp));
        if !areas.is_empty() {
            // The operation goes over every segment of both paths, however far from each other they are.
            let (areas, around) = (PathData::new(areas), region.around(reach));
            if !nodes.charge_count(segments_of(&around) as u64) {
                return;
            }
            if !spend_boolean_work([&areas, &around]) {
                return nodes.spend();
            }
            match po::try_boolean(&areas, rule, &around, region.rule, po::BoolOp::Intersect, CLIP_PRECISION) {
                Ok(area) => shown = area.subpaths,
                Err(_) => return nodes.spend(),
            }
        }
        let mut work = paint.crossings.get();
        for mut sp in drawn {
            // A closed line is cut with the segment that closes it.
            let closed = std::mem::take(&mut sp.closed);
            if closed && let Some(&start) = sp.anchors.first() {
                sp.anchors.push(start);
            }
            match line_inside(&sp, region, nodes, &mut work) {
                Some(parts) if closed => shown.extend(closed_lines(parts)),
                Some(parts) if paint.lines => shown.extend(parts),
                // The operation fills an open part, which can enclose an area that the whole contour does not.
                Some(parts) => shown.extend(parts.into_iter().map(|part| if flat(&part) { part } else { there_and_back(part) })),
                None => return nodes.spend(),
            }
        }
        paint.crossings.set(work);
    }
    let shown = PathData::new(shown);
    let kept = |b: Rect| [b.x0 - reach.x0, b.y0 - reach.y0, b.x1 - reach.x1, b.y1 - reach.y1].iter().all(|d| d.abs() <= CLIP_PRECISION);
    if !shown.bounds().is_some_and(kept) {
        l.pin_gradients();
    }
    // Under another rule, a contour that goes over itself could fill an area. The areas do not overlap.
    l.kind = NodeKind::Path { path: shown, rule, live: None, clipping: false, guide: false };
}

/// The parts of the open contour `sp` inside `region`. Each search for crossings and each part between
/// two crossings is a pass over the region's outline that counts in `nodes`. `None` past that budget or
/// when finding the crossings takes more than `work`.
fn line_inside(sp: &SubPath, region: &ClipRegion, nodes: &SymbolNodes, work: &mut pathtools::Work) -> Option<Vec<SubPath>> {
    // `crossings_on_within` takes a limited number of segments and compares each with all the others.
    const RUN: usize = 1000;
    let passes = |n: usize| nodes.charge_count(n.saturating_mul(region.pass()) as u64);
    let mut places: Vec<(usize, f64)> = vec![];
    for start in (0..sp.segment_count()).step_by(RUN) {
        if !passes(1) {
            return None;
        }
        let run = sp.anchors.iter().skip(start).take(RUN + 1).copied().collect();
        let crossings = pathtools::crossings_on_within(&PathData::single(SubPath::new(run, false)), &[&region.path], work)?;
        places.extend(crossings.into_iter().map(|(_, segment, t)| (start + segment, t)));
    }
    let (sp, cuts) = pathtools::insert_at(sp, &places);
    if !passes(cuts.len() + 1) {
        return None;
    }
    // Every part between two crossings is inside or outside as a whole.
    let inside = |part: &SubPath| {
        let segments = part.segment_count();
        segments > 0 && craft_geom::hit::fill_contains(&region.outline, region.rule, part.segment(segments / 2).eval(0.5))
    };
    let parts: Vec<bool> = sp.cut_at(&cuts).iter().map(inside).collect();
    // Cut only where the contour enters or leaves the region.
    let end = sp.anchors.len().saturating_sub(1);
    let turns = cuts.into_iter().filter(|&i| i > 0 && i < end).zip(parts.windows(2)).filter(|(_, w)| w[0] != w[1]).map(|(i, _)| i).collect();
    let starts_inside = *parts.first()?;
    Some(sp.cut_at(&turns).into_iter().enumerate().filter(|(i, _)| (i % 2 == 0) == starts_inside).map(|(_, part)| part).collect())
}

/// The `parts` that [`line_inside`] gives of a closed contour without area, each closed again: one whose
/// ends meet and that encloses no area as it is, and any other by its way back. An open part would cut the
/// shapes that Divide takes, which the whole contour does not. A part that only goes back along another is
/// left out.
fn closed_lines(parts: Vec<SubPath>) -> Vec<SubPath> {
    let meet = |a: Point, b: Point| a.distance(b) <= CLIP_PRECISION;
    let goes_back = |part: &SubPath, other: &SubPath| {
        part.anchors.len() == other.anchors.len()
            && part.anchors.iter().zip(other.anchors.iter().rev()).all(|(a, b)| meet(a.p, b.p) && meet(a.h_in, b.h_out) && meet(a.h_out, b.h_in))
    };
    // The way back passes the parts in the opposite order.
    let last = parts.len().saturating_sub(1);
    let twice: Vec<bool> =
        parts.iter().enumerate().map(|(i, part)| last - i < i && parts.get(last - i).is_some_and(|other| goes_back(part, other))).collect();
    // The two ends become one anchor.
    let joined = |mut part: SubPath| {
        if let Some(end) = part.anchors.pop()
            && let Some(first) = part.anchors.first_mut()
        {
            first.h_in = end.h_in;
        }
        part.closed = true;
        part
    };
    let close = |part: SubPath| {
        let (Some(first), Some(end)) = (part.anchors.first(), part.anchors.last()) else { return part };
        if part.anchors.len() > 2 && meet(first.p, end.p) {
            let whole = joined(part.clone());
            if whole.area().abs() <= CLIP_PRECISION * CLIP_PRECISION {
                return whole;
            }
        }
        joined(there_and_back(part))
    };
    parts.into_iter().zip(twice).filter(|(_, twice)| !twice).map(|(part, _)| close(part)).collect()
}

/// The open contour `part` followed by its way back, which encloses nothing with it. It stays open and
/// ends where it starts.
fn there_and_back(mut part: SubPath) -> SubPath {
    let back: Vec<_> = part.anchors.iter().rev().skip(1).map(|a| a.reversed()).collect();
    if let Some(end) = part.anchors.last_mut() {
        end.h_out = end.h_in;
    }
    part.anchors.extend(back);
    // No handle bends the segment that closes it.
    if let Some(first) = part.anchors.first_mut() {
        first.h_in = first.p;
    }
    if let Some(end) = part.anchors.last_mut() {
        end.h_out = end.p;
    }
    part
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_pathops::PathfinderOp;
    use vectorcraft_doc::{Appearance, NodeId};

    #[test]
    fn a_clip_cuts_the_fill_despite_nonfinite_unused_handles() {
        let mask = craft_geom::shapes::rectangle(Rect::new(6.0, -2.0, 12.0, 12.0));
        let mask = Node::path(NodeId(1), mask, Appearance::default());
        let region = ClipRegion::of(Some(&mask));
        let crop = |sub| {
            let mut leaf = Node::path(NodeId(2), PathData::single(sub), Appearance::default());
            cut_to_clip(None, &mut leaf, &region, &SymbolNodes::default(), &OwnPaint::for_op(PathfinderOp::Merge));
            leaf.path_data().unwrap().clone()
        };
        let mut open = SubPath::polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from), false);
        let plain = crop(open.clone());
        assert!(plain.bounds().unwrap().x0 > 5.0);
        let invalid = Point::new(f64::INFINITY, 0.0);
        open.anchors[0].h_in = invalid;
        open.anchors[2].h_out = invalid;
        assert_eq!(crop(open.clone()), plain);
        open.anchors[1].h_in = invalid;
        assert_eq!(crop(open.clone()), PathData::single(open));
    }
}
