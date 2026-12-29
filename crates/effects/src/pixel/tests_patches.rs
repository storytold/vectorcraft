//! Artistic › Dry Brush, Fresco, Paint Daubs, Palette Knife, Sponge and Watercolor paint in flat
//! patches, and the window operations those are built from.

use craft_geom::Affine;
use serde_json::{Value, json};

use super::patches::{Canvas, within};
use super::tests_paint::{fx, grey, image, run, space, survives, tone};
use super::*;

/// The filters at their defaults and at the settings that look farthest.
fn cases() -> Vec<(&'static str, Value)> {
    vec![
        ("artistic.dryBrush", json!({})),
        ("artistic.dryBrush", json!({"brushSize": 10, "brushDetail": 0, "texture": 3})),
        ("artistic.fresco", json!({})),
        ("artistic.fresco", json!({"brushSize": 10, "brushDetail": 0, "texture": 3})),
        ("artistic.paintDaubs", json!({})),
        ("artistic.paintDaubs", json!({"brushSize": 50, "sharpness": 40})),
        ("artistic.paintDaubs", json!({"brushSize": 50, "sharpness": 40, "brushType": "wideSharp"})),
        ("artistic.paintDaubs", json!({"brushSize": 50, "sharpness": 40, "brushType": "wideBlurry"})),
        ("artistic.paintDaubs", json!({"brushSize": 20, "brushType": "lightRough"})),
        ("artistic.paletteKnife", json!({})),
        ("artistic.paletteKnife", json!({"strokeSize": 50, "strokeDetail": 1, "softness": 10})),
        ("artistic.sponge", json!({})),
        ("artistic.sponge", json!({"brushSize": 10, "definition": 25, "smoothness": 15})),
        ("artistic.watercolor", json!({})),
        ("artistic.watercolor", json!({"brushDetail": 1, "shadowIntensity": 10, "texture": 3})),
    ]
}

/// The pixels where two rasters differ.
fn changed(a: &[u8], b: &[u8]) -> Vec<usize> {
    a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).enumerate().filter(|(_, (p, q))| p != q).map(|(k, _)| k).collect()
}

#[test]
fn an_object_of_one_colour_keeps_it() {
    // A disc with a soft outline, whose straight colours are rounded a few tones off.
    let (w, h) = (48, 40);
    let src = image(w, h, |x, y| {
        let a = ((17.0 - (x as f64 - 23.5).hypot(y as f64 - 19.5)).clamp(0.0, 1.0) * 255.0).round();
        [201.0, 119.0, 61.0, 255.0].map(|v: f64| (v * a / 255.0).round() as u8)
    });
    for (id, p) in cases() {
        // Sponge's blobs and the bristles are drawn on flat colours too, and Fresco and Watercolor
        // spread the disc's tone away from the clear corners'.
        if ["artistic.sponge", "artistic.fresco", "artistic.watercolor"].contains(&id) || p["brushType"] == "lightRough" {
            continue;
        }
        let out = run(id, p.clone(), &src, w, h);
        let off = out.iter().zip(&src).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(off <= 1, "{id} {p}: off by {off}");
    }
    let flat = run("artistic.sponge", json!({"definition": 0}), &src, w, h);
    let off = flat.iter().zip(&src).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(off <= 1, "no Definition, no blobs: off by {off}");
}

#[test]
fn coverage_is_kept_and_a_faint_fringe_is_not_read() {
    let (w, h) = (48, 40);
    let art = |fringe: [u8; 4]| {
        image(w, h, |x, y| match x {
            0..6 => [0; 4],
            6 => fringe,
            7..10 => [90, 40, 20, 128],
            _ => grey(if (x / 5 + y / 7) % 2 == 0 { 200 } else { 70 }),
        })
    };
    let (dull, bright) = (art([5, 5, 5, 12]), art([12, 0, 0, 12]));
    for (id, p) in cases() {
        let (a, b) = (run(id, p.clone(), &dull, w, h), run(id, p.clone(), &bright, w, h));
        let coverage = |d: &[u8]| d.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<u8>>();
        assert_eq!(coverage(&a), coverage(&dull), "{id} {p}: coverage");
        let outside = a.as_chunks::<4>().0.iter().filter(|p| p[3] == 0 && **p != [0; 4]).count();
        assert_eq!(outside, 0, "{id} {p}: painted outside");
        let inside: Vec<usize> = changed(&a, &b).into_iter().filter(|k| k % w != 6).collect();
        assert_eq!(inside, [0; 0], "{id} {p}: the fringe shows inside");
    }
}

