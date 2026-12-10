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
    // Along the stroke: written as slices, whose stops carry no swatch link.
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
        let mut art = ArtBrush { colorization, ..ArtBrush::default() };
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
