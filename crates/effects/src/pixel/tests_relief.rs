//! Sketch › Bas Relief, Chrome, Note Paper, Plaster and Torn Edges.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_doc::Effect;

use super::*;
use crate::{RasterFx, raster_effects};

const FILTERS: [&str; 5] = ["sketch.basRelief", "sketch.chrome", "sketch.notePaper", "sketch.plaster", "sketch.tornEdges"];

/// A `w` × `h` raster whose pixels are document points (origin top-left), of an object that fills it.
pub(super) fn space(w: usize, h: usize) -> PixelSpace {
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

pub(super) fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect()
}

pub(super) fn fx(id: &str, p: Value) -> PixelFx {
    let e = Effect { id: id.into(), params: p, visible: true };
    match raster_effects(&[e]).first() {
        Some(RasterFx::Pixel(p)) => p.clone(),
        other => panic!("{id}: {other:?}"),
    }
}

pub(super) fn run(id: &str, p: Value, src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = src.to_vec();
    fx(id, p).apply(&mut out, w, h, &space(w, h));
    out
}

pub(super) fn gray(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

/// Channel 0 of pixel (`x`, `y`).
pub(super) fn at(d: &[u8], w: usize, x: usize, y: usize) -> i32 {
    i32::from(d[(y * w + x) * 4])
}

/// A light 60 × 120 picture with a dark square from (20, 45) to (40, 75).
fn square(light: u8, dark: u8) -> Vec<u8> {
    image(60, 120, |x, y| gray(if (20..40).contains(&x) && (45..75).contains(&y) { dark } else { light }))
}

#[test]
fn plaster_raises_dark_areas_as_black_shapes_on_plaster_lit_from_one_side() {
    let (w, h) = (60, 120);
    let src = square(200, 20);
    let top = run("sketch.plaster", json!({"lightDirection": "top"}), &src, w, h);
    assert!(at(&top, w, 30, 60) < 8, "the dark square is black: {}", at(&top, w, 30, 60));
    // Away from the square the plaster runs from white at the light to black.
    let (near, middle, far) = (at(&top, w, 3, 3), at(&top, w, 3, 60), at(&top, w, 3, 116));
    assert!(near > 230 && (100..156).contains(&middle) && far < 25, "{near} {middle} {far}");
    // The slope above the square faces the light, the one below it lies behind the square.
    let lift = |d: &[u8], y: usize| at(d, w, 30, y) - at(d, w, 3, y);
    let slopes = |d: &[u8]| {
        let (above, below) = ((34..44).map(|y| lift(d, y)), (76..86).map(|y| lift(d, y)));
        (above.max().unwrap(), below.max().unwrap())
    };
    let (above, below) = slopes(&top);
    assert!(above > 40 && below < 0, "above {above}, below {below}");
    let (above, below) = slopes(&run("sketch.plaster", json!({"lightDirection": "bottom"}), &src, w, h));
    assert!(above < 0 && below > 40, "light from below: above {above}, below {below}");
}

#[test]
fn plaster_image_balance_sets_the_tone_below_which_areas_are_raised() {
    let (w, h) = (60, 120);
    // The square's tone is 0.4: over a balance of 10 / 50, under one of 30 / 50.
    let src = square(200, 102);
    let low = run("sketch.plaster", json!({"imageBalance": 10}), &src, w, h);
    let high = run("sketch.plaster", json!({"imageBalance": 30}), &src, w, h);
    assert_eq!(at(&low, w, 30, 60), at(&low, w, 3, 60), "nothing is raised");
    assert!(at(&high, w, 30, 60) < 8, "the square is raised: {}", at(&high, w, 30, 60));
}

#[test]
fn plaster_smoothness_drops_small_shapes() {
    let (w, h) = (48, 48);
    let src = image(w, h, |x, y| gray(if (22..27).contains(&x) && (22..27).contains(&y) { 0 } else { 220 }));
    // How far the column through the square strays from the flat plaster at the side.
    let relief = |s: u32| {
        let out = run("sketch.plaster", json!({"smoothness": s}), &src, w, h);
        (0..h).map(|y| (at(&out, w, 24, y) - at(&out, w, 1, y)).abs()).max().unwrap()
    };
    assert!(relief(1) > 50, "a small shape stays: {}", relief(1));
    assert_eq!(relief(15), 0, "a small shape goes");
}

#[test]
fn chrome_slopes_mirror_other_parts_of_the_object() {
    let (w, h) = (200, 60);
    // Two flat tones that meet at x = 80, and a white band far to the right.
    let src = image(w, h, |x, _| {
        gray(if x < 80 {
            90
        } else if x < 170 {
            160
        } else {
            255
        })
    });
    let out = run("sketch.chrome", json!({"smoothness": 0}), &src, w, h);
    assert!((85..=95).contains(&at(&out, w, 40, 30)), "a flat place shows its own tone: {}", at(&out, w, 40, 30));
    let slope = (74..88).map(|x| at(&out, w, x, 30)).max().unwrap();
    assert!(slope > 200, "the slope between the tones shows the white band: {slope}");
    // Color doesn't come through.
    let red = image(w, h, |x, _| if x < 80 { [200, 20, 20, 255] } else { [250, 200, 40, 255] });
    let out = run("sketch.chrome", json!({}), &red, w, h);
    let grays = out.as_chunks::<4>().0.iter().filter(|p| p[0] == p[1] && p[1] == p[2]).count();
    assert_eq!(grays, w * h);
}

#[test]
fn chrome_detail_adds_and_smoothness_removes_fine_relief() {
    let (w, h) = (96, 96);
    // 8 pt stripes: how far the picture is from its own tones is how much their relief bends it.
    let src = image(w, h, |_, y| gray(if (y / 8) % 2 == 0 { 60 } else { 190 }));
    let bent = |detail: u32, smoothness: u32| -> i32 {
        let out = run("sketch.chrome", json!({"detail": detail, "smoothness": smoothness}), &src, w, h);
        let apart: i32 = (0..w * h).map(|i| (at(&out, w, i % w, i / w) - at(&src, w, i % w, i / w)).abs()).sum();
        apart / (w * h) as i32
    };
    let (plain, fine, rough) = (bent(0, 10), bent(10, 10), bent(0, 0));
    assert!(fine > plain + 10, "detail: {fine} over {plain}");
    assert!(rough > plain + 10, "smoothness: {plain} under {rough}");
}

#[test]
fn bas_relief_flat_areas_run_from_white_at_the_light_to_black() {
    let (w, h) = (40, 80);
    let out = run("sketch.basRelief", json!({"lightDirection": "bottom"}), &image(w, h, |_, _| gray(90)), w, h);
    let (near, middle, far) = (at(&out, w, 20, 77), at(&out, w, 20, 40), at(&out, w, 20, 2));
    assert!(near > 235 && (118..138).contains(&middle) && far < 20, "{near} {middle} {far}");
}

#[test]
fn bas_relief_detail_narrows_the_rims() {
    let (w, h) = (30, 120);
    let src = image(w, h, |_, y| gray(if y < 60 { 40 } else { 220 }));
    // The rows whose edge outshines the flat plaster around it.
    let rim = |detail: u32| {
        let out = run("sketch.basRelief", json!({"detail": detail, "smoothness": 1, "lightDirection": "bottom"}), &src, w, h);
        (0..h).filter(|y| at(&out, w, 15, *y) > (y * 255 / h) as i32 + 40).count()
    };
    let (coarse, fine) = (rim(2), rim(15));
    assert!(fine > 0 && coarse > 2 * fine, "{coarse} rows over {fine}");
}

#[test]
fn note_paper_splits_the_object_into_two_grays_at_the_balance() {
    let (w, h) = (60, 40);
    let src = image(w, h, |x, _| gray((x / 20 * 100) as u8));
    // Tones of 0, 0.39 and 0.78; the middle one changes sides.
    let grays = |balance: u32| {
        let out = run("sketch.notePaper", json!({"imageBalance": balance, "relief": 0}), &src, w, h);
        [10, 30, 50].map(|x| at(&out, w, x, 20))
    };
    let [dark, middle, light] = grays(10);
    assert!(dark > 128 && light > dark + 40, "two light grays: {dark} {light}");
    assert_eq!(middle, light, "over the balance");
    assert_eq!(grays(30), [dark, dark, light], "under the balance");
}

#[test]
fn note_paper_relief_embosses_the_grain_and_the_edges() {
    let (w, h) = (48, 48);
    let flat = image(w, h, |_, _| gray(200));
    let spread = |p: Value, src: &[u8]| {
        let out = run("sketch.notePaper", p, src, w, h);
        let v: Vec<i32> = out.as_chunks::<4>().0.iter().map(|p| i32::from(p[0])).collect();
        v.iter().max().unwrap() - v.iter().min().unwrap()
    };
    assert_eq!(spread(json!({"graininess": 0}), &flat), 0, "smooth paper is one gray");
    assert_eq!(spread(json!({"relief": 0}), &flat), 0, "without relief the grain doesn't show");
    let (some, more) = (spread(json!({"graininess": 5}), &flat), spread(json!({"graininess": 10, "relief": 20}), &flat));
    assert!(some > 4 && more > 2 * some, "{some} {more}");
    // Lit from the top: a light sheet's upper edge shines and its lower edge falls into shadow.
    let sheet = image(w, h, |_, y| gray(if (16..32).contains(&y) { 220 } else { 30 }));
    let out = run("sketch.notePaper", json!({"graininess": 0, "relief": 11}), &sheet, w, h);
    let (dark, light) = (at(&out, w, 24, 4), at(&out, w, 24, 24));
    let (upper, lower) = (at(&out, w, 24, 16), at(&out, w, 24, 32));
    assert!(upper > light && lower < dark - 20, "{upper} over {light}, {lower} under {dark}");
}

#[test]
fn torn_edges_smoothness_narrows_the_ragged_band() {
    let (w, h) = (120, 120);
    let src = image(w, h, |x, _| gray(if x < 60 { 0 } else { 255 }));
    // The columns that hold both black and white.
    let ragged = |smoothness: u32| {
        let out = run("sketch.tornEdges", json!({"smoothness": smoothness, "contrast": 20}), &src, w, h);
        let clean = (0..h).filter(|y| at(&out, w, 5, *y) == 0 && at(&out, w, 115, *y) == 255).count();
        assert_eq!(clean, h, "flat areas have no specks");
        (0..w).filter(|x| (1..h).any(|y| at(&out, w, *x, y) != at(&out, w, *x, 0))).count()
    };
    let (rough, fine) = (ragged(0), ragged(15));
    assert!(fine > 0 && rough > 3 * fine, "{rough} columns over {fine}");
}

#[test]
fn torn_edges_contrast_hardens_the_edge() {
    let (w, h) = (80, 80);
    let src = image(w, h, |x, _| gray(if x < 40 { 0 } else { 255 }));
    let grays = |contrast: u32| {
        let out = run("sketch.tornEdges", json!({"contrast": contrast}), &src, w, h);
        out.as_chunks::<4>().0.iter().filter(|p| p[0] != 0 && p[0] != 255).count()
    };
    assert!(grays(5) > grays(17) && grays(17) > 0, "{} {}", grays(5), grays(17));
    assert_eq!(grays(20), 0, "black and white only");
}

/// The sides of a picture are no edges: a flat one has no rim along them. A see-through part inside
/// the bounds is white, so the outline next to it is an edge.
#[test]
fn reliefs_follow_the_outline_but_not_the_sides_of_a_picture() {
    let (w, h) = (80, 40);
    let flat = image(w, h, |_, _| gray(150));
    for id in FILTERS {
        let out = run(id, json!({"lightDirection": "top", "graininess": 0, "contrast": 20}), &flat, w, h);
        let column = |x: usize| (0..h).map(|y| at(&out, w, x, y)).collect::<Vec<_>>();
        assert_eq!([column(0), column(w - 1)], [column(40), column(40)], "{id}");
    }
    // Nor is there a rim where the picture ends halfway across a pixel inside a wider raster.
    let framed = image(w, h, |x, _| match x {
        11..=59 => gray(150),
        10 | 60 => [75, 75, 75, 128],
        _ => [0; 4],
    });
    let s = PixelSpace { center: Point::new(35.5, 20.0), size: craft_geom::Vec2::new(50.0, 40.0), ..space(w, h) };
    for id in FILTERS {
        let mut out = framed.clone();
        fx(id, json!({"lightDirection": "top", "graininess": 0, "contrast": 20})).apply(&mut out, w, h, &s);
        let column = |x: usize| (0..h).map(|y| at(&out, w, x, y)).collect::<Vec<_>>();
        assert_eq!([column(11), column(59)], [column(35), column(35)], "{id}: framed");
    }
    let half = image(w, h, |x, _| if x < 40 { gray(0) } else { [0; 4] });
    let out = run("sketch.basRelief", json!({"lightDirection": "right"}), &half, w, h);
    assert!(at(&out, w, 38, 20) > at(&out, w, 20, 20) + 100, "the outline is lit: {} {}", at(&out, w, 38, 20), at(&out, w, 20, 20));
    assert_eq!(out[(20 * w + 40) * 4..21 * w * 4], [0; 40 * 4], "nothing is drawn where the object is see-through");
}

/// Sizes are in points: a raster with four times the pixels along each side shows the same picture.
#[test]
fn reliefs_look_the_same_at_a_higher_resolution() {
    const K: usize = 4;
    let (w, h) = (72, 72);
    // A dark disc on a light ground, by the point it covers.
    let tone = |x: f64, y: f64| gray(if (x - 30.0).hypot(y - 36.0) < 18.0 { 30 } else { 210 });
    let coarse = image(w, h, |x, y| tone(x as f64 + 0.5, y as f64 + 0.5));
    let fine = image(K * w, K * h, |x, y| tone((x as f64 + 0.5) / K as f64, (y as f64 + 0.5) / K as f64));
    let px = 1.0 / K as f64;
    let finer = PixelSpace { to_doc: Affine::scale(px), px, ..space(w, h) };
    for id in FILTERS {
        let one = run(id, json!({}), &coarse, w, h);
        let mut many = fine.clone();
        fx(id, json!({})).apply(&mut many, K * w, K * h, &finer);
        let average = |x: usize, y: usize| {
            let block = (0..K * K).map(|i| at(&many, K * w, K * x + i % K, K * y + i / K)).sum::<i32>();
            block / (K * K) as i32
        };
        let apart: i32 = (0..w * h).map(|i| (at(&one, w, i % w, i / w) - average(i % w, i / w)).abs()).sum();
        let apart = f64::from(apart) / (w * h) as f64;
        assert!(apart < 5.0, "{id}: {apart} levels apart on average");
    }
}

/// Room left around the object, as for the miters of a stroke, changes nothing: the light runs from
/// one end of the paint to the other, and its sides take no rim.
#[test]
fn reliefs_measure_the_object_by_its_paint() {
    let (w, h, room) = (40, 60, 50);
    let tone = |x: usize, y: usize| gray(if (10..30).contains(&x) && (20..40).contains(&y) { 30 } else { 180 });
    let tight = image(w, h, tone);
    let (rw, rh) = (w + 2 * room, h + 2 * room);
    let inside = |x: usize, y: usize| (room..room + w).contains(&x) && (room..room + h).contains(&y);
    let wide = image(rw, rh, |x, y| if inside(x, y) { tone(x - room, y - room) } else { [0; 4] });
    let around = PixelSpace { to_doc: Affine::translate((-(room as f64), -(room as f64))), center: space(w, h).center, ..space(rw, rh) };
    for id in FILTERS {
        // Note Paper's grain carries on past the sides.
        let out = run(id, json!({"graininess": 0}), &tight, w, h);
        let mut roomy = wide.clone();
        fx(id, json!({"graininess": 0})).apply(&mut roomy, rw, rh, &around);
        let most = (0..w * h).map(|i| (at(&out, w, i % w, i / w) - at(&roomy, rw, i % w + room, i / w + room)).abs()).max().unwrap();
        assert!(most <= 2, "{id}: {most} levels apart");
    }
}

/// Past the sides the outermost tones carry on, not the ones next to them.
#[test]
fn a_dark_first_row_carries_on_past_the_top() {
    let (w, h) = (12, 12);
    // Room above and below a light picture whose first row is black.
    let src = image(w, h, |_, y| match y {
        3 => gray(0),
        4..9 => gray(220),
        _ => [0; 4],
    });
    let s = PixelSpace { size: craft_geom::Vec2::new(12.0, 6.0), ..space(w, h) };
    let mut out = src.clone();
    fx("sketch.notePaper", json!({"graininess": 0, "relief": 11})).apply(&mut out, w, h, &s);
    // The light sheet starts below the first row, so its lit edge shines there, dark above.
    let (first, second, inside) = (at(&out, w, 6, 3), at(&out, w, 6, 4), at(&out, w, 6, 7));
    assert!(second >= inside && inside > 200, "{first} {second} {inside}");
    let tight = image(w, 6, |_, y| gray(if y == 0 { 0 } else { 220 }));
    let alone = run("sketch.notePaper", json!({"graininess": 0, "relief": 11}), &tight, w, 6);
    assert_eq!(first, at(&alone, w, 6, 0), "as without room around the picture");
}

/// The grain at a picture's sides is the same with and without room around it.
#[test]
fn note_paper_grain_does_not_depend_on_the_room_around_a_picture() {
    let (w, h) = (18, 12);
    // A light picture of 12 by 6 pixels with 3 pixels of room on each side.
    let mut out = image(w, h, |x, y| if (3..15).contains(&x) && (3..9).contains(&y) { gray(220) } else { [0; 4] });
    let s = PixelSpace { size: craft_geom::Vec2::new(12.0, 6.0), ..space(w, h) };
    let params = json!({"graininess": 10, "relief": 11});
    fx("sketch.notePaper", params.clone()).apply(&mut out, w, h, &s);
    let tight = run("sketch.notePaper", params, &image(12, 6, |_, _| gray(220)), 12, 6);
    let picture = |px: &[u8], w: usize, inset: usize| (0..72).map(|i| at(px, w, i % 12 + inset, i / 12 + inset)).collect::<Vec<_>>();
    assert_eq!(picture(&out, w, 3), picture(&tight, 12, 0));
}

/// Art that is see-through all over is as light at its sides as inside.
#[test]
fn a_see_through_picture_has_no_dark_frame() {
    let (w, h) = (30, 30);
    let src = image(w, h, |_, _| [0, 0, 0, 128]);
    for id in FILTERS {
        let out = run(id, json!({"lightDirection": "top", "graininess": 0, "imageBalance": 24, "contrast": 20}), &src, w, h);
        let column = |x: usize| (0..h).map(|y| at(&out, w, x, y)).collect::<Vec<_>>();
        assert_eq!(column(0), column(15), "{id}");
    }
}

/// The soft halo an earlier blur leaves is light all round, on the sides as in the corners.
#[test]
fn a_soft_halo_is_no_dark_paper() {
    let (w, h) = (80, 80);
    // A black disc of radius 20 that fades out over 12 points.
    let src = image(w, h, |x, y| {
        let far = (x as f64 + 0.5 - 40.0).hypot(y as f64 + 0.5 - 40.0) - 20.0;
        [0, 0, 0, (255.0 * (1.0 - far / 12.0).clamp(0.0, 1.0)) as u8]
    });
    let s = PixelSpace { size: craft_geom::Vec2::new(40.0, 40.0), ..space(w, h) };
    let mut out = src.clone();
    fx("sketch.notePaper", json!({"graininess": 0, "relief": 0})).apply(&mut out, w, h, &s);
    // The paper at a pixel, without its coverage.
    let paper = |x: usize, y: usize| at(&out, w, x, y) * 255 / i32::from(out[(y * w + x) * 4 + 3]);
    // Points about 10 past the disc, to the right and down-right.
    assert!(paper(69, 40) > 220 && paper(60, 60) > 220, "{} {}", paper(69, 40), paper(60, 60));
    assert!(paper(40, 40) < 200, "the disc is dark paper: {}", paper(40, 40));
}

/// The black ink plane of art without black ink stays empty, so that the shading prints once.
#[test]
fn an_ink_plane_without_ink_stays_empty() {
    let (w, h) = (40, 40);
    for id in ["sketch.basRelief", "sketch.plaster"] {
        for (channels, ink, drawn) in [(Channels::KPlane, 255, false), (Channels::CmyPlane, 180, true), (Channels::Rgb, 255, true)] {
            let src = image(w, h, |_, _| gray(ink));
            let mut out = src.clone();
            fx(id, json!({})).apply(&mut out, w, h, &PixelSpace { channels, ..space(w, h) });
            assert_eq!(out != src, drawn, "{id} {channels:?}");
        }
    }
}

#[test]
fn plaster_raises_black_areas_at_any_balance() {
    let (w, h) = (60, 120);
    let out = run("sketch.plaster", json!({"imageBalance": 1}), &square(200, 0), w, h);
    assert!(at(&out, w, 30, 60) < 8, "{}", at(&out, w, 30, 60));
}

/// No panic on odd spaces, sizes and numbers, and the coverage is kept.
#[test]
fn reliefs_survive_odd_input() {
    let (w, h) = (9, 7);
    let src = image(w, h, |x, y| if x == 0 { [0; 4] } else { [(x * 14) as u8, (y * 18) as u8, 90, 130] });
    let spaces = [
        PixelSpace { px: 1e-9, ..space(w, h) },
        PixelSpace { px: 1e9, center: Point::new(f64::MAX, -1e300), ..space(w, h) },
        PixelSpace { px: f64::NAN, ..space(w, h) },
        PixelSpace { size: craft_geom::Vec2::new(0.0, f64::INFINITY), ..space(w, h) },
        space(w, h),
    ];
    let extreme = |v: f64| json!({"imageBalance": v, "smoothness": v, "detail": v, "relief": v, "graininess": v, "contrast": v});
    for id in FILTERS {
        for p in [json!({}), extreme(1e308), extreme(-1e308), json!({"smoothness": "NaN", "lightDirection": 3})] {
            for s in &spaces {
                let mut out = src.clone();
                fx(id, p.clone()).apply(&mut out, w, h, s);
                let kept = out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0).all(|(a, b)| a[3] == b[3]);
                assert!(kept, "{id} {p}: coverage");
            }
        }
        let mut odd = vec![1u8; 10];
        fx(id, json!({})).apply(&mut odd, 3, 3, &space(3, 3));
        assert_eq!(odd, vec![1u8; 10], "{id}: a size that doesn't match draws nothing");
        fx(id, json!({})).apply(&mut [], 0, 0, &space(1, 1));
    }
}