#[test]
fn solid_art_elsewhere_leaves_faint_art_filtered() {
    // Stripes at 12% opacity on the left, alone and with a solid block far to the right.
    let (w, h) = (120, 24);
    let art = |block: bool| {
        image(w, h, |x, _| match x {
            0..50 => [if x % 4 < 2 { 24 } else { 6 }, 6, 6, 30],
            100.. if block => grey(90),
            _ => [0; 4],
        })
    };
    let (alone, beside) = (art(false), art(true));
    for (id, p) in [("artistic.dryBrush", json!({})), ("artistic.paintDaubs", json!({})), ("artistic.paletteKnife", json!({"strokeSize": 10}))] {
        let (a, b) = (run(id, p.clone(), &alone, w, h), run(id, p, &beside, w, h));
        assert_ne!(a, alone, "{id}: the stripes are painted over");
        assert_eq!(changed(&a, &b).into_iter().filter(|k| k % w < 100).count(), 0, "{id}");
    }
}

#[test]
fn solid_art_elsewhere_does_not_decide_whether_the_faintest_art_is_painted() {
    // Stripes at 5% opacity, whose colors no window reads, alone and with a solid block far away.
    let (w, h) = (120, 24);
    let art = |block: bool| {
        image(w, h, |x, _| match x {
            0..50 => [if x % 4 < 2 { 12 } else { 3 }, 3, 3, 12],
            100.. if block => grey(90),
            _ => [0; 4],
        })
    };
    let (alone, beside) = (art(false), art(true));
    for (id, p, rounding) in [
        ("artistic.filmGrain", json!({"intensity": 0}), 0),
        ("artistic.smudgeStick", json!({"intensity": 0}), 0),
        ("artistic.sponge", json!({}), 0),
        ("artistic.paintDaubs", json!({"brushType": "lightRough"}), 0),
        // Its running sums are floating point.
        ("artistic.underpainting", json!({}), 1),
    ] {
        let (a, b) = (run(id, p.clone(), &alone, w, h), run(id, p, &beside, w, h));
        assert_ne!(a, alone, "{id}: the stripes are painted over");
        let off = (0..w * h * 4).filter(|i| i / 4 % w < 100).map(|i| a[i].abs_diff(b[i])).max().unwrap();
        assert!(off <= rounding, "{id}: off by {off}");
    }
    // Those that only gather the colors around a pixel find none to repaint it with.
    for id in ["artistic.dryBrush", "artistic.fresco", "artistic.paletteKnife", "artistic.watercolor"] {
        assert_eq!(run(id, json!({}), &alone, w, h), alone, "{id}");
    }
}

#[test]
fn a_mostly_light_object_stays_light_in_watercolor() {
    // One light tone but for a dark bar over 5% of it: hardly any tones to spread.
    let (w, h) = (80, 40);
    let src = image(w, h, |x, _| grey(if x < 4 { 40 } else { 200 }));
    let out = run("artistic.watercolor", json!({"shadowIntensity": 4}), &src, w, h);
    let light: Vec<u8> = (20..w).map(|x| tone(&out, w, x)).collect();
    assert_eq!(light, vec![200; w - 20]);
}

#[test]
fn a_translucent_fill_beside_a_dark_detail_is_not_speckled() {
    // One tone fading out, its straight colours a few tones apart, and a dark corner.
    let (w, h) = (80, 40);
    let src = image(w, h, |x, y| {
        let corner = x < 4 && y < 4;
        let a = if corner { 255.0 } else { 252.0 - 2.5 * (x as f64) + (y % 3) as f64 };
        let v = if corner { 40.0 } else { 201.0 };
        [v, v, v, 255.0].map(|v: f64| (v * a / 255.0).round() as u8)
    });
    // Fresco turns the whole of it black, and Watercolor keeps it.
    for (id, kept) in [("artistic.fresco", 0), ("artistic.watercolor", 1)] {
        let out = run(id, json!({}), &src, w, h);
        for (k, (o, s)) in out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0).enumerate().filter(|(k, _)| k % w >= 12) {
            assert!(o[0].abs_diff(s[0] * kept) <= 8, "{id} at {}, {}: {} from {}", k % w, k / w, o[0], s[0]);
        }
    }
}

