//! Path Precision Tools' commands: each one undo step, bad params refused, and the tools' gestures
//! through the session.

use crate::Session;
use craft_geom::{PathData, Point, SubPath};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::BTreeSet;
use vectorcraft_doc::NodeId;

include!("../../../tests/support/cmd/addons/pathtools/tests.rs");

/// The next of a fixed run of numbers from 0 to 1, so a random case is the same on every run.
fn next_unit(seed: &mut u64) -> f64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 11) as f64 / (1u64 << 53) as f64
}

#[test]
fn the_brush_index_covers_the_same_points_as_testing_every_segment() {
    let mut seed = 7;
    // A wandering stroke of short steps, as a drag makes, with its pressure changing.
    let mut pts: Vec<(Point, f64)> = vec![];
    let mut p = Point::new(200.0, 150.0);
    for _ in 0..300 {
        p = Point::new(p.x + next_unit(&mut seed) * 20.0 - 10.0, p.y + next_unit(&mut seed) * 20.0 - 10.0);
        pts.push((p, 2.0 + next_unit(&mut seed) * 12.0));
    }
    let probes: Vec<_> = (0..5000).map(|_| Point::new(next_unit(&mut seed) * 440.0 - 20.0, next_unit(&mut seed) * 340.0 - 20.0)).collect();
    let brush = super::Brush::new(&pts, (probes.len(), probes.iter().copied())).unwrap();
    let every = |q: Point| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    let (mut hits, mut misses, mut tests) = (0, 0, 0);
    for q in probes {
        let covered = every(q);
        assert_eq!(brush.covers(q, &mut tests), covered, "{q:?}");
        if covered { hits += 1 } else { misses += 1 }
    }
    assert!(hits > 100 && misses > 100, "{hits} hits, {misses} misses");
    // The index leaves out most segments for each point: testing every one would take 5000 × 299.
    assert!(tests < 5000 * 299 / 10, "{tests}");
    // A lone point is a brush of its own radius.
    let (hit, miss) = (Point::new(14.0, 10.0), Point::new(16.0, 10.0));
    let dot = super::Brush::new(&[(Point::new(10.0, 10.0), 5.0)], (2, [hit, miss].into_iter())).unwrap();
    assert!(dot.covers(hit, &mut tests) && !dot.covers(miss, &mut tests));
    let origin = Point::new(0.0, 0.0);
    assert!(!super::Brush::new(&[], (1, std::iter::once(origin))).unwrap().covers(origin, &mut tests));
}

#[test]
fn a_short_stroke_builds_no_sub_grid() {
    let a = (Point::new(0.0, 0.0), 1.0);
    let b = (Point::new(10.0, 10.0), 1.0);
    let read = std::cell::Cell::new(0);
    let anchors = (0..1024).map(|i| {
        read.set(read.get() + 1);
        let x = f64::from(i) / 128.0;
        Point::new(x, x)
    });
    let brush = super::Brush::new(&[a, b], (anchors.len(), anchors)).unwrap();
    assert_eq!(read.get(), 0);
    assert!(!brush.grid.cells.is_empty());
    assert_eq!(brush.grid.cells.iter().filter(|cell| cell.subgrid.is_some()).count(), 0);

    let (hit, miss) = (Point::new(5.0, 5.0), Point::new(0.0, 10.0));
    let mut tests = 0;
    for q in [hit, miss] {
        assert!(brush.grid.contains(q));
        assert_eq!(brush.covers(q, &mut tests), super::segment_covers(a, b, q), "{q:?}");
    }
}

#[test]
fn a_retraced_stroke_skips_anchor_reads_when_every_box_covers_its_cells() {
    let a = (Point::new(0.0, 0.0), 1.0);
    let b = (Point::new(10.0, 10.0), 1.0);
    let pts: Vec<_> = [a, b].into_iter().cycle().take(super::BrushGrid::SUBDIVIDE + 2).collect();
    let read = std::cell::Cell::new(0);
    let anchors = (0..100_000)
        .map(|i| {
            let x = f64::from(i) / 10_000.0;
            Point::new(x, x)
        })
        .inspect(|_| read.set(read.get() + 1));
    let count = anchors.len();
    let brush = super::Brush::new(&pts, (count, anchors)).unwrap();
    assert_eq!(read.get(), 0);
    assert!(brush.grid.cells.iter().any(|cell| cell.segments.len() > super::BrushGrid::SUBDIVIDE));
    assert_eq!(brush.grid.cells.iter().filter(|cell| cell.subgrid.is_some()).count(), 0);

    let (hit, miss) = (Point::new(5.0, 5.0), Point::new(0.0, 10.0));
    let every = |q| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    let mut tests = 0;
    assert!(every(hit) && !every(miss));
    for q in [hit, miss] {
        assert!(brush.grid.contains(q));
        assert_eq!(brush.covers(q, &mut tests), every(q), "{q:?}");
    }
}

