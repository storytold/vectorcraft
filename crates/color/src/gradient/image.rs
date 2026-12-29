//! Gradients written as images: the part of the painted area that the image covers.

use kurbo::Rect;

/// The part of `area` that the image of a gradient covers in a file that shows `page` of the space
/// `area` is in: all of it when an image of `density` pixels a point has at most `max` pixels a
/// side, else what `page` shows of it, with a point around the page so the image ends outside it.
/// `scale` is how many points long a unit of the space is across and down. `None` when `page` shows
/// none of an area that large.
pub fn image_area(area: Rect, page: Rect, scale: [f64; 2], density: f64, max: f64) -> Option<Rect> {
    let [across, down] = scale;
    if (area.width() * across).max(area.height() * down) * density <= max {
        return Some(area);
    }
    shown_area(area, page, scale)
}

/// What `page` shows of `area`, with a point around the page: `scale` is how many points long a
/// unit of their space is across and down. All of `area` for a page without finite edges, and
/// `None` when `page` shows none of it.
pub fn shown_area(area: Rect, page: Rect, [across, down]: [f64; 2]) -> Option<Rect> {
    let point = |scale: f64| if scale > 0.0 { 1.0 / scale } else { 0.0 };
    let part = page.abs().inflate(point(across), point(down)).intersect(area);
    if !part.is_finite() {
        return Some(area);
    }
    (part.width() > 0.0 && part.height() > 0.0).then_some(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

    /// An image within the limit covers the whole area, on the page or not. A larger one covers what
    /// the page shows, and a point more.
    #[test]
    fn an_image_past_the_pixel_limit_covers_what_the_page_shows() {
        let whole = |area: Rect| image_area(area, PAGE, [1.0; 2], 1.0, 500.0);
        for area in [PAGE, Rect::new(-200.0, 20.0, 300.0, 80.0), Rect::new(400.0, 400.0, 500.0, 500.0)] {
            assert_eq!(whole(area), Some(area));
        }
        assert_eq!(whole(Rect::new(-450.0, 20.0, 550.0, 80.0)), Some(Rect::new(-1.0, 20.0, 101.0, 80.0)));
        assert_eq!(whole(Rect::new(50.0, -900.0, 60.0, 900.0)), Some(Rect::new(50.0, -1.0, 60.0, 101.0)));
        assert_eq!(whole(Rect::new(400.0, 0.0, 1400.0, 100.0)), None, "none of it shows");
        // Four points a unit across and two down: 125 units are 500 pixels.
        let scaled = |width: f64| image_area(Rect::new(0.0, 0.0, width, 10.0), Rect::new(0.0, 0.0, 25.0, 50.0), [4.0, 2.0], 1.0, 500.0);
        assert_eq!(scaled(125.0), Some(Rect::new(0.0, 0.0, 125.0, 10.0)));
        assert_eq!(scaled(126.0), Some(Rect::new(0.0, 0.0, 25.25, 10.0)));
    }

    /// A page without finite edges leaves the area as it is.
    #[test]
    fn a_page_without_finite_edges_shows_the_whole_area() {
        let area = Rect::new(0.0, 0.0, 1000.0, 10.0);
        for edge in [f64::NAN, f64::INFINITY] {
            assert_eq!(image_area(area, Rect::new(-edge, -edge, edge, edge), [1.0; 2], 1.0, 500.0), Some(area), "{edge}");
        }
    }
}
