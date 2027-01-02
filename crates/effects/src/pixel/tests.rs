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
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            out.extend(f(x, y));
        }
    }
    out
}

fn at(d: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let i = (y * w + x) * 4;
    [d[i], d[i + 1], d[i + 2], d[i + 3]]
}

fn fx(id: &str, p: serde_json::Value) -> PixelFx {
    let e = Effect { id: id.into(), params: p, visible: true };
    match raster_effects(&[e]).first() {
        Some(RasterFx::Pixel(p)) => p.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

#[test]
fn dilate_plane_grows_by_its_radius_and_blends_a_fraction() {
    // GUARDS: an Outer Glow grows its silhouette by a quarter raster pixel before the blur; a step in
    // that growth as the raster scales would show as the glow's width jumping with the zoom.
    let mut dot = vec![0.0f32; 7 * 7];
    dot[3 * 7 + 3] = 255.0;
    let mut grown = dot.clone();
    dilate_plane(&mut grown, 7, 7, 1.0);
    assert_eq!(grown[2 * 7 + 2], 255.0);
    assert_eq!(grown[7 + 3], 0.0);
    let mut half = dot.clone();
    dilate_plane(&mut half, 7, 7, 1.5);
    assert_eq!(half[3 * 7 + 4], 255.0);
    assert_eq!(half[3 * 7 + 5], 127.5);
    assert_eq!(half[3 * 7 + 6], 0.0);
    let mut same = dot.clone();
    dilate_plane(&mut same, 7, 7, 0.0);
    assert_eq!(same, dot);
}

fn grey(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

#[test]
fn film_grain_parameters_are_bounded_and_neutral_settings_preserve_the_art() {
    assert_eq!(fx("artistic.filmGrain", json!({})), PixelFx::FilmGrain { grain: 4.0, highlight: 0.0, intensity: 10.0 });
    assert_eq!(
        fx("artistic.filmGrain", json!({"grain": 1e308, "highlightArea": -100, "intensity": 200})),
        PixelFx::FilmGrain { grain: 20.0, highlight: 0.0, intensity: 10.0 }
    );
    assert_eq!(fx("artistic.filmGrain", json!({"grain": "1e999", "intensity": []})), fx("artistic.filmGrain", json!({})));
    let (w, h) = (24, 18);
    let src = image(w, h, |x, y| [(3 * x) as u8, (2 * y) as u8, 12, 128]);
    let mut out = src.clone();
    let neutral = fx("artistic.filmGrain", json!({"grain": 0, "highlightArea": 0, "intensity": 0}));
    neutral.apply(&mut out, w, h, &space(w, h));
    assert_eq!(out, src);
    assert_eq!(neutral.outset(Rect::new(0.0, 0.0, w as f64, h as f64)), 0.0);
    assert_eq!(neutral.reach(1.0), Some(0.0));
}

#[test]
fn film_grain_is_monochrome_and_as_strong_on_every_tone() {
    let (w, h) = (128, 96);
    let grain = fx("artistic.filmGrain", json!({"grain": 4, "intensity": 0}));
    // A fifth of a random tone spreads by a fifth of 255 / √12.
    let expected = 0.2 * 255.0 / 12.0f64.sqrt();
    for tone in [0, 64, 128, 240] {
        let mut out = image(w, h, |_, _| grey(tone));
        grain.apply(&mut out, w, h, &space(w, h));
        assert_eq!(out.as_chunks::<4>().0.len(), w * h);
        assert!(out.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
        let deviation = film_grain_deviation(out.as_chunks::<4>().0.iter().map(|p| f64::from(p[0])));
        assert!((deviation / expected - 1.0).abs() < 0.05, "tone {tone}: {deviation}, not {expected}");
    }
}

#[test]
fn film_grain_preserves_coverage_without_a_halo() {
    let (w, h) = (40, 30);
    let src = image(w, h, |x, y| match (x + y) % 5 {
        0 => [0; 4],
        1 => [1, 0, 1, 1],
        2 => [75, 12, 25, 128],
        _ => [180, 60, 90, 255],
    });
    let mut out = src.clone();
    fx("artistic.filmGrain", json!({"grain": 20, "highlightArea": 20})).apply(&mut out, w, h, &space(w, h));
    assert_ne!(out, src);
    for (p, original) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(p[3], original[3]);
        assert!(p[..3].iter().all(|c| *c <= p[3]), "premultiplied: {p:?}");
        if original[3] == 0 {
            assert_eq!(p, original);
        }
    }
}

#[test]
fn film_grain_pattern_survives_redraws_moves_resolution_changes_and_tiles() {
    let (w, h) = (32, 24);
    let src = image(w, h, |_, _| grey(128));
    let grain = fx("artistic.filmGrain", json!({"grain": 15}));
    let mut whole = src.clone();
    grain.apply(&mut whole, w, h, &space(w, h));
    let mut again = src.clone();
    grain.apply(&mut again, w, h, &space(w, h));
    assert_eq!(whole, again);
    let moved = PixelSpace { to_doc: Affine::translate((17.0, -9.0)), center: space(w, h).center + craft_geom::Vec2::new(17.0, -9.0), ..space(w, h) };
    let mut shifted = src;
    grain.apply(&mut shifted, w, h, &moved);
    assert_eq!(whole, shifted);
    let mut two = image(2 * w, 2 * h, |_, _| grey(128));
    grain.apply(&mut two, 2 * w, 2 * h, &PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) });
    let mut difference = 0u64;
    for y in 0..h {
        for x in 0..w {
            let down = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| u32::from(at(&two, 2 * w, 2 * x + dx, 2 * y + dy)[0]));
            let down = (down.iter().sum::<u32>() / 4) as u8;
            difference += u64::from(at(&whole, w, x, y)[0].abs_diff(down));
        }
    }
    let mean_delta = difference as f64 / (w * h) as f64;
    let fine_deviation = film_grain_deviation(two.as_chunks::<4>().0.iter().map(|p| f64::from(p[0])));
    // Compare each pixel's grain with the mean of the four finer pixels it covers.
    // Measure the difference relative to grain strength.
    assert!(mean_delta < 0.25 * fine_deviation, "the field keeps its document scale: mean delta {mean_delta}, point deviation {fine_deviation}");
    let (tw, th) = (13, 11);
    let mut tile = image(tw, th, |_, _| grey(128));
    grain.apply(&mut tile, tw, th, &PixelSpace { to_doc: Affine::translate((5.0, 3.0)), ..space(w, h) });
    for y in 0..th {
        for x in 0..tw {
            assert_eq!(at(&tile, tw, x, y), at(&whole, w, x + 5, y + 3), "no tile seam");
        }
    }
}

#[test]
fn film_grain_keeps_the_hue_and_scales_with_alpha() {
    let (w, h) = (256, 256);
    let original = [180, 100, 60, 255];
    let mut out = image(w, h, |_, _| original);
    // One tone has no lighter part for Intensity to lighten.
    fx("artistic.filmGrain", json!({"grain": 0, "intensity": 10})).apply(&mut out, w, h, &space(w, h));
    assert_eq!(out.as_chunks::<4>().0.len(), w * h);
    assert!(out.as_chunks::<4>().0.iter().all(|p| *p == original));
    let grain = fx("artistic.filmGrain", json!({"grain": 4}));
    grain.apply(&mut out, w, h, &space(w, h));
    assert_ne!(at(&out, w, 0, 0), at(&out, w, 1, 0), "each point has its own grain");
    for p in out.as_chunks::<4>().0 {
        // The channels keep their proportions to the largest one, but for rounding.
        assert!((f64::from(p[1]) - f64::from(p[0]) * 100.0 / 180.0).abs() <= 1.0, "{p:?}");
        assert!((f64::from(p[2]) - f64::from(p[0]) * 60.0 / 180.0).abs() <= 1.0, "{p:?}");
    }
    // These straight colours have exact premultiplied representations at alpha 85 and 170.
    let colour = [180, 120, 60];
    let mut opaque = image(w, h, |_, _| [colour[0], colour[1], colour[2], 255]);
    grain.apply(&mut opaque, w, h, &space(w, h));
    for alpha in [85u8, 170] {
        let mut translucent = image(w, h, |_, _| {
            let [r, g, b] = colour.map(|c| (u32::from(c) * u32::from(alpha) / 255) as u8);
            [r, g, b, alpha]
        });
        grain.apply(&mut translucent, w, h, &space(w, h));
        for (p, full) in translucent.as_chunks::<4>().0.iter().zip(opaque.as_chunks::<4>().0) {
            for c in 0..3 {
                let expected = (u32::from(full[c]) * u32::from(alpha) + 127) / 255;
                assert!(i32::from(p[c]).abs_diff(expected as i32) <= 1, "alpha scales colour consistently: {p:?}, {full:?}");
            }
            assert_eq!(p[3], alpha);
        }
    }
}

#[test]
fn film_grain_is_visible_on_dark_fills_with_even_shadow_and_midtone_strength() {
    let (w, h) = (128, 96);
    let grain = fx("artistic.filmGrain", json!({}));
    let render = |tone| {
        let mut out = image(w, h, |_, _| grey(tone));
        grain.apply(&mut out, w, h, &space(w, h));
        out
    };
    let black = render(0);
    assert!(black.as_chunks::<4>().0.iter().any(|p| p[0] > 2), "pure black takes light grain speckles");
    assert!(film_grain_deviation(black.as_chunks::<4>().0.iter().map(|p| f64::from(p[0]))) > 2.0);
    let dark = render(26);
    let mid = render(128);
    let [dark, mid] = [dark, mid].map(|out| film_grain_deviation(out.as_chunks::<4>().0.iter().map(|p| f64::from(p[0]))));
    assert!(dark > 4.0 && (dark / mid - 1.0).abs() < 0.02, "default grain must remain even across shadows and midtones: {dark}, {mid}");
}

#[test]
fn film_grain_tiles_match_at_fractional_centres_and_rotated_scales() {
    let (w, h) = (40, 32);
    let grain = fx("artistic.filmGrain", json!({"grain": 15}));
    for scale in [0.7, 2.5] {
        let s = PixelSpace { to_doc: Affine::rotate(0.37) * Affine::scale(scale), px: scale, center: Point::new(12.375, -4.625), ..space(w, h) };
        let mut whole = image(w, h, |_, _| grey(128));
        grain.apply(&mut whole, w, h, &s);
        let (tw, th) = (19, 13);
        let mut tile = image(tw, th, |_, _| grey(128));
        grain.apply(&mut tile, tw, th, &PixelSpace { to_doc: s.to_doc * Affine::translate((7.0, 5.0)), ..s });
        for y in 0..th {
            for x in 0..tw {
                assert_eq!(at(&tile, tw, x, y), at(&whole, w, x + 7, y + 5), "fractional rotated tile seam at scale {scale}");
            }
        }
    }
}

#[test]
fn film_grain_minification_quiets_the_noise_instead_of_aliasing_at_full_strength() {
    let (w, h) = (64, 64);
    let grain = fx("artistic.filmGrain", json!({"grain": 20}));
    let spread = |scale| {
        let mut out = image(w, h, |_, _| grey(128));
        grain.apply(&mut out, w, h, &PixelSpace { to_doc: Affine::scale(scale), px: scale, ..space(w, h) });
        out.as_chunks::<4>().0.iter().map(|p| f64::from(p[0].abs_diff(128))).sum::<f64>() / (w * h) as f64
    };
    let normal = spread(1.0);
    assert!(normal > 2.0);
    assert!(spread(2.0) < normal && spread(4.0) < normal / 2.0);
}

#[test]
fn film_grain_sampling_modes_blend_without_a_zoom_threshold_pop() {
    let (w, h) = (64, 48);
    let grain = fx("artistic.filmGrain", json!({"grain": 20}));
    for boundary in [0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0] {
        // Hold sample coordinates fixed to isolate the footprint-mode boundary. Changing
        // to_doc as well moves the texture, which can exceed this limit far from the origin.
        let render = |scale| {
            let mut out = image(w, h, |_, _| grey(128));
            grain.apply(&mut out, w, h, &PixelSpace { to_doc: Affine::scale(boundary), px: scale, ..space(w, h) });
            out
        };
        let (left, right) = (render(boundary - 1e-4), render(boundary + 1e-4));
        let change = left.iter().zip(right).map(|(a, b)| f64::from(a.abs_diff(b))).sum::<f64>() / left.len() as f64;
        assert!(change < 0.25, "no sudden grain change around px={boundary}: {change}");
    }
}

#[test]
fn film_grain_coarse_variance_tracks_an_independent_dense_footprint_average() {
    let (w, h, samples) = (32, 32, 16);
    let grain = fx("artistic.filmGrain", json!({"grain": 20}));
    let deviation = |values: &[f64]| {
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt()
    };
    for scale in [1.0, 2.0, 4.0, 8.0] {
        let s = PixelSpace {
            to_doc: Affine::scale(scale),
            px: scale,
            // The grain's points line up with the coarse pixels.
            center: Point::new(w as f64 * scale / 2.0, h as f64 * scale / 2.0),
            ..space(w, h)
        };
        let mut actual = image(w, h, |_, _| grey(128));
        grain.apply(&mut actual, w, h, &s);
        // 16×16 point samples per coarse pixel, of a raster fine enough to show each point's own
        // grain.
        let fine_scale = scale / samples as f64;
        let mut fine = image(w * samples, h * samples, |_, _| grey(128));
        grain.apply(&mut fine, w * samples, h * samples, &PixelSpace { to_doc: Affine::scale(fine_scale), px: fine_scale, ..s });
        let mut reference = Vec::new();
        let mut coarse = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0u32;
                for dy in 0..samples {
                    for dx in 0..samples {
                        sum += u32::from(at(&fine, w * samples, x * samples + dx, y * samples + dy)[0]);
                    }
                }
                reference.push(f64::from(sum) / (samples * samples) as f64);
                coarse.push(f64::from(at(&actual, w, x, y)[0]));
            }
        }
        let ratio = deviation(&coarse) / deviation(&reference);
        assert!((0.85..=1.15).contains(&ratio), "a pixel shows its points evened out at px={scale}: relative deviation {ratio}");
    }
}

#[test]
fn film_grain_strength_is_stable_under_subpixel_centre_shifts() {
    let (w, h) = (192, 128);
    let grain = fx("artistic.filmGrain", json!({"grain": 20}));
    for scale in [0.25, 0.5, 1.0] {
        let mut deviations = Vec::new();
        for phase in [0.0, 0.25, 0.5, 0.75] {
            let mut out = image(w, h, |_, _| grey(128));
            let s = PixelSpace {
                to_doc: Affine::scale(scale),
                px: scale,
                center: Point::new(w as f64 * scale / 2.0 + phase, h as f64 * scale / 2.0 + phase),
                ..space(w, h)
            };
            grain.apply(&mut out, w, h, &s);
            deviations.push(film_grain_deviation(out.as_chunks::<4>().0.iter().map(|p| f64::from(p[0]))));
        }
        let min = deviations.iter().copied().fold(f64::INFINITY, f64::min);
        let max = deviations.iter().copied().fold(0.0, f64::max);
        assert!(min > 1.0 && max / min < 1.06, "centre phase must not change grain strength at px={scale}: {deviations:?}");
    }
}

fn film_grain_deviation(values: impl Iterator<Item = f64>) -> f64 {
    let (mut count, mut sum, mut square_sum) = (0.0, 0.0, 0.0);
    for v in values {
        count += 1.0;
        sum += v;
        square_sum += v * v;
    }
    (square_sum / count - (sum / count).powi(2)).max(0.0).sqrt()
}

#[test]
fn film_grain_preserves_byte_values_when_the_grain_is_too_small_to_round() {
    let (w, h) = (256, 256);
    let src = image(w, h, |x, y| {
        let alpha = y as u8;
        [(x as u8).min(alpha), (255 - x as u8).min(alpha), (x / 2) as u8 % alpha.max(1), alpha]
    });
    let mut out = src.clone();
    // Even the maximum field value cannot change half a premultiplied byte at this strength.
    fx("artistic.filmGrain", json!({"grain": 0.01})).apply(&mut out, w, h, &space(w, h));
    assert_eq!(out, src, "invisible noise preserves every colour/coverage combination");
}

#[test]
fn film_grain_puts_no_black_ink_on_cmyk_art_and_preserves_coverage() {
    let (w, h) = (64, 48);
    let grain = fx("artistic.filmGrain", json!({"grain": 14}));
    // Complemented inks of a rich black, premultiplied by the same coverage.
    let mut cmy = image(w, h, |_, _| [70, 80, 90, 200]);
    let mut k = image(w, h, |_, _| [40, 40, 40, 200]);
    grain.apply(&mut cmy, w, h, &PixelSpace { channels: Channels::CmyPlane, ..space(w, h) });
    grain.apply(&mut k, w, h, &PixelSpace { channels: Channels::KPlane, ..space(w, h) });
    let (mut lighter, mut darker, mut less_black) = (0, 0, 0);
    for (cmy, k) in cmy.as_chunks::<4>().0.iter().zip(k.as_chunks::<4>().0) {
        assert_eq!((cmy[3], k[3]), (200, 200));
        assert!(cmy[..3].iter().all(|v| *v <= 200) && k[..3].iter().all(|v| *v <= 200));
        assert_eq!(k[0], k[1]);
        assert_eq!(k[1], k[2]);
        assert!(k[0] >= 40, "the grain adds no black ink: {k:?}");
        lighter += usize::from(cmy[0] > 70);
        darker += usize::from(cmy[0] < 70);
        less_black += usize::from(k[0] > 40);
    }
    assert!(lighter > w * h / 5 && darker > w * h / 5 && less_black > w * h / 2, "{lighter} {darker} {less_black}");
}

#[test]
fn film_grain_does_not_imprint_a_periodic_contrast_grid_at_close_zoom() {
    let (w, h) = (256, 256);
    let grain = fx("artistic.filmGrain", json!({"grain": 20}));
    for (scale, period) in [(0.25, 4), (0.125, 8)] {
        let mut out = image(w, h, |_, _| grey(128));
        grain.apply(&mut out, w, h, &PixelSpace { to_doc: Affine::scale(scale), px: scale, center: Point::new(32.0, 32.0), ..space(w, h) });
        // Compare grain strength at each position within a square point of the grain grid.
        let mut deviations = Vec::new();
        for dy in 0..period {
            for dx in 0..period {
                let values = (dy..h).step_by(period).flat_map(|y| (dx..w).step_by(period).map(move |x| (x, y)));
                deviations.push(film_grain_deviation(values.map(|(x, y)| f64::from(at(&out, w, x, y)[0]))));
            }
        }
        let min = deviations.iter().copied().fold(f64::INFINITY, f64::min);
        let max = deviations.iter().copied().fold(0.0, f64::max);
        assert!(max / min < 1.12, "no visible cell-contrast grid at px={scale}: min={min}, max={max}");
    }
}

#[test]
fn film_grain_strength_falls_smoothly_across_noninteger_zoom_levels() {
    let (w, h) = (128, 96);
    let grain = fx("artistic.filmGrain", json!({"grain": 20}));
    let mut previous = f64::INFINITY;
    for scale in [0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0] {
        let mut out = image(w, h, |_, _| grey(128));
        grain.apply(
            &mut out,
            w,
            h,
            &PixelSpace {
                to_doc: Affine::scale(scale),
                px: scale,
                center: Point::new(w as f64 * scale / 2.0 + 0.375, h as f64 * scale / 2.0 - 0.625),
                ..space(w, h)
            },
        );
        let deviation = film_grain_deviation(out.as_chunks::<4>().0.iter().map(|p| f64::from(p[0])));
        assert!(deviation <= previous * 1.06, "grain must not gain contrast when zooming out at px={scale}: {deviation} after {previous}");
        previous = deviation;
    }
}

#[test]
fn film_grain_leaves_invalid_coordinate_spaces_alone() {
    let (w, h) = (8, 8);
    let src = image(w, h, |_, _| grey(128));
    for invalid in [
        PixelSpace { px: 0.0, ..space(w, h) },
        PixelSpace { px: f64::NAN, ..space(w, h) },
        PixelSpace { to_doc: Affine::scale(0.0), ..space(w, h) },
        PixelSpace { center: Point::new(f64::INFINITY, 0.0), ..space(w, h) },
    ] {
        let mut out = src.clone();
        fx("artistic.filmGrain", json!({})).apply(&mut out, w, h, &invalid);
        assert_eq!(out, src);
    }
    let mut out = src.clone();
    PixelFx::FilmGrain { grain: f64::NAN, highlight: 0.0, intensity: 10.0 }.apply(&mut out, w, h, &space(w, h));
    assert_eq!(out, src, "directly constructed non-finite parameters are harmless too");
}

#[test]
fn params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("blur.radial", json!({})), PixelFx::RadialBlur { amount: 10.0, zoom: false, passes: 6, center: [0.5, 0.5] });
    assert_eq!(
        fx("blur.radial", json!({"amount": 1e308, "method": "ZOOM", "quality": "best", "centerX": 0.25, "centerY": 1})),
        PixelFx::RadialBlur { amount: 100.0, zoom: true, passes: 8, center: [0.25, 1.0] }
    );
    // A saved center outside the bounds (the commands refuse one) draws at the nearest edge.
    assert_eq!(
        fx("blur.radial", json!({"amount": -5, "quality": "nonsense", "centerX": -3, "centerY": 7})),
        PixelFx::RadialBlur { amount: 1.0, zoom: false, passes: 6, center: [0.0, 1.0] }
    );
    assert_eq!(fx("blur.smart", json!({})), PixelFx::SmartBlur { radius: 3.0, threshold: 25.0, samples: 7, mode: SmartBlurMode::Normal });
    assert_eq!(
        fx("blur.smart", json!({"radius": "1e999", "threshold": -1, "quality": "low", "blurMode": "EDGEONLY"})),
        PixelFx::SmartBlur { radius: 3.0, threshold: 0.1, samples: 5, mode: SmartBlurMode::EdgeOnly }
    );
    assert_eq!(
        fx("blur.smart", json!({"blurMode": "overlayEdge"})),
        PixelFx::SmartBlur { radius: 3.0, threshold: 25.0, samples: 7, mode: SmartBlurMode::OverlayEdge }
    );
    assert_eq!(fx("blur.smart", json!({"blurMode": "overlay"})), fx("blur.smart", json!({})));
    // Every Mode menu value is documented in the catalogue and parses to a mode of its own.
    let doc = crate::effect_info("blur.smart").unwrap().params;
    for (i, (_, v)) in SMART_BLUR_MODES.iter().enumerate() {
        assert!(doc.contains(&format!("\"{v}\"")), "{v}");
        assert_eq!(SmartBlurMode::parse(v), [SmartBlurMode::Normal, SmartBlurMode::EdgeOnly, SmartBlurMode::OverlayEdge][i], "{v}");
    }
    assert_eq!(fx("sharpen.unsharpMask", json!({})), PixelFx::UnsharpMask { amount: 0.5, radius: 1.0, threshold: 0.0 });
    assert_eq!(
        fx("sharpen.unsharpMask", json!({"amount": 1e9, "radius": 0, "threshold": 1e9})),
        PixelFx::UnsharpMask { amount: 5.0, radius: 0.1, threshold: 255.0 }
    );
    assert_eq!(fx("stylize.glowingEdges", json!({})), PixelFx::GlowingEdges { width: 2.0, brightness: 6.0, smoothness: 5.0 });
    for id in PIXEL_EFFECTS {
        assert!(crate::is_raster(id) && crate::effect_info(id).is_some_and(|e| e.raster), "{id}");
    }
}

#[test]
fn outsets_follow_the_object() {
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    let spin = fx("blur.radial", json!({}));
    let far = 0.5 * 100f64.hypot(50.0);
    assert!((spin.outset(b) - (far - 25.0)).abs() < 1e-9);
    assert!(fx("blur.radial", json!({"method": "zoom", "amount": 100})).outset(b) > 0.4 * far);
    // About a corner the spin reaches the circle through the opposite corner, the whole diagonal out.
    let corner = fx("blur.radial", json!({"centerX": 0, "centerY": 0}));
    assert!((corner.outset(b) - 100f64.hypot(50.0)).abs() < 1e-9, "{}", corner.outset(b));
    let zoom = |center: f64| fx("blur.radial", json!({"method": "zoom", "amount": 100, "centerX": center, "centerY": center})).outset(b);
    assert!((zoom(1.0) - 2.0 * zoom(0.5)).abs() < 1e-9, "a zoom about a corner reaches twice as far");
    assert_eq!(fx("blur.smart", json!({"radius": 4})).outset(b), 0.0);
    // The edge modes also read the copy blurred over a wide radius's samples, and take colors from it.
    let edges = fx("blur.smart", json!({"radius": 4, "quality": "low", "blurMode": "edgeOnly"}));
    assert_eq!((edges.reach(1.0), edges.carries(b, 1.0)), (Some(5.0), 5.0));
    // Two passes, each along the rows and the columns, look 2.5 standard deviations far.
    let low = fx("blur.smart", json!({"radius": 4, "quality": "low"}));
    let reach = 5.0 * 6f64.sqrt();
    assert!((low.reach(1.0).unwrap() - reach).abs() < 1e-9 && (low.carries(b, 1.0) - reach).abs() < 1e-9, "{:?}", low.reach(1.0));
    assert_eq!(fx("sharpen.unsharpMask", json!({})).outset(b), 0.0);
    assert_eq!(spin.reach(1.0), None);
    assert_eq!(fx("sharpen.unsharpMask", json!({"radius": 2})).reach(1.0), Some(6.0));
}

/// A filter that mixes the colors of neighboring pixels says so, also when it keeps the object's
/// coverage. Each one draws two fields of gray squares that differ in the left half alone: the pixels
/// that change in the right half lie within the distance that the filter names.
#[test]
fn filters_carry_colors_as_far_as_the_art_beside_them_changes_them() {
    let (w, h) = (96, 48);
    let bounds = Rect::new(0.0, 0.0, w as f64, h as f64);
    for (id, params) in [
        ("artistic.smudgeStick", json!({"intensity": 0})),
        ("artistic.smudgeStick", json!({"intensity": 10})),
        ("artistic.filmGrain", json!({"intensity": 10})),
        ("brushStrokes.darkStrokes", json!({})),
        ("artistic.sponge", json!({})),
        ("artistic.paintDaubs", json!({})),
        ("artistic.paletteKnife", json!({})),
        ("artistic.dryBrush", json!({})),
        ("artistic.cutout", json!({})),
        ("artistic.fresco", json!({})),
        ("artistic.watercolor", json!({})),
        ("sketch.stamp", json!({})),
        ("sketch.basRelief", json!({})),
        ("sketch.chrome", json!({})),
        ("sketch.notePaper", json!({})),
        ("sketch.plaster", json!({})),
        ("sketch.tornEdges", json!({})),
        ("pixelate.colorHalftone", json!({})),
        ("blur.radial", json!({"amount": 100})),
    ] {
        let effect = fx(id, params);
        let drawn = |left: u64| {
            let tone = |x: usize, y: usize| pixelate::rand(if x < w / 2 { left } else { 1 }, (x / 4) as i64, (y / 4) as i64, 0);
            let mut out = image(w, h, |x, y| grey((255.0 * tone(x, y)) as u8));
            effect.apply(&mut out, w, h, &space(w, h));
            out
        };
        let (one, other) = (drawn(2), drawn(3));
        let changed = (w / 2..w).filter(|x| (0..h).any(|y| at(&one, w, *x, y) != at(&other, w, *x, y))).max();
        let far = changed.map_or(0, |x| x + 1 - w / 2);
        let carries = effect.carries(bounds, 1.0);
        assert!(far > 0, "{id}: the left half changes the right one");
        assert!(far as f64 <= carries + 1.0, "{id} changes {far} pixels and says {carries}");
    }
}

/// Filters that work in cells of the raster grid carry colors farther where its lines are farther apart,
/// and those that decide each pixel by itself carry none.
#[test]
fn the_distance_of_carried_colors_follows_the_raster_grid() {
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    let carries = |id: &str, line: f64| fx(id, json!({})).carries(b, line);
    assert!((carries("pixelate.colorHalftone", 2.0) - 2.0 * carries("pixelate.colorHalftone", 1.0)).abs() < 1e-9);
    assert_eq!((carries("video.deinterlace", 1.0), carries("video.deinterlace", 3.0)), (2.0, 6.0));
    for id in ["pixelate.mezzotint", "texture.grain", "texture.texturizer", "video.ntscColors"] {
        assert_eq!(carries(id, 1.0), 0.0, "{id}");
    }
    // The whole object's pieces and tones decide these.
    for id in ["artistic.cutout", "artistic.fresco", "artistic.watercolor", "sketch.chrome", "brushStrokes.inkOutlines", "brushStrokes.sumiE"] {
        assert_eq!(carries(id, 1.0), 100.0, "{id}");
    }
    // Intensity lightens a share of the object's tones.
    let lightened = |id: &str, intensity: f64| fx(id, json!({"intensity": intensity})).carries(b, 1.0);
    assert_eq!([0.0, 1.0].map(|i| lightened("artistic.filmGrain", i)), [0.0, 100.0]);
    let near = lightened("artistic.smudgeStick", 0.0);
    assert!(near > 0.0 && near < 50.0, "{near}");
    assert_eq!(lightened("artistic.smudgeStick", 1.0), 100.0);
}

