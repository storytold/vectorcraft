//! The clip of a stroke outside a shape leaves out all that the shape covers, where the shape
//! overlaps itself too.

use std::borrow::Cow;

use craft_geom::FillRule;
use kurbo::{BezPath, Point, Rect, Shape};

use super::outside::{Contour, overlaps_itself};
use super::*;

/// However small the shape is: the bars here are thinner than what uniting them at their own size
/// would keep.
#[test]
fn the_clip_outside_crossing_bars_leaves_out_the_crossing() {
    for size in [0.1, 1.0, 100.0] {
        let bar = |x0: f64, y0: f64, x1: f64, y1: f64| Rect::new(x0 * size, y0 * size, x1 * size, y1 * size);
        let mut cross = bar(0.0, 0.48, 1.0, 0.52).to_path(0.1);
        cross.extend(bar(0.48, 0.0, 0.52, 1.0).to_path(0.1));
        let (clip, exact) = outside_clip(&cross, FillRule::NonZero, bar(-1.0, -1.0, 2.0, 2.0), 1.0);
        assert!(exact, "size {size}: the bars are united");
        // By the even-odd rule.
        let open = |x: f64, y: f64| clip.winding(Point::new(x * size, y * size)) % 2 != 0;
        assert!(!open(0.5, 0.5), "size {size}: the crossing");
        assert!(!open(0.2, 0.5) && !open(0.5, 0.2), "size {size}: the bars");
        assert!(open(0.2, 0.2) && open(-0.5, 0.5), "size {size}: beside them");
    }
}

/// A closed contour of straight lines through `points`.
fn closed(points: &[Point]) -> BezPath {
    craft_geom::PathData::single(craft_geom::SubPath::polyline(points, true)).to_bezpath()
}

/// The point `radius` from the origin, `turns` of a full turn around it.
fn around(radius: f64, turns: f64) -> Point {
    Point::ORIGIN + kurbo::Vec2::from_angle(std::f64::consts::TAU * turns) * radius
}

/// A five-pointed star drawn in one line, around the origin.
fn star() -> BezPath {
    closed(&(0..5).map(|i| around(100.0, f64::from(i * 2 % 5) / 5.0)).collect::<Vec<_>>())
}

/// The nonzero rule fills the middle of a star drawn in one line, and even-odd leaves it out.
#[test]
fn the_clip_outside_a_star_follows_its_fill_rule() {
    for (rule, filled) in [(FillRule::NonZero, true), (FillRule::EvenOdd, false)] {
        let (clip, exact) = outside_clip(&star(), rule, Rect::new(-200.0, -200.0, 200.0, 200.0), 1.0);
        assert!(exact, "{rule:?}");
        let open = |x: f64, y: f64| clip.winding(Point::new(x, y)) % 2 != 0;
        assert_eq!(open(0.0, 0.0), !filled, "{rule:?}: the middle");
        assert!(!open(90.0, 0.0), "{rule:?}: a point of the star");
        assert!(open(-90.0, 0.0), "{rule:?}: between two points");
    }
}

/// The nonzero rule also fills the middle of an outline that goes around twice, the second time
/// nearer the middle. An outline that doesn't cross itself has none covered twice.
#[test]
fn the_clip_outside_a_contour_that_crosses_itself_leaves_out_its_middle() {
    let twice = closed(&(0..12).map(|i| around(if i < 6 { 40.0 } else { 30.0 }, f64::from(i) / 6.0)).collect::<Vec<_>>());
    let (clip, exact) = outside_clip(&twice, FillRule::NonZero, Rect::new(-50.0, -50.0, 50.0, 50.0), 1.0);
    assert!(exact, "united");
    assert_eq!(clip.winding(Point::ORIGIN) % 2, 0, "its middle is covered");
    assert_ne!(clip.winding(Point::new(-45.0, -45.0)) % 2, 0, "beside it");
    let bent = closed(&[(0.0, 0.0), (40.0, 0.0), (40.0, 10.0), (10.0, 10.0), (10.0, 40.0), (0.0, 40.0)].map(Point::from));
    let circle = kurbo::Circle::new((50.0, 50.0), 40.0).to_path(1e-3);
    for (name, shape) in [("bent", &bent), ("circle", &circle)] {
        assert!(!overlaps_itself(shape, 1.0, 100_000), "{name}");
    }
    assert!(overlaps_itself(&circle, 1.0, 0), "more steps than allowed");
}

/// The nonzero rule also fills where one line goes around twice without crossing itself: a small
/// loop inside a large one that begins and ends at the same anchor, and a square drawn over itself.
#[test]
fn the_clip_outside_a_line_that_goes_around_twice_leaves_out_its_fill() {
    let nested = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 L0 0 L50 10 L50 50 L10 50 Z").unwrap();
    let twice = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 L0 0 L100 0 L100 100 L0 100 Z").unwrap();
    for (name, shape) in [("nested loops", nested), ("a square drawn twice", twice)] {
        let (clip, _) = outside_clip(&shape, FillRule::NonZero, Rect::new(-50.0, -50.0, 150.0, 150.0), 1.0);
        let open = |x: f64, y: f64| clip.winding(Point::new(x, y)) % 2 != 0;
        assert!(!open(40.0, 40.0), "{name}: covered twice");
        assert!(!open(80.0, 80.0), "{name}: inside");
        assert!(open(-20.0, 40.0), "{name}: outside");
    }
}

