//! SVG has only RGB colors: CMYK, Lab and spot colors are written as sRGB, and the export reports
//! how many distinct colors that converted in one warning.

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic, Colorization};
use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, Node, NodeKind, PatternDef, StrokeGradientMode, StrokeLayer, Symbol, TextObject,
};
use vectorcraft_svg::{ExportOptions, export_full};

const PREFIX: &str = "SVG has only RGB colors:";

fn doc_with(appearances: Vec<Appearance>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    for (i, a) in appearances.into_iter().enumerate() {
        let x = 10.0 + 30.0 * i as f64;
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), a);
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    d
}

/// The converted-colors warnings of `d`'s export.
fn converted(d: &Document) -> Vec<String> {
    export_full(d, &ExportOptions::default(), None).warnings.into_iter().filter(|w| w.starts_with(PREFIX)).collect()
}

#[test]
fn cmyk_fills_and_strokes_are_reported_once_per_distinct_color() {
    let teal = Color::cmyk(0.8, 0.1, 0.4, 0.0);
    let d = doc_with(vec![
        Appearance::basic(Paint::solid(teal), Paint::solid(teal), 2.0),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::solid(Color::rgb8(0, 0, 255)), 2.0),
        Appearance::basic(Paint::solid(Color::lab(50.0, 20.0, -30.0)), Paint::None, 0.0),
    ]);
    assert_eq!(converted(&d), vec![format!("{PREFIX} 3 CMYK, Lab or spot colors are written as sRGB")]);
}

#[test]
fn gradient_stops_are_reported() {
    let g = GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 1.0, 0.0)), GradientStop::new(1.0, Color::WHITE)],
    ));
    let d = doc_with(vec![Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0)]);
    assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
}

#[test]
fn gradients_written_as_wedges_or_images_are_reported() {
    let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::WHITE)];
    // Conic: solid wedges, with no gradient def.
    let conic = GradientPaint::new(Gradient::new(GradientKind::Conic, stops.clone()));
    let d = doc_with(vec![Appearance::basic(Paint::Gradient(Box::new(conic)), Paint::None, 0.0)]);
    let out = export_full(&d, &ExportOptions::default(), None);
    assert!(out.warnings.iter().any(|w| w.starts_with("conic gradients are written as solid wedges")), "{:?}", out.warnings);
    assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
    // Freeform: an image of its own points' colors.
    // Without points of its own, the automatic points sample the stops: the stops are counted, not
    // the samples.
    let two = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 1.0, 0.0))];
    let automatic = GradientPaint::new(Gradient::new(GradientKind::Freeform, two));
    let d = doc_with(vec![Appearance::basic(Paint::Gradient(Box::new(automatic)), Paint::None, 0.0)]);
    assert_eq!(converted(&d), vec![format!("{PREFIX} 2 CMYK, Lab or spot colors are written as sRGB")]);
    let mut freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, stops));
    let points = [(12.0, 12.0, Color::cmyk(0.0, 0.0, 0.0, 0.5)), (28.0, 28.0, Color::cmyk(0.0, 1.0, 1.0, 0.0))];
    freeform.freeform = Some(Freeform { points: points.map(|(x, y, c)| FreeformPoint::new(Point::new(x, y), c)).to_vec(), ..Default::default() });
    let d = doc_with(vec![Appearance::basic(Paint::Gradient(Box::new(freeform)), Paint::None, 0.0)]);
    let out = export_full(&d, &ExportOptions::default(), None);
    assert!(out.warnings.iter().any(|w| w.starts_with("freeform gradients are written as images")), "{:?}", out.warnings);
    assert_eq!(converted(&d), vec![format!("{PREFIX} 2 CMYK, Lab or spot colors are written as sRGB")]);
}

#[test]
fn shadow_and_glow_colors_are_reported() {
    let color = serde_json::to_value(Color::cmyk(0.0, 0.5, 1.0, 0.0)).unwrap();
    for id in ["stylize.dropShadow", "stylize.outerGlow", "stylize.innerGlow"] {
        let mut a = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        a.items[0].effects_mut().push(Effect { id: id.into(), params: json!({ "color": color }), visible: true });
        let d = doc_with(vec![a]);
        assert!(export_full(&d, &ExportOptions::default(), None).svg.contains("<feFlood "), "{id} is written as a filter");
        assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")], "{id}");
    }
    // A Darkness shadow darkens the art's own colors and writes no flood color.
    let mut a = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    a.items[0].effects_mut().push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({ "color": color, "shade": "darkness", "darkness": 50 }),
        visible: true,
    });
    assert!(converted(&doc_with(vec![a])).is_empty());
}