#[test]
fn a_nearly_retraced_stroke_only_counts_anchors_when_no_split_helps() {
    let a = (Point::new(0.0, 0.0), 1.0);
    let b = (Point::new(10.0, 10.0), 1.0);
    let mut pts: Vec<_> = [a, b].into_iter().cycle().take(66).collect();
    // The final pass ends 0.01 pt short on each axis, so its box misses the top grid's lower bounds.
    // The top grid and each proposed sub-grid coarsen to four cells per side. The sub-cells are
    // about 0.75 pt wide, so the shortened box still overlaps every sub-cell.
    pts.push((Point::new(0.01, 0.01), 1.0));
    let read = Cell::new(0);
    // The shortened box overlaps the first top cell, where these anchors are outside the first segment's brush radius.
    let anchors = (0..100_000).map(|i| Point::new(f64::from(i) / 1_000_000.0, 1.75)).inspect(|_| read.set(read.get() + 1));
    let count = anchors.len();
    let brush = super::Brush::new(&pts, (count, anchors)).unwrap();
    assert_eq!(read.get(), count);
    assert!(brush.grid.cells.iter().any(|cell| cell.segments.len() > super::BrushGrid::SUBDIVIDE));
    assert_eq!(brush.grid.cells.iter().filter(|cell| cell.subgrid.is_some()).count(), 0);

    let (hit, miss) = (Point::new(5.0, 5.0), Point::new(0.0, 10.0));
    let every = |q| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    let mut tests = 0;
    assert!(every(hit) && !every(miss));
    for q in [hit, miss] {
        assert!(brush.grid.contains(q));
        assert_eq!(brush.covers(q, &mut tests), every(q), "{q:?}");
    }
}

#[test]
fn anchors_the_first_segment_covers_are_not_buffered() {
    let pts: Vec<_> = packed_stroke_with_a_long_sweep((100_000.0, 100_000.0)).into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let anchors = (0..12_000).map(|i| Point::new(f64::from(i) / 120_000.0, 0.02));
    let read = Cell::new(0);
    let counted = anchors.clone().inspect(|_| read.set(read.get() + 1));
    let brush = super::Brush::new(&pts, (anchors.len(), counted)).unwrap();
    assert_eq!(read.get(), anchors.len());
    assert!(!brush.grid.cells.is_empty());
    assert!(brush.grid.cells.iter().all(|cell| cell.subgrid.is_none()));

    for q in anchors {
        assert!(brush.grid.at(q).unwrap().segments.len() > super::BrushGrid::SUBDIVIDE);
        let mut tests = 0;
        assert!(brush.covers(q, &mut tests), "{q:?}");
        assert_eq!(tests, 1, "{q:?}");
    }
}

#[test]
fn a_small_selection_plans_no_sub_grid() {
    let pts: Vec<_> = packed_stroke_with_a_long_sweep((100_000.0, 100_000.0)).into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let (hit, miss) = (Point::new(0.0, 0.0), Point::new(20.0, 500.0));
    let read = Cell::new(false);
    let anchors = std::iter::once(hit).inspect(|_| read.set(true));
    let brush = super::Brush::new(&pts, (1, anchors)).unwrap();
    assert!(!read.get());
    assert!(brush.grid.at(hit).unwrap().segments.len() > super::BrushGrid::SUBDIVIDE);
    assert!(!brush.grid.cells.is_empty());
    assert!(brush.grid.cells.iter().all(|cell| cell.subgrid.is_none()));

    let every = |q| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    assert!(every(hit) && !every(miss));
    let mut tests = 0;
    for q in [hit, miss] {
        assert!(brush.grid.contains(q));
        assert_eq!(brush.covers(q, &mut tests), every(q), "{q:?}");
    }
}

#[test]
fn a_discarded_layout_does_not_use_up_the_planning_budget() {
    // The retrace stays in the first top cell and overlaps every cell of its coarsened layout.
    let retrace = [(0.0, 0.0), (790.0, 790.0)].into_iter().cycle().take(4_001);
    let packed = packed_stroke_with_a_long_sweep((99_000.0, 99_000.0)).into_iter().map(|(x, y)| (x + 1_000.0, y + 1_000.0));
    let pts: Vec<_> = retrace.chain(packed).map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    // The discarded layout lists 64,016 entries, more than the 50,233 available for these anchors.
    let (first, packed) = (Point::new(0.0, 1.0), Point::new(1_000.0, 1_000.0));
    let beside = anchors_beside_the_packed_steps().into_iter().take(499).map(|(x, y)| Point::new(x + 1_000.0, y + 1_000.0));
    let anchors = std::iter::repeat_n(first, 501).chain(beside.clone());
    let brush = super::Brush::new(&pts, (1_000, anchors)).unwrap();

    let packed_index = brush.grid.index(packed);
    assert!(brush.grid.index(first) < packed_index);
    assert!(brush.grid.at(first).unwrap().subgrid.is_none());
    assert!(brush.grid.at(packed).unwrap().subgrid.is_some());

    for q in beside {
        assert_eq!(brush.grid.index(q), packed_index);
        let covered = pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
        assert!(!covered, "{q:?}");
        let mut tests = 0;
        assert_eq!(brush.covers(q, &mut tests), covered, "{q:?}");
    }
}