/// A shape that covers no place twice, such as a ring with its hole, keeps its outline.
#[test]
fn a_shape_without_overlaps_is_kept_as_it_is() {
    let mut ring = Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1);
    ring.extend(Rect::new(20.0, 20.0, 80.0, 80.0).to_path(0.1).reverse_subpaths());
    let (shape, exact) = even_odd_shape(&ring, FillRule::NonZero, 1.0);
    assert!(exact && matches!(shape, Cow::Borrowed(_)));
}

/// Two circles 500 pt in radius, `apart` between their middles, in a direction that puts neither
/// circle's anchors where they meet.
fn circles(apart: f64) -> BezPath {
    let mut both = kurbo::Circle::new((0.0, 0.0), 500.0).to_path(1e-6);
    both.extend(kurbo::Circle::new(around(apart, 0.06), 500.0).to_path(1e-6));
    both
}

/// Contours overlap when they run in the same direction and cover the same place: overlapping boxes,
/// as slanted letters side by side have, are not enough, nor is touching from outside.
#[test]
fn only_contours_that_cover_a_place_twice_overlap() {
    let first = "M0 0 L100 0 L100 100 L0 100 Z";
    for (name, second, overlap) in [
        ("crossing", "M50 50 L150 50 L150 150 L50 150 Z", true),
        ("inside", "M20 20 L80 20 L80 80 L20 80 Z", true),
        ("the same", first, true),
        ("a hole", "M20 20 L20 80 L80 80 L80 20 Z", false),
        ("beside it", "M200 0 L300 0 L300 100 L200 100 Z", false),
        ("sharing an edge", "M100 0 L200 0 L200 100 L100 100 Z", false),
        ("a single point", "M50 50 C50 50 50 50 50 50 Z", false),
    ] {
        let shape = BezPath::from_svg(&format!("{first} {second}")).unwrap();
        assert_eq!(overlaps_itself(&shape, 1.0, 1000), overlap, "{name}");
    }
    let slanted = BezPath::from_svg("M30 0 L40 0 L10 100 L0 100 Z M50 0 L60 0 L30 100 L20 100 Z").unwrap();
    assert!(!overlaps_itself(&slanted, 1.0, 1000), "slanted bars");
    // A fill closes an open contour.
    let open = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 M20 20 L80 20 L80 80 L20 80 Z").unwrap();
    assert!(overlaps_itself(&open, 1.0, 1000), "inside an open contour");
    // Curves are followed closely enough to find a thin overlap.
    assert!(overlaps_itself(&circles(998.5), 1.0, 100_000), "circles that overlap by 1.5");
    assert!(!overlaps_itself(&circles(1001.0), 1.0, 100_000), "circles 1 apart");
}

/// A shape is searched as closely as its size where it is drawn asks for, and an endless stretch has
/// an end to that.
#[test]
fn curves_that_are_drawn_enlarged_are_followed_more_closely() {
    assert!(overlaps_itself(&circles(999.998), 1000.0, 10_000_000), "circles that overlap by 2 pt on the page");
    for stretch in [f64::INFINITY, f64::NAN, 0.0] {
        assert!(!overlaps_itself(&circles(1001.0), stretch, 10_000_000), "circles 1 apart, drawn {stretch} times as large");
    }
}

/// Each part of a shape is compared with those near it only. A shape that takes more steps than
/// allowed is taken to overlap.
#[test]
fn many_separate_contours_are_told_apart_in_few_steps() {
    let mut dots = BezPath::new();
    for (x, y) in (0..100).flat_map(|x| (0..100).map(move |y| (f64::from(x), f64::from(y)))) {
        dots.extend(Rect::new(x, y, x + 0.5, y + 0.5).to_path(0.1));
    }
    // 10,000 squares have 50 million pairs.
    assert!(!overlaps_itself(&dots, 1.0, 2_000_000));
    assert!(overlaps_itself(&dots, 1.0, 1000), "more steps than allowed");
}

/// Only contours that run in the same direction and cover the same place overlap, and a shape with
/// more edges to compare than the steps allow is taken to overlap.
#[test]
fn overlapping_contours_are_found_within_a_number_of_steps() {
    let of = |rects: &[(Rect, bool)]| {
        rects.iter().fold(BezPath::new(), |mut all, (r, reversed)| {
            let p = r.to_path(0.1);
            all.extend(if *reversed { p.reverse_subpaths() } else { p });
            all
        })
    };
    let strip = |y: f64| Rect::new(0.0, y, 100.0, y + 5.0);
    let apart = of(&[(strip(0.0), false), (strip(10.0), false), (strip(20.0), false)]);
    assert!(!overlaps_itself(&apart, 1.0, 1000), "three strips, none overlapping");
    assert!(overlaps_itself(&apart, 1.0, 50), "more edges than allowed");
    assert!(overlaps_itself(&of(&[(strip(0.0), false), (strip(3.0), false)]), 1.0, 1000));
    assert!(!overlaps_itself(&of(&[(strip(0.0), false), (Rect::new(10.0, 1.0, 20.0, 4.0), true)]), 1.0, 1000), "a hole");
}

/// The edges that follow a curve take steps before any are compared, so a shape of many large curves
/// isn't held whole.
#[test]
fn the_edges_of_large_curves_take_steps() {
    let circle = kurbo::Circle::new((0.0, 0.0), 1e6).to_path(1.0);
    let edges = |max_steps: usize| {
        let left = std::cell::Cell::new(max_steps);
        let contour = craft_geom::PathData::from_bezpath(&circle).subpaths.remove(0);
        Contour::new(contour, 1.0, &left).map(|c| (c.points.len(), max_steps - left.get()))
    };
    let (points, taken) = edges(1 << 24).unwrap();
    assert!(points > 1000 && taken >= 8 * points, "{points} edges took {taken} steps");
    assert!(edges(taken - 1).is_none(), "one step too few");
}
