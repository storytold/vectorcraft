//! Effects on every object kind: raster effects on type, images and symbol instances through an
//! offscreen layer of their art, geometry effects through their outlines, and one fill or
//! stroke's own raster effects.

use std::sync::Arc;

use craft_geom::{Point, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
use vectorcraft_doc::text::{CharStyle, TextObject};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, FillLayer, ImageBlob, ImageObject, Node, NodeKind, StrokeLayer, Symbol};

use crate::*;

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A 100×100 document with `n` (its id allocated) on the first layer.
fn doc_with(mut d: Document, mut n: Node) -> Document {
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn render_threads(d: &Document, threads: u16) -> Rendered {
    let mut r = Renderer::new();
    r.threads = threads;
    r.render(d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

fn render(d: &Document) -> Rendered {
    render_threads(d, 0)
}

fn lum(p: [u8; 4]) -> u32 {
    p[0] as u32 + p[1] as u32 + p[2] as u32
}

const WHITE: u32 = 765;

#[test]
fn revolve_caps_cover_the_opening_and_match_export_and_visible_only_expansion() {
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M70 30 L70 70").unwrap());
    let mut n = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::rgb(0.9, 0.2, 0.1)), Paint::None, 0.0));
    for (angle, opacity) in [(360.0, 1.0), (90.0, 1.0), (360.0, 0.5)] {
        n.opacity = opacity;
        n.appearance.effects = vec![fx(
            "threeD.revolve",
            json!({"offset":20,"rotationX":-35,"lightAzimuth":0,
            "angle":angle,"segments":32,"cap":false,"expandVisibleOnly":true}),
        )];
        let open = render(&doc_with(Document::new(100.0, 100.0), n.clone()));
        n.appearance.effects[0].params["cap"] = json!(true);
        let d = doc_with(Document::new(100.0, 100.0), n.clone());
        let live = render(&d);
        assert_ne!(live.pixels, open.pixels, "caps change the opening: {angle}, {opacity}");
        if angle == 360.0 && opacity == 1.0 {
            let pixel = (34 * 100 + 50) * 4;
            assert!(live.pixels[pixel] as u16 > open.pixels[pixel] as u16 + 30, "the lit cap covers the visible interior");
        }
        assert_eq!(live.pixels, render(&vectorcraft_effects::bake_document(&d).unwrap()).pixels);
        let mut expanded = d.clone();
        let id = expanded.layers[0].children().unwrap()[0].id;
        let source = expanded.node(id).unwrap().clone();
        let mut stroke = |_: &mut Document, _: &craft_geom::PathData, _: craft_geom::FillRule, _: &vectorcraft_doc::StrokeLayer| None;
        let art = vectorcraft_effects::expand_leaf(&mut expanded, &source, &mut stroke).unwrap();
        *expanded.node_mut(id).unwrap() = art;
        let flat = render(&expanded);
        let difference: u64 = live.pixels.iter().zip(&flat.pixels).map(|(a, b)| a.abs_diff(*b) as u64).sum();
        assert!(difference as f64 / (live.pixels.len() as f64) < 1.0, "visible-only expansion preserves cap appearance");
        if opacity < 1.0 {
            assert_eq!(live.pixels, flat.pixels);
        }
    }
}

#[test]
fn revolve_canvas_matches_baked_art_and_shades_its_surface() {
    let mut bp = craft_geom::BezPath::new();
    bp.move_to((50.0, 15.0));
    bp.line_to((75.0, 30.0));
    bp.line_to((75.0, 75.0));
    bp.line_to((50.0, 90.0));
    let mut n =
        Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&bp), Appearance::basic(Paint::solid(Color::rgb(0.9, 0.2, 0.1)), Paint::None, 0.0));
    n.appearance.effects.push(fx("threeD.revolve", json!({"rotationX":0,"rotationY":0})));
    let d = doc_with(Document::new(100.0, 100.0), n);
    let live = render(&d);
    let baked = vectorcraft_effects::bake_document(&d).unwrap();
    let exported = render(&baked);
    assert_eq!(live.pixels, exported.pixels, "canvas and baked/exported faces agree");
    let reds: Vec<_> =
        live.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] as u16 > p[1] as u16 * 2 && p[0] as u16 > p[2] as u16 * 2).map(|p| p[0]).collect();
    assert!(reds.len() > 1500, "a filled surface, rather than the open source path");
    assert!(reds.iter().max().unwrap() - reds.iter().min().unwrap() > 80, "lighting varies across the surface");
    assert_eq!(live.pixels, render_threads(&d, 4).pixels);
}

/// Extrude & Bevel, Inflate (also twisted, tapered and hollow) and Rotate draw on the canvas exactly
/// as they export, filling more than the flat square with faces of differing shades (Rotate: one
/// shade, narrower).
#[test]
fn solid_effects_canvas_matches_baked_art_and_shades_their_faces() {
    for (effect, params) in [
        ("threeD.extrude", json!({"depth": 30, "bevel": "rounded"})),
        ("threeD.inflate", json!({"depth": 10})),
        ("threeD.inflate", json!({"depth": 10, "twist": 90, "taper": 60, "cap": false, "rotationX": -20, "rotationY": 35})),
        ("threeD.rotate", json!({"rotationX": 0, "rotationY": 55, "rotationZ": 0})),
    ] {
        let mut n = Node::path(
            NodeId(0),
            shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.9, 0.2, 0.1)), Paint::None, 0.0),
        );
        n.appearance.effects.push(fx(effect, params));
        let d = doc_with(Document::new(100.0, 100.0), n);
        let live = render(&d);
        let exported = render(&vectorcraft_effects::bake_document(&d).unwrap());
        assert_eq!(live.pixels, exported.pixels, "{effect}: canvas and baked/exported faces agree");
        assert_eq!(live.pixels, render_threads(&d, 4).pixels, "{effect}");
        let reds: Vec<_> =
            live.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] as u16 > p[1] as u16 * 2 && p[0] as u16 > p[2] as u16 * 2).map(|p| p[0]).collect();
        let shades = reds.iter().max().unwrap() - reds.iter().min().unwrap();
        if effect == "threeD.rotate" {
            assert!(reds.len() < 40 * 40 && reds.len() > 600, "{effect}: the square foreshortened, {} px", reds.len());
        } else {
            assert!(reds.len() > 40 * 40, "{effect}: a solid larger than its front, {} px", reds.len());
            assert!(shades > 60, "{effect}: lighting varies across the faces ({shades})");
        }
    }
}

/// #4506: a 3D effect on a group draws its members' solids on the canvas as the export does, and
/// the group's drawn bounds (what a change redraws) hold all of them.
#[test]
fn solid_effects_on_a_group_draw_as_exported_within_their_drawn_bounds() {
    for (effect, params) in [
        ("threeD.extrude", json!({"depth": 30, "rotationX": -30, "rotationY": 40})),
        ("threeD.inflate", json!({"depth": 10})),
        ("threeD.rotate", json!({"rotationX": 0, "rotationY": 55, "rotationZ": 0})),
    ] {
        let square = |id: u64, x: f64, c: Color| {
            Arc::new(Node::path(
                NodeId(id),
                shapes::rectangle(craft_geom::Rect::new(x, 35.0, x + 25.0, 60.0)),
                Appearance::basic(Paint::solid(c), Paint::None, 0.0),
            ))
        };
        let mut g = Node::group(NodeId(0), vec![square(10, 15.0, Color::rgb(0.9, 0.2, 0.1)), square(11, 60.0, Color::rgb(0.1, 0.3, 0.9))]);
        g.appearance.effects.push(fx(effect, params));
        let d = doc_with(Document::new(100.0, 100.0), g);
        let live = render(&d);
        let exported = render(&vectorcraft_effects::bake_document(&d).unwrap());
        assert_eq!(live.pixels, exported.pixels, "{effect}: canvas and baked/exported faces agree");
        let g = &d.layers[0].children().unwrap()[0];
        let art = vectorcraft_effects::solid_art(g).unwrap().visual_bounds().unwrap();
        let drawn = drawn_bounds(&d, g).unwrap();
        assert_eq!(drawn.union(art), drawn, "{effect}: the drawn bounds hold the art");
        let blues = live.pixels.as_chunks::<4>().0.iter().filter(|p| p[2] as u16 > p[0] as u16 * 2).count();
        let reds = live.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] as u16 > p[2] as u16 * 2).count();
        assert!(blues > 100 && reds > 100, "{effect}: both members drawn ({reds} red, {blues} blue px)");
    }
}

/// A 3D effect on a compound shape, or on a group holding one, builds from the area the shape's
/// members make, in the shape's own fill: a Subtract member cuts a hole and builds no solid.
#[test]
fn solid_effects_on_a_compound_shape_build_its_area_in_its_own_paint() {
    let (green, red, blue) = (Color::rgb(0.1, 0.8, 0.2), Color::rgb(0.9, 0.1, 0.1), Color::rgb(0.1, 0.1, 0.9));
    let square = |id: u64, from: f64, to: f64, c: Color| {
        Node::path(NodeId(id), shapes::rectangle(craft_geom::Rect::new(from, from, to, to)), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
    };
    for (effect, params) in [
        ("threeD.extrude", json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0})),
        ("threeD.rotate", json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0})),
    ] {
        for grouped in [false, true] {
            let mut cutter = square(11, 35.0, 65.0, blue);
            cutter.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
            let mut n = Node::group(NodeId(12), vec![Arc::new(square(10, 20.0, 80.0, red)), Arc::new(cutter)]);
            n.extras_mut().compound_shape = true;
            n.appearance = Appearance::basic(Paint::solid(green), Paint::None, 0.0).into();
            if grouped {
                n = Node::group(NodeId(13), vec![Arc::new(n)]);
            }
            n.appearance.effects.push(fx(effect, params.clone()));
            let d = doc_with(Document::new(100.0, 100.0), n);
            let live = render(&d);
            let at = |x: usize, y: usize| live.pixels.as_chunks::<4>().0[y * 100 + x];
            let ring = at(27, 50);
            assert!(ring[1] > ring[0].max(ring[2]), "{effect}, grouped {grouped}: the ring takes the shape's fill, not {ring:?}");
            assert_eq!(at(50, 50), at(5, 5), "{effect}, grouped {grouped}: the page shows through the hole");
            assert_eq!(live.pixels, render(&vectorcraft_effects::bake_document(&d).unwrap()).pixels, "{effect}, grouped {grouped}: as exported");
        }
    }
}

#[test]
fn smooth_revolve_reduces_banding_without_changing_radial_resolution() {
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M70 20 L70 80").unwrap());
    let mut n = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::rgb(0.2, 0.55, 0.9)), Paint::None, 0.0));
    n.appearance
        .effects
        .push(fx("threeD.revolve", json!({"offset":30,"segments":16,"lightAzimuth":0,"lightElevation":0,"ambient":10,"lightIntensity":80})));
    let d = doc_with(Document::new(100.0, 100.0), n);
    let smooth = render(&d);
    let levels = |r: &Rendered| (14..66).map(|x| r.pixels[(50 * 100 + x) * 4 + 2]).collect::<std::collections::BTreeSet<_>>().len();
    // More colour levels than radial facets proves interpolation inside the faces.
    assert!(levels(&smooth) > 16, "default rendering interpolates lighting: {} blue levels", levels(&smooth));
    let jump = |r: &Rendered| (15..66).map(|x| r.pixels[(50 * 100 + x) * 4 + 2].abs_diff(r.pixels[(50 * 100 + x - 1) * 4 + 2])).max().unwrap();
    assert!(jump(&smooth) < 20, "default lighting has no abrupt changes between face colours");
    assert_eq!(smooth.pixels, render(&vectorcraft_effects::bake_document(&d).unwrap()).pixels);
    assert_eq!(smooth.pixels, render_threads(&d, 4).pixels);
}

#[test]
fn revolve_rim_has_no_spikes_at_high_zoom_and_keeps_seams_covered() {
    use vectorcraft_doc::AppearanceItem;
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M70 30 L70 70").unwrap());
    let mut n = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::rgb(0.2, 0.55, 0.9)), Paint::None, 0.0));
    n.appearance.effects.push(fx("threeD.revolve", json!({"offset":20,"rotationX":-18,"segments":24,"cap":true})));
    let d = doc_with(Document::new(100.0, 100.0), n);
    let baked = vectorcraft_effects::bake_document(&d).unwrap();
    let mut fills = baked.clone();
    fn remove_edges(n: &mut Node) {
        n.appearance.items.retain(|i| matches!(i, AppearanceItem::Fill(_)));
        for child in n.children_mut().into_iter().flatten() {
            remove_edges(Arc::make_mut(child));
        }
    }
    for layer in &mut fills.layers {
        remove_edges(Arc::make_mut(layer));
    }
    let bounds = fills.layers[0].geometric_bounds().unwrap();
    let zoom = 24.0;
    let xf = Affine::translate((600.0 - 50.0 * zoom, 50.0 - bounds.y0 * zoom)) * Affine::scale(zoom);
    let draw =
        |doc: &Document| Renderer::new().render(doc, 1200, 400, xf, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    let reference = draw(&fills);
    let live = draw(&d);
    // The seam stroke may extend half its width, plus antialiasing, past the fill
    // silhouette. Miter spikes previously reached several times that distance.
    let reach = (0.375 * zoom) as u32 + 2;
    let top = |img: &Rendered| (0..1200).map(|x| (0..400).find(|y| lum(img.pixel(x, *y)) < 600).unwrap_or(400)).collect::<Vec<_>>();
    let fill_top = top(&reference);
    for (x, y) in top(&live).into_iter().enumerate().filter(|(_, y)| *y < 400) {
        let near = *fill_top[x.saturating_sub(reach as usize)..=(x + reach as usize).min(1199)].iter().min().unwrap();
        assert!(y + reach >= near, "rim spike at x {x}: ink starts at {y}, nearest fill at {near}");
    }
    assert!((200..1000).all(|x| lum(live.pixel(x, 200)) < 600), "seam coverage leaves no white gaps across the cap");
    assert_eq!(live.pixels, draw(&baked).pixels, "live and exported geometry agree at high zoom");
}

#[test]
fn continuous_revolve_caps_keep_one_colour_along_the_curved_rim_at_high_zoom() {
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M70 30 L70 70").unwrap());
    for rotation in [-18.0f64, 18.0] {
        for shade in [false, true] {
            let mut n = Node::path(NodeId(0), path.clone(), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.55, 0.9)), Paint::None, 0.0));
            n.appearance.effects.push(fx("threeD.revolve", json!({"offset":20,"rotationX":rotation,"segments":8,"cap":true,"shade":shade})));
            let d = doc_with(Document::new(100.0, 100.0), n);
            let center_y = 50.0 + if rotation < 0.0 { -20.0 } else { 20.0 } * rotation.to_radians().cos();
            let zoom = 24.0;
            let xf = Affine::translate((600.0 - 50.0 * zoom, 220.0 - center_y * zoom)) * Affine::scale(zoom);
            let draw = |doc: &Document| {
                Renderer::new().render(doc, 1200, 440, xf, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
            };
            let live = draw(&d);
            let color = live.pixel(600, 220);
            assert!(lum(color) < 600, "the visible cap is filled");
            // Sample 0.15 pt inside the projected ellipse. A triangle fan with
            // seam strokes lets body colours intrude here between mesh corners.
            for step in 1..80 {
                let theta = std::f64::consts::PI * step as f64 / 80.0;
                let p = xf * Point::new(50.0 + 19.85 * theta.cos(), center_y + 19.85 * rotation.to_radians().abs().sin() * theta.sin());
                let pixel = live.pixel(p.x.round() as u32, p.y.round() as u32);
                let diffs: Vec<u8> = pixel.iter().zip(color).map(|(a, b)| a.abs_diff(b)).collect();
                assert_eq!(diffs.len(), 4, "{pixel:?} vs {color:?}");
                assert!(
                    diffs.iter().all(|&g| g <= 1),
                    "cap rim is continuous: rotation {rotation}, shade {shade}, theta {theta}, {pixel:?} vs {color:?}"
                );
            }
            assert_eq!(live.pixels, draw(&vectorcraft_effects::bake_document(&d).unwrap()).pixels);
        }
    }
}

#[test]
fn revolve_visible_surface_expansion_preserves_the_view_and_transparent_art() {
    let mut bp = craft_geom::BezPath::new();
    bp.move_to((50.0, 15.0));
    bp.curve_to((80.0, 25.0), (80.0, 75.0), (50.0, 90.0));
    let mut n =
        Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&bp), Appearance::basic(Paint::solid(Color::rgb(0.2, 0.55, 0.9)), Paint::None, 0.0));
    for (angle, rotation, perspective, opacity, shade) in [
        (360.0, 0.0, 0.0, 1.0, false),
        (360.0, -35.0, 55.0, 1.0, false),
        (150.0, -28.0, 40.0, 1.0, false),
        (360.0, -35.0, 55.0, 0.5, false),
        (360.0, -35.0, 55.0, 1.0, true),
        (150.0, -28.0, 40.0, 1.0, true),
        (360.0, -35.0, 55.0, 0.5, true),
    ] {
        n.opacity = opacity;
        n.appearance.effects = vec![fx(
            "threeD.revolve",
            json!({"angle":angle,"rotationX":rotation,"rotationY":25,"perspective":perspective,"segments":32,"expandVisibleOnly":true,"shade":shade}),
        )];
        let d = doc_with(Document::new(100.0, 100.0), n.clone());
        let live = render(&d);
        let mut expanded = d.clone();
        let id = expanded.layers[0].children().unwrap()[0].id;
        let source = expanded.node(id).unwrap().clone();
        let mut stroke = |_: &mut Document, _: &craft_geom::PathData, _: craft_geom::FillRule, _: &vectorcraft_doc::StrokeLayer| None;
        let art = vectorcraft_effects::expand_leaf(&mut expanded, &source, &mut stroke).unwrap();
        *expanded.node_mut(id).unwrap() = art;
        let flat = render(&expanded);
        let difference: u64 = live.pixels.iter().zip(&flat.pixels).map(|(a, b)| a.abs_diff(*b) as u64).sum();
        let average = difference as f64 / live.pixels.len() as f64;
        assert!(average < 1.0, "appearance differs by {average} channel levels: angle {angle}, rotation {rotation}, opacity {opacity}");
        if opacity < 1.0 {
            assert_eq!(live.pixels, flat.pixels);
        }
        // Export baking keeps every face, even when the expansion checkbox is checked.
        assert_eq!(live.pixels, render(&vectorcraft_effects::bake_document(&d).unwrap()).pixels);
    }
}

/// A 30×30 red image placed at (20, 20).
fn image_doc(effects: Vec<Effect>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let img = image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 0, 0, 255]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("red".into(), ImageBlob::new("image/png", png));
    let mut n = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(ImageObject {
            key: "red".into(),
            width: 30,
            height: 30,
            xf: Affine::translate((20.0, 20.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    n.appearance.effects = effects;
    doc_with(d, n)
}

/// An instance at (50, 50) of a symbol whose art is a black 20×20 square centred on its origin.
fn symbol_doc(effects: Vec<Effect>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((50.0, 50.0)) });
    n.appearance.effects = effects;
    doc_with(d, n)
}

/// Black 40 pt "IIII" with its baseline at (5, 60).
fn text_doc(effects: Vec<Effect>) -> Document {
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 60.0), "IIII", style))));
    n.appearance.effects = effects;
    doc_with(Document::new(100.0, 100.0), n)
}

/// Columns (x) holding any dark pixel.
fn inked_columns(img: &Rendered) -> Vec<u32> {
    (0..100).filter(|x| (0..100).any(|y| lum(img.pixel(*x, y)) < 300)).collect()
}

/// "IIII" in `style` with its baseline at (5, 60), its text space scaled or turned there by `xf`.
fn styled_text_doc(style: CharStyle, xf: Affine) -> Document {
    let mut t = TextObject::point(Point::new(5.0, 60.0), "IIII", style);
    t.xf *= xf;
    doc_with(Document::new(100.0, 100.0), Node::new(NodeId(0), NodeKind::Text(Box::new(t))))
}

/// Pixels whose color differs by more than 8 levels in a channel between `a` and `b`.
fn differing(a: &Rendered, b: &Rendered) -> usize {
    a.pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8))
        .count()
}

/// Pixels that change by more than 8 levels in a channel when the first object of `d` gets Offset
/// Path at 0 pt, a geometry effect that returns its input: the object is then drawn through its
/// outlines.
fn changed_by_outlining(d: &Document) -> usize {
    let mut outlined = d.clone();
    let id = outlined.layers[0].children().unwrap()[0].id;
    outlined.node_mut(id).unwrap().appearance.effects.push(fx("path.offsetPath", json!({"offset": 0})));
    differing(&render(d), &render(&outlined))
}

