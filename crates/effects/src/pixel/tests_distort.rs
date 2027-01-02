//! Glass, Ocean Ripple, Diffuse Glow and Glowing Edges: what each does to the object's colors, and
//! that the object keeps its outline.

use craft_geom::{Affine, Point, Vec2};
use serde_json::json;
use vectorcraft_doc::Effect;

use super::*;
use crate::{RasterFx, raster_effects};

/// Pixels a point each, of an object that fills them.
fn space(w: usize, h: usize) -> PixelSpace {
    let size = Vec2::new(w as f64, h as f64);
    PixelSpace {
        to_doc: Affine::IDENTITY,
        px: 1.0,
        center: (0.5 * size).to_point(),
        size,
        painted: None,
        channels: Channels::Rgb,
        line: 1.0,
        extent: 0.5 * size.hypot(),
    }
}

fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    (0..w * h).flat_map(|i| f(i % w, i / w)).collect()
}

/// `src` under effect `id` with parameters `p`, a point a pixel.
fn run(id: &str, p: serde_json::Value, src: &[u8], (w, h): (usize, usize)) -> Vec<[u8; 4]> {
    let mut d = src.to_vec();
    parsed(id, p).apply(&mut d, w, h, &space(w, h));
    d.as_chunks::<4>().0.to_vec()
}

/// How far (points) from a pixel `px` across the content lies that `fx` decides it from.
fn looks(fx: &PixelFx, px: f64) -> f64 {
    fx.reach(1.0).unwrap() + fx.pixels_around() * px
}

