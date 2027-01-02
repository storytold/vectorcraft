//! Gradients between two spot inks: between the stops the inks print over each other, wherever a
//! gradient is painted, and art kept from before a swatch became a spot ink is drawn again.

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, Node, StrokeGradientMode, StrokeLayer};

use crate::{Arc, RenderOptions, Renderer, proof};

const ORANGE: Color = Color::Rgb { r: 1.0, g: 0.3, b: 0.0 };
/// Halfway from orange to black: half of each ink lets half of the red through, 0.65 × 0.5 of the
/// green and 0.5 × 0.5 of the blue.
const OVERPRINT: [u8; 3] = [128, 83, 64];
/// The even mix of orange and black.
const EVEN: [u8; 3] = [128, 38, 0];

/// A 100 × 100 document with the spot swatches "Warm" and "Ink", which `colors` are. Neither is the
/// name of a default swatch, which a link to it would find first.
fn document(colors: [Color; 2]) -> Document {
    let mut d = Document::new(100.0, 100.0);
    for (name, color) in ["Warm", "Ink"].into_iter().zip(colors) {
        assert!(d.swatch(name).is_none(), "{name} is a default swatch");
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    d
}

/// Makes "Ink" a spot ink or a process color.
fn set_spot(d: &mut Document, spot: bool) {
    d.swatches.iter_mut().filter(|w| w.name == "Ink").for_each(|w| w.spot = spot);
}

/// The gradient from "Warm" to "Ink", which is halfway at (50, 50).
fn gradient(kind: GradientKind, colors: [Color; 2]) -> GradientPaint {
    let stop = |color, name: &str, at| GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) };
    let mut g = GradientPaint::new(Gradient::new(kind, vec![stop(colors[0], "Warm", 0.0), stop(colors[1], "Ink", 1.0)]));
    g.geom = Some(GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(100.0, 50.0), aspect: 1.0, focal: None });
    if kind == GradientKind::Conic {
        // Halfway around, on the far side of the center.
        g.geom = Some(GradientGeom { start: Point::new(80.0, 50.0), end: Point::new(100.0, 50.0), aspect: 1.0, focal: None });
    }
    g
}

fn page(d: &mut Document, fill: Paint) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0))
}

fn add(d: &mut Document, n: Node) {
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
}

/// The middle pixel of `d` drawn by `r`.
fn middle(r: &mut Renderer, d: &Document, proof: Option<proof::ProofSetup>) -> [u8; 3] {
    let opts = RenderOptions { background: Some([255; 4]), proof, ..Default::default() };
    let [red, green, blue, _] = r.render(d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 50);
    [red, green, blue]
}

/// Whether two colors are the same but for the pixel's own size along the gradient and dither.
fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.into_iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 8)
}

#[test]
fn a_fill_between_two_spot_inks_prints_them_over_each_other() {
    let colors = [ORANGE, Color::BLACK];
    for (kind, dither) in [
        (GradientKind::Linear, false),
        (GradientKind::Linear, true),
        (GradientKind::Radial, false),
        (GradientKind::Conic, false),
        (GradientKind::Diamond, false),
    ] {
        let mut d = document(colors);
        let mut g = gradient(kind, colors);
        g.gradient.dither = dither;
        let n = page(&mut d, Paint::Gradient(Box::new(g)));
        add(&mut d, n);
        let got = middle(&mut Renderer::new(), &d, None);
        assert!(near(got, OVERPRINT), "{kind:?}, dither {dither}: {got:?}");
        set_spot(&mut d, false);
        let got = middle(&mut Renderer::new(), &d, None);
        assert!(near(got, EVEN), "{kind:?}, dither {dither}, with a process color: {got:?}");
    }
}

