//! Artistic › Colored Pencil, Neon Glow, Plastic Wrap, Poster Edges, Rough Pastels and Underpainting.

use craft_geom::Affine;
use serde_json::{Value, json};

use super::tests_paint::{fx, grey, image, run, space, survives, tone};
use super::*;

const FILTERS: [&str; 6] = [
    "artistic.coloredPencil",
    "artistic.neonGlow",
    "artistic.plasticWrap",
    "artistic.posterEdges",
    "artistic.roughPastels",
    "artistic.underpainting",
];

/// The pixel (`x`, `y`) of a picture `w` pixels wide.
fn at(d: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    d.as_chunks::<4>().0[y * w + x]
}

/// Whether each channel of `a` is within `by` levels of that of `b`.
fn alike(a: [u8; 4], b: [u8; 4], by: u8) -> bool {
    (0..4).all(|c| a[c].abs_diff(b[c]) <= by)
}

/// The tones along the middle row of a picture `w` pixels wide.
fn row(d: &[u8], w: usize) -> Vec<u8> {
    (0..w).map(|x| tone(d, w, x)).collect()
}

/// `a` on the left of column `split`, `b` from there on.
fn halves(w: usize, h: usize, split: usize, a: [u8; 4], b: [u8; 4]) -> Vec<u8> {
    image(w, h, |x, _| if x < split { a } else { b })
}

/// A square of `inner` 20 pixels from the sides of a 100 × 100 picture of `outer`.
fn square(outer: u8, inner: u8) -> Vec<u8> {
    image(100, 100, |x, y| grey(if (20..80).contains(&x) && (20..80).contains(&y) { inner } else { outer }))
}

#[test]
fn colored_pencil_leaves_flat_areas_as_gray_paper_and_draws_along_edges() {
    let src = halves(80, 40, 40, [30, 60, 160, 255], [230, 120, 40, 255]);
    let out = run("artistic.coloredPencil", json!({}), &src, 80, 40);
    for x in [5, 75] {
        assert_eq!(at(&out, 80, x, 20), grey(128), "paper at column {x}");
    }
    let edge = at(&out, 80, 37, 20);
    assert!(edge[2] > edge[0] + 30, "the edge keeps the blue beside it: {edge:?}");
    // The paper runs from black to white, and lines without pressure leave only paper.
    for (paper, v) in [(0, 0), (50, 255)] {
        let out = run("artistic.coloredPencil", json!({"strokePressure": 0, "paperBrightness": paper}), &src, 80, 40);
        assert_eq!(out, image(80, 40, |_, _| grey(v)), "paper brightness {paper}");
    }
}

#[test]
fn colored_pencil_draws_wider_bands_with_a_wider_pencil() {
    let src = halves(120, 40, 60, grey(40), grey(220));
    let drawn =
        |width: f64| row(&run("artistic.coloredPencil", json!({"pencilWidth": width}), &src, 120, 40), 120).iter().filter(|v| **v != 128).count();
    let (narrow, wide) = (drawn(2.0), drawn(20.0));
    assert!(narrow > 0 && wide > narrow + 5, "{narrow} and {wide}");
}

#[test]
fn colored_pencil_leaves_paper_on_the_lighter_colors_of_a_busy_area() {
    // Stripes too fine for the pencil lines, a square of them lighter than the rest, on black paper.
    let inside = |v: usize| (40..60).contains(&v);
    let src = image(100, 100, |x, y| {
        let ground = if inside(x) && inside(y) { 200 } else { 60 };
        grey(ground + 16 * (x % 2) as u8)
    });
    let out = run("artistic.coloredPencil", json!({"strokePressure": 12, "paperBrightness": 0}), &src, 100, 100);
    // How much of its own tone an area ten pixels wide keeps.
    let kept = |x0: usize, own: f64| {
        let area = (45..55).flat_map(|y| (x0..x0 + 10).map(move |x| (x, y)));
        area.map(|(x, y)| f64::from(at(&out, 100, x, y)[0])).sum::<f64>() / 100.0 / own
    };
    let (light, dark) = (kept(45, 208.0), kept(10, 68.0));
    assert!(dark > 0.85 && light < dark - 0.2, "{light} of the light square and {dark} of the rest");
}

#[test]
fn colored_pencil_keeps_paper_on_the_light_side_of_an_edge() {
    let src = halves(120, 40, 60, grey(40), grey(220));
    let out = row(&run("artistic.coloredPencil", json!({"pencilWidth": 12, "strokePressure": 12}), &src, 120, 40), 120);
    assert_eq!(out[65], 128, "paper beside the edge: {out:?}");
    assert_eq!(out[52], 40, "the whole tone within the band: {out:?}");
    assert_eq!(out[30], 128, "paper past the band: {out:?}");
}

#[test]
fn colored_pencil_draws_along_the_outline_of_an_object_on_paper() {
    let src = image(80, 80, |x, y| if (15..65).contains(&x) && (15..65).contains(&y) { [20, 40, 120, 255] } else { [0; 4] });
    let out = run("artistic.coloredPencil", json!({"strokePressure": 12}), &src, 80, 80);
    let (edge, middle) = (at(&out, 80, 17, 40), at(&out, 80, 40, 40));
    assert!(edge[2] > edge[0] + 60, "{edge:?}");
    assert_eq!(middle, grey(128));
}