#[test]
fn type_drawn_through_its_outlines_keeps_its_underline() {
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), underline: true, ..Default::default() };
    let d = styled_text_doc(style, Affine::IDENTITY);
    // "IIII" has no ink below its baseline: the bar is all that is drawn there.
    let plain = render(&d);
    let bar = (61..70).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| lum(plain.pixel(x, y)) < 300).count();
    assert!(bar > 50, "{bar} pixels of the bar");
    let changed = changed_by_outlining(&d);
    assert!(changed < 10, "{changed} pixels changed");
}

#[test]
fn type_drawn_through_its_outlines_keeps_its_stroke_weight_when_scaled() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let style = CharStyle { size: 20.0, fill: Paint::solid(Color::BLACK), stroke: red, stroke_width: 2.0, ..Default::default() };
    // The stroke is 2 pt wide in text space and 4 pt wide in the document.
    let changed = changed_by_outlining(&styled_text_doc(style, Affine::scale(2.0)));
    assert!(changed < 10, "{changed} pixels changed");
}

#[test]
fn type_drawn_through_its_outlines_keeps_its_gradients_in_place() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.angle = 90.0;
    let ramp = Paint::Gradient(Box::new(g));
    // On the characters, the gradient fits the layout box in text space and turns with the type.
    let characters = |xf| styled_text_doc(CharStyle { size: 40.0, fill: ramp.clone(), ..Default::default() }, xf);
    // On a fill of the type's own, it fits the bounding box of the layout box in the document.
    let mut own = styled_text_doc(CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() }, Affine::IDENTITY);
    let id = own.layers[0].children().unwrap()[0].id;
    own.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Fill(FillLayer::new(ramp.clone())));
    let changed: Vec<usize> = [characters(Affine::IDENTITY), characters(Affine::rotate(0.3)), own].iter().map(changed_by_outlining).collect();
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

/// "IIII" at 40 pt with its baseline at (5, 60), its characters filled with a red-to-blue gradient
/// that runs left to right (0°) or bottom to top (90°).
fn gradient_text_doc(angle: f64) -> Document {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.angle = angle;
    styled_text_doc(CharStyle { size: 40.0, fill: Paint::Gradient(Box::new(g)), ..Default::default() }, Affine::IDENTITY)
}

/// The Transform effects the gradient tests apply, each with the transform that does the same to
/// type `t`: 30 pt right, 20 pt down, and 50 % about the middle of its outlines.
fn transforms_of(t: &Node) -> [(Value, Affine); 3] {
    let middle = vectorcraft_effects::outline_text(t).unwrap().geometric_bounds().unwrap().center().to_vec2();
    [
        (json!({"moveH": 30}), Affine::translate((30.0, 0.0))),
        (json!({"moveV": 20}), Affine::translate((0.0, 20.0))),
        (json!({"scaleH": 50, "scaleV": 50}), Affine::translate(middle) * Affine::scale(0.5) * Affine::translate(-middle)),
    ]
}

/// A 100×100 document holding `content` in an envelope that leaves it as it is (an arc with no
/// bend), with Distort Appearance on or off.
fn envelope_doc(content: Node, distort_appearance: bool) -> Document {
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let options = vectorcraft_doc::live::EnvelopeOptions { distort_appearance, ..Default::default() };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(content)],
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options,
        frame: Box::new(Affine::IDENTITY),
    };
    doc_with(Document::new(100.0, 100.0), Node::new(NodeId(0), envelope))
}

/// A Transform effect with its default settings, on a Squeeze envelope or on the group that holds it,
/// leaves the envelope's bent 16 pt stroke as it draws without the effect.
#[test]
fn a_default_transform_effect_on_an_envelope_or_its_group_keeps_the_stroke_bent() {
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.8, 0.0)), Paint::solid(Color::BLACK), 16.0);
    let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), look);
    let mut d = envelope_doc(square, true);
    let id = d.layers[0].children().unwrap()[0].id;
    let NodeKind::Envelope { kind, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("an envelope") };
    **kind = vectorcraft_doc::EnvelopeKind::Warp { style: "squeeze".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = d.node(id).unwrap().clone();
    let plain = render(&d);
    let mut effected = envelope.clone();
    effected.appearance.effects.push(fx("distort.transform", json!({})));
    let mut group = Node::group(NodeId(0), vec![Arc::new(envelope)]);
    group.appearance.effects.push(fx("distort.transform", json!({})));
    let changed = [effected, group].map(|n| differing(&render(&doc_with(Document::new(100.0, 100.0), n)), &plain));
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

#[test]
fn a_transform_effect_moves_and_scales_the_gradients_of_type_with_its_outlines() {
    let mut changed = vec![];
    for angle in [0.0, 90.0] {
        let d = gradient_text_doc(angle);
        let id = d.layers[0].children().unwrap()[0].id;
        // The type's own transform does the same as the Transform effect in the document it is
        // compared with.
        for (params, xf) in transforms_of(d.node(id).unwrap()) {
            let (mut effect, mut own) = (d.clone(), d.clone());
            effect.node_mut(id).unwrap().appearance.effects.push(fx("distort.transform", params));
            own.node_mut(id).unwrap().transform(xf, false);
            changed.push(differing(&render(&effect), &render(&own)));
        }
    }
    assert_eq!(changed.len(), 6, "two angles, three transforms each");
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

#[test]
fn a_transform_effect_that_scales_type_out_of_proportion_scales_its_radial_and_diagonal_gradients() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut changed = vec![];
    // A radial gradient turns into an ellipse, and a linear one at 45° turns its isolines.
    for (kind, angle) in [(GradientKind::Radial, 0.0), (GradientKind::Linear, 45.0)] {
        let mut g = GradientPaint::new(Gradient::new(kind, stops.clone()));
        g.angle = angle;
        let d = styled_text_doc(CharStyle { size: 40.0, fill: Paint::Gradient(Box::new(g)), ..Default::default() }, Affine::IDENTITY);
        let id = d.layers[0].children().unwrap()[0].id;
        let middle = vectorcraft_effects::outline_text(d.node(id).unwrap()).unwrap().geometric_bounds().unwrap().center().to_vec2();
        // 50 % across and 150 % up and down, about the middle of the outlines.
        let xf = Affine::translate(middle) * Affine::scale_non_uniform(0.5, 1.5) * Affine::translate(-middle);
        let (mut effect, mut own) = (d.clone(), d.clone());
        effect.node_mut(id).unwrap().appearance.effects.push(fx("distort.transform", json!({"scaleH": 50, "scaleV": 150})));
        own.node_mut(id).unwrap().transform(xf, false);
        changed.push(differing(&render(&effect), &render(&own)));
    }
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

#[test]
fn a_transform_effect_on_a_group_symbol_or_envelope_moves_and_scales_the_gradients_of_its_type() {
    // The gradient runs left to right, so a move to the right goes along it and a move down
    // across it.
    let d = gradient_text_doc(0.0);
    let id = d.layers[0].children().unwrap()[0].id;
    let mut t = d.node(id).unwrap().clone();
    t.id = NodeId(500);
    // The type in a group, as the art of a symbol, and in an envelope that leaves it as it is.
    let mut symbols = Document::new(100.0, 100.0);
    symbols.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(t.clone()) });
    let holders = [
        doc_with(Document::new(100.0, 100.0), Node::group(NodeId(0), vec![Arc::new(t.clone())])),
        doc_with(symbols, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY })),
        envelope_doc(t.clone(), false),
    ];
    let mut changed = vec![];
    // The Transform effect is on the group, the symbol instance or the envelope. The type's own
    // transform does the same in the document it is compared with.
    for (params, xf) in transforms_of(&t) {
        let mut own = d.clone();
        own.node_mut(id).unwrap().transform(xf, false);
        let reference = render(&own);
        for h in &holders {
            let mut effect = h.clone();
            let holder = effect.layers[0].children().unwrap()[0].id;
            effect.node_mut(holder).unwrap().appearance.effects.push(fx("distort.transform", params.clone()));
            changed.push(differing(&render(&effect), &reference));
        }
    }
    assert_eq!(changed.len(), 9, "three transforms on three holders");
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

#[test]
fn type_in_an_envelope_moves_and_scales_its_gradients_with_its_own_transform_effect() {
    let d = gradient_text_doc(0.0);
    let id = d.layers[0].children().unwrap()[0].id;
    let mut changed = vec![];
    for (params, xf) in transforms_of(d.node(id).unwrap()) {
        let mut own = d.clone();
        own.node_mut(id).unwrap().transform(xf, false);
        let reference = render(&own);
        let mut t = d.node(id).unwrap().clone();
        t.id = NodeId(500);
        t.appearance.effects.push(fx("distort.transform", params));
        // The envelope leaves the type as it is, with Distort Appearance off and on.
        for distort in [false, true] {
            changed.push(differing(&render(&envelope_doc(t.clone(), distort)), &reference));
        }
    }
    assert_eq!(changed.len(), 6, "three transforms, Distort Appearance off and on");
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

/// A black square at 20 to 40 points in both directions, as the only thing a blend, an envelope, a
/// repeat and an Intertwine group draw, for the content of another envelope.
fn live_squares() -> [(&'static str, Node); 4] {
    let square = |id| {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), black))
    };
    let blend = NodeKind::Blend { children: vec![square(501), square(502)], spec: Default::default() };
    let envelope = envelope_doc((*square(501)).clone(), false).layers[0].children().unwrap()[0].kind.clone();
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![square(501)], 5.0, 5.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid repeat") };
    (*rows, *cols) = (1, 1);
    let woven = NodeKind::Intertwine { children: vec![square(501), square(502)] };
    [("blend", blend), ("envelope", envelope), ("repeat", NodeKind::Repeat(grid)), ("intertwine", woven)]
        .map(|(name, kind)| (name, Node::new(NodeId(500), kind)))
}

/// A Transform effect that doubles a blend, envelope, repeat or Intertwine group scales the shadows of
/// the objects in it too: a square drawn from x 10 to 50 has its shadow from x 60 to 100, which also
/// draws in a view that holds only the shadow.
#[test]
fn a_scaled_live_object_draws_its_members_shadow_in_a_view_of_it_alone() {
    let shadow = fx("stylize.dropShadow", json!({"x": 25, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}));
    for (name, mut live) in live_squares() {
        for c in live.children_mut().into_iter().flatten() {
            Arc::make_mut(c).appearance.effects.push(shadow.clone());
        }
        live.appearance.effects.push(fx("distort.transform", json!({"scaleH": 200, "scaleV": 200})));
        let d = doc_with(Document::new(100.0, 100.0), live);
        let img = render(&d);
        assert!(lum(img.pixel(15, 30)) < 100, "{name}: the scaled square is drawn");
        assert!(lum(img.pixel(90, 30)) < 100, "{name}: its scaled shadow is drawn");
        // The view holds 85 to 95 points across and 25 to 35 down.
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let part = Renderer::new().render(&d, 10, 10, Affine::translate((-85.0, -25.0)), &opts);
        assert!(lum(part.pixel(5, 5)) < 100, "{name}: the shadow is drawn in a view of it alone");
    }
}

/// The effects of a blend, envelope, repeat or Intertwine group in an envelope draw, with Distort
/// Appearance off and on: a drop shadow 40 points to the right shows, also in a view that holds only
/// the shadow, where a group's shadow shows as well.
#[test]
fn an_envelope_draws_the_shadow_of_a_live_object_in_it() {
    let shadow = fx("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}));
    let mut contents = live_squares().to_vec();
    let member = contents[0].1.children().unwrap()[0].clone();
    contents.push(("group", Node::group(NodeId(500), vec![member])));
    for (name, mut content) in contents {
        content.appearance.effects.push(shadow.clone());
        for distort in [false, true] {
            let d = envelope_doc(content.clone(), distort);
            let img = render(&d);
            assert!(lum(img.pixel(30, 30)) < 100, "{name}, distort {distort}: the square is drawn");
            assert!(lum(img.pixel(70, 30)) < 100, "{name}, distort {distort}: its shadow is drawn");
            assert_eq!(lum(img.pixel(50, 30)), WHITE, "{name}, distort {distort}: nothing is drawn between them");
            // The view holds 65 to 75 points across and 25 to 35 down.
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let part = Renderer::new().render(&d, 10, 10, Affine::translate((-65.0, -25.0)), &opts);
            assert!(lum(part.pixel(5, 5)) < 100, "{name}, distort {distort}: the shadow is drawn in a view of it alone");
        }
    }
}

/// The shadow of a group's own fill in an envelope draws in a view that holds only the shadow, with
/// Distort Appearance off and on. The group has no effect other than the one on its fill.
#[test]
fn an_envelope_draws_the_shadow_of_the_own_fill_of_a_group_in_it() {
    let square = live_squares()[0].1.children().unwrap()[0].clone();
    let mut group = Node::group(NodeId(500), vec![square]);
    group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let shadow = fx("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}));
    group.appearance.items[0].effects_mut().push(shadow);
    for distort in [false, true] {
        let d = envelope_doc(group.clone(), distort);
        assert!(lum(render(&d).pixel(70, 30)) < 100, "distort {distort}: the shadow is drawn");
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let part = Renderer::new().render(&d, 10, 10, Affine::translate((-65.0, -25.0)), &opts);
        assert!(lum(part.pixel(5, 5)) < 100, "distort {distort}: the shadow is drawn in a view of it alone");
    }
}

/// An envelope makes a 4 point square 80 points wide and high, from 20 to 100 points. A zoom Radial
/// Blur on the square paints past the bent square, farther than it would past the 4 point one, and
/// draws in a view that holds only that part.
#[test]
fn an_envelope_draws_the_zoom_blur_of_the_art_it_enlarges() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut square = Node::path(NodeId(1), shapes::rectangle(Rect::new(58.0, 58.0, 62.0, 62.0)), black);
    square.appearance.effects.push(fx("blur.radial", json!({"method": "zoom", "amount": 100})));
    let points = vectorcraft_doc::live::grid_points(Rect::new(20.0, 20.0, 100.0, 100.0), 1, 1);
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square)],
        kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(Affine::IDENTITY),
    };
    let d = doc_with(Document::new(100.0, 100.0), Node::new(NodeId(0), envelope));
    assert!(lum(render(&d).pixel(10, 60)) < 700, "the blur paints 10 points past the bent square");
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let part = Renderer::new().render(&d, 4, 4, Affine::translate((-8.0, -58.0)), &opts);
    assert!(lum(part.pixel(2, 2)) < 700, "it is drawn in a view of it alone");
}

/// The shadow of an Intertwine group deeper in an envelope draws in a view that holds only the
/// shadow: in a group, in a repeat and in a symbol's art. With a second shadow 40 points down on the
/// object around the Intertwine group, the shadow's own shadow draws there too.
#[test]
fn an_envelope_draws_the_shadow_of_an_intertwine_group_deeper_in_it() {
    let shadow = |x: i32, y: i32| fx("stylize.dropShadow", json!({"x": x, "y": y, "blur": 0, "opacity": 100, "mode": "normal"}));
    let [_, _, (_, repeat), (_, mut woven)] = live_squares();
    woven.appearance.effects.push(shadow(40, 0));
    let mut in_repeat = repeat;
    *Arc::make_mut(&mut in_repeat.children_mut().unwrap()[0]) = woven.clone();
    let instance = NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY };
    let contents = [
        ("group", Node::group(NodeId(600), vec![Arc::new(woven.clone())])),
        ("repeat", in_repeat),
        ("symbol instance", Node::new(NodeId(600), instance)),
    ];
    for (name, content) in contents {
        // The view is 10 points wide and high, around `at`, with `own` on the outer object.
        for (own, at) in [(None, (70.0, 30.0)), (Some(shadow(0, 40)), (70.0, 70.0))] {
            let mut content = content.clone();
            content.appearance.effects.extend(own);
            let mut d = envelope_doc(content, false);
            d.symbols.push(Symbol { dynamic: false, name: "Woven".into(), art: Arc::new(woven.clone()) });
            assert!(lum(render(&d).pixel(at.0 as u32, at.1 as u32)) < 100, "{name}: the shadow at {at:?} is drawn");
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let part = Renderer::new().render(&d, 10, 10, Affine::translate((5.0 - at.0, 5.0 - at.1)), &opts);
            assert!(lum(part.pixel(5, 5)) < 100, "{name}: the shadow at {at:?} is drawn in a view of it alone");
        }
    }
}

/// Outline view draws a template layer in a symbol's art in Preview, in an envelope too: the shadow
/// of an Intertwine group in that layer draws in a view that holds only the shadow.
#[test]
fn an_outline_view_draws_the_shadow_of_an_intertwine_group_in_an_envelopes_template_layer() {
    let [_, _, _, (_, mut woven)] = live_squares();
    woven.appearance.effects.push(fx("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"})));
    let mut layer = Node::layer(NodeId(600), "Template", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { template, children, .. } = &mut layer.kind else { panic!("a layer") };
    (*template, *children) = (true, vec![Arc::new(woven)]);
    let mut d = envelope_doc(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY }), false);
    d.symbols.push(Symbol { dynamic: false, name: "Woven".into(), art: Arc::new(Node::group(NodeId(601), vec![Arc::new(layer)])) });
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(lum(whole.pixel(70, 30)) < 100, "the shadow is drawn");
    let part = Renderer::new().render(&d, 10, 10, Affine::translate((-65.0, -25.0)), &opts);
    assert!(lum(part.pixel(5, 5)) < 100, "the shadow is drawn in a view of it alone");
}