#[test]
fn spot_gradient_stops_are_reported_in_fills_and_along_strokes() {
    let spot = |d: &mut Document| {
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
    };
    let mut ink = GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0));
    ink.swatch = Some("Ink".into());
    let g = || {
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![ink.clone(), GradientStop::new(1.0, Color::WHITE)]))))
    };
    let mut d = doc_with(vec![Appearance::basic(g(), Paint::None, 0.0)]);
    spot(&mut d);
    assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
    // Along the stroke: copied stops in the slices retain the original spot link.
    let mut a = Appearance::basic(Paint::None, g(), 10.0);
    if let AppearanceItem::Stroke(s) = &mut a.items[1] {
        s.gradient_mode = StrokeGradientMode::Along;
    }
    let mut d = doc_with(vec![a]);
    spot(&mut d);
    assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
}

#[test]
fn a_spot_stroke_is_reported_when_its_brush_colorizes_with_it() {
    for (colorization, override_colorization, empty, reported) in [
        (Colorization::TintsAndShades, None, false, true),
        (Colorization::None, None, false, false),
        (Colorization::None, Some(Colorization::TintsAndShades), false, true),
        (Colorization::TintsAndShades, Some(Colorization::None), false, false),
        (Colorization::TintsAndShades, None, true, false),
    ] {
        let mut stroke = StrokeLayer::new(Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 }, 8.0);
        stroke.brush = Some("Shaded".into());
        if let Some(method) = override_colorization {
            stroke.brush_options.insert("colorization".into(), json!({ "method": method.id() }));
        }
        let mut d = doc_with(vec![Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }]);
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
        let tile = square(&mut d, Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
        let mut art = ArtBrush { art: tile, colorization, ..ArtBrush::default() };
        if empty {
            art.art = Node::group(d.alloc_id(), vec![]);
        }
        vectorcraft_brush::store(&mut d, &[Brush { name: "Shaded".into(), kind: BrushKind::Art(art) }]);
        let out = export_full(&d, &ExportOptions::default(), None);
        let shapes = ["<path", "<polygon", "<rect"].iter().any(|e| out.svg.contains(e));
        assert_eq!(shapes, !empty, "the brushed stroke is written only as its pieces: {}", out.svg);
        let warnings: Vec<_> = out.warnings.into_iter().filter(|w| w.starts_with(PREFIX)).collect();
        if reported {
            // Tints and Shades art takes the stroke's color without its swatch link.
            assert_eq!(warnings, vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
        } else {
            // With no pieces or no colorization, the stroke color is unused.
            assert!(warnings.is_empty());
        }
    }
}

