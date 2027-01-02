use super::{BezPath, Rect, kurbo};

/// Most dashes a dotted guide is drawn with (1.5 on, 2.5 off on screen); a longer one is solid.
pub(crate) const MAX_GUIDE_DASHES: f64 = 100_000.0;

/// The length of `p`'s control polygon: at least its own length (infinite when a point is).
pub(crate) fn polygon_length(p: &BezPath) -> f64 {
    let (mut last, mut len): (Option<kurbo::Point>, f64) = (None, 0.0);
    for el in p.elements() {
        let points = match *el {
            kurbo::PathEl::MoveTo(q) => {
                last = Some(q);
                continue;
            }
            kurbo::PathEl::LineTo(q) => [Some(q), None, None],
            kurbo::PathEl::QuadTo(a, b) => [Some(a), Some(b), None],
            kurbo::PathEl::CurveTo(a, b, c) => [Some(a), Some(b), Some(c)],
            kurbo::PathEl::ClosePath => continue,
        };
        for q in points.into_iter().flatten() {
            if let Some(l) = last {
                len += l.distance(q);
            }
            last = Some(q);
        }
    }
    if len.is_nan() { f64::INFINITY } else { len }
}

/// Can the subpaths of `bp`, each closed, go around a point more than once: are there several, or can
/// the only one overlap itself? False only when no point is covered twice, so that the non-zero and
/// the even-odd rule fill the same area.
pub fn may_overlap(bp: &BezPath) -> bool {
    bp.elements().iter().filter(|el| matches!(el, kurbo::PathEl::MoveTo(_))).count() > 1 || turns_twice(bp)
}

/// Can the one subpath of `bp`, closed, go around a point twice? Its line then turns by two full
/// turns or more in all, and the polygon of its control points turns at least as much as its line.
fn turns_twice(bp: &BezPath) -> bool {
    let mut points: Vec<kurbo::Point> = vec![];
    for el in bp.elements() {
        match *el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => points.push(p),
            kurbo::PathEl::QuadTo(a, p) => points.extend([a, p]),
            kurbo::PathEl::CurveTo(a, b, p) => points.extend([a, b, p]),
            kurbo::PathEl::ClosePath => {}
        }
    }
    points.dedup();
    let next = points.iter().cycle().skip(1);
    let edges: Vec<kurbo::Vec2> = points.iter().zip(next).map(|(a, b)| *b - *a).filter(|e| *e != kurbo::Vec2::ZERO).collect();
    let turns = edges.iter().zip(edges.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b).atan2(a.dot(*b)).abs());
    turns.sum::<f64>() >= 2.0 * std::f64::consts::TAU - 1e-6
}

/// The pixel size of `region` rendered at `scale` pixels per point (at least 1×1).
pub fn region_pixels(region: Rect, scale: f64) -> (u32, u32) {
    ((region.width() * scale).round().max(1.0) as u32, (region.height() * scale).round().max(1.0) as u32)
}

/// The area that the picture of `region` at `scale` pixels per point shows: whole pixels
/// ([`region_pixels`]) from the top left corner of `region`.
pub fn pixel_area(region: Rect, scale: f64) -> Rect {
    let (width, height) = region_pixels(region, scale);
    let end = |from: f64, to: f64, pixels: u32| {
        let pixels = f64::from(pixels);
        // A size in whole pixels keeps its edge, without the rounding errors of the division.
        if ((to - from) * scale - pixels).abs() < 1e-6 { to } else { from + pixels / scale }
    };
    Rect::new(region.x0, region.y0, end(region.x0, region.x1, width), end(region.y0, region.y1, height))
}

pub(crate) fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture shows whole pixels from the corner of its region: part of a pixel more or less than the
    /// region, at least one pixel, and the region itself when its size is whole.
    #[test]
    fn the_area_of_a_picture_ends_on_a_whole_pixel() {
        let rows = [
            ("a size rounded up and one rounded down", Rect::new(10.0, 20.0, 60.6, 50.4), 1.0, Rect::new(10.0, 20.0, 61.0, 50.0)),
            ("pixels of half a point", Rect::new(0.0, 0.0, 5.3, 5.2), 2.0, Rect::new(0.0, 0.0, 5.5, 5.0)),
            ("less than a pixel", Rect::new(3.0, 4.0, 3.2, 4.0), 1.0, Rect::new(3.0, 4.0, 4.0, 5.0)),
            ("whole pixels", Rect::new(0.1, 0.0, 0.3, 0.7), 10.0, Rect::new(0.1, 0.0, 0.3, 0.7)),
        ];
        for (what, region, scale, shown) in rows {
            assert_eq!(pixel_area(region, scale), shown, "{what}");
        }
    }
}