#[test]
fn neon_glow_lights_a_light_area_beside_a_dark_one_and_darkens_its_middle() {
    let src = halves(120, 40, 40, grey(0), grey(255));
    let out = run("artistic.neonGlow", json!({}), &src, 120, 40);
    let near = at(&out, 120, 44, 20);
    assert!(near[2] > 80 && near[2] > near[0] + 60, "the glow takes its color: {near:?}");
    assert_eq!(at(&out, 120, 110, 20), grey(0), "wide light areas go dark");
    let wide = run("artistic.neonGlow", json!({"glowSize": 20}), &src, 120, 40);
    assert!(at(&wide, 120, 60, 20)[2] > at(&out, 120, 60, 20)[2] + 40, "a larger glow spreads farther");
}

#[test]
fn plastic_wrap_bulges_over_flat_areas() {
    let lit = row(&run("artistic.plasticWrap", json!({}), &square(60, 120), 100, 100), 100);
    assert!(lit[50] > lit[26] + 20, "the middle shines more than the rim: {lit:?}");
    // White cannot get lighter: the film grays it around its light, and not along its edges.
    let white = row(&run("artistic.plasticWrap", json!({}), &square(60, 255), 100, 100), 100);
    assert!(white[50] > 245 && white[35] < 235 && white[20] > white[35] + 10, "{white:?}");
}

#[test]
fn plastic_wrap_does_not_fold_across_a_transparent_gap() {
    let (w, h) = (92, 64);
    let place = space(w, h);
    let f = fx("artistic.plasticWrap", json!({"highlightStrength": 20}));
    for gap in [1, 12] {
        let draw = |right| {
            let mut out = image(w, h, |x, _| match x {
                0..40 => grey(60),
                x if x < 40 + gap => [0; 4],
                _ => grey(right),
            });
            f.apply(&mut out, w, h, &place);
            out
        };
        let (same, different) = (draw(60), draw(200));
        for y in 0..h {
            for x in 0..40 {
                let (a, b) = (at(&same, w, x, y), at(&different, w, x, y));
                assert!(alike(a, b, 1), "a gap of {gap}, at ({x}, {y}): {a:?} and {b:?}");
            }
        }
    }
}

/// The view draws the part of an object in it.
#[test]
fn plastic_wrap_shines_on_the_middle_of_the_whole_object() {
    let mut out = image(60, 40, |_, _| grey(120));
    let whole = PixelSpace { center: Point::new(10.0, 20.0), size: craft_geom::Vec2::new(200.0, 100.0), ..space(60, 40) };
    fx("artistic.plasticWrap", json!({})).apply(&mut out, 60, 40, &whole);
    let lit = row(&out, 60);
    assert!(lit[10] > 200 && lit[10] > lit[30] + 40 && lit[30] > lit[50], "{lit:?}");
}

/// The black ink of a CMYK object: the film grays colors in its other inks.
#[test]
fn plastic_wrap_adds_no_black_ink() {
    let src = square(60, 255);
    let mut out = src.clone();
    fx("artistic.plasticWrap", json!({})).apply(&mut out, 100, 100, &PixelSpace { channels: Channels::KPlane, ..space(100, 100) });
    assert_eq!(out.len(), 40_000);
    assert!(out.iter().zip(&src).all(|(o, s)| o >= s) && out != src);
}

/// How far on average the tones that Rough Pastels makes of the flat color `v` lie from their mean, in
/// pixels of `px` points, the first of which starts `down` points down.
fn pastel_relief(params: Value, v: [u8; 4], px: f64, down: f64) -> f64 {
    let mut out = image(60, 60, |_, _| v);
    let to_doc = Affine::translate((0.0, down)) * Affine::scale(px);
    fx("artistic.roughPastels", params).apply(&mut out, 60, 60, &PixelSpace { px, to_doc, ..space(60, 60) });
    let tones = out.as_chunks::<4>().0.iter().map(|p| f64::from(p[0]));
    let mean = tones.clone().sum::<f64>() / 3600.0;
    tones.map(|v| (v - mean).abs()).sum::<f64>() / 3600.0
}

#[test]
fn bricks_wider_than_a_pixel_stay_as_strong_zoomed_out() {
    let relief = |px: f64, down: f64| pastel_relief(json!({"texture": "brick", "relief": 20}), grey(200), px, down);
    // Rows of bricks lie 8 points apart, so pixels of 4 points can all lie where the two edges of a
    // joint cancel out: the mean over pixels that start at each point down a pixel.
    let coarse = [0.0, 1.0, 2.0, 3.0].map(|down| relief(4.0, down)).iter().sum::<f64>() / 4.0;
    assert!(coarse > relief(1.0, 0.0), "{coarse} and {}", relief(1.0, 0.0));
}

#[test]
fn pastel_heather_shows_its_canvas_on_flat_color() {
    let library = vectorcraft_doc::style_libs::builtin_style_library("painted-sketched").unwrap();
    let params = library.style("Pastel Heather").unwrap().appearance.effects[0].params.clone();
    let relief = pastel_relief(params, [167, 140, 165, 255], 1.0, 0.0);
    assert!(relief > 3.0, "{relief}");
}

