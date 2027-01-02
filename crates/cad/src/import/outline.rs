//! Filled areas written as their outlines and then a solid hatch, as the DXF export writes them
//! (`Writer::area` in `scene`): read as one filled path with the curves of the outlines.

use craft_geom::{Affine, Point};
use kurbo::{BezPath, Line, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Shape, Vec2};

use super::curve::FULL_TURN_PIECES;
use super::entity::{Geom, Item, Lw};

/// How far (drawing units) rounding to the six decimals of a DXF number moves a point.
const ROUNDING: f64 = 2e-6;
/// How far a hatch's vertex may be from an outline read as arcs, as a fraction of the arc's size:
/// the export writes curves within 5e-4 of a radius of a circle as one.
const ARC_FIT: f64 = 2e-3;
/// How far an outline may leave the straight edges of its hatch, as a fraction of the outline's
/// size, when the drawing has no unit code.
const FLATTENED: f64 = 0.02;
/// How far the corners of a regular polygon may be from even places, as a fraction of its radius. The
/// export leaves those of a circle of four curves at least twice as far off while its edges can be told
/// from the circle.
const UNEVEN: f64 = 1e-3;

/// Joins each hatch of `items` that repeats the outlines right before it with them: they become one
/// area with the hatch's color. `plain` tells whether lines on a layer are drawn at the default
/// lineweight and without dashes. `slack` is the allowed flattening distance in drawing units.
/// Unitless drawings also allow a tolerance based on the outline's size.
pub(super) fn join_fills(items: &mut Vec<Item>, plain: impl Fn(&str) -> bool, slack: f64, unitless: bool) {
    let mut kept = 0;
    for i in 0..items.len() {
        items.swap(kept, i);
        kept += 1;
        let Some((hatch, before)) = items.get(..kept).and_then(<[Item]>::split_last) else { continue };
        if !hatch.plain_hatch {
            continue;
        }
        let Some(Outlined { first, lines, area }) = outlined(before, hatch, slack, unitless).filter(|_| plain(&hatch.props.layer)) else { continue };
        let hatch_at = kept - 1;
        items.swap(first, hatch_at);
        if let Some(it) = items.get_mut(first) {
            it.geom = Geom::Path { bp: area, fill: true, width: 0.0 };
        }
        kept = first + 1;
        for line in lines {
            items.swap(kept, line);
            kept += 1;
        }
    }
    items.truncate(kept);
}

/// The outlines of a hatch.
struct Outlined {
    /// The place of the first of them. They run up to the hatch.
    first: usize,
    /// The places of the lines between them that have no loop, in order.
    lines: Vec<usize>,
    area: BezPath,
}

/// The outlines of `hatch` that end `before`. `None` when they are not one outline for each loop, in
/// the same order, apart from flat lines after the first.
fn outlined(before: &[Item], hatch: &Item, slack: f64, unitless: bool) -> Option<Outlined> {
    let Geom::Path { bp, fill: true, .. } = &hatch.geom else { return None };
    let (mut outlines, mut lines) = (vec![], vec![]);
    let mut first = before.len();
    let mut rest = before.iter().enumerate().rev().map_while(|(i, it)| Some((i, outline(it, hatch)?)));
    for corners in loops(bp)?.iter().rev() {
        loop {
            let (i, path) = rest.next()?;
            first = i;
            if follows(path, corners, slack, unitless) {
                outlines.push(path);
                break;
            }
            // A subpath without an area has an outline but no loop. A line that was drawn there looks
            // the same, so it stays.
            if !is_flat(path, slack) {
                return None;
            }
            lines.push(i);
        }
    }
    lines.reverse();
    Some(Outlined { first, lines, area: outlines.into_iter().rev().flat_map(|path| path.iter()).collect() })
}

/// The path of `it` when it is a closed line, or one straight segment, drawn as the outline of a fill
/// like `hatch` is.
fn outline<'i>(it: &'i Item, hatch: &Item) -> Option<&'i BezPath> {
    let Geom::Path { bp, fill: false, width } = &it.geom else { return None };
    let (own, fill) = (&it.props, &hatch.props);
    let alike = it.entity.is_none()
        && *width == 0.0
        && own.lineweight == Lw::ByLayer
        && own.linetype == "BYLAYER"
        && own.layer == fill.layer
        && own.color == fill.color
        && own.alpha == fill.alpha;
    let starts = bp.elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count();
    let ends = matches!(bp.elements(), [.., PathEl::ClosePath] | [PathEl::MoveTo(_), PathEl::LineTo(_)]);
    (alike && starts == 1 && ends).then_some(bp)
}

