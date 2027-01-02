//! Black and White below Paths 100 smooths away the bumps of a rough or textured edge.
use craft_geom::SubPath;

use crate::{Raster, TraceParams, TraceResult, trace};

/// A value in -1..1 for each whole `(x, y)`, the same every run.
fn hash(x: i64, y: i64, salt: u64) -> f64 {
    let mut n = (x as u64).wrapping_mul(0x9E37_79B1_85EB_CA87) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ salt.wrapping_mul(0x1656_67B1);
    n ^= n >> 31;
    n = n.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    n ^= n >> 27;
    (n >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

/// Smooth noise in -1..1 whose bumps are about `f` px across.
fn bumps(x: f64, y: f64, f: f64, salt: u64) -> f64 {
    let (gx, gy) = (x / f, y / f);
    let (x0, y0) = (gx.floor(), gy.floor());
    let ease = |t: f64| t * t * (3.0 - 2.0 * t);
    let (sx, sy) = (ease(gx - x0), ease(gy - y0));
    let (x0, y0) = (x0 as i64, y0 as i64);
    let row = |y: i64| hash(x0, y, salt) * (1.0 - sx) + hash(x0 + 1, y, salt) * sx;
    row(y0) * (1.0 - sy) + row(y0 + 1) * sy
}

/// A `size` × `size` scan of black ink on paper: the area where `inside` (a signed distance in
/// px, negative inside) is negative, its edge pushed in and out by up to `bump` px in bumps about
/// three times that long, with paper grain of ±40 levels.
fn scan(size: u32, bump: f64, inside: impl Fn(f64, f64) -> f64) -> Raster {
    Raster::from_fn(size, size, |x, y| {
        let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let d = inside(px, py) + bump * bumps(px, py, bump * 3.0, 1);
        let ink = (0.5 - d).clamp(0.0, 1.0);
        let v = (235.0 - 210.0 * ink + 40.0 * hash(i64::from(x), i64::from(y), 2)).round().clamp(0.0, 255.0) as u8;
        [v, v, v, 255]
    })
}

/// The outline of the ink: the largest subpath of the darkest path.
fn ink(res: &TraceResult) -> &SubPath {
    let darkest = res.paths.iter().min_by_key(|p| p.color.iter().map(|&c| u32::from(c)).sum::<u32>());
    let subpaths = darkest.into_iter().flat_map(|p| &p.path.subpaths);
    let Some(outline) = subpaths.max_by(|a, b| a.area().abs().total_cmp(&b.area().abs())) else { panic!("no ink traced") };
    outline
}

/// Points along `sp`, 16 to each segment.
fn points(sp: &SubPath) -> Vec<kurbo::Point> {
    (0..sp.segment_count()).flat_map(|i| (0..16).map(move |k| kurbo::ParamCurve::eval(&sp.segment(i), f64::from(k) / 16.0))).collect()
}

/// How many whole turns `sp` makes, its turns either way added up, over steps of at least 1 px: a
/// smooth closed outline that bulges out everywhere makes one.
fn turning(sp: &SubPath) -> f64 {
    let pts = points(sp);
    let mut steps = vec![];
    let mut from = pts.first().copied();
    for &p in pts.iter().skip(1).chain(pts.first()) {
        if let Some(a) = from
            && p.distance(a) >= 1.0
        {
            steps.push((p.y - a.y).atan2(p.x - a.x));
            from = Some(p);
        }
    }
    let turn = |a: f64, b: f64| (b - a + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    steps.windows(2).map(|w| turn(w[0], w[1]).abs()).sum::<f64>() / std::f64::consts::TAU
}

/// The largest distance of a point of `sp` from the circle about `c` of radius `r`.
fn off_circle(sp: &SubPath, c: kurbo::Point, r: f64) -> f64 {
    points(sp).iter().map(|p| (p.distance(c) - r).abs()).fold(0.0, f64::max)
}

#[test]
fn paths_below_100_smooth_the_bumps_of_a_rough_edge() {
    // A disc of radius 240 px whose edge is pushed in and out by up to 2 px.
    let c = kurbo::Point::new(300.0, 300.0);
    let img = scan(600, 2.0, |x, y| kurbo::Point::new(x, y).distance(c) - 240.0);
    let traced = |paths: f64| {
        let res = trace(&img, &TraceParams { paths, ..TraceParams::default() });
        let outline = ink(&res);
        assert!(outline.segment_count() > 0, "Paths {paths}: the outline has no segments");
        let off = off_circle(outline, c, 240.0);
        assert!(off < 3.0, "Paths {paths}: the outline is {off:.2} px off the disc");
        turning(outline)
    };
    // At Paths 100 the trace follows the bumps.
    let tight = traced(100.0);
    assert!(tight > 3.0, "Paths 100: {tight:.1} turns");
    // At Paths 50 it follows fewer than half of them, and at Paths 0 it is close to a circle (one turn).
    let middle = traced(50.0);
    assert!(middle < tight / 2.0, "Paths 50: {middle:.1} turns, Paths 100: {tight:.1}");
    let loose = traced(0.0);
    assert!(loose < 4.0, "Paths 0: the outline makes {loose:.1} turns, a circle one");
}

#[test]
fn a_rough_square_keeps_its_four_corners() {
    // A square 360 px across turned 10°, its edge pushed in and out by up to 2 px.
    let (c, half, a) = (kurbo::Point::new(300.0, 300.0), 180.0, 10f64.to_radians());
    let img = scan(600, 2.0, |x, y| {
        let (dx, dy) = (x - c.x, y - c.y);
        let (u, v) = (dx * a.cos() + dy * a.sin(), dy * a.cos() - dx * a.sin());
        let (qx, qy) = (u.abs() - half, v.abs() - half);
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)
    });
    let res = trace(&img, &TraceParams { paths: 0.0, ..TraceParams::default() });
    let outline = ink(&res);
    let turns = turning(outline);
    assert!(turns < 5.0, "the outline makes {turns:.1} turns, a square one");
    // The jags of the edge are not corners: a few at most beside the square's own four.
    let corners = outline.anchors.iter().filter(|k| k.kind == craft_geom::AnchorKind::Corner).count();
    assert!(corners <= 16, "{corners} corner anchors");
    for (su, sv) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
        let (u, v) = (su * half, sv * half);
        let corner = kurbo::Point::new(c.x + u * a.cos() - v * a.sin(), c.y + u * a.sin() + v * a.cos());
        let sharp = outline.anchors.iter().any(|k| k.kind == craft_geom::AnchorKind::Corner && k.p.distance(corner) < 4.0);
        assert!(sharp, "no corner anchor at {corner:?}");
    }
}

#[test]
fn a_short_piece_of_a_huge_image_is_smoothed_by_its_own_length() {
    // A piece 4 px long between two junctions of an image a billion px across, at Paths 0.
    let style = TraceParams { paths: 0.0, ..TraceParams::default() }.outline_style();
    let pts = vec![kurbo::Point::new(0.0, 0.0), kurbo::Point::new(2.0, 0.5), kurbo::Point::new(4.0, 0.0)];
    let mut short = style;
    super::loosen(&mut short, &crate::subpixel::Piece { pts: pts.clone(), hard: true, closed: false, contour: false }, 1_000_000_000);
    assert!(short.sigma < 1.0, "smoothed by {} px", short.sigma);
    // The same piece 400 px long is smoothed by more than that.
    let long: Vec<_> = pts.iter().map(|p| kurbo::Point::new(p.x * 100.0, p.y * 100.0)).collect();
    let mut wide = style;
    super::loosen(&mut wide, &crate::subpixel::Piece { pts: long, hard: true, closed: false, contour: false }, 1_000_000_000);
    assert!(wide.sigma > 40.0, "smoothed by {} px", wide.sigma);
}

#[test]
fn a_larger_scan_of_a_rough_edge_is_smoothed_as_much() {
    // The same rough disc scanned at 300 and at 900 px: at Paths 50 its outline turns no more.
    let outline_turns = |size: u32| {
        let k = f64::from(size) / 300.0;
        let c = kurbo::Point::new(150.0 * k, 150.0 * k);
        let img = scan(size, 1.0 * k, |x, y| kurbo::Point::new(x, y).distance(c) - 120.0 * k);
        turning(ink(&trace(&img, &TraceParams::default())))
    };
    let (small, large) = (outline_turns(300), outline_turns(900));
    assert!(large <= small * 1.5 + 0.25, "{small:.2} turns at 300 px, {large:.2} at 900 px");
}
