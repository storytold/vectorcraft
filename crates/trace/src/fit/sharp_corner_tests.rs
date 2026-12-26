//! Black and White keeps a sharp corner of a gentle turn and a round end round.
use craft_geom::{Anchor, Point};

use crate::{Raster, preset, trace};

/// The anchors the Black and White Logo preset gives the shape where `inside` (a signed distance
/// in px, negative inside) is negative, in an image `size` px wide and high.
fn anchors_at(size: u32, inside: impl Fn(Point) -> f64) -> Vec<Vec<Anchor>> {
    let img = Raster::from_fn(size, size, |x, y| {
        let d = inside(Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
        let v = (255.0 * (0.5 + d).clamp(0.0, 1.0)).round() as u8;
        [v, v, v, 255]
    });
    let res = trace(&img, &preset("Black and White Logo").expect("preset"));
    res.paths.into_iter().flat_map(|p| p.path.subpaths).map(|s| s.anchors.to_vec()).collect()
}

fn anchors(inside: impl Fn(Point) -> f64) -> Vec<Vec<Anchor>> {
    anchors_at(1000, inside)
}

/// The sharpest turn of the outline at any of its anchors, in degrees.
fn sharpest(loops: &[Vec<Anchor>]) -> f64 {
    let turn = |l: &[Anchor], i: usize| {
        let (a, k, b) = (l[(i + l.len() - 1) % l.len()], l[i], l[(i + 1) % l.len()]);
        let first = |to: [Point; 3]| to.into_iter().map(|p| p - k.p).find(|v| v.hypot() > 1e-6).expect("a neighbor elsewhere");
        let (back, on) = (first([k.h_in, a.h_out, a.p]), first([k.h_out, b.h_in, b.p]));
        (-back).cross(on).atan2((-back).dot(on)).abs().to_degrees()
    };
    loops.iter().flat_map(|l| (0..l.len()).map(|i| turn(l, i))).fold(0.0, f64::max)
}

/// How far the nearest anchor is from `corner`.
fn off(loops: &[Vec<Anchor>], corner: Point) -> f64 {
    loops.iter().flatten().map(|k| k.p.distance(corner)).fold(f64::MAX, f64::min)
}

/// The signed distance from the edge through `on` whose outward normal points `deg` degrees on
/// from the x axis.
fn edge(p: Point, on: Point, deg: f64) -> f64 {
    let (s, c) = deg.to_radians().sin_cos();
    (p.x - on.x) * c + (p.y - on.y) * s
}

#[test]
fn a_corner_of_140_degrees_between_straight_edges_stays_sharp() {
    // Nine sides: the outline turns 40 degrees at each corner.
    let c = Point::new(500.0, 500.0);
    let reach = 400.0 * 20f64.to_radians().cos();
    let loops = anchors(|p| (0..9).map(|k| edge(p, c, f64::from(k) * 40.0 + 7.0) - reach).fold(f64::MIN, f64::max));
    for k in 0..9 {
        let (s, cos) = (f64::from(k) * 40.0 + 27.0).to_radians().sin_cos();
        let d = off(&loops, Point::new(c.x + 400.0 * cos, c.y + 400.0 * s));
        assert!(d < 0.5, "corner {k}: the nearest anchor is {d:.2} px away");
    }
    assert_eq!(loops.iter().map(Vec::len).sum::<usize>(), 9, "straight sides need no other anchor");
}

#[test]
fn a_corner_of_140_degrees_between_a_straight_edge_and_an_arc_stays_sharp() {
    // A disc cut by a line that meets it at 40 degrees.
    let (c, r) = (Point::new(500.0, 500.0), 300.0);
    let (s, cos) = 40f64.to_radians().sin_cos();
    let loops = anchors(|p| (p.distance(c) - r).max(edge(p, Point::new(c.x, c.y + r * cos), 90.0)));
    for x in [c.x - r * s, c.x + r * s] {
        let d = off(&loops, Point::new(x, c.y + r * cos));
        assert!(d < 0.5, "the nearest anchor is {d:.2} px away");
    }
}

#[test]
fn a_corner_of_140_degrees_near_a_square_one_stays_sharp() {
    let (square, bend) = (Point::new(700.0, 300.0), Point::new(700.0, 310.0));
    let far = Point::new(300.0, 700.0);
    let loops = anchors(|p| {
        let sides = [edge(p, square, 0.0), edge(p, square, -90.0), edge(p, far, 180.0), edge(p, far, 90.0), edge(p, bend, 40.0)];
        sides.into_iter().fold(f64::MIN, f64::max)
    });
    for corner in [square, bend] {
        let d = off(&loops, corner);
        assert!(d < 0.5, "the nearest anchor is {d:.2} px away from {corner:?}");
    }
}

#[test]
fn a_corner_of_a_shape_cut_by_the_image_edge_stays_sharp() {
    // The outline runs from the left side of the image to its bottom, with one corner on the way.
    let corner = Point::new(450.0, 420.0);
    let loops = anchors(|p| edge(p, corner, -80.0).max(edge(p, corner, -40.0)));
    let d = off(&loops, corner);
    assert!(d < 0.5, "the nearest anchor is {d:.2} px away");
}

#[test]
fn round_ends_and_rounded_corners_get_no_corner() {
    // Shapes 300 px long: bars with half circles for ends, then plates whose round corners turn 30 to
    // 40 degrees over the corner window (12 px at this size).
    for (width, radius) in [(40.0, 20.0), (64.0, 32.0), (300.0, 17.0), (300.0, 22.0)] {
        let loops = anchors_at(2000, |p| {
            // Turned by 10 degrees about the middle.
            let (x, y) = (edge(p, Point::new(500.0, 500.0), 10.0).abs(), edge(p, Point::new(500.0, 500.0), 100.0).abs());
            let (qx, qy) = (x - 150.0 + radius, y - width / 2.0 + radius);
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
        });
        assert!(loops.iter().any(|l| !l.is_empty()), "width {width}, radius {radius}: the trace has no anchors");
        let turn = sharpest(&loops);
        assert!(turn < 20.0, "width {width}, radius {radius}: the outline turns {turn:.0} degrees at an anchor");
    }
}