/// `member` after a clipping path that covers x 0 to 50 and y 0 to 100.
fn after_clipping_path(member: Node) -> Vec<Arc<Node>> {
    let clip = Node::path(NodeId(700), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    vec![Arc::new(clip), Arc::new(member)]
}

/// A clip group whose clipping path covers x 0 to 50 and whose black rectangle covers x 500 to 600.
fn far_clip_group() -> Node {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let far = Node::path(NodeId(701), shapes::rectangle(Rect::new(500.0, 0.0, 600.0, 100.0)), black);
    Node::new(NodeId(702), NodeKind::Group { children: after_clipping_path(far), clip: true })
}

/// The members of [`far_clip_group`] in a clipping layer whose Preview is off.
fn far_outlined_layer() -> Node {
    let mut layer = Node::layer(NodeId(703), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { children, clip, preview, .. } = &mut layer.kind else { panic!("a layer") };
    *children = far_clip_group().children().unwrap().to_vec();
    (*clip, *preview) = (true, false);
    layer
}

/// `content`, art of [`far_clip_group`], in each kind of live object, with an x where the object
/// draws a left edge of the rectangle past the clip.
fn live_with_far_art(content: &Node) -> [(&'static str, Node, f64); 5] {
    let envelope = |distort| envelope_doc(content.clone(), distort).layers[0].children().unwrap()[0].kind.clone();
    // The copies are 55 points apart, so the rectangle in the third one starts at x 610.
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(content.clone())], 5.0, 5.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid repeat") };
    (*rows, *cols) = (1, 3);
    [
        ("envelope", envelope(false), 500.0),
        ("envelope with Distort Appearance", envelope(true), 500.0),
        ("blend", NodeKind::Blend { children: vec![Arc::new(content.clone())], spec: Default::default() }, 500.0),
        ("repeat", NodeKind::Repeat(grid), 610.0),
        ("intertwine", NodeKind::Intertwine { children: vec![Arc::new(content.clone())] }, 500.0),
    ]
    .map(|(name, kind, x)| (name, Node::new(NodeId(500), kind), x))
}

/// Whether `d` draws an upright edge at `x`, around y 50: in a frame of the whole document, and in a
/// view 20 points wide and high around that point alone.
fn draws_edge_at(d: &Document, x: f64, outline: bool) -> (bool, bool) {
    let opts = RenderOptions { background: None, outline, dim_templates: true, ..Default::default() };
    let whole = Renderer::new().render(d, 800, 100, Affine::IDENTITY, &opts);
    let part = Renderer::new().render(d, 20, 20, Affine::translate((10.0 - x, -40.0)), &opts);
    let edge = x as u32;
    ((edge - 2..=edge + 1).any(|x| whole.pixel(x, 50)[3] > 0), (8..=11).any(|x| part.pixel(x, 10)[3] > 0))
}

/// Outline view draws the members of a clip group in a live object whole, past the clip that the
/// object's own box stops at, so a view that holds only a member past the clip draws it.
#[test]
fn a_narrow_outline_view_draws_a_live_objects_clipped_member_past_the_clip() {
    for (name, live, x) in live_with_far_art(&far_clip_group()) {
        let d = doc_with(Document::new(800.0, 100.0), live);
        assert_eq!(draws_edge_at(&d, x, true), (true, true), "{name}: the whole frame and the view at x {x} draw the rectangle's edge");
        assert_eq!(draws_edge_at(&d, x, false), (false, false), "{name}: Preview clips it");
    }
}

/// The same in Preview for a clipping layer whose own Preview is off, in a live object with and
/// without a Transform effect that moves the object 20 points right.
#[test]
fn a_narrow_view_draws_a_live_objects_outlined_layer_past_its_clip() {
    for (name, live, x) in live_with_far_art(&far_outlined_layer()) {
        let d = doc_with(Document::new(800.0, 100.0), live.clone());
        assert_eq!(draws_edge_at(&d, x, false), (true, true), "{name}: the rectangle's edge at x {x}");
        let mut moved = live;
        moved.appearance.effects.push(fx("distort.transform", json!({"moveH": 20})));
        let d = doc_with(Document::new(800.0, 100.0), moved);
        assert_eq!(draws_edge_at(&d, x + 20.0, false), (true, true), "{name}: the moved rectangle's edge at x {}", x + 20.0);
    }
}

/// The same for a symbol instance whose art has no effects and holds the clipping layer.
#[test]
fn a_narrow_view_draws_a_symbols_outlined_layer_past_its_clip() {
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Outlined".into(), xf: Affine::IDENTITY });
    let mut d = doc_with(Document::new(800.0, 100.0), instance);
    let art = Node::group(NodeId(704), vec![Arc::new(far_outlined_layer())]);
    d.symbols.push(Symbol { dynamic: false, name: "Outlined".into(), art: Arc::new(art) });
    assert_eq!(draws_edge_at(&d, 500.0, false), (true, true), "the rectangle's edge at x 500");
}

/// The same with a Rasterize effect on the object that holds the clipping layer, a group, a layer or a
/// live object, alone and after a Transform effect: its image on screen holds the art past the clip. A
/// frame without the Layer Options, as an export draws, clips it.
#[test]
fn a_rasterize_effect_holds_an_outlined_layers_art_past_its_clip() {
    let content = Arc::new(far_outlined_layer());
    let mut layer = Node::layer(NodeId(500), "Holder", vectorcraft_doc::LayerColor::Preset(1));
    let NodeKind::Layer { children, .. } = &mut layer.kind else { panic!("a layer") };
    children.push(content.clone());
    let containers = [("group", Node::group(NodeId(500), vec![content.clone()]), 500.0), ("layer", layer, 500.0)];
    for (name, holder, x) in containers.into_iter().chain(live_with_far_art(&content)) {
        for moved in [0.0, 20.0] {
            let (mut holder, x) = (holder.clone(), x + moved);
            if moved > 0.0 {
                holder.appearance.effects.push(fx("distort.transform", json!({"moveH": moved})));
            }
            holder.appearance.effects.push(fx("rasterize", json!({})));
            let d = doc_with(Document::new(800.0, 100.0), holder);
            assert_eq!(draws_edge_at(&d, x, false), (true, true), "{name}, moved {moved}: the rectangle's edge at x {x}");
            let opts = RenderOptions { background: None, skip_templates: true, ..Default::default() };
            let exported = Renderer::new().render(&d, 800, 100, Affine::IDENTITY, &opts);
            assert!((400..800).all(|x| exported.pixel(x, 50)[3] == 0), "{name}, moved {moved}: an export clips the rectangle");
        }
    }
}

/// The white image of a Rasterize effect ends at what the frame draws: with View › Hide Guides, View ›
/// Hide Template or an export, the guide or the template layer in the object does not make it wider,
/// whether the object is a group or an instance of a symbol that holds the group. An object that holds
/// nothing else draws no image. The same renderer draws every view of a document.
#[test]
fn a_rasterize_image_leaves_out_the_guides_and_template_layers_its_view_hides() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = |id, x: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 100.0)), black.clone());
    let mut guide = square(730, 500.0);
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("a path") };
    *is_guide = true;
    let mut template = Node::layer(NodeId(731), "Template", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { template: is_template, children, .. } = &mut template.kind else { panic!("a layer") };
    (*is_template, *children) = (true, vec![Arc::new(square(732, 500.0))]);
    let plain = RenderOptions { background: None, ..Default::default() };
    let no_guides = RenderOptions { hide_guides: true, ..plain.clone() };
    let no_templates = RenderOptions { hide_templates: true, ..plain.clone() };
    let export = RenderOptions { skip_templates: true, ..plain.clone() };
    for (what, item, hidden, other) in [("guide", guide, &no_guides, &no_templates), ("template", template, &no_templates, &no_guides)] {
        let group = Node::group(NodeId(733), vec![Arc::new(square(734, 0.0)), Arc::new(item.clone())]);
        let instance = Node::new(NodeId(735), NodeKind::SymbolInstance { symbol: "Held".into(), xf: Affine::IDENTITY });
        let alone = Node::group(NodeId(736), vec![Arc::new(item)]);
        for (name, mut holder) in [("group", group.clone()), ("instance", instance), ("alone", alone)] {
            holder.appearance.effects.push(fx("rasterize", json!({"background": "white"})));
            let mut d = doc_with(Document::new(800.0, 100.0), holder);
            d.symbols.push(Symbol { dynamic: false, name: "Held".into(), art: Arc::new(group.clone()) });
            let mut renderer = Renderer::new();
            for (view, opts, wide) in [("shown", &plain, true), ("hidden", hidden, false), ("other hidden", other, true), ("export", &export, false)]
            {
                let drawn = renderer.render(&d, 800, 100, Affine::IDENTITY, opts);
                // Between the square and the item there is only the image, and in the item alone too.
                let x = if name == "alone" { 525 } else { 300 };
                assert_eq!(drawn.pixel(x, 50)[3] > 0, wide, "{what}, {name}, {view}: the image at x {x}");
                assert_eq!(drawn.pixel(25, 50)[3] > 0, name != "alone", "{what}, {name}, {view}: the square");
            }
            // The export measured the image last: the same view again uses that box, and the view that
            // hides the item alone measures its own.
            let measured = renderer.shown_measured;
            renderer.render(&d, 800, 100, Affine::translate((-3.0, 0.0)), &export);
            assert_eq!(renderer.shown_measured, measured, "{what}, {name}: the box is kept from frame to frame");
            renderer.render(&d, 800, 100, Affine::IDENTITY, hidden);
            assert_eq!(renderer.shown_measured, measured + 1, "{what}, {name}: another view measures its box");
        }
    }
}

/// An envelope with Distort Appearance bakes the effects in the art of the symbol instances in it:
/// Outline view draws the art of an instance in a clip group where its Transform effect moves it,
/// past the clip, in a view of it alone too. The instance is 300 points from the clip's left side
/// and its effect moves the art 200 more, so the effect's reach past the clip ends at x 250.
#[test]
fn a_narrow_outline_view_draws_moved_symbol_art_past_the_clip_of_an_envelopes_clip_group() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut art = Node::path(NodeId(710), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0)), black);
    art.appearance.effects.push(fx("distort.transform", json!({"moveH": 200})));
    let instance = Node::new(NodeId(711), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::translate((300.0, 0.0)) });
    let group = Node::new(NodeId(712), NodeKind::Group { children: after_clipping_path(instance), clip: true });
    let mut d = envelope_doc(group, true);
    d.symbols.push(Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(Node::group(NodeId(713), vec![Arc::new(art)])) });
    assert_eq!(draws_edge_at(&d, 500.0, true), (true, true), "the moved art's edge at x 500");
}

/// A clipped Repeater draws its copies in a clip group: Outline view draws a copy on the boundary
/// whole, past the boundary. The boundary ends at x 50, and the copy on its right side at x 77.5.
#[test]
fn a_narrow_outline_view_draws_a_clipped_repeaters_copy_past_the_boundary() {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = |id, side: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), black.clone()));
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![square(720, 30.0)], square(721, 50.0));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.clipped = true;
    let d = doc_with(Document::new(100.0, 100.0), Node::new(NodeId(0), NodeKind::Repeat(spec)));
    let drawn = |outline: bool| {
        let opts = RenderOptions { background: None, outline, ..Default::default() };
        let part = Renderer::new().render(&d, 20, 20, Affine::translate((-68.0, -15.0)), &opts);
        (7..=11).any(|x| part.pixel(x, 10)[3] > 0)
    };
    assert!(drawn(true), "Outline view draws the copy's right edge");
    assert!(!drawn(false), "Preview clips the copy to the boundary");
}

/// In Preview a live object that holds a clip group is measured by its clip box, and in Outline view
/// by the members past the clip, whichever is measured first.
#[test]
fn a_live_objects_box_takes_in_clipped_members_only_where_they_draw() {
    for (name, live, x) in live_with_far_art(&far_clip_group()) {
        let d = doc_with(Document::new(800.0, 100.0), live);
        let n = &d.layers[0].children().unwrap()[0];
        let symbols = d.symbol_boxes();
        for outline in [true, false, true] {
            let _mode = crate::placed_document::LayerMode { options: true, outline, images: false }.enter();
            let b = crate::fx::cull_bounds(&symbols, n).unwrap();
            assert_eq!(b.x1 > x, outline, "{name}: Outline view {outline}, {b:?}");
        }
    }
}

/// The outline box of a Grid Repeat grows only on the sides where its copies draw past their clip,
/// which Flip Column makes both the left and the right: the copies' rectangles then lie to the left
/// of the second copy as well.
#[test]
fn a_grid_repeats_outline_box_grows_on_the_sides_its_copies_draw_past() {
    let [_, _, _, (_, repeat, _), _] = live_with_far_art(&far_clip_group());
    for flipped in [false, true] {
        let mut n = repeat.clone();
        let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a repeat") };
        let vectorcraft_doc::RepeatKind::Grid { flip_cols, .. } = &mut spec.kind else { panic!("a grid repeat") };
        *flip_cols = flipped;
        let d = Document::new(800.0, 100.0);
        let symbols = d.symbol_boxes();
        let _mode = crate::placed_document::LayerMode { options: true, outline: true, images: false }.enter();
        let b = crate::fx::cull_bounds(&symbols, &n).unwrap();
        assert!(b.x1 >= 710.0 && b.y0 > -50.0 && b.y1 < 150.0, "flipped {flipped}: {b:?} reaches right, not up or down");
        assert_eq!(b.x0 < -400.0, flipped, "flipped {flipped}: {b:?} reaches left only with flipped copies");
    }
}

/// Outline view draws the copies of a Grid Repeat whose clip group has an empty clipping group, so
/// its box holds them although the Repeat has no visual bounds.
#[test]
fn a_grid_repeat_whose_clip_has_no_region_is_measured_in_outline_view() {
    let mut clipped = far_clip_group();
    clipped.children_mut().unwrap()[0] = Arc::new(Node::group(NodeId(705), vec![]));
    let [_, _, _, (_, repeat, _), _] = live_with_far_art(&clipped);
    let d = Document::new(800.0, 100.0);
    let symbols = d.symbol_boxes();
    assert!(repeat.visual_bounds_with(&symbols).is_none(), "the clip leaves no visual bounds");
    let _mode = crate::placed_document::LayerMode { options: true, outline: true, images: false }.enter();
    let b = crate::fx::cull_bounds(&symbols, &repeat);
    assert!(b.is_some_and(|b| b.x0 <= 500.0 && b.x1 >= 600.0), "{b:?} holds the first copy's rectangle");
}

/// A flipped copy of a Grid Repeat lays out the Repeat in it again. Here a Radial Repeat turns its
/// second copy 90 degrees, so its far rectangle lies below the first tile and above the flipped
/// second one, and the outline box holds both.
#[test]
fn a_grid_repeats_outline_box_holds_the_repeats_its_flipped_copies_lay_out_again() {
    let kind = vectorcraft_doc::RepeatKind::Radial {
        instances: 2,
        radius: 100.0,
        center: Point::new(25.0, 150.0),
        reverse_overlap: false,
        start_angle: 0.0,
        end_angle: 90.0,
    };
    let radial = vectorcraft_doc::RepeatSpec { kind, source: vec![Arc::new(far_clip_group())] };
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(Node::new(NodeId(706), NodeKind::Repeat(radial)))], 5.0, 5.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, flip_cols, .. } = &mut grid.kind else { panic!("a grid repeat") };
    (*rows, *cols, *flip_cols) = (1, 2, true);
    let n = Node::new(NodeId(500), NodeKind::Repeat(grid));
    let d = Document::new(800.0, 100.0);
    let symbols = d.symbol_boxes();
    let _mode = crate::placed_document::LayerMode { options: true, outline: true, images: false }.enter();
    let b = crate::fx::cull_bounds(&symbols, &n).unwrap();
    assert!(b.y1 > 500.0, "{b:?} reaches down to the first tile's turned copy");
    assert!(b.y0 < -200.0, "{b:?} reaches up to the flipped tile's turned copy");
}

/// The effects of an Intertwine group in the art of a symbol with 9-slice guides reach as far as the
/// guides stretch the group. The instance is twice as high as its symbol, whose middle cell then
/// stretches three times: the group is 60 points high around y 60, and a Transform effect that
/// scales it to 900% draws it down to y 330. At twice its height it would end at y 240.
#[test]
fn an_envelope_draws_an_intertwine_group_as_far_as_nine_slice_guides_stretch_it() {
    let [_, _, _, (_, mut woven)] = live_squares();
    woven.appearance.effects.push(fx("distort.transform", json!({"scaleV": 900})));
    let frame = Node::path(NodeId(600), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default());
    let xf = Affine::scale_non_uniform(1.0, 2.0);
    let mut d = envelope_doc(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Woven".into(), xf }), false);
    d.symbols.push(Symbol { dynamic: false, name: "Woven".into(), art: Arc::new(Node::group(NodeId(601), vec![Arc::new(frame), Arc::new(woven)])) });
    d.set_symbol_nine_slice("Woven", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let whole = Renderer::new().render(&d, 60, 400, Affine::IDENTITY, &opts);
    assert!(lum(whole.pixel(30, 315)) < 100, "the group is drawn down to y 330");
    assert_eq!(lum(whole.pixel(30, 340)), WHITE, "and no farther");
    let part = Renderer::new().render(&d, 10, 10, Affine::translate((-25.0, -310.0)), &opts);
    assert!(lum(part.pixel(5, 5)) < 100, "it is drawn in a view of its lower end alone");
}

/// The area of a compound shape in an envelope follows the Transform effect of an Intertwine group
/// in it, so a view that holds only where the effect moves the group draws the area there.
#[test]
fn an_envelope_draws_a_compound_shape_where_its_moved_intertwine_group_is() {
    let [_, _, _, (_, mut woven)] = live_squares();
    woven.appearance.effects.push(fx("distort.transform", json!({"moveH": 40})));
    let mut shape = Node::group(NodeId(600), vec![Arc::new(woven)]);
    shape.extras_mut().compound_shape = true;
    shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let d = envelope_doc(shape, false);
    assert!(lum(render(&d).pixel(70, 30)) < 100, "the area is drawn 40 points right");
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let part = Renderer::new().render(&d, 10, 10, Affine::translate((-65.0, -25.0)), &opts);
    assert!(lum(part.pixel(5, 5)) < 100, "the area is drawn in a view of it alone");
}

/// A compound shape in an envelope with Distort Appearance has the area of its members' paths, as it has
/// outside the envelope: the stroke and the fill effect of a member, or of the art of a symbol instance or
/// a group among the members, and with Distort Pattern Fills the tiles of a member's pattern fill, add
/// nothing to it on the canvas or in the baked document.
#[test]
fn an_envelope_with_distort_appearance_keeps_the_area_of_a_compound_shape() {
    let square = |stroke: f64, offset: Option<f64>| {
        let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), stroke);
        let mut n = Node::path(NodeId(601), shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), look);
        if let Some(by) = offset {
            let fill = n.appearance.items.iter_mut().find(|i| i.is_fill()).expect("a fill");
            fill.effects_mut().push(fx("path.offsetPath", json!({"offset": by})));
        }
        n
    };
    let instance = Node::new(NodeId(602), NodeKind::SymbolInstance { symbol: "Stroked".into(), xf: Affine::IDENTITY });
    // One tile covers the whole page.
    let page = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let tile = Node::path(NodeId(604), page, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut tiled = square(0.0, None);
    tiled.appearance.set_fill(pattern_paint("Tile"));
    for (what, member) in [
        ("a pattern fill", tiled),
        ("a stroke", square(20.0, None)),
        ("a fill effect", square(0.0, Some(10.0))),
        ("a stroke in a group", Node::group(NodeId(603), vec![Arc::new(square(20.0, None))])),
        ("a stroke in a symbol", instance),
    ] {
        let mut shape = Node::group(NodeId(600), vec![Arc::new(member)]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let mut d = envelope_doc(shape, true);
        d.symbols.push(Symbol { dynamic: false, name: "Stroked".into(), art: Arc::new(square(20.0, None)) });
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile.clone())]));
        let id = d.layers[0].children().unwrap()[0].id;
        let NodeKind::Envelope { options, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("an envelope") };
        options.distort_pattern_fills = true;
        for (output, d) in [("canvas", d.clone()), ("export", vectorcraft_effects::bake_document(&d).unwrap())] {
            let img = render(&d);
            assert!(lum(img.pixel(50, 50)) < 100, "{what}, {output}: the area is drawn");
            assert_eq!(lum(img.pixel(24, 50)), WHITE, "{what}, {output}: nothing is drawn past the member's path");
        }
    }
}

/// The effects around an Intertwine group in an envelope reshape what its own effects draw: with a
/// group scaled to 300% around a repeat of one that a Transform effect moves 20 points right, a view
/// of the right end of the scaled art draws it.
#[test]
fn an_envelope_scales_a_moved_intertwine_group_with_the_group_around_it() {
    let [_, _, (_, mut repeat), (_, mut woven)] = live_squares();
    woven.appearance.effects.push(fx("distort.transform", json!({"moveH": 20})));
    *Arc::make_mut(&mut repeat.children_mut().unwrap()[0]) = woven;
    let mut content = Node::group(NodeId(600), vec![Arc::new(repeat)]);
    content.appearance.effects.push(fx("distort.transform", json!({"scaleH": 300})));
    let d = envelope_doc(content, false);
    let img = render(&d);
    let end = (0..100).rev().find(|&x| lum(img.pixel(x, 30)) < 100).unwrap();
    assert!(end > 65, "the scaled art ends at {end}");
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let part = Renderer::new().render(&d, 4, 4, Affine::translate((3.0 - f64::from(end), -28.0)), &opts);
    assert!(lum(part.pixel(3, 2)) < 100, "drawn in a view of its right end alone");
}

/// A Transform effect that moves a blend, envelope, repeat or Intertwine group in an envelope 40
/// points right moves it once, on the canvas and in the baked document an export writes.
#[test]
fn an_envelope_moves_a_live_object_in_it_once_by_its_transform_effect() {
    for (name, mut content) in live_squares() {
        content.appearance.effects.push(fx("distort.transform", json!({"moveH": 40})));
        for distort in [false, true] {
            let d = envelope_doc(content.clone(), distort);
            for (output, d) in [("canvas", d.clone()), ("export", vectorcraft_effects::bake_document(&d).unwrap())] {
                let img = render(&d);
                assert!(lum(img.pixel(70, 30)) < 100, "{name}, distort {distort}, {output}: drawn where the effect moves it");
                assert_eq!(lum(img.pixel(30, 30)), WHITE, "{name}, distort {distort}, {output}: not where it was");
            }
        }
    }
}

