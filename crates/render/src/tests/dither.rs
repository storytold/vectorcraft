//! Dithered gradient fills: fine noise instead of bands, the same colours on average, the same
//! pixels on every render, and nothing changed without dither or on strokes.

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Node};

const W: u32 = 400;
const H: u32 = 40;

/// A shallow grey ramp, #404040 → #4a4a4a: ten levels over 400 pixels, bands 40 pixels wide.
fn shallow(kind: GradientKind, dither: bool) -> Paint {
    let mut g =
        Gradient::new(kind, vec![GradientStop::new(0.0, Color::rgb8(0x40, 0x40, 0x40)), GradientStop::new(1.0, Color::rgb8(0x4a, 0x4a, 0x4a))]);
    g.dither = dither;
    Paint::Gradient(Box::new(GradientPaint::new(g)))
}

/// A W × H document with a rectangle over it painted `fill`, stroked `stroke` 10 wide.
fn doc(fill: Paint, stroke: Paint) -> Document {
    let mut d = Document::new(W as f64, H as f64);
    let id = d.alloc_id();
    let n = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, W as f64, H as f64)), Appearance::basic(fill, stroke, 10.0));
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    d
}

fn render(d: &Document, xf: Affine) -> Rendered {
    Renderer::new().render(d, W, H, xf, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

/// The longest run of identical pixels along row `y` (the stroke's 5 pixels at each end left out).
fn longest_run(r: &Rendered, y: u32) -> usize {
    let row: Vec<[u8; 4]> = (5..W - 5).map(|x| r.pixel(x, y)).collect();
    row.chunk_by(|a, b| a == b).map(<[_]>::len).max().unwrap_or(0)
}

#[test]
fn a_dithered_shallow_gradient_has_no_bands_where_the_plain_one_does() {
    let plain = render(&doc(shallow(GradientKind::Linear, false), Paint::None), Affine::IDENTITY);
    let dithered = render(&doc(shallow(GradientKind::Linear, true), Paint::None), Affine::IDENTITY);
    for y in [3, 20, 36] {
        assert!(longest_run(&plain, y) >= 30, "the plain ramp bands: row {y}, longest run {}", longest_run(&plain, y));
        assert!(longest_run(&dithered, y) <= 12, "dithered: row {y}, longest run {}", longest_run(&dithered, y));
    }
    // The noise moves no colour: each 20-pixel stretch averages what the plain ramp does.
    for x0 in (0..W).step_by(20) {
        let mean = |r: &Rendered| {
            (x0..x0 + 20).flat_map(|x| (0..H).map(move |y| (x, y))).map(|(x, y)| f64::from(r.pixel(x, y)[0])).sum::<f64>() / f64::from(20 * H)
        };
        assert!((mean(&plain) - mean(&dithered)).abs() < 0.35, "x {x0}: {} vs {}", mean(&plain), mean(&dithered));
    }
    // Noise of at most a level or so either way.
    for (x, y) in [(10, 10), (200, 20), (390, 30)] {
        let (a, b) = (i32::from(plain.pixel(x, y)[0]), i32::from(dithered.pixel(x, y)[0]));
        assert!((a - b).abs() <= 2, "({x}, {y}): {a} vs {b}");
    }
}

/// On the ink planes, dither's noise adds no cyan or yellow to a magenta gradient.
#[test]
fn a_dithered_gradient_has_only_its_own_inks_on_the_ink_planes() {
    let b = Rect::new(0.0, 0.0, 64.0, 4.0);
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.5, 0.0, 0.0))];
    let g = GradientPaint::new(Gradient { dither: true, ..Gradient::new(GradientKind::Linear, stops) });
    let [noisy, plain] = [true, false].map(|fill| dither::rasterize(&g, b, b, 64, 4, [0..64, 0..4], crate::ink::Ink::Cmy, fill));
    assert!(noisy.data() != plain.data(), "the magenta has noise");
    assert_eq!(noisy.data().iter().filter(|p| [p.r, p.b] != [255; 2]).count(), 0, "cyan and yellow stay without ink");
}