/// In pixels five points wide the slopes and the softenings of the Sketch filters read the pixels beside
/// a pixel, and the distance that the filter names holds them.
#[test]
fn the_distance_of_carried_colors_holds_the_pixels_beside_a_wide_one() {
    let (w, h, px) = (40, 20, 5.0);
    let bounds = Rect::new(0.0, 0.0, px * w as f64, px * h as f64);
    let wide = PixelSpace {
        to_doc: Affine::scale(px),
        px,
        center: bounds.center(),
        size: bounds.size().to_vec2(),
        extent: 0.5 * bounds.width().hypot(bounds.height()),
        ..space(w, h)
    };
    for (id, params) in
        [("sketch.basRelief", json!({"detail": 15, "smoothness": 1})), ("sketch.notePaper", json!({})), ("sketch.plaster", json!({"smoothness": 1}))]
    {
        let effect = fx(id, params);
        // Gray rows, black and white by turns in the column beside the right half in one of the two.
        let drawn = |beside: [u8; 2]| {
            let mut out = image(w, h, |x, y| grey(if x + 1 == w / 2 { beside[y / 4 % 2] } else { 40 + 160 * (y / 4 % 2) as u8 }));
            effect.apply(&mut out, w, h, &wide);
            out
        };
        let (one, other) = (drawn([0, 255]), drawn([255, 0]));
        let changed = (w / 2..w).filter(|x| (0..h).any(|y| at(&one, w, *x, y) != at(&other, w, *x, y))).max();
        // From the middle of the last pixel that changes to the column.
        let far = px * (changed.map_or(0, |x| x + 1 - w / 2) as f64 - 0.5);
        let carries = RasterFx::Pixel(effect.clone()).carries_on(bounds, crate::PixelGrid { px, line: 1.0 });
        assert!(far > 0.0, "{id}: the column changes the pixels beside it");
        assert!(far <= carries, "{id} changes pixels {far} points away and says {carries}");
    }

    // A 4 × 4 raster at 5 pt per pixel has a center 10√2 pt from a corner and 10 pt from a side.
    // The 35° spin has an outset of 10√2 - 10 = 4.14 pt and a spin chord of
    // 20√2 sin(35° / 4) = 4.30 pt. The chord is larger, so a spin mixes colors up to 4.30 pt apart.
    // The 40% zoom has an outset of 10√2 × (exp(ln(1.4)) - 1) = 5.66 pt.
    //
    // In pixels relative to the blur center, spin samples from (1.5, 0.5) at angles from -17.5° to
    // 17.5°. At 13.125° through 17.5° the sample is between the centers at x = 0.5 and 1.5,
    // y = 0.5 and 1.5. Bilinear interpolation gives the input at (0.5, 1.5) at least 0.05 weight.
    // Zoom scales (1.5, 1.5) by exp(t × ln(1.4)) for t from -0.5 to 0.5. For t from -0.5 to
    // -0.375, both coordinates are between 1.26 and 1.33, so the input at (0.5, 0.5) has
    // a weight greater than 0.03. Best quality takes at least four of its 32 samples in each
    // interval, enough for the output to change even after rounding to a byte.
    //
    // Both input centers are 5√2 = 7.07 pt from their output centers. The stated distance is the
    // spin chord or the zoom outset, 5√2 pt for interpolation and 5 pt for partial coverage
    // together: 16.37 pt for spin and 17.73 pt for zoom.
    let side = 4;
    let bounds = Rect::new(0.0, 0.0, px * side as f64, px * side as f64);
    let coarse = PixelSpace { center: bounds.center(), size: bounds.size().to_vec2(), extent: 0.5 * bounds.width().hypot(bounds.height()), ..wide };
    let grid = crate::PixelGrid { px, line: 1.0 };
    for (method, amount, (sx, sy), (tx, ty)) in [("spin", 35, (2, 3), (3, 2)), ("zoom", 40, (2, 2), (3, 3))] {
        let effect = fx("blur.radial", json!({"method": method, "amount": amount, "quality": "best"}));
        let drawn = |tone| {
            let mut out = image(side, side, |x, y| grey(if (x, y) == (sx, sy) { tone } else { 0 }));
            effect.apply(&mut out, side, side, &coarse);
            at(&out, side, tx, ty)
        };
        assert_ne!(drawn(0), drawn(255), "{method}: the diagonal input changes the output");
        let far = px * (sx.abs_diff(tx) as f64).hypot(sy.abs_diff(ty) as f64);
        let carries = RasterFx::Pixel(effect).carries_on(bounds, grid);
        assert!(far <= carries, "{method} changes a pixel {far} points away and says {carries}");
    }
}

#[test]
fn wrong_sizes_and_empty_rasters_are_left_alone() {
    for id in PIXEL_EFFECTS {
        let f = fx(id, json!({}));
        let mut d = vec![200u8; 4 * 10];
        f.apply(&mut d, 3, 3, &space(3, 3));
        f.apply(&mut d, 0, 10, &space(0, 10));
        f.apply(&mut [], 0, 0, &space(0, 0));
        assert_eq!(d.len(), 40, "{id}");
        assert!(d.iter().all(|v| *v == 200), "{id}");
    }
}