#[test]
fn an_over_budget_layout_leaves_room_for_a_cheaper_cell() {
    let count = super::BrushGrid::SUBDIVIDE + 1;
    let mut boxes = vec![[0.1, 0.1, 0.2, 0.2]; count];
    boxes.extend(std::iter::repeat_n([10.1, 0.1, 19.9, 9.9], count - 1));
    boxes.push([10.1, 0.1, 10.2, 0.2]);
    boxes.extend(std::iter::repeat_n([20.1, 0.1, 20.2, 0.2], count));
    let mut grid = super::BrushGrid { bounds: [0.0, 0.0, 30.0, 10.0], cell: 10.0, cols: 3, rows: 1, cells: Vec::new() };
    grid.list(&boxes, 0..boxes.len());

    let (_, first) = grid.split_layout(&boxes, 0, usize::MAX).unwrap();
    let (_, expensive) = grid.split_layout(&boxes, 1, usize::MAX).unwrap();
    let (_, last) = grid.split_layout(&boxes, 2, usize::MAX).unwrap();
    assert!(expensive > first + last);
    for budget in [first + last, first + expensive - 1] {
        let layouts = super::BrushGrid::split_layouts(&boxes, budget, [(&grid, vec![3, 2, 1])]).unwrap().pop().unwrap();
        let cells: Vec<_> = layouts.iter().map(|(at, _)| *at).collect();
        assert_eq!(cells, [0, 2]);
    }
}

#[test]
fn an_empty_cell_does_not_use_up_the_planning_budget() {
    // The first cell has no anchors. Its layout would list 720,289 entries against a budget of 679,191.
    let retrace = [(0.0, 0.0), (100.0, 100.0)].into_iter().cycle().take(80_001);
    let packed = packed_stroke_with_a_long_sweep((198_650.0, 198_650.0)).into_iter().map(|(x, y)| (x + 1_350.0, y + 1_350.0));
    let pts: Vec<_> = retrace.chain(packed).map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let first = Point::new(0.0, 0.0);
    let packed = Point::new(1_350.0, 1_350.0);
    let beside: Vec<_> = anchors_beside_the_packed_steps().into_iter().step_by(100).map(|(x, y)| Point::new(x + 1_350.0, y + 1_350.0)).collect();
    assert_eq!(beside.len(), 120);
    let copies_per_position = 100;
    let total = copies_per_position * beside.len();
    let anchors = beside.iter().copied().cycle().take(total);
    let brush = super::Brush::new(&pts, (total, anchors)).unwrap();

    let packed_index = brush.grid.index(packed);
    assert!(brush.grid.index(first) < packed_index);
    assert!(brush.grid.at(first).unwrap().subgrid.is_none());
    assert!(brush.grid.at(packed).unwrap().subgrid.is_some());

    let mut tests = 0;
    for q in beside {
        assert!(brush.grid.contains(q));
        assert_eq!(brush.grid.index(q), packed_index);
        let covered = pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
        assert!(!covered, "{q:?}");
        assert_eq!(brush.covers(q, &mut tests), covered, "{q:?}");
    }
    assert!(copies_per_position * tests + total <= super::MAX_BRUSH_TESTS);
}

#[test]
fn the_brush_index_is_not_refined_where_no_anchor_is() {
    let pts: Vec<_> = packed_stroke_with_a_long_sweep((100_000.0, 100_000.0)).into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let beside = anchors_beside_the_packed_steps();
    let outside = beside.iter().map(|&(x, _)| Point::new(x, -500.0));
    let brush = super::Brush::new(&pts, (outside.len(), outside)).unwrap();
    assert!(!brush.grid.cells.is_empty());
    assert_eq!(brush.grid.cells.iter().filter(|cell| cell.subgrid.is_some()).count(), 0);

    assert!(!beside.is_empty());
    let inside = beside.iter().map(|&(x, y)| Point::new(x, y));
    let brush = super::Brush::new(&pts, (inside.len(), inside.clone())).unwrap();
    assert_eq!(inside.filter(|&q| brush.grid.at(q).unwrap().subgrid.is_some()).count(), beside.len());
}

