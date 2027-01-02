//! Symbols export as one `<symbol>` def and a `<use>` per instance (instances the def can't stand
//! for get their own art), hidden layers and objects are kept hidden when asked and come back
//! hidden with their `data-*` attributes, clipped layers come in as clipping layers, layers and
//! sublayers keep their names and nesting (a one-layer file's from its root element), and the
//! editing data notices edits made elsewhere.

use craft_svg::tree::draw::resvg;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, Rect, shapes};
use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, PatternDef, Symbol};
use vectorcraft_svg::{ExportOptions, editing, export, export_full, import};
use vectorcraft_testkit::raster::{Image, assert_similar, perceptual_diff, render_artboard};

/// The exported SVG rendered by resvg on white at 1 px/pt.
fn resvg_render(svg: &str, w: u32, h: u32) -> Image {
    resvg_render_scaled(svg, w, h, 1.0)
}

fn resvg_render_scaled(svg: &str, w: u32, h: u32, scale: f32) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    Image { width: w, height: h, rgba: pm.data().to_vec() }
}

/// A 200×120 document with symbol "My Mark" (a blue square with a thick black stroke, `stroke`
/// wide) and an instance per transform.
fn symbol_doc(stroke: f64, xfs: &[Affine]) -> Document {
    let mut d = Document::new(200.0, 120.0);
    let ap = Appearance::basic(Paint::solid(Color::rgb8(30, 90, 220)), Paint::solid(Color::BLACK), stroke);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), ap);
    d.symbols.push(Symbol { dynamic: false, name: "My Mark".into(), art: Arc::new(art) });
    for xf in xfs {
        instance(&mut d, "My Mark", *xf);
    }
    d
}

fn instance(d: &mut Document, symbol: &str, xf: Affine) -> Node {
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n.clone()).unwrap();
    n
}

/// A symbol whose art's root is hidden is written shown, as the canvas draws its instances: in the
/// shared definition of a plain instance and in the art of a stained one, with hidden layers left
/// out or kept.
#[test]
fn a_symbol_whose_root_is_hidden_is_written_shown() {
    let mut d = symbol_doc(0.0, &[Affine::translate((60.0, 60.0))]);
    let mut stained = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "My Mark".into(), xf: Affine::translate((140.0, 60.0)) });
    stained.appearance.set_fill(Paint::solid(Color::rgb8(220, 30, 30)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, stained).unwrap();
    Arc::make_mut(&mut d.symbols[0].art).visible = false;
    let canvas = render_artboard(&d);
    for hidden_layers in [false, true] {
        let svg = export(&d, &ExportOptions { hidden_layers, ..Default::default() });
        assert!(!svg.contains("display"), "{svg}");
        let readback = resvg_render(&svg, 200, 120);
        for x in [60, 140] {
            let (got, want) = (readback.over_white(x, 60), canvas.over_white(x, 60));
            assert!(want[1] < 128, "the canvas draws the instance at {x}: {want:?}");
            for (a, b) in got.iter().zip(&want) {
                assert!(a.abs_diff(*b) <= 2, "{x}: {got:?} vs {want:?}");
            }
        }
    }
}

#[test]
fn scaling_a_symbol_does_not_scale_its_contour_gradient_distance_in_svg() {
    let transform = Affine::translate((60.0, 60.0)) * Affine::scale(2.0);
    let mut d = symbol_doc(0.0, &[transform]);
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)]);
    let settings = ContourGradient { direction: ContourDirection::Outward, distance: 12.0, ..Default::default() };
    let paint = GradientPaint { contour: Some(settings), ..GradientPaint::new(gradient) };
    *Arc::make_mut(&mut d.symbols[0].art).appearance = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
    let svg = export(&d, &ExportOptions::default());
    let readback = resvg_render(&svg, 200, 120);
    let canvas = render_artboard(&d);
    for image in [&canvas, &readback] {
        assert!(image.over_white(32, 60)[0] < 30, "paint reaches eight points outside the placed path");
        assert!(image.over_white(24, 60)[0] > 245, "paint stops before sixteen points outside the placed path");
    }
}

/// A pattern stays on the page when an instance enlarges the art it paints, and so does the distance
/// of a contour gradient in its tile.
#[test]
fn a_contour_gradient_in_a_tile_keeps_its_distance_in_a_scaled_symbol() {
    let mut d = symbol_doc(0.0, &[]);
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)]);
    let contour = Some(ContourGradient { direction: ContourDirection::Outward, distance: 12.0, ..Default::default() });
    let paint = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient) }));
    *Arc::make_mut(&mut d.symbols[0].art).appearance = Appearance::basic(paint, Paint::None, 0.0);
    let xf = Affine::translate((60.0, 60.0)) * Affine::scale(2.0);
    let mark = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "My Mark".into(), xf });
    let page = Rect::new(0.0, 0.0, 200.0, 120.0);
    d.patterns.push(PatternDef { tile: page, ..PatternDef::new("Tile", vec![Arc::new(mark)]) });
    let art = Node::path(d.alloc_id(), shapes::rectangle(page), Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Filled".into(), art: Arc::new(art) });
    instance(&mut d, "Filled", Affine::scale(2.0));
    let svg = export(&d, &ExportOptions::default());
    for image in [render_artboard(&d), resvg_render(&svg, 200, 120)] {
        assert!(image.over_white(32, 60)[0] < 30, "paint reaches eight points outside the placed path");
        assert!(image.over_white(24, 60)[0] > 245, "paint stops before sixteen points outside the placed path");
    }
}

#[test]
fn scaling_a_symbol_keeps_the_contour_gradient_distance_in_its_mask() {
    let mut d = Document::new(120.0, 120.0);
    let outer = shapes::rectangle(Rect::new(-20.0, -20.0, 20.0, 20.0));
    let mut art = Node::path(d.alloc_id(), outer, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::WHITE)]);
    let contour = Some(ContourGradient { direction: ContourDirection::Outward, distance: 12.0, ..Default::default() });
    let paint = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient) }));
    let outline = shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0));
    let shape = Node::path(d.alloc_id(), outline, Appearance::basic(paint, Paint::None, 0.0));
    art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shape, true)));
    d.symbols.push(Symbol { dynamic: false, name: "Masked".into(), art: Arc::new(art) });
    instance(&mut d, "Masked", Affine::translate((60.0, 60.0)) * Affine::scale(2.0));
    let svg = export(&d, &ExportOptions::default());
    for image in [render_artboard(&d), resvg_render(&svg, 120, 120)] {
        assert!(image.over_white(32, 60)[0] < 30, "the mask includes the first eight points outside its shape");
        assert!(image.over_white(24, 60)[0] > 245, "the mask stays clear sixteen points outside its shape");
    }
}

#[test]
fn svg_clear_contour_samples_do_not_embed_an_image() {
    for opacity in [0.0, 1.0] {
        let mut d = Document::new(100.0, 100.0);
        let stops = vec![
            GradientStop::new(0.0, Color::BLACK),
            GradientStop { opacity, ..GradientStop::new(0.0, Color::WHITE) },
            GradientStop { opacity, ..GradientStop::new(1.0, Color::BLACK) },
        ];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(15.0, 20.0, 85.0, 80.0)), Appearance::basic(paint, Paint::None, 0.0));
        d.insert(d.default_layer(), 0, art).unwrap();
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.contains("<image "), opacity > 0.0);
        assert_eq!(resvg_render(&svg, 100, 100).over_white(50, 50)[0] < 30, opacity > 0.0);
    }
}

fn clear_contour_appearance(stroke: bool, sampled: bool) -> Appearance {
    let mut stops = vec![
        GradientStop { opacity: 0.0, ..GradientStop::new(0.0, Color::WHITE) },
        GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) },
    ];
    if sampled {
        // The first stop at one ends the sampled span. The later stop keeps the
        // transparent-stop shortcut from deciding that the ramp is clear.
        stops.push(GradientStop::new(1.0, Color::BLACK));
    }
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    if stroke { Appearance::basic(Paint::None, paint, 8.0) } else { Appearance::basic(paint, Paint::None, 0.0) }
}

fn add_box_flood(art: &mut Node) {
    let xml = r##"<filter id="f" filterUnits="objectBoundingBox" primitiveUnits="objectBoundingBox" x="0" y="0" width="1" height="1"><feFlood flood-color="#ff0000" x="0" y="0" width="1" height="1"/></filter>"##;
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "svg.filter".into(), params: serde_json::json!({ "xml": xml }), visible: true });
}

fn assert_clear_contour_supplies_filter_bounds(stroke: bool, sampled: bool) {
    let mut d = Document::new(100.0, 100.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(15.0, 20.0, 85.0, 80.0)), clear_contour_appearance(stroke, sampled));
    add_box_flood(&mut art);
    d.insert(d.default_layer(), 0, art).unwrap();
    let result = export_full(&d, &ExportOptions::default(), None);
    let image = resvg_render(&result.svg, 100, 100);
    assert_eq!(image.over_white(50, 50), [255, 0, 0], "{}", result.svg);
    assert_eq!(image.over_white(2, 2), [255, 255, 255], "{}", result.svg);
    assert!(!result.svg.contains("<image"), "{}", result.svg);
    assert!(!result.warnings.iter().any(|w| w.contains("contour gradient")), "{:?}", result.warnings);
}

#[test]
fn svg_clear_contour_stops_keep_filter_bounds() {
    assert_clear_contour_supplies_filter_bounds(false, false);
}

#[test]
fn svg_clear_contour_stroke_keeps_filter_bounds() {
    assert_clear_contour_supplies_filter_bounds(true, false);
}

#[test]
fn svg_clear_contour_samples_keep_filter_bounds() {
    assert_clear_contour_supplies_filter_bounds(false, true);
}

fn assert_thin_clear_contour_keeps_filter_bounds(sampled: bool) {
    let mut d = Document::new(1.0, 1.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.16, 0.2, 0.24, 0.8)), clear_contour_appearance(false, sampled));
    add_box_flood(&mut art);
    d.insert(d.default_layer(), 0, art).unwrap();
    let svg = export(&d, &ExportOptions { decimals: 1, ..Default::default() });
    let image = resvg_render_scaled(&svg, 100, 100, 100.0);
    // The two edges round to the same coordinate, while their difference rounds to 0.1.
    assert_eq!(image.over_white(25, 50), [255, 0, 0], "{svg}");
    assert_eq!(image.over_white(35, 50), [255, 255, 255], "{svg}");
    assert!(!svg.contains("<image "), "{svg}");
}

#[test]
fn svg_thin_clear_contour_stops_keep_filter_bounds_at_low_precision() {
    assert_thin_clear_contour_keeps_filter_bounds(false);
}

#[test]
fn svg_thin_clear_contour_samples_keep_filter_bounds_at_low_precision() {
    assert_thin_clear_contour_keeps_filter_bounds(true);
}

#[test]
fn svg_clear_contour_filter_follows_the_fill_rule() {
    for (rule, survives) in [(FillRule::EvenOdd, false), (FillRule::EvenOdd, true), (FillRule::NonZero, false)] {
        let mut d = Document::new(100.0, 100.0);
        let mut shape = shapes::rectangle(Rect::new(15.0, 20.0, 85.0, 80.0));
        shape.subpaths.push(shape.subpaths[0].clone());
        if survives {
            shape.subpaths.extend(shapes::rectangle(Rect::new(85.0, 45.0, 95.0, 55.0)).subpaths);
        }
        let mut art = Node::path(d.alloc_id(), shape, clear_contour_appearance(false, false));
        let NodeKind::Path { rule: fill_rule, .. } = &mut art.kind else { panic!("expected a path") };
        *fill_rule = rule;
        add_box_flood(&mut art);
        d.insert(d.default_layer(), 0, art).unwrap();
        let svg = export(&d, &ExportOptions::default());
        let image = resvg_render(&svg, 100, 100);
        assert_eq!(image.over_white(50, 50), if rule == FillRule::EvenOdd { [255, 255, 255] } else { [255, 0, 0] }, "{svg}");
        assert_eq!(image.over_white(90, 50), if survives { [255, 0, 0] } else { [255, 255, 255] }, "{svg}");
    }
}

#[test]
fn svg_unfiltered_clear_contours_leave_no_hit_geometry() {
    for stroke in [false, true] {
        for sampled in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(15.0, 20.0, 85.0, 80.0)), clear_contour_appearance(stroke, sampled));
            d.insert(d.default_layer(), 0, art).unwrap();
            let svg = export(&d, &ExportOptions::default());
            assert!(!svg.contains("<path ") && !svg.contains("<rect ") && !svg.contains("<image "), "{svg}");
        }
    }
}

#[test]
fn svg_filtered_clear_contour_bounds_ignore_pointer_events() {
    let mut d = Document::new(100.0, 100.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(15.0, 20.0, 85.0, 80.0)), clear_contour_appearance(true, false));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
    add_box_flood(&mut group);
    d.insert(d.default_layer(), 0, group).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(resvg_render(&svg, 100, 100).over_white(50, 50), [255, 0, 0], "{svg}");
    assert!(svg.lines().any(|l| l.contains("fill-opacity=\"0\"") && l.contains("pointer-events=\"none\"")), "{svg}");
}

#[test]
fn svg_filtered_symbol_gets_clear_contour_bounds_without_changing_its_shared_art() {
    let mut d = Document::new(100.0, 100.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), clear_contour_appearance(false, true));
    d.symbols.push(Symbol { dynamic: false, name: "Clear".into(), art: Arc::new(art) });
    instance(&mut d, "Clear", Affine::translate((10.0, 10.0)));
    let child = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clear".into(), xf: Affine::translate((40.0, 40.0)) });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    add_box_flood(&mut group);
    d.insert(d.default_layer(), usize::MAX, group).unwrap();
    instance(&mut d, "Clear", Affine::translate((70.0, 70.0)));
    let svg = export(&d, &ExportOptions::default());
    let image = resvg_render(&svg, 100, 100);
    assert_eq!(image.over_white(50, 50), [255, 0, 0], "{svg}");
    assert_eq!(image.over_white(20, 20), [255, 255, 255], "{svg}");
    assert_eq!(image.over_white(80, 80), [255, 255, 255], "{svg}");
    let (defs, body) = svg.split_once("</defs>").expect("definitions");
    let symbols: Vec<_> = defs.split("<symbol ").skip(1).map(|def| def.split_once("</symbol>").unwrap().0).collect();
    assert_eq!(symbols.len(), 2, "{svg}");
    assert!(!symbols[0].contains("fill-opacity=\"0\""), "{svg}");
    assert!(symbols[1].contains("fill-opacity=\"0\"") && symbols[1].contains("pointer-events=\"none\""), "{svg}");
    assert_eq!(body.matches("<use ").count(), 3, "{svg}");
}

#[test]
fn svg_clear_contour_stops_skip_an_oversized_fill_outline() {
    for opacity in [0.0, 1.0] {
        let mut d = Document::new(100.0, 100.0);
        let mut shape = shapes::rectangle(Rect::new(15.0, 20.0, 85.0, 80.0));
        shape.subpaths = vec![shape.subpaths[0].clone(); 1100];
        let stops =
            vec![GradientStop { opacity, ..GradientStop::new(0.0, Color::BLACK) }, GradientStop { opacity, ..GradientStop::new(1.0, Color::WHITE) }];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
        let art = Node::path(d.alloc_id(), shape, Appearance::basic(paint, Paint::None, 0.0));
        d.insert(d.default_layer(), 0, art).unwrap();
        let result = export_full(&d, &ExportOptions::default(), None);
        assert_eq!(result.warnings.iter().any(|w| w.contains("uses its first color stop")), opacity > 0.0, "{:?}", result.warnings);
        assert_eq!(resvg_render(&result.svg, 100, 100).over_white(50, 50)[0] < 30, opacity > 0.0);
    }
}

#[test]
fn svg_oversized_clear_contour_keeps_filter_bounds() {
    let mut d = Document::new(100.0, 100.0);
    let mut shape = shapes::rectangle(Rect::new(15.0, 20.0, 85.0, 80.0));
    shape.subpaths = vec![shape.subpaths[0].clone(); 1100];
    let mut art = Node::path(d.alloc_id(), shape, clear_contour_appearance(false, false));
    add_box_flood(&mut art);
    d.insert(d.default_layer(), 0, art).unwrap();
    let result = export_full(&d, &ExportOptions::default(), None);
    let image = resvg_render(&result.svg, 100, 100);
    assert_eq!(image.over_white(50, 50), [255, 0, 0], "the filter needs the fallback geometry's bounds");
    assert_eq!(image.over_white(5, 5), [255, 255, 255]);
    assert!(!result.svg.contains("<image ") && result.svg.contains("pointer-events=\"none\""));
}

#[test]
fn svg_filtered_nested_symbols_share_contour_images() {
    let mut d = Document::new(100.0, 100.0);
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Tile".into(), art: Arc::new(art) });
    let tiles =
        [10.0, 30.0].map(|x| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile".into(), xf: Affine::translate((x, 0.0)) })));
    let pair = Node::group(d.alloc_id(), tiles.into());
    d.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: Arc::new(pair) });
    let pairs =
        [10.0, 40.0].map(|y| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::translate((0.0, y)) })));
    let mut group = Node::group(d.alloc_id(), pairs.into());
    add_box_flood(&mut group);
    d.insert(d.default_layer(), 0, group).unwrap();
    instance(&mut d, "Pair", Affine::translate((0.0, 70.0)));
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<image ").count(), 1, "all instances should reference one rasterized tile");
    assert_eq!(svg.matches("<symbol ").count(), 2);
    assert_eq!(svg.matches("<use ").count(), 5);
    let image = resvg_render(&svg, 100, 100);
    assert_eq!(image.over_white(15, 15), [255, 0, 0]);
    assert_eq!(image.over_white(35, 45), [255, 0, 0]);
    assert_eq!(image.over_white(5, 5), [255, 255, 255]);
}

#[test]
fn svg_visible_contour_symbol_reimports_as_one_shared_definition() {
    for filter_first in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0));
        d.symbols.push(Symbol { dynamic: false, name: "Visible".into(), art: Arc::new(art) });
        instance(&mut d, "Visible", Affine::translate((10.0, 10.0)));
        let child = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Visible".into(), xf: Affine::translate((40.0, 40.0)) });
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
        add_box_flood(&mut group);
        d.insert(d.default_layer(), if filter_first { 0 } else { usize::MAX }, group).unwrap();
        let svg = export(&d, &ExportOptions::default());
        let back = import(&svg).unwrap();
        assert_eq!(back.symbols.len(), 1, "filter_first={filter_first}: {svg}");
        assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
        let mut uses = 0;
        back.walk(|n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                assert_eq!(symbol, &back.symbols[0].name);
                uses += 1;
            }
        });
        assert_eq!(uses, 2);
    }
}

#[test]
fn svg_symbol_with_its_own_filter_shares_clear_contour_bounds() {
    let mut d = Document::new(100.0, 100.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), clear_contour_appearance(false, false));
    add_box_flood(&mut art);
    d.symbols.push(Symbol { dynamic: false, name: "Flooded".into(), art: Arc::new(art) });
    instance(&mut d, "Flooded", Affine::translate((10.0, 10.0)));
    let child = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Flooded".into(), xf: Affine::translate((40.0, 40.0)) });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    add_box_flood(&mut group);
    d.insert(d.default_layer(), usize::MAX, group).unwrap();
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<symbol ").count(), 1, "{svg}");
    let image = resvg_render(&svg, 100, 100);
    assert_eq!(image.over_white(20, 20), [255, 0, 0], "{svg}");
    assert_eq!(image.over_white(50, 50), [255, 0, 0], "{svg}");
}

#[test]
fn svg_filtered_brush_symbol_keeps_clear_stamp_bounds() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let mut d = Document::new(100.0, 100.0);
    let stamp = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), clear_contour_appearance(false, false));
    let brush = Brush { name: "Clear stamp".into(), kind: BrushKind::Scatter(Scatter { art: stamp, ..Default::default() }) };
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    appearance.stroke_mut().unwrap().brush = Some(brush.name.clone());
    vectorcraft_brush::store(&mut d, &[brush]);
    let line = craft_geom::SubPath::polyline(&[(0.0, 0.0).into(), (60.0, 0.0).into()], false);
    let art = Node::path(d.alloc_id(), craft_geom::PathData::single(line), appearance);
    d.symbols.push(Symbol { dynamic: false, name: "Stamped".into(), art: Arc::new(art) });
    instance(&mut d, "Stamped", Affine::translate((20.0, 20.0)));
    let children = [40.0, 60.0]
        .map(|y| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamped".into(), xf: Affine::translate((20.0, y)) })));
    let mut group = Node::group(d.alloc_id(), children.into());
    add_box_flood(&mut group);
    d.insert(d.default_layer(), 0, group).unwrap();
    let svg = export(&d, &ExportOptions::default());
    let image = resvg_render(&svg, 100, 100);
    assert_eq!(image.over_white(50, 50), [255, 0, 0], "the flood needs the clear stamps' bounds: {svg}");
    assert_eq!(image.over_white(50, 20), [255, 255, 255]);
    assert_eq!(svg.matches("<symbol ").count(), 2);
    assert_eq!(svg.matches("<use ").count(), 3);
    assert!(!svg.contains("<image "));
}

#[test]
fn three_instances_give_one_symbol_and_three_uses() {
    let d = symbol_doc(4.0, &[Affine::translate((30.0, 30.0)), Affine::translate((100.0, 40.0)), Affine::translate((160.0, 90.0))]);
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<symbol ").count(), 1, "{svg}");
    assert_eq!(svg.matches("<use ").count(), 3, "{svg}");
    assert!(svg.contains("<symbol id=\"My_Mark\"") && svg.contains("xlink:href=\"#My_Mark\""), "{svg}");
    // The art is written once.
    assert_eq!(svg.matches("<rect").count(), 1, "{svg}");
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.002);
    // Read back (since SVG import keeps symbols: as the symbol and three instances): the three
    // squares are where the instances are.
    let back = import(&svg).unwrap();
    assert_eq!(back.symbols.len(), 1);
    assert_eq!(back.symbols[0].name, "My Mark", "the name comes back");
    let art = back.symbols[0].art.path_data().unwrap().bounds().unwrap();
    let mut boxes = vec![];
    back.walk(|n| {
        if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
            boxes.push(xf.transform_rect_bbox(art));
        }
    });
    assert_eq!(boxes.len(), 3, "{boxes:?}");
    assert!(boxes.iter().any(|b| (b.x0 - 90.0).abs() < 1e-3 && (b.y0 - 30.0).abs() < 1e-3), "{boxes:?}");
}