/// The corners of each loop of a hatch's area; `None` when one has curves.
fn loops(area: &BezPath) -> Option<Vec<Vec<Point>>> {
    let mut out: Vec<Vec<Point>> = vec![];
    for el in area.elements() {
        match *el {
            PathEl::MoveTo(p) => out.push(vec![p]),
            PathEl::LineTo(p) => {
                let corners = out.last_mut()?;
                if corners.last().is_none_or(|q| q.distance(p) > ROUNDING) {
                    corners.push(p);
                }
            }
            PathEl::ClosePath => {
                let corners = out.last_mut()?;
                if corners.len() > 1 && corners.first().zip(corners.last()).is_some_and(|(a, b)| a.distance(*b) <= ROUNDING) {
                    corners.pop();
                }
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => return None,
        }
    }
    Some(out)
}

/// A piece of an outline.
#[derive(Clone, Copy)]
struct Piece {
    seg: PathSeg,
    /// How far a hatch's vertex may be from it.
    fit: f64,
    /// How far it may be from the edges of the hatch.
    sag: f64,
}

/// Whether `corners` is the closed outline `path` flattened: its corners are on the outline, one after
/// the other once around, and the outline runs along the edges between them, its curves close to them.
/// A circle or an ellipse can start elsewhere and run the other way. In a unitless drawing, which can be
/// at any scale, a regular polygon in one is no flattened curve unless it is within `slack` of it.
fn follows(path: &BezPath, corners: &[Point], slack: f64, unitless: bool) -> bool {
    if !matches!(path.elements().last(), Some(PathEl::ClosePath)) {
        return false;
    }
    let flattened = if unitless && !is_regular_polygon_in(path, corners) {
        let b = path.control_box();
        slack.max(b.width().max(b.height()) * FLATTENED)
    } else {
        slack
    };
    let pieces: Vec<Piece> = path
        .segments()
        .map(|seg| {
            if matches!(seg, PathSeg::Line(_)) {
                return Piece { seg, fit: ROUNDING, sag: 2.0 * ROUNDING };
            }
            let b = seg.bounding_box();
            let fit = ROUNDING.max(b.width().hypot(b.height()) * ARC_FIT);
            Piece { seg, fit, sag: flattened }
        })
        .collect();
    let around = |pieces: &[Piece]| starting_at(pieces, corners).is_some_and(|pieces| runs_along(&pieces, corners));
    around(&pieces) || around(&pieces.iter().rev().map(|piece| Piece { seg: piece.seg.reverse(), ..*piece }).collect::<Vec<_>>())
}

/// Whether `path` is a circle or an ellipse and `corners` are evenly around it, as in a polygon drawn on
/// purpose. The export leaves the corners of a circle of four curves uneven. Those of a circle that was
/// imported before can be even, with the same number on each of the pieces it was read as: a polygon of
/// so many corners is the same in the file, so it counts as flattened.
fn is_regular_polygon_in(path: &BezPath, corners: &[Point]) -> bool {
    let curves = path.segments().filter(|seg| !matches!(seg, PathSeg::Line(_))).count();
    if curves == FULL_TURN_PIECES && corners.len().is_multiple_of(curves) {
        return false;
    }
    let Some(to_unit) = to_unit_circle(corners) else { return false };
    let turn = std::f64::consts::TAU / corners.len() as f64;
    // Half of what an edge is from the circle, when that is less.
    let uneven = UNEVEN.min(0.5 * (1.0 - (turn / 2.0).cos()));
    let is_even = |(i, p): (usize, &Point)| (to_unit * *p).distance(Vec2::from_angle(turn * i as f64).to_point()) <= uneven;
    let is_round = |seg: PathSeg| [0.25, 0.5, 0.75, 1.0].iter().all(|t| ((to_unit * seg.eval(*t)).to_vec2().hypot() - 1.0).abs() <= ARC_FIT);
    corners.iter().enumerate().all(is_even) && path.segments().all(is_round)
}

/// The map from the ellipse that fits `corners` best, taken as evenly around it, to the unit circle, the
/// first of them at angle 0. `None` when they have no area.
fn to_unit_circle(corners: &[Point]) -> Option<Affine> {
    let n = corners.len() as f64;
    let turn = std::f64::consts::TAU / n;
    let centre = corners.iter().map(|p| p.to_vec2()).sum::<Vec2>() / n;
    let (mut a, mut b) = (Vec2::ZERO, Vec2::ZERO);
    for (i, p) in corners.iter().enumerate() {
        let (from_centre, at) = (p.to_vec2() - centre, Vec2::from_angle(turn * i as f64));
        a += from_centre * at.x * 2.0 / n;
        b += from_centre * at.y * 2.0 / n;
    }
    (a.cross(b).abs() > 1e-9 * a.hypot() * b.hypot()).then(|| Affine::new([a.x, a.y, b.x, b.y, centre.x, centre.y]).inverse())
}

/// The closed outline `pieces` from the first of `corners` on.
fn starting_at(pieces: &[Piece], corners: &[Point]) -> Option<Vec<Piece>> {
    let start = *corners.first()?;
    let (at, t) = pieces.iter().enumerate().find_map(|(i, piece)| Some((i, place(piece, start, None)?)))?;
    let (before, from) = pieces.split_at(at);
    let (piece, after) = from.split_first()?;
    let part = |range| Piece { seg: piece.seg.subsegment(range), ..*piece };
    let mut out = vec![part(t..1.0)];
    out.extend_from_slice(after);
    out.extend_from_slice(before);
    out.push(part(0.0..t));
    Some(out)
}

/// Where `p` is on `piece`, past parameter `after`.
fn place(piece: &Piece, p: Point, after: Option<f64>) -> Option<f64> {
    let near = piece.seg.nearest(p, 1e-9);
    (near.distance_sq <= piece.fit * piece.fit && after.is_none_or(|t| near.t > t + 1e-9)).then_some(near.t)
}

/// Whether `pieces`, which start at the first of `corners`, pass the others in order and then end,
/// each within its distance of the edge between the two corners it is between.
fn runs_along(pieces: &[Piece], corners: &[Point]) -> bool {
    let mut rest = pieces.iter();
    let Some(mut piece) = rest.next() else { return false };
    let mut from = 0.0;
    for (a, b) in corners.iter().zip(corners.iter().skip(1)) {
        let edge = Line::new(*a, *b);
        let to = loop {
            let found = place(piece, *b, Some(from));
            if !is_near(&piece.seg, from, found.unwrap_or(1.0), edge, piece.sag) {
                return false;
            }
            if let Some(t) = found {
                break t;
            }
            let Some(next) = rest.next() else { return false };
            (piece, from) = (next, 0.0);
        };
        from = to;
    }
    let (Some(first), Some(last)) = (corners.first(), corners.last()) else { return false };
    let closing = Line::new(*last, *first);
    is_near(&piece.seg, from, 1.0, closing, piece.sag) && rest.all(|p| is_near(&p.seg, 0.0, 1.0, closing, p.sag))
}

/// Whether `seg` stays within `sag` of `edge` from parameter `from` to `to`.
fn is_near(seg: &PathSeg, from: f64, to: f64, edge: Line, sag: f64) -> bool {
    [0.25, 0.5, 0.75, 1.0].iter().all(|part| edge.nearest(seg.eval(from + (to - from) * part), 0.0).distance_sq <= sag * sag)
}

/// Whether `path` is one straight segment or runs to a point and back along nearly the same line: it encloses no area
/// once flattened, and its hatch has no loop for it.
fn is_flat(path: &BezPath, slack: f64) -> bool {
    let mut segs = path.segments();
    let Some(there) = segs.next() else { return true };
    let edge = Line::new(there.start(), there.end());
    is_near(&there, 0.0, 1.0, edge, slack) && segs.next().is_none_or(|back| is_near(&back, 0.0, 1.0, edge, slack)) && segs.next().is_none()
}