/// The bounds of art with no pixels rely on [`PixelFx::needs_paint`] being right for every filter.
#[test]
fn every_effect_leaves_a_transparent_raster_transparent() {
    let (w, h) = (40, 30);
    for id in PIXEL_EFFECTS {
        for p in [
            json!({}),
            json!({"blurMode": "edgeOnly", "method": "zoom"}),
            json!({"blurMode": "overlayEdge", "invert": true, "relief": 50, "intensity": 100, "contrast": 100}),
        ] {
            let f = fx(id, p);
            assert!(f.needs_paint(), "{id}");
            let mut d = vec![0u8; w * h * 4];
            f.apply(&mut d, w, h, &space(w, h));
            assert!(d == vec![0u8; w * h * 4], "{f:?}");
        }
    }
    let flood = fx(crate::SVG_FILTER, json!({"xml": r##"<filter id="Flood"><feFlood flood-color="#ff0000"/></filter>"##}));
    assert!(!flood.needs_paint());
    let mut d = vec![0u8; w * h * 4];
    flood.apply(&mut d, w, h, &space(w, h));
    assert!(d.iter().any(|v| *v > 0), "a flood paints on a transparent raster");
}

#[test]
fn extreme_parameters_finish() {
    let (w, h) = (40, 30);
    let src = image(w, h, |x, y| if (x / 5 + y / 5) % 2 == 0 { grey(250) } else { [0, 0, 0, 0] });
    let tiny = PixelSpace { px: 1e-9, ..space(w, h) };
    let huge = PixelSpace { px: 1e9, center: Point::new(f64::MAX, -1e300), ..space(w, h) };
    for id in PIXEL_EFFECTS {
        for p in [json!({"amount": 1e308, "radius": 1e308, "threshold": 1e308, "quality": "best"}), json!({"amount": 0, "radius": 0})] {
            for s in [tiny, huge, space(w, h)] {
                let mut d = src.clone();
                fx(id, p.clone()).apply(&mut d, w, h, &s);
            }
        }
    }
}

#[test]
fn every_effect_is_deterministic() {
    let (w, h) = (32, 24);
    let src = image(w, h, |x, y| {
        let a = if x > 4 { 255 } else { 128 };
        [((x * 8) as u8).min(a), ((y * 10) as u8).min(a), ((x * y % 256) as u8).min(a), a]
    });
    for id in PIXEL_EFFECTS {
        let f = fx(id, json!({"amount": 40, "radius": 3, "threshold": 40}));
        let (mut a, mut b) = (src.clone(), src.clone());
        f.apply(&mut a, w, h, &space(w, h));
        f.apply(&mut b, w, h, &space(w, h));
        assert_eq!(a, b, "{id}");
        assert_ne!(a, src, "{id} changes the image");
        // Premultiplied stays premultiplied.
        assert_eq!(a.as_chunks::<4>().0.len(), w * h, "{id}");
        assert!(a.as_chunks::<4>().0.iter().all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "{id}");
    }
}

#[test]
fn glowing_edges_draw_a_bright_outline_and_preserve_premultiplication() {
    let (w, h) = (9, 9);
    let src = image(w, h, |x, _| if x < 4 { [0, 0, 0, 200] } else { [200, 200, 200, 200] });
    let mut out = src.clone();
    fx("stylize.glowingEdges", json!({"edgeWidth": 1, "smoothness": 1, "edgeBrightness": 20})).apply(&mut out, w, h, &space(w, h));
    assert!(at(&out, w, 3, 4)[0] > 0 || at(&out, w, 4, 4)[0] > 0);
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
}

#[test]
fn spin_blur_smears_along_arcs_and_keeps_the_centre() {
    let (w, h) = (41, 41);
    // A white dot 12 px right of the centre (20.5, 20.5), and one on the centre.
    let src = image(w, h, |x, y| if (x == 32 || x == 20) && y == 20 { grey(255) } else { [0, 0, 0, 0] });
    let mut d = src.clone();
    fx("blur.radial", json!({"amount": 60, "quality": "best"})).apply(&mut d, w, h, &space(w, h));
    // 60° of arc around the centre: up to 30° either way, 12 px out: (20.5 + 12 cos 20°, 20.5 ± 12 sin 20°).
    assert!(at(&d, w, 31, 16)[3] > 0 && at(&d, w, 31, 24)[3] > 0, "the dot spreads along its circle");
    assert_eq!(at(&d, w, 32, 10)[3], 0, "not beyond the arc");
    assert_eq!(at(&d, w, 26, 20)[3], 0, "not towards the centre");
    assert!(at(&d, w, 20, 20)[3] > 100, "the centre barely moves: {:?}", at(&d, w, 20, 20));
    // Zoom smears along the ray instead.
    let mut z = src.clone();
    fx("blur.radial", json!({"amount": 60, "method": "zoom", "quality": "best"})).apply(&mut z, w, h, &space(w, h));
    assert!(at(&z, w, 35, 20)[3] > 0 && at(&z, w, 29, 20)[3] > 0, "the dot streaks along the ray");
    assert_eq!(at(&z, w, 32, 16)[3], 0, "not across it");
}

/// The Blur Center moves the point the blur turns about: a dot on it stays sharp, a dot on the
/// object's centre then spreads, and the center follows the object when it moves or is scaled.
#[test]
fn radial_blur_turns_about_its_blur_center() {
    let (w, h) = (41, 41);
    // A dot on pixel (10, 30), whose centre (10.5, 30.5) is the Blur Center below, and one on the
    // object's centre.
    let src = image(w, h, |x, y| if (x == 10 && y == 30) || (x == 20 && y == 20) { grey(255) } else { [0, 0, 0, 0] });
    let blur = |p: serde_json::Value, s: &PixelSpace, src: &[u8]| {
        let mut d = src.to_vec();
        fx("blur.radial", p).apply(&mut d, w, h, s);
        d
    };
    let off = json!({"amount": 60, "quality": "best", "centerX": 10.5 / 41.0, "centerY": 30.5 / 41.0});
    let d = blur(off.clone(), &space(w, h), &src);
    assert!(at(&d, w, 10, 30)[3] > 100, "the dot on the Blur Center barely moves: {:?}", at(&d, w, 10, 30));
    assert!(at(&d, w, 20, 20)[3] < 100, "the dot on the object's centre spreads: {:?}", at(&d, w, 20, 20));
    // The default center is the object's centre, the same as no center at all.
    assert_eq!(blur(json!({"amount": 60, "centerX": 0.5, "centerY": 0.5}), &space(w, h), &src), blur(json!({"amount": 60}), &space(w, h), &src));
    // Moved 7 pt right and 3 pt down, the object draws the same pixels.
    let moved = PixelSpace { to_doc: Affine::translate((7.0, 3.0)), center: space(w, h).center + craft_geom::Vec2::new(7.0, 3.0), ..space(w, h) };
    assert_eq!(blur(off.clone(), &moved, &src), d, "the center moves with the object");
    // Drawn at twice the size (two points a pixel), the center lies on the same pixels.
    let big =
        PixelSpace { to_doc: Affine::scale(2.0), px: 2.0, center: Point::new(41.0, 41.0), size: craft_geom::Vec2::new(82.0, 82.0), ..space(w, h) };
    assert_eq!(blur(off, &big, &src), d, "the center scales with the object");
}

#[test]
fn smart_blur_smooths_noise_and_keeps_edges() {
    let (w, h) = (40, 20);
    // Left: grey 100 with ±6 noise; right: white.
    let src = image(w, h, |x, y| if x < 20 { grey(if (x + y) % 2 == 0 { 94 } else { 106 }) } else { grey(255) });
    let mut d = src.clone();
    fx("blur.smart", json!({"radius": 3, "threshold": 25})).apply(&mut d, w, h, &space(w, h));
    let v = at(&d, w, 8, 10)[0];
    assert!((97..=103).contains(&v), "noise smoothed: {v}");
    assert!(at(&d, w, 19, 10)[0] < 120, "the edge's dark side doesn't take the white");
    assert_eq!(at(&d, w, 20, 10)[0], 255, "the edge's white side stays white");
    // A threshold above the step blurs across it.
    let mut all = src.clone();
    fx("blur.smart", json!({"radius": 3, "threshold": 100})).apply(&mut all, w, h, &space(w, h));
    assert_eq!(at(&all, w, 20, 10)[0], 255, "a 155-level step is still past 100");
}

#[test]
fn smart_blur_normal_mode_keeps_its_pixels() {
    let (w, h) = (48, 40);
    let src = image(w, h, |x, y| {
        let a = if x > 4 && y < 36 { 255 } else { 128 };
        [((x * 5 + y) as u8).min(a), ((y * 6) as u8).min(a), (((x * y) % 97) as u8).min(a), a]
    });
    for p in [json!({}), json!({"radius": 2, "threshold": 10, "quality": "high"}), json!({"radius": 12, "threshold": 40, "quality": "low"})] {
        let mut d = src.clone();
        fx("blur.smart", p.clone()).apply(&mut d, w, h, &space(w, h));
        let mut normal = src.clone();
        let mut p = p;
        p["blurMode"] = json!("normal");
        fx("blur.smart", p).apply(&mut normal, w, h, &space(w, h));
        assert_eq!(d, normal);
    }
}

/// Smart Blur at radius 1 blends each pixel with the neighbours whose color lies within the
/// threshold: grays 100 and 110 move towards each other, 200 is 90 levels from 110 and stays, and
/// the two grays 100 after it have the same color at coverage 255 and 128, so both stay.
#[test]
fn smart_blur_averages_only_the_neighbours_within_the_threshold() {
    let (w, h) = (5, 1);
    let src = image(w, h, |x, _| match x {
        0 => [100, 100, 100, 255],
        1 => [110, 110, 110, 255],
        2 => [200, 200, 200, 255],
        3 => [100, 100, 100, 255],
        _ => [50, 50, 50, 128],
    });
    let mut d = src.clone();
    fx("blur.smart", json!({"radius": 1, "threshold": 20})).apply(&mut d, w, h, &space(w, h));
    let (a, b) = (at(&d, w, 0, 0)[0], at(&d, w, 1, 0)[0]);
    assert!((101..=104).contains(&a) && a + b == 210, "{a}, {b}");
    assert_eq!(at(&d, w, 2, 0), [200, 200, 200, 255]);
    assert_eq!(at(&d, w, 3, 0), at(&src, w, 3, 0));
    assert_eq!(at(&d, w, 4, 0), at(&src, w, 4, 0));
}

/// Each channel counts against the threshold on its own: a step in red, green or blue alone that is past
/// it stays as sharp as it was, and a step within it is smoothed.
#[test]
fn smart_blur_keeps_a_step_in_one_channel_alone() {
    let (w, h) = (20, 6);
    for channel in 0..3 {
        let step = |to: u8| {
            image(w, h, |x, _| {
                let mut px = [100, 100, 100, 255];
                if x >= 10 {
                    px[channel] = to;
                }
                px
            })
        };
        let blurred = |src: &[u8]| {
            let mut d = src.to_vec();
            fx("blur.smart", json!({"radius": 3, "threshold": 30})).apply(&mut d, w, h, &space(w, h));
            d
        };
        assert_eq!(blurred(&step(200)), step(200), "channel {channel}");
        let smoothed = blurred(&step(115));
        assert!((101..115).contains(&at(&smoothed, w, 9, 3)[channel]), "channel {channel}: {:?}", at(&smoothed, w, 9, 3));
    }
}

/// Smart Blur at radius 12 keeps a step from gray 100 to gray 200 as sharp as it was, at thresholds
/// 30 and 50 and at each quality.
#[test]
fn smart_blur_at_a_wide_radius_keeps_a_step_sharp() {
    let (w, h) = (60, 40);
    let src = image(w, h, |x, _| grey(if x < 30 { 100 } else { 200 }));
    for (threshold, quality) in [(50, "low"), (50, "medium"), (50, "high"), (30, "low")] {
        let mut d = src.clone();
        fx("blur.smart", json!({"radius": 12, "threshold": threshold, "quality": quality})).apply(&mut d, w, h, &space(w, h));
        assert_eq!(d, src, "threshold {threshold}, {quality}");
    }
}

/// A one-column gray-200 stripe on gray 100 is outside threshold 30: Smart Blur at radius 12 keeps
/// it, and none of it reaches the gray around it.
#[test]
fn smart_blur_at_a_wide_radius_keeps_a_stripe_outside_the_threshold() {
    let (w, h) = (60, 40);
    let src = image(w, h, |x, _| grey(if x == 30 { 200 } else { 100 }));
    let mut d = src.clone();
    fx("blur.smart", json!({"radius": 12, "threshold": 30, "quality": "low"})).apply(&mut d, w, h, &space(w, h));
    assert_eq!(d, src);
}

/// Smart Blur's test image: grays 56 and 64 in a checkerboard for x < 3 and 66 and 74 for x in 3..6
/// (steps of 2 or 18 levels at x = 3, under the threshold), gray 200 from x = 6 on (steps of 126 or
/// 134 levels). Its edges at threshold 25 and radius 1 are the pixels on the raster's border
/// (transparency is beyond it) and column 6, the step's lighter side.
fn smart_blur_steps() -> (usize, usize, Vec<u8>, impl Fn(usize, usize) -> bool) {
    let (w, h) = (12, 8);
    let src = image(w, h, |x, y| match x {
        0..3 => grey(if (x + y) % 2 == 0 { 56 } else { 64 }),
        3..6 => grey(if (x + y) % 2 == 0 { 66 } else { 74 }),
        _ => grey(200),
    });
    (w, h, src, move |x, y| x == 0 || y == 0 || x == w - 1 || y == h - 1 || x == 6)
}

#[test]
fn smart_blur_edge_only_draws_the_edges_white_on_black() {
    let (w, h, src, edge) = smart_blur_steps();
    let mut d = src.clone();
    fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": 1})).apply(&mut d, w, h, &space(w, h));
    let want = image(w, h, |x, y| if edge(x, y) { [255; 4] } else { [0, 0, 0, 255] });
    assert_eq!(d, want);
    // Under one pixel the search still takes the four nearest pixels.
    let mut narrow = src.clone();
    fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": 0.1})).apply(&mut narrow, w, h, &space(w, h));
    assert_eq!(narrow, want);
    // A threshold under the checkerboard's 8 levels makes its lighter squares edges too.
    let mut low = src.clone();
    fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": 1, "threshold": 5})).apply(&mut low, w, h, &space(w, h));
    for y in 1..h - 1 {
        for x in 1..6 {
            let lighter = matches!(at(&src, w, x, y)[0], 64 | 74);
            assert_eq!(at(&low, w, x, y)[0] == 255, lighter, "({x}, {y})");
        }
    }
    // White and black keep each pixel's coverage, and transparency stays.
    let (w, h) = (8, 8);
    let shape = image(w, h, |x, y| if (2..6).contains(&x) && (2..6).contains(&y) { [64, 0, 0, 128] } else { [0; 4] });
    let mut s = shape.clone();
    fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": 1})).apply(&mut s, w, h, &space(w, h));
    let ring = |x: usize, y: usize| (2..6).contains(&x) && (2..6).contains(&y) && !((3..5).contains(&x) && (3..5).contains(&y));
    let inside = |x: usize, y: usize| (3..5).contains(&x) && (3..5).contains(&y);
    let want = image(w, h, |x, y| match (ring(x, y), inside(x, y)) {
        (true, _) => [128; 4],
        (_, true) => [0, 0, 0, 128],
        _ => [0; 4],
    });
    assert_eq!(s, want);
}

#[test]
fn smart_blur_overlay_edge_draws_the_edges_white_over_the_blur() {
    let (w, h, src, edge) = smart_blur_steps();
    let mut normal = src.clone();
    fx("blur.smart", json!({"radius": 1})).apply(&mut normal, w, h, &space(w, h));
    assert_ne!(normal, src, "the checkerboard is blurred");
    let mut d = src.clone();
    fx("blur.smart", json!({"blurMode": "overlayEdge", "radius": 1})).apply(&mut d, w, h, &space(w, h));
    for y in 0..h {
        for x in 0..w {
            let want = if edge(x, y) { [255; 4] } else { at(&normal, w, x, y) };
            assert_eq!(at(&d, w, x, y), want, "({x}, {y})");
        }
    }
    // Parameters past their ranges, at any resolution, still finish.
    for mode in ["edgeOnly", "overlayEdge"] {
        for s in [PixelSpace { px: 1e-9, ..space(w, h) }, PixelSpace { px: 1e9, ..space(w, h) }] {
            let mut e = src.clone();
            fx("blur.smart", json!({"blurMode": mode, "radius": 1e308, "threshold": 1e308, "quality": "high"})).apply(&mut e, w, h, &s);
        }
    }
}

/// The edges #2154 drew at any radius: a pixel is on an edge when one of its four nearest pixels
/// (transparent beyond the raster) differs from it by more than `t` levels in a channel and its
/// channels add up to at least that pixel's.
fn four_neighbor_edges(src: &[u8], w: usize, h: usize, t: u8) -> Vec<bool> {
    let px = |x: isize, y: isize| if x < 0 || y < 0 || x as usize >= w || y as usize >= h { [0; 4] } else { at(src, w, x as usize, y as usize) };
    let sum = |p: [u8; 4]| p.iter().map(|v| u32::from(*v)).sum::<u32>();
    let mut edges = Vec::new();
    for y in 0..h as isize {
        for x in 0..w as isize {
            let c = px(x, y);
            edges.push([(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                let n = px(x + dx, y + dy);
                c.iter().zip(&n).any(|(a, b)| a.abs_diff(*b) > t) && sum(c) >= sum(n)
            }));
        }
    }
    edges
}

#[test]
fn smart_blur_edges_at_radius_one_are_the_four_neighbor_edges() {
    let (w, h) = (48, 40);
    let src = image(w, h, |x, y| {
        let a = if x > 4 && y < 36 { 255 } else { 128 };
        [((x * 5 + y) as u8).min(a), ((y * 6) as u8).min(a), (((x * y) % 97) as u8).min(a), a]
    });
    for t in [5, 10, 25, 60] {
        let edges = four_neighbor_edges(&src, w, h, t);
        assert!(edges.contains(&true) && edges.contains(&false), "threshold {t}");
        let want: Vec<u8> = src.as_chunks::<4>().0.iter().zip(&edges).flat_map(|(p, e)| if *e { [p[3]; 4] } else { [0, 0, 0, p[3]] }).collect();
        for radius in [0.1, 0.5, 1.0] {
            let mut d = src.clone();
            fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": radius, "threshold": t})).apply(&mut d, w, h, &space(w, h));
            assert_eq!(d, want, "threshold {t}, radius {radius}");
        }
    }
}

#[test]
fn smart_blur_radius_widens_the_edge_search() {
    // Gray 60 left of x = 15 and gray 200 from it on: a step of 140 levels.
    let (w, h) = (30, 16);
    let src = image(w, h, |x, _| grey(if x < 15 { 60 } else { 200 }));
    for radius in [1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5] {
        let mut d = src.clone();
        fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": radius})).apply(&mut d, w, h, &space(w, h));
        // The pixels within `radius` of a darker one: the step's first `r` columns on its lighter
        // side, and a band `r` wide along the raster's border (transparency is beyond it). Up to
        // radius 4.5 the search reads no blurred copy: at 4 and 4.5 the medium quality's 7 samples
        // across are 4/3 pixels apart, under the 2 pixels a box blur of radius 1 needs.
        let r = radius as usize;
        let want =
            image(w, h, |x, y| if x < r || y < r || x >= w - r || y >= h - r || (15..15 + r).contains(&x) { [255; 4] } else { [0, 0, 0, 255] });
        assert_eq!(d, want, "radius {radius}");
    }
    // Overlay Edge draws the same edges over the blur.
    let mut normal = src.clone();
    fx("blur.smart", json!({"radius": 3})).apply(&mut normal, w, h, &space(w, h));
    let mut over = src.clone();
    fx("blur.smart", json!({"blurMode": "overlayEdge", "radius": 3})).apply(&mut over, w, h, &space(w, h));
    assert_eq!(at(&over, w, 17, 8), [255; 4]);
    assert_eq!(at(&over, w, 18, 8), at(&normal, w, 18, 8));
    // A wide radius reads a grid of samples, also through a blurred copy, and finds the step from
    // the radius away, on its lighter side only.
    let (w, h) = (260, 100);
    let src = image(w, h, |x, _| grey(if x < 100 { 60 } else { 200 }));
    let mut d = src.clone();
    fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": 40})).apply(&mut d, w, h, &space(w, h));
    for (x, edge) in [(100, true), (130, true), (139, true), (170, false), (99, false), (70, false)] {
        assert_eq!(at(&d, w, x, 50)[0] == 255, edge, "({x}, 50)");
    }
    // A dark band narrower than the gaps between the samples is found through the blurred copy:
    // at x = 120 the samples fall on x = 107, 93 and 80, all light.
    let src = image(w, h, |x, _| grey(if (100..104).contains(&x) { 60 } else { 200 }));
    let mut d = src.clone();
    fx("blur.smart", json!({"blurMode": "edgeOnly", "radius": 40})).apply(&mut d, w, h, &space(w, h));
    for (x, edge) in [(104, true), (120, true), (102, false)] {
        assert_eq!(at(&d, w, x, 50)[0] == 255, edge, "band ({x}, 50)");
    }
}

#[test]
fn unsharp_mask_overshoots_at_edges() {
    let (w, h) = (40, 10);
    let src = image(w, h, |x, _| grey(if x < 20 { 100 } else { 150 }));
    let mut d = src.clone();
    fx("sharpen.unsharpMask", json!({"amount": 100, "radius": 2})).apply(&mut d, w, h, &space(w, h));
    assert!(at(&d, w, 19, 5)[0] < 95, "dark side darker: {:?}", at(&d, w, 19, 5));
    assert!(at(&d, w, 20, 5)[0] > 155, "light side lighter: {:?}", at(&d, w, 20, 5));
    assert_eq!(at(&d, w, 5, 5), grey(100), "flat areas stay");
    assert_eq!(at(&d, w, 35, 5), grey(150));
    // Differences under the threshold are left alone.
    let mut t = src.clone();
    fx("sharpen.unsharpMask", json!({"amount": 100, "radius": 2, "threshold": 60})).apply(&mut t, w, h, &space(w, h));
    assert_eq!(t, src);
    // Coverage stays, and a shape's edge against transparency doesn't darken.
    let shape = image(w, h, |x, _| if x < 20 { [200, 0, 0, 255] } else { [0, 0, 0, 0] });
    let mut s = shape.clone();
    fx("sharpen.unsharpMask", json!({"amount": 300, "radius": 3})).apply(&mut s, w, h, &space(w, h));
    assert_eq!(s, shape);
}

#[test]
fn lengths_are_document_units() {
    // The same art at twice the resolution, sharpened with the same radius in points: the
    // overshoot spans twice the pixels, the same distance.
    let edge = |scale: usize| image(40 * scale, 4, move |x, _| grey(if x < 20 * scale { 100 } else { 150 }));
    let run = |scale: usize| {
        let mut d = edge(scale);
        let s = PixelSpace {
            to_doc: Affine::scale(1.0 / scale as f64),
            px: 1.0 / scale as f64,
            center: Point::ZERO,
            size: craft_geom::Vec2::ZERO,
            painted: None,
            channels: Channels::Rgb,
            line: 1.0,
            extent: 0.0,
        };
        fx("sharpen.unsharpMask", json!({"amount": 100, "radius": 2})).apply(&mut d, 40 * scale, 4, &s);
        (0..40 * scale).filter(|x| at(&d, 40 * scale, *x, 2)[0] < 99).count()
    };
    let (one, two) = (run(1), run(2));
    assert!(one > 1 && (two as f64 / one as f64 - 2.0).abs() < 0.5, "{one} px at 1×, {two} px at 2×");
}

#[test]
fn gaussian_alternating_buffers_match_copy_after_each_pass() {
    let pixels: Vec<Px16> = (0..20u16).map(|i| [i * 103, i * 307, i * 503, i * 1000]).collect();
    for w in [1, 3, 4, 7, 20, 21] {
        for sigma in [0.9, 2.5] {
            let mut expected = pixels.clone();
            let mut tmp = vec![[0u16; 4]; expected.len()];
            for r in gauss_boxes(sigma) {
                box_rows(&expected, &mut tmp, w, r);
                expected.copy_from_slice(&tmp);
            }
            for r in gauss_boxes(sigma) {
                box_cols(&expected, &mut tmp, w, r);
                expected.copy_from_slice(&tmp);
            }
            let mut got = pixels.clone();
            gaussian(&mut got, w, sigma);
            assert_eq!(got, expected, "width {w}, sigma {sigma}");
        }
    }
}

#[test]
fn gaussian_and_plane_blurs_keep_their_mass() {
    let (w, h) = (30, 30);
    let mut d = image(w, h, |x, y| if (10..20).contains(&x) && (10..20).contains(&y) { grey(255) } else { [0, 0, 0, 0] });
    let before: u32 = d.as_chunks::<4>().0.iter().map(|p| p[3] as u32).sum();
    gaussian_rgba(&mut d, w, h, 2.0);
    let after: u32 = d.as_chunks::<4>().0.iter().map(|p| p[3] as u32).sum();
    assert!((before as f64 - after as f64).abs() / (before as f64) < 0.02, "{before} → {after}");
    assert!(at(&d, w, 9, 15)[3] > 0 && at(&d, w, 10, 15)[3] < 255);
    let mut plane: Vec<f32> = (0..w * h).map(|i| if i == 15 * w + 15 { 100.0 } else { 0.0 }).collect();
    blur_plane(&mut plane, w, h, 2.0);
    assert!((plane.iter().sum::<f32>() - 100.0).abs() < 0.5 && plane[15 * w + 13] > 0.0 && plane[13 * w + 15] > 0.0);
}

/// The variance along rows and along columns of what a dot in the middle of a `side` × `side` plane
/// became, and the sum of its values.
fn spread_of(plane: &[f32], side: usize) -> (f64, f64, f64) {
    let (mut across, mut down, mut sum) = (0.0, 0.0, 0.0);
    for (i, v) in plane.iter().enumerate() {
        let (x, y) = ((i % side) as f64 - (side / 2) as f64, (i / side) as f64 - (side / 2) as f64);
        across += x * x * f64::from(*v);
        down += y * y * f64::from(*v);
        sum += f64::from(*v);
    }
    (across / sum, down / sum, sum)
}

/// A dot blurred by less than a box of three pixels spreads by the blur's own width, in planes that
/// end in zeros and in ones whose end values go on, and in the pixels of a raster.
#[test]
fn a_blur_narrower_than_a_pixel_spreads_by_its_width() {
    const SIDE: usize = 9;
    let middle = SIDE * SIDE / 2;
    let mut dot = vec![0.0f32; SIDE * SIDE];
    dot[middle] = 1000.0;
    for sigma in [0.1, 0.35, 0.5, 0.7, 0.8] {
        let mut plane = dot.clone();
        blur_plane(&mut plane, SIDE, SIDE, sigma);
        let mut wide = vec![[0u16; 4]; SIDE * SIDE];
        wide[middle] = [0, 20_000, 40_000, 60_000];
        gaussian(&mut wide, SIDE, sigma);
        let raster: Vec<f32> = wide.iter().map(|p| f32::from(p[3])).collect();
        for (what, values, total) in
            [("plane", plane, 1000.0), ("held plane", drawn::softened(&dot, SIDE, SIDE, sigma), 1000.0), ("raster", raster, 60_000.0)]
        {
            let (across, down, sum) = spread_of(&values, SIDE);
            assert!((across - sigma * sigma).abs() < 1e-3 && (down - sigma * sigma).abs() < 1e-3, "{what}, sigma {sigma}: {across} and {down}");
            assert!((sum / total - 1.0).abs() < 1e-3, "{what}, sigma {sigma}: {sum} of {total}");
        }
    }
}

/// The narrowest blur changes a raster by a level at most, so that a blur sets in without a jump.
#[test]
fn the_narrowest_blur_changes_a_raster_by_a_level_at_most() {
    assert!(matches!(Gauss::of(1.0 / 128.0), Some(Gauss::Near(side)) if side > 0.0), "a blur of 1/128 of a pixel is drawn");
    assert_eq!(Gauss::of(1.0 / 128.0 - 1e-6), None, "a narrower one is not");
    let src = image(12, 6, |x, y| grey(if x < 6 || (x, y) == (9, 3) { 0 } else { 255 }));
    for blur in [gaussian_rgba, gaussian_rgba_linear] {
        let (mut narrower, mut least) = (src.clone(), src.clone());
        blur(&mut narrower, 12, 6, Gauss::NARROWEST - 1e-6);
        blur(&mut least, 12, 6, Gauss::NARROWEST);
        assert_eq!(narrower, src);
        assert_eq!(least.len(), src.len());
        assert!(least.iter().zip(&src).all(|(a, b)| a.abs_diff(*b) <= 1), "{least:?}");
    }
}

/// The narrow pass and the box passes meet: the blur does not jump where one takes over.
#[test]
fn a_blur_does_not_jump_where_the_box_passes_begin() {
    let step: Vec<f32> = (0..81).map(|i| if i % 9 < 4 { 0.0 } else { 255.0 }).collect();
    let limit = (2.0f64 / 3.0).sqrt();
    let (below, above) = (limit - 1e-4, limit + 1e-4);
    assert!(matches!((Gauss::of(below), Gauss::of(above)), (Some(Gauss::Near(_)), Some(Gauss::Boxes(_)))));
    let blurred = |sigma: f64| {
        let mut plane = step.clone();
        blur_plane(&mut plane, 9, 9, sigma);
        plane
    };
    for (a, b) in blurred(below).iter().zip(&blurred(above)) {
        assert!((a - b).abs() < 0.5, "{a} and {b}");
    }
}

/// Flat art keeps its value under a narrow blur whose end values go on, and fades at the edges of a
/// raster, past which there is nothing. Rows of one pixel, and values past the last whole row, are
/// blurred without reading outside the raster.
#[test]
fn a_narrow_blur_handles_the_edges_of_its_raster() {
    let flat = vec![77.0f32; 12];
    assert_eq!(drawn::softened(&flat, 4, 3, 0.5), flat);
    let mut faded = flat.clone();
    blur_plane(&mut faded, 4, 3, 0.5);
    assert_eq!(faded[5], 77.0, "the inside keeps its value");
    assert!(faded[0] < faded[1] && faded[1] < faded[5], "the corner loses more than the side: {faded:?}");
    let mut column = vec![[60_000u16; 4]; 3];
    gaussian(&mut column, 1, 0.5);
    assert!(column[0] == column[2] && column[0] < column[1] && column[1] < [60_000; 4], "{column:?}");
    let (mut whole, mut partial) = (vec![[60_000u16; 4]; 8], vec![[60_000u16; 4]; 10]);
    gaussian(&mut whole, 4, 0.5);
    gaussian(&mut partial, 4, 0.5);
    assert_eq!((&partial[..8], &partial[8..]), (&whole[..], &[[0u16; 4]; 2][..]));
}

/// Smart Blur's passes in Normal mode, and the blurred copy that a wide radius's edges are read from,
/// read content past the radius, and none past the effect's reach.
#[test]
fn smart_blur_reads_past_its_radius_and_no_farther_than_its_reach() {
    let (w, h) = (60, 24);
    for (radius, params, past) in [
        (3, json!({"radius": 3, "threshold": 100, "quality": "high"}), 130),
        (8, json!({"radius": 8, "threshold": 5, "quality": "low", "blurMode": "edgeOnly"}), 40),
    ] {
        let effect = fx("blur.smart", params.clone());
        let reach = effect.reach(1.0).unwrap().ceil() as usize;
        // The gray of the pixel at column 20 when the art is `past` from column `from` on.
        let middle = |from: usize| {
            let mut d = image(w, h, |x, _| grey(if x < from { 100 } else { past }));
            effect.apply(&mut d, w, h, &space(w, h));
            at(&d, w, 20, 12)[0]
        };
        let flat = middle(w);
        assert!(middle(20 + radius + 1) > flat, "{params}: art {} pixels away counts", radius + 1);
        assert_eq!(middle(20 + reach + 1), flat, "{params}: art past {reach} pixels does not");
    }
}

/// In pixels wider than its steps, an effect that reads the pixels around each one, once or several
/// times over, reads a pixel for each step, and no farther than it says.
#[test]
fn effects_with_narrow_steps_read_a_pixel_for_each() {
    let (side, px) = (41, 12.0);
    let coarse = PixelSpace { to_doc: Affine::scale(px), px, ..space(side, side) };
    let grid = crate::PixelGrid { px, line: 1.0 };
    let bounds = Rect::new(0.0, 0.0, side as f64 * px, side as f64 * px);
    for (id, params, steps) in [
        ("texture.craquelure", json!({"crackSpacing": 5}), 3.0),
        ("artistic.roughPastels", json!({}), 2.0),
        ("artistic.underpainting", json!({}), 2.0),
        ("artistic.coloredPencil", json!({}), 2.0),
        // The bands along edges and the neighbors that sharpen them, the same again for the colors taken
        // where there is no art, and those that faint art takes.
        ("artistic.coloredPencil", json!({"pencilWidth": 1, "strokePressure": 15}), 5.0),
        // The folds, the slope of the tones, the softened tones, and the colors that faint art takes.
        ("artistic.plasticWrap", json!({"highlightStrength": 20, "smoothness": 1}), 4.0),
        // The slope of the surface.
        ("texture.mosaicTiles", json!({}), 1.0),
        // The nearest pixels, whatever the radius, and the passes of a wide one.
        ("blur.smart", json!({"radius": 0.1, "blurMode": "edgeOnly"}), 1.0),
        ("blur.smart", json!({"radius": 18}), 2.0),
        // The surroundings of a pixel, and the softened ink made from them.
        ("sketch.stamp", json!({}), 2.0),
        // The ends of a stroke, the pixels that join a thin mark, and those that tell where an outline
        // runs. (With an intensity it reads the whole object.)
        ("artistic.smudgeStick", json!({"intensity": 0}), 3.0),
        // The neighbors that sharpen the dabs, and those that tell where an outline runs.
        ("artistic.paintDaubs", json!({}), 2.0),
        // The softened tones, the colors taken where there is no art, and those that faint art takes.
        ("artistic.neonGlow", json!({"glowSize": 0}), 3.0),
        ("artistic.posterEdges", json!({}), 3.0),
        // The softened colors around the pixel that holds a crystal's point.
        ("pixelate.crystallize", json!({"cellSize": 6}), 1.0),
    ] {
        let effect = fx(id, params);
        let reads = RasterFx::Pixel(effect.clone()).reads_on(bounds, grid);
        assert!(reads >= steps * px - 1e-9, "{id} reads {reads} pt around a pixel {px} pt wide");
        let far = (reads / px + 1e-9).floor() as usize;
        let middle = side / 2;
        assert!(far < middle, "{id} reads {far} pixels");
        let near = |v: usize| v.abs_diff(middle) <= far;
        let art = |x: usize, y: usize| grey(if (x / 2 + y / 3) % 2 == 0 { 40 } else { 210 });
        let (mut one, mut other) = (image(side, side, art), image(side, side, |x, y| if near(x) && near(y) { art(x, y) } else { grey(120) }));
        effect.apply(&mut one, side, side, &coarse);
        effect.apply(&mut other, side, side, &coarse);
        let (a, b) = (at(&one, side, middle, middle), at(&other, side, middle, middle));
        let apart = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(apart <= 1, "{id}: {a:?} with the art around it, {b:?} without");
    }
}

/// A single step narrower than a pixel reads one pixel; the pixels of a fine raster add nothing.
#[test]
fn a_narrow_step_reads_one_pixel_and_a_wide_one_its_reach() {
    let on = |id: &str, params: serde_json::Value, grid: crate::PixelGrid| RasterFx::Pixel(fx(id, params)).narrow_step_extra(grid);
    let extra = |id: &str, params: serde_json::Value, px: f64| on(id, params, crate::PixelGrid { px, line: 1.0 });
    assert_eq!(extra("sharpen.unsharpMask", json!({"radius": 1}), 12.0), 9.0);
    // De-Interlace reads as far as the lines of the document's raster grid are apart.
    let lines = |line: f64| on("video.deinterlace", json!({}), crate::PixelGrid { px: 12.0, line });
    assert_eq!((lines(1.0), lines(6.0)), (10.0, 0.0));
    // Mezzotint decides each pixel by itself.
    assert_eq!(extra("pixelate.mezzotint", json!({}), 12.0), 0.0);
    for id in [
        "texture.craquelure",
        "texture.mosaicTiles",
        "artistic.roughPastels",
        "artistic.underpainting",
        "artistic.coloredPencil",
        "artistic.neonGlow",
        "artistic.plasticWrap",
        "artistic.posterEdges",
        "artistic.paintDaubs",
        "sketch.stamp",
        "pixelate.crystallize",
        "pixelate.pointillize",
        "texture.stainedGlass",
    ] {
        assert_eq!(extra(id, json!({}), 1.0), 0.0, "{id}");
        let effect = fx(id, json!({}));
        assert!(effect.steps().iter().sum::<f64>() <= effect.reach(1.0).unwrap() + 1e-9, "{id}");
    }
    // The dots, crystals and panes read colors blurred over half a point some way off.
    assert_eq!(extra("pixelate.pointillize", json!({"cellSize": 10}), 4.0), 2.5);
    assert_eq!(extra("pixelate.crystallize", json!({"cellSize": 4}), 5.0), 3.5);
    assert_eq!(extra("texture.stainedGlass", json!({"cellSize": 4}), 5.0), 3.5);
}

/// A blur too narrow to show, or of no finite width, leaves the values as they are.
#[test]
fn a_blur_of_no_width_changes_nothing() {
    let plane: Vec<f32> = (0..9).map(|i| (i * i) as f32).collect();
    let pixels: Vec<Px16> = (0..9u16).map(|i| [i, 2 * i, 3 * i, 4 * i]).collect();
    for sigma in [f64::NAN, f64::INFINITY, -1.0, 0.0, 0.005] {
        let (mut a, mut b) = (plane.clone(), pixels.clone());
        blur_plane(&mut a, 3, 3, sigma);
        gaussian(&mut b, 3, sigma);
        assert_eq!((a, b, drawn::softened(&plane, 3, 3, sigma)), (plane.clone(), pixels.clone(), plane.clone()), "sigma {sigma}");
    }
}

/// Unsharp Mask with a radius under a pixel sharpens an edge.
#[test]
fn unsharp_mask_sharpens_at_a_radius_under_a_pixel() {
    let (w, h) = (20, 5);
    let mut d = image(w, h, |x, _| grey(if x < 10 { 100 } else { 150 }));
    fx("sharpen.unsharpMask", json!({"amount": 200, "radius": 0.5})).apply(&mut d, w, h, &space(w, h));
    assert!(at(&d, w, 9, 2)[0] < 100 && at(&d, w, 10, 2)[0] > 150, "{:?} beside {:?}", at(&d, w, 9, 2), at(&d, w, 10, 2));
    assert_eq!((at(&d, w, 5, 2), at(&d, w, 14, 2)), (grey(100), grey(150)));
}

/// Blurred in linear light, black beside white meets at about 188/255 (half the light, encoded),
/// where the plain blur meets at about 128; flat areas and alpha stay as they are (#5877).
#[test]
fn linear_light_blur_mixes_light_not_values() {
    // Large enough that the transparency past the edges doesn't reach the middle.
    let (w, h) = (120, 60);
    let src = image(w, h, |x, _| if x < 60 { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
    let (mut plain, mut linear) = (src.clone(), src.clone());
    gaussian_rgba(&mut plain, w, h, 3.0);
    gaussian_rgba_linear(&mut linear, w, h, 3.0);
    let mid = |d: &[u8]| (f32::from(at(d, w, 59, 30)[0]) + f32::from(at(d, w, 60, 30)[0])) / 2.0;
    assert!((mid(&plain) - 128.0).abs() < 6.0, "{}", mid(&plain));
    assert!((mid(&linear) - 188.0).abs() < 6.0, "{}", mid(&linear));
    assert_eq!((at(&linear, w, 30, 30), at(&linear, w, 90, 30)), ([0, 0, 0, 255], [255, 255, 255, 255]));
    // Premultiplied input: a half-transparent white square blurs to white at any alpha.
    let mut soft = image(30, 30, |x, y| if (10..20).contains(&x) && (10..20).contains(&y) { [128, 128, 128, 128] } else { [0, 0, 0, 0] });
    gaussian_rgba_linear(&mut soft, 30, 30, 2.0);
    for p in soft.as_chunks::<4>().0 {
        assert!(p[0] <= p[3] && p[3] <= 128 && (p[3] < 8 || p[0] + 2 >= p[3]), "{p:?}");
    }
}

#[test]
fn pixelate_params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("pixelate.colorHalftone", json!({})), PixelFx::ColorHalftone { max_radius: 8.0, angles: [108.0, 162.0, 90.0, 45.0] });
    assert_eq!(
        fx("pixelate.colorHalftone", json!({"maxRadius": 1e9, "channel1": -1e9, "channel2": 30, "channel4": "x"})),
        PixelFx::ColorHalftone { max_radius: 127.0, angles: [-360.0, 30.0, 90.0, 45.0] }
    );
    assert_eq!(fx("pixelate.colorHalftone", json!({"maxRadius": 0})), PixelFx::ColorHalftone { max_radius: 4.0, angles: [108.0, 162.0, 90.0, 45.0] });
    assert_eq!(fx("pixelate.crystallize", json!({})), PixelFx::Crystallize { cell: 10.0 });
    assert_eq!(fx("pixelate.crystallize", json!({"cellSize": -4})), PixelFx::Crystallize { cell: 3.0 });
    assert_eq!(fx("pixelate.pointillize", json!({})), PixelFx::Pointillize { cell: 5.0 });
    assert_eq!(fx("pixelate.pointillize", json!({"cellSize": 1e300})), PixelFx::Pointillize { cell: 300.0 });
    let mezzotint = |kind| PixelFx::Mezzotint { kind, basis: Affine::IDENTITY };
    assert_eq!(fx("pixelate.mezzotint", json!({})), mezzotint(Mezzotint::FINE_DOTS));
    assert_eq!(fx("pixelate.mezzotint", json!({"type": "LONGSTROKES"})), mezzotint(Mezzotint::Lines { length: 24, width: 2 }));
    for junk in [json!({"type": 7}), json!({"type": "nonsense"})] {
        assert_eq!(fx("pixelate.mezzotint", junk), mezzotint(Mezzotint::FINE_DOTS));
    }
    // Every Type is a pattern of its own, documented in the catalogue.
    let doc = crate::effect_info("pixelate.mezzotint").unwrap().params;
    let kinds: Vec<Mezzotint> = MEZZOTINT_TYPES.iter().map(|(_, v)| Mezzotint::parse(v)).collect();
    for (i, (_, v)) in MEZZOTINT_TYPES.iter().enumerate() {
        assert!(doc.contains(&format!("\"{v}\"")), "{v}");
        assert!(kinds.iter().skip(i + 1).all(|k| *k != kinds[i]), "{v}");
    }
    // Crystals, dots, screens and grain stay on the object.
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    assert_eq!(fx("pixelate.crystallize", json!({"cellSize": 20})).outset(b), 0.0);
    assert_eq!(fx("pixelate.pointillize", json!({"cellSize": 20})).outset(b), 0.0);
    assert_eq!(fx("pixelate.colorHalftone", json!({})).outset(b), 0.0);
    assert_eq!(fx("pixelate.mezzotint", json!({})).reach(1.0), Some(0.0));
}

/// Fraction of `d`'s pixels for which `f` holds.
fn share(d: &[u8], f: impl Fn(&[u8; 4]) -> bool) -> f64 {
    let px = d.as_chunks::<4>().0;
    px.iter().filter(|p| f(p)).count() as f64 / px.len() as f64
}

#[test]
fn color_halftone_screens_midtones_into_dots_and_keeps_white_and_black() {
    let (w, h) = (64, 64);
    let halftone = fx("pixelate.colorHalftone", json!({}));
    for v in [0, 255] {
        let mut d = image(w, h, |_, _| grey(v));
        halftone.apply(&mut d, w, h, &space(w, h));
        assert_eq!(d, image(w, h, |_, _| grey(v)), "{v} stays");
    }
    // Mid grey: each channel's dots cover about half its screen, so the tone stays.
    let mut d = image(w, h, |_, _| grey(128));
    halftone.apply(&mut d, w, h, &space(w, h));
    let px = d.as_chunks::<4>().0;
    for c in 0..3 {
        let mean = px.iter().map(|p| f64::from(p[c])).sum::<f64>() / px.len() as f64;
        assert!((mean - 128.0).abs() < 16.0, "channel {c}: {mean}");
    }
    assert!(share(&d, |p| p[0] == 255) > 0.25 && share(&d, |p| p[0] == 0) > 0.25, "dots, not grey");
    assert!(share(&d, |p| p[0] != p[1]) > 0.1, "the channels' screens lie at different angles");
    assert!(px.iter().all(|p| p[3] == 255), "coverage stays");
    // Transparency stays transparent.
    let mut half = image(w, h, |x, _| if x < 32 { grey(160) } else { [0; 4] });
    halftone.apply(&mut half, w, h, &space(w, h));
    assert!((0..h).all(|y| (32..w).all(|x| at(&half, w, x, y) == [0; 4])));
    // Brighter areas have fewer dark pixels.
    let mut ramp = image(w, h, |x, _| grey((x * 4) as u8));
    halftone.apply(&mut ramp, w, h, &space(w, h));
    let lit = |x0: usize| (0..h).flat_map(|y| (x0..x0 + 16).map(move |x| (x, y))).filter(|(x, y)| at(&ramp, w, *x, *y)[0] > 127).count();
    assert!(lit(8) < lit(40), "{} < {}", lit(8), lit(40));
}

#[test]
fn color_halftone_draws_dark_dots_on_light_rgb() {
    let (w, h) = (64, 64);
    let halftone = fx("pixelate.colorHalftone", json!({"maxRadius": 8, "channel1": 0, "channel2": 0, "channel3": 0}));
    let mut d = image(w, h, |_, _| grey(192));
    halftone.apply(&mut d, w, h, &space(w, h));
    assert_eq!(at(&d, w, 37, 37), grey(0));
    assert_eq!(at(&d, w, 32, 32), grey(255));
}

#[test]
fn color_halftone_full_coverage_only_overlaps_the_edge_of_an_empty_neighbor() {
    let (w, h) = (96, 64);
    let source = image(w, h, |x, _| grey(if x < w / 2 { 0 } else { 255 }));
    let mut screened = source.clone();
    fx("pixelate.colorHalftone", json!({"maxRadius": 8, "channel1": 0, "channel2": 0, "channel3": 0})).apply(&mut screened, w, h, &space(w, h));
    let half_cell = (8.0 * std::f64::consts::SQRT_2 / 2.0) as usize;
    let (edge, y) = (w / 2, h / 2 + half_cell);
    assert_eq!(at(&screened, w, edge - half_cell, y), grey(0), "the full cell keeps its center");
    assert_eq!(at(&screened, w, edge, y), grey(0), "the round dot crosses the straight cell edge");
    let fringe = at(&screened, w, edge + 2, y)[0];
    assert!(fringe > 0 && fringe < 255, "the last overlapping column is antialiased: {fringe}");
    // With an 8 px radius and the grid aligned to this edge, the circle and its antialiasing
    // can reach only the first three columns of white. Check every row, including cell corners.
    for y in 0..h {
        for x in edge + 3..w {
            assert_eq!(at(&screened, w, x, y), grey(255), "unexpected ink at ({x}, {y})");
        }
    }
}

#[test]
fn color_halftone_sizes_its_dots_in_pixels_of_the_raster_effects_resolution() {
    // Max Radius counts the document's raster grid pixels (#3260): 16 px at 144 ppi (lines half a
    // point apart) are the 8 px of 72 ppi, and draw the same dots.
    let (w, h) = (64, 64);
    let src = image(w, h, |x, y| [(x * 4) as u8, (y * 4) as u8, 128, 255]);
    let run = |radius: f64, line: f64| {
        let mut d = src.clone();
        fx("pixelate.colorHalftone", json!({"maxRadius": radius})).apply(&mut d, w, h, &PixelSpace { line, ..space(w, h) });
        d
    };
    assert_eq!(run(16.0, 0.5), run(8.0, 1.0));
    assert_ne!(run(8.0, 0.5), run(8.0, 1.0), "the same radius at a finer resolution draws finer dots");
    // It looks as far around a pixel as its cells reach, in document units.
    let halftone = fx("pixelate.colorHalftone", json!({"maxRadius": 8}));
    assert_eq!(halftone.reach(0.5), Some(3.0 * std::f64::consts::SQRT_2 * 4.0));
    assert_eq!(halftone.reach(f64::NAN), Some(0.0), "no grid, no dots");
}

#[test]
fn color_halftone_screens_inks_in_cmyk_documents() {
    let (w, h) = (64, 64);
    let halftone = fx("pixelate.colorHalftone", json!({}));
    let cmyk = PixelSpace { channels: Channels::Cmyk, ..space(w, h) };
    // A neutral grey prints with all four inks: dots of each on white paper, black where they
    // all overlap.
    let mut d = image(w, h, |_, _| grey(128));
    halftone.apply(&mut d, w, h, &cmyk);
    assert!(share(&d, |p| *p == grey(255)) > 0.02 && share(&d, |p| *p == grey(0)) > 0.02);
    for (ink, colour) in [("cyan", [0, 255, 255, 255]), ("magenta", [255, 0, 255, 255]), ("yellow", [255, 255, 0, 255])] {
        assert!(share(&d, |p| *p == colour) > 0.0, "{ink} dots alone");
    }
    // White paper stays bare; pure cyan ink fills its cells.
    let mut white = image(w, h, |_, _| grey(255));
    halftone.apply(&mut white, w, h, &cmyk);
    assert_eq!(white, image(w, h, |_, _| grey(255)));
    let mut cyan = image(w, h, |_, _| [0, 255, 255, 255]);
    halftone.apply(&mut cyan, w, h, &cmyk);
    assert_eq!(cyan, image(w, h, |_, _| [0, 255, 255, 255]));
    // Ink planes: the complemented K plane screens one grey channel at the black angle (45°,
    // the same in every quarter turn).
    let mut k = image(w, h, |_, _| grey(128));
    halftone.apply(&mut k, w, h, &PixelSpace { channels: Channels::KPlane, ..space(w, h) });
    assert_eq!(k.as_chunks::<4>().0.len(), w * h);
    assert!(k.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2]), "one grey channel");
    assert!(share(&k, |p| p[0] == 255) > 0.25 && share(&k, |p| p[0] == 0) > 0.25);
    let mut turned = image(w, h, |_, _| grey(128));
    fx("pixelate.colorHalftone", json!({"channel4": 135})).apply(&mut turned, w, h, &PixelSpace { channels: Channels::KPlane, ..space(w, h) });
    let mut other = image(w, h, |_, _| grey(128));
    fx("pixelate.colorHalftone", json!({"channel4": 30})).apply(&mut other, w, h, &PixelSpace { channels: Channels::KPlane, ..space(w, h) });
    assert_eq!(turned, k, "channel 4 sets the K plane's angle");
    assert_ne!(other, k);
}

#[test]
fn crystallize_redraws_in_solid_polygons() {
    let (w, h) = (48, 48);
    let crystals = fx("pixelate.crystallize", json!({"cellSize": 6}));
    // One colour stays that colour, to the object's edges.
    let one = image(w, h, |_, _| [200, 100, 50, 255]);
    let mut d = one.clone();
    crystals.apply(&mut d, w, h, &space(w, h));
    assert_eq!(d, one);
    // Two halves: every pixel takes one of the colours or, where two crystals meet, a blend of
    // them, and the border between them zigzags.
    let (red, blue) = ([200, 0, 0, 255], [0, 0, 200, 255]);
    let src = image(w, h, |x, _| if x < 24 { red } else { blue });
    let mut d = src.clone();
    crystals.apply(&mut d, w, h, &space(w, h));
    let pixels = d.as_chunks::<4>().0;
    assert!(!pixels.is_empty());
    assert!(pixels.iter().all(|p| p[1] == 0 && (u16::from(p[0]) + u16::from(p[2])).abs_diff(200) <= 1));
    let crossed = (9..39).flat_map(|y| (9..39).map(move |x| (x, y))).filter(|(x, y)| at(&d, w, *x, *y) != at(&src, w, *x, *y)).count();
    assert!(crossed > 10, "{crossed}");
    let border: std::collections::BTreeSet<usize> = (9..39).map(|y| (9..39).find(|x| at(&d, w, *x, y)[2] > 100).unwrap()).collect();
    assert!(border.len() > 2, "{border:?}");
}

#[test]
fn mezzotint_turns_channels_fully_on_or_off() {
    let (w, h) = (64, 64);
    let grey_square = image(w, h, |x, y| if (8..56).contains(&x) && (8..56).contains(&y) { grey(128) } else { [0; 4] });
    let mut seen = Vec::new();
    for (_, kind) in MEZZOTINT_TYPES {
        let f = fx("pixelate.mezzotint", json!({ "type": kind }));
        // Black gets a scatter of white dots, and white one of black dots.
        for v in [0, 255] {
            let mut d = image(w, h, |_, _| grey(v));
            f.apply(&mut d, w, h, &space(w, h));
            let turned = share(&d, |p| p[0] != v);
            assert!((0.02..0.3).contains(&turned), "{kind}: {turned} of {v} turned");
        }
        let mut d = grey_square.clone();
        f.apply(&mut d, w, h, &space(w, h));
        let px = d.as_chunks::<4>().0;
        assert!(px.iter().all(|p| p[..3].iter().all(|c| *c == 0 || *c == p[3])), "{kind}: pure colours");
        let on = px.iter().filter(|p| p[3] > 0 && p[0] > 0).count() as f64 / (48.0 * 48.0);
        assert!((0.25..0.75).contains(&on), "{kind}: {on}");
        assert_eq!(share(&d, |p| p[0] == p[1] && p[1] == p[2]), 1.0, "{kind}: grey turns black and white only");
        let alphas = |d: &[u8]| d.iter().skip(3).step_by(4).copied().collect::<Vec<u8>>();
        assert!(alphas(&d) == alphas(&grey_square), "{kind}: coverage stays");
        assert!(!seen.contains(&d), "{kind}: a pattern of its own");
        seen.push(d);
    }
}

#[test]
fn pointillize_paints_dots_on_a_white_canvas() {
    let (w, h) = (80, 80);
    let red = [200, 0, 0, 255];
    let src = image(w, h, |x, y| if (20..60).contains(&x) && (20..60).contains(&y) { red } else { [0; 4] });
    let mut d = src.clone();
    fx("pixelate.pointillize", json!({"cellSize": 8})).apply(&mut d, w, h, &space(w, h));
    let inside: Vec<[u8; 4]> = (20..60).flat_map(|y| (20..60).map(move |x| (x, y))).map(|(x, y)| at(&d, w, x, y)).collect();
    let canvas = inside.iter().filter(|p| **p == grey(255)).count();
    assert!(canvas > inside.len() / 100 && canvas < inside.len() / 4, "dots lie close together: {canvas} canvas of {}", inside.len());
    // Dots stray from the object's colour, some towards orange, some towards purple, but stay near it.
    let dots: Vec<[u8; 4]> = inside.iter().copied().filter(|p| p[1].min(p[2]) == 0).collect();
    assert!(dots.iter().any(|p| p[1] > 20) && dots.iter().any(|p| p[2] > 20) && dots.iter().any(|p| p[0].abs_diff(200) > 10));
    assert!(dots.iter().all(|p| (136..=255).contains(&p[0])), "near the object's red");
    // Dots stop at the object's outline.
    let alphas = |d: &[u8]| d.iter().skip(3).step_by(4).copied().collect::<Vec<u8>>();
    assert!(alphas(&d) == alphas(&src));
    assert_eq!(share(&d, |p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), 1.0);
}

/// The patterns lie in document space around the object's centre: the same at twice the
/// resolution, and moving with the object.
#[test]
fn pixelate_patterns_follow_the_object_at_any_resolution() {
    let (w, h) = (40, 40);
    let art = |x: f64, y: f64| -> [u8; 4] {
        if (8.0..32.0).contains(&x) && (8.0..32.0).contains(&y) { [(x * 6.0) as u8, (y * 6.0) as u8, 120, 255] } else { [0; 4] }
    };
    for (id, p) in [
        ("pixelate.colorHalftone", json!({"maxRadius": 4})),
        ("pixelate.crystallize", json!({"cellSize": 4})),
        ("pixelate.mezzotint", json!({"type": "coarseDots"})),
        ("pixelate.pointillize", json!({"cellSize": 4})),
    ] {
        let f = fx(id, p);
        let mut one = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut one, w, h, &space(w, h));
        // Twice the pixels for the same art, averaged back down.
        let mut two = image(2 * w, 2 * h, |x, y| art((x as f64 + 0.5) / 2.0, (y as f64 + 0.5) / 2.0));
        let fine = PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) };
        f.apply(&mut two, 2 * w, 2 * h, &fine);
        let down = image(w, h, |x, y| {
            let q = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| at(&two, 2 * w, 2 * x + dx, 2 * y + dy));
            std::array::from_fn(|c| (q.iter().map(|p| u32::from(p[c])).sum::<u32>() / 4) as u8)
        });
        let diff = one.iter().zip(&down).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / one.len() as f64;
        assert!(diff < 24.0, "{id}: {diff}");
        // The object and its raster 7 × 3 points further: the same pixels.
        let moved = PixelSpace { to_doc: Affine::translate((7.0, 3.0)), center: Point::new(27.0, 23.0), ..space(w, h) };
        let mut shifted = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut shifted, w, h, &moved);
        assert_eq!(shifted, one, "{id}");
    }
}

/// Video › De-Interlace: lines 1, 3, 5… (or 2, 4, 6…) are made again from the others, by copying
/// the line above or by averaging the lines above and below; the lines are the document's raster
/// rows, whatever the raster's own resolution.
#[test]
fn deinterlace_remakes_one_field_from_the_other() {
    let (w, h) = (2, 6);
    // Line n (from 1) is grey 40 n.
    let src = image(w, h, |_, y| grey(40 * (y as u8 + 1)));
    let run = |p: serde_json::Value, s: &PixelSpace| {
        let mut d = src.clone();
        fx("video.deinterlace", p).apply(&mut d, w, h, s);
        (0..h).map(|y| at(&d, w, 1, y)[0]).collect::<Vec<_>>()
    };
    let s = space(w, h);
    // Odd lines (1, 3, 5) copy the line above; line 1 has none, so it takes line 2.
    assert_eq!(run(json!({}), &s), [80, 80, 80, 160, 160, 240]);
    assert_eq!(run(json!({"eliminate": "even"}), &s), [40, 40, 120, 120, 200, 200]);
    // Interpolated: the average of the lines around (one side at the edges).
    assert_eq!(run(json!({"eliminate": "even", "create": "interpolation"}), &s), [40, 80, 120, 160, 200, 200]);
    // Lines two pixels tall: lines 1 and 3 (pixels 0–1 and 4–5) copy their neighbour, row by row.
    let coarse = PixelSpace { line: 2.0, ..space(w, h) };
    assert_eq!(run(json!({}), &coarse), [120, 160, 120, 160, 120, 160]);
    // A damaged space changes nothing.
    assert_eq!(run(json!({}), &PixelSpace { line: f64::NAN, ..space(w, h) }), [40, 80, 120, 160, 200, 240]);
    // A pixel depends on the lines beside its own, as tall as the document's raster resolution says.
    for line in [72.0 / 300.0, 1.0, 72.0] {
        assert_eq!(fx("video.deinterlace", json!({})).reach(line), Some(2.0 * line));
    }
}