#[test]
fn dithered_renders_are_the_same_every_time() {
    let d = doc(shallow(GradientKind::Radial, true), Paint::None);
    let (a, b) = (render(&d, Affine::IDENTITY), render(&d, Affine::IDENTITY));
    // test-lint: allow all-unguarded the ranges cover the fixed W by H view
    assert!((0..H).all(|y| (0..W).all(|x| a.pixel(x, y) == b.pixel(x, y))));
    // And with the grid drawn afresh on another renderer, panned by a whole pixel.
    let moved = Renderer::new().render(
        &d,
        W,
        H,
        Affine::translate((1.0, 0.0)),
        &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() },
    );
    // test-lint: allow all-unguarded the ranges cover the fixed W by H view
    assert!((0..H).all(|y| (1..W).all(|x| moved.pixel(x, y) == a.pixel(x - 1, y))), "the noise moves with the art");
}

#[test]
fn dither_leaves_strokes_and_undithered_fills_as_they_were() {
    // Dither applies to fills only: a stroke draws its gradient as before.
    let fill = Paint::solid(Color::WHITE);
    let a = render(&doc(fill.clone(), shallow(GradientKind::Linear, false)), Affine::IDENTITY);
    let b = render(&doc(fill, shallow(GradientKind::Linear, true)), Affine::IDENTITY);
    // test-lint: allow all-unguarded the ranges cover the fixed W by H view
    assert!((0..H).all(|y| (0..W).all(|x| a.pixel(x, y) == b.pixel(x, y))), "a dithered gradient on a stroke draws as an undithered one");
    // Off: the vector gradient, its bands where they always were.
    let plain = render(&doc(shallow(GradientKind::Linear, false), Paint::None), Affine::IDENTITY);
    assert_eq!(plain.pixel(0, 20)[0], 0x40);
    assert_eq!(plain.pixel(W - 1, 20)[0], 0x4a);
}

#[test]
fn a_zoomed_or_rotated_dithered_gradient_keeps_its_colours() {
    for xf in [Affine::scale(3.0), Affine::rotate_about(0.3, craft_geom::Point::new(200.0, 20.0)), Affine::scale(40.0)] {
        let plain = render(&doc(shallow(GradientKind::Linear, false), Paint::None), xf);
        let dithered = render(&doc(shallow(GradientKind::Linear, true), Paint::None), xf);
        for (x, y) in [(50, 10), (150, 20), (250, 30)] {
            let (a, b) = (plain.pixel(x, y), dithered.pixel(x, y));
            let diffs: Vec<u8> = a.iter().zip(b).map(|(p, q)| p.abs_diff(q)).collect();
            assert_eq!(diffs.len(), 4, "{xf:?} ({x}, {y}): {a:?} vs {b:?}");
            assert!(diffs.iter().all(|&g| g <= 2), "{xf:?} ({x}, {y}): {a:?} vs {b:?}");
        }
    }
}

#[test]
fn a_large_dithered_box_mostly_off_screen_samples_only_what_shows() {
    // A 2000-unit square, the shallow ramp across it: a 2048-cell grid a side, 16 MiB.
    const S: u32 = 2000;
    let mut d = Document::new(f64::from(S), f64::from(S));
    let id = d.alloc_id();
    let n = Node::path(
        id,
        shapes::rectangle(Rect::new(0.0, 0.0, f64::from(S), f64::from(S))),
        Appearance::basic(shallow(GradientKind::Linear, true), Paint::None, 0.0),
    );
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let whole = Renderer::new().render(&d, S, S, Affine::IDENTITY, &opts);
    // A 64-pixel view of its middle draws the pixels the whole render has there...
    let mut part = None;
    let bytes = dither::grid_bytes_after(|| part = Some(Renderer::new().render(&d, 64, 64, Affine::translate((-1000.0, -1000.0)), &opts)));
    let part = part.unwrap();
    // test-lint: allow all-unguarded the ranges cover the 64 by 64 view
    assert!((0..64).all(|y| (0..64).all(|x| part.pixel(x, y) == whole.pixel(1000 + x, 1000 + y))), "the view draws what the whole render does");
    // ...from the cells around it only, not the whole grid.
    assert!(bytes > 0 && bytes <= 512 * 512 * 4, "{bytes} bytes of grid for a 64-pixel view");
}