/// The baked document an export writes shows an envelope, a blend and a repeat as the canvas does when
/// their contents have a geometry effect: the envelope maps the contents from their box without the
/// effect, and the blend's steps and the repeat's cells come from the paths without it.
#[test]
fn a_baked_live_object_is_evaluated_before_the_effects_of_its_contents() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, EnvelopeKind, RepeatKind, RepeatSpec};

    let wide = || fx("distort.transform", json!({"scaleH": 200, "moveH": 8}));
    let square = |x: f64, side: f64| {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 40.0, x + side, 40.0 + side)), black)
    };
    let on_the_object = |mut n: Node| {
        n.appearance.effects.push(wide());
        n
    };
    let on_its_fill = |mut n: Node| {
        n.appearance.items[0].effects_mut().push(wide());
        n
    };
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let points = [(30.0, 40.0), (50.0, 30.0), (30.0, 60.0), (44.0, 60.0)].map(Point::from).to_vec();
    let mesh = EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] };
    let circle = EnvelopeKind::TopObject { path: shapes::ellipse(Rect::new(25.0, 35.0, 60.0, 70.0)), corners: None, axes: None };

    let mut cases = vec![];
    for (kind_name, kind) in [("warp", warp), ("mesh", mesh), ("top object", circle)] {
        for distort in [false, true] {
            for (art_name, art) in [
                ("a path with an effect", on_the_object(square(30.0, 20.0))),
                ("a path whose fill has an effect", on_its_fill(square(30.0, 20.0))),
                ("a group with an effect", on_the_object(Node::group(NodeId(0), vec![Arc::new(square(30.0, 20.0))]))),
            ] {
                let mut d = envelope_doc(art, distort);
                let id = d.layers[0].children().unwrap()[0].id;
                let NodeKind::Envelope { kind: of_doc, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("an envelope") };
                **of_doc = kind.clone();
                cases.push((format!("{kind_name} envelope of {art_name}, distort {distort}"), d));
            }
        }
    }
    let keys = vec![Arc::new(on_the_object(square(10.0, 10.0))), Arc::new(square(70.0, 20.0))];
    let blend = NodeKind::Blend { children: keys, spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }) };
    let mut grid = RepeatSpec::grid(vec![Arc::new(on_its_fill(square(15.0, 10.0)))], 20.0, 5.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid repeat") };
    (*rows, *cols) = (1, 2);
    for (name, kind) in [("blend", blend), ("grid repeat", NodeKind::Repeat(grid))] {
        cases.push((name.to_string(), doc_with(Document::new(100.0, 100.0), Node::new(NodeId(0), kind))));
    }

    for (name, d) in cases {
        let canvas = render(&d);
        assert!(canvas.pixels.as_chunks::<4>().0.iter().filter(|p| lum(**p) < 100).count() > 50, "{name}: the canvas draws the art");
        let exported = render(&vectorcraft_effects::bake_document(&d).unwrap());
        let off = differing(&canvas, &exported);
        assert!(off < 20, "{name}: {off} pixels of the export differ from the canvas");
    }
}

/// Outline view draws no effects on the sources of an envelope, with Distort Appearance off and on:
/// a path at x 10 to 40 whose Transform effect moves it 50 points right is drawn where it is, and
/// so is the same path as the art of a symbol whose instance the envelope holds with Distort
/// Appearance off.
#[test]
fn outline_view_draws_an_envelopes_source_without_its_effects() {
    let mut path =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 30.0, 40.0, 70.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    path.appearance.effects.push(fx("distort.transform", json!({"moveH": 50})));
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
    for (distort, content) in [(false, &path), (true, &path), (false, &instance)] {
        let mut d = envelope_doc(content.clone(), distort);
        let mut art = path.clone();
        art.id = d.alloc_id();
        d.symbols.push(Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
        let mut r = Renderer::new();
        // The second frame draws from the evaluation the first one kept.
        for frame in 0..2 {
            let img = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
            assert!((9..=11).any(|x| lum(img.pixel(x, 50)) < 400), "distort {distort}, frame {frame}: the path's left edge is drawn at x 10");
            assert!((59..=61).all(|x| lum(img.pixel(x, 50)) == 765), "distort {distort}, frame {frame}: nothing is drawn at x 60");
        }
    }
}

/// An envelope with Distort Appearance bakes the effects in its symbol's art into the paths it
/// draws in Outline view too, so a view that holds only where a Transform effect in the art moves
/// a path 50 points right still draws it there.
#[test]
fn an_outline_view_draws_an_envelopes_baked_symbol_art_where_its_effects_move_it() {
    let mut art =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 30.0, 40.0, 70.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(fx("distort.transform", json!({"moveH": 50})));
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
    let mut d = envelope_doc(instance, true);
    art.id = d.alloc_id();
    d.symbols.push(Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
    let opts = RenderOptions { background: None, outline: true, ..Default::default() };
    let img = Renderer::new().render(&d, 20, 20, Affine::translate((-55.0, -20.0)), &opts);
    assert!(img.pixels.chunks(4).any(|p| p[3] > 0), "the moved path's outline is drawn at x 60");
}

/// An Outline view thumbnail of an envelope whose source's Transform effect moves it 1,000 points
/// right is fitted to the source where Outline view draws it.
#[test]
fn an_outline_thumbnail_fits_an_envelopes_source_moved_by_its_effects_where_it_is_drawn() {
    let mut path =
        Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    path.appearance.effects.push(fx("distort.transform", json!({"moveH": 1000})));
    let d = envelope_doc(path, false);
    let envelope = d.layers[0].children().unwrap()[0].clone();
    let opts = RenderOptions { outline: true, ..Default::default() };
    let img = Renderer::new().render_node_thumbnail_with(&d, &envelope, 40, None, &opts).unwrap();
    let drawn = (0..img.width).filter(|&x| (0..img.height).any(|y| img.pixel(x, y)[3] > 0)).count();
    assert!(drawn >= 30, "the source fills the thumbnail's width: {drawn} columns drawn");
}

/// So is the thumbnail of an envelope that holds an instance of a symbol whose art is an Intertwine
/// group with that effect. Outline view draws the envelope at the same place without the effect.
#[test]
fn an_outline_thumbnail_fits_an_envelopes_symbol_art_without_its_intertwine_effects() {
    let [_, _, _, (_, mut woven)] = live_squares();
    let doc_of = |art: &Node| {
        let mut d = envelope_doc(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY }), false);
        d.symbols.push(Symbol { dynamic: false, name: "Woven".into(), art: Arc::new(art.clone()) });
        d
    };
    let plain = doc_of(&woven);
    woven.appearance.effects.push(fx("distort.transform", json!({"moveH": 1000})));
    let d = doc_of(&woven);
    let view = |d: &Document| Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions { outline: true, ..Default::default() }).pixels;
    let unmoved = view(&plain);
    assert!(unmoved.chunks(4).any(|p| p[3] > 0), "Outline view draws the art");
    assert!(view(&d) == unmoved, "the effect does not move the art in Outline view");
    let envelope = d.layers[0].children().unwrap()[0].clone();
    let opts = RenderOptions { outline: true, ..Default::default() };
    let img = Renderer::new().render_node_thumbnail_with(&d, &envelope, 40, None, &opts).unwrap();
    let drawn = (0..img.width).filter(|&x| (0..img.height).any(|y| img.pixel(x, y)[3] > 0)).count();
    assert!(drawn >= 30, "the art fills the thumbnail's width: {drawn} columns drawn");
}

#[test]
fn type_drawn_through_its_outlines_keeps_its_pattern_tiles_on_the_type() {
    // Pattern `Checks` is a red 2 × 2 square in a 4 × 4 tile.
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut def = PatternDef::new("Checks", vec![Arc::new(Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), red))]);
    def.tile = Rect::new(0.0, 0.0, 4.0, 4.0);
    // The type is 40 pt in the document: 20 pt type scaled 2×, or 40 pt type turned.
    let changed: Vec<usize> = [Affine::scale(2.0), Affine::rotate(0.3)]
        .into_iter()
        .map(|xf| {
            let mut d = styled_text_doc(CharStyle { size: 40.0 / xf.determinant().sqrt(), fill: pattern_paint("Checks"), ..Default::default() }, xf);
            d.patterns.push(def.clone());
            changed_by_outlining(&d)
        })
        .collect();
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

#[test]
fn a_shadow_on_an_image_paints_offset_pixels() {
    let plain = render(&image_doc(vec![]));
    assert_eq!(lum(plain.pixel(55, 55)), WHITE);
    let d = image_doc(vec![fx("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal"}))]);
    let img = render(&d);
    assert!(lum(img.pixel(55, 55)) < 100, "shadow below-right: {:?}", img.pixel(55, 55));
    assert_eq!(img.pixel(35, 35), [255, 0, 0, 255], "the image stays on top");
    assert_eq!(lum(img.pixel(15, 15)), WHITE);
    // The multithreaded pipeline filters offscreen and matches.
    let mt = render_threads(&d, 3);
    let worst = img.pixels.iter().zip(&mt.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst <= 4, "max channel difference {worst}");
}

/// A distorted opaque image is drawn opaque between its corners, where the pieces of its mesh
/// meet too; its drop shadow is the shape between its corners moved, and nothing paints where its
/// rectangle was.
#[test]
fn a_distorted_image_is_opaque_between_its_corners_and_its_shadow_follows_them() {
    let mut d = image_doc(vec![fx("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal"}))]);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().set_image_corners([(35.0, 20.0), (45.0, 20.0), (50.0, 50.0), (20.0, 50.0)].map(|(x, y)| Point::new(x, y))).unwrap();
    let img = render(&d);
    let mut faded = vec![];
    for y in 30..42 {
        for x in 30..40 {
            let p = img.pixel(x, y);
            // A seam shows the white page (green) or the shadow below (darker red) through.
            if p[0] < 200 || p[1] > 48 {
                faded.push((x, y, p));
            }
        }
    }
    assert_eq!(faded, vec![], "the image's red, also where its pieces meet");
    assert!(lum(img.pixel(40, 55)) < 100, "the shadow below the quad: {:?}", img.pixel(40, 55));
    assert_eq!(lum(img.pixel(24, 28)), WHITE, "outside the quad, inside the old rectangle");
    // The rectangle's shadow would reach (58, 36); the quad's shadow ends at x = 56 there.
    assert_eq!(lum(img.pixel(58, 36)), WHITE, "outside the quad's shadow, inside the rectangle's");
}

/// A distorted opaque image draws opaque inside its corners at any zoom, where the pieces of its
/// mesh meet too, and nothing of it draws outside its corners.
#[test]
fn a_distorted_image_is_opaque_inside_its_corners_at_every_zoom() {
    let mut d = image_doc(vec![]);
    let id = d.layers[0].children().unwrap()[0].id;
    let q = [(35.0, 20.0), (45.0, 20.0), (50.0, 50.0), (20.0, 50.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(id).unwrap().set_image_corners(q).unwrap();
    for scale in [0.5, 1.0, 3.0] {
        let size = (100.0 * scale) as u32;
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let img = Renderer::new().render(&d, size, size, Affine::scale(scale), &opts);
        let at = |x: f64, y: f64| img.pixel((x * scale) as u32, (y * scale) as u32);
        let mut faded = vec![];
        // Points at least 2.5 pt inside the corners: the left side runs from (35, 20) to (20, 50)
        // and the right side from (45, 20) to (50, 50).
        for y in [24.0, 30.0, 36.0, 42.0, 47.0] {
            let t = (y - 20.0) / 30.0;
            let (left, right) = (35.0 - 15.0 * t + 2.5, 45.0 + 5.0 * t - 2.5);
            let mid = (left + right) / 2.0;
            for x in [left, (left + mid) / 2.0, mid, (mid + right) / 2.0, right] {
                let p = at(x, y);
                if p[1] > 12 || p[2] > 12 {
                    faded.push((x, y, p));
                }
            }
        }
        assert_eq!(faded, vec![], "the image's red at {scale}x");
        assert_eq!(lum(at(24.0, 28.0)), WHITE, "outside the corners at {scale}x");
        assert_eq!(lum(at(36.0, 17.0)), WHITE, "above the top edge at {scale}x");
    }
}

#[test]
fn blur_on_a_symbol_instance_softens_its_edges() {
    let plain = render(&symbol_doc(vec![]));
    assert_eq!(lum(plain.pixel(38, 50)), WHITE);
    assert_eq!(lum(plain.pixel(50, 50)), 0);
    let img = render(&symbol_doc(vec![fx("blur.gaussian", json!({"radius": 8}))]));
    let edge = lum(img.pixel(38, 50));
    assert!(edge > 0 && edge < WHITE, "the blur spreads past the edge: {edge}");
    assert!(lum(img.pixel(50, 50)) < 200, "the centre stays dark");
}

#[test]
fn type_in_a_symbols_art_keeps_its_opacity_under_the_instances_effects() {
    // The symbol's art is 50 % black type. Offset Path 0 and a shadow at 0 % opacity on the
    // instance paint nothing of their own, so the instance is drawn the same with them as without
    // them.
    let doc = |effects| {
        let mut d = symbol_doc(effects);
        let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
        let mut t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(-45.0, 10.0), "IIII", style))));
        t.opacity = 0.5;
        d.symbols[0].art = Arc::new(t);
        d
    };
    let plain = render(&doc(vec![]));
    let offset = fx("path.offsetPath", json!({"offset": 0}));
    let shadow = fx("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 0, "opacity": 0, "mode": "normal"}));
    for effect in [offset, shadow] {
        let img = render(&doc(vec![effect.clone()]));
        let worst = plain.pixels.iter().zip(&img.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 4, "{}: max channel difference {worst}", effect.id);
    }
}

#[test]
fn geometry_effects_reshape_type_through_its_outlines() {
    let plain = inked_columns(&render(&text_doc(vec![])));
    assert!(!plain.is_empty() && plain[0] < 30, "{plain:?}");
    // Transform moves the outlines as one piece.
    let moved = inked_columns(&render(&text_doc(vec![fx("distort.transform", json!({"moveH": 30}))])));
    assert_eq!(moved.first().copied(), plain.first().map(|x| x + 30));
    // Roughen redraws the glyphs as rough outlines.
    let d = text_doc(vec![fx("distort.roughen", json!({"size": 4, "relative": false, "detail": 30, "points": "corner"}))]);
    let rough = render(&d);
    let smooth = render(&text_doc(vec![]));
    let changed = rough.pixels.chunks(4).zip(smooth.pixels.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(changed > 100, "{changed} pixels changed");
    // The reshaped art is plain paths painted with the text's fill.
    let n = &d.layers[0].children().unwrap()[0];
    let art = vectorcraft_effects::reshape(None, n, None).unwrap();
    let (mut text, mut black) = (0, 0);
    art.walk(&mut |m| {
        text += usize::from(matches!(m.kind, NodeKind::Text(_)));
        black += usize::from(m.appearance.fill_paint() == Paint::solid(Color::BLACK));
    });
    assert!(text == 0 && black > 0, "{art:?}");
}

/// Pixels that change by more than 8 levels in a channel when the first object of `d` gets
/// Outline Object.
fn changed_by_outline_object(d: &Document) -> usize {
    let mut outlined = d.clone();
    let id = outlined.layers[0].children().unwrap()[0].id;
    outlined.node_mut(id).unwrap().appearance.effects.push(fx("path.outlineObject", json!({})));
    differing(&render(d), &render(&outlined))
}

#[test]
fn outline_object_draws_type_as_its_outlines_and_leaves_its_look() {
    // The type is drawn through its outlines: plain paths painted with the text's fill.
    let d = text_doc(vec![fx("path.outlineObject", json!({}))]);
    let n = &d.layers[0].children().unwrap()[0];
    let art = vectorcraft_effects::reshape(None, n, None).unwrap();
    let (mut text, mut black) = (0, 0);
    art.walk(&mut |m| {
        text += usize::from(matches!(m.kind, NodeKind::Text(_)));
        black += usize::from(m.appearance.fill_paint() == Paint::solid(Color::BLACK));
    });
    assert!(text == 0 && black > 0, "{art:?}");
    // Plain, underlined and scaled stroked type, and 50 % type in a group that carries the effect,
    // look the same with it.
    let underlined = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), underline: true, ..Default::default() };
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let stroked = CharStyle { size: 20.0, fill: Paint::solid(Color::BLACK), stroke: red, stroke_width: 2.0, ..Default::default() };
    let mut t = text_doc(vec![]).layers[0].children().unwrap()[0].as_ref().clone();
    t.id = NodeId(500);
    t.opacity = 0.5;
    let docs = [
        text_doc(vec![]),
        styled_text_doc(underlined, Affine::IDENTITY),
        styled_text_doc(stroked, Affine::scale(2.0)),
        doc_with(Document::new(100.0, 100.0), Node::group(NodeId(0), vec![Arc::new(t)])),
    ];
    let changed: Vec<usize> = docs.iter().map(changed_by_outline_object).collect();
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
}

#[test]
fn outline_object_leaves_paths_and_images_as_they_are() {
    let ap = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::solid(Color::BLACK), 4.0);
    let path = doc_with(Document::new(100.0, 100.0), Node::path(NodeId(0), shapes::ellipse(Rect::new(20.0, 20.0, 80.0, 70.0)), ap));
    let changed: Vec<usize> = [path, image_doc(vec![])].iter().map(changed_by_outline_object).collect();
    assert!(changed.iter().all(|&n| n < 10), "pixels changed: {changed:?}");
    // The image is drawn through its frame, as under any geometry effect.
    let d = image_doc(vec![fx("path.outlineObject", json!({}))]);
    assert!(vectorcraft_effects::reshape(None, &d.layers[0].children().unwrap()[0], None).is_some());
}

#[test]
fn a_rectangle_on_a_fill_below_type_with_outline_object_fits_the_glyphs() {
    // "IIII" with a red fill of its own below the characters that carries Convert to Shape ›
    // Rectangle (the default 18 pt extra width and height).
    let plain = render(&text_doc(vec![]));
    let inked = inked_columns(&plain);
    let gap = (inked[0]..*inked.last().unwrap()).find(|x| !inked.contains(x)).unwrap();
    let mut d = text_doc(vec![fx("path.outlineObject", json!({}))]);
    let id = d.layers[0].children().unwrap()[0].id;
    let mut fill = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    fill.effects.push(fx("convertToShape.rectangle", json!({})));
    let ap = &mut d.node_mut(id).unwrap().appearance;
    ap.items.push(AppearanceItem::Fill(fill));
    ap.set_contents_at(1);
    let img = render(&d);
    // The rectangle is under the glyphs and fills the gap between two of them.
    assert_eq!(img.pixel(gap, 50), [255, 0, 0, 255], "column {gap}");
    assert_eq!(lum(img.pixel(inked[0] + 1, 50)), 0);
    // It reaches 9 pt past the glyph outlines on each side.
    let glyphs = vectorcraft_effects::outline_text(d.node(id).unwrap()).unwrap().geometric_bounds().unwrap();
    let (x, y) = (glyphs.center().x as u32, glyphs.center().y as u32);
    assert_eq!(img.pixel(glyphs.x1 as u32 + 6, y), [255, 0, 0, 255]);
    assert_eq!(lum(img.pixel(glyphs.x1 as u32 + 12, y)), WHITE);
    assert_eq!(img.pixel(x, glyphs.y1 as u32 + 6), [255, 0, 0, 255]);
    assert_eq!(lum(img.pixel(x, glyphs.y1 as u32 + 12)), WHITE);
}

/// [`image_doc`] with a black 4 pt stroke of its own that carries the effects `row`, below the
/// image when `below`.
fn stroked_image_doc(row: Vec<Effect>, below: bool) -> Document {
    let mut d = image_doc(vec![]);
    let id = d.layers[0].children().unwrap()[0].id;
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    stroke.effects = row;
    let ap = &mut d.node_mut(id).unwrap().appearance;
    ap.items.push(AppearanceItem::Stroke(stroke));
    ap.set_contents_at(usize::from(below));
    d
}

#[test]
fn an_images_stroke_draws_only_the_shape_convert_to_shape_or_outline_object_gives_it() {
    // The image's frame runs from 20 to 50. Without an effect the stroke draws nothing.
    for below in [false, true] {
        let img = render(&stroked_image_doc(vec![], below));
        assert_eq!((lum(img.pixel(18, 35)), img.pixel(21, 35)), (WHITE, [255, 0, 0, 255]));
    }
    let rectangle = fx("convertToShape.rectangle", json!({"relative": true, "extraW": 0, "extraH": 0}));
    let outline = fx("path.outlineObject", json!({}));
    for effect in [rectangle, outline] {
        // Below the image only the stroke's outer half shows, above it both halves.
        let img = render(&stroked_image_doc(vec![effect.clone()], true));
        assert_eq!((lum(img.pixel(17, 35)), lum(img.pixel(18, 35)), img.pixel(21, 35)), (WHITE, 0, [255, 0, 0, 255]), "{}", effect.id);
        let img = render(&stroked_image_doc(vec![effect.clone()], false));
        assert_eq!((lum(img.pixel(18, 35)), lum(img.pixel(21, 35)), img.pixel(23, 35)), (0, 0, [255, 0, 0, 255]), "{}", effect.id);
        // An effect before it is left out.
        let first = fx("path.offsetPath", json!({"offset": 10}));
        let img = render(&stroked_image_doc(vec![first, effect.clone()], true));
        assert_eq!((lum(img.pixel(10, 35)), lum(img.pixel(18, 35))), (WHITE, 0), "{}", effect.id);
    }
    // An Offset Path of 2 pt after Outline Object moves the stroke 2 pt out.
    let img = render(&stroked_image_doc(vec![fx("path.outlineObject", json!({})), fx("path.offsetPath", json!({"offset": 2}))], true));
    assert_eq!((lum(img.pixel(15, 35)), lum(img.pixel(16, 35)), lum(img.pixel(19, 35))), (WHITE, 0, 0));
}

