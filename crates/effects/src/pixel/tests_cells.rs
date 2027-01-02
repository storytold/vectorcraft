//! Crystallize, Stained Glass, Texturizer's Canvas, Radial Blur's grain, Smart Blur and NTSC Colors.

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};

use super::*;

const W: usize = 120;
const H: usize = 90;

/// A raster whose pixels are document points, of an object that fills it.
fn space(w: usize, h: usize) -> PixelSpace {
    let size = Vec2::new(w as f64, h as f64);
    PixelSpace {
        to_doc: Affine::IDENTITY,
        px: 1.0,
        center: Point::new(size.x / 2.0, size.y / 2.0),
        size,
        painted: None,
        channels: Channels::Rgb,
        line: 1.0,
        extent: 0.5 * size.hypot(),
    }
}

fn fx(id: &str, p: Value) -> PixelFx {
    parse(id, &p).unwrap()
}

fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Vec<u8> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect()
}

fn run(id: &str, p: Value, src: &[u8], (w, h): (usize, usize)) -> Vec<u8> {
    let mut d = src.to_vec();
    fx(id, p).apply(&mut d, w, h, &space(w, h));
    d
}

fn at(d: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    std::array::from_fn(|k| d[(y * w + x) * 4 + k])
}

fn gray(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

/// An ellipse with soft edges in a clear raster, its colors changing across it.
fn ellipse() -> Vec<u8> {
    image(W, H, |x, y| {
        let r = ((x as f64 - 60.0) / 50.0).hypot((y as f64 - 45.0) / 35.0);
        let a = ((1.0 - r) * 40.0).clamp(0.0, 1.0);
        [120.0, 60.0 + x as f64, 200.0 - y as f64, 255.0].map(|v| (v * a).round() as u8)
    })
}

/// Crystallize, Stained Glass and Smart Blur paint inside the object's outline alone: every
/// pixel's coverage stays, and no color passes it.
#[test]
fn cells_and_smart_blur_keep_the_objects_outline() {
    let src = ellipse();
    for (id, p) in [
        ("pixelate.crystallize", json!({"cellSize": 25})),
        ("texture.stainedGlass", json!({})),
        ("texture.stainedGlass", json!({"cellSize": 50, "borderThickness": 20, "lightIntensity": 10})),
        ("blur.smart", json!({"radius": 15, "threshold": 100})),
    ] {
        let d = run(id, p.clone(), &src, (W, H));
        assert_ne!(d, src, "{id} {p}");
        let (new, old) = (d.as_chunks::<4>().0, src.as_chunks::<4>().0);
        assert_eq!(new.len(), old.len(), "{id} {p}: pixel count");
        assert!(!new.is_empty(), "{id} {p}: pixels to check");
        assert!(new.iter().zip(old).all(|(n, o)| n[3] == o[3]), "{id} {p}: coverage");
        assert!(new.iter().all(|n| n[..3].iter().all(|v| *v <= n[3])), "{id} {p}: premultiplied");
        assert_eq!(fx(id, p.clone()).outset(Rect::new(0.0, 0.0, 120.0, 90.0)), 0.0, "{id} {p}");
        assert!(fx(id, p.clone()).carries(Rect::new(0.0, 0.0, 120.0, 90.0), 1.0) > 0.0, "{id} {p}");
    }
}

/// How often a row or column of `d` changes from one flat color to another: the borders of its cells.
fn changes(d: &[u8], w: usize, h: usize) -> usize {
    (0..h).map(|y| (2..w).filter(|x| at(d, w, *x, y) == at(d, w, x - 1, y) && at(d, w, x - 1, y) != at(d, w, x - 2, y)).count()).sum()
}

/// Crystals lie about 0.7 Cell Sizes apart, so twice the size halves how many a row crosses.
#[test]
fn crystals_grow_with_the_cell_size() {
    let src = image(240, 180, |x, y| [x as u8, y as u8, ((x * 7 + y * 13) % 256) as u8, 255]);
    let crossed = |size: f64| changes(&run("pixelate.crystallize", json!({"cellSize": size}), &src, (240, 180)), 240, 180) as f64 / 180.0;
    let (small, large) = (crossed(20.0), crossed(40.0));
    // 240 points hold 240 / 13.8 = 17 crystals at 20 and half as many at 40.
    assert!((12.0..26.0).contains(&small), "{small}");
    assert!((1.5..2.7).contains(&(small / large)), "{small} then {large}");
}

/// The effects that read a window around a pixel give the same pixels when the raster holds only
/// what [`PixelFx::reach`] says around them.
#[test]
fn cells_and_smart_blur_read_no_farther_than_their_reach() {
    let (w, h) = (200, 60);
    let src = image(w, h, |x, y| {
        let v = (x * 37 + y * 101 + x * y) % 61;
        [(v * 3) as u8, (60 + v * 2) as u8, (90 + (x / 9 % 2) * 60) as u8, 255]
    });
    for (id, p) in [
        ("pixelate.crystallize", json!({"cellSize": 9})),
        ("texture.stainedGlass", json!({"cellSize": 5})),
        ("blur.smart", json!({"radius": 4, "threshold": 60, "quality": "high"})),
        ("blur.smart", json!({"radius": 4, "quality": "low", "blurMode": "overlayEdge"})),
    ] {
        let f = fx(id, p.clone());
        let whole = run(id, p.clone(), &src, (w, h));
        let from = 100 - (f.reach(1.0).unwrap() + f.pixels_around()).ceil() as usize;
        let mut part = image(w - from, h, |x, y| at(&src, w, x + from, y));
        f.apply(&mut part, w - from, h, &PixelSpace { to_doc: Affine::translate((from as f64, 0.0)), ..space(w, h) });
        let (a, b) = (image(80, h, |x, y| at(&whole, w, x + 101, y)), image(80, h, |x, y| at(&part, w - from, x + 101 - from, y)));
        assert!(a == b, "{id} {p}, from {from}");
    }
}

/// Stained Glass draws lead along the object's bounds, a light that is strongest at the center and
/// adds the same to every channel, and panes that widen with Cell Size.
#[test]
fn stained_glass_has_a_lead_frame_and_a_central_light() {
    let src = image(W, H, |_, _| [40, 80, 120, 255]);
    let dark = run("texture.stainedGlass", json!({"lightIntensity": 0}), &src, (W, H));
    let black = |x: usize, y: usize| at(&dark, W, x, y) == [0, 0, 0, 255];
    assert!((0..W).all(|x| black(x, 0) && black(x, H - 1)), "lead along the top and bottom");
    assert!((0..H).all(|y| black(0, y) && black(W - 1, y)), "lead along the sides");
    let lit = run("texture.stainedGlass", json!({"lightIntensity": 5}), &src, (W, H));
    // The light on a pixel of a pane, the same in each channel; none on the lead.
    let light = |x: usize, y: usize| {
        let (a, b) = (at(&lit, W, x, y), at(&dark, W, x, y));
        (b == [40, 80, 120, 255]).then(|| [0, 1, 2].map(|k| a[k].abs_diff(b[k])))
    };
    let around = |cx: usize, cy: usize| {
        let all: Vec<_> = (0..12).flat_map(|y| (0..12).map(move |x| (cx + x, cy + y))).filter_map(|(x, y)| light(x, y)).collect();
        assert!(!all.is_empty() && all.iter().all(|l| l[0].abs_diff(l[1]) <= 1 && l[1].abs_diff(l[2]) <= 1), "{all:?}");
        all.iter().map(|l| f64::from(l[0])).sum::<f64>() / all.len() as f64
    };
    let (center, halfway, corner) = (around(54, 39), around(78, 39), around(3, 3));
    assert!(center > 90.0 && (20.0..center - 20.0).contains(&halfway) && corner == 0.0, "{center}, {halfway}, {corner}");
    let share = |p: Value| {
        let d = run("texture.stainedGlass", p, &src, (W, H));
        d.as_chunks::<4>().0.iter().filter(|p| p[2] < 60).count() as f64 / (W * H) as f64
    };
    let (fine, wide, thick) = (share(json!({"cellSize": 4})), share(json!({"cellSize": 16})), share(json!({"cellSize": 16, "borderThickness": 12})));
    assert!(wide < 0.7 * fine && thick > 1.6 * wide, "{fine}, {wide}, {thick}");
}

#[test]
fn stained_glass_keeps_panes_in_an_opaque_margin() {
    let margin = 20;
    let mut d = image(W, H, |x, y| if (margin..W - margin).contains(&x) && (margin..H - margin).contains(&y) { gray(80) } else { gray(255) });
    let size = Vec2::new((W - 2 * margin) as f64, (H - 2 * margin) as f64);
    fx("texture.stainedGlass", json!({"cellSize": 5, "borderThickness": 4, "lightIntensity": 0})).apply(
        &mut d,
        W,
        H,
        &PixelSpace { size, ..space(W, H) },
    );
    assert!((0..margin / 2).any(|y| (margin..W - margin).any(|x| at(&d, W, x, y) == gray(255))), "white panes in the margin");
    let columns = margin..W - margin;
    assert!(!columns.is_empty());
    for y in [margin - 1, margin, H - margin - 1, H - margin] {
        assert!(columns.clone().all(|x| at(&d, W, x, y) == gray(0)), "lead on both sides of the bounds at row {y}");
    }
}

/// A crystal whose point lies beside the object takes a color of the object, never white or black.
#[test]
fn cells_beside_the_object_take_one_of_its_colors() {
    // Two diagonal bands of pure colors, narrower than a cell.
    let src = image(W, H, |x, y| match (x + 2 * y) % 60 {
        0..5 => [200, 0, 0, 255],
        5..10 => [0, 0, 200, 255],
        _ => [0; 4],
    });
    let d = run("pixelate.crystallize", json!({"cellSize": 30}), &src, (W, H));
    let px = d.as_chunks::<4>().0;
    let original = src.as_chunks::<4>().0;
    assert_eq!(px.len(), original.len(), "pixel count");
    assert!(!px.is_empty(), "pixels to check");
    assert!(px.iter().zip(original).all(|(p, o)| p[3] == o[3]), "coverage stays");
    let covered: Vec<_> = px.iter().filter(|p| p[3] > 0).collect();
    assert!(!covered.is_empty(), "covered pixels to check");
    assert!(covered.iter().all(|p| p[1] == 0 && u16::from(p[0]) + u16::from(p[2]) >= 190), "only red and blue");
}

/// The Texturizer adds the same light to every channel whatever the color, twice as much at twice
/// the relief, and its Canvas has threads 3 points apart that run across the page.
#[test]
fn texturizer_adds_its_relief_to_the_colors() {
    let one = |c: [u8; 4], relief: f64| {
        let d = run("texture.texturizer", json!({ "relief": relief }), &image(W, H, |_, _| c), (W, H));
        d.as_chunks::<4>().0.iter().map(|p| [0, 1, 2].map(|k| i32::from(p[k]) - i32::from(c[k]))).collect::<Vec<_>>()
    };
    let (mid, tinted, twice) = (one(gray(128), 2.0), one([90, 128, 160, 255], 2.0), one(gray(128), 4.0));
    assert!(!mid.is_empty());
    assert_eq!(tinted.len(), mid.len());
    assert_eq!(twice.len(), mid.len());
    assert!(mid.iter().zip(&tinted).all(|(a, b)| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1)), "the color doesn't matter");
    assert!(mid.iter().zip(&twice).all(|(a, b)| (2 * a[0] - b[0]).abs() <= 2), "relief is linear");
    let v = |x: usize, y: usize| f64::from(twice[y * W + x][0]);
    let mean = |f: &dyn Fn(usize, usize) -> f64| (0..H - 6).flat_map(|y| (0..W - 6).map(move |x| (x, y))).map(|(x, y)| f(x, y)).sum::<f64>();
    let same = mean(&|x, y| v(x, y) * v(x, y));
    let (down, down3, across) = (mean(&|x, y| v(x, y) * v(x, y + 1)), mean(&|x, y| v(x, y) * v(x, y + 3)), mean(&|x, y| v(x, y) * v(x + 3, y)));
    assert!(down < 0.0 && down3 > 0.25 * same && across > 0.4 * same, "{} {} {}", down / same, down3 / same, across / same);
}