#[test]
fn nested_instances_with_scaled_art_strokes_share_their_svg_symbol() {
    let mut d = symbol_doc(4.0, &[]);
    let children = [Affine::IDENTITY, Affine::translate((30.0, 0.0))]
        .map(|xf| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "My Mark".into(), xf })));
    let pair = Node::group(d.alloc_id(), children.into());
    d.symbols.push(Symbol { dynamic: false, name: "Pair".into(), art: Arc::new(pair) });
    let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(nested) });
    let outer = instance(&mut d, "Outer", Affine::translate((30.0, 60.0)));
    d.node_mut(outer.id).unwrap().scale_art_strokes(2.0);

    let svg = export(&d, &ExportOptions::default());
    let tree = resvg::usvg::roxmltree::Document::parse(&svg).unwrap();
    let mut child_defs = tree.descendants().filter(|n| n.has_tag_name("symbol") && n.descendants().any(|art| art.has_tag_name("rect")));
    let child = child_defs.next().expect("scaled child definition");
    assert!(child_defs.next().is_none(), "{svg}");
    let id = child.attribute("id").unwrap();
    let href = format!("#{id}");
    let child_uses =
        tree.descendants().filter(|n| n.has_tag_name("use") && n.attribute(("http://www.w3.org/1999/xlink", "href")) == Some(href.as_str()));
    assert_eq!(child_uses.count(), 2, "{svg}");
    assert!(child.descendants().any(|n| n.has_tag_name("rect") && n.attribute("stroke-width") == Some("8")), "{svg}");
}

#[test]
fn copies_with_matching_sampled_colors_share_their_svg_symbol() {
    let mut d = symbol_doc(1.0, &[]);
    let same_ink = Color::lab(30.0, 12.0, -6.0);
    let mut nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "My Mark".into(), xf: Affine::IDENTITY });
    nested.extras_mut().repeater_color = Some(Box::new(Paint::solid(same_ink)));
    d.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(nested) });
    instance(&mut d, "Holder", Affine::translate((30.0, 60.0)));
    for (x, color) in [(80.0, same_ink), (130.0, Color::lab(70.0, 5.0, 6.0))] {
        let node = instance(&mut d, "My Mark", Affine::translate((x, 60.0)));
        d.node_mut(node.id).unwrap().extras_mut().repeater_color = Some(Box::new(Paint::solid(color)));
    }
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<symbol ").count(), 3, "{svg}");
    assert_eq!(svg.matches("<use ").count(), 4, "{svg}");
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.002);
}

#[test]
fn sampled_symbol_scaling_keeps_nested_override_strokes_at_their_width() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;

    let mut d = symbol_doc(4.0, &[]);
    Arc::make_mut(&mut d.symbols[0].art).appearance.stroke_mut().unwrap().paint = Paint::None;
    d.symbols[0].dynamic = true;
    let mut nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "My Mark".into(), xf: Affine::IDENTITY });
    nested.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
    d.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(nested), dynamic: false });
    for xf in [Affine::translate((30.0, 60.0)), Affine::translate((120.0, 60.0)) * Affine::scale(3.0)] {
        let stamp = instance(&mut d, "Holder", xf);
        d.node_mut(stamp.id).unwrap().extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::lab(30.0, 12.0, -6.0))));
    }
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 1, "{svg}");
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.002);
}

#[test]
fn sampled_inline_symbols_share_a_definition_with_the_stroke_scaled_by_the_type() {
    use vectorcraft_doc::{CharStyle, InlineArt, TextObject};

    let mut d = symbol_doc(4.0, &[]);
    let mut text = TextObject::point(craft_geom::Point::ZERO, "\u{fffc}", CharStyle::default());
    // The type shows the 24 pt high art at 1.5 times its size.
    text.runs[0].style.size = 12.0;
    text.runs[0].inline = Some(InlineArt { symbol: "My Mark".into(), scale: 3.0, baseline_shift: 0.0, bounds: None });
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    d.symbols.push(Symbol { name: "Inline Holder".into(), dynamic: false, art: Arc::new(art) });
    for xf in [Affine::translate((30.0, 60.0)), Affine::translate((95.0, 75.0)) * Affine::scale(3.0)] {
        let stamp = instance(&mut d, "Inline Holder", xf);
        d.node_mut(stamp.id).unwrap().extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::lab(30.0, 12.0, -6.0))));
    }
    d.resolve_inline_art();
    let svg = export(&d, &ExportOptions::default());
    // An instance that scales the type scales the strokes in its inline graphics too, so the scaled
    // copy shares the sampled definition, where the 4 pt stroke is 6 pt wide.
    assert_eq!(svg.matches("xlink:href=\"#Inline_Holder-repeater\"").count(), 2, "{svg}");
    assert_eq!(svg.matches("stroke-width=\"6\"").count(), 1, "{svg}");
}

#[test]
fn a_sampled_symbol_written_deeply_does_not_truncate_a_shallow_copy() {
    let mut d = symbol_doc(1.0, &[]);
    let ink = Paint::solid(Color::lab(30.0, 12.0, -6.0));
    let leaf = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "My Mark".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Sampled".into(), art: Arc::new(leaf) });
    let mut held = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sampled".into(), xf: Affine::IDENTITY });
    held.extras_mut().repeater_color = Some(Box::new(ink.clone()));
    // The first placement reaches nesting 8, where the sampled symbol can be written but its
    // child cannot. The matching page-level placement has room for the whole definition.
    for level in 0..8 {
        let name = format!("Holder {level}");
        d.symbols.push(Symbol { dynamic: false, name: name.clone(), art: Arc::new(held) });
        held = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
    }
    let NodeKind::SymbolInstance { symbol, .. } = held.kind else { panic!("the outer holder is a symbol instance") };
    instance(&mut d, &symbol, Affine::translate((30.0, 60.0)));
    let shallow = instance(&mut d, "Sampled", Affine::translate((130.0, 60.0)));
    d.node_mut(shallow.id).unwrap().extras_mut().repeater_color = Some(Box::new(ink));

    let svg = export(&d, &ExportOptions::default());
    let rendered = resvg_render(&svg, 200, 120);
    let red_at = |x: usize| rendered.rgba[(60 * rendered.width as usize + x) * 4];
    assert_eq!(red_at(30), 255, "the deep placement omits its child");
    assert!(red_at(130) < 150, "the shallow placement draws its child: {svg}");
}

/// 2,000 symbols, then two named "Mark" (a red square with a black stroke, then a blue one) and
/// "Holder", holding an instance of "Mark". Instances: "Mark" moved, "Mark" stretched (written as
/// its own art) and "Holder". With `second` the blue square's symbol is named that instead.
fn marks(second: &str) -> Document {
    let mut d = Document::new(200.0, 120.0);
    for i in 0..2000 {
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        d.symbols.push(Symbol { dynamic: false, name: format!("Filler {i}"), art: Arc::new(art) });
    }
    for (name, color) in [("Mark", Color::rgb8(255, 0, 0)), (second, Color::rgb8(0, 0, 255))] {
        let ap = Appearance::basic(Paint::solid(color), Paint::solid(Color::BLACK), 2.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), ap);
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    let held = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((5.0, 5.0)) });
    let holder = Node::group(d.alloc_id(), vec![Arc::new(held)]);
    d.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) });
    instance(&mut d, "Mark", Affine::translate((25.0, 25.0)));
    instance(&mut d, "Mark", Affine::translate((80.0, 60.0)) * Affine::scale_non_uniform(2.0, 1.0));
    instance(&mut d, "Holder", Affine::translate((150.0, 60.0)));
    d
}

/// Instances among many symbols are written with the first symbol of their name, the same SVG as
/// when no other symbol has that name.
#[test]
fn instances_are_written_with_the_first_symbol_of_their_name() {
    let svg = export(&marks("Mark"), &ExportOptions::default());
    assert_eq!(svg, export(&marks("Other"), &ExportOptions::default()));
    assert!(svg.contains("#ff0000") && !svg.contains("#0000ff"), "{svg}");
}

/// An export of 300 instances with feathers, which start at the outline of the symbol's stroked art, and
/// drop shadows, among 2,000 symbols, reads the symbol list once to find their symbols.
#[test]
fn an_export_reads_the_symbol_list_once() {
    let mut d = marks("Other");
    for i in 0..300 {
        let xf = Affine::translate((f64::from(i % 20) * 10.0, f64::from(i / 20) * 8.0)) * Affine::scale(0.2);
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.feather".into(), params: serde_json::json!({"radius": 1}), visible: true });
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 1, "y": 1, "blur": 0}),
            visible: true,
        });
        let l = d.layers[0].id;
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    let before = vectorcraft_doc::symbols_read();
    export(&d, &ExportOptions::default());
    let read = vectorcraft_doc::symbols_read() - before;
    assert!(read <= d.symbols.len(), "{read} symbols read, {} in the document", d.symbols.len());
}

/// A scaled instance of a symbol with 9-slice guides is written as the canvas draws it, with no
/// `<use>`: at 200 × 150 its 10 × 10 corner square stays 10 × 10 and its center square becomes
/// 30 × 20. An instance at the natural size still uses the def.
#[test]
fn a_scaled_nine_slice_instance_is_written_as_the_canvas_draws_it() {
    let mut d = Document::new(300.0, 200.0);
    let fill = |c: Color| Appearance::basic(Paint::solid(c), Paint::None, 0.0);
    let rects = [
        (Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb8(220, 220, 220)),
        (Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK),
        (Rect::new(45.0, 45.0, 55.0, 55.0), Color::BLACK),
    ];
    let art: Vec<Arc<Node>> = rects.iter().map(|(r, c)| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(*r), fill(*c)))).collect();
    let group = Node::group(d.alloc_id(), art);
    d.symbols.push(Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(group) });
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    instance(&mut d, "Panel", Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.5));
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 0, "{svg}");
    let canvas = render_artboard(&d);
    let dark = |im: &Image, x: u32, y: u32| im.rgba[((y * im.width + x) * 4) as usize] < 60;
    // The corner square covers 20..30; a plain scale would have stretched it to 20..40 by 20..35.
    assert!(dark(&canvas, 25, 25) && !dark(&canvas, 35, 32));
    // The center square covers 105..135 by 85..105; a plain scale would end it at x = 130.
    assert!(dark(&canvas, 132, 95) && dark(&canvas, 107, 87) && !dark(&canvas, 102, 95));
    assert_similar(&canvas, &resvg_render(&svg, 300, 200), 24.0, 0.002);
    // At its natural size the instance is a `<use>` of the symbol.
    let mut d = d.clone();
    let l = d.layers[0].id;
    d.remove(d.children(Some(l)).unwrap()[0].id).unwrap();
    instance(&mut d, "Panel", Affine::translate((20.0, 20.0)));
    assert_eq!(export(&d, &ExportOptions::default()).matches("<use ").count(), 1);
    // A scaled instance of a symbol whose art holds a natural-size "Panel" instance: the scale
    // reaches the inner instance, so neither is a `<use>` and the corners stay as the canvas
    // draws them.
    d.remove(d.children(Some(l)).unwrap()[0].id).unwrap();
    let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
    let outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(outer) });
    instance(&mut d, "Outer", Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.5));
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 0, "{svg}");
    let canvas = render_artboard(&d);
    assert!(dark(&canvas, 25, 25) && !dark(&canvas, 35, 32));
    assert_similar(&canvas, &resvg_render(&svg, 300, 200), 24.0, 0.002);
}

/// A scaled instance of a symbol whose left 9-slice guide lies outside its art is written as the
/// canvas draws it: the corner square is in the stretched center column. Reading the file back
/// gives that art and no 9-slice guides, which SVG has no place for.
#[test]
fn a_nine_slice_instance_with_a_guide_outside_its_art_is_written_as_drawn() {
    let mut d = Document::new(300.0, 200.0);
    let fill = |c: Color| Appearance::basic(Paint::solid(c), Paint::None, 0.0);
    let rects = [(Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb8(220, 220, 220)), (Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK)];
    let art: Vec<Arc<Node>> = rects.iter().map(|(r, c)| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(*r), fill(*c)))).collect();
    let group = Node::group(d.alloc_id(), art);
    d.symbols.push(Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(group) });
    d.set_symbol_nine_slice("Panel", vectorcraft_doc::SymbolNineSlice::new(-0.25, 0.25, 0.25, 0.25));
    instance(&mut d, "Panel", Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.5));
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 0, "{svg}");
    let canvas = render_artboard(&d);
    let dark = |im: &Image, x: u32, y: u32| im.rgba[((y * im.width + x) * 4) as usize] < 60;
    // The corner square covers 20..43.3 across: the center column runs 0..75 in the art and
    // 0..175 in the instance. With the guide inside the art it would end at x = 30.
    assert!(dark(&canvas, 40, 25) && !dark(&canvas, 46, 25) && !dark(&canvas, 40, 32));
    assert_similar(&canvas, &resvg_render(&svg, 300, 200), 24.0, 0.002);
    let back = import(&svg).unwrap();
    assert!(back.unknown.get(vectorcraft_doc::SYMBOL_NINE_SLICE).is_none());
    let mut boxes = vec![];
    back.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind
            && n.appearance.has_drawn_fill()
        {
            boxes.extend(path.bounds());
        }
    });
    assert!(
        boxes.iter().any(|b| (b.x0 - 20.0).abs() < 1e-3 && (b.x1 - 20.0 - 70.0 / 3.0).abs() < 1e-3 && (b.height() - 10.0).abs() < 1e-3),
        "{boxes:?}"
    );
}

/// A scaled instance of a symbol with 9-slice guides whose art placed through the guides could
/// hold more than `MAX_SYMBOL_NODES` objects is left out, as the canvas leaves it out: here a
/// gradient square in all nine cells, each copy with a disabled opacity mask of 2,251,501 objects.
/// With a small mask the same instance is written in its nine clip groups.
#[test]
fn a_nine_slice_instance_past_the_object_limit_is_left_out() {
    let doc = |mask_objects: usize| {
        let mut d = Document::new(300.0, 200.0);
        let leaf = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default()));
        let inner = Arc::new(Node::group(d.alloc_id(), vec![leaf; mask_objects]));
        let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(d.alloc_id(), vec![inner; mask_objects]), true);
        (mask.linked, mask.disabled) = (false, true);
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
        let mut square =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gradient, Paint::None, 0.0));
        square.extras_mut().mask = Some(Box::new(mask));
        let art = Node::group(d.alloc_id(), vec![Arc::new(square)]);
        d.symbols.push(Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        instance(&mut d, "Panel", Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.5));
        d
    };
    let svg = export(&doc(2), &ExportOptions::default());
    assert_eq!(svg.matches("<clipPath").count(), 9, "{svg}");
    let svg = export(&doc(1_500), &ExportOptions::default());
    assert_eq!(svg.matches("<clipPath").count(), 0, "{svg}");
    assert_eq!(svg.matches("<use ").count(), 0, "{svg}");
}

/// The placed art of all the 9-slice instances in one export holds at most `MAX_SYMBOL_NODES`
/// objects, as on the canvas: of two instances whose art placed through the guides could hold
/// about 9,009,000 objects each (a gradient square in all nine cells, each copy with a disabled
/// opacity mask of 1,001,001 objects), the first is written in its nine clip groups and the
/// second is left out. With a small mask both are written. One such instance at half opacity over a
/// square in a knockout group is written twice, as itself and in the group's knockout mask, which
/// copies it with the count it was written with: after another such instance, it is left out of
/// both. The same goes for an instance after one in an opacity mask, which the knockout mask uses again
/// instead of copying it: with small masks, the instance beside the masked square is copied. Of
/// two instances of a symbol "Outer" whose art holds one such instance, the first is a `<use>` of
/// a def holding the instance's nine clip groups, and the second, which the def's art would take
/// past the limit, is written as its own art without the instance.
/// An omitted opacity mask still counts toward its knockout shape's symbol budget.
#[test]
fn nine_slice_instances_share_one_object_limit_in_an_export() {
    let doc = |mask_objects: usize, plain: &[f64], layout: &str| {
        let mut d = Document::new(300.0, 200.0);
        let leaf = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default()));
        let inner = Arc::new(Node::group(d.alloc_id(), vec![leaf; mask_objects]));
        let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(d.alloc_id(), vec![inner; mask_objects]), true);
        // A linked mask moves with its art, which lets "Outer" share a def.
        (mask.linked, mask.disabled) = (layout == "outer", true);
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
        let mut square =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gradient, Paint::None, 0.0));
        square.extras_mut().mask = Some(Box::new(mask));
        let art = Node::group(d.alloc_id(), vec![Arc::new(square)]);
        d.symbols.push(Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let xf = |x: f64| Affine::translate((x, 20.0)) * Affine::scale_non_uniform(2.0, 1.5);
        for x in plain {
            instance(&mut d, "Panel", xf(*x));
        }
        let panel = |d: &mut Document, x: f64| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: xf(x) });
        let l = d.layers[0].id;
        if layout == "knockout" {
            let below = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)), Appearance::default());
            let mut top = panel(&mut d, 60.0);
            // At full opacity it would be drawn over the square without a mask.
            top.opacity = 0.5;
            let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
            group.knockout = vectorcraft_doc::Knockout::On;
            d.insert(Some(l), usize::MAX, group).unwrap();
        } else if layout == "masked" {
            let below = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)), Appearance::default());
            let mut square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(60.0, 20.0, 160.0, 120.0)), Appearance::default());
            square.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(panel(&mut d, 60.0), true)));
            let beside = panel(&mut d, 40.0);
            let mut top = Node::group(d.alloc_id(), vec![square.into(), beside.into()]);
            (top.opacity, top.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
            let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
            group.knockout = vectorcraft_doc::Knockout::On;
            d.insert(Some(l), usize::MAX, group).unwrap();
        } else if layout == "own_mask" {
            let below = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 200.0)), Appearance::default());
            let mut top = Node::group(d.alloc_id(), vec![panel(&mut d, 40.0).into()]);
            (top.opacity, top.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
            top.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(panel(&mut d, 60.0), true)));
            let mut group = Node::group(d.alloc_id(), vec![below.into(), top.into()]);
            group.knockout = vectorcraft_doc::Knockout::On;
            d.insert(Some(l), usize::MAX, group).unwrap();
        } else if layout == "outer" {
            let art = Node::group(d.alloc_id(), vec![panel(&mut d, 20.0).into()]);
            d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(art) });
            for y in [0.0, 10.0] {
                instance(&mut d, "Outer", Affine::translate((0.0, y)));
            }
        }
        d
    };
    let limit_warning = |warnings: &[String]| warnings.iter().any(|warning| warning.contains("symbol instances") && warning.contains("object limit"));
    let (svg, warnings) = vectorcraft_svg::export_with_report(&doc(2, &[20.0, 40.0], ""), &ExportOptions::default());
    assert_eq!(svg.matches("<clipPath").count(), 18, "{svg}");
    assert!(!limit_warning(&warnings), "{warnings:?}");
    let (svg, warnings) = vectorcraft_svg::export_with_report(&doc(1_000, &[20.0, 40.0], ""), &ExportOptions::default());
    assert_eq!(svg.matches("<clipPath").count(), 9);
    assert_eq!(svg.matches("<use ").count(), 0);
    assert!(limit_warning(&warnings), "{warnings:?}");
    let svg = export(&doc(1_000, &[], "knockout"), &ExportOptions::default());
    assert_eq!(svg.matches("<mask").count(), 1);
    assert_eq!(svg.matches("<clipPath").count(), 18);
    let svg = export(&doc(1_000, &[20.0], "knockout"), &ExportOptions::default());
    assert_eq!(svg.matches("<mask").count(), 1);
    assert_eq!(svg.matches("<clipPath").count(), 9);
    for layout in ["masked", "own_mask"] {
        for (mask_objects, clip_paths) in [(2, 27), (1_000, 9)] {
            let svg = export(&doc(mask_objects, &[], layout), &ExportOptions::default());
            assert_eq!(svg.matches("<mask").count(), 2, "{layout}: {mask_objects}");
            assert_eq!(svg.matches("<clipPath").count(), clip_paths, "{layout}: {mask_objects}");
        }
    }
    let svg = export(&doc(2, &[], "outer"), &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 2, "{svg}");
    assert_eq!(svg.matches("<clipPath").count(), 9);
    let svg = export(&doc(1_000, &[], "outer"), &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 1);
    assert_eq!(svg.matches("<clipPath").count(), 9);
}

#[test]
fn mirrored_symbol_width_profile_matches_the_canvas() {
    use craft_geom::Point;
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{StrokeGradientMode, WidthProfile};
    use vectorcraft_svg::Profile;

    let mut d = Document::new(200.0, 120.0);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
    appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 1.0, 0.2), (1.0, 1.0, 0.2)] });
    let path = shapes::line(Point::new(-25.0, 0.0), Point::new(25.0, 0.0));
    let art = Node::path(d.alloc_id(), path, appearance);
    d.symbols.push(Symbol { dynamic: false, name: "Uneven".into(), art: Arc::new(art) });
    instance(&mut d, "Uneven", Affine::translate((45.0, 60.0)) * Affine::scale_non_uniform(-1.0, 1.0));
    instance(&mut d, "Uneven", Affine::translate((145.0, 60.0)) * Affine::rotate(0.25));

    let canvas = render_artboard(&d);
    let upper = canvas.over_white(45, 53);
    let lower = canvas.over_white(45, 67);
    assert!(upper[0].abs_diff(lower[0]) > 200, "the canvas paints only one side at the sample points: {upper:?}, {lower:?}");
    for (profile, uses) in [(Profile::Svg11, 1), (Profile::Tiny12, 0)] {
        let svg = export(&d, &ExportOptions { profile, ..Default::default() });
        let written = resvg_render(&svg, 200, 120);
        assert_eq!(written.over_white(45, 53), upper, "{profile:?}: the mirrored instance keeps the canvas's upper width");
        assert_eq!(written.over_white(45, 67), lower, "{profile:?}: the mirrored instance keeps the canvas's lower width");
        assert_eq!(svg.matches("<use ").count(), uses, "{svg}");
    }

    let gradient = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let stroke = Arc::make_mut(&mut d.symbols[0].art).appearance.stroke_mut().unwrap();
    stroke.paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    stroke.gradient_mode = StrokeGradientMode::Across;
    let svg = export(&d, &ExportOptions::default());
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.003);

    let stroke = Arc::make_mut(&mut d.symbols[0].art).appearance.stroke_mut().unwrap();
    stroke.paint = Paint::solid(Color::BLACK);
    stroke.gradient_mode = StrokeGradientMode::Within;
    stroke.profile = Some(WidthProfile::lens());
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 2, "a symmetric profile still reuses the symbol: {svg}");
}