#[test]
fn the_brush_index_refines_the_cluster_its_anchors_are_beside() {
    // The long sweep makes both clusters share a top cell.
    let mut xy = packed_stroke_with_a_long_sweep((40.0, 0.0));
    xy.extend((1..=10_000).map(|k| (40.0 + f64::from(k % 100) * 0.1, f64::from(k / 100) * 0.1)));
    xy.push((400_000.0, 400_000.0));
    let pts: Vec<_> = xy.into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    // These anchors sit above the second cluster and to the left of the diagonal sweep at that height.
    let anchors = (0..11_000).map(|k| Point::new(40.1 + f64::from(k) * 0.0001, 14.0));
    let brush = super::Brush::new(&pts, (anchors.len(), anchors.clone())).unwrap();

    let (first, second) = (Point::new(0.0, 0.0), Point::new(40.0, 0.0));
    assert_eq!(brush.grid.index(first), brush.grid.index(second));
    let subgrid = brush.grid.at(first).unwrap().subgrid.as_ref().unwrap();
    assert_ne!(subgrid.index(first), subgrid.index(second));
    let first_cell = subgrid.at(first).unwrap();
    assert!(first_cell.segments.len() > super::BrushGrid::SUBDIVIDE);
    assert!(first_cell.subgrid.is_none());
    assert!(subgrid.at(second).unwrap().subgrid.is_some());

    for q in anchors {
        assert_eq!(subgrid.index(q), subgrid.index(second));
        let mut tests = 0;
        assert!(!brush.covers(q, &mut tests), "{q:?}");
        assert!(tests <= 100, "{q:?}: {tests}");
    }
}

#[test]
fn the_brush_index_passes_over_packed_steps_away_from_an_anchor() {
    let pts: Vec<(Point, f64)> = packed_stroke_with_a_long_sweep((100_000.0, 100_000.0)).into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let every = |q: Point| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    let beside: Vec<Point> = anchors_beside_the_packed_steps().into_iter().map(|(x, y)| Point::new(x, y)).collect();
    let mut probes: Vec<Point> = (0..400).map(|k| Point::new(f64::from(k % 20) * 0.53, f64::from(k / 20) * 0.517)).collect();
    // The sweep runs from (0, 10) and passes (5000, 5009.5).
    probes.extend([Point::new(5000.0, 5009.53), Point::new(5000.0, 5009.7), Point::new(-0.04, 0.0), Point::new(-0.06, 0.0)]);
    let brush = super::Brush::new(&pts, (beside.len() + probes.len(), beside.iter().chain(&probes).copied())).unwrap();
    // The sub-grid puts these anchors in cells that list the long sweep and omit the packed steps.
    for &q in &beside {
        let mut tests = 0;
        assert!(!brush.covers(q, &mut tests), "{q:?}");
        assert!(tests <= 100, "{q:?}: {tests}");
    }
    let mut tests = 0;
    // On and among the packed steps, and along the sweep, the index agrees with testing every segment.
    assert!(every(Point::new(5000.0, 5009.53)) && !every(Point::new(5000.0, 5009.7)));
    let mut hits = 0;
    for q in probes.into_iter().chain(beside.iter().step_by(100).copied()) {
        let covered = every(q);
        assert_eq!(brush.covers(q, &mut tests), covered, "{q:?}");
        hits += usize::from(covered);
    }
    assert!(hits > 100, "{hits}");

    // The small anchor count leaves the cell holding the packed steps without a sub-grid.
    let packed = Point::new(0.0, 0.0);
    let probes = [packed, Point::new(20.0, 500.0), Point::new(5000.0, 5009.53), Point::new(5000.0, 5009.7)];
    let brush = super::Brush::new(&pts, (probes.len(), probes.into_iter())).unwrap();
    assert!(brush.grid.at(packed).unwrap().subgrid.is_none());
    for q in probes {
        let mut tests = 0;
        assert_eq!(brush.covers(q, &mut tests), every(q), "{q:?}");
    }
}