/// Radial Blur leaves a flat object flat, and its samples leave grain that a higher quality thins out.
#[test]
fn radial_blur_has_less_grain_at_a_higher_quality() {
    let stripes = image(W, H, |x, _| gray(if (x / 4).is_multiple_of(2) { 60 } else { 200 }));
    let rough = |quality: &str| {
        let d = run("blur.radial", json!({"amount": 40, "quality": quality}), &stripes, (W, H));
        let step = |x: usize, y: usize| f64::from(at(&d, W, x, y)[0].abs_diff(at(&d, W, x, y + 1)[0]));
        (20..H - 20).flat_map(|y| (20..45).map(move |x| (x, y))).map(|(x, y)| step(x, y)).sum::<f64>() / (25 * (H - 40)) as f64
    };
    let (draft, good, best) = (rough("draft"), rough("good"), rough("best"));
    assert!(draft > 1.5 * good && good > best, "{draft}, {good}, {best}");
    let flat = image(W, H, |_, _| gray(120));
    let d = run("blur.radial", json!({"amount": 40}), &flat, (W, H));
    // test-lint: allow all-unguarded the ranges hold 30 rows and 40 columns
    assert!((30..60).all(|y| (40..80).all(|x| at(&d, W, x, y) == gray(120))), "no grain without detail");
}