#[test]
fn mirrored_scaled_inline_width_profile_matches_the_canvas() {
    use vectorcraft_doc::WidthProfile;
    use vectorcraft_effects::stroke::{loses_inner_lobe, with_trim_inner_lobes};
    use vectorcraft_text::{FontDb, layout};

    let (mut d, text, arc, mut stroke, _) = inline_arc(30.0, 150.0, true);
    stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 0.2), (1.0, 1.0, 0.2)] });
    *Arc::make_mut(&mut d.symbols[0].art).appearance.stroke_mut().unwrap() = stroke.clone();
    let NodeKind::Text(t) = &text.kind else { panic!("the fixture is text") };
    let lay = layout(FontDb::global(), &d.inline_resolved(t));
    let [inline] = lay.inlines.as_slice() else { panic!("the fixture has one inline graphic") };
    let outer = Affine::translate((240.0, 60.0)) * Affine::scale_non_uniform(-4.0, 4.0);
    let xf = outer * t.xf * inline.xf;
    let doc = inline_arc_doc(&d, &text, Some(outer));
    let opts = ExportOptions { outline_text: true, ..Default::default() };
    with_trim_inner_lobes(true, || {
        let mut placed = stroke.clone();
        placed.width *= xf.determinant().abs().sqrt();
        assert!(loses_inner_lobe(&(xf * arc.clone()), &placed));
        assert_eq!(path_data(&export(&doc, &opts)), placed_stroke_paths(&arc, &stroke, xf, &opts));
    });
}

#[test]
fn instances_the_def_cant_stand_for_get_their_own_art() {
    // Rotated: shared (a stroke turns with its path). Scaled: stroke weights don't scale on the
    // canvas, so that instance is its own art.
    let rot = Affine::translate((100.0, 60.0)) * Affine::rotate(0.5);
    let scaled = Affine::translate((160.0, 60.0)) * Affine::scale(1.5);
    let mut d = symbol_doc(6.0, &[Affine::translate((40.0, 60.0)), rot, scaled]);
    // Stained: its fill tints the art.
    let mut stained = instance(&mut d, "My Mark", Affine::translate((40.0, 20.0)));
    stained.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0).into();
    stained.appearance.items.retain(|i| i.is_fill());
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut stained.appearance.items[0] {
        f.opacity = 0.5;
    }
    let id = stained.id;
    *d.node_mut(id).unwrap() = stained;
    let svg = export(&d, &ExportOptions::default());
    assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (1, 2), "{svg}");
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.003);

    // Without strokes, scaling keeps the def exact.
    let d = symbol_doc(0.0, &[Affine::translate((40.0, 60.0)), scaled]);
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("<use ").count(), 2, "{svg}");
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.002);
}

/// Scaling a broad curve down or a tight curve up keeps the stroke weight and trims in page space.
#[test]
fn scaled_symbols_trim_their_placed_curves() {
    use craft_geom::{BezPath, PathData, Point, kurbo};
    use vectorcraft_doc::{LineCap, StrokeLayer};
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let mut d = Document::new(520.0, 260.0);
    for (name, radius, scale, x) in [("Broad", 120.0, 0.25, 130.0), ("Tight", 15.0, 2.0, 390.0)] {
        let mut arc = BezPath::new();
        arc.move_to(Point::new(radius, 0.0));
        kurbo::Arc::new(Point::ZERO, (radius, radius), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
        stroke.cap = LineCap::Butt;
        let ap = Appearance { items: vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)], ..Default::default() };
        let art = Node::path(d.alloc_id(), PathData::from_bezpath(&arc), ap);
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        instance(&mut d, name, Affine::translate((x, 130.0)) * Affine::scale(scale));
    }
    with_trim_inner_lobes(true, || {
        let svg = export(&d, &ExportOptions::default());
        assert!(!svg.contains("stroke-width=\"150\""), "{svg}");
        assert_similar(&render_artboard(&d), &resvg_render(&svg, 520, 260), 24.0, 0.003);
    });
}

/// A missing brush falls back to an ordinary stroke planned at the symbol's placed size.
#[test]
fn scaled_symbol_with_missing_brush_keeps_plain_stroke() {
    use craft_geom::{BezPath, PathData};
    use vectorcraft_doc::{AppearanceItem, LineCap, StrokeLayer};
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let mut doc = Document::new(400.0, 400.0);
    let arc = BezPath::from_svg("M30 0 C30 16.57 16.57 30 0 30 C-16.57 30 -30 16.57 -30 0 C-30 -16.57 -16.57 -30 0 -30").unwrap();
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    stroke.cap = LineCap::Butt;
    stroke.brush = Some("Missing brush".into());
    let ap = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    let art = Node::path(doc.alloc_id(), PathData::from_bezpath(&arc), ap);
    doc.symbols.push(Symbol { dynamic: false, name: "Arc".into(), art: Arc::new(art) });
    instance(&mut doc, "Arc", Affine::translate((200.0, 200.0)) * Affine::scale(4.0));

    let svg = with_trim_inner_lobes(true, || export(&doc, &ExportOptions::default()));
    assert!(svg.contains("stroke-width=\"150\""), "{svg}");
}

/// An unplaced gradient spans the trimmed outline of a reduced symbol at its unchanged stroke weight.
#[test]
fn scaled_symbol_gradient_covers_trimmed_stroke() {
    use craft_geom::kurbo::Shape;
    use craft_geom::{BezPath, PathData, Point, kurbo};
    use vectorcraft_color::{Gradient, GradientPaint};
    use vectorcraft_doc::{AppearanceItem, LineCap, StrokeLayer};
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let mut doc = Document::new(300.0, 300.0);
    let mut arc = BezPath::new();
    arc.move_to((120.0, 0.0));
    kurbo::Arc::new(Point::ZERO, (120.0, 120.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut stroke = StrokeLayer::new(paint, 150.0);
    stroke.cap = LineCap::Butt;
    let ap = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    let art = Node::path(doc.alloc_id(), PathData::from_bezpath(&arc), ap);
    doc.symbols.push(Symbol { dynamic: false, name: "Arc".into(), art: Arc::new(art) });
    instance(&mut doc, "Arc", Affine::translate((150.0, 150.0)) * Affine::scale(0.25));

    let svg = with_trim_inner_lobes(true, || export(&doc, &ExportOptions::default()));
    assert!(!svg.contains("stroke-width="), "{svg}");
    let xml = resvg::usvg::roxmltree::Document::parse(&svg).unwrap();
    let gradient = xml.descendants().find(|n| n.has_tag_name("linearGradient")).unwrap();
    let edge = |name| gradient.attribute(name).unwrap().parse::<f64>().unwrap();
    let path = xml.descendants().find(|n| n.has_tag_name("path")).unwrap();
    let outline = BezPath::from_svg(path.attribute("d").unwrap()).unwrap().bounding_box();
    assert!(edge("x1") <= outline.x0 + 0.05 && edge("x2") >= outline.x1 - 0.05, "{svg}");
}

/// A reduced inline graphic `width` wide around a 3/4 arc of `radius`, in type at (20, 20): the
/// document with symbol "Arc", the type, the arc, its stroke and the inline graphic's placement.
fn inline_arc(radius: f64, width: f64, profiled: bool) -> (Document, Node, craft_geom::BezPath, vectorcraft_doc::StrokeLayer, Affine) {
    use craft_geom::{BezPath, PathData, Point, kurbo};
    use vectorcraft_doc::{AppearanceItem, CharStyle, InlineArt, LineCap, StrokeLayer, TextObject, TextRun, WidthProfile};
    use vectorcraft_text::{FontDb, layout};

    let mut arc = BezPath::new();
    arc.move_to((radius, 0.0));
    let curve = kurbo::Arc::new(Point::ZERO, (radius, radius), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    curve.to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    let path = PathData::from_bezpath(&arc);
    let arc = path.to_bezpath();
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    stroke.cap = LineCap::Butt;
    stroke.profile = profiled.then(|| WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    let ap = Appearance { items: vec![AppearanceItem::Stroke(stroke.clone())], ..Default::default() };
    let mut d = Document::new(400.0, 400.0);
    let art = Node::path(d.alloc_id(), path, ap);
    d.symbols.push(Symbol { dynamic: false, name: "Arc".into(), art: Arc::new(art) });
    let style = CharStyle { size: 12.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(20.0, 20.0), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("Arc"), style)];
    let lay = layout(FontDb::global(), &d.inline_resolved(&t));
    let [inline] = lay.inlines.as_slice() else { panic!("the fixture has one inline graphic") };
    let inline_xf = t.xf * inline.xf;
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    (d, text, arc, stroke, inline_xf)
}

/// [`inline_arc`]'s document with the type on the page, or (with `outer_xf`) in symbol "Type"
/// placed by an instance.
fn inline_arc_doc(d: &Document, text: &Node, outer_xf: Option<Affine>) -> Document {
    let mut doc = d.clone();
    if let Some(xf) = outer_xf {
        doc.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text.clone()) });
        instance(&mut doc, "Type", xf);
    } else {
        doc.insert(Some(d.layers[0].id), usize::MAX, text.clone()).unwrap();
    }
    doc
}

/// The `d` attributes of an SVG's paths.
fn path_data(svg: &str) -> Vec<String> {
    svg.split("<path d=\"").skip(1).filter_map(|p| p.split_once('"').map(|(d, _)| d.to_string())).collect()
}

/// An inline graphic drawn at half its natural size, which is twice its size in symbol space, is only
/// moved from there. Its strokes and dashes are half those of an instance that is only moved, so the
/// two do not share a definition. At the natural size of its symbol space they do.
#[test]
fn inline_strokes_scale_with_the_type_and_not_with_the_natural_size() {
    use vectorcraft_doc::{CharStyle, Dash, InlineArt, SYMBOL_SIZES, TextObject};

    // The art and its 4 pt stroke are 24 pt high in symbol space.
    for (natural, widths, dashes, uses) in [(Some(40.0), vec![2.0, 4.0], 2, 1), (None, vec![4.0], 1, 2)] {
        let mut d = symbol_doc(4.0, &[Affine::translate((150.0, 60.0))]);
        Arc::make_mut(&mut d.symbols[0].art).appearance.stroke_mut().unwrap().dash =
            Some(Dash { pattern: vec![8.0, 4.0], offset: 0.0, align_corners: false });
        if let Some(side) = natural {
            d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "My Mark": [side, side] }));
        }
        let mut text = TextObject::point(craft_geom::Point::new(30.0, 70.0), "\u{fffc}", CharStyle { size: 24.0, ..Default::default() });
        text.runs[0].inline = Some(InlineArt::new("My Mark"));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        d.insert(Some(d.layers[0].id), usize::MAX, text).unwrap();
        let svg = export(&d, &ExportOptions::default());
        let mut written = stroke_widths(&svg);
        written.sort_by(f64::total_cmp);
        assert_eq!(written, widths, "{natural:?}: {svg}");
        assert_eq!(svg.matches("stroke-dasharray=").count(), dashes, "{svg}");
        assert_eq!(svg.contains("stroke-dasharray=\"4 2\""), natural.is_some(), "{svg}");
        assert_eq!(svg.matches("xlink:href=\"#My_Mark\"").count(), uses, "{svg}");
        assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.005);
    }
}

/// The `stroke-width` attributes of an SVG.
fn stroke_widths(svg: &str) -> Vec<f64> {
    svg.split("stroke-width=\"").skip(1).map(|s| s.split_once('"').unwrap().0.parse().unwrap()).collect()
}

/// The paths of what the canvas draws for `stroke` along `arc` placed by `xf` (its weight scaled
/// with it), exported with `opts`: its outline, or the placed arc itself when a plain stroke draws
/// the same.
fn placed_stroke_paths(arc: &craft_geom::BezPath, stroke: &vectorcraft_doc::StrokeLayer, xf: Affine, opts: &ExportOptions) -> Vec<String> {
    use craft_geom::PathData;
    use vectorcraft_effects::stroke::{WrittenShape, for_writer};

    let mut placed_stroke = stroke.clone();
    placed_stroke.width *= xf.determinant().abs().sqrt();
    let placed = xf * arc.clone();
    let written = match for_writer(&placed, FillRule::NonZero, &placed_stroke).shape {
        WrittenShape::Fill(outlines) => outlines,
        WrittenShape::Stroke { .. } => vec![placed],
    };
    let mut expected = Document::new(400.0, 400.0);
    for outline in written {
        let ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let shape = Node::path(expected.alloc_id(), PathData::from_bezpath(&outline), ap);
        expected.insert(Some(expected.layers[0].id), usize::MAX, shape).unwrap();
    }
    path_data(&export(&expected, opts))
}

/// Direct strokes in a reduced inline graphic trim as placed, even inside a scaled instance.
#[test]
fn reduced_inline_graphics_trim_as_placed() {
    use vectorcraft_effects::stroke::with_trim_inner_lobes;
    use vectorcraft_svg::Profile;

    let opts = ExportOptions { outline_text: true, profile: Profile::Tiny12, ..Default::default() };
    for profiled in [false, true] {
        for (radius, tight) in [(120.0, false), (30.0, true)] {
            let (d, text, arc, stroke, inline_xf) = inline_arc(radius, 150.0, profiled);
            for outer_xf in [None, Some(Affine::scale(4.0))] {
                let doc = inline_arc_doc(&d, &text, outer_xf);
                let off = with_trim_inner_lobes(false, || export(&doc, &opts));
                with_trim_inner_lobes(true, || {
                    let on = export(&doc, &opts);
                    if tight {
                        let trimmed = path_data(&on);
                        assert_eq!(trimmed.len(), 1, "{on}");
                        assert_eq!(trimmed, placed_stroke_paths(&arc, &stroke, outer_xf.unwrap_or_default() * inline_xf, &opts));
                        assert_ne!(trimmed, path_data(&off));
                    } else {
                        assert_eq!(path_data(&on).len(), 1, "{on}");
                        assert_eq!(on, off);
                    }
                });
            }
        }
    }
}

/// A uniformly scaled inline graphic leaves out the lobes its placed stroke loses on the canvas,
/// written directly and through a symbol definition, when its own size would decide otherwise.
#[test]
fn scaled_inline_graphics_decide_lobes_as_placed() {
    use vectorcraft_effects::stroke::{loses_inner_lobe, with_trim_inner_lobes};
    use vectorcraft_svg::Profile;

    for profiled in [false, true] {
        for outer_xf in [None, Some(Affine::scale(4.0))] {
            // A stroke about as wide as the arc: a lobe whose length is on one side of the cutoff
            // at the symbol's size and on the other once placed.
            let found = (0..2000).map(|k| 59.0 + 0.0005 * f64::from(k)).find_map(|width| {
                let (d, text, arc, stroke, inline_xf) = inline_arc(30.0, width, profiled);
                let xf = outer_xf.unwrap_or_default() * inline_xf;
                let mut placed = stroke.clone();
                placed.width *= xf.determinant().abs().sqrt();
                with_trim_inner_lobes(true, || loses_inner_lobe(&arc, &stroke) != loses_inner_lobe(&(xf * arc.clone()), &placed))
                    .then_some((d, text, arc, stroke, xf))
            });
            let Some((d, text, arc, stroke, xf)) = found else { panic!("no width decides differently once placed") };
            let doc = inline_arc_doc(&d, &text, outer_xf);
            for profile in [Profile::Tiny12, Profile::default()] {
                let opts = ExportOptions { outline_text: true, profile, ..Default::default() };
                let (on, expected) = with_trim_inner_lobes(true, || (export(&doc, &opts), placed_stroke_paths(&arc, &stroke, xf, &opts)));
                assert!(!on.contains("<use"), "{on}");
                assert_eq!(path_data(&on), expected, "profiled {profiled}, {outer_xf:?}, {profile:?}");
            }
        }
    }
}

#[test]
fn scaled_inline_graphics_with_contours_trim_as_placed() {
    use vectorcraft_effects::stroke::{loses_inner_lobe, with_trim_inner_lobes};
    use vectorcraft_text::{FontDb, layout};

    let (mut d, text, arc, stroke, _) = inline_arc(1.0, 3.0, true);
    let mut appearance = clear_contour_appearance(false, false);
    *appearance.stroke_mut().unwrap() = stroke.clone();
    *Arc::make_mut(&mut d.symbols[0].art).appearance = appearance;
    let NodeKind::Text(t) = &text.kind else { panic!("the fixture has inline text") };
    let lay = layout(FontDb::global(), &d.inline_resolved(t));
    let [inline] = lay.inlines.as_slice() else { panic!("the fixture has one inline graphic") };
    let outer = Affine::scale(4.0);
    let xf = outer * t.xf * inline.xf;
    let doc = inline_arc_doc(&d, &text, Some(outer));
    let opts = ExportOptions { outline_text: true, ..Default::default() };

    with_trim_inner_lobes(true, || {
        let mut placed = stroke.clone();
        placed.width *= xf.determinant().abs().sqrt();
        let centerline = xf * arc.clone();
        assert!(!loses_inner_lobe(&centerline, &stroke));
        assert!(loses_inner_lobe(&centerline, &placed));
        let svg = export(&doc, &opts);
        assert!(!svg.contains("<use"), "{svg}");
        assert_eq!(path_data(&svg), placed_stroke_paths(&arc, &stroke, xf, &opts));
    });
}

#[test]
fn scaled_inline_graphics_without_lobes_share_the_definition() {
    use craft_geom::Point;
    use vectorcraft_doc::WidthProfile;
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let opts = ExportOptions { outline_text: true, ..Default::default() };
    for profiled in [false, true] {
        let (mut d, text, _, _, _) = inline_arc(30.0, 6.0, false);
        let line = shapes::line(Point::ZERO, Point::new(80.0, 60.0));
        let art = &mut d.symbols[0].art;
        let mut appearance = (*art.appearance).clone();
        appearance.stroke_mut().unwrap().profile = profiled.then(|| WidthProfile { points: vec![(0.0, 1.0, 0.25), (1.0, 0.5, 1.0)] });
        *art = Arc::new(Node::path(art.id, line, appearance));
        let mut doc = inline_arc_doc(&d, &text, Some(Affine::scale(2.0)));
        instance(&mut doc, "Type", Affine::translate((80.0, 0.0)) * Affine::scale(3.0));
        let svg = with_trim_inner_lobes(true, || export(&doc, &opts));
        assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (1, 2), "{svg}");
        assert_eq!(svg.matches("xlink:href=\"#Type\"").count(), 2, "{svg}");
        assert_eq!(svg.matches("stroke-width=").count(), usize::from(!profiled), "{svg}");

        if profiled {
            for scale in [1.0, 4.0] {
                instance(&mut doc, "Type", Affine::translate((240.0, 60.0)) * Affine::scale_non_uniform(-scale, scale));
            }
            let svg = with_trim_inner_lobes(true, || export(&doc, &opts));
            assert_eq!(svg.matches("xlink:href=\"#Type\"").count(), 2, "{svg}");
        }
    }
}

#[test]
fn stretched_inline_graphic_trims_in_placed_space() {
    use craft_geom::{BezPath, PathData, Point, kurbo};
    use vectorcraft_doc::{AppearanceItem, CharStyle, InlineArt, StrokeLayer, TextObject, TextRun};
    use vectorcraft_effects::stroke::{WrittenShape, for_writer, loses_inner_lobe, with_trim_inner_lobes};
    use vectorcraft_text::{FontDb, layout};

    let mut doc = Document::new(600.0, 400.0);
    let mut arc = BezPath::new();
    arc.move_to((120.0, 0.0));
    kurbo::Arc::new(Point::ZERO, (120.0, 120.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    let path = PathData::from_bezpath(&arc);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    let ap = Appearance { items: vec![AppearanceItem::Stroke(stroke.clone())], ..Default::default() };
    let art = Node::path(doc.alloc_id(), path.clone(), ap);
    doc.symbols.push(Symbol { dynamic: false, name: "Arc".into(), art: Arc::new(art) });

    let style = CharStyle { size: 120.0, ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("Arc"), style)];
    let lay = layout(FontDb::global(), &doc.inline_resolved(&t));
    let [inline] = lay.inlines.as_slice() else { panic!("the fixture has one inline graphic") };
    let stretch = Affine::translate((100.0, 120.0)) * Affine::scale_non_uniform(1.0, 0.125);
    let xf = stretch * (t.xf * inline.xf);
    let in_type = 150.0 * (t.xf * inline.xf).determinant().abs().sqrt();
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text) });
    instance(&mut doc, "Type", stretch);

    let opts = ExportOptions { outline_text: true, decimals: 2, ..Default::default() };
    let off = with_trim_inner_lobes(false, || export(&doc, &opts));
    let [width] = stroke_widths(&off)[..] else { panic!("one stroke: {off}") };
    assert!((width - in_type).abs() < 0.01 && off.contains("xlink:href=\"#Type\""), "{in_type}: {off}");

    with_trim_inner_lobes(true, || {
        let arc = path.to_bezpath();
        assert!(!loses_inner_lobe(&arc, &stroke));
        stroke.width *= xf.determinant().abs().sqrt();
        let WrittenShape::Fill(outlines) = for_writer(&(xf * arc), FillRule::NonZero, &stroke).shape else { panic!("the placed arc trims") };
        let [outline] = outlines.as_slice() else { panic!("the fixture has one stroke outline") };

        let mut expected = Document::new(600.0, 400.0);
        let ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let shape = Node::path(expected.alloc_id(), PathData::from_bezpath(outline), ap);
        expected.insert(Some(expected.layers[0].id), usize::MAX, shape).unwrap();
        let on = export(&doc, &opts);
        assert!(!on.contains("stroke-width=") && !on.contains("<use "), "{on}");
        let paths = |svg: &str| svg.split("<path d=\"").skip(1).filter_map(|p| p.split_once('"').map(|(d, _)| d.to_string())).collect::<Vec<_>>();
        let trimmed = paths(&on);
        assert_eq!(trimmed.len(), 1, "{on}");
        assert_eq!(trimmed, paths(&export(&expected, &opts)));
    });
}

