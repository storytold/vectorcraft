//! The colors of a CMYK document: the canvas draws Gray, RGB and Lab colors in the inks they separate
//! into, and the files hold the colors those show.

use vectorcraft_color::{Freeform, FreeformPoint, GradientGeom, GradientKind};
use vectorcraft_doc::ColorMode;

use super::*;
use crate::scene::Op;

const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

/// A 100 × 100 pt document in `mode`, whose gradients are sampled at one pixel a point.
fn page(mode: ColorMode) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, mode);
    d.raster_effects_ppi = 72.0;
    d
}

/// The canvas's colors of `d` at the pixels `points` of its artboard, one pixel a point, with black
/// ink alone at 100% shown as black.
fn on_canvas(d: &Document, points: &[(usize, usize)]) -> Vec<[u8; 3]> {
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), rich_black: true, ..Default::default() };
    let drawn = vectorcraft_render::Renderer::new().render_region_with(d, d.artboards[0].rect, 1.0, &opts);
    let (width, pixels) = (drawn.width as usize, drawn.to_straight());
    points.iter().map(|(x, y)| (y * width + x) * 4).map(|at| [pixels[at], pixels[at + 1], pixels[at + 2]]).collect()
}

fn near(a: [u8; 3], b: [u8; 3], most: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= most)
}

fn rgb8(c: Color) -> [u8; 3] {
    let [r, g, b, _] = c.to_rgba8(1.0);
    [r, g, b]
}

/// Solid fills and strokes have the canvas's colors in a CMYK document, and their own in an RGB one.
#[test]
fn solid_colors_are_those_the_canvas_shows() {
    let colors = [Color::gray(0.5), Color::gray(1.0), BLUE, Color::lab(50.0, 60.0, 40.0)];
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let mut d = page(mode);
        let mut points = vec![];
        for (i, c) in colors.into_iter().enumerate() {
            let y = 5.0 + 20.0 * i as f64;
            add(&mut d, path(shapes::rectangle(Rect::new(10.0, y, 30.0, y + 10.0)), Paint::solid(c), Paint::None, 0.0));
            let line = PathData::from_bezpath(&craft_geom::BezPath::from_svg(&format!("M50 {} L90 {}", y + 5.0, y + 5.0)).unwrap());
            add(&mut d, path(line, Paint::None, Paint::solid(c), 8.0));
            points.extend([(20, y as usize + 5), (70, y as usize + 5)]);
        }
        let (ops, _) = scene_for(&d, d.artboards[0].rect, Kind::Emf).run();
        let written: Vec<[u8; 3]> = ops
            .iter()
            .filter_map(|op| match op {
                Op::Fill { rgb, .. } => Some(*rgb),
                Op::Stroke { pen, .. } => Some(pen.rgb),
                _ => None,
            })
            .collect();
        let shown = on_canvas(&d, &points);
        assert_eq!(written.len(), points.len(), "{mode:?}");
        for (i, (got, want)) in written.iter().zip(&shown).enumerate() {
            assert!(near(*got, *want, 8), "{mode:?}, {:?}: {got:?}, not {want:?}", colors[i / 2]);
        }
        assert_eq!(written[0] == rgb8(colors[0]), mode == ColorMode::Rgb, "{mode:?}: {:?}", written[0]);
        assert_eq!(written[2], [0; 3], "{mode:?}: black ink alone");
    }
}

/// The image of a gradient, freeform or not, has the canvas's colors in a CMYK document.
#[test]
fn gradient_images_have_the_colors_the_canvas_shows() {
    let linear = |colors: [Color; 2]| {
        let stops = colors.into_iter().zip([0.0, 1.0]).map(|(c, at)| GradientStop::new(at, c)).collect();
        GradientPaint::new(Gradient { stops, ..Gradient::default() })
    };
    let freeform = |colors: [Color; 2], side: f64| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
        let points = colors.into_iter().zip([0.1, 0.9]).map(|(c, x)| FreeformPoint::new(Point::new(x * side, 0.5 * side), c)).collect();
        g.set_freeform(Freeform { points, ..Default::default() });
        g
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    let labs = [Color::lab(50.0, 60.0, 40.0), Color::lab(60.0, -40.0, 30.0)];
    for (what, g, side) in [
        ("linear", linear([red, BLUE]), 100),
        ("linear, of two models", linear([Color::gray(0.5), BLUE]), 100),
        ("linear, of black ink alone", linear([Color::gray(1.0), Color::gray(1.0)]), 100),
        ("freeform", freeform([red, BLUE], 100.0), 100),
        ("freeform, of two models", freeform([Color::gray(0.5), BLUE], 100.0), 100),
        ("freeform, in Lab", freeform(labs, 100.0), 100),
        ("freeform, in Lab without resampling", freeform(labs, 60.0), 60),
    ] {
        let mut d = page(ColorMode::Cmyk);
        let rect = Rect::new(0.0, 0.0, side as f64, side as f64);
        add(&mut d, path(shapes::rectangle(rect), Paint::Gradient(Box::new(g)), Paint::None, 0.0));
        let images = image_pixels(&d, Kind::Emf);
        assert_eq!((images.len(), images[0].len()), (1, side * side), "{what}");
        let points = [12, 50, 88].map(|x| (x * side / 100, side / 2));
        let written = points.map(|(x, y)| [0, 1, 2].map(|i| images[0][y * side + x][i]));
        for (got, want) in written.into_iter().zip(on_canvas(&d, &points)) {
            assert!(near(got, want, 12), "{what}: {got:?}, not {want:?}");
        }
    }
}

