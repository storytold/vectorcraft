//! Effect › Brush Strokes: clean flat color, the object's shape, true black and stroke directions.

use craft_geom::{Affine, Point};
use serde_json::json;
use vectorcraft_doc::Effect;

use super::*;
use crate::{RasterFx, raster_effects};

const ALL: [&str; 8] = ["accentedEdges", "angledStrokes", "crosshatch", "darkStrokes", "inkOutlines", "spatter", "sprayedStrokes", "sumiE"];

/// A `w` × `h` raster whose pixels are document points (origin top-left), of an object that fills it.
fn space(w: usize, h: usize) -> PixelSpace {
    let (w, h) = (w as f64, h as f64);
    PixelSpace {
        to_doc: Affine::IDENTITY,
        px: 1.0,
        center: Point::new(w / 2.0, h / 2.0),
        size: craft_geom::Vec2::new(w, h),
        channels: Channels::Rgb,
        line: 1.0,
        extent: 0.5 * w.hypot(h),
    }
}

fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<[u8; 4]> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect()
}

/// `src` (premultiplied, `w` pixels wide) through Effect › Brush Strokes › `id`.
fn run_in(id: &str, p: serde_json::Value, src: &[[u8; 4]], w: usize, space: &PixelSpace) -> Vec<[u8; 4]> {
    let e = Effect { id: format!("brushStrokes.{id}"), params: p, visible: true };
    let list = raster_effects(&[e]);
    let Some(RasterFx::Pixel(fx)) = list.first() else { panic!("{id}: {list:?}") };
    let mut out = src.as_flattened().to_vec();
    fx.apply(&mut out, w, src.len() / w, space);
    out.as_chunks::<4>().0.to_vec()
}

fn run(id: &str, p: serde_json::Value, src: &[[u8; 4]], w: usize) -> Vec<[u8; 4]> {
    run_in(id, p, src, w, &space(w, src.len() / w))
}