#[test]
fn partial_rgb_symbol_stains_report_source_inks() {
    let cmyk = Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0));
    let spot = Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 };
    for (paint, opacity, reported) in [(cmyk.clone(), 0.5, true), (spot, 0.5, true), (cmyk, 1.0, false)] {
        let mut d = Document::new(200.0, 200.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0));
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        inst.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0).into();
        inst.appearance.fill_mut().unwrap().opacity = opacity;
        d.insert(Some(d.layers[0].id), 0, inst).unwrap();
        if reported {
            assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
        } else {
            assert!(converted(&d).is_empty());
        }
    }
    // A hidden spot-red object and a visible process red object stain to the same color: only
    // the visible one is written, so the spot ink is not reported.
    for visible in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let red = |id, x: f64, swatch: Option<&str>| {
            let paint = Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: swatch.map(Into::into), tint: 1.0 };
            Node::path(id, shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0))
        };
        let mut spot = red(d.alloc_id(), 10.0, Some("Ink"));
        spot.visible = visible;
        let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(spot), std::sync::Arc::new(red(d.alloc_id(), 40.0, None))]);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        inst.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0).into();
        inst.appearance.fill_mut().unwrap().opacity = 0.5;
        d.insert(Some(d.layers[0].id), 0, inst).unwrap();
        if visible {
            assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
        } else {
            assert!(converted(&d).is_empty());
        }
    }
    // A guide's spot-red fill stains to the same color as visible process red art, but the
    // guide is not written and must not contribute its source ink.
    {
        let mut d = Document::new(200.0, 200.0);
        let mut guide = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
            Appearance::basic(Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 }, Paint::None, 0.0),
        );
        let NodeKind::Path { guide: flag, .. } = &mut guide.kind else { panic!("a path") };
        *flag = true;
        let visible = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)),
            Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(guide), std::sync::Arc::new(visible)]);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        inst.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0).into();
        inst.appearance.fill_mut().unwrap().opacity = 0.5;
        d.insert(Some(d.layers[0].id), 0, inst).unwrap();
        assert!(converted(&d).is_empty());
    }
    // A calligraphic brush draws the stained stroke color as new pieces: the stroke's CMYK ink
    // still counts.
    {
        let mut d = Document::new(200.0, 200.0);
        let mut stroke = StrokeLayer::new(Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), 8.0);
        stroke.brush = Some("Nib".into());
        let line = Node::path(
            d.alloc_id(),
            shapes::line(Point::new(10.0, 10.0), Point::new(80.0, 40.0)),
            Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() },
        );
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(line) });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(Calligraphic::default()) }]);
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        inst.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0).into();
        inst.appearance.fill_mut().unwrap().opacity = 0.5;
        d.insert(Some(d.layers[0].id), 0, inst).unwrap();
        assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
    }
    // The same for a character stroke: one with no weight is not written.
    for stroke_width in [0.0, 1.0] {
        let mut d = Document::new(200.0, 200.0);
        let st = CharStyle {
            fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
            stroke: Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 },
            stroke_width,
            size: 24.0,
            ..CharStyle::default()
        };
        let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), "Ink", st))));
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
        d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        inst.appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0).into();
        inst.appearance.fill_mut().unwrap().opacity = 0.5;
        d.insert(Some(d.layers[0].id), 0, inst).unwrap();
        if stroke_width > 0.0 {
            assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
        } else {
            assert!(converted(&d).is_empty());
        }
    }
}

#[test]
fn symbol_stains_are_reported_only_when_applied() {
    for paint in [
        Paint::None,
        Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)),
        Paint::solid(Color::lab(50.0, 20.0, -30.0)),
        Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 },
    ] {
        for opacity in [0.0, 0.5] {
            let mut d = Document::new(200.0, 200.0);
            let art = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
                Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0),
            );
            d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
            d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
            let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            inst.appearance = Appearance::basic(paint.clone(), Paint::None, 0.0).into();
            inst.appearance.fill_mut().unwrap().opacity = opacity;
            d.insert(Some(d.layers[0].id), 0, inst).unwrap();
            if !paint.is_none() && opacity > 0.0 {
                assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
            } else {
                assert!(converted(&d).is_empty());
            }
        }
    }
    // A stain changes solid paints only: art painted with an RGB gradient keeps it.
    let mut d = Document::new(200.0, 200.0);
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
    let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    inst.appearance = Appearance::basic(Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), Paint::None, 0.0).into();
    d.insert(Some(d.layers[0].id), 0, inst).unwrap();
    assert!(converted(&d).is_empty());

    // Neither an invisible solid fill item nor a zero-width solid stroke writes the stain.
    let mut d = Document::new(200.0, 200.0);
    let g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    let gradient = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    let mut appearance = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::solid(Color::BLACK), 0.0);
    appearance.fill_mut().unwrap().visible = false;
    let solid = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), appearance);
    let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(gradient), std::sync::Arc::new(solid)]);
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
    let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    inst.appearance = Appearance::basic(Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), Paint::None, 0.0).into();
    d.insert(Some(d.layers[0].id), 0, inst).unwrap();
    assert!(converted(&d).is_empty());

    // A pattern's tile is not stained, so a pattern-filled symbol does not write the stain.
    let mut d = Document::new(200.0, 200.0);
    let red = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::rgb8(220, 0, 0)), Paint::None, 0.0),
    );
    let mut def = PatternDef::new("Checks", vec![std::sync::Arc::new(red)]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(def);
    let checks = Paint::Pattern { pattern: "Checks".into(), xf: Affine::IDENTITY };
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), Appearance::basic(checks, Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
    let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    inst.appearance = Appearance::basic(Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), Paint::None, 0.0).into();
    d.insert(Some(d.layers[0].id), 0, inst).unwrap();
    let out = export_full(&d, &ExportOptions::default(), None);
    assert!(out.svg.contains("<pattern "), "the tile is written: {}", out.svg);
    assert!(!out.warnings.iter().any(|w| w.starts_with(PREFIX)), "{:?}", out.warnings);

    // Only the solid-painted child takes the stain, and it counts only when drawn.
    for visible in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let mut solid = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
            Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0),
        );
        solid.visible = visible;
        let g =
            GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
        let gradient = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)),
            Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
        );
        let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(solid), std::sync::Arc::new(gradient)]);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        inst.appearance = Appearance::basic(Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), Paint::None, 0.0).into();
        d.insert(Some(d.layers[0].id), 0, inst).unwrap();
        if visible {
            assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
        } else {
            assert!(converted(&d).is_empty());
        }
    }
}

