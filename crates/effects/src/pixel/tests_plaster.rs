//! Texture › Craquelure, Mosaic Tiles and Patchwork: relief lit from the top, sizes in points, and
//! the object's outline. Pointillize and Mezzotint in CMYK documents.

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::json;
use vectorcraft_doc::Effect;

use super::*;
use crate::{PixelGrid, RasterFx, raster_effects};

/// The side of the square rasters.
const W: usize = 96;

/// A raster whose pixels are document points, of an object that fills it.
fn space() -> PixelSpace {
    let w = W as f64;
    PixelSpace {
        to_doc: Affine::IDENTITY,
        px: 1.0,
        center: Point::new(w / 2.0, w / 2.0),
        size: Vec2::new(w, w),
        painted: None,
        channels: Channels::Rgb,
        line: 1.0,
        extent: 0.5 * w.hypot(w),
    }
}

fn image(f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    (0..W).flat_map(|y| (0..W).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect()
}

fn fx(id: &str, p: serde_json::Value) -> PixelFx {
    let e = Effect { id: id.into(), params: p, visible: true };
    match raster_effects(&[e]).first() {
        Some(RasterFx::Pixel(p)) => p.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

fn run(id: &str, p: serde_json::Value, src: &[u8]) -> Vec<u8> {
    let mut out = src.to_vec();
    fx(id, p).apply(&mut out, W, W, &space());
    out
}

/// [`run`] on the raster of an object 40 points across in `colour`, `zoom` pixels a point, with two
/// clear pixels around it, and the raster's size.
fn run_zoomed(id: &str, p: serde_json::Value, colour: [u8; 4], zoom: usize) -> (Vec<u8>, usize) {
    let n = 40 * zoom + 4;
    let inside = 2..n - 2;
    let mut d: Vec<u8> = (0..n * n).flat_map(|i| if inside.contains(&(i % n)) && inside.contains(&(i / n)) { colour } else { [0; 4] }).collect();
    let (px, size) = (1.0 / zoom as f64, n as f64 / zoom as f64);
    let space = PixelSpace { to_doc: Affine::scale(px), px, center: Point::new(size / 2.0, size / 2.0), ..space() };
    fx(id, p).apply(&mut d, n, n, &space);
    (d, n)
}

fn grey(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

fn at(d: &[u8], x: usize, y: usize) -> [u8; 4] {
    let i = (y * W + x) * 4;
    [d[i], d[i + 1], d[i + 2], d[i + 3]]
}

/// Fraction of `d`'s pixels for which `f` holds.
fn share(d: &[u8], f: impl Fn(&[u8; 4]) -> bool) -> f64 {
    let px = d.as_chunks::<4>().0;
    px.iter().filter(|p| f(p)).count() as f64 / px.len() as f64
}

/// The mean of channel 0 along row `y`.
fn row(d: &[u8], y: usize) -> f64 {
    (0..W).map(|x| f64::from(at(d, x, y)[0])).sum::<f64>() / W as f64
}

/// The mean of channel 0 down column `x`.
fn column(d: &[u8], x: usize) -> f64 {
    (0..W).map(|y| f64::from(at(d, x, y)[0])).sum::<f64>() / W as f64
}

/// A light tone stands higher than a dark one: where the surface falls away down the page the edge
/// is in shade, and where it rises it is lit. Edges down the page stay as they are.
#[track_caller]
fn check_lit_from_the_top(id: &str, p: serde_json::Value) {
    let tones = |down: bool, first: u8, then: u8| run(id, p.clone(), &image(|x, y| grey(if (if down { y } else { x }) < 30 { first } else { then })));
    let falls = tones(true, 200, 100);
    assert!(row(&falls, 29) < 30.0 && row(&falls, 30) < 30.0, "{id}: {} {}", row(&falls, 29), row(&falls, 30));
    let rises = tones(true, 100, 200);
    assert!(row(&rises, 29) > 230.0 && row(&rises, 30) > 230.0, "{id}: {} {}", row(&rises, 29), row(&rises, 30));
    let across = tones(false, 200, 100);
    assert!(column(&across, 29) > 170.0 && (70.0..130.0).contains(&column(&across, 30)), "{id}: {} {}", column(&across, 29), column(&across, 30));
}

#[test]
fn craquelure_is_lit_from_the_top_of_the_page() {
    check_lit_from_the_top("texture.craquelure", json!({"crackSpacing": 100}));
}

#[test]
fn mosaic_tiles_are_lit_from_the_top_of_the_page() {
    check_lit_from_the_top("texture.mosaicTiles", json!({"tileSize": 100, "groutWidth": 1}));
}

#[test]
fn craquelure_spacing_and_depth_set_the_cracks() {
    let tan = [180, 150, 110, 255];
    let src = image(|_, _| tan);
    let cracked = |p: serde_json::Value| share(&run("texture.craquelure", p, &src), |p| *p != tan);
    let (close, wide) = (cracked(json!({"crackSpacing": 10})), cracked(json!({"crackSpacing": 60})));
    assert!(close > 2.0 * wide && wide > 0.05, "{close} close, {wide} wide");
    // Without depth there are no cracks and no relief, however light the cracks would be.
    let ramp = image(|x, y| [(x * 2) as u8, (y * 2) as u8, 90, 255]);
    for brightness in [0, 10] {
        assert_eq!(run("texture.craquelure", json!({"crackDepth": 0, "crackBrightness": brightness}), &ramp), ramp);
    }
    // The cracks and their edges keep the colour's hue.
    let d = run("texture.craquelure", json!({}), &src);
    assert_eq!(share(&d, |p| p[0] >= p[1] && p[1] >= p[2]), 1.0);
}

#[test]
fn mosaic_grout_is_as_wide_as_asked_in_the_tiles_own_colour() {
    let blue = [40, 60, 160, 255];
    let src = image(|_, _| blue);
    let run = |grout: u32, lighten: u32| run("texture.mosaicTiles", json!({"tileSize": 12, "groutWidth": grout, "lightenGrout": lighten}), &src);
    // Grout as wide as the tiles covers at least the 3/4 of the picture that a square grid leaves
    // between tiles, less what the relief lights.
    let faces = |d: &[u8]| share(d, |p| *p == blue);
    let (thin, wide) = (faces(&run(1, 9)), faces(&run(12, 9)));
    assert!(thin > 0.4 && wide < 0.25, "{thin} of thin grout's picture is tile, {wide} of wide grout's");
    // Grout is a darker tone of the art, not a grey of its own, and lighter when asked.
    let (dark, light) = (run(12, 0), run(12, 10));
    assert_eq!(share(&light, |p| p[2] >= 3 * p[0].saturating_sub(2)), 1.0);
    let mean = |d: &[u8]| d.as_chunks::<4>().0.iter().map(|p| f64::from(p[2])).sum::<f64>() / (W * W) as f64;
    assert!(mean(&light) > 1.4 * mean(&dark), "{} light, {} dark", mean(&light), mean(&dark));
}

#[test]
fn patchwork_squares_are_five_points_wider_than_square_size() {
    // A ramp across the page: each square takes one tone, so tones change at the squares' edges.
    let ramp = image(|x, _| grey(100 + x as u8));
    let d = run("texture.patchwork", json!({"squareSize": 8, "relief": 0}), &ramp);
    // The centre (48) is a corner: the next squares start at 61 and 74, with a darker seam.
    let tone = |x: usize| at(&d, x, 55)[0];
    assert!((49..60).all(|x| tone(x) == tone(54)) && (62..73).all(|x| tone(x) == tone(67)));
    assert!(tone(54) < tone(67) && tone(60) < tone(54) && tone(61) < tone(54));
    // Squares are lighter than the art; black and white stay.
    let face = |v: u8| at(&run("texture.patchwork", json!({"squareSize": 8, "relief": 0}), &image(|_, _| grey(v))), 54, 54)[0];
    assert!(face(128) > 180 && face(0) == 0 && face(255) == 255, "{} {} {}", face(128), face(0), face(255));
}

#[test]
fn patchwork_squares_stand_as_high_as_they_are_bright() {
    // Squares of 13 points from the centre (48): the row from 48 to 61 beside the one above it.
    let tones = |above: u8, below: u8| {
        run("texture.patchwork", json!({"squareSize": 8, "relief": 8}), &image(|_, y| grey(if y < 48 { above } else { below })))
    };
    let falls = tones(220, 60);
    let rises = tones(60, 220);
    let level = tones(60, 60);
    // The last point above the edge.
    assert!(row(&falls, 47) < 60.0, "{}", row(&falls, 47));
    assert!(row(&rises, 47) > row(&level, 47) + 40.0, "{} {}", row(&rises, 47), row(&level, 47));
}

/// The three filters draw nothing outside the object, and leave its coverage as it is.
#[test]
fn relief_textures_keep_the_objects_outline() {
    let disc = image(|x, y| {
        let r = (x as f64 - 47.5).hypot(y as f64 - 47.5);
        let a = ((38.0 - r + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
        [0, 0, (u32::from(a) * 160 / 255) as u8, a]
    });
    let alphas = |d: &[u8]| d.iter().skip(3).step_by(4).copied().collect::<Vec<u8>>();
    for id in ["texture.craquelure", "texture.mosaicTiles", "texture.patchwork"] {
        let d = run(id, json!({}), &disc);
        assert!(alphas(&d) == alphas(&disc), "{id}: coverage stays");
        assert_eq!(share(&d, |p| p[0].max(p[1]).max(p[2]) <= p[3]), 1.0, "{id}: premultiplied");
    }
}

/// Around the object lies white: its top edge falls away from it, its bottom edge rises to it.
#[test]
fn craquelure_shades_the_objects_top_edge() {
    let src = image(|_, y| if (20..76).contains(&y) { grey(100) } else { [0; 4] });
    let d = run("texture.craquelure", json!({"crackSpacing": 100}), &src);
    assert!(row(&d, 20) < 30.0 && row(&d, 75) > 200.0, "{} {}", row(&d, 20), row(&d, 75));
    // Also up close, where the raster ends half a point past the object.
    let (d, n) = run_zoomed("texture.craquelure", json!({"crackSpacing": 100}), grey(100), 4);
    let first = &d[2 * n * 4..3 * n * 4];
    let dark = first.as_chunks::<4>().0.iter().filter(|p| p[3] > 0 && p[0] < 30).count();
    assert!(dark > n / 2, "{dark} of {n} dark");
}

/// Patchwork's squares at the object's edge take in the same share of the white around it at any
/// zoom and any opacity.
#[test]
fn patchwork_edge_squares_keep_their_colour_at_any_zoom_and_opacity() {
    // Squares of 8 points from the centre (20): the last has its middle on the object's edge (40).
    let edge = |colour: [u8; 4], zoom: usize| {
        let (d, n) = run_zoomed("texture.patchwork", json!({"squareSize": 3, "relief": 0}), colour, zoom);
        let i = ((20 * zoom + 2 + 4 * zoom) * n + 38 * zoom + 2) * 4;
        f64::from(d[i]) / f64::from(d[i + 3])
    };
    let near = edge(grey(40), 1);
    assert!((0.7..0.95).contains(&near), "half white, brightened: {near}");
    let far = edge(grey(40), 8);
    assert!((near - far).abs() < 0.08, "{near} at 1 px a point, {far} at 8");
    let faint = edge([8, 8, 8, 51], 1);
    assert!((near - faint).abs() < 0.03, "{near} opaque, {faint} at a fifth");
}

#[test]
fn relief_leaves_dark_colours_their_hue() {
    let red = [20, 0, 0, 255];
    let d = run("texture.mosaicTiles", json!({"tileSize": 30}), &image(|_, _| red));
    let faces = share(&d, |p| *p == red);
    assert!(faces > 0.4, "{faces} of the picture is tile in the art's own colour");
}

#[test]
fn median_takes_the_middle_of_the_covered_window() {
    let (w, h) = (23, 17);
    let v: Vec<f32> = (0..w * h).map(|i| ((i * 97 + i * i * 31) % 256) as f32 / 255.0).collect();
    let px: Vec<[u8; 4]> = (0..w * h).map(|i| if i % 7 == 0 { [0; 4] } else { [255; 4] }).collect();
    // A window inside the picture, and one as large as it.
    for r in [2, 20] {
        let got = plaster::median(&v, &px, w, h, r);
        for (i, got) in got.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let mut near: Vec<f32> =
                (0..w * h).filter(|k| (k % w).abs_diff(x) <= r && (k / w).abs_diff(y) <= r && px[*k][3] > 0).map(|k| v[k]).collect();
            near.sort_by(f32::total_cmp);
            assert!((got - near[near.len() / 2]).abs() < 1e-6, "({x}, {y}) within {r}");
        }
    }
}

/// Half a grey's Mezzotint is black in a CMYK document as in an RGB one.
#[test]
fn mezzotint_keeps_greys_as_dark_in_cmyk_documents() {
    for channels in [Channels::Rgb, Channels::Cmyk, Channels::KPlane] {
        let mut d = image(|_, _| grey(128));
        fx("pixelate.mezzotint", json!({})).apply(&mut d, W, W, &PixelSpace { channels, ..space() });
        let black = share(&d, |p| p[..3] == [0; 3]);
        assert!((0.45..0.55).contains(&black), "{channels:?}: {black}");
    }
}

/// The two rasters of a CMYK document don't share a pattern: half coloured ink under half black ink
/// leaves a quarter of the picture white.
#[test]
fn mezzotint_sets_black_ink_apart_from_the_others() {
    let plane = |channels| {
        let mut d = image(|_, _| grey(128));
        fx("pixelate.mezzotint", json!({})).apply(&mut d, W, W, &PixelSpace { channels, ..space() });
        d
    };
    let (colours, black) = (plane(Channels::CmyPlane), plane(Channels::KPlane));
    let both = colours.as_chunks::<4>().0.iter().zip(black.as_chunks::<4>().0).filter(|(a, b)| a[0] > 0 && b[0] > 0).count();
    let white = both as f64 / (W * W) as f64;
    assert!((0.2..0.3).contains(&white), "{white} of the picture is white");
}

/// On the K plane of a CMYK document, art without black ink is white and stays white: the other
/// plane carries the dots, cracks, grout and shade.
#[test]
fn pure_colours_get_no_black_ink() {
    let white = image(|_, _| grey(255));
    for id in ["pixelate.pointillize", "pixelate.mezzotint", "texture.craquelure", "texture.mosaicTiles", "texture.patchwork"] {
        let plane = |v: u8| {
            let mut d = image(|_, _| grey(v));
            fx(id, json!({})).apply(&mut d, W, W, &PixelSpace { channels: Channels::KPlane, ..space() });
            d
        };
        assert!(plane(255) == white, "{id}");
        let half = plane(128);
        assert!(share(&half, |p| p[0] == p[1] && p[1] == p[2]) == 1.0 && share(&half, |p| p[0] != 128) > 0.2, "{id}: one ink, drawn as a grey");
    }
}

/// Nor does art without black ink take any from the relief of black ink next to it or around it.
#[test]
fn relief_adds_no_black_ink_beside_black_ink() {
    let (x, y) = (20, 70);
    let src = image(|i, j| grey(if j < W / 2 || (i, j) == (x, y) { 255 } else { 128 }));
    for id in ["texture.craquelure", "texture.mosaicTiles", "texture.patchwork"] {
        let mut d = src.clone();
        fx(id, json!({})).apply(&mut d, W, W, &PixelSpace { channels: Channels::KPlane, ..space() });
        // Patchwork's squares above the edge take in a little of the ink below it.
        let darkest = (0..W * W / 2).map(|i| at(&d, i % W, i / W)[0]).min();
        assert!(darkest >= Some(250), "{id}: {darkest:?}");
        assert!(id == "texture.patchwork" || at(&d, x, y) == grey(255), "{id}: {:?} in the grey", at(&d, x, y));
    }
}

/// A light tint of black ink takes a part of the relief's shade, in proportion to its ink.
#[test]
fn light_tints_of_black_ink_take_a_part_of_the_shade() {
    let tint = 230u8;
    for id in ["texture.craquelure", "texture.mosaicTiles"] {
        let darker = |channels| {
            let mut d = image(|_, _| grey(tint));
            fx(id, json!({})).apply(&mut d, W, W, &PixelSpace { channels, ..space() });
            d.as_chunks::<4>().0.iter().map(|p| f64::from(tint.saturating_sub(p[0]))).sum::<f64>()
        };
        // 4 times its ink: 39% of the shade.
        let part = darker(Channels::KPlane) / darker(Channels::Rgb);
        assert!((0.33..0.45).contains(&part), "{id}: {part}");
    }
}

/// A white line in black ink, which stays white, doesn't light the ink beside it: Craquelure's
/// surface is as high there as around it.
#[test]
fn craquelure_keeps_thin_lines_in_black_ink_thin() {
    let mut d = image(|_, y| grey(if y == 40 { 255 } else { 0 }));
    let p = json!({"crackSpacing": 100, "crackBrightness": 10});
    fx("texture.craquelure", p).apply(&mut d, W, W, &PixelSpace { channels: Channels::KPlane, ..space() });
    let (line, beside) = (row(&d, 40), row(&d, 39).max(row(&d, 41)));
    assert!(line == 255.0 && beside < 20.0, "{line} on the line, {beside} beside it");
}

#[test]
fn craquelure_fills_in_specks_and_thin_lines() {
    let src = image(|x, y| if y == 40 || (x, y) == (20, 60) { grey(0) } else { grey(255) });
    let d = run("texture.craquelure", json!({"crackSpacing": 100, "crackBrightness": 10}), &src);
    // The line is gone but for a crack that crosses it.
    assert!(row(&d, 40) > 200.0, "{}", row(&d, 40));
    // A line in a colour keeps its hue, as bright as the white around it.
    let navy = image(|_, y| if y == 40 { [0, 0, 100, 255] } else { grey(255) });
    let d = run("texture.craquelure", json!({"crackSpacing": 100, "crackBrightness": 10}), &navy);
    let bright = (0..W).filter(|x| at(&d, *x, 40) == [0, 0, 255, 255]).count();
    assert!(bright > W / 2, "{bright} of {W} bright blue");
}

/// A square takes the mean of finely striped art, not the one stripe its readings fall on.
#[test]
fn patchwork_squares_average_fine_stripes() {
    // Stripes 9 pixels (2.25 points) apart, 4 of them black, on squares of 15 points.
    let n = 240;
    let mut d: Vec<u8> = (0..n * n).flat_map(|i| grey(if i % n % 9 < 4 { 0 } else { 255 })).collect();
    let space = PixelSpace { to_doc: Affine::scale(0.25), px: 0.25, center: Point::new(30.0, 30.0), ..space() };
    fx("texture.patchwork", json!({"squareSize": 10, "relief": 0})).apply(&mut d, n, n, &space);
    let middle = d[(150 * n + 150) * 4];
    assert!((180..230).contains(&middle), "{middle}");
}

/// No pixel lies between a square's readings: stripes a pixel wide give every square the same half
/// tone, wherever its readings fall.
#[test]
fn patchwork_squares_average_stripes_as_fine_as_the_pixels() {
    let stripes = image(|x, _| grey(if x % 2 == 0 { 0 } else { 255 }));
    // Squares of 13 points from the centre (48): the middles of the four across the raster.
    let d = run("texture.patchwork", json!({"squareSize": 8, "relief": 0}), &stripes);
    let tones = [28, 41, 54, 67].map(|x| at(&d, x, 54)[0]);
    assert!(tones.iter().all(|t| (175..210).contains(t)), "{tones:?}");
}

/// The parameters of effect `id` made with `p` once its object is scaled by `s`.
fn scaled(id: &str, p: serde_json::Value, s: f64) -> serde_json::Value {
    let mut e = Effect { id: id.into(), params: p, visible: true };
    crate::scale_effect(&mut e, s);
    e.params
}

/// A scaled object's squares go past the sizes the dialog offers.
#[test]
fn patchwork_draws_scaled_squares_of_any_size() {
    let ramp = image(|x, _| grey(100 + x as u8));
    // The tone changes at the left edge of each square: the darkest pixel, its seam.
    let across = |square: f64, s: f64| {
        let d = run("texture.patchwork", scaled("texture.patchwork", json!({"squareSize": square, "relief": 0}), s), &ramp);
        (49..90).find(|x| at(&d, *x, 50)[0] < at(&d, x - 1, 50)[0]).map(|x| x + 1 - 48)
    };
    assert_eq!((across(3.0, 0.5), across(4.0, 2.0)), (Some(4), Some(18)));
}

/// The shade, the seams and the lumps of squares scaled below the smallest the dialog offers shrink
/// with them: the art stays as bright.
#[test]
fn patchwork_keeps_its_brightness_when_scaled_down() {
    let mean = |s: f64, zoom: usize| {
        let (d, _) = run_zoomed("texture.patchwork", scaled("texture.patchwork", json!({"squareSize": 0}), s), grey(128), zoom);
        let inside: Vec<f64> = d.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).map(|p| f64::from(p[0])).collect();
        inside.iter().sum::<f64>() / inside.len() as f64
    };
    let own = mean(1.0, 8);
    for (s, zoom) in [(0.5, 8), (0.2, 8), (0.2, 1), (0.1, 1)] {
        let small = mean(s, zoom);
        assert!((small / own - 1.0).abs() < 0.06, "{own} at its own size, {small} scaled by {s} at {zoom} px a point");
    }
}

/// Tiles and grout scaled below the smallest the dialog offers, either or both, look like those made
/// smaller: at half the size and twice the zoom, the middle of the object shows the same relief.
#[test]
fn mosaic_tiles_keep_their_relief_when_scaled_down() {
    for (tile, grout) in [(2, 1), (12, 1), (2, 15)] {
        let smallest = json!({"tileSize": tile, "groutWidth": grout, "lightenGrout": 0});
        let (own, n) = run_zoomed("texture.mosaicTiles", smallest.clone(), grey(200), 4);
        let (half, wide) = run_zoomed("texture.mosaicTiles", scaled("texture.mosaicTiles", smallest, 0.5), grey(200), 8);
        let tone = |d: &[u8], n: usize, x: usize, y: usize| f64::from(d[(y * n + x) * 4]);
        // Well inside the outline, where only the tiles shade the art.
        let middle = 20..n - 20;
        let off = (wide - n) / 2;
        let pairs: Vec<(f64, f64)> = middle
            .clone()
            .flat_map(|y| middle.clone().map(move |x| (x, y)))
            .map(|(x, y)| (tone(&own, n, x, y), tone(&half, wide, x + off, y + off)))
            .collect();
        let mean = |f: &dyn Fn(&(f64, f64)) -> f64| pairs.iter().map(f).sum::<f64>() / pairs.len() as f64;
        let tones = mean(&|p| p.0);
        let relief = mean(&|p| (p.0 - tones).abs());
        let apart = mean(&|p| (p.0 - p.1).abs());
        assert!(relief > 5.0, "tiles of {tile} and grout of {grout}: no relief to compare: {relief}");
        assert!(apart < 0.1 * relief, "tiles of {tile} and grout of {grout}: {apart} apart, with relief of {relief}");
    }
}

/// Only scaling takes sizes past their documented ranges, and tiles as far as their grout.
#[test]
fn scaling_widens_the_ranges_of_scaled_sizes_only() {
    let sizes = |p: serde_json::Value| match fx("texture.mosaicTiles", p) {
        PixelFx::MosaicTiles { tile, grout, .. } => (tile, grout),
        other => panic!("{other:?}"),
    };
    let own = json!({"tileSize": 12, "groutWidth": 3});
    for (s, expected) in [(20.0, (240.0, 60.0)), (0.125, (1.5, 0.375))] {
        let enlarged = scaled("texture.mosaicTiles", own.clone(), s);
        assert_eq!(sizes(enlarged.clone()), expected, "scaled by {s}");
        // Scaled back, the effect is as it was.
        assert_eq!(scaled("texture.mosaicTiles", enlarged, 1.0 / s), json!({"tileSize": 12.0, "groutWidth": 3.0}));
    }
    // Sizes typed out of range are drawn as the ranges' ends, scaled.
    assert_eq!(sizes(scaled("texture.mosaicTiles", json!({"tileSize": 500, "groutWidth": 50}), 2.0)), (200.0, 30.0));
    // Files from before scales were stored hold only the scaled sizes: scaling back restores them.
    assert_eq!(sizes(scaled("texture.mosaicTiles", json!({"tileSize": 240, "groutWidth": 60}), 0.05)), (12.0, 3.0));
    // An object scaled down still takes every size the dialog offers, and sizes typed between two
    // scalings scale as they are.
    let mut small = scaled("texture.mosaicTiles", own, 0.125);
    small["groutWidth"] = json!(15);
    assert_eq!(sizes(small.clone()), (1.5, 15.0));
    small["tileSize"] = json!(60);
    assert_eq!(sizes(scaled("texture.mosaicTiles", small, 8.0)), (480.0, 120.0));
    // A stored size that is none is left out.
    for v in [json!(null), json!(4), json!({"tileSize": "900"}), json!({"tileSize": null}), json!({"squareSize": 900})] {
        assert_eq!(sizes(json!({"tileSize": 900, "groutWidth": 0, "_scaled": v})), (100.0, 1.0));
    }
    // Patchwork's whole squares scale, 5 points more than their size, up to 45 points.
    let square = |p: serde_json::Value| match fx("texture.patchwork", p) {
        PixelFx::Patchwork { square, .. } => square,
        other => panic!("{other:?}"),
    };
    assert_eq!(square(scaled("texture.patchwork", json!({"squareSize": 10}), 2.0)), 25.0);
    assert_eq!(square(scaled("texture.patchwork", json!({"squareSize": 0}), 0.5)), -2.5);
    assert_eq!(square(scaled("texture.patchwork", json!({"squareSize": 10}), 9.0)), 40.0);
    assert_eq!(square(scaled("texture.patchwork", json!({"squareSize": 0}), 0.01)), -4.5);
}

/// The range offered for a size is the documented one until scaling takes the size past it, and then ends at the size
/// reached or at the most the effect paints. Other distances keep their documented range.
#[test]
fn a_scaled_size_widens_the_range_it_is_offered_in() {
    use crate::drawn_length_range;
    let mosaic = json!({"tileSize": 12, "groutWidth": 3});
    assert_eq!(drawn_length_range("texture.mosaicTiles", "tileSize", &mosaic), Some(2.0..=100.0));
    // The tiles reach 240 points and the grout, at 12, stays in its range.
    let enlarged = scaled("texture.mosaicTiles", json!({"tileSize": 60, "groutWidth": 3}), 4.0);
    assert_eq!(drawn_length_range("texture.mosaicTiles", "tileSize", &enlarged), Some(2.0..=240.0));
    assert_eq!(drawn_length_range("texture.mosaicTiles", "groutWidth", &enlarged), Some(1.0..=15.0));
    let reduced = scaled("texture.mosaicTiles", mosaic, 0.125);
    assert_eq!(drawn_length_range("texture.mosaicTiles", "tileSize", &reduced), Some(1.5..=100.0));
    // Squares of 15 points, 9 times as large, pass the greatest size Patchwork paints.
    let squares = scaled("texture.patchwork", json!({"squareSize": 10}), 9.0);
    assert_eq!(drawn_length_range("texture.patchwork", "squareSize", &squares), Some(0.0..=40.0));
    assert_eq!(drawn_length_range("pixelate.crystallize", "cellSize", &json!({"cellSize": 900})), Some(3.0..=300.0));
    assert_eq!(drawn_length_range("path.offsetPath", "offset", &json!({})), None);
}

/// Far zoomed out, a pixel that spans several tiles holds as much grout as the tiles do up close.
#[test]
fn mosaic_grout_keeps_its_share_zoomed_out() {
    let (tile, grout) = (12.0, 3.0);
    let mean = |px: f64, n: u32| {
        let at = |k: u32| (f64::from(k) + 0.5) * 300.0 / f64::from(n) - 150.0;
        (0..n * n).map(|k| plaster::grout_along(88, at(k % n), at(k / n), tile, grout, px)).sum::<f64>() / f64::from(n * n)
    };
    let close = mean(0.5, 600);
    for px in [5.0, 20.0, 60.0] {
        let far = mean(px, 100);
        assert!((far / close - 1.0).abs() < 0.15, "{close} up close, {far} at {px} points a pixel");
    }
}

/// Pixels that span several grout lines hold nearly the same share of grout: they average the lines.
#[test]
fn mosaic_grout_is_even_where_pixels_span_several_lines() {
    // How far the pixels' shares lie from their mean, as a share of it.
    let uneven = |(tile, grout): (f64, f64), lines: f64| {
        let px = lines * (tile + grout);
        let shares: Vec<f64> =
            (0..400).map(|k| plaster::grout_along(88, 7.0 + px * f64::from(k % 20), px * f64::from(k / 20), tile, grout, px)).collect();
        let mean = shares.iter().sum::<f64>() / shares.len() as f64;
        shares.iter().map(|s| (s - mean).abs()).sum::<f64>() / shares.len() as f64 / mean
    };
    for (sizes, lines, most) in [((12.0, 3.0), 1.5, 0.35), ((12.0, 3.0), 6.5, 0.2), ((2.0, 15.0), 1.5, 0.1)] {
        let uneven = uneven(sizes, lines);
        assert!(uneven < most, "{sizes:?} at {lines} lines a pixel: {uneven}");
    }
}

/// Thin grout is ragged too, but its lines run on without a gap, drawn finer than a pixel or not.
#[test]
fn thin_mosaic_grout_has_no_gaps() {
    let fine = [(12.0, 1.0, 0.05), (8.0, 0.5, 0.05), (4.0, 0.3, 0.05)];
    let coarse = [(12.0, 1.0, 1.0), (12.0, 2.0, 1.0), (8.0, 0.5, 1.0), (4.0, 0.3, 1.0)];
    for (tile, grout, px) in fine.into_iter().chain(coarse) {
        // The first line lies within half a pitch of 0.
        let half = 0.5 * (tile + grout);
        let widest = |a: f64| {
            let across = (0..(2.0 * half / px) as usize).map(|k| (k as f64 + 0.5) * px - half);
            across.map(|b| plaster::grout_along(88, a, b, tile, grout, px)).sum::<f64>() * px
        };
        let thinnest = (0..800).map(|k| widest(0.25 * f64::from(k))).fold(f64::INFINITY, f64::min);
        assert!(thinnest > 0.1 * grout, "{thinnest} points of {grout} between tiles of {tile} at {px} points a pixel");
    }
}

/// The tone that Mosaic Tiles gives the middle pixel of a raster of `n` × `n` pixels, `px` points
/// each, far from the grout of a large tile, with the tiles turned by `turn`. `tone` is the art's at
/// each place, in points from the middle.
fn lit_in_a_tile(turn: Affine, (n, px): (usize, f64), tone: impl Fn(Vec2) -> u8) -> u8 {
    let middle = 0.5 * n as f64 * px;
    let pitch = 101.0;
    let space = PixelSpace {
        to_doc: Affine::scale(px),
        px,
        center: Point::new(middle, middle) - (turn * Point::new(0.5 * pitch, 0.5 * pitch)).to_vec2(),
        ..space()
    };
    let at = |k: usize| (k as f64 + 0.5) * px - middle;
    let mut art: Vec<u8> = (0..n * n)
        .flat_map(|k| {
            let v = tone(Vec2::new(at(k % n), at(k / n)));
            [v, v, v, 255]
        })
        .collect();
    let [a, b, c, d, _, _] = turn.as_coeffs();
    let tiles = json!({"tileSize": pitch - 1.0, "groutWidth": 1, "_textureBasis": [a, b, c, d]});
    fx("texture.mosaicTiles", tiles).apply(&mut art, n, n, &space);
    art[(n * n / 2) * 4]
}

/// On art that gets lighter by 8 levels a point to the right, the light from the turned tiles' top
/// darkens a pixel by as much as the tones rise from below it to above it: by the sine of the angle.
#[test]
fn a_reliefs_light_turns_by_the_angle_of_its_tiles() {
    for degrees in [20.0f64, 45.0, 70.0, 90.0] {
        let shown = lit_in_a_tile(craft_geom::rotate_deg(degrees), (17, 1.0), |q| (128.0 + 8.0 * q.x) as u8);
        let want = 128.0 - 48.0 * degrees.to_radians().sin();
        assert!((f64::from(shown) - want).abs() <= 2.0, "{degrees}°: {shown}, not {want}");
    }
}

/// The shade beside an edge across the light is as narrow on tiles turned by 45° as on upright ones: it
/// does not reach 2.6 points.
#[test]
fn the_shade_beside_an_edge_stays_narrow_on_turned_tiles() {
    for degrees in [0.0, 45.0] {
        let turn = craft_geom::rotate_deg(degrees);
        let down = (turn * Point::new(0.0, 1.0)).to_vec2();
        // Dark art that ends `far` points above the middle pixel.
        let beside = |far: f64| lit_in_a_tile(turn, (65, 0.25), |q| if q.dot(down) < -far { 64 } else { 192 });
        let (near, away) = (beside(0.5), beside(2.6));
        assert!(near > 200, "{degrees}°: {near} beside the edge");
        assert_eq!(away, 192, "{degrees}°: away from the edge");
    }
}

/// The light on turned tiles reads no farther than Mosaic Tiles says in pixels of any size.
#[test]
fn turned_tiles_read_no_farther_than_they_say_in_pixels_of_any_size() {
    let mut changed = 0;
    for px in [0.3, 0.49, 0.6, 0.75, 0.9, 1.0, 1.2, 1.4, 2.0, 3.3, 14.0] {
        let bounds = Rect::new(0.0, 0.0, 60.0 * px, 60.0 * px);
        let reads = RasterFx::Pixel(fx("texture.mosaicTiles", json!({}))).reads_on(bounds, PixelGrid { px, line: 1.0 });
        let far = (reads / px + 1e-9).floor() as usize;
        for degrees in [10.0, 30.0, 45.0, 70.0] {
            // Random gray art; past `keep` pixels from the middle, other art.
            let drawn = |salt: u64, keep: usize| {
                lit_in_a_tile(craft_geom::rotate_deg(degrees), (2 * far + 7, px), |q| {
                    let (x, y) = ((q.x / px).round() as i64, (q.y / px).round() as i64);
                    let near = x.unsigned_abs().max(y.unsigned_abs()) <= keep as u64;
                    (255.0 * pixelate::rand(if near { salt } else { salt + 1000 }, x, y, 0)).round() as u8
                })
            };
            for salt in 0..20 {
                let whole = drawn(salt, 2 * far + 7);
                assert_eq!(whole, drawn(salt, far), "pixels {px} pt wide, turned {degrees}°, art {salt}");
                changed += usize::from(whole != drawn(salt, 0));
            }
        }
    }
    assert!(changed > 100, "the art around the middle counts: {changed}");
}