#[test]
fn an_images_stroke_is_drawn_when_only_it_is_in_view() {
    // The stroke runs 8 pt outside the frame, from 10 to 14; the view shows x 15 and less.
    let row = vec![fx("path.outlineObject", json!({})), fx("path.offsetPath", json!({"offset": 8}))];
    let d = stroked_image_doc(row, true);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = Renderer::new().render(&d, 100, 100, Affine::translate((85.0, 0.0)), &opts);
    assert_eq!((lum(img.pixel(96, 35)), lum(img.pixel(99, 35))), (0, WHITE));
}

#[test]
fn rasterize_on_an_image_takes_in_its_strokes_shape() {
    // The stroke runs 8 pt outside the frame, from 10 to 14; Rasterize at 72 ppi keeps it.
    let row = vec![fx("path.outlineObject", json!({})), fx("path.offsetPath", json!({"offset": 8}))];
    let mut d = stroked_image_doc(row, true);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.effects.push(fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72})));
    let img = render(&d);
    assert_eq!((lum(img.pixel(8, 35)), lum(img.pixel(12, 35)), img.pixel(35, 35)), (WHITE, 0, [255, 0, 0, 255]));
}

#[test]
fn an_images_outline_object_stroke_follows_new_pixels_under_the_same_key() {
    // The opaque image's stroke runs along its frame, from 18 to 22.
    let mut d = stroked_image_doc(vec![fx("path.outlineObject", json!({}))], false);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let img = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!((lum(img.pixel(19, 35)), img.pixel(26, 35)), (0, [255, 0, 0, 255]));
    // New pixels under the same key, as Update Link stores them, with the node unchanged: an
    // opaque disc of radius 8 pixels in the middle. The stroke follows its edge at 26.5.
    let disc = image::RgbaImage::from_fn(30, 30, |x, y| {
        let r = (f64::from(x) + 0.5 - 15.0).hypot(f64::from(y) + 0.5 - 15.0);
        image::Rgba([255, 0, 0, if r <= 8.0 { 255 } else { 0 }])
    });
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = disc.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("red".into(), ImageBlob::new("image/png", png));
    let img = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!((lum(img.pixel(19, 35)), lum(img.pixel(26, 35))), (WHITE, 0));
}

/// A 40 pt square filled with `fill` carrying effect `id`, in a 100×100 document.
fn glowing_square(fill: Color, id: &str, params: Value) -> Document {
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), Appearance::basic(Paint::solid(fill), Paint::None, 0.0));
    n.appearance.effects.push(fx(id, params));
    doc_with(Document::new(100.0, 100.0), n)
}

/// A glow on the bare page is drawn before the background goes under the art: the pixel is the
/// transparent render's over that color, also for a background other than white (#6125).
#[test]
fn a_screen_outer_glow_on_the_bare_page_shows_on_a_background() {
    let d = glowing_square(Color::WHITE, "stylize.outerGlow", json!({}));
    let clear = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default()).pixel(27, 50);
    assert!(clear[0] > 20 && clear[0] == clear[1] && clear[2] == 0, "the glow is yellow: {clear:?}");
    for (bg, name) in [([255, 255, 255, 255], "white"), ([0, 0, 255, 255], "blue")] {
        let p = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some(bg), ..Default::default() }).pixel(27, 50);
        let a = u32::from(clear[3]);
        let want: Vec<u32> = (0..3).map(|c| (u32::from(clear[c]) * a + u32::from(bg[c]) * (255 - a)) / 255).collect();
        assert!(a > 0 && (0..3).all(|c| u32::from(p[c]).abs_diff(want[c]) <= 2), "{name}: {p:?}, want {want:?}");
        assert_eq!(p[3], 255, "{name}: opaque");
    }
}

/// A thumbnail with a background shows a Screen glow on the bare page, opaque (#6125).
#[test]
fn a_screen_outer_glow_is_in_a_thumbnail_on_a_background() {
    let d = glowing_square(Color::WHITE, "stylize.outerGlow", json!({}));
    let n = d.layers[0].children().unwrap()[0].clone();
    let img = Renderer::new().render_node_thumbnail(&d, &n, 100, Some([255; 4])).unwrap();
    let pixels = img.pixels.as_chunks::<4>().0;
    assert!(pixels.iter().all(|p| p[3] == 255), "every pixel is opaque");
    assert!(pixels.iter().any(|p| p[0] > 235 && p[1] > 235 && p[2] < 235), "the glow shows as yellow on white");
}

/// The ink planes put the background under the art too: on a white background a Screen glow on
/// the bare page prints yellow ink, and the bare page around it prints none (#6125).
#[test]
fn a_screen_outer_glow_prints_ink_on_a_background() {
    let d = glowing_square(Color::WHITE, "stylize.outerGlow", json!({}));
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let inks = Renderer::new().render_region_inks(&d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &opts);
    let at = |x: usize, y: usize| &inks[(y * 100 + x) * 4..][..4];
    assert!(at(27, 50)[2] > 10, "yellow ink in the glow: {:?}", at(27, 50));
    assert_eq!(at(5, 50), [0; 4], "no ink on the bare page");
}

/// An Inner Glow blends with the object's own fill whatever is under the page: white Screen
/// lightens a black square, red Screen leaves a white one white, and red Normal shows on it.
#[test]
fn an_inner_glow_blends_with_its_own_fill_on_a_background() {
    let red = |mode: &str| json!({"color": "#ff0000", "mode": mode, "opacity": 100});
    let dark = render(&glowing_square(Color::BLACK, "stylize.innerGlow", json!({"color": "#ffffff", "opacity": 100}))).pixel(32, 50);
    assert!(dark[0] > 20 && dark[0] == dark[1], "the white glow lightens the black edge: {dark:?}");
    assert_eq!(render(&glowing_square(Color::WHITE, "stylize.innerGlow", red("screen"))).pixel(32, 50), [255, 255, 255, 255]);
    let normal = render(&glowing_square(Color::WHITE, "stylize.innerGlow", red("normal"))).pixel(32, 50);
    assert!(normal[0] == 255 && normal[1] < 245, "red on the white edge: {normal:?}");
}

#[test]
fn a_strokes_own_glow_paints_around_that_stroke_only() {
    let mut d = Document::new(100.0, 100.0);
    let mut n = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 2.0),
    );
    n.appearance.items[1].effects_mut().push(fx("stylize.outerGlow", json!({"color": "#00ff00", "mode": "normal", "opacity": 100, "blur": 6})));
    d = doc_with(d, n);
    let img = render(&d);
    let g = img.pixel(27, 50);
    assert!(g[1] > g[0] + 20 && g[1] > g[2] + 20, "green glow outside the stroke: {g:?}");
    assert_eq!(img.pixel(50, 50), [255, 255, 255, 255], "the fill has no glow");
    let mt = render_threads(&d, 3);
    let worst = img.pixels.iter().zip(&mt.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst <= 4, "max channel difference {worst}");
}

#[test]
fn a_path_with_its_own_transform_paints_each_copy_with_its_own_gradient() {
    use vectorcraft_color::GradientGeom;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let geom = GradientGeom { start: Point::new(0.0, 50.0), end: Point::new(20.0, 50.0), aspect: 1.0, focal: None };
    // Fitted to the box on each render, and placed on the object.
    for paint in [ramp.clone(), GradientPaint { geom: Some(geom), ..ramp }] {
        let square = shapes::rectangle(craft_geom::Rect::new(0.0, 40.0, 20.0, 60.0));
        let mut n = Node::path(NodeId(0), square, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
        n.appearance.effects = vec![fx("distort.transform", json!({"moveH": 40, "copies": 1}))];
        let img = render(&doc_with(Document::new(100.0, 100.0), n));
        let at = |x: usize| img.pixels.chunks(4).nth(50 * 100 + x).map(|p| (p[0], p[2])).unwrap_or_default();
        // The left edge of each copy is red, its right edge blue.
        for (left, right) in [(1, 18), (41, 58)] {
            assert!(at(left).0 > 200 && at(left).1 < 60, "{:?} at {left}", at(left));
            assert!(at(right).1 > 200 && at(right).0 < 60, "{:?} at {right}", at(right));
        }
    }
}

#[test]
fn a_paths_gradient_moves_with_its_transform_and_free_distort() {
    use vectorcraft_color::GradientGeom;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    // Placed across the square from its left edge (red) to its right edge (blue).
    let geom = GradientGeom { start: Point::new(10.0, 50.0), end: Point::new(40.0, 50.0), aspect: 1.0, focal: None };
    let draw = |paint: &GradientPaint, e: Option<Effect>| {
        let square = shapes::rectangle(craft_geom::Rect::new(10.0, 35.0, 40.0, 65.0));
        let mut n = Node::path(NodeId(0), square, Appearance::basic(Paint::Gradient(Box::new(paint.clone())), Paint::None, 0.0));
        n.appearance.effects = e.into_iter().collect();
        render(&doc_with(Document::new(100.0, 100.0), n))
    };
    let placed = GradientPaint { geom: Some(geom), ..ramp.clone() };
    let rb = |img: &Rendered, x: u32, y: u32| {
        let p = img.pixel(x, y);
        (p[0], p[2])
    };
    let red = |(r, b): (u8, u8)| r > 200 && b < 60;
    let blue = |(r, b): (u8, u8)| b > 200 && r < 60;
    // Moved 40 pt right by Transform, and 30 pt (one width) right by a Free Distort that moves
    // every corner.
    let corners = json!({"corners": [[1.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0]]});
    for e in [fx("distort.transform", json!({"moveH": 40})), fx("distort.freeDistort", corners)] {
        let img = draw(&placed, Some(e.clone()));
        let moved = if e.id == "distort.transform" { 40 } else { 30 };
        let (left, right) = (11 + moved, 38 + moved);
        assert!(red(rb(&img, left, 50)) && blue(rb(&img, right, 50)), "{}: {:?} {:?}", e.id, rb(&img, left, 50), rb(&img, right, 50));
    }
    // Turned a quarter: the gradient runs from top to bottom (or bottom to top).
    let turn = fx("distort.transform", json!({"rotate": 90}));
    let img = draw(&placed, Some(turn));
    let (top, bottom) = (rb(&img, 25, 36), rb(&img, 25, 63));
    assert!((red(top) && blue(bottom)) || (blue(top) && red(bottom)), "{top:?} {bottom:?}");
    assert_eq!(rb(&img, 12, 50), rb(&img, 38, 50), "the same color across");
    // Scaled to half its width about its center: the gradient spans the narrower square.
    let img = draw(&placed, Some(fx("distort.transform", json!({"scaleH": 50}))));
    assert!(red(rb(&img, 18, 50)) && blue(rb(&img, 31, 50)), "{:?} {:?}", rb(&img, 18, 50), rb(&img, 31, 50));
    // The fill's own Transform moves its gradient too.
    let square = shapes::rectangle(craft_geom::Rect::new(10.0, 35.0, 40.0, 65.0));
    let mut n = Node::path(NodeId(0), square, Appearance::basic(Paint::Gradient(Box::new(placed.clone())), Paint::None, 0.0));
    n.appearance.items[0].effects_mut().push(fx("distort.transform", json!({"moveH": 40})));
    let img = render(&doc_with(Document::new(100.0, 100.0), n));
    assert!(red(rb(&img, 51, 50)) && blue(rb(&img, 78, 50)), "{:?} {:?}", rb(&img, 51, 50), rb(&img, 78, 50));
}

/// The canvas turns and reflects a gradient fitted to the square with its Transform effect, on the
/// object and as the fill's own effect.
#[test]
fn a_fitted_gradient_turns_and_reflects_with_its_transform_on_the_canvas() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let fitted = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let draw = |e: Effect, own: bool| {
        let square = shapes::rectangle(craft_geom::Rect::new(10.0, 35.0, 40.0, 65.0));
        let mut n = Node::path(NodeId(0), square, Appearance::basic(fitted.clone(), Paint::None, 0.0));
        if own {
            n.appearance.items[0].effects_mut().push(e);
        } else {
            n.appearance.effects.push(e);
        }
        render(&doc_with(Document::new(100.0, 100.0), n))
    };
    let rb = |img: &Rendered, x: u32, y: u32| {
        let p = img.pixel(x, y);
        (p[0], p[2])
    };
    let red = |(r, b): (u8, u8)| r > 200 && b < 60;
    let blue = |(r, b): (u8, u8)| b > 200 && r < 60;
    for own in [false, true] {
        // A quarter turn: the left (red) to right (blue) ramp runs from the bottom up.
        let img = draw(fx("distort.transform", json!({"rotate": 90})), own);
        let (top, bottom) = (rb(&img, 25, 36), rb(&img, 25, 63));
        assert!(blue(top) && red(bottom), "own {own}: {top:?} {bottom:?}");
        assert_eq!(rb(&img, 12, 50), rb(&img, 38, 50), "own {own}: the same color across");
        // Reflected left to right: blue on the left, red on the right.
        let img = draw(fx("distort.transform", json!({"reflectX": true})), own);
        let (left, right) = (rb(&img, 11, 50), rb(&img, 38, 50));
        assert!(blue(left) && red(right), "own {own}: {left:?} {right:?}");
    }
}

#[test]
fn a_paths_gradient_moves_and_scales_with_its_warped_bounds() {
    use vectorcraft_color::GradientGeom;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let draw = |paint: &GradientPaint, e: Effect| {
        let square = shapes::rectangle(craft_geom::Rect::new(30.0, 35.0, 60.0, 65.0));
        let mut n = Node::path(NodeId(0), square, Appearance::basic(Paint::Gradient(Box::new(paint.clone())), Paint::None, 0.0));
        n.appearance.effects = vec![e];
        render(&doc_with(Document::new(100.0, 100.0), n))
    };
    // Placed from the square's left edge to its right edge, the gradient is drawn as one fitted to
    // the square is: after a warp both run from the warped outline's left edge to its right edge.
    let placed = GradientPaint {
        geom: Some(GradientGeom { start: Point::new(30.0, 50.0), end: Point::new(60.0, 50.0), aspect: 1.0, focal: None }),
        ..ramp.clone()
    };
    let styles = [
        ("arc", json!({"bend": 50})),
        ("bulge", json!({"bend": 60, "orientation": "vertical"})),
        ("rise", json!({"bend": 40, "vertical": 50, "orientation": "vertical"})),
    ];
    for (style, params) in styles.clone() {
        let e = fx(&format!("warp.{style}"), params.clone());
        let (got, want) = (draw(&placed, e.clone()), draw(&ramp, e));
        // The warp moves the outline's left or right edge, so a gradient left in place would not
        // run from edge to edge.
        let square = craft_geom::Rect::new(30.0, 35.0, 60.0, 65.0);
        let path = shapes::rectangle(square);
        let b = vectorcraft_effects::apply_geometry(&[fx(&format!("warp.{style}"), params.clone())], &path, square).bounds().unwrap();
        assert!((b.x0 - 30.0).abs() > 0.5 || (b.x1 - 60.0).abs() > 0.5, "warp.{style}: the outline spans {b:?}");
        let mut worst = 0;
        for y in 0..100 {
            for x in 0..100 {
                let (a, b) = (got.pixel(x, y), want.pixel(x, y));
                worst = worst.max((0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0));
            }
        }
        assert!(worst <= 3, "warp.{style}: worst channel difference {worst}");
    }
    // A stroke's own Warp: the canvas draws its gradient moved and scaled from the stroke-inflated
    // bounds before the warp to those after it, as on the warped path with that gradient.
    let geom = GradientGeom { start: Point::new(35.0, 50.0), end: Point::new(55.0, 50.0), aspect: 1.0, focal: None };
    let stroked = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..ramp.clone() }));
    let square = craft_geom::Rect::new(30.0, 35.0, 60.0, 65.0);
    let follow = |p: Point, from: craft_geom::Rect, to: craft_geom::Rect| {
        Point::new(to.x0 + (p.x - from.x0) / from.width() * to.width(), to.y0 + (p.y - from.y0) / from.height() * to.height())
    };
    for (style, params) in styles {
        let mut n = Node::path(NodeId(0), shapes::rectangle(square), Appearance::basic(Paint::None, stroked.clone(), 6.0));
        let Some(AppearanceItem::Stroke(layer)) = n.appearance.items.iter().find(|i| matches!(i, AppearanceItem::Stroke(_))).cloned() else {
            panic!("a stroke")
        };
        let Some(item) = n.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Stroke(_))) else { panic!("a stroke") };
        item.effects_mut().push(fx(&format!("warp.{style}"), params));
        let d = doc_with(Document::new(100.0, 100.0), n);
        let live = render(&d);
        let baked = vectorcraft_effects::bake_document(&d).unwrap();
        let mut warped = None;
        for l in &baked.layers {
            l.walk(&mut |c: &Node| {
                if let (Some(path), true) = (c.path_data(), c.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(_)))) {
                    warped.get_or_insert_with(|| path.clone());
                }
            });
        }
        let path = warped.unwrap();
        let b = craft_geom::Shape::bounding_box(&path.to_bezpath());
        assert_ne!(b, square, "warp.{style}: the warp changes the bounds");
        let (from, to) = (layer.paint_bounds(square), layer.paint_bounds(b));
        let moved = GradientGeom { start: follow(geom.start, from, to), end: follow(geom.end, from, to), ..geom };
        let want_node = Node::path(
            NodeId(0),
            path,
            Appearance::basic(Paint::None, Paint::Gradient(Box::new(GradientPaint { geom: Some(moved), ..ramp.clone() })), 6.0),
        );
        let want = render(&doc_with(Document::new(100.0, 100.0), want_node));
        let mut worst = 0;
        for y in 0..100 {
            for x in 0..100 {
                let (a, b) = (live.pixel(x, y), want.pixel(x, y));
                worst = worst.max((0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0));
            }
        }
        assert!(worst <= 3, "warp.{style} on the stroke: worst channel difference {worst}");
    }
}

#[test]
fn darkness_subtracts_from_rgb_before_shadow_opacity() {
    for opacity in [50.0, 100.0] {
        let mut n = Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.8, 0.4, 0.2)), Paint::None, 0.0),
        );
        n.appearance
            .effects
            .push(fx("stylize.dropShadow", json!({"shade":"darkness", "darkness":25, "x":40, "y":0, "blur":0, "opacity":opacity, "mode":"normal"})));
        let d = doc_with(Document::new(100.0, 100.0), n);
        for threads in [0, 2] {
            let p = render_threads(&d, threads).pixel(60, 20);
            let expected = if opacity == 100.0 { [140u8, 38, 0, 255] } else { [198, 147, 127, 255] };
            // test-lint: allow all-unguarded a pixel is always four channels
            assert!(p.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2), "{p:?}, expected {expected:?}");
        }
    }
}

#[test]
fn darkness_adds_black_without_changing_cmy_inks() {
    let mut n = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.15, 0.3, 0.4, 0.2)), Paint::None, 0.0),
    );
    n.appearance
        .effects
        .push(fx("stylize.dropShadow", json!({"shade":"darkness", "darkness":25, "x":40, "y":0, "blur":0, "opacity":100, "mode":"normal"})));
    let mut d = Document::new(100.0, 100.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let d = doc_with(d, n);
    let want = Color::cmyk(0.15, 0.3, 0.4, 0.45).to_rgba8(1.0);
    for threads in [0, 2] {
        let got = render_threads(&d, threads).pixel(60, 20);
        // test-lint: allow all-unguarded a pixel is always four channels
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3), "{got:?}, expected {want:?}");
    }
}

#[test]
fn darkness_uses_the_source_color_model_before_document_conversion() {
    for (mode, source, dark) in [
        (vectorcraft_doc::ColorMode::Rgb, Color::cmyk(0.15, 0.3, 0.4, 0.2), Color::cmyk(0.15, 0.3, 0.4, 0.45)),
        (vectorcraft_doc::ColorMode::Cmyk, Color::rgb(0.8, 0.4, 0.2), Color::rgb(0.55, 0.15, 0.0)),
    ] {
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = mode;
        let mut n =
            Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::basic(Paint::solid(source), Paint::None, 0.0));
        n.appearance
            .effects
            .push(fx("stylize.dropShadow", json!({"shade":"darkness","darkness":25,"x":40,"y":0,"blur":0,"opacity":100,"mode":"normal"})));
        let actual = doc_with(d.clone(), n);
        let mut control =
            Node::path(NodeId(0), shapes::rectangle(Rect::new(50.0, 10.0, 70.0, 30.0)), Appearance::basic(Paint::solid(dark), Paint::None, 0.0));
        // The neutral effect selects the same CMYK compositing pipeline without changing paint.
        control.appearance.effects.push(fx("blur.gaussian", json!({"radius":0})));
        let expected = doc_with(d, control);
        for threads in [0, 2] {
            let got = render_threads(&actual, threads).pixel(60, 20);
            let want = render_threads(&expected, threads).pixel(60, 20);
            // test-lint: allow all-unguarded a pixel is always four channels
            assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3), "{mode:?}, {source:?}: {got:?} vs {want:?}");
        }
    }
}