#[test]
fn poster_edges_steps_the_tones_and_keeps_the_hues() {
    let color = [200u8, 90, 30, 255];
    let src = image(40, 40, |_, _| color);
    for steps in [0, 2] {
        let p = at(&run("artistic.posterEdges", json!({"posterization": steps}), &src, 40, 40), 40, 20, 20);
        for c in [1, 2] {
            let (own, now) = (f64::from(color[c]) / f64::from(color[0]), f64::from(p[c]) / f64::from(p[0]));
            assert!((own - now).abs() < 0.01, "posterization {steps}: {p:?}");
        }
    }
    let ramp = image(256, 8, |x, _| grey(x as u8));
    let mut tones = row(&run("artistic.posterEdges", json!({"posterization": 1, "edgeThickness": 0}), &ramp, 256, 8), 256);
    tones.dedup();
    assert_eq!(tones, [0, 64, 128, 191, 255], "four even steps above black");
}

#[test]
fn poster_edges_draws_lines_on_the_darker_side_only() {
    let src = halves(60, 40, 30, grey(60), grey(200));
    let line = |thickness: f64| {
        let out = row(&run("artistic.posterEdges", json!({"edgeThickness": thickness, "edgeIntensity": 10, "posterization": 6}), &src, 60, 40), 60);
        assert_eq!((out[2], out[57]), (60, 199), "no line round the picture, nor in flat areas");
        assert!(out[32..].iter().all(|v| *v > 190), "the lighter side stays: {out:?}");
        out.iter().filter(|v| **v < 20).count()
    };
    let (thin, thick) = (line(2.0), line(10.0));
    assert!(thin > 0 && thick > thin, "{thin} and {thick}");
}

#[test]
fn rough_pastels_drags_color_up_to_the_right() {
    let src = image(80, 80, |x, y| grey(if (38..42).contains(&x) && (38..42).contains(&y) { 20 } else { 200 }));
    let out = run("artistic.roughPastels", json!({"strokeLength": 20, "relief": 0}), &src, 80, 80);
    // How much darker than the ground a line is that runs from the middle of the stroke.
    let ground = i32::from(at(&out, 80, 5, 5)[0]);
    let dragged = |right: f64, down: f64| {
        let ink = |t: i32| {
            ground - i32::from(at(&out, 80, (43.0 + right * f64::from(t)).round() as usize, (42.5 + down * f64::from(t)).round() as usize)[0])
        };
        (8..28).map(ink).sum::<i32>()
    };
    let (ahead, behind) = (dragged(0.64, -0.77), dragged(-0.64, 0.77));
    assert!(ahead > 200 && ahead > 2 * behind.abs(), "{ahead} up to the right, {behind} the other way");
    for (right, down) in [(-0.77, -0.64), (0.77, 0.64)] {
        assert!(3 * dragged(right, down).abs() < ahead, "across the stroke, towards ({right}, {down}): {}", dragged(right, down));
    }
}

#[test]
fn rough_pastels_agree_with_edge_padding_on_a_narrow_raster() {
    // Narrower than a stroke is long, smaller both ways, and with pixels so small that a stroke starts
    // 300 of them away.
    for (w, h, px, margin, length) in [(8, 60, 1.0, 40, 20), (8, 8, 1.0, 40, 20), (8, 8, 0.03, 320, 0)] {
        let (wide, tall) = (w + 2 * margin, h + 2 * margin);
        let mut small = image(w, h, |x, y| [(24 + 24 * x) as u8, (32 + 3 * y) as u8, (24 + 10 * x + 2 * y) as u8, 255]);
        let mut padded = image(wide, tall, |x, y| at(&small, w, x.saturating_sub(margin).min(w - 1), y.saturating_sub(margin).min(h - 1)));
        let effect = fx("artistic.roughPastels", json!({"strokeLength": length, "relief": 0}));
        let sized = |w, h| PixelSpace { px, to_doc: Affine::scale(px), ..space(w, h) };
        effect.apply(&mut small, w, h, &sized(w, h));
        effect.apply(&mut padded, wide, tall, &sized(wide, tall));
        for y in 0..h {
            for x in 0..w {
                let actual = at(&small, w, x, y);
                let expected = at(&padded, wide, x + margin, y + margin);
                assert!(alike(actual, expected, 1), "{w} x {h} of {px} points ({x}, {y}): {actual:?} vs {expected:?}");
            }
        }
    }
}

#[test]
fn rough_pastels_stand_out_more_with_more_detail() {
    let src = image(80, 80, |x, y| grey(if (x + 2 * y) % 16 < 5 { 90 } else { 150 }));
    let spread = |detail: f64| {
        let out = run("artistic.roughPastels", json!({"strokeDetail": detail, "relief": 0}), &src, 80, 80);
        let tones = out.as_chunks::<4>().0.iter().map(|p| f64::from(p[0]));
        let mean = tones.clone().sum::<f64>() / 6400.0;
        tones.map(|v| (v - mean).abs()).sum::<f64>()
    };
    assert!(spread(20.0) > 1.1 * spread(1.0), "{} and {}", spread(1.0), spread(20.0));
}