/// A nested ordinary instance keeps its stroke weight and uses the full inline placement.
#[test]
fn inline_graphics_keep_nested_instance_stroke_placement() {
    use craft_geom::{BezPath, PathData, Point};
    use vectorcraft_doc::{AppearanceItem, CharStyle, InlineArt, StrokeLayer, TextObject, TextRun};
    use vectorcraft_effects::stroke::{WrittenShape, for_writer, with_trim_inner_lobes};
    use vectorcraft_svg::Profile;
    use vectorcraft_text::{FontDb, layout};

    let mut d = Document::new(400.0, 400.0);
    let arc = BezPath::from_svg("M30 0 C30 16.57 16.57 30 0 30 C-16.57 30 -30 16.57 -30 0 C-30 -16.57 -16.57 -30 0 -30").unwrap();
    let path = PathData::from_bezpath(&arc);
    let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    let ap = Appearance { items: vec![AppearanceItem::Stroke(stroke.clone())], ..Default::default() };
    let art = Node::path(d.alloc_id(), path.clone(), ap);
    d.symbols.push(Symbol { dynamic: false, name: "Arc".into(), art: Arc::new(art) });
    let nested_xf = Affine::scale(4.0);
    let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Arc".into(), xf: nested_xf });
    d.symbols.push(Symbol { dynamic: false, name: "Inline".into(), art: Arc::new(nested) });
    let size = d.inline_art_bounds("Inline").unwrap().height() / 4.0;
    let style = CharStyle { size, ..Default::default() };
    let mut t = TextObject::point(Point::new(100.0, 100.0), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("Inline"), style)];
    let lay = layout(FontDb::global(), &d.inline_resolved(&t));
    let [inline] = lay.inlines.as_slice() else { panic!("the fixture has one inline graphic") };
    let placed = t.xf * inline.xf * nested_xf;
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));

    let opts = ExportOptions { outline_text: true, ..Default::default() };
    let mut scaled = d.clone();
    scaled.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(text.clone()) });
    instance(&mut scaled, "Type", Affine::scale(4.0));
    d.insert(Some(d.layers[0].id), usize::MAX, text).unwrap();
    let off = with_trim_inner_lobes(false, || export(&d, &opts));
    assert!(off.contains("<use "), "{off}");

    with_trim_inner_lobes(true, || {
        let tiny = ExportOptions { profile: Profile::Tiny12, ..opts.clone() };
        let paths = |svg: &str| svg.split("<path d=\"").skip(1).filter_map(|p| p.split_once('"').map(|(d, _)| d.to_string())).collect::<Vec<_>>();
        let WrittenShape::Fill(outlines) = for_writer(&path.to_bezpath(), FillRule::NonZero, &stroke).shape else { panic!("the tight arc trims") };
        let [outline] = outlines.as_slice() else { panic!("the fixture has one stroke outline") };
        let mut expected = Document::new(400.0, 400.0);
        let ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let shape = Node::path(expected.alloc_id(), PathData::from_bezpath(outline).transformed(placed), ap);
        expected.insert(Some(expected.layers[0].id), usize::MAX, shape).unwrap();
        let on = export(&d, &tiny);
        let trimmed = paths(&on);
        assert_eq!(trimmed.len(), 1, "{on}");
        assert_eq!(trimmed, paths(&export(&expected, &tiny)));

        // A larger placement opens the arc. A reusable Type def would plan the tighter arc.
        for brush in [None, Some("Missing brush".into())] {
            Arc::make_mut(&mut scaled.symbols[0].art).appearance.stroke_mut().unwrap().brush = brush;
            let on = export(&scaled, &opts);
            assert!(!on.contains("xlink:href=\"#Type\""), "{on}");
            assert!(on.contains("stroke-width=\"150\""), "{on}");
        }
    });
}

/// Outlined character strokes trim in text space before the instance scales them.
#[test]
fn scaled_symbol_character_strokes_trim_in_text_space() {
    use craft_geom::Point;
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_effects::stroke::with_trim_inner_lobes;
    use vectorcraft_svg::Profile;

    let mut d = Document::new(400.0, 400.0);
    let xf = Affine::translate((100.0, 100.0)) * Affine::scale(2.0);
    let style = CharStyle { fill: Paint::None, stroke: Paint::solid(Color::BLACK), stroke_width: 40.0, size: 12.0, ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, "O", style);
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
    let mut direct = d.clone();
    t.xf = xf * t.xf;
    let text = Node::new(art.id, NodeKind::Text(Box::new(t)));
    direct.insert(Some(d.layers[0].id), usize::MAX, text).unwrap();
    d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(art) });
    instance(&mut d, "Type", xf);

    // Tiny writes each instance's own art. Apply the same transform to the standalone text so
    // the emitted path data can be compared directly.
    let opts = ExportOptions { outline_text: true, profile: Profile::Tiny12, ..Default::default() };
    let paths = |doc: &Document| {
        let svg = export(doc, &opts);
        svg.split("<path d=\"").skip(1).filter_map(|p| p.split_once('"').map(|(d, _)| d.to_string())).collect::<Vec<_>>()
    };
    let full = with_trim_inner_lobes(false, || paths(&direct));
    with_trim_inner_lobes(true, || {
        let trimmed = paths(&direct);
        assert!(!trimmed.is_empty());
        assert_ne!(trimmed, full);
        assert_eq!(paths(&d), trimmed);
    });
}

/// Area type with a stroked type path reuses its symbol when moved, but a scaled instance gets
/// its own art so the type path's stroke weight stays unchanged.
#[test]
fn scaled_area_type_with_a_type_path_stroke_gets_its_own_art() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};
    let mut d = Document::new(200.0, 120.0);
    let mut t = TextObject::point(craft_geom::Point::ZERO, "Hi", CharStyle::default());
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 6.0)));
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    assert!(art.appearance.items.is_empty());
    d.symbols.push(Symbol { dynamic: false, name: "Framed Type".into(), art: Arc::new(art) });
    instance(&mut d, "Framed Type", Affine::translate((20.0, 20.0)));
    instance(&mut d, "Framed Type", Affine::translate((100.0, 20.0)) * Affine::scale(1.5));
    let svg = export(&d, &ExportOptions::default());
    assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (1, 1), "{svg}");
}

/// Visible stack and fill-row effects on a filled type path allow translated symbol reuse, but
/// scaled and rotated instances get their own art. Hidden effects allow all three to reuse it.
#[test]
fn transformed_area_type_with_type_path_effects_gets_its_own_art() {
    use vectorcraft_doc::{CharStyle, Effect, TextKind, TextObject};
    for id in ["stylize.dropShadow", "blur.gaussian"] {
        for row in [false, true] {
            for visible in [false, true] {
                let mut d = Document::new(200.0, 120.0);
                let mut t = TextObject::point(craft_geom::Point::ZERO, "Hi", CharStyle::default());
                t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
                let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
                let fx = Effect { id: id.into(), params: serde_json::json!({"x": 5, "y": 10, "blur": 3, "radius": 3}), visible };
                if row {
                    ap.items[0].effects_mut().push(fx);
                } else {
                    ap.effects.push(fx);
                }
                t.type_path_paint = Some(Box::new(ap));
                let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
                assert!(art.appearance.items.is_empty() && art.appearance.effects.is_empty());
                d.symbols.push(Symbol { dynamic: false, name: "Filtered Type".into(), art: Arc::new(art) });
                instance(&mut d, "Filtered Type", Affine::translate((20.0, 20.0)));
                instance(&mut d, "Filtered Type", Affine::translate((100.0, 20.0)) * Affine::scale(1.5));
                instance(&mut d, "Filtered Type", Affine::translate((100.0, 70.0)) * Affine::rotate(0.5));
                let svg = export(&d, &ExportOptions::default());
                let want = if visible { 1 } else { 3 };
                assert_eq!(svg.matches("<use ").count(), want, "{id}, row {row}, visible {visible}:\n{svg}");
                assert_eq!(svg.contains("<filter "), visible, "{id}, row {row}, visible {visible}:\n{svg}");
            }
        }
    }
}

/// An instance half stained red whose Transform effect moves it 60 pt right is written in its
/// stained colors where the canvas draws it, on its own and inside a group.
#[test]
fn a_stained_instance_with_a_geometry_effect_keeps_its_stain() {
    for grouped in [false, true] {
        let mut d = symbol_doc(0.0, &[]);
        let mut stained = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "My Mark".into(), xf: Affine::translate((40.0, 60.0)) });
        stained.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0).into();
        stained.appearance.items.retain(|i| i.is_fill());
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut stained.appearance.items[0] {
            f.opacity = 0.5;
        }
        stained.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 60.0}),
            visible: true,
        });
        let n = if grouped { Node::group(d.alloc_id(), vec![Arc::new(stained)]) } else { stained };
        let l = d.layers[0].id;
        d.insert(Some(l), usize::MAX, n).unwrap();
        let svg = export(&d, &ExportOptions::default());
        let blue = Color::rgb8(30, 90, 220).to_hex().to_ascii_lowercase();
        assert!(!svg.to_ascii_lowercase().contains(&blue), "the symbol's own blue is stained: {svg}");
        assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.003);
    }
}

/// Symbol "Moved": a red square whose Transform effect moves it `dx` pt right.
fn add_moved_symbol(d: &mut Document, square: Rect, dx: f64) {
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(square), Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0));
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": dx}), visible: true });
    d.symbols.push(Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
}

/// Instances of a symbol whose art has a geometry effect are written as their art placed by the
/// instance and then baked, where the canvas draws it: moved by the instance, doubled in width
/// (the effect still moves it 100 pt, not 200 pt) and turned. They use no `<symbol>`, while the
/// instances of a symbol without effects still share one.
#[test]
fn symbol_art_effects_are_written_where_the_canvas_draws_them() {
    let mut d = symbol_doc(0.0, &[Affine::translate((30.0, 100.0)), Affine::translate((60.0, 100.0))]);
    add_moved_symbol(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0), 100.0);
    instance(&mut d, "Moved", Affine::IDENTITY);
    instance(&mut d, "Moved", Affine::translate((0.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.0));
    instance(&mut d, "Moved", Affine::translate((-60.0, 40.0)) * Affine::rotate(0.5));
    let svg = export(&d, &ExportOptions::default());
    assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (1, 2), "{svg}");
    assert!(!svg.contains("#Moved"), "{svg}");
    let canvas = render_artboard(&d);
    // The doubled square draws from x = 120 to 140 (its art placed from 20 to 40, then moved).
    assert_eq!(canvas.pixel(130, 35), [255, 0, 0, 255], "the canvas draws the doubled square there");
    assert_similar(&canvas, &resvg_render(&svg, 200, 120), 24.0, 0.002);

    // Without an artboard, the picture's box is that of the art as drawn: the square moved onto
    // x = 10 from x = -90.
    let mut d = Document::new(200.0, 120.0);
    add_moved_symbol(&mut d, Rect::new(-90.0, 10.0, -80.0, 20.0), 100.0);
    instance(&mut d, "Moved", Affine::IDENTITY);
    let svg = export(&d, &ExportOptions { artboard: None, ..Default::default() });
    assert!(svg.contains("viewBox=\"0 0 10 10\""), "{svg}");
    assert_eq!(resvg_render(&svg, 10, 10).pixel(5, 5), [255, 0, 0, 255], "{svg}");
}

/// A hidden instance of a symbol with a geometry effect, kept by Hidden Layers, is written hidden
/// as its art with the effect applied, as a visible one is.
#[test]
fn a_kept_hidden_instance_is_written_with_its_symbols_effects() {
    let mut d = Document::new(200.0, 120.0);
    add_moved_symbol(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0), 100.0);
    let mut hidden = instance(&mut d, "Moved", Affine::IDENTITY);
    hidden.visible = false;
    let id = hidden.id;
    *d.node_mut(id).unwrap() = hidden;
    let svg = export(&d, &ExportOptions { hidden_layers: true, ..Default::default() });
    assert!(!svg.contains("<use"), "{svg}");
    let back = import(&svg).unwrap();
    let mut boxes = vec![];
    back.walk(|n| {
        if !n.visible {
            boxes.push(n.geometric_bounds());
        }
    });
    assert_eq!(boxes.len(), 1, "{svg}");
    assert!(boxes[0].is_some_and(|b| (b.x0 - 110.0).abs() < 1e-3 && (b.x1 - 120.0).abs() < 1e-3), "{boxes:?}: {svg}");
}

/// Named art in a symbol with a geometry effect takes no id in the instances written as their
/// art, as in an instance that has its own copy of a symbol's art, so two instances do not write
/// the same id. The instances keep their own names as ids.
#[test]
fn instances_written_as_their_art_give_its_names_no_id() {
    let mut d = Document::new(200.0, 120.0);
    add_moved_symbol(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0), 100.0);
    let mut art = (*d.symbols[0].art).clone();
    art.name = Some("Spot".into());
    d.symbols[0].art = Arc::new(art);
    for (name, xf) in [("First", Affine::IDENTITY), ("Second", Affine::translate((0.0, 40.0)))] {
        let mut n = instance(&mut d, "Moved", xf);
        n.name = Some(name.into());
        let id = n.id;
        *d.node_mut(id).unwrap() = n;
    }
    let svg = export(&d, &ExportOptions::default());
    let ids: Vec<&str> = svg.split(" id=\"").skip(1).filter_map(|s| s.split('"').next()).collect();
    let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}: {svg}");
    assert!(!svg.contains("Spot"), "{svg}");
    assert!(ids.contains(&"First") && ids.contains(&"Second"), "{ids:?}: {svg}");
}

/// An instance nested in the art of a scaled instance that has its own copy of the art is
/// written as its art too when the def can't stand for it under the outer scale: its stroke
/// keeps its weight, as on the canvas, rather than doubling with a scaled `<use>`.
#[test]
fn a_nested_instance_is_shared_only_under_the_transform_it_is_drawn_with() {
    let mut d = Document::new(200.0, 120.0);
    let ring = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Ring".into(), art: Arc::new(ring) });
    let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Ring".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(inner) });
    instance(&mut d, "Holder", Affine::translate((100.0, 60.0)) * Affine::scale(2.0));
    let svg = export(&d, &ExportOptions::default());
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.002);
    assert!(!svg.contains("<use"), "{svg}");
}

#[test]
fn pattern_paints_in_symbols_stay_on_the_page() {
    let mut d = Document::new(200.0, 120.0);
    let red = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::rgb8(220, 0, 0)), Paint::None, 0.0),
    );
    let mut def = PatternDef::new("Checks", vec![Arc::new(red)]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(def);
    let art =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Tiles".into(), art: Arc::new(art) });
    instance(&mut d, "Tiles", Affine::translate((10.0, 10.0)));
    instance(&mut d, "Tiles", Affine::translate((105.0, 37.0)));
    let svg = export(&d, &ExportOptions::default());
    assert!(!svg.contains("<use "), "{svg}");
    // Both instances paint the one page-fixed tiling.
    assert_eq!(svg.matches("<pattern ").count(), 1, "{svg}");
    assert_similar(&render_artboard(&d), &resvg_render(&svg, 200, 120), 24.0, 0.003);
}

/// Add patterns "1" to "`levels`" to `d`: each covers a 40 pt tile painted with the next, and the last
/// is red at `opacity` from x = 0 to 4 in every 10.
fn nest_patterns(d: &mut Document, levels: u32, opacity: f32) {
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    for level in 1..levels {
        let next = Appearance::basic(pattern_paint(&(level + 1).to_string()), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(page), next);
        d.patterns.push(PatternDef { tile: page, ..PatternDef::new(&level.to_string(), vec![Arc::new(art)]) });
    }
    let red = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0);
    let mut stripe = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 10.0)), red);
    stripe.opacity = opacity;
    d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new(&levels.to_string(), vec![Arc::new(stripe)]) });
}

/// Add a square filled with pattern `name` to `d`.
fn patterned_square(d: &mut Document, r: Rect, name: &str) {
    let n = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(pattern_paint(name), Paint::None, 0.0));
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, n).unwrap();
}

/// The fifth pattern is written in the color and opacity of its art, as the canvas draws it, and the
/// export says so.
#[test]
fn a_pattern_nested_too_deep_is_written_as_the_color_the_canvas_draws() {
    for levels in [4, 5] {
        let mut d = Document::new(40.0, 40.0);
        nest_patterns(&mut d, levels, 0.5);
        patterned_square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), "1");
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        for (name, image) in [("canvas", render_artboard(&d)), ("SVG", resvg_render(&svg, 40, 40))] {
            let [stripe, gap] = [2, 7].map(|x| image.over_white(x, 25)[1]);
            assert!(stripe.abs_diff(128) < 6, "{levels} levels, {name}: {stripe}");
            let wanted = if levels == 4 { 255 } else { 128 };
            assert!(gap.abs_diff(wanted) < 6, "{levels} levels, {name}: {gap}");
        }
        let warned = warnings.iter().any(|w| w == vectorcraft_doc::pattern::NESTED_WARNING);
        assert_eq!(warned, levels == 5, "{levels} levels: {warnings:?}");
    }
}

/// A pattern whose period would hold 10,000 copies of a path of 2,000 points is written in the color and
/// opacity of its art, and the export says so. The same path inside its tile is a `<pattern>`.
#[test]
fn a_pattern_with_too_much_in_its_period_is_written_as_one_color() {
    for (radius, one_color) in [(500.0, true), (4.0, false)] {
        let mut d = Document::new(40.0, 40.0);
        let star = shapes::star(craft_geom::Point::new(5.0, 5.0), radius, radius / 2.0, 1_000, 0.0);
        let mut art = Node::path(d.alloc_id(), star, Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0));
        art.opacity = 0.5;
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Star", vec![Arc::new(art)]) });
        patterned_square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), "Star");
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        assert_eq!(svg.contains("<pattern"), !one_color, "radius {radius}");
        assert_eq!(warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED), one_color, "radius {radius}: {warnings:?}");
        if one_color {
            let green = resvg_render(&svg, 40, 40).over_white(20, 20)[1];
            assert!(green.abs_diff(128) < 6, "{green}");
        }
    }
}

/// A pattern written as one color, for either reason, gets the filters of a fill with that color and
/// opacity: a Feather doesn't count the blur in the art, and an Inner Glow counts the opacity.
#[test]
fn a_pattern_written_as_one_color_is_filtered_as_that_color() {
    use vectorcraft_doc::Effect;
    let filters = |d: &Document| {
        let svg = export(d, &ExportOptions::default());
        assert!(!svg.contains("<pattern"), "{svg}");
        svg.split("<filter ").skip(1).filter_map(|f| Some(f.split_once('>')?.1.split_once("</filter>")?.0.to_string())).collect::<Vec<_>>()
    };
    // The period of the first would hold too much, and the copies of the second aren't looked for.
    let star = shapes::star(craft_geom::Point::new(5.0, 5.0), 500.0, 250.0, 1_000, 0.0);
    for (case, shape) in [("star", star), ("square", shapes::rectangle(Rect::new(0.0, 0.0, 6_000.0, 6_000.0)))] {
        for (id, primitive) in [("stylize.feather", r#"result="shape""#), ("stylize.innerGlow", r#"slope="2""#)] {
            for on_fill in [false, true] {
                let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({"radius": 4.0, "blur": 4.0}), visible: true };
                let written = |patterned: bool| {
                    let mut d = Document::new(40.0, 40.0);
                    let mut art = Node::path(d.alloc_id(), shape.clone(), Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0));
                    art.opacity = 0.5;
                    art.appearance.effects.push(effect("blur.gaussian"));
                    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
                    d.patterns.push(PatternDef { tile, ..PatternDef::new("Art", vec![Arc::new(art)]) });
                    let paint = if patterned { pattern_paint("Art") } else { Paint::solid(Color::rgb8(255, 0, 0)) };
                    let look = Appearance::basic(paint, Paint::None, 0.0);
                    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 35.0, 35.0)), look);
                    let fill = n.appearance.fill_mut().unwrap();
                    fill.opacity = if patterned { 1.0 } else { 0.5 };
                    if on_fill {
                        fill.effects.push(effect(id));
                    } else {
                        n.appearance.effects.push(effect(id));
                    }
                    let layer = d.layers[0].id;
                    d.insert(Some(layer), usize::MAX, n).unwrap();
                    filters(&d)
                };
                let (pattern, color) = (written(true), written(false));
                assert_eq!(pattern, color, "{case}, {id}, on the fill {on_fill}");
                assert_eq!(pattern.len(), 1, "{case}, {id}, on the fill {on_fill}");
                assert!(pattern[0].contains(primitive), "{case}, {id}, on the fill {on_fill}: {}", pattern[0]);
            }
        }
    }
}

/// An Inner Glow over tiles that hold a pattern written as one see-through color makes their alpha full.
#[test]
fn an_inner_glow_sees_the_opacity_of_one_color_inside_other_tiles() {
    use vectorcraft_doc::Effect;
    for (opacity, full) in [(0.5, true), (1.0, false)] {
        let mut d = Document::new(40.0, 40.0);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let area = shapes::rectangle(Rect::new(0.0, 0.0, 6_000.0, 6_000.0));
        let mut wide = Node::path(d.alloc_id(), area, Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0));
        wide.opacity = opacity;
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Wide", vec![Arc::new(wide)]) });
        let holder = Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(pattern_paint("Wide"), Paint::None, 0.0));
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Outer", vec![Arc::new(holder)]) });
        let look = Appearance::basic(pattern_paint("Outer"), Paint::None, 0.0);
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 35.0, 35.0)), look);
        n.appearance.effects.push(Effect { id: "stylize.innerGlow".into(), params: serde_json::json!({"blur": 4.0}), visible: true });
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("<pattern ").count(), 1, "{svg}");
        assert_eq!(svg.matches(r#"slope="255""#).count(), usize::from(full), "{opacity}: {svg}");
    }
}