/// Past the end of a mixed-model gradient, a Gray 100% stop pads with plain black.
#[test]
fn mixed_gradient_pads_with_plain_black() {
    let mut d = page(ColorMode::Cmyk);
    let stops = vec![GradientStop::new(0.0, BLUE), GradientStop::new(1.0, Color::gray(1.0))];
    let mut g = GradientPaint::new(Gradient { stops, ..Gradient::default() });
    g.geom = Some(GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(50.0, 50.0), focal: None, aspect: 1.0 });
    add(&mut d, path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0));

    let (x, y) = (75, 50);
    let images = image_pixels(&d, Kind::Emf);
    let written = [0, 1, 2].map(|i| images[0][y * 100 + x][i]);
    assert_eq!(written, [0; 3]);
    assert_eq!(written, on_canvas(&d, &[(x, y)])[0]);
}

/// A last stop in Gray 100% colors only the part of a gradient past the stops before it, also when its own
/// offset lies before theirs.
#[test]
fn a_last_black_stop_shows_only_past_the_stops_before_it() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    // The offsets of the last two stops, the first color, where the gradient ends, and whether the pixel at
    // 75.5 points shows the last stop.
    for (offsets, first, end, black) in [
        ([1.0, 0.5], Color::WHITE, 100.0, false),
        ([1.0, 0.25], red, 100.0, false),
        ([0.5, 0.5], red, 100.0, true),
        ([0.5, 0.75], red, 100.0, true),
        ([1.0, 0.5], Color::WHITE, 50.0, true),
    ] {
        let mut d = page(ColorMode::Cmyk);
        let [second, last] = offsets;
        let stops = vec![GradientStop::new(0.0, first), GradientStop::new(second, BLUE), GradientStop::new(last, Color::gray(1.0))];
        let mut g = GradientPaint::new(Gradient { stops, ..Gradient::default() });
        g.geom = Some(GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(end, 50.0), focal: None, aspect: 1.0 });
        add(&mut d, path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0));
        let (x, y) = (75, 50);
        let images = image_pixels(&d, Kind::Emf);
        let written = [0, 1, 2].map(|i| images[0][y * 100 + x][i]);
        let shown = on_canvas(&d, &[(x, y)])[0];
        assert_eq!((written == [0; 3], shown == [0; 3]), (black, black), "stops at {offsets:?} to {end}: {written:?}, {shown:?}");
        assert!(near(written, shown, 12), "stops at {offsets:?} to {end}: {written:?}, not {shown:?}");
    }
}

/// Gray just below 100% follows the ink ramp even next to a plain-black stop.
#[test]
fn gray_gradient_near_black_has_the_color_the_canvas_shows() {
    let mut d = page(ColorMode::Cmyk);
    let stops = vec![GradientStop::new(0.0, Color::gray(1.0)), GradientStop::new(1.0, Color::gray(0.5))];
    let g = GradientPaint::new(Gradient { stops, ..Gradient::default() });
    add(&mut d, path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0));

    // The pixel center is 1.5% along the ramp, where the black plate is below 100%.
    let (x, y) = (1, 50);
    let images = image_pixels(&d, Kind::Emf);
    let written = [0, 1, 2].map(|i| images[0][y * 100 + x][i]);
    let shown = on_canvas(&d, &[(x, y)])[0];
    assert!(near(written, shown, 8), "{written:?}, not {shown:?}");
}