fn parsed(id: &str, p: serde_json::Value) -> PixelFx {
    match raster_effects(&[Effect { id: id.into(), params: p, visible: true }]).first() {
        Some(RasterFx::Pixel(p)) => p.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

/// How far the farthest pixels of a black and a white half (split at `w` / 2) moved across the
/// split.
fn spread(d: &[[u8; 4]], w: usize) -> f64 {
    let split = 0.5 * w as f64;
    let crossed = |(i, p): (usize, &[u8; 4])| {
        let x = (i % w) as f64 + 0.5;
        ((x < split) != (p[0] < 128)).then_some((x - split).abs())
    };
    d.iter().enumerate().filter_map(crossed).fold(0.0, f64::max)
}

/// A shape on a transparent ground: a disc of one color with a rim of another, half covered at its
/// outline.
fn disc(w: usize, h: usize) -> Vec<u8> {
    image(w, h, |x, y| {
        let r = (x as f64 + 0.5 - 0.5 * w as f64).hypot(y as f64 + 0.5 - 0.5 * h as f64);
        match r {
            r if r < 24.0 => [230, 100, 40, 255],
            r if r < 30.0 => [20, 60, 140, 255],
            r if r < 31.0 => [10, 30, 70, 128],
            _ => [0; 4],
        }
    })
}

#[test]
fn glass_and_ripples_shift_colors_far_and_never_from_outside_the_object() {
    let (w, h) = (80, 80);
    let halves = image(w, h, |x, _| if x < w / 2 { [0, 0, 0, 255] } else { [255; 4] });
    let shape = disc(w, h);
    for (id, gentle, strong) in [
        ("distort.glass", json!({"distortion": 5}), json!({"distortion": 15})),
        ("distort.oceanRipple", json!({"rippleMagnitude": 9}), json!({"rippleMagnitude": 18})),
    ] {
        let (near, far) = (spread(&run(id, gentle.clone(), &halves, (w, h)), w), spread(&run(id, strong.clone(), &halves, (w, h)), w));
        assert!(near >= 3.5, "{id} at its default shifts colors by several points: {near}");
        assert!(far > 1.5 * near, "{id} shifts them farther when set stronger: {far} after {near}");
        for p in [gentle, strong] {
            let bent = run(id, p.clone(), &shape, (w, h));
            for (got, was) in bent.iter().zip(shape.as_chunks::<4>().0) {
                assert_eq!(got[3], was[3], "{id} {p}: the shape keeps its coverage");
                // Each color is the disc's or the rim's, at this pixel's coverage.
                let known: [[u8; 4]; 5] = [[0; 4], [230, 100, 40, 255], [20, 60, 140, 255], [115, 50, 20, 128], [10, 30, 70, 128]];
                let off = known.map(|k| [0, 1, 2, 3].map(|c| k[c].abs_diff(got[c])).into_iter().max().unwrap()).into_iter().min().unwrap();
                assert!(off <= 1, "{id} {p}: {got:?} in the shape");
            }
            assert!(bent.as_flattened() != shape.as_slice(), "{id} {p} shows on the shape");
        }
    }
}

/// Smoothness sets the size of frosted glass's bumps: larger ones break an edge into fewer pieces.
#[test]
fn smoother_frosted_glass_has_larger_bumps() {
    let (w, h) = (120, 120);
    let halves = image(w, h, |x, _| if x < w / 2 { [0, 0, 0, 255] } else { [255; 4] });
    let changes = |smoothness: f64| {
        let d = run("distort.glass", json!({"distortion": 10, "smoothness": smoothness}), &halves, (w, h));
        d.chunks(w).map(|row| row.windows(2).filter(|p| p[0] != p[1]).count()).sum::<usize>()
    };
    let (fine, coarse) = (changes(2.0), changes(12.0));
    assert!(fine > 2 * coarse, "{fine} changes along the rows, {coarse} with smoother glass");
}

/// Smoothness acts on the repeating surfaces up to its highest values.
#[test]
fn smoothness_acts_on_repeating_glass_up_to_its_end() {
    let (w, h) = (40, 40);
    let ramp = image(w, h, |x, y| [(x * 6) as u8, (y * 6) as u8, 0, 255]);
    for texture in ["blocks", "canvas", "tinyLens"] {
        let at = |smoothness: f64| run("distort.glass", json!({"texture": texture, "distortion": 12, "smoothness": smoothness}), &ramp, (w, h));
        assert!(at(10.0) != at(15.0), "{texture} is smoother at 15 than at 10");
    }
}

/// Ocean Ripple's shift runs into the object: near the left side the colors come from the right.
#[test]
fn ripples_take_colors_from_farther_inside_the_object() {
    let (w, h) = (200, 60);
    let ramp = image(w, h, |x, _| [x as u8, 0, 0, 255]);
    let d = run("distort.oceanRipple", json!({"rippleSize": 12, "rippleMagnitude": 14}), &ramp, (w, h));
    let shifts = |from: usize, to: usize| {
        let of = |(i, p): (usize, &[u8; 4])| (from..to).contains(&(i % w)).then(|| f64::from(p[0]) - (i % w) as f64);
        let all: Vec<f64> = d.iter().enumerate().filter_map(of).collect();
        all.iter().sum::<f64>() / all.len() as f64
    };
    let (left, right) = (shifts(0, 20), shifts(180, 200));
    assert!(left > 2.0 && right < -2.0, "the colors near the left side come from {left} to the right, near the right side from {right}");
}

#[test]
fn diffuse_glow_washes_out_small_marks_and_a_shapes_outline() {
    let (w, h) = (160, 80);
    let glow = |src: &[u8]| run("distort.diffuseGlow", json!({"graininess": 0}), src, (w, h));
    // A thin black line on white, and a black area as wide as the glow several times over.
    let marks = image(w, h, |x, _| if (30..33).contains(&x) || x >= 80 { [0, 0, 0, 255] } else { [255; 4] });
    let d = glow(&marks);
    let red = |x: usize| d[40 * w + x][0];
    assert!(red(31) > 200, "the glow washes out a thin line: {}", red(31));
    assert_eq!(red(125), 0, "a large dark area stays dark");
    // A picture of one color glows evenly up to its border.
    let gray = glow(&image(w, h, |_, _| [130, 130, 130, 255]));
    assert!(gray[0][0] > 135 && gray.iter().all(|p| p[0].abs_diff(gray[0][0]) <= 1), "{:?} in the corner", gray[0]);
    // A shape is lit by the white round it: it fades towards its outline.
    let shape = disc(w, h);
    let d = glow(&shape);
    let (center, rim) = (40 * w + 80, 40 * w + 80 + 29);
    let lift = |i: usize| f64::from(d[i][0] - shape[4 * i]) / f64::from(255 - shape[4 * i]);
    assert!(lift(rim) > lift(center) + 0.1, "the rim turns {} white, the center {}", lift(rim), lift(center));
}

/// Graininess roughens the glow with specks a point across, lighter and darker.
#[test]
fn diffuse_glow_grain_varies_the_white_both_ways() {
    let (w, h) = (60, 60);
    let gray = image(w, h, |_, _| [130, 130, 130, 255]);
    let smooth = run("distort.diffuseGlow", json!({"graininess": 0}), &gray, (w, h))[0][0];
    let range = |graininess: f64| {
        let d = run("distort.diffuseGlow", json!({"graininess": graininess}), &gray, (w, h));
        (d.iter().map(|p| p[0]).min().unwrap(), d.iter().map(|p| p[0]).max().unwrap())
    };
    let ((low, high), (lower, higher)) = (range(4.0), range(8.0));
    assert!(low < smooth && smooth < high, "{smooth} grown rough: {low} to {high}");
    assert!(lower < low && high < higher, "more Graininess is rougher: {lower} to {higher}");
}

#[test]
fn glowing_edges_draw_lines_in_the_channels_that_change() {
    let (w, h) = (60, 40);
    // Red, then blue, and a step of 40 levels between two grays.
    let src = image(w, h, |x, _| match x {
        0..20 => [200, 0, 0, 255],
        20..40 => [0, 0, 200, 255],
        40..50 => [100, 100, 100, 255],
        _ => [140, 140, 140, 255],
    });
    let d = run("stylize.glowingEdges", json!({"edgeWidth": 4, "edgeBrightness": 6, "smoothness": 1}), &src, (w, h));
    let at = |x: usize, y: usize| d[y * w + x];
    assert_eq!(at(20, 20), [255, 0, 255, 255], "red and blue change, green doesn't");
    assert_eq!(at(50, 20), [120, 120, 120, 255], "a change of 40 at half of 6 times as bright");
    // The line is as wide as Edge Width, half on each side.
    let line: Vec<usize> = (0..30).filter(|x| at(*x, 20)[0] > 0).collect();
    assert_eq!(line, [18, 19, 20, 21]);
    // No line runs along the picture's border.
    for y in [0, h - 1] {
        assert_eq!((at(10, y), at(0, y)), ([0, 0, 0, 255], [0, 0, 0, 255]));
    }
}

#[test]
fn glowing_edges_smoothness_leaves_out_small_details() {
    let (w, h) = (40, 40);
    let speck = image(w, h, |x, y| if (18..20).contains(&x) && (18..20).contains(&y) { [0, 0, 0, 255] } else { [255; 4] });
    let lit = |smoothness: f64| {
        let d = run("stylize.glowingEdges", json!({"smoothness": smoothness}), &speck, (w, h));
        d.iter().filter(|p| p[0] > 0).count()
    };
    assert!(lit(1.0) > 0, "a small speck has edges");
    assert_eq!(lit(5.0), 0, "the default Smoothness leaves it out");
}

#[test]
fn glowing_edges_keep_a_shapes_outline_and_line_it() {
    let (w, h) = (80, 80);
    let shape = disc(w, h);
    let d = run("stylize.glowingEdges", json!({}), &shape, (w, h));
    assert!(d.iter().zip(shape.as_chunks::<4>().0).all(|(a, b)| a[3] == b[3]), "the shape keeps its coverage");
    let from_center = |r: usize| d[40 * w + 40 + r];
    // The disc meets its rim in one line, the rim meets white in another, black between.
    assert_eq!(from_center(0), [0, 0, 0, 255]);
    assert!(from_center(23)[0] == 255 && from_center(29)[0] == 255, "{:?} {:?}", from_center(23), from_center(29));
    assert_eq!(from_center(26), [0, 0, 0, 255]);
}

/// The border of a see-through picture is no edge either, nor is a shape's own bounds inside the
/// soft falloff of a blur before this effect.
#[test]
fn glowing_edges_draw_no_line_at_the_bounds_of_translucent_art() {
    let (w, h) = (40, 40);
    let p = json!({"edgeWidth": 2, "smoothness": 1, "edgeBrightness": 6});
    let d = run("stylize.glowingEdges", p.clone(), &image(w, h, |_, _| [0, 0, 0, 128]), (w, h));
    assert_eq!(d, vec![[0, 0, 0, 128]; w * h]);
    // Black fading out over 20 pixels, the object's side in the middle of the fade.
    let fade = image(w, h, |x, _| [0, 0, 0, 255 - (x.clamp(10, 30) - 10) as u8 * 12]);
    let mut d = fade.clone();
    let object = PixelSpace { size: Vec2::new(20.0, 200.0), center: Point::new(10.0, 20.0), ..space(w, h) };
    parsed("stylize.glowingEdges", p).apply(&mut d, w, h, &object);
    let straight = |x: usize| f64::from(d[4 * (20 * w + x)]) * 255.0 / f64::from(fade[4 * (20 * w + x) + 3]);
    // The fade changes by 12 a pixel, over two pixels, 3 times as bright.
    let glows: Vec<f64> = (12..28).map(straight).collect();
    assert!(glows.iter().all(|v| (65.0..79.0).contains(v)), "the fade glows evenly: {glows:?}");
}

/// Diffuse Glow without a glow only adds grain, which no other pixel decides.
#[test]
fn diffuse_glow_without_a_glow_reads_nothing_around_a_pixel() {
    assert_eq!(parsed("distort.diffuseGlow", json!({"glowAmount": 0})).reach(1.0), Some(0.0));
    assert_eq!(parsed("distort.diffuseGlow", json!({"glowAmount": 0})).pixels_around(), 0.0);
    assert!(parsed("distort.diffuseGlow", json!({"glowAmount": 1})).reach(1.0) > Some(0.0));
}

/// Lines keep their width in points when the pixels are smaller.
#[test]
fn glowing_edges_lines_are_as_wide_at_any_resolution() {
    let widths = [1usize, 4].map(|k| {
        let (w, h) = (40 * k, 20 * k);
        let mut d = image(w, h, |x, _| if x < w / 2 { [0, 0, 0, 255] } else { [255; 4] });
        let fine = PixelSpace { to_doc: Affine::scale(1.0 / k as f64), px: 1.0 / k as f64, center: Point::new(20.0, 10.0), ..space(40, 20) };
        parsed("stylize.glowingEdges", json!({"edgeWidth": 6})).apply(&mut d, w, h, &fine);
        d.as_chunks::<4>().0[..w].iter().filter(|p| p[0] > 0).count() / k
    });
    assert_eq!(widths, [6, 6]);
}

/// In pixels 3 pt across a line 1 pt wide brightens the whole pixel beside an edge.
/// [`PixelFx::pixels_around`] counts that pixel.
#[test]
fn glowing_edges_reach_holds_the_pixel_a_thin_line_reads_in_a_coarse_raster() {
    let (w, h) = (20usize, 10usize);
    let coarse = PixelSpace { to_doc: Affine::scale(3.0), px: 3.0, center: Point::new(30.0, 15.0), size: Vec2::new(60.0, 30.0), ..space(w, h) };
    let fx = parsed("stylize.glowingEdges", json!({"edgeWidth": 1, "smoothness": 1, "edgeBrightness": 20}));
    let mut d = image(w, h, |x, _| if x < w / 2 { [0, 0, 0, 255] } else { [255; 4] });
    fx.apply(&mut d, w, h, &coarse);
    let row = &d.as_chunks::<4>().0[5 * w..6 * w];
    assert!(row[w / 2 - 1][0] > 0 && row[w / 2 - 2][0] == 0, "one pixel beside the edge glows: {row:?}");
    let reach = looks(&fx, coarse.px);
    assert!(reach >= coarse.px, "a color {} pt away decides the pixel, past a reach of {reach} pt", coarse.px);
}

/// Whether anything is painted two pixels past the corner pixel of an object decides that pixel's
/// tone on the paper, and with it the pixels around it that the filter reads the tone for.
/// [`PixelFx::pixels_around`] counts both steps.
#[test]
fn the_coverage_that_decides_a_tone_counts_towards_the_reach() {
    let side = 12usize;
    // The farthest changed pixel: the corner itself, and the one beside it that a thin line reaches.
    for (id, p, px, far) in [
        ("distort.diffuseGlow", json!({"graininess": 0}), 30.0, 2),
        ("stylize.glowingEdges", json!({"edgeWidth": 1, "smoothness": 1, "edgeBrightness": 20}), 3.0, 3),
    ] {
        let fx = parsed(id, p);
        // A black square of 6 pixels a side, half covered at its last corner.
        let run = |speck: bool| {
            let mut d = image(side, side, |x, y| match (x, y) {
                (8, 8) => [0, 0, 0, 128],
                (10, 10) if speck => [0, 0, 0, 255],
                _ if (3..9).contains(&x) && (3..9).contains(&y) => [0, 0, 0, 255],
                _ => [0; 4],
            });
            let size = 6.0 * px;
            let coarse =
                PixelSpace { to_doc: Affine::scale(px), px, center: Point::new(size, size), size: Vec2::new(size, size), ..space(side, side) };
            fx.apply(&mut d, side, side, &coarse);
            d
        };
        let (without, with) = (run(false), run(true));
        let changed = without.as_chunks::<4>().0.iter().zip(with.as_chunks::<4>().0).enumerate().filter(|(_, (a, b))| a != b);
        let from_speck = |i: usize| (i % side).abs_diff(10).max((i / side).abs_diff(10));
        let farthest = changed.map(|(i, _)| from_speck(i)).max();
        assert_eq!(farthest, Some(far), "{id}: pixels between the speck and the farthest one it changes");
        let reach = looks(&fx, px);
        assert!(reach >= far as f64 * px, "{id}: coverage {} pt away decides a pixel, past a reach of {reach} pt", far as f64 * px);
    }
}

/// The pixels a view of part of the object draws match the whole object's: [`PixelFx::reach`] and
/// [`PixelFx::pixels_around`] are as far as each effect looks.
#[test]
fn a_part_of_the_object_draws_as_in_the_whole() {
    let (w, h, cut) = (200usize, 60usize, 80usize);
    let art = |x: usize, y: usize| [(x * 37 % 256) as u8, if (x / 9 + y / 7).is_multiple_of(2) { 230 } else { 30 }, (y * 4) as u8, 255];
    let whole = image(w, h, art);
    for (id, p) in [
        ("distort.glass", json!({"distortion": 8})),
        ("distort.oceanRipple", json!({"rippleMagnitude": 9})),
        ("distort.diffuseGlow", json!({})),
        ("stylize.glowingEdges", json!({"edgeWidth": 6})),
    ] {
        let fx = parsed(id, p.clone());
        let reach = looks(&fx, 1.0).ceil() as usize;
        let all = run(id, p, &whole, (w, h));
        // The raster starts `cut` pixels into the object.
        let mut part = image(w - cut, h, |x, y| art(x + cut, y));
        let there = PixelSpace { to_doc: Affine::translate((cut as f64, 0.0)), ..space(w, h) };
        fx.apply(&mut part, w - cut, h, &there);
        for (i, p) in part.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % (w - cut), i / (w - cut));
            if x >= reach {
                let q = all[y * w + x + cut];
                let off = [0, 1, 2, 3].map(|c| p[c].abs_diff(q[c])).into_iter().max().unwrap();
                assert!(off <= 2, "{id} at ({x}, {y}): {p:?}, in the whole {q:?}");
            }
        }
    }
}

/// Both of Ocean Ripple's shifts at their longest, turned by 45°, make one of 1.41 times that along
/// one side of the object's bounds. The color still comes from within the bounds.
#[test]
fn turned_ripples_take_colors_from_within_the_bounds() {
    let length = 40.0;
    let far = 2.0f64.sqrt();
    for n in [-far, -1.0, 1.0, far] {
        for at in [-19.5, -3.0, 0.0, 12.0, 19.5] {
            let from = at + distort::inward(n, at, length, 80.0);
            // The longest shift ends at the bound.
            let bound = 0.5 * length * n.signum();
            assert!((from - bound).abs() < 1e-9, "a shift by {n} at {at} ends at {from}, not {bound}");
        }
    }
}