#[test]
fn mesh_point_colors_are_reported() {
    // One Lab point among RGB ones: the patches mix them in RGB.
    let mut m = GradientMesh::for_path(&shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), 1, 1, Color::WHITE, MeshAppearance::Flat, 0.0)
        .expect("a mesh");
    m.points[0].color = Color::lab(50.0, 60.0, 40.0);
    for valid in [true, false] {
        let mut m = m.clone();
        if !valid {
            // A point count that does not fit the grid: the mesh draws nothing.
            m.points.pop();
        }
        let mut d = Document::new(200.0, 200.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(m))).unwrap();
        if valid {
            assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
        } else {
            assert!(converted(&d).is_empty());
        }
    }
}

#[test]
fn a_spot_swatch_counts_once_whatever_its_tints() {
    let ink = |tint: f32| Paint::Solid { color: Color::rgb(tint, 0.0, 0.0), swatch: Some("Ink".into()), tint };
    let mut d = doc_with(vec![Appearance::basic(ink(1.0), Paint::None, 0.0), Appearance::basic(ink(0.5), Paint::None, 0.0)]);
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
    assert_eq!(converted(&d), vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
    // The same colors linked to a global process swatch are plain RGB.
    if let Some(s) = d.swatches.iter_mut().find(|s| s.name == "Ink") {
        s.spot = false;
    }
    assert!(converted(&d).is_empty());
}

#[test]
fn rgb_and_gray_art_gets_no_warning() {
    let d = doc_with(vec![Appearance::basic(Paint::solid(Color::rgb8(10, 20, 30)), Paint::solid(Color::gray(0.4)), 2.0)]);
    assert!(converted(&d).is_empty());
}

fn ink() -> Paint {
    Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 }
}

fn rgb_gradient() -> Paint {
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
    ))))
}

fn square(d: &mut Document, paint: Paint) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0))
}

fn stained_symbol(d: &mut Document, name: &str, art: Node, stain: Paint, amount: f32) -> Node {
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: std::sync::Arc::new(art) });
    let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    inst.appearance = Appearance::basic(stain, Paint::None, 0.0).into();
    inst.appearance.fill_mut().unwrap().opacity = amount;
    inst
}

fn insert_ink(d: &mut Document, node: Node) {
    d.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
    d.insert(Some(d.layers[0].id), 0, node).unwrap();
}

fn assert_inks(d: &Document, count: usize) {
    let warnings = converted(d);
    if count == 0 {
        assert!(warnings.is_empty(), "{warnings:?}");
    } else {
        let expected = if count == 1 {
            format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")
        } else {
            format!("{PREFIX} {count} CMYK, Lab or spot colors are written as sRGB")
        };
        assert_eq!(warnings, vec![expected]);
    }
}

#[test]
fn baked_stains_keep_only_written_source_inks() {
    for (amount, visible, paint, count) in
        [(0.5, true, Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), 1), (1.0, true, ink(), 0), (0.5, false, ink(), 0), (0.5, true, rgb_gradient(), 0)]
    {
        let mut d = Document::new(200.0, 200.0);
        let mut art = square(&mut d, paint);
        art.visible = visible;
        art.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        // A symbol shows its art's root whatever its visibility, so the hidden object is a member.
        let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(art)]);
        let inst = stained_symbol(&mut d, "Moved", art, Paint::solid(Color::rgb8(0, 0, 255)), amount);
        insert_ink(&mut d, inst);
        assert_inks(&d, count);
        // Exporting must not mutate the original document or retain attribution in a later run.
        assert_inks(&d, count);
    }
}