/// Past its bounds an object goes on as it ends there, so an image has no pale rim. Within them the
/// paper is white.
#[test]
fn rough_pastels_drag_in_white_only_within_the_bounds() {
    let src = image(80, 80, |x, y| if (20..60).contains(&x) && (20..60).contains(&y) { grey(40) } else { [0; 4] });
    let lightest = |size: f64| {
        let mut out = src.clone();
        let space = PixelSpace { size: craft_geom::Vec2::new(size, size), ..space(80, 80) };
        fx("artistic.roughPastels", json!({"relief": 0})).apply(&mut out, 80, 80, &space);
        out.as_chunks::<4>().0.iter().map(|p| p[0]).max().unwrap_or(0)
    };
    let (tight, wide) = (lightest(40.0), lightest(80.0));
    assert!(tight <= 40 && wide > 80, "{tight} and {wide}");
}

#[test]
fn canvas_only_roughens_flat_areas_a_little() {
    let src = image(60, 60, |_, _| grey(150));
    let most = |id: &str| run(id, json!({"relief": 20}), &src, 60, 60).as_chunks::<4>().0.iter().map(|p| p[0].abs_diff(150)).max().unwrap_or(0);
    let pastels = most("artistic.roughPastels");
    assert!((1..20).contains(&pastels), "{pastels}");
    assert_eq!(most("artistic.underpainting"), 0, "the canvas shows only where colors change");
}

/// The black ink of a CMYK object: the light on a surface goes in its other inks.
#[test]
fn a_rough_pastels_surface_adds_no_black_ink() {
    let src = image(60, 60, |_, _| grey(200));
    let mut out = src.clone();
    fx("artistic.roughPastels", json!({})).apply(&mut out, 60, 60, &PixelSpace { channels: Channels::KPlane, ..space(60, 60) });
    assert_eq!(out, src);
}

#[test]
fn colored_pencil_draws_between_a_pure_color_and_white() {
    let src = halves(60, 40, 30, [255, 0, 0, 255], grey(255));
    let edge = |pressure: f64| at(&run("artistic.coloredPencil", json!({"strokePressure": pressure}), &src, 60, 40), 60, 26, 20);
    assert_eq!(edge(15.0), [255, 0, 0, 255]);
    // Light pressure lets the gray paper through.
    let light = edge(6.0);
    assert!(light[0] < 220 && light[1] > 60 && light[0] > light[1], "{light:?}");
}

#[test]
fn translucent_art_keeps_its_color() {
    let pink = image(40, 40, |_, _| [128, 0, 0, 128]);
    for id in ["artistic.roughPastels", "artistic.underpainting"] {
        let p = at(&run(id, json!({}), &pink, 40, 40), 40, 20, 20);
        assert!(p[0] > 115 && p[1] < 10 && p[3] == 128, "{id}: {p:?}");
    }
    // Beside opaque art too.
    let src = halves(80, 40, 40, [255, 0, 0, 255], [0, 0, 102, 102]);
    assert_eq!(at(&run("artistic.posterEdges", json!({}), &src, 80, 40), 80, 60, 20), [0, 0, 102, 102]);
}

#[test]
fn underpainting_keeps_the_color_of_a_thin_line_by_itself() {
    let line = image(40, 40, |x, _| if (19..21).contains(&x) { [0, 0, 0, 255] } else { [0; 4] });
    assert_eq!(run("artistic.underpainting", json!({}), &line, 40, 40), line);
}

/// Black pixels along an antialiased outline would show as a line over a colored ground.
#[test]
fn rough_pastels_keep_a_half_covered_outline_from_turning_black() {
    let inside = |v: usize| (8..32).contains(&v);
    let src = image(40, 40, |x, y| match (x, y) {
        (32, y) if inside(y) => [50, 50, 50, 128],
        (x, y) if inside(x) && inside(y) => grey(100),
        _ => [0; 4],
    });
    let out = run("artistic.roughPastels", json!({"relief": 0}), &src, 40, 40);
    for y in 14..26 {
        assert!(at(&out, 40, 32, y)[0] > 8, "{y}: {:?}", at(&out, 40, 32, y));
    }
}

/// Beside a color, a rim too faint to hold its own takes it, whatever the size of the pixels.
#[test]
fn a_faint_rim_takes_the_color_beside_it() {
    for (px, rim) in [(1.0, 4), (12.0, 1)] {
        let w = 20 + rim;
        let mut out = halves(w, 10, 20, grey(200), [0, 0, 0, 8]);
        fx("artistic.roughPastels", json!({"relief": 0})).apply(&mut out, w, 10, &PixelSpace { px, to_doc: Affine::scale(px), ..space(w, 10) });
        // Black would leave the object darker than it was, and the rim darker than its coverage of it.
        for (k, p) in out.as_chunks::<4>().0.iter().enumerate() {
            let least = if k % w < 20 { 200 } else { 6 };
            assert!(p[0] >= least, "pixel {k} of {px} points: {p:?}");
        }
    }
}