#[test]
fn the_brush_index_passes_over_packed_steps_beside_a_longer_sweep() {
    let pts: Vec<(Point, f64)> = packed_stroke_with_a_long_sweep((200_000.0, 200_000.0)).into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let every = |q: Point| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    let beside = anchors_beside_the_packed_steps();
    let beside_probes = beside.iter().map(|&(x, y)| Point::new(x, y));
    let deeper_probes = [0.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0].map(|x| Point::new(x, 12.0));
    let packed_probes = (0..400).map(|k| Point::new(f64::from(k % 20) * 0.53, f64::from(k / 20) * 0.517));
    // The sweep runs from (0, 10) and passes through (5000, 5009.75).
    let sweep_probes = [Point::new(5000.0, 5009.78), Point::new(5000.0, 5009.95)];
    let anchors = beside_probes.clone().chain(deeper_probes).chain(packed_probes.clone()).chain(sweep_probes);
    let brush = super::Brush::new(&pts, (beside.len() + deeper_probes.len() + packed_probes.len() + sweep_probes.len(), anchors)).unwrap();
    let mut tests = 0;
    for q in beside_probes {
        assert!(!brush.covers(q, &mut tests), "{q:?}");
    }
    assert!(tests <= 100 * beside.len(), "{tests}");

    // These misses share a first-level sub-grid cell with the packed steps and need deeper levels to skip them.
    for q in deeper_probes {
        assert!(!every(q), "{q:?}");
        let mut tests = 0;
        assert!(!brush.covers(q, &mut tests), "{q:?}");
        assert!(tests <= 100, "{q:?}: {tests}");
    }

    assert!(every(Point::new(5000.0, 5009.78)) && !every(Point::new(5000.0, 5009.95)));
    let mut hits = 0;
    for q in packed_probes.chain(sweep_probes) {
        let covered = every(q);
        assert_eq!(brush.covers(q, &mut tests), covered, "{q:?}");
        hits += usize::from(covered);
    }
    assert!(hits > 100, "{hits}");
}

#[test]
fn the_brush_index_passes_over_packed_steps_between_two_long_sweeps() {
    // The stroke makes packed steps at each end and sweeps out and back between them.
    // Sub-grid cells beside the packed steps omit the steps from their segment lists.
    let mut xy = packed_stroke_with_a_long_sweep((100_000.0, 100_000.0));
    xy.extend((0..=10_000).map(|k| (100_000.0 + f64::from(k % 100) * 0.1, 100_000.0 + f64::from(k / 100) * 0.1)));
    xy.push((0.0, 20.0));
    let pts: Vec<(Point, f64)> = xy.into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let every = |q: Point| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    let beside: Vec<Point> = anchors_beside_the_packed_steps().into_iter().map(|(x, y)| Point::new(x, y)).collect();
    let mut probes: Vec<Point> = (0..400).map(|k| Point::new(f64::from(k % 20) * 0.53, f64::from(k / 20) * 0.517)).collect();
    probes.extend((0..400).map(|k| Point::new(100_000.0 + f64::from(k % 20) * 0.53, 100_000.0 + f64::from(k / 20) * 0.517)));
    let brush = super::Brush::new(&pts, (beside.len() + probes.len(), beside.iter().chain(&probes).copied())).unwrap();
    for q in beside {
        let mut tests = 0;
        assert!(!brush.covers(q, &mut tests), "{q:?}");
        assert!(tests <= 100, "{q:?}: {tests}");
    }
    let mut tests = 0;
    let mut hits = 0;
    for q in probes {
        let covered = every(q);
        assert_eq!(brush.covers(q, &mut tests), covered, "{q:?}");
        hits += usize::from(covered);
    }
    assert!(hits > 200, "{hits}");
}

#[test]
fn the_brush_index_tries_segments_in_stroke_order_within_a_cell() {
    let mut pts = vec![(Point::new(10_000.0, 0.0), 10.0), (Point::new(0.0, 0.0), 0.05), (Point::new(0.0, 9.0), 10.0)];
    // The long sweep makes the top cell wide enough to extend past the retraced segments' boxes.
    // The cell holds thousands of those segments and splits because their boxes cover only part of it.
    // The hit probes are inside the retraced segments' boxes but only the first sweep covers them.
    pts.extend((0..50_000).map(|k| (Point::new(if k % 2 == 0 { 0.01 } else { 0.0 }, 9.0), 10.0)));
    let every = |q: Point| pts.windows(2).any(|w| matches!(w, [a, b] if super::segment_covers(*a, *b, q)));
    let probes = [(8.0, -0.04, true), (8.0, 0.0, true), (8.0, 0.04, true), (30.0, 15.0, false), (32.0, 12.0, false)];
    // Coincident anchors at the probes provide the full budget for subdivision.
    let anchors = probes.into_iter().cycle().take(pts.len()).map(|(x, y, _)| Point::new(x, y));
    let brush = super::Brush::new(&pts, (pts.len(), anchors)).unwrap();
    for (x, y, hit) in probes {
        let q = Point::new(x, y);
        assert!(brush.grid.at(q).unwrap().subgrid.is_some(), "{q:?}");
        if hit {
            assert!(brush.near(q).len() > 1000, "{q:?}");
        }
        let mut tests = 0;
        let covered = brush.covers(q, &mut tests);
        assert_eq!(covered, hit, "{q:?}");
        assert_eq!(covered, every(q), "{q:?}");
        assert!(tests <= 2, "{q:?}: {tests}");
    }
}

