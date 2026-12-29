//! The colors of a CMYK document: the canvas draws Gray, RGB and Lab colors in the inks they separate
//! into, and the files hold the colors those show.

use vectorcraft_color::{Freeform, FreeformPoint, GradientKind};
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
    let freeform = |colors: [Color; 2]| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
        let points = colors.into_iter().zip([10.0, 90.0]).map(|(c, x)| FreeformPoint::new(Point::new(x, 50.0), c)).collect();
        g.set_freeform(Freeform { points, ..Default::default() });
        g
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    let labs = [Color::lab(50.0, 60.0, 40.0), Color::lab(60.0, -40.0, 30.0)];
    let points = [(12, 50), (50, 50), (88, 50)];
    for (what, g) in [
        ("linear", linear([red, BLUE])),
        ("linear, of two models", linear([Color::gray(0.5), BLUE])),
        ("linear, of black ink alone", linear([Color::gray(1.0), Color::gray(1.0)])),
        ("freeform", freeform([red, BLUE])),
        ("freeform, of two models", freeform([Color::gray(0.5), BLUE])),
        ("freeform, in Lab", freeform(labs)),
    ] {
        let mut d = page(ColorMode::Cmyk);
        add(&mut d, path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0));
        let images = image_pixels(&d, Kind::Emf);
        assert_eq!((images.len(), images[0].len()), (1, 100 * 100), "{what}");
        let written = points.map(|(x, y)| [0, 1, 2].map(|i| images[0][y * 100 + x][i]));
        for (got, want) in written.into_iter().zip(on_canvas(&d, &points)) {
            assert!(near(got, want, 12), "{what}: {got:?}, not {want:?}");
        }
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