#[test]
fn texture_params_take_defaults_and_stay_in_range() {
    let basis = Affine::IDENTITY;
    assert_eq!(fx("texture.craquelure", json!({})), PixelFx::Craquelure { spacing: 15.0, depth: 6.0, brightness: 9.0, basis });
    assert_eq!(
        fx("texture.craquelure", json!({"crackSpacing": 1e9, "crackDepth": -1, "crackBrightness": "x"})),
        PixelFx::Craquelure { spacing: 100.0, depth: 0.0, brightness: 9.0, basis }
    );
    assert_eq!(fx("texture.grain", json!({})), PixelFx::Grain { intensity: 40.0, contrast: 50.0, kind: Grain::Regular, basis: Affine::IDENTITY });
    assert_eq!(
        fx("texture.grain", json!({"intensity": 1e300, "contrast": -5, "grainType": "SPECKLE"})),
        PixelFx::Grain { intensity: 100.0, contrast: 0.0, kind: Grain::Speckle, basis: Affine::IDENTITY }
    );
    assert_eq!(fx("texture.mosaicTiles", json!({})), PixelFx::MosaicTiles { tile: 12.0, grout: 3.0, lighten: 9.0, basis });
    assert_eq!(
        fx("texture.mosaicTiles", json!({"tileSize": 0, "groutWidth": 99, "lightenGrout": 11})),
        PixelFx::MosaicTiles { tile: 2.0, grout: 15.0, lighten: 10.0, basis }
    );
    assert_eq!(fx("texture.patchwork", json!({})), PixelFx::Patchwork { square: 4.0, relief: 8.0, basis });
    assert_eq!(fx("texture.patchwork", json!({"squareSize": -1, "relief": 26})), PixelFx::Patchwork { square: 0.0, relief: 25.0, basis });
    assert_eq!(fx("texture.patchwork", json!({"squareSize": 11})), PixelFx::Patchwork { square: 10.0, relief: 8.0, basis });
    assert_eq!(fx("texture.stainedGlass", json!({})), PixelFx::StainedGlass { cell: 10.0, border: 4.0, light: 3.0, basis });
    assert_eq!(
        fx("texture.stainedGlass", json!({"cellSize": 1, "borderThickness": 21, "lightIntensity": "1e999"})),
        PixelFx::StainedGlass { cell: 2.0, border: 20.0, light: 3.0, basis }
    );
    let canvas =
        PixelFx::Texturizer { texture: Texture::Canvas, scaling: 1.0, relief: 4.0, light: Light::Top, invert: false, basis: Affine::IDENTITY };
    assert_eq!(fx("texture.texturizer", json!({})), canvas);
    assert_eq!(
        fx("texture.texturizer", json!({"texture": "Brick", "scaling": 10, "relief": 60, "lightDirection": "bottomRight", "invert": true})),
        PixelFx::Texturizer { texture: Texture::Brick, scaling: 0.5, relief: 50.0, light: Light::BottomRight, invert: true, basis: Affine::IDENTITY }
    );
    assert_eq!(
        fx("texture.texturizer", json!({"texture": 3, "lightDirection": "up", "scaling": 1e9})),
        PixelFx::Texturizer { texture: Texture::Canvas, scaling: 2.0, relief: 4.0, light: Light::Top, invert: false, basis: Affine::IDENTITY }
    );
    assert_eq!(fx("texture.grain", json!({"grainType": ["x"]})), fx("texture.grain", json!({})));
    // Every menu value is documented in the catalogue and parses to a choice of its own.
    for (id, key, table) in [
        ("texture.grain", "grainType", GRAIN_TYPES.as_slice()),
        ("texture.texturizer", "texture", TEXTURES.as_slice()),
        ("texture.texturizer", "lightDirection", LIGHT_DIRECTIONS.as_slice()),
        ("artistic.roughPastels", "texture", TEXTURES.as_slice()),
        ("artistic.roughPastels", "lightDirection", LIGHT_DIRECTIONS.as_slice()),
        ("sketch.conteCrayon", "texture", TEXTURES.as_slice()),
        ("sketch.conteCrayon", "lightDirection", LIGHT_DIRECTIONS.as_slice()),
    ] {
        let doc = crate::effect_info(id).unwrap().params;
        let parsed: Vec<PixelFx> = table.iter().map(|(_, v)| fx(id, json!({ key: v }))).collect();
        for (i, (_, v)) in table.iter().enumerate() {
            assert!(doc.contains(&format!("\"{v}\"")), "{id} {v}");
            assert!(parsed.iter().skip(i + 1).all(|p| *p != parsed[i]), "{id} {v}");
        }
    }
    // The panes, surfaces and squares stay on the object.
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    for id in ["texture.craquelure", "texture.grain", "texture.mosaicTiles", "texture.patchwork", "texture.stainedGlass", "texture.texturizer"] {
        assert_eq!(fx(id, json!({})).outset(b), 0.0, "{id}");
    }
    assert_eq!(fx("texture.grain", json!({})).reach(1.0), Some(0.0));
}

/// The pixels of `d` (`w` wide) in the square `lo..hi` on both axes.
fn square(d: &[u8], w: usize, lo: usize, hi: usize) -> Vec<[u8; 4]> {
    (lo..hi).flat_map(|y| (lo..hi).map(move |x| (x, y))).map(|(x, y)| at(d, w, x, y)).collect()
}

/// A `w`-square raster of one colour.
fn flat(w: usize, c: [u8; 4]) -> Vec<u8> {
    image(w, w, |_, _| c)
}

#[test]
fn grain_types_each_add_their_own_noise() {
    let w = 48;
    let mid = grey(128);
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for (_, kind) in GRAIN_TYPES {
        let mut d = flat(w, mid);
        fx("texture.grain", json!({ "grainType": kind })).apply(&mut d, w, w, &space(w, w));
        assert_ne!(d, flat(w, mid), "{kind} adds grain");
        assert!(d.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{kind}: coverage stays");
        assert!(!seen.contains(&d), "{kind}: a grain of its own");
        seen.push(d);
    }
    // Regular grain is 1-point grains of every colour around the image's own.
    let mut d = flat(w, mid);
    fx("texture.grain", json!({})).apply(&mut d, w, w, &space(w, w));
    let px = d.as_chunks::<4>().0;
    let mean = px.iter().map(|p| f64::from(p[0])).sum::<f64>() / px.len() as f64;
    assert!((mean - 128.0).abs() < 8.0, "{mean}");
    assert!(px.iter().any(|p| p[0] != p[1]), "coloured grains");
    // Horizontal grain runs in streaks along the rows.
    let mut d = flat(w, mid);
    fx("texture.grain", json!({"grainType": "horizontal", "intensity": 100})).apply(&mut d, w, w, &space(w, w));
    let along = (0..w - 1).map(|x| u32::from(at(&d, w, x, 10)[0].abs_diff(at(&d, w, x + 1, 10)[0]))).sum::<u32>();
    let across = (0..w - 1).map(|y| u32::from(at(&d, w, 10, y)[0].abs_diff(at(&d, w, 10, y + 1)[0]))).sum::<u32>();
    assert!(along * 3 < across, "{along} along, {across} across");
    // No intensity at neutral contrast leaves the image; contrast spreads its tones.
    let ramp = image(w, w, |x, _| grey((x * 5) as u8));
    let mut d = ramp.clone();
    fx("texture.grain", json!({"intensity": 0})).apply(&mut d, w, w, &space(w, w));
    assert_eq!(d, ramp);
    fx("texture.grain", json!({"intensity": 0, "contrast": 100})).apply(&mut d, w, w, &space(w, w));
    assert!(at(&d, w, 2, 0)[0] < at(&ramp, w, 2, 0)[0] && at(&d, w, 45, 0)[0] > at(&ramp, w, 45, 0)[0]);
    // Sprinkles are the background colour, white.
    let mut d = flat(w, [0, 0, 160, 255]);
    fx("texture.grain", json!({"grainType": "sprinkles", "intensity": 100})).apply(&mut d, w, w, &space(w, w));
    assert!(d.as_chunks::<4>().0.iter().any(|p| p[0] > 200 && p[2] > 240));
}

#[test]
fn stained_glass_leads_panes_and_lights_the_centre() {
    let w = 96;
    let src = image(w, w, |x, y| [(40 + x) as u8, (40 + y) as u8, 120, 255]);
    let mut d = src.clone();
    fx("texture.stainedGlass", json!({"lightIntensity": 0})).apply(&mut d, w, w, &space(w, w));
    let px = square(&d, w, 16, 80);
    let lead = px.iter().filter(|p| p[0] == 0 && p[1] == 0 && p[2] == 0).count() as f64 / px.len() as f64;
    assert!((0.1..0.6).contains(&lead), "black lead: {lead}");
    let same = (16..80).flat_map(|y| (16..79).map(move |x| (x, y))).filter(|(x, y)| at(&d, w, *x, *y) == at(&d, w, x + 1, *y)).count();
    assert!(same * 5 > 2 * 64 * 63, "single-coloured panes: {same}");
    assert!(px.iter().all(|p| p[3] == 255));
    // The light shines through the middle, not the corners.
    let mut lit = src.clone();
    fx("texture.stainedGlass", json!({"lightIntensity": 10})).apply(&mut lit, w, w, &space(w, w));
    let brighter = |x: usize, y: usize| i32::from(at(&lit, w, x, y)[2]) - i32::from(at(&d, w, x, y)[2]);
    let centre = (44..52).flat_map(|y| (44..52).map(move |x| (x, y))).map(|(x, y)| brighter(x, y)).max().unwrap();
    let corner = (0..6).flat_map(|y| (0..6).map(move |x| (x, y))).map(|(x, y)| brighter(x, y)).max().unwrap();
    assert!(centre > 40 && corner * 3 < centre, "{centre} at the centre, {corner} in the corner");
    // Panes beyond the object stay clear; lead outlines it.
    let mut d = image(w, w, |x, y| if (24..72).contains(&x) && (24..72).contains(&y) { [200, 40, 40, 255] } else { [0; 4] });
    fx("texture.stainedGlass", json!({})).apply(&mut d, w, w, &space(w, w));
    assert!((0..6).all(|y| (0..w).all(|x| at(&d, w, x, y) == [0; 4])));
    assert!(d.as_chunks::<4>().0.iter().all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
}

#[test]
fn texturizer_lights_each_surface_from_its_side() {
    let w = 64;
    let mid = grey(150);
    let run = |p: serde_json::Value| {
        let mut d = flat(w, mid);
        fx("texture.texturizer", p).apply(&mut d, w, w, &space(w, w));
        d
    };
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for (_, texture) in TEXTURES {
        let d = run(json!({ "texture": texture, "relief": 20 }));
        assert_ne!(d, flat(w, mid), "{texture}");
        assert!(!seen.contains(&d), "{texture}: a surface of its own");
        // Inverted, the lit slopes are the shaded ones, and the other way round.
        let inv = run(json!({ "texture": texture, "relief": 20, "invert": true }));
        let shift = |d: &[u8]| d.as_chunks::<4>().0.iter().map(|p| i32::from(p[0]) - 150).collect::<Vec<_>>();
        let (a, b) = (shift(&d), shift(&inv));
        let opposite = a.iter().zip(&b).filter(|(a, b)| a.abs() > 4 && b.abs() > 4 && a.signum() != b.signum()).count();
        let lit_or_shaded = a.iter().filter(|a| a.abs() > 4).count();
        assert!(lit_or_shaded > 100 && opposite * 10 > lit_or_shaded * 8, "{texture}: {opposite} of {lit_or_shaded}");
        // From the other side as well.
        assert_ne!(run(json!({ "texture": texture, "relief": 20, "lightDirection": "bottom" })), d, "{texture}");
        // No relief, no change.
        assert_eq!(run(json!({ "texture": texture, "relief": 0 })), flat(w, mid), "{texture}");
        seen.push(d);
    }
    // Scaling enlarges the surface: 200 % at 2 points a pixel draws as 100 % at 1.
    let mut big = flat(w, mid);
    let coarse = PixelSpace { to_doc: Affine::scale(2.0), px: 2.0, center: Point::new(64.0, 64.0), ..space(w, w) };
    fx("texture.texturizer", json!({"texture": "brick", "scaling": 200, "relief": 20})).apply(&mut big, w, w, &coarse);
    assert_eq!(big, run(json!({"texture": "brick", "relief": 20})));
}

#[test]
fn texturizer_draws_a_loaded_texture_as_relief() {
    let w = 64;
    let mid = grey(150);
    let rings = stored(12, 10, |x, y| {
        let v = ((x as f64 - 5.5).hypot(y as f64 - 4.5) * 0.9).sin().abs();
        let g = (v * 255.0).round() as u8;
        [g, g, g, 255]
    });
    let run = |p: serde_json::Value| {
        let mut d = flat(w, mid);
        fx("texture.texturizer", p).apply(&mut d, w, w, &space(w, w));
        d
    };
    let relief = run(json!({"texture": "loaded", "textureImage": rings, "relief": 20}));
    assert_ne!(relief, flat(w, mid));
    for (_, builtin) in TEXTURES {
        assert_ne!(relief, run(json!({"texture": builtin, "relief": 20})), "{builtin}");
    }
    assert_eq!(run(json!({"texture": "loaded", "textureImage": rings, "relief": 0})), flat(w, mid));
    assert_eq!(fx("texture.texturizer", json!({"texture": "LOADED", "textureImage": "not a texture"})), fx("texture.texturizer", json!({})));
}

/// Malformed saved frames fall back to the same rendering as a missing frame.
#[test]
fn invalid_texture_basis_uses_default_axes() {
    for id in TEXTURE_BASIS_EFFECTS {
        let original = fx(id, json!({}));
        for value in
            [json!(null), json!([1, 0, 1]), json!([1, 0, 0, 1, 0]), json!(["1", 0, 0, 1]), json!([1, 2, 2, 4]), json!([1e-320, 0, 0, 1e-320])]
        {
            assert_eq!(fx(id, json!({"_textureBasis": value})), original);
        }
        assert_ne!(fx(id, json!({"_textureBasis": [0, 1, -1, 0]})), original);
        assert_ne!(fx(id, json!({"_textureBasis": [-1, 0, 0, 1]})), original);
    }
}

/// Stroke directions depend on the frame's orientation, even at very small or large scales.
#[test]
fn angled_strokes_preserves_small_texture_frame_directions() {
    let w = 64;
    for balance in [0, 100] {
        for sign in [-1.0, 1.0] {
            let render = |scale: f64| {
                let paint = Effect {
                    id: "brushStrokes.angledStrokes".into(),
                    params: json!({"directionBalance": balance, "_textureBasis": [0, scale, sign * scale, 0]}),
                    visible: true,
                };
                directional_strokes(&[paint], w)
            };
            let turned = render(1.0);
            let original = Effect { id: "brushStrokes.angledStrokes".into(), params: json!({"directionBalance": balance}), visible: true };
            if sign < 0.0 {
                assert_ne!(turned, directional_strokes(&[original], w));
            }
            for scale in [1e-12, 1e-150, 1e150] {
                assert_eq!(render(scale), turned, "balance {balance}, sign {sign}, scale {scale}");
            }
        }
    }
}

/// Large finite coefficients must not overflow while mapping or normalizing a direction.
#[test]
fn texture_axis_normalizes_extreme_frames_and_falls_back_for_invalid_axes() {
    let huge = Affine::new([1.4e308, -1e-308, 1.4e308, 1e-308, 0.0, 0.0]);
    assert!(valid_texture_basis(&json!([1.4e308, -1e-308, 1.4e308, 1e-308])).is_some());
    for direction in [brushstrokes::RIGHT, brushstrokes::LEFT] {
        let mapped = texture_axis(huge, direction);
        assert!(mapped.is_finite());
        assert!((mapped.hypot() - 1.0).abs() < 1e-12);
        if direction.y > 0.0 {
            assert!(mapped.x > 0.0 && mapped.y.abs() < 1e-12);
        } else {
            assert!(mapped.x.abs() < 1e-12 && mapped.y < 0.0);
        }
        for basis in [Affine::scale(0.0), Affine::scale(f64::INFINITY), Affine::scale(f64::NAN)] {
            assert_eq!(texture_axis(basis, direction), direction);
        }
    }
    let narrow = Affine::new([1e308, 0.0, 1e308, 1e-308, 0.0, 0.0]);
    assert!(valid_texture_basis(&json!([1e308, 0, 1e308, 1e-308])).is_some());
    let mapped = texture_axis(narrow, brushstrokes::RIGHT);
    assert!(mapped.x.abs() < 1e-12 && mapped.y < 0.0);
    assert!((mapped.hypot() - 1.0).abs() < 1e-12);
    let subnormal = Affine::new([1e308, -3e-309, 1e308, 3e-309, 0.0, 0.0]);
    assert!(valid_texture_basis(&json!([1e308, -3e-309, 1e308, 3e-309])).is_some());
    let mapped = texture_axis(subnormal, brushstrokes::RIGHT);
    assert!(mapped.x.abs() < 1e-12 && mapped.y < 0.0);
    assert!((mapped.hypot() - 1.0).abs() < 1e-12);
    let collapsed = Affine::new([1.0, 0.0, -1.0, 0.0, 0.0, 0.0]);
    assert_eq!(texture_axis(collapsed, brushstrokes::LEFT), brushstrokes::LEFT);
}

/// A hidden or collapsed Transform leaves the frame alone; successive turns compose.
#[test]
fn texture_basis_follows_only_visible_invertible_transforms() {
    for id in TEXTURE_BASIS_EFFECTS {
        let paint = Effect { id: id.into(), params: json!({}), visible: true };
        let turn = Effect { id: "distort.transform".into(), params: json!({"rotate": 90}), visible: true };
        let hidden = Effect { visible: false, ..turn };
        assert_eq!(directional_texture(&[paint.clone(), hidden], 64), directional_texture(std::slice::from_ref(&paint), 64));
        assert!(turned_texture_basis(id, &json!({}), Affine::scale(0.0)).is_none());
        assert!(turned_texture_basis(id, &json!({}), Affine::IDENTITY).is_none());
        assert!(turned_texture_basis(id, &json!({}), Affine::scale(f64::INFINITY)).is_none());
        let extreme = json!({"_textureBasis": [1e160, 0, 0, 1e-160]});
        assert!(turned_texture_basis(id, &extreme, Affine::scale_non_uniform(1e160, 1e-160)).is_none());
        // Finite shears can lose the unit term when composed and leave a singular frame.
        let shear = json!({"_textureBasis": [1, 0, 1e8, 1]});
        assert!(turned_texture_basis(id, &shear, Affine::new([1.0, 1e8, 0.0, 1.0, 0.0, 0.0])).is_none());
        let (_, once) = turned_texture_basis(id, &json!({}), Affine::rotate(PI / 2.0)).unwrap();
        let (_, twice) = turned_texture_basis(id, &json!({"_textureBasis": once}), Affine::rotate(PI / 2.0)).unwrap();
        let basis = valid_texture_basis(&twice).unwrap();
        let turned = basis * Point::new(1.0, 0.0);
        assert!(turned.x < 0.0 && turned.y.abs() < 1e-9, "{turned:?}");
        let (_, reflected) = turned_texture_basis(id, &json!({}), Affine::scale_non_uniform(-1.0, 1.0)).unwrap();
        assert!(valid_texture_basis(&reflected).unwrap().determinant() < 0.0);
    }
    assert!(turned_texture_basis("blur.gaussian", &json!({}), Affine::rotate(PI / 2.0)).is_none());
}

/// Paint flat art through the actual appearance stack to measure the direction of the texture,
/// independently of the edges of the rotated silhouette.
fn directional_texture(effects: &[Effect], w: usize) -> Vec<u8> {
    painted_through(effects, flat(w, grey(150)), w)
}

/// As [`directional_texture`], on speckled art: strokes leave flat art as it is.
fn directional_strokes(effects: &[Effect], w: usize) -> Vec<u8> {
    painted_through(effects, image(w, w, |x, y| grey(110 + speckle(x, y))), w)
}

/// A random level (0..64) for pixel (`x`, `y`).
fn speckle(x: usize, y: usize) -> u8 {
    let h = (x as u32).wrapping_mul(374_761_393).wrapping_add((y as u32).wrapping_mul(668_265_263));
    ((h ^ (h >> 13)).wrapping_mul(1_274_126_177) >> 26) as u8
}

fn painted_through(effects: &[Effect], mut art: Vec<u8>, w: usize) -> Vec<u8> {
    let Some(RasterFx::Pixel(effect)) = raster_effects(effects).into_iter().next() else { panic!("expected a pixel effect") };
    effect.apply(&mut art, w, w, &space(w, w));
    art
}

fn axis_variation(d: &[u8], w: usize) -> (u32, u32) {
    let mut across = 0;
    let mut down = 0;
    for y in 8..w - 8 {
        for x in 8..w - 8 {
            let tone = at(d, w, x, y)[0];
            across += u32::from(tone.abs_diff(at(d, w, x + 2, y)[0]));
            down += u32::from(tone.abs_diff(at(d, w, x, y + 2)[0]));
        }
    }
    (across, down)
}

#[test]
fn a_transform_after_angled_strokes_turns_both_stroke_axes() {
    let w = 64;
    let turn = Effect { id: "distort.transform".into(), params: json!({"rotate": 45}), visible: true };
    for (balance, horizontal) in [(0, true), (100, false)] {
        let paint = Effect { id: "brushStrokes.angledStrokes".into(), params: json!({"directionBalance": balance}), visible: true };
        let (across, down) = axis_variation(&directional_strokes(&[paint.clone(), turn.clone()], w), w);
        let (along, against) = if horizontal { (across, down) } else { (down, across) };
        assert!(against > along * 2, "balance {balance}: {along} along the grain, {against} across it");
        assert_eq!(directional_strokes(&[turn.clone(), paint.clone()], w), directional_strokes(&[paint], w));
    }
}

#[test]
fn a_transform_after_texturizer_turns_its_loaded_relief() {
    let w = 64;
    let stripes = stored(12, 12, |x, _| grey((x * 43 % 256) as u8));
    let paint = Effect {
        id: "texture.texturizer".into(),
        params: json!({"texture": "loaded", "textureImage": stripes, "relief": 20, "lightDirection": "left"}),
        visible: true,
    };
    let turn = Effect { id: "distort.transform".into(), params: json!({"rotate": 90}), visible: true };
    let (across, down) = axis_variation(&directional_texture(&[turn.clone(), paint.clone()], w), w);
    assert!(across > down * 2, "the filter after the rotation keeps vertical stripes: {across} vs {down}");
    let (across, down) = axis_variation(&directional_texture(&[paint, turn], w), w);
    assert!(down > across * 2, "the rotation after the filter makes horizontal stripes: {across} vs {down}");
}

/// On flat art, a filter's pattern before a Transform effect is the pattern it draws alone, turned
/// a quarter counterclockwise or flipped left to right with the art. (The halftone's lines look the
/// same flipped, so only their turn is compared.)
#[test]
fn a_transform_turns_and_reflects_the_patterns_before_it() {
    let w = 64;
    let turn = Effect { id: "distort.transform".into(), params: json!({"rotate": 90}), visible: true };
    let flip = Effect { id: "distort.transform".into(), params: json!({"reflectX": true}), visible: true };
    // The largest difference in a channel.
    let off = |p: [u8; 4], q: [u8; 4]| (0..4).fold(0, |most, c| p[c].abs_diff(q[c]).max(most));
    for (id, params, reflects) in [
        ("pixelate.mezzotint", json!({"type": "mediumLines"}), true),
        ("pixelate.mezzotint", json!({"type": "longStrokes"}), true),
        ("sketch.halftonePattern", json!({"patternType": "line", "size": 5}), false),
        ("texture.grain", json!({"grainType": "horizontal"}), true),
        ("texture.grain", json!({"grainType": "vertical"}), true),
    ] {
        let paint = Effect { id: id.into(), params: params.clone(), visible: true };
        let plain = directional_texture(std::slice::from_ref(&paint), w);
        let turned = directional_texture(&[paint.clone(), turn.clone()], w);
        let flipped = directional_texture(&[paint.clone(), flip.clone()], w);
        assert_ne!(turned, plain, "{id} {params}");
        assert_eq!(directional_texture(&[turn.clone(), paint], w), plain, "{id} {params}: after the Transform effect");
        // Halftone Pattern's tones are softened with the transparency beyond the raster's edges.
        for y in 12..w - 12 {
            for x in 12..w - 12 {
                let (p, q) = (at(&plain, w, x, y), at(&turned, w, y, w - 1 - x));
                assert!(off(p, q) <= 1, "{id} {params} turned at ({x}, {y}): {p:?} {q:?}");
                if reflects {
                    let q = at(&flipped, w, w - 1 - x, y);
                    assert!(off(p, q) <= 1, "{id} {params} flipped at ({x}, {y}): {p:?} {q:?}");
                }
            }
        }
        if reflects {
            assert_ne!(flipped, plain, "{id} {params}");
        }
    }
}

/// Art under strokes, fibers, a surface or a grid before a Transform effect looks as those do alone,
/// turned a quarter counterclockwise or flipped left to right with the art. After the Transform effect
/// the filter draws along its own axes.
#[test]
fn a_transform_turns_and_reflects_the_strokes_and_surfaces_before_it() {
    let w = 64;
    let turn = Effect { id: "distort.transform".into(), params: json!({"rotate": 90}), visible: true };
    let flip = Effect { id: "distort.transform".into(), params: json!({"reflectX": true}), visible: true };
    // Dark above a diagonal that rises to the right, light below it, speckled for the filters that
    // need detail.
    let art = |(x, y): (usize, usize), speckled: bool| {
        let tone: u8 = if x + y < w { 40 } else { 180 };
        grey(if speckled { tone + speckle(x, y) } else { tone })
    };
    // How many pixels away from the raster's sides differ visibly.
    let differing = |a: &[u8], b: &[u8]| {
        let inside = 8..w - 8;
        let far = |x: usize, y: usize| (0..3).any(|c| at(a, w, x, y)[c].abs_diff(at(b, w, x, y)[c]) > 8);
        inside.clone().map(|y| inside.clone().filter(|x| far(*x, y)).count()).sum::<usize>()
    };
    for (id, params, speckled) in [
        ("artistic.coloredPencil", json!({}), true),
        ("artistic.roughPastels", json!({"relief": 0}), true),
        ("artistic.smudgeStick", json!({"strokeLength": 8}), true),
        ("brushStrokes.darkStrokes", json!({}), true),
        ("brushStrokes.inkOutlines", json!({"strokeLength": 20}), true),
        ("brushStrokes.sumiE", json!({"strokeWidth": 12}), true),
        ("sketch.chalkCharcoal", json!({}), true),
        // The line along an edge that rises to the right.
        ("sketch.charcoal", json!({}), false),
        ("sketch.waterPaper", json!({}), true),
        ("artistic.roughPastels", json!({"strokeLength": 0}), true),
        ("artistic.underpainting", json!({"textureCoverage": 40, "relief": 20}), true),
        ("sketch.conteCrayon", json!({"relief": 25}), true),
        ("sketch.notePaper", json!({}), true),
        ("distort.glass", json!({}), true),
        ("distort.oceanRipple", json!({}), true),
        ("texture.craquelure", json!({}), true),
        ("texture.mosaicTiles", json!({}), true),
        ("texture.patchwork", json!({"relief": 25}), true),
        ("texture.stainedGlass", json!({"cellSize": 6}), true),
    ] {
        let paint = Effect { id: id.into(), params, visible: true };
        let plain = painted_through(std::slice::from_ref(&paint), image(w, w, |x, y| art((x, y), speckled)), w);
        for transform in [&turn, &flip] {
            // The pixel of the art that the Transform effect takes to (x, y).
            let from = |x: usize, y: usize| if transform == &turn { (w - 1 - y, x) } else { (w - 1 - x, y) };
            let moved = image(w, w, |x, y| art(from(x, y), speckled));
            let want = image(w, w, |x, y| {
                let (x, y) = from(x, y);
                at(&plain, w, x, y)
            });
            let before = painted_through(&[paint.clone(), transform.clone()], moved.clone(), w);
            let after = painted_through(&[transform.clone(), paint.clone()], moved, w);
            let (off, kept) = (differing(&before, &want), differing(&after, &want));
            assert!(off * 4 < kept, "{id} {}: {off} pixels differ, and {kept} along the filter's own axes", transform.params);
        }
    }
}

/// An uneven scale changes the direction of the diagonals of Dark Strokes, Ink Outlines and Sumi-e, and
/// leaves the strokes, fibers, surfaces and grids of the filters that only turn as they are. (This one
/// keeps the area, and with it the filters' lengths.)
#[test]
fn an_uneven_scale_changes_the_direction_of_brush_diagonals_only() {
    let w = 64;
    let stretch = Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 50}), visible: true };
    for (id, params, changes) in [
        ("artistic.coloredPencil", json!({}), false),
        ("artistic.roughPastels", json!({}), false),
        ("artistic.smudgeStick", json!({"strokeLength": 8}), false),
        ("brushStrokes.darkStrokes", json!({}), true),
        ("brushStrokes.inkOutlines", json!({"strokeLength": 20}), true),
        ("brushStrokes.sumiE", json!({"strokeWidth": 12}), true),
        ("sketch.chalkCharcoal", json!({}), false),
        ("sketch.charcoal", json!({}), false),
        ("sketch.waterPaper", json!({}), false),
        ("artistic.underpainting", json!({}), false),
        ("sketch.conteCrayon", json!({}), false),
        ("sketch.notePaper", json!({}), false),
        ("distort.glass", json!({}), false),
        ("distort.oceanRipple", json!({}), false),
        ("texture.craquelure", json!({}), false),
        ("texture.mosaicTiles", json!({}), false),
        ("texture.patchwork", json!({}), false),
        ("texture.stainedGlass", json!({}), false),
    ] {
        let paint = Effect { id: id.into(), params, visible: true };
        let plain = directional_strokes(std::slice::from_ref(&paint), w);
        let stretched = directional_strokes(&[paint, stretch.clone()], w);
        assert_eq!(stretched != plain, changes, "{id}");
    }
}

