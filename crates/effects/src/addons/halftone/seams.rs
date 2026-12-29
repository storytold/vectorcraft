//! Join ink along the sides shared by adjacent halftone cells.

use std::collections::BTreeMap;

use craft_geom::kurbo::{Line, PathSeg};
use craft_geom::{Affine, BezPath, PathData, Point, Rect};

// The minimum tolerance for comparing screen coordinates, in cells.
const TOLERANCE: f64 = 1e-8;
const NONE: usize = usize::MAX;

#[derive(Clone, Copy)]
struct Edge {
    segment: PathSeg,
    next: usize,
    twin: usize,
}

#[derive(Clone, Copy)]
struct Side {
    edge: usize,
    start: f64,
    end: f64,
    tolerance: f64,
    on_grid_line: bool,
}

impl Side {
    fn range(self) -> (f64, f64) {
        (self.start.min(self.end), self.start.max(self.end))
    }

    fn portion(self, lo: f64, hi: f64, pair: usize) -> Portion {
        let (first, last) = if self.start < self.end { (lo, hi) } else { (hi, lo) };
        let at = |v: f64| {
            if (v - self.start).abs() <= self.tolerance {
                0.0
            } else if (v - self.end).abs() <= self.tolerance {
                1.0
            } else {
                (v - self.start) / (self.end - self.start)
            }
        };
        Portion { start: at(first), end: at(last), pair }
    }
}

#[derive(Clone, Copy)]
struct Portion {
    start: f64,
    end: f64,
    pair: usize,
}

fn ends(segment: PathSeg) -> (Point, Point) {
    match segment {
        PathSeg::Line(s) => (s.p0, s.p1),
        PathSeg::Quad(s) => (s.p0, s.p2),
        PathSeg::Cubic(s) => (s.p0, s.p3),
    }
}

/// Return the boolean sweep tolerance in document units for clipping `path` to `outline`.
/// The tolerance is 64 times `f64::EPSILON` times the largest absolute coordinate of either path,
/// with a minimum of 1e-6.
/// The sweep moves an anchor by less than this tolerance when it levels nearby points.
pub(super) fn clip_shift(outline: &BezPath, path: &PathData) -> f64 {
    let reach = |r: Rect| r.x0.abs().max(r.x1.abs()).max(r.y0.abs()).max(r.y1.abs());
    let magnitude = reach(outline.control_box()).max(path.control_bounds().map_or(0.0, reach));
    (magnitude * f64::EPSILON * 64.0).max(1e-6)
}

/// A grid line and the directed interval of a straight edge along it. `slack` (in cells) is how far
/// clipping may have moved the edge off its grid line.
fn on_side(segment: PathSeg, grid: Affine, edge: usize, slack: f64) -> Option<((bool, i64), Side)> {
    let (start, end) = ends(segment);
    let (start, end) = (grid * start, grid * end);
    let magnitude = start.x.abs().max(start.y.abs()).max(end.x.abs()).max(end.y.abs());
    // Rotating back to the grid can lose precision from either coordinate.
    let strict_tolerance = (4.0 * f64::EPSILON * magnitude).clamp(TOLERANCE, 0.125);
    let tolerance = strict_tolerance.max(slack).min(0.125);
    let (vertical, fixed_start, fixed_end, from, to) = if (end.x - start.x).abs() <= tolerance {
        (true, start.x, end.x, start.y, end.y)
    } else if (end.y - start.y).abs() <= tolerance {
        (false, start.y, end.y, start.x, end.x)
    } else {
        return None;
    };
    let grid_line = fixed_start.round();
    let start_shift = (fixed_start - grid_line).abs();
    let end_shift = (fixed_end - grid_line).abs();
    if start_shift > tolerance || (slack > 0.0 && end_shift > tolerance) || (to - from).abs() <= tolerance {
        return None;
    }
    let on_line = |p: Point, tolerance: f64| {
        let p = grid * p;
        let (fixed, along) = if vertical { (p.x, p.y) } else { (p.y, p.x) };
        (fixed - grid_line).abs() <= tolerance && (from.min(to)..=from.max(to)).contains(&along)
    };
    let controls_on_line = |tolerance| match segment {
        PathSeg::Line(_) => true,
        PathSeg::Quad(s) => on_line(s.p1, tolerance),
        PathSeg::Cubic(s) => on_line(s.p1, tolerance) && on_line(s.p2, tolerance),
    };
    let on_grid_line = start_shift <= strict_tolerance && end_shift <= strict_tolerance && controls_on_line(strict_tolerance);
    controls_on_line(tolerance).then_some(((vertical, grid_line as i64), Side { edge, start: from, end: to, tolerance, on_grid_line }))
}