#[test]
fn a_stroke_that_would_test_too_many_anchors_is_refused() {
    let mut s = session();
    // Two subpaths of the first path and the second path each have 450 anchors. The first path
    // alone stays under the limit. Testing all three runs together goes over it.
    let zigzag = |from: i32| -> Vec<(f64, f64)> {
        (from..from + 450).map(|k| (100.0 + f64::from(k) * 0.05, if k % 2 == 0 { 100.0 } else { 200.0 })).collect()
    };
    let id = compound(&mut s, &[&zigzag(0), &zigzag(450)]);
    let other = line(&mut s, &zigzag(900), false);
    select(&mut s, &[id, other]);
    // The box of each of the 99,999 retraced segments contains every top cell, so the brush
    // keeps the top grid's lists.
    let scribble: Vec<Value> = (0..100_000).map(|k| if k % 2 == 0 { json!([100, 100]) } else { json!([200, 200]) }).collect();
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
    let err = s.execute("addon.pathtools.erase", &json!({"points": scribble, "diameter": 4, "plain": true})).unwrap_err();
    assert!(err.to_string().contains("passes over too many anchors"), "{err}");
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before, "the document changed");
    // Each segment the brush tries counts once. Cell lookups add nothing to the count.
    select(&mut s, &[id]);
    s.execute("addon.pathtools.erase", &json!({"points": scribble, "diameter": 4, "plain": true})).unwrap();
    let after = path(&s, id).anchor_count();
    assert!(after < 900, "{after}");
    assert_eq!(path(&s, other).anchor_count(), 450);
    // A short stroke along the anchors at y = 100 still erases. The diagonal scribble passed
    // close to those anchors only near its start.
    s.execute("addon.pathtools.erase", &json!({"points": [[100, 100], [200, 100]], "diameter": 4, "plain": true})).unwrap();
    assert!(path(&s, id).anchor_count() < after);
}

#[test]
fn a_cancel_stops_the_brush_index_while_it_is_built() {
    let pts: Vec<_> = packed_stroke_with_a_long_sweep((100_000.0, 100_000.0)).into_iter().map(|(x, y)| (Point::new(x, y), 0.05)).collect();
    let anchors = pts.iter().map(|&(p, _)| p);
    let brush = super::Brush::new(&pts, (anchors.len(), anchors.clone())).unwrap();
    let packed_anchor = Point::new(0.0, 0.0);
    assert!(brush.grid.at(packed_anchor).unwrap().subgrid.is_some());

    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let result = vectorcraft_doc::cancel::scope(&token, None, || super::Brush::new(&pts, (anchors.len(), anchors)));
    assert!(matches!(result, Err(crate::EngineError::Cancelled)));

    let token = vectorcraft_doc::cancel::CancelToken::new();
    let anchors_read = Cell::new(0usize);
    let anchor_count = super::CANCEL_EVERY + 2;
    let anchors = std::iter::repeat_n(packed_anchor, anchor_count).inspect(|_| {
        anchors_read.set(anchors_read.get() + 1);
        // The first checkpoint runs after the iterator yields its first anchor.
        if anchors_read.get() == 2 {
            token.cancel();
        }
    });
    let result = vectorcraft_doc::cancel::scope(&token, None, || super::Brush::new(&pts, (anchor_count, anchors)));
    assert!(matches!(result, Err(crate::EngineError::Cancelled)));
    assert!(anchors_read.get() <= super::CANCEL_EVERY + 1, "Read {} of {anchor_count} anchors.", anchors_read.get());
}

/// A selected path with an open polyline subpath through each of `subs`; an empty list makes an
/// empty subpath.
fn compound(s: &mut Session, subs: &[&[(f64, f64)]]) -> NodeId {
    let id = line(s, &[(0.0, 0.0), (1.0, 0.0)], false);
    let pd =
        PathData::new(subs.iter().map(|pts| SubPath::polyline(&pts.iter().map(|&(x, y)| Point::new(x, y)).collect::<Vec<_>>(), false)).collect());
    s.edit("Test", |d, _| {
        super::set_path(d, id, pd);
        Ok(())
    })
    .unwrap();
    select(s, &[id]);
    id
}

/// The anchor points of each subpath of `pd`, rounded to a millionth.
fn points(pd: &PathData) -> Vec<Vec<(f64, f64)>> {
    let r = |v: f64| (v * 1e6).round() / 1e6;
    pd.subpaths.iter().map(|sp| sp.anchors.iter().map(|a| (r(a.p.x), r(a.p.y))).collect()).collect()
}