/// A pattern whose art crosses too many tiles to look for the copies in its period is one color with a
/// warning. Hidden art gives the warning alone, where the file would keep it, and a pattern flattened to a
/// line paints nothing.
#[test]
fn a_refused_period_walk_warns_for_visible_or_exported_hidden_art() {
    let warning = "pattern fills with more tiles than a fill places are written as one color";
    for (visible, hidden_layers, xf, color, patterned, warnings_expected) in [
        (true, false, Affine::IDENTITY, [255, 0, 0], 0, vec![warning]),
        (true, false, Affine::scale_non_uniform(0.0, 1.0), [255; 3], 0, vec![]),
        (false, false, Affine::IDENTITY, [255; 3], 0, vec![]),
        (false, true, Affine::IDENTITY, [255; 3], 0, vec![warning]),
    ] {
        let mut d = Document::new(40.0, 40.0);
        let mut art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 6_000.0, 6_000.0)),
            Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0),
        );
        art.visible = visible;
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Wide", vec![Arc::new(art)]) });
        let fill = Paint::Pattern { pattern: "Wide".into(), xf };
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::basic(fill, Paint::None, 0.0));
        d.insert(d.default_layer(), usize::MAX, square).unwrap();
        let opts = ExportOptions { hidden_layers, ..ExportOptions::default() };
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &opts);
        assert_eq!(warnings, warnings_expected, "{visible}, {hidden_layers}, {xf:?}");
        assert_eq!(svg.matches("<pattern ").count(), patterned, "{svg}");
        assert_eq!(resvg_render(&svg, 40, 40).over_white(20, 20), color, "{svg}");
    }
}

/// Characters filled with a pattern nested too deep take its color's opacity, and the opaque ones
/// after them in the same line don't.
#[test]
fn the_opacity_of_a_pattern_nested_too_deep_stays_on_its_characters() {
    let mut d = Document::new(40.0, 40.0);
    nest_patterns(&mut d, 5, 0.5);
    let plain = vectorcraft_doc::CharStyle::default();
    let patterned = vectorcraft_doc::CharStyle { fill: pattern_paint("5"), ..plain.clone() };
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(5.0, 30.0), "", plain.clone());
    text.runs = vec![vectorcraft_doc::TextRun::new("A", patterned), vectorcraft_doc::TextRun::new("B", plain)];
    d.patterns[3].art = vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))))];
    patterned_square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), "1");
    let svg = export(&d, &ExportOptions::default());
    let (start, end) = (svg.find("<text").expect("live text"), svg.find("</text>").expect("live text"));
    let (first, second) = svg[start..end].split_once('B').map(|(before, _)| before).and_then(|t| t.split_once('A')).expect("both runs");
    assert!(first.contains("fill-opacity=\"0.5\""), "{svg}");
    assert!(second.contains("fill-opacity=\"1\""), "{svg}");
}

/// A definition of a pattern, and of a symbol painted with one, is used where the patterns in it are
/// drawn alike: "1" nests four deep on the page, and in the tiles of "Outer" its last pattern is one
/// color, whichever of the two comes first in the file.
#[test]
fn a_definition_serves_only_where_its_patterns_nest_alike() {
    for symbol in [false, true] {
        for outer_first in [false, true] {
            let mut d = Document::new(40.0, 40.0);
            nest_patterns(&mut d, 4, 1.0);
            let page = Rect::new(0.0, 0.0, 40.0, 40.0);
            let mut art = Node::path(d.alloc_id(), shapes::rectangle(page), Appearance::basic(pattern_paint("1"), Paint::None, 0.0));
            if symbol {
                d.symbols.push(Symbol { dynamic: false, name: "Sheet".into(), art: Arc::new(art) });
                art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sheet".into(), xf: Affine::IDENTITY });
            }
            d.patterns.push(PatternDef { tile: page, ..PatternDef::new("Outer", vec![Arc::new(art)]) });
            // "Outer" covers the right half, and "1" shows in the left half, written after or before it.
            let (left, right) = (Rect::new(0.0, 0.0, 20.0, 40.0), Rect::new(20.0, 0.0, 40.0, 40.0));
            let layer = d.layers[0].id;
            if outer_first {
                patterned_square(&mut d, right, "Outer");
                if symbol {
                    let mut group = vec![Node::path(d.alloc_id(), shapes::rectangle(left), Appearance::default())];
                    group.push(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sheet".into(), xf: Affine::IDENTITY }));
                    if let NodeKind::Path { clipping, .. } = &mut group[0].kind {
                        *clipping = true;
                    }
                    let children = group.into_iter().map(Arc::new).collect();
                    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                    d.insert(Some(layer), usize::MAX, clipped).unwrap();
                } else {
                    patterned_square(&mut d, left, "1");
                }
            } else {
                if symbol {
                    instance(&mut d, "Sheet", Affine::IDENTITY);
                } else {
                    patterned_square(&mut d, page, "1");
                }
                patterned_square(&mut d, right, "Outer");
            }
            let svg = export(&d, &ExportOptions::default());
            for (name, image) in [("canvas", render_artboard(&d)), ("SVG", resvg_render(&svg, 40, 40))] {
                let row = [2, 7, 22, 27].map(|x| image.over_white(x, 25)[1] < 128);
                assert_eq!(row, [true, false, true, true], "symbol: {symbol}, outer first: {outer_first}, {name}");
            }
        }
    }
}

/// Instances on the page share a definition of their own when the first one is in a pattern's tile,
/// where the patterns of the symbol's brush art nest too deep.
#[test]
fn a_symbol_first_drawn_in_a_tile_has_a_definition_for_the_page_too() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let mut d = Document::new(40.0, 40.0);
    nest_patterns(&mut d, 4, 1.0);
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    let stamp = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(pattern_paint("1"), Paint::None, 0.0));
    let scatter = Scatter { art: stamp, ..Default::default() };
    vectorcraft_brush::store(&mut d, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(scatter) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Stamp".into());
    let line = shapes::line(craft_geom::Point::new(10.0, 10.0), craft_geom::Point::new(20.0, 10.0));
    let art = Node::path(d.alloc_id(), line, look);
    d.symbols.push(Symbol { dynamic: false, name: "Stamped".into(), art: Arc::new(art) });
    let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamped".into(), xf: Affine::IDENTITY });
    d.patterns.push(PatternDef { tile: page, ..PatternDef::new("Outer", vec![Arc::new(placed)]) });
    patterned_square(&mut d, page, "Outer");
    instance(&mut d, "Stamped", Affine::IDENTITY);
    instance(&mut d, "Stamped", Affine::translate((0.0, 20.0)));
    let svg = export(&d, &ExportOptions::default());
    let (_, body) = svg.rsplit_once("</defs>").expect("definitions");
    assert_eq!((svg.matches("<symbol ").count(), body.matches("<use ").count()), (2, 2), "{svg}");
}

/// A pattern stays on the page while an instance places the art it paints, and with it what stays
/// put in the art of an instance in its tile: a pattern paint and an unlinked opacity mask.
#[test]
fn an_instance_in_a_tile_keeps_its_pattern_and_unlinked_mask_in_place() {
    let page = Rect::new(0.0, 0.0, 200.0, 120.0);
    let solid = |color| Appearance::basic(Paint::solid(color), Paint::None, 0.0);
    let mut differ = Vec::new();
    for masked in [false, true] {
        for (placed, xf) in [("moved", Affine::translate((15.0, 8.0))), ("squeezed", Affine::scale_non_uniform(0.5, 1.0))] {
            let mut d = Document::new(200.0, 120.0);
            let stripe = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 15.0, 120.0)), solid(Color::BLACK));
            let tile = Rect::new(0.0, 0.0, 30.0, 120.0);
            d.patterns.push(PatternDef { tile, ..PatternDef::new("Stripes", vec![Arc::new(stripe)]) });
            let paint = if masked { Paint::solid(Color::BLACK) } else { pattern_paint("Stripes") };
            let mark = shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 60.0));
            let mut mark = Node::path(d.alloc_id(), mark, Appearance::basic(paint, Paint::None, 0.0));
            if masked {
                let shape = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 40.0, 110.0, 80.0)), solid(Color::WHITE));
                let mut mask = vectorcraft_doc::OpacityMask::new(shape, true);
                mask.linked = false;
                mark.extras_mut().mask = Some(Box::new(mask));
            }
            d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
            let mark = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((30.0, 30.0)) };
            let mark = Node::new(d.alloc_id(), mark);
            d.patterns.push(PatternDef { tile: page + craft_geom::Vec2::new(10.0, 5.0), ..PatternDef::new("Marks", vec![Arc::new(mark)]) });
            let filled = Appearance::basic(pattern_paint("Marks"), Paint::None, 0.0);
            let filled = Node::path(d.alloc_id(), shapes::rectangle(page), filled);
            d.symbols.push(Symbol { dynamic: false, name: "Filled".into(), art: Arc::new(filled) });
            instance(&mut d, "Filled", xf);
            let svg = export(&d, &ExportOptions::default());
            let canvas = render_artboard(&d);
            assert!(canvas.ink() > 500, "masked {masked}, {placed}: the canvas draws the tile");
            let unlike = perceptual_diff(&canvas, &resvg_render(&svg, 200, 120), 24.0).bad_pixels;
            if unlike > canvas.ink() / 50 {
                differ.push(format!("masked {masked}, {placed}: {unlike} pixels differ"));
            }
        }
    }
    assert!(differ.is_empty(), "{differ:#?}");
}

/// A page-pinned pattern trims its tile strokes in the same space inside and outside a scaled symbol.
#[test]
fn pattern_tiles_trim_in_their_own_space() {
    use craft_geom::{BezPath, PathData, Point, kurbo};
    use vectorcraft_doc::LineCap;
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let mut d = Document::new(200.0, 200.0);
    let center = Point::new(100.0, 100.0);
    let mut arc = BezPath::new();
    arc.move_to(center + (15.0, 0.0));
    kurbo::Arc::new(center, (15.0, 15.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
    ap.stroke_mut().unwrap().cap = LineCap::Butt;
    let tile = Node::path(d.alloc_id(), PathData::from_bezpath(&arc), ap);
    let mut def = PatternDef::new("Arc", vec![Arc::new(tile)]);
    def.tile = Rect::new(0.0, 0.0, 200.0, 200.0);
    d.patterns.push(def);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 25.0, 25.0)), Appearance::basic(pattern_paint("Arc"), Paint::None, 0.0));
    let mut direct = d.clone();
    direct.insert(Some(d.layers[0].id), usize::MAX, art.clone()).unwrap();
    d.symbols.push(Symbol { dynamic: false, name: "Tiles".into(), art: Arc::new(art) });
    instance(&mut d, "Tiles", Affine::scale(8.0));

    let tile_art = |doc: &Document| {
        let svg = export(doc, &ExportOptions::default());
        let (_, def) = svg.split_once("<pattern ").unwrap();
        let (_, body) = def.split_once('>').unwrap();
        body.split_once("</pattern>").unwrap().0.to_string()
    };
    let full = with_trim_inner_lobes(false, || tile_art(&direct));
    with_trim_inner_lobes(true, || {
        let trimmed = tile_art(&direct);
        assert!(trimmed.contains("<path "), "{trimmed}");
        assert_ne!(trimmed, full);
        assert_eq!(tile_art(&d), trimmed);
    });
}

#[test]
fn a_pattern_used_by_stretched_outlined_type_keeps_text_space_precision() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let mut d = Document::new(200.0, 120.0);
    let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::default_art());
    let mut def = PatternDef::new("Checks", vec![Arc::new(art)]);
    def.tile = tile;
    d.patterns.push(def);
    let paint = Paint::Pattern { pattern: "Checks".into(), xf: Affine::translate((0.0004, 0.0)) * Affine::scale_non_uniform(0.0004, 1.0) };
    let path = Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(paint.clone(), Paint::None, 0.0));
    let style = CharStyle { size: 0.014, fill: Paint::None, stroke: paint, stroke_width: 0.001, ..Default::default() };
    let mut text = TextObject::point(craft_geom::Point::new(0.06, 0.08), "H", style);
    text.xf = Affine::scale_non_uniform(1000.0, 500.0) * text.xf;
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, path).unwrap();
    d.insert(Some(layer), 1, text).unwrap();

    let svg = export(&d, &ExportOptions { outline_text: true, ..Default::default() });
    assert_eq!(svg.matches("<pattern ").count(), 2, "{svg}");
    assert!(svg.contains("patternTransform=\"matrix(0.0004 0 0 1 0.0004 0)\""), "{svg}");
}

/// `d` with every top-level instance replaced by its art moved as the instance moves it.
fn expanded(d: &Document) -> Document {
    let mut e = d.clone();
    let l = Arc::make_mut(&mut e.layers[0]);
    for c in l.children_mut().unwrap().iter_mut() {
        if let NodeKind::SymbolInstance { symbol, xf } = &c.kind {
            let sym = d.symbols.iter().find(|s| s.name == *symbol).unwrap();
            let mut art = vectorcraft_brush::instance_art(&sym.art, c);
            art.transform(*xf, false);
            *c = Arc::new(art);
        }
    }
    e
}

#[test]
fn masks_in_symbols_move_with_the_art_when_linked() {
    for linked in [true, false] {
        let mut d = Document::new(200.0, 120.0);
        let fill = |c| Appearance::basic(Paint::solid(c), Paint::None, 0.0);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), fill(Color::rgb8(200, 0, 0)));
        let shape = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 60.0)), fill(Color::WHITE));
        let mut mask = vectorcraft_doc::OpacityMask::new(shape, true);
        mask.linked = linked;
        art.extras_mut().mask = Some(Box::new(mask));
        d.symbols.push(Symbol { dynamic: false, name: "Half".into(), art: Arc::new(art) });
        instance(&mut d, "Half", Affine::translate((10.0, 10.0)));
        instance(&mut d, "Half", Affine::translate((15.0, 50.0)));
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.contains("<use "), linked, "{svg}");
        // As the instances' art moved by the model's own transform.
        let want = export(&expanded(&d), &ExportOptions::default());
        assert_similar(&resvg_render(&want, 200, 120), &resvg_render(&svg, 200, 120), 8.0, 0.001);
    }
}

/// A masked object in a symbol's art, drawn by an instance that scales it down: its stroke keeps
/// its weight, and the mask's region still covers all of it.
#[test]
fn a_mask_in_a_scaled_instance_covers_the_strokes_at_their_weight() {
    let mut d = Document::new(120.0, 120.0);
    let stroked = Appearance::basic(Paint::solid(Color::rgb8(200, 0, 0)), Paint::solid(Color::BLACK), 20.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), stroked);
    let shape = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shape, false)));
    d.symbols.push(Symbol { dynamic: false, name: "Framed".into(), art: Arc::new(art) });
    instance(&mut d, "Framed", Affine::translate((50.0, 50.0)) * Affine::scale(0.2));
    let svg = export(&d, &ExportOptions::default());
    let (canvas, written) = (render_artboard(&d), resvg_render(&svg, 120, 120));
    // The stroke runs 10 either side of the 20 × 20 square's edge at (50, 50).
    for (x, y) in [(43, 60), (77, 60), (60, 43), (60, 77)] {
        let (c, w) = (canvas.over_white(x, y), written.over_white(x, y));
        // test-lint: allow all-unguarded c is [u8; 3]
        assert!(c.iter().all(|v| *v < 60), "the stroke shows on the canvas at {x},{y}: {c:?}");
        // test-lint: allow all-unguarded c and w are [u8; 3]
        assert!(c.iter().zip(w).all(|(a, b)| (*a as i32 - b as i32).abs() <= 8), "at {x},{y}: canvas {c:?}, svg {w:?}\n{svg}");
    }
}

#[test]
fn symbols_inside_themselves_end() {
    let mut d = symbol_doc(1.0, &[Affine::translate((50.0, 50.0))]);
    let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::translate((5.0, 0.0)) });
    let mut g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(inner)], clip: false });
    g.name = Some("g".into());
    d.symbols.push(Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(g) });
    instance(&mut d, "Loop", Affine::translate((20.0, 20.0)));
    let svg = export(&d, &ExportOptions::default());
    // The symbol that holds itself is not written into itself; the other one still comes back.
    assert!(svg.matches("<use ").count() <= 3, "{svg}");
    let back = import(&svg).unwrap_or_else(|e| panic!("{e}: {svg}"));
    assert!(back.symbols.iter().any(|s| s.name == "My Mark"), "{svg}");
}

/// Two layers, the second hidden, each with a square.
fn layered() -> Document {
    let mut d = Document::new(100.0, 100.0);
    let fill = |c| Appearance::basic(Paint::solid(c), Paint::None, 0.0);
    let a = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), fill(Color::rgb8(255, 0, 0)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, a).unwrap();
    let mut hidden = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
    let b = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 90.0, 90.0)), fill(Color::rgb8(0, 0, 255)));
    hidden.children_mut().unwrap().push(Arc::new(b));
    hidden.visible = false;
    d.layers.push(Arc::new(hidden));
    d
}

#[test]
fn hidden_layers_are_kept_hidden_when_asked() {
    let d = layered();
    let plain = export(&d, &ExportOptions::default());
    assert!(!plain.contains("Notes") && plain.matches("<rect").count() == 1, "{plain}");
    // Page isolation wraps the layers in one more group.
    let mut isolated = d.clone();
    isolated.page_isolate = true;
    let styles = [vectorcraft_svg::Styling::PresentationAttributes, vectorcraft_svg::Styling::InlineStyle, vectorcraft_svg::Styling::InternalCss];
    for (d, styling) in styles.iter().map(|s| (&d, *s)).chain([(&isolated, vectorcraft_svg::Styling::InternalCss)]) {
        let kept = export(d, &ExportOptions { hidden_layers: true, styling, ..Default::default() });
        assert!(kept.contains("id=\"Notes\"") && kept.contains("display") && kept.matches("<rect").count() == 2, "{kept}");
        // Viewers don't show it.
        assert_eq!(resvg_render(&kept, 100, 100).pixel(70, 70), [255, 255, 255, 255], "{kept}");
        // It reopens as a hidden layer with its art.
        let back = import(&kept).unwrap();
        assert_eq!(back.layers.len(), 2, "{kept}");
        let notes = &back.layers[1];
        assert_eq!((notes.name.as_deref(), notes.visible), (Some("Notes"), false));
        assert_eq!(notes.children().unwrap().len(), 1);
        assert!(back.layers[0].visible);
    }
}

/// An animation rig (#522): hidden alternates (a group and a lone path) and rotation pivots kept as
/// `data-*` attributes.
const RIG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200" width="200" height="200">
  <g id="character" data-pivot="100,180">
    <g id="arm" data-pivot="60,100" data-z-order="2"><path d="M40 100 L60 90 L80 110 Z" fill="#b5835a"/></g>
    <g id="arm-raised" data-pivot="60,100" display="none"><path d="M40 100 L50 60 L70 70 Z" fill="#b5835a"/></g>
    <path id="eye-closed" d="M90 80 L110 80 L100 95 Z" fill="#000" style="display:none" data-blink="1"/>
  </g>
</svg>"##;

/// The `data-*` attributes of the object named `name`.
fn data_of(d: &Document, name: &str) -> Vec<(String, String)> {
    let mut found = vec![];
    d.walk(|n| {
        if n.name.as_deref() == Some(name) {
            found = n.extras().attrs.as_deref().map(|a| a.data.clone()).unwrap_or_default();
        }
    });
    found
}

#[test]
fn hidden_objects_and_data_attributes_round_trip() {
    let d = import(RIG).unwrap();
    let pivot = |v: &str| vec![("pivot".to_string(), v.to_string())];
    assert_eq!(data_of(&d, "character"), pivot("100,180"));
    assert_eq!(data_of(&d, "arm"), [("pivot".to_string(), "60,100".to_string()), ("z-order".to_string(), "2".to_string())]);
    assert_eq!(data_of(&d, "arm-raised"), pivot("60,100"));
    let hidden = |d: &Document| {
        let mut v = vec![];
        d.walk(|n| {
            if !n.visible {
                v.push(n.name.clone().unwrap_or_default());
            }
        });
        v
    };
    assert_eq!(hidden(&d), ["arm-raised", "eye-closed"]);
    // An export leaves the hidden objects out, their data with them; the others keep theirs.
    let plain = export(&d, &ExportOptions::default());
    assert!(!plain.contains("arm-raised") && !plain.contains("eye-closed") && plain.contains("data-pivot=\"60,100\""), "{plain}");
    let styles = [vectorcraft_svg::Styling::PresentationAttributes, vectorcraft_svg::Styling::InlineStyle, vectorcraft_svg::Styling::InternalCss];
    for styling in styles {
        // Kept (Save, or asked), they are written hidden and come back hidden, with every attribute.
        let kept = export(&d, &ExportOptions { hidden_layers: true, styling, ..Default::default() });
        assert!(kept.contains("data-pivot=\"100,180\"") && kept.contains("data-z-order=\"2\"") && kept.contains("data-blink=\"1\""), "{kept}");
        assert_eq!(resvg_render(&kept, 200, 200).pixel(100, 85), [255, 255, 255, 255], "hidden, not drawn: {kept}");
        let back = import(&kept).unwrap();
        assert_eq!(hidden(&back), ["arm-raised", "eye-closed"], "{kept}");
        for name in ["character", "arm", "arm-raised", "eye-closed"] {
            assert_eq!(data_of(&back, name), data_of(&d, name), "{name}: {kept}");
        }
    }
}

/// Each layer's art: clipping layer or not, and the kinds of its children.
fn layer_art(d: &Document) -> Vec<(String, bool, Vec<&'static str>)> {
    d.layers.iter().map(|l| (l.name.clone().unwrap_or_default(), l.clips(), l.children().unwrap().iter().map(|c| c.kind_label()).collect())).collect()
}

/// Two Inkscape layers clipped to the same window (#420), in pixels so resvg draws them at our scale.
const CLIPPED_LAYERS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="200" height="100" viewBox="0 0 200 100">
<defs><clipPath id="window"><rect x="5" y="5" width="190" height="90"/></clipPath></defs>
<g id="CUT" inkscape:groupmode="layer" inkscape:label="Cut lines" clip-path="url(#window)"><rect x="0" y="0" width="100" height="100" fill="#f00"/></g>
<g id="HATCH" inkscape:groupmode="layer" inkscape:label="HATCH" clip-path="url(#window)"><rect x="100" y="0" width="100" height="100" fill="#00f"/></g>
</svg>"##;