/// The light on a turned surface comes from its direction on the page. Rough Pastels' canvas shows the
/// threads that run across its light, also after a quarter turn. (On flat art the strokes have one
/// color, so the drawing shows only the threads.)
#[test]
fn a_turned_surface_is_lit_from_the_same_side_of_the_page() {
    let w = 64;
    let drawn = |light: &str, basis: serde_json::Value| {
        let params = json!({"texture": "canvas", "relief": 20, "lightDirection": light, "_textureBasis": basis});
        directional_texture(&[Effect { id: "artistic.roughPastels".into(), params, visible: true }], w)
    };
    for (light, threads_across) in [("bottom", true), ("right", false)] {
        let (page, turned) = (drawn(light, json!([1, 0, 0, 1])), drawn(light, json!([0, -1, 1, 0])));
        assert_ne!(turned, page, "{light}: the surface turns");
        for d in [page, turned] {
            let (across, down) = axis_variation(&d, w);
            assert_eq!(down > across, threads_across, "{light}: {across} across, {down} down");
        }
    }
}

/// Stained Glass's lead runs along the object's bounds on the page, also where the panes turn by 45°.
#[test]
fn turned_panes_leave_the_lead_along_the_objects_bounds() {
    let w = 64;
    let r = std::f64::consts::FRAC_1_SQRT_2;
    let leaded = |basis: serde_json::Value| {
        let params = json!({"cellSize": 10, "borderThickness": 4, "_textureBasis": basis});
        directional_texture(&[Effect { id: "texture.stainedGlass".into(), params, visible: true }], w)
    };
    let (page, turned) = (leaded(json!([1, 0, 0, 1])), leaded(json!([r, r, -r, r])));
    assert_ne!(turned, page, "the panes turn");
    for d in [page, turned] {
        let sides = (0..w).flat_map(|k| [(k, 0), (k, w - 1), (0, k), (w - 1, k)]);
        let leaded = sides.filter(|&(x, y)| at(&d, w, x, y) == grey(0)).count();
        assert_eq!(leaded, 4 * w, "pixels along the bounds with lead");
    }
}

/// An uneven scale neither stretches nor skews a pattern, which follows only the turn or
/// reflection, through several Transform effects too.
#[test]
fn an_uneven_scale_only_turns_or_reflects_a_pattern() {
    let r = std::f64::consts::FRAC_1_SQRT_2;
    let (wide, half_right) = (Affine::scale_non_uniform(4.0, 1.0), Affine::rotate(PI / 4.0));
    for (maps, want) in [
        (vec![wide], [1.0, 0.0, 0.0, 1.0]),
        (vec![Affine::scale(49.0)], [1.0, 0.0, 0.0, 1.0]),
        (vec![Affine::scale_non_uniform(-4.0, 1.0)], [-1.0, 0.0, 0.0, 1.0]),
        (vec![Affine::rotate(PI / 2.0), Affine::scale_non_uniform(1.0, -4.0)], [0.0, -1.0, -1.0, 0.0]),
        (vec![wide, half_right], [r, r, -r, r]),
        // A turn around a scaled fill, as the fill's own frame takes it before that scale.
        (vec![wide.inverse() * half_right * wide, wide], [r, r, -r, r]),
    ] {
        let mut p = json!({});
        for a in &maps {
            let (key, frame) = turned_texture_basis("texture.grain", &p, *a).unwrap();
            p = json!({ key: frame });
        }
        for (got, want) in pattern_turn(&p).as_coeffs().into_iter().zip(want) {
            assert!((got - want).abs() < 1e-12, "{maps:?}: {p} does not turn as {want:?}");
        }
    }
    // A frame with large coefficients turns too.
    assert_eq!(pattern_turn(&json!({"_textureBasis": [0, 1e150, -1e150, 0]})), Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]));
    // A frame keeps its reflection when one coefficient is too small beside another to divide by it.
    assert_eq!(pattern_turn(&json!({"_textureBasis": [1e200, 0, 0, -1e-200]})), Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]));
    let grain = Effect { id: "texture.grain".into(), params: json!({"grainType": "horizontal"}), visible: true };
    let stretch = Effect { id: "distort.transform".into(), params: json!({"scaleH": 400, "scaleV": 100}), visible: true };
    assert_eq!(directional_texture(&[grain.clone(), stretch], 64), directional_texture(&[grain], 64));
}

/// Art over `rect` drawn with anti-aliasing.
fn soft(rect: Rect) -> Option<ArtBounds> {
    Some(ArtBounds { rect, soft: true })
}

/// The picture ends at the bounds of the art, however many lines the empty border of the raster
/// around them holds: a line taken out at an edge comes from the line inside, and the line past the
/// edge stays empty.
#[test]
fn deinterlace_ends_at_the_bounds_of_the_art_at_every_pixel_size() {
    let bounds = Rect::new(1.0, 1.0, 5.0, 7.0);
    // What lines 1 to 6 (from 0 at the top of the page) hold afterwards.
    for (eliminate, held) in [("even", [2, 2, 2, 4, 4, 6]), ("odd", [1, 1, 3, 3, 5, 5])] {
        // A border of two pixels is two lines tall, or a quarter of one.
        for px in [1.0, 0.125] {
            let origin = 1.0 - 2.0 * px;
            let (w, h) = ((bounds.width() / px) as usize + 4, (bounds.height() / px) as usize + 4);
            let center = |x: usize, y: usize| Point::new(origin + (x as f64 + 0.5) * px, origin + (y as f64 + 0.5) * px);
            let s = PixelSpace { to_doc: Affine::translate((origin, origin)) * Affine::scale(px), px, line: 1.0, ..space(w, h) };
            let mut d = image(w, h, |x, y| {
                let p = center(x, y);
                if bounds.contains(p) { grey(40 * p.y as u8) } else { [0; 4] }
            });
            fx("video.deinterlace", json!({ "eliminate": eliminate })).apply_to(&mut d, (w, h), &s, soft(bounds));
            for y in 0..h {
                for x in 0..w {
                    let p = center(x, y);
                    let want = if bounds.contains(p) { grey(40 * held[p.y as usize - 1]) } else { [0; 4] };
                    assert_eq!(at(&d, w, x, y), want, "{eliminate}, {px}: {p:?}");
                }
            }
        }
    }
}

/// Where the art starts past the middle of a line that stays, the line taken out below it is a copy
/// of the next one in all its rows, at every pixel size.
#[test]
fn deinterlace_copies_no_line_that_the_art_covers_less_than_half_of() {
    // How far down line 0 the art starts, and the line that line 1 becomes a copy of.
    for (top, copied) in [(0.8, 2), (0.3, 0)] {
        let bounds = Rect::new(0.0, top, 4.0, 5.0);
        for px in [1.0, 0.125] {
            let (w, h) = ((4.0 / px) as usize, (5.0 / px) as usize);
            let s = PixelSpace { to_doc: Affine::scale(px), px, line: 1.0, ..space(w, h) };
            let line = |y: usize| ((y as f64 + 0.5) * px) as u8;
            let mut d = image(w, h, |_, y| if (y as f64 + 0.5) * px > top { grey(40 * (line(y) + 1)) } else { [0; 4] });
            fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &s, soft(bounds));
            let rows: Vec<_> = (0..h).filter(|y| line(*y) == 1).map(|y| at(&d, w, w / 2, y)).collect();
            assert_eq!(rows, vec![grey(40 * (copied + 1)); (1.0 / px) as usize], "from {top}, {px}");
        }
    }
}

/// Art over one whole line and part of the line above it, taken out and with nothing to copy, stays
/// as it is at every pixel size.
#[test]
fn deinterlace_leaves_art_without_another_line() {
    let bounds = Rect::new(0.0, 0.75, 4.0, 2.0);
    for px in [0.25, 0.125] {
        let (w, h) = ((4.0 / px) as usize, (3.0 / px) as usize);
        let s = PixelSpace { to_doc: Affine::scale(px), px, line: 1.0, ..space(w, h) };
        let src = image(w, h, |_, y| match (y as f64 + 0.5) * px {
            y if y < bounds.y0 || y > bounds.y1 => [0; 4],
            y if y < 1.0 => grey(40),
            _ => grey(200),
        });
        let mut d = src.clone();
        fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &s, soft(bounds));
        assert_eq!(d, src, "{px}");
    }
}

/// A line inside the art is opaque when it copies a line that the art covers in part.
#[test]
fn deinterlace_fills_a_whole_line_from_a_partly_covered_one() {
    let (w, h) = (2, 5);
    // The art covers 70 percent of line 0.
    let bounds = Rect::new(0.0, 0.3, 2.0, 5.0);
    let mut d = image(w, h, |_, y| if y == 0 { [84, 84, 84, 179] } else { grey(40 * y as u8) });
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), soft(bounds));
    for x in 0..w {
        assert_eq!([0, 1, 2, 3].map(|y| at(&d, w, x, y)), [[84, 84, 84, 179], grey(120), grey(80), grey(80)], "column {x}");
    }
}

/// Where the first row of pixels has its middle outside the art, which covers a twentieth of it, the line
/// taken out below it is a copy of the next one.
#[test]
fn deinterlace_copies_no_row_with_its_middle_outside_the_art() {
    let (w, h) = (2, 6);
    // The middles of the rows lie at 0, 1, 2 and so on.
    let s = PixelSpace { to_doc: Affine::translate((0.0, -0.5)), ..space(w, h) };
    let bounds = Rect::new(0.0, 0.45, 2.0, 5.5);
    let src = image(w, h, |_, y| if y == 0 { [6, 6, 6, 13] } else { grey(40 * y as u8) });
    for create in ["duplication", "interpolation"] {
        let mut d = src.clone();
        fx("video.deinterlace", json!({"eliminate": "even", "create": create})).apply_to(&mut d, (w, h), &s, soft(bounds));
        for x in 0..w {
            assert_eq!([0, 1, 2].map(|y| at(&d, w, x, y)), [[6, 6, 6, 13], grey(80), grey(80)], "{create}, column {x}");
        }
    }
}

/// A line whose only source is a row that the art covers a twentieth of gets four times the coverage of
/// that row at most.
#[test]
fn deinterlace_raises_a_faint_row_no_more_than_four_times() {
    let (w, h) = (2, 4);
    // The middles of the rows lie at 0, 1, 2 and 3. The art ends before the middle of line 2.
    let s = PixelSpace { to_doc: Affine::translate((0.0, -0.5)), ..space(w, h) };
    let bounds = Rect::new(0.0, 0.45, 2.0, 2.4);
    let rows = [[6, 6, 6, 13], grey(40), grey(80), [0; 4]];
    let mut d = image(w, h, |_, y| rows[y]);
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &s, soft(bounds));
    for x in 0..w {
        assert_eq!([0, 1, 2, 3].map(|y| at(&d, w, x, y)), [rows[0], [24, 24, 24, 52], rows[2], rows[3]], "column {x}");
    }
}

/// Art drawn without anti-aliasing paints a pixel in full or not at all, so a copy of a line that the
/// edge cuts has the opacity of that line, and a line that the edge cuts takes that of the one it copies.
#[test]
fn deinterlace_keeps_the_opacity_of_art_with_hard_edges() {
    let (w, h) = (2, 5);
    let half = |tone: u8| [tone, tone, tone, 128];
    let rows = |d: &[u8]| [0, 1, 2, 3].map(|y| at(d, w, 1, y));
    let run = |top: f64, row: &dyn Fn(usize) -> [u8; 4]| {
        let mut d = image(w, h, |_, y| row(y));
        let bounds = ArtBounds { rect: Rect::new(0.0, top, 2.0, 5.0), soft: false };
        fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), Some(bounds));
        d
    };
    let first_kept = run(0.3, &|y| half(20 * (y as u8 + 1)));
    assert_eq!(rows(&first_kept), [half(20), half(20), half(60), half(60)]);
    let first_taken_out = run(1.3, &|y| match y {
        0 => [0; 4],
        1 => [10, 10, 10, 64],
        y => half(20 * (y as u8 + 1)),
    });
    assert_eq!(rows(&first_taken_out), [[0; 4], half(60), half(60), half(60)]);
}

/// A soft pixel at the edge of the art with its center outside the bounds takes the color of the line
/// inside, in its own column, and keeps its coverage.
#[test]
fn deinterlace_keeps_the_columns_of_soft_edges() {
    // Two pixels wide: 40 on the left, 200 on the right. The art starts at 1.7.
    let (w, h) = (2, 5);
    let color = |x: usize| if x == 0 { 40 } else { 200 };
    let mut d = image(w, h, |x, y| match y {
        0 => [0; 4],
        1 => [12, 12, 12, 77],
        _ => grey(color(x)),
    });
    let bounds = Rect::new(0.0, 1.7, 2.0, 5.0);
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), soft(bounds));
    assert_eq!([at(&d, w, 0, 1), at(&d, w, 1, 1)], [[12, 12, 12, 77], [60, 60, 60, 77]]);
}

/// A pixel cut by the top edge takes its new color at partial coverage even when its center is
/// inside the art. Fully covered rows stay opaque.
#[test]
fn deinterlace_caps_coverage_at_an_edge_inside_the_pixel() {
    let (w, h) = (2, 5);
    let bounds = Rect::new(0.0, 1.4, 2.0, 5.0);
    let mut d = image(w, h, |_, y| match y {
        0 => [0; 4],
        1 => [24, 24, 24, 153],
        y => grey(40 * y as u8),
    });
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), soft(bounds));
    for x in 0..w {
        assert_eq!([1, 2, 3, 4].map(|y| at(&d, w, x, y)), [[48, 48, 48, 153], grey(80), grey(80), grey(160)]);
    }
}

/// A pixel cut by the top edge takes the neighboring line's premultiplied gray at partial
/// coverage. Fully covered rows keep the art's opacity.
#[test]
fn deinterlace_keeps_translucent_art_at_a_partial_edge() {
    let (w, h) = (2, 5);
    let bounds = Rect::new(0.0, 1.7, 2.0, 5.0);
    let mut d = image(w, h, |_, y| match y {
        0 => [0; 4],
        1 => [6, 6, 6, 38],
        y => [32 * y as u8, 32 * y as u8, 32 * y as u8, 128],
    });
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), soft(bounds));
    for x in 0..w {
        assert_eq!(at(&d, w, x, 1), [19, 19, 19, 38]);
        for y in 2..h {
            assert_eq!(at(&d, w, x, y)[3], 128);
        }
    }
}

/// A narrow strip near the right edge of a wide pixel lets each removed row copy the row above.
#[test]
fn deinterlace_samples_a_strip_inside_wide_pixels() {
    let (w, h) = (2, 6);
    let s = PixelSpace { to_doc: Affine::scale_non_uniform(4.0, 1.0), px: 2.0, ..space(w, h) };
    let bounds = Rect::new(3.25, 0.0, 3.75, 6.0);
    let src = image(w, h, |x, y| match (x, y % 2) {
        (0, 0) => {
            let gray = 4 + y as u8;
            [gray, gray, gray, 16]
        }
        (0, _) => [24, 24, 24, 32],
        _ => [0; 4],
    });
    let mut d = src.clone();
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &s, soft(bounds));
    for y in (1..h).step_by(2) {
        for x in 0..w {
            assert_eq!(at(&d, w, x, y), at(&src, w, x, y - 1), "column {x}, row {y}");
        }
    }
}

/// Columns that the art covers in part, with their centers outside it, each copy their own colors.
#[test]
fn deinterlace_copies_each_column_of_a_subpixel_strip() {
    let (w, h) = (2, 6);
    let bounds = Rect::new(0.6, 0.0, 1.4, 6.0);
    // The strip covers 40 percent of each column, with both pixel centers outside the art.
    let src = image(w, h, |x, y| {
        let gray = 10 + 40 * x as u8 + 8 * y as u8;
        [gray, gray, gray, 102]
    });
    let mut d = src.clone();
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), soft(bounds));
    for y in 0..h {
        for x in 0..w {
            assert_eq!(at(&d, w, x, y), at(&src, w, x, y - y % 2), "column {x}, row {y}");
        }
    }
}

/// A soft column at the left edge of the art takes nothing from the opaque column beside it.
#[test]
fn deinterlace_copies_the_fractional_left_edge_in_its_own_column() {
    let (w, h) = (4, 4);
    let bounds = Rect::new(0.7, 0.0, 4.0, 4.0);
    // The left edge has its own gray and covers 30 percent of its column.
    let src = image(w, h, |x, y| {
        if x == 0 {
            let gray = 20 + 8 * y as u8;
            [gray, gray, gray, 77]
        } else {
            grey(180)
        }
    });
    let mut d = src.clone();
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), soft(bounds));
    for y in [1, 3] {
        assert_eq!(at(&d, w, 0, y), at(&src, w, 0, y - 1), "row {y}");
    }
}

/// A soft pixel at the edge of the art with its center outside the bounds takes the color of the line
/// inside and keeps its coverage.
#[test]
fn deinterlace_keeps_the_coverage_of_soft_edges() {
    let (w, h) = (3, 5);
    // The art starts at 1.7, so it covers three tenths of the pixels of line 1.
    let mut d = image(w, h, |_, y| match y {
        0 => [0; 4],
        1 => [12, 12, 12, 77],
        y => grey(40 * y as u8),
    });
    let bounds = Rect::new(0.0, 1.7, 3.0, 5.0);
    fx("video.deinterlace", json!({"eliminate": "even"})).apply_to(&mut d, (w, h), &space(w, h), soft(bounds));
    assert_eq!([0, 1, 2, 3, 4].map(|y| at(&d, w, 1, y)), [[0; 4], [24, 24, 24, 77], grey(80), grey(80), grey(160)]);
}

/// De-Interlace's lines before a quarter turn lie on the document's raster grid wherever the
/// object's centre is, so neighbouring columns are never in the same field.
#[test]
fn turned_deinterlace_lines_stay_on_the_raster_grid() {
    let w = 40;
    let line = 72.0 / 300.0;
    let src = image(w, w, |x, _| grey(if x % 2 == 0 { 40 } else { 200 }));
    for center in [Point::new(12.0, 13.0), Point::new(4.0, 4.12), Point::new(5.0, 3.92), Point::new(4.8, 4.8)] {
        let s = PixelSpace { to_doc: Affine::scale(line), px: line, center, line, ..space(w, w) };
        let mut d = src.clone();
        fx("video.deinterlace", json!({"_textureBasis": [0, -1, 1, 0]})).apply(&mut d, w, w, &s);
        // One field is copied over the other, so a single grey is left away from the edge.
        let kept = at(&d, w, 20, 20);
        for y in 0..w {
            for x in 2..w - 2 {
                assert_eq!(at(&d, w, x, y), kept, "{center:?}: ({x}, {y})");
            }
        }
    }
}

/// The turned lines are the rows or columns of the raster grid nearest to where a turn about the
/// object's centre takes them, wherever the centre is.
#[test]
fn turned_deinterlace_takes_the_field_nearest_the_turned_one() {
    let w = 24;
    // Pixel (x, y) lies in line `lines` - x (or - y) of the turned grid, from 0, and lines 0, 2, 4…
    // are taken out.
    for (basis, center, columns, lines) in [
        // 21.25 - x and 21.5 - x (at a tie, the lower one).
        (json!([0, 1, -1, 0]), Point::new(10.99, 10.26), true, 20),
        (json!([0, 1, -1, 0]), Point::new(11.0, 10.5), true, 20),
        // Half turns and reflections down the page depend on the centre's y alone.
        (json!([-1, 0, 0, -1]), Point::new(11.0, 10.5), false, 20),
        (json!([-1, 0, 0, -1]), Point::new(10.5, 11.0), false, 21),
        (json!([1, 0, 0, -1]), Point::new(11.0, 10.5), false, 20),
        // A reflection across a diagonal: x - 0.73, which is nearest to x - 1.
        (json!([0, 1, 1, 0]), Point::new(10.99, 10.26), true, 1),
    ] {
        let src = image(w, w, |x, y| grey(10 * (if columns { x } else { y }) as u8));
        let mut d = src.clone();
        let s = PixelSpace { center, ..space(w, w) };
        fx("video.deinterlace", json!({ "_textureBasis": basis })).apply(&mut d, w, w, &s);
        for n in 2..w - 2 {
            let (x, y) = if columns { (n, 12) } else { (12, n) };
            let taken_out = (lines + n) % 2 == 0;
            assert_eq!(at(&d, w, x, y) != at(&src, w, x, y), taken_out, "{basis} about {center:?}: line {n}");
        }
    }
}

/// Where a side of the picture cuts off the middle of a line, a line taken out beside it is made
/// again from the line on its other side.
#[test]
fn turned_deinterlace_lines_at_the_sides_come_from_the_other_field() {
    let w = 40;
    let (sin, cos) = 65f64.to_radians().sin_cos();
    let center = Point::new(20.25, 20.5);
    // Odd lines (even `line`) are dark, even ones light.
    let line = |x: usize, y: usize| ((y as f64 + 0.5 - center.y) * cos - (x as f64 + 0.5 - center.x) * sin + center.y).floor() as i64;
    let mut d = image(w, w, |x, y| grey(if line(x, y).rem_euclid(2) == 0 { 40 } else { 200 }));
    assert_eq!(at(&d, w, 21, 0), grey(40));
    let s = PixelSpace { center, ..space(w, w) };
    fx("video.deinterlace", json!({"_textureBasis": [cos, sin, -sin, cos]})).apply(&mut d, w, w, &s);
    for y in 0..w {
        for x in 0..w {
            assert_eq!(at(&d, w, x, y), grey(200), "({x}, {y})");
        }
    }
}

/// A line taken out across a corner of the picture is made again from the lines beside it, although
/// the points a line away from its pixels lie outside the picture.
#[test]
fn turned_deinterlace_lines_across_a_corner_come_from_the_other_field() {
    let w = 40;
    let r = std::f64::consts::FRAC_1_SQRT_2;
    let center = Point::new(20.25, 20.5);
    // Odd lines (even `line`) are dark, even ones light.
    let line = |x: usize, y: usize| ((y as f64 - x as f64 + center.x - center.y) * r + center.y).floor() as i64;
    let mut d = image(w, w, |x, y| grey(if line(x, y).rem_euclid(2) == 0 { 40 } else { 200 }));
    assert_eq!([at(&d, w, 0, 0), at(&d, w, w - 1, w - 1)], [grey(40); 2]);
    let s = PixelSpace { center, ..space(w, w) };
    fx("video.deinterlace", json!({"_textureBasis": [r, r, -r, r]})).apply(&mut d, w, w, &s);
    for y in 0..w {
        for x in 0..w {
            assert_eq!(at(&d, w, x, y), grey(200), "({x}, {y})");
        }
    }
}

/// Where pixels are smaller than a line, a line taken out across a corner is made again from the
/// lines beside it too, although they lie in the picture only some way along from its pixels, or
/// with their middles outside it.
#[test]
fn finely_sampled_deinterlace_lines_across_a_corner_come_from_the_other_field() {
    let w = 40;
    // The size of a pixel, the turn and the object's centre.
    for (px, degrees, center) in [
        (0.25, 60f64, Point::new(5.0, 5.0)),
        (0.25, 30.0, Point::new(3.77, 6.12)),
        (0.1, 40.0, Point::new(5.0, 5.0)),
        // The picture is 1.2 lines across.
        (0.03, 44.0, Point::new(3.77, 6.12)),
    ] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        // Odd lines (even `line`) are dark, even ones light.
        let line =
            |x: usize, y: usize| (((y as f64 + 0.5) * px - center.y) * cos - ((x as f64 + 0.5) * px - center.x) * sin + center.y).floor() as i64;
        let src = image(w, w, |x, y| grey(if line(x, y).rem_euclid(2) == 0 { 40 } else { 200 }));
        assert_eq!(at(&src, w, 0, 0), grey(40), "{px}, {degrees}");
        let s = PixelSpace { to_doc: Affine::scale(px), px, center, line: 1.0, ..space(w, w) };
        for create in ["duplication", "interpolation"] {
            let mut d = src.clone();
            fx("video.deinterlace", json!({"create": create, "_textureBasis": [cos, sin, -sin, cos]})).apply(&mut d, w, w, &s);
            for y in 0..w {
                for x in 0..w {
                    assert_eq!(at(&d, w, x, y), grey(200), "{px}, {degrees}, {create}: ({x}, {y})");
                }
            }
        }
    }
}

/// At a corner between two kept lines, Duplication copies the one above and Interpolation takes
/// their average. Empty pixels around the art are neither copied into it nor painted, and a soft
/// pixel at its edge keeps its coverage.
#[test]
fn finely_sampled_deinterlace_corners_follow_create_and_keep_the_arts_edge() {
    let w = 40;
    let (px, center) = (0.1, Point::new(5.0, 5.0));
    let (sin, cos) = 40f64.to_radians().sin_cos();
    // The corner's line is taken out, the one above it is 200 and the one below it 100.
    let shade = |x: usize, y: usize| {
        let line = (((y as f64 + 0.5) * px - center.y) * cos - ((x as f64 + 0.5) * px - center.x) * sin + center.y).floor() as i64;
        match line.rem_euclid(4) {
            1 => grey(100),
            3 => grey(200),
            _ => grey(40),
        }
    };
    let s = PixelSpace { to_doc: Affine::scale(px), px, center, line: 1.0, ..space(w, w) };
    let run = |create: &str, src: &[u8]| {
        let mut d = src.to_vec();
        fx("video.deinterlace", json!({"create": create, "_textureBasis": [cos, sin, -sin, cos]})).apply(&mut d, w, w, &s);
        d
    };
    let full = image(w, w, shade);
    assert_eq!(at(&full, w, 0, 0), grey(40));
    // The art inside a border of two empty pixels, with a soft pixel at its corner.
    let inside = 2..w - 2;
    let bordered = image(w, w, |x, y| match (x, y) {
        (2, 2) => [10, 10, 10, 64],
        _ if inside.contains(&x) && inside.contains(&y) => shade(x, y),
        _ => [0; 4],
    });
    assert_eq!(at(&bordered, w, 3, 3), grey(40));
    for (create, made, soft) in [("duplication", grey(200), [50, 50, 50, 64]), ("interpolation", grey(150), [38, 38, 38, 64])] {
        assert_eq!(at(&run(create, &full), w, 0, 0), made, "{create}: art up to the edge");
        let d = run(create, &bordered);
        assert_eq!(at(&d, w, 3, 3), made, "{create}: near the corner of the art");
        assert_eq!(at(&d, w, 2, 2), soft, "{create}: the soft corner");
        assert_eq!(at(&d, w, 0, 0), [0; 4], "{create}: the empty corner");
    }
}

/// The lines beside a corner are found however wide the empty border around the art is, and where the
/// art's own corners are cut off. The empty pixels are not copied into the corners.
#[test]
fn finely_sampled_deinterlace_corners_reach_past_a_wide_empty_border() {
    let w = 40;
    // The size of a pixel, the turn, the picture's middle, the border and how much of the art's
    // corners is cut off.
    for (px, degrees, center, border, cut) in [(0.03, 10f64, 0.6, 4, 0), (0.03, 44.0, 0.6, 4, 6), (0.03, 10.0, 0.6, 7, 0), (0.03, 60.0, 0.6, 4, 6)] {
        // The first of the art's pixels in its top row.
        let corner = border + cut;
        let (sin, cos) = degrees.to_radians().sin_cos();
        // Odd lines (even `line`) are dark, even ones light.
        let line = |x: usize, y: usize| (((y as f64 + 0.5) * px - center) * cos - ((x as f64 + 0.5) * px - center) * sin + center).floor() as i64;
        let art = |x: usize, y: usize| {
            let (x, y) = (x.min(w - 1 - x), y.min(w - 1 - y));
            x >= border && y >= border && x + y >= 2 * border + cut
        };
        let src = image(w, w, |x, y| match (art(x, y), line(x, y).rem_euclid(2) == 0) {
            (false, _) => [0; 4],
            (true, dark) => grey(if dark { 40 } else { 200 }),
        });
        let case = format!("{px}, {degrees}, {border}, {cut}");
        assert_eq!(at(&src, w, corner, border), grey(40), "{case}");
        let s = PixelSpace { to_doc: Affine::scale(px), px, center: Point::new(center, center), line: 1.0, ..space(w, w) };
        let mut d = src.clone();
        fx("video.deinterlace", json!({"_textureBasis": [cos, sin, -sin, cos]})).apply(&mut d, w, w, &s);
        assert_eq!(at(&d, w, corner, border), grey(200), "{case}: the corner of the art");
        for y in 0..w {
            for x in 0..w {
                assert_ne!(at(&d, w, x, y), grey(40), "{case}: ({x}, {y}) is left as it was");
            }
        }
    }
}

/// A pixel between lines that lie in the picture only to its side takes the nearest pixel that covers
/// at least as much as it does, up to two lines away.
#[test]
fn deinterlace_corners_take_the_nearest_pixel_that_covers_enough() {
    // The picture holds less than half of the line above the one taken out, and of the one below it.
    let (w, h, px) = (60, 37, 0.05);
    let s = PixelSpace { to_doc: Affine::translate((0.0, 0.55)) * Affine::scale(px), px, line: 1.0, ..space(w, h) };
    // The pixel that is made again, 0.5 below the lowest row of the line above and 0.9 below the
    // highest one.
    let (row, low, high) = (18, 8, 0);
    let (own, near, far) = ([40, 40, 40, 200], [180, 180, 180, 200], grey(90));
    for (case, painted, want) in [
        // The far pixel is 2.06 away, the near one 1.92.
        ("beside a fuller pixel out of reach", vec![(37, low, near), (37, high, far)], near),
        ("behind a pixel out of reach", vec![(37, high, far), (38, low, near)], near),
        ("behind a pixel farther away", vec![(10, high, far), (11, low, near)], near),
        ("behind a fainter pixel", vec![(10, low, [9, 9, 9, 64]), (12, low, near)], near),
        ("out of reach", vec![(39, low, near)], own),
    ] {
        let mut d = image(w, h, |x, y| match painted.iter().find(|(px, py, _)| (*px, *py) == (x, y)) {
            Some((_, _, color)) => *color,
            None if (x, y) == (0, row) => own,
            None => [0; 4],
        });
        fx("video.deinterlace", json!({"eliminate": "even"})).apply(&mut d, w, h, &s);
        assert_eq!(at(&d, w, 0, row), want, "{case}");
    }
}

/// A line hundreds of pixels tall, as at a low document raster resolution seen close up, keeps few of
/// its pixels for the corners, and those that cover the most stay among them.
#[test]
fn a_tall_deinterlace_line_keeps_few_pixels() {
    let mut line = video::KeptLine::new(1.0, 0.5);
    for y in 0..=255u8 {
        for x in 0..512 {
            // Fainter toward the line below, which is the one made again.
            let at = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
            line.add(video::Covered { across: -at.y, at, color: [0, 0, 0, 255 - y / 2] });
        }
    }
    assert_eq!(line.steps.len(), 512);
    assert!(line.steps.values().all(|s| s.len() == 128), "one for each opacity");
    assert_eq!(line.nearest(Point::new(100.5, 260.5), 255, 512.0), Some([0, 0, 0, 255]), "the top rows cover the most");
    assert_eq!(line.nearest(Point::new(100.5, 260.5), 255, 200.0), None, "out of reach");
    // An opaque last row leaves nothing else to keep.
    for x in 0..512 {
        let at = Point::new(f64::from(x) + 0.5, 255.5);
        line.add(video::Covered { across: -at.y, at, color: grey(7) });
    }
    assert!(line.steps.values().all(|s| s.len() == 1));
    assert_eq!(line.nearest(Point::new(100.5, 260.5), 255, 512.0), Some(grey(7)));
}