fn gray(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

/// Speckle of `x`, `y`: 0..64.
fn speckle(x: usize, y: usize) -> u8 {
    let h = (x as u32).wrapping_mul(374_761_393).wrapping_add((y as u32).wrapping_mul(668_265_263));
    ((h ^ (h >> 13)).wrapping_mul(1_274_126_177) >> 26) as u8
}

/// The summed difference of the first channel between pixels `d` apart, over the columns `xs`, 8
/// pixels in from the raster's edges.
fn change(px: &[[u8; 4]], w: usize, xs: std::ops::Range<usize>, (dx, dy): (isize, isize)) -> u32 {
    let h = px.len() / w;
    let at = |x: usize, y: usize| px[y * w + x][0];
    let mut sum = 0;
    for y in 8..h - 8 {
        for x in xs.clone() {
            sum += u32::from(at(x, y).abs_diff(at(x.wrapping_add_signed(dx), y.wrapping_add_signed(dy))));
        }
    }
    sum
}

/// Along a right diagonal stroke (rising to the right) and along a left diagonal one.
const RISING: (isize, isize) = (1, -1);
const FALLING: (isize, isize) = (1, 1);

#[test]
fn smear_prefilter_softens_gradually_as_samples_get_farther_apart() {
    let sigma = brushstrokes::smear_prefilter_sigma;
    for gap in [0.0, 0.5, 1.0] {
        assert_eq!(sigma(gap), 0.0);
    }
    let near = sigma(1.0001);
    assert!(near > 0.0 && near < 0.01);
    let (medium, wide) = (sigma(2.0), sigma(100.0));
    assert!(near < medium && medium < wide);
    assert!((wide - 50.0).abs() < 0.01);
}

#[test]
fn smeared_colors_change_gradually_through_a_one_pixel_sample_gap() {
    let (w, h) = (40, 9);
    let src = image(w, h, |_, y| gray(if y == h / 2 { 255 } else { 0 }));
    let place = pixelate::Place::new(&space(w, h), w, h).unwrap();
    let center = place.at(w / 2, h / 2);
    let dir = StrokeDirection::Horizontal.along();
    // A horizontal stroke along the white row has 16 samples and zero shift.
    let color = |gap: f64| brushstrokes::Smear::new(&src, w, h, &place, 15.0 * gap).stroke(0, center, dir, 0.0);
    let (below, above) = (color(0.999), color(1.001));
    for (a, b) in below.into_iter().zip(above) {
        assert!((a - b).abs() < 0.01, "{below:?} and {above:?}");
    }
}

#[test]
fn flat_color_stays_flat_up_to_the_edge() {
    let (w, h) = (40, 32);
    let src = image(w, h, |_, _| [120, 90, 60, 255]);
    for id in ALL {
        for p in [json!({}), json!({"sharpness": 20, "strength": 3, "contrast": 40, "darkIntensity": 50, "blackIntensity": 10})] {
            assert_eq!(run(id, p.clone(), &src, w), src, "{id} {p}");
        }
    }
}

/// The colors at an antialiased edge are rounded to its coverage. They are no second tone, so
/// the disc isn't stretched to black.
#[test]
fn an_antialiased_disc_of_one_color_keeps_it() {
    let w = 40;
    let src = image(w, w, |x, y| {
        let r = (x as f64 - 19.5).hypot(y as f64 - 19.5);
        let a = (16.0 - r + 0.5).clamp(0.0, 1.0);
        [99.0, 123.0, 133.0, 255.0].map(|v| (v * a).round() as u8)
    });
    let most = json!({"smoothness": 1, "edgeBrightness": 50, "sharpness": 20, "strength": 3, "sprayRadius": 25, "contrast": 30});
    for id in ALL {
        for p in [json!({}), most.clone()] {
            let d = run(id, p.clone(), &src, w);
            for (i, (a, b)) in d.iter().zip(&src).enumerate().filter(|(_, (_, b))| b[3] == 255) {
                assert_eq!(a, b, "{id} {p} at {i}");
            }
        }
    }
}

/// Where a pixel is four points wide, as in a view zoomed out, lines a cell wide are drawn
/// fainter, so they change the picture about as much as at full size.
#[test]
fn lines_are_fainter_where_pixels_are_wide() {
    let square = |n: usize| image(n, n, |x, y| gray(if (n / 3..2 * n / 3).contains(&x) && (n / 3..2 * n / 3).contains(&y) { 60 } else { 210 }));
    for id in ["accentedEdges", "inkOutlines"] {
        let change = |n: usize| {
            let (src, px) = (square(n), 96.0 / n as f64);
            let space = PixelSpace { px, to_doc: Affine::scale(px), center: Point::new(48.0, 48.0), ..space(96, 96) };
            let d = run_in(id, json!({"darkIntensity": 0, "lightIntensity": 0}), &src, n, &space);
            d.iter().zip(&src).map(|(a, b)| f64::from(a[0].abs_diff(b[0]))).sum::<f64>() / src.len() as f64
        };
        let (full, small) = (change(96), change(24));
        assert!(small > 0.5 * full && small < 2.0 * full, "{id}: {full} at full size, {small} at a quarter");
    }
}

/// Art painted at a low opacity has its tones stretched as opaque art has.
#[test]
fn translucent_art_turns_black_too() {
    let (src, w) = ramp_picture();
    let faint: Vec<[u8; 4]> = src.iter().map(|p| p.map(|v| (u32::from(v) * 102 / 255) as u8)).collect();
    for id in ["darkStrokes", "inkOutlines", "sumiE"] {
        let d = run(id, json!({}), &faint, w);
        let black = d.iter().filter(|p| **p == [0, 0, 0, 102]).count();
        assert!(black > src.len() / 20, "{id}: {black}");
    }
}

/// The strokes stay in their place when rounding puts the object's center a hair to the other
/// side of a pixel's edge.
#[test]
fn strokes_stay_when_the_center_is_rounded() {
    let w = 90;
    let src = image(w, w, |x, y| gray(90 + speckle(x, y)));
    let at =
        |nudge: f64| PixelSpace { px: 1.0 / 3.0, to_doc: Affine::scale(1.0 / 3.0), center: Point::new(15.0 + nudge, 15.0 - nudge), ..space(30, 30) };
    for id in ["crosshatch", "darkStrokes"] {
        let d = run_in(id, json!({}), &src, w, &at(0.0));
        for nudge in [1e-12, -1e-12] {
            assert_eq!(run_in(id, json!({}), &src, w, &at(nudge)), d, "{id} moved by {nudge}");
        }
    }
}

/// The coverage stays as it was at every pixel, soft edges included, and clear pixels stay clear.
#[test]
fn every_filter_keeps_the_objects_shape() {
    let (w, h) = (48, 40);
    let src = image(w, h, |x, y| {
        let a = match (x, y) {
            (10..38, 8..32) => 255u32,
            (9 | 38, 8..32) => 100,
            _ => 0,
        };
        [40 + 2 * u32::from(speckle(x, y)), 60, 20 + 4 * x as u32, 255].map(|v| (v * a / 255) as u8)
    });
    for id in ALL {
        let d = run(id, json!({"sprayRadius": 25, "strokeLength": 20}), &src, w);
        assert_ne!(d, src, "{id}");
        for (i, (a, b)) in d.iter().zip(&src).enumerate() {
            assert_eq!(a[3], b[3], "{id} at {i}");
            assert!(b[3] > 0 || *a == [0; 4], "{id} at {i}: {a:?}");
        }
    }
}

/// Spatter and Sprayed Strokes move the object's own colors about, also next to its edge, where
/// nothing from beyond it shows.
#[test]
fn sprayed_colors_come_from_the_object_alone() {
    let (w, h) = (48, 40);
    let colors = [[200, 40, 40, 255], [40, 160, 60, 255], [240, 220, 90, 255]];
    let src = image(w, h, |x, y| if (4..44).contains(&x) && (4..36).contains(&y) { colors[(x / 5 + y / 4) % 3] } else { [0; 4] });
    for id in ["spatter", "sprayedStrokes"] {
        let d = run(id, json!({"sprayRadius": 25}), &src, w);
        assert_ne!(d, src, "{id}");
        let moved = d.iter().zip(&src).filter(|(a, b)| b[3] > 0 && a != b).count();
        assert!(moved > 300, "{id}: {moved} pixels changed");
        assert!(d.iter().all(|c| *c == [0; 4] || colors.contains(c)), "{id}");
        assert_eq!(run(id, json!({"sprayRadius": 0}), &src, w), src, "{id} at radius 0");
    }
}

/// A gray ramp from 40 to 199, two pixels per tone, with nothing black or white in it.
fn ramp_picture() -> (Vec<[u8; 4]>, usize) {
    (image(320, 24, |x, _| gray(40 + (x / 2) as u8)), 320)
}

/// The share of the pixels that `f` takes.
fn share(px: &[[u8; 4]], f: impl Fn(u8) -> bool) -> f64 {
    px.iter().filter(|p| f(p[0])).count() as f64 / px.len() as f64
}

#[test]
fn intensities_turn_a_share_of_the_picture_black_and_white() {
    let (src, w) = ramp_picture();
    let (black, white) = (|v: u8| v == 0, |v: u8| v == 255);
    for (id, dark, light, step) in
        [("darkStrokes", "blackIntensity", "whiteIntensity", 0.05), ("inkOutlines", "darkIntensity", "lightIntensity", 0.01)]
    {
        for (b, l) in [(6, 2), (10, 4)] {
            let d = run(id, json!({ dark: b, light: l }), &src, w);
            let (dark_share, light_share) = (share(&d, black), share(&d, white));
            assert!((dark_share - step * f64::from(b)).abs() < 0.03, "{id} {b}: {dark_share} black");
            assert!((light_share - step * f64::from(l)).abs() < 0.03, "{id} {l}: {light_share} white");
        }
        let d = run(id, json!({ dark: 0, light: 0 }), &src, w);
        assert_eq!((share(&d, black), share(&d, white)), (0.0, 0.0), "{id} at 0");
    }
    let sumi = |contrast: f64| run("sumiE", json!({"contrast": contrast}), &src, w);
    let (none, some, most) = (sumi(0.0), sumi(16.0), sumi(40.0));
    assert_eq!((share(&none, black), share(&none, white)), (0.0, 0.0), "Sumi-e at contrast 0");
    assert!(share(&some, black) > 0.1 && share(&some, white) > 0.1, "{} black, {} white", share(&some, black), share(&some, white));
    assert!(share(&most, black) > share(&some, black) && share(&most, white) > share(&some, white));
}

/// A share that ends just where a tone does takes that tone alone; one that ends within a tone
/// takes all of it. In a raster one pixel high the strokes change nothing.
#[test]
fn a_share_takes_no_tone_past_its_end() {
    let dark = |tones: [u8; 5], black: u8, white: u8| {
        let d = run("darkStrokes", json!({"blackIntensity": black, "whiteIntensity": white}), &tones.map(gray), 5);
        d.iter().map(|p| p[0]).collect::<Vec<u8>>()
    };
    let (one_dark, one_light) = ([50, 100, 100, 100, 100], [150, 150, 150, 150, 200]);
    assert_eq!(dark(one_dark, 4, 0), [0, 62, 62, 62, 62], "20% is the darkest pixel");
    assert_eq!(dark(one_dark, 5, 0), [0; 5], "25% reaches into the next tone");
    assert_eq!(dark(one_light, 0, 4), [191, 191, 191, 191, 255], "20% is the lightest pixel");
    assert_eq!(dark(one_light, 0, 5), [255; 5], "25% reaches into the next tone");
}

/// Where pixels are wider than a point the cells are pixels, and the filters look as many of them
/// farther as they say.
#[test]
fn a_view_zoomed_out_looks_no_farther_than_the_reach_and_its_pixels() {
    let (w, h) = (120, 24);
    let cases = [
        ("accentedEdges", json!({"edgeWidth": 1, "edgeBrightness": 50, "smoothness": 1})),
        ("angledStrokes", json!({"strokeLength": 3, "sharpness": 10})),
        ("crosshatch", json!({"strokeLength": 3, "sharpness": 20, "strength": 3})),
        ("spatter", json!({"sprayRadius": 25})),
        ("sprayedStrokes", json!({"sprayRadius": 25})),
    ];
    for (id, p) in cases {
        let effects = raster_effects(&[Effect { id: format!("brushStrokes.{id}"), params: p.clone(), visible: true }]);
        let Some(RasterFx::Pixel(fx)) = effects.first() else { panic!("{id}: {effects:?}") };
        for px in [1.5, 8.0, 40.0] {
            let Some(reach) = fx.reach(1.0) else { panic!("{id} looks at the whole object") };
            let cut = 20 + (reach / px + fx.pixels_around()).ceil() as usize;
            let space = PixelSpace { px, to_doc: Affine::scale(px), center: Point::new(60.0 * px, 12.0 * px), ..space(w, h) };
            let art = |far: u8| {
                let src = image(w, h, |x, y| gray(if x < cut { 100 + speckle(x, y) } else { far }));
                run_in(id, p.clone(), &src, w, &space)
            };
            let (dark, light) = (art(0), art(255));
            for (i, (a, b)) in dark.iter().zip(&light).enumerate().filter(|(i, _)| i % w < 20) {
                assert_eq!(a, b, "{id} at pixel {}, {}, {px} points wide", i % w, i / w);
            }
        }
    }
}

/// A light fill turns black with the dark block on it when the block is smaller than the share of
/// the picture that is to turn black. White paper stays white.
#[test]
fn a_share_larger_than_the_dark_part_turns_a_light_fill_black_but_not_white() {
    let (w, h) = (60, 40);
    let block = |fill: u8| image(w, h, move |x, y| gray(if (20..40).contains(&x) && (14..26).contains(&y) { 50 } else { fill }));
    for id in ["darkStrokes", "inkOutlines", "sumiE"] {
        for (fill, after) in [(200, 0), (255, 255)] {
            let d = run(id, json!({"contrast": 40}), &block(fill), w);
            assert_eq!((d[4 * w + 4], d[20 * w + 30]), (gray(after), gray(0)), "{id} on a fill of {fill}");
        }
    }
}

/// What an object leaves clear of its bounds counts as white in the shares, and clear pixels
/// beyond its bounds take no part in them.
#[test]
fn the_clear_part_of_the_bounds_takes_a_share_of_the_tones() {
    let w = 60;
    // 24 points wide, the first 10 of them dark, `above` rows down in the raster.
    let object = |above: usize| {
        image(w, 40 + 2 * above, move |x, y| match x {
            _ if !(above..above + 40).contains(&y) => [0; 4],
            0..10 => gray(120),
            10..24 => gray(200),
            _ => [0; 4],
        })
    };
    let light = |id: &str, above: usize, bounds: f64| {
        let space = PixelSpace {
            center: Point::new(0.5 * bounds, above as f64 + 20.0),
            size: craft_geom::Vec2::new(bounds, 40.0),
            ..space(w, 40 + 2 * above)
        };
        let d = run_in(id, json!({"darkIntensity": 30, "contrast": 40}), &object(above), w, &space);
        d[(above + 20) * w + 18]
    };
    for id in ["darkStrokes", "inkOutlines", "sumiE"] {
        assert_eq!(light(id, 0, 24.0), gray(255), "{id} in its own bounds");
        assert_eq!(light(id, 0, 60.0), gray(0), "{id} in wider bounds");
        assert_eq!(light(id, 20, 24.0), gray(255), "{id} in its own bounds in a larger raster");
        assert_eq!(light(id, 20, 60.0), gray(0), "{id} in wider bounds in a larger raster");
    }
}

/// A clear column leaves brush strokes unchanged on a grid turned 45 degrees.
#[test]
fn a_clear_column_keeps_rotated_brush_strokes_the_same() {
    let (w, h) = (40, 40);
    let to_doc = Affine::rotate(std::f64::consts::FRAC_PI_4);
    let space = PixelSpace { to_doc, center: to_doc * Point::new(20.0, 20.0), size: craft_geom::Vec2::new(23.4, 23.4), ..space(w, h) };
    let padded_space = PixelSpace { to_doc: to_doc * Affine::translate((-1.0, 0.0)), ..space };
    let src = image(w, h, |x, y| if (7..33).contains(&x) && (13..27).contains(&y) { gray(if x < 20 { 120 } else { 200 }) } else { [0; 4] });
    let padded = image(w + 1, h, |x, y| if x == 0 { [0; 4] } else { src[y * w + x - 1] });
    let params = json!({"blackIntensity": 0, "whiteIntensity": 8, "darkIntensity": 0, "lightIntensity": 40, "contrast": 40});
    for id in ["darkStrokes", "inkOutlines", "sumiE"] {
        let out = run_in(id, params.clone(), &src, w, &space);
        let padded_out = run_in(id, params.clone(), &padded, w + 1, &padded_space);
        for (row, padded_row) in out.chunks_exact(w).zip(padded_out.chunks_exact(w + 1)) {
            assert_eq!(row, &padded_row[1..], "{id}");
        }
    }
}

/// Art that fills bounds of a fractional size leaves nothing clear, so its lightest tone still turns
/// white. With its middle row clear, that third of the bounds is all of a 20% share. A quarter turn
/// changes neither.
#[test]
fn a_partly_covered_last_row_counts_as_any_other() {
    let (w, h) = (100, 3);
    let upright = PixelSpace { center: Point::new(50.0, 1.2), size: craft_geom::Vec2::new(100.0, 2.4), ..space(w, h) };
    let to_doc = Affine::rotate(std::f64::consts::FRAC_PI_2);
    let turned = PixelSpace { to_doc, center: to_doc * upright.center, size: craft_geom::Vec2::new(2.4, 100.0), ..upright };
    let light = |space: &PixelSpace, middle: bool, white: u8| {
        let src = image(w, h, |x, y| {
            let tone = gray(if x < 50 { 120 } else { 200 });
            match y {
                1 if !middle => [0; 4],
                2 => tone.map(|v| (u32::from(v) * 102 / 255) as u8),
                _ => tone,
            }
        });
        run_in("darkStrokes", json!({"blackIntensity": 0, "whiteIntensity": white}), &src, w, space)[80]
    };
    for (space, name) in [(&upright, "upright"), (&turned, "turned")] {
        assert_eq!(light(space, true, 2), gray(255), "{name}, full");
        assert_eq!(light(space, false, 4), gray(200), "{name}, with a clear row");
    }
}

/// On a grid turned 45 degrees the clear part of a thin strip is what its cells leave clear, however
/// far the number of cells in the strip is from its area.
#[test]
fn a_turned_strip_counts_its_own_cells() {
    let w = 46;
    let to_doc = Affine::rotate(std::f64::consts::FRAC_PI_4);
    // A strip 60 points long around `center`, painted up to `end` along it: dark in the first half
    // of the paint and light in the second. The result `at` a pixel.
    let strip = |center: Point, thick: f64, end: f64, white: u8, at: (usize, usize)| {
        let center = to_doc * center;
        let space = PixelSpace { to_doc, center, size: craft_geom::Vec2::new(60.0, thick), ..space(w, w) };
        let src = image(w, w, |x, y| {
            let q = to_doc * Point::new(x as f64 + 0.5, y as f64 + 0.5) - center;
            if q.x.abs() > 30.0 || q.x > end || q.y.abs() > 0.5 * thick + 0.3 {
                return [0; 4];
            }
            gray(if q.x < 0.5 * (end - 30.0) { 120 } else { 200 })
        });
        assert_eq!(src[at.1 * w + at.0], gray(200));
        run_in("darkStrokes", json!({"blackIntensity": 0, "whiteIntensity": white}), &src, w, &space)[at.1 * w + at.0]
    };
    // One line of cell centers in the strip, all painted, where the area says two.
    assert_eq!(strip(Point::new(22.5, 22.5), 1.4, 30.0, 2, (36, 8)), gray(255), "full");
    // Two lines, painted halfway, where the area says one.
    assert_eq!(strip(Point::new(22.5, 23.0), 0.75, 0.0, 4, (19, 26)), gray(200), "half clear");
}

/// Ink Outlines draws the second line on the light side of an edge in a saturated color too, which
/// is no white paper.
#[test]
fn ink_outlines_draw_both_lines_in_a_bright_color() {
    let (w, h) = (48, 32);
    let src = image(w, h, |x, _| if x < 24 { [90, 0, 0, 255] } else { [255, 0, 0, 255] });
    let d = run("inkOutlines", json!({"darkIntensity": 0, "lightIntensity": 0}), &src, w);
    let row: Vec<u8> = (0..w).map(|x| d[16 * w + x][0]).collect();
    assert!(row[23] < 20 && row[24] > 200 && row[25] < 40, "{:?}", &row[20..28]);
}

/// A line thinner than the strokes are long goes; one as thick as half of them stays.
#[test]
fn crosshatch_drops_thin_lines() {
    let (w, h) = (48, 32);
    let line = |rows: std::ops::Range<usize>| image(w, h, move |_, y| gray(if rows.contains(&y) { 20 } else { 230 }));
    let darkest = |rows| {
        let d = run("crosshatch", json!({}), &line(rows), w);
        (8..h - 8).map(|y| d[y * w + 24][0]).min()
    };
    assert_eq!(darkest(16..17), Some(230), "one point thick");
    assert_eq!(darkest(14..18), Some(0), "four points thick");
}

/// Dark Strokes thickens a thin dark line on a light ground.
#[test]
fn dark_strokes_thicken_a_thin_line() {
    let (w, h) = (48, 32);
    let src = image(w, h, |_, y| gray(if y == 16 { 20 } else { 230 }));
    let d = run("darkStrokes", json!({"blackIntensity": 0, "whiteIntensity": 0}), &src, w);
    let [far, above, on, below] = [12, 15, 16, 17].map(|y| d[y * w + 24][0]);
    assert_eq!(far, 230);
    assert!(above < 200 && on < 200 && below < 200, "{above}, {on}, {below}");
}

/// On white paper Ink Outlines draws its second line along a soft edge only.
#[test]
fn ink_outlines_draw_the_line_on_paper_along_soft_edges() {
    let (w, h) = (48, 32);
    let darkest = |soft: bool| {
        let src = image(w, h, |x, _| {
            gray(match x {
                0..22 => 60,
                22 | 23 if !soft => 60,
                22 | 23 => 120,
                24 if soft => 190,
                25 if soft => 235,
                _ => 255,
            })
        });
        let d = run("inkOutlines", json!({"darkIntensity": 0, "lightIntensity": 0}), &src, w);
        (26..40).map(|x| d[16 * w + x][0]).min()
    };
    assert_eq!(darkest(false), Some(255), "a hard edge");
    assert_eq!(darkest(true), Some(0), "a soft edge");
}

/// Sumi-e's colors run into each other near an edge and stay as they are away from it.
#[test]
fn sumi_e_colors_run_into_each_other() {
    let (w, h) = (60, 30);
    let (red, blue) = ([200, 40, 40, 255], [40, 40, 200, 255]);
    let d = run("sumiE", json!({"contrast": 0}), &image(w, h, |x, _| if x < 30 { red } else { blue }), w);
    let at = |x: usize| d[15 * w + x];
    assert_eq!((at(10), at(50)), (red, blue));
    assert!(at(28)[2] > 80 && at(31)[0] > 80, "{:?}, {:?}", at(28), at(31));
}

/// Stretching the tones of a colored object darkens and lightens each color without graying it.
#[test]
fn stretched_tones_keep_their_hue() {
    let (w, h) = (90, 30);
    let src = image(w, h, |x, _| match x / 30 {
        0 => [60, 20, 20, 255],
        1 => [40, 100, 160, 255],
        _ => [220, 200, 110, 255],
    });
    for id in ["darkStrokes", "sumiE"] {
        let d = run(id, json!({"blackIntensity": 6, "whiteIntensity": 3, "contrast": 30}), &src, w);
        let at = |x: usize| d[15 * w + x];
        assert_eq!(at(10), gray(0), "{id}: the darkest third is black");
        let [r, _, b, _] = at(45);
        assert!(b > 2 * r, "{id}: blue stays blue, {:?}", at(45));
        let [r, g, b, _] = at(80);
        assert_eq!(r, 255, "{id}: {:?}", at(80));
        assert!((225..240).contains(&g) && (120..135).contains(&b), "{id}: yellow stays yellow, {:?}", at(80));
    }
}

/// Dark areas get right diagonal strokes and light areas left diagonal ones; the ends of
/// Direction Balance leave one direction.
#[test]
fn angled_strokes_run_right_in_the_dark_and_left_in_the_light() {
    let (w, h) = (128, 64);
    let src = image(w, h, |x, y| gray(if x < 64 { 10 } else { 180 } + speckle(x, y)));
    let (dark, light) = (16..48, 80..112);
    let d = run("angledStrokes", json!({}), &src, w);
    let ways = |d: &[[u8; 4]], xs: &std::ops::Range<usize>| (change(d, w, xs.clone(), RISING), change(d, w, xs.clone(), FALLING));
    let (rising, falling) = ways(&d, &dark);
    assert!(2 * rising < falling, "dark: {rising} along right diagonals, {falling} along left ones");
    let (rising, falling) = ways(&d, &light);
    assert!(2 * falling < rising, "light: {rising} along right diagonals, {falling} along left ones");
    let (left, right) =
        (run("angledStrokes", json!({"directionBalance": 0}), &src, w), run("angledStrokes", json!({"directionBalance": 100}), &src, w));
    for xs in [&dark, &light] {
        let (rising, falling) = ways(&left, xs);
        assert!(2 * falling < rising, "balance 0: {rising} and {falling}");
        let (rising, falling) = ways(&right, xs);
        assert!(2 * rising < falling, "balance 100: {rising} and {falling}");
    }
}

/// The hatching runs along both diagonals, and each pass makes it stronger.
#[test]
fn crosshatch_hatches_along_both_diagonals() {
    let (w, h) = (96, 64);
    let src = image(w, h, |x, y| gray(90 + speckle(x, y)));
    let contrast = |d: &[[u8; 4]]| change(d, w, 16..80, (2, 0));
    let passes = [1, 2, 3].map(|n| run("crosshatch", json!({"strength": n}), &src, w));
    let one = &passes[0];
    let (rising, falling) = (change(one, w, 16..80, RISING), change(one, w, 16..80, FALLING));
    assert!(rising < 2 * falling && falling < 2 * rising, "both ways alike: {rising} and {falling}");
    let across = change(one, w, 16..80, (2, 0));
    assert!(6 * rising.max(falling) < 5 * across, "{rising} and {falling} along the strokes, {across} across them");
    let [a, b, c] = passes.each_ref().map(|d| contrast(d));
    assert!(a < b && b < c, "{a}, {b}, {c}");
}

/// A Transform effect after Crosshatch turns the hatching with the art: an eighth of a turn lays it
/// along the rows and columns. One before Crosshatch leaves it on the diagonals.
#[test]
fn a_transform_after_crosshatch_turns_both_directions() {
    let (w, h) = (96, 64);
    let src = image(w, h, |x, y| gray(90 + speckle(x, y)));
    let paint = Effect { id: "brushStrokes.crosshatch".into(), params: json!({}), visible: true };
    let turn = Effect { id: "distort.transform".into(), params: json!({"rotate": 45}), visible: true };
    let through = |effects: &[Effect]| {
        let list = raster_effects(effects);
        let Some(RasterFx::Pixel(fx)) = list.first() else { panic!("{list:?}") };
        let mut out = src.as_flattened().to_vec();
        fx.apply(&mut out, w, h, &space(w, h));
        out.as_chunks::<4>().0.to_vec()
    };
    let turned = through(&[paint.clone(), turn.clone()]);
    let [rows, columns, across] = [(1, 0), (0, 1), (2, 2)].map(|d| change(&turned, w, 16..80, d));
    assert!(6 * rows.max(columns) < 5 * across, "{rows} and {columns} along the strokes, {across} across them");
    assert_eq!(through(&[turn, paint.clone()]), through(&[paint]), "the Transform effect first");
}

/// Dark lines on the dark side of an edge, a light gap beside it and a second dark line beyond.
#[test]
fn ink_outlines_draw_a_double_line_along_an_edge() {
    let (w, h) = (48, 32);
    let src = image(w, h, |x, _| gray(if x < 24 { 90 } else { 210 }));
    let d = run("inkOutlines", json!({"darkIntensity": 0, "lightIntensity": 0}), &src, w);
    let row: Vec<u8> = (0..w).map(|x| d[16 * w + x][0]).collect();
    assert_eq!((row[10], row[38]), (90, 210), "away from the edge nothing changes");
    assert!(row[23] < 20 && row[24] > 210 && row[25] < 40, "{:?}", &row[20..28]);
}

/// Sumi-e's outlines lie on the dark side of an edge; Stroke Width widens them and Stroke
/// Pressure makes them blacker.
#[test]
fn sumi_e_outlines_the_dark_side_of_an_edge() {
    let (w, h) = (64, 32);
    let src = image(w, h, |x, _| gray(if x < 32 { 150 } else { 210 }));
    let lost = |width: f64, pressure: f64| {
        let d = run("sumiE", json!({"strokeWidth": width, "strokePressure": pressure, "contrast": 0}), &src, w);
        assert_eq!((d[16 * w + 8][0], d[16 * w + 40][0]), (150, 210), "width {width}, pressure {pressure}");
        (20..31).map(|x| u32::from(150 - d[16 * w + x][0].min(150))).sum::<u32>()
    };
    let (thin, wide, heavy) = (lost(3.0, 0.0), lost(15.0, 0.0), lost(3.0, 5.0));
    assert!(thin > 10 && wide > 3 * thin && heavy > 3 * thin, "{thin}, {wide}, {heavy}");
}

/// No panic, and the coverage kept, on rasters of one pixel, clear rasters and spaces that are
/// tiny, huge or not finite.
#[test]
fn odd_rasters_and_spaces_survive() {
    let (w, h) = (9, 7);
    let src = image(w, h, |x, y| if x == 0 { [0; 4] } else { [(x * 25) as u8, (y * 30) as u8, 90, 255] });
    let base = space(w, h);
    let spaces = [
        PixelSpace { px: 1e-9, ..space(w, h) },
        PixelSpace { px: 1e9, center: Point::new(f64::MAX, -1e300), ..space(w, h) },
        PixelSpace { px: f64::NAN, ..space(w, h) },
        PixelSpace { to_doc: Affine::scale(0.0), ..space(w, h) },
        base,
    ];
    let most = json!({"edgeWidth": 14, "smoothness": 15, "strokeLength": 50, "sharpness": 20, "strength": 3, "sprayRadius": 25, "strokeWidth": 15});
    for id in ALL {
        for p in [json!({}), most.clone()] {
            for s in &spaces {
                let d = run_in(id, p.clone(), &src, w, s);
                let coverage = |px: &[[u8; 4]]| px.iter().map(|c| c[3]).collect::<Vec<u8>>();
                assert_eq!(coverage(&d), coverage(&src), "{id} {p}");
            }
            assert_eq!(run(id, p.clone(), &[[0; 4]; 12], 4), [[0; 4]; 12], "{id} {p} on a clear raster");
            assert_eq!(run(id, p.clone(), &[[90, 60, 30, 255]], 1), [[90, 60, 30, 255]], "{id} {p} on one pixel");
        }
    }
}
