//! Gradients written as images: the part of the painted area that the image covers.

use kurbo::Rect;

/// The part of `area` that the image of a gradient covers in a file that shows `page` of the space
/// `area` is in: all of it when an image of `density` pixels a point has at most `max` pixels a
/// side, else what `page` shows of it, with at least a point and a pixel of the image around the page
/// so the centers of the outermost pixels lie outside it. `scale` is how many points long a unit of
/// the space is across and down. `None` when `page` shows none of an area that large.
pub fn image_area(area: Rect, page: Rect, scale: [f64; 2], density: f64, max: f64) -> Option<Rect> {
    let [across, down] = scale;
    let long = |area: Rect| (area.width() * across).max(area.height() * down);
    if long(area) * density <= max {
        return Some(area);
    }
    let part = shown_area(area, page, scale)?;
    // A pixel's length in points: `max` pixels along `part` and a pixel at each end of it, or one of
    // `density` where fewer of those cover it.
    let pixel = density.recip().max(long(part) / (max - 2.0));
    if part == area || !pixel.is_finite() || pixel <= 1.0 {
        return Some(part);
    }
    shown_area(area, page, scale.map(|points| points / pixel))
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

    /// Where the limit leaves pixels that are longer than two points, the centers of the outermost ones
    /// still lie outside the page, in both directions of a space with different scales. A side of the
    /// area that the page shows stays where it is.
    #[test]
    fn the_outermost_pixels_of_a_coarse_image_have_their_centers_off_the_page() {
        let page = Rect::new(0.0, 0.0, 3000.0, 1500.0);
        for (scale, density, max) in [([1.0, 1.0], 1.0, 512.0), ([2.0, 1.0], 1.0, 512.0), ([1.0, 4.0], 4.0, 512.0), ([1.0, 1.0], 0.1, 256.0)] {
            let all = image_area(Rect::new(-9000.0, -9000.0, 9000.0, 9000.0), page, scale, density, max).unwrap();
            let [across, down] = scale;
            // As the writers size it: whole pixels, `density` a point or `max` along the longer side.
            let k = density.min(max / (all.width() * across).max(all.height() * down));
            let half = [across, down].map(|points| 0.5 / (k * points));
            assert!(half[0] > 1.0 / across, "{scale:?}: a point is less than half a pixel");
            assert!(all.x0 + half[0] < page.x0 && all.x1 - half[0] > page.x1, "{scale:?}: {all:?}");
            assert!(all.y0 + half[1] < page.y0 && all.y1 - half[1] > page.y1, "{scale:?}: {all:?}");
        }
        let cut = image_area(Rect::new(10.0, -9000.0, 9000.0, 9000.0), page, [1.0; 2], 1.0, 512.0).unwrap();
        assert!(cut.x0 == 10.0 && cut.x1 > page.x1 + 3.0, "{cut:?}");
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