#[test]
fn a_dithered_gradient_without_stops_draws_nothing_and_samples_nothing() {
    for (kind, dithered) in [(GradientKind::Linear, true), (GradientKind::Diamond, false), (GradientKind::Diamond, true)] {
        let mut g = Gradient::new(kind, Vec::new());
        g.dither = dithered;
        let d = doc(Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None);
        let mut r = None;
        let bytes = dither::grid_bytes_after(|| r = Some(render(&d, Affine::IDENTITY)));
        assert_eq!(bytes, 0, "{kind:?}: no grid is sampled");
        let r = r.unwrap();
        assert_eq!((r.width, r.height), (W, H));
        assert_eq!(r.pixels.len(), (W * H * 4) as usize);
        assert!((0..H).all(|y| (0..W).all(|x| r.pixel(x, y) == [255, 255, 255, 255])), "{kind:?}: nothing is drawn");
    }
}

#[test]
fn diamond_pixel_paint_matches_the_reference_for_each_stop_list() {
    use crate::ink::Ink;
    use vectorcraft_color::GradientMethod;
    use vello_cpu::peniko::ColorStop;

    let bounds = Rect::new(0.0, 0.0, 96.0, 96.0);
    let document = Document::new(96.0, 96.0);
    let symbols = document.symbol_boxes().quick();
    let opts = RenderOptions::default();
    let frame = Frame {
        mt: false,
        exact_pans: true,
        patch: None,
        doc: &document,
        brush_plate: None,
        symbols: &symbols,
        view: Affine::IDENTITY,
        visible: bounds,
        px: 1.0,
        coarser: 1.0,
        opts: &opts,
        hidden_inputs: Frame::hidden_inputs(&opts),
        ink: Ink::Display,
        output: Affine::IDENTITY,
        plates: None,
        unseparated: None,
        bitmap_source: None,
        mask_source: None,
        unseparated_art: None,
        neutral_editor_marks: false,
        editor_reference: 255,
        editor_marks: None,
        blended_editor_marks: None,
        blending_editor_marks: false,
        editor_probe: None,
    };
    let pixels = |mut ctx: RenderContext, drawn: bool| {
        if drawn {
            ctx.fill_rect(&bounds);
        }
        ctx.flush();
        let mut pm = Pixmap::new(96, 96);
        ctx.render(&mut pm, &mut Resources::new());
        pm
    };
    for (count, method) in [(2, GradientMethod::Classic), (8, GradientMethod::Perceptual), (0, GradientMethod::Classic)] {
        let stops = (0..count)
            .map(|index| {
                let color = if index % 2 == 0 { Color::rgb8(35, 75, 230) } else { Color::rgb8(232, 171, 30) };
                GradientStop::new(index as f32 / (count - 1) as f32, color)
            })
            .collect();
        let mut gradient = Gradient::new(GradientKind::Diamond, stops);
        gradient.method = method;
        let g = GradientPaint::new(gradient);
        let mut old = crate::threads::single_threaded_context(96, 96);
        // The previous paint route expanded and converted the vector stops, then used the
        // pixel painter for Diamond. Empty expanded lists returned without painting.
        let adjusted = frame.ink.gradient(&g.gradient);
        let gradient = adjusted.as_ref().unwrap_or(&g.gradient);
        let ink = if adjusted.is_some() { frame.ink.base() } else { frame.ink };
        let stops: Vec<ColorStop> = gradient.expanded_stops().iter().map(|(o, c, a)| ColorStop::from((*o, ink.color(c, *a)))).collect();
        let reference = !stops.is_empty() && dither::set_dithered_paint(&mut old, &g, bounds, bounds, &frame, false);

        let mut new = crate::threads::single_threaded_context(96, 96);
        let actual = paint::set_paint(&mut new, &Paint::Gradient(Box::new(g)), bounds, &frame, &mut Renderer::new());
        assert_eq!(actual, reference, "{count} stops paint result");
        assert_eq!(actual, count > 0);
        assert!(pixels(new, actual).data_as_u8_slice() == pixels(old, reference).data_as_u8_slice(), "{count} stops: exact reference pixels");
    }
}

