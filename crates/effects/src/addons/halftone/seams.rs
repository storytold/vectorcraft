//! Join ink along the sides shared by adjacent halftone cells.

use std::collections::BTreeMap;

use craft_geom::kurbo::{Line, PathSeg};
use craft_geom::{Affine, BezPath, PathData, Point};

// Screen coordinates are measured in cells. Allow for rotating the original paths back to the grid.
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
}

impl Side {
    fn range(self) -> (f64, f64) {
        (self.start.min(self.end), self.start.max(self.end))
    }

    fn portion(self, lo: f64, hi: f64, pair: usize) -> Portion {
        let (first, last) = if self.start < self.end { (lo, hi) } else { (hi, lo) };
        let at = |v: f64| {
            if (v - self.start).abs() <= TOLERANCE {
                0.0
            } else if (v - self.end).abs() <= TOLERANCE {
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

/// A grid line and the directed interval of a straight edge along it.
fn on_side(segment: PathSeg, grid: Affine) -> Option<((bool, i64), (f64, f64))> {
    let (start, end) = ends(segment);
    let (start, end) = (grid * start, grid * end);
    let (vertical, fixed, from, to) = if (end.x - start.x).abs() <= TOLERANCE {
        (true, start.x, start.y, end.y)
    } else if (end.y - start.y).abs() <= TOLERANCE {
        (false, start.y, start.x, end.x)
    } else {
        return None;
    };
    let grid_line = fixed.round();
    if (fixed - grid_line).abs() > TOLERANCE || (to - from).abs() <= TOLERANCE {
        return None;
    }
    let on_line = |p: Point| {
        let p = grid * p;
        let (fixed, along) = if vertical { (p.x, p.y) } else { (p.y, p.x) };
        (fixed - grid_line).abs() <= TOLERANCE && (from.min(to)..=from.max(to)).contains(&along)
    };
    let straight = match segment {
        PathSeg::Line(_) => true,
        PathSeg::Quad(s) => on_line(s.p1),
        PathSeg::Cubic(s) => on_line(s.p1) && on_line(s.p2),
    };
    straight.then_some(((vertical, grid_line as i64), (from, to)))
}

/// Compare each forward side with the reverse sides on the same grid line. A shorter side can
/// cover part of a longer one, for example where clipping cuts one of the two cells.
fn pair_sides(forward: &mut [Side], reverse: &mut [Side], mut pair: impl FnMut(Side, Side, f64, f64)) -> usize {
    for sides in [&mut *forward, &mut *reverse] {
        sides.sort_unstable_by(|a, b| a.range().0.total_cmp(&b.range().0));
        // Adjacent cells partition each side. If clipping left overlapping contours
        // in the same direction, keep that line intact instead of choosing a twin.
        if sides.windows(2).any(|w| w[0].range().1 > w[1].range().0 + TOLERANCE) {
            return 0;
        }
    }
    let (mut i, mut j, mut comparisons) = (0, 0, 0);
    while let (Some(&a), Some(&b)) = (forward.get(i), reverse.get(j)) {
        comparisons += 1;
        let (al, ah) = a.range();
        let (bl, bh) = b.range();
        let (lo, hi) = (al.max(bl), ah.min(bh));
        if hi - lo > TOLERANCE {
            pair(a, b, lo, hi);
        }
        i += usize::from(ah <= bh + TOLERANCE);
        j += usize::from(bh <= ah + TOLERANCE);
    }
    comparisons
}

/// Remove opposite copies of a shared side and link their neighboring edges.
/// Point-only contact never splices paths, so touching dots keep their own contours.
pub(super) fn join(path: PathData, cell: f64, angle: f64) -> PathData {
    let grid = Affine::scale(cell.recip()) * Affine::rotate(-angle.to_radians());
    let mut originals = Vec::new();
    let mut sides: BTreeMap<_, (Vec<_>, Vec<_>)> = BTreeMap::new();
    for contour in &path.subpaths {
        let first = originals.len();
        for i in 0..contour.segment_count() {
            let curve = contour.segment(i);
            let segment = if contour.segment_is_line(i) { PathSeg::Line(Line::new(curve.p0, curve.p3)) } else { PathSeg::Cubic(curve) };
            let edge = originals.len();
            originals.push(Edge { segment, next: edge + 1, twin: NONE });
            if let Some((line, (start, end))) = on_side(segment, grid) {
                let (forward, reverse) = sides.entry(line).or_default();
                let target = if start < end { forward } else { reverse };
                target.push(Side { edge, start, end });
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
        pair_sides(&mut forward, &mut reverse, |a, b, lo, hi| {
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
    fn partial_shared_side_leaves_the_exposed_edge() {
        let a = shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
        let b = shapes::rectangle(Rect::new(1.0, 0.25, 2.0, 0.75));
        let path = PathData::new([a, b].into_iter().flat_map(|p| p.subpaths).collect());
        let area = path.to_bezpath().area();
        let joined = join(path, 1.0, 0.0);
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
    fn side_pairing_scans_dense_rows_once_after_sorting() {
        let width = 30_000;
        let mut forward: Vec<_> = (0..width).rev().map(|edge| Side { edge, start: edge as f64, end: edge as f64 + 0.75 }).collect();
        let mut reverse: Vec<_> = (0..width).map(|edge| Side { edge, start: edge as f64 + 0.5, end: edge as f64 + 0.25 }).collect();
        let mut paired = 0;
        let comparisons = pair_sides(&mut forward, &mut reverse, |a, b, _, _| {
            assert_eq!(a.edge, b.edge);
            paired += 1;
        });
        assert_eq!(paired, width);
        assert!(comparisons < forward.len() + reverse.len(), "{comparisons} interval comparisons");
    }
}