/// The end of a soft edge reads as black: 8 bits hold no color in a coverage of 1.
#[test]
fn a_soft_edge_throws_no_false_color_into_the_object() {
    let src = image(100, 30, |x, _| match x {
        0..30 => grey(100),
        30..44 => [0, 0, 0, 1],
        _ => [0; 4],
    });
    let flat = image(100, 30, |_, _| grey(100));
    for id in ["artistic.coloredPencil", "artistic.neonGlow"] {
        let (soft, flat) = (run(id, json!({}), &src, 100, 30), run(id, json!({}), &flat, 100, 30));
        assert_eq!(row(&soft, 100)[..30], row(&flat, 100)[..30], "{id}");
    }
    // On the side that strokes come from.
    let src = halves(60, 30, 12, [0, 0, 0, 1], grey(100));
    let flat = image(60, 30, |_, _| grey(100));
    let (soft, flat) = (run("artistic.roughPastels", json!({}), &src, 60, 30), run("artistic.roughPastels", json!({}), &flat, 60, 30));
    assert_eq!(row(&soft, 60)[12..], row(&flat, 60)[12..]);
}

/// Zoomed in on a narrow object, a blur is far wider than the raster.
#[test]
fn a_blur_wider_than_the_raster_softens_it_alike_without_padding() {
    assert_eq!(drawn::padding([2175, 2175, 2176], 8), None);
    assert_eq!(drawn::padding([2, 3, 3], 8), Some(8));
    for len in [1, 2, 8, 41] {
        let rows: Vec<f32> = (0..3 * len).map(|i| ((i * i * 37 + i * 11) % 256) as f32).collect();
        for boxes in [[0, 0, 1], [1, 2, 2], [5, 5, 6], [40, 41, 41], [2175, 2175, 2176]] {
            let (mut padded, mut summed) = (rows.clone(), rows.clone());
            padded.chunks_exact_mut(len).for_each(drawn::soft_padded(boxes, len, boxes.iter().sum()));
            summed.chunks_exact_mut(len).for_each(drawn::soft_summed(boxes, len));
            for (a, b) in padded.iter().zip(&summed) {
                assert!((a - b).abs() < 0.05, "rows of {len}, {boxes:?}: {a} and {b}");
            }
        }
    }
}

/// The view leaves two pixels around an object, however far it is zoomed in.
#[test]
fn poster_edges_outline_is_as_dark_zoomed_in() {
    let line = |side: usize, px: f64| {
        let mut out = image(side, side, |x, y| if (2..side - 2).contains(&x) && (2..side - 2).contains(&y) { grey(100) } else { [0; 4] });
        fx("artistic.posterEdges", json!({})).apply(&mut out, side, side, &PixelSpace { px, to_doc: Affine::scale(px), ..space(side, side) });
        at(&out, side, 2 + (1.5 / px) as usize, side / 2)[0]
    };
    let (normal, zoomed) = (line(24, 1.0), line(164, 0.125));
    assert!(normal < 30 && zoomed < 30, "{normal} and {zoomed}");
}

#[test]
fn colored_pencil_lines_show_in_coarse_pixels() {
    let (w, h) = (40, 20);
    let mut out = halves(w, h, w / 2, grey(20), grey(250));
    let coarse = PixelSpace { px: 12.0, to_doc: Affine::scale(12.0), ..space(w, h) };
    fx("artistic.coloredPencil", json!({"strokePressure": 12})).apply(&mut out, w, h, &coarse);
    let (line, paper) = (at(&out, w, w / 2 - 1, h / 2)[0], at(&out, w, 2, h / 2)[0]);
    assert!(paper == 128 && line < 100, "{line} on {paper}");
}

/// Flattening keeps a gradient's color this far from it, inside the object as well.
#[test]
fn drawn_filters_carry_colors_within_the_object() {
    let bounds = craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0);
    for id in FILTERS {
        let f = fx(id, json!({}));
        assert!(f.outset(bounds) == 0.0 && f.carries(bounds) > 5.0, "{id}: {}", f.carries(bounds));
    }
}

/// Zoomed out, a line narrower than a pixel still shows, fainter.
#[test]
fn poster_edges_lines_show_in_coarse_pixels() {
    let (w, h) = (40, 20);
    let line = |px: f64| {
        let mut out = halves(w, h, w / 2, grey(100), grey(240));
        fx("artistic.posterEdges", json!({})).apply(&mut out, w, h, &PixelSpace { px, to_doc: Affine::scale(px), ..space(w, h) });
        at(&out, w, w / 2 - 1, h / 2)[0]
    };
    let (fine, coarse, flat) = (line(3.4), line(10.0), 96);
    assert!(fine + 10 < coarse && coarse + 10 < flat, "{fine} and {coarse}");
}

#[test]
fn poster_edges_outlines_an_object_inside_its_shape() {
    let src = image(40, 40, |x, y| if (8..32).contains(&x) && (8..32).contains(&y) { grey(200) } else { [0; 4] });
    let out = run("artistic.posterEdges", json!({"edgeIntensity": 10}), &src, 40, 40);
    let line = (8..12).map(|x| at(&out, 40, x, 20)[0]).min().unwrap_or(255);
    assert!(line < 90 && at(&out, 40, 20, 20)[0] > 180, "{line} and {:?}", at(&out, 40, 20, 20));
}