/// Where the line below lies only partly in the picture, the rows without one beside them take the
/// nearest row, each pixel its own column, also with pixel centers on whole points.
#[test]
fn deinterlace_corners_keep_the_detail_along_the_line() {
    let (w, h) = (40, 13);
    // Line 1 is rows 0 to 9, line 2 rows 10 to 12.
    for shift in [0.0, 0.5] {
        let s = PixelSpace { to_doc: Affine::translate((shift, 0.0)), line: 10.0, ..space(w, h) };
        let src = image(w, h, |x, y| [6 * x as u8, 10 * y as u8, 0, 255]);
        let mut d = src.clone();
        fx("video.deinterlace", json!({})).apply(&mut d, w, h, &s);
        for y in 0..h {
            for x in 0..w {
                let from = if y < 3 { y + 10 } else { y.max(10) };
                assert_eq!(at(&d, w, x, y), at(&src, w, x, from), "{shift}: ({x}, {y})");
            }
        }
    }
}

/// Pixel rows centred on the edges of lines each lie in one line, whatever their rounding errors, so
/// every line taken out is a copy of the one above it.
#[test]
fn deinterlace_rows_on_the_edges_of_lines_take_turns() {
    let (w, h) = (3, 40);
    let line = 72.0 / 300.0;
    // The top of the picture, 3 points down the page, is 12.5 lines down it.
    let s = PixelSpace { to_doc: Affine::translate((0.0, 3.0)) * Affine::scale(line), px: line, line, ..space(w, h) };
    let mut d = image(w, h, |_, y| grey(5 * y as u8));
    fx("video.deinterlace", json!({})).apply(&mut d, w, h, &s);
    for y in 0..h {
        assert_eq!(at(&d, w, 1, y), grey(5 * (y - y % 2) as u8), "row {y}");
    }
}

/// Lines at 45 degrees are made again from the lines beside them alone, although the pixel a line
/// away can have its centre in the line taken out.
#[test]
fn diagonal_deinterlace_lines_leave_nothing_of_the_field_taken_out() {
    let w = 40;
    let r = std::f64::consts::FRAC_1_SQRT_2;
    let s = PixelSpace { center: Point::new(20.5, 20.5), ..space(w, w) };
    // Odd lines (even `line`) are dark, even ones light.
    let line = |x: usize, y: usize| ((y as f64 - x as f64) * r + 20.5).floor() as i64;
    let mut d = image(w, w, |x, y| grey(if line(x, y).rem_euclid(2) == 0 { 40 } else { 200 }));
    assert!((4..w - 4).any(|x| at(&d, w, x, 20) == grey(40)));
    fx("video.deinterlace", json!({"_textureBasis": [r, r, -r, r]})).apply(&mut d, w, w, &s);
    for y in 4..w - 4 {
        for x in 4..w - 4 {
            assert_eq!(at(&d, w, x, y), grey(200), "({x}, {y})");
        }
    }
}

/// Rounding errors in the object's centre don't change the field a turned De-Interlace takes out.
#[test]
fn turned_deinterlace_lines_do_not_depend_on_rounding() {
    let w = 40;
    let line = 72.0 / 300.0;
    let src = image(w, w, |x, _| grey(if x % 2 == 0 { 40 } else { 200 }));
    let run = |x: f64, y: f64| {
        let s = PixelSpace { to_doc: Affine::scale(line), px: line, center: Point::new(x, y), line, ..space(w, w) };
        let mut d = src.clone();
        fx("video.deinterlace", json!({"_textureBasis": [0, -1, 1, 0]})).apply(&mut d, w, w, &s);
        d
    };
    // 3 points between the coordinates are 12.5 lines.
    for error in [1e-13, -1e-13, 1e-12, -1e-12] {
        assert_eq!(run(5.0 + error, 2.0), run(5.0, 2.0), "x off by {error}");
        assert_eq!(run(5.0, 2.0 + error), run(5.0, 2.0), "y off by {error}");
    }
}

/// De-Interlace's lines before a quarter turn are the columns, taken out and made again from the
/// ones beside them. A half turn or a reflection down the page takes the same field of the art as
/// without it.
#[test]
fn a_transform_after_deinterlace_turns_its_lines() {
    let w = 6;
    let run = |params: &serde_json::Value, transform: &serde_json::Value, src: &[u8]| {
        let paint = Effect { id: "video.deinterlace".into(), params: params.clone(), visible: true };
        let transform = Effect { id: "distort.transform".into(), params: transform.clone(), visible: true };
        let effects = raster_effects(&[paint, transform]);
        let Some(RasterFx::Pixel(effect)) = effects.first() else { panic!("expected a pixel effect") };
        let mut d = src.to_vec();
        effect.apply(&mut d, w, w, &space(w, w));
        d
    };
    // Column (row) n, from 1, is grey 40 n.
    let columns = image(w, w, |x, _| grey(40 * (x as u8 + 1)));
    let rows = image(w, w, |_, y| grey(40 * (y as u8 + 1)));
    for (params, transform, want) in [
        (json!({}), json!({"rotate": 90}), [80, 80, 80, 160, 160, 240]),
        (json!({"eliminate": "even"}), json!({"rotate": 90}), [40, 40, 120, 120, 200, 200]),
        (json!({"eliminate": "even", "create": "interpolation"}), json!({"rotate": 90}), [40, 80, 120, 160, 200, 200]),
        // Lines counted from the right: 1, 3 and 5 are columns 6, 4 and 2.
        (json!({}), json!({"rotate": -90}), [40, 120, 120, 200, 200, 200]),
    ] {
        let d = run(&params, &transform, &columns);
        for y in 0..w {
            assert_eq!((0..w).map(|x| at(&d, w, x, y)[0]).collect::<Vec<_>>(), want, "{params}, {transform}, row {y}");
        }
    }
    for transform in [json!({"rotate": 180}), json!({"reflectY": true})] {
        let d = run(&json!({}), &transform, &rows);
        for x in 0..w {
            assert_eq!((0..w).map(|y| at(&d, w, x, y)[0]).collect::<Vec<_>>(), [40, 120, 120, 200, 200, 200], "{transform}, column {x}");
        }
    }
}

/// Rough Pastels draws a loaded texture as its surface, and Scaling, Relief, Light Direction and
/// Invert act on it as on the built-in ones.
#[test]
fn rough_pastels_draws_a_loaded_texture_as_its_surface() {
    let w = 64;
    let mid = grey(150);
    let rings = stored(12, 10, |x, y| {
        let v = ((x as f64 - 5.5).hypot(y as f64 - 4.5) * 0.9).sin().abs();
        let g = (v * 255.0).round() as u8;
        [g, g, g, 255]
    });
    let run = |mut p: serde_json::Value| {
        p["strokeLength"] = json!(0);
        let mut d = flat(w, mid);
        fx("artistic.roughPastels", p).apply(&mut d, w, w, &space(w, w));
        d
    };
    let relief = run(json!({"texture": "loaded", "textureImage": rings, "relief": 20}));
    assert_ne!(relief, flat(w, mid));
    for (_, builtin) in TEXTURES {
        assert_ne!(relief, run(json!({"texture": builtin, "relief": 20})), "{builtin}");
    }
    for (key, value) in [("invert", json!(true)), ("scaling", json!(200)), ("lightDirection", json!("bottomRight")), ("relief", json!(5))] {
        let mut p = json!({"texture": "loaded", "textureImage": rings, "relief": 20});
        p[key] = value;
        assert_ne!(run(p), relief, "{key}");
    }
    // Without relief there is no surface to see: every pixel takes two fifths of the pastel's contrast.
    assert_eq!(run(json!({"texture": "loaded", "textureImage": rings, "relief": 0})), flat(w, grey(156)));
    let parsed = fx("artistic.roughPastels", json!({"texture": "Loaded", "textureImage": rings}));
    assert!(matches!(parsed, PixelFx::RoughPastels { texture: Texture::Loaded(_), .. }), "{parsed:?}");
    // Without a stored texture, or with one that isn't, Loaded draws Canvas.
    for p in [json!({"texture": "loaded"}), json!({"texture": "loaded", "textureImage": "not a texture"})] {
        assert_eq!(fx("artistic.roughPastels", p), fx("artistic.roughPastels", json!({})));
    }
}

/// The Texture filters' patterns lie in document space around the object's centre: the same at
/// twice the resolution, and moving with the object.
#[test]
fn texture_patterns_follow_the_object_at_any_resolution() {
    let (w, h) = (48, 48);
    let art = |x: f64, y: f64| -> [u8; 4] {
        if (8.0..40.0).contains(&x) && (8.0..40.0).contains(&y) { [(x * 5.0) as u8, (y * 5.0) as u8, 120, 255] } else { [0; 4] }
    };
    for (id, p) in [
        ("texture.craquelure", json!({"crackSpacing": 8})),
        ("texture.grain", json!({"grainType": "enlarged"})),
        ("texture.mosaicTiles", json!({"tileSize": 8, "groutWidth": 2})),
        ("texture.patchwork", json!({"squareSize": 6})),
        ("texture.stainedGlass", json!({"cellSize": 8, "borderThickness": 2})),
        ("texture.texturizer", json!({"texture": "sandstone", "relief": 10})),
    ] {
        let f = fx(id, p);
        let mut one = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut one, w, h, &space(w, h));
        let mut two = image(2 * w, 2 * h, |x, y| art((x as f64 + 0.5) / 2.0, (y as f64 + 0.5) / 2.0));
        let fine = PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) };
        f.apply(&mut two, 2 * w, 2 * h, &fine);
        let down = image(w, h, |x, y| {
            let q = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| at(&two, 2 * w, 2 * x + dx, 2 * y + dy));
            std::array::from_fn(|c| (q.iter().map(|p| u32::from(p[c])).sum::<u32>() / 4) as u8)
        });
        let diff = one.iter().zip(&down).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / one.len() as f64;
        assert!(diff < 12.0, "{id}: {diff}");
        let moved = PixelSpace { to_doc: Affine::translate((7.0, 3.0)), center: Point::new(31.0, 27.0), ..space(w, h) };
        let mut shifted = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut shifted, w, h, &moved);
        assert_eq!(shifted, one, "{id}");
    }
}

#[test]
fn distort_params_take_defaults_and_stay_in_range() {
    let basis = Affine::IDENTITY;
    assert_eq!(fx("distort.diffuseGlow", json!({})), PixelFx::DiffuseGlow { graininess: 6.0, glow: 10.0, clear: 15.0 });
    assert_eq!(
        fx("distort.diffuseGlow", json!({"graininess": 1e9, "glowAmount": -3, "clearAmount": "x"})),
        PixelFx::DiffuseGlow { graininess: 10.0, glow: 0.0, clear: 15.0 }
    );
    assert_eq!(
        fx("distort.glass", json!({})),
        PixelFx::Glass { distortion: 5.0, smoothness: 3.0, texture: GlassTexture::Frosted, scaling: 1.0, invert: false, basis }
    );
    assert_eq!(
        fx("distort.glass", json!({"distortion": 1e308, "smoothness": 0, "texture": "TINYLENS", "scaling": 1, "invert": true})),
        PixelFx::Glass { distortion: 20.0, smoothness: 1.0, texture: GlassTexture::TinyLens, scaling: 0.5, invert: true, basis }
    );
    assert_eq!(fx("distort.glass", json!({"texture": "bubbles"})), fx("distort.glass", json!({})));
    assert_eq!(fx("distort.oceanRipple", json!({})), PixelFx::OceanRipple { size: 9.0, magnitude: 9.0, basis });
    assert_eq!(
        fx("distort.oceanRipple", json!({"rippleSize": 99, "rippleMagnitude": -1})),
        PixelFx::OceanRipple { size: 15.0, magnitude: 0.0, basis }
    );
    // The object keeps its bounds; its colors come from as far as the longest shift.
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    for id in ["distort.glass", "distort.oceanRipple", "distort.diffuseGlow"] {
        assert_eq!(fx(id, json!({"distortion": 20, "rippleMagnitude": 20, "glowAmount": 20})).outset(b), 0.0, "{id}");
    }
    assert_eq!(fx("distort.glass", json!({"distortion": 20})).reach(1.0), Some(60.0));
}

/// Vertical stripes 5 points wide (out of step with every glass surface), alternately light and
/// dark, over the whole raster.
fn stripes(w: usize, h: usize) -> Vec<u8> {
    image(w, h, |x, _| if (x / 5) % 2 == 0 { [230, 200, 60, 255] } else { [20, 40, 120, 255] })
}

#[test]
fn glass_bends_the_image_by_its_texture() {
    let (w, h) = (48, 40);
    let src = stripes(w, h);
    let run = |p: serde_json::Value| {
        let mut d = src.clone();
        fx("distort.glass", p).apply(&mut d, w, h, &space(w, h));
        d
    };
    // No distortion, no change.
    assert_eq!(run(json!({"distortion": 0})), src);
    let mut seen = vec![];
    for (_, texture) in GLASS_TEXTURES {
        let bent = run(json!({"texture": texture, "distortion": 12}));
        assert_ne!(bent, src, "{texture}");
        assert!(!seen.contains(&bent), "{texture} differs from the other textures");
        assert_ne!(run(json!({"texture": texture, "distortion": 12, "invert": true})), bent, "{texture} inverted");
        // A color moves; none is invented, up to the image's border.
        let invented = bent.as_chunks::<4>().0.iter().find(|p| !src.as_chunks::<4>().0.contains(p));
        assert_eq!(invented, None, "{texture} draws the stripes' colors only");
        seen.push(bent);
    }
    // Smoother glass bends the stripes differently (more gently).
    assert_ne!(run(json!({"distortion": 12, "smoothness": 15})), run(json!({"distortion": 12, "smoothness": 1})));
}

/// The stored form of a `w` × `h` texture whose straight RGBA pixels `f` gives.
fn stored(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> String {
    LoadedTexture::from_rgba(w as u32, h as u32, &image(w, h, f)).and_then(|t| t.to_stored()).unwrap()
}

#[test]
fn a_loaded_texture_is_its_gray_over_middle_gray() {
    let t = stored(3, 1, |x, _| [[255, 255, 255, 255], [0, 0, 0, 0], [255, 0, 0, 255]][x]);
    let loaded = texture(&t).unwrap();
    assert_eq!(loaded.size(), (3, 1));
    assert_eq!(texture(&t), Some(loaded.clone()), "read again from the cache");
    // A white pixel is 1 high, a transparent one is middle gray and a red one is its luma. Heights
    // between pixel centers are interpolated, and the image repeats: x = -1 is the first pixel's
    // center, and x = 2 is the same pixel again.
    let h = |x: f64| loaded.height(Point::new(x, 0.0));
    assert_eq!(h(-1.0), 1.0);
    assert_eq!(h(0.0), 128.0 / 255.0);
    assert_eq!(h(1.0), 76.0 / 255.0);
    assert_eq!(h(2.0), 1.0);
    assert_eq!(h(-0.5), 0.5 * (1.0 + 128.0 / 255.0));
    assert!(LoadedTexture::from_rgba(0, 4, &[]).is_none() && LoadedTexture::from_rgba(2, 2, &[0; 12]).is_none());
    assert!(texture("not base64!").is_none() && texture("aGVsbG8=").is_none(), "base64 of a PNG only");
}

/// A stored texture longer than the codec's default 2^18-pixel side still reads back.
#[test]
fn a_stored_texture_longer_than_the_codec_default_side_reads_back() {
    let t = LoadedTexture::from_rgba(262_145, 1, &vec![128; 262_145 * 4]).and_then(|t| t.to_stored()).unwrap();
    let loaded = texture(&t).unwrap();
    assert_eq!(loaded.size(), (262_145, 1));
}

#[test]
fn glass_bends_the_image_by_a_loaded_texture() {
    let (w, h) = (48, 40);
    let src = stripes(w, h);
    let run = |p: serde_json::Value| {
        let mut d = src.clone();
        fx("distort.glass", p).apply(&mut d, w, h, &space(w, h));
        d
    };
    // Rings around the texture's center, 9 × 7 pixels, repeated.
    let rings = stored(9, 7, |x, y| grey((((x as f64 - 4.0).hypot(y as f64 - 3.0) * 60.0) as u32 % 256) as u8));
    let loaded = json!({"texture": "loaded", "textureImage": rings, "distortion": 12});
    let bent = run(loaded.clone());
    assert_ne!(bent, src);
    for (_, texture) in GLASS_TEXTURES {
        assert_ne!(bent, run(json!({"texture": texture, "distortion": 12})), "differs from {texture}");
    }
    assert_ne!(run(json!({"texture": "loaded", "textureImage": rings, "distortion": 12, "invert": true})), bent, "inverted");
    assert_ne!(run(json!({"texture": "loaded", "textureImage": rings, "distortion": 12, "scaling": 200})), bent, "scaled");
    let invented = bent.as_chunks::<4>().0.iter().find(|p| !src.as_chunks::<4>().0.contains(p));
    assert_eq!(invented, None, "the stripes' colors only");
    assert_eq!(run(json!({"texture": "loaded", "textureImage": rings, "distortion": 0})), src, "no distortion, no change");
    // A flat texture bends nothing, whatever its gray; so does a transparent one (middle gray).
    for flat in [grey(0), grey(200), [0, 0, 0, 0]] {
        assert_eq!(run(json!({"texture": "loaded", "textureImage": stored(5, 5, |_, _| flat), "distortion": 20})), src, "{flat:?}");
    }
    // The image is kept but not used with a built-in texture; without one, "loaded" is Frosted.
    assert_eq!(run(json!({"texture": "blocks", "textureImage": rings, "distortion": 12})), run(json!({"texture": "blocks", "distortion": 12})));
    assert_eq!(fx("distort.glass", json!({"texture": "loaded"})), fx("distort.glass", json!({})));
    assert_eq!(fx("distort.glass", json!({"texture": "LOADED", "textureImage": "not a texture"})), fx("distort.glass", json!({})));
    assert_eq!(
        fx("distort.glass", loaded),
        PixelFx::Glass {
            distortion: 12.0,
            smoothness: 3.0,
            texture: GlassTexture::Loaded(texture(&rings).unwrap()),
            scaling: 1.0,
            invert: false,
            basis: Affine::IDENTITY,
        }
    );
}

#[test]
fn ocean_ripple_moves_content_no_farther_than_its_magnitude() {
    let (w, h) = (64, 32);
    // The left half white, the right half black.
    let src = image(w, h, |x, _| grey(if x < 32 { 255 } else { 0 }));
    let mut d = src.clone();
    fx("distort.oceanRipple", json!({"rippleMagnitude": 0})).apply(&mut d, w, h, &space(w, h));
    assert_eq!(d, src, "no magnitude, no ripples");
    let f = fx("distort.oceanRipple", json!({"rippleSize": 6, "rippleMagnitude": 8}));
    let most = f.reach(1.0).unwrap();
    assert!(most < 16.0, "{most}");
    let mut d = src.clone();
    f.apply(&mut d, w, h, &space(w, h));
    assert_ne!(d, src);
    // Farther from the edge between them nothing changes, up to the raster's border.
    for (x, y) in (0..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
        let to_edge = (x as f64 + 0.5 - 32.0).abs();
        if to_edge > most + 1.0 {
            assert_eq!(at(&d, w, x, y), at(&src, w, x, y), "({x}, {y}) is {to_edge} from the edge, past {most}");
        }
    }
    // The edge wanders: some rows hold more white than others.
    let ends: Vec<usize> = (0..h).map(|y| (0..w).filter(|x| at(&d, w, *x, y)[0] > 127).count()).collect();
    assert!(ends.iter().min() != ends.iter().max(), "{ends:?}");
}

#[test]
fn diffuse_glow_whitens_the_highlights_and_sprinkles_grain() {
    let (w, h) = (96, 96);
    // Dark on the left, light on the right, a transparent margin round them.
    let src = image(w, h, |x, y| {
        if !(4..92).contains(&x) || !(4..92).contains(&y) {
            [0; 4]
        } else if x < 48 {
            [30, 30, 60, 255]
        } else {
            [200, 190, 170, 255]
        }
    });
    let run = |p: serde_json::Value| {
        let mut d = src.clone();
        fx("distort.diffuseGlow", p).apply(&mut d, w, h, &space(w, h));
        d
    };
    let clean = run(json!({"graininess": 0}));
    // Transparency stays; the shadows stay clear; the highlights glow.
    for (a, b) in clean.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3]);
    }
    assert_eq!(at(&clean, w, 26, 48), at(&src, w, 26, 48));
    let (lit, before) = (at(&clean, w, 70, 48), at(&src, w, 70, 48));
    assert!((0..3).all(|c| lit[c] > before[c]), "{lit:?} brighter than {before:?}");
    // More Clear Amount leaves more of the image clear of glow.
    assert!(at(&run(json!({"graininess": 0, "clearAmount": 20})), w, 70, 48)[0] < lit[0]);
    assert_eq!(run(json!({"graininess": 0, "glowAmount": 0})), src);
    // Grain: lighter specks, in the shadows too.
    let grainy = run(json!({"graininess": 10}));
    let specks = (22..30).flat_map(|x| (30..66).map(move |y| (x, y))).filter(|(x, y)| at(&grainy, w, *x, *y)[0] > 40).count();
    assert!(specks > 10, "{specks} light specks in the shadows");
}

#[test]
fn distort_patterns_follow_the_object_at_any_resolution() {
    let (w, h) = (48, 48);
    let art = |x: f64, y: f64| -> [u8; 4] {
        if (8.0..40.0).contains(&x) && (8.0..40.0).contains(&y) { [(x * 5.0) as u8, (y * 5.0) as u8, 120, 255] } else { [0; 4] }
    };
    for (id, p) in [
        ("distort.diffuseGlow", json!({"clearAmount": 5})),
        ("distort.glass", json!({"texture": "blocks", "distortion": 8})),
        ("distort.oceanRipple", json!({"rippleMagnitude": 12})),
    ] {
        let f = fx(id, p);
        let mut one = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut one, w, h, &space(w, h));
        let mut two = image(2 * w, 2 * h, |x, y| art((x as f64 + 0.5) / 2.0, (y as f64 + 0.5) / 2.0));
        let fine = PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) };
        f.apply(&mut two, 2 * w, 2 * h, &fine);
        let down = image(w, h, |x, y| {
            let q = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| at(&two, 2 * w, 2 * x + dx, 2 * y + dy));
            std::array::from_fn(|c| (q.iter().map(|p| u32::from(p[c])).sum::<u32>() / 4) as u8)
        });
        let diff = one.iter().zip(&down).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / one.len() as f64;
        assert!(diff < 12.0, "{id}: {diff}");
        let moved = PixelSpace { to_doc: Affine::translate((7.0, 3.0)), center: Point::new(31.0, 27.0), ..space(w, h) };
        let mut shifted = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut shifted, w, h, &moved);
        assert_eq!(shifted, one, "{id}");
    }
}

/// The Brush Strokes effect ids.
fn brush_strokes() -> impl Iterator<Item = &'static str> {
    PIXEL_EFFECTS.into_iter().filter(|id| id.starts_with("brushStrokes."))
}

#[test]
fn brush_strokes_params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("brushStrokes.accentedEdges", json!({})), PixelFx::AccentedEdges { width: 2.0, brightness: 38.0, smoothness: 5.0 });
    assert_eq!(
        fx("brushStrokes.accentedEdges", json!({"edgeWidth": 99, "edgeBrightness": -1, "smoothness": "x"})),
        PixelFx::AccentedEdges { width: 14.0, brightness: 0.0, smoothness: 5.0 }
    );
    assert_eq!(
        fx("brushStrokes.angledStrokes", json!({})),
        PixelFx::AngledStrokes { balance: 50.0, length: 15.0, sharpness: 3.0, basis: Affine::IDENTITY }
    );
    assert_eq!(
        fx("brushStrokes.angledStrokes", json!({"directionBalance": 1e308, "strokeLength": 0, "sharpness": 11})),
        PixelFx::AngledStrokes { balance: 100.0, length: 3.0, sharpness: 10.0, basis: Affine::IDENTITY }
    );
    let crosshatch = |length, sharpness, strength| PixelFx::Crosshatch { length, sharpness, strength, basis: Affine::IDENTITY };
    assert_eq!(fx("brushStrokes.crosshatch", json!({})), crosshatch(9.0, 6.0, 1));
    assert_eq!(fx("brushStrokes.crosshatch", json!({"strokeLength": 51, "sharpness": -1, "strength": 2.6})), crosshatch(50.0, 0.0, 3));
    assert_eq!(fx("brushStrokes.crosshatch", json!({"strength": -7})), crosshatch(9.0, 6.0, 1));
    let basis = Affine::IDENTITY;
    assert_eq!(fx("brushStrokes.darkStrokes", json!({})), PixelFx::DarkStrokes { balance: 5.0, black: 6.0, white: 2.0, basis });
    assert_eq!(
        fx("brushStrokes.darkStrokes", json!({"balance": 11, "blackIntensity": -1, "whiteIntensity": 1e9})),
        PixelFx::DarkStrokes { balance: 10.0, black: 0.0, white: 10.0, basis }
    );
    assert_eq!(fx("brushStrokes.inkOutlines", json!({})), PixelFx::InkOutlines { length: 4.0, dark: 20.0, light: 10.0, basis });
    assert_eq!(
        fx("brushStrokes.inkOutlines", json!({"strokeLength": 0, "darkIntensity": 51, "lightIntensity": -5})),
        PixelFx::InkOutlines { length: 1.0, dark: 50.0, light: 0.0, basis }
    );
    assert_eq!(fx("brushStrokes.spatter", json!({})), PixelFx::Spatter { radius: 10.0, smoothness: 5.0 });
    assert_eq!(fx("brushStrokes.spatter", json!({"sprayRadius": 26, "smoothness": 0})), PixelFx::Spatter { radius: 25.0, smoothness: 1.0 });
    assert_eq!(
        fx("brushStrokes.sprayedStrokes", json!({})),
        PixelFx::SprayedStrokes { length: 12.0, radius: 7.0, direction: StrokeDirection::RightDiagonal }
    );
    assert_eq!(
        fx("brushStrokes.sprayedStrokes", json!({"strokeLength": -1, "sprayRadius": 1e308, "strokeDirection": "VERTICAL"})),
        PixelFx::SprayedStrokes { length: 0.0, radius: 25.0, direction: StrokeDirection::Vertical }
    );
    assert_eq!(fx("brushStrokes.sprayedStrokes", json!({"strokeDirection": "diagonal"})), fx("brushStrokes.sprayedStrokes", json!({})));
    assert_eq!(fx("brushStrokes.sumiE", json!({})), PixelFx::SumiE { width: 10.0, pressure: 2.0, contrast: 16.0, basis });
    assert_eq!(
        fx("brushStrokes.sumiE", json!({"strokeWidth": 2, "strokePressure": 16, "contrast": -1})),
        PixelFx::SumiE { width: 3.0, pressure: 15.0, contrast: 0.0, basis }
    );
    brush_strokes_outsets();
}

fn brush_strokes_outsets() {
    // Every filter keeps the object's shape. The ones that turn a share of the object black or
    // white look at the whole object.
    let b = Rect::new(0.0, 0.0, 100.0, 50.0);
    for id in brush_strokes() {
        let f = fx(id, json!({}));
        assert_eq!(f.outset(b), 0.0, "{id}");
        let whole = ["brushStrokes.darkStrokes", "brushStrokes.inkOutlines", "brushStrokes.sumiE"].contains(&id);
        assert_eq!(f.reach(1.0).is_none(), whole, "{id}");
        assert!(f.reach(1.0).is_none_or(|r| r > 0.0), "{id}");
        // Within the shape, the strokes and the spray carry colors along.
        assert!(f.carries(b, 1.0) > 1.0, "{id}: {}", f.carries(b, 1.0));
    }
}

/// A light square in a darker ground with a ramp across it, over the whole raster: edges,
/// shadows and highlights for the strokes to work on.
fn scene(w: usize, h: usize) -> Vec<u8> {
    image(w, h, |x, y| if (12..36).contains(&x) && (12..36).contains(&y) { [235, 220, 190, 255] } else { [(30 + x) as u8, 40, 90, 255] })
}

/// `src` (`w` × `h`) through effect `id` with parameters `p`.
fn run_fx(src: &[u8], w: usize, h: usize, id: &str, p: serde_json::Value) -> Vec<u8> {
    let mut d = src.to_vec();
    fx(id, p).apply(&mut d, w, h, &space(w, h));
    d
}

#[test]
fn brush_strokes_each_repaint_the_art_their_own_way() {
    let (w, h) = (48, 48);
    let src = scene(w, h);
    let mut seen: Vec<(&str, Vec<u8>)> = vec![];
    for id in brush_strokes() {
        let d = run_fx(&src, w, h, id, json!({}));
        assert_ne!(d, src, "{id} changes the art");
        for (other, o) in &seen {
            assert_ne!(&d, o, "{id} differs from {other}");
        }
        seen.push((id, d));
    }
    assert_eq!(seen.len(), 8);
    // Each stroke direction paints its own way.
    let mut ways: Vec<Vec<u8>> = vec![];
    for (_, way) in STROKE_DIRECTIONS {
        let d = run_fx(&src, w, h, "brushStrokes.sprayedStrokes", json!({"strokeDirection": way}));
        assert!(!ways.contains(&d), "{way} differs from the other directions");
        ways.push(d);
    }
    // Every option shows.
    for (id, a, b) in [
        ("brushStrokes.accentedEdges", json!({"edgeWidth": 1}), json!({"edgeWidth": 14})),
        ("brushStrokes.accentedEdges", json!({"smoothness": 1}), json!({"smoothness": 15})),
        ("brushStrokes.angledStrokes", json!({"directionBalance": 0}), json!({"directionBalance": 100})),
        ("brushStrokes.angledStrokes", json!({"strokeLength": 3}), json!({"strokeLength": 50})),
        ("brushStrokes.angledStrokes", json!({"sharpness": 0}), json!({"sharpness": 10})),
        ("brushStrokes.crosshatch", json!({"strokeLength": 3}), json!({"strokeLength": 50})),
        ("brushStrokes.crosshatch", json!({"sharpness": 0}), json!({"sharpness": 20})),
        ("brushStrokes.crosshatch", json!({"strength": 1}), json!({"strength": 3})),
        ("brushStrokes.darkStrokes", json!({"balance": 0}), json!({"balance": 10})),
        ("brushStrokes.darkStrokes", json!({"blackIntensity": 0}), json!({"blackIntensity": 10})),
        ("brushStrokes.darkStrokes", json!({"whiteIntensity": 0}), json!({"whiteIntensity": 10})),
        ("brushStrokes.inkOutlines", json!({"strokeLength": 1}), json!({"strokeLength": 50})),
        ("brushStrokes.inkOutlines", json!({"darkIntensity": 0}), json!({"darkIntensity": 50})),
        ("brushStrokes.inkOutlines", json!({"lightIntensity": 0}), json!({"lightIntensity": 50})),
        ("brushStrokes.spatter", json!({"sprayRadius": 5}), json!({"sprayRadius": 25})),
        ("brushStrokes.spatter", json!({"smoothness": 1}), json!({"smoothness": 15})),
        ("brushStrokes.sprayedStrokes", json!({"strokeLength": 0}), json!({"strokeLength": 20})),
        ("brushStrokes.sprayedStrokes", json!({"sprayRadius": 0}), json!({"sprayRadius": 25})),
        // At contrast 0 the scene's dark ground stays light enough to show the outlines on it.
        ("brushStrokes.sumiE", json!({"strokeWidth": 3, "contrast": 0}), json!({"strokeWidth": 15, "contrast": 0})),
        ("brushStrokes.sumiE", json!({"strokePressure": 0, "contrast": 0}), json!({"strokePressure": 15, "contrast": 0})),
        ("brushStrokes.sumiE", json!({"contrast": 0}), json!({"contrast": 40})),
    ] {
        assert_ne!(run_fx(&src, w, h, id, a.clone()), run_fx(&src, w, h, id, b.clone()), "{id}: {a} and {b}");
    }
}