/// A symbol whose art's root is hidden is drawn shown, so the ink its stain mixes with is reported,
/// in art with an effect and in the art of a nested symbol.
#[test]
fn stained_art_with_a_hidden_root_reports_its_ink() {
    let mut d = Document::new(200.0, 200.0);
    let mut art = square(&mut d, ink());
    art.visible = false;
    let mut moved = art.clone();
    moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
    let moved = stained_symbol(&mut d, "Moved", moved, Paint::solid(Color::rgb8(0, 0, 255)), 0.5);
    let mut nested = d.clone();
    insert_ink(&mut d, moved);
    assert_inks(&d, 1);
    let mut leaf = square(&mut nested, Paint::solid(Color::BLACK));
    leaf.visible = false;
    let inner = stained_symbol(&mut nested, "Inner", leaf, ink(), 1.0);
    let outer = stained_symbol(&mut nested, "Outer", inner, Paint::solid(Color::rgb8(0, 0, 255)), 0.5);
    insert_ink(&mut nested, outer);
    assert_inks(&nested, 1);
}

#[test]
fn stained_fill_does_not_borrow_an_unused_brush_stroke_ink() {
    for method in [Colorization::None, Colorization::TintsAndShades] {
        let mut d = Document::new(200.0, 200.0);
        let mut art = square(&mut d, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let mut stroke = StrokeLayer::new(ink(), 8.0);
        stroke.brush = Some("Tile".into());
        art.appearance.items.push(AppearanceItem::Stroke(stroke));
        let tile = square(&mut d, Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
        vectorcraft_brush::store(
            &mut d,
            &[Brush { name: "Tile".into(), kind: BrushKind::Art(ArtBrush { art: tile, colorization: method, ..ArtBrush::default() }) }],
        );
        let inst = stained_symbol(&mut d, "Fill and stroke", art, Paint::solid(Color::rgb8(0, 0, 255)), 0.5);
        insert_ink(&mut d, inst);
        assert_inks(&d, usize::from(method != Colorization::None));
    }
}

#[test]
fn gradient_only_or_omitted_brush_tiles_do_not_use_stroke_ink() {
    for (paint, visible, count) in [(rgb_gradient(), true, 0), (Paint::solid(Color::BLACK), true, 1), (Paint::solid(Color::BLACK), false, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut tile = square(&mut d, paint);
        tile.visible = visible;
        let mut stroke = StrokeLayer::new(ink(), 8.0);
        stroke.brush = Some("Tile".into());
        let mut art = square(&mut d, Paint::None);
        art.appearance.items = vec![AppearanceItem::Stroke(stroke)];
        vectorcraft_brush::store(
            &mut d,
            &[Brush { name: "Tile".into(), kind: BrushKind::Art(ArtBrush { art: tile, colorization: Colorization::Tints, ..ArtBrush::default() }) }],
        );
        insert_ink(&mut d, art);
        assert_inks(&d, count);
    }
}

#[test]
fn sliced_spot_stops_keep_their_source_identity() {
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        for linked in [true, false] {
            let mut middle = GradientStop::new(0.5, Color::cmyk(0.8, 0.1, 0.4, 0.0));
            middle.swatch = linked.then(|| "Ink".into());
            let gradient =
                Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), middle, GradientStop::new(1.0, Color::WHITE)]);
            let mut stroke = StrokeLayer::new(Paint::Gradient(Box::new(GradientPaint::new(gradient))), 8.0);
            stroke.gradient_mode = mode;
            let mut d = Document::new(200.0, 200.0);
            let mut art = square(&mut d, Paint::None);
            art.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            insert_ink(&mut d, art);
            assert_inks(&d, 1);
        }
    }
}

