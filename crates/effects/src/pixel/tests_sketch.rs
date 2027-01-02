//! Sketch › Bas Relief, Charcoal, Conté Crayon, Photocopy and Stamp.

use craft_geom::{Affine, Point, Rect};
use serde_json::json;
use vectorcraft_doc::Effect;

use super::*;
use crate::{RasterFx, raster_effects};

/// A `w` × `h` raster whose pixels are document points (origin top-left), of an object that fills it.
fn space(w: usize, h: usize) -> PixelSpace {
    let (w, h) = (w as f64, h as f64);
    PixelSpace {
        to_doc: Affine::IDENTITY,
        px: 1.0,
        center: Point::new(w / 2.0, h / 2.0),
        size: craft_geom::Vec2::new(w, h),
        painted: None,
        channels: Channels::Rgb,
        line: 1.0,
        extent: 0.5 * w.hypot(h),
    }
}

fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect()
}

fn fx(id: &str, p: serde_json::Value) -> PixelFx {
    let e = Effect { id: id.into(), params: p, visible: true };
    match raster_effects(&[e]).first() {
        Some(RasterFx::Pixel(p)) => p.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

fn run(id: &str, p: serde_json::Value, src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = src.to_vec();
    fx(id, p).apply(&mut out, w, h, &space(w, h));
    out
}

fn grey(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

/// Channel 0 of pixel (`x`, `y`).
fn at(d: &[u8], w: usize, x: usize, y: usize) -> u8 {
    d[(y * w + x) * 4]
}

/// How many pixels of channel 0 are darker than 128.
fn black(d: &[u8]) -> usize {
    d.as_chunks::<4>().0.iter().filter(|p| p[0] < 128).count()
}

/// No panic and the coverage kept on tiny, huge and non-finite spaces and parameters.
fn survives(id: &str, params: &[serde_json::Value]) {
    let (w, h) = (9, 7);
    let src = image(w, h, |x, y| [(x * 25) as u8, (y * 30) as u8, 90, if x == 0 { 0 } else { 255 }]);
    let tiny = PixelSpace { px: 1e-9, ..space(w, h) };
    let huge = PixelSpace { px: 1e9, center: Point::new(f64::MAX, -1e300), ..space(w, h) };
    let nan = PixelSpace { px: f64::NAN, ..space(w, h) };
    for p in params {
        for s in [tiny, huge, nan, space(w, h)] {
            let mut out = src.clone();
            fx(id, p.clone()).apply(&mut out, w, h, &s);
            assert_eq!(out.len(), src.len());
            let alphas = |d: &[u8]| d.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<_>>();
            if s.px == 1.0 {
                assert_eq!(alphas(&out), alphas(&src), "{id}: coverage kept");
            }
            if s.px.is_nan() {
                assert_eq!(out, src, "{id}: nothing drawn at an invalid place");
            }
        }
    }
    // A size that doesn't match, and an empty raster, do nothing.
    let mut odd = vec![1u8; 10];
    fx(id, json!({})).apply(&mut odd, 3, 3, &space(3, 3));
    assert_eq!(odd, vec![1u8; 10]);
    fx(id, json!({})).apply(&mut [], 0, 0, &space(1, 1));
}

#[test]
fn photocopy_copies_the_edges_of_dark_areas() {
    assert_eq!(fx("sketch.photocopy", json!({})), PixelFx::Photocopy { detail: 7.0, darkness: 8.0 });
    assert_eq!(fx("sketch.photocopy", json!({"detail": 1e308, "darkness": -5})), PixelFx::Photocopy { detail: 24.0, darkness: 1.0 });
    let (w, h) = (64, 16);
    let src = image(w, h, |x, _| grey(if x < 32 { 30 } else { 230 }));
    let out = run("sketch.photocopy", json!({"detail": 20}), &src, w, h);
    // Black just on the dark side of the edge; white in the dark area's middle and in the light.
    assert!(at(&out, w, 30, 8) < 64, "edge {}", at(&out, w, 30, 8));
    assert!(at(&out, w, 6, 8) > 192, "dark area {}", at(&out, w, 6, 8));
    assert!(at(&out, w, 50, 8) > 192, "light area {}", at(&out, w, 50, 8));
    assert_eq!(out, run("sketch.photocopy", json!({"detail": 20}), &src, w, h), "deterministic");
    // A higher Darkness copies more.
    let more = run("sketch.photocopy", json!({"detail": 20, "darkness": 50}), &src, w, h);
    let less = run("sketch.photocopy", json!({"detail": 20, "darkness": 1}), &src, w, h);
    assert!(black(&more) >= black(&less));
    survives("sketch.photocopy", &[json!({}), json!({"detail": 1e308, "darkness": "NaN"}), json!({"detail": -1e308, "darkness": [1]})]);
}

#[test]
fn stamp_keeps_a_faint_mark_black_at_any_smoothness() {
    let (w, h) = (192, 192);
    let src = image(w, h, |x, y| if (x, y) == (96, 96) { [0, 0, 0, 40] } else { [0; 4] });
    for smoothness in [1, 50] {
        assert!(run("sketch.stamp", json!({ "smoothness": smoothness }), &src, w, h) == src, "{smoothness}");
    }
}

#[test]
fn stamp_prints_solid_black_and_white() {
    assert_eq!(fx("sketch.stamp", json!({})), PixelFx::Stamp { balance: 25.0, smoothness: 5.0 });
    assert_eq!(fx("sketch.stamp", json!({"lightDarkBalance": 1e308, "smoothness": -1})), PixelFx::Stamp { balance: 50.0, smoothness: 1.0 });
    let (w, h) = (64, 8);
    let src = image(w, h, |x, _| grey((x * 4) as u8));
    let few = run("sketch.stamp", json!({"lightDarkBalance": 0}), &src, w, h);
    let many = run("sketch.stamp", json!({"lightDarkBalance": 50}), &src, w, h);
    assert!(black(&many) > black(&few), "{} vs {}", black(&many), black(&few));
    // Pure black and white, but for the edges about a pixel wide.
    let mixed = many.as_chunks::<4>().0.iter().filter(|p| p[0] != 0 && p[0] != 255).count();
    assert!(mixed * 10 < many.len() / 4, "{mixed} grey pixels");
    assert_eq!(at(&many, w, 0, 4), 0);
    assert_eq!(at(&many, w, 63, 4), 255);
    survives(
        "sketch.stamp",
        &[json!({}), json!({"lightDarkBalance": "NaN", "smoothness": 1e308}), json!({"lightDarkBalance": -1e308, "smoothness": null})],
    );
}

#[test]
fn charcoal_smears_dark_detail_and_leaves_flat_areas_paper() {
    let basis = Affine::IDENTITY;
    assert_eq!(fx("sketch.charcoal", json!({})), PixelFx::Charcoal { thickness: 1.0, detail: 5.0, balance: 50.0, basis });
    assert_eq!(
        fx("sketch.charcoal", json!({"thickness": 1e308, "detail": -5, "lightDarkBalance": "x"})),
        PixelFx::Charcoal { thickness: 7.0, detail: 0.0, balance: 50.0, basis }
    );
    let (w, h) = (64, 48);
    // Black on the left, white on the right: bold charcoal draws the edge and leaves both paper.
    let step = image(w, h, |x, _| grey(if x < 32 { 0 } else { 255 }));
    let out = run("sketch.charcoal", json!({"thickness": 7}), &step, w, h);
    assert!((28..36).any(|x| at(&out, w, x, 24) < 64), "edge");
    assert!((8..16).chain(48..64).all(|x| at(&out, w, x, 24) == 255), "flat areas stay paper");
    // Detail in a midtone takes charcoal, the more the balance reaches into the lights.
    let mid = image(w, h, |x, y| grey(if super::pixelate::rand(1, x as i64, y as i64, 0) < 0.5 { 80 } else { 150 }));
    let darker = run("sketch.charcoal", json!({"lightDarkBalance": 100}), &mid, w, h);
    let lighter = run("sketch.charcoal", json!({"lightDarkBalance": 0}), &mid, w, h);
    assert!(black(&darker) > black(&lighter) + w * h / 4, "{} vs {}", black(&darker), black(&lighter));
    assert_eq!(darker, run("sketch.charcoal", json!({"lightDarkBalance": 100}), &mid, w, h), "deterministic");
    let white = image(w, h, |_, _| grey(255));
    assert_eq!(black(&run("sketch.charcoal", json!({"lightDarkBalance": 0}), &white, w, h)), 0);
    survives(
        "sketch.charcoal",
        &[json!({}), json!({"thickness": 1e308, "detail": "NaN", "lightDarkBalance": [1]}), json!({"thickness": -1e308, "detail": 1e308})],
    );
}

#[test]
fn bas_relief_lights_the_surfaces_facing_the_light() {
    assert_eq!(fx("sketch.basRelief", json!({})), PixelFx::BasRelief { detail: 13.0, smoothness: 3.0, light: Light::Bottom });
    assert_eq!(
        fx("sketch.basRelief", json!({"detail": 0, "smoothness": 1e308, "lightDirection": "Top"})),
        PixelFx::BasRelief { detail: 1.0, smoothness: 15.0, light: Light::Top }
    );
    // Dark above, light below: the edge is lit from one side and shaded from the other.
    let (w, h) = (16, 48);
    let src = image(w, h, |_, y| grey(if y < 24 { 20 } else { 235 }));
    let below = run("sketch.basRelief", json!({"lightDirection": "bottom"}), &src, w, h);
    let above = run("sketch.basRelief", json!({"lightDirection": "top"}), &src, w, h);
    let edge = (0..h).map(|y| (y, i32::from(at(&below, w, 8, y)) - i32::from(at(&above, w, 8, y)))).max_by_key(|(_, d)| d.abs());
    assert!(edge.is_some_and(|(_, d)| d.abs() > 100), "{edge:?}");
    survives(
        "sketch.basRelief",
        &[json!({}), json!({"detail": "NaN", "smoothness": 1e308, "lightDirection": 3}), json!({"detail": -1e308, "smoothness": null})],
    );
}

#[test]
fn sketch_filters_reach_beyond_nothing_they_do_not_paint() {
    for id in ["sketch.charcoal", "sketch.conteCrayon", "sketch.photocopy", "sketch.stamp"] {
        assert_eq!(fx(id, json!({})).outset(Rect::new(0.0, 0.0, 50.0, 50.0)), 0.0, "{id} keeps the object's coverage");
    }
    // These look for the object's edges in all of it.
    for id in ["sketch.charcoal", "sketch.conteCrayon", "sketch.photocopy"] {
        assert_eq!(fx(id, json!({})).reach(1.0), None, "{id}");
    }
}

/// Stamp draws a part of an object from the pixels within its reach as it draws the whole.
#[test]
fn stamp_draws_a_part_as_it_draws_the_whole() {
    let (w, h, from) = (160, 48, 60);
    let art = |x: usize, y: usize| {
        let v = ((x * 7 + y * 3) % 160) as u8;
        // A slanted side, so that a part has other bounds than the whole.
        if x + y < 190 { [v, v, v, 255] } else { [0; 4] }
    };
    // At 72 and at 96 ppi.
    for (smoothness, px) in [(1, 1.0), (3, 0.75)] {
        let stamp = fx("sketch.stamp", json!({ "smoothness": smoothness }));
        let reach = (stamp.reach(1.0).expect("Stamp has a reach") / px).ceil() as usize;
        let mut whole = image(w, h, art);
        let place = PixelSpace { px, to_doc: Affine::scale(px), ..space(w, h) };
        stamp.apply(&mut whole, w, h, &place);
        let mut part = image(w - from, h, |x, y| art(x + from, y));
        let moved = Affine::translate((from as f64 * px, 0.0)) * Affine::scale(px);
        stamp.apply(&mut part, w - from, h, &PixelSpace { to_doc: moved, ..place });
        for (x, y) in (from + reach..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
            assert!(at(&whole, w, x, y).abs_diff(at(&part, w - from, x - from, y)) <= 1, "({x}, {y}) at {px}");
        }
    }
    let [near, far] = [1, 50].map(|smoothness| fx("sketch.stamp", json!({ "smoothness": smoothness })).reach(1.0).unwrap());
    // The surroundings read 15 pixels and the ink 9 at Smoothness 3 and 96 ppi.
    let fine = fx("sketch.stamp", json!({"smoothness": 3})).reach(1.0).unwrap();
    assert!(near < fine && fine >= 24.0 * 0.75 && fine < far, "{near} {fine} {far}");
}

#[test]
fn stamp_outlines_lighter_areas_and_fills_the_darkest() {
    let (w, h) = (96, 96);
    let square = |v: u8| {
        let src = image(w, h, |x, y| grey(if (24..72).contains(&x) && (24..72).contains(&y) { v } else { 255 }));
        let out = run("sketch.stamp", json!({}), &src, w, h);
        [48, 26, 12].map(|x| at(&out, w, x, 48))
    };
    assert_eq!(square(100), [255, 0, 255], "a gray square prints as an outline");
    assert_eq!(square(20), [0, 0, 255], "a nearly black one prints whole");
    let faint = image(w, h, |_, _| [0, 0, 0, 128]);
    assert_eq!(run("sketch.stamp", json!({}), &faint, w, h), faint, "half covering black stays black");
    for alpha in [128, 40] {
        let black = [0, 0, 0, alpha];
        let mixed = image(w, h, |x, _| if x < w / 2 { black } else { [255; 4] });
        let out = run("sketch.stamp", json!({}), &mixed, w, h);
        assert_eq!(out.as_chunks::<4>().0[(h / 2) * w + w / 4], black);
    }
}

#[test]
fn charcoal_outlines_edges_that_rise_to_the_right_first() {
    let (w, h) = (72, 72);
    let darkest = |thickness: i32, rising: bool| {
        let dark = |x: usize, y: usize| if rising { x + y < 72 } else { x < y };
        let src = image(w, h, |x, y| grey(if dark(x, y) { 80 } else { 128 }));
        let out = run("sketch.charcoal", json!({"thickness": thickness}), &src, w, h);
        (20..52).map(|x| at(&out, w, x, 36)).min().unwrap()
    };
    assert!(darkest(1, true) < 180, "{}", darkest(1, true));
    assert_eq!(darkest(1, false), 255);
    // Bold charcoal draws both.
    assert!(darkest(5, true) < 180 && darkest(5, false) < 180, "{} {}", darkest(5, true), darkest(5, false));
}

/// The mean of channel 0 over columns `x0..x1` of every row.
fn mean(d: &[u8], w: usize, h: usize, x0: usize, x1: usize) -> f64 {
    let sum: u32 = (0..h).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| u32::from(at(d, w, x, y))).sum();
    f64::from(sum) / ((x1 - x0) * h) as f64
}

/// How many pixels of channel 0 are lighter than 192.
fn white(d: &[u8]) -> usize {
    d.as_chunks::<4>().0.iter().filter(|p| p[0] > 192).count()
}

#[test]
fn conte_crayon_params_take_defaults_and_stay_in_range() {
    let defaults = PixelFx::ConteCrayon {
        foreground: 11.0,
        background: 7.0,
        texture: Texture::Canvas,
        scaling: 1.0,
        relief: 4.0,
        light: Light::Top,
        invert: false,
        basis: Affine::IDENTITY,
    };
    assert_eq!(fx("sketch.conteCrayon", json!({})), defaults);
    assert_eq!(
        fx(
            "sketch.conteCrayon",
            json!({"foregroundLevel": -5, "backgroundLevel": 1e308, "texture": "Brick", "scaling": 10, "relief": 99, "lightDirection": "bottomRight", "invert": true})
        ),
        PixelFx::ConteCrayon {
            foreground: 0.0,
            background: 20.0,
            texture: Texture::Brick,
            scaling: 0.5,
            relief: 50.0,
            light: Light::BottomRight,
            invert: true,
            basis: Affine::IDENTITY
        }
    );
    for junk in [
        json!({"foregroundLevel": "NaN", "scaling": "1e999"}),
        json!({"backgroundLevel": null, "texture": 3, "relief": [1], "lightDirection": "up", "invert": "yes"}),
    ] {
        assert_eq!(fx("sketch.conteCrayon", junk.clone()), defaults, "{junk}");
    }
    let doc = crate::effect_info("sketch.conteCrayon").unwrap().params;
    assert!(doc.contains("foregroundLevel") && doc.contains("backgroundLevel"), "{doc}");
}

/// A grey ramp: its shadows in black crayon, its highlights in white crayon, the midtones on grey
/// paper between them; grey only, coverage kept, the same on every run.
#[test]
fn conte_crayon_draws_the_shadows_black_and_the_highlights_white() {
    let (w, h) = (96, 32);
    let src = image(w, h, |x, _| grey((x * 255 / (w - 1)) as u8));
    let out = run("sketch.conteCrayon", json!({"relief": 0}), &src, w, h);
    for p in out.as_chunks::<4>().0 {
        assert!(p[0] == p[1] && p[1] == p[2] && p[3] == 255, "{p:?}");
    }
    let (shadows, mids, lights) = (mean(&out, w, h, 0, 12), mean(&out, w, h, w / 2 - 6, w / 2 + 6), mean(&out, w, h, w - 12, w));
    assert!(shadows < 40.0, "shadows {shadows}");
    assert!(lights > 215.0, "highlights {lights}");
    assert!(shadows + 30.0 < mids && mids + 30.0 < lights, "{shadows} {mids} {lights}");
    assert_eq!(out, run("sketch.conteCrayon", json!({"relief": 0}), &src, w, h), "deterministic");
    // The relief shades the paper but keeps it grey.
    let lit = run("sketch.conteCrayon", json!({}), &src, w, h);
    assert_ne!(lit, out);
    assert_eq!(lit.as_chunks::<4>().0.len(), w * h);
    assert!(lit.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
}

/// Foreground Level spreads the black crayon into the midtones, Background Level the white one.
#[test]
fn conte_crayon_levels_spread_each_crayon_into_the_midtones() {
    let (w, h) = (64, 64);
    let mid = image(w, h, |_, _| grey(128));
    let with = |p: serde_json::Value| run("sketch.conteCrayon", p, &mid, w, h);
    let (few, many) = (with(json!({"foregroundLevel": 0, "relief": 0})), with(json!({"foregroundLevel": 20, "relief": 0})));
    assert!(black(&many) > black(&few) + w * h / 4, "{} vs {}", black(&many), black(&few));
    let (few, many) = (
        with(json!({"foregroundLevel": 0, "backgroundLevel": 0, "relief": 0})),
        with(json!({"foregroundLevel": 0, "backgroundLevel": 20, "relief": 0})),
    );
    assert!(white(&many) > white(&few) + w * h / 4, "{} vs {}", white(&many), white(&few));
}

/// The paper's texture, scale and inversion break the crayon differently where the paper has a
/// relief; the relief is lit from the chosen side.
#[test]
fn conte_crayon_texture_options_change_the_paper() {
    let (w, h) = (64, 64);
    let mid = image(w, h, |x, y| grey((64 + x + y) as u8));
    let with = |p: serde_json::Value| run("sketch.conteCrayon", p, &mid, w, h);
    let canvas = with(json!({"relief": 10}));
    let papers = [json!({"texture": "brick"}), json!({"texture": "sandstone"}), json!({"scaling": 200}), json!({"invert": true})];
    for mut other in papers {
        // Without a relief the paper is smooth, whatever its texture.
        other["relief"] = json!(0);
        assert_eq!(with(other.clone()), with(json!({"relief": 0})), "{other}");
        other["relief"] = json!(10);
        assert_ne!(with(other.clone()), canvas, "{other}");
    }
    let top = with(json!({"texture": "brick", "relief": 20, "lightDirection": "top"}));
    let bottom = with(json!({"texture": "brick", "relief": 20, "lightDirection": "bottom"}));
    assert_ne!(top, bottom);
    assert_ne!(top, with(json!({"texture": "brick", "relief": 0, "lightDirection": "top"})));
    survives(
        "sketch.conteCrayon",
        &[
            json!({}),
            json!({"foregroundLevel": "NaN", "backgroundLevel": 1e308, "scaling": -1e308, "relief": 1e308, "texture": "burlap", "invert": true}),
            json!({"foregroundLevel": -1e308, "backgroundLevel": [1], "texture": {}, "lightDirection": 3, "relief": "NaN"}),
        ],
    );
}