/// The mean of the colour channels over columns `xs` and rows `ys` (0..255).
fn mean_tone(d: &[u8], w: usize, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>) -> f64 {
    let px: Vec<[u8; 4]> = ys.flat_map(|y| xs.clone().map(move |x| (x, y))).map(|(x, y)| at(d, w, x, y)).collect();
    px.iter().map(|p| f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2])).sum::<f64>() / (3.0 * px.len().max(1) as f64)
}

/// Dark on the left, light on the right, opaque over the whole raster.
fn halves(w: usize, h: usize) -> Vec<u8> {
    image(w, h, |x, _| if x < w / 2 { [50, 60, 100, 255] } else { [210, 200, 180, 255] })
}

#[test]
fn accented_edges_draw_chalk_or_ink_on_the_edges_only() {
    let (w, h) = (48, 48);
    // The halves inside a transparent margin.
    let both = halves(w, h);
    let src = image(w, h, |x, y| if (4..44).contains(&x) && (4..44).contains(&y) { at(&both, w, x, y) } else { [0; 4] });
    let chalk = run_fx(&src, w, h, "brushStrokes.accentedEdges", json!({"edgeBrightness": 50}));
    let ink = run_fx(&src, w, h, "brushStrokes.accentedEdges", json!({"edgeBrightness": 0}));
    let sum = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    // Along the edge between the halves: white chalk on the dark side, black ink on the light.
    assert!(sum(at(&chalk, w, 23, 24)) > sum(at(&src, w, 23, 24)) + 150, "{:?}", at(&chalk, w, 23, 24));
    assert!(sum(at(&ink, w, 24, 24)) + 150 < sum(at(&src, w, 24, 24)), "{:?}", at(&ink, w, 24, 24));
    // Away from the edges nothing changes, and the object keeps its shape.
    for (x, y) in [(13, 24), (34, 24), (13, 13)] {
        assert_eq!(at(&chalk, w, x, y), at(&src, w, x, y), "({x}, {y})");
    }
    for (a, b) in chalk.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3]);
    }
}

#[test]
fn dark_and_ink_strokes_darken_the_shadows_and_sumi_e_inks_them_black() {
    let (w, h) = (64, 48);
    let src = halves(w, h);
    let (shadow, light) = (8..24, 40..56);
    let tone = |d: &[u8], xs: std::ops::Range<usize>| mean_tone(d, w, xs, 8..40);
    let dark = run_fx(&src, w, h, "brushStrokes.darkStrokes", json!({}));
    assert!(tone(&dark, shadow.clone()) < 1.0, "black in the shadows");
    assert!(tone(&dark, light.clone()) > tone(&src, light.clone()) + 20.0, "the light turns lighter");
    let ink = run_fx(&src, w, h, "brushStrokes.inkOutlines", json!({}));
    assert!(tone(&ink, shadow.clone()) < 1.0, "black in the shadows");
    // The outline along the edge is darker than the light side around it.
    assert!(tone(&ink, 32..34) + 40.0 < tone(&ink, light.clone()), "an ink outline along the edge");
    let sumi = run_fx(&src, w, h, "brushStrokes.sumiE", json!({}));
    assert!(tone(&sumi, shadow.clone()) < 1.0, "rich blacks: {}", tone(&sumi, shadow.clone()));
    assert!(tone(&sumi, 50..56) > 150.0, "the light stays light: {}", tone(&sumi, 50..56));
}

#[test]
fn sumi_e_keeps_the_shape_and_the_hues() {
    let (w, h) = (48, 48);
    // A strong yellow square and a dark blue one in a transparent margin.
    let src = image(w, h, |x, y| match (x, y) {
        (8..24, 8..40) => [230, 200, 40, 255],
        (24..40, 8..40) => [30, 40, 120, 255],
        _ => [0; 4],
    });
    let d = run_fx(&src, w, h, "brushStrokes.sumiE", json!({"contrast": 40, "strokePressure": 15}));
    // Transparency stays transparent and the coverage stays as it was: no fringe.
    for (a, b) in d.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3]);
        if b[3] == 0 {
            assert_eq!(*a, [0; 4]);
        }
    }
    // The yellow stays yellow, no more saturated than it was.
    let sat = |p: [u8; 4]| {
        let (hi, lo) = (p[..3].iter().max().copied().unwrap(), p[..3].iter().min().copied().unwrap());
        f64::from(hi - lo) / f64::from(hi.max(1))
    };
    let y = at(&d, w, 12, 24);
    assert!(y[0] > y[2] + 80 && y[1] > y[2] + 80, "{y:?}");
    assert!(sat(y) <= sat([230, 200, 40, 255]) + 0.02, "{y:?}");
    // The dark blue is inked black.
    assert_eq!(at(&d, w, 34, 24), grey(0));
}

#[test]
fn sprayed_strokes_scatter_along_their_direction() {
    let (w, h) = (48, 48);
    // A white line two pixels thick across black.
    let src = image(w, h, |_, y| if (23..25).contains(&y) { grey(255) } else { grey(0) });
    let far = |d: &[u8]| mean_tone(d, w, 12..36, 0..20) + mean_tone(d, w, 12..36, 28..48);
    let run = |way: &str| run_fx(&src, w, h, "brushStrokes.sprayedStrokes", json!({"sprayRadius": 10, "strokeDirection": way}));
    let (along, across, diagonal) = (run("horizontal"), run("vertical"), run("rightDiagonal"));
    assert!(far(&along) < 1e-9, "strokes along the line stay near it: {}", far(&along));
    assert!(far(&across) > 1.0 && far(&diagonal) > 1.0, "strokes across it spread it: {} {}", far(&across), far(&diagonal));
}

#[test]
fn spatter_scatters_content_no_farther_than_its_radius() {
    let (w, h) = (64, 32);
    // The left half white, the right half black.
    let src = image(w, h, |x, _| if x < 32 { grey(255) } else { grey(0) });
    assert_eq!(run_fx(&src, w, h, "brushStrokes.spatter", json!({"sprayRadius": 0})), src, "no radius, no spatter");
    let f = fx("brushStrokes.spatter", json!({"sprayRadius": 15}));
    let most = f.reach(1.0).unwrap();
    let d = run_fx(&src, w, h, "brushStrokes.spatter", json!({"sprayRadius": 15}));
    assert_ne!(d, src);
    let inside = |v: usize, n: usize| (v as f64 + 0.5).min(n as f64 - v as f64 - 0.5) > most + 1.0;
    for y in (0..h).filter(|y| inside(*y, h)) {
        for x in (0..w).filter(|x| inside(*x, w) && (*x as f64 + 0.5 - 32.0).abs() > most + 1.0) {
            assert_eq!(at(&d, w, x, y), at(&src, w, x, y), "({x}, {y})");
        }
    }
    // The edge is spattered: white specks past it and holes before it.
    let past = (33..36).flat_map(|x| (8..24).map(move |y| (x, y))).filter(|(x, y)| at(&d, w, *x, *y)[0] > 127).count();
    let holes = (28..31).flat_map(|x| (8..24).map(move |y| (x, y))).filter(|(x, y)| at(&d, w, *x, *y)[0] < 128).count();
    assert!(past > 0 && holes > 0, "{past} specks past the edge, {holes} holes before it");
}

#[test]
fn brush_strokes_look_no_farther_than_their_reach() {
    let (w, h) = (200, 24);
    let base = image(w, h, |x, y| [(x * 7 % 256) as u8, (y * 11 % 256) as u8, 120, 255]);
    let cases = brush_strokes().map(|id| (id, json!({}))).chain([
        ("brushStrokes.accentedEdges", json!({"edgeWidth": 14, "smoothness": 15})),
        ("brushStrokes.angledStrokes", json!({"strokeLength": 50})),
        ("brushStrokes.crosshatch", json!({"strokeLength": 50, "strength": 3})),
        ("brushStrokes.spatter", json!({"sprayRadius": 25, "smoothness": 15})),
        ("brushStrokes.sprayedStrokes", json!({"strokeLength": 20, "sprayRadius": 25, "strokeDirection": "horizontal"})),
    ]);
    for (id, p) in cases {
        // The filters that stretch the tones look at the whole object.
        let Some(reach) = fx(id, p.clone()).reach(1.0) else { continue };
        // Everything from `cut` on differs; the pixels left of 20 can't tell.
        let cut = 20 + reach.ceil() as usize + 1;
        assert!(cut < w, "{id}");
        let other = image(w, h, |x, y| if x >= cut { [255 - (x * 5 % 256) as u8, 30, (y * 9 % 256) as u8, 200] } else { at(&base, w, x, y) });
        let (a, b) = (run_fx(&base, w, h, id, p.clone()), run_fx(&other, w, h, id, p.clone()));
        for (x, y) in (0..20).flat_map(|x| (0..h).map(move |y| (x, y))) {
            let (pa, pb) = (at(&a, w, x, y), at(&b, w, x, y));
            let most = pa.iter().zip(pb).map(|(u, v)| u.abs_diff(v)).max();
            assert!(most.is_some_and(|d| d <= 2), "{id} {p}: ({x}, {y}) {pa:?} vs {pb:?}, reach {reach}");
        }
    }
}

#[test]
fn brush_strokes_follow_the_object_at_any_resolution() {
    let (w, h) = (48, 48);
    let art = |x: f64, y: f64| -> [u8; 4] {
        if (8.0..40.0).contains(&x) && (8.0..40.0).contains(&y) { [(x * 5.0) as u8, (y * 5.0) as u8, 120, 255] } else { [0; 4] }
    };
    for id in brush_strokes() {
        let f = fx(id, json!({}));
        let mut one = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut one, w, h, &space(w, h));
        let mut two = image(2 * w, 2 * h, |x, y| art((x as f64 + 0.5) / 2.0, (y as f64 + 0.5) / 2.0));
        let fine = PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) };
        f.apply(&mut two, 2 * w, 2 * h, &fine);
        let down = image(w, h, |x, y| {
            let q = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| at(&two, 2 * w, 2 * x + dx, 2 * y + dy));
            std::array::from_fn(|c| (q.iter().map(|p| u32::from(p[c])).sum::<u32>() / 4) as u8)
        });
        let diff = one.iter().zip(&down).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / one.len() as f64;
        assert!(diff < 12.0, "{id}: {diff}");
        let moved = PixelSpace { to_doc: Affine::translate((7.0, 3.0)), center: Point::new(31.0, 27.0), ..space(w, h) };
        let mut shifted = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
        f.apply(&mut shifted, w, h, &moved);
        assert_eq!(shifted, one, "{id}");
    }
}

/// Chalk & Charcoal of `p` over `w` × `h` pixels of `src`, laid out by `s`.
fn chalk_charcoal(p: serde_json::Value, src: &[u8], w: usize, h: usize, s: &PixelSpace) -> Vec<u8> {
    let mut out = src.to_vec();
    fx("sketch.chalkCharcoal", p).apply(&mut out, w, h, s);
    out
}

#[test]
fn chalk_charcoal_params_take_defaults_and_stay_in_range() {
    let basis = Affine::IDENTITY;
    assert_eq!(fx("sketch.chalkCharcoal", json!({})), PixelFx::ChalkCharcoal { chalk: 6.0, charcoal: 6.0, pressure: 1.0, basis });
    assert_eq!(
        fx("sketch.chalkCharcoal", json!({"chalkArea": 1e9, "charcoalArea": -2, "strokePressure": 99})),
        PixelFx::ChalkCharcoal { chalk: 20.0, charcoal: 0.0, pressure: 5.0, basis }
    );
    let doc = crate::effect_info("sketch.chalkCharcoal").unwrap().params;
    assert!(doc.contains("chalkArea") && doc.contains("charcoalArea") && doc.contains("strokePressure"), "{doc}");
    let f = fx("sketch.chalkCharcoal", json!({"strokePressure": 5}));
    assert_eq!(f.outset(Rect::new(0.0, 0.0, 100.0, 50.0)), 0.0);
    assert_eq!(f.reach(1.0), None, "its tones are stretched over the whole object");
}

#[test]
fn chalk_charcoal_draws_in_black_and_white_only() {
    let (w, h) = (48, 48);
    let src = image(w, h, |x, y| {
        let c = [[230u8, 20, 20], [20, 200, 40], [30, 60, 220], [240, 220, 30]][(x / 12) % 4];
        let a: u16 = if y < 24 { 255 } else { 128 };
        [c[0], c[1], c[2]].map(|v| (u16::from(v) * a / 255) as u8).into_iter().chain([a as u8]).collect::<Vec<_>>().try_into().unwrap()
    });
    let out = chalk_charcoal(json!({"chalkArea": 12, "charcoalArea": 12, "strokePressure": 4}), &src, w, h, &space(w, h));
    for (p, q) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(p[3], q[3], "coverage kept");
        if p[3] == 0 {
            continue;
        }
        assert_eq!(p[0], p[1]);
        assert_eq!(p[1], p[2]);
    }
    assert_ne!(out, src);
}

/// Halftone Pattern of `p` over `w` × `h` pixels of `src`, laid out by `s`.
fn halftone(p: serde_json::Value, src: &[u8], w: usize, h: usize, s: &PixelSpace) -> Vec<u8> {
    let mut out = src.to_vec();
    fx("sketch.halftonePattern", p).apply(&mut out, w, h, s);
    out
}

/// Torn Edges of `p` over `w` × `h` pixels of `src`, laid out by `s`.
fn torn(p: serde_json::Value, src: &[u8], w: usize, h: usize, s: &PixelSpace) -> Vec<u8> {
    let mut out = src.to_vec();
    fx("sketch.tornEdges", p).apply(&mut out, w, h, s);
    out
}

/// Water Paper of `p` over `w` × `h` pixels of `src`, laid out by `s`.
fn water_paper(p: serde_json::Value, src: &[u8], w: usize, h: usize, s: &PixelSpace) -> Vec<u8> {
    let mut out = src.to_vec();
    fx("sketch.waterPaper", p).apply(&mut out, w, h, s);
    out
}

/// The smallest period of `values` (their length when they don't repeat).
fn period(values: &[u8]) -> usize {
    (1..values.len()).find(|p| values.iter().zip(&values[*p..]).all(|(a, b)| a == b)).unwrap_or(values.len())
}

#[test]
fn graphic_pen_params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("sketch.graphicPen", json!({})), PixelFx::GraphicPen { length: 15.0, balance: 50.0, direction: StrokeDirection::RightDiagonal });
    assert_eq!(
        fx("sketch.graphicPen", json!({"strokeLength": 0, "lightDarkBalance": 200, "strokeDirection": "VERTICAL"})),
        PixelFx::GraphicPen { length: 1.0, balance: 100.0, direction: StrokeDirection::Vertical }
    );
    let doc = crate::effect_info("sketch.graphicPen").unwrap().params;
    assert!(doc.contains(r#""rightDiagonal"|"horizontal"|"leftDiagonal"|"vertical""#), "{doc}");
    let f = fx("sketch.graphicPen", json!({}));
    assert_eq!(f.outset(Rect::new(0.0, 0.0, 100.0, 50.0)), 0.0, "no ink beyond the object");
    assert_eq!(f.reach(1.0), None);
    assert_eq!(
        fx("sketch.graphicPen", json!({"strokeLength": 99})),
        PixelFx::GraphicPen { length: 15.0, balance: 50.0, direction: StrokeDirection::RightDiagonal }
    );
}

/// Graphic Pen on a mid-grey field draws both black ink and white paper.
#[test]
fn graphic_pen_draws_ink_and_paper_on_grey() {
    let (w, h) = (48, 48);
    let src = image(w, h, |_, _| grey(32));
    let mut out = src.clone();
    fx("sketch.graphicPen", json!({"strokeLength": 4, "lightDarkBalance": 50})).apply(&mut out, w, h, &space(w, h));
    let lumas: Vec<u8> = out.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
    let (min, max) = lumas.iter().fold((255u8, 0u8), |(lo, hi), l| (lo.min(*l), hi.max(*l)));
    assert!(min < 80 && max > 200, "min {min} max {max}");
    assert_ne!(out, src, "the filter should change the raster");
}

#[test]
fn halftone_pattern_params_take_defaults_and_stay_in_range() {
    let halftone = |size, contrast, kind| PixelFx::HalftonePattern { size, contrast, kind, basis: Affine::IDENTITY };
    assert_eq!(fx("sketch.halftonePattern", json!({})), halftone(1.0, 5.0, HalftonePattern::Dot));
    assert_eq!(fx("sketch.halftonePattern", json!({"size": 1e9, "contrast": -3, "patternType": "LINE"})), halftone(12.0, 0.0, HalftonePattern::Line));
    assert_eq!(
        fx("sketch.halftonePattern", json!({"size": 0, "contrast": 1e9, "patternType": "circle"})),
        halftone(1.0, 50.0, HalftonePattern::Circle)
    );
    for junk in [json!({"patternType": 2}), json!({"patternType": "nonsense"})] {
        assert_eq!(fx("sketch.halftonePattern", junk), fx("sketch.halftonePattern", json!({})));
    }
    let doc = crate::effect_info("sketch.halftonePattern").unwrap().params;
    let kinds: Vec<HalftonePattern> = HALFTONE_TYPES.iter().map(|(_, v)| HalftonePattern::parse(v)).collect();
    assert_eq!(kinds, [HalftonePattern::Circle, HalftonePattern::Dot, HalftonePattern::Line]);
    assert!(doc.contains(r#""circle"|"dot"|"line""#), "{doc}");
    let f = fx("sketch.halftonePattern", json!({"size": 12}));
    assert_eq!(f.outset(Rect::new(0.0, 0.0, 100.0, 50.0)), 0.0);
    assert_eq!(f.reach(1.0), None, "its tones are stretched over the whole object");
}

#[test]
fn note_paper_params_take_defaults_and_stay_in_range() {
    let basis = Affine::IDENTITY;
    assert_eq!(fx("sketch.notePaper", json!({})), PixelFx::NotePaper { balance: 25.0, graininess: 10.0, relief: 11.0, basis });
    assert_eq!(
        fx("sketch.notePaper", json!({"imageBalance": -1, "graininess": 20, "relief": 100})),
        PixelFx::NotePaper { balance: 0.0, graininess: 10.0, relief: 50.0, basis }
    );
    let doc = crate::effect_info("sketch.notePaper").unwrap().params;
    assert!(doc.contains("imageBalance") && doc.contains("graininess") && doc.contains("relief"), "{doc}");
    let f = fx("sketch.notePaper", json!({"relief": 12}));
    assert_eq!(f.outset(Rect::new(0.0, 0.0, 100.0, 50.0)), 0.0);
    assert_eq!(f.reach(1.0), None);
}

#[test]
fn water_paper_params_take_defaults_and_stay_in_range() {
    let basis = Affine::IDENTITY;
    assert_eq!(fx("sketch.waterPaper", json!({})), PixelFx::WaterPaper { fiber_length: 15.0, brightness: 60.0, contrast: 80.0, basis });
    assert_eq!(
        fx("sketch.waterPaper", json!({"fiberLength": 1, "brightness": -5, "contrast": 200})),
        PixelFx::WaterPaper { fiber_length: 3.0, brightness: 0.0, contrast: 100.0, basis }
    );
    let f = fx("sketch.waterPaper", json!({"fiberLength": 40}));
    assert_eq!(f.outset(Rect::new(0.0, 0.0, 100.0, 50.0)), 0.0, "no color beyond the object");
    assert_eq!(f.reach(1.0), None);
    let doc = crate::effect_info("sketch.waterPaper").unwrap().params;
    assert!(doc.contains("fiberLength") && doc.contains("brightness") && doc.contains("contrast"), "{doc}");
}

#[test]
fn water_paper_softens_and_textures_a_flat_fill_without_losing_coverage() {
    let (w, h) = (64, 64);
    let src = image(w, h, |_, _| [200, 80, 40, 255]);
    let out = water_paper(json!({"fiberLength": 20, "brightness": 50, "contrast": 40}), &src, w, h, &space(w, h));
    assert!(out.as_chunks::<4>().0.iter().filter(|p| p[3] > 200).count() > w * h / 2, "most of the fill stays visible");
    assert_ne!(out, src, "the wash changes pixels");
    let spread = |d: &[u8]| {
        let reds: Vec<u8> = d.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
        let (min, max) = (reds.iter().min().unwrap(), reds.iter().max().unwrap());
        max - min
    };
    assert!(spread(&out) > spread(&src) / 2, "fibers add tonal variation");
}

/// Line's rows repeat every 4 × Size + 2 points: as many pixels at 72 ppi, twice as many at 144 ppi.
#[test]
fn halftone_line_period_follows_the_size_at_any_resolution() {
    let p = json!({"size": 4, "contrast": 50, "patternType": "line"});
    let (w, h) = (48, 48);
    let out = halftone(p.clone(), &image(w, h, |_, _| grey(128)), w, h, &space(w, h));
    let column: Vec<u8> = (0..h).map(|y| at(&out, w, 0, y)[0]).collect();
    assert!(column.contains(&0) && column.contains(&255), "{column:?}");
    assert_eq!(period(&column), 18, "{column:?}");
    let fine = PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) };
    let out = halftone(p, &image(2 * w, 2 * h, |_, _| grey(128)), 2 * w, 2 * h, &fine);
    let column: Vec<u8> = (0..2 * h).map(|y| at(&out, 2 * w, 0, y)[0]).collect();
    assert_eq!(period(&column), 36, "{column:?}");
}

/// Circle draws rings round the object's centre, Line rows that don't change along them, and
/// Dot neither.
#[test]
fn halftone_pattern_type_changes_the_pattern() {
    let (w, h) = (64, 64);
    let src = image(w, h, |_, _| grey(100));
    // The centre on a pixel's centre: pixel (32 + dx, 32 + dy) lies at (dx, dy) from it.
    let s = PixelSpace { center: Point::new(32.5, 32.5), ..space(w, h) };
    let draw = |kind: &str| halftone(json!({"size": 8, "contrast": 50, "patternType": kind}), &src, w, h, &s);
    let (circle, dot, line) = (draw("circle"), draw("dot"), draw("line"));
    assert!(circle != dot && dot != line && line != circle);
    // Pixels at the same distance from the centre in different directions.
    let same_radius: [&[(i64, i64)]; 6] = [
        &[(5, 0), (3, 4), (-4, 3), (0, -5), (-3, -4)],
        &[(10, 0), (6, 8), (-8, -6), (0, 10)],
        &[(13, 0), (5, 12), (-12, 5), (0, -13)],
        &[(15, 0), (9, 12), (-12, 9)],
        &[(17, 0), (8, 15), (-15, -8)],
        &[(25, 0), (7, 24), (-15, 20), (-20, -15), (24, -7)],
    ];
    let value = |d: &[u8], (dx, dy): (i64, i64)| at(d, w, (32 + dx) as usize, (32 + dy) as usize)[0];
    let radial = |d: &[u8]| same_radius.iter().all(|ring| ring.iter().all(|q| value(d, *q) == value(d, ring[0])));
    assert!(radial(&circle), "Circle is the same all round");
    assert!(!radial(&dot) && !radial(&line));
    for y in 0..h {
        assert!((0..w).all(|x| at(&line, w, x, y) == at(&line, w, 0, y)), "row {y} of Line is uniform");
    }
}

#[test]
fn plaster_params_take_defaults_and_stay_in_range() {
    use super::texture::Light;
    assert_eq!(fx("sketch.plaster", json!({})), PixelFx::Plaster { image_balance: 20.0, smoothness: 2.0, light: Light::Top });
    assert_eq!(
        fx("sketch.plaster", json!({"imageBalance": 0, "smoothness": 1e9, "lightDirection": "bottomRight"})),
        PixelFx::Plaster { image_balance: 1.0, smoothness: 15.0, light: Light::BottomRight }
    );
    assert_eq!(fx("sketch.plaster", json!({"lightDirection": "nonsense"})), fx("sketch.plaster", json!({})));
    let doc = crate::effect_info("sketch.plaster").unwrap().params;
    assert!(doc.contains("\"bottomRight\""), "{doc}");
    assert_eq!(fx("sketch.plaster", json!({})).reach(1.0), None);
}

#[test]
fn halftone_contrast_sharpens_the_screen() {
    let (w, h) = (64, 32);
    let src = image(w, h, |x, _| grey((x * 4) as u8));
    let mid = |d: &[u8]| share(d, |p| p[0] != 0 && p[0] != 255);
    let soft = halftone(json!({"size": 6, "contrast": 0}), &src, w, h, &space(w, h));
    let hard = halftone(json!({"size": 6, "contrast": 50}), &src, w, h, &space(w, h));
    assert!(mid(&soft) > 0.3, "{}", mid(&soft));
    assert_eq!(mid(&hard), 0.0);
}

/// Halftone Pattern redraws in black ink on white paper, whatever the object's colours, and
/// keeps its coverage.
#[test]
fn halftone_draws_in_black_and_white_only() {
    let (w, h) = (48, 48);
    let src = image(w, h, |x, y| {
        let c = [[230u8, 20, 20], [20, 200, 40], [30, 60, 220], [240, 220, 30]][(x / 12) % 4];
        let a: u16 = if y < 24 { 255 } else { 128 };
        [c[0], c[1], c[2]].map(|v| (u16::from(v) * a / 255) as u8).into_iter().chain([a as u8]).collect::<Vec<_>>().try_into().unwrap()
    });
    for kind in ["circle", "dot", "line"] {
        let out = halftone(json!({"size": 6, "contrast": 50, "patternType": kind}), &src, w, h, &space(w, h));
        for (p, q) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
            assert_eq!(p[3], q[3], "{kind}: coverage kept");
            assert!(p[0] == p[1] && p[1] == p[2] && (p[0] == 0 || p[0] == p[3]), "{kind}: {p:?} from {q:?}");
        }
        assert!(share(&out, |p| p[0] == 0) > 0.1 && share(&out, |p| p[0] == p[3]) > 0.1, "{kind}: ink and paper");
        let soft = halftone(json!({"size": 6, "contrast": 0, "patternType": kind}), &src, w, h, &space(w, h));
        assert_eq!(share(&soft, |p| p[0] == p[1] && p[1] == p[2]), 1.0, "{kind}: greys only");
        // Black prints solid; white is paper with a light screen on it.
        for (tone, expect) in [(0, 0..=0), (255, 160..=255)] {
            let out = halftone(json!({"size": 6, "contrast": 0, "patternType": kind}), &image(w, h, |_, _| grey(tone)), w, h, &space(w, h));
            assert_eq!(share(&out, |p| expect.contains(&p[0])), 1.0, "{kind}: {tone}");
        }
    }
}

fn chrome(p: serde_json::Value, src: &[u8], w: usize, h: usize, s: &PixelSpace) -> Vec<u8> {
    let mut out = src.to_vec();
    fx("sketch.chrome", p).apply(&mut out, w, h, s);
    out
}

/// Reticulation of `p` over `w` × `h` pixels of `src`, laid out by `s`.
fn reticulation(p: serde_json::Value, src: &[u8], w: usize, h: usize, s: &PixelSpace) -> Vec<u8> {
    let mut out = src.to_vec();
    fx("sketch.reticulation", p).apply(&mut out, w, h, s);
    out
}

#[test]
fn chrome_params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("sketch.chrome", json!({})), PixelFx::Chrome { detail: 4.0, smoothness: 7.0 });
    assert_eq!(fx("sketch.chrome", json!({"detail": -1, "smoothness": 99})), PixelFx::Chrome { detail: 0.0, smoothness: 10.0 });
    assert_eq!(fx("sketch.chrome", json!({"detail": "x"})), fx("sketch.chrome", json!({})));
    let doc = crate::effect_info("sketch.chrome").unwrap().params;
    assert!(doc.contains("detail") && doc.contains("smoothness"), "{doc}");
    let f = fx("sketch.chrome", json!({}));
    assert_eq!(f.outset(Rect::new(0.0, 0.0, 100.0, 50.0)), 0.0);
    assert_eq!(f.reach(1.0), None, "a slope mirrors any part of the object");
}

/// Chrome redraws in greyscale, keeps coverage, and more detail changes the pattern.
#[test]
fn chrome_draws_polished_greyscale_relief() {
    let (w, h) = (64, 64);
    let src = image(w, h, |x, y| {
        let t = ((x + y) * 4) as u8;
        [t, t / 2, 255 - t, 255]
    });
    let soft = chrome(json!({"detail": 0, "smoothness": 8}), &src, w, h, &space(w, h));
    let sharp = chrome(json!({"detail": 10, "smoothness": 0}), &src, w, h, &space(w, h));
    assert_ne!(soft, sharp);
    for out in [&soft, &sharp] {
        for (p, q) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
            assert_eq!(p[3], q[3], "coverage kept");
            assert!(p[0] == p[1] && p[1] == p[2], "greyscale {p:?}");
        }
        assert!(share(out, |p| p[0] > 10 && p[0] < 245) > 0.05, "midtones");
    }
}

#[test]
fn reticulation_params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("sketch.reticulation", json!({})), PixelFx::Reticulation { density: 12.0, foreground: 40.0, background: 5.0 });
    assert_eq!(
        fx("sketch.reticulation", json!({"density": -5, "foregroundLevel": 99, "backgroundLevel": -1})),
        PixelFx::Reticulation { density: 0.0, foreground: 50.0, background: 0.0 }
    );
    let f = fx("sketch.reticulation", json!({}));
    assert_eq!(f.outset(Rect::new(0.0, 0.0, 100.0, 50.0)), 0.0);
    assert_eq!(f.reach(1.0), None);
}

#[test]
fn reticulation_draws_in_grays_and_keeps_coverage() {
    let (w, h) = (48, 48);
    let src = image(w, h, |x, y| {
        let c = [[230u8, 20, 20], [20, 200, 40], [30, 60, 220], [240, 220, 30]][(x / 12) % 4];
        let a: u16 = if y < 24 { 255 } else { 128 };
        [c[0], c[1], c[2]].map(|v| (u16::from(v) * a / 255) as u8).into_iter().chain([a as u8]).collect::<Vec<_>>().try_into().unwrap()
    });
    let out = reticulation(json!({}), &src, w, h, &space(w, h));
    for (p, q) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(p[3], q[3], "coverage kept");
        assert!(p[0] == p[1] && p[1] == p[2] && p[0] <= p[3], "{p:?} from {q:?}");
    }
    assert!(share(&out, |p| p[0] < p[3] / 4) > 0.05 && share(&out, |p| p[0] > p[3] / 4 * 3) > 0.05, "clumps and paper");
}