#[test]
fn nested_stains_pass_inner_ink_to_written_leaf_paints() {
    for (paint, visible, count) in [(Paint::solid(Color::BLACK), true, 1), (rgb_gradient(), true, 0), (Paint::solid(Color::BLACK), false, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut leaf = square(&mut d, paint);
        leaf.visible = visible;
        let leaf = Node::group(d.alloc_id(), vec![std::sync::Arc::new(leaf)]);
        let inner = stained_symbol(&mut d, "Inner", leaf, ink(), 1.0);
        let outer = stained_symbol(&mut d, "Outer", inner, Paint::solid(Color::rgb8(0, 0, 255)), 0.5);
        insert_ink(&mut d, outer);
        assert_inks(&d, count);
    }
}

#[test]
fn repeated_mesh_patches_take_stains_as_solid_paths_do() {
    for (solid, visible, amount, count) in [(false, true, 0.5, 1), (true, true, 0.5, 1), (true, false, 0.5, 1), (false, true, 0.0, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mesh =
            GradientMesh::for_path(&shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), 1, 1, Color::WHITE, MeshAppearance::Flat, 0.0).unwrap();
        let mut source = vec![std::sync::Arc::new(Node::new(d.alloc_id(), NodeKind::Mesh(mesh)))];
        if solid {
            let mut path = square(&mut d, Paint::solid(Color::BLACK));
            path.visible = visible;
            source.push(std::sync::Arc::new(path));
        }
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::radial(source, 3, Some(40.0))));
        let inst = stained_symbol(&mut d, "Repeated", repeat, Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), amount);
        insert_ink(&mut d, inst);
        assert_inks(&d, count);
    }
}

#[test]
fn repeated_partial_stains_keep_source_inks_across_new_ids() {
    for (amount, visible, count) in [(0.5, true, 1), (1.0, true, 0), (0.5, false, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut path = square(&mut d, ink());
        path.visible = visible;
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::radial(vec![std::sync::Arc::new(path)], 3, Some(40.0))));
        let inst = stained_symbol(&mut d, "Repeated ink", repeat, Paint::solid(Color::rgb8(0, 0, 255)), amount);
        insert_ink(&mut d, inst);
        assert_inks(&d, count);
    }
}

#[test]
fn placed_meshes_report_points_before_expansion() {
    use vectorcraft_doc::{LinkInfo, PlacedDocument};
    fn placed(key: &str) -> PlacedDocument {
        PlacedDocument {
            link: LinkInfo::new("synthetic.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        }
    }
    fn load(_: &PlacedDocument, bytes: &std::sync::Arc<Vec<u8>>) -> Option<(Document, Node, Rect)> {
        let bytes = bytes.as_slice();
        if bytes == b"missing" {
            return None;
        }
        let mut d = Document::new(100.0, 100.0);
        let mut mesh = GradientMesh::for_path(&shapes::rectangle(Rect::new(10.0, 10.0, 80.0, 80.0)), 1, 1, Color::WHITE, MeshAppearance::Flat, 0.0)?;
        mesh.points[0].color = Color::lab(50.0, 60.0, 40.0);
        if bytes == b"invalid" {
            mesh.points.pop();
        }
        let mut art = Node::new(d.alloc_id(), NodeKind::Mesh(mesh));
        if bytes == b"hidden" {
            art.visible = false;
        }
        if bytes == b"nested" {
            d.images.insert("inner-mesh".into(), vectorcraft_doc::ImageBlob::new("application/json", b"valid".to_vec()));
            art = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed("inner-mesh"))));
        }
        Some((d, art, Rect::new(0.0, 0.0, 100.0, 100.0)))
    }
    vectorcraft_doc::placed_document::set_loader(load);
    for (bytes, count) in [("valid", 1), ("invalid", 0), ("hidden", 0), ("nested", 1), ("missing", 0)] {
        let mut d = Document::new(200.0, 200.0);
        let key = format!("mesh-{bytes}");
        d.images.insert(key.clone(), vectorcraft_doc::ImageBlob::new("application/json", bytes.as_bytes().to_vec()));
        let art = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed(&key))));
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        assert_inks(&d, count);
    }
}

#[test]
fn baked_stroke_outlines_retain_only_contributing_source_inks() {
    for (amount, width, count) in [(0.5, 8.0, 1), (1.0, 8.0, 0), (0.5, 0.0, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let mut art = square(&mut d, Paint::None);
        art.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer::new(ink(), width))];
        let inst = stained_symbol(&mut d, "Outlined", art.clone(), Paint::solid(Color::rgb8(0, 0, 255)), amount);
        let stained = vectorcraft_doc::symbol_overrides::with_source_inks(|| vectorcraft_brush::instance_art(&art, &inst));
        let baked = vectorcraft_effects::bake_appearance(Some(&d), &stained);
        if width > 0.0 {
            let baked = baked.expect("a positive-width stroke produces baked art");
            fn has_fill(n: &Node) -> bool {
                (n.path_data().is_some_and(|path| !path.to_bezpath().elements().is_empty())
                    && n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if !f.paint.is_none())))
                    || n.children().into_iter().flatten().any(|child| has_fill(child))
            }
            assert!(has_fill(&baked), "the baked stroke contains a filled outline");
            insert_ink(&mut d, baked);
        } else {
            assert!(baked.is_none(), "a zero-width stroke produces no baked outline");
            insert_ink(&mut d, stained);
        }
        assert_inks(&d, count);
    }
}

