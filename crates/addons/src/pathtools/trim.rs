//! Trim at Crossings: the piece of a path that is taken out.

use craft_geom::{Point, Rect};
use serde_json::Value;
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::{bad, finite_numbers, number_or};
use vectorcraft_tools::addons::trim::plan::Pick;

/// How near `at` a path counts as under it by default (pt), and the most.
const TOLERANCE: f64 = 3.0;
const MAX_TOLERANCE: f64 = 100.0;
/// Most points of `points`.
pub const MAX_POINTS: usize = 100_000;
/// The farthest coordinate the command takes on a standard canvas.
const MAX_COORD: f64 = 1e7;

/// Where `p` says the pieces to take out are: a point, a rectangle or a line.
pub fn pick(p: &Value) -> Result<Pick> {
    const C: &str = "addon.pathtools.trim";
    let given = |key: &str| p.get(key).filter(|v| !v.is_null());
    // An infinite canvas takes coordinates up to its own, larger limit.
    let limit = vectorcraft_doc::canvas::coord_limit().max(MAX_COORD);
    let within = |v: &[f64]| v.iter().all(|x| x.abs() <= limit);
    match (given("at"), given("rect"), given("points")) {
        (Some(at), None, None) => {
            let [x, y] = finite_numbers(at).filter(|v| within(v)).ok_or_else(|| bad(C, "`at` must be a point [x, y]"))?;
            let tolerance = number_or(p, "tolerance", TOLERANCE, C)?;
            if !(0.0..=MAX_TOLERANCE).contains(&tolerance) {
                return Err(bad(C, "`tolerance` must be from 0 to 100 pt"));
            }
            Ok(Pick::At(Point::new(x, y), tolerance))
        }
        (None, Some(rect), None) => {
            // A rectangle across the whole canvas is twice as wide as the farthest coordinate.
            let [x, y, w, h] = finite_numbers(rect)
                .filter(|[x, y, w, h]| within(&[*x, *y, w / 2.0, h / 2.0]))
                .ok_or_else(|| bad(C, "`rect` must be [x, y, width, height]"))?;
            Ok(Pick::Rect(Rect::new(x, y, x + w, y + h).abs()))
        }
        (None, None, Some(points)) => {
            let list = points.as_array().ok_or_else(|| bad(C, "`points` must be a list of [x, y] points"))?;
            if !(2..=MAX_POINTS).contains(&list.len()) {
                return Err(bad(C, "`points` must hold from 2 to 100000 points"));
            }
            let pts = list
                .iter()
                .map(|v| {
                    finite_numbers(v)
                        .filter(|xy| within(xy))
                        .map(|[x, y]| Point::new(x, y))
                        .ok_or_else(|| bad(C, format!("bad point {v}: expected [x, y]")))
                })
                .collect::<Result<Vec<Point>>>()?;
            let bounds = pts.iter().fold(None, |r: Option<Rect>, q| Some(r.map_or(Rect::from_points(*q, *q), |r| r.union_pt(*q))));
            Ok(Pick::Line(pts, bounds.unwrap_or_default()))
        }
        _ => Err(bad(C, "give exactly one of `at`, `rect` and `points`")),
    }
}