#[test]
fn light_black_ink_does_not_turn_solid() {
    // The black plate of a CMYK object: none on most of it and 30% on the rest.
    let (w, h) = (64, 32);
    let src = image(w, h, |x, _| grey(if x < 44 { 255 } else { 178 }));
    let plate = PixelSpace { channels: Channels::KPlane, ..space(w, h) };
    for id in ["artistic.fresco", "artistic.watercolor"] {
        let mut out = src.clone();
        fx(id, json!({})).apply(&mut out, w, h, &plate);
        assert_eq!([20, 58].map(|x| tone(&out, w, x)), [255, 178], "{id}");
        // The other plate of a pale tint beside art in black ink alone.
        let mut out = image(w, h, |x, _| grey(if x < 44 { 229 } else { 255 }));
        fx(id, json!({})).apply(&mut out, w, h, &PixelSpace { channels: Channels::CmyPlane, ..space(w, h) });
        assert_eq!([20, 58].map(|x| tone(&out, w, x)), [229, 255], "{id}");
    }
}

#[test]
fn dark_marks_put_no_black_ink_where_there_is_none() {
    let (w, h) = (64, 48);
    let none = image(w, h, |_, _| grey(255));
    let plate = |channels| PixelSpace { channels, ..space(w, h) };
    for (id, p) in [("artistic.paintDaubs", json!({"brushType": "darkRough"})), ("artistic.sponge", json!({"definition": 25}))] {
        let (mut black, mut others) = (none.clone(), none.clone());
        fx(id, p.clone()).apply(&mut black, w, h, &plate(Channels::KPlane));
        fx(id, p).apply(&mut others, w, h, &plate(Channels::CmyPlane));
        assert_eq!(black, none, "{id}");
        assert_ne!(others, none, "{id}: the marks go in the other inks");
    }
}

#[test]
fn watercolor_draws_its_borders_and_tide_lines_zoomed_out() {
    // Four points to a pixel: the windows that look beside a pixel still hold its neighbours.
    let (w, h) = (64, 32);
    let src = image(w, h, |x, _| grey(if x < 32 { 180 } else { 110 }));
    let coarse = PixelSpace { to_doc: Affine::scale(4.0), px: 4.0, ..space(4 * w, 4 * h) };
    let mut out = src.clone();
    fx("artistic.watercolor", json!({"texture": 3})).apply(&mut out, w, h, &coarse);
    assert!(tone(&out, w, 31) + 40 < tone(&out, w, 10), "{} vs {}", tone(&out, w, 31), tone(&out, w, 10));
}

#[test]
fn wide_dabs_lie_across_the_document_in_a_turned_view() {
    // A gap that a wide dab closes across the document, seen in a view turned by 90 degrees.
    let (w, h) = (64, 48);
    let src = image(w, h, |_, y| grey(if (20..26).contains(&y) { 40 } else { 200 }));
    let daubs = fx("artistic.paintDaubs", json!({"brushSize": 12, "sharpness": 0, "brushType": "wideSharp"}));
    let dark = |space: &PixelSpace| {
        let mut out = src.clone();
        daubs.apply(&mut out, w, h, space);
        out.as_chunks::<4>().0.iter().filter(|p| p[0] < 120).count()
    };
    assert!(dark(&space(w, h)) >= w);
    let turned = |degrees: f64| PixelSpace { to_doc: Affine::rotate(degrees.to_radians()), ..space(w, h) };
    assert_eq!(dark(&turned(90.0)), 0);
    // Turning the view past the diagonal doesn't flip the dabs over.
    let daubed = |degrees: f64| {
        let mut out = src.clone();
        daubs.apply(&mut out, w, h, &turned(degrees));
        out
    };
    assert_eq!(daubed(44.9), daubed(45.1));
    assert_ne!(daubed(0.0), daubed(90.0));
}

