//! The filled area that a centerline is traced from.

use craft_geom::kurbo::{self, PathEl};
use craft_geom::{Affine, FillRule, PathData, Point};
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::bad;

use crate::pathtools::centerline::COMMAND;

/// The most crossings of outline edges with rows of cells in one command.
pub(super) const MAX_CROSSINGS: usize = 200_000_000;
/// The most straight pieces of outline in one command.
pub(super) const MAX_PIECES: usize = 4_000_000;
/// How far, in cells, a curve may stray from the edges it is drawn with.
const FLATNESS: f64 = 0.05;

/// The crossings and outline pieces that a command has counted.
#[derive(Default)]
pub struct Work {
    pub(super) crossings: usize,
    pub(super) pieces: usize,
}

/// A piece of a contour, from its upper end down.
struct Edge {
    first: usize,
    /// The row after the last it crosses.
    end: usize,
    top: Point,
    slope: f64,
    direction: i32,
    contour: usize,
}

/// Where an edge crosses a row: the first cell past it.
struct Crossing {
    edge_index: usize,
    cell: usize,
    x: f64,
    direction: i32,
    contour: usize,
}

/// The cells of a `width` by `height` grid whose centers are in `path`, with cell (0, 0) at `origin` and `step` a cell.
///
/// Fill each row between crossings and count the crossings and outline pieces for the whole command.
pub fn sample(path: &PathData, rule: FillRule, origin: Point, step: f64, (width, height): (usize, usize), work: &mut Work) -> Result<Vec<bool>> {
    let edges = edges(path, Affine::scale(1.0 / step) * Affine::translate(-origin.to_vec2()), height, work)?;
    let mut mask = vec![false; width * height];
    let mut windings = vec![0i32; path.subpaths.len()];
    let mut entered = vec![0usize; path.subpaths.len()];
    let mut sampled = vec![false; path.subpaths.len()];
    let mut next = 0;
    let mut active: Vec<usize> = vec![];
    let mut row: Vec<Crossing> = vec![];
    for (y, cells) in mask.chunks_exact_mut(width).enumerate() {
        vectorcraft_doc::cancel::check()?;
        active.retain(|&i| edges[i].end > y);
        while edges.get(next).is_some_and(|edge| edge.first <= y) {
            active.push(next);
            next += 1;
        }
        row.clear();
        row.extend(active.iter().map(|&i| {
            let edge = &edges[i];
            let x = edge.top.x + (y as f64 + 0.5 - edge.top.y) * edge.slope;
            let cell = (x - 0.5).ceil().clamp(0.0, width as f64) as usize;
            Crossing { edge_index: i, cell, x, direction: edge.direction, contour: edge.contour }
        }));
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
        // Start the next row in this crossing order.
        active.clear();
        let (mut winding, mut from) = (0i32, 0usize);
        for crossing in &row {
            active.push(crossing.edge_index);
            let inside = match rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            };
            if inside {
                cells[from..crossing.cell].fill(true);
            }
            from = crossing.cell;
            winding += crossing.direction;
            let own = &mut windings[crossing.contour];
            if *own == 0 {
                entered[crossing.contour] = crossing.cell;
            } else if crossing.cell > entered[crossing.contour] {
                sampled[crossing.contour] = true;
            }
            *own += crossing.direction;
        }
    }
    if sampled.iter().any(|seen| !seen) {
        return Err(bad(COMMAND, "a contour has no interior samples at this tolerance; lower tolerance"));
    }
    Ok(mask)
}

/// Sort the edges by their first crossing. Count pieces even when they cross no rows.
fn edges(path: &PathData, to_cells: Affine, height: usize, work: &mut Work) -> Result<Vec<Edge>> {
    let mut edges = vec![];
    for (contour, sub) in path.subpaths.iter().enumerate() {
        let mut bez = kurbo::BezPath::new();
        sub.to_bezpath_into(&mut bez);
        bez.apply_affine(to_cells);
        let mut add = |a: Point, b: Point| {
            work.pieces += 1;
            let (top, bottom, direction) = if a.y <= b.y { (a, b, -1) } else { (b, a, 1) };
            let row = |y: f64| (y - 0.5).ceil().clamp(0.0, height as f64) as usize;
            let (first, end) = (row(top.y), row(bottom.y));
            work.crossings = work.crossings.saturating_add(end.saturating_sub(first));
            let within = work.crossings <= MAX_CROSSINGS && work.pieces <= MAX_PIECES;
            if first < end && within {
                edges.push(Edge { first, end, top, slope: (bottom.x - top.x) / (bottom.y - top.y), direction, contour });
            }
            within
        };
        let (mut start, mut at) = (Point::ORIGIN, Point::ORIGIN);
        // One element at a time, so that the work stops at a limit or when canceled.
        for el in bez.elements().iter().copied().chain([PathEl::ClosePath]) {
            vectorcraft_doc::cancel::check()?;
            let mut within = true;
            if let PathEl::MoveTo(p) = el {
                (start, at) = (p, p);
            } else if el == PathEl::ClosePath {
                if at != start {
                    within = add(at, start);
                    at = start;
                }
            } else {
                kurbo::flatten([PathEl::MoveTo(at), el], FLATNESS, |piece| {
                    if within && let PathEl::LineTo(p) = piece {
                        within = add(at, p);
                        at = p;
                    }
                });
            }
            if !within {
                return Err(bad(COMMAND, "centerline work limit exceeded; raise tolerance"));
            }
        }
    }
    edges.sort_by_key(|edge| edge.first);
    Ok(edges)
}