/// Smart Blur blurs each channel by itself: a step past the threshold in one channel stays, and the
/// noise in the others goes.
#[test]
fn smart_blur_blurs_each_channel_by_itself() {
    let src = image(W, H, |x, y| {
        let noise = if (x + y).is_multiple_of(2) { 0 } else { 10 };
        [if x < 60 { 40 } else { 200 }, 100 + noise, 150 - noise, 255]
    });
    let d = run("blur.smart", json!({}), &src, (W, H));
    for x in [30, 58, 59, 60, 61, 90] {
        let p = at(&d, W, x, 45);
        assert_eq!(p[0], if x < 60 { 40 } else { 200 }, "{x}: the step stays");
        assert!((103..=107).contains(&p[1]) && (143..=147).contains(&p[2]), "{x}: {p:?}");
    }
}

/// A thin line past the threshold stops Smart Blur: the grays on its two sides don't reach each
/// other, though they are close; without the line they do.
#[test]
fn smart_blur_does_not_look_across_an_edge() {
    let side = |line: bool| {
        let src = image(W, H, |x, _| if line && x == 60 { gray(255) } else { gray(if x < 60 { 100 } else { 116 }) });
        let d = run("blur.smart", json!({"radius": 6}), &src, (W, H));
        (at(&d, W, 58, 45)[0], at(&d, W, 62, 45)[0])
    };
    assert_eq!(side(true), (100, 116));
    let (left, right) = side(false);
    assert!(left > 100 && right < 116, "{left}, {right}");
}