#[test]
fn a_window_is_clipped_to_the_raster() {
    assert_eq!(within((-16384, 16384), 8), (-7, 7));
    assert_eq!(within((-2, 3), 8), (-2, 3));
    // A thin raster under a window far larger than it is.
    let (w, h) = (90, 3);
    let src = image(w, h, |x, y| grey(if (x, y) == (89, 2) { 20 } else { 200 }));
    let (px, _) = src.as_chunks::<4>();
    let art = Canvas::new(px, w, h, &PixelSpace { px: 0.001, ..space(w, h) }).unwrap();
    let tone = art.tone();
    assert_eq!(art.darkest(&tone, &art.square(50.0)), [20; 270]);
}

#[test]
fn light_marks_show_on_pure_colours() {
    let (w, h) = (64, 48);
    let red = image(w, h, |_, _| [255, 0, 0, 255]);
    for kind in ["lightRough", "sparkle"] {
        let out = run("artistic.paintDaubs", json!({ "brushType": kind }), &red, w, h);
        let lightest = out.as_chunks::<4>().0.iter().map(|p| p[1]).max().unwrap();
        assert!(lightest > 40, "{kind}: {lightest}");
    }
}

#[test]
fn nothing_beyond_the_reach_changes_a_pixel() {
    // Faint art and solid art beside each other, against solid art alone beyond the reach.
    let (w, h) = (200, 24);
    let base = image(w, h, |x, y| if y < 12 { [(x * 7 % 40) as u8, (y * 3) as u8, 9, 40] } else { [(x * 7 % 256) as u8, (y * 9) as u8, 120, 255] });
    let mut whole = vec![];
    for (id, p) in cases() {
        let Some(reach) = fx(id, p.clone()).reach(1.0) else {
            whole.push(id);
            continue;
        };
        let cut = 20 + reach.ceil() as usize + 1;
        assert!(cut < w, "{id} {p}: {reach}");
        let other: Vec<u8> =
            (0..w * h).flat_map(|k| if k % w >= cut { [255 - (k % 251) as u8, 30, 10, 255] } else { base.as_chunks::<4>().0[k] }).collect();
        let (a, b) = (run(id, p.clone(), &base, w, h), run(id, p.clone(), &other, w, h));
        assert_eq!(changed(&a, &b).into_iter().filter(|k| k % w < 20).count(), 0, "{id} {p}: reach {reach}");
    }
    // These two spread the tones of the whole object.
    assert_eq!(whole, ["artistic.fresco", "artistic.fresco", "artistic.watercolor", "artistic.watercolor"]);
}

#[test]
fn the_patches_follow_the_object_at_any_resolution() {
    // Bands 8 points wide in two directions, at 1 and at 2 pixels per point.
    let (w, h) = (64, 48);
    let art = |x: f64, y: f64| grey(if ((x / 8.0).floor() + (y / 8.0).floor()) % 2.0 == 0.0 { 190 } else { 80 });
    let coarse = image(w, h, |x, y| art(x as f64 + 0.5, y as f64 + 0.5));
    let fine = image(2 * w, 2 * h, |x, y| art((x as f64 + 0.5) / 2.0, (y as f64 + 0.5) / 2.0));
    let half = PixelSpace { to_doc: Affine::scale(0.5), px: 0.5, ..space(w, h) };
    for id in ["artistic.dryBrush", "artistic.fresco", "artistic.paintDaubs", "artistic.sponge", "artistic.watercolor"] {
        // Sharpening overshoots by a pixel, which is half as wide here.
        let f = fx(id, if id == "artistic.paintDaubs" { json!({"sharpness": 0}) } else { json!({}) });
        let (mut a, mut b) = (coarse.clone(), fine.clone());
        f.apply(&mut a, w, h, &space(w, h));
        f.apply(&mut b, 2 * w, 2 * h, &half);
        let far = (0..w * h).filter(|k| a[k * 4].abs_diff(b[(k / w * 2 * 2 * w + k % w * 2) * 4]) > 40).count();
        assert!(far * 8 < w * h, "{id}: {far} of {} pixels differ", w * h);
        let moved = PixelSpace { to_doc: Affine::translate((7.0, 3.0)), center: craft_geom::Point::new(39.0, 27.0), ..space(w, h) };
        let mut shifted = coarse.clone();
        f.apply(&mut shifted, w, h, &moved);
        assert_eq!(shifted, a, "{id}: moving the object changes it");
    }
}