#[test]
fn darkness_adjusts_gradient_stop_colors_before_interpolation() {
    use vectorcraft_color::GradientMethod;
    for method in [GradientMethod::Classic, GradientMethod::Perceptual] {
        for dither in [false, true] {
            let ramp = |end: Color| {
                let mut g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, end)]);
                g.method = method;
                g.dither = dither;
                Paint::Gradient(Box::new(GradientPaint::new(g)))
            };
            let mut n = Node::path(
                NodeId(0),
                shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
                Appearance::basic(ramp(Color::rgb(0.8, 0.4, 0.2)), Paint::None, 0.0),
            );
            n.appearance
                .effects
                .push(fx("stylize.dropShadow", json!({"shade":"darkness","darkness":25,"x":40,"y":0,"blur":0,"opacity":100,"mode":"normal"})));
            let actual = doc_with(Document::new(100.0, 100.0), n);
            let control = Node::path(
                NodeId(0),
                shapes::rectangle(Rect::new(50.0, 10.0, 70.0, 30.0)),
                Appearance::basic(ramp(Color::rgb(0.55, 0.15, 0.0)), Paint::None, 0.0),
            );
            let expected = doc_with(Document::new(100.0, 100.0), control);
            let (got, want) = (render(&actual), render(&expected));
            for x in 52..68 {
                // test-lint: allow all-unguarded a pixel is always four channels
                assert!(
                    got.pixel(x, 20).iter().zip(want.pixel(x, 20)).all(|(a, b)| a.abs_diff(b) <= if dither { 8 } else { 3 }),
                    "{method:?} dither={dither} x={x}: {:?} vs {:?}",
                    got.pixel(x, 20),
                    want.pixel(x, 20)
                );
            }
        }
    }
}

/// A symbol instance with object effects is charged to the frame's symbol budget like one
/// without: past the budget it isn't expanded.
#[test]
fn symbol_instances_with_effects_are_charged_to_the_symbol_budget() {
    let d = symbol_doc(vec![fx("distort.roughen", json!({}))]);
    let inst = d.layers[0].children().unwrap()[0].clone();
    let mut r = Renderer::new();
    r.symbol_nodes = vectorcraft_doc::MAX_SYMBOL_NODES - 1;
    let symbols = d.symbol_boxes();
    assert!(r.charge_fx_instance(&symbols, &inst), "one object fits");
    assert_eq!(r.symbol_nodes, vectorcraft_doc::MAX_SYMBOL_NODES);
    assert!(!r.charge_fx_instance(&symbols, &inst), "the next does not");
    assert_eq!(r.symbol_nodes, vectorcraft_doc::MAX_SYMBOL_NODES);
}

/// A closed path of 30,000 curves along the x axis, 2 pt apart: drawn with about 420,000 lines,
/// and with more than the effect budget's 8 million once scaled 1000 times.
fn wavy() -> craft_geom::PathData {
    use craft_geom::{Anchor, PathData, SubPath};
    let anchors = (0..=30_000)
        .map(|i| {
            let x = 2.0 * f64::from(i);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        })
        .collect();
    PathData::single(SubPath::new(anchors, true))
}

/// A Transform effect left out past the effect budget leaves the art where it is, and the drop
/// shadow before it (the object's, or the fill's before the fill's own Transform effect) reaches
/// as far as it is drawn: by its own offset, not by a thousand times it.
#[test]
fn a_shadow_before_a_skipped_transform_reaches_as_far_as_it_is_drawn() {
    let shadow = fx("stylize.dropShadow", json!({"x": 10, "y": 5, "blur": 0}));
    let big = fx("distort.transform", json!({"scaleH": 100000, "scaleV": 100000}));
    let path = wavy();
    let art = path.bounds().unwrap();
    let mut object = Node::path(NodeId(1), path.clone(), Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
    let mut fill = object.clone();
    object.appearance.effects = vec![shadow.clone(), big.clone()];
    if let Some(item) = fill.appearance.items.first_mut() {
        *item.effects_mut() = vec![shadow, big];
    }
    let d = Document::new(100.0, 100.0);
    let symbols = d.symbol_boxes();
    // Within the shadow's 10 pt on every side (the visual bounds grow each side by the most any
    // side reaches).
    let within = |b: Rect| b.x0 >= art.x0 - 11.0 && b.y0 >= art.y0 - 11.0 && b.x1 <= art.x1 + 11.0 && b.y1 <= art.y1 + 11.0;
    for (what, n) in [("object", &object), ("fill", &fill)] {
        let b = crate::fx::visual_bounds(&symbols, n).unwrap();
        assert!(within(b), "{what}: visual {b:?} for art {art:?}");
        let b = crate::fx::painted_reach(&symbols, n).unwrap();
        assert!(within(b), "{what}: painted {b:?} for art {art:?}");
    }
}

/// A group's drop shadow before a Transform effect of the group left out past the effect budget is
/// drawn at its own offset, 40 pt to the right of the red square (10..30), and a Rasterize image is
/// reflected about the art and its shadow as that Transform effect leaves them, 30 pt to the right.
#[test]
fn a_skipped_transform_moves_neither_a_groups_shadow_nor_a_rasterize_image() {
    let shadow = |x: f64| fx("stylize.dropShadow", json!({"x": x, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let big = || fx("distort.transform", json!({"scaleH": 100000, "scaleV": 100000}));
    let mut path = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    path.subpaths.extend(wavy().transformed(craft_geom::Affine::translate((0.0, 1000.0))).subpaths);
    let red = Node::path(NodeId(1), path, Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
    let mut group = Node::group(NodeId(2), vec![std::sync::Arc::new(red.clone())]);
    group.appearance.effects = vec![shadow(40.0), big()];
    let img = render(&doc_with(Document::new(100.0, 100.0), group));
    assert_eq!(img.pixel(20, 20), [255, 0, 0, 255], "the square");
    assert_eq!(img.pixel(60, 20), [0, 255, 0, 255], "its shadow");

    let mut image = red;
    let reflect = fx("distort.transform", json!({"reflectX": true}));
    image.appearance.effects = vec![shadow(30.0), big(), fx("rasterize", json!({})), reflect];
    let d = Document::new(100.0, 100.0);
    let art = image.path_data().and_then(craft_geom::PathData::bounds).unwrap();
    let (_, maps) = crate::fx::rasterize_stage(&d, &image).unwrap();
    let [map] = maps.as_slice() else { panic!("{maps:?}") };
    let b = map.transform_rect_bbox(art);
    assert!((b.x0 - art.x0 - 30.0).abs() < 1e-6 && (b.x1 - art.x1 - 30.0).abs() < 1e-6, "{b:?} for {art:?}");
}

/// Each copy of a Transform effect draws the drop shadow listed before the effect under itself,
/// scaled with it: the red square (10..30) and its copy scaled 200 % about the center of the square
/// with its shadow and moved 60 pt down (-10..30 across, 60..100 down) each have a green shadow to
/// their right, 20 pt for the square and 40 pt for the copy. The bounds reach as far as the copy's
/// shadow.
#[test]
fn each_copy_of_a_transform_effect_draws_its_own_shadow() {
    let shadow = fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveV": 60, "copies": 1}));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), red);
    n.appearance.effects = vec![shadow, copies];
    let d = doc_with(Document::new(100.0, 100.0), n);
    let img = render(&d);
    assert_eq!(img.pixel(20, 20), [255, 0, 0, 255], "the square");
    assert_eq!(img.pixel(45, 20), [0, 255, 0, 255], "the square's shadow");
    assert_eq!(img.pixel(20, 80), [255, 0, 0, 255], "the copy");
    assert_eq!(img.pixel(60, 80), [0, 255, 0, 255], "the copy's shadow, 40 pt to its right");
    assert_eq!(img.pixel(75, 80), [255, 255, 255, 255], "past the copy's shadow");
    let n = &d.layers[0].children().unwrap()[0];
    let b = crate::fx::visual_bounds(&d.symbol_boxes(), n).unwrap();
    assert!(b.x1 >= 70.0 - 1e-9, "{b:?}");
}

/// Each copy of a path's or group's Transform effect draws the SVG filter listed before the effect
/// in its own place: a filter that casts a green shadow 20 pt to the right of the red square
/// (10..30) casts it 40 pt to the right of a copy scaled 200 % (0..40 across, 60..100 down), and
/// 20 pt above a copy turned 90° counterclockwise (10..30 across, 70..90 down).
#[test]
fn each_copy_of_a_transform_effect_draws_its_own_svg_filter() {
    let xml = r##"<filter id="Cast" x="0" y="0" width="3" height="1" color-interpolation-filters="sRGB"><feFlood flood-color="#00ff00"/><feComposite in2="SourceGraphic" operator="in"/><feOffset dx="20"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>"##;
    let scaled = json!({"scaleH": 200, "scaleV": 200, "moveV": 60, "copies": 1});
    let turned = json!({"rotate": 90, "moveV": 60, "copies": 1});
    let is = |p: [u8; 4], want: [u8; 4]| p.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 4);
    let (red, green, white) = ([255, 0, 0, 255], [0, 255, 0, 255], [255, 255, 255, 255]);
    for (params, at, clear) in [(scaled, (70, 80), (85, 80)), (turned, (20, 60), (40, 80))] {
        for grouped in [false, true] {
            let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), look);
            let mut d = Document::new(100.0, 100.0);
            if grouped {
                n.id = d.alloc_id();
                n = Node::group(NodeId(0), vec![Arc::new(n)]);
            }
            n.appearance.effects = vec![fx("svg.filter", json!({"xml": xml})), fx("distort.transform", params.clone())];
            let img = render(&doc_with(d, n));
            let what = format!("{params}, grouped {grouped}");
            assert!(is(img.pixel(20, 20), red), "{what}: the square {:?}", img.pixel(20, 20));
            assert!(is(img.pixel(45, 20), green), "{what}: the square's shadow {:?}", img.pixel(45, 20));
            assert!(is(img.pixel(20, 80), red), "{what}: the copy {:?}", img.pixel(20, 80));
            assert!(is(img.pixel(at.0, at.1), green), "{what}: the copy's shadow {:?}", img.pixel(at.0, at.1));
            assert!(is(img.pixel(clear.0, clear.1), white), "{what}: beside the copy {:?}", img.pixel(clear.0, clear.1));
        }
    }
}

/// Each copy of a fill's own Transform effect, and each copy of its object's Transform effect,
/// draws the fill's drop shadow under itself, scaled with it: as for the object's own shadow
/// above, the copy's green shadow is 40 pt to its right. The fill's own Transform effect scales
/// about the center of the square with its shadow, and the object's, which has no shadow in its
/// list, about the center of the square (0..40 across). A 4 pt stroke's own Transform effect
/// gives each copy the shadow of its stroke: the copy's right edge (28..32 across) casts it at
/// 68..72. The bounds reach as far as the copy's shadow.
#[test]
fn each_copy_of_a_fills_or_strokes_transform_draws_its_own_shadow() {
    let shadow = || fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = || fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveV": 60, "copies": 1}));
    let square = |item: AppearanceItem| {
        Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance { items: vec![item], ..Default::default() })
    };
    let mut red = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    red.effects = vec![shadow(), copies()];
    let own = square(AppearanceItem::Fill(red.clone()));
    red.effects = vec![shadow()];
    let mut owner = square(AppearanceItem::Fill(red));
    owner.appearance.effects = vec![copies()];
    for (what, n, end) in [("own", own, 70u32), ("object's", owner, 80)] {
        let d = doc_with(Document::new(100.0, 100.0), n);
        let img = render(&d);
        assert_eq!(img.pixel(20, 20), [255, 0, 0, 255], "{what}: the square");
        assert_eq!(img.pixel(45, 20), [0, 255, 0, 255], "{what}: the square's shadow");
        assert_eq!(img.pixel(20, 80), [255, 0, 0, 255], "{what}: the copy");
        assert_eq!(img.pixel(end - 2, 80), [0, 255, 0, 255], "{what}: the copy's shadow, 40 pt to its right");
        assert_eq!(img.pixel(end + 2, 80), [255, 255, 255, 255], "{what}: past the copy's shadow");
        let n = &d.layers[0].children().unwrap()[0];
        let b = crate::fx::visual_bounds(&d.symbol_boxes(), n).unwrap();
        assert!(b.x1 >= f64::from(end) - 1e-9, "{what}: {b:?}");
    }
    let mut blue = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
    blue.effects = vec![shadow(), copies()];
    let d = doc_with(Document::new(100.0, 100.0), square(AppearanceItem::Stroke(blue)));
    let img = render(&d);
    assert_eq!(img.pixel(50, 20), [0, 255, 0, 255], "the square's stroke shadow");
    assert_eq!(img.pixel(70, 80), [0, 255, 0, 255], "the copy's stroke shadow, 40 pt to the right of its edge");
    assert_eq!(img.pixel(60, 80), [255, 255, 255, 255], "inside the copy's stroke shadow");
}

/// Each copy of a group's or layer's Transform effect draws the drop shadow listed before the
/// effect under itself, of all its members together and scaled with it: two red squares side by
/// side (10..30 together) have one green shadow 20 pt to their right, and their copy scaled 200 %
/// about the center of the squares with their shadow and moved 60 pt down (-10..30 across, 60..100
/// down) has its own 40 pt to its right. The bounds reach as far as the copy's shadow, and no
/// further.
#[test]
fn each_copy_of_a_groups_or_layers_transform_effect_draws_its_own_shadow() {
    let shadow = fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveV": 60, "copies": 1}));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    for layer in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let members: Vec<Arc<Node>> = [Rect::new(10.0, 10.0, 20.0, 30.0), Rect::new(20.0, 10.0, 30.0, 30.0)]
            .into_iter()
            .map(|r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), red.clone())))
            .collect();
        if layer {
            let l = Arc::make_mut(&mut d.layers[0]);
            if let Some(ch) = l.children_mut() {
                *ch = members;
            }
            l.appearance.effects = vec![shadow.clone(), copies.clone()];
        } else {
            let mut g = Node::group(d.alloc_id(), members);
            g.appearance.effects = vec![shadow.clone(), copies.clone()];
            let l = d.layers[0].id;
            d.insert(Some(l), 0, g).unwrap();
        }
        let img = render(&d);
        assert_eq!(img.pixel(20, 20), [255, 0, 0, 255], "layer {layer}: the squares");
        assert_eq!(img.pixel(45, 20), [0, 255, 0, 255], "layer {layer}: the squares' shadow");
        assert_eq!(img.pixel(20, 80), [255, 0, 0, 255], "layer {layer}: the copy");
        assert_eq!(img.pixel(60, 80), [0, 255, 0, 255], "layer {layer}: the copy's shadow, 40 pt to its right");
        assert_eq!(img.pixel(75, 80), [255, 255, 255, 255], "layer {layer}: past the copy's shadow");
        let n = if layer { d.layers[0].clone() } else { d.layers[0].children().unwrap()[0].clone() };
        let b = crate::brush_fx::cull_bounds(&d.symbol_boxes(), &n).unwrap();
        assert!((b.x1 - 70.0).abs() < 1e-9, "layer {layer}: {b:?}");
    }
}

/// Crop Marks listed before a Transform effect that makes copies are drawn around each copy of a
/// path, a group and a layer, and the bounds reach as far as they do: a red square (40..50 across
/// and down) with a green shadow 20 pt to its right has a copy at 200 % (35..55 across) moved 30 pt
/// down (65..85 down). The copy's marks are scaled with it: they start 18 pt off and end 54 pt off,
/// past the page. The shadow beside them is the copy's, 40 pt to its right (75..95 across), and the
/// marks cast none. The effect scales about the center of the square with its shadow, 10 pt to the
/// right of the square's own, so it also moves the copy 10 pt to the right.
#[test]
fn each_copy_of_a_transform_effect_draws_its_own_crop_marks() {
    let effects = vec![
        fx("cropMarks", json!({})),
        fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"})),
        fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveH": 10, "moveV": 30, "copies": 1})),
    ];
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    for kind in ["path", "group", "layer"] {
        let mut d = Document::new(100.0, 100.0);
        let mut square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 50.0, 50.0)), red.clone());
        let l = d.layers[0].id;
        match kind {
            "path" => {
                square.appearance.effects = effects.clone();
                d.insert(Some(l), 0, square).unwrap();
            }
            "group" => {
                let mut g = Node::group(d.alloc_id(), vec![Arc::new(square)]);
                g.appearance.effects = effects.clone();
                d.insert(Some(l), 0, g).unwrap();
            }
            _ => {
                d.insert(Some(l), 0, square).unwrap();
                Arc::make_mut(&mut d.layers[0]).appearance.effects = effects.clone();
            }
        }
        let img = render(&d);
        // A mark is a line 0.3 pt wide on a pixel edge: it tints the pixels on both sides of it.
        let drawn = |x: u32, y: u32| (y - 1..=y).any(|y| img.pixel(x, y) != [255, 255, 255, 255]);
        assert_eq!(img.pixel(45, 80), [255, 0, 0, 255], "{kind}: the copy");
        assert_eq!(img.pixel(85, 75), [0, 255, 0, 255], "{kind}: the copy's shadow, 40 pt to its right");
        assert!(drawn(20, 40), "{kind}: a mark beside the square, 13..31 across");
        assert!(drawn(8, 65), "{kind}: a mark beside the copy, up to 17 across");
        assert!(!drawn(25, 65), "{kind}: nothing between the copy and its mark");
        let n = if kind == "layer" { d.layers[0].clone() } else { d.layers[0].children().unwrap()[0].clone() };
        let free = crate::brush_fx::cull_bounds(&d.symbol_boxes(), &n).unwrap();
        // The copy's marks reach 54 pt past it, below it past the square's.
        assert!((free.y1 - 139.0).abs() < 1.0, "{kind}: {free:?}");
        let held = Renderer::new().bounds_of(&d.symbol_boxes(), &n).unwrap();
        assert!((held.y1 - 139.0).abs() < 1.0, "{kind}: {held:?}");
    }
}