/// Compare each forward side with the reverse sides on the same grid line. A shorter side can
/// cover part of a longer one, for example where clipping cuts one of the two cells.
fn pair_sides(forward: &mut [Side], reverse: &mut [Side], slack: f64, mut pair: impl FnMut(Side, Side, f64, f64)) -> usize {
    for sides in [&mut *forward, &mut *reverse] {
        sides.sort_unstable_by(|a, b| a.range().0.total_cmp(&b.range().0));
        // Adjacent cells partition each side. If clipping left overlapping contours
        // in the same direction, keep that line intact instead of choosing a twin.
        if sides.windows(2).any(|w| w[0].range().1 > w[1].range().0 + w[0].tolerance.max(w[1].tolerance)) {
            return 0;
        }
    }
    let (mut i, mut j, mut comparisons) = (0, 0, 0);
    while let (Some(&a), Some(&b)) = (forward.get(i), reverse.get(j)) {
        comparisons += 1;
        let (al, ah) = a.range();
        let (bl, bh) = b.range();
        let (lo, hi) = (al.max(bl), ah.min(bh));
        let tolerance = a.tolerance.max(b.tolerance);
        if hi - lo > tolerance && (slack == 0.0 || a.on_grid_line || b.on_grid_line) {
            pair(a, b, lo, hi);
        }
        i += usize::from(ah <= bh + tolerance);
        j += usize::from(bh <= ah + tolerance);
    }
    comparisons
}