#[test]
fn dabs_drop_lines_narrower_than_the_brush() {
    // A dark line on light paint on the left, a light one on dark paint on the right.
    let (w, h) = (64, 32);
    let src = image(w, h, |x, _| {
        let line = x == 15 || x == 16 || x == 47 || x == 48;
        grey(if (x < 32) == line { 40 } else { 200 })
    });
    for id in ["artistic.dryBrush", "artistic.paletteKnife"] {
        let out = run(id, json!({}), &src, w, h);
        assert!((0..30).all(|x| tone(&out, w, x) == 200) && (34..w).all(|x| tone(&out, w, x) == 40), "{id}");
    }
    // Paint Daubs lays light paint over dark: only the dark line is covered, the light one widens.
    let out = run("artistic.paintDaubs", json!({"sharpness": 0}), &src, w, h);
    assert!((0..30).all(|x| tone(&out, w, x) == 200));
    assert!((40..56).filter(|x| tone(&out, w, *x) == 200).count() > 4);
}

#[test]
fn soft_borders_turn_crisp_and_softness_blurs_them_again() {
    // Two tones that run into each other over 10 points.
    let (w, h) = (64, 32);
    let src = image(w, h, |x, _| grey((60 + 14 * x.saturating_sub(27)).min(200) as u8));
    let between = |d: &[u8]| (0..w).filter(|x| (61..200).contains(&tone(d, w, *x))).count();
    let knife = |softness: f64| between(&run("artistic.paletteKnife", json!({ "softness": softness }), &src, w, h));
    assert!(between(&src) >= 9);
    assert_eq!(knife(0.0), 0, "two flat patches meet");
    assert!(knife(6.0) > 1, "Softness blurs the border: {}", knife(6.0));
    assert!(between(&run("artistic.dryBrush", json!({}), &src, w, h)) < between(&src));
}

#[test]
fn texture_strengthens_dry_brush_and_darkens_fresco() {
    // A checkerboard finer than the dabs.
    let (w, h) = (64, 48);
    let src = image(w, h, |x, y| grey(if (x / 2 + y / 2) % 2 == 1 { 180 } else { 110 }));
    // The middle, away from the outline.
    let middle = |d: &[u8]| -> Vec<u8> { (10..38).flat_map(|y| (10..54).map(move |x| (y * 64 + x) * 4)).map(|k| d[k]).collect() };
    let [soft, strong] = [1, 3].map(|t| middle(&run("artistic.dryBrush", json!({ "texture": t }), &src, w, h)));
    let range = |v: &[u8]| v.iter().max().unwrap() - v.iter().min().unwrap();
    assert!(range(&strong) > range(&soft), "{} vs {}", range(&strong), range(&soft));
    let mean = |v: &[u8]| v.iter().map(|v| f64::from(*v)).sum::<f64>() / v.len() as f64;
    let [light, deep] = [1, 3].map(|t| mean(&middle(&run("artistic.fresco", json!({ "texture": t }), &src, w, h))));
    assert!(deep < light - 3.0 && light < 60.0, "{deep} vs {light}");
}

#[test]
fn paint_daubs_brushes_differ() {
    let (w, h) = (64, 48);
    let flat = image(w, h, |_, _| grey(160));
    let tones = |kind: &str| -> (u8, u8) {
        let d = run("artistic.paintDaubs", json!({ "brushType": kind }), &flat, w, h);
        let v = d.as_chunks::<4>().0.iter().map(|p| p[0]);
        (v.clone().min().unwrap(), v.max().unwrap())
    };
    assert_eq!(tones("simple"), (160, 160));
    let (light, dark, sparkle) = (tones("lightRough"), tones("darkRough"), tones("sparkle"));
    assert!(light.0 == 160 && light.1 > 170, "light bristles only lighten: {light:?}");
    assert!(dark.1 == 160 && dark.0 < 130, "dark bristles only darken: {dark:?}");
    assert!(sparkle.0 == 160 && sparkle.1 > 230, "bright specks: {sparkle:?}");
    // The wide brushes are wider than high: a tall gap closes, a flat one doesn't.
    let gap = |tall: bool| {
        let src = image(w, h, |x, y| grey(if (28..34).contains(if tall { &x } else { &y }) { 40 } else { 200 }));
        let d = run("artistic.paintDaubs", json!({"brushSize": 12, "sharpness": 0, "brushType": "wideSharp"}), &src, w, h);
        (0..w * h).filter(|k| d[k * 4] < 120).count()
    };
    assert_eq!(gap(true), 0);
    assert!(gap(false) >= w);
}