/// The bounds that Object › Rasterize and a Rasterize effect make their image over take in the crop
/// marks on the copies of a path or compound path, as they do for a group: a square 40..50 across
/// and down has a copy 60 pt below it, whose marks end 27 pt past it. A shadow 40 pt to the right
/// listed before the copies counts once: 40 pt on every side of each copy. Marks that are also listed
/// after the copies leave those bounds as they are.
#[test]
fn rasterized_bounds_take_in_the_crop_marks_on_a_paths_copies() {
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = || Node::path(NodeId(900), shapes::rectangle(Rect::new(40.0, 40.0, 50.0, 50.0)), red.clone());
    let shadow = fx("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0, "opacity": 100}));
    let copies = fx("distort.transform", json!({"moveV": 60, "copies": 1}));
    let rasterize = fx("rasterize", json!({"addAround": 0}));
    let mut compound = Node::new(NodeId(901), NodeKind::Compound { children: vec![Arc::new(square())], rule: FillRule::NonZero });
    compound.appearance = square().appearance;
    for (kind, mut n) in [("path", square()), ("compound", compound), ("group", Node::group(NodeId(901), vec![Arc::new(square())]))] {
        for (what, effects, reach) in [
            ("marks", vec![fx("cropMarks", json!({})), copies.clone()], 27.0),
            ("marks and a shadow", vec![fx("cropMarks", json!({})), shadow.clone(), copies.clone()], 40.0),
            ("marks before and after", vec![fx("cropMarks", json!({})), copies.clone(), fx("cropMarks", json!({}))], 27.0),
        ] {
            n.appearance.effects = effects;
            let d = Document::new(300.0, 300.0);
            let held = crate::drawn_bounds(&d, &n).unwrap();
            n.appearance.effects.push(rasterize.clone());
            // The marks after the copies go around the object that Rasterize makes its image of.
            let marked = effects::crop_marks_art(Some(&d), &n);
            let object = marked.as_ref().map_or(&n, |art| &*art.children().unwrap()[0]);
            assert!(!effects::has_outer_crop_marks(object), "{kind}, {what}");
            let image = crate::fx::drawn_bounds(&d.symbol_boxes(), object).unwrap();
            for b in [held, image] {
                let (low, right, bottom) = (40.0 - reach, 50.0 + reach, 110.0 + reach);
                assert!((b.x0 - low).abs() < 1.0 && (b.y0 - low).abs() < 1.0, "{kind}, {what}: {b:?}");
                assert!((b.x1 - right).abs() < 1.0 && (b.y1 - bottom).abs() < 1.0, "{kind}, {what}: {b:?}");
            }
        }
    }
}

/// The copies that a Transform effect makes of the solids of a 3D effect each draw the drop shadow
/// listed before the Transform effect, once: a shadow at half opacity is as dark under the object and
/// under its copy, 50 pt down, as without the copy, whichever of the 3D effect and the shadow is
/// listed first. This holds for a path, a group, a symbol instance and type, each in the top half of
/// the page with its shadow, and in the art written for export.
#[test]
fn the_shadow_of_a_copied_solid_is_drawn_once() {
    let solid = || fx("threeD.extrude", json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0}));
    let shadow = || fx("stylize.dropShadow", json!({"x": 40, "y": 0, "blur": 0, "opacity": 50, "mode": "normal", "color": "#000000"}));
    let copied = || fx("distort.transform", json!({"moveV": 50, "copies": 1}));
    let square = |id: u64, r: Rect| Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let path = square(0, Rect::new(10.0, 15.0, 30.0, 35.0));
    let members = [Rect::new(10.0, 15.0, 20.0, 35.0), Rect::new(20.0, 15.0, 30.0, 35.0)];
    let group = Node::group(NodeId(0), members.into_iter().zip(501u64..).map(|(r, id)| Arc::new(square(id, r))).collect());
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((20.0, 25.0)) });
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 35.0), "II", style))));
    for (what, n) in [("a path", path), ("a group", group), ("an instance", instance), ("type", text)] {
        let made = |effects: Vec<Effect>| {
            let mut d = Document::new(100.0, 100.0);
            d.raise_next_id(1000);
            let art = square(500, Rect::new(-10.0, -10.0, 10.0, 10.0));
            d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
            let mut n = n.clone();
            n.appearance.effects = effects;
            doc_with(d, n)
        };
        for solid_first in [true, false] {
            let what = format!("{what}, the solid first {solid_first}");
            let two = if solid_first { [solid(), shadow()] } else { [shadow(), solid()] };
            let alone = render(&made(two.to_vec()));
            let with_copy = made(two.into_iter().chain([copied()]).collect());
            let (canvas, exported) = (render(&with_copy), render(&vectorcraft_effects::bake_document(&with_copy).unwrap()));
            let mut shaded = 0;
            for (x, y) in (0..50).flat_map(|y| (0..100).map(move |x| (x, y))) {
                let want = alone.pixel(x, y);
                // Half black on the white page, inside the shadow.
                shaded += usize::from((120..=136).contains(&want[0]));
                for (drawn, img) in [("the canvas", &canvas), ("the export", &exported)] {
                    for down in [0, 50] {
                        let got = img.pixel(x, y + down);
                        // A second shadow would be 64 levels darker; the edges of type can differ by less.
                        assert!(got[0].abs_diff(want[0]) <= 32, "{what}, {drawn} at {x}, {}: {got:?}, not {want:?}", y + down);
                    }
                }
            }
            assert!(shaded >= 20, "{what}: {shaded} pixels in the shadow alone");
        }
    }
}

/// The outline that Rasterize clips to and the outlines a drag draws take in the copies that are
/// drawn: the crop marks on copies count against the limit on copied art and are no part of the
/// outline. A path of 1,000 corners has more copies without its marks.
#[test]
fn outlines_take_in_as_many_copies_with_crop_marks_as_are_drawn() {
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let corners = (0..1000).map(|i| craft_geom::Anchor::corner(Point::new(f64::from(i), if i % 2 == 0 { 0.0 } else { 20.0 }))).collect();
    let mut n = Node::path(NodeId(902), craft_geom::PathData::single(craft_geom::SubPath::new(corners, true)), red);
    n.appearance.effects = vec![fx("cropMarks", json!({})), fx("distort.transform", json!({"moveV": 50, "copies": 5000}))];
    let d = Document::new(300.0, 300.0);
    let art = effects::reshape(Some(&d), &n, None).unwrap();
    let want = effects::without_carried_marks(&art).geometric_bounds().unwrap();
    let marked = art.geometric_bounds().unwrap();
    assert!(marked.y1 > want.y1 + 1.0, "{marked:?}, {want:?}");
    let outlines = crate::drawn_outlines(&d, [&n], usize::MAX).unwrap();
    let got = outlines.iter().map(Shape::bounding_box).reduce(|a, b| a.union(b)).unwrap();
    assert!((got.y1 - want.y1).abs() < 1e-6 && (got.y0 - want.y0).abs() < 1e-6, "{got:?}, not {want:?}");
}

/// Fit to Artwork Bounds leaves out the crop marks that the copies of a layer with a Pathfinder
/// effect carry: a square 40..50 across and down, with a copy 60 pt below it.
#[test]
fn artwork_bounds_leave_out_the_crop_marks_on_a_layers_copies() {
    let mut d = Document::new(300.0, 300.0);
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 50.0, 50.0)), red);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, square).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects =
        vec![fx("pathfinder.add", json!({})), fx("cropMarks", json!({})), fx("distort.transform", json!({"moveV": 60, "copies": 1}))];
    let page = Rect::new(0.0, 0.0, 300.0, 300.0);
    for b in [crate::encode::art_bounds_on(&d, page).unwrap(), Renderer::new().art_bounds_on(&d, page).unwrap()] {
        assert!((b.x0 - 40.0).abs() < 1e-6 && (b.y0 - 40.0).abs() < 1e-6, "{b:?}");
        assert!((b.x1 - 50.0).abs() < 1e-6 && (b.y1 - 110.0).abs() < 1e-6, "{b:?}");
    }
}

/// Each copy of the Transform effect of a group, an image or a symbol instance draws the drop shadow
/// of the object's own fill, scaled with it. The group's red fill paints the square (10..30) with
/// its green shadow 20 pt to its right, and its copy scaled 200 % and moved 60 pt down (0..40 across,
/// 60..100 down) has its own 40 pt to its right. The image's fill, in the shape of its frame
/// (20..50), has its shadow 10 pt to its right, and its copy scaled 50 % and moved 40 pt down
/// (27.5..42.5 across) has its own 5 pt to its right. The instance's square (40..60) has its
/// shadow 10 pt to its right, and its copy scaled 150 % and moved 30 pt down (35..65 across) has its
/// own 15 pt to its right. The bounds reach as far as the shadows.
#[test]
fn each_copy_of_a_containers_or_placed_objects_transform_draws_its_fills_shadow() {
    let shadow = |x: f64| fx("stylize.dropShadow", json!({"x": x, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = |scale: f64, v: f64| fx("distort.transform", json!({"scaleH": scale, "scaleV": scale, "moveV": v, "copies": 1}));
    let red = |effects: Vec<Effect>| {
        let mut f = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        f.effects = effects;
        AppearanceItem::Fill(f)
    };
    let with_fill = |mut d: Document, fill: AppearanceItem| {
        let l = Arc::make_mut(&mut d.layers[0]);
        if let Some(n) = l.children_mut().and_then(|ch| ch.first_mut()) {
            Arc::make_mut(n).appearance.items.push(fill);
        }
        d
    };
    let mut d = Document::new(100.0, 100.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default());
    let mut g = Node::group(NodeId(0), vec![Arc::new(square)]);
    g.appearance.effects = vec![copies(200.0, 60.0)];
    let group = with_fill(doc_with(d, g), red(vec![shadow(20.0)]));
    let frame = fx("convertToShape.rectangle", json!({"relative": true, "extraW": 0, "extraH": 0}));
    let image = with_fill(image_doc(vec![copies(50.0, 40.0)]), red(vec![frame, shadow(10.0)]));
    let instance = with_fill(symbol_doc(vec![copies(150.0, 30.0)]), red(vec![shadow(10.0)]));
    let green = [0, 255, 0, 255];
    let white = [255, 255, 255, 255];
    // The object's shadow, its copy's shadow, past the copy's shadow, and where the shadows end.
    let cases = [
        ("group", group, (45, 20), (70, 80), (85, 80), 80.0),
        ("image", image, (55, 35), (45, 75), (50, 75), 60.0),
        ("instance", instance, (65, 50), (77, 80), (85, 80), 80.0),
    ];
    for (what, d, original, copy, past, end) in cases {
        let img = render(&d);
        assert_eq!(img.pixel(original.0, original.1), green, "{what}: the object's shadow");
        assert_eq!(img.pixel(copy.0, copy.1), green, "{what}: the copy's shadow");
        assert_eq!(img.pixel(past.0, past.1), white, "{what}: past the copy's shadow");
        let n = &d.layers[0].children().unwrap()[0];
        let b = crate::brush_fx::cull_bounds(&d.symbol_boxes(), n).unwrap();
        assert!(b.x1 >= end - 1e-9, "{what}: {b:?}");
    }
}

/// A group's drop shadow is cast by all the brush art of its members: a line with a 5 pt stroke that
/// a 3 pt round brush draws 15 pt wide (12.5..27.5 down) has a shadow as wide 40 pt below it.
#[test]
fn a_groups_shadow_is_cast_by_the_whole_width_of_its_members_brush_art() {
    let mut d = Document::new(100.0, 100.0);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 5.0);
    ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = Node::path(d.alloc_id(), shapes::line(Point::new(20.0, 20.0), Point::new(80.0, 20.0)), ap);
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(line)]);
    g.appearance.effects = vec![fx("stylize.dropShadow", json!({"x": 0, "y": 40, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}))];
    let img = render(&doc_with(d, g));
    for y in [14, 25] {
        assert_eq!(img.pixel(50, y), [255, 0, 0, 255], "the brush art at {y}");
        assert_eq!(img.pixel(50, y + 40), [0, 255, 0, 255], "its shadow at {}", y + 40);
    }
    for y in [50, 70] {
        assert_eq!(img.pixel(50, y), [255, 255, 255, 255], "past the shadow at {y}");
    }
}

/// Each copy of the area that a compound shape or a Pathfinder effect makes draws the drop shadow
/// listed before the Transform effect under itself: red squares 10..30 and 20..40 across intersect
/// in 20..30, whose green shadow is 20 pt to its right, and the copy scaled 200 % about the center
/// of the intersection with its shadow and moved 60 pt down (5..25 across, 60..100 down) has its own
/// 40 pt to its right. The bounds reach as far as the copy's shadow, and no further.
#[test]
fn each_copy_of_an_intersection_draws_its_own_shadow() {
    let shadow = fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveV": 60, "copies": 1}));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    for compound in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let members: Vec<Arc<Node>> = [10.0, 20.0]
            .into_iter()
            .map(|x| {
                let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), red.clone());
                if compound {
                    n.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Intersect;
                }
                Arc::new(n)
            })
            .collect();
        let mut g = Node::group(d.alloc_id(), members);
        if compound {
            g.extras_mut().compound_shape = true;
            g.appearance.items = red.items.clone();
        } else {
            g.appearance.effects.push(fx("pathfinder.intersect", json!({})));
        }
        g.appearance.effects.extend([shadow.clone(), copies.clone()]);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, g).unwrap();
        let img = render(&d);
        assert_eq!(img.pixel(25, 20), [255, 0, 0, 255], "compound {compound}: the intersection");
        assert_eq!(img.pixel(15, 20), [255, 255, 255, 255], "compound {compound}: outside the intersection");
        assert_eq!(img.pixel(45, 20), [0, 255, 0, 255], "compound {compound}: its shadow");
        assert_eq!(img.pixel(15, 80), [255, 0, 0, 255], "compound {compound}: the copy");
        assert_eq!(img.pixel(30, 80), [255, 255, 255, 255], "compound {compound}: between the copy and its shadow");
        assert_eq!(img.pixel(55, 80), [0, 255, 0, 255], "compound {compound}: the copy's shadow, 40 pt to its right");
        assert_eq!(img.pixel(75, 80), [255, 255, 255, 255], "compound {compound}: past the copy's shadow");
        let n = &d.layers[0].children().unwrap()[0];
        let b = crate::brush_fx::cull_bounds(&d.symbol_boxes(), n).unwrap();
        assert!((b.x1 - 65.0).abs() < 0.1, "compound {compound}: {b:?}");
        let b = crate::drawn_bounds(&d, n).unwrap();
        assert!((64.9..70.0).contains(&b.x1), "compound {compound}: the shadow's reach is added once: {b:?}");
    }
}

/// Each copy of a group's Transform effect draws the drop shadow listed before the effect under
/// itself, of the shape that the group's own fill makes with its own Offset Path. The red square
/// (14..26) lies on the group's blue fill, which reaches 4 pt past it (10..30) and casts its green
/// shadow 20 pt to its right. The copy scaled 200 % and moved 60 pt down (8..32 across, 68..92 down)
/// lies on a fill that reaches 4 pt past it (4..36 across), whose shadow is 40 pt to its right. The
/// copies and the fill are in the same places without the shadow, and the bounds reach as far as
/// the copy's fill, or its shadow, and no further. The effect scales about the center of the art with
/// its shadow, 10 pt to the right of the center without it, so it moves the copy 10 pt back.
#[test]
fn each_copy_draws_the_shadow_of_its_groups_own_offset_fill() {
    let shadow = fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut blue = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    blue.effects = vec![fx("path.offsetPath", json!({"offset": 4}))];
    for shadowed in [true, false] {
        let back = if shadowed { 10 } else { 0 };
        let copies = fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveH": back, "moveV": 60, "copies": 1}));
        let mut d = Document::new(100.0, 100.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(14.0, 14.0, 26.0, 26.0)), red.clone());
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(square)]);
        g.appearance.items = vec![AppearanceItem::Fill(blue.clone())];
        g.appearance.set_contents_at(1);
        g.appearance.effects = shadowed.then(|| shadow.clone()).into_iter().chain([copies]).collect();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, g).unwrap();
        let img = render(&d);
        let white = [255, 255, 255, 255];
        let green = if shadowed { [0, 255, 0, 255] } else { white };
        assert_eq!(img.pixel(20, 20), [255, 0, 0, 255], "shadowed {shadowed}: the square");
        assert_eq!(img.pixel(12, 20), [0, 0, 255, 255], "shadowed {shadowed}: the fill past the square");
        assert_eq!(img.pixel(45, 20), green, "shadowed {shadowed}: the fill's shadow");
        assert_eq!(img.pixel(20, 80), [255, 0, 0, 255], "shadowed {shadowed}: the copy");
        assert_eq!(img.pixel(6, 80), [0, 0, 255, 255], "shadowed {shadowed}: the fill past the copy");
        assert_eq!(img.pixel(40, 80), white, "shadowed {shadowed}: between the copy's fill and its shadow");
        assert_eq!(img.pixel(74, 80), green, "shadowed {shadowed}: the copy's shadow, 40 pt to its right");
        assert_eq!(img.pixel(82, 80), white, "shadowed {shadowed}: past the copy's shadow");
        let n = &d.layers[0].children().unwrap()[0];
        let right = if shadowed { 76.0 } else { 36.0 };
        for (what, b) in [
            ("on the canvas", crate::brush_fx::cull_bounds(&d.symbol_boxes(), n)),
            ("drawn", crate::drawn_bounds(&d, n)),
            ("exported", crate::encode::drawn_bounds(&d.symbol_boxes(), n)),
        ] {
            let b = b.unwrap();
            assert!((right - 0.1..right + 5.0).contains(&b.x1) && b.y1 >= 95.9, "shadowed {shadowed}, {what}: {b:?}");
        }
    }
}

/// The canvas and the bounds place a shadow listed after a group's copies where the art's effects
/// do when the Transform effect after it is left out. The group draws a column 10..21 across and
/// 10..70 down in 6 copies, each with 1,000 copies of its own fill, and a green shadow 60 pt to the
/// right of them all. Zig Zag passes the effect budget and takes one of the 8 trials, and seven moves
/// by 0 take the others, so the last effect, scaling to 10%, never runs. Following it, the shadow
/// would lie 6 pt to the right. A color adjustment and a Pathfinder effect listed after the copies,
/// which the drawn art does not carry, leave the shadow where it is.
#[test]
fn a_shadow_after_the_copies_is_drawn_without_a_transform_left_out_of_them() {
    let transform = |params: Value| fx("distort.transform", params);
    let shadow = |x: f64| fx("stylize.dropShadow", json!({"x": x, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    for also in [None, Some("adjust.levels"), Some("pathfinder.add")] {
        let mut effects = vec![
            shadow(1.0),
            transform(json!({"moveV": 10, "copies": 5})),
            shadow(60.0),
            fx("distort.zigZag", json!({"size": 1, "ridges": 100, "points": "corner"})),
        ];
        effects.extend(std::iter::repeat_with(|| transform(json!({"moveH": 0}))).take(7));
        effects.push(transform(json!({"scaleH": 10, "scaleV": 10})));
        effects.extend(also.map(|id| fx(id, json!({}))));
        let mut blue = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        blue.effects = vec![transform(json!({"moveH": 0.001, "copies": 1000}))];
        let mut d = Document::new(100.0, 100.0);
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), red);
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(square)]);
        g.appearance.items = vec![AppearanceItem::Fill(blue)];
        g.appearance.effects = effects;
        let l = d.layers[0].id;
        d.insert(Some(l), 0, g).unwrap();
        let img = render(&d);
        assert_eq!(img.pixel(75, 40), [0, 255, 0, 255], "the shadow, 60 pt to the right, {also:?}");
        assert_eq!(img.pixel(25, 40), [255, 255, 255, 255], "nothing 6 pt to the right, {also:?}");
        let n = &d.layers[0].children().unwrap()[0];
        for (what, b) in [
            ("on the canvas", crate::brush_fx::cull_bounds(&d.symbol_boxes(), n)),
            ("drawn", crate::drawn_bounds(&d, n)),
            ("exported", crate::encode::drawn_bounds(&d.symbol_boxes(), n)),
        ] {
            let b = b.unwrap();
            assert!((81.9..90.0).contains(&b.x1), "{what}, {also:?}: {b:?}");
        }
    }
}

/// Each copy of a Shaper group's Transform effect draws the drop shadow listed before the effect
/// under itself, and its original shapes draw nothing: two red faces side by side (10..30 together)
/// have one green shadow 20 pt to their right, and their copy scaled 200 % about the center of the
/// faces with their shadow and moved 60 pt down (-10..30 across, 60..100 down) has its own 40 pt to
/// its right. Without the shadow, the copy is scaled about the center of the faces (0..40 across).
/// The bounds take in the lowest copy and leave out the original shape, 60..90 across, with the
/// shadow and without it.
#[test]
fn each_copy_of_a_shaper_group_draws_its_own_shadow() {
    let shadow = fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveV": 60, "copies": 1}));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    for shadowed in [true, false] {
        let mut d = Document::new(100.0, 100.0);
        let mut bar = |x0: f64, x1: f64| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x0, 10.0, x1, 30.0)), red.clone()));
        let (original, left, right) = (bar(60.0, 90.0), bar(10.0, 20.0), bar(20.0, 30.0));
        let mut sources = Node::group(d.alloc_id(), vec![original]);
        sources.opacity = 0.0;
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(sources), left, right]);
        g.extras_mut().shaper = Some(Box::default());
        g.appearance.effects = shadowed.then(|| shadow.clone()).into_iter().chain([copies.clone()]).collect();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, g).unwrap();
        let img = render(&d);
        let green = if shadowed { [0, 255, 0, 255] } else { [255, 255, 255, 255] };
        assert_eq!(img.pixel(20, 20), [255, 0, 0, 255], "shadowed {shadowed}: the faces");
        assert_eq!(img.pixel(45, 20), green, "shadowed {shadowed}: the faces' shadow");
        assert_eq!(img.pixel(75, 20), [255, 255, 255, 255], "shadowed {shadowed}: the original shape");
        assert_eq!(img.pixel(20, 80), [255, 0, 0, 255], "shadowed {shadowed}: the copy");
        let right_end = if shadowed { green } else { [255, 0, 0, 255] };
        assert_eq!(img.pixel(35, 80), right_end, "shadowed {shadowed}: the copy is scaled about the faces with their shadow");
        assert_eq!(img.pixel(60, 80), green, "shadowed {shadowed}: the copy's shadow, 40 pt to its right");
        assert_eq!(img.pixel(75, 80), [255, 255, 255, 255], "shadowed {shadowed}: past the copy's shadow");
        let n = &d.layers[0].children().unwrap()[0];
        let right = if shadowed { 70.0 } else { 40.0 };
        for (what, b) in [
            ("on the canvas", crate::brush_fx::cull_bounds(&d.symbol_boxes(), n)),
            ("drawn", crate::drawn_bounds(&d, n)),
            ("exported", crate::encode::drawn_bounds(&d.symbol_boxes(), n)),
        ] {
            let b = b.unwrap();
            assert!((right - 0.1..right + 5.0).contains(&b.x1) && b.y1 >= 99.9, "shadowed {shadowed}, {what}: {b:?}");
        }
    }
}