#[test]
fn a_contour_fill_between_two_spot_inks_prints_them_over_each_other() {
    let colors = [ORANGE, Color::BLACK];
    let drawn = |spot| {
        let mut d = document(colors);
        set_spot(&mut d, spot);
        let mut g = gradient(GradientKind::Contour, colors);
        g.geom = None;
        g.contour = Some(ContourGradient { direction: ContourDirection::Inward, distance: 40.0, ..Default::default() });
        let n = page(&mut d, Paint::Gradient(Box::new(g)));
        add(&mut d, n);
        let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
        let image = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        // From the edge to the middle, the bluest pixel: orange and black have no blue, and
        // neither has their even mix.
        (2..50).map(|x| image.pixel(x, 50)[2]).max().unwrap()
    };
    let (over, even) = (drawn(true), drawn(false));
    assert!(over > 50 && even < 8, "blue {over} between spot inks, {even} with a process color");
}

/// A CMYK document's planes draw the inks' overlap: the middle of the gradient is the solid color
/// of the amounts it prints.
#[test]
fn a_cmyk_documents_ink_planes_overlap_two_spot_inks() {
    let colors = [Color::cmyk(0.0, 0.6, 1.0, 0.0), Color::cmyk(0.0, 1.0, 0.4, 0.0)];
    let drawn = |fill: Paint| {
        let mut d = document(colors);
        d.color_mode = ColorMode::Cmyk;
        let n = page(&mut d, fill);
        add(&mut d, n);
        middle(&mut Renderer::new(), &d, None)
    };
    let got = drawn(Paint::Gradient(Box::new(gradient(GradientKind::Linear, colors))));
    let (over, even) = (drawn(Paint::solid(Color::cmyk(0.0, 0.65, 0.6, 0.0))), drawn(Paint::solid(Color::cmyk(0.0, 0.8, 0.7, 0.0))));
    assert!(near(got, over) && !near(over, even), "{got:?} against {over:?}, evenly mixed {even:?}");
}

/// Separations Preview with both spot plates visible, and black printed with the inks hidden.
#[test]
fn separations_preview_overlaps_the_visible_spot_plates() {
    let colors = [ORANGE, Color::BLACK];
    for plates in [None, Some([[0.0, 0.0, 0.0, 0.4], [0.0, 0.0, 0.0, 0.6]])] {
        let mut d = document(colors);
        let mut g = gradient(GradientKind::Linear, colors);
        for (stop, plates) in g.gradient.stops.iter_mut().zip(plates.into_iter().flatten()) {
            stop.plates = Some(plates);
        }
        let n = page(&mut d, Paint::Gradient(Box::new(g)));
        add(&mut d, n);
        let proof = proof::ProofSetup { separations: Some(vec!["Warm".into(), "Ink".into()]), ..Default::default() };
        let got = middle(&mut Renderer::new(), &d, Some(proof));
        assert!(near(got, OVERPRINT), "process plates {plates:?}: {got:?}");
    }
}

/// The Darkness of a drop shadow darkens the overprint's own color, down to black at 100%.
#[test]
fn a_darkened_shadow_darkens_the_overprint() {
    let colors = [ORANGE, Color::BLACK];
    // 20% takes 51 levels off each channel.
    for (darkness, want) in [(0.0, OVERPRINT), (20.0, OVERPRINT.map(|v| v - 51)), (100.0, [0; 3])] {
        let mut d = document(colors);
        let fill = Paint::Gradient(Box::new(gradient(GradientKind::Linear, colors)));
        let bar = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 30.0));
        let mut n = Node::path(d.alloc_id(), bar, Appearance::basic(fill, Paint::None, 0.0));
        // The shadow alone covers the middle of the page.
        let params = serde_json::json!({"x": 0, "y": 40, "blur": 0, "opacity": 100, "mode": "normal", "shade": "darkness", "darkness": darkness});
        n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
        add(&mut d, n);
        let got = middle(&mut Renderer::new(), &d, None);
        assert!(near(got, want), "{darkness}%: {got:?} against {want:?}");
    }
}