/// Blue to yellow across the document, mixed `method`'s way, dithered or not.
fn blue_yellow(method: vectorcraft_color::GradientMethod, dither: bool) -> Paint {
    let mut g = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::rgb(0.0, 0.0, 1.0)), GradientStop::new(1.0, Color::rgb(1.0, 1.0, 0.0))],
    );
    (g.method, g.dither) = (method, dither);
    Paint::Gradient(Box::new(GradientPaint::new(g)))
}

/// Gradients drawn as a grid that differ only in the curve of their midpoints don't share it.
#[test]
fn a_dithered_gradient_follows_its_own_midpoint_curve() {
    use vectorcraft_color::MidpointCurve::{Smooth, Straight};
    for curve in [Straight, Smooth] {
        let Paint::Gradient(mut g) = blue_yellow(vectorcraft_color::GradientMethod::Classic, true) else { panic!("a gradient") };
        (g.gradient.stops[0].midpoint, g.gradient.midpoints) = (0.8, curve);
        let want = g.gradient.sample((W / 2) as f32 / W as f32).0.to_rgb()[0] * 255.0;
        let got = render(&doc(Paint::Gradient(g), Paint::None), Affine::IDENTITY).pixel(W / 2, 20)[0];
        assert!((f32::from(got) - want).abs() < 6.0, "{curve:?}: {got} is not {want}");
    }
}

#[test]
fn a_dithered_perceptual_gradient_is_the_perceptual_mix_with_noise() {
    use vectorcraft_color::GradientMethod::{Classic, Perceptual};
    // Classic first: the two share stops and box, and must not share a dithered grid.
    let classic = render(&doc(blue_yellow(Classic, true), Paint::None), Affine::IDENTITY);
    let dithered = render(&doc(blue_yellow(Perceptual, true), Paint::None), Affine::IDENTITY);
    // Each pixel within a level or so of the perceptual mix across it (its grid cell's centre lies
    // in it; the noise, rounding, and the mix's stops within half a level), and dither's noise
    // moving many off the rounded mix at its centre.
    let Paint::Gradient(want) = blue_yellow(Perceptual, false) else { panic!("a gradient") };
    let mix = |x: f32| want.gradient.sample(x / W as f32).0.to_rgb().map(|v| v.clamp(0.0, 1.0) * 255.0);
    let mut noisy = 0;
    for x in 5..W - 5 {
        let p = dithered.pixel(x, 20);
        let (a, m, b) = (mix(x as f32), mix(x as f32 + 0.5), mix(x as f32 + 1.0));
        let near = |k: usize| (a[k].min(b[k]) - 2.0..=a[k].max(b[k]) + 2.0).contains(&f32::from(p[k]));
        assert!((0..3).all(near), "({x}, 20): {p:?} vs {a:?} to {b:?}");
        noisy += usize::from((0..3).any(|k| p[k] != m[k].round() as u8));
    }
    assert!(noisy > 100, "dither's noise: {noisy} pixels off the rounded mix");
    // The middle: a blue-grey (OKLab), where Classic+Dither gives the display RGB mid grey.
    let [r, g, b, _] = dithered.pixel(W / 2, 20).map(i32::from);
    assert!(b > r + 20 && b > g + 10, "perceptual: {:?}", [r, g, b]);
    let [r, g, b, _] = classic.pixel(W / 2, 20).map(i32::from);
    assert!((r - b).abs() <= 4 && (g - b).abs() <= 4, "classic: {:?}", [r, g, b]);
}
