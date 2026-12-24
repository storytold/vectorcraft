//! The clip of a stroke outside a shape leaves out all that the shape covers, where the shape
//! overlaps itself too.

use std::borrow::Cow;

use craft_geom::FillRule;
use kurbo::{BezPath, Point, Rect, Shape};

use super::outside::overlaps_itself;
use super::*;

/// However small the shape is: the bars here are thinner than what uniting them at their own size
/// would keep.
#[test]
fn the_clip_outside_crossing_bars_leaves_out_the_crossing() {
    for size in [0.1, 1.0, 100.0] {
        let bar = |x0: f64, y0: f64, x1: f64, y1: f64| Rect::new(x0 * size, y0 * size, x1 * size, y1 * size);
        let mut cross = bar(0.0, 0.48, 1.0, 0.52).to_path(0.1);
        cross.extend(bar(0.48, 0.0, 0.52, 1.0).to_path(0.1));
        let (clip, exact) = outside_clip(&cross, FillRule::NonZero, bar(-1.0, -1.0, 2.0, 2.0));
        assert!(exact, "size {size}: the bars are united");
        // By the even-odd rule.
        let open = |x: f64, y: f64| clip.winding(Point::new(x * size, y * size)) % 2 != 0;
        assert!(!open(0.5, 0.5), "size {size}: the crossing");
        assert!(!open(0.2, 0.5) && !open(0.5, 0.2), "size {size}: the bars");
        assert!(open(0.2, 0.2) && open(-0.5, 0.5), "size {size}: beside them");
    }
}

/// A five-pointed star drawn in one line, around the origin.
fn star() -> BezPath {
    let tip = |i: i32| Point::ORIGIN + kurbo::Vec2::from_angle(std::f64::consts::TAU * f64::from(i * 2 % 5) / 5.0) * 100.0;
    let mut star = BezPath::new();
    star.move_to(tip(0));
    (1..5).for_each(|i| star.line_to(tip(i)));
    star.close_path();
    star
}

/// The nonzero rule fills the middle of a star drawn in one line, and even-odd leaves it out.
#[test]
fn the_clip_outside_a_star_follows_its_fill_rule() {
    for (rule, filled) in [(FillRule::NonZero, true), (FillRule::EvenOdd, false)] {
        let (clip, exact) = outside_clip(&star(), rule, Rect::new(-200.0, -200.0, 200.0, 200.0));
        assert!(exact, "{rule:?}");
        let open = |x: f64, y: f64| clip.winding(Point::new(x, y)) % 2 != 0;
        assert_eq!(open(0.0, 0.0), !filled, "{rule:?}: the middle");
        assert!(!open(90.0, 0.0), "{rule:?}: a point of the star");
        assert!(open(-90.0, 0.0), "{rule:?}: between two points");
    }
}

/// The nonzero rule also fills where one line goes around twice without crossing itself: a small
/// loop inside a large one that begins and ends at the same anchor, and a square drawn over itself.
#[test]
fn the_clip_outside_a_line_that_goes_around_twice_leaves_out_its_fill() {
    let nested = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 L0 0 L50 10 L50 50 L10 50 Z").unwrap();
    let twice = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 L0 0 L100 0 L100 100 L0 100 Z").unwrap();
    for (name, shape) in [("nested loops", nested), ("a square drawn twice", twice)] {
        let (clip, _) = outside_clip(&shape, FillRule::NonZero, Rect::new(-50.0, -50.0, 150.0, 150.0));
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
    let (shape, exact) = even_odd_shape(&ring, FillRule::NonZero);
    assert!(exact && matches!(shape, Cow::Borrowed(_)));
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
        assert_eq!(overlaps_itself(&shape, 1000), overlap, "{name}");
    }
    let slanted = BezPath::from_svg("M30 0 L40 0 L10 100 L0 100 Z M50 0 L60 0 L30 100 L20 100 Z").unwrap();
    assert!(!overlaps_itself(&slanted, 1000), "slanted bars");
    // A fill closes an open contour.
    let open = BezPath::from_svg("M0 0 L100 0 L100 100 L0 100 M20 20 L80 20 L80 80 L20 80 Z").unwrap();
    assert!(overlaps_itself(&open, 1000), "inside an open contour");
    // Curves are followed closely enough to find a thin overlap.
    let circles = |apart: f64| {
        let mut both = kurbo::Circle::new((0.0, 0.0), 500.0).to_path(1e-3);
        both.extend(kurbo::Circle::new((apart, 0.0), 500.0).to_path(1e-3));
        both
    };
    let direction = kurbo::Affine::rotate(0.05);
    assert!(overlaps_itself(&(direction * circles(998.5)), 100_000), "circles that overlap by 1.5");
    assert!(!overlaps_itself(&(direction * circles(1001.0)), 100_000), "circles 1 apart");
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
    assert!(!overlaps_itself(&dots, 2_000_000));
    assert!(overlaps_itself(&dots, 1000), "more steps than allowed");
}