/// A gradient written as one color is the average of the colors its stops show in the inks.
#[test]
fn a_flat_gradient_averages_the_colors_its_stops_show() {
    let stops = [Color::gray(0.5), BLUE];
    let g = Gradient { stops: stops.into_iter().zip([0.0, 1.0]).map(|(c, at)| GradientStop::new(at, c)).collect(), ..Gradient::default() };
    let mut d = page(ColorMode::Cmyk);
    let fill = Paint::Gradient(Box::new(GradientPaint::new(g)));
    add(&mut d, path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), fill, Paint::None, 0.0));
    let (ops, _) = scene_for(&d, d.artboards[0].rect, Kind::Wmf).run();
    let written = ops.iter().find_map(|op| if let Op::Fill { rgb, .. } = op { Some(*rgb) } else { None }).expect("the fill");
    let [a, b] = stops.map(|c| rgb8(c.separated()));
    let want = [0, 1, 2].map(|i| a[i].midpoint(b[i]));
    assert!(near(written, want, 1), "{written:?}, not {want:?}");
}

/// An image colored with a fill has the color the fill shows in the inks, and an opaque one its tints.
#[test]
fn colored_images_have_the_color_the_canvas_shows() {
    for opaque in [false, true] {
        let mut d = page(ColorMode::Cmyk);
        let image = image_node(&mut d, grays_png(), 4, 1, Affine::translate((20.0, 20.0)));
        add(&mut d, colored(image, Paint::solid(BLUE), opaque));
        let pixels = image_pixels(&d, Kind::Emf);
        assert_eq!(pixels[0][0][..3], rgb8(BLUE.separated()), "opaque: {opaque}");
        let gray = if opaque { BLUE.tinted(128.0 / 255.0) } else { BLUE };
        assert_eq!(pixels[0][1][..3], rgb8(gray.separated()), "opaque: {opaque}");
    }
}

/// A deep image with a profile and a fill is as dark at a low opacity as the canvas shows it: the
/// opacity becomes 8-bit once its pixels are in sRGB.
#[test]
fn a_deep_image_with_a_profile_keeps_its_darkness_at_a_low_opacity() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    let img = Image::from_u16(1, 1, ChannelLayout::GrayA, &[30_000, 200]).unwrap().with_icc(Some(linear_gray_profile()));
    let bytes = craft_image_codecs::encode(&img, Format::Png, &EncodeOptions { embed_icc: true, ..Default::default() }).unwrap();
    let mut d = page(ColorMode::Rgb);
    let image = image_node(&mut d, bytes, 1, 1, Affine::translate((20.0, 20.0)));
    add(&mut d, colored(image, Paint::solid(BLUE), true));
    let [r, g, b, a] = image_pixels(&d, Kind::Emf)[0][0];
    // 30,000 / 65,535 of the light is 0.458, which sRGB holds as 180.
    assert_eq!((b, a), (255, 1));
    assert!(r.abs_diff(180) <= 1 && g.abs_diff(180) <= 1, "{r} and {g}");
}

/// Flattened patterns give the document's shown paint, while plain solids give their authored paint.
#[test]
fn painted_layers_show_pattern_inks_and_keep_plain_rgb_paint() {
    let mut d = page(ColorMode::Cmyk);
    let tile = path(shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Paint::solid(BLUE), Paint::None, 0.0);
    d.patterns.push(PatternDef::new("Blue square", vec![Arc::new(tile)]));
    add(&mut d, path(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), pattern("Blue square"), Paint::None, 0.0));
    add(&mut d, path(shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)), Paint::solid(BLUE), Paint::None, 0.0));

    let art = painted_layers(&d, d.artboards[0].rect).unwrap();
    let fills: Vec<_> = art
        .layers
        .iter()
        .flat_map(|(_, items)| items)
        .filter_map(|item| match item {
            Painted::Fill { paint, .. } => Some(paint.as_ref().and_then(Paint::color)),
            _ => None,
        })
        .collect();
    assert_eq!(fills, [Some(BLUE.separated()), Some(BLUE)]);
}

#[test]
fn a_missing_pattern_is_written_as_neutral_gray() {
    let mut d = page(ColorMode::Cmyk);
    let rect = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    add(&mut d, path(rect, pattern("Missing"), pattern("Missing"), 1.0));
    let (ops, _) = scene_for(&d, d.artboards[0].rect, Kind::Wmf).run();
    assert!(matches!(&ops[..], [Op::Fill { rgb, .. }, Op::Stroke { pen, .. }] if *rgb == [128; 3] && pen.rgb == [128; 3]));
}

/// The swatches of [`painted_layers`] have the colors the document shows.
#[test]
fn painted_layers_give_swatches_in_the_colors_the_document_shows() {
    for (mode, want) in [(ColorMode::Cmyk, BLUE.separated()), (ColorMode::Rgb, BLUE)] {
        let mut d = page(mode);
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(BLUE), global: true, spot: true });
        let art = painted_layers(&d, d.artboards[0].rect).unwrap();
        let ink = art.swatches.iter().find(|s| s.name == "Ink").and_then(|s| s.paint.color());
        assert_eq!(ink, Some(want), "{mode:?}");
    }
}