#[test]
fn underpainting_softens_edges_and_leaves_out_narrow_marks() {
    let edge = halves(100, 60, 50, grey(40), grey(220));
    let turning = |brush: f64| {
        let out = row(&run("artistic.underpainting", json!({"brushSize": brush, "relief": 0}), &edge, 100, 60), 100);
        out.iter().filter(|v| (45..215).contains(*v)).count()
    };
    let (small, large) = (turning(6.0), turning(40.0));
    assert!(small >= 12 && large > small + 8, "{small} and {large}");
    let line = image(60, 60, |x, _| grey(if (29..31).contains(&x) { 40 } else { 220 }));
    let out = run("artistic.underpainting", json!({}), &line, 60, 60);
    assert_eq!(out, image(60, 60, |_, _| grey(220)), "a line narrower than the brush goes");
}

/// The surface is lit within the brush's reach of an edge, and the light stops at black and white
/// before the plain tone mixes in.
#[test]
fn underpainting_gathers_its_surface_along_edges() {
    let edge = halves(120, 60, 60, grey(40), grey(220));
    let of = |relief: f64| run("artistic.underpainting", json!({"brushSize": 20, "textureCoverage": 32, "relief": relief}), &edge, 120, 60);
    let (rough, plain) = (of(50.0), of(0.0));
    // How far the surface darkens and lightens the columns `from..to`.
    let changes = |from: usize, to: usize| {
        let by = (from..to)
            .flat_map(|x| (0..60).map(move |y| (x, y)))
            .map(|(x, y)| i16::from(at(&rough, 120, x, y)[0]) - i16::from(at(&plain, 120, x, y)[0]));
        (by.clone().min().unwrap_or(0), by.max().unwrap_or(0))
    };
    for (from, to) in [(50, 60), (62, 72)] {
        let (darker, lighter) = changes(from, to);
        assert!(darker < -20 && lighter > 20, "columns {from}..{to}: {darker} and {lighter}");
    }
    // Past the brush's reach the ground is plain.
    assert_eq!(changes(0, 38), (0, 0));
    assert_eq!(changes(82, 120), (0, 0));
}

#[test]
fn underpainting_keeps_an_isolated_pixel_in_a_large_brush_window() {
    let (w, h, px) = (640, 3, 0.02);
    let color = [60, 180, 120, 255];
    let mut out = image(w, h, |x, y| if (x, y) == (w / 2, 1) { color } else { [0; 4] });
    let place = PixelSpace { px, to_doc: Affine::scale(px), ..space(w, h) };
    fx("artistic.underpainting", json!({"brushSize": 40, "relief": 0})).apply(&mut out, w, h, &place);
    assert!(alike(at(&out, w, w / 2, 1), color, 1));
}

#[test]
fn underpainting_keeps_red_where_it_removes_a_thin_black_line() {
    let red = [255, 0, 0, 255];
    let src = image(60, 60, |x, _| if (29..31).contains(&x) { grey(0) } else { red });
    let out = run("artistic.underpainting", json!({"relief": 0}), &src, 60, 60);
    for (k, pixel) in out.as_chunks::<4>().0.iter().enumerate() {
        assert!(alike(*pixel, red, 6), "({}, {}): {pixel:?}", k % 60, k / 60);
    }
}

#[test]
fn underpainting_shows_its_canvas_between_tones_and_not_between_hues() {
    let rough = |a: [u8; 4], b: [u8; 4]| {
        let src = halves(100, 60, 50, a, b);
        let of = |relief: f64| run("artistic.underpainting", json!({"relief": relief}), &src, 100, 60);
        of(25.0).iter().zip(of(0.0)).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
    };
    assert!(rough(grey(40), grey(220)) > 40, "{}", rough(grey(40), grey(220)));
    // Two hues as light as each other run together softly.
    assert_eq!(rough([255, 0, 0, 255], [0, 0, 255, 255]), 0);
}

/// An object of one color has no tones that change, at its outline either.
#[test]
fn underpainting_shows_no_canvas_along_a_plain_objects_outline() {
    let src = image(30, 30, |x, y| if (8..22).contains(&x) && (8..22).contains(&y) { grey(150) } else { [0; 4] });
    for px in [1.0, 10.0] {
        let mut out = src.clone();
        let space = PixelSpace { px, to_doc: Affine::scale(px), ..space(30, 30) };
        fx("artistic.underpainting", json!({"relief": 50})).apply(&mut out, 30, 30, &space);
        assert_eq!(out, src, "pixels of {px} points");
    }
}

#[test]
fn drawn_filters_keep_coverage_and_paint_nothing_outside() {
    // A disc with a half covered rim.
    let src = image(60, 60, |x, y| match (x as f64 - 29.5).hypot(y as f64 - 29.5) {
        d if d < 18.0 => [180, 90, 40, 255],
        d if d < 22.0 => [20, 45, 80, 128],
        _ => [0; 4],
    });
    for id in FILTERS {
        let out = run(id, json!({}), &src, 60, 60);
        assert_ne!(out, src, "{id}");
        for (o, s) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0) {
            assert!(o[3] == s[3] && o[..3].iter().all(|v| *v <= o[3]), "{id}: {s:?} became {o:?}");
        }
        assert_eq!(fx(id, json!({})).outset(Rect::new(0.0, 0.0, 40.0, 30.0)), 0.0, "{id}");
    }
}