/// A path's subpaths: A (0), an empty one (1), C (2) and D (3, the last).
const SUBS: [&[(f64, f64)]; 4] =
    [&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)], &[], &[(0.0, 50.0), (100.0, 50.0)], &[(0.0, 100.0), (100.0, 100.0), (200.0, 100.0)]];

/// Direct-select `segments` of `id` and the anchors `anchors`.
fn select_segments(s: &mut Session, id: NodeId, anchors: &[(usize, usize)], segments: &[(usize, usize)]) {
    s.select(|_, sel| {
        sel.set([id]);
        sel.anchors.insert(id, anchors.iter().copied().collect());
        sel.segments.insert(id, segments.iter().copied().collect());
    })
    .unwrap();
}

#[test]
fn picked_segments_reads_only_its_own_subpath() {
    let set: BTreeSet<(usize, usize)> = [(0, 0), (0, 2), (1, 1), (3, 0), (3, 1)].into();
    let sp = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(2.0, 0.0), Point::new(3.0, 0.0)], false);
    let all: BTreeSet<usize> = (0..4).collect();
    let picked = |si| super::picked_segments(Some(&set), si, &sp, &all).into_iter().collect::<Vec<_>>();
    assert_eq!([picked(0), picked(1), picked(2), picked(3), picked(4)], [vec![0, 2], vec![1], vec![], vec![0, 1], vec![]]);
    // Without direct-selected segments, the segments between two selected anchors.
    let anchors: BTreeSet<usize> = [0, 1, 3].into();
    for none in [None, Some(&BTreeSet::new())] {
        assert_eq!(super::picked_segments(none, 0, &sp, &anchors).into_iter().collect::<Vec<_>>(), [0]);
    }
}

#[test]
fn places_by_subpath_keeps_the_order_and_leaves_out_missing_subpaths() {
    let on = [(3, 1, 0.75), (0, 0, 0.5), (3, 1, 0.25), (7, 0, 0.5), (0, 1, 0.1), (3, 0, 0.5), (0, 0, 0.2)];
    let by_sub = super::places_by_subpath(&on, 4);
    assert_eq!(by_sub, [vec![(0, 0.5), (1, 0.1), (0, 0.2)], vec![], vec![], vec![(1, 0.75), (1, 0.25), (0, 0.5)]]);
    // The same places as filtering the whole list for each subpath.
    for (si, here) in by_sub.iter().enumerate() {
        let filtered: Vec<(usize, f64)> = on.iter().filter(|(s, ..)| *s == si).map(|&(_, seg, t)| (seg, t)).collect();
        assert_eq!(*here, filtered);
    }
    assert!(super::places_by_subpath(&on, 0).is_empty());
}

#[test]
fn add_points_adds_to_the_selected_segments_of_each_subpath() {
    let mut s = session();
    let c = compound(&mut s, &SUBS);
    let before = path(&s, c);
    // The first segment of A and the second of D; a segment of C without its anchors selected.
    select_segments(&mut s, c, &[(0, 0), (0, 1), (0, 2), (3, 0), (3, 1), (3, 2)], &[(0, 0), (2, 0), (3, 1)]);
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.addPoints", &json!({})).unwrap()["added"], json!(2));
    let want = vec![
        vec![(0.0, 0.0), (50.0, 0.0), (100.0, 0.0), (200.0, 0.0)],
        vec![],
        vec![(0.0, 50.0), (100.0, 50.0)],
        vec![(0.0, 100.0), (100.0, 100.0), (150.0, 100.0), (200.0, 100.0)],
    ];
    let after = path(&s, c);
    assert_eq!(points(&after), want);
    assert_eq!(steps(&s), n + 1);
    let st = s.doc().unwrap();
    assert_eq!((st.selection.objects.clone(), st.selection.anchors.get(&c), st.selection.segments.get(&c)), (vec![c], None, None));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, c), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(path(&s, c), after);
    // Without selected segments: those between two selected anchors, here on the last subpath only.
    for segments in [None, Some(BTreeSet::new())] {
        s.execute("edit.undo", &json!({})).unwrap();
        s.select(|_, sel| {
            sel.set([c]);
            sel.anchors.insert(c, [(0, 0), (3, 1), (3, 2)].into());
            sel.segments.remove(&c);
            if let Some(set) = segments.clone() {
                sel.segments.insert(c, set);
            }
        })
        .unwrap();
        assert_eq!(s.execute("addon.pathtools.addPoints", &json!({})).unwrap()["added"], json!(1));
        assert_eq!(
            points(&path(&s, c)),
            [points(&before)[..3].to_vec(), vec![vec![(0.0, 100.0), (100.0, 100.0), (150.0, 100.0), (200.0, 100.0)]]].concat()
        );
    }
}