#[test]
fn outlined_character_strokes_retain_source_inks_under_unequal_scaling() {
    for (amount, weight, count) in [(0.5, 1.0, 1), (1.0, 1.0, 0), (0.5, 0.0, 0)] {
        let mut d = Document::new(200.0, 200.0);
        let style = CharStyle { fill: Paint::solid(Color::BLACK), stroke: ink(), stroke_width: weight, size: 24.0, ..Default::default() };
        let mut text = TextObject::point(Point::new(10.0, 50.0), "Ink", style);
        text.xf = Affine::scale_non_uniform(2.0, 1.0);
        let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let inst = stained_symbol(&mut d, "Text outlines", art, Paint::solid(Color::rgb8(0, 0, 255)), amount);
        insert_ink(&mut d, inst);
        let out = export_full(&d, &ExportOptions { outline_text: true, ..Default::default() }, None);
        assert!(out.svg.contains("<path"), "the characters produce outlines");
        let warnings: Vec<_> = out.warnings.into_iter().filter(|w| w.starts_with(PREFIX)).collect();
        if count == 0 {
            assert!(warnings.is_empty(), "{warnings:?}");
        } else {
            assert_eq!(warnings, vec![format!("{PREFIX} 1 CMYK, Lab or spot color is written as sRGB")]);
        }
    }
}

#[test]
fn empty_stroke_outlines_do_not_report_gradient_or_solid_inks() {
    use vectorcraft_doc::{Dash, LineCap, WidthProfile};
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across, StrokeGradientMode::Within] {
        for (dash, cap, count) in [(0.0, LineCap::Butt, 0), (3.0, LineCap::Butt, 1), (0.0, LineCap::Round, 1)] {
            for (raster, profile) in [(false, true), (true, false), (true, true)] {
                let mut d = Document::new(200.0, 200.0);
                let mut stop = GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0));
                stop.swatch = Some("Ink".into());
                let mut gradient = Gradient::new(GradientKind::Linear, vec![stop, GradientStop::new(1.0, Color::WHITE)]);
                if raster {
                    gradient.method = vectorcraft_color::GradientMethod::Perceptual;
                }
                let paint = if mode == StrokeGradientMode::Within && !raster {
                    Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0))
                } else {
                    Paint::Gradient(Box::new(GradientPaint::new(gradient)))
                };
                let mut stroke = StrokeLayer::new(paint, 8.0);
                stroke.gradient_mode = mode;
                stroke.cap = cap;
                stroke.dash = Some(Dash { pattern: vec![dash, 6.0], ..Default::default() });
                // Force filled outlines for the solid case; raster cases also exercise plain strokes.
                if profile && mode == StrokeGradientMode::Within {
                    stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
                }
                let mut bp = craft_geom::kurbo::BezPath::new();
                bp.move_to((10.0, 30.0));
                bp.line_to((70.0, 30.0));
                let art = Node::path(
                    d.alloc_id(),
                    craft_geom::PathData::from_bezpath(&bp),
                    Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() },
                );
                let inst = stained_symbol(&mut d, "Dashed", art, Paint::solid(Color::rgb8(0, 0, 255)), 0.5);
                insert_ink(&mut d, inst);
                assert_eq!(!converted(&d).is_empty(), count > 0, "{mode:?}, dash={dash}, cap={cap:?}, raster={raster}, profile={profile}");
                assert_inks(&d, count);
            }
        }
    }
}