#[test]
fn drawn_filters_survive_odd_spaces() {
    let farthest: [(&str, Value); 6] = [
        ("artistic.coloredPencil", json!({"pencilWidth": 24, "strokePressure": 15})),
        ("artistic.neonGlow", json!({"glowSize": -24, "glowBrightness": 50})),
        ("artistic.plasticWrap", json!({"highlightStrength": 20, "detail": 0, "smoothness": 15})),
        ("artistic.posterEdges", json!({"edgeThickness": 10, "edgeIntensity": 0})),
        ("artistic.roughPastels", json!({"strokeLength": 40, "scaling": 50, "relief": 50})),
        ("artistic.underpainting", json!({"brushSize": 40, "textureCoverage": 40, "relief": 50})),
    ];
    for (id, params) in farthest {
        survives(id, &[json!({}), params]);
    }
}

/// In pixels wider than its glow, Neon Glow reads a clear pixel beside the art, which takes the color
/// of the faint one beside it, which takes that of the next: three pixels, and it says so.
#[test]
fn neon_glow_counts_the_pixels_that_clear_and_faint_ones_take_their_color_from() {
    let (w, h, px) = (12, 6, 12.0);
    let f = fx("artistic.neonGlow", json!({"glowSize": 0, "glowBrightness": 50}));
    // The blue of the glow in the first white pixel, with black up to column `black` at the left.
    let glow = |black: usize| {
        let mut d = image(w, h, |x, _| match x {
            _ if x < black => grey(0),
            4 => [8; 4],
            5 => [0; 4],
            _ => grey(255),
        });
        f.apply(&mut d, w, h, &PixelSpace { to_doc: Affine::scale(px), px, ..space(w, h) });
        at(&d, w, 6, 3)[2]
    };
    let (three_away, four_away) = (glow(4), glow(3));
    assert!(three_away > four_away + 100, "{three_away} beside black art and {four_away} without");
    assert!(four_away.abs_diff(glow(0)) <= 1, "the art four pixels away does not count");
    let reads = crate::RasterFx::Pixel(f.clone()).reads_on(Rect::new(0.0, 0.0, 144.0, 72.0), crate::PixelGrid { px, line: 1.0 });
    assert!(reads >= 3.0 * px, "{reads} pt around a pixel {px} pt wide");
}

/// A part of a picture with the margin [`PixelFx::reach`] asks for draws as it does in the whole.
#[test]
fn drawn_filters_read_no_farther_than_their_reach() {
    let (w, h) = (260, 200);
    let art = |x: usize, y: usize| {
        let v = ((x * x / 9 + y * 7) % 251) as u8;
        match (x / 23 + y / 17) % 3 {
            0 => [v, 90, 200, 255],
            _ if (x / 11).is_multiple_of(2) => [40, v, 60, 255],
            _ => [230, 220, v / 2, 255],
        }
    };
    // Two objects with a gap between them, which the filters fill from both.
    let apart = |x: usize, _: usize| match x {
        0..141 => grey(240),
        141..172 => [0; 4],
        _ => grey(10),
    };
    // A black object far from faint white with a gap in it: neither takes its color from there.
    let faint = |x: usize, _: usize| match x {
        0..20 => grey(0),
        125..130 => [0; 4],
        _ => [8; 4],
    };
    // A steep edge 60 pixels from those compared.
    let step = |x: usize, _: usize| grey(if x < 60 { 0 } else { 255 });
    type Art<'a> = &'a dyn Fn(usize, usize) -> [u8; 4];
    let cases: [(&str, Value, Art); _] = [
        ("artistic.coloredPencil", json!({"pencilWidth": 8, "strokePressure": 15}), &apart),
        ("artistic.underpainting", json!({"brushSize": 40, "textureCoverage": 40, "relief": 50}), &step),
        ("artistic.plasticWrap", json!({}), &art),
        ("artistic.plasticWrap", json!({"detail": 15, "smoothness": 9}), &apart),
        ("artistic.neonGlow", json!({"glowSize": -9}), &faint),
        ("artistic.posterEdges", json!({}), &faint),
        ("artistic.roughPastels", json!({}), &faint),
        ("artistic.coloredPencil", json!({"pencilWidth": 8}), &art),
        ("artistic.neonGlow", json!({"glowSize": -9}), &art),
        ("artistic.neonGlow", json!({"glowSize": 9}), &apart),
        ("artistic.posterEdges", json!({"edgeThickness": 10}), &art),
        ("artistic.posterEdges", json!({"edgeThickness": 10}), &apart),
        ("artistic.roughPastels", json!({"strokeLength": 0}), &art),
        ("artistic.roughPastels", json!({"strokeLength": 14, "strokeDetail": 1}), &art),
        ("artistic.underpainting", json!({"brushSize": 40}), &art),
    ];
    for (id, p, art) in cases {
        let f = fx(id, p.clone());
        let far = f.reach(1.0).unwrap().ceil() as usize;
        let mut whole = image(w, h, art);
        f.apply(&mut whole, w, h, &space(w, h));
        let (left, top, wide, high) = (120 - far, 100 - far, 20 + 2 * far, 10 + 2 * far);
        let mut part = image(wide, high, |x, y| art(x + left, y + top));
        f.apply(&mut part, wide, high, &PixelSpace { to_doc: Affine::translate((left as f64, top as f64)), ..space(w, h) });
        for (x, y) in (100..110).flat_map(|y| (120..140).map(move |x| (x, y))) {
            let (a, b) = (at(&whole, w, x, y), at(&part, wide, x - left, y - top));
            assert!((0..3).all(|c| a[c].abs_diff(b[c]) <= 1), "{id} {p} at ({x}, {y}): {a:?} and {b:?}");
        }
    }
}

