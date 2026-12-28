//! The Texturizer's Canvas surface: fine threads close together across the page, uneven in height, over
//! fainter ones down it, generated here and repeated every [`SIDE`] points.

use std::sync::OnceLock;

use craft_geom::Point;

use super::pixelate::{cell, rand};

/// The side of the piece of canvas that repeats, in points, and its samples per point.
const SIDE: f64 = 192.0;
const PER_POINT: f64 = 2.0;
/// Samples along each side of the piece.
const N: usize = 384;
/// The seeds of the canvas's threads and fibers.
const SALT: u64 = 144;

/// The piece of canvas that repeats: its heights at the middle of each sample.
pub(super) struct Canvas(Vec<f32>);

/// The canvas, made when first asked for.
pub(super) fn tile() -> &'static Canvas {
    static TILE: OnceLock<Canvas> = OnceLock::new();
    TILE.get_or_init(|| {
        let across = Threads::new(0, 3.0);
        let down = Threads::new(1, 4.0);
        let at = |k: usize| (k as f64 + 0.5) / PER_POINT;
        let height = |x: f64, y: f64| across.height(x, y) + 0.4 * down.height(y, x) + 0.9 * smooth(4, (x, 1.5), (y, 1.0), 0);
        Canvas((0..N).flat_map(|j| (0..N).map(move |i| height(at(i), at(j)) as f32)).collect())
    })
}

impl Canvas {
    /// The surface's height at `p` (points at 100 %).
    pub(super) fn height(&self, p: Point) -> f64 {
        let (x, y) = (p.x * PER_POINT - 0.5, p.y * PER_POINT - 0.5);
        let (Some(i), Some(j)) = (cell(x), cell(y)) else { return 0.0 };
        let (fx, fy) = (x - i as f64, y - j as f64);
        let n = N as i64;
        let at = |i: i64, j: i64| self.0.get((j.rem_euclid(n) * n + i.rem_euclid(n)) as usize).map_or(0.0, |v| f64::from(*v));
        let row = |j: i64| at(i, j) * (1.0 - fx) + at(i + 1, j) * fx;
        row(j) * (1.0 - fy) + row(j + 1) * fy
    }
}

/// Smooth random values in 0..1 of pattern `salt`, blended between points `x.1` apart along x and
/// `y.1` along y (both divide [`SIDE`], where the values repeat).
fn smooth(salt: u64, (x, wide): (f64, f64), (y, high): (f64, f64), k: u64) -> f64 {
    let (u, v) = (x / wide, y / high);
    let (Some(i), Some(j)) = (cell(u), cell(v)) else { return 0.5 };
    let (across, down) = ((SIDE / wide).round() as i64, (SIDE / high).round() as i64);
    let ease = |t: f64| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (ease(u - i as f64), ease(v - j as f64));
    let at = |i: i64, j: i64| rand(SALT + salt, i.rem_euclid(across), j.rem_euclid(down), k);
    let row = |j: i64| at(i, j) * (1.0 - fx) + at(i + 1, j) * fx;
    row(j) * (1.0 - fy) + row(j + 1) * fy
}

/// Threads running along x, `apart` points from one to the next.
struct Threads {
    salt: u64,
    apart: f64,
}

impl Threads {
    /// How far (in threads) a thread's rounded top reaches from its middle.
    const WIDE: f64 = 0.6;

    fn new(salt: u64, apart: f64) -> Self {
        Self { salt, apart }
    }

    /// The threads' height at (`x`, `y`): they bend together, and each one wanders and is thicker
    /// and thinner along its length.
    fn height(&self, x: f64, y: f64) -> f64 {
        let bend = 0.15 * (2.0 * smooth(self.salt, (x, 48.0), (y, 64.0), 0) - 1.0);
        let v = y / self.apart + bend;
        let Some(row) = cell(v) else { return 0.0 };
        let rows = (SIDE / self.apart).round() as i64;
        (row - 1..=row + 1)
            .map(|r| {
                // A value per thread that changes along it: a row of `smooth` read at its middle.
                let along = |k: u64| {
                    let (u, f) = ((x / 8.0).floor(), x / 8.0 - (x / 8.0).floor());
                    let f = f * f * (3.0 - 2.0 * f);
                    let cells = (SIDE / 8.0) as i64;
                    let at = |i: i64| rand(SALT + 2 + self.salt, i.rem_euclid(cells), r.rem_euclid(rows), k);
                    at(u as i64) * (1.0 - f) + at(u as i64 + 1) * f
                };
                let from = v - r as f64 - 0.5 - 0.2 * (2.0 * along(1) - 1.0);
                let top = if from.abs() < Self::WIDE { (std::f64::consts::FRAC_PI_2 * from / Self::WIDE).cos().powi(2) } else { 0.0 };
                (0.3 + 1.4 * along(0)) * top
            })
            .sum()
    }
}