#[test]
fn inline_placeholders_and_empty_runs_do_not_report_unused_character_inks() {
    use vectorcraft_doc::{InlineArt, TextRun};
    for stain in [false, true] {
        for (characters, missing, count) in [(false, false, 0), (true, false, 1), (false, true, 0)] {
            let mut d = Document::new(200.0, 200.0);
            let tile = square(&mut d, Paint::solid(Color::BLACK));
            d.symbols.push(Symbol { name: "Tile".into(), art: std::sync::Arc::new(tile), dynamic: false });
            let style = CharStyle { fill: ink(), stroke: ink(), stroke_width: 1.0, size: 24.0, ..Default::default() };
            let mut text = TextObject::point(Point::new(10.0, 50.0), "", style.clone());
            text.runs = vec![TextRun::inline(InlineArt::new(if missing { "Missing" } else { "Tile" }), style.clone())];
            text.runs.push(TextRun { text: if characters { "Ink".into() } else { String::new() }, style, inline: None });
            let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            let art = if stain { stained_symbol(&mut d, "Text", art, Paint::solid(Color::rgb8(0, 0, 255)), 0.5) } else { art };
            insert_ink(&mut d, art);
            assert_inks(&d, count);
        }
    }
}

#[test]
fn brush_endpoints_and_neutral_hue_shifts_do_not_borrow_stroke_inks() {
    for (method, tile_color, count) in [
        (Colorization::TintsAndShades, Color::BLACK, 0),
        (Colorization::TintsAndShades, Color::WHITE, 0),
        (Colorization::TintsAndShades, Color::rgb(0.5, 0.5, 0.5), 1),
        (Colorization::HueShift { key: Color::rgb(1.0, 0.0, 0.0) }, Color::BLACK, 0),
        (Colorization::HueShift { key: Color::rgb(1.0, 0.0, 0.0) }, Color::rgb(0.5, 0.5, 0.5), 0),
        (Colorization::HueShift { key: Color::BLACK }, Color::BLACK, 1),
        (Colorization::HueShift { key: Color::BLACK }, Color::rgb(0.0, 1.0, 0.0), 1),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let tile = square(&mut d, Paint::solid(tile_color));
        vectorcraft_brush::store(
            &mut d,
            &[Brush { name: "Tile".into(), kind: BrushKind::Art(ArtBrush { art: tile, colorization: method, ..Default::default() }) }],
        );
        let mut stroke = StrokeLayer::new(ink(), 8.0);
        stroke.brush = Some("Tile".into());
        let mut art = square(&mut d, Paint::None);
        art.appearance.items = vec![AppearanceItem::Stroke(stroke)];
        insert_ink(&mut d, art);
        assert_inks(&d, count);
    }
}

#[test]
fn empty_text_runs_do_not_supply_base_inks_on_or_off_a_path() {
    use vectorcraft_doc::{TextKind, TextRun};
    for on_path in [false, true] {
        for (content, paint, count) in [("", ink(), 0), ("Text", Paint::solid(Color::BLACK), 0), ("Text", ink(), 1)] {
            let mut d = Document::new(200.0, 200.0);
            let mut text = TextObject::point(Point::new(10.0, 50.0), "", CharStyle { fill: ink(), ..Default::default() });
            text.runs.push(TextRun { text: content.into(), style: CharStyle { fill: paint, ..Default::default() }, inline: None });
            if on_path {
                let mut bp = craft_geom::kurbo::BezPath::new();
                bp.move_to((10.0, 50.0));
                bp.line_to((190.0, 50.0));
                text.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&bp), start: 0.0, end: None };
            }
            let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            let inst = stained_symbol(&mut d, "Text", art, Paint::solid(Color::rgb8(0, 0, 255)), 0.5);
            insert_ink(&mut d, inst);
            assert_inks(&d, count);
        }
    }
}

#[test]
fn empty_profiled_solid_strokes_do_not_report_source_inks() {
    use vectorcraft_doc::{Dash, LineCap, WidthProfile};
    for (dash, cap, count) in [(0.0, LineCap::Butt, 0), (3.0, LineCap::Butt, 1), (0.0, LineCap::Round, 1)] {
        let mut d = Document::new(200.0, 200.0);
        let mut stroke = StrokeLayer::new(Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0)), 8.0);
        stroke.cap = cap;
        stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        stroke.dash = Some(Dash { pattern: vec![dash, 6.0], ..Default::default() });
        let mut bp = craft_geom::kurbo::BezPath::new();
        bp.move_to((10.0, 30.0));
        bp.line_to((70.0, 30.0));
        let art = Node::path(
            d.alloc_id(),
            craft_geom::PathData::from_bezpath(&bp),
            Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() },
        );
        let inst = stained_symbol(&mut d, "Dashed solid", art, Paint::solid(Color::rgb8(0, 0, 255)), 0.5);
        insert_ink(&mut d, inst);
        assert_inks(&d, count);
    }
}