/// Art that lies as many pixels away as a filter's steps cross counts, and the distance that the
/// filter says it reads holds it. Art past that distance doesn't count.
#[test]
fn drawn_filters_count_art_within_the_distance_they_read_and_none_past_it() {
    let (w, h, middle) = (81, 9, 40);
    let light = |_: usize| grey(220);
    let dark = |_: usize| grey(60);
    // Light but for a column five pixels to the left.
    let line = |x: usize| grey(if x + 5 == middle { 40 } else { 220 });
    type Art<'a> = &'a dyn Fn(usize) -> [u8; 4];
    let cases: [(&str, Value, f64, usize, Art, u8); 4] = [
        // A fold beside the pixel, along the edge past it.
        ("artistic.plasticWrap", json!({"highlightStrength": 20, "detail": 15, "smoothness": 1}), 4.0, 2, &dark, 255),
        // The neighbor that sharpens the pixel, in the band along the edge past it.
        ("artistic.coloredPencil", json!({"strokePressure": 15}), 8.0, 2, &dark, 255),
        // The stroke that comes from two pixels away.
        ("artistic.roughPastels", json!({"relief": 0}), 12.0, 2, &light, 40),
        // The brush and the window of the plain tone, both rounded up to whole pixels.
        ("artistic.underpainting", json!({"brushSize": 11.2, "relief": 0}), 4.28, 6, &line, 40),
    ];
    for (id, params, px, steps, art, other) in cases {
        let f = fx(id, params);
        let (center, size) = (Point::new(40.5 * px, 4.5 * px), craft_geom::Vec2::new(81.0 * px, 9.0 * px));
        let place = PixelSpace { px, to_doc: Affine::scale(px), center, size, ..space(w, h) };
        // The pixel in the middle, with other art from `away` pixels to the left of it on.
        let drawn = |away: usize| {
            let mut out = image(w, h, |x, _| if x + away <= middle { grey(other) } else { art(x) });
            f.apply(&mut out, w, h, &place);
            at(&out, w, middle, h / 2)
        };
        let reads = crate::RasterFx::Pixel(f.clone()).reads_on(Rect::new(0.0, 0.0, 81.0 * px, 9.0 * px), crate::PixelGrid { px, line: 1.0 });
        let far = (reads / px).floor() as usize;
        assert!((steps..middle).contains(&far), "{id} says it reads {far} pixels, and it reads {steps}");
        let (none, inside) = (drawn(w), drawn(steps));
        assert!(!alike(none, inside, 1), "{id}: art {steps} pixels away leaves {none:?} as it is");
        assert_eq!(drawn(far + 1), none, "{id}: art {} pixels away", far + 1);
        assert!(f.steps().iter().sum::<f64>() <= f.reach(1.0).unwrap() + 1e-9, "{id}");
    }
}

/// So does a part whose pixels are wider than all that Plastic Wrap measures in points: its reach
/// alone is less than one of them, and it looks across a pixel for each of its steps.
#[test]
fn plastic_wrap_looks_across_coarse_pixels() {
    let px = 30.0;
    let f = fx("artistic.plasticWrap", json!({"highlightStrength": 20, "detail": 15, "smoothness": 1}));
    // Grays with holes and faint pixels among them.
    let art = |x: usize, y: usize| match (x * 7919 + y * 104_729 + x * y * 31) % 11 {
        0..3 => [0; 4],
        3 => [3, 1, 0, 3],
        v => grey((v * 23) as u8),
    };
    let draw = |left: usize, top: usize, w: usize, h: usize| {
        let mut out = image(w, h, |x, y| art(x + left, y + top));
        let to_doc = Affine::scale(px) * Affine::translate((left as f64, top as f64));
        let (center, size) = (Point::new(50.0 * px, 40.0 * px), craft_geom::Vec2::new(100.0 * px, 80.0 * px));
        f.apply(&mut out, w, h, &PixelSpace { px, to_doc, center, size, ..space(100, 80) });
        out
    };
    let bounds = Rect::new(0.0, 0.0, 100.0 * px, 80.0 * px);
    let reads = crate::RasterFx::Pixel(f.clone()).reads_on(bounds, crate::PixelGrid { px, line: 1.0 });
    let far = (reads / px).floor() as usize;
    assert_eq!(far, 4, "{reads} pt around a pixel {px} pt wide");
    let (whole, part) = (draw(0, 0, 100, 80), draw(40 - far, 30 - far, 20 + 2 * far, 20 + 2 * far));
    for y in 0..20 {
        for x in 0..20 {
            let (a, b) = (at(&whole, 100, x + 40, y + 30), at(&part, 20 + 2 * far, x + far, y + far));
            assert!(alike(a, b, 1), "at ({x}, {y}): {a:?} and {b:?}");
        }
    }
}