/// More quality and more radius blur more, and the blur is the same at twice the resolution.
#[test]
fn smart_blur_grows_with_quality_and_radius_at_any_resolution() {
    // A step of 12 levels, under the threshold: how far from it the grays still change.
    let ramp = |p: Value, px: f64| {
        let (w, h) = ((120.0 / px) as usize, 12);
        let mut d = image(w, h, |x, _| gray(if x < w / 2 { 100 } else { 112 }));
        fx("blur.smart", p).apply(&mut d, w, h, &PixelSpace { to_doc: Affine::scale(px), px, ..space(w, h) });
        (0..w).filter(|x| !matches!(at(&d, w, *x, 6)[0], 100 | 112)).count() as f64 * px
    };
    let low = ramp(json!({"radius": 6, "quality": "low"}), 1.0);
    let high = ramp(json!({"radius": 6, "quality": "high"}), 1.0);
    let wide = ramp(json!({"radius": 40, "quality": "low"}), 1.0);
    assert!(low < high && low < wide, "{low}, {high}, {wide}");
    let fine = ramp(json!({"radius": 6, "quality": "low"}), 0.25);
    assert!((low - fine).abs() <= 2.0, "{low} and {fine}");
    let wide_fine = ramp(json!({"radius": 40, "quality": "low"}), 0.125);
    assert!((wide - wide_fine).abs() <= 2.0, "{wide} and {wide_fine}");
}

