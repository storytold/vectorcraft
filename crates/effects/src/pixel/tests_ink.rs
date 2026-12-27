//! Sketch › Chalk & Charcoal, Charcoal, Conté Crayon, Graphic Pen, Halftone Pattern, Photocopy,
//! Reticulation and Water Paper.

use craft_geom::Affine;
use serde_json::json;

use super::sketch::Lumps;
use super::tests_relief::{at, fx, gray, image, run, space};
use super::*;

const FILTERS: [&str; 8] = [
    "sketch.chalkCharcoal",
    "sketch.charcoal",
    "sketch.conteCrayon",
    "sketch.graphicPen",
    "sketch.halftonePattern",
    "sketch.photocopy",
    "sketch.reticulation",
    "sketch.waterPaper",
];

/// The mean of channel 0 over `x` and `y`.
fn mean(d: &[u8], w: usize, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> f64 {
    let n = (x.len() * y.len()) as f64;
    y.flat_map(|j| x.clone().map(move |i| f64::from(at(d, w, i, j)))).sum::<f64>() / n
}

/// Whether `d` has pixels and `f` holds for every one.
fn every(d: &[u8], f: impl Fn(&[u8; 4]) -> bool) -> bool {
    let px = d.as_chunks::<4>().0;
    !px.is_empty() && px.iter().all(f)
}

/// How many pixels of the 72 × 72 picture `d` differ from the one `dx` to the right and `dy` down.
fn changes(d: &[u8], dx: isize, dy: usize) -> f64 {
    let pairs = (0..71usize).flat_map(|y| (1..71usize).map(move |x| (x, y)));
    pairs.filter(|(x, y)| at(d, 72, *x, *y) != at(d, 72, x.saturating_add_signed(dx), y + dy)).count() as f64
}

/// Black, dark gray, light gray and white bands, each 24 pixels wide and 48 high.
fn bands() -> Vec<u8> {
    image(96, 48, |x, _| gray([0, 90, 170, 255][x / 24]))
}

#[test]
fn reticulation_clumps_shadows_and_midtones_and_specks_light_paper() {
    let out = run("sketch.reticulation", json!({}), &bands(), 96, 48);
    let [black, dark, _, white] = [0, 1, 2, 3].map(|k| mean(&out, 96, 24 * k + 6..24 * k + 18, 0..48));
    assert!(black < 60.0 && (dark - black).abs() < 25.0, "shadows and lower midtones are one clump: {black} {dark}");
    assert!(white > 160.0, "light paper {white}");
    // A soft grain in grays rather than black and white pixels.
    let grays = out.as_chunks::<4>().0.iter().filter(|p| p[0] > 20 && p[0] < 235).count();
    assert!(grays > 96 * 48 / 2, "{grays}");
}

#[test]
fn reticulation_drops_the_finest_features() {
    let src = image(72, 72, |x, _| gray(if x == 36 { 0 } else { 255 }));
    let plain = run("sketch.reticulation", json!({}), &image(72, 72, |_, _| gray(255)), 72, 72);
    assert_eq!(run("sketch.reticulation", json!({}), &src, 72, 72), plain, "a hairline doesn't show");
}

#[test]
fn graphic_pen_fills_shadows_clears_lights_and_draws_long_lines_between() {
    let out = run("sketch.graphicPen", json!({}), &bands(), 96, 48);
    assert_eq!(mean(&out, 96, 4..20, 4..44), 0.0, "solid ink");
    assert_eq!(mean(&out, 96, 76..92, 4..44), 255.0, "clean paper");
    let gray = image(72, 72, |_, _| gray(128));
    let mid = run("sketch.graphicPen", json!({}), &gray, 72, 72);
    let (along, across) = (changes(&mid, -1, 1), changes(&mid, 1, 1));
    assert!(along < 0.4 * across, "lines rise to the right: {along} {across}");
    let short = run("sketch.graphicPen", json!({"strokeLength": 1}), &gray, 72, 72);
    assert!(changes(&short, -1, 1) > 1.5 * along, "a short stroke breaks sooner");
}

#[test]
fn halftone_stretches_the_tones_to_black_and_white() {
    let src = image(96, 48, |x, _| gray(if x < 48 { 90 } else { 160 }));
    let out = run("sketch.halftonePattern", json!({}), &src, 96, 48);
    let (dark, light) = (mean(&out, 96, 8..38, 6..42), mean(&out, 96, 58..88, 6..42));
    assert!(dark < 40.0 && light > 200.0, "{dark} {light}");
    // The screen is a soft one: it shades the paper, without holes or solid dots.
    assert!((58..88).all(|x| at(&out, 96, x, 24) > 128));
    // A faint object's tones stretch alike.
    let faint = image(96, 48, |x, _| if x < 48 { [0, 0, 0, 20] } else { [20; 4] });
    let out = run("sketch.halftonePattern", json!({"contrast": 50}), &faint, 96, 48);
    assert_eq!((mean(&out, 96, 8..38, 6..42), mean(&out, 96, 58..88, 6..42)), (0.0, 20.0));
    // An object of a single tone has nothing to stretch, whatever its shape.
    let disk = |x: usize, y: usize| if x.abs_diff(48).pow(2) + y.abs_diff(24).pow(2) < 400 { gray(128) } else { [0; 4] };
    for src in [image(96, 48, |_, _| gray(128)), image(96, 48, disk)] {
        let flat = run("sketch.halftonePattern", json!({}), &src, 96, 48);
        let flat = mean(&flat, 96, 38..58, 14..34);
        assert!((flat - 128.0).abs() < 25.0, "{flat}");
    }
}

/// A bar along the screen's rows on a canvas turned by 45°: its box on the page has far more cells
/// than it has pixels.
#[test]
fn reticulation_draws_a_long_thin_bar_on_a_turned_canvas() {
    let (w, h) = (2000, 10);
    let turned = PixelSpace { to_doc: Affine::rotate(std::f64::consts::FRAC_PI_4), ..space(w, h) };
    let mut out = image(w, h, |_, _| [200, 180, 40, 255]);
    fx("sketch.reticulation", json!({})).apply(&mut out, w, h, &turned);
    let first = at(&out, w, 0, 5);
    assert!(every(&out, |p| p[0] == p[1] && p[1] == p[2]) && (0..w).any(|x| at(&out, w, x, 5) != first));
}

/// The grain is made in squares; it doesn't show where they meet.
#[test]
fn reticulation_grain_runs_on_without_seams() {
    let (first, next) = (Lumps::tile(7, (0, 0)), Lumps::tile(7, (1, 0)));
    // The last of the cells that a value in the first square is read from.
    let i = (Lumps::SIDE + 1) as isize;
    let m = Lumps::MARGIN as isize;
    for j in 0..Lumps::SIDE as isize {
        let (a, b) = (first.get(i + m, j + m), next.get(i - Lumps::SIDE as isize + m, j + m));
        assert!((a - b).abs() < 1e-3, "{j}: {a} {b}");
    }
}

/// Art just past a view or a page still shows in it: the filters say how far they bring colors.
#[test]
fn the_smearing_filters_say_how_far_they_carry() {
    let carries = |id: &str, p| fx(id, p).carries(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(carries("sketch.waterPaper", json!({"fiberLength": 50})) > 18.0);
    assert!(carries("sketch.photocopy", json!({"detail": 24})) > carries("sketch.photocopy", json!({"detail": 1})));
    assert!(carries("sketch.halftonePattern", json!({"size": 12})) > carries("sketch.halftonePattern", json!({"size": 1})));
    assert!(carries("sketch.charcoal", json!({})) > 6.5 && carries("sketch.chalkCharcoal", json!({})) > 6.5);
    // Where a pixel is wider than a point the finest marks are pixels.
    assert!(fx("sketch.reticulation", json!({})).pixels_around() >= 4.0);
}

#[test]
fn chalk_and_charcoal_leave_mid_gray_paper_bare() {
    let mid = run("sketch.chalkCharcoal", json!({}), &image(72, 72, |_, _| gray(128)), 72, 72);
    assert!(every(&mid, |p| (120..=136).contains(&p[0])), "bare paper");
    let out = run("sketch.chalkCharcoal", json!({}), &bands(), 96, 48);
    let (black, white) = (mean(&out, 96, 0..12, 0..48), mean(&out, 96, 84..96, 0..48));
    assert!(black < 40.0 && white > 215.0, "{black} {white}");
    // 0 leaves a material out.
    let none = run("sketch.chalkCharcoal", json!({"chalkArea": 0, "charcoalArea": 0}), &bands(), 96, 48);
    assert!(every(&none, |p| p[0] == none[0]));
}

#[test]
fn photocopy_fades_from_the_edges_into_dark_areas() {
    let src = image(96, 48, |x, _| gray(if x < 48 { 60 } else { 200 }));
    let out = run("sketch.photocopy", json!({}), &src, 96, 48);
    let [edge, near, middle] = [46, 42, 20].map(|x| at(&out, 96, x, 24));
    assert!(edge < near && near < middle, "{edge} {near} {middle}");
    assert!(middle > 250 && at(&out, 96, 60, 24) > 250);
}

#[test]
fn chalk_and_charcoal_keep_thin_dark_lines() {
    let src = image(72, 72, |x, _| gray(if x == 36 { 0 } else { 255 }));
    let out = run("sketch.chalkCharcoal", json!({"chalkArea": 14, "charcoalArea": 12, "strokePressure": 3}), &src, 72, 72);
    let line = mean(&out, 72, 36..37, 8..64);
    assert!(line < 60.0, "bold chalk doesn't cover the line: {line}");
}

#[test]
fn charcoal_leaves_a_flat_midtone_paper() {
    let flat = run("sketch.charcoal", json!({}), &image(72, 72, |_, _| gray(100)), 72, 72);
    assert_eq!(mean(&flat, 72, 20..52, 20..52), 255.0);
}

/// What an object leaves open within its bounds counts as the white that the lightest tones become.
#[test]
fn halftone_counts_the_openings_in_an_object_as_white() {
    let two = |x: usize| gray(if x < 48 { 40 } else { 120 });
    let light = |src: &[u8]| mean(&run("sketch.halftonePattern", json!({}), src, 96, 96), 96, 56..80, 36..60);
    let whole = light(&image(96, 96, |x, _| two(x)));
    let disk = light(&image(96, 96, |x, y| if x.abs_diff(48).pow(2) + y.abs_diff(48).pow(2) < 45 * 45 { two(x) } else { [0; 4] }));
    assert!(whole > 210.0 && disk < 115.0, "{whole} {disk}");
}

#[test]
fn halftone_uses_covered_pixels_for_the_black_point() {
    let (w, h) = (96, 96);
    let src = image(w, h, |x, y| {
        if x < 10 && y < 10 {
            gray(40)
        } else if x >= w - 10 && y >= h - 10 {
            gray(140)
        } else {
            [0; 4]
        }
    });
    let out = run("sketch.halftonePattern", json!({}), &src, w, h);
    let dark = mean(&out, w, 0..10, 0..10);
    let light = mean(&out, w, w - 10..w, h - 10..h);
    assert!(dark < 30.0 && light >= dark + 60.0, "{dark} {light}");
}

/// The tones of an object a few pixels wide stretch too, those along its sides included.
#[test]
fn halftone_stretches_a_strip_three_pixels_wide() {
    let src = image(3, 48, |x, _| gray([10, 60, 200][x]));
    let out = run("sketch.halftonePattern", json!({"contrast": 50}), &src, 3, 48);
    assert!(mean(&out, 3, 0..1, 0..48) < mean(&out, 3, 2..3, 0..48) - 128.0);
    // The column in the middle is as dark as the first one, so the white point comes from the last.
    let src = image(3, 48, |x, _| gray([90, 90, 180][x]));
    let out = run("sketch.halftonePattern", json!({}), &src, 3, 48);
    let (dark, light) = (mean(&out, 3, 0..1, 0..48), mean(&out, 3, 2..3, 0..48));
    assert!(dark < 60.0 && light > 200.0, "{dark} {light}");
}

/// A gap in an object one or two pixels high is open too: it counts as white.
#[test]
fn a_gap_in_a_thin_object_counts_as_white() {
    for h in [1, 2] {
        let strip = |gap: std::ops::Range<usize>| image(96, h, |x, _| if gap.contains(&x) { [0; 4] } else { gray(if x < 24 { 40 } else { 120 }) });
        let beside = |id: &str, gap| mean(&run(id, json!({}), &strip(gap), 96, h), 96, 68..72, 0..h);
        let (whole, open) = (beside("sketch.waterPaper", 0..0), beside("sketch.waterPaper", 40..68));
        assert!(open > whole + 10.0, "Water Paper {h}: {open} {whole}");
        let (whole, open) = (beside("sketch.halftonePattern", 0..0), beside("sketch.halftonePattern", 40..68));
        assert!(open < whole - 40.0, "Halftone Pattern {h}: {open} {whole}");
    }
    // A gap in one of two rows.
    let strip =
        |gap: std::ops::Range<usize>| image(96, 2, |x, y| if y == 0 && gap.contains(&x) { [0; 4] } else { gray(if x < 24 { 40 } else { 120 }) });
    let beside = |gap| mean(&run("sketch.halftonePattern", json!({}), &strip(gap), 96, 2), 96, 72..90, 1..2);
    let (whole, open) = (beside(0..0), beside(30..70));
    assert!(open < whole - 40.0, "{open} {whole}");
}

/// A mark too faint to see still has its color once Water Paper spreads it.
#[test]
fn water_paper_keeps_the_color_of_a_faint_mark() {
    let (w, h) = (161, 161);
    let src = image(w, h, |x, y| if (x, y) == (80, 80) { [0, 0, 0, 3] } else { [0; 4] });
    let place = PixelSpace { px: 0.1, to_doc: Affine::scale(0.1), ..space(w, h) };
    let mut out = src.clone();
    fx("sketch.waterPaper", json!({"fiberLength": 3, "brightness": 50, "contrast": 50})).apply(&mut out, w, h, &place);
    assert_eq!(out, src);
}

#[test]
fn reticulation_keeps_an_even_object_dark() {
    let src = image(96, 48, |x, _| gray(if x < 48 { 80 } else { 128 }));
    let out = run("sketch.reticulation", json!({}), &src, 96, 48);
    let (dark, mid) = (mean(&out, 96, 6..42, 0..48), mean(&out, 96, 54..90, 0..48));
    assert!((dark - mid).abs() < 12.0 && mid < 60.0, "{dark} {mid}");
}

/// White paper flows into a shape from what it leaves open within its bounds.
#[test]
fn water_paper_fades_a_shape_towards_its_outline() {
    let disk = image(72, 72, |x, y| if x.abs_diff(36).pow(2) + y.abs_diff(36).pow(2) < 900 { gray(60) } else { [0; 4] });
    let out = run("sketch.waterPaper", json!({"fiberLength": 40, "brightness": 50, "contrast": 50}), &disk, 72, 72);
    let (rim, center) = (mean(&out, 72, 17..20, 17..20), mean(&out, 72, 30..42, 30..42));
    assert!(rim > center + 15.0, "{rim} {center}");
}

#[test]
fn water_paper_ignores_transparent_padding_around_the_rectangle() {
    let (w, h, pad) = (96, 48, 20);
    let (wide, tall) = (w + 2 * pad, h + 2 * pad);
    let tone = |x| gray(if x < w / 2 { 64 } else { 100 });
    let mut tight = image(w, h, |x, _| tone(x));
    let mut padded = image(wide, tall, |x, y| if (pad..pad + w).contains(&x) && (pad..pad + h).contains(&y) { tone(x - pad) } else { [0; 4] });
    let tight_space = space(w, h);
    let padded_space = PixelSpace { to_doc: Affine::translate((-(pad as f64), -(pad as f64))), ..tight_space };
    let effect = fx("sketch.waterPaper", json!({"fiberLength": 50}));
    effect.apply(&mut tight, w, h, &tight_space);
    effect.apply(&mut padded, wide, tall, &padded_space);
    let (tight, padded) = (tight.as_chunks::<4>().0, padded.as_chunks::<4>().0);
    let apart = |k: usize| {
        let (a, b) = (tight[k], padded[(k / w + pad) * wide + k % w + pad]);
        [0, 1, 2, 3].map(|c| a[c].abs_diff(b[c])).into_iter().max().unwrap()
    };
    let (most, k) = (0..w * h).map(|k| (apart(k), k)).max().unwrap();
    assert!(most <= 2, "{most} at ({}, {})", k % w, k / w);
}

/// The paper's threads cover the object in a regular grid, on light colors too: of every four rows
/// two are darker beside an edge.
#[test]
fn water_paper_weaves_a_regular_grid_over_light_colors() {
    let src = image(96, 96, |x, _| gray(if x < 48 { 190 } else { 230 }));
    let out = run("sketch.waterPaper", json!({"brightness": 50, "contrast": 50}), &src, 96, 96);
    let rows: Vec<f64> = (0..96).map(|y| mean(&out, 96, 49..54, y..y + 1)).collect();
    let mut by_row = [0.0; 4];
    for (y, row) in rows.iter().enumerate() {
        by_row[y % 4] += row / 24.0;
    }
    by_row.sort_by(f64::total_cmp);
    assert!(by_row[2] > by_row[1] + 2.0, "{by_row:?}");
}

/// Specks in a dark area are drawn out along both diagonals, and not along the rows or columns.
#[test]
fn charcoal_hatches_dark_detail_along_both_diagonals() {
    let (w, h) = (96usize, 96usize);
    let src = image(w, h, |x, y| gray(if super::pixelate::rand(1, x as i64, y as i64, 0) < 0.45 { 60 } else { 130 }));
    let out = run("sketch.charcoal", json!({}), &src, w, h);
    let apart = |dx: usize, dy: isize| {
        let sum: u32 = (12..84)
            .flat_map(|y| (12..84).map(move |x| (x, y)))
            .map(|(x, y): (usize, usize)| u32::from(at(&out, w, x, y).abs_diff(at(&out, w, x + dx, y.saturating_add_signed(dy)))))
            .sum();
        f64::from(sum) / (72.0 * 72.0)
    };
    let (rising, falling, across, down) = (apart(3, -3), apart(3, 3), apart(4, 0), apart(0, 4));
    assert!(rising.max(falling) < 0.9 * across.min(down), "{rising} {falling} {across} {down}");
}

#[test]
fn water_paper_runs_dark_colors_along_the_fibers() {
    let dark = 10..46usize;
    let src = image(72, 72, |x, y| if (30..42).contains(&x) && dark.contains(&y) { gray(0) } else { [255, 160, 120, 255] });
    let neutral = json!({"brightness": 50, "contrast": 50});
    let out = run("sketch.waterPaper", neutral.clone(), &src, 72, 72);
    // Beyond the bar's right side more runs out in some rows than in others.
    let runs: Vec<i32> = dark.map(|y| at(&out, 72, 46, y)).collect();
    let (least, most) = (runs.iter().min().unwrap(), runs.iter().max().unwrap());
    assert!(most - least > 40, "{runs:?}");
    // Nothing creeps across the fibers.
    assert!(at(&out, 72, 50, 54) > 235, "{}", at(&out, 72, 50, 54));
    // Near black turns gray in the light, not the hue of a trace of color.
    let traced = run("sketch.waterPaper", json!({"brightness": 100, "contrast": 50}), &image(72, 72, |_, _| [2, 0, 0, 255]), 72, 72);
    assert!(every(&traced, |p| p[1] > 60 && p[0] - p[1] < 20));
    // The colors keep their hue.
    let flat = run("sketch.waterPaper", neutral, &image(72, 72, |_, _| [200, 100, 50, 255]), 72, 72);
    assert!(every(&flat, |p| p[0].abs_diff(2 * p[1]) < 4 && p[1].abs_diff(2 * p[2]) < 4));
}

#[test]
fn conte_crayon_draws_long_marks_across_the_light() {
    let src = image(72, 72, |_, _| gray(110));
    let marks = |light: &str| {
        let out = run("sketch.conteCrayon", json!({"lightDirection": light}), &src, 72, 72);
        (changes(&out, 1, 0), changes(&out, 0, 1))
    };
    let (across, down) = marks("top");
    assert!(across < down, "lit from the top the marks lie flat: {across} {down}");
    let (across, down) = marks("left");
    assert!(across > down, "lit from the left they stand up: {across} {down}");
    // Only the paper's relief breaks the crayons, and it leaves the shadows solid.
    let even = run("sketch.conteCrayon", json!({"relief": 0}), &src, 72, 72);
    assert!(every(&even, |p| p[0] == even[0] && (60..120).contains(&p[0])), "{}", even[0]);
    let black = run("sketch.conteCrayon", json!({}), &image(72, 72, |_, _| gray(0)), 72, 72);
    assert_eq!(mean(&black, 72, 0..72, 0..72), 0.0);
}

/// The same picture at twice the resolution looks the same: its bands keep their tones.
#[test]
fn the_filters_look_the_same_at_any_resolution() {
    let (w, h) = (96, 48);
    let fine_space = PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) };
    let fine = image(2 * w, 2 * h, |x, _| gray([0, 90, 170, 255][x / 48]));
    for id in FILTERS {
        let coarse = run(id, json!({}), &bands(), w, h);
        let mut out = fine.clone();
        fx(id, json!({})).apply(&mut out, 2 * w, 2 * h, &fine_space);
        for k in 0..4 {
            let (a, b) = (mean(&coarse, w, 24 * k..24 * k + 24, 0..h), mean(&out, 2 * w, 48 * k..48 * k + 48, 0..2 * h));
            assert!((a - b).abs() < 14.0, "{id} band {k}: {a} {b}");
        }
    }
}

/// A half covered shape keeps its coverage, and colors never rise above it.
#[test]
fn the_filters_keep_the_shape_and_its_coverage() {
    let src = image(72, 72, |x, y| match (x + y, x) {
        (0..40, _) => [0; 4],
        (_, 0..40) => [90, 30, 10, 128],
        _ => [200, 180, 40, 255],
    });
    let alphas = |d: &[u8]| d.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<_>>();
    for id in FILTERS {
        let out = run(id, json!({}), &src, 72, 72);
        assert_eq!(alphas(&out), alphas(&src), "{id}");
        assert!(every(&out, |p| p[..3].iter().all(|c| *c <= p[3])), "{id}");
        assert_ne!(out, src, "{id}");
    }
}