/// The slices of a stroke's gradient kept from an RGB document, whose ends between two stops are
/// display colors, are made again for the ink planes once the document is a CMYK one: the stops
/// between two CMYK inks are the same in both.
#[test]
fn a_strokes_slices_are_made_again_for_ink_planes() {
    let colors = [Color::cmyk(0.0, 0.6, 1.0, 0.0), Color::cmyk(0.0, 1.0, 0.4, 0.0)];
    let mut d = document(colors);
    let mut st = StrokeLayer::new(Paint::Gradient(Box::new(gradient(GradientKind::Linear, colors))), 60.0);
    st.gradient_mode = StrokeGradientMode::Along;
    let line = shapes::line(Point::new(0.0, 50.0), Point::new(100.0, 50.0));
    let n = Node::path(d.alloc_id(), line, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
    add(&mut d, n);
    let mut r = Renderer::new();
    // Whether every stop of the slices the last frame drew is an amount of ink.
    let in_inks = |r: &Renderer| {
        let drawn: Vec<_> = r.stroke_slices.values().filter(|e| e.stamp == r.stamp).flat_map(|e| e.slices.iter()).collect();
        assert!(!drawn.is_empty(), "the frame draws slices");
        drawn
            .iter()
            .all(|(_, paint, _)| matches!(paint, Paint::Gradient(g) if g.gradient.stops.iter().all(|s| matches!(s.color, Color::Cmyk { .. }))))
    };
    d.color_mode = ColorMode::Rgb;
    middle(&mut r, &d, None);
    assert!(!in_inks(&r), "an RGB document mixes display colors");
    d.color_mode = ColorMode::Cmyk;
    middle(&mut r, &d, None);
    assert!(in_inks(&r), "a CMYK document's planes draw inks");
}

/// Art whose picture the renderer keeps, drawn again when "Ink" becomes a spot ink: slices of
/// gradients along and across a stroke, a blurred fill and a pattern's tile.
#[test]
fn kept_art_follows_a_swatchs_spot_flag() {
    let colors = [ORANGE, Color::BLACK];
    let stroked = |mode| {
        move |d: &mut Document| {
            let mut st = StrokeLayer::new(Paint::Gradient(Box::new(gradient(GradientKind::Linear, colors))), 60.0);
            st.gradient_mode = mode;
            let line = shapes::line(Point::new(0.0, 50.5), Point::new(100.0, 50.5));
            Node::path(d.alloc_id(), line, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() })
        }
    };
    let blurred = |d: &mut Document| {
        let mut n = page(d, Paint::Gradient(Box::new(gradient(GradientKind::Linear, colors))));
        n.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1.0}), visible: true });
        n
    };
    let patterned = |d: &mut Document| {
        let tile = page(d, Paint::Gradient(Box::new(gradient(GradientKind::Linear, colors))));
        let mut def = PatternDef::new("Fade", vec![Arc::new(tile)]);
        def.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        d.patterns.push(def);
        page(d, pattern_paint("Fade"))
    };
    let along = stroked(StrokeGradientMode::Along);
    let across = stroked(StrokeGradientMode::Across);
    type Make<'a> = &'a dyn Fn(&mut Document) -> Node;
    let cases: [(&str, Make); 4] =
        [("a gradient along a stroke", &along), ("a gradient across a stroke", &across), ("a blurred fill", &blurred), ("a pattern", &patterned)];
    for (what, make) in cases {
        let mut d = document(colors);
        set_spot(&mut d, false);
        let n = make(&mut d);
        add(&mut d, n);
        let mut r = Renderer::new();
        for (spot, want) in [(false, EVEN), (true, OVERPRINT), (false, EVEN)] {
            set_spot(&mut d, spot);
            let got = middle(&mut r, &d, None);
            assert!(near(got, want), "{what}, spot {spot}: {got:?} against {want:?}");
        }
    }
}