/// Remove opposite copies of a shared side and link their neighboring edges.
/// Point-only contact never splices paths, so touching dots keep their own contours. A side within
/// `slack` (in document units, [`clip_shift`]) of a grid line can pair with a side on that line.
pub(super) fn join(path: PathData, cell: f64, angle: f64, slack: f64) -> PathData {
    let grid = Affine::scale(cell.recip()) * Affine::rotate(-angle.to_radians());
    let slack = slack / cell;
    let mut originals = Vec::new();
    let mut sides: BTreeMap<_, (Vec<_>, Vec<_>)> = BTreeMap::new();
    for contour in &path.subpaths {
        let first = originals.len();
        for i in 0..contour.segment_count() {
            let curve = contour.segment(i);
            let segment = if contour.segment_is_line(i) { PathSeg::Line(Line::new(curve.p0, curve.p3)) } else { PathSeg::Cubic(curve) };
            let edge = originals.len();
            originals.push(Edge { segment, next: edge + 1, twin: NONE });
            if let Some((line, side)) = on_side(segment, grid, edge, slack) {
                let (forward, reverse) = sides.entry(line).or_default();
                let target = if side.start < side.end { forward } else { reverse };
                target.push(side);
            }
        }
        if originals.len() > first {
            let last = originals.len() - 1;
            originals[last].next = first;
        }
    }
    let mut cuts: Vec<Vec<Portion>> = vec![vec![]; originals.len()];
    let mut pair_count = 0;
    for (mut forward, mut reverse) in sides.into_values() {
        pair_sides(&mut forward, &mut reverse, slack, |a, b, lo, hi| {
            cuts[a.edge].push(a.portion(lo, hi, pair_count));
            cuts[b.edge].push(b.portion(lo, hi, pair_count));
            pair_count += 1;
        });
    }
    if pair_count == 0 {
        return path;
    }

    let mut edges = Vec::with_capacity(originals.len());
    let mut first_piece = Vec::with_capacity(originals.len());
    let mut twins = vec![NONE; pair_count];
    for (edge, mut cuts) in originals.iter().zip(cuts) {
        first_piece.push(edges.len());
        if cuts.is_empty() {
            edges.push(*edge);
            continue;
        }
        cuts.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
        let (start, end) = ends(edge.segment);
        let mut add = |from: f64, to: f64, pair: usize| {
            let segment = PathSeg::Line(Line::new(start.lerp(end, from), start.lerp(end, to)));
            let index = edges.len();
            let twin = if pair == NONE { NONE } else { std::mem::replace(&mut twins[pair], index) };
            if twin != NONE {
                edges[twin].twin = index;
            }
            edges.push(Edge { segment, next: index + 1, twin });
        };
        let mut from = 0.0;
        for Portion { start, end, pair } in cuts {
            if start > from {
                add(from, start, NONE);
            }
            add(start, end, pair);
            from = end;
        }
        if from < 1.0 {
            add(from, 1.0, NONE);
        }
    }
    for (i, edge) in originals.iter().enumerate() {
        let end = first_piece.get(i + 1).copied().unwrap_or(edges.len());
        edges[end - 1].next = first_piece[edge.next];
    }

    let mut joined = BezPath::new();
    let mut visited = vec![false; edges.len()];
    for (first, start) in edges.iter().enumerate() {
        if visited[first] || start.twin != NONE {
            continue;
        }
        joined.move_to(ends(start.segment).0);
        let mut current = first;
        loop {
            if visited[current] {
                if current != first {
                    return path;
                }
                break;
            }
            visited[current] = true;
            let edge = edges[current];
            current = if edge.twin == NONE {
                match edge.segment {
                    PathSeg::Line(s) => joined.line_to(s.p1),
                    PathSeg::Quad(s) => joined.quad_to(s.p1, s.p2),
                    PathSeg::Cubic(s) => joined.curve_to(s.p1, s.p2, s.p3),
                }
                edge.next
            } else {
                edges[edge.twin].next
            };
        }
        joined.close_path();
    }
    PathData::from_bezpath(&joined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, Shape, shapes};

    #[test]
    fn shifted_sides_preserve_a_gap_across_the_grid_line() {
        let a = shapes::rectangle(Rect::new(0.0, 0.0, 1.0 - 1.5e-6, 1.0));
        let b = shapes::rectangle(Rect::new(1.0 + 1.5e-6, 0.0, 2.0, 1.0));
        let path = PathData::new([a, b].into_iter().flat_map(|p| p.subpaths).collect());
        let area = path.to_bezpath().area();
        let joined = join(path, 1.0, 0.0, 2e-6);
        assert_eq!(joined.subpaths.len(), 2);
        assert!((joined.to_bezpath().area() - area).abs() < 1e-8);
    }

    #[test]
    fn shifted_side_joins_a_side_on_the_grid_line() {
        let a = shapes::rectangle(Rect::new(0.0, 0.0, 1.0 - 5e-7, 1.0));
        let b = shapes::rectangle(Rect::new(1.0, 0.0, 2.0, 1.0));
        let path = PathData::new([a, b].into_iter().flat_map(|p| p.subpaths).collect());
        assert_eq!(join(path, 1.0, 0.0, 1e-6).subpaths.len(), 1);
    }

    #[test]
    fn partial_shared_side_leaves_the_exposed_edge() {
        let a = shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
        let b = shapes::rectangle(Rect::new(1.0, 0.25, 2.0, 0.75));
        let path = PathData::new([a, b].into_iter().flat_map(|p| p.subpaths).collect());
        let area = path.to_bezpath().area();
        let joined = join(path, 1.0, 0.0, 0.0);
        assert_eq!(joined.subpaths.len(), 1);
        assert!((joined.to_bezpath().area() - area).abs() < 1e-8);
        let side_length = joined
            .to_bezpath()
            .segments()
            .filter_map(|s| match s {
                PathSeg::Line(s) if s.p0.x == 1.0 && s.p1.x == 1.0 => Some((s.p1.y - s.p0.y).abs()),
                _ => None,
            })
            .sum::<f64>();
        assert!((side_length - 0.5).abs() < 1e-8, "{side_length}");
    }

    #[test]
    fn rotated_cells_far_from_the_origin_share_an_outline() {
        let cell = 72.0 / 298.614;
        let angle: f64 = 79.093;
        let rot = Affine::rotate(angle.to_radians());
        let (i, j) = (54_926_708.0, -39_743_769.0);
        let center = |i, j| rot * Point::new((i + 0.5) * cell, (j + 0.5) * cell);
        let origin = center(i, j);
        let square = |i, j| {
            let half = cell * 0.5;
            let place = Affine::translate(center(i, j).to_vec2()) * rot;
            shapes::rectangle(Rect::new(-half, -half, half, half)).transformed(place)
        };
        let a = square(i, j);
        let b = square(i + 1.0, j);
        let path = PathData::new([a.clone(), b].into_iter().flat_map(|p| p.subpaths).collect());
        let local = Affine::translate(-origin.to_vec2());
        let area = path.transformed(local).to_bezpath().area();
        let joined = join(path, cell, angle, 0.0);
        assert_eq!(joined.subpaths.len(), 1);
        assert!((joined.transformed(local).to_bezpath().area() - area).abs() < 1e-8);

        let corner = square(i + 1.0, j + 1.0);
        let path = PathData::new([a, corner].into_iter().flat_map(|p| p.subpaths).collect());
        assert_eq!(join(path, cell, angle, 0.0).subpaths.len(), 2);
    }

    #[test]
    fn side_pairing_scans_dense_rows_once_after_sorting() {
        let width = 30_000;
        let mut forward: Vec<_> = (0..width)
            .rev()
            .map(|edge| Side { edge, start: edge as f64, end: edge as f64 + 0.75, tolerance: TOLERANCE, on_grid_line: true })
            .collect();
        let mut reverse: Vec<_> = (0..width)
            .map(|edge| Side { edge, start: edge as f64 + 0.5, end: edge as f64 + 0.25, tolerance: TOLERANCE, on_grid_line: true })
            .collect();
        let mut paired = 0;
        let comparisons = pair_sides(&mut forward, &mut reverse, 0.0, |a, b, _, _| {
            assert_eq!(a.edge, b.edge);
            paired += 1;
        });
        assert_eq!(paired, width);
        assert!(comparisons < forward.len() + reverse.len(), "{comparisons} interval comparisons");
    }
}