/// On a fine raster, where Smart Blur reads far pixels in blocks, the two grays of a stripe two
/// pixels wide still blend.
#[test]
fn smart_blur_blends_within_a_thin_stripe_on_a_fine_raster() {
    let (w, h) = (80, 80);
    let mut d = image(w, h, |x, _| match x {
        40 => gray(100),
        41 => gray(112),
        _ => [0; 4],
    });
    fx("blur.smart", json!({"radius": 12})).apply(&mut d, w, h, &PixelSpace { to_doc: Affine::scale(0.05), px: 0.05, ..space(w, h) });
    let (a, b) = (at(&d, w, 40, 40), at(&d, w, 41, 40));
    assert!(a[0] > 101 && b[0] < 111 && a[3] == 255 && b[3] == 255, "{a:?} {b:?}");
    assert_eq!(at(&d, w, 39, 40), [0; 4]);
}

#[test]
fn smart_blur_keeps_a_mirrored_strip_on_a_fine_raster() {
    let len = 216;
    let px = 0.1;
    let f = fx("blur.smart", json!({"radius": 100, "threshold": 100, "quality": "high"}));
    for (w, h) in [(len, 1), (1, len)] {
        let mut d = image(w, h, |x, y| {
            let k = x + y;
            match k.min(len - 1 - k) {
                0..8 => gray(128),
                8..18 => gray(100),
                _ => [0; 4],
            }
        });
        f.apply(&mut d, w, h, &PixelSpace { to_doc: Affine::scale(px), px, ..space(w, h) });
        let strip = d.as_chunks::<4>().0;
        assert_eq!(strip.len(), len);
        for (k, (a, b)) in strip.iter().zip(strip.iter().rev()).take(len / 2).enumerate() {
            assert!((0..4).all(|c| a[c].abs_diff(b[c]) <= 1), "{w} by {h} at {k}: {a:?}, {b:?}");
        }
    }
}