#[test]
fn any_parameter_and_space_is_harmless() {
    for id in ["artistic.dryBrush", "artistic.fresco", "artistic.paintDaubs", "artistic.paletteKnife"] {
        survives(
            id,
            &[
                json!({}),
                json!({"brushSize": 1e308, "brushDetail": 1e308, "texture": 1e308, "sharpness": 1e308, "strokeSize": 1e308, "softness": 1e308}),
                json!({"brushSize": "NaN", "strokeSize": -1e308, "strokeDetail": "NaN"}),
            ],
        );
    }
    let (w, h) = (12, 9);
    let src = image(w, h, |x, y| grey((x * 20 + y) as u8));
    for f in [
        PixelFx::DryBrush { size: f64::NAN, detail: 8.0, texture: 1.0 },
        PixelFx::PaintDaubs { size: f64::INFINITY, sharpness: 7.0, kind: PaintDaubBrush::Simple },
        PixelFx::PaletteKnife { stroke_size: 25.0, stroke_detail: f64::NAN, softness: 0.0 },
        PixelFx::Sponge { brush: 2.0, definition: f64::NAN, smoothness: 5.0 },
        PixelFx::Watercolor { detail: f64::NAN, shadow: 1.0, texture: 1 },
    ] {
        let mut out = src.clone();
        f.apply(&mut out, w, h, &space(w, h));
        assert_eq!(out, src, "{f:?}");
    }
    // An object with nothing drawn has nothing to paint.
    for (id, p) in cases() {
        assert_eq!(run(id, p, &vec![0; w * h * 4], w, h), vec![0; w * h * 4], "{id}");
    }
}

/// A canvas of scattered tones, a fifth of its pixels not covered.
fn scattered(w: usize, h: usize) -> (Canvas, Vec<u8>, Vec<bool>) {
    let covered: Vec<bool> = (0..w * h).map(|k| k * 7919 % 5 != 0).collect();
    let tones: Vec<u8> = (0..w * h).map(|k| (k * k * 31 % 253) as u8).collect();
    let px: Vec<[u8; 4]> = tones.iter().zip(&covered).map(|(v, c)| if *c { grey(*v) } else { [0; 4] }).collect();
    (Canvas::new(&px, w, h, &space(w, h)).unwrap(), tones, covered)
}

/// The covered tones from `lo` to `hi` columns and rows around pixel `k`, sorted.
fn around(tones: &[u8], covered: &[bool], w: usize, k: usize, (lo, hi): (isize, isize)) -> Vec<u8> {
    let (x, y, h) = ((k % w) as isize, (k / w) as isize, (tones.len() / w) as isize);
    let mut v: Vec<u8> = (y + lo..=y + hi)
        .flat_map(|y| (x + lo..=x + hi).map(move |x| (x, y)))
        .filter(|(x, y)| (0..w as isize).contains(x) && (0..h).contains(y))
        .map(|(x, y)| (y * w as isize + x) as usize)
        .filter(|k| covered[*k])
        .map(|k| tones[k])
        .collect();
    v.sort_unstable();
    v
}

