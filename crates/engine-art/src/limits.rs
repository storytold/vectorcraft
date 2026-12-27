//! Whether art lies within the canvas.

use vectorcraft_doc::canvas::coord_limit;

/// Is every edge of `r` finite and within [`coord_limit`] of the origin?
pub fn rect_in_range(r: craft_geom::Rect) -> bool {
    rect_within(r, coord_limit())
}

/// Is every edge of `r` finite and within `limit` of the origin?
pub fn rect_within(r: craft_geom::Rect, limit: f64) -> bool {
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite() && v.abs() <= limit)
}