/// The largest difference that `margin` clear pixels on each side of the raster `src` make to what
/// the effect draws on it.
fn margin_changes(id: &str, p: &Value, src: &[u8], (w, h): (usize, usize), margin: usize, px: f64) -> u8 {
    let f = fx(id, p.clone());
    let object = PixelSpace { to_doc: Affine::scale(px), px, center: Point::new(w as f64 * px / 2.0, h as f64 * px / 2.0), ..space(w, h) };
    let object = PixelSpace { size: Vec2::new(w as f64 * px, h as f64 * px), ..object };
    let mut tight = src.to_vec();
    f.apply(&mut tight, w, h, &object);
    assert_ne!(tight, src, "{id} {p} draws something");
    let (wide_w, wide_h) = (w + 2 * margin, h + 2 * margin);
    let inside = |x: usize, y: usize| (margin..margin + w).contains(&x) && (margin..margin + h).contains(&y);
    let mut wide = image(wide_w, wide_h, |x, y| if inside(x, y) { at(src, w, x - margin, y - margin) } else { [0; 4] });
    let shift = -(margin as f64);
    f.apply(&mut wide, wide_w, wide_h, &PixelSpace { to_doc: Affine::scale(px) * Affine::translate((shift, shift)), ..object });
    let part = image(w, h, |x, y| at(&wide, wide_w, x + margin, y + margin));
    assert_eq!(part.len(), tight.len());
    tight.iter().zip(&part).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// Clear pixels around the object don't change Smart Blur, also where it looks farther than the
/// object's own raster reaches: in Overlay Edge on art too faint to have edges, and in Edge Only,
/// whose blurred copy spreads into them.
#[test]
fn smart_blur_is_the_same_in_a_larger_raster() {
    for (mode, [left, right, alpha]) in [("normal", [100, 140, 255]), ("overlayEdge", [40, 55, 100])] {
        let p = json!({"radius": 12, "threshold": 100, "quality": "medium", "blurMode": mode});
        for (w, h) in [(17, 1), (1, 17)] {
            let src = image(w, h, |x, y| {
                let v = if x + y < 8 { left } else { right };
                [v, v, v, alpha]
            });
            assert_eq!(margin_changes("blur.smart", &p, &src, (w, h), 150, 0.05), 0, "{mode}, {w} by {h}");
        }
    }
    let src = image(60, 60, |x, _| if x < 55 { [0, 40, 40, 40] } else { [255, 0, 0, 255] });
    let p = json!({"radius": 40, "threshold": 40, "quality": "low", "blurMode": "edgeOnly"});
    assert_eq!(margin_changes("blur.smart", &p, &src, (60, 60), 50, 1.0), 0, "edgeOnly");
}

/// Clear pixels around the object don't change the crystals and panes along its bounds, whose points
/// can lie just past them, nor the relief and the grain. (A channel can round to the next level.)
#[test]
fn cells_relief_and_grain_are_the_same_in_a_larger_raster() {
    let (w, h) = (96, 72);
    let src = image(w, h, |x, y| [(x * 37 % 251) as u8, (y * 53 % 241) as u8, ((x / 5 + y / 3) % 2 * 200) as u8, 255]);
    for (id, p) in [
        ("pixelate.crystallize", json!({"cellSize": 3})),
        ("texture.stainedGlass", json!({"cellSize": 2, "borderThickness": 1})),
        ("texture.texturizer", json!({})),
        ("blur.radial", json!({"amount": 20})),
    ] {
        let most = margin_changes(id, &p, &src, (w, h), 20, 0.25);
        assert!(most <= 1, "{id} {p}: {most}");
    }
}

/// The crystals and panes along the object's bounds are also the same in a larger raster where the
/// softening of their colors is narrower than a pixel and reaches only the pixel beside each.
#[test]
fn cells_softened_under_a_pixel_are_the_same_in_a_larger_raster() {
    let (w, h) = (96, 72);
    let src = image(w, h, |x, y| [(x * 37 % 251) as u8, (y * 53 % 241) as u8, ((x / 5 + y / 3) % 2 * 200) as u8, 255]);
    for (id, p) in [("pixelate.crystallize", json!({"cellSize": 3})), ("texture.stainedGlass", json!({"cellSize": 2, "borderThickness": 1}))] {
        let most = margin_changes(id, &p, &src, (w, h), 20, 1.0);
        assert!(most <= 1, "{id} {p}: {most}");
    }
}

/// NTSC Colors darkens each color past the signal's limits and keeps its hue: the primaries and
/// secondaries it changes turn to 181 or 210, and yellow, blue, grays and dull colors stay.
#[test]
fn ntsc_colors_darken_what_the_signal_cannot_carry() {
    for (color, want) in [
        ([255, 0, 0, 255], [181, 0, 0, 255]),
        ([0, 255, 0, 255], [0, 210, 0, 255]),
        ([0, 255, 255, 255], [0, 181, 181, 255]),
        ([255, 0, 255, 255], [210, 0, 210, 255]),
        ([255, 255, 0, 255], [255, 255, 0, 255]),
        ([0, 0, 255, 255], [0, 0, 255, 255]),
        ([128, 128, 128, 255], [128, 128, 128, 255]),
        ([170, 60, 60, 255], [170, 60, 60, 255]),
        // Premultiplied: half covered.
        ([128, 0, 0, 128], [91, 0, 0, 128]),
        ([0, 0, 0, 0], [0, 0, 0, 0]),
    ] {
        assert_eq!(run("video.ntscColors", json!({}), &color, (1, 1)), want, "{color:?}");
    }
}