#[test]
fn window_operations_match_the_sorted_window() {
    let (w, h) = (37, 29);
    let (art, tones, covered) = scattered(w, h);
    // Windows counted pixel by pixel and column by column, and one wider than the raster.
    for (side, window) in [(1.0, (0, 0)), (2.0, (-1, 0)), (5.0, (-2, 2)), (21.0, (-10, 10)), (90.0, (-45, 44))] {
        let (dark, light) = (art.darkest(&tones, &art.square(side)), art.lightest(&tones, &art.square(side)));
        let (median, high) = (art.rank(&tones, (side, side), 0.5), art.rank(&tones, (side, side), 0.8));
        let (commonest, mean) = (art.commonest(&tones, side), art.mean(&tones, side));
        for k in (0..w * h).filter(|k| covered[*k]) {
            let v = around(&tones, &covered, w, k, window);
            assert_eq!((dark[k], light[k]), (v[0], v[v.len() - 1]), "side {side}, pixel {k}");
            assert_eq!((median[k], high[k]), (v[v.len() / 2], v[v.len() * 4 / 5]), "side {side}, pixel {k}");
            // The first of the longest runs of a tone.
            let longest = v.chunk_by(|a, b| a == b).rev().max_by_key(|run| run.len()).unwrap();
            assert_eq!(commonest[k], longest[0], "side {side}, pixel {k}");
            let average = v.iter().map(|t| f64::from(*t)).sum::<f64>() / v.len() as f64;
            assert!((f64::from(mean[k]) - average).abs() < 0.01, "side {side}, pixel {k}");
        }
    }
}

#[test]
fn a_round_window_reaches_as_far_in_every_direction() {
    // One light pixel lights those whose window it lies in.
    let (w, h) = (91, 91);
    let mut px = vec![grey(100); w * h];
    px[45 * w + 45] = grey(200);
    let art = Canvas::new(&px, w, h, &space(w, h)).unwrap();
    // A small window is exact; a large one has a stepped outline.
    for (radius, exact) in [(1.5, 1.0), (4.2, 1.0), (9.0, 1.0), (40.0, 0.9)] {
        let round = art.lightest(&art.tone(), &art.disc(radius));
        for (k, v) in round.iter().enumerate() {
            let away = ((k % w) as f64 - 45.0).hypot((k / w) as f64 - 45.0);
            assert!(*v == 200 || away > exact * radius, "radius {radius}: {away} away isn't reached");
            assert!(*v == 100 || away <= radius, "radius {radius}: {away} away is reached");
        }
    }
}

#[test]
fn clearing_narrow_marks_leaves_wide_ones_in_place() {
    let (w, h) = (32, 32);
    let picture = |light: u8, dark: u8| -> Vec<[u8; 4]> {
        // A square 16 wide, and a line 2 wide.
        (0..w * h)
            .map(|k| grey(if ((4..20).contains(&(k % w)) && (8..24).contains(&(k / w))) || (26..28).contains(&(k % w)) { light } else { dark }))
            .collect()
    };
    for (mark, ground) in [(200, 50), (50, 200)] {
        let px = picture(mark, ground);
        let art = Canvas::new(&px, w, h, &space(w, h)).unwrap();
        // Windows an odd and an even number of pixels wide.
        for side in [5.0, 6.0] {
            let (tone, window) = (art.tone(), art.square(side));
            let out = if mark > ground { art.without_light(&tone, &window) } else { art.without_dark(&tone, &window) };
            for (k, v) in out.iter().enumerate() {
                assert_eq!(*v, if k % w < 24 { tone[k] } else { ground }, "{mark} {side} {k}");
            }
        }
    }
}

#[test]
fn pure_colours_reach_the_outline() {
    // A red square with an outline pixel whose rounded colour is blue: black and white channels
    // are found in its window, not missed.
    let (w, h) = (12, 12);
    let mut px = vec![[255, 0, 0, 255]; w * h];
    px[5 * w + 11] = [0, 0, 60, 60];
    let art = Canvas::new(&px, w, h, &space(w, h)).unwrap();
    let window = art.square(5.0);
    for (c, want) in [255, 0, 0].into_iter().enumerate() {
        assert_eq!(art.darkest(&art.colour[c], &window)[5 * w + 11], want);
        assert_eq!(art.lightest(&art.colour[c], &window)[5 * w + 11], want);
    }
}

#[test]
fn set_tone_keeps_the_hue_and_lightens_black_to_grey() {
    let px = [[200, 100, 50, 255], [0, 0, 0, 255], [100, 100, 100, 255], [40, 20, 0, 255]];
    let mut art = Canvas::new(&px, 4, 1, &space(4, 1)).unwrap();
    let want = [100.0, 80.0, 300.0, 80.0];
    art.set_tone(|k| want[k]);
    let mut out = px;
    art.paint(&mut out);
    assert_eq!(out, [[100, 50, 25, 255], [80, 80, 80, 255], [255, 255, 255, 255], [80, 40, 0, 255]]);
}