#[test]
fn reticulation_density_changes_the_grain() {
    let (w, h) = (64, 64);
    let src = image(w, h, |_, _| grey(128));
    let low = reticulation(json!({"density": 5}), &src, w, h, &space(w, h));
    let high = reticulation(json!({"density": 45}), &src, w, h, &space(w, h));
    assert_ne!(low, high);
}

#[test]
fn torn_edges_params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("sketch.tornEdges", json!({})), PixelFx::TornEdges { image_balance: 25.0, smoothness: 11.0, contrast: 17.0 });
    assert_eq!(
        fx("sketch.tornEdges", json!({"imageBalance": 0, "smoothness": 99, "contrast": -1})),
        PixelFx::TornEdges { image_balance: 0.0, smoothness: 15.0, contrast: 0.0 }
    );
    assert_eq!(
        fx("sketch.tornEdges", json!({"imageBalance": 1e9, "smoothness": -3, "contrast": 1e9})),
        PixelFx::TornEdges { image_balance: 50.0, smoothness: 0.0, contrast: 20.0 }
    );
    for junk in [json!({"imageBalance": "x"}), json!({"smoothness": null})] {
        assert_eq!(fx("sketch.tornEdges", junk), fx("sketch.tornEdges", json!({})));
    }
    assert_eq!(fx("sketch.tornEdges", json!({})).reach(1.0), None);
}

#[test]
fn torn_edges_draws_in_black_and_white_and_keeps_coverage() {
    let (w, h) = (64, 48);
    let src = ramp(w, h);
    let out = torn(json!({"imageBalance": 25, "contrast": 20, "smoothness": 5}), &src, w, h, &space(w, h));
    for (p, q) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(p[3], q[3], "coverage kept");
        assert!(p[0] == p[1] && p[1] == p[2] && (p[0] == 0 || p[0] == p[3]), "black or white: {p:?}");
    }
    assert!(share(&out, |p| p[0] == 0) > 0.05 && share(&out, |p| p[0] == p[3]) > 0.05, "ink and paper");
}

#[test]
fn torn_edges_image_balance_shifts_ink_on_a_grey_ramp() {
    let (w, h) = (80, 16);
    let src = image(w, h, |x, _| grey((x * 255 / (w - 1)) as u8));
    let params = json!({"imageBalance": 25, "contrast": 20, "smoothness": 5});
    let out = torn(params, &src, w, h, &space(w, h));
    let mut dark_ink = 0usize;
    let mut bright_ink = 0usize;
    for y in 0..h {
        for x in 0..w / 4 {
            if at(&out, w, x, y)[0] == 0 {
                dark_ink += 1;
            }
        }
        for x in 3 * w / 4..w {
            if at(&out, w, x, y)[0] == 0 {
                bright_ink += 1;
            }
        }
    }
    let dark_n = (w / 4) * h;
    let bright_n = (w - 3 * w / 4) * h;
    assert!(dark_ink as f64 / dark_n as f64 > bright_ink as f64 / bright_n as f64 + 0.2, "dark end of ramp is inkier than bright end");
    let dark = share(&torn(json!({"imageBalance": 50, "contrast": 20, "smoothness": 5}), &src, w, h, &space(w, h)), |p| p[0] == 0);
    let light = share(&torn(json!({"imageBalance": 0, "contrast": 20, "smoothness": 5}), &src, w, h, &space(w, h)), |p| p[0] == 0);
    assert!(dark > light + 0.15, "a high balance leaves more ink: dark={dark} light={light}");
}

/// A left-to-right rainbow ramp, half covered at its bottom rows.
fn ramp(w: usize, h: usize) -> Vec<u8> {
    image(w, h, |x, y| {
        let t = x * 255 / (w - 1);
        let a = if y + 4 >= h { 128 } else { 255 };
        let c = [t, 255 - t, (t * 3) % 256].map(|v| (v * a / 255) as u8);
        [c[0], c[1], c[2], a as u8]
    })
}

#[test]
fn artistic_params_take_defaults_and_stay_in_range() {
    let basis = Affine::IDENTITY;
    assert_eq!(fx("artistic.coloredPencil", json!({})), PixelFx::ColoredPencil { width: 4.0, pressure: 8.0, paper: 25.0, basis });
    assert_eq!(
        fx("artistic.coloredPencil", json!({"pencilWidth": 0, "strokePressure": 200, "paperBrightness": -5})),
        PixelFx::ColoredPencil { width: 1.0, pressure: 15.0, paper: 0.0, basis }
    );
    assert_eq!(fx("artistic.coloredPencil", json!({})).reach(1.0), Some(drawn::colored_pencil_reach(4.0)));
    assert_eq!(fx("artistic.cutout", json!({})), PixelFx::Cutout { levels: 4.0, simplicity: 4.0, fidelity: 2.0 });
    assert_eq!(
        fx("artistic.cutout", json!({"levels": 1e308, "edgeSimplicity": -5, "edgeFidelity": "NaN"})),
        PixelFx::Cutout { levels: 8.0, simplicity: 0.0, fidelity: 2.0 }
    );
    assert_eq!(fx("artistic.dryBrush", json!({})), PixelFx::DryBrush { size: 2.0, detail: 8.0, texture: 1.0 });
    assert_eq!(
        fx("artistic.dryBrush", json!({"brushSize": 1e308, "brushDetail": 0, "texture": -2})),
        PixelFx::DryBrush { size: 10.0, detail: 0.0, texture: 1.0 }
    );
    assert_eq!(fx("artistic.posterEdges", json!({})), PixelFx::PosterEdges { thickness: 2.0, intensity: 1.0, posterization: 2.0 });
    assert_eq!(
        fx("artistic.posterEdges", json!({"edgeThickness": 99, "edgeIntensity": -1, "posterization": 6.4})),
        PixelFx::PosterEdges { thickness: 10.0, intensity: 0.0, posterization: 6.0 }
    );
    assert_eq!(fx("artistic.neonGlow", json!({})), PixelFx::NeonGlow { size: 5.0, brightness: 15.0, colour: [0.0, 0.0, 1.0] });
    assert_eq!(
        fx("artistic.neonGlow", json!({"glowSize": -1e308, "glowBrightness": 80, "color": "#ff0000"})),
        PixelFx::NeonGlow { size: -24.0, brightness: 50.0, colour: [1.0, 0.0, 0.0] }
    );
    let under = PixelFx::Underpainting {
        brush_size: 6.0,
        texture_coverage: 16.0,
        texture: Texture::Canvas,
        scaling: 1.0,
        relief: 4.0,
        light: Light::Top,
        invert: false,
        basis,
    };
    assert_eq!(fx("artistic.underpainting", json!({})), under);
    assert_eq!(
        fx(
            "artistic.underpainting",
            json!({"brushSize": 99, "textureCoverage": -1, "texture": "brick", "scaling": 10, "relief": 60, "lightDirection": "bottomRight", "invert": true})
        ),
        PixelFx::Underpainting {
            brush_size: 40.0,
            texture_coverage: 0.0,
            texture: Texture::Brick,
            scaling: 0.5,
            relief: 50.0,
            light: Light::BottomRight,
            invert: true,
            basis,
        }
    );
    assert_eq!(
        fx("artistic.roughPastels", json!({})),
        PixelFx::RoughPastels {
            length: 6.0,
            detail: 4.0,
            texture: Texture::Canvas,
            scaling: 1.0,
            relief: 20.0,
            light: Light::Bottom,
            invert: false,
            basis
        }
    );
    assert_eq!(
        fx(
            "artistic.roughPastels",
            json!({"strokeLength": 0, "strokeDetail": 99, "texture": -3, "scaling": 10, "relief": 60, "lightDirection": "up", "invert": true})
        ),
        PixelFx::RoughPastels {
            length: 0.0,
            detail: 20.0,
            texture: Texture::Canvas,
            scaling: 0.5,
            relief: 50.0,
            light: Light::Top,
            invert: true,
            basis
        }
    );
    assert_eq!(fx("artistic.fresco", json!({})), PixelFx::Fresco { brush_size: 2.0, brush_detail: 8.0, texture: 1.0 });
    assert_eq!(
        fx("artistic.fresco", json!({"brushSize": 0, "brushDetail": 99, "texture": 4.7})),
        PixelFx::Fresco { brush_size: 1.0, brush_detail: 10.0, texture: 3.0 }
    );
    assert_eq!(fx("artistic.plasticWrap", json!({})), PixelFx::PlasticWrap { highlight: 15.0, detail: 9.0, smoothness: 7.0 });
    assert_eq!(
        fx("artistic.plasticWrap", json!({"highlightStrength": -1, "detail": 99, "smoothness": 0})),
        PixelFx::PlasticWrap { highlight: 0.0, detail: 15.0, smoothness: 1.0 }
    );
    artistic_outsets_and_docs();
}

fn artistic_outsets_and_docs() {
    for id in [
        "artistic.coloredPencil",
        "artistic.cutout",
        "artistic.dryBrush",
        "artistic.fresco",
        "artistic.neonGlow",
        "artistic.paintDaubs",
        "artistic.paletteKnife",
        "artistic.plasticWrap",
        "artistic.posterEdges",
        "artistic.roughPastels",
        "artistic.underpainting",
    ] {
        assert_eq!(fx(id, json!({})).outset(Rect::new(0.0, 0.0, 40.0, 30.0)), 0.0, "{id} keeps the object's shape");
    }
    assert_eq!(fx("artistic.paintDaubs", json!({})), PixelFx::PaintDaubs { size: 8.0, sharpness: 7.0, kind: PaintDaubBrush::Simple });
    assert_eq!(
        fx("artistic.paintDaubs", json!({"brushSize": 0, "sharpness": 99, "brushType": "wideBlurry"})),
        PixelFx::PaintDaubs { size: 1.0, sharpness: 40.0, kind: PaintDaubBrush::WideBlurry }
    );
    let doc = crate::effect_info("artistic.paintDaubs").unwrap().params;
    assert!(PAINT_DAUB_BRUSH_TYPES.iter().all(|(_, v)| doc.contains(&format!("\"{v}\""))), "{doc}");
    for (id, key, table) in
        [("artistic.underpainting", "texture", TEXTURES.as_slice()), ("artistic.underpainting", "lightDirection", LIGHT_DIRECTIONS.as_slice())]
    {
        let doc = crate::effect_info(id).unwrap().params;
        let parsed: Vec<PixelFx> = table.iter().map(|(_, v)| fx(id, json!({ key: v }))).collect();
        for (i, (_, v)) in table.iter().enumerate() {
            assert!(doc.contains(&format!("\"{v}\"")), "{id} {v}");
            assert!(parsed.iter().skip(i + 1).all(|p| *p != parsed[i]), "{id} {v}");
        }
    }
}

/// The coverage of each pixel.
fn alphas(d: &[u8]) -> Vec<u8> {
    d.as_chunks::<4>().0.iter().map(|p| p[3]).collect()
}

#[test]
fn colored_pencil_strokes_change_pixels_and_keep_coverage() {
    let (w, h) = (48, 32);
    let src = ramp(w, h);
    let mut out = src.clone();
    fx("artistic.coloredPencil", json!({"strokePressure": 12})).apply(&mut out, w, h, &space(w, h));
    assert_ne!(out, src);
    assert_eq!(out.as_chunks::<4>().0.len(), w * h);
    assert_eq!(alphas(&out), alphas(&src));
    let mut bare = src.clone();
    fx("artistic.coloredPencil", json!({"strokePressure": 0, "paperBrightness": 0})).apply(&mut bare, w, h, &space(w, h));
    let paper: Vec<u8> = src.as_chunks::<4>().0.iter().flat_map(|s| [0, 0, 0, s[3]]).collect();
    assert_eq!(bare, paper, "without pressure only the black paper is left");
}

#[test]
fn artistic_filters_leave_invalid_coordinate_spaces_alone() {
    let (w, h) = (16, 12);
    let src = ramp(w, h);
    let run = |f: &PixelFx, s: &PixelSpace| {
        let mut out = src.clone();
        f.apply(&mut out, w, h, s);
        out
    };
    let colour = [0.3, 0.65, 1.0];
    let filters = [
        PixelFx::Cutout { levels: 4.0, simplicity: 4.0, fidelity: 2.0 },
        PixelFx::DryBrush { size: 2.0, detail: 10.0, texture: 1.0 },
        PixelFx::Fresco { brush_size: 2.0, brush_detail: 10.0, texture: 1.0 },
        PixelFx::NeonGlow { size: 5.0, brightness: 15.0, colour },
        // The art is steep all over. Folds wider than its one dark edge would lie over it without a shine.
        PixelFx::PlasticWrap { highlight: 20.0, detail: 12.0, smoothness: 1.0 },
        PixelFx::PosterEdges { thickness: 2.0, intensity: 1.0, posterization: 2.0 },
        PixelFx::Underpainting {
            brush_size: 6.0,
            texture_coverage: 16.0,
            texture: Texture::Canvas,
            scaling: 1.0,
            relief: 4.0,
            light: Light::Top,
            invert: false,
            basis: Affine::IDENTITY,
        },
        PixelFx::RoughPastels {
            length: 6.0,
            detail: 10.0,
            texture: Texture::Canvas,
            scaling: 1.0,
            relief: 4.0,
            light: Light::Top,
            invert: false,
            basis: Affine::IDENTITY,
        },
    ];
    for f in &filters {
        assert_ne!(run(f, &space(w, h)), src, "{f:?} changes the art in a valid space");
    }
    let mut changed = Vec::new();
    for f in &filters {
        for px in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            if run(f, &PixelSpace { px, ..space(w, h) }) != src {
                changed.push(format!("{f:?} at px {px}"));
            }
        }
    }
    for f in [
        PixelFx::Cutout { levels: f64::NAN, simplicity: 4.0, fidelity: 2.0 },
        PixelFx::Cutout { levels: 4.0, simplicity: f64::INFINITY, fidelity: 2.0 },
        PixelFx::Cutout { levels: 4.0, simplicity: 4.0, fidelity: f64::NEG_INFINITY },
        PixelFx::NeonGlow { size: f64::NAN, brightness: 15.0, colour },
        PixelFx::NeonGlow { size: 5.0, brightness: f64::INFINITY, colour },
        PixelFx::PosterEdges { thickness: f64::NAN, intensity: 1.0, posterization: 2.0 },
        PixelFx::PosterEdges { thickness: 2.0, intensity: f64::INFINITY, posterization: 2.0 },
        PixelFx::PosterEdges { thickness: 2.0, intensity: 1.0, posterization: f64::NEG_INFINITY },
        PixelFx::Underpainting {
            brush_size: f64::NAN,
            texture_coverage: 16.0,
            texture: Texture::Canvas,
            scaling: 1.0,
            relief: 4.0,
            light: Light::Top,
            invert: false,
            basis: Affine::IDENTITY,
        },
        PixelFx::Underpainting {
            brush_size: 6.0,
            texture_coverage: f64::INFINITY,
            texture: Texture::Canvas,
            scaling: 1.0,
            relief: 4.0,
            light: Light::Top,
            invert: false,
            basis: Affine::IDENTITY,
        },
        PixelFx::Fresco { brush_size: f64::NAN, brush_detail: 10.0, texture: 1.0 },
        PixelFx::Fresco { brush_size: 2.0, brush_detail: f64::INFINITY, texture: 1.0 },
        PixelFx::Fresco { brush_size: 2.0, brush_detail: 10.0, texture: f64::NEG_INFINITY },
    ] {
        if run(&f, &space(w, h)) != src {
            changed.push(format!("{f:?}"));
        }
    }
    assert!(changed.is_empty(), "directly constructed non-finite parameters and invalid spaces are harmless: {changed:?}");
}

#[test]
fn underpainting_softens_more_with_a_larger_brush_and_keeps_coverage() {
    let (w, h) = (48, 32);
    let src = ramp(w, h);
    let diff = |brush: f64| {
        let mut out = src.clone();
        fx("artistic.underpainting", json!({"brushSize": brush, "textureCoverage": 0})).apply(&mut out, w, h, &space(w, h));
        out.as_chunks::<4>()
            .0
            .iter()
            .zip(src.as_chunks::<4>().0)
            .filter(|(_, s)| s[3] == 255)
            .map(|(o, s)| (0..3).map(|k| u32::from(o[k].abs_diff(s[k]))).sum::<u32>())
            .sum::<u32>()
    };
    assert!(diff(40.0) > diff(2.0) * 11 / 10, "large brush {} vs small {}", diff(40.0), diff(2.0));
    let mut out = src.clone();
    fx("artistic.underpainting", json!({})).apply(&mut out, w, h, &space(w, h));
    assert_eq!(out.as_chunks::<4>().0.len(), w * h);
    assert_eq!(alphas(&out), alphas(&src));
}

#[test]
fn fresco_keeps_coverage_and_responds_to_texture() {
    let (w, h) = (48, 32);
    let src = ramp(w, h);
    let mut low = src.clone();
    let mut high = src.clone();
    fx("artistic.fresco", json!({"texture": 1})).apply(&mut low, w, h, &space(w, h));
    fx("artistic.fresco", json!({"texture": 3})).apply(&mut high, w, h, &space(w, h));
    assert_ne!(low, src);
    assert_ne!(high, src);
    assert_ne!(low, high, "Texture darkens busy areas more");
    for (a, b) in low.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3], "alpha is preserved");
    }
}

#[test]
fn plastic_wrap_adds_specular_highlights_and_keeps_coverage() {
    let (w, h) = (48, 32);
    let src = image(w, h, |x, y| grey((((x + y) * 5) % 200 + 30) as u8));
    let mut none = src.clone();
    fx("artistic.plasticWrap", json!({"highlightStrength": 0})).apply(&mut none, w, h, &space(w, h));
    assert_eq!(none, src);
    let mut out = src.clone();
    fx("artistic.plasticWrap", json!({})).apply(&mut out, w, h, &space(w, h));
    assert!(out != src, "defaults brighten some pixels");
    assert_eq!(out.as_chunks::<4>().0.len(), w * h);
    assert!(out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0).all(|(o, s)| o[3] == s[3]));
    let mut weak = src.clone();
    let mut strong = src.clone();
    fx("artistic.plasticWrap", json!({"highlightStrength": 4})).apply(&mut weak, w, h, &space(w, h));
    fx("artistic.plasticWrap", json!({"highlightStrength": 20})).apply(&mut strong, w, h, &space(w, h));
    let lift = |a: &[u8]| a.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0).map(|(o, s)| i32::from(o[0]) - i32::from(s[0])).max();
    assert!(lift(&weak) > Some(0) && lift(&strong) > lift(&weak), "stronger highlights lift more");
}

#[test]
fn cutout_paints_a_few_flat_colours_and_keeps_coverage() {
    // A gray ramp, half covered at its bottom rows.
    let (w, h) = (128, 24);
    let src = image(w, h, |x, y| {
        let (v, a) = (x * 255 / (w - 1), if y + 4 >= h { 128 } else { 255 });
        let v = (v * a / 255) as u8;
        [v, v, v, a as u8]
    });
    for levels in [2, 3, 5, 8] {
        let mut out = src.clone();
        fx("artistic.cutout", json!({"levels": levels})).apply(&mut out, w, h, &space(w, h));
        // Each piece is much wider than two columns, the most that an edge between two can blend.
        let mut area = std::collections::BTreeMap::new();
        for p in out.as_chunks::<4>().0.iter().filter(|p| p[3] == 255) {
            *area.entry(*p).or_insert(0) += 1;
        }
        assert_eq!(area.values().filter(|n| **n > 2 * h).count(), levels, "{area:?}");
        assert_eq!(alphas(&out), alphas(&src));
    }
}

#[test]
fn rough_pastels_keeps_coverage_and_longer_strokes_smear_more() {
    let (w, h) = (48, 48);
    let src = ramp(w, h);
    let mut short = src.clone();
    let mut long = src.clone();
    fx("artistic.roughPastels", json!({"strokeLength": 8, "strokeDetail": 18, "relief": 12})).apply(&mut short, w, h, &space(w, h));
    fx("artistic.roughPastels", json!({"strokeLength": 32, "strokeDetail": 18, "relief": 12})).apply(&mut long, w, h, &space(w, h));
    assert_eq!(short.as_chunks::<4>().0.len(), w * h);
    assert!(short.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0).all(|(o, s)| o[3] == s[3]));
    let changed = |a: &Vec<u8>, b: &Vec<u8>| a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(o, s)| o != s).count();
    assert!(changed(&short, &src) > w * h / 8, "short strokes repaint many pixels");
    assert!(changed(&long, &short) > w * h / 16, "longer strokes smear differently");
}

#[test]
fn cutout_simplicity_joins_small_pieces() {
    // Squares 8 points wide are pieces of their own at simplicity 0 and too small for one at 10.
    let (w, h) = (48, 48);
    let src = image(w, h, |x, y| grey(if (x / 8 + y / 8) % 2 == 0 { 60 } else { 190 }));
    let changes = |simplicity: f64| {
        let mut out = src.clone();
        fx("artistic.cutout", json!({"levels": 2, "edgeSimplicity": simplicity, "edgeFidelity": 1})).apply(&mut out, w, h, &space(w, h));
        out.as_chunks::<4>().0.windows(2).filter(|p| p[0] != p[1]).count()
    };
    // Six squares a row, so at least five changes in each.
    assert!(changes(0.0) >= 5 * h, "{}", changes(0.0));
    assert_eq!(changes(10.0), 0);
}

#[test]
fn paint_daubs_coarsens_a_ramp_and_keeps_coverage() {
    let (w, h) = (64, 32);
    let src = ramp(w, h);
    let mut out = src.clone();
    fx("artistic.paintDaubs", json!({"brushSize": 28, "sharpness": 35})).apply(&mut out, w, h, &space(w, h));
    assert_ne!(out, src, "dabbed art differs from the ramp");
    assert_eq!(out.as_chunks::<4>().0.len(), w * h);
    assert!(out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0).all(|(o, s)| o[3] == s[3]));
}

#[test]
fn paint_daubs_larger_brushes_flatten_more() {
    let (w, h) = (80, 40);
    // Dark bands of 2 and 10 points across light paint.
    let src = image(w, h, |x, _| grey(if (20..22).contains(&x) || (50..60).contains(&x) { 40 } else { 200 }));
    let bands = |size: f64| {
        let mut out = src.clone();
        fx("artistic.paintDaubs", json!({"brushSize": size, "sharpness": 0})).apply(&mut out, w, h, &space(w, h));
        [21, 55].map(|x| at(&out, w, x, h / 2)[0])
    };
    assert_eq!(bands(8.0), [200, 40], "light paint covers the narrow band");
    assert_eq!(bands(35.0), [200, 200], "a larger brush covers both");
}

#[test]
fn dry_brush_repaints_and_preserves_coverage() {
    let (w, h) = (48, 24);
    let src = ramp(w, h);
    let mut out = src.clone();
    fx("artistic.dryBrush", json!({})).apply(&mut out, w, h, &space(w, h));
    assert_ne!(out, src);
    for (a, b) in src.as_chunks::<4>().0.iter().zip(out.as_chunks::<4>().0) {
        assert_eq!(a[3], b[3], "coverage preserved");
    }
    let mut clear = vec![0u8; w * h * 4];
    let before = clear.clone();
    fx("artistic.dryBrush", json!({})).apply(&mut clear, w, h, &space(w, h));
    assert_eq!(clear, before);
    let reach = fx("artistic.dryBrush", json!({"brushSize": 10, "brushDetail": 1})).reach(1.0);
    assert!(reach.is_some_and(|r| r > 0.0));
}

#[test]
fn neon_glow_lights_the_bright_or_the_dark_areas_in_its_colour() {
    let (w, h) = (40, 20);
    let src = image(w, h, |x, _| grey(if x < w / 2 { 20 } else { 235 }));
    let run = |size: f64| {
        let mut out = src.clone();
        fx("artistic.neonGlow", json!({"glowSize": size, "glowBrightness": 40, "color": "#ff0000"})).apply(&mut out, w, h, &space(w, h));
        (at(&out, w, 3, h / 2), at(&out, w, w - 4, h / 2))
    };
    // Red glow: the red channel rises above green and blue where it glows.
    let red = |p: [u8; 4]| i32::from(p[0]) - i32::from(p[1]);
    let (dark, light) = run(8.0);
    assert!(red(light) > 60 && red(light) > red(dark) + 40, "light areas glow: {dark:?} {light:?}");
    let (dark, light) = run(-8.0);
    assert!(red(dark) > 60 && red(dark) > red(light) + 40, "dark areas glow: {dark:?} {light:?}");
    // No brightness: dimmed greys only.
    let mut out = src.clone();
    fx("artistic.neonGlow", json!({"glowBrightness": 0})).apply(&mut out, w, h, &space(w, h));
    assert_eq!(out.as_chunks::<4>().0.len(), w * h);
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
}

#[test]
fn artistic_filters_look_the_same_at_any_resolution() {
    // The same art at 1 and at 2 pixels per point: the filter at the coarse resolution matches
    // the mean of the fine result's pixels at the same place.
    let (w, h) = (48, 32);
    let art = |x: f64, y: f64| grey(if (x - 24.0).hypot(y - 16.0) < 10.0 { 230 } else { 40 });
    let coarse = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
    let fine = image(2 * w, 2 * h, |x, y| art((x as f64 + 0.5) / 2.0, (y as f64 + 0.5) / 2.0));
    let mut half = space(2 * w, 2 * h);
    half.to_doc = Affine::scale(0.5);
    half.px = 0.5;
    half.center = Point::new(w as f64 / 2.0, h as f64 / 2.0);
    half.size = space(w, h).size;
    for (id, p) in [
        // The disc is a piece of its own.
        ("artistic.cutout", json!({})),
        ("artistic.neonGlow", json!({"glowSize": 12, "glowBrightness": 30})),
        ("artistic.plasticWrap", json!({})),
        ("artistic.posterEdges", json!({"edgeThickness": 6, "edgeIntensity": 6})),
        ("artistic.underpainting", json!({"brushSize": 12, "textureCoverage": 20, "relief": 10})),
        ("artistic.roughPastels", json!({"strokeLength": 12, "strokeDetail": 15, "texture": "burlap", "relief": 10})),
    ] {
        let (mut a, mut b) = (coarse.clone(), fine.clone());
        fx(id, p.clone()).apply(&mut a, w, h, &space(w, h));
        fx(id, p).apply(&mut b, 2 * w, 2 * h, &half);
        let diff: f64 = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let p = at(&a, w, x, y);
                let fine = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| at(&b, 2 * w, 2 * x + i, 2 * y + j));
                (0..3).map(|k| (f64::from(p[k]) - fine.iter().map(|q| f64::from(q[k])).sum::<f64>() / 4.0).abs()).sum::<f64>() / 3.0
            })
            .sum::<f64>()
            / (w * h) as f64;
        assert!(diff < 12.0, "{id}: mean difference {diff}");
    }
}

/// Feather's wide fade is clear on the outline and full past the radius. At one depth a corner keeps
/// less than a straight side, and the inside of a notch keeps more.
#[test]
fn a_wide_feather_fade_follows_the_outline_around_each_pixel() {
    // A square from 10 to 130, without its quarter from 70 on.
    let (w, radius) = (140, 20.0);
    let inside = |x: usize, y: usize| (10..130).contains(&x) && (10..130).contains(&y) && !(x >= 70 && y >= 70);
    let coverage: Vec<u8> = (0..w * w).map(|i| if inside(i % w, i / w) { 255 } else { 0 }).collect();
    let fade = wide_feather_fade(&coverage, w, w, radius).unwrap();
    let at = |x: usize, y: usize| u32::from(fade[y * w + x]);
    let side: Vec<u32> = (9..45).map(|x| at(x, 50)).collect();
    assert_eq!(side[0], 0, "outside: {side:?}");
    assert!(side[1] < 15, "the first pixel inside is nearly clear: {side:?}");
    assert_eq!(side[30], 255, "one and a half radii in: {side:?}");
    assert!(side.windows(2).all(|p| p[0] <= p[1]), "it rises all the way in: {side:?}");
    // Ten pixels from the left side, from both sides of the corner, and from the notch's corner.
    let (straight, corner, notch) = (at(19, 50), at(19, 19), at(62, 62));
    assert!(corner * 3 < straight * 2, "corner {corner}, side {straight}");
    assert!(notch * 5 > straight * 6, "notch {notch}, side {straight}");
    // Reject a mask of the wrong size, a grid without pixels, and a grid whose pixel count overflows.
    assert!(wide_feather_fade(&coverage, w, w - 1, radius).is_none());
    assert!(wide_feather_fade(&[], 0, 0, radius).is_none());
    assert!(wide_feather_fade(&[], usize::MAX, 2, radius).is_none());
}

#[test]
fn a_subpixel_wide_feather_fade_preserves_thin_art() {
    let (w, h, radius) = (5, 5, 0.1);
    let mut coverage = [0; 25];
    coverage[11..14].fill(64);

    let wide = wide_feather_fade(&coverage, w, h, radius).unwrap();
    let kept: Vec<usize> = (0..wide.len()).filter(|&i| wide[i] > 0).collect();
    assert_eq!(kept, [11, 12, 13]);
    assert_eq!(wide, feather_fade(&coverage, w, h, radius).unwrap());
}

#[test]
fn palette_knife_params_take_defaults_and_stay_in_range() {
    assert_eq!(fx("artistic.paletteKnife", json!({})), PixelFx::PaletteKnife { stroke_size: 25.0, stroke_detail: 3.0, softness: 0.0 });
    assert_eq!(
        fx("artistic.paletteKnife", json!({"strokeSize": 0, "strokeDetail": 0, "softness": 99})),
        PixelFx::PaletteKnife { stroke_size: 1.0, stroke_detail: 1.0, softness: 10.0 }
    );
}

#[test]
fn palette_knife_smears_a_ramp_and_keeps_coverage() {
    let (w, h) = (48, 24);
    let src = ramp(w, h);
    let mut out = src.clone();
    fx("artistic.paletteKnife", json!({"strokeSize": 20, "strokeDetail": 1, "softness": 0})).apply(&mut out, w, h, &space(w, h));
    assert_ne!(out, src);
    assert_eq!(out.as_chunks::<4>().0.len(), w * h);
    assert!(out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0).all(|(o, s)| o[3] == s[3]));
    let mut gentle = src.clone();
    fx("artistic.paletteKnife", json!({"strokeSize": 20, "strokeDetail": 3, "softness": 0})).apply(&mut gentle, w, h, &space(w, h));
    let mean = |buf: &Vec<u8>| {
        let n = buf.len() / 4;
        buf.as_chunks::<4>().0.iter().map(|p| f64::from(p[0])).sum::<f64>() / n as f64
    };
    assert!((mean(&gentle) - mean(&src)).abs() < (mean(&out) - mean(&src)).abs());
}