#[test]
fn clipped_layers_come_in_as_clipping_layers() {
    let d = import(CLIPPED_LAYERS).unwrap();
    assert_eq!(
        layer_art(&d),
        [("Cut lines".to_string(), true, vec!["Path", "Path"]), ("HATCH".to_string(), true, vec!["Path", "Path"])],
        "{:?}",
        d.layers
    );
    for l in &d.layers {
        let clip = &l.children().unwrap()[0];
        assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }) && clip.name.as_deref() == Some("window"));
        assert_eq!(clip.geometric_bounds().unwrap(), Rect::new(5.0, 5.0, 195.0, 95.0));
    }
    // Drawn as the SVG is: each layer cut to the window.
    assert_similar(&render_artboard(&d), &resvg_render(CLIPPED_LAYERS, 200, 100), 24.0, 0.002);
    // The issue's file (in points): two clipping layers, the names kept.
    let pt = CLIPPED_LAYERS.replace("width=\"200\" height=\"100\"", "width=\"200pt\" height=\"100pt\"");
    let d = import(&pt).unwrap();
    assert_eq!(d.layers.iter().map(|l| (l.name.as_deref().unwrap(), l.clips())).collect::<Vec<_>>(), [("Cut lines", true), ("HATCH", true)]);
}

#[test]
fn clipping_layers_round_trip() {
    let mut d = import(CLIPPED_LAYERS).unwrap();
    // A clip path clipped in turn: the layer's own clip outermost, the other one inside it.
    let nested = CLIPPED_LAYERS.replace(
        "<defs>",
        "<defs><clipPath id=\"left\"><rect x=\"0\" y=\"0\" width=\"60\" height=\"100\"/></clipPath><clipPath id=\"inner\" clip-path=\"url(#left)\"><rect x=\"20\" y=\"20\" width=\"160\" height=\"60\"/></clipPath>",
    );
    let nested = nested.replacen("url(#window)", "url(#inner)", 1);
    let n = import(&nested).unwrap();
    assert_eq!(layer_art(&n)[0], ("Cut lines".to_string(), true, vec!["Path", "Clip Group"]));
    assert_similar(&render_artboard(&n), &resvg_render(&nested, 200, 100), 24.0, 0.002);
    d.layers.push(n.layers[0].clone());
    let svg = export(&d, &ExportOptions::default());
    let back = import(&svg).unwrap();
    assert_eq!(layer_art(&back), layer_art(&d), "{svg}");
    assert_similar(&render_artboard(&back), &render_artboard(&d), 24.0, 0.002);
}

#[test]
fn text_joining_a_clipping_layer_stays_unclipped() {
    // Text beside clipped layers isn't in their clip: the layer keeps its clip as a clip group.
    let svg = CLIPPED_LAYERS
        .replace("<g id=\"CUT\"", "<text x=\"1\" y=\"99\">Before</text><g id=\"CUT\"")
        .replace("</svg>", "<text x=\"150\" y=\"99\">After</text></svg>");
    let d = import(&svg).unwrap();
    assert_eq!(
        layer_art(&d),
        [("Cut lines".to_string(), false, vec!["Type", "Clip Group"]), ("HATCH".to_string(), false, vec!["Clip Group", "Type"])],
        "{:?}",
        d.layers
    );
    for l in &d.layers {
        let g = l.children().unwrap().iter().find(|c| c.clips()).unwrap();
        assert_eq!(g.children().unwrap().iter().map(|c| c.kind_label()).collect::<Vec<_>>(), ["Path", "Path"]);
    }
}

#[test]
fn hidden_groups_others_use_stay_hidden() {
    // A display:none group a <use> refers to is a template, not a hidden layer.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100">
        <g id="tpl" style="display:none"><rect width="10" height="10" fill="red"/></g>
        <use xlink:href="#tpl" x="50" y="50"/>
    </svg>"##;
    let d = import(svg).unwrap();
    let (mut paths, mut hidden) = (0, 0);
    d.walk(|n| {
        paths += usize::from(n.path_data().is_some());
        hidden += usize::from(!n.visible);
    });
    // Read as before: the template isn't shown (nor shown through the `<use>`).
    assert_eq!((paths, hidden), (0, 0), "{:?}", d.layers);
}

/// The layer tree: each object by kind (layers and groups with their names), `(hidden)` when
/// hidden, its contents indented below it.
fn outline(d: &Document) -> Vec<String> {
    fn walk(n: &Node, depth: usize, out: &mut Vec<String>) {
        let name = n.children().map(|_| format!(" {}", n.name.as_deref().unwrap_or("-"))).unwrap_or_default();
        let hidden = if n.visible { "" } else { " (hidden)" };
        out.push(format!("{}{}{name}{hidden}", "  ".repeat(depth), n.kind_label()));
        for c in n.children().into_iter().flatten() {
            walk(c, depth + 1, out);
        }
    }
    let mut out = vec![];
    for l in &d.layers {
        walk(l, 0, &mut out);
    }
    out
}

/// Layers as other apps export them (#372): named top-level groups, one hidden; a hidden named
/// group and a hidden object inside a layer.
const EXPORTED_LAYERS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300" viewBox="0 0 400 300">
  <g id="Main">
    <rect id="plainStroke" x="20" y="50" width="120" height="60" style="fill:none;stroke:#000;stroke-width:4"/>
    <rect id="hiddenObject" x="200" y="50" width="60" height="60" style="display:none;fill:#fff;stroke:#000"/>
    <g id="HiddenSub" style="display:none"><circle cx="45" cy="175" r="25" style="fill:#fff;stroke:#000"/></g>
  </g>
  <g id="Second" display="none"><rect x="10" y="10" width="5" height="5"/></g>
</svg>"##;

#[test]
fn top_level_groups_become_named_layers() {
    let expected = ["Layer Main", "  Path", "  Path (hidden)", "  Group HiddenSub (hidden)", "    Path", "Layer Second (hidden)", "  Path"];
    let d = import(EXPORTED_LAYERS).unwrap();
    assert_eq!(outline(&d), expected);
    // A nested group stays a group: nothing in the file says it's a sublayer.
    // `data-name` names the layer when the id can't (spaces, punctuation).
    let named = EXPORTED_LAYERS.replace("<g id=\"Main\">", "<g id=\"Main_Art\" data-name=\"Main Art\">");
    assert_eq!(import(&named).unwrap().layers[0].name.as_deref(), Some("Main Art"));
    // Layers wrapped in more groups: a transform on all the art, or a `<switch>` choosing them.
    let moved = EXPORTED_LAYERS.replace("<g id=\"Main\">", "<g transform=\"translate(5 5)\"><g id=\"Main\">").replace("</svg>", "</g></svg>");
    let d = import(&moved).unwrap();
    assert_eq!(outline(&d), expected, "{moved}");
    let stroke = &d.layers[0].children().unwrap()[0];
    assert_eq!(stroke.geometric_bounds().unwrap(), Rect::new(25.0, 55.0, 145.0, 115.0));
    let switched = EXPORTED_LAYERS
        .replace("<g id=\"Main\">", "<switch><foreignObject requiredExtensions=\"urn:example:none\" width=\"1\" height=\"1\"/><g><g id=\"Main\">")
        .replace("</svg>", "</g></switch></svg>");
    assert_eq!(outline(&import(&switched).unwrap()), expected, "{switched}");
    // Art beside the groups puts everything in one layer, as before.
    let loose = EXPORTED_LAYERS.replace("</svg>", "<rect x=\"1\" y=\"1\" width=\"2\" height=\"2\"/></svg>");
    assert_eq!(import(&loose).unwrap().layers.iter().map(|l| l.name.as_deref()).collect::<Vec<_>>(), [Some("Layer 1")]);
}

/// An SVG of `body` with a triangle beside it, so that no group in it is a layer.
fn beside_art(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">{body}<path d="M90 90H95V95Z"/></svg>"#)
}

/// The hidden objects of `outline`, and the outline as if they were shown.
fn split_hidden(outline: &[String]) -> (Vec<String>, Vec<String>) {
    let hidden = outline.iter().filter_map(|l| l.strip_suffix(" (hidden)")).map(|l| l.trim().to_string()).collect();
    (hidden, outline.iter().map(|l| l.replace(" (hidden)", "")).collect())
}