#[test]
fn crossings_add_anchors_on_each_subpath_of_a_compound_path() {
    let mut s = session();
    // A and the last subpath cross both lines; the empty subpath and C, which ends short of them, do not.
    let c = compound(&mut s, &[&[(0.0, 50.0), (200.0, 50.0)], &[], &[(0.0, 150.0), (40.0, 150.0)], &[(0.0, 250.0), (400.0, 250.0)]]);
    let q = line(&mut s, &[(100.0, 0.0), (100.0, 300.0)], false);
    let r = line(&mut s, &[(150.0, 0.0), (150.0, 300.0)], false);
    select(&mut s, &[c, q, r]);
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.crossings", &json!({})).unwrap()["crossings"], json!(8));
    let want = vec![
        vec![(0.0, 50.0), (100.0, 50.0), (150.0, 50.0), (200.0, 50.0)],
        vec![],
        vec![(0.0, 150.0), (40.0, 150.0)],
        vec![(0.0, 250.0), (100.0, 250.0), (150.0, 250.0), (400.0, 250.0)],
    ];
    assert_eq!(points(&path(&s, c)), want);
    assert_eq!(points(&path(&s, q)), [vec![(100.0, 0.0), (100.0, 50.0), (100.0, 250.0), (100.0, 300.0)]]);
    assert_eq!(steps(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    // Cut: the compound path keeps its pieces as subpaths, in order; each line becomes three paths.
    let out = ids(&s.execute("addon.pathtools.crossings", &json!({"cut": true})).unwrap());
    assert_eq!(out.len(), 7);
    assert_eq!(out[0], c);
    let pieces = vec![
        vec![(0.0, 50.0), (100.0, 50.0)],
        vec![(100.0, 50.0), (150.0, 50.0)],
        vec![(150.0, 50.0), (200.0, 50.0)],
        vec![],
        vec![(0.0, 150.0), (40.0, 150.0)],
        vec![(0.0, 250.0), (100.0, 250.0)],
        vec![(100.0, 250.0), (150.0, 250.0)],
        vec![(150.0, 250.0), (400.0, 250.0)],
    ];
    assert_eq!(points(&path(&s, c)), pieces);
    let qs: Vec<Vec<Vec<(f64, f64)>>> = out[1..4].iter().map(|id| points(&path(&s, *id))).collect();
    assert_eq!(qs, [[vec![(100.0, 0.0), (100.0, 50.0)]], [vec![(100.0, 50.0), (100.0, 250.0)]], [vec![(100.0, 250.0), (100.0, 300.0)]]]);
    assert_eq!(steps(&s), n + 1);
}

#[test]
fn divide_into_dashes_divides_the_selected_segments_of_each_subpath() {
    let mut s = session();
    let c = compound(&mut s, &SUBS);
    let before = path(&s, c);
    // The first segment of A and the second of D; a segment of C without its anchors selected.
    select_segments(&mut s, c, &[(0, 0), (0, 1), (0, 2), (3, 0), (3, 1), (3, 2)], &[(0, 0), (2, 0), (3, 1)]);
    let n = steps(&s);
    let r = s.execute("addon.pathtools.divideDashes", &json!({"dash": 25})).unwrap();
    assert_eq!(steps(&s), n + 1);
    assert_eq!(r["dashes"], json!(8));
    let made: Vec<Vec<Vec<(f64, f64)>>> = ids(&r).iter().map(|id| points(&path(&s, *id))).collect();
    let piece = |x0: f64, x1: f64, y: f64| vec![vec![(x0, y), (x1, y)]];
    let mut want = vec![vec![vec![], vec![(0.0, 50.0), (100.0, 50.0)]]];
    want.extend([(0.0, 25.0), (25.0, 50.0), (50.0, 75.0), (75.0, 100.0)].map(|(a, b)| piece(a, b, 0.0)));
    want.push(vec![vec![(100.0, 0.0), (200.0, 0.0)]]);
    want.push(vec![vec![(0.0, 100.0), (100.0, 100.0)]]);
    want.extend([(100.0, 125.0), (125.0, 150.0), (150.0, 175.0), (175.0, 200.0)].map(|(a, b)| piece(a, b, 100.0)));
    assert_eq!(made, want, "what stays of the path, then each subpath's pieces in order");
    assert_eq!(s.doc().unwrap().selection.objects, ids(&r));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, c), before);
    // With no segments selected: those between two selected anchors, here on the last subpath only.
    select_segments(&mut s, c, &[(0, 0), (3, 1), (3, 2)], &[]);
    let r = s.execute("addon.pathtools.divideDashes", &json!({"dash": 25})).unwrap();
    assert_eq!((ids(&r).len(), r["dashes"].clone()), (6, json!(4)));
    assert_eq!(points(&path(&s, ids(&r)[0])), points(&before)[..3]);
}