/// The original shapes of a Shaper group paint nothing, so an effect around the group or around a group that
/// holds it is measured from the faces: as far as the same faces reach in a plain group.
#[test]
fn an_effect_on_a_shaper_group_is_measured_without_its_original_shapes() {
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    for (what, effect) in [
        ("Drop Shadow", fx("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}))),
        ("Gaussian Blur", fx("blur.gaussian", json!({"radius": 2}))),
        ("Rasterize", fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72}))),
    ] {
        for nested in [false, true] {
            let mut d = Document::new(1000.0, 100.0);
            let mut bar = |x0: f64, x1: f64| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x0, 10.0, x1, 30.0)), red.clone()));
            let (original, face) = (bar(600.0, 900.0), bar(10.0, 30.0));
            let mut shaper = Node::group(d.alloc_id(), vec![original, face.clone()]);
            shaper.extras_mut().shaper = Some(Box::default());
            let plain = Node::group(d.alloc_id(), vec![face]);
            let [shaper, plain] = [shaper, plain].map(|n| {
                let mut n = if nested { Node::group(d.alloc_id(), vec![Arc::new(n)]) } else { n };
                n.appearance.effects.push(effect.clone());
                Arc::new(n)
            });
            let symbols = d.symbol_boxes();
            for (measure, got, want) in [
                ("effect bounds", crate::bounds::effect_bounds(&symbols, &shaper), crate::bounds::effect_bounds(&symbols, &plain)),
                ("a renderer's effect bounds", Renderer::new().effect_bounds(&symbols, &shaper), Renderer::new().effect_bounds(&symbols, &plain)),
                ("export bounds", crate::encode::drawn_bounds(&symbols, &shaper), crate::encode::drawn_bounds(&symbols, &plain)),
            ] {
                let what = format!("{what}, nested {nested}, {measure}");
                let (got, want) = (got.unwrap(), want.unwrap());
                assert!(want.x1 < 200.0, "{what}: the plain group ends near its bar, {want:?}");
                let apart = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
                assert!(apart.iter().map(|d| d.abs()).fold(0.0, f64::max) < 1e-6, "{what}: {got:?}, want {want:?}");
            }
        }
    }
}

/// Each copy of an image's Transform effect draws the drop shadow listed before the effect under
/// itself, scaled with it: the red image (20..50) has its green shadow 10 pt to its right, and its
/// copy scaled 50 % about the center of the image with its shadow and moved 40 pt down (30..45
/// across, 67.5..82.5 down) has its own 5 pt to its right.
#[test]
fn each_copy_of_an_images_transform_effect_draws_its_own_shadow() {
    let shadow = fx("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"scaleH": 50, "scaleV": 50, "moveV": 40, "copies": 1}));
    let img = render(&image_doc(vec![shadow, copies]));
    assert_eq!(img.pixel(35, 35), [255, 0, 0, 255], "the image");
    assert_eq!(img.pixel(55, 35), [0, 255, 0, 255], "the image's shadow");
    assert_eq!(img.pixel(35, 75), [255, 0, 0, 255], "the copy");
    assert_eq!(img.pixel(47, 75), [0, 255, 0, 255], "the copy's shadow, 5 pt to its right");
    assert_eq!(img.pixel(52, 75), [255, 255, 255, 255], "past the copy's shadow");
}

/// Each copy of the Transform effect of a blend, envelope, repeat, Intertwine group or gradient mesh
/// draws the drop shadow listed before the effect under itself, as in the plain group the object
/// expands to: the green shadow of the black square (20..40 across) falls 10 pt to its right on the
/// copy 15 pt to the right (35..55), whose own shadow shows past the copy.
#[test]
fn each_copy_of_a_live_objects_transform_effect_draws_its_own_shadow() {
    use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
    let shadow = fx("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"moveH": 15, "copies": 1}));
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0));
    let mesh = GradientMesh::for_path(&square, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
    let mesh = Node::new(NodeId(500), NodeKind::Mesh(mesh));
    for (name, live) in live_squares().into_iter().chain([("mesh", mesh)]) {
        let group = effects::expanded_live_group(None, &live);
        for (what, mut n) in [("live", live), ("expanded", group)] {
            n.appearance.effects = vec![shadow.clone(), copies.clone()];
            let d = doc_with(Document::new(100.0, 100.0), n);
            let img = render(&d);
            assert_eq!(img.pixel(30, 30), [0, 0, 0, 255], "{name}, {what}: the object");
            assert_eq!(img.pixel(45, 30), [0, 255, 0, 255], "{name}, {what}: the object's shadow, on the copy");
            assert_eq!(img.pixel(50, 30), [0, 0, 0, 255], "{name}, {what}: the copy, past that shadow");
            assert_eq!(img.pixel(60, 30), [0, 255, 0, 255], "{name}, {what}: the copy's shadow");
            assert_eq!(img.pixel(70, 30), [255, 255, 255, 255], "{name}, {what}: past the copy's shadow");
        }
    }
}

/// Each copy of a symbol instance's Transform effect draws the drop shadow listed before the effect
/// under itself, scaled with it: the black square (40..60) has its green shadow 10 pt to its right,
/// and its copy scaled 150 % about the center of the square with its shadow and moved 30 pt down
/// (32.5..62.5 across, 65..95 down) has its own 15 pt to its right. The bounds reach as far as the
/// copy's shadow, and as far as a shadow listed after the Transform effect paints below all of
/// them.
#[test]
fn each_copy_of_a_symbol_instances_transform_effect_draws_its_own_shadow() {
    let shadow = fx("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"scaleH": 150, "scaleV": 150, "moveV": 30, "copies": 1}));
    let below = fx("stylize.dropShadow", json!({"x": 0, "y": 20, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"}));
    let d = symbol_doc(vec![shadow.clone(), copies.clone(), below]);
    let n = &d.layers[0].children().unwrap()[0];
    let b = crate::brush_fx::cull_bounds(&d.symbol_boxes(), n).unwrap();
    assert!(b.x1 >= 77.5 - 1e-9 && b.y1 >= 115.0 - 1e-9, "{b:?}");
    let d = symbol_doc(vec![shadow, copies]);
    let img = render(&d);
    assert_eq!(img.pixel(50, 50), [0, 0, 0, 255], "the instance");
    assert_eq!(img.pixel(65, 50), [0, 255, 0, 255], "the instance's shadow");
    assert_eq!(img.pixel(50, 80), [0, 0, 0, 255], "the copy");
    assert_eq!(img.pixel(74, 80), [0, 255, 0, 255], "the copy's shadow, 15 pt to its right");
    assert_eq!(img.pixel(80, 80), [255, 255, 255, 255], "past the copy's shadow");
    let n = &d.layers[0].children().unwrap()[0];
    let b = crate::brush_fx::cull_bounds(&d.symbol_boxes(), n).unwrap();
    assert!(b.x1 >= 77.5 - 1e-9, "{b:?}");
}

/// Art on the side of a revolved shape is cut at every face. A white ring on a blue side shows
/// the side through its hole, with none of the cut lines, and none of the side through its solid
/// part, where the seam of each face lies over the art on the face before.
#[test]
fn a_ring_on_a_revolved_side_is_solid_with_a_clear_hole() {
    // The side narrows toward its middle, so its faces are cut across as well as down.
    let profile = craft_geom::BezPath::from_svg("M50 5L95 5C88 25 85 40 85 50C85 60 88 75 95 95L50 95").unwrap();
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let mut n = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&profile), blue);
    // A 40 × 40 square around a 20 × 20 hole.
    let ring = craft_geom::BezPath::from_svg("M0 0L40 0L40 40L0 40Z M10 10L10 30L30 30L30 10Z").unwrap();
    let ring = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&ring), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    let straight = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0});
    let with = |extra: Value| {
        let mut p = straight.clone();
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    for (effect, params) in [
        ("threeD.classicRevolve", with(json!({"surface": "none", "mapArt": [{"surface": 1, "symbol": "Ring"}]}))),
        ("threeD.revolve", with(json!({"shade": false, "graphics": [{"symbol": "Ring"}]}))),
    ] {
        let mut bare = params.clone();
        bare.as_object_mut().unwrap().retain(|key, _| key != "mapArt" && key != "graphics");
        let [d, bare] = [params, bare].map(|params| {
            n.appearance.effects = vec![fx(effect, params)];
            let mut d = Document::new(100.0, 100.0);
            d.symbols.push(Symbol { dynamic: false, name: "Ring".into(), art: Arc::new(ring.clone()) });
            doc_with(d, n.clone())
        });
        for scale in [1u32, 4] {
            let options = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let draw = |d: &Document| Renderer::new().render(d, 100 * scale, 100 * scale, Affine::scale(f64::from(scale)), &options);
            let (img, bare) = (draw(&d), draw(&bare));
            let over = |x: std::ops::Range<u32>| {
                (44 * scale..56 * scale)
                    .flat_map(move |y| (x.start * scale..x.end * scale).map(move |x| (x, y)))
                    .map(|(x, y)| (x, y, img.pixel(x, y)))
                    .collect::<Vec<_>>()
            };
            // The hole is 35 · sin(10 / 35), nearly 10, to each side of the middle. It shows the side
            // as it is without the ring, where the seams of the faces let at most a trace of the
            // background through.
            for (x, y, p) in over(43..57) {
                assert_eq!(p, bare.pixel(x, y), "{effect} at {scale}x: the hole at {x}, {y}");
                assert!(p[0] <= 1 && p[1] <= 1 && p[2] == 255, "{effect} at {scale}x: the side at {x}, {y} is {p:?}");
            }
            // The left side of the ring is 10 to 19 from the middle.
            for (x, y, p) in over(33..38) {
                assert!(p[0] >= 225, "{effect} at {scale}x: the ring at {x}, {y} is {p:?}");
            }
        }
    }
}

/// Solid art on a rounded bevel covers the seams between its curved bands.
#[test]
fn solid_art_on_a_rounded_bevel_covers_its_curved_seams() {
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut n = Node::path(NodeId(0), shapes::ellipse(Rect::new(26.0, 26.0, 74.0, 74.0)), blue);
    n.appearance.effects.push(fx(
        "threeD.classicExtrude",
        json!({
            "rotationX": 0, "rotationY": 0, "rotationZ": 0, "depth": 20,
            "bevel": "rounded", "bevelHeight": 20, "surface": "none",
            "mapArt": [{"surface": 3, "symbol": "Red"}]
        }),
    ));
    let mut d = Document::new(100.0, 100.0);
    let symbol = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 80.0)), red);
    d.symbols.push(Symbol { dynamic: false, name: "Red".into(), art: Arc::new(symbol) });
    let d = doc_with(d, n);
    let scale = 4;
    let options = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = Renderer::new().render(&d, 100 * scale, 100 * scale, Affine::scale(f64::from(scale)), &options);
    // The bevel runs from radius 24 to 44. This patch crosses several bands at radii about 28 to 40.
    // Less red there is the surface showing through, and more green is the background.
    let patch = (12 * scale..23 * scale).flat_map(|y| (58 * scale..61 * scale).map(move |x| (x, y)));
    let bad: Vec<_> = patch.map(|(x, y)| (x, y, img.pixel(x, y))).filter(|(_, _, p)| p[0] < 225 || p[1] >= 30 || p[2] >= 30).collect();
    assert!(bad.is_empty(), "{} pixels on the bevel are not the red art: {:?}", bad.len(), &bad[..bad.len().min(8)]);
}

/// How far the next wall of [`around_a_corner`] is turned from the viewer.
const TURN: f64 = 6.0;

/// 3 × 1 pt around a corner of a blue box at 20 pixels to the point: the right corner with `side` 1 and
/// the left one with -1. The walls beside it are 100 wide, and the next wall is seen at a tenth of its
/// width. A plate of the given width, height and paint lies on both, its middle `at` past the corner.
/// Returns how far past the corner each pixel's middle is, with its color.
fn around_a_corner((width, height, paint): (f64, f64, Paint), side: f64, at: f64) -> Vec<(f64, [u8; 4])> {
    let filled = |r: Rect, paint: Paint| Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0));
    let mut n = filled(Rect::new(50.0, 50.0, 150.0, 150.0), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    n.appearance.effects.push(fx(
        "threeD.extrude",
        json!({
            "rotationX": -90, "rotationY": -side * TURN, "rotationZ": 0, "depth": 100, "shade": false,
            "graphics": [{"symbol": "Plate", "face": "side", "x": side * (50.0 + at)}]
        }),
    ));
    let mut d = Document::new(200.0, 200.0);
    let plate = filled(Rect::new(0.0, 0.0, width, height), paint);
    d.symbols.push(Symbol { dynamic: false, name: "Plate".into(), art: Arc::new(plate) });
    let d = doc_with(d, n);
    // The corner is 50 along the wall from the middle of the box, turned with it.
    let (sin, cos) = TURN.to_radians().sin_cos();
    let (left, top) = (100.0 + side * 50.0 * (cos - sin) - 1.5, 99.5);
    let options = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = Renderer::new().render(&d, 60, 20, Affine::scale(20.0) * Affine::translate((-left, -top)), &options);
    let past = |x: u32| side * ((f64::from(x) + 0.5) / 20.0 - 1.5);
    (0..20).flat_map(|y| (0..60).map(move |x| (x, y))).map(|(x, y)| (past(x), img.pixel(x, y))).collect()
}

/// Is a channel of `color` more than 8 levels from `want`?
fn off_color(color: [u8; 4], want: [u8; 3]) -> bool {
    color.iter().zip(want).any(|(have, want)| have.abs_diff(want) > 8)
}

/// Solid art on the side of a box that goes on past a corner ends at its place on the next wall, and
/// covers the corner: no line of the surface shows there.
#[test]
fn solid_art_past_a_corner_ends_at_its_place_and_covers_the_corner() {
    for (side, end) in [-1.0, 1.0].into_iter().flat_map(|side| [0.5, 0.85, 2.0, 12.0].map(|end| (side, end))) {
        let pixels = around_a_corner((90.0, 90.0, Paint::solid(Color::rgb(1.0, 0.0, 0.0))), side, end - 45.0);
        let seen = end * TURN.to_radians().sin();
        // A pixel on the end shows some of both. The art is red and the box blue.
        let off = |past: f64, color| (past - seen).abs() > 0.05 && off_color(color, if past < seen { [255, 0, 0] } else { [0, 0, 255] });
        let bad: Vec<_> = pixels.into_iter().filter(|&(past, color)| off(past, color)).collect();
        assert!(bad.is_empty(), "side {side}, art to {end} past the corner: {} pixels off, first {:?}", bad.len(), bad.first());
    }
}

/// A gradient that turns from red to green past a corner of a box does so at its place on the next wall.
#[test]
fn a_gradient_past_a_corner_changes_color_at_its_place() {
    let (red, green) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0));
    let stops = [(0.0, red), (0.5, red), (0.5, green), (1.0, green)].map(|(at, color)| GradientStop::new(at, color));
    for (side, change) in [-1.0, 1.0].into_iter().flat_map(|side| [0.5, 2.0, 5.0].map(|change| (side, change))) {
        // The plate covers both walls at the corner, and no edge of it is near them.
        let (width, height) = (400.0, 240.0);
        let mut gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()));
        gradient.pin(Rect::new(0.0, 0.0, width, height));
        let pixels = around_a_corner((width, height, Paint::Gradient(Box::new(gradient))), side, change);
        let seen = change * TURN.to_radians().sin();
        // The gradient runs from left to right, so the left side of the page is red.
        let want = |past: f64| if side * (past - seen) < 0.0 { [255, 0, 0] } else { [0, 255, 0] };
        let off = |past: f64, color| (past - seen).abs() > 0.07 && off_color(color, want(past));
        let bad: Vec<_> = pixels.into_iter().filter(|&(past, color)| off(past, color)).collect();
        assert!(bad.is_empty(), "side {side}, a change {change} past the corner: {} pixels off, first {:?}", bad.len(), bad.first());
    }
}

/// Translucent art on the round side of a solid is one color all over: no line shows where two faces meet.
/// That holds for art in one color and in a gradient with clear stops, on both kinds of Extrude & Bevel.
#[test]
fn translucent_art_on_a_round_side_shows_no_lines_between_the_faces() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let clear = |at: f32| {
        let mut stop = GradientStop::new(at, red);
        stop.opacity = 0.5;
        stop
    };
    let fade = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    let all_sides: Vec<Value> = (3..=6).map(|k| json!({"surface": k, "symbol": "Plate", "scaleX": 200})).collect();
    let on_side = json!({"graphics": [{"symbol": "Plate", "face": "side"}], "shade": false});
    let on_walls = json!({"mapArt": all_sides, "surface": "none"});
    for (paint, opacity) in [(Paint::solid(red), 0.5), (fade, 1.0)] {
        for (id, params) in [("threeD.extrude", &on_side), ("threeD.classicExtrude", &on_walls)] {
            let what = format!("{id}, opacity {opacity}");
            let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
            let mut n = Node::path(NodeId(0), shapes::ellipse(Rect::new(50.0, 50.0, 150.0, 150.0)), blue);
            let mut view = json!({"rotationX": -90, "rotationY": 0, "rotationZ": 0, "depth": 100});
            view.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
            n.appearance.effects.push(fx(id, view));
            let mut d = Document::new(200.0, 200.0);
            let mut plate =
                Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 240.0)), Appearance::basic(paint.clone(), Paint::None, 0.0));
            plate.appearance.fill_mut().unwrap().opacity = opacity;
            d.symbols.push(Symbol { dynamic: false, name: "Plate".into(), art: Arc::new(plate) });
            let options = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            // From 60 to 95 across the side, which reaches from 50 to 150, between two anchors of the outline.
            let img = Renderer::new().render(&doc_with(d, n), 280, 80, Affine::scale(8.0) * Affine::translate((-60.0, -95.0)), &options);
            let pixels: Vec<[u8; 4]> = (0..80).flat_map(|y| (0..280).map(move |x| (x, y))).map(|(x, y)| img.pixel(x, y)).collect();
            let want = pixels[40 * 280 + 140];
            assert!(want[0] > 90 && want[2] > 90 && want[1] < 20, "{what}: the red art over the blue side is {want:?}");
            let lines = pixels.iter().filter(|color| color.iter().zip(want).any(|(have, want)| have.abs_diff(want) > 3)).count();
            assert_eq!(lines, 0, "{what}: pixels unlike {want:?}");
        }
    }
}

/// Each copy of the Transform effect of a symbol instance in perspective draws the drop shadow
/// listed before the effect under itself, scaled with it. The projection draws the instance at 38 to
/// 57 across with its shadow 10 pt to its right, and its copy scaled 150 % about the center of the
/// instance with its shadow and moved 30 pt down at 31 to 59 across with a shadow 15 pt to its right.
/// The bounds reach as far as the copy's shadow.
#[test]
fn each_copy_of_an_instance_in_perspective_draws_its_own_shadow() {
    let shadow = fx("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"}));
    let copies = fx("distort.transform", json!({"scaleH": 150, "scaleV": 150, "moveV": 30, "copies": 1}));
    let mut d = symbol_doc(vec![shadow, copies]);
    let id = d.layers[0].children().unwrap()[0].id;
    let mut plane = vectorcraft_doc::PerspectiveAttachment::new("right", 0.0);
    plane.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
    d.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(plane));
    let img = render(&d);
    assert_eq!(img.pixel(48, 48), [0, 0, 0, 255], "the instance");
    assert_eq!(img.pixel(62, 48), [0, 255, 0, 255], "the instance's shadow");
    assert_eq!(img.pixel(48, 76), [0, 0, 0, 255], "the copy");
    assert_eq!(img.pixel(72, 76), [0, 255, 0, 255], "the copy's shadow, 15 pt to its right");
    assert_eq!(img.pixel(75, 76), [255, 255, 255, 255], "past the copy's shadow");
    let b = crate::brush_fx::cull_bounds(&d.symbol_boxes(), d.node(id).unwrap()).unwrap();
    assert!(b.x1 >= 73.8, "{b:?}");
}