/// Hidden art in a nested `<svg>`, a hidden nested `<svg>` and a hidden `<switch>` import as the same art
/// does when it is shown, hidden: at the same place, with the clip of the `<svg>`'s viewport and the one
/// child the `<switch>` chooses.
#[test]
fn hidden_nested_svgs_and_switches_import_hidden() {
    const ART: &str = r##"<rect width="10" height="10" fill="#f00"/><circle cx="5" cy="5" r="2"/>"##;
    let viewport = r#"x="20" y="10" width="40" height="20" viewBox="0 0 10 10" preserveAspectRatio="xMinYMin meet""#;
    let chosen = format!(
        r#"<g requiredExtensions="urn:example:none"><path d="M1 1H9V9Z"/></g><g id="b" transform="translate(20 10) scale(2)">{ART}</g><path d="M0 0H9V9Z"/>"#
    );
    let nested_switch = r#"<switch><path d="M0 0H9V9Z" systemLanguage="ja"/>SVG<path d="M0 0H9V9Z"/></switch>"#;
    let in_switch = |more: &str| nested_switch.replace("SVG", &format!(r#"<svg {viewport} systemLanguage="en" {more}>{ART}</svg>"#));
    let off = r#"display="none""#;
    for (what, shown, hidden, hides) in [
        (
            "a group in a nested svg",
            format!(r#"<svg {viewport}><g id="a">{ART}</g></svg>"#),
            format!(r#"<svg {viewport}><g id="a" {off}>{ART}</g></svg>"#),
            "Group a",
        ),
        ("a nested svg", format!("<svg {viewport}>{ART}</svg>"), format!("<svg {viewport} {off}>{ART}</svg>"), "Clip Group -"),
        (
            "a nested svg that doesn't clip",
            format!(r#"<svg {viewport} overflow="visible">{ART}</svg>"#),
            format!(r#"<svg {viewport} overflow="visible" style="display:none">{ART}</svg>"#),
            "Group -",
        ),
        (
            "a nested svg with an id",
            format!(r#"<svg id="n" {viewport}>{ART}</svg>"#),
            format!(r#"<svg id="n" {viewport} {off}>{ART}</svg>"#),
            "Clip Group n",
        ),
        ("a nested svg a switch chooses", in_switch(""), in_switch(off), "Clip Group -"),
        ("a switch", format!("<switch>{chosen}</switch>"), format!("<switch {off}>{chosen}</switch>"), "Group b"),
        (
            "a switch hidden by a rule",
            format!("<switch>{chosen}</switch>"),
            format!(r#"<style>.off{{display:none}}</style><switch class="off">{chosen}</switch>"#),
            "Group b",
        ),
    ] {
        let [shown, hidden] = [shown, hidden].map(|body| import(&beside_art(&body)).unwrap());
        let (hidden_objects, otherwise) = split_hidden(&outline(&hidden));
        assert_eq!(hidden_objects, [hides], "{what}");
        let as_shown = outline(&shown);
        assert_eq!(otherwise, as_shown, "{what}");
        for d in [&shown, &hidden] {
            let mut reds = vec![];
            d.walk(|n| {
                if n.path_data().is_some() && n.appearance.fill().is_some_and(|f| f.paint == Paint::solid(Color::rgb(1.0, 0.0, 0.0))) {
                    reds.push(n.geometric_bounds().unwrap());
                }
            });
            assert_eq!(reds, [Rect::new(20.0, 10.0, 40.0, 30.0)], "{what}");
        }
    }
}

/// Hidden `<svg>`s in one another are each hidden, and prefixes and namespaces may differ between them.
#[test]
fn hidden_svgs_in_a_hidden_svg_are_hidden_themselves() {
    let two = r#"<rect width="9" height="9"/><rect x="20" width="9" height="9"/>"#;
    let expected = ["Layer Layer 1", "  Group - (hidden)", "    Path", "    Path", "    Group - (hidden)", "      Path", "      Path", "  Path"];
    let body = format!(r#"<svg display="none">{two}<svg display="none">{two}</svg></svg>"#);
    let plain = beside_art(&body);
    let prefixed = format!(
        r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" width="200" height="100">{}<s:path d="M90 90H95V95Z"/></s:svg>"#,
        body.replacen("<svg", r#"<svg xmlns="http://www.w3.org/2000/svg""#, 1)
    );
    for svg in [plain, prefixed] {
        assert_eq!(outline(&import(&svg).unwrap()), expected, "{svg}");
    }
}

/// Hidden `<svg>`s written with nothing between them are hidden side by side, not in one another.
#[test]
fn hidden_svgs_side_by_side_stay_apart() {
    let hidden = r#"<svg display="none"><rect width="9" height="9"/><rect x="20" width="9" height="9"/></svg>"#;
    let group = ["  Group - (hidden)", "    Path", "    Path"];
    let expected = [&["Layer Layer 1"][..], &group, &group, &["  Path"]].concat();
    assert_eq!(outline(&import(&beside_art(&hidden.repeat(2))).unwrap()), expected);
}

/// A hidden object alone in a hidden group, `<svg>` or `<switch>` stays hidden by itself: showing the group
/// doesn't show it. A shown one is the hidden object itself.
#[test]
fn a_hidden_object_alone_in_hidden_art_stays_in_a_group() {
    for tag in ["g", "svg", "switch"] {
        let of = |more: &str| {
            let body = format!(r#"<{tag} display="none"><rect width="9" height="9" {more}/></{tag}>"#);
            outline(&import(&beside_art(&body)).unwrap())
        };
        assert_eq!(of(r#"display="none""#), ["Layer Layer 1", "  Group - (hidden)", "    Path (hidden)", "  Path"], "{tag}");
        assert_eq!(of(""), ["Layer Layer 1", "  Path (hidden)", "  Path"], "{tag}");
    }
}

/// Art that `!important` hides, in the `style` of an element or in a rule, imports hidden like other hidden art.
#[test]
fn art_hidden_with_important_imports_hidden() {
    for tag in ["g", "svg", "switch"] {
        let rule = format!("<style>svg>{tag}{{display:none!important}}</style>");
        for (sheet, own) in
            [("", r#"style="display:none!important""#), (rule.as_str(), ""), (rule.as_str(), r#"style="fill:#f00;display:none !important""#)]
        {
            let body = format!(r#"{sheet}<{tag} {own}><rect width="9" height="9"/></{tag}>"#);
            let expected = ["Layer Layer 1", "  Path (hidden)", "  Path"];
            assert_eq!(outline(&import(&beside_art(&body)).unwrap()), expected, "{tag} {sheet} {own}");
        }
    }
}

/// Art hidden by an attribute and an important first-child rule still imports hidden.
#[test]
fn hidden_art_that_a_first_child_rule_hides_too_imports_hidden() {
    let sheet = "<style>g:first-child{display:none!important}</style>";
    let body = format!(r#"{sheet}<g><g display="none"><rect width="9" height="9"/></g><circle cx="50" cy="50" r="5"/></g>"#);
    let expected = ["Layer Layer 1", "  Group -", "    Path (hidden)", "    Path", "  Path"];
    assert_eq!(outline(&import(&beside_art(&body)).unwrap()), expected);
}

/// The opacities of the objects of `d`, each group before what it holds.
fn opacities(d: &Document) -> Vec<f32> {
    let mut opacities = vec![];
    d.walk(|n| opacities.push(n.opacity));
    opacities
}

/// What a hidden nested `<svg>` or `<switch>` takes from its parent by `inherit` is what it takes when it is
/// shown, also when the `inherit` is `!important`.
#[test]
fn hidden_nested_art_inherits_from_its_parent() {
    for tag in ["svg", "switch"] {
        for inherit in [r#"opacity="inherit""#, r#"style="opacity:inherit!important""#] {
            for hidden in ["", r#"display="none""#] {
                let art = format!(r#"<{tag} {inherit} {hidden}><rect width="9" height="9"/></{tag}>"#);
                let d = import(&beside_art(&format!(r#"<g opacity="0.5"><path d="M50 50H60V60Z"/>{art}</g>"#))).unwrap();
                // The layer, the group and its two objects, and the art beside them.
                assert_eq!(opacities(&d), [1.0, 0.5, 1.0, 0.5, 1.0], "{art}");
            }
        }
    }
}

/// Art in a hidden nested `<svg>` keeps the opacity it sets over an `inherit` of its own.
#[test]
fn art_in_a_hidden_nested_svg_sets_its_own_opacity() {
    for hidden in ["", r#"display="none""#] {
        let group = r#"<g opacity="inherit" style="opacity:1"><rect width="9" height="9"/><rect x="20" width="9" height="9"/></g>"#;
        let art = format!(r#"<svg style="opacity:inherit!important" {hidden}>{group}</svg>"#);
        let d = import(&beside_art(&format!(r#"<g opacity="0.5"><path d="M50 50H60V60Z"/>{art}</g>"#))).unwrap();
        // The layer, the group and its path, the `<svg>` with its two paths, and the art beside them.
        assert_eq!(opacities(&d), [1.0, 0.5, 1.0, 0.5, 1.0, 1.0, 1.0], "{art}");
    }
}

/// A first-child rule wins over the `inherit` of a hidden nested `<svg>` as it does over that of a shown one.
#[test]
fn a_first_child_rule_wins_over_what_a_hidden_nested_svg_inherits() {
    for value in ["0.25", "0.25!important"] {
        for hidden in ["", r#"display="none""#] {
            let art = format!(r#"<g opacity="0.5"><svg opacity="inherit" {hidden}><rect width="9" height="9"/></svg><path d="M50 50H60V60Z"/></g>"#);
            let d = import(&beside_art(&format!("<style>g>svg:first-child{{opacity:{value}}}</style>{art}"))).unwrap();
            assert_eq!(opacities(&d), [1.0, 0.5, 0.25, 1.0, 1.0], "{value}: {art}");
        }
    }
}

/// A first-child rule can hide an object even when the element has no display attribute.
#[test]
fn art_hidden_only_by_a_first_child_rule_imports_hidden() {
    for tag in ["g", "svg", "switch"] {
        for value in ["none", "none!important"] {
            let art = format!(r#"<g><{tag}><rect width="9" height="9"/></{tag}><path d="M50 50H60V60Z"/></g>"#);
            let body = format!("<style>g>{tag}:first-child{{display:{value}}}</style>{art}");
            let expected = ["Layer Layer 1", "  Group -", "    Path (hidden)", "    Path", "  Path"];
            assert_eq!(outline(&import(&beside_art(&body)).unwrap()), expected, "{tag} {value}");
        }
    }
}

/// A first-child rule can show an object with a display attribute that hides it.
#[test]
fn art_shown_by_an_important_first_child_rule_imports_shown() {
    for tag in ["g", "svg"] {
        let art = format!(r#"<g><{tag} display="none"><rect width="9" height="9"/></{tag}><path d="M50 50H60V60Z"/></g>"#);
        let body = format!("<style>g>{tag}:first-child{{display:inline!important}}</style>{art}");
        let expected = ["Layer Layer 1", "  Group -", "    Path", "    Path", "  Path"];
        assert_eq!(outline(&import(&beside_art(&body)).unwrap()), expected, "{tag}");
    }
}

/// A first-child rule after an XML comment in a `<style>` applies to nothing, so it shows no hidden art.
#[test]
fn art_stays_hidden_when_a_first_child_rule_follows_a_style_comment() {
    let body = concat!(
        "<style>circle{fill:red}<!-- -->g:first-child{display:inline}</style>",
        r#"<g><g display="none"><rect width="9" height="9"/></g><path d="M50 50H60V60Z"/></g>"#,
    );
    let expected = ["Layer Layer 1", "  Group -", "    Path (hidden)", "    Path", "  Path"];
    assert_eq!(outline(&import(&beside_art(body)).unwrap()), expected);
}

/// A first-child rule outside the inheritance chain leaves the opacity inherited from the parent intact.
#[test]
fn an_unrelated_first_child_rule_preserves_inherited_opacity() {
    for tag in ["svg", "switch"] {
        for hidden in ["", r#"display="none""#] {
            let art =
                format!(r#"<g opacity="0.5"><path d="M50 50H60V60Z"/><{tag} opacity="inherit" {hidden}><rect width="9" height="9"/></{tag}></g>"#);
            let d = import(&beside_art(&format!("<style>rect.unrelated:first-child{{opacity:.25}}</style>{art}"))).unwrap();
            assert_eq!(opacities(&d), [1.0, 0.5, 1.0, 0.5, 1.0], "{art}");
        }
    }
}

/// The values that hidden nested `<svg>`s take from their parents by `inherit` are written up to 1 MiB in
/// all, as they are written: a quote takes six bytes. An `<svg>` past that is left out with a warning.
#[test]
fn hidden_svgs_that_inherit_too_much_are_left_out_with_a_warning() {
    let hidden = r#"<svg display="none" opacity="inherit"><rect width="9" height="9"/></svg>"#.repeat(600);
    // Each value with the bytes it is written in.
    for (opacity, written) in [(format!("0.5{}", "0".repeat(1997)), 2000), ("'".repeat(400), 2400)] {
        let (d, w) = vectorcraft_svg::import_with_report(&beside_art(&format!(r#"<g opacity="{opacity}">{hidden}</g>"#))).unwrap();
        assert_eq!(w, ["hidden art was left out: the styles it inherits are too long"], "{written}");
        assert_eq!(outline(&d).iter().filter(|l| l.ends_with(" (hidden)")).count(), (1 << 20) / written);
    }
}

/// A hidden nested `<svg>` takes the clip path, mask, filter and overflow of its parent by `inherit` as a
/// shown one does: from an attribute, a `style` or a rule, `!important` or not.
#[test]
fn a_hidden_nested_svg_inherits_the_look_of_its_parent() {
    let defs = r##"<clipPath id="c"><rect width="90" height="90"/></clipPath><mask id="m"><rect width="90" height="90" fill="#fff"/></mask><filter id="f"><feGaussianBlur stdDeviation="2"/></filter>"##;
    // Each with the value it has in a `<g>` that sets none.
    let links = [("clip-path", "url(#c)", "none"), ("mask", "url(#m)", "none"), ("filter", "url(#f)", "none")];
    for (name, value, initial) in links.into_iter().chain([("overflow", "hidden", "visible")]) {
        let looks = |sheet: &str, own: &str| {
            let art = format!(r#"<svg x="5" width="40" height="40" {own}><rect width="9" height="9"/><rect x="20" width="9" height="9"/></svg>"#);
            let body = format!(r#"<style>{sheet}</style><defs>{defs}</defs><g {name}="{value}"><path d="M50 50H60V60Z"/>{art}</g>"#);
            let mut looks = vec![];
            import(&beside_art(&body)).unwrap().walk(|n| looks.push((n.kind_label(), n.extras().mask.is_some(), n.appearance.effects.len())));
            looks
        };
        let without = looks("", &format!(r#"{name}="{initial}""#));
        for (sheet, own) in [
            (String::new(), format!(r#"{name}="inherit""#)),
            (String::new(), format!(r#"style="{name}:inherit!important""#)),
            (format!("g>svg{{{name}:inherit!important}}"), String::new()),
        ] {
            let shown = looks(&sheet, &own);
            assert_ne!(shown, without, "{name}: {sheet} {own}");
            assert_eq!(looks(&sheet, &format!(r#"{own} display="none""#)), shown, "{name}: {sheet} {own}");
        }
    }
}

/// A warning about a hidden text without an id doesn't name it by the id that import makes up for it.
#[test]
fn a_warning_about_hidden_text_names_no_made_up_id() {
    let text = r##"<text display="none" x="10" y="45" font-size="36" fill="#fc0" stroke="#000" stroke-width="8" paint-order="stroke">A<tspan stroke-width="2">b</tspan></text>"##;
    let (_, mut warnings) = vectorcraft_svg::import_with_report(&beside_art(text)).unwrap();
    warnings.retain(|w| w.starts_with("paint-order"));
    assert_eq!(warnings, ["paint-order on a text ignored: its characters' strokes differ"]);
}

/// A hidden `<svg>` of another namespace is no art: a `<switch>` passes it over.
#[test]
fn a_hidden_svg_of_another_namespace_is_not_imported() {
    let other = r#"<e:svg xmlns:e="urn:example" display="none"><e:rect width="9" height="9"/><rect width="9" height="9"/></e:svg>"#;
    let body = format!(r#"<switch>{other}<circle cx="9" cy="9" r="5"/></switch>"#);
    assert_eq!(outline(&import(&beside_art(&body)).unwrap()), ["Layer Layer 1", "  Path", "  Path"]);
}

/// Hidden flowed text (`<flowRoot>`) imports hidden, by itself and in a hidden nested `<svg>`.
#[test]
fn hidden_flowed_text_imports_hidden() {
    let flow =
        |more: &str| format!(r#"<flowRoot {more}><flowRegion><rect width="80" height="40"/></flowRegion><flowPara>Flowed</flowPara></flowRoot>"#);
    for body in [flow(r#"display="none""#), format!(r#"<svg display="none">{}</svg>"#, flow(""))] {
        let d = import(&beside_art(&body)).unwrap();
        let mut texts = vec![];
        for n in d.layers[0].children().unwrap() {
            if let NodeKind::Text(t) = &n.kind {
                texts.push((t.plain_text(), n.visible));
            }
        }
        assert_eq!(texts, [("Flowed".to_string(), false)], "{body}");
    }
}

/// Where the style sheet can't move into the elements, as with text or art from an XML entity, with too
/// many rules for the elements or with rules after an XML comment, which usvg doesn't read, a hidden nested
/// `<svg>` is left out with a warning, and the visible art keeps its look.
#[test]
fn a_hidden_nested_svg_is_left_out_where_the_style_sheet_cannot_move() {
    let hidden = r#"<svg display="none"><circle cx="9" cy="9" r="5"/></svg><rect width="9" height="9"/>"#;
    let red = "svg+rect{fill:#f00}";
    let entity = beside_art(&format!("<style>{red}</style>{hidden}&dot;"));
    let entity = format!(r#"<!DOCTYPE svg [<!ENTITY dot "<path d='M50 50H60V60Z'/>">]>{entity}"#);
    let rules = beside_art(&format!("<style>{red}{}</style>{hidden}{}", "line{fill:#00f}".repeat(1000), "<g/>".repeat(1000)));
    // Only the rule before the comment applies.
    let split = beside_art(&format!("<style>rect{{fill:#f00}}<!-- -->rect{{fill:#00f}}</style>{hidden}"));
    for (what, svg, paths) in [("an entity", entity, 3), ("many rules", rules, 2), ("a comment", split, 2)] {
        let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
        assert_eq!(w, ["hidden art was left out: the style sheet can't be kept when it is shown"], "{what}");
        let mut fills = vec![];
        d.walk(|n| fills.extend(n.path_data().and(n.appearance.fill()).map(|f| f.paint.clone())));
        assert_eq!((fills.len(), &fills[0]), (paths, &Paint::solid(Color::rgb(1.0, 0.0, 0.0))), "{what}");
    }
}

/// The style sheets match the art of a hidden nested `<svg>` as they do when it is shown: by its place
/// among the elements, and with no rule for groups on it.
#[test]
fn style_rules_apply_to_a_hidden_nested_svg_as_to_a_shown_one() {
    let sheet = "<style>g{fill:#f00}svg>svg{opacity:.5}svg>svg>rect{fill:#00f}</style>";
    let nested = |more: &str| beside_art(&format!(r#"{sheet}<svg {more}><rect width="9" height="9"/><circle cx="20" cy="5" r="4"/></svg>"#));
    let looks = |svg: &str| {
        let d = import(svg).unwrap();
        let mut looks = vec![];
        d.walk(|n| looks.push((n.opacity, n.appearance.fill().map(|f| f.paint.clone()))));
        looks
    };
    let shown = looks(&nested(""));
    assert_eq!(looks(&nested(r#"display="none""#)), shown);
    let blue = Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    assert!(shown.iter().any(|(_, fill)| *fill == blue) && shown.iter().any(|(opacity, _)| *opacity == 0.5), "{shown:?}");
}

/// A hidden nested `<svg>` beside the named groups joins the layer below it, and they stay layers.
#[test]
fn a_hidden_nested_svg_beside_layers_joins_one() {
    let nested = r#"<svg display="none"><rect width="9" height="9"/><rect x="20" width="9" height="9"/></svg>"#;
    let d = import(&EXPORTED_LAYERS.replace("  <g id=\"Second\"", &format!("{nested}<g id=\"Second\""))).unwrap();
    let main = ["Layer Main", "  Path", "  Path (hidden)", "  Group HiddenSub (hidden)", "    Path", "  Group - (hidden)", "    Path", "    Path"];
    assert_eq!(outline(&d), [&main[..], &["Layer Second (hidden)", "  Path"]].concat());
}

/// Hidden art that only defines something, that a link names, or that an XML entity holds stays out, and so
/// does the art of a hidden outermost `<svg>`.
#[test]
fn hidden_svgs_that_are_not_imported_stay_out() {
    let rect = r#"<rect width="9" height="9"/>"#;
    let hidden = format!(r#"<svg display="none">{rect}</svg>"#);
    let entity = |value: &str, body: &str| format!(r#"<!DOCTYPE svg [<!ENTITY u "{value}">]>{}"#, beside_art(body));
    for (what, svg) in [
        ("symbols", beside_art(&format!(r#"<svg display="none" width="9" height="9"><symbol id="s">{rect}</symbol><defs>{rect}</defs></svg>"#))),
        ("definitions", beside_art(&format!(r#"<defs>{hidden}</defs><symbol id="s">{hidden}</symbol><clipPath id="c">{hidden}</clipPath>"#))),
        ("a template", beside_art(&format!(r##"<svg id="s" display="none">{rect}</svg><use href="#s"/>"##))),
        ("a template after a space", beside_art(&format!(r##"<svg id="s" display="none">{rect}</svg><use href=" #s"/>"##))),
        ("an entity", entity(&hidden.replace('"', "'"), "&u;&u;")),
        ("a switch in an entity", entity("<switch display='none'><rect width='9' height='9'/></switch>", "&u;&u;")),
        ("an entity in a nested svg", entity("<g display='none'><rect width='9' height='9'/></g>", "<svg>&u;&u;</svg>")),
    ] {
        assert_eq!(outline(&import(&svg).unwrap()), ["Layer Layer 1", "  Path"], "{what}");
    }
    let outermost = beside_art(&format!(r#"<svg>{rect}</svg>{hidden}"#)).replacen("<svg", r#"<svg display="none""#, 1);
    assert_eq!(outline(&import(&outermost).unwrap()), ["Layer Layer 1"]);
}

/// Hidden art that an entity repeats comes back hidden in each place, whichever quotes the entity's value
/// stands in and also where the rules of the style sheet move into the elements.
#[test]
fn hidden_art_that_an_entity_repeats_imports_hidden() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    for held in [
        "<g display='none'><rect width='9' height='9' fill='#f00'/></g>",
        "<rect id='' width='9' height='9' fill='#f00' style='display:none'/>",
        "<rect width='9' height='9' fill='#f00' style='' display='none'/>",
    ] {
        for value in [format!("\"{held}\""), format!("'{}'", held.replace('\'', "\""))] {
            for sheet in ["", "<style>rect[width]{stroke:none}</style>"] {
                let svg = format!("<!DOCTYPE svg [<!ENTITY u {value}>]>{}", beside_art(&format!("{sheet}&u;&u;")));
                let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
                assert_eq!((outline(&d).join("\n"), w), ("Layer Layer 1\n  Path (hidden)\n  Path (hidden)\n  Path".to_string(), vec![]), "{svg}");
                let mut fills = vec![];
                d.walk(|n| fills.extend(n.path_data().and(n.appearance.fill()).map(|f| f.paint.clone())));
                assert_eq!(fills[..2], [red.clone(), red.clone()], "{svg}");
            }
        }
    }
}

/// Art that an entity shows in two places, hidden by a rule in one of them, stays visible in the other. The
/// hidden one is left out with a warning.
#[test]
fn art_an_entity_hides_in_one_place_only_stays_visible_in_the_other() {
    let body = "<style>g g{display:none}</style><g>&u;</g>&u;";
    let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<g><rect width='9' height='9'/></g>">]>{}"#, beside_art(body));
    let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
    assert_eq!((outline(&d).join("\n"), w.len()), ("Layer Layer 1\n  Path\n  Path".to_string(), 1), "{w:?}");
    // An unreferenced definition does not count as a visible copy. A symbol among them is left out with its own
    // warning.
    let unused = "1 unused symbol was left out";
    for (defs, warnings) in [
        ("<defs>&u;</defs>", vec![]),
        ("<defs id=\"assets\"><g id=\"mark\">&u;</g></defs>", vec![]),
        ("<symbol id=\"mark\">&u;</symbol>", vec![unused.to_string()]),
        ("<symbol id=\"mark\">&u;</symbol><a href=\"#mark\"/>", vec![unused.to_string()]),
        ("<symbol id=\"mark\">&u;</symbol><defs><use href=\"#mark\"/></defs>", vec![]),
        ("<pattern id=\"mark\" width=\"9\" height=\"9\">&u;</pattern><defs><rect id=\"r\" fill=\"url(#mark)\"/></defs>", vec![]),
    ] {
        let defined = svg.replace("</g>&u;", &format!("</g>{defs}"));
        assert_ne!(defined, svg);
        let (d, w) = vectorcraft_svg::import_with_report(&defined).unwrap();
        assert_eq!((outline(&d).join("\n"), w), ("Layer Layer 1\n  Path (hidden)\n  Path".to_string(), warnings), "{defs}");
    }
    // A definition counts when another one that is drawn links to it.
    let both = r##"<symbol id="mark">&u;</symbol><defs><symbol id="both"><use href="#mark"/></symbol></defs><use href="#both"/>"##;
    let (_, w) = vectorcraft_svg::import_with_report(&svg.replace("</g>&u;", &format!("</g>{both}"))).unwrap();
    assert_eq!(w, ["hidden art was left out: an XML entity shows it elsewhere too"]);
}

/// A pattern that a drawn one takes its content from counts as drawn by its `xml:id` as by its `id`, also when a
/// style sheet names the drawn one, and so does a symbol that a `<use>` shows. A link draws nothing of an element
/// of another namespace or of a pattern whose id a later one has too. The red art of the entity is drawn where it
/// counts as shown.
#[test]
fn art_an_entity_shows_through_an_xml_id_counts_as_shown() {
    let shared = "hidden art was left out: an XML entity shows it elsewhere too";
    let patterns = r##"<pattern id="inner" width="9" height="9">&u;</pattern><pattern id="outer" href="#inner"/>"##;
    let by_attribute = format!(r#"{patterns}<rect width="50" height="50" fill="url(#outer)"/>"#);
    let by_rule = format!(r#"<style>.p{{fill:url(#outer)}}</style>{patterns}<rect class="p" width="50" height="50"/>"#);
    let by_use = r##"<symbol id="mark">&u;</symbol><use href="#mark"/>"##.to_string();
    let foreign = r#"<defs><x:set xmlns:x="urn:x" id="mark">&u;</x:set></defs><rect width="50" height="50" fill="url(#mark)"/>"#.to_string();
    let twice = by_attribute.replace("<rect", r#"<pattern id="inner" width="9" height="9"><circle r="4"/></pattern><rect"#);
    for (shown, want) in [(by_attribute, true), (by_rule, true), (by_use, true), (foreign, false), (twice, false)] {
        for shown in [shown.replace(" id=", " xml:id="), shown] {
            let body = beside_art(&format!("<style>g g{{display:none}}</style><g>&u;</g>{shown}"));
            let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<g><rect width='9' height='9' fill='red'/></g>">]>{body}"#);
            assert_eq!(resvg_render(&svg, 200, 100).pixel(4, 4) == [255, 0, 0, 255], want, "{shown}");
            let (_, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
            assert_eq!(w.iter().filter(|w| *w == shared).count(), usize::from(want), "{shown}: {w:?}");
        }
    }
}

/// A drawn pattern inherits paint and markers from the elements around it, so the art of an entity in what those name
/// stays visible. A mask on an element around the pattern is not inherited, a gradient draws nothing with the paint
/// around it, and what a `<use>` shows inherits from the `<use>`: there the art is drawn nowhere else, and the copy
/// in the hidden group imports hidden.
#[test]
fn art_an_entity_shows_through_inherited_paint_counts_as_shown() {
    let shared = "hidden art was left out: an XML entity shows it elsewhere too";
    let inner = r#"<defs><pattern id="inner" width="9" height="9">&u;</pattern></defs>"#;
    let outer = r#"<pattern id="outer" width="20" height="20"><path d="M0 0H20V20"/></pattern>"#;
    let drawn = r#"<rect width="50" height="50" fill="url(#outer)"/>"#;
    let marker = r#"<marker id="tip">&u;</marker>"#;
    let mask = r#"<mask id="cut">&u;</mask>"#;
    let gradient = r##"<linearGradient id="outer"><stop stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>"##;
    for (shown, want) in [
        (format!(r#"{inner}<defs fill="url(#inner)">{outer}</defs>{drawn}"#), true),
        (format!(r#"{inner}<defs><g style="stroke:url(#inner)"><g>{outer}</g></g></defs>{drawn}"#), true),
        (format!(r#"{marker}<defs style="marker:url(#tip)">{outer}</defs>{drawn}"#), true),
        (
            format!(r#"<style>.p{{fill:url(#outer)}}</style>{inner}<defs fill="url(#inner)">{outer}</defs><rect class="p" width="50" height="50"/>"#),
            true,
        ),
        // The pattern that is inherited inherits from the elements around it in turn.
        (
            format!(
                r#"{inner}<defs fill="url(#inner)"><pattern id="middle" width="9" height="9"><path d="M0 0H9V9"/></pattern></defs><defs fill="url(#middle)">{outer}</defs>{drawn}"#
            ),
            true,
        ),
        (format!(r#"{inner}<defs fill="url(#inner)">{outer}</defs>"#), false),
        (format!(r#"{mask}<defs mask="url(#cut)">{outer}</defs>{drawn}"#), false),
        (format!(r#"{inner}<defs fill="url(#inner)">{gradient}</defs>{drawn}"#), false),
        (format!(r##"{inner}<defs fill="url(#inner)"><path id="art" d="M0 0H20V20"/></defs><use href="#art"/>"##), false),
    ] {
        let body = beside_art(&format!("<style>g g{{display:none}}</style><g>&u;</g>{shown}"));
        let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<g><rect width='9' height='9'/></g>">]>{body}"#);
        let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
        let left_out = w.iter().filter(|w| *w == shared).count();
        let hidden = outline(&d).iter().filter(|l| l.ends_with(" (hidden)")).count();
        assert_eq!((left_out, hidden), if want { (1, 0) } else { (0, 1) }, "{shown}: {w:?}");
    }
}

/// A hidden group of an entity that holds nothing to draw is left out without a warning.
#[test]
fn an_empty_group_an_entity_hides_in_one_place_gives_no_warning() {
    let body = "<style>g g{display:none}</style><g>&u;</g>&u;";
    for (held, count) in [("<g/>", 0), ("<g><g><desc>note</desc></g></g>", 0), ("<g><line x2='9'/></g>", 1)] {
        let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "{held}">]>{}"#, beside_art(body));
        let (_, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
        assert_eq!(w, vec!["hidden art was left out: an XML entity shows it elsewhere too"; count], "{held}");
    }
}

/// Where the rules move into the elements, art that an entity hides in one place and shows in another is
/// visible in both, with a warning about the look they share.
#[test]
fn art_an_entity_hides_in_one_place_only_is_visible_where_the_rules_move() {
    // The class gives the last rectangle an id, which the attribute selector could match.
    let import_with = |own: &str, rules: &str| {
        let body = format!(r#"<style>{rules}[fill]{{stroke:#00f}}</style><g>&u;</g>&u;<rect class="a" width="5" height="5"/>"#);
        let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<g {own}><rect width='9' height='9'/></g>">]>{}"#, beside_art(&body));
        let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
        (outline(&d), w)
    };
    for (own, rules) in [
        ("", "g g{display:none}"),
        ("style='display:none'", "svg>g{display:inline!important}"),
        ("display='none' style='fill:#000'", "g g{stroke:none}svg>g{display:inline}"),
    ] {
        let (outline, w) = import_with(own, rules);
        assert_eq!(outline, ["Layer Layer 1", "  Path", "  Path", "  Path", "  Path"], "{own} {rules}");
        assert_eq!(w, ["art that an XML entity repeats has the same look in each place"], "{own} {rules}");
    }
}

/// Art of an entity in a hidden group is not shown there: the art that a rule hides in the other place comes in
/// hidden, also where the rules move into the elements.
#[test]
fn art_an_entity_shows_only_in_a_hidden_group_imports_hidden() {
    for rules in ["", "[fill]{stroke:#00f}"] {
        let body = format!(r#"<style>g>g{{display:none}}{rules}</style><g>&u;</g><a display="none">&u;</a><rect class="a" width="5" height="5"/>"#);
        let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<g><rect width='9' height='9'/></g>">]>{}"#, beside_art(&body));
        let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
        assert_eq!(outline(&d)[..2], ["Layer Layer 1", "  Path (hidden)"], "{rules}");
        assert!(w.is_empty(), "{rules} {w:?}");
    }
}

/// Art of an entity that a first-child rule hides in each place comes back hidden.
#[test]
fn art_of_an_entity_hidden_by_a_first_child_rule_imports_hidden() {
    let body = "<style>g>g:first-child{display:none}</style><g>&u;</g><g>&u;</g>";
    let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<g><rect width='9' height='9'/></g>">]>{}"#, beside_art(body));
    let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
    assert_eq!(outline(&d), ["Layer Layer 1", "  Path (hidden)", "  Path (hidden)", "  Path"]);
    assert!(w.is_empty(), "{w:?}");
}

/// A hex color can share an ID with an unused definition. The hidden copy still imports.
#[test]
fn a_hex_color_does_not_make_an_entity_copy_in_defs_visible() {
    let body = "<style>g g{display:none}</style><g>&u;</g><defs id='abc'>&u;</defs>";
    let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<g><rect width='9' height='9' fill='#abc'/></g>">]>{}"#, beside_art(body));
    let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
    assert_eq!(outline(&d), ["Layer Layer 1", "  Path (hidden)", "  Path"]);
    assert!(w.is_empty(), "{w:?}");
}

/// Where a `:not()` rule hides the art of an entity in one of its places only, both come in visible, with a
/// warning about the look they share and none about hidden art.
#[test]
fn a_not_rule_leaves_an_entity_visible_where_it_does_not_match() {
    let entity = |body: &str| format!(r#"<!DOCTYPE svg [<!ENTITY u "<rect width='9' height='9'/>">]>{}"#, beside_art(body));
    let sheet = "<style>g rect:not(.keep){display:none}</style>";
    let mixed = entity(&format!("{sheet}<g>&u;</g>&u;"));
    let (d, w) = vectorcraft_svg::import_with_report(&mixed).unwrap();
    assert_eq!(outline(&d), ["Layer Layer 1", "  Path", "  Path", "  Path"]);
    assert_eq!(w, ["art that an XML entity repeats has the same look in each place"]);

    // The rule before the comment hides the first one without the `:not()` rule, so it is left out.
    let commented = "<style>g rect{display:none}<!-- -->g rect{display:inline}g rect:not(.keep){display:none}</style>";
    let (d, w) = vectorcraft_svg::import_with_report(&entity(&format!("{commented}<g>&u;</g>&u;"))).unwrap();
    assert_eq!(outline(&d), ["Layer Layer 1", "  Path", "  Path"]);
    assert!(w.iter().any(|note| note.contains("left out")), "{w:?}");

    let hidden = entity(&format!("{sheet}<g>&u;</g><g>&u;</g>"));
    let (d, w) = vectorcraft_svg::import_with_report(&hidden).unwrap();
    assert_eq!(outline(&d), ["Layer Layer 1", "  Path (hidden)", "  Path (hidden)", "  Path"]);
    assert!(w.is_empty(), "{w:?}");
}

/// Where a rule with `:not()` gives the art of an entity another look in one of its places, the file opens
/// with one look for both and a warning.
#[test]
fn art_an_entity_repeats_with_other_not_rules_opens_with_a_warning() {
    let body = "<style>g rect:not(.x){fill:#f00}</style><g>&u;</g>&u;";
    let svg = format!(r#"<!DOCTYPE svg [<!ENTITY u "<rect width='9' height='9'/>">]>{}"#, beside_art(body));
    let (d, w) = vectorcraft_svg::import_with_report(&svg).unwrap();
    assert_eq!(outline(&d), ["Layer Layer 1", "  Path", "  Path", "  Path"]);
    assert_eq!(w, ["art that an XML entity repeats has the same look in each place"]);
}

/// Each hidden `<svg>` around another nests its art one deeper. Past the limit on depth, the art is left out
/// with a warning, and the file still opens.
#[test]
fn hidden_svgs_nested_too_deeply_are_left_out_with_a_warning() {
    let nested = |n: usize| beside_art(&format!(r#"{}<rect width="9" height="9"/>{}"#, r#"<svg display="none">"#.repeat(n), "</svg>".repeat(n)));
    let (d, w) = vectorcraft_svg::import_with_report(&nested(20)).unwrap();
    let hidden = outline(&d).iter().filter(|l| l.ends_with(" (hidden)")).count();
    assert_eq!((hidden, w), (20, vec![]));
    let deep = nested(200);
    let read = move || vectorcraft_svg::import_with_report(&deep).unwrap();
    let (d, w) = std::thread::Builder::new().stack_size(8 << 20).spawn(read).unwrap().join().unwrap();
    let warning = "hidden art was left out: it is nested too deeply".to_string();
    assert_eq!((outline(&d), w), (["Layer Layer 1", "  Path"].map(String::from).to_vec(), vec![warning]));
}

/// The named top-level groups of a file whose root has a `background-color` are still its layers,
/// with the color in a layer of its own below them, wherever the color is set.
#[test]
fn a_root_background_color_is_a_layer_below_the_files_layers() {
    const LAYERED: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 40 20"><g id="Left"><rect width="10" height="10" fill="#f00"/></g><g id="Right"><rect x="20" width="10" height="10" fill="#00f"/></g></svg>"##;
    let expected = ["Layer Background", "  Path", "Layer Left", "  Path", "Layer Right", "  Path"];
    for (name, svg) in [
        ("attribute", LAYERED.replacen("<svg", r#"<svg background-color="lime""#, 1)),
        ("style attribute", LAYERED.replacen("<svg", r#"<svg style="background-color:lime""#, 1)),
        (
            "style sheet",
            LAYERED.replacen("<g ", "<style>svg{background-color:lime !important}</style><g ", 1).replacen(
                "<svg",
                r#"<svg background-color="none""#,
                1,
            ),
        ),
    ] {
        let d = import(&svg).unwrap();
        assert_eq!(outline(&d), expected, "{name}");
        let page = d.layers[0].children().unwrap()[0].geometric_bounds().unwrap();
        assert_eq!(page, d.artboards[0].rect, "{name}");
        assert_similar(&render_artboard(&d), &resvg_render(&svg, 80, 40), 24.0, 0.002);
    }
    // The layers wrapped in a group that moves them: the color stays where the page is.
    let green = LAYERED.replacen("<svg", r#"<svg style="background-color:lime""#, 1);
    let moved = green.replacen("<g ", r#"<g transform="translate(5 5)"><g "#, 1).replace("</svg>", "</g></svg>");
    let d = import(&moved).unwrap();
    assert_eq!(outline(&d), expected);
    assert_eq!(d.layers[0].children().unwrap()[0].geometric_bounds().unwrap(), d.artboards[0].rect);
    assert_similar(&render_artboard(&d), &resvg_render(&moved, 80, 40), 24.0, 0.002);
    // Type below the first layer joins that layer, not the color's.
    let typed = import(&green.replacen("<g ", r#"<text y="9">Before</text><g "#, 1)).unwrap();
    let art: Vec<_> = layer_art(&typed).into_iter().map(|(name, _, art)| (name, art)).collect();
    assert_eq!(art, [("Background".to_string(), vec!["Path"]), ("Left".into(), vec!["Type", "Path"]), ("Right".into(), vec!["Path"])]);
    // A file's own layer keeps the name.
    let named = import(&green.replace("Left", "Background")).unwrap();
    assert_eq!(named.layers.iter().map(|l| l.name.as_deref().unwrap()).collect::<Vec<_>>(), ["Background 2", "Background", "Right"]);
}

/// A sublayer keeps the name too, and the ruler guide saved with it.
#[test]
fn a_guide_stays_on_the_sublayer_named_like_the_root_background() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" style="background-color:lime"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Background"/></vc:settings></metadata><g id="Art"><rect width="10" height="10"/><g id="Background" data-vc-layer="sublayer"><rect width="5" height="5"/></g></g></svg>"#;
    let d = import(svg).unwrap();
    assert_eq!(d.layers.iter().map(|l| l.name.as_deref().unwrap()).collect::<Vec<_>>(), ["Background 2", "Art"]);
    let sublayer = d.layers[1].children().unwrap().iter().find(|n| n.is_layer()).unwrap();
    assert_eq!(sublayer.name.as_deref(), Some("Background"));
    assert_eq!(d.ruler_guides().iter().map(|g| g.layer).collect::<Vec<_>>(), [Some(sublayer.id)]);
}

/// A guide saved without a layer, or with one the file doesn't hold, goes to the topmost of the
/// file's layers when all of them are hidden, not to the visible one of the root's background.
#[test]
fn a_guide_without_a_layer_stays_off_the_root_background() {
    for layer in ["", r#"layer="Gone""#] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" style="background-color:lime"><metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" {layer}/></vc:settings></metadata><g id="Low" display="none"><rect width="10" height="10"/></g><g id="Top" display="none"><rect width="5" height="5"/></g></svg>"#
        );
        let d = import(&svg).unwrap();
        assert_eq!(
            d.layers.iter().map(|l| (l.name.as_deref().unwrap(), l.visible)).collect::<Vec<_>>(),
            [("Background", true), ("Low", false), ("Top", false)]
        );
        assert_eq!(d.ruler_guides().iter().map(|g| g.layer).collect::<Vec<_>>(), [Some(d.layers[2].id)], "{layer}");
    }
}

/// A group around the layers that keeps them from blending with the root's background stays a group.
/// One that keeps nothing from blending is no more than a wrapper.
#[test]
fn a_group_isolated_from_the_root_background_stays_isolated() {
    let svg = |background: &str, group: &str, art: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" background-color="{background}"><g {group}><g id="Art"><rect width="40" height="20" fill="#f00" {art}/></g></g></svg>"##
        )
    };
    let (isolated, moved, multiply) = (r#"style="isolation:isolate""#, r#"transform="translate(0 .5)""#, r#"style="mix-blend-mode:multiply""#);
    // The same art in a root that is isolated itself, and holds the background with the art.
    let in_isolated = |svg: String| svg.replacen("<svg", &format!("<svg {isolated}"), 1);
    let names = |d: &Document| d.layers.iter().map(|l| l.name.clone().unwrap()).collect::<Vec<_>>();
    let plain = svg("lime", isolated, multiply);
    for svg in [plain.clone(), in_isolated(plain)] {
        let d = import(&svg).unwrap();
        assert_eq!(names(&d), ["Layer 1"], "{svg}");
        let [r, g, b, _] = render_artboard(&d).pixel(20, 10);
        assert!(r > 250 && g < 4 && b < 4, "the red doesn't multiply with the lime: {r} {g} {b}: {svg}");
    }
    // Not isolated, it does, on layers of their own.
    let plain = svg("lime", moved, multiply);
    for svg in [plain.clone(), in_isolated(plain)] {
        let d = import(&svg).unwrap();
        assert_eq!(names(&d), ["Background", "Art"], "{svg}");
        let [r, g, b, _] = render_artboard(&d).pixel(20, 10);
        assert!(r < 4 && g < 4 && b < 4, "the red multiplies with the lime: {r} {g} {b}: {svg}");
    }
    assert_eq!(names(&import(&svg("lime", isolated, "")).unwrap()), ["Background", "Art"], "nothing blends");
    assert_eq!(names(&import(&svg("transparent", isolated, multiply)).unwrap()), ["Art"], "no color to blend with");
}

/// What paints no background makes no layer for one, and a file's own rectangle under its groups is
/// still art beside them.
#[test]
fn only_a_painted_root_background_makes_a_layer() {
    let svg = |root: &str, first: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" {root}>{first}<g id="Art"><rect width="10" height="10"/></g></svg>"#
        )
    };
    let names = |svg: &str| import(svg).unwrap().layers.iter().map(|l| l.name.clone().unwrap()).collect::<Vec<_>>();
    assert_eq!(names(&svg(r#"style="background-color:transparent""#, "")), ["Art"]);
    let page = r#"<rect width="40" height="20" fill="lime"/>"#;
    for root in ["", r#"background-color="none""#, r#"style="background-color:lime""#] {
        assert_eq!(names(&svg(root, page)), ["Layer 1"], "{root}");
    }
}

/// Layer "Base" holding a path, a named group, a clipping sublayer and a hidden sublayer "Notes"
/// with a sublayer of its own; layer "Top" above it.
fn sublayered() -> Document {
    let mut d = Document::new(100.0, 100.0);
    let square = |d: &mut Document, x: f64| {
        let ap = Appearance::basic(Paint::solid(Color::rgb8(200, 30, 30)), Paint::None, 0.0);
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, x, x + 10.0, x + 10.0)), ap))
    };
    let layer = |children: Vec<Arc<Node>>, d: &mut Document, name: &str| {
        let mut l = Node::layer(d.alloc_id(), name, vectorcraft_doc::LayerColor::Preset(3));
        *l.children_mut().unwrap() = children;
        l
    };
    let deep = layer(vec![square(&mut d, 60.0)], &mut d, "Deep");
    let mut notes = layer(vec![square(&mut d, 50.0), Arc::new(deep)], &mut d, "Notes");
    notes.visible = false;
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut window = layer(vec![Arc::new(clip), square(&mut d, 25.0)], &mut d, "Window");
    window.set_clips(true);
    let mut group = Node::group(d.alloc_id(), vec![square(&mut d, 30.0), square(&mut d, 40.0)]);
    group.name = Some("Pair".into());
    let art = vec![square(&mut d, 10.0), Arc::new(group), Arc::new(window), Arc::new(notes)];
    let base = Arc::make_mut(&mut d.layers[0]);
    base.name = Some("Base".into());
    *base.children_mut().unwrap() = art;
    let top = layer(vec![square(&mut d, 80.0)], &mut d, "Top");
    d.layers.push(Arc::new(top));
    d
}

#[test]
fn sublayers_round_trip() {
    let d = sublayered();
    let expected = [
        "Layer Base",
        "  Path",
        "  Group Pair",
        "    Path",
        "    Path",
        "  Layer Window",
        "    Path",
        "    Path",
        "  Layer Notes (hidden)",
        "    Path",
        "    Layer Deep",
        "      Path",
        "Layer Top",
        "  Path",
    ];
    assert_eq!(outline(&d), expected);
    let styles = [vectorcraft_svg::Styling::PresentationAttributes, vectorcraft_svg::Styling::InlineStyle, vectorcraft_svg::Styling::InternalCss];
    for styling in styles {
        // Saved with the hidden sublayer: the same tree comes back.
        let kept = export(&d, &ExportOptions { hidden_layers: true, styling, ..Default::default() });
        assert_eq!(kept.matches("data-vc-layer").count(), 3, "sublayers only: {kept}");
        let back = import(&kept).unwrap();
        assert_eq!(outline(&back), expected, "{kept}");
        // A sublayer takes its layer's colour.
        back.walk(|n| {
            if let NodeKind::Layer { color, .. } = &n.kind
                && n.name.as_deref() != Some("Top")
            {
                assert_eq!(*color, vectorcraft_doc::LayerColor::Preset(0), "{:?}", n.name);
            }
        });
        assert!(back.layers[0].children().unwrap()[2].clips());
        assert_similar(&render_artboard(&back), &render_artboard(&d), 24.0, 0.002);
    }
    // Exported without hidden art, the visible sublayer still comes back as one.
    let plain = import(&export(&d, &ExportOptions::default())).unwrap();
    assert_eq!(
        outline(&plain),
        ["Layer Base", "  Path", "  Group Pair", "    Path", "    Path", "  Layer Window", "    Path", "    Path", "Layer Top", "  Path"]
    );
}

#[test]
fn a_root_element_names_the_one_layer() {
    // A one-layer document exported with its art loose under the root, which carries the name.
    let svg = r##"<svg version="1.1" id="Main" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 300">
  <rect x="20" y="50" width="120" height="60" style="fill:none;stroke:#000;stroke-width:4"/>
  <g id="HiddenSub" style="display:none;"><circle cx="45" cy="175" r="25"/></g>
</svg>"##;
    assert_eq!(outline(&import(svg).unwrap()), ["Layer Main", "  Path", "  Group HiddenSub (hidden)", "    Path"]);
    // `data-name` when the id can't hold the name.
    let named = svg.replace("id=\"Main\"", "id=\"Main_Art\" data-name=\"Main Art\"");
    assert_eq!(import(&named).unwrap().layers[0].name.as_deref(), Some("Main Art"));
    let names = |svg: &str| import(svg).unwrap().layers.iter().map(|l| l.name.clone().unwrap()).collect::<Vec<_>>();
    // Not when the groups at the top are the layers.
    assert_eq!(names(&svg.replace("<rect", "<g id=\"Art\"><rect").replace("stroke-width:4\"/>", "stroke-width:4\"/></g>")), ["Art", "HiddenSub"]);
    // Nor from the id Inkscape gives its root.
    let inkscape = svg.replace("id=\"Main\"", "id=\"svg8\" xmlns:inkscape=\"http://www.inkscape.org/namespaces/inkscape\" inkscape:version=\"1.3\"");
    assert_eq!(names(&inkscape), ["Layer 1"]);
}

#[test]
fn marked_groups_are_sublayers_only_in_layers() {
    // Inkscape marks its layers and sublayers; one marked group in a plain group stays a group.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="100" height="100">
  <g id="layer1" inkscape:groupmode="layer" inkscape:label="Base">
    <rect x="1" y="1" width="5" height="5"/>
    <g id="layer2" inkscape:groupmode="layer" inkscape:label="Sub" style="display:none">
      <rect x="10" y="10" width="5" height="5"/>
      <g id="layer3" inkscape:groupmode="layer" inkscape:label="Deeper"><rect x="20" y="10" width="5" height="5"/></g>
    </g>
    <g id="g1"><rect x="30" y="1" width="5" height="5"/><g id="layer4" data-vc-layer="sublayer"><rect x="40" y="1" width="5" height="5"/></g></g>
  </g>
</svg>"##;
    let d = import(svg).unwrap();
    assert_eq!(
        outline(&d),
        [
            "Layer Base",
            "  Path",
            "  Layer Sub (hidden)",
            "    Path",
            "    Layer Deeper",
            "      Path",
            "  Group g1",
            "    Path",
            "    Group layer4",
            "      Path",
        ]
    );
    // Art outside layers ("Layer 1" holds it): a marked group there is a sublayer of it.
    let loose = svg.replace("</svg>", "<rect x=\"1\" y=\"1\" width=\"2\" height=\"2\"/></svg>");
    let d = import(&loose).unwrap();
    assert_eq!(outline(&d)[..4], ["Layer Layer 1", "  Layer Base", "    Path", "    Layer Sub (hidden)"]);
}

#[test]
fn editing_data_notices_edits_made_elsewhere() {
    let d = symbol_doc(2.0, &[Affine::translate((50.0, 50.0))]);
    let opts = ExportOptions { preserve_editing: true, metadata: true, ..Default::default() };
    let svg = export_full(&d, &opts, Some(b"native bytes")).svg;
    assert!(svg.contains("<![CDATA[") && svg.contains(" hash=\""), "{svg}");
    let e = editing(&svg).unwrap();
    assert!(e.intact && e.data == vectorcraft_svg::base64_encode(b"native bytes"));
    // Re-indented, with other line endings: still the same picture.
    let reformatted = svg.replace("\n  ", "\r\n\t\t");
    assert!(editing(&reformatted).unwrap().intact);
    let minified = export_full(&d, &ExportOptions { minify: true, ..opts.clone() }, Some(b"native bytes")).svg;
    assert!(editing(&minified).unwrap().intact);
    // A colour changed elsewhere.
    let edited = svg.replacen("#1e5adc", "#ff0000", 1);
    assert_ne!(edited, svg);
    assert!(!editing(&edited).unwrap().intact);
    // Metadata edits don't count: only the markup around the <metadata> element does.
    let retitled = svg.replacen("<dc:format>", "<dc:creator>someone</dc:creator><dc:format>", 1);
    assert!(editing(&retitled).unwrap().intact);
    // Unique ids hash the final output.
    let unique = export_full(&d, &ExportOptions { object_ids: vectorcraft_svg::ObjectIds::Unique, ..opts }, Some(b"native bytes")).svg;
    assert!(editing(&unique).unwrap().intact);
}

#[test]
fn editing_data_reads_physical_root_size_independently_of_native_units() {
    for size in ["1pt", "1pc", "1in", "1mm", "1cm", "96", "96px", "100%", "invalid"] {
        for dimension in ["width", "height"] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" {dimension}="{size}">
                <metadata><vc:document xmlns:vc="urn:vectorcraft:editing">bmF0aXZl</vc:document></metadata></svg>"#
            );
            let read = editing(&svg).unwrap();
            assert_eq!(read.physical_size, matches!(size, "1pt" | "1pc" | "1in" | "1mm" | "1cm"), "{svg}");
        }
    }
    assert!(editing("<svg").is_none());
    assert!(editing("<svg xmlns=\"http://www.w3.org/2000/svg\"/>").is_none());
}

#[test]
fn svg_contour_fallback_keeps_stop_opacity_and_the_fill_rule() {
    use craft_geom::FillRule;
    let mut d = Document::new(100.0, 100.0);
    let mut shape = shapes::rectangle(Rect::new(5.0, 5.0, 95.0, 95.0));
    shape.subpaths.extend(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)).subpaths);
    for _ in 0..550 {
        for _ in 0..2 {
            shape.subpaths.extend(shapes::rectangle(Rect::new(60.0, 60.0, 65.0, 65.0)).subpaths);
        }
    }
    let mut stop = GradientStop::new(0.0, Color::BLACK);
    stop.opacity = 0.5;
    let g = Gradient::new(GradientKind::Contour, vec![stop, GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let mut ap = Appearance::basic(paint, Paint::None, 0.0);
    let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut ap.items[0] else { panic!("expected a fill") };
    fill.opacity = 0.5;
    let mut art = Node::path(d.alloc_id(), shape, ap);
    let NodeKind::Path { rule, .. } = &mut art.kind else { panic!("expected a path") };
    *rule = FillRule::EvenOdd;
    d.insert(d.default_layer(), 0, art).unwrap();
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(warnings.iter().any(|w| w.contains("first color stop")), "{warnings:?}");
    let image = resvg_render(&svg, 100, 100);
    let filled = image.over_white(45, 45)[0];
    assert!((175..=205).contains(&filled), "stop and item opacities both apply: {filled}");
    assert!(image.over_white(20, 20)[0] > 245, "the even-odd hole stays clear");
}

#[test]
fn svg_zero_opacity_contour_rows_export_without_images_or_warnings() {
    let mut d = Document::new(100.0, 100.0);
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut appearance = Appearance::basic(paint.clone(), paint, 4.0);
    appearance.fill_mut().unwrap().opacity = 0.0;
    appearance.stroke_mut().unwrap().opacity = 0.0;
    let shape = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    let art = Node::path(d.alloc_id(), shape, appearance);
    d.insert(d.default_layer(), 0, art).unwrap();
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(!svg.contains("<image") && !warnings.iter().any(|w| w.contains("contour gradient")), "{warnings:?}");
}

#[test]
fn svg_zero_opacity_contour_rows_keep_rasterize_warnings() {
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    for stroke in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut appearance = Appearance::basic(paint.clone(), paint.clone(), 4.0);
        appearance.fill_mut().unwrap().opacity = 0.0;
        appearance.stroke_mut().unwrap().opacity = 0.0;
        let row = appearance.items.iter_mut().find(|i| i.is_fill() != stroke).unwrap();
        row.effects_mut().push(vectorcraft_doc::Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true });
        let shape = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
        let art = Node::path(d.alloc_id(), shape, appearance);
        d.insert(d.default_layer(), 0, art).unwrap();
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        assert!(warnings.iter().any(|w| w.contains("SVG has no pixel effects")), "{warnings:?}");
        assert!(!svg.contains("<image") && !warnings.iter().any(|w| w.contains("contour gradient")), "{warnings:?}");
    }
}

#[test]
fn svg_transparent_contour_strokes_skip_outline_failures() {
    for opacity in [1.0, 0.0] {
        let mut d = Document::new(100.0, 100.0);
        let stops = [Color::BLACK, Color::WHITE]
            .into_iter()
            .enumerate()
            .map(|(i, color)| GradientStop { opacity, ..GradientStop::new(i as f32, color) })
            .collect();
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
        let points: Vec<_> = (0..3200)
            .map(|i| {
                let x = if i % 2 == 0 { 15.0 } else { 85.0 };
                craft_geom::Point::new(x, 20.0 + f64::from(i * 73 % 601) / 10.0)
            })
            .collect();
        let shape = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
        let mut art = Node::path(d.alloc_id(), shape, Appearance::basic(Paint::None, paint, 4.0));
        art.appearance.stroke_mut().unwrap().profile = Some(vectorcraft_doc::WidthProfile::lens());
        d.insert(d.default_layer(), 0, art).unwrap();
        let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
        assert!(!svg.contains("<image"));
        assert_eq!(warnings.iter().any(|w| w.contains("contour stroke outline")), opacity > 0.0, "{warnings:?}");
    }
}

#[test]
fn svg_empty_contour_exports_without_a_fallback() {
    let mut d = Document::new(100.0, 100.0);
    let mut shape = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    shape.subpaths.extend(shape.subpaths.clone());
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut art = Node::path(d.alloc_id(), shape, Appearance::basic(paint, Paint::None, 0.0));
    let NodeKind::Path { rule, .. } = &mut art.kind else { panic!("expected a path") };
    *rule = craft_geom::FillRule::EvenOdd;
    d.insert(d.default_layer(), 0, art).unwrap();
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(!svg.contains("<image") && !warnings.iter().any(|w| w.contains("contour gradient")), "{warnings:?}");
}

#[test]
fn svg_warns_when_a_contour_has_no_stops() {
    let mut d = Document::new(100.0, 100.0);
    let gradient = Gradient::new(GradientKind::Contour, Vec::new());
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let shape = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    let art = Node::path(d.alloc_id(), shape, Appearance::basic(paint, Paint::None, 0.0));
    d.insert(d.default_layer(), 0, art).unwrap();
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(!svg.contains("<image") && !svg.contains("<path"));
    assert!(warnings.iter().any(|w| w.contains("contour gradient") && w.contains("left out")), "{warnings:?}");
}
