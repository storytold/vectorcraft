use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2, shapes};
use serde_json::json;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node};

use super::{DRAG_PIXEL_BUDGET, Drawn, PIXEL_BUDGET, drag_scale, filter_region, filter_region_within, pan_margin};
use crate::tests_fontchange::{fonts_steady, with_fonts_unchanged};
use crate::{RenderOptions, Rendered, Renderer, effects};

#[test]
fn reusing_placed_document_inputs_keeps_the_host_inputs() {
    use vectorcraft_color::cms;

    cms::with_active(cms::active(), || {
        let mut renderer = Renderer::new();
        let host = Document::new(100.0, 100.0);
        let mut placed = Document::new(100.0, 100.0);
        placed.raster_effects_ppi = 144.0;

        let host_inputs = renderer.doc_inputs(&host);
        let placed_inputs = renderer.doc_inputs(&placed);
        assert!(!Arc::ptr_eq(&host_inputs, &placed_inputs));
        // A placed draw clears the address of the inputs it added.
        let (key, _) = renderer.doc_inputs[0].as_mut().unwrap();
        key.1 = 0;

        assert!(Arc::ptr_eq(&placed_inputs, &renderer.doc_inputs(&placed)));
        assert!(Arc::ptr_eq(&host_inputs, &renderer.doc_inputs(&host)));
    });
}

/// Placed documents, symbol art and brushed strokes follow progressive bitmap readiness.
/// Plain images and paths painted only with patterns keep their rasters when a bitmap is ready.
#[test]
fn reads_follow_progressive_placed_documents_in_content_and_art() {
    use super::Reads;
    use vectorcraft_doc::{ImageObject, LinkInfo, NodeKind, PlacedDocument};

    let mut d = Document::new(100.0, 100.0);
    let placed = Node::new(
        d.alloc_id(),
        NodeKind::PlacedDocument(Box::new(PlacedDocument {
            link: LinkInfo::new("/art/card.vectorcraft"),
            key: "placed".into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        })),
    );
    assert!(Reads::of(&placed).placed_documents, "a placed document reads progressive bitmap readiness");
    assert!(Reads::of(&placed).holds_placed_documents, "a placed document reads plug-in revisions in its art");

    let symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    assert!(Reads::of(&symbol).placed_documents, "a symbol instance reads progressive bitmap readiness");
    assert!(!Reads::of(&symbol).holds_placed_documents, "a symbol instance does not hold placed document nodes");

    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
    let brushed = Node::path(d.alloc_id(), shapes::line((0.0, 0.0).into(), (20.0, 20.0).into()), appearance);
    assert!(Reads::of(&brushed).placed_documents, "a brushed stroke reads progressive bitmap readiness");
    assert!(!Reads::of(&brushed).holds_placed_documents, "a brushed stroke does not hold placed document nodes");
    let mut linked = brushed.clone();
    linked.appearance.stroke_mut().unwrap().brush_placement = Some("placed".into());
    assert!(Reads::of(&linked).holds_placed_documents, "the brush of a placed file reads plug-in revisions in its art");

    let image = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "image".into(),
            width: 20,
            height: 20,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    assert!(!Reads::of(&image).placed_documents, "a plain image does not read progressive bitmap readiness");

    let patterned = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0),
    );
    assert!(!Reads::of(&patterned).placed_documents, "a pattern-only path does not read progressive bitmap readiness");
}

/// Brush and symbol art can hold images drawn with the frame's image options, and brush art can
/// show symbols.
#[test]
fn reads_follow_images_in_brush_and_symbol_art() {
    use super::Reads;
    use vectorcraft_doc::NodeKind;

    let mut d = Document::new(100.0, 100.0);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
    let brushed = Node::path(d.alloc_id(), shapes::line((0.0, 0.0).into(), (20.0, 20.0).into()), appearance);
    assert!(Reads::of(&brushed).images, "a brushed stroke reads images");
    assert!(Reads::of(&brushed).symbols, "a brushed stroke reads symbol art");

    let symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    assert!(Reads::of(&symbol).images, "a symbol instance reads images");
}

/// A Classic 3D effect with the Wireframe surface draws no mapped art, so its maps do not make the
/// object read symbols; a shaded Classic effect with the same maps does.
#[test]
fn classic_wireframe_maps_do_not_read_symbols() {
    use super::Reads;

    let mut d = Document::new(100.0, 100.0);
    let solid = |surface: &str, d: &mut Document| {
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let params = json!({"depth": 10, "surface": surface, "mapArt": [{"surface": 1, "symbol": "Mark"}]});
        n.appearance.effects = vec![Effect { id: vectorcraft_effects::CLASSIC_EXTRUDE.into(), params, visible: true }];
        n
    };
    assert!(!Reads::of(&solid("wireframe", &mut d)).symbols, "a wireframe Classic solid draws no mapped art");
    assert!(Reads::of(&solid("plastic", &mut d)).symbols, "a shaded Classic solid draws its mapped art");
}

/// Hidden opacity-mask roots and their children retain every external dependency of their art.
#[test]
fn hidden_mask_roots_read_plugins_images_and_text() {
    use super::Reads;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{ImageObject, LinkInfo, NodeKind, OpacityMask, PlacedDocument};

    let mut d = Document::new(100.0, 100.0);
    let image = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "mask-image".into(),
            width: 20,
            height: 20,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 20.0), "Mask", CharStyle::default()))));
    let mut plugin =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    plugin.appearance.effects = vec![Effect { id: "plugin.test.render.mask-reads".into(), params: json!({}), visible: true }];
    let pattern = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0),
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
    let brush = Node::path(d.alloc_id(), shapes::line((0.0, 0.0).into(), (20.0, 20.0).into()), appearance);
    let symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    let placed = Node::new(
        d.alloc_id(),
        NodeKind::PlacedDocument(Box::new(PlacedDocument {
            link: LinkInfo::new("/art/card.vectorcraft"),
            key: "mask-placed".into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        })),
    );
    let mut fixtures = vec![plugin, image, text, pattern, brush, symbol, placed];
    fixtures.push(Node::group(d.alloc_id(), fixtures.iter().cloned().map(Arc::new).collect()));
    for art in fixtures {
        let expected = Reads::of(&art);
        assert!(expected.any(), "the mask art reads external resources");
        let mut masked = Node::group(d.alloc_id(), vec![]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        assert_eq!(Reads::of(&masked), expected, "visible mask roots retain the art's reads");
        Arc::make_mut(&mut masked.extras_mut().mask.as_deref_mut().unwrap().art).visible = false;
        assert_eq!(Reads::of(&masked), expected, "hidden mask roots retain every read of the visible art");
    }
}

/// Editing a symbol in a pattern's art filters an object again after a whole-pixel pan when a
/// plug-in on it paints its piece with that pattern, which the object's own paints do not name.
#[test]
fn editing_a_symbol_in_pattern_art_filters_a_painted_plugins_raster_again_after_a_pan() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::pattern::PatternDef;
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    const ID: &str = "test.render.fx.painted-pattern";
    let piece = PathData::single(SubPath::polyline(
        &[Point::new(40.0, 30.0), Point::new(120.0, 30.0), Point::new(120.0, 70.0), Point::new(40.0, 70.0)],
        true,
    ));
    let stamps = serde_json::to_value(Paint::Pattern { pattern: "Stamps".into(), xf: Affine::IDENTITY }).unwrap();
    let output = json!({"objects": [{"path": piece, "fills": [stamps]}]}).to_string();
    let manifest = format!(r#"{{"id":"{ID}","name":"Test {ID}","version":"1","kind":"effect","api":3,"paintOutput":true,"params":{{}}}}"#);
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let plugins = vectorcraft_plugins::steady::steady_plugins();

    let mut d = Document::new(160.0, 100.0);
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.1, 0.1)), Paint::None, 0.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Stamp".into(), art: Arc::new(art.clone()) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    let mut def = PatternDef::new("Stamps", vec![Arc::new(instance)]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(def);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(40.0, 30.0, 120.0, 70.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    n.appearance.effects = vec![
        Effect { id: format!("plugin.{ID}"), params: json!({}), visible: true },
        Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true },
    ];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { precise: true, background: Some([255, 255, 255, 255]), ..Default::default() };
    for _ in 0..5 {
        let mut d = d.clone();
        let mut art = art.clone();
        let mut r = Renderer::new();
        let before = vectorcraft_text::layout_inputs();
        let _ = r.render(&d, 160, 100, Affine::IDENTITY, &opts);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.view.is_none(), "a raster of the whole object");
        let image = kept.image.clone();
        let view = Affine::translate((4.0, 0.0));
        let unchanged = Renderer::new().render(&d, 160, 100, view, &opts).pixels;
        art.appearance = Appearance::basic(Paint::solid(Color::rgb(0.1, 0.4, 0.9)), Paint::None, 0.0).into();
        d.symbols[0].art = Arc::new(art);
        let pixels = r.render(&d, 160, 100, view, &opts).pixels;
        let fresh = Renderer::new().render(&d, 160, 100, view, &opts).pixels;
        if before != vectorcraft_text::layout_inputs() {
            continue;
        }
        assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "editing a symbol in the painted pattern filters the content again");
        assert!(pixels == fresh, "the edited symbol draws as a new renderer does");
        assert!(pixels != unchanged, "the edited symbol changes the painted piece through the effect");
        drop(plugins);
        assert!(vectorcraft_plugins::registry::remove(ID), "the plug-in was installed");
        return;
    }
    drop(plugins);
    assert!(vectorcraft_plugins::registry::remove(ID), "the plug-in was installed");
    panic!("the fonts changed during all 5 painted pattern attempts");
}

/// Rasterize and culling include the complete rendered image under lights from opposite sides.
#[test]
fn rendered_three_d_painted_bounds_hold_both_shadows() {
    let d = Document::new(400.0, 400.0);
    for id in [vectorcraft_effects::EXTRUDE, vectorcraft_effects::REVOLVE] {
        let mut n = Node::path(
            vectorcraft_doc::NodeId(100),
            shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects.push(
            vectorcraft_effects::new_effect(
                id,
                &json!({
                    "depth": 40, "rotationX": 0, "rotationY": 0, "rotationZ": 0, "shadow": true,
                    "lights": [{"rotation": 0, "height": 30, "intensity": 100}, {"rotation": 180, "height": 30, "intensity": 100}],
                    "render": {"mode": "rendered", "quality": "low"}
                }),
            )
            .unwrap(),
        );
        let rasterize = crate::drawn_bounds(&d, &n).unwrap();
        let culling = crate::painted_bounds(&d, &n).unwrap();
        let art = vectorcraft_effects::revolve_art_drawn_in(Some(&d), &n).or_else(|| vectorcraft_effects::solid_art_drawn_in(Some(&d), &n)).unwrap();
        let mut images = 0;
        art.walk(&mut |piece| {
            if matches!(piece.kind, vectorcraft_doc::NodeKind::Image(_)) {
                images += 1;
                let image = piece.visual_bounds().unwrap();
                for bounds in [rasterize, culling] {
                    assert!(
                        bounds.x0 <= image.x0 && bounds.y0 <= image.y0 && bounds.x1 >= image.x1 && bounds.y1 >= image.y1,
                        "{id}: {bounds:?} holds {image:?}"
                    );
                }
            }
        });
        assert_eq!(images, 1, "{id}: draws the rendered image");
    }
}

/// The hash renderers compare to redraw art linked to swatches changes with a global swatch's
/// color and spot flag and with the Spot Colors option.
#[test]
fn paint_names_follow_global_swatch_colors_and_spot_flags() {
    let mut d = Document::new(100.0, 100.0);
    d.swatches.push(vectorcraft_doc::color::Swatch {
        name: "Brand".into(),
        paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
        global: true,
        spot: false,
    });
    let last = d.swatches.len() - 1;
    let first = super::paint_names(&d);
    d.swatches[last].spot = true;
    assert_ne!(super::paint_names(&d), first, "spot flag");
    d.swatches[last].spot = false;
    assert_eq!(super::paint_names(&d), first, "nothing changed");
    d.swatches[last].paint = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    assert_ne!(super::paint_names(&d), first, "color");
    d.swatches[last].paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    d.spot_use_lab = !d.spot_use_lab;
    assert_ne!(super::paint_names(&d), first, "Spot Colors option");
}

/// #1706: the raster a shadow or glow is filtered in stays within the pixel budget however
/// far the blur spreads at the zoom (it was up to 65535 pixels a side: 16 GB).
#[test]
fn a_wide_blur_at_a_high_zoom_is_filtered_within_the_pixel_budget() {
    // A 100 pt square at 3200 % and at 6400 %, blurred by 1000 pt, in a 1600 × 1000 view.
    for zoom in [32.0, 64.0] {
        let reach = Rect::new(0.0, 0.0, 100.0 * zoom, 100.0 * zoom);
        let (x0, y0, w, h, k) = filter_region(reach, (1600, 1000), 1000.0 * zoom, None, Vec2::ZERO).unwrap();
        assert!(f64::from(w) * f64::from(h) <= PIXEL_BUDGET, "{w} × {h}");
        assert!(k < 1.0 && x0 < 0.0 && y0 < 0.0);
        // It still covers the view and the blur's spread around it, at that scale.
        assert!(f64::from(w) / k >= 1600.0 + 1500.0 * zoom && f64::from(h) / k >= 1000.0 + 1500.0 * zoom);
    }
    // A small blur is filtered at full size, cropped to what can show.
    let small = |reach, blur| filter_region(reach, (1600, 1000), blur, None, Vec2::ZERO);
    assert_eq!(small(Rect::new(10.0, 20.0, 110.0, 70.0), 4.0), Some((2.0, 12.0, 116, 66, 1.0)));
    assert_eq!(small(Rect::new(5000.0, 0.0, 5100.0, 100.0), 4.0), None, "off the view");
    assert_eq!(small(Rect::new(0.0, 0.0, 100.0, 100.0), f64::NAN).map(|r| r.4), Some(1.0));
}

/// The tiles of a picture draw an effect at one scale, also those that hold only an edge of it and
/// so fewer of its pixels, and on one grid: else the art would change sharpness or step where the
/// tiles meet.
#[test]
fn the_tiles_of_a_picture_draw_an_effect_on_one_grid() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::{FILTER_PIXEL_BUDGET, RASTERIZE_BUDGET, TILE_GRIDS};
    use super::renderer::SHADOW_PIXEL_BUDGET;
    use crate::renderer::PixelRect;

    let square = Rect::new(10.0, 10.0, 90.0, 90.0);
    let opts = RenderOptions { supersample: false, ..Default::default() };
    // The budgets hold the pixels around a corner tile at full resolution, not those around an inner one.
    // The page starts part of a pixel off the document's origin.
    let grids = |d: &Document, (content, shadow, filter): (f64, f64, f64)| {
        let kept = (PIXEL_CONTENT_BUDGET.replace(content), SHADOW_PIXEL_BUDGET.replace(shadow), FILTER_PIXEL_BUDGET.replace(filter));
        TILE_GRIDS.take();
        let mut r = Renderer::new();
        let tiles = [(0, 0), (39, 41), (80, 41), (80, 80)].map(|(x, y)| {
            let tile = PixelRect { x, y, width: 20, height: 20 };
            r.render_region_part(d, Rect::new(0.25, 0.25, 100.25, 100.25), 1.0, &opts, tile, 20);
            TILE_GRIDS.take()
        });
        PIXEL_CONTENT_BUDGET.set(kept.0);
        SHADOW_PIXEL_BUDGET.set(kept.1);
        FILTER_PIXEL_BUDGET.set(kept.2);
        tiles
    };
    let doc = |id: &str, params: serde_json::Value| doc_with(square, Color::BLACK, vec![(id, params)]);
    let shadow = |blur: f64| doc("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": blur}));
    // A shadow inside a blurred group: the blur's raster of a tile is wider than the tile.
    let nested = in_a_group_with(shadow(16.0), "blur.gaussian", json!({"radius": 4}));
    // An image over Rasterize's limits is drawn at the picture's resolution, as far around a tile
    // as the shadow after it reaches.
    let rasterized = doc_with(
        square,
        Color::BLACK,
        vec![("rasterize", json!({"useDocumentResolution": false, "resolution": 72})), ("stylize.dropShadow", json!({"x": 8, "y": 0, "blur": 2}))],
    );
    let image_budget = RASTERIZE_BUDGET.replace(1000.0);
    let split = grids(&rasterized, (2100.0, PIXEL_BUDGET, PIXEL_BUDGET));
    RASTERIZE_BUDGET.set(image_budget);
    for (name, tiles) in [
        ("a shadow of a large Rasterize", split),
        ("feather", grids(&doc("stylize.feather", json!({"radius": 4})), (1000.0, PIXEL_BUDGET, PIXEL_BUDGET))),
        ("a shadow's raster", grids(&shadow(16.0), (PIXEL_BUDGET, 4500.0, PIXEL_BUDGET))),
        ("a shadow's filter", grids(&shadow(3.0), (PIXEL_BUDGET, 100.0, 700.0))),
        ("a shadow in a blurred group", grids(&nested, (3000.0, 7000.0, PIXEL_BUDGET))),
    ] {
        assert!(tiles[0].iter().any(|(k, _)| *k < 1.0), "{name}: {tiles:?}");
        assert!(tiles[1..].iter().all(|grids| *grids == tiles[0]), "{name}: {tiles:?}");
    }
}

/// What earlier effects paint is kept only as far as the view needs it when all of it is over the
/// budget. An Inner Glow around it doesn't take the edge of that part for an edge of the art, and
/// shadows in it still fall from one another. Panning matches a fresh render of the new view.
#[test]
fn effects_after_others_draw_the_same_from_a_part_of_what_those_painted() {
    use super::pixels::PIXEL_CONTENT_BUDGET;

    let blur = || ("blur.gaussian", json!({"radius": 1}));
    let shadow = |x: f64| ("stylize.dropShadow", json!({"x": x, "y": 0, "blur": 0, "opacity": 100, "color": "#000000", "mode": "normal"}));
    let glow = ("stylize.innerGlow", json!({"blur": 1, "opacity": 100, "color": "#ff0000", "mode": "normal"}));
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    // The effects, the corner of the 10 pt square in view, and the pixels of the budget: more than the
    // view's part of the raster takes, and less than all of it.
    for (name, effects, corner, budget) in [
        ("an inner glow on blurred art", vec![blur(), glow], (18.0, 45.0), 40_000.0),
        ("a shadow of stacked shadows", vec![shadow(3.0), shadow(3.0), blur(), shadow(8.0)], (39.0, 45.0), 60_000.0),
    ] {
        let d = doc_with(Rect::new(14.0, 40.0, 34.0, 60.0), Color::BLACK, effects);
        let view = Affine::scale(10.0) * Affine::translate((-corner.0, -corner.1));
        let draw = |r: &mut Renderer, view| r.render(&d, 100, 100, view, &opts);
        let whole = draw(&mut Renderer::new(), view);
        let kept = PIXEL_CONTENT_BUDGET.replace(budget);
        let mut renderer = Renderer::new();
        let part = draw(&mut renderer, view);
        let panned = view * Affine::translate((-2.0, 0.0));
        let second = draw(&mut renderer, panned);
        let fresh = draw(&mut Renderer::new(), panned);
        PIXEL_CONTENT_BUDGET.set(kept);
        assert!(whole.pixel(50, 50)[0] < 20, "{name}: the view shows ink");
        let apart = whole.pixels.iter().zip(&part.pixels).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(apart <= Some(6), "{name}: {apart:?}");
        assert!(second.pixels == fresh.pixels, "{name}: the panned view matches a fresh render");
    }
}

/// A Brush Strokes filter looks across some of its raster's pixels whatever their size, and they are
/// as wide in a small tile at the picture's edge as in a whole one: both draw at the same scale.
#[test]
fn a_small_tile_at_the_edge_draws_a_brush_stroke_filter_at_the_scale_of_the_others() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::{RASTERIZE_BUDGET, TILE_GRIDS};
    use crate::renderer::PixelRect;

    let page = Rect::new(0.0, 0.0, 400.0, 400.0);
    let opts = RenderOptions { supersample: false, ..Default::default() };
    let accents = || ("brushStrokes.accentedEdges", json!({"edgeWidth": 1, "smoothness": 1}));
    let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": 72}));
    let shadow = ("stylize.dropShadow", json!({"x": 8, "y": 0, "blur": 2}));
    for (name, effects) in [("alone", vec![accents()]), ("between a large Rasterize and a shadow", vec![image, accents(), shadow])] {
        let d = doc_with(page, Color::BLACK, effects);
        let kept = (PIXEL_CONTENT_BUDGET.replace(900.0), RASTERIZE_BUDGET.replace(1000.0));
        let mut r = Renderer::new();
        TILE_GRIDS.take();
        let tiles = [(180, 180, 20, 20), (396, 180, 4, 20), (180, 396, 20, 4)].map(|(x, y, width, height)| {
            r.render_region_part(&d, page, 1.0, &opts, PixelRect { x, y, width, height }, 20);
            TILE_GRIDS.take()
        });
        PIXEL_CONTENT_BUDGET.set(kept.0);
        RASTERIZE_BUDGET.set(kept.1);
        assert!(tiles[0].iter().any(|(k, _)| *k < 1.0), "{name}: {tiles:?}");
        assert!(tiles[1..].iter().all(|grids| *grids == tiles[0]), "{name}: {tiles:?}");
    }
}

/// A renderer that drew a picture in one piece keeps coarser rasters of its effects than the tiles of
/// a larger picture take: a tile makes its own, as with a new renderer, or it would not match the
/// tiles beside it.
#[test]
fn a_tile_does_not_draw_a_raster_kept_from_a_picture_drawn_whole() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::TILE_GRIDS;
    use super::renderer::SHADOW_PIXEL_BUDGET;
    use crate::renderer::PixelRect;

    let page = Rect::new(0.0, 0.0, 400.0, 400.0);
    let opts = RenderOptions { supersample: false, ..Default::default() };
    let accents = ("brushStrokes.accentedEdges", json!({"edgeWidth": 1, "smoothness": 1}));
    let shadow = ("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 100}));
    for (name, effect) in [("a filter", accents), ("a shadow", shadow)] {
        let d = doc_with(page, Color::BLACK, vec![effect]);
        let kept = (PIXEL_CONTENT_BUDGET.replace(900.0), SHADOW_PIXEL_BUDGET.replace(30_000.0));
        let mut used = Renderer::new();
        used.render_region_with(&d, page, 1.0, &opts);
        let grids = [&mut used, &mut Renderer::new()].map(|r| {
            TILE_GRIDS.take();
            r.render_region_part(&d, page, 1.0, &opts, PixelRect { x: 180, y: 180, width: 20, height: 20 }, 20);
            TILE_GRIDS.take()
        });
        PIXEL_CONTENT_BUDGET.set(kept.0);
        SHADOW_PIXEL_BUDGET.set(kept.1);
        assert!(grids[1].iter().any(|(k, _)| *k < 1.0), "{name}: {grids:?}");
        assert_eq!(grids[0], grids[1], "{name}: the tile makes its own raster");
    }
}

/// `d` with its only object in a group that has the effect `id`.
fn in_a_group_with(mut d: Document, id: &str, params: serde_json::Value) -> Document {
    let (layer, child) = (d.layers[0].id, d.layers[0].children().unwrap()[0].id);
    let child = d.remove(child).unwrap();
    let mut group = Node::group(d.alloc_id(), vec![child]);
    group.appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
    d.insert(Some(layer), 0, group).unwrap();
    d
}

/// A tile draws the shadow of a path in a group with a shadow once, for the group's shadow and for
/// the group itself, as a picture drawn in one piece does.
#[test]
fn a_tile_draws_a_nested_shadow_once() {
    use crate::renderer::PixelRect;

    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    let opts = RenderOptions { supersample: false, ..Default::default() };
    let shadow = json!({"x": 2, "y": 2, "blur": 2});
    let path = doc_with(Rect::new(50.0, 50.0, 70.0, 70.0), Color::BLACK, vec![("stylize.dropShadow", shadow.clone())]);
    let d = in_a_group_with(path, "stylize.dropShadow", shadow);
    let drawn = |draw: &dyn Fn(&mut Renderer)| {
        let before = super::renderer::silhouettes();
        draw(&mut Renderer::new());
        super::renderer::silhouettes() - before
    };
    let whole = drawn(&|r| {
        r.render_region_with(&d, page, 1.0, &opts);
    });
    let tile = drawn(&|r| {
        r.render_region_part(&d, page, 1.0, &opts, PixelRect { x: 32, y: 32, width: 64, height: 64 }, 64);
    });
    assert_eq!((whole, tile), (2, 2), "one silhouette for the path and one for the group");
}

/// A group's shadow drawn on a grid of half the resolution, to stay within its pixel budget, blurs
/// the group's art as far as one at full resolution does.
#[test]
fn a_coarser_shadow_keeps_the_blur_of_the_art_that_casts_it() {
    use super::renderer::SHADOW_PIXEL_BUDGET;

    let square = Rect::new(30.0, 30.0, 70.0, 70.0);
    let blurred = doc_with(square, Color::BLACK, vec![("blur.gaussian", json!({"radius": 10}))]);
    let d = in_a_group_with(blurred, "stylize.dropShadow", json!({"x": 20, "y": 20, "blur": 12}));
    let full = render(&d);
    let budget = SHADOW_PIXEL_BUDGET.replace(6000.0);
    let coarse = render(&d);
    SHADOW_PIXEL_BUDGET.set(budget);
    assert_ne!(full.pixels, coarse.pixels, "the shadow is drawn on a coarser grid");
    let off = full.pixels.iter().zip(&coarse.pixels).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(off <= Some(8), "a pixel is {off:?} levels off");
}

/// The raster a shadow or glow is filtered in is at most `MAX_CONTEXT_SIDE` pixels a side, the
/// largest drawing context the renderer makes, even when it holds few pixels: a long thin shadow
/// across the widest view the renderer draws spreads past the view's edges.
#[test]
fn a_long_thin_blur_is_filtered_within_the_largest_context_side() {
    use crate::options::MAX_CONTEXT_SIDE;

    let side = MAX_CONTEXT_SIDE as u16;
    let reach = Rect::new(-100.0, 1.0, 70_000.0, 3.0);
    for budget in [PIXEL_BUDGET, DRAG_PIXEL_BUDGET] {
        let (x0, _, w, h, k) = filter_region_within(reach, (side, 4), 2.0, budget).unwrap();
        assert!(u32::from(w) <= MAX_CONTEXT_SIDE && u32::from(h) <= MAX_CONTEXT_SIDE, "{w} × {h} at {k} within {budget} pixels");
        // It still covers the view and the blur's spread on both sides, at that scale, to within
        // the last raster pixel's rounding.
        assert!(k < 1.0 && x0 < 0.0 && (f64::from(w) + 1.0) / k >= f64::from(side) + 2.0 * 5.0, "{w} at {k}");
    }
}

/// A Rasterize image composed into a raster one band at a time ([`super::raster::image_bands`])
/// gives the pixels that composing the whole image gives, in a straight view and in a turned one;
/// each band reads at most the budget's pixels of the image, and the bands cover every row that
/// reads the image once.
#[test]
fn a_rasterize_image_composed_in_bands_matches_the_whole_image() {
    use super::raster::image_bands;
    use vectorcraft_effects::{PixelSpace, Rasterize, pixel::Channels};
    let r = Rasterize {
        ppi: Some(720.0),
        color_model: vectorcraft_doc::RasterColorModel::Bitmap,
        white: false,
        anti_alias: true,
        hinted: false,
        clipping_mask: false,
        add_around: 0.0,
    };
    let cell = 0.1;
    let rect = Rect::new(3.0, 2.0, 3.0 + 97.0 * cell, 2.0 + 83.0 * cell);
    let (cols, rows) = (97, 83);
    let image: Vec<u8> = (0..cols * rows)
        .flat_map(|i: usize| {
            let a = ((i * 37 + i / cols * 11) % 256) as u8;
            [a / 3, a / 2, a / 5, a]
        })
        .collect();
    for (name, to_doc, budget) in [
        ("straight", Affine::translate((2.5, 1.7)) * Affine::scale(0.37), 1000.0),
        ("turned", Affine::translate((6.0, -1.0)) * Affine::rotate(0.4) * Affine::scale(0.29), 6000.0),
    ] {
        let (w, h) = (40, 36);
        let space =
            PixelSpace { to_doc, px: 0.37, center: Point::ORIGIN, size: Vec2::ZERO, painted: None, channels: Channels::Rgb, line: cell, extent: 0.0 };
        let mut whole = vec![0u8; w * h * 4];
        r.compose(&mut whole, w, h, &space, &image, cols, rows, rect);
        let bands = image_bands(rect, cell, to_doc, (w, h), budget).expect("bands");
        assert!(bands.len() > 2, "{name}: {} bands", bands.len());
        let mut banded = vec![0u8; w * h * 4];
        let mut next = 0;
        for (band, part) in &bands {
            assert!(band.start >= next, "{name}: bands overlap");
            next = band.end;
            let (c0, r0) = (((part.x0 - rect.x0) / cell).round() as usize, ((part.y0 - rect.y0) / cell).round() as usize);
            let (n, m) = ((part.width() / cell).round() as usize, (part.height() / cell).round() as usize);
            assert!((n * m) as f64 <= budget, "{name}: {n} × {m}");
            let pixels: Vec<u8> = (r0..r0 + m).flat_map(|y| image[(y * cols + c0) * 4..(y * cols + c0 + n) * 4].to_vec()).collect();
            let out = &mut banded[band.start * w * 4..band.end * w * 4];
            r.compose_part(out, w, band.len(), band.start, &space, &pixels, (n, m), (c0, r0), (rect, cols, rows));
        }
        assert!(whole == banded, "{name}: the bands give the whole image's pixels");
        assert!(whole.iter().any(|v| *v > 0), "{name}: the raster shows the image");
    }
    // Points that fall on the image's grid lines read the pixel the whole image gives them in
    // every band: a 12-column image of 0.03-point pixels with alternating colors, under turns
    // that put many points on or next to the lines. Raster pixels 0.04 points wide, turned by
    // almost nothing, put a point on a line every three pixels.
    let thin = Rasterize { ppi: Some(2400.0), ..r };
    let grid = Rect::new(0.0, 0.0, 12.0 * 0.03, 40.0 * 0.03);
    let stripes: Vec<u8> =
        (0..12 * 40).flat_map(|i: usize| if (i % 12 + i / 12).is_multiple_of(2) { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
    let turns = (0..48).map(|turn| {
        let t = turn as f64;
        (Affine::translate((0.05, 0.01 * t)) * Affine::rotate(0.013 * t) * Affine::scale(0.0119), 0.0119)
    });
    let near = (0..96).map(|turn| {
        let shift = (0.03 * (turn % 4) as f64, 0.03 * (turn / 4 % 3) as f64);
        (Affine::translate(shift) * Affine::rotate(1e-12 * (turn / 12 + 1) as f64) * Affine::scale(0.04), 0.04)
    });
    let (mut mismatched, mut banded_turns) = (vec![], 0);
    for (turn, (to_doc, px)) in turns.chain(near).enumerate() {
        let (w, h) = (40, 120);
        let space =
            PixelSpace { to_doc, px, center: Point::ORIGIN, size: Vec2::ZERO, painted: None, channels: Channels::Rgb, line: 0.03, extent: 0.0 };
        let mut whole = vec![0u8; w * h * 4];
        thin.compose(&mut whole, w, h, &space, &stripes, 12, 40, grid);
        let Some(bands) = image_bands(grid, 0.03, to_doc, (w, h), 60.0) else { continue };
        banded_turns += usize::from(bands.len() > 2);
        let mut banded = vec![0u8; w * h * 4];
        for (band, part) in &bands {
            let (c0, r0) = (((part.x0 - grid.x0) / 0.03).round() as usize, ((part.y0 - grid.y0) / 0.03).round() as usize);
            let (n, m) = ((part.width() / 0.03).round() as usize, (part.height() / 0.03).round() as usize);
            let pixels: Vec<u8> = (r0..r0 + m).flat_map(|y| stripes[(y * 12 + c0) * 4..(y * 12 + c0 + n) * 4].to_vec()).collect();
            let out = &mut banded[band.start * w * 4..band.end * w * 4];
            thin.compose_part(out, w, band.len(), band.start, &space, &pixels, (n, m), (c0, r0), (grid, 12, 40));
        }
        if whole != banded {
            mismatched.push(turn);
        }
    }
    assert!(banded_turns >= 12, "{banded_turns} turns draw in bands");
    assert_eq!(mismatched, Vec::<usize>::new(), "turns whose bands differ from the whole image");
    // A turned raster samples the image pixels it covers the same number of times whatever
    // rounding the rect of a band's part carries: 2 × 2 points in a raster pixel two image pixels
    // wide here.
    let fine = Rasterize { ppi: Some(576.0), ..r };
    let at = Rect::new(0.0, 0.0, 97.0 * 0.125, 83.0 * 0.125);
    let space = PixelSpace {
        to_doc: Affine::translate((4.0, -2.0)) * Affine::rotate(0.3) * Affine::scale(0.25),
        px: 0.25,
        center: Point::ORIGIN,
        size: Vec2::ZERO,
        painted: None,
        channels: Channels::Rgb,
        line: 0.125,
        extent: 0.0,
    };
    let (mut exact, mut rounded) = (vec![0u8; 40 * 36 * 4], vec![0u8; 40 * 36 * 4]);
    fine.compose(&mut exact, 40, 36, &space, &image, cols, rows, at);
    fine.compose(&mut rounded, 40, 36, &space, &image, cols, rows, Rect { x1: at.x1 - 1e-9, ..at });
    let differs = exact.iter().zip(&rounded).filter(|(a, b)| a.abs_diff(**b) > 1).count();
    assert_eq!(differs, 0, "the rounded rect samples as the exact one does");
    // One row of a raster turned across a wide image reads more than the budget: no bands.
    assert_eq!(image_bands(rect, cell, Affine::rotate(1.2) * Affine::scale(0.37), (40, 36), 10.0), None);
    // An image taller than the renderer draws, read by a raster whose rows each span thousands of
    // its rows, is drawn in bands no taller than that.
    let tall = Rect::new(0.0, 0.0, 240.0, 40_000.0);
    let bands = image_bands(tall, 1.0, Affine::scale(33.3), (8, 1202), PIXEL_BUDGET).expect("bands");
    assert!(bands.len() > 1, "{bands:?}");
    for (_, part) in &bands {
        assert!(part.height() <= f64::from(crate::MAX_RASTER_SIDE), "{part:?}");
    }
    assert_eq!(bands.iter().map(|(_, part)| part.y0).fold(f64::INFINITY, f64::min), 0.0);
    assert_eq!(bands.iter().map(|(_, part)| part.y1).fold(0.0, f64::max), 40_000.0);
    // A raster turned a little across a large image reads nearly the same part of it in each row:
    // a row's band fits, but the bands together would draw over twice the banded limit.
    let large = Rect::new(0.0, 0.0, 7000.0, 7000.0);
    let turned = Affine::rotate(0.1) * Affine::scale(33.0);
    assert!(image_bands(large, 1.0, turned, (300, 1), PIXEL_BUDGET).is_some_and(|b| b.len() == 1));
    assert_eq!(image_bands(large, 1.0, turned, (300, 300), PIXEL_BUDGET), None);
    // Each row fills one band's pixel budget.
    let one_band_per_row = |h: usize| image_bands(Rect::new(0.0, 0.0, 1.0, h as f64), 1.0, Affine::IDENTITY, (1, h), 1.0);
    assert_eq!(one_band_per_row(32).map(|bands| bands.len()), Some(32));
    assert_eq!(one_band_per_row(33), None);
    // Past 64 million pixels, or wider than the renderer draws, there are none either.
    let huge = Rect::new(0.0, 0.0, 9000.0, 8000.0);
    assert_eq!(image_bands(huge, 1.0, Affine::IDENTITY, (40, 36), PIXEL_BUDGET), None);
    assert_eq!(image_bands(Rect::new(0.0, 0.0, 40_000.0, 1.0), 1.0, Affine::IDENTITY, (40, 36), PIXEL_BUDGET), None);
}

/// A drop shadow that crosses the boundaries of a group's Rasterize bands, on a child square or
/// on the group before its Rasterize, draws as the whole image draws it.
#[test]
fn a_rasterize_image_drawn_in_bands_keeps_a_childs_shadow_continuous() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED};
    use vectorcraft_doc::{NodeKind, Symbol};

    for on_group in [false, true] {
        let mut d = Document::new(12.0, 12.0);
        let mut square =
            |at| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(at), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let art = square(Rect::new(4.0, 4.0, 8.0, 8.0));
        let corners = [square(Rect::new(0.0, 0.0, 1.0, 1.0)), square(Rect::new(11.0, 11.0, 12.0, 12.0))];
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art });
        let shadow = Effect {
            id: "stylize.dropShadow".into(),
            params: json!({"x": 0, "y": 0, "blur": 0.24, "opacity": 100, "mode": "normal"}),
            visible: true,
        };
        let mut child = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        if !on_group {
            child.appearance.effects.push(shadow.clone());
        }
        let mut group = Node::group(d.alloc_id(), corners.into_iter().chain([Arc::new(child)]).collect());
        if on_group {
            group.appearance.effects.push(shadow);
        }
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
        group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
        // On one thread, as the images of raster effects for Expand Appearance and PDF export draw.
        let render = || {
            let mut r = Renderer::new();
            r.threads = 0;
            r.render(&d, 400, 400, Affine::scale(400.0 / 12.0), &opts)
        };
        let whole = render();
        let before = RASTERIZED.get();
        let budget = RASTERIZE_BUDGET.replace(55_000.0);
        let banded = render();
        RASTERIZE_BUDGET.set(budget);
        assert!(RASTERIZED.get() - before > 2, "on the group: {on_group}");

        let x = 268;
        assert!((2..254).contains(&whole.pixel(x, 200)[3]), "the sample crosses the shadow outside the square (on the group: {on_group})");
        for y in 3..397 {
            let expected = whole.pixel(x, y);
            let got = banded.pixel(x, y);
            for (a, b) in expected.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 1, "row {y}: {got:?} instead of {expected:?} (on the group: {on_group})");
            }
        }
    }
}

/// The bands of a Rasterize image each draw the group's blend, which counts once against the limit on
/// the art that live objects make: a limit that the whole image fits in leaves out nothing.
#[test]
fn a_rasterize_image_drawn_in_bands_counts_its_live_art_once() {
    use super::pixels::BAND_STACK_WORK;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let mut d = Document::new(12.0, 12.0);
    let keys = [1.0, 10.0].map(|x| {
        let rect = Rect::new(x, 1.0, x + 1.0, 11.0);
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(6), ..Default::default() });
    let blend = Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec }));
    let mut group = Node::group(d.alloc_id(), vec![blend]);
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    d.insert(Some(d.layers[0].id), 0, group).unwrap();

    let render = |made_art, rasterize_bands| {
        let opts = RenderOptions { rasterize_bands, background: None, artboards: false, made_art, ..Default::default() };
        let mut r = Renderer::new();
        r.threads = 0;
        r.set_stack_budget(10);
        let image = r.render(&d, 400, 400, Affine::scale(400.0 / 12.0), &opts);
        (image, r.made_drawn)
    };
    let (_, made) = render(None, true);
    assert!(made > 0);
    let left_out = crate::made_art_left_out();
    let (before, budget) = (RASTERIZED.get(), RASTERIZE_BUDGET.replace(55_000.0));
    let (all, _) = render(None, true);
    let bands = RASTERIZED.get() - before;
    let (limited, _) = render(Some(made), true);
    RASTERIZE_BUDGET.set(budget);
    assert!(bands > 2, "{bands} bands");
    assert_eq!(crate::made_art_left_out(), left_out);
    assert!(limited.pixels == all.pixels);

    // The discarded bands draw the same limited art as the retry. Only the retry is counted.
    let budget = RASTERIZE_BUDGET.replace(55_000.0);
    let before = crate::made_art_left_out();
    let (without_bands, _) = render(Some(made / 2), false);
    let omitted = crate::made_art_left_out() - before;
    // Bands that are kept leave out the same art, which counts once for all of them.
    let before = crate::made_art_left_out();
    render(Some(made / 2), true);
    assert_eq!(crate::made_art_left_out() - before, omitted, "bands that are kept");
    let before = crate::made_art_left_out();
    let (draws, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
    let band_work = BAND_STACK_WORK.replace(6);
    let (rejected, _) = render(Some(made / 2), true);
    BAND_STACK_WORK.set(band_work);
    RASTERIZE_BUDGET.set(budget);
    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 1);
    assert!(RASTERIZED.get() - draws > 1, "bands are drawn before the retry");
    assert!(omitted > 0);
    assert_eq!(crate::made_art_left_out() - before, omitted);
    assert!(rejected.pixels == without_bands.pixels);
}

/// A drop shadow that reaches past its caster into Rasterize bands holding none of the caster
/// draws there as the whole image draws it.
#[test]
fn a_rasterize_image_drawn_in_bands_keeps_a_shadow_that_reaches_the_next_band() {
    // The shadow on the caster inside the rasterized group, on the group before its Rasterize, and
    // on the caster before its own Rasterize.
    for placement in ["child", "group", "caster"] {
        shadow_below_its_caster_matches_the_whole_image(placement, false);
    }
}

#[test]
fn a_rasterize_image_drawn_in_bands_keeps_a_masked_childs_shadow_in_the_next_band() {
    shadow_below_its_caster_matches_the_whole_image("group", true);
}

/// Draws a caster whose drop shadow, placed as `placement` says, reaches past it into Rasterize
/// bands, and compares the banded export with the whole image.
fn shadow_below_its_caster_matches_the_whole_image(placement: &str, masked: bool) {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED};

    let mut d = Document::new(12.0, 12.0);
    let shadow =
        Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": 3.0, "blur": 1.0, "opacity": 100, "mode": "normal"}), visible: true };
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    let rasterize = Effect { id: "rasterize".into(), params, visible: true };
    let rect = shapes::rectangle(Rect::new(4.0, 1.0, 8.0, 3.5));
    let mut caster = Node::path(d.alloc_id(), rect, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    if masked {
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(4.0, 1.0, 8.0, 3.5)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        caster.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    }
    if placement != "group" {
        caster.appearance.effects.push(shadow.clone());
    }
    if placement == "caster" {
        caster.appearance.effects.push(rasterize.clone());
        d.insert(Some(d.layers[0].id), 0, caster).unwrap();
    } else {
        let corners = [Rect::new(0.0, 0.0, 1.0, 1.0), Rect::new(11.0, 11.0, 12.0, 12.0)]
            .map(|at| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(at), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))));
        let mut group = Node::group(d.alloc_id(), corners.into_iter().chain([Arc::new(caster)]).collect());
        if placement == "group" {
            group.appearance.effects.push(shadow);
        }
        group.appearance.effects.push(rasterize);
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
    }

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let render = || {
        let mut r = Renderer::new();
        r.threads = 0;
        r.render(&d, 400, 400, Affine::scale(400.0 / 12.0), &opts)
    };
    let whole = render();
    let before = RASTERIZED.get();
    // The caster ends at row 117 and its shadow reaches about row 250. Bands of the group's image
    // hold about 50 rows and those of the caster's own image about 150, starting at row 33, so in
    // each case a band below the caster holds only the shadow.
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let banded = render();
    RASTERIZE_BUDGET.set(budget);
    assert!(RASTERIZED.get() - before > 2, "the image draws in bands (shadow on the {placement})");

    let x = 200;
    for y in [180, 220] {
        assert!((2..=255).contains(&whole.pixel(x, y)[3]), "the shadow reaches row {y}, below the caster (shadow on the {placement})");
    }
    // A shadow before the Rasterize on the same object is drawn into each band's image and sampled
    // into the export with that band, which can move a value by 2. A child's shadow differs by 1.
    let tolerance = if placement == "child" { 1 } else { 2 };
    for y in 100..260 {
        let expected = whole.pixel(x, y);
        let got = banded.pixel(x, y);
        for (a, b) in expected.into_iter().zip(got) {
            assert!(a.abs_diff(b) <= tolerance, "row {y}: {got:?} instead of {expected:?} (shadow on the {placement})");
        }
    }
}

/// #2558: while dragging, content and a shadow's region over the drag's budget at their scale
/// render at a lower scale, within the budget; otherwise their scale stays as it is.
#[test]
fn a_drag_lowers_the_scale_of_rasters_over_its_budget() {
    let d = drag_scale(true, (2560.0, 1440.0), 1.0).unwrap();
    assert!(d < 1.0 && (2560.0 * d) * (1440.0 * d) <= DRAG_PIXEL_BUDGET * (1.0 + 1e-9), "{d}");
    assert_eq!(drag_scale(false, (2560.0, 1440.0), 1.0), None, "not dragging");
    assert_eq!(drag_scale(true, (1000.0, 800.0), 1.0), None, "within the budget");
    // At a scale already lowered to 0.5, 1280 × 720 raster pixels: within the budget.
    assert_eq!(drag_scale(true, (2560.0, 1440.0), 0.5), None);
    // A 2000 × 1500 pixel square blurred by 20 pixels in a 1600 × 1000 view.
    let reach = Rect::new(-200.0, -200.0, 1800.0, 1300.0);
    let (x0, y0, w, h, k) = filter_region_within(reach, (1600, 1000), 20.0, DRAG_PIXEL_BUDGET).unwrap();
    assert!(f64::from(w) * f64::from(h) <= DRAG_PIXEL_BUDGET && k < 1.0, "{w} × {h} at {k}");
    // It covers the same pixels as the full-size region, at that scale.
    let full = filter_region(reach, (1600, 1000), 20.0, None, Vec2::ZERO).unwrap();
    assert_eq!((x0, y0, full.4), (full.0, full.1, 1.0));
    assert!((f64::from(w) / k - f64::from(full.2)).abs() <= 1.0 / k && (f64::from(h) / k - f64::from(full.3)).abs() <= 1.0 / k);
    let small = Rect::new(10.0, 20.0, 110.0, 70.0);
    assert_eq!(filter_region_within(small, (1600, 1000), 4.0, DRAG_PIXEL_BUDGET), filter_region(small, (1600, 1000), 4.0, None, Vec2::ZERO));
}

#[test]
fn a_wide_drop_shadow_uses_less_preview_raster_work_and_keeps_the_still_render() {
    use crate::frame::OFFSCREEN_PIXELS;

    let (width, height) = (1250, 898);
    let view = Affine::translate((625.0, 449.0)) * Affine::scale(96.88888888888889) * Affine::translate((-297.0, -227.0));
    let still = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let drag = RenderOptions { interacting: true, dragging: true, ..still.clone() };
    let threaded = || {
        let mut renderer = Renderer::new();
        renderer.threads = 3;
        renderer
    };
    for (mode, coarse) in [(None, true), (Some("normal"), true), (Some("screen"), false)] {
        let mut shadow = json!({"x": 7, "y": 7, "blur": 5});
        if let Some(mode) = mode {
            shadow["mode"] = json!(mode);
        }
        let mut doc = doc_with(
            Rect::new(100.0, 80.0, 300.0, 230.0),
            Color::rgb(228.0 / 255.0, 75.0 / 255.0, 52.0 / 255.0),
            vec![("stylize.dropShadow", shadow)],
        );
        let id = doc.layers[0].children().unwrap()[0].id;
        let mut renderer = threaded();
        let _ = renderer.render(&doc, width, height, view, &still);
        doc.node_mut(id).unwrap().transform(Affine::translate((0.72, 0.48)), false);

        OFFSCREEN_PIXELS.set(0);
        let _ = renderer.render(&doc, width, height, view, &drag);
        let raster_pixels = OFFSCREEN_PIXELS.get();
        assert!(raster_pixels > 0, "mode {mode:?} drew a temporary raster");
        assert_eq!((raster_pixels as f64) < DRAG_PIXEL_BUDGET * 0.6, coarse, "{mode:?}: {raster_pixels} offscreen pixels in the drag preview");

        let released = renderer.render(&doc, width, height, view, &still);
        let fresh = threaded().render(&doc, width, height, view, &still);
        assert_eq!(released.pixels, fresh.pixels, "mode {mode:?}: releasing the drag returns to a fresh still render");
    }
}

/// The margin a raster cropped to the view is made again with keeps it within the pixel budget,
/// a pixel of rounding on each edge included, and within the side limit; it is at most half the
/// view's longer side, and 0 when the view and its spread alone fill the budget.
#[test]
fn the_margin_for_pans_stays_within_the_pixel_budget() {
    for ((w, h), m, want) in [((2560.0, 1440.0), 32.0, 441.0), ((640.0, 360.0), 32.0, 320.0), ((3840.0, 2160.0), 32.0, 0.0)] {
        let e = pan_margin((w, h), m, PIXEL_BUDGET, 8192.0);
        assert_eq!(e, want, "{w} × {h}");
        let (rw, rh) = (w + 2.0 * (m + e) + 2.0, h + 2.0 * (m + e) + 2.0);
        assert!(e == 0.0 || rw * rh <= PIXEL_BUDGET, "{w} × {h}: {rw} × {rh}");
    }
    assert_eq!(pan_margin((2000.0, 10.0), 0.0, 1e9, 3000.0), 498.0, "within the side limit");
    assert_eq!(pan_margin((2000.0, 10.0), f64::NAN, PIXEL_BUDGET, 8192.0), 0.0);
}

fn doc_with(r: Rect, fill: Color, effects: Vec<(&str, serde_json::Value)>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let id = d.alloc_id();
    let mut n = Node::path(id, shapes::rectangle(r), Appearance::basic(Paint::solid(fill), Paint::None, 0.0));
    n.appearance.effects = effects.into_iter().map(|(id, p)| Effect { id: id.into(), params: p, visible: true }).collect();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A stroked line from (10, 50) to (60, 50) beside a lone anchor at (90, 90), closed or open
/// (`line` false: the lone anchor alone), its stroke 4 pt wide with `cap`, round joins and the
/// object-level `object` and stroke-level `stroke` effects.
fn lone_anchor_doc(line: bool, closed: bool, cap: vectorcraft_doc::LineCap, object: &[Effect], stroke: &[Effect]) -> Document {
    use craft_geom::{PathData, SubPath};
    let mut d = Document::new(100.0, 100.0);
    let lone = SubPath::polyline(&[Point::new(90.0, 90.0)], closed);
    let subpaths = if line { vec![SubPath::polyline(&[Point::new(10.0, 50.0), Point::new(60.0, 50.0)], false), lone] } else { vec![lone] };
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let s = ap.stroke_mut().unwrap();
    (s.cap, s.join) = (cap, vectorcraft_doc::LineJoin::Round);
    s.effects = stroke.to_vec();
    ap.effects = object.to_vec();
    let n = Node::path(d.alloc_id(), PathData::new(subpaths), ap);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The bounds the effects are measured by hold the dot a round or projecting cap draws for a
/// lone anchor of a closed subpath, wherever the effected path is measured: the visual and cull
/// bounds (with the object's or the stroke's own geometry effect) and what Rasterize makes its image
/// over (the path as drawn, and a stroke with a raster effect, with and without a geometry effect
/// of its own). A lone anchor that draws no dot (open, or under a butt cap) leaves them as the line
/// alone has them.
#[test]
fn effect_bounds_hold_a_lone_anchors_dot_only_where_its_cap_draws_one() {
    use vectorcraft_doc::LineCap;
    let fx = |id: &str, p: serde_json::Value| Effect { id: id.into(), params: p, visible: true };
    // The object's effect moves the dot to (91, 90), the stroke's own effect to (130, 90), and the
    // stroke's shadow paints a copy 30 pt below.
    let moved = fx("distort.transform", json!({"moveH": 1}));
    let far = fx("distort.transform", json!({"moveH": 40}));
    let shadow = fx("stylize.dropShadow", json!({"x": 0, "y": 30, "blur": 0}));
    // (what, object effects, stroke effects, measure, the center of the lowest dot painted)
    type Measure = fn(&Document, &Node) -> Option<Rect>;
    let visual: Measure = |d, n| super::visual_bounds(&d.symbol_boxes(), n);
    let cull: Measure = |d, n| super::cull_bounds(&d.symbol_boxes(), n);
    let drawn: Measure = |d, n| crate::drawn_bounds(d, n);
    type Case = (&'static str, Vec<Effect>, Vec<Effect>, Measure, Point);
    let cases: [Case; 7] = [
        ("visual, object effect", vec![moved.clone()], vec![], visual, Point::new(91.0, 90.0)),
        ("visual, stroke effect", vec![], vec![far.clone()], visual, Point::new(130.0, 90.0)),
        ("cull, object effect", vec![moved.clone()], vec![], cull, Point::new(91.0, 90.0)),
        ("drawn, object effect", vec![moved.clone()], vec![], drawn, Point::new(91.0, 90.0)),
        ("drawn, stroke effect", vec![], vec![far.clone()], drawn, Point::new(130.0, 90.0)),
        ("drawn, stroke raster effect", vec![moved.clone()], vec![shadow.clone()], drawn, Point::new(91.0, 120.0)),
        ("drawn, stroke geometry and raster effects", vec![], vec![far.clone(), shadow.clone()], drawn, Point::new(130.0, 120.0)),
    ];
    for (what, object, stroke, measure, dot) in cases {
        for (closed, cap) in [(true, LineCap::Round), (true, LineCap::Square), (true, LineCap::Butt), (false, LineCap::Round)] {
            let d = lone_anchor_doc(true, closed, cap, &object, &stroke);
            let b = measure(&d, &d.layers[0].children().unwrap()[0]).unwrap();
            if closed && cap != LineCap::Butt {
                // The dot is 4 pt across.
                assert!(b.x1 >= dot.x + 2.0 - 1e-6 && b.y1 >= dot.y + 2.0 - 1e-6, "{what}, {cap:?}: {b:?} leaves out the dot at {dot:?}");
            } else {
                assert!(b.y1 < dot.y - 2.0, "{what}, closed {closed}, {cap:?}: {b:?} reaches toward a lone anchor that draws nothing");
            }
        }
    }
}

/// A path of only a lone anchor is measured at that anchor, not at the origin, and an effect that
/// paints around what the path draws (a drop shadow) is drawn over the dot a round cap draws there.
#[test]
fn a_path_of_a_lone_anchor_is_measured_at_its_dot() {
    use vectorcraft_doc::LineCap;
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 1}), visible: true };
    let d = lone_anchor_doc(false, true, LineCap::Round, std::slice::from_ref(&moved), &[]);
    let n = &d.layers[0].children().unwrap()[0];
    for (what, b) in [("visual", super::visual_bounds(&d.symbol_boxes(), n)), ("drawn", crate::drawn_bounds(&d, n))] {
        let b = b.unwrap();
        assert!(b.contains(Point::new(91.0, 90.0)) && !b.contains(Point::ZERO), "{what}: {b:?}");
    }
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": 6, "blur": 0}), visible: true };
    let d = lone_anchor_doc(true, true, LineCap::Round, &[moved, shadow], &[]);
    let img = render(&d);
    assert!(lum(img.pixel(91, 90)) < 200, "the dot is drawn");
    assert!(lum(img.pixel(91, 96)) < 600, "the dot's shadow is drawn: {:?}", img.pixel(91, 96));
}

fn render(d: &Document) -> Rendered {
    Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

fn lum(p: [u8; 4]) -> u32 {
    p[0] as u32 + p[1] as u32 + p[2] as u32
}

const WHITE: u32 = 765;

/// A page of objects with object-level and item-level geometry effects (Offset Path, Roughen,
/// Warp, Outline Stroke, Transform) under drop shadows and in groups.
fn effects_page() -> Document {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let fx = |id: &str, p: serde_json::Value| Effect { id: id.into(), params: p, visible: true };
    for i in 0..24 {
        let (x, y) = (10.0 + (i % 6) as f64 * 30.0, 10.0 + (i / 6) as f64 * 45.0);
        let id = d.alloc_id();
        let r = Rect::new(x, y, x + 20.0, y + 30.0);
        let shape = if i % 2 == 0 { shapes::ellipse(r) } else { shapes::star(r.center(), 12.0, 5.0, 5, 0.0) };
        let mut n = Node::path(id, shape, Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 0.9)), Paint::solid(Color::BLACK), 1.5));
        n.appearance.effects = match i % 4 {
            0 => vec![fx("path.offsetPath", json!({"offset": 3}))],
            1 => vec![fx("distort.roughen", json!({"size": 4, "relative": true})), fx("stylize.dropShadow", json!({}))],
            2 => vec![fx("warp.arc", json!({"bend": 30})), fx("path.outlineStroke", json!({}))],
            _ => vec![fx("path.offsetPath", json!({"offset": -2})), fx("distort.transform", json!({"moveH": 4, "rotate": 10}))],
        };
        if let Some(f) = n.appearance.fill_mut() {
            f.effects.push(fx("path.offsetPath", json!({"offset": 2})));
        }
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    d
}

/// Cached live-effect geometry draws exactly what computing it afresh draws: a second (warm)
/// frame, a frame after panning, and a fresh renderer all give the same pixels, and an edited
/// object (a new node) draws its new geometry, not the cached one.
#[test]
fn cached_effect_geometry_draws_the_same_pixels() {
    let d = effects_page();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::scale(2.0);
    let mut r = Renderer::new();
    let cold = r.render(&d, 400, 400, view, &opts);
    let warm = r.render(&d, 400, 400, view, &opts);
    assert!(cold.pixels == warm.pixels, "a warm frame differs from the cold one");
    let _ = r.render(&d, 400, 400, Affine::translate((15.0, 0.0)) * view, &opts);
    assert!(r.render(&d, 400, 400, view, &opts).pixels == cold.pixels, "after a pan");
    assert!(Renderer::new().render(&d, 400, 400, view, &opts).pixels == cold.pixels, "a fresh renderer");
    // Edit one object's effect: the warm renderer must draw the new result.
    let mut e = d.clone();
    let id = e.layers[0].children().unwrap()[0].id;
    e.node_mut(id).unwrap().appearance.effects = vec![Effect { id: "path.offsetPath".into(), params: json!({"offset": 9}), visible: true }];
    let edited = r.render(&e, 400, 400, view, &opts);
    assert!(edited.pixels != cold.pixels, "the edit shows");
    assert!(edited.pixels == Renderer::new().render(&e, 400, 400, view, &opts).pixels, "and matches a fresh render");
}

/// A moved path's exact per-fill geometry is measured once for the changed bounds,
/// then used to draw that same immutable node. No translated result is reused.
#[test]
fn measured_fill_geometry_is_reused_when_drawing_the_same_moved_path() {
    let mut doc = doc_with(Rect::new(15.0, 20.0, 65.0, 50.0), Color::rgb(0.2, 0.4, 0.9), vec![]);
    let id = doc.layers[0].children().unwrap()[0].id;
    doc.node_mut(id).unwrap().appearance.fill_mut().unwrap().effects = vec![
        Effect { id: "path.offsetPath".into(), params: json!({"offset": 3, "joins": "miter", "miterLimit": 4}), visible: true },
        Effect { id: "distort.transform".into(), params: json!({"copies": 30, "scaleH": 99.5, "scaleV": 99.5, "moveV": 1}), visible: true },
    ];
    let opts = RenderOptions::default();
    let mut renderer = Renderer::new();
    renderer.threads = 1;
    let cold = renderer.render(&doc, 160, 160, Affine::IDENTITY, &opts);
    let before = super::bounds::geometry_evaluations();
    let warm = renderer.render(&doc, 160, 160, Affine::IDENTITY, &opts);
    assert_eq!(super::bounds::geometry_evaluations(), before, "unchanged geometry is already kept");
    assert!(warm.pixels == cold.pixels);
    let mut moved = doc.clone();
    moved.node_mut(id).unwrap().transform(Affine::translate((12.25, 8.5)), false);
    let before = super::bounds::geometry_evaluations();
    let area = renderer.changed(&doc, &moved, &opts);
    assert_ne!(area, crate::Changed::Nothing);
    assert_eq!(super::bounds::geometry_evaluations() - before, 1, "the new fill geometry is measured");
    let moved_node = &moved.layers[0].children().unwrap()[0];
    assert!(renderer.measured_fx_geom.contains_key(&(Arc::as_ptr(moved_node) as usize)), "the measured node owns the retained geometry");
    assert!(renderer.measured_bytes() > 0);
    let measured = super::bounds::geometry_evaluations();
    let rendered = renderer.render(&moved, 160, 160, Affine::IDENTITY, &opts);
    assert_eq!(super::bounds::geometry_evaluations(), measured, "drawing the measured node must not evaluate it again");
    assert!(rendered.pixels != cold.pixels);
    let mut reference = Renderer::new();
    reference.threads = 1;
    reference.measured_budget = 0;
    assert!(rendered.pixels == reference.render(&moved, 160, 160, Affine::IDENTITY, &opts).pixels);
    assert_eq!(area, crate::changed(&doc, &moved), "the cached measure preserves the original changed area");
    assert_eq!(renderer.measured_bytes(), 0, "the frame releases temporary geometry");

    // Changing a parameter must measure the new geometry, rather than reuse the old result.
    let mut edited = moved.clone();
    edited.node_mut(id).unwrap().appearance.fill_mut().unwrap().effects[0].params = json!({"offset": 7, "joins": "miter"});
    let before = super::bounds::geometry_evaluations();
    renderer.changed(&moved, &edited, &opts);
    assert_eq!(super::bounds::geometry_evaluations() - before, 1);
    let measured = super::bounds::geometry_evaluations();
    let changed = renderer.render(&edited, 160, 160, Affine::IDENTITY, &opts);
    assert_eq!(super::bounds::geometry_evaluations(), measured);
    assert!(changed.pixels != rendered.pixels);
    assert!(changed.pixels == Renderer::new().render(&edited, 160, 160, Affine::IDENTITY, &opts).pixels);

    // No budget: bounds are still measured exactly, and drawing evaluates its own geometry.
    renderer.measured_budget = 0;
    let mut without_budget = edited.clone();
    without_budget.node_mut(id).unwrap().transform(Affine::translate((4.0, 2.0)), false);
    renderer.changed(&edited, &without_budget, &opts);
    assert_eq!(renderer.measured_bytes(), 0);
    let measured = super::bounds::geometry_evaluations();
    let drawn = renderer.render(&without_budget, 160, 160, Affine::IDENTITY, &opts);
    assert_eq!(super::bounds::geometry_evaluations() - measured, 1);
    assert!(drawn.pixels == Renderer::new().render(&without_budget, 160, 160, Affine::IDENTITY, &opts).pixels);

    // Measurement-only and culled geometry must not remain cached for the next frame.
    renderer.measured_budget = crate::lru::MEASURED_BUDGET;
    let mut offscreen = without_budget.clone();
    offscreen.node_mut(id).unwrap().transform(Affine::translate((500.0, 500.0)), false);
    renderer.changed(&without_budget, &offscreen, &opts);
    assert!(renderer.measured_bytes() > 0);
    let hidden = renderer.render(&offscreen, 160, 160, Affine::IDENTITY, &opts);
    assert!(hidden.pixels == Renderer::new().render(&offscreen, 160, 160, Affine::IDENTITY, &opts).pixels);
    assert_eq!(renderer.measured_bytes(), 0);
    assert!(renderer.measured_fx_geom.is_empty());
    let offscreen_node = &offscreen.layers[0].children().unwrap()[0];
    assert!(!renderer.fx_geom.contains_key(&(Arc::as_ptr(offscreen_node) as usize)), "culled geometry stays out of the drawing cache");
}

/// A shadow over live geometry keeps the same painted bounds on an unchanged frame.
#[test]
fn mixed_live_effects_keep_their_painted_bounds_on_warm_frames() {
    let cases = [
        ("path.offsetPath", json!({"offset": 3})),
        ("path.outlineStroke", json!({"width": 4})),
        ("distort.roughen", json!({"size": 4, "relative": true})),
        ("warp.arc", json!({"bend": 30})),
        ("stylize.scribble", json!({"angle": 45, "spacing": 3})),
    ];
    let mut counts = Vec::new();
    for (id, params) in cases {
        let doc =
            doc_with(Rect::new(20.0, 20.0, 60.0, 70.0), Color::rgb(0.2, 0.4, 0.9), vec![(id, params), ("stylize.dropShadow", json!({"blur": 3}))]);
        let opts = RenderOptions::default();
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        let before = super::renderer::shape_bounds_measures();
        let cold = renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
        let measured = super::renderer::shape_bounds_measures();
        assert_eq!(measured - before, 1, "{id}: the cold render takes the path's painted bounds");
        let warm = renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
        counts.push((id, super::renderer::shape_bounds_measures() - measured));
        assert!(warm.pixels == cold.pixels, "{id}: a warm frame changes the pixels");
    }
    assert_eq!(counts, [("path.offsetPath", 0), ("path.outlineStroke", 0), ("distort.roughen", 0), ("warp.arc", 0), ("stylize.scribble", 0)],);
}

/// A fill's glow extends Rasterize's image by an amount that follows the document resolution.
#[test]
fn painted_bounds_follow_raster_resolution_on_the_same_path() {
    let mut doc = doc_with(
        Rect::new(23.25, 26.5, 64.75, 72.25),
        Color::rgb(0.2, 0.4, 0.9),
        vec![("path.offsetPath", json!({"offset": 3})), ("rasterize", json!({"useDocumentResolution": true}))],
    );
    let id = doc.layers[0].children().unwrap()[0].id;
    doc.node_mut(id).unwrap().appearance.fill_mut().unwrap().effects.push(Effect {
        id: "stylize.outerGlow".into(),
        params: json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4}),
        visible: true,
    });
    let owner = doc.layers[0].children().unwrap()[0].clone();
    let opts = RenderOptions::default();
    let mut renderer = Renderer::new();
    renderer.threads = 1;
    let mut resolution_frames = Vec::new();
    for ppi in [36.0, 144.0] {
        doc.raster_effects_ppi = ppi;
        assert!(Arc::ptr_eq(&owner, &doc.layers[0].children().unwrap()[0]));
        let before = super::renderer::shape_bounds_measures();
        let changed = renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
        let measured = super::renderer::shape_bounds_measures();
        assert_eq!(measured - before, 1, "measure with the new resolution {ppi}");
        let warm = renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
        assert_eq!(super::renderer::shape_bounds_measures(), measured, "reuse the bounds at {ppi} ppi");
        let fresh = Renderer::new().render(&doc, 100, 100, Affine::IDENTITY, &opts);
        assert!(changed.pixels == fresh.pixels);
        assert!(warm.pixels == fresh.pixels);
        resolution_frames.push(changed.pixels);
    }
    assert!(resolution_frames[0] != resolution_frames[1], "the raster resolution changes the resulting pixels");
}

/// Shadow rasters of objects in the tree are matched by the node's `Arc` (kept alive), not by
/// comparing nodes; over the byte budget the least recently drawn go first.
#[test]
fn shadow_rasters_keep_their_node_and_a_byte_budget() {
    let d = effects_page();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let first = r.render(&d, 400, 400, Affine::scale(2.0), &opts);
    assert!(!r.shadows.is_empty() && r.shadows.values().all(|e| matches!(e.node, Drawn::Shared(_))));
    // A frame of other objects makes rasters of its own; the older ones go first.
    let _ = r.render(&effects_page(), 400, 400, Affine::scale(2.0), &opts);
    let newest = r.stamp;
    let bytes = |r: &Renderer| r.shadows.values().map(|e| e.bytes()).sum::<usize>();
    let latest = r.shadows.values().filter(|e| e.stamp == newest).map(|e| e.bytes()).sum::<usize>();
    assert!(bytes(&r) > latest);
    r.trim_fx_rasters(latest);
    assert_eq!(bytes(&r), latest);
    assert!(r.shadows.values().all(|e| e.stamp == newest));
    assert!(r.render(&d, 400, 400, Affine::scale(2.0), &opts).pixels == first.pixels, "made again alike");
}

/// A render cancelled while a drop shadow's silhouette draws keeps no shadow raster, so a later
/// render of the same object makes its shadow again.
#[test]
fn a_shadow_from_a_cancelled_render_is_not_kept() {
    use super::renderer::CANCEL_AT_SILHOUETTE;
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let d =
        doc_with(Rect::new(20.0, 20.0, 60.0, 60.0), Color::BLACK, vec![("stylize.dropShadow", json!({"x": 4, "y": 4, "blur": 3, "opacity": 80}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let token = CancelToken::new();
    CANCEL_AT_SILHOUETTE.set(Some(token.clone()));
    let _ = scope(&token, None, || r.render(&d, 200, 200, Affine::scale(2.0), &opts));
    assert!(token.is_cancelled(), "the silhouette started to draw");
    assert!(r.shadows.is_empty(), "the cancelled render keeps no shadow");
    let later = r.render(&d, 200, 200, Affine::scale(2.0), &opts);
    assert_eq!(r.shadows.len(), 1, "the later render makes the shadow");
    assert!(later.pixels == Renderer::new().render(&d, 200, 200, Affine::scale(2.0), &opts).pixels, "the later render draws the whole shadow");
}

/// An Outer Glow whose whole reach is over the budget is made coarser over that whole reach and
/// kept for any pan: its grid starts at the reach's first whole device pixel, which a pan by whole
/// pixels moves with the art, so the raster drawn after the pan is the one a fresh renderer makes,
/// also for pans that aren't multiples of the raster's scale. A pan by a fraction of a pixel
/// keeps the raster and places it at the nearest whole pixel, as a full-size raster kept whole is
/// placed. A 100 pt glow at 500% (scale 2) and a 2 pt glow
/// round the page at 800% (scale 3, near the narrowest blur made coarser).
#[test]
fn a_coarser_glow_kept_whole_draws_after_a_pan_as_made_again() {
    let size = (640, 360);
    for (rect, blur, zoom, center, scale) in
        [(Rect::new(200.0, 300.0, 400.0, 500.0), 100.0, 5.0, (440.0, 400.0), 2.0), (Rect::new(0.0, 0.0, 595.0, 842.0), 2.0, 8.0, (595.0, 421.0), 3.0)]
    {
        let mut d = Document::new(595.0, 842.0);
        let layer = d.layers[0].id;
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::rgb(0.1, 0.3, 0.9)), Paint::None, 0.0));
        n.appearance.effects = vec![Effect { id: "stylize.outerGlow".into(), params: json!({"blur": blur}), visible: true }];
        d.insert(Some(layer), 0, n).unwrap();
        let base = Affine::translate((320.0, 180.0)) * Affine::scale(zoom) * Affine::translate((-center.0, -center.1));
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let mut r = Renderer::new();
        r.threads = 2;
        r.render(&d, size.0, size.1, base, &opts);
        let image = |r: &Renderer| r.shadows.values().map(|e| std::sync::Arc::as_ptr(&e.image)).collect::<Vec<_>>();
        let kept = image(&r);
        assert_eq!(r.shadows.len(), 1, "blur {blur}: one glow");
        assert!(r.shadows.values().all(|e| e.scale == scale && e.view.is_none()), "blur {blur}: coarser, over the whole reach");
        for pan in [(37.0, -21.0), (1.0, 0.0), (-3.0, 5.0), (0.5, 0.0), (37.3, -21.6)] {
            let xf = Affine::translate(pan) * base;
            let panned = r.render(&d, size.0, size.1, xf, &opts);
            assert_eq!(image(&r), kept, "blur {blur}, pan {pan:?}: the raster kept is drawn");
            let mut fresh = Renderer::new();
            fresh.threads = 2;
            if pan.0.fract() == 0.0 && pan.1.fract() == 0.0 {
                assert!(panned.pixels == fresh.render(&d, size.0, size.1, xf, &opts).pixels, "blur {blur}, pan {pan:?}");
            } else {
                // Right of the rectangle's soft edge the frame holds only the glow, which the kept raster
                // places at the whole pixel nearest the pan, where a fresh render draws it too. A pan of
                // half a pixel is as near to the pixels on both sides, so either one is accepted.
                let right = (xf * Point::new(rect.x1, rect.y0)).x.ceil() as usize + 3;
                let row = size.0 as usize * 4;
                let glow = |p: &[u8]| p.chunks(row).flat_map(|r| r[right * 4..].to_vec()).collect::<Vec<_>>();
                let nearest = |v: f64| if (v - v.trunc()).abs() == 0.5 { vec![v.floor(), v.ceil()] } else { vec![v.round()] };
                let found = nearest(pan.0).into_iter().flat_map(|x| nearest(pan.1).into_iter().map(move |y| (x, y))).any(|whole| {
                    let at = Affine::translate(whole) * base;
                    glow(&panned.pixels) == glow(&fresh.render(&d, size.0, size.1, at, &opts).pixels)
                });
                assert!(found, "blur {blur}, pan {pan:?}: the glow is drawn at the whole pixel nearest the pan");
            }
        }
    }
}

/// The multithreaded rasterizer draws the same pixels with any number of workers, so the
/// automatic thread count can follow the machine.
#[test]
fn pixels_do_not_depend_on_the_thread_count() {
    let mut d = effects_page();
    // Overlapping translucent and blended objects on top of the effects.
    let l = d.layers[0].id;
    for i in 0..400 {
        let id = d.alloc_id();
        let (x, y) = ((i * 37 % 190) as f64, (i * 53 % 190) as f64);
        let mut n = Node::path(
            id,
            shapes::ellipse(Rect::new(x, y, x + 14.0, y + 9.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.9, 0.3, 0.1)), Paint::solid(Color::BLACK), 0.7),
        );
        n.opacity = 0.6;
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut frames = vec![];
    // The test sets each renderer's count. `set_default_threads` would also change the count of the
    // renderers that other tests create while this one runs.
    for threads in [0, 1, 4, 8] {
        let mut r = Renderer::new();
        r.threads = threads;
        frames.push(r.render(&d, 1200, 900, Affine::scale(6.0), &opts).pixels);
    }
    assert!(frames.windows(2).all(|w| w[0] == w[1]), "the thread count changed pixels");
    // The ink amounts of a CMYK document.
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let [on_workers, for_pictures] = [Renderer::new(), Renderer::for_pictures()].map(|mut r| {
        r.threads = 4;
        (r.render_region_inks(&d, Rect::new(0.0, 0.0, 200.0, 150.0), 2.0, &opts), r.stats.threads)
    });
    assert_eq!((on_workers.1, for_pictures.1), (4, 0));
    assert_eq!(on_workers.0.len(), 400 * 300 * 4);
    assert!(on_workers.0 == for_pictures.0, "the thread count changed inks");
}

#[test]
fn thumbnails_of_glowing_objects_render_without_panicking() {
    // Regression: thumbnails used vello's default (multithreaded) context, which panics on filters.
    let d = doc_with(
        Rect::new(20.0, 20.0, 60.0, 60.0),
        Color::BLACK,
        vec![("stylize.outerGlow", json!({"color": "#ff0000", "opacity": 100, "blur": 6}))],
    );
    let id = d.layers[0].children().unwrap()[0].id;
    let t = Renderer::new().render_thumbnail(&d, id, 48).unwrap();
    assert_eq!((t.width, t.height), (48, 48));
}

#[test]
fn per_stroke_raster_effects_use_the_single_threaded_pipeline() {
    let mut d = doc_with(Rect::new(20.0, 20.0, 60.0, 60.0), Color::BLACK, vec![]);
    let l = d.layers[0].id;
    let id = d.layers[0].children().unwrap()[0].id;
    let mut n = (*d.node(id).unwrap()).clone();
    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
    if let Some(vectorcraft_doc::AppearanceItem::Stroke(s)) =
        n.appearance.items.iter_mut().find(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_)))
    {
        s.effects = vec![Effect { id: "stylize.outerGlow".into(), params: json!({"color": "#ff0000", "opacity": 100, "blur": 6}), visible: true }];
    }
    d.remove(id).unwrap();
    d.insert(Some(l), 0, n).unwrap();
    let draw = |threads| {
        let mut r = Renderer::new();
        r.threads = threads;
        r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default())
    };
    let (threaded, single) = (draw(4), draw(1));
    // The stroke's glow shows outside it: red, where nothing else is drawn.
    let glow = threaded.pixel(40, 14);
    assert!(glow[3] > 0 && glow[0] > glow[1] && glow[0] > glow[2], "{glow:?}");
    assert!(threaded.pixels == single.pixels, "four threads draw what one does");
}

#[test]
fn drop_shadow_darkens_outside_the_shape() {
    let r = Rect::new(20.0, 20.0, 60.0, 60.0);
    let plain = render(&doc_with(r, Color::rgb(1.0, 0.0, 0.0), vec![]));
    assert_eq!(lum(plain.pixel(66, 66)), WHITE);
    let d = doc_with(r, Color::rgb(1.0, 0.0, 0.0), vec![("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 2, "opacity": 100}))]);
    let img = render(&d);
    assert!(lum(img.pixel(66, 66)) < 200, "shadow below-right: {:?}", img.pixel(66, 66));
    // The object stays on top and unshadowed; the far side has no shadow.
    assert_eq!(img.pixel(40, 40), [255, 0, 0, 255]);
    assert_eq!(lum(img.pixel(15, 15)), WHITE);
}

/// A Transform effect listed after a Drop Shadow transforms the shadow with the art: halving a
/// 40 pt square about the center of the box the square and its shadow fill halves the shadow's
/// 10 pt offset, with Scale Strokes & Effects off or on, and for a group as for a path.
#[test]
fn a_transform_after_a_drop_shadow_scales_the_shadow_with_the_art() {
    let r = Rect::new(20.0, 20.0, 60.0, 60.0);
    let shadow = ("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal"}));
    for strokes in [false, true] {
        let transform = ("distort.transform", json!({"scaleH": 50, "scaleV": 50, "strokes": strokes}));
        let path = doc_with(r, Color::rgb(1.0, 0.0, 0.0), vec![shadow.clone(), transform.clone()]);
        let mut group = doc_with(r, Color::rgb(1.0, 0.0, 0.0), vec![]);
        let l = group.layers[0].id;
        let square = group.layers[0].children().and_then(|c| c.first()).cloned().unwrap();
        group.remove(square.id).unwrap();
        let mut g = Node::group(group.alloc_id(), vec![square]);
        g.appearance.effects = [shadow.clone(), transform].into_iter().map(|(id, p)| Effect { id: id.into(), params: p, visible: true }).collect();
        group.insert(Some(l), 0, g).unwrap();
        for (what, d) in [("path", path), ("group", group)] {
            let img = render(&d);
            // Halved about (45, 45), the square covers 32.5..52.5 and its shadow 37.5..57.5.
            assert_eq!(img.pixel(40, 40), [255, 0, 0, 255], "{what}, Scale Strokes & Effects {strokes}");
            assert!(lum(img.pixel(56, 39)) < 100, "{what}, {strokes}: the shadow reaches up to 37.5: {:?}", img.pixel(56, 39));
            assert_eq!(lum(img.pixel(59, 59)), WHITE, "{what}, {strokes}: the shadow ends at 57.5");
            // The area redrawn for it takes in the 5 pt shadow around the 32.5..52.5 square.
            let b = super::cull_bounds(&d.symbol_boxes(), &d.layers[0].children().unwrap()[0]).unwrap();
            assert!((b.x0 - 27.5).abs() < 1e-9 && (b.x1 - 57.5).abs() < 1e-9, "{what}, {strokes}: {b:?}");
        }
    }
}

/// With Random on, a Transform effect listed after a Drop Shadow scales the shadow by the shares
/// that the art takes: a path's own shadow, its fill's and a group's draw as a shadow after the
/// Transform effect with its offset scaled as the art is, about the same reference point: the
/// center of the box that the art and the shadow before the effect fill.
#[test]
fn a_random_transform_scales_the_shadow_before_it_with_the_art() {
    let r = Rect::new(20.0, 20.0, 40.0, 40.0);
    let shadow = |x: f64, y: f64| ("stylize.dropShadow", json!({"x": x, "y": y, "blur": 0, "opacity": 100, "mode": "normal"}));
    let random = || ("distort.transform", json!({"scaleH": 300, "scaleV": 200, "random": true}));
    // The same effect keeping the reference point it has with the 5 pt shadow before it.
    let pinned = || {
        let (id, mut p) = random();
        p["_rasterEffects"] = json!([{"id": "stylize.dropShadow", "params": shadow(5.0, 5.0).1, "visible": true}]);
        (id, p)
    };
    // The object that carries `effects`, under the same ids each time, in a document of its own.
    let made = |what: &str, effects: Vec<(&str, serde_json::Value)>| {
        if what == "path" {
            return doc_with(r, Color::rgb(1.0, 0.0, 0.0), effects);
        }
        let mut d = doc_with(r, Color::rgb(1.0, 0.0, 0.0), vec![]);
        let fx: Vec<Effect> = effects.into_iter().map(|(id, p)| Effect { id: id.into(), params: p, visible: true }).collect();
        let l = d.layers[0].id;
        let mut square = (*d.layers[0].children().unwrap()[0]).clone();
        d.remove(square.id).unwrap();
        let n = if what == "fill" {
            *square.appearance.items[0].effects_mut() = fx;
            square
        } else {
            let mut g = Node::group(d.alloc_id(), vec![Arc::new(square)]);
            g.appearance.effects = fx;
            g
        };
        d.insert(Some(l), 0, n).unwrap();
        d
    };
    let bounds = |d: &Document| super::cull_bounds(&d.symbol_boxes(), &d.layers[0].children().unwrap()[0]).unwrap();
    for what in ["path", "fill", "group"] {
        let art = bounds(&made(what, vec![random()]));
        let (h, v) = (art.width() / 20.0, art.height() / 20.0);
        assert!(h > 1.01 && v > 1.01, "{what}: the shares scale the art: {art:?}");
        let follows = made(what, vec![shadow(5.0, 5.0), random()]);
        let after = made(what, vec![pinned(), shadow(5.0 * h, 5.0 * v)]);
        let (a, b) = (bounds(&follows), bounds(&after));
        // The 20..40 square and its shadow fill 20..45, centered 2.5 pt past the square's center.
        let moved = a.center() - art.center();
        assert!((moved.x - 2.5 * (1.0 - h)).abs() < 1e-6 && (moved.y - 2.5 * (1.0 - v)).abs() < 1e-6, "{what}: {moved:?}");
        assert!([a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6), "{what}: {a:?}, not {b:?}");
        let (a, b) = (render(&follows), render(&after));
        let off = a.pixels.iter().zip(&b.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(off, 0, "{what}: the shadow follows the shares {h} and {v}");
    }
}

/// A Transform effect listed after a Bas Relief turns its light with the art: a group of a black
/// square centered on a white one, lit from the top and turned 90° counterclockwise about its
/// center, draws as the group lit from the left.
#[test]
fn a_transform_after_bas_relief_turns_its_light_with_the_art() {
    let relieved = |effects: Vec<(&str, serde_json::Value)>| {
        let mut d = Document::new(100.0, 100.0);
        let mut square =
            |r: Rect, c: Color| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0)));
        let members = vec![square(Rect::new(20.0, 20.0, 80.0, 80.0), Color::WHITE), square(Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK)];
        let mut g = Node::group(d.alloc_id(), members);
        g.appearance.effects = effects.into_iter().map(|(id, p)| Effect { id: id.into(), params: p, visible: true }).collect();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, g).unwrap();
        render(&d)
    };
    let relief = |light: &str| ("sketch.basRelief", json!({"lightDirection": light}));
    let turned = relieved(vec![relief("top"), ("distort.transform", json!({"rotate": 90}))]);
    let left = relieved(vec![relief("left")]);
    let top = relieved(vec![relief("top")]);
    // The largest difference of a channel between two images.
    let diff = |a: &Rendered, b: &Rendered| {
        (0..100u32)
            .flat_map(|y| (0..100u32).map(move |x| (x, y)))
            .map(|(x, y)| a.pixel(x, y).iter().zip(b.pixel(x, y)).map(|(p, q)| p.abs_diff(q)).max().unwrap_or(0))
            .max()
            .unwrap_or(0)
    };
    assert!(diff(&left, &top) > 50, "the light's direction shows: {}", diff(&left, &top));
    assert!(diff(&turned, &left) <= 2, "turned top light draws as a left light: {}", diff(&turned, &left));
}

#[test]
fn a_transform_after_angled_strokes_turns_the_painted_grain() {
    let path = Rect::new(20.0, 20.0, 80.0, 80.0);
    let fill = Color::rgb(0.58, 0.58, 0.58);
    // The strokes are drawn from the art's detail, so the flat square gets grain first.
    let grain = ("texture.grain", json!({"intensity": 100}));
    let strokes = ("brushStrokes.angledStrokes", json!({"directionBalance": 0}));
    let turn = ("distort.transform", json!({"rotate": 45}));
    let turned = render(&doc_with(path, fill, vec![grain.clone(), strokes.clone(), turn.clone()]));
    let after = render(&doc_with(path, fill, vec![turn, grain, strokes]));

    // Sample only the center, where the rotated path covers both sample axes.
    let variation = |image: &Rendered, dx, dy| {
        (37..61).flat_map(|y| (37..61).map(move |x| lum(image.pixel(x, y)).abs_diff(lum(image.pixel(x + dx, y + dy))))).sum::<u32>()
    };
    let (x, y) = (variation(&turned, 2, 0), variation(&turned, 0, 2));
    assert!(y > 2 * x, "the rotated strokes run horizontally: {x} vs {y}");
    let (x, y) = (variation(&after, 2, 0), variation(&after, 0, 2));
    assert!(y < 2 * x && x < 2 * y, "the strokes after the rotation stay diagonal: {x} vs {y}");
}

/// An object's or a group's Transform effect transforms the raster effects of what it holds with
/// the art: halving a 40 pt square about its center halves the 10 pt offset of its fill's shadow,
/// and of a group member's own shadow, with Scale Strokes & Effects off or on.
#[test]
fn a_transform_scales_the_shadows_of_fills_and_members_with_the_art() {
    let r = Rect::new(20.0, 20.0, 60.0, 60.0);
    let shadow =
        Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal"}), visible: true };
    for strokes in [false, true] {
        let transform = ("distort.transform", json!({"scaleH": 50, "scaleV": 50, "strokes": strokes}));
        let mut fill = doc_with(r, Color::rgb(1.0, 0.0, 0.0), vec![transform.clone()]);
        let l = fill.layers[0].id;
        let mut square = (*fill.layers[0].children().and_then(|c| c.first()).cloned().unwrap()).clone();
        fill.remove(square.id).unwrap();
        if let Some(item) = square.appearance.items.first_mut() {
            *item.effects_mut() = vec![shadow.clone()];
        }
        fill.insert(Some(l), 0, square.clone()).unwrap();
        let mut member = doc_with(r, Color::rgb(1.0, 0.0, 0.0), vec![]);
        let l = member.layers[0].id;
        let mut square = (*member.layers[0].children().and_then(|c| c.first()).cloned().unwrap()).clone();
        member.remove(square.id).unwrap();
        square.appearance.effects = vec![shadow.clone()];
        let mut g = Node::group(member.alloc_id(), vec![Arc::new(square)]);
        g.appearance.effects = [transform].into_iter().map(|(id, p)| Effect { id: id.into(), params: p, visible: true }).collect();
        member.insert(Some(l), 0, g).unwrap();
        for (what, d) in [("fill", fill), ("member", member)] {
            let img = render(&d);
            // The square now covers 30..50 and its shadow 35..55.
            assert_eq!(img.pixel(40, 40), [255, 0, 0, 255], "{what}, Scale Strokes & Effects {strokes}");
            assert!(lum(img.pixel(53, 37)) < 100, "{what}, {strokes}: the shadow reaches up to 35: {:?}", img.pixel(53, 37));
            assert_eq!(lum(img.pixel(57, 57)), WHITE, "{what}, {strokes}: the shadow ends at 55");
            // The area redrawn for it takes in the 5 pt shadow around the 30..50 square.
            let b = super::cull_bounds(&d.symbol_boxes(), &d.layers[0].children().unwrap()[0]).unwrap();
            assert!((b.x0 - 25.0).abs() < 1e-9 && (b.x1 - 55.0).abs() < 1e-9, "{what}, {strokes}: {b:?}");
        }
    }
}

/// A red square's drop shadow at Darkness `darkness` (%), opaque and sharp, 10 pt down and
/// right; `shade` "color" or "darkness".
fn shaded_doc(mode: vectorcraft_doc::ColorMode, fill: Color, shade: &str, darkness: f64) -> Document {
    let mut d = doc_with(
        Rect::new(20.0, 20.0, 60.0, 60.0),
        fill,
        vec![("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal", "shade": shade, "darkness": darkness}))],
    );
    d.color_mode = mode;
    d
}

/// Darkness: the shadow is the object's own color, with darkness subtracted from each RGB channel in an RGB
/// document (the reference app's guide gives the object's color at 0%,
/// <https://help.adobe.com/archive/en/illustrator/cc/2014/illustrator_reference.pdf> page 428), in the cached
/// raster and, at 6000 %, in the filter layer that a raster too large to cache is drawn with.
#[test]
fn drop_shadow_darkness_darkens_the_objects_own_color() {
    let rgb = vectorcraft_doc::ColorMode::Rgb;
    let red = Color::rgb(1.0, 0.0, 0.0);
    // At 6000 %, the view's center is (65, 65), where only the shadow lies.
    let zoomed = Affine::translate((50.0, 50.0)) * Affine::scale(60.0) * Affine::translate((-65.0, -65.0));
    for (darkness, want) in [(0.0, 255), (50.0, 128), (100.0, 0)] {
        let d = shaded_doc(rgb, red, "darkness", darkness);
        let px = render(&d).pixel(66, 66);
        assert!(px[0].abs_diff(want) <= 1 && px[1] == 0 && px[2] == 0, "{darkness}%: {px:?}");
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let px = Renderer::new().render(&d, 100, 100, zoomed, &opts).pixel(50, 50);
        assert!(px[0].abs_diff(want) <= 1 && px[1] == 0 && px[2] == 0, "{darkness}% at 6000 %: {px:?}");
    }
}

/// Intermediate Darkness adds black ink while preserving C/M/Y. The top endpoint becomes
/// gray black before ink conversion; its output below uses this application's gray-color model.
#[test]
fn drop_shadow_darkness_adds_black_in_a_cmyk_document() {
    let cmyk = vectorcraft_doc::ColorMode::Cmyk;
    let inks = |d: &Document| {
        let i = Renderer::new().render_region_inks(d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &RenderOptions::default());
        let at = (66 * 100 + 66) * 4;
        [i[at], i[at + 1], i[at + 2], i[at + 3]]
    };
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    for (darkness, k) in [(0.0, 0), (50.0, 128), (100.0, 255)] {
        let got = inks(&shaded_doc(cmyk, red, "darkness", darkness));
        let my = if darkness == 100.0 { 0 } else { 255 };
        assert!(got[0] == 0 && got[1] == my && got[2] == my && got[3].abs_diff(k) <= 1, "{darkness}%: {got:?}");
    }
    // Half black ink plus 50 percentage points clamps at full black.
    let got = inks(&shaded_doc(cmyk, Color::cmyk(0.0, 0.0, 0.0, 0.5), "darkness", 50.0));
    assert!(got[..3] == [0, 0, 0] && got[3].abs_diff(255) <= 1, "{got:?}");
    let got = inks(&shaded_doc(cmyk, Color::cmyk(0.0, 0.0, 0.0, 1.0), "darkness", 100.0));
    assert_eq!(got, [0, 0, 0, 255]);
}

/// The top endpoint is gray black before document/profile conversion, independently of source model.
#[test]
fn darkness_black_endpoint_and_gray_source_follow_their_stored_models() {
    for mode in [vectorcraft_doc::ColorMode::Rgb, vectorcraft_doc::ColorMode::Cmyk] {
        for source in [Color::rgb(0.8, 0.4, 0.2), Color::cmyk(0.1, 0.3, 0.4, 0.2), Color::gray(0.2)] {
            let got = render(&shaded_doc(mode, source, "darkness", 100.0)).pixel(66, 66);
            let want = render(&shaded_doc(mode, Color::gray(1.0), "darkness", 0.0)).pixel(66, 66);
            assert_eq!(got, want, "{mode:?}, {source:?}");
        }
        let got = render(&shaded_doc(mode, Color::gray(0.2), "darkness", 25.0)).pixel(66, 66);
        let want = render(&shaded_doc(mode, Color::gray(0.45), "darkness", 0.0)).pixel(66, 66);
        assert_eq!(got, want, "gray intermediate in {mode:?}");
    }
}

/// Color stays the default: a shadow without the new keys, and one with Color chosen and a
/// Darkness value, draw the same pixels, which a shadow with Darkness does not.
#[test]
fn a_drop_shadow_with_color_draws_as_before() {
    let rgb = vectorcraft_doc::ColorMode::Rgb;
    let red = Color::rgb(1.0, 0.0, 0.0);
    let old = doc_with(
        Rect::new(20.0, 20.0, 60.0, 60.0),
        red,
        vec![("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 0, "opacity": 100, "mode": "normal"}))],
    );
    let before = render(&old).pixels;
    assert_eq!(render(&shaded_doc(rgb, red, "color", 40.0)).pixels, before);
    assert_ne!(render(&shaded_doc(rgb, red, "darkness", 40.0)).pixels, before);
}

#[test]
fn separations_preview_does_not_reuse_a_shadow_from_another_plate_during_interaction() {
    let doc = doc_with(
        Rect::new(20.0, 20.0, 45.0, 45.0),
        Color::WHITE,
        vec![("stylize.dropShadow", json!({"x": 35, "y": 0, "blur": 2, "opacity": 100, "mode": "normal", "color": "#00ffff"}))],
    );
    let options = |plate: &str, interacting| RenderOptions {
        background: Some([255; 4]),
        proof: Some(crate::proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() }),
        interacting,
        ..Default::default()
    };
    let mut renderer = Renderer::new();
    let cyan = renderer.render(&doc, 100, 100, Affine::IDENTITY, &options("Cyan", false));
    let magenta = renderer.render(&doc, 100, 100, Affine::IDENTITY, &options("Magenta", true));
    let fresh = Renderer::new().render(&doc, 100, 100, Affine::IDENTITY, &options("Magenta", true));
    assert_ne!(cyan.pixel(65, 32), fresh.pixel(65, 32), "the two plates show different shadow coverage");
    assert_eq!(magenta.pixels, fresh.pixels, "the new plate matches a fresh render while interacting");
}

#[test]
fn shadow_of_offscreen_object_is_not_culled() {
    let d =
        doc_with(Rect::new(-60.0, 20.0, -5.0, 60.0), Color::WHITE, vec![("stylize.dropShadow", json!({"x": 30, "y": 0, "blur": 0, "opacity": 100}))]);
    let img = render(&d);
    let row: Vec<u32> = (0..10).map(|i| lum(img.pixel(i * 10, 40))).collect();
    assert!(lum(img.pixel(10, 40)) < 100, "{row:?}");
}

/// Item effects can move paint into the view even when the original path is far outside it.
#[test]
fn object_shadows_include_moved_fill_and_stroke_geometry() {
    for stroke in [false, true] {
        for movement in [0, 10_000, 20_000] {
            let mut d = doc_with(
                Rect::new(-10_000.0, 20.0, -100.0, 40.0),
                Color::WHITE,
                vec![("stylize.dropShadow", json!({"x": 0, "y": 10, "blur": 0, "opacity": 100}))],
            );
            let id = d.layers[0].children().unwrap()[0].id;
            let n = d.node_mut(id).unwrap();
            if stroke {
                let effects = n.appearance.effects.clone();
                n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 4.0).into();
                n.appearance.effects = effects;
            }
            let item = &mut n.appearance.items[usize::from(stroke)];
            item.effects_mut().push(Effect { id: "distort.transform".into(), params: json!({"moveH": movement}), visible: true });
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            for threads in [0, 2] {
                let mut renderer = Renderer::new();
                renderer.threads = threads;
                let image = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
                if movement == 10_000 {
                    assert!(lum(image.pixel(50, 49)) < 100, "stroke {stroke}, threads {threads}: moved paint casts a visible shadow");
                    assert_eq!(lum(image.pixel(50, 70)), WHITE, "the shadow stays within its painted reach");
                } else {
                    assert_eq!(lum(image.pixel(50, 49)), WHITE, "stroke {stroke}, movement {movement}: offscreen paint casts no shadow here");
                }
            }
        }
    }
}

/// A fill's raster effects belong to the silhouette of its object's later shadow.
#[test]
fn object_shadows_include_fill_raster_effect_reach() {
    let mut d = doc_with(
        Rect::new(30.0, -100.0, 70.0, -80.0),
        Color::WHITE,
        vec![("stylize.dropShadow", json!({"x": 0, "y": 30, "blur": 0, "opacity": 100}))],
    );
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 0, "y": 100, "blur": 0, "opacity": 100}),
        visible: true,
    });
    for threads in [0, 2] {
        let mut renderer = Renderer::new();
        renderer.threads = threads;
        let image = renderer.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
        assert!(lum(image.pixel(50, 10)) < 100, "the fill's own shadow reaches the view");
        assert!(lum(image.pixel(50, 40)) < 100, "threads {threads}: the object casts a shadow of the fill's shadow");
        assert_eq!(lum(image.pixel(50, 60)), WHITE, "the nested shadows do not cover unrelated pixels");
    }
}

#[test]
fn geometry_effect_is_rendered() {
    let r = Rect::new(30.0, 30.0, 70.0, 70.0);
    let d = doc_with(r, Color::BLACK, vec![("path.offsetPath", json!({"offset": 10}))]);
    let img = render(&d);
    assert_eq!(lum(img.pixel(25, 50)), 0, "offset grows the fill");
    let d = doc_with(r, Color::BLACK, vec![("distort.transform", json!({"moveH": -25}))]);
    let img = render(&d);
    assert_eq!(lum(img.pixel(10, 50)), 0);
    assert_eq!(lum(img.pixel(60, 50)), WHITE);
}

#[test]
fn per_fill_effects_apply_to_that_fill_only() {
    let mut d = doc_with(Rect::new(30.0, 30.0, 70.0, 70.0), Color::BLACK, vec![]);
    let id = d.layers[0].children().unwrap()[0].id;
    let n = d.node_mut(id).unwrap();
    n.appearance.fill_mut().unwrap().effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 20}), visible: true });
    let img = render(&d);
    assert_eq!(lum(img.pixel(85, 50)), 0);
    assert_eq!(lum(img.pixel(40, 50)), WHITE);
}

#[test]
fn blur_glow_and_feather_soften() {
    let r = Rect::new(30.0, 30.0, 70.0, 70.0);
    let blur = render(&doc_with(r, Color::BLACK, vec![("blur.gaussian", json!({"radius": 6}))]));
    let edge = lum(blur.pixel(29, 50));
    assert!(edge > 0 && edge < WHITE, "blur spreads over the edge: {edge}");
    let glow =
        render(&doc_with(r, Color::BLACK, vec![("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4}))]));
    let g = glow.pixel(27, 50);
    assert!(g[0] > g[1] + 20, "outer glow is red: {g:?}");
    let inner =
        render(&doc_with(r, Color::BLACK, vec![("stylize.innerGlow", json!({"color": "#ffffff", "mode": "normal", "opacity": 100, "blur": 4}))]));
    assert!(lum(inner.pixel(31, 50)) > 60, "inner glow lightens the edge: {:?}", inner.pixel(31, 50));
    assert!(lum(inner.pixel(50, 50)) < 30, "centre stays dark");
    let feather = render(&doc_with(r, Color::BLACK, vec![("stylize.feather", json!({"radius": 8}))]));
    assert!(lum(feather.pixel(31, 50)) > 20, "feather fades the edge inward");
    assert_eq!(lum(feather.pixel(26, 50)), WHITE, "feather stays inside");
}

/// An Inner Glow from the edge follows the outline of the area that is painted: where one closed line
/// goes around a part of the object twice, that part shows no glow inside the object.
#[test]
fn an_edge_glow_leaves_the_overlap_of_a_line_with_itself_clear() {
    use craft_geom::{PathData, SubPath};
    // The square from 10 to 60, then around it the one from 10 to 90.
    let corners = [(10.0, 10.0), (60.0, 10.0), (60.0, 60.0), (10.0, 60.0), (10.0, 10.0), (90.0, 10.0), (90.0, 90.0), (10.0, 90.0)];
    let twice = PathData::new(vec![SubPath::polyline(&corners.map(Point::from), true)]);
    let once = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    assert_eq!(
        [&once, &shapes::ellipse(Rect::new(10.0, 10.0, 90.0, 90.0)), &twice].map(|p| crate::may_overlap(&p.to_bezpath())),
        [false, false, true]
    );
    let glow = |path: PathData| {
        let mut d = Document::new(100.0, 100.0);
        let mut n = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let params = json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4});
        n.appearance.effects = vec![Effect { id: "stylize.innerGlow".into(), params, visible: true }];
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        render(&d)
    };
    for (name, image) in [("once around", glow(once)), ("twice around", glow(twice))] {
        for (x, y) in [(35, 35), (59, 35), (75, 75)] {
            assert!(lum(image.pixel(x, y)) < 30, "{name}: ({x}, {y}) lies away from the edges: {:?}", image.pixel(x, y));
        }
        for (x, y) in [(10, 35), (89, 75)] {
            assert!(image.pixel(x, y)[0] > 60, "{name}: ({x}, {y}) glows at the edge: {:?}", image.pixel(x, y));
        }
    }
}

/// De-Interlace draws the same lines at every zoom: the first line of the object, taken out, is a copy
/// of the one below it, and nothing is painted on the line past the last one. The miter limit of a
/// stroke, which could reach farther than its corners do, does not move the edges.
#[test]
fn deinterlace_keeps_the_edges_of_an_object_at_every_zoom() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    let effect = || vec![Effect { id: "video.deinterlace".into(), params: json!({"eliminate": "even"}), visible: true }];
    let black = || Paint::solid(Color::BLACK);
    // Each paints lines 21 to 40.
    let area = Rect::new(20.0, 21.0, 50.0, 41.0);
    let filled = |d: &mut Document| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::basic(black(), Paint::None, 0.0));
        n.appearance.effects = effect();
        n
    };
    let plain_stroked =
        |d: &mut Document| Node::path(d.alloc_id(), shapes::rectangle(area.inflate(-0.5, -0.5)), Appearance::basic(black(), black(), 1.0));
    let stroked = |d: &mut Document| {
        let mut n = plain_stroked(d);
        n.appearance.effects = effect();
        n
    };
    let grouped = |d: &mut Document| {
        let child = plain_stroked(d);
        let mut n = Node::group(d.alloc_id(), vec![Arc::new(child)]);
        n.appearance.effects = effect();
        n
    };
    // A white stroke below a fill with the effect.
    let fill_item = |d: &mut Document| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::default());
        n.appearance.items = vec![
            AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::WHITE), 1.0)),
            AppearanceItem::Fill(FillLayer { effects: effect(), ..FillLayer::new(black()) }),
        ];
        n
    };
    // A level line whose stroke, 20 pt wide, has the effect.
    let stroke_item = |d: &mut Document| {
        let line = PathData::new(vec![SubPath::polyline(&[Point::new(20.0, 31.0), Point::new(50.0, 31.0)], false)]);
        let mut n = Node::path(d.alloc_id(), line, Appearance::default());
        n.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer { effects: effect(), ..StrokeLayer::new(black(), 20.0) })];
        n
    };
    type Case<'a> = (&'a str, &'a dyn Fn(&mut Document) -> Node);
    let cases: [Case; 5] = [
        ("a fill", &filled),
        ("a fill and a stroke", &stroked),
        ("a group", &grouped),
        ("the effect on a fill", &fill_item),
        ("the effect on a stroke", &stroke_item),
    ];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for (name, make) in cases {
        let mut d = Document::new(100.0, 100.0);
        assert_eq!(d.raster_effects_ppi, 72.0, "a line is a point tall");
        let n = make(&mut d);
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        for zoom in [1, 8] {
            let image = Renderer::new().render(&d, 100 * zoom, 100 * zoom, Affine::scale(f64::from(zoom)), &opts);
            for line in 19..43 {
                for y in line * zoom..(line + 1) * zoom {
                    let shown = lum(image.pixel(35 * zoom, y));
                    if (21..41).contains(&line) {
                        assert!(shown < 30, "{name}, zoom {zoom}: line {line} is painted, {shown} at {y}");
                    } else {
                        assert_eq!(shown, WHITE, "{name}, zoom {zoom}: line {line} is empty at {y}");
                    }
                }
            }
        }
    }
}

/// Without anti-aliasing, each line of translucent art keeps its opacity under De-Interlace. The second
/// line copies the first, which the bounds of the art hold 70 percent of. The image of a Rasterize starts
/// where the art does, so it covers a part of the first and the last line, and the lines between in full.
#[test]
fn deinterlace_keeps_translucent_art_even_without_anti_aliasing() {
    let deinterlace = ("video.deinterlace", json!({"eliminate": "even"}));
    let fine = ("rasterize", json!({"useDocumentResolution": false, "resolution": 144}));
    // NTSC Colors does not change black.
    let after_rasterize = vec![("video.ntscColors", json!({})), fine, deinterlace.clone()];
    for (name, effects, full) in [("alone", vec![deinterlace], 20..41), ("after a Rasterize", after_rasterize, 21..40)] {
        let mut d = Document::new(100.0, 100.0);
        assert_eq!(d.raster_effects_ppi, 72.0, "a line is a point tall");
        let area = Rect::new(20.0, 20.3, 50.0, 41.0);
        let mut child = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        child.opacity = 0.5;
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
        group.appearance.effects = effects.into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), anti_alias: crate::AntiAlias::None, ..Default::default() };
        let image = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        let middle = lum(image.pixel(35, 30));
        assert!((WHITE / 3..2 * WHITE / 3).contains(&middle), "{name}: the art is half opaque: {middle}");
        for y in 20..41 {
            let line = lum(image.pixel(35, y));
            if full.contains(&y) {
                // The finer image is resampled, which can round each of the three channels by one level.
                let rounding = if name == "alone" { 0 } else { 3 };
                assert!(line.abs_diff(middle) <= rounding, "{name}: line {y} is {line}, not {middle}");
            } else {
                assert!((middle + 1..WHITE).contains(&line), "{name}: line {y} is covered in part: {line}");
            }
        }
    }
}

/// Without anti-aliasing, the image of a Rasterize whose pixels are larger than those of the view has
/// soft edges: its first line covers 70 percent of a line of the view. De-Interlace makes the line below
/// it from that one, and paints it in full.
#[test]
fn deinterlace_fills_the_lines_of_a_rasterized_image_without_anti_aliasing() {
    let coarse = ("rasterize", json!({"useDocumentResolution": false, "resolution": 36}));
    let deinterlace = ("video.deinterlace", json!({"eliminate": "even"}));
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), anti_alias: crate::AntiAlias::None, ..Default::default() };
    for (name, effects) in [
        ("Rasterize first", vec![coarse.clone(), deinterlace.clone()]),
        ("Rasterize after another effect", vec![("video.ntscColors", json!({})), coarse, deinterlace]),
    ] {
        // 15 by 10 pixels of the image.
        let d = doc_with(Rect::new(20.0, 20.3, 50.0, 40.3), Color::BLACK, effects);
        assert_eq!(d.raster_effects_ppi, 72.0, "a line is a point tall");
        let image = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        let first = lum(image.pixel(35, 20));
        assert!((30..WHITE / 2).contains(&first), "{name}: the image covers part of the first line: {first}");
        for y in 21..40 {
            assert!(lum(image.pixel(35, y)) < 30, "{name}: line {y} is painted in full: {:?}", image.pixel(35, y));
        }
    }
}

/// A blur of 1 pt shows at one pixel to the point, on the object and on its shadow: the pixels just
/// outside the outline take some of the color and those just inside lose some.
#[test]
fn a_blur_of_one_point_shows_at_actual_size() {
    let r = Rect::new(30.0, 30.0, 60.0, 60.0);
    let shadow = |blur: f64| json!({"x": 20, "y": 0, "blur": blur, "opacity": 100, "mode": "normal", "color": "#000000"});
    for (hard, soft, edge) in [
        (vec![], vec![("blur.gaussian", json!({"radius": 1}))], 60),
        (vec![("stylize.dropShadow", shadow(0.0))], vec![("stylize.dropShadow", shadow(1.0))], 80),
    ] {
        let what = soft[0].0;
        let (hard, soft) = (render(&doc_with(r, Color::BLACK, hard)), render(&doc_with(r, Color::BLACK, soft)));
        let beside = |img: &Rendered| (lum(img.pixel(edge - 1, 45)), lum(img.pixel(edge, 45)));
        let (black, white) = beside(&hard);
        assert!(black < 30 && white == WHITE, "{what}: a hard edge, {black} beside {white}");
        let (inside, outside) = beside(&soft);
        assert!(inside > black + 30 && outside < white - 30 && inside < outside, "{what}: {inside} inside and {outside} outside");
    }
}

/// Feather fades the object out to nothing at its outline, with no hard edge left there, and in to
/// the full object a radius inside it, darkening all the way in (#9761).
#[test]
fn feather_fades_to_nothing_at_the_outline() {
    let feather = render(&doc_with(Rect::new(20.0, 20.0, 80.0, 80.0), Color::BLACK, vec![("stylize.feather", json!({"radius": 10}))]));
    let row: Vec<u32> = (20..=50).map(|x| lum(feather.pixel(x, 50))).collect();
    assert!(row[0] > WHITE * 9 / 10, "the pixel on the outline is nearly clear: {row:?}");
    assert!(row[10] < WHITE / 10, "a radius in, the object is nearly solid: {row:?}");
    assert!(row.windows(2).all(|w| w[1] <= w[0]), "it darkens all the way in: {row:?}");
}

/// Drawn on a grid under half the view's resolution, as a large object zoomed out is, Feather
/// still fades to nothing at the outline on every side.
#[test]
fn feather_fades_to_nothing_at_the_outline_on_a_coarse_grid() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    let budget = PIXEL_CONTENT_BUDGET.replace(400.0);
    let feather = render(&doc_with(Rect::new(20.0, 20.0, 80.0, 80.0), Color::BLACK, vec![("stylize.feather", json!({"radius": 10}))]));
    PIXEL_CONTENT_BUDGET.set(budget);
    for (name, at) in [("left", (19, 50)), ("right", (80, 50)), ("top", (50, 19)), ("bottom", (50, 80))] {
        let edge = lum(feather.pixel(at.0, at.1));
        assert!(edge > WHITE * 9 / 10, "the {name} outline is nearly clear: {edge}");
    }
    let row: Vec<u32> = (17..=50).map(|x| lum(feather.pixel(x, 50))).collect();
    assert!(row.len() > 1, "the row reaches inside the object: {row:?}");
    assert!(row.windows(2).all(|w| w[1] <= w[0]), "it darkens all the way in: {row:?}");
}

/// In a supersampled export, the inner glow of a fill thinner than a pixel starts from the outline that
/// clips it, also when it is drawn on a coarser grid: the fill is no wider there, so a glow from the
/// center is no darker and one from the edge no lighter.
#[test]
fn the_inner_glow_of_a_thin_fill_is_cast_by_no_wider_a_shape_on_a_coarse_grid() {
    use super::raster::FILTER_PIXEL_BUDGET;
    let opts = RenderOptions { background: Some([255; 4]), precise: true, supersample: true, supersample_by: Some(2), ..Default::default() };
    // How dark the glow makes the red fill, which lies evenly across two rows of the larger drawing.
    let glow = |source: &str, budget: f64| {
        let params = json!({"mode": "normal", "opacity": 100, "blur": 1, "color": "#000000", "source": source});
        let d = doc_with(Rect::new(20.0, 49.9, 80.0, 50.1), Color::rgb(1.0, 0.0, 0.0), vec![("stylize.innerGlow", params)]);
        let kept = FILTER_PIXEL_BUDGET.replace(budget);
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        FILTER_PIXEL_BUDGET.set(kept);
        (45..55).map(|y| 255 - i32::from(r.pixel(50, y)[0])).sum::<i32>()
    };
    let (full, coarse) = (glow("center", PIXEL_BUDGET), glow("center", 100.0));
    assert!(coarse > 0 && coarse <= full, "from the center: {coarse} on the coarse grid, {full} at full size");
    let (full, coarse) = (glow("edge", PIXEL_BUDGET), glow("edge", 100.0));
    assert!(full > 0 && coarse >= full, "from the edge: {coarse} on the coarse grid, {full} at full size");
}

/// The clipping mask of a Rasterize that draws on the pixels of a supersampled export, its image being too
/// large for pixels of its own, keeps a fill thinner than one of them.
#[test]
fn the_clipping_mask_of_rasterize_keeps_a_thin_fill_on_the_pixels_of_an_export() {
    use super::raster::RASTERIZE_BUDGET;
    let opts = RenderOptions {
        background: Some([255; 4]),
        precise: true,
        supersample: true,
        supersample_by: Some(2),
        rasterize_bands: false,
        ..Default::default()
    };
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144, "clippingMask": true});
    let d = doc_with(Rect::new(20.0, 49.9, 80.0, 50.1), Color::BLACK, vec![("rasterize", params)]);
    let kept = RASTERIZE_BUDGET.replace(1.0);
    let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    RASTERIZE_BUDGET.set(kept);
    let ink: u32 = (45..55).map(|y| WHITE - lum(r.pixel(50, y))).sum();
    assert!(ink > 0 && ink <= WHITE, "a line no thicker than a pixel: {ink}");
}

/// Feather's wide fade is clear at the outline and full past its radius, keeps less in a corner than
/// beside a straight side, and is the same in a raster cropped to the view.
#[test]
fn a_wide_feather_fades_corners_more_than_sides_in_and_out_of_a_crop() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    let doc =
        |radius: f64| doc_with(Rect::new(20.0, 20.0, 80.0, 80.0), Color::BLACK, vec![("stylize.feather", json!({"radius": radius, "wide": true}))]);
    let feather = render(&doc(10.0));
    let row: Vec<u32> = (20..=50).map(|x| lum(feather.pixel(x, 50))).collect();
    assert!(row[0] > WHITE * 9 / 10, "the pixel on the outline is nearly clear: {row:?}");
    assert!(row[15] < WHITE / 20, "one and a half radii in, the object is solid: {row:?}");
    assert!(row.windows(2).all(|w| w[1] <= w[0]), "it darkens all the way in: {row:?}");
    let (side, corner) = (lum(feather.pixel(30, 50)), lum(feather.pixel(30, 30)));
    assert!(corner > side + WHITE / 10, "a radius in from a side {side}, from both sides of a corner {corner}");

    let (d, opts) = (doc(4.0), RenderOptions { background: None, artboards: false, ..Default::default() });
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    // The raster of the whole square takes more pixels than this, and that of the view less.
    let budget = PIXEL_CONTENT_BUDGET.replace(3000.0);
    let cropped = Renderer::new().render(&d, 20, 20, Affine::translate((-20.0, -40.0)), &opts);
    PIXEL_CONTENT_BUDGET.set(budget);
    for (x, y) in (0..20).flat_map(|x| (0..20).map(move |y| (x, y))) {
        let (seen, all) = (cropped.pixel(x, y)[3], whole.pixel(x + 20, y + 40)[3]);
        assert!(seen.abs_diff(all) <= 1, "({x}, {y}): {seen} in the crop and {all} in the whole raster");
    }
}

/// Feather's wide fade keeps the edge between a fill and its stroke sharp past the fade, where the
/// other fade blurs the two together.
#[test]
fn a_wide_feather_leaves_the_art_inside_it_sharp() {
    let beside = |effects: Vec<(&str, serde_json::Value)>| {
        let mut d = doc_with(Rect::new(20.0, 20.0, 80.0, 80.0), Color::BLACK, effects);
        let id = d.layers[0].children().unwrap()[0].id;
        // The stroke reaches from 10 to 30, and the fill shows from there.
        d.node_mut(id)
            .unwrap()
            .appearance
            .items
            .push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 20.0)));
        let img = render(&d);
        [img.pixel(29, 50), img.pixel(30, 50)]
    };
    let plain = beside(vec![]);
    assert_eq!(plain, [[255, 0, 0, 255], [0, 0, 0, 255]]);
    assert_eq!(beside(vec![("stylize.feather", json!({"radius": 4, "wide": true}))]), plain);
    assert_ne!(beside(vec![("stylize.feather", json!({"radius": 4}))]), plain);
}

/// The outline of a group that clips by its members' overlap is that overlap. Members that lie apart have
/// none, so the group has no outline to fade from, and both fades blur its art alike.
#[test]
fn a_wide_feather_blurs_art_without_an_outline() {
    let mut d = Document::new(100.0, 100.0);
    let halves = [Rect::new(30.0, 30.0, 48.0, 70.0), Rect::new(52.0, 30.0, 70.0, 70.0)].map(|half| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(half), look))
    });
    let mut group = Node::group(d.alloc_id(), halves.to_vec());
    group.extras_mut().clip_intersect = true;
    assert!(effects::clip_outline(&group).is_none());
    let id = group.id;
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    let sharp = render(&d);
    let mut feather = |wide| {
        d.node_mut(id).unwrap().appearance.effects =
            vec![Effect { id: "stylize.feather".into(), params: json!({"radius": 8, "wide": wide}), visible: true }];
        render(&d)
    };
    let plain = feather(false);
    let wide = feather(true);
    let edge = lum(plain.pixel(30, 50));
    assert!(lum(sharp.pixel(30, 50)) < edge && edge < WHITE, "Feather softens the left half's edge: {edge}");
    assert_eq!(wide.pixels, plain.pixels);
}

/// Feather's wide fade on a group follows the outline of the art that a symbol instance in it shows: it
/// gives the pixels of a square drawn in the instance's place, which the other fade does not.
#[test]
fn a_wide_feather_on_a_group_follows_the_symbol_instance_in_it() {
    let mut square = Document::new(60.0, 60.0);
    let path = shapes::rectangle(Rect::new(20.0, 20.0, 34.0, 34.0));
    let path = Node::path(square.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    square.insert(Some(square.layers[0].id), 0, path).unwrap();
    let instance = stamp_page(14.0, |_, square| Node::clone(&square));
    let feathered = |d: &Document, wide: bool| {
        let d = in_group(d.clone(), ("stylize.feather", json!({"radius": 4, "wide": wide})));
        Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels
    };
    let expected = feathered(&square, true);
    let other = most_off(&feathered(&square, false), &expected);
    assert!(other > 20, "the fades differ by {other} levels");
    let off = most_off(&feathered(&instance, true), &expected);
    assert!(off <= 2, "a pixel is {off} levels off that of the square");
}

/// Feather on a stroke that scatters a clip group fades a faint patch of the art as it fades an
/// opaque one, also where the raster is cropped to a view that leaves the opaque patch out.
#[test]
fn feather_fades_faint_brush_art_like_opaque_art_in_and_out_of_a_crop() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use vectorcraft_doc::NodeKind;

    let mut d = Document::new(200.0, 100.0);
    let mut square = |bounds: Rect, paint: Paint, opacity: f32| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(paint, Paint::None, 0.0));
        n.opacity = opacity;
        Arc::new(n)
    };
    let children = vec![
        square(Rect::new(-40.0, -20.0, 40.0, 20.0), Paint::None, 1.0),
        square(Rect::new(-40.0, -20.0, -10.0, 20.0), Paint::solid(Color::BLACK), 1.0),
        square(Rect::new(10.0, -20.0, 40.0, 20.0), Paint::solid(Color::BLACK), 0.25),
    ];
    let art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    let mut lib = vectorcraft_brush::library(&d);
    let scatter = vectorcraft_brush::Scatter { art, ..Default::default() };
    lib.push(vectorcraft_brush::Brush { name: "Patches".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) });
    vectorcraft_brush::store(&mut d, &lib);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some("Patches".into());
    // The line is as long as the art is wide, so one copy lies at the middle. The opaque patch is
    // at x 60 to 90 pt and the faint one at 110 to 140 pt, both at y 30 to 70 pt.
    let line = Node::path(d.alloc_id(), shapes::line(Point::new(60.0, 50.0), Point::new(140.0, 50.0)), ap);
    let id = line.id;
    d.insert(Some(d.layers[0].id), 0, line).unwrap();
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };

    for (fade, params) in [("plain", json!({"radius": 4})), ("wide", json!({"radius": 4, "wide": true}))] {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().effects = vec![Effect { id: "stylize.feather".into(), params, visible: true }];
        let whole = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts);
        assert!(whole.pixel(75, 50)[3] > 250, "{fade}: the opaque patch is solid in the middle: {:?}", whole.pixel(75, 50));
        for x in 60..90 {
            let (opaque, faint) = (whole.pixel(x, 50)[3], whole.pixel(x + 50, 50)[3]);
            assert!((f64::from(opaque) / 4.0 - f64::from(faint)).abs() <= 2.0, "{fade}, x {x}: {opaque} and {faint}");
        }

        // The pixel budget fits the cropped raster at full resolution.
        let budget = PIXEL_CONTENT_BUDGET.replace(3000.0);
        let cropped = Renderer::new().render(&d, 40, 50, Affine::translate((-105.0, -25.0)), &opts);
        PIXEL_CONTENT_BUDGET.set(budget);
        for (x, y) in (0..40).flat_map(|x| (0..50).map(move |y| (x, y))) {
            let (seen, all) = (cropped.pixel(x, y)[3], whole.pixel(x + 105, y + 25)[3]);
            assert!(seen.abs_diff(all) <= 1, "{fade}, ({x}, {y}): {seen} in the crop and {all} in the whole raster");
        }
    }
}

#[test]
fn feather_keeps_a_silhouette_thinner_than_a_pixel() {
    // A strip under half a pixel wide covers no pixel half: it still shows, not wiped out as all outline.
    let strip = Rect::new(20.0, 20.0, 20.4, 80.0);
    let ink = |fx: Vec<(&str, serde_json::Value)>| WHITE - lum(render(&doc_with(strip, Color::BLACK, fx)).pixel(20, 50));
    let (plain, feathered) = (ink(vec![]), ink(vec![("stylize.feather", json!({"radius": 0.1}))]));
    assert!(plain > 0, "the strip draws: {plain}");
    assert!(feathered > plain / 4, "feathered it keeps its ink: {feathered} of {plain}");
}

/// Shadows, outer glows, blurs and pixel effects filter the stroke's paint. Effects that clip
/// their result or need Rasterize's image bounds still take the stroke outline.
#[test]
fn stroke_row_filters_build_only_the_outlines_their_effects_need() {
    let cases = [
        ("stylize.dropShadow", json!({"blur": 4}), false),
        ("stylize.outerGlow", json!({"blur": 4}), false),
        ("blur.gaussian", json!({"radius": 3}), false),
        ("texture.craquelure", json!({}), false),
        ("stylize.innerGlow", json!({"blur": 4}), true),
        ("stylize.feather", json!({"radius": 3}), true),
        ("rasterize", json!({"useDocumentResolution": true, "clippingMask": true}), true),
    ];
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    for (effect, params, needs_outline) in cases {
        let mut doc = doc_with(Rect::new(24.5, 28.75, 68.25, 71.0), Color::BLACK, vec![]);
        let id = doc.layers[0].children().unwrap()[0].id;
        let appearance = &mut doc.node_mut(id).unwrap().appearance;
        *appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 7.0).into();
        appearance.stroke_mut().unwrap().effects.push(Effect { id: effect.into(), params, visible: true });
        let opts = RenderOptions::default();
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        let before = super::pixels::stroke_row_outlines();
        let cold = renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
        let drawn = super::pixels::stroke_row_outlines();
        let warm = renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
        assert!(cold.pixels.as_chunks::<4>().0.iter().any(|rgba| rgba[3] != 0), "{effect} shows the stroke");
        assert!(warm.pixels == cold.pixels, "{effect}: the warm frame changes pixels");
        actual.push((effect, drawn - before, super::pixels::stroke_row_outlines() - drawn));
        expected.push((effect, usize::from(needs_outline), usize::from(needs_outline)));
    }
    assert_eq!(actual, expected);
}

/// The copies of a stroke's clipped image are cut to one outline of the stroke, made once.
#[test]
fn the_copies_of_a_strokes_clipped_image_share_its_outline() {
    let outlines = |copies: u32| {
        let mut doc = doc_with(Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK, vec![]);
        let id = doc.layers[0].children().unwrap()[0].id;
        let appearance = &mut doc.node_mut(id).unwrap().appearance;
        *appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 7.0).into();
        let raster = json!({"useDocumentResolution": true, "background": "transparent", "clippingMask": true});
        for (id, params) in [("rasterize", raster), ("distort.transform", json!({"moveH": 8, "copies": copies}))] {
            appearance.stroke_mut().unwrap().effects.push(Effect { id: id.into(), params, visible: true });
        }
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        let before = super::pixels::stroke_row_outlines();
        renderer.render(&doc, 100, 100, Affine::IDENTITY, &RenderOptions::default());
        super::pixels::stroke_row_outlines() - before
    };
    assert_eq!([1, 5].map(outlines), [1, 1]);
}

#[test]
fn an_outer_glow_blurs_a_solid_silhouette_of_faint_art() {
    // GUARDS: the glow's strength comes from where the art is, not how opaque it is (a glow round a glow relies on it).
    let r = Rect::new(30.0, 30.0, 70.0, 70.0);
    let glow = |fill_opacity: f32| {
        let mut d = doc_with(r, Color::BLACK, vec![("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4}))]);
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = fill_opacity;
        render(&d).pixel(29, 50)
    };
    let (faint, opaque) = (glow(0.2), glow(1.0));
    assert_eq!(faint[1], opaque[1], "faint {faint:?}, opaque {opaque:?}");
    assert!(faint[1] < 210, "the glow reaches past the edge: {faint:?}");
}

#[test]
fn an_outer_glow_grows_its_silhouette_by_a_quarter_raster_pixel() {
    // GUARDS: the glows AI files export measure as the solid silhouette grown by a quarter of a pixel
    // of the document's raster grid, then blurred: a quarter point at 72 ppi, next to nothing at 720.
    let r = Rect::new(30.0, 30.0, 70.0, 70.0);
    let green_outside = |ppi: f64| {
        let mut d = doc_with(r, Color::BLACK, vec![("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4}))]);
        d.raster_effects_ppi = ppi;
        render(&d).pixel(27, 50)[1]
    };
    let (coarse, fine) = (green_outside(72.0), green_outside(720.0));
    assert!(coarse + 3 < fine, "the red glow is stronger at 72 ppi: 72 ppi {coarse}, 720 ppi {fine}");
}

#[test]
fn a_glow_glows_round_the_glows_before_it_in_the_stack() {
    // GUARDS: the second glow is of the art with the first glow, not of the bare art, as AI files and the SVG export draw it.
    let r = Rect::new(30.0, 30.0, 70.0, 70.0);
    let d = doc_with(
        r,
        Color::BLACK,
        vec![
            ("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 8})),
            ("stylize.outerGlow", json!({"color": "#0000ff", "mode": "normal", "opacity": 100, "blur": 2})),
        ],
    );
    let p = render(&d).pixel(22, 50);
    assert!(p[2] > p[0] + 100, "8 pt out, the tight blue glow round the red one shows: {p:?}");
}

#[test]
fn a_glow_too_large_for_a_full_size_raster_keeps_its_solid_silhouette() {
    // GUARDS: at 40× the glow's raster passes the 4 Mpx budget and is made coarser instead of falling back to the
    // filter layer, which blurs the faint alpha.
    let r = Rect::new(30.0, 30.0, 70.0, 70.0);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::translate((-1100.0, -1900.0)) * Affine::scale(40.0);
    let glow = |fill_opacity: f32| {
        let mut d = doc_with(r, Color::BLACK, vec![("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4}))]);
        let id = d.layers[0].children().unwrap()[0].id;
        d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = fill_opacity;
        Renderer::new().render(&d, 200, 200, view, &opts).pixel(60, 100)
    };
    let (faint, opaque) = (glow(0.2), glow(1.0));
    assert!(faint[1].abs_diff(opaque[1]) <= 2, "faint {faint:?}, opaque {opaque:?}");
    assert!(faint[1] < 210, "the glow reaches past the edge: {faint:?}");
}

/// A group with effect `outer` round a black 40 pt square with effect `inner`, in the middle of a
/// 100 pt page, and the group's id.
fn effect_round_a_member_effect(outer: (&str, serde_json::Value), inner: (&str, serde_json::Value)) -> (Document, vectorcraft_doc::NodeId) {
    let effect = |(id, params): (&str, serde_json::Value)| Effect { id: id.into(), params, visible: true };
    let mut d = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0));
    let mut member = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    member.appearance.effects = vec![effect(inner)];
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
    group.appearance.effects = vec![effect(outer)];
    let (id, layer) = (group.id, d.layers[0].id);
    d.insert(Some(layer), 0, group).unwrap();
    (d, id)
}

/// The glow or shadow of a group whose raster is made coarser to stay within the budget reaches as
/// far round a member's shadow, glow or blur as the one made at full size (#14336).
#[test]
fn a_coarser_glow_or_shadow_reaches_as_far_round_a_members_effect() {
    use super::renderer::SHADOW_PIXEL_BUDGET;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let glow = || ("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 5}));
    let shadow = || ("stylize.dropShadow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "x": 6, "y": 0, "blur": 5}));
    for outer in [glow(), shadow()] {
        for inner in [
            ("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 5})),
            ("stylize.outerGlow", json!({"color": "#00ff00", "mode": "normal", "blur": 5})),
            ("blur.gaussian", json!({"radius": 5})),
        ] {
            let label = format!("{} round {}", outer.0, inner.0);
            let (d, id) = effect_round_a_member_effect(outer.clone(), inner);
            // The raster's scale, and the last pixel painted in the row through the middle.
            let drawn = |budget: Option<f64>| {
                let kept = SHADOW_PIXEL_BUDGET.get();
                SHADOW_PIXEL_BUDGET.set(budget.unwrap_or(kept));
                let mut r = Renderer::new();
                let image = r.render(&d, 400, 400, Affine::scale(4.0), &opts);
                SHADOW_PIXEL_BUDGET.set(kept);
                let scale = r.shadows.values().find(|e| e.node.id() == id).unwrap().scale;
                (scale, (0..400).rev().find(|x| lum(image.pixel(*x, 200)) + 12 < WHITE).unwrap())
            };
            let ((full, reach), (coarse, coarse_reach)) = (drawn(None), drawn(Some(40_000.0)));
            assert!(full == 1.0 && coarse > 1.0, "{label}: scales {full} and {coarse}");
            assert!(reach > 280, "{label}: it shows past the square: {reach}");
            assert!(reach.abs_diff(coarse_reach) <= 4, "{label}: within a point: {reach} at full size, {coarse_reach} coarser");
        }
    }
}

/// A page with a group round a horizontal hairline from (30, 40) to (70, 40), thinner than half a
/// pixel and with the effects `own`: the group casts a shadow 20 pt below it.
fn group_shadow_of_a_hairline(own: Vec<Effect>) -> (Document, vectorcraft_doc::NodeId) {
    let mut d = Document::new(100.0, 100.0);
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.02);
    let mut line = Node::path(d.alloc_id(), shapes::line(Point::new(30.0, 40.0), Point::new(70.0, 40.0)), stroke);
    line.appearance.effects = own;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(line)]);
    let shadow = json!({"mode": "normal", "opacity": 100, "x": 0, "y": 20, "blur": 3});
    group.appearance.effects = vec![Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true }];
    let (id, layer) = (group.id, d.layers[0].id);
    d.insert(Some(layer), 0, group).unwrap();
    (d, id)
}

/// A shadow of a hairline's own, tight around it.
fn tight_shadow() -> Effect {
    Effect { id: "stylize.dropShadow".into(), params: json!({"mode": "normal", "opacity": 100, "x": 0, "y": 0, "blur": 1}), visible: true }
}

/// A blur of a hairline's own.
fn slight_blur() -> Effect {
    Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true }
}

/// A hairline thinner than half a pixel, plain or with an effect of its own, casts as dense a
/// shadow from a coarser raster as from one at full size: the least width it is drawn at doesn't
/// grow with the raster's pixels.
#[test]
fn a_hairlines_coarser_shadow_is_as_dense_as_at_full_size() {
    use super::renderer::SHADOW_PIXEL_BUDGET;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for (label, own) in [("plain", vec![]), ("with a shadow", vec![tight_shadow()]), ("blurred", vec![slight_blur()])] {
        let (d, id) = group_shadow_of_a_hairline(own);
        // The raster's scale, and how much darker than the page the middle of the shadow is.
        let drawn = |budget: f64| {
            let kept = SHADOW_PIXEL_BUDGET.replace(budget);
            let mut r = Renderer::new();
            let image = r.render(&d, 400, 400, Affine::scale(4.0), &opts);
            SHADOW_PIXEL_BUDGET.set(kept);
            let scale = r.shadows.values().find(|e| e.node.id() == id).unwrap().scale;
            (scale, WHITE - (220..260).map(|y| lum(image.pixel(200, y))).min().unwrap())
        };
        let ((full, dense), (coarse, coarse_dense)) = (drawn(SHADOW_PIXEL_BUDGET.get()), drawn(4_000.0));
        assert!(full == 1.0 && coarse > 1.0, "{label}: scales {full} and {coarse}");
        assert!(dense > 9, "{label}: the shadow shows: {dense}");
        assert!(coarse_dense * 2 < dense * 3, "{label}: {dense} at full size, {coarse_dense} coarser");
        assert!(coarse_dense * 3 > dense * 2, "{label}: {dense} at full size, {coarse_dense} coarser");
    }
}

/// The raster of a hairline's own shadow or blur made for its group's coarser silhouette at 800%,
/// where the hairline itself is out of view, is not drawn at 400%, where the pixels are as large
/// but the hairline's least width is another.
#[test]
fn a_members_raster_made_for_a_coarser_silhouette_is_made_again_at_another_zoom() {
    use super::renderer::SHADOW_PIXEL_BUDGET;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let at_400 = Affine::scale(4.0);
    for (label, own) in [("shadow", tight_shadow()), ("blur", slight_blur())] {
        let (d, id) = group_shadow_of_a_hairline(vec![own]);
        let mut r = Renderer::new();
        let budget = SHADOW_PIXEL_BUDGET.replace(12_000.0);
        r.render(&d, 400, 400, Affine::translate((-200.0, -400.0)) * Affine::scale(8.0), &opts);
        SHADOW_PIXEL_BUDGET.set(budget);
        let group = r.shadows.values().find(|e| e.node.id() == id).unwrap();
        assert!(group.scale == 2.0, "{label}: the silhouette is drawn at 400%: {}", group.scale);
        assert_eq!(r.shadows.len() + r.pixel_fx.len(), 2, "{label}: the member's raster is kept");
        let zoomed = r.render(&d, 400, 400, at_400, &opts);
        assert!(zoomed.pixels == Renderer::new().render(&d, 400, 400, at_400, &opts).pixels, "{label}: 400% draws as a fresh render");
    }
}

/// While interacting, a moved group draws the coarser glow round its member's shadow from the
/// raster of an earlier frame: the silhouette drawn to compare with the kept one
/// (`move_shadow`) measures the member's shadow as the kept one did (`shadow_raster`).
#[test]
fn a_moved_group_draws_its_coarser_glow_round_a_members_shadow_from_the_kept_raster() {
    use super::renderer::SHADOW_PIXEL_BUDGET;
    let glow = ("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 5}));
    let (d, id) = effect_round_a_member_effect(glow, ("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 5})));
    let mut after = d.clone();
    after.node_mut(id).unwrap().transform(Affine::translate((3.0, 1.0)), false);
    let (view, still) = (Affine::scale(4.0), RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    let live = RenderOptions { interacting: true, ..still.clone() };
    let budget = SHADOW_PIXEL_BUDGET.replace(40_000.0);
    let mut r = Renderer::new();
    r.render(&d, 400, 400, view, &still);
    let moved = r.render(&after, 400, 400, view, &live);
    let fresh = Renderer::new().render(&after, 400, 400, view, &still);
    SHADOW_PIXEL_BUDGET.set(budget);
    let kept: Vec<_> = r.shadows.values().filter(|e| e.node.id() == id).map(|e| (e.scale > 1.0, e.moved)).collect();
    assert_eq!(kept, [(true, true)], "the group's coarser glow moved with it");
    assert!(moved.pixels == fresh.pixels, "the moved glow is the one drawn again");
}

#[test]
fn thirty_stacked_glows_draw_thirty_silhouettes_cached_or_not() {
    // GUARDS: each glow is of the content with the glows before it; drawing those again for every glow costs 2^n.
    // A shape draws through the shadow cache, a symbol instance without it (the filter layers).
    // Each glow's silhouette is drawn once.
    let glows: Vec<(&str, serde_json::Value)> =
        (0..30).map(|k| ("stylize.outerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 20, "blur": 1 + k % 4}))).collect();
    let shape = doc_with(Rect::new(30.0, 30.0, 70.0, 70.0), Color::BLACK, glows.clone());
    let mut instanced = Document::new(100.0, 100.0);
    let art = Node::path(
        instanced.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    instanced.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: std::sync::Arc::new(art) });
    let mut instance =
        Node::new(instanced.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((30.0, 30.0)) });
    instance.appearance.effects = glows.into_iter().map(|(id, p)| Effect { id: id.into(), params: p, visible: true }).collect();
    let l = instanced.layers[0].id;
    instanced.insert(Some(l), 0, instance).unwrap();
    for d in [&shape, &instanced] {
        let before = super::renderer::silhouettes();
        let p = render(d).pixel(25, 50);
        let drawn = super::renderer::silhouettes() - before;
        assert_eq!(drawn, 30, "silhouettes drawn for 30 glows");
        assert!(p[1] < 250, "the glows show: {p:?}");
    }
}

#[test]
fn hidden_effects_are_ignored_and_outline_mode_draws_the_original_path() {
    let r = Rect::new(30.0, 30.0, 70.0, 70.0);
    let mut d = doc_with(r, Color::BLACK, vec![("distort.transform", json!({"moveH": -25}))]);
    let id = d.layers[0].children().unwrap()[0].id;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let img = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    // Outline view draws the path where it is, not where its Transform effect moves it.
    assert!(lum(img.pixel(30, 50)) < 400, "the original path's left edge is drawn");
    assert_eq!(lum(img.pixel(5, 50)), WHITE, "the moved path's left edge is not drawn");
    d.node_mut(id).unwrap().appearance.effects[0].visible = false;
    let img = render(&d);
    assert_eq!(lum(img.pixel(50, 50)), 0);
    assert_eq!(lum(img.pixel(10, 50)), WHITE);
}

/// In Outline view a path with a Transform effect is drawn where a click picks it: on its own
/// edge, not where the effect moves it.
#[test]
fn outline_view_draws_a_path_with_effects_where_a_click_picks_it() {
    use vectorcraft_doc::hit::{HitOptions, hit_test};
    let d = doc_with(Rect::new(30.0, 30.0, 70.0, 70.0), Color::BLACK, vec![("distort.transform", json!({"moveH": -25}))]);
    let outline = HitOptions { outline: true, ..HitOptions::default() };
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline: true, ..Default::default() };
    let img = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    for (x, picked) in [(30.0, true), (5.0, false)] {
        assert_eq!(hit_test(&d, Point::new(x, 50.0), outline).is_some(), picked, "picked at x {x}");
        let px = img.pixel(x as u32, 50);
        assert_eq!(lum(px) < 400, picked, "drawn at x {x}: {px:?}");
    }
}

#[test]
fn visual_bounds_include_shadow() {
    let d = doc_with(Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK, vec![("stylize.dropShadow", json!({"x": 7, "y": 7, "blur": 5}))]);
    let n = &d.layers[0].children().unwrap()[0];
    let b = super::visual_bounds(&d.symbol_boxes(), n).unwrap();
    assert!(b.x1 >= 10.0 + 7.0 + 7.5 - 1e-9);
}

/// A shadow after a 3D effect reaches as far past the solid as it says, once: the solid's art keeps
/// the raster effects that follow the 3D effect, and the object paints them over that art.
#[test]
fn a_shadow_after_a_3d_effect_reaches_past_the_solid_once() {
    let r = Rect::new(40.0, 40.0, 60.0, 60.0);
    let extrude = ("threeD.extrude", json!({"depth": 20.0, "position": "isometricTop"}));
    let shadow = ("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0}));
    let measure = |d: &Document| super::cull_bounds(&d.symbol_boxes(), &d.layers[0].children().unwrap()[0]).unwrap();
    let solid = measure(&doc_with(r, Color::BLACK, vec![extrude.clone()]));
    let shadowed = measure(&doc_with(r, Color::BLACK, vec![extrude, shadow]));
    assert_eq!(shadowed.union(solid), shadowed);
    let grown = [solid.x0 - shadowed.x0, solid.y0 - shadowed.y0, shadowed.x1 - solid.x1, shadowed.y1 - solid.y1];
    assert!(grown.iter().all(|g| *g <= 20.0 + 1e-6) && grown.iter().any(|g| *g >= 20.0 - 1e-6), "{solid:?} {shadowed:?}");
}

/// Revolve builds no art from type: the type draws its glyphs, and its bounds hold them.
#[test]
fn revolved_type_is_measured_by_the_glyphs_it_draws() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let _fonts = fonts_steady();
    let mut d = Document::new(100.0, 100.0);
    let style = CharStyle { size: 30.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(20.0, 60.0), "KW", style))));
    n.appearance.effects = vec![Effect { id: "threeD.revolve".into(), params: json!({}), visible: true }];
    let l = d.layers[0].id;
    let id = d.insert(Some(l), 0, n).unwrap();
    let (img, b) = with_fonts_unchanged(|| (render(&d), super::cull_bounds(&d.symbol_boxes(), d.node(id).unwrap()).unwrap()));
    let inked: Vec<(u32, u32)> = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| img.pixel(x, y)[0] < 250).collect();
    assert!(!inked.is_empty());
    assert!(inked.iter().all(|&(x, y)| b.inflate(1.0, 1.0).contains(craft_geom::Point::new(f64::from(x), f64::from(y)))), "{b:?}");
}

/// An export crops to the solid a 3D effect draws on type, not to the letters, and so does
/// Object › Rasterize.
#[test]
fn an_export_and_rasterize_hold_the_solid_of_3d_type() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let _fonts = fonts_steady();
    let mut d = Document::new(100.0, 100.0);
    let style = CharStyle { size: 30.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(20.0, 60.0), "K", style))));
    let letters = with_fonts_unchanged(|| crate::encode::art_bounds(&doc_of(&mut d.clone(), n.clone())).unwrap());
    n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 60.0, "position": "isometricTop"}), visible: true }];
    let solid_doc = doc_of(&mut d, n.clone());
    let (solid, rasterized) = with_fonts_unchanged(|| {
        let n = &solid_doc.layers[0].children().unwrap()[0];
        (crate::encode::art_bounds(&solid_doc).unwrap(), crate::drawn_bounds(&solid_doc, n).unwrap())
    });
    assert!(solid.width() > letters.width() + 15.0, "{letters:?} {solid:?}");
    assert!(rasterized.width() > letters.width() + 15.0, "{letters:?} {rasterized:?}");
}

/// A symbol instance, a blend and a clipping group with Extrude & Bevel, alone or in a group, draw
/// their solids on the canvas, in an export and in Object › Rasterize, not their flat art.
#[test]
fn a_symbol_instance_a_blend_and_a_clipping_group_draw_their_solids() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeId, NodeKind, Symbol};
    let square = |x: f64, y: f64| {
        Arc::new(Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0),
        ))
    };
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: square(0.0, 0.0) });
    let mut clip = (*square(30.0, 30.0)).clone();
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() });
    let instance = NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::translate((40.0, 40.0)) };
    let clipped = NodeKind::Group { children: vec![Arc::new(clip), square(20.0, 20.0)], clip: true };
    let in_group = |kind: NodeKind| NodeKind::Group { children: vec![Arc::new(Node::new(NodeId(0), kind)), square(100.0, 100.0)], clip: false };
    let kinds = [
        ("a symbol instance", instance.clone()),
        ("a blend", NodeKind::Blend { children: vec![square(30.0, 30.0), square(60.0, 40.0)], spec }),
        ("a clipping group", clipped.clone()),
        ("a group holding a symbol instance", in_group(instance)),
        ("a group holding a clipping group", in_group(clipped)),
    ];
    for (what, kind) in kinds {
        let mut n = Node::new(d.alloc_id(), kind);
        let flat = crate::encode::art_bounds(&doc_of(&mut d.clone(), n.clone())).unwrap();
        n.appearance.effects =
            vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 60.0, "position": "isometricTop"}), visible: true }];
        let solid_doc = doc_of(&mut d.clone(), n);
        let n = &solid_doc.layers[0].children().unwrap()[0];
        let (solid, rasterized) = (crate::encode::art_bounds(&solid_doc).unwrap(), crate::drawn_bounds(&solid_doc, n).unwrap());
        let size = |r: Rect| r.width() + r.height();
        assert!(size(solid) > size(flat) + 20.0, "{what}: {flat:?} {solid:?}");
        assert!(size(rasterized) > size(flat) + 20.0, "{what}: {flat:?} {rasterized:?}");
        // The renderer builds the solid from the object itself, with the document's symbols, as
        // the effect builds it: one solid built, not the object's art drawn again with the effect.
        let built = vectorcraft_effects::solid_art_in(Some(&solid_doc), n).and_then(|a| a.visual_bounds()).unwrap();
        assert!((solid.x0 - built.x0).abs() < 1.0 && (solid.x1 - built.x1).abs() < 1.0, "{what}: {built:?} {solid:?}");
        let mut r = Renderer::new();
        r.art_bounds_on(&solid_doc, Rect::new(0.0, 0.0, 200.0, 200.0));
        assert_eq!(r.stats.three_d_built, 1, "{what}");
    }
}

/// A loaded file can hold a 3D effect on art past the limits commands check: a blend of more
/// than 4,096 objects, art nested more than 64 levels deep in a clipping group. The art then draws
/// as it does without the effect, and drawing it does not fail.
#[test]
fn art_past_the_three_d_limits_draws_as_without_the_effect() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeId, NodeKind};
    let square = |x: f64| {
        Arc::new(Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0),
        ))
    };
    let mut clip = (*square(0.0)).clone();
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut deep = (*square(0.0)).clone();
    for _ in 0..200 {
        deep = Node::group(NodeId(0), vec![Arc::new(deep)]);
    }
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() });
    let kinds = [
        ("a blend of 6,000 objects", NodeKind::Blend { children: (0..6).map(|i| square(30.0 * i as f64)).collect(), spec }),
        ("art 200 levels deep in a clip", NodeKind::Group { children: vec![Arc::new(clip), Arc::new(deep)], clip: true }),
    ];
    let d = Document::new(200.0, 200.0);
    for (what, kind) in kinds {
        let mut n = Node::new(NodeId(500), kind);
        let flat = crate::encode::art_bounds(&doc_of(&mut d.clone(), n.clone())).unwrap();
        n.appearance.effects =
            vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 60.0, "position": "isometricTop"}), visible: true }];
        let loaded = doc_of(&mut d.clone(), n);
        let n = &loaded.layers[0].children().unwrap()[0];
        assert!(vectorcraft_effects::validate_three_d_in(Some(&loaded), n, "threeD.extrude", &json!({})).is_err(), "{what}");
        assert_eq!(crate::encode::art_bounds(&loaded), Some(flat), "{what}");
        assert!(crate::drawn_bounds(&loaded, n).is_some(), "{what}");
    }
}

fn doc_of(d: &mut Document, n: Node) -> Document {
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d.clone()
}

/// A shadow on a fill after its own 3D effect is drawn on the fill's solid and reaches past it
/// once: Object › Rasterize takes the solid and the shadow, no more.
#[test]
fn a_fills_shadow_after_its_3d_effect_reaches_past_its_solid_once() {
    let mut d = doc_with(Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK, vec![]);
    let id = d.layers[0].children().unwrap()[0].id;
    let fill = |shadow: bool| {
        let mut fx = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0, "position": "isometricTop"}), visible: true }];
        if shadow {
            fx.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 20, "y": 0, "blur": 0}), visible: true });
        }
        fx
    };
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().effects = fill(false);
    let solid = crate::drawn_bounds(&d, d.node(id).unwrap()).unwrap();
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().effects = fill(true);
    let shadowed = crate::drawn_bounds(&d, d.node(id).unwrap()).unwrap();
    let grown = [solid.x0 - shadowed.x0, solid.y0 - shadowed.y0, shadowed.x1 - solid.x1, shadowed.y1 - solid.y1];
    assert!(grown.iter().all(|g| *g <= 20.0 + 1e-6) && grown.iter().any(|g| *g >= 20.0 - 1e-6), "{solid:?} {shadowed:?}");
}

/// A fill's own 3D effect leaves the brushed stroke drawn with its brush: Object › Rasterize, exports
/// and culling take the brush's art in, and Rasterize and exports no more than the solid and that
/// art.
#[test]
fn a_brushed_stroke_beside_a_fills_3d_effect_is_measured_with_its_brush() {
    let mut d = doc_with(Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK, vec![]);
    let id = d.layers[0].children().unwrap()[0].id;
    {
        let n = d.node_mut(id).unwrap();
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0)));
        if let Some(vectorcraft_doc::AppearanceItem::Stroke(s)) = n.appearance.items.last_mut() {
            s.brush = Some("10 pt. Oval".into());
        }
        n.appearance.fill_mut().unwrap().effects =
            vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0, "position": "isometricTop"}), visible: true }];
    }
    let n = d.node(id).unwrap();
    let brush = vectorcraft_brush::expand(&d, n).and_then(|art| art.visual_bounds()).unwrap();
    let symbols = d.symbol_boxes();
    let rasterized = crate::drawn_bounds(&d, n).unwrap();
    let exported = crate::effect_bounds(&symbols, n).unwrap();
    for (what, b) in [("Rasterize", rasterized), ("exports", exported), ("culling", super::cull_bounds(&symbols, n).unwrap())] {
        assert_eq!(b.union(brush), b, "{what}: {b:?} holds the brush's art {brush:?}");
    }
    // The solid alone, without the stroke: what else may be measured.
    let mut plain = d.clone();
    plain.node_mut(id).unwrap().appearance.items.retain(|i| !matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_)));
    let solid = crate::drawn_bounds(&plain, plain.node(id).unwrap()).unwrap();
    let most = solid.union(brush).inflate(1.0, 1.0);
    for (what, b) in [("Rasterize", rasterized), ("exports", exported)] {
        assert_eq!(most.union(b), most, "{what}: {b:?} no more than the solid and the brush's art {most:?}");
    }
}

/// Beside a fill's own 3D effect, an 8 pt stroke with a shadow of 20 pt reaches 24 pt past its path:
/// Object › Rasterize takes no room for miters longer than the square's corners have.
#[test]
fn a_stroke_with_a_shadow_beside_a_fills_3d_effect_is_measured_as_drawn() {
    let square = Rect::new(40.0, 40.0, 60.0, 60.0);
    let mut d = doc_with(square, Color::BLACK, vec![]);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().effects =
        vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0, "position": "isometricTop"}), visible: true }];
    let solid = crate::drawn_bounds(&d, d.node(id).unwrap()).unwrap();
    let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 8.0);
    stroke.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 20, "y": 0, "blur": 0}), visible: true });
    d.node_mut(id).unwrap().appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
    let shadowed = square.inflate(24.0, 24.0);
    let drawn = crate::drawn_bounds(&d, d.node(id).unwrap()).unwrap();
    assert!(drawn.inflate(1e-6, 1e-6).contains_rect(shadowed), "{drawn:?} holds the stroke's shadow {shadowed:?}");
    let most = solid.union(shadowed).inflate(1.0, 1.0);
    assert!(most.contains_rect(drawn), "{drawn:?} is no more than the solid and the stroke's shadow {most:?}");
}

/// The renderer measures a 3D object with Crop Marks as the free measure does: by the marks and
/// the object, which paints its own shadow inside them, counted once.
#[test]
fn the_renderer_measures_3d_art_with_crop_marks_as_drawn() {
    let fx = vec![
        ("threeD.extrude", json!({"depth": 30.0, "position": "isometricTop"})),
        ("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0})),
        (crate::effects::CROP_MARKS, json!({})),
    ];
    let d = doc_with(Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK, fx);
    let n = d.layers[0].children().unwrap()[0].clone();
    let symbols = d.symbol_boxes();
    let free = super::cull_bounds(&symbols, &n).unwrap();
    assert_eq!(Renderer::new().bounds_of(&symbols, &n), Some(free));
}

/// Vector Halftone draws dots in place of a 3D effect's solid: the renderer doesn't measure the
/// object by art it holds to draw it with, and measures it as the free measure does.
#[test]
fn the_renderer_measures_3d_art_with_vector_halftone_as_drawn() {
    let fx = vec![("threeD.extrude", json!({"depth": 30.0, "position": "isometricTop"})), (crate::effects::addons::halftone::HALFTONE, json!({}))];
    let d = doc_with(Rect::new(40.0, 40.0, 60.0, 60.0), Color::BLACK, fx);
    let n = d.layers[0].children().unwrap()[0].clone();
    let symbols = d.symbol_boxes();
    let free = super::cull_bounds(&symbols, &n).unwrap();
    let mut r = Renderer::new();
    // A consistency check: measured from the dots' art, the bounds come out the same.
    assert_eq!(r.bounds_of(&symbols, &n), Some(free));
    assert_eq!(r.measured_bytes(), 0, "no art held");
}

/// A renderer measures the art over each artboard as [`crate::encode::art_bounds_on`] does, and
/// builds each 3D solid once for every artboard it measures.
#[test]
fn a_renderer_measures_the_art_on_each_artboard_building_each_solid_once() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let boards = 30;
    for i in 0..boards {
        let x = f64::from(i) * 100.0;
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x + 30.0, 30.0, x + 60.0, 60.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects =
            vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 40.0, "position": "isometricTop"}), visible: true }];
        d.insert(Some(l), 0, n).unwrap();
    }
    let mut r = Renderer::new();
    for i in 0..boards {
        let rect = Rect::new(f64::from(i) * 100.0, 0.0, f64::from(i) * 100.0 + 100.0, 100.0);
        assert_eq!(r.art_bounds_on(&d, rect), crate::encode::art_bounds_on(&d, rect), "artboard {i}");
    }
    assert_eq!(r.stats.three_d_built, boards as usize, "each solid built once");
}

/// A 3D object measured but not drawn (off the view) doesn't keep its art past the frame: what is
/// kept is what is drawn.
#[test]
fn only_drawn_3d_art_is_kept() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let mut ids = vec![];
    for x in [30.0, 530.0] {
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x, 30.0, x + 30.0, 60.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
        ids.push(d.insert(Some(l), 0, n).unwrap());
    }
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    let kept = |r: &Renderer, id| {
        let n = d.layers[0].children().unwrap().iter().find(|c| c.id == id).unwrap();
        r.fx_arts.contains_key(&(Arc::as_ptr(n) as usize))
    };
    assert!(kept(&r, ids[0]), "drawn, kept");
    assert!(!kept(&r, ids[1]), "off the view, let go");
    assert!(r.measured.is_empty());
}

/// Art made to measure objects is held within a budget: past it, objects are measured and their
/// art is made again if they are drawn.
#[test]
fn measured_art_is_held_within_its_budget() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    for i in 0..20 {
        let x = 500.0 + f64::from(i) * 40.0;
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x, 30.0, x + 30.0, 60.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
        d.insert(Some(l), 0, n).unwrap();
    }
    let symbols = d.symbol_boxes();
    let mut r = Renderer::new();
    let one = {
        let n = &d.layers[0].children().unwrap()[0];
        r.bounds_of(&symbols, n);
        r.measured_bytes
    };
    r.let_go_of_measured();
    r.measured_budget = one * 3;
    for n in d.layers[0].children().unwrap() {
        r.bounds_of(&symbols, n);
    }
    assert!(r.measured_bytes <= one * 3 && r.measured.len() <= 3, "{} bytes in {} entries", r.measured_bytes, r.measured.len());
    // Every object is measured right, those past the budget too, and draws as a new renderer
    // draws it, its art made again.
    for n in d.layers[0].children().unwrap() {
        assert_eq!(r.bounds_of(&symbols, n), super::cull_bounds(&symbols, n), "{:?}", n.id);
    }
    let (view, opts) = (Affine::translate((-500.0, 0.0)), RenderOptions::default());
    let drawn = r.render(&d, 800, 100, view, &opts).pixels;
    assert!(drawn == Renderer::new().render(&d, 800, 100, view, &opts).pixels);
}

/// A group Transform makes its member's 3D art to measure the transformed bounds.
#[test]
fn measuring_a_transformed_group_counts_its_members_3d_art() {
    let mut d = Document::new(100.0, 100.0);
    let mut member = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 45.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    member.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: json!({"depth": 20}), visible: true });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"rotate": 30}), visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let group = &d.layers[0].children().unwrap()[0];
    let symbols = d.symbol_boxes();
    let mut r = Renderer::new();

    let measured = r.bounds_of(&symbols, group).unwrap();
    assert_eq!(r.stats.three_d_built, 1, "measurement made the member's 3D art");
    assert_eq!(r.bounds_of(&symbols, group), Some(measured));
    assert_eq!(r.stats.three_d_built, 1, "cached bounds build no more art");
}

/// An edit to 3D objects the frame doesn't draw (hidden, in a hidden group, drawn hidden) builds
/// nothing to measure them, and changes nothing.
#[test]
fn an_edit_out_of_sight_builds_nothing() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let extruded = |d: &mut Document, x: f64| {
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x, 30.0, x + 20.0, 50.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
        n
    };
    let mut hidden = extruded(&mut d, 10.0);
    hidden.visible = false;
    let member = extruded(&mut d, 40.0);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
    group.visible = false;
    let drawn_hidden = extruded(&mut d, 70.0);
    let ids = [d.insert(Some(l), 0, hidden).unwrap(), group.children().unwrap()[0].id, d.insert(Some(l), 0, drawn_hidden).unwrap()];
    d.insert(Some(l), 0, group).unwrap();
    let opts = RenderOptions { hidden: [ids[2]].into(), ..Default::default() };
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let mut e = d.clone();
    for id in ids {
        e.node_mut(id).unwrap().appearance.effects[0].params = json!({"depth": 5.0});
    }
    let built = r.stats.three_d_built;
    assert_eq!(r.changed(&d, &e, &opts), crate::Changed::Nothing);
    assert_eq!((r.stats.three_d_built - built, r.measured.len()), (0, 0));
}

/// The bounds of 3D art kept for a pass that only measures stay as many as the art still held.
#[test]
fn a_measuring_pass_keeps_the_bounds_of_held_art_only() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    for i in 0..3000 {
        let x = f64::from(i) * 30.0;
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x, 30.0, x + 20.0, 50.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 2.0}), visible: true }];
        d.insert(Some(l), 0, n).unwrap();
    }
    let symbols = d.symbol_boxes();
    let mut r = Renderer::new();
    // Nothing measured is held: the art is let go once measured.
    r.measured_budget = 0;
    for n in d.layers[0].children().unwrap() {
        r.bounds_of(&symbols, n);
    }
    assert_eq!(r.stats.three_d_built, 3000);
    assert!(r.three_d_bounds.len() <= 1024, "{} kept", r.three_d_bounds.len());
}

/// While its 3D art is held, a pass that only measures sweeps the bounds kept for 3D art each time
/// they double, not on every new art past a size.
#[test]
fn a_measuring_pass_sweeps_the_bounds_of_held_art_as_they_double() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    for i in 0..3000 {
        let x = f64::from(i) * 30.0;
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x, 30.0, x + 20.0, 50.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 2.0}), visible: true }];
        d.insert(Some(l), 0, n).unwrap();
    }
    let mut r = Renderer::new();
    // Held here, as the art kept to draw is.
    let held: Vec<_> = d.layers[0].children().unwrap().iter().map(|n| r.measured_fx_art(&d.symbol_boxes(), n)).collect();
    assert_eq!((held.len(), r.three_d_bounds.len()), (3000, 3000));
    assert!(r.three_d_sweeps <= 2, "{} sweeps", r.three_d_sweeps);
}

/// The boxes kept for objects with a guide that the view hides are swept each time they double, not on
/// every new box past a size, and a sweep lets go of the boxes of objects that are gone.
#[test]
fn the_boxes_of_objects_with_hidden_guides_are_swept_as_they_double() {
    let mut d = Document::new(100.0, 100.0);
    let hidden = crate::view_items::ViewItems { templates: false, guides: true };
    let mut groups = Vec::new();
    for _ in 0..3000 {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), black);
        let mut guide = Node { id: d.alloc_id(), ..square.clone() };
        let vectorcraft_doc::NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("a path") };
        *is_guide = true;
        groups.push(Arc::new(Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(guide)])));
    }
    let symbols = d.symbol_boxes();
    let mut r = Renderer::new();
    for n in &groups {
        assert!(r.shown_bounds(&symbols, n, n, hidden, true).is_some(), "the square is drawn");
    }
    assert_eq!(r.shown_bounds.len(), 3000);
    assert!(r.shown_sweeps <= 2, "{} sweeps", r.shown_sweeps);
    groups.truncate(100);
    r.let_go_of_measured();
    assert_eq!((r.shown_bounds.len(), r.shown_kept), (100, 100));
}

/// A renderer checks the brush library between frames only once it has measured 3D art or a brushed
/// stroke, and again only after measuring one since the library last changed.
#[test]
fn the_brush_library_is_checked_only_after_3d_art_or_a_brushed_stroke_is_measured() {
    let mut d = doc_with(Rect::new(30.0, 30.0, 60.0, 60.0), Color::BLACK, vec![]);
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(r.brush_library, None);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
    r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert!(r.brush_library.is_some());
    // A library changed: the bounds measured with the old one go, and so does its key.
    let mut lib = vectorcraft_brush::library(&d);
    lib.retain(|b| b.name != "3 pt. Round");
    vectorcraft_brush::store(&mut d, &lib);
    r.check_symbols(&d);
    assert_eq!(r.brush_library, None);
    // A brushed stroke is measured by its brush.
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    d.node_mut(id).unwrap().appearance = look.clone().into();
    r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(r.brush_library, None);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    d.node_mut(id).unwrap().appearance = look.into();
    r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert!(r.brush_library.is_some());
}

/// A path whose art brush shows a symbol is measured again when the symbol's art changes: the bounds
/// a renderer keeps leave the room of the symbol's new art.
#[test]
fn a_brush_that_shows_a_symbol_is_measured_again_when_the_symbol_changes() {
    let dot = |half: f64| {
        let square = shapes::rectangle(Rect::new(-5.0, -half, 5.0, half));
        Arc::new(Node::path(vectorcraft_doc::NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let mut d = Document::new(100.0, 100.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: dot(5.0) });
    let art = Node::new(vectorcraft_doc::NodeId(0), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
    let kind = vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() });
    vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Dots".into(), kind }]);
    let mut n = Node::path(
        d.alloc_id(),
        shapes::line((140.0, 20.0).into(), (140.0, 80.0).into()),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
    );
    n.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
    let n = Arc::new(n);
    let mut r = Renderer::new();
    r.check_symbols(&d);
    let before = r.bounds_of(&d.symbol_boxes(), &n).unwrap();
    d.symbols[0].art = dot(100.0);
    r.check_symbols(&d);
    let fresh = Renderer::new().bounds_of(&d.symbol_boxes(), &n).unwrap();
    assert!(fresh.x0 < before.x0, "the room of the taller art: {before:?}, then {fresh:?}");
    assert_eq!(r.bounds_of(&d.symbol_boxes(), &n), Some(fresh));
}

/// A 3D effect that draws only the symbol art on its faces is measured again when the symbol's art
/// changes, on the object itself and in a group.
#[test]
fn symbol_art_on_the_faces_of_a_3d_effect_is_measured_again_when_the_symbol_changes() {
    let mark = |half: f64| {
        let square = shapes::rectangle(Rect::new(-half, -half, half, half));
        Arc::new(Node::path(vectorcraft_doc::NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    // On the two side walls, one of which is seen. Art on the front is in a clip group, whose bounds are
    // those of the front whatever the symbol shows.
    let walls = json!([{"surface": 4, "symbol": "Mark"}, {"surface": 6, "symbol": "Mark"}]);
    let view = json!({
        "depth": 200.0, "rotationX": 0.0, "rotationY": -60.0, "rotationZ": 0.0, "surface": "none", "mapInvisible": true, "mapArt": walls
    });
    let mut n = Node::path(
        vectorcraft_doc::NodeId(7),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    n.appearance.effects = vec![effects::new_effect(effects::CLASSIC_EXTRUDE, &view).unwrap()];
    let group = Node::group(vectorcraft_doc::NodeId(8), vec![Arc::new(n.clone())]);
    for (what, n) in [("the object", n), ("a group", group)] {
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: mark(5.0) });
        let n = Arc::new(n);
        let mut r = Renderer::new();
        r.check_symbols(&d);
        let before = r.bounds_of(&d.symbol_boxes(), &n).unwrap();
        d.symbols[0].art = mark(40.0);
        r.check_symbols(&d);
        let fresh = Renderer::new().bounds_of(&d.symbol_boxes(), &n).unwrap();
        assert!(fresh.width() > before.width() + 50.0, "{what}, the larger art: {before:?}, then {fresh:?}");
        assert_eq!(r.bounds_of(&d.symbol_boxes(), &n), Some(fresh), "{what}");
    }
}

/// An object whose 3D effect builds nothing (Revolve on a group's fill) is measured by the renderer
/// as the free measure does it: as the renderer draws it, by its members.
#[test]
fn a_3d_effect_that_builds_nothing_is_measured_alike() {
    let mut d = Document::new(100.0, 100.0);
    let mut hidden = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(60.0, 10.0, 90.0, 20.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    hidden.visible = false;
    let shown = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(hidden), Arc::new(shown)]);
    g.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    *g.appearance.items[0].effects_mut() = vec![Effect { id: "threeD.revolve".into(), params: json!({}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let n = d.layers[0].children().unwrap()[0].clone();
    assert!(crate::effects::has_revolve(&n) && crate::effects::revolve_art(&n).is_none(), "builds nothing");
    let symbols = d.symbol_boxes();
    assert_eq!(Renderer::new().effect_bounds(&symbols, &n), crate::effect_bounds(&symbols, &n));
    assert_eq!(Renderer::new().bounds_of(&symbols, &n), crate::brush_fx::cull_bounds(&symbols, &n));
}

/// A group with effects of its own that holds an extruded path is measured once for every artboard
/// of a pass: its bounds are kept after the first.
#[test]
fn a_group_holding_3d_art_is_measured_once_a_pass() {
    let mut d = Document::new(100.0, 100.0);
    let mut inner = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(30.0, 30.0, 60.0, 60.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    inner.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    g.appearance.effects = vec![Effect { id: "stylize.dropShadow".into(), params: json!({"x": 4, "y": 4, "blur": 2}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let g = d.layers[0].children().unwrap()[0].clone();
    let mut r = Renderer::new();
    let first = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert_eq!(r.art_bounds_on(&d, first), crate::encode::art_bounds_on(&d, first));
    let key = Arc::as_ptr(&g) as usize;
    assert!(r.geom.contains_key(&key), "kept for the next artboard");
    // The group's bounds, planted over the next artboards: they read the kept bounds, measuring
    // nothing again.
    let planted = Rect::new(100.0, 0.0, 300.0, 100.0);
    r.geom.get_mut(&key).unwrap().bounds = Some(planted);
    for i in 1..3 {
        let rect = Rect::new(f64::from(i) * 100.0, 0.0, f64::from(i) * 100.0 + 100.0, 100.0);
        assert_eq!(r.art_bounds_on(&d, rect), Some(planted), "artboard {i}");
    }
}

/// A pass that only measures (Fit to Artwork Bounds, an export) holds no 3D art past its budget:
/// what it measured and didn't keep is let go.
#[test]
fn a_measuring_pass_holds_no_art_past_its_budget() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    for i in 0..20 {
        let x = f64::from(i) * 40.0;
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x, 30.0, x + 30.0, 60.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
        d.insert(Some(l), 0, n).unwrap();
    }
    let mut r = Renderer::new();
    r.measured_budget = 0;
    r.art_bounds_on(&d, Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(r.measured.is_empty());
    assert!(r.three_d_bounds.values().all(|e| e.0.strong_count() == 0), "no art held");
}

/// Drawing an object takes the art made to measure it out of the budget: a frame draws each 3D
/// object with that art, making none again, while what it measured fits the budget.
#[test]
fn drawing_takes_measured_art_out_of_the_budget() {
    let mut d = Document::new(800.0, 100.0);
    let l = d.layers[0].id;
    for i in 0..20 {
        let x = f64::from(i) * 40.0;
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(x, 30.0, x + 30.0, 60.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
        d.insert(Some(l), 0, n).unwrap();
    }
    let n = d.layers[0].children().unwrap()[0].clone();
    let mut r = Renderer::new();
    r.bounds_of(&d.symbol_boxes(), &n);
    assert!(r.measured_bytes > 0);
    r.fx_art(&d.symbol_boxes(), &n, true);
    assert_eq!((r.measured_bytes, r.measured.len()), (0, 0), "taken out when drawn");
    let mut r = Renderer::new();
    r.render(&d, 800, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(r.stats.three_d_built, 20, "each made once");
}

/// An object with a brushed stroke whose 3D effect builds nothing is measured by a pass as without
/// it: not with the room culling leaves for its brush.
#[test]
fn a_pass_measures_brushed_art_as_exports_do() {
    let mut d = Document::new(100.0, 100.0);
    let mut art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    art.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0)));
    if let Some(vectorcraft_doc::AppearanceItem::Stroke(s)) = art.appearance.items.last_mut() {
        s.brush = Some("10 pt. Oval".into());
    }
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Brushed".into(), art: Arc::new(art) });
    let mut n = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Brushed".into(), xf: Affine::translate((50.0, 50.0)) });
    n.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let n = d.layers[0].children().unwrap()[0].clone();
    let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert_eq!(Renderer::new().art_bounds_on(&d, rect), crate::encode::art_bounds_on(&d, rect));
    let symbols = d.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach);
    assert_eq!(Renderer::new().effect_bounds(&symbols, &n), crate::effect_bounds(&symbols, &n));
}

/// A 3D object whose brushed stroke's brush gets wider is drawn where the brush now reaches, by a
/// renderer that measured it before: culling leaves room for brush art.
#[test]
fn a_3d_objects_wider_brush_is_drawn_where_it_reaches() {
    let mut d = Document::new(100.0, 100.0);
    let mut ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(104.0, 40.0, 124.0, 60.0)), ap);
    n.appearance.fill_mut().unwrap().effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 2.0}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let mut lib = vectorcraft_brush::library(&d);
    let round = lib.iter_mut().find(|b| b.name == "3 pt. Round").unwrap();
    if let vectorcraft_brush::BrushKind::Calligraphic(c) = &mut round.kind {
        c.size = 30.0;
    }
    vectorcraft_brush::store(&mut d, &lib);
    let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    let fresh = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    assert!(fresh.iter().any(|c| *c < 128), "the wider brush reaches into the view");
    assert!(drawn == fresh, "as a new renderer draws it");
}

/// A line 40 pt right of the view with a 1 pt stroke that a 100 pt nib paints is drawn where the nib
/// reaches into the view, on its own and as a symbol's art: by a new renderer, and by one that
/// measured it with a 3 pt nib before.
#[test]
fn a_line_off_the_view_is_drawn_where_its_wide_brush_reaches() {
    for instanced in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let mut n = Node::path(d.alloc_id(), shapes::line((140.0, 20.0).into(), (140.0, 80.0).into()), ap);
        if instanced {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(n) });
            n = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY });
        }
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let mut r = Renderer::new();
        let before = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
        assert!(!before.iter().any(|c| *c < 128), "the 3 pt nib stays off the view");
        let mut lib = vectorcraft_brush::library(&d);
        let round = lib.iter_mut().find(|b| b.name == "3 pt. Round").unwrap();
        if let vectorcraft_brush::BrushKind::Calligraphic(c) = &mut round.kind {
            c.size = 100.0;
        }
        vectorcraft_brush::store(&mut d, &lib);
        let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
        let fresh = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
        assert!(fresh.iter().any(|c| *c < 128), "instance {instanced}: the 100 pt nib reaches into the view");
        assert!(drawn == fresh, "instance {instanced}: as a new renderer draws it");
    }
}

/// A 20 pt square at `x` with a fill-level 3D effect, a brushed stroke and Rasterize, in a 100 pt
/// view: drawn by a renderer that drew it before its brush got wider (`size` pt), and by a new
/// renderer.
fn drawn_after_a_brush_widens(x: f64, size: f64) -> (Vec<u8>, Vec<u8>) {
    let brush = "3 pt. Round";
    let mut d = Document::new(100.0, 100.0);
    let mut ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some(brush.into());
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)), ap);
    n.appearance.fill_mut().unwrap().effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 2.0}), visible: true }];
    n.appearance.effects = vec![Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let mut lib = vectorcraft_brush::library(&d);
    let b = lib.iter_mut().find(|b| b.name == brush).unwrap();
    if let vectorcraft_brush::BrushKind::Calligraphic(c) = &mut b.kind {
        c.size = size;
    }
    vectorcraft_brush::store(&mut d, &lib);
    let drawn = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    (drawn, Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels)
}

/// Rasterize on a brushed 3D object outside the view draws its art with the brush as it is now, by
/// a renderer that drew it with the brush before: the object is measured again when the brush
/// library changes, with the brush's art reaching past the room culling leaves for it, and
/// rasterized again.
#[test]
fn a_rasterized_3d_objects_brush_widened_is_drawn() {
    let (drawn, fresh) = drawn_after_a_brush_widens(140.0, 120.0);
    assert!(fresh.iter().any(|c| *c < 128), "the wider brush reaches into the view");
    assert!(drawn == fresh, "as a new renderer draws it");
}

/// A rasterized brushed 3D object in the view is rasterized again when its brush changes.
#[test]
fn a_rasterized_objects_brush_widened_in_view_is_drawn_again() {
    let (drawn, fresh) = drawn_after_a_brush_widens(40.0, 12.0);
    let (_, before) = drawn_after_a_brush_widens(40.0, 3.0);
    assert!(fresh != before, "the wider brush draws otherwise");
    assert!(drawn == fresh, "as a new renderer draws it");
}

/// A group with effects of its own that holds a hidden member is measured without it once a pass,
/// as exports measure it.
#[test]
fn a_group_with_a_hidden_member_is_measured_once_a_pass() {
    let mut d = Document::new(100.0, 100.0);
    let mut solid = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(30.0, 30.0, 60.0, 60.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    solid.appearance.effects = vec![Effect { id: "threeD.extrude".into(), params: json!({"depth": 20.0}), visible: true }];
    let mut hidden = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(80.0, 80.0, 95.0, 95.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    hidden.visible = false;
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(solid), Arc::new(hidden)]);
    g.appearance.effects = vec![Effect { id: "stylize.dropShadow".into(), params: json!({"x": 4, "y": 4, "blur": 2}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let g = d.layers[0].children().unwrap()[0].clone();
    let mut r = Renderer::new();
    let first = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert_eq!(r.art_bounds_on(&d, first), crate::encode::art_bounds_on(&d, first));
    let key = Arc::as_ptr(&g) as usize;
    assert!(r.pass_bounds.contains_key(&key), "kept for the next artboard");
    // The group's bounds, planted over the next artboards: they read the kept bounds, measuring
    // nothing again.
    let planted = Rect::new(100.0, 0.0, 300.0, 100.0);
    r.pass_bounds.get_mut(&key).unwrap().1 = Some(planted);
    for i in 1..3 {
        let rect = Rect::new(f64::from(i) * 100.0, 0.0, f64::from(i) * 100.0 + 100.0, 100.0);
        assert_eq!(r.art_bounds_on(&d, rect), Some(planted), "artboard {i}");
    }
}

/// A geometry effect that can't be applied on the art of an opacity mask fails a render that requires
/// whole effects, also when that art is hidden, which the mask still draws, but not at 0% opacity.
#[test]
fn mask_art_at_no_opacity_does_not_fail_a_render_that_requires_whole_effects() {
    for (visible, opacity, fails) in [(true, 1.0, true), (false, 1.0, true), (true, 0.0, false), (false, 0.0, false)] {
        let mut d = doc_with(Rect::new(10.0, 10.0, 40.0, 40.0), Color::BLACK, vec![]);
        let n = d.layers[0].children().unwrap()[0].clone();
        let mut art = Node { id: d.alloc_id(), visible, opacity, ..(*n).clone() };
        art.appearance.effects.push(Effect { id: "plugin.test.render.absent".into(), params: json!({}), visible: true });
        let mut mask = vectorcraft_doc::OpacityMask::new(art, false);
        mask.invert = true;
        d.node_mut(n.id).unwrap().extras_mut().mask = Some(Box::new(mask));
        let drawn = crate::effects::try_whole_effects(|| Renderer::new().render_region(&d, Rect::new(0.0, 0.0, 50.0, 50.0), 1.0, false).pixels.len());
        assert_eq!(drawn.is_err(), fails, "visible: {visible}, opacity: {opacity}");
    }
}

/// A geometry effect that can't be applied on a clipping path fails a render that requires whole
/// effects when the path clips art that draws, paints something itself or is in a knockout group.
#[test]
fn an_unused_clipping_path_does_not_fail_a_render_that_requires_whole_effects() {
    use vectorcraft_doc::Knockout;

    let region = Rect::new(0.0, 0.0, 50.0, 50.0);
    let bounds = Rect::new(10.0, 10.0, 40.0, 40.0);
    let cases = [
        ("shown", true, 1.0, false, Knockout::Off, true),
        ("hidden", false, 1.0, false, Knockout::Off, false),
        ("transparent", true, 0.0, false, Knockout::Off, false),
        ("nested shown", true, 1.0, false, Knockout::Off, true),
        ("nested hidden", false, 1.0, false, Knockout::Off, false),
        ("nested transparent", true, 0.0, false, Knockout::Off, false),
        ("nested knockout", true, 0.0, false, Knockout::Off, true),
        ("nested knockout by opacity", true, 0.0, false, Knockout::Off, false),
        ("nested group paint", true, 0.0, false, Knockout::Off, true),
        ("unpainted", true, 1.0, false, Knockout::Off, false),
        ("nested unpainted", true, 1.0, false, Knockout::Off, false),
        ("clear fill", true, 1.0, false, Knockout::Off, false),
        ("nested clear fill", true, 1.0, false, Knockout::Off, false),
        ("blurred clear fill", true, 1.0, false, Knockout::Off, false),
        ("blurred path with a clear fill", true, 1.0, false, Knockout::Off, false),
        ("clear fill on white", true, 1.0, false, Knockout::Off, true),
        ("knockout of a clear fill", true, 1.0, false, Knockout::On, true),
        ("unpainted in a painted clip", true, 1.0, true, Knockout::Off, true),
        ("painted clip", false, 1.0, true, Knockout::Off, true),
        ("hidden painted clip", false, 1.0, true, Knockout::Off, false),
        ("stroked clip at 0% opacity", false, 1.0, true, Knockout::Off, false),
        ("knockout", true, 0.0, false, Knockout::On, true),
    ];
    for (case, visible, opacity, painted, knockout, fails) in cases {
        let mut d = doc_with(bounds, Color::BLACK, vec![]);
        let member = d.layers[0].children().unwrap()[0].id;
        let mut art = Arc::unwrap_or_clone(d.remove(member).unwrap());
        (art.visible, art.opacity) = (visible, opacity);
        if case.contains("unpainted") {
            art.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        }
        if case.contains("clear fill") {
            let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true };
            if case.starts_with("blurred path") {
                art.appearance.effects.push(blur.clone());
            }
            let fill = art.appearance.fill_mut().unwrap();
            fill.opacity = 0.0;
            if case == "blurred clear fill" {
                fill.effects.push(blur);
            } else if case.ends_with("on white") {
                fill.effects.push(Effect { id: crate::effects::RASTERIZE.into(), params: json!({"background": "white"}), visible: true });
            }
        }
        art.knockout_shape = case.ends_with("knockout by opacity");
        if case.starts_with("nested") {
            art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
            if case.starts_with("nested knockout") {
                art.knockout = Knockout::On;
            } else if case == "nested group paint" {
                art.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            }
        }
        let paint = if painted { Paint::solid(Color::BLACK) } else { Paint::None };
        let looks = if case.starts_with("stroked") { Appearance::basic(Paint::None, paint, 2.0) } else { Appearance::basic(paint, Paint::None, 0.0) };
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(bounds), looks);
        clip.set_clipping_path(true);
        clip.visible = !case.starts_with("hidden painted");
        clip.opacity = if case.ends_with("0% opacity") { 0.0 } else { 1.0 };
        clip.appearance.effects.push(Effect { id: "plugin.test.render.absent".into(), params: json!({}), visible: true });
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        group.knockout = knockout;
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let drawn = crate::effects::try_whole_effects(|| Renderer::new().render_region(&d, region, 1.0, false));
        assert_eq!(drawn.is_err(), fails, "{case}");
    }
}

/// A geometry effect that can't be applied on a member at 0% opacity counts in a knockout group, where
/// its shape removes the art below it, and in no other group, for the bounds of the group as well.
#[test]
fn a_transparent_member_only_requires_whole_effects_in_a_knockout_group() {
    use vectorcraft_doc::Knockout;

    let region = Rect::new(0.0, 0.0, 50.0, 50.0);
    for (knockout, fails) in [(Knockout::Off, false), (Knockout::On, true)] {
        let mut d = doc_with(Rect::new(10.0, 10.0, 40.0, 40.0), Color::BLACK, vec![]);
        let member = d.layers[0].children().unwrap()[0].id;
        let shown = d.remove(member).unwrap();
        let mut clear = Node { id: d.alloc_id(), opacity: 0.0, ..(*shown).clone() };
        clear.appearance.effects.push(Effect { id: "plugin.test.render.absent".into(), params: json!({}), visible: true });
        let mut group = Node::group(d.alloc_id(), vec![shown, Arc::new(clear)]);
        group.knockout = knockout;
        let measured = crate::effects::try_whole_effects(|| Renderer::new().bounds_of(&d.symbol_boxes(), &Arc::new(group.clone())));
        assert_eq!(measured.is_err(), fails, "bounds with {knockout:?}");
        let measured = crate::effects::try_whole_effects(|| super::cull_bounds(&d.symbol_boxes(), &group));
        assert_eq!(measured.is_err(), fails, "direct cull bounds with {knockout:?}");
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let drawn = crate::effects::try_whole_effects(|| Renderer::new().render_region(&d, region, 1.0, false));
        assert_eq!(drawn.is_err(), fails, "{knockout:?}");
    }
}

/// Art made again for an object, after what it read from outside it changed, takes the place of
/// the art held for it, and of its bytes.
#[test]
fn art_measured_again_takes_the_place_of_the_held() {
    let d = doc_with(Rect::new(30.0, 30.0, 60.0, 60.0), Color::BLACK, vec![("threeD.extrude", json!({"depth": 20.0}))]);
    let n = d.layers[0].children().unwrap()[0].clone();
    let key = Arc::as_ptr(&n) as usize;
    let mut r = Renderer::new();
    let art = r.measured_fx_art(&d.symbol_boxes(), &n);
    let bytes = r.measured_bytes;
    // As if it had read something else then.
    r.measured.insert(key, (n.clone(), art, Some(7), Default::default()));
    r.measured_fx_art(&d.symbol_boxes(), &n);
    assert_eq!((r.measured_bytes, r.measured.len()), (bytes, 1));
}

/// Multithreaded rendering filters each effect offscreen; it must match the single-threaded
/// reference (blend modes against the real backdrop, objects partly off-screen, all effects).
#[test]
fn multithreaded_filters_match_single_threaded() {
    let cases: Vec<(Rect, Vec<(&str, serde_json::Value)>)> = vec![
        (Rect::new(20.0, 20.0, 60.0, 60.0), vec![("stylize.dropShadow", json!({"x": 6, "y": 4, "blur": 5, "opacity": 75}))]),
        (Rect::new(20.0, 20.0, 60.0, 60.0), vec![("stylize.outerGlow", json!({"color": "#ff00aa", "blur": 8, "opacity": 90}))]),
        (
            Rect::new(20.0, 20.0, 60.0, 60.0),
            vec![
                ("stylize.innerGlow", json!({"blur": 6})),
                ("stylize.innerGlow", json!({"blur": 4, "source": "center", "mode": "multiply", "color": "#0044ff"})),
            ],
        ),
        (Rect::new(20.0, 20.0, 60.0, 60.0), vec![("stylize.feather", json!({"radius": 6}))]),
        (Rect::new(20.0, 20.0, 60.0, 60.0), vec![("blur.gaussian", json!({"radius": 4})), ("stylize.dropShadow", json!({"blur": 3}))]),
        // Partly outside the frame: the blur still spreads in from off-screen content.
        (
            Rect::new(-30.0, 70.0, 30.0, 130.0),
            vec![("stylize.outerGlow", json!({"blur": 12, "mode": "normal"})), ("blur.gaussian", json!({"radius": 3}))],
        ),
    ];
    for (r, fx) in cases {
        let name = format!("{fx:?}");
        let mut d = doc_with(r, Color::rgb(0.2, 0.6, 0.3), fx);
        // A coloured backdrop so blend modes have something to blend with.
        let l = d.layers[0].id;
        let bid = d.alloc_id();
        let bg = Node::path(
            bid,
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.9, 0.5, 0.1)), Paint::None, 0.0),
        );
        d.insert(Some(l), 0, bg).unwrap();
        let opts = RenderOptions::default();
        let mut st = Renderer::new();
        st.threads = 0;
        let mut mt = Renderer::new();
        mt.threads = 3;
        let a = st.render(&d, 100, 100, Affine::IDENTITY, &opts);
        let b = mt.render(&d, 100, 100, Affine::IDENTITY, &opts);
        let worst = a.pixels.iter().zip(&b.pixels).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
        // The offscreen pass adds one 8-bit premultiplied round trip: a few levels of rounding.
        assert!(worst <= 4, "{name}: max channel difference {worst}");
    }
}

#[test]
fn photoshop_filters_draw_and_follow_a_pan_from_the_cache() {
    let d = doc_with(Rect::new(30.0, 30.0, 70.0, 70.0), Color::BLACK, vec![("blur.radial", json!({"amount": 40, "quality": "draft"}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let a = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(lum(a.pixel(31, 31)) > 60, "the spin softens the corners: {:?}", a.pixel(31, 31));
    assert_eq!(lum(a.pixel(50, 50)), 0, "the centre stays");
    // The corners pass here for a third of the spin, so at least one of Draft's four samples meets them.
    assert!(lum(a.pixel(62, 28)) < WHITE, "turned corners reach past the sides");
    // Panned: the cached raster moves with the view.
    let b = r.render(&d, 100, 100, Affine::translate((10.0, 3.0)), &opts);
    for (x, y) in [(31, 31), (62, 28), (69, 50), (40, 66)] {
        assert_eq!(a.pixel(x, y), b.pixel(x + 10, y + 3), "({x}, {y})");
    }
    // A fresh renderer draws the panned view the same.
    let c = Renderer::new().render(&d, 100, 100, Affine::translate((10.0, 3.0)), &opts);
    assert_eq!(b.pixels, c.pixels);
}

/// A blurred image that can't be decoded: every frame that draws it counts the failure
/// ([`crate::paint::decode_failures`]), from a new raster or from the raster kept.
#[test]
fn cached_effect_rasters_count_the_images_they_could_not_decode() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let mut d = Document::new(100.0, 100.0);
    // A PNG signature with nothing after it.
    d.images.insert("cut".into(), ImageBlob::new("image/png", b"\x89PNG\r\n\x1a\n".to_vec()));
    let im = ImageObject {
        key: "cut".into(),
        width: 40,
        height: 40,
        xf: Affine::translate((30.0, 30.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 4.0}), visible: true }];
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    for frame in 0..3 {
        let before = crate::paint::decode_failures();
        r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert!(crate::paint::decode_failures() > before, "frame {frame}");
    }
    assert_eq!(r.pixel_fx.len(), 1, "the later frames draw from the raster kept");
}

/// A cached pixel effect reports the cuts made when its source was drawn.
#[test]
fn cached_pixel_effects_replay_brush_cuts() {
    use super::entries::Content;
    use vectorcraft_brush::{restore_strokes_cut, strokes_cut};

    with_small_banded_rasterize(|f, _| {
        let rect = Rect::new(3.0, 3.0, 9.0, 9.0);
        let node = Node::path(f.doc.layers[0].id, shapes::rectangle(rect), Appearance::default_art());
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: Some(0),
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let opts = RenderOptions { rasterize_bands: false, ..f.opts.clone() };
        let f = &crate::Frame { opts: &opts, ..*f };
        let blur = [vectorcraft_effects::RasterFx::GaussianBlur { radius: 1.0, linear: false }];
        let mut renderer = Renderer::new();
        let mut draws = 0;
        for _ in 0..2 {
            let before = strokes_cut();
            renderer.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &blur, &mut |_, _, _| {
                draws += 1;
                restore_strokes_cut(strokes_cut() + 1);
            });
            assert_eq!(strokes_cut() - before, 1);
        }
        assert_eq!(draws, 1);
    });
}

/// A document that holds one brushed line, from x = 10 to 90, whose brush art is cut at the stroke limit.
fn document_with_a_cut_stroke() -> Document {
    use craft_geom::{Anchor, PathData, SubPath};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{NodeId, OpacityMask};

    let square = shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
    let mut art = Node::path(NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    // The disabled mask paints nothing, and its anchors count toward the limit: about 200 copies reach it.
    let anchors = (0..10_000).map(|i| Anchor::corner((f64::from(i % 100) / 100.0, f64::from(i / 100) / 100.0).into())).collect();
    let mask = Node::path(NodeId(0), PathData::single(SubPath::new(anchors, false)), Appearance::default_art());
    art.extras_mut().mask = Some(Box::new(OpacityMask { disabled: true, linked: false, ..OpacityMask::new(mask, true) }));
    let scatter = Scatter { art, spacing: (20.0, 20.0), ..Default::default() };

    let mut d = Document::new(100.0, 40.0);
    vectorcraft_brush::store(&mut d, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(scatter) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Stamp".into());
    let line = shapes::line((10.0, 20.0).into(), (90.0, 20.0).into());
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::path(id, line, look)).unwrap();
    d
}

/// Measuring brush art counts no cut at the stroke limit, as the art may not be shown.
#[test]
fn measuring_brush_art_counts_no_cut() {
    use vectorcraft_brush::strokes_cut;
    use vectorcraft_doc::{CharStyle, NodeId, NodeKind, TextObject};

    let d = document_with_a_cut_stroke();
    let symbols = d.symbol_boxes();
    let line = &d.layers[0].children().unwrap()[0];
    // Type makes an export measure the members of the group by what they paint.
    let text = TextObject::point(Point::new(20.0, 30.0), "A", CharStyle::default());
    let text = Arc::new(Node::new(NodeId(901), NodeKind::Text(Box::new(text))));
    let pair = Node::new(NodeId(900), NodeKind::Intertwine { children: vec![text, line.clone()] });
    let measured = |measure: &dyn Fn() -> bool| {
        let before = strokes_cut();
        (measure(), strokes_cut() - before)
    };
    let found = [
        measured(&|| crate::drawn_bounds_with_brush_art_each(&symbols, |measure| measure(line)).is_some()),
        measured(&|| crate::brush_fx::art_bounds(&symbols, line).is_some()),
        measured(&|| super::brush_reach::stroke_outline(&symbols, line).is_some()),
        measured(&|| crate::export_bounds(&symbols, &pair).is_some()),
    ];
    assert_eq!(found, [(true, 0); 4]);
}

/// Each draw of kept brush art counts the cut at the stroke limit that was made in it. Measuring
/// the art counts none.
#[test]
fn kept_brush_art_counts_its_cut_again() {
    use vectorcraft_brush::strokes_cut;
    use vectorcraft_doc::AppearanceItem;

    let d = document_with_a_cut_stroke();
    let along = shapes::line((10.0, 20.0).into(), (90.0, 20.0).into()).to_bezpath();
    let mut r = Renderer::new();
    let mut draw = || {
        let before = strokes_cut();
        r.render(&d, 100, 40, Affine::IDENTITY, &Default::default());
        (strokes_cut() - before, r.brushes.made)
    };
    assert_eq!([draw(), draw()], [(1, 1); 2], "the second frame draws the art kept from the first");

    let node = &d.layers[0].children().unwrap()[0];
    let source = node.appearance.items.iter().find(|item| !item.is_fill()).unwrap();
    let AppearanceItem::Stroke(stroke) = source else { panic!("a stroke") };
    let symbols = d.symbol_boxes();
    with_small_banded_rasterize(|f, _| {
        let f = &crate::Frame { doc: &d, symbols: &symbols, ..*f };
        let before = strokes_cut();
        assert!(r.brush_area(f, node, &along, stroke, source, false).is_some());
        assert_eq!((strokes_cut() - before, r.brushes.measured), (0, 1), "the art is measured");
    });
}

/// An image that can't be decoded, with Rasterize, a drop shadow and a blur: the shadow draws
/// the Rasterize image first, and the blurred content draws the image kept from that draw
/// ([`super::Kept`]). Every frame counts the failure, also when the shadow and the blurred
/// content are drawn from the rasters kept.
#[test]
fn rasters_drawn_from_a_kept_rasterize_image_count_the_images_it_could_not_decode() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let mut d = Document::new(100.0, 100.0);
    // A PNG signature with nothing after it.
    d.images.insert("cut".into(), ImageBlob::new("image/png", b"\x89PNG\r\n\x1a\n".to_vec()));
    let im = ImageObject {
        key: "cut".into(),
        width: 40,
        height: 40,
        xf: Affine::translate((30.0, 30.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.appearance.effects = [
        ("rasterize", json!({"background": "white"})),
        ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 1, "color": "#0000ff"})),
        ("blur.gaussian", json!({"radius": 4.0})),
    ]
    .into_iter()
    .map(|(id, params)| Effect { id: id.into(), params, visible: true })
    .collect();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    for frame in 0..3 {
        let before = crate::paint::decode_failures();
        r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert!(crate::paint::decode_failures() > before, "frame {frame}");
    }
    assert_eq!((r.shadows.len(), r.pixel_fx.len()), (1, 1), "the later frames draw from the rasters kept");
}

/// An image that there is no room to decode, with Rasterize, a drop shadow and a blur: every
/// frame names it ([`crate::DecodeFailures`]), also when the shadow and the blurred content are
/// drawn from the rasters kept, and the store doesn't note it.
#[test]
fn kept_rasters_name_the_images_there_was_no_room_to_decode() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let mut png = vec![];
    image::RgbaImage::from_pixel(40, 40, image::Rgba([23, 147, 89, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let blob = ImageBlob::new("image/png", png);
    let other = ImageBlob::new("image/png", b"\x89PNG\r\n\x1a\n".to_vec());
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("green".into(), blob.clone());
    let im = ImageObject {
        key: "green".into(),
        width: 40,
        height: 40,
        xf: Affine::translate((30.0, 30.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.appearance.effects = [
        ("rasterize", json!({"background": "white"})),
        ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 1, "color": "#0000ff"})),
        ("blur.gaussian", json!({"radius": 4.0})),
    ]
    .into_iter()
    .map(|(id, params)| Effect { id: id.into(), params, visible: true })
    .collect();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let _fonts = fonts_steady();
    let frames = with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        crate::with_decode_room(0, || {
            [0, 1, 2].map(|_| {
                let (before, decodes) = (crate::decode_failures(), crate::image_decodes());
                r.render(&d, 100, 100, Affine::IDENTITY, &opts);
                (crate::DecodeFailures::since(before), crate::image_decodes() - decodes)
            })
        })
    });
    for (frame, (failed, decodes)) in frames.iter().enumerate() {
        assert_eq!(*decodes > 0, frame == 0, "frame {frame}: the later frames draw from the rasters kept");
        assert!(failed.any() && failed.no_room_for(&blob) && !failed.no_room_for(&other), "frame {frame}");
        assert!(failed.no_room_outside([&other]) && !failed.no_room_outside([&other, &blob]), "frame {frame}");
    }
    assert_eq!(crate::image_known_decodable(&blob), None, "it may be decoded once there is room");
}

/// An image that there is no room to decode, with a drop shadow, a blur or both: the rasters kept
/// without it are made again when there is more room, and then show what a new renderer draws. With
/// the same room the blurred content is drawn from the raster kept.
#[test]
fn rasters_that_left_out_an_image_are_made_again_when_there_is_more_room() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let shadow = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 6, "y": 6, "blur": 1, "color": "#0000ff"}));
    let blur = ("blur.gaussian", json!({"radius": 4.0}));
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let _fonts = fonts_steady();
    let mut run = 0;
    for effects in [vec![shadow.clone()], vec![blur.clone()], vec![shadow, blur]] {
        let names = effects.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        let (frames, last, new) = with_fonts_unchanged(|| {
            // Each run has an image that nothing has decoded.
            run += 1;
            let mut png = vec![];
            image::RgbaImage::from_pixel(40, 40, image::Rgba([181, 64, run, 255]))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            let blob = ImageBlob::new("image/png", png);
            let mut d = Document::new(100.0, 100.0);
            d.images.insert("clay".into(), blob.clone());
            let im = ImageObject {
                key: "clay".into(),
                width: 40,
                height: 40,
                xf: Affine::translate((30.0, 30.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
            n.appearance.effects = effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let mut r = Renderer::new();
            let mut last = vec![];
            // The image takes 6,400 bytes as RGBA.
            let frames = [0, 0, 6_399, 6_399, 6_400].map(|room| {
                crate::with_decode_room(room, || {
                    let (before, decodes) = (crate::decode_failures(), crate::image_decodes());
                    last = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
                    (crate::image_decodes() > decodes, crate::DecodeFailures::since(before).no_room_for(&blob))
                })
            });
            (frames, last, Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels)
        });
        assert_eq!(frames.map(|(_, named)| named), [true, true, true, true, false], "{names:?}");
        // A shadow alone leaves the image itself to be drawn, and decoded, in every frame.
        if names.contains(&"blur.gaussian") {
            assert_eq!(frames.map(|(decoded, _)| decoded), [true, false, true, false, true], "{names:?}");
        }
        assert!(last == new, "{names:?}: the last frame shows the image and its effects");
    }
}

/// A square with a drop shadow and a blur, whose rasters are made at each new zoom: a redraw doesn't
/// add up the bytes of the shared store's images. With an image in it, decoding the image does.
#[test]
fn effect_rasters_without_images_do_not_read_the_image_store() {
    use crate::images::PINNED_SCANS;
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let _fonts = fonts_steady();
    let mut run = 0;
    let mut draw = |with_image: bool| {
        with_fonts_unchanged(|| {
            let mut d = Document::new(100.0, 100.0);
            let square = shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0));
            let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0));
            let mut art = vec![Arc::new(square)];
            if with_image {
                // Each run has an image that nothing has decoded.
                run += 1;
                let mut png = vec![];
                image::RgbaImage::from_pixel(20, 20, image::Rgba([77, 143, run, 255]))
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .unwrap();
                d.images.insert("moss".into(), ImageBlob::new("image/png", png));
                let im = ImageObject {
                    key: "moss".into(),
                    width: 20,
                    height: 20,
                    xf: Affine::translate((50.0, 50.0)),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                art.push(Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))));
            }
            let mut n = Node::group(d.alloc_id(), art);
            n.appearance.effects = [
                ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 6, "y": 6, "blur": 1, "color": "#0000ff"})),
                ("blur.gaussian", json!({"radius": 4.0})),
            ]
            .into_iter()
            .map(|(id, params)| Effect { id: id.into(), params, visible: true })
            .collect();
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let mut r = Renderer::new();
            let (scans, silhouettes) = (PINNED_SCANS.get(), super::renderer::silhouettes());
            for zoom in [1.0, 2.0, 3.0] {
                r.render(&d, 300, 300, Affine::scale(zoom), &opts);
            }
            assert!(!r.shadows.is_empty() && !r.pixel_fx.is_empty(), "the rasters are kept");
            (PINNED_SCANS.get() - scans, super::renderer::silhouettes() - silhouettes)
        })
    };
    let (scans, silhouettes) = draw(false);
    assert!(silhouettes >= 3, "each zoom makes the shadow again");
    assert_eq!(scans, 0);
    let (scans, _) = draw(true);
    assert!(scans > 0, "decoding the image reads the store");
}

/// A group with a drop shadow, a blur or both, holding a square and an image that there is no room
/// to decode. Given another image there is no room for, it draws the same pixels, so while
/// interacting its rasters are moved: a frame that draws them names the new image only
/// ([`crate::DecodeFailures`]).
#[test]
fn moved_rasters_name_the_image_there_was_no_room_to_decode_now() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let png = |color: [u8; 4]| {
        let mut png = vec![];
        image::RgbaImage::from_pixel(20, 20, image::Rgba(color)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        ImageBlob::new("image/png", png)
    };
    let (old, new) = (png([201, 34, 77, 255]), png([12, 88, 203, 255]));
    let mut base = Document::new(100.0, 100.0);
    base.images.insert("old".into(), old.clone());
    base.images.insert("new".into(), new.clone());
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0));
    let square = Node::path(base.alloc_id(), square, Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0));
    let im = ImageObject {
        key: "old".into(),
        width: 20,
        height: 20,
        xf: Affine::translate((50.0, 50.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(base.alloc_id(), NodeKind::Image(Box::new(im)));
    let (image_id, group_id, layer) = (image.id, base.alloc_id(), base.layers[0].id);
    let group = Node::group(group_id, vec![std::sync::Arc::new(square), std::sync::Arc::new(image)]);
    base.insert(Some(layer), 0, group).unwrap();
    let still = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let live = RenderOptions { interacting: true, ..still.clone() };
    let shadow = ("stylize.dropShadow", json!({"x": 4, "y": 3, "blur": 2}));
    let blur = ("blur.gaussian", json!({"radius": 2.0}));
    let _fonts = fonts_steady();
    for effects in [vec![shadow.clone()], vec![blur.clone()], vec![blur, shadow]] {
        let mut before = base.clone();
        before.node_mut(group_id).unwrap().appearance.effects =
            effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        let mut after = before.clone();
        let NodeKind::Image(im) = &mut after.node_mut(image_id).unwrap().kind else { panic!("not an image") };
        im.key = "new".into();
        let frames = with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            crate::with_decode_room(0, || {
                [(&before, &still), (&after, &live), (&after, &live)].map(|(d, opts)| {
                    let failures = crate::decode_failures();
                    r.render(d, 100, 100, Affine::IDENTITY, opts);
                    let failed = crate::DecodeFailures::since(failures);
                    (r.stats.moved, failed.no_room_for(&old), failed.no_room_for(&new))
                })
            })
        });
        let count = effects.len();
        // A shadow after the blur falls from an image of the blurred content, made when it moves.
        let making = if count == 1 { 1 } else { 3 };
        let names = effects.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        assert_eq!(frames[0], (0, true, false), "{names:?}: the first frame names its image");
        assert_eq!(frames[1], (making, false, true), "{names:?}: the frame that moves the rasters names the new image only");
        assert_eq!(frames[2], (count, false, true), "{names:?}: and so does the next frame");
    }
}

/// The outline of the images on white that Transform effects place holds each place inside every
/// place of the image around it. Past the limit on those places the image around them is made of the
/// copied art, and only its own places count.
#[test]
fn the_outline_of_nested_placed_images_stays_within_the_limit() {
    let subpaths = |n: u32| {
        let mut d = Document::new(200.0, 200.0);
        let ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), ap);
        path.appearance.effects = [
            ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white"})),
            ("distort.transform", json!({"moveH": 1, "copies": n})),
            ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent"})),
            ("distort.transform", json!({"moveV": 1, "copies": n})),
        ]
        .into_iter()
        .map(|(id, params)| Effect { id: id.into(), params, visible: true })
        .collect();
        d.insert(Some(d.layers[0].id), 0, path.clone()).unwrap();
        let (outline, _) = super::bounds::image_outline(&d.symbol_boxes(), &path, super::Rows::drawn(false)).unwrap();
        outline.elements().iter().filter(|e| matches!(e, craft_geom::PathEl::MoveTo(_))).count()
    };
    assert_eq!(subpaths(10), 11 * 11);
    // 61 places of an image that holds 61 are 3721, drawn twice: 61 places of an image of 61 copies.
    assert_eq!(subpaths(60), 61);
}

/// The outline of placed images on a transparent background winds around a point once for each place
/// whose art fills it, so that no two places that overlap cancel out: for even-odd art, for nonzero
/// art with contours that run opposite ways, and in reflected places.
#[test]
fn the_outline_of_overlapping_placed_images_covers_every_place() {
    use craft_geom::{FillRule, PathData, Shape, SubPath};
    use vectorcraft_doc::NodeKind;
    let polygon = |points: &[(f64, f64)]| SubPath::polyline(&points.iter().copied().map(Point::from).collect::<Vec<_>>(), true);
    let square = |x0: f64, y0: f64, x1: f64, y1: f64| polygon(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
    let back = |x0: f64, y0: f64, x1: f64, y1: f64| polygon(&[(x0, y0), (x0, y1), (x1, y1), (x1, y0)]);
    let bow_tie = || polygon(&[(10.0, 10.0), (30.0, 30.0), (30.0, 10.0), (10.0, 30.0)]);
    let ring = || vec![square(10.0, 10.0, 30.0, 30.0), square(15.0, 15.0, 25.0, 25.0)];
    let arts = [
        (FillRule::EvenOdd, vec![square(10.0, 10.0, 30.0, 30.0)]),
        (FillRule::EvenOdd, ring()),
        (FillRule::NonZero, ring()),
        (FillRule::NonZero, vec![square(10.0, 10.0, 20.0, 30.0), back(20.0, 10.0, 30.0, 30.0)]),
        (FillRule::NonZero, vec![bow_tie()]),
    ];
    for (at, (rule, subpaths)) in arts.into_iter().enumerate() {
        for reflect in [false, true] {
            let art = PathData::new(subpaths.clone());
            let outline = art.to_bezpath();
            let mut d = Document::new(200.0, 200.0);
            let mut path = Node::path(d.alloc_id(), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let NodeKind::Path { rule: own, .. } = &mut path.kind else { panic!("not a path") };
            *own = rule;
            path.appearance.effects = [
                ("rasterize", json!({"background": "transparent"})),
                ("distort.transform", json!({"moveH": if reflect { 5 } else { 1 }, "reflectX": reflect, "copies": 9})),
            ]
            .into_iter()
            .map(|(id, params)| Effect { id: id.into(), params, visible: true })
            .collect();
            d.insert(Some(d.layers[0].id), 0, path.clone()).unwrap();
            let (_, maps) = super::bounds::rasterize_stage(&d, &path).unwrap();
            assert_eq!(maps.len(), 10);
            let (placed, placed_rule) = super::bounds::image_outline(&d.symbol_boxes(), &path, super::Rows::drawn(false)).unwrap();
            assert_eq!(placed_rule, FillRule::NonZero, "art {at}, reflected {reflect}");
            let filled = |p: Point| match (rule, outline.winding(p)) {
                (FillRule::NonZero, w) => w != 0,
                (FillRule::EvenOdd, w) => w % 2 != 0,
            };
            let mut most = 0;
            // The edges are at whole points and on diagonals through them.
            for (i, j) in (0..45).flat_map(|i| (8..32).map(move |j| (i, j))) {
                let p = Point::new(f64::from(i) + 0.5, f64::from(j) + 0.25);
                let places = maps.iter().filter(|m| filled(m.inverse() * p)).count();
                assert_eq!(placed.winding(p).unsigned_abs() as usize, places, "art {at}, reflected {reflect}, at {p:?}");
                most = most.max(places);
            }
            assert!(most > 1, "art {at}, reflected {reflect}: places overlap");
        }
    }
}

/// The outline of images placed inside a placed image winds around a point once for each place of
/// the inner images in each place of the outer one, for a Feather and for the clipping mask of
/// Object > Rasterize. The outline that a drag draws keeps the contours of the art in each place.
#[test]
fn the_outline_of_nested_placed_images_covers_every_place() {
    use craft_geom::{FillRule, PathData, Shape};
    use vectorcraft_doc::NodeKind;
    let mut art = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    art.subpaths.extend(shapes::rectangle(Rect::new(15.0, 15.0, 25.0, 25.0)).subpaths);
    let outline = art.to_bezpath();
    let mut d = Document::new(200.0, 200.0);
    let mut path = Node::path(d.alloc_id(), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let NodeKind::Path { rule, .. } = &mut path.kind else { panic!("not a path") };
    *rule = FillRule::EvenOdd;
    let raster = || ("rasterize", json!({"background": "transparent"}));
    path.appearance.effects =
        [raster(), ("distort.transform", json!({"moveH": 1, "copies": 9})), raster(), ("distort.transform", json!({"moveV": 1, "copies": 1}))]
            .into_iter()
            .map(|(id, params)| Effect { id: id.into(), params, visible: true })
            .collect();
    d.insert(Some(d.layers[0].id), 0, path.clone()).unwrap();
    let symbols = d.symbol_boxes();
    let feathered = super::bounds::image_outline(&symbols, &path, super::Rows::drawn(false)).unwrap();
    let mask = super::bounds::drawn_outline(&symbols, &path).unwrap();
    for (name, (placed, rule)) in [("feather", feathered), ("mask", mask)] {
        assert_eq!(rule, FillRule::NonZero, "{name}");
        for (i, j) in (8..42).flat_map(|i| (8..34).map(move |j| (i, j))) {
            let p = Point::new(f64::from(i) + 0.5, f64::from(j) + 0.5);
            let places = (0..10).flat_map(|k| [(k, 0), (k, 1)]);
            let filled = places.filter(|&(k, l)| outline.winding(p - Vec2::new(f64::from(k), f64::from(l))) % 2 != 0).count();
            assert_eq!(placed.winding(p).unsigned_abs() as usize, filled, "{name} at {p:?}");
        }
    }
    let mut drawn = vec![];
    super::bounds::drawn_outlines(&d, &symbols, &path, &mut 1000, &mut drawn).unwrap();
    assert_eq!(drawn.len(), 1);
    assert_eq!(PathData::from_bezpath(&drawn[0]).subpaths.len(), 2 * 20);
}

/// The outline of placed images on a transparent background is the outline of the art in the places
/// of the images. With many anchors in the art, it holds the top places that make 2,000,000 anchors,
/// each where its image is.
#[test]
fn the_outline_of_placed_images_is_where_the_images_are() {
    use craft_geom::{FillRule, PathData, SubPath};
    use vectorcraft_doc::NodeKind;
    let placed = |points: Vec<Point>, copies: u32| {
        let mut d = Document::new(200.0, 200.0);
        let ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut path = Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&points, true)), ap);
        let NodeKind::Path { rule, .. } = &mut path.kind else { panic!("not a path") };
        *rule = FillRule::EvenOdd;
        path.appearance.effects = [
            ("rasterize", json!({"background": "transparent"})),
            ("distort.transform", json!({"moveH": 1, "copies": copies})),
            ("distort.transform", json!({"scaleH": 200, "scaleV": 200})),
        ]
        .into_iter()
        .map(|(id, params)| Effect { id: id.into(), params, visible: true })
        .collect();
        d.insert(Some(d.layers[0].id), 0, path.clone()).unwrap();
        let (_, maps) = super::bounds::rasterize_stage(&d, &path).unwrap();
        let (outline, rule) = super::bounds::image_outline(&d.symbol_boxes(), &path, super::Rows::drawn(false)).unwrap();
        assert_eq!(rule, FillRule::NonZero);
        let subpaths = outline.elements().iter().filter(|e| matches!(e, craft_geom::PathEl::MoveTo(_))).count();
        // The box of the art, 10..30 pt, in the lowest and the top place that the outline holds.
        let art = Rect::new(10.0, 10.0, 30.0, 30.0);
        let held = &maps[maps.len() - subpaths..];
        let want = held[0].transform_rect_bbox(art).union(held[subpaths - 1].transform_rect_bbox(art));
        let b = craft_geom::Shape::bounding_box(&outline);
        assert!((b.x0 - want.x0).abs() < 1e-4 && (b.x1 - want.x1).abs() < 1e-4, "{b:?} {want:?}");
        // Two points inside the art, clear of its edges in every place.
        for p in [Point::new(20.75, 20.25), Point::new(29.75, 12.0)] {
            for m in [held[0], held[subpaths / 2], held[subpaths - 1]] {
                let p = m * p;
                let places = held.iter().filter(|m| art.contains(m.inverse() * p)).count();
                assert_eq!(craft_geom::Shape::winding(&outline, p).unsigned_abs() as usize, places, "{p:?}");
            }
        }
        // Object > Rasterize clips to the same outline, also with a shadow around the images.
        for shadow in [false, true] {
            if shadow {
                path.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
            }
            let (outline, rule) = super::bounds::drawn_outline(&d.symbol_boxes(), &path).unwrap();
            let drawn = craft_geom::Shape::bounding_box(&outline);
            assert_eq!(rule, FillRule::NonZero);
            assert!((drawn.x0 - b.x0).abs() < 1e-6 && (drawn.x1 - b.x1).abs() < 1e-6, "{shadow}: {drawn:?} {b:?}");
        }
        (subpaths, b.x0)
    };
    let corners = [Point::new(30.0, 30.0), Point::new(30.0, 10.0)];
    // Places over 10..40 pt, scaled about 25 pt: the original's left edge goes to -5 pt.
    let (subpaths, left) = placed([Point::new(10.0, 10.0), Point::new(10.0, 30.0)].into_iter().chain(corners).collect(), 10);
    assert_eq!(subpaths, 11);
    assert!((left + 5.0).abs() < 1e-4, "{left}");
    // Places over 10..1030 pt, scaled about 520 pt. Every anchor on the jagged side is a corner.
    let side = (0..3000).map(|i| Point::new(if i % 2 == 0 { 10.0 } else { 10.5 }, 10.0 + 20.0 * f64::from(i) / 2999.0));
    let (subpaths, left) = placed(side.chain(corners).collect(), 1000);
    assert!((600..=667).contains(&subpaths), "{subpaths}");
    assert!((left + 500.0).abs() < 1e-4, "{left}");
}

/// After a Rasterize effect on white, the clipping mask of Object > Rasterize is the box of the
/// image, as a Feather clips to on the canvas: also in each place of the image, and around copies
/// that each carry a shadow. An image that is clipped to the art keeps the outline of the art, and so
/// do the outlines that a drag draws.
#[test]
fn the_clipping_mask_after_a_rasterize_on_white_is_the_box_of_the_image() {
    use craft_geom::{PathData, Shape, SubPath};
    let raster = |clip: bool| ("rasterize", json!({"background": "white", "clippingMask": clip, "useDocumentResolution": false, "resolution": 72}));
    let copies = || ("distort.transform", json!({"moveH": 40, "copies": 1}));
    let feather = || ("stylize.feather", json!({"radius": 2}));
    let shadow = || ("stylize.dropShadow", json!({"x": 1, "y": 1, "blur": 0}));
    for (name, effects, corner, copied) in [
        ("an image", vec![raster(false), feather()], true, false),
        ("placed images", vec![raster(false), copies(), feather()], true, true),
        ("an image of copies", vec![shadow(), copies(), raster(false), feather()], true, true),
        ("clipped images", vec![raster(true), copies(), feather()], false, true),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let corners = [Point::new(10.0, 10.0), Point::new(30.0, 10.0), Point::new(10.0, 30.0)];
        let ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut path = Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&corners, true)), ap);
        path.appearance.effects = effects.into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
        d.insert(Some(d.layers[0].id), 0, path.clone()).unwrap();
        let symbols = d.symbol_boxes();
        let (mask, _) = super::bounds::drawn_outline(&symbols, &path).unwrap();
        let mut drawn = vec![];
        super::bounds::drawn_outlines(&d, &symbols, &path, &mut 1000, &mut drawn).unwrap();
        // The triangle, and the corner of its box that it leaves out.
        let places: &[f64] = if copied { &[0.0, 40.0] } else { &[0.0] };
        for x in places {
            let (inside, outside) = (Point::new(14.0 + x, 14.0), Point::new(27.0 + x, 27.0));
            assert_ne!(mask.winding(inside), 0, "{name}, {x}");
            assert_eq!(mask.winding(outside) != 0, corner, "{name}, {x}");
            assert!(drawn.iter().any(|o| o.winding(inside) != 0), "{name}, {x}");
            assert!(drawn.iter().all(|o| o.winding(outside) == 0), "{name}, {x}");
        }
    }
}

/// A shadow in the image of a Rasterize effect on white does not follow a Transform effect that the
/// geometry pass left out, so the box of the image that later effects clip to has room for the shadow
/// where it is drawn.
#[test]
fn the_box_of_an_image_on_white_leaves_out_a_skipped_transform() {
    use craft_geom::{Anchor, PathData, Shape, SubPath};
    let anchors = (0..=30_000).map(|i| {
        let x = 2.0 * f64::from(i);
        Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
    });
    let art = PathData::single(SubPath::new(anchors.collect(), true));
    let b = art.bounds().unwrap();
    let mut d = Document::new(200.0, 200.0);
    let mut path = Node::path(d.alloc_id(), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    path.appearance.effects = [
        ("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0})),
        ("distort.transform", json!({"scaleH": 100000, "scaleV": 100000})),
        ("rasterize", json!({"background": "white", "useDocumentResolution": false, "resolution": 72})),
        ("distort.transform", json!({"moveH": 5})),
        ("stylize.feather", json!({"radius": 2})),
    ]
    .into_iter()
    .map(|(id, params)| Effect { id: id.into(), params, visible: true })
    .collect();
    d.insert(Some(d.layers[0].id), 0, path.clone()).unwrap();
    let symbols = d.symbol_boxes();
    let (feathered, _) = super::bounds::image_outline(&symbols, &path, super::Rows::drawn(false)).unwrap();
    let (mask, _) = super::bounds::drawn_outline(&symbols, &path).unwrap();
    for (name, outline) in [("feather", feathered), ("mask", mask)] {
        // The art, 5 pt to the right, and its shadow 10 pt past it, in whole pixels.
        let right = outline.bounding_box().x1 - b.x1;
        assert!((14.0..=20.0).contains(&right), "{name}: {right}");
    }
}

/// An export draws a Rasterize image over the pixel budget on its own grid in bands, and the
/// raster kept from that draw counts the images the bands could not decode: later frames drawn
/// from it count them too.
#[test]
fn a_rasterize_image_drawn_in_bands_counts_the_images_it_could_not_decode() {
    use super::raster::RASTERIZED;
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let mut d = Document::new(100.0, 100.0);
    // A PNG signature with nothing after it.
    d.images.insert("cut".into(), ImageBlob::new("image/png", b"\x89PNG\r\n\x1a\n".to_vec()));
    let im =
        ImageObject { key: "cut".into(), width: 100, height: 100, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.appearance.effects = [
        ("rasterize", json!({"background": "white", "useDocumentResolution": false, "resolution": 2400})),
        ("blur.gaussian", json!({"radius": 0.5})),
    ]
    .into_iter()
    .map(|(id, params)| Effect { id: id.into(), params, visible: true })
    .collect();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { rasterize_bands: true, ..Default::default() };
    let mut r = Renderer::new();
    for frame in 0..3 {
        let (before, drawn) = (crate::paint::decode_failures(), RASTERIZED.with(|n| n.get()));
        r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert!(crate::paint::decode_failures() > before, "frame {frame}");
        let bands = RASTERIZED.with(|n| n.get()) - drawn;
        assert_eq!(bands > 1, frame == 0, "frame {frame}: {bands} images drawn");
    }
    assert_eq!(r.pixel_fx.len(), 1, "the later frames draw from the raster kept");
}

#[test]
fn a_rasterize_image_drawn_in_bands_leaves_out_an_object_with_an_incomplete_mask() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind, OpacityMask};

    let mut d = Document::new(12.0, 12.0);
    d.images.insert("cut-mask".into(), ImageBlob::new("image/png", b"truncated mask PNG".to_vec()));
    let image = ImageObject {
        key: "cut-mask".into(),
        width: 1,
        height: 1,
        xf: Affine::translate((5.0, 9.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut art =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 12.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let image = Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))));
    let mask_art = Node::group(d.alloc_id(), vec![image]);
    art.extras_mut().mask = Some(Box::new(OpacityMask::new(mask_art, false)));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    d.insert(Some(d.layers[0].id), 0, group).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let view = Affine::scale(400.0 / 12.0);
    let before = crate::paint::decode_failures();
    let whole = Renderer::new().render(&d, 400, 400, view, &opts);
    assert_eq!(crate::paint::decode_failures() - before, 1);
    let mut r = Renderer::new();
    let from_frame = RASTERIZED_FROM_FRAME.get();
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let draws = [(); 2].map(|()| {
        let before = crate::paint::decode_failures();
        let band_fallbacks = crate::rasterize_band_fallbacks();
        let rendered = r.render(&d, 400, 400, view, &opts);
        assert_eq!(
            crate::rasterize_band_fallbacks() - band_fallbacks,
            1,
            "each frame reports one fallback for the incomplete mask, including when it draws from the kept raster"
        );
        (rendered, crate::paint::decode_failures() - before)
    });
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(whole.pixel(200, 40), [0; 4], "the incomplete mask hides the object above the broken image");
    for (draw, failures) in draws {
        assert!(draw.pixels == whole.pixels, "the incomplete mask hides the object in every band");
        assert_eq!(failures, 1, "only the frame-resolution draw contributes the failure");
    }
    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 1, "the second frame draws from the kept raster");
    assert!(r.pixel_fx.values().any(|e| e.image_left_out), "the kept raster reports incomplete mask art");
}

/// A filter that a band would draw below full resolution rejects the bands, so the image is made
/// from the frame and counts one fallback.
#[test]
fn a_rasterize_band_with_a_reduced_filter_falls_back_to_the_frame() {
    use super::RasterFx;
    use super::entries::Content;
    use super::pixels::FilterReach;
    use super::raster::{FILTER_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME, band_work_fallbacks};

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let chain = [RasterFx::Rasterize(effect)];
        let mut r = Renderer::new();
        let before = crate::rasterize_band_fallbacks();
        let work_fallbacks = band_work_fallbacks();
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let budget = RASTERIZE_BUDGET.replace(108.0);
        // The blur margin pushes the first band over the filter budget.
        let filter_budget = FILTER_PIXEL_BUDGET.replace(320.0);
        let mut filter_draws_in_band = 0;
        let mut filter_draws_from_frame = 0;
        r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &chain, &mut |r, ctx, f| {
            r.with_filters(ctx, f, FilterReach::Spreads(rect), 2.0, None, |r, _, _, _| {
                if r.rasterize_band.is_some() {
                    filter_draws_in_band += 1;
                } else {
                    filter_draws_from_frame += 1;
                }
            });
        });
        FILTER_PIXEL_BUDGET.set(filter_budget);
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(crate::rasterize_band_fallbacks() - before, 1);
        assert_eq!(band_work_fallbacks() - work_fallbacks, 1);
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 1);
        assert_eq!(filter_draws_in_band, 0);
        assert_eq!(filter_draws_from_frame, 1);
    });
}

/// A pixel effect reduced on a cropped grid rejects the bands. The frame-resolution retry counts
/// one fallback and stays out of the cache.
#[test]
fn a_rasterize_band_with_reduced_pixel_content_falls_back_to_the_frame() {
    use super::RasterFx;
    use super::entries::Content;
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME, band_work_fallbacks};

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: Some(0),
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let child = Content { cache: None, ..content };
        let outer = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(144.0), ..effect })];
        let blur = [RasterFx::GaussianBlur { radius: 2.0, linear: false }];
        let mut r = Renderer::new();
        let before = crate::rasterize_band_fallbacks();
        let work_fallbacks = band_work_fallbacks();
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let budget = RASTERIZE_BUDGET.replace(288.0);
        // The blur region exceeds the pixel content budget on the higher-resolution band grid
        // and fits on the frame grid.
        let pixel_budget = PIXEL_CONTENT_BUDGET.replace(600.0);
        let mut bands_attempted = 0;
        let mut source_draws_in_band = 0;
        let mut source_draws_from_frame = 0;
        r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &outer, &mut |r, ctx, f| {
            let in_band = r.rasterize_band.is_some();
            bands_attempted += usize::from(in_band);
            r.pixel_content(ctx, f, &child, &blur, &mut |_, _, _| {
                if in_band {
                    source_draws_in_band += 1;
                } else {
                    source_draws_from_frame += 1;
                }
            });
        });
        PIXEL_CONTENT_BUDGET.set(pixel_budget);
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(source_draws_in_band, 0, "the reduced band rejects the blur before painting its source");
        assert_eq!(bands_attempted, 1, "the first band reaches the blur");
        assert_eq!(source_draws_from_frame, 1, "the frame-resolution retry paints the blur source");
        assert_eq!(crate::rasterize_band_fallbacks() - before, 1);
        assert_eq!(band_work_fallbacks() - work_fallbacks, 1);
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 1);
        assert!(r.pixel_fx.is_empty(), "the frame-resolution retry stays out of the cache");
    });
}

/// The first band's padded region contains the whole blur and reduces it. The next band crops
/// the blur and fits it at full resolution, so Rasterize falls back to the frame.
#[test]
fn a_rasterize_band_with_reduced_croppable_pixel_content_falls_back_to_the_frame() {
    use super::RasterFx;
    use super::entries::Content;
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::RASTERIZE_BUDGET;

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let blur_rect = Rect::new(3.0, 3.0, 9.0, 5.5);
        let child = Content { reach: blur_rect, object: blur_rect, ..content };
        let outer = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(144.0), ..effect })];
        let blur = [RasterFx::GaussianBlur { radius: 2.0, linear: false }];
        let before = crate::rasterize_band_fallbacks();
        let budget = RASTERIZE_BUDGET.replace(288.0);
        let pixel_budget = PIXEL_CONTENT_BUDGET.replace(500.0);
        Renderer::new().pixel_content(&mut f.offscreen_context(12, 12), f, &content, &outer, &mut |r, ctx, f| {
            r.pixel_content(ctx, f, &child, &blur, &mut |_, _, _| {});
        });
        PIXEL_CONTENT_BUDGET.set(pixel_budget);
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(crate::rasterize_band_fallbacks() - before, 1);
    });
}

/// The full band's padded shadow needs a reduced grid. The shorter band fits the shadow's crop
/// at full resolution, so Rasterize draws the image at frame resolution.
#[test]
fn a_rasterize_band_with_a_reduced_cropped_shadow_falls_back_to_the_frame() {
    use super::RasterFx;
    use super::entries::Content;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use super::renderer::SHADOW_PIXEL_BUDGET;
    use vectorcraft_doc::color::BlendMode;

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let child = Content { cache: Some(0), ..content };
        let outer = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(144.0), ..effect })];
        let shadow =
            [RasterFx::DropShadow { mode: BlendMode::Normal, opacity: 1.0, dx: 0.0, dy: 0.0, blur: 4.0, color: Color::BLACK, darkness: None }];
        let before = crate::rasterize_band_fallbacks();
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let budget = RASTERIZE_BUDGET.replace(480.0);
        let shadow_budget = SHADOW_PIXEL_BUDGET.replace(2000.0);
        Renderer::new().pixel_content(&mut f.offscreen_context(12, 12), f, &content, &outer, &mut |r, ctx, f| {
            r.raster_fx(ctx, f, &child, &shadow, false, &mut |_, _, _| {});
        });
        SHADOW_PIXEL_BUDGET.set(shadow_budget);
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(crate::rasterize_band_fallbacks() - before, 1);
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 1);
    });
}

/// Nested groups exceed the offscreen budget in a Rasterize band. Rasterize draws the image at
/// frame resolution and leaves the retry out of the cache.
#[test]
fn a_rasterize_band_that_exceeds_the_group_offscreen_budget_falls_back_to_the_frame() {
    use super::RasterFx;
    use super::entries::Content;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use vectorcraft_doc::NodeId;
    use vectorcraft_doc::color::BlendMode;

    with_small_banded_rasterize(|f, effect| {
        let rect = f.visible;
        let strip = Rect::new(0.0, 0.0, rect.x1, 4.0);
        let filled = |id, bounds, color| Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let mut leaf = filled(10, strip, Color::rgb(0.8, 0.3, 0.5));
        leaf.blend = BlendMode::Multiply;
        let mut inner = Node::group(NodeId(11), vec![Arc::new(leaf)]);
        inner.blend = BlendMode::Multiply;
        let backdrop = filled(12, strip, Color::rgb(0.2, 0.6, 0.8));
        let mut middle = Node::group(NodeId(13), vec![Arc::new(backdrop), Arc::new(inner)]);
        middle.opacity = 0.5;
        let background = filled(14, rect, Color::WHITE);
        let mut art = Node::group(NodeId(15), vec![Arc::new(background), Arc::new(middle)]);
        art.isolate = true;
        let art = Arc::new(art);
        let content = Content {
            node: &art,
            owner: None,
            instance: None,
            cache: Some(0),
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let chain = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(144.0), ..effect })];
        let before = crate::rasterize_band_fallbacks();
        let from_frame = RASTERIZED_FROM_FRAME.get();
        // The isolated group covers the band. The two backdrop-copy groups together exceed the
        // remaining budget in the first band because their padded bounds cover over 60% of it.
        let budget = RASTERIZE_BUDGET.replace(384.0);
        let mut r = Renderer::new();
        let mut bands_attempted = 0;
        r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &chain, &mut |r, ctx, f| {
            bands_attempted += usize::from(r.rasterize_band.is_some());
            r.draw_arc(ctx, f, &art);
        });
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(crate::rasterize_band_fallbacks() - before, 1);
        assert_eq!(bands_attempted, 1, "the first band reaches the nested groups");
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 1);
        assert!(r.pixel_fx.is_empty(), "the frame-resolution retry stays out of the cache");
    });
}

/// A whole-object pixel effect reduced below full resolution samples the same grid in every band,
/// so the image keeps its bands.
#[test]
fn a_rasterize_band_with_reduced_whole_object_pixel_content_keeps_the_bands() {
    use super::RasterFx;
    use super::entries::Content;
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use vectorcraft_effects::pixel::PixelFx;

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let outer = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(144.0), ..effect })];
        let blur = [RasterFx::Pixel(PixelFx::RadialBlur { amount: 10.0, zoom: false, passes: 6, center: [0.5, 0.5] })];
        let mut r = Renderer::new();
        let before = crate::rasterize_band_fallbacks();
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let budget = RASTERIZE_BUDGET.replace(288.0);
        let pixel_budget = PIXEL_CONTENT_BUDGET.replace(600.0);
        let mut reduced_draws_in_bands = 0;
        r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &outer, &mut |r, ctx, f| {
            r.pixel_content(ctx, f, &content, &blur, &mut |r, _, reduced| {
                reduced_draws_in_bands += usize::from(r.rasterize_band.is_some() && reduced.px > f.px);
            });
        });
        PIXEL_CONTENT_BUDGET.set(pixel_budget);
        RASTERIZE_BUDGET.set(budget);

        assert!(reduced_draws_in_bands > 1, "several bands draw the blur at reduced resolution");
        assert_eq!(crate::rasterize_band_fallbacks() - before, 0);
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 0);
    });
}

/// A filter reduced on a nested Rasterize image's own grid is reduced the same way in every band,
/// so the outer image keeps its bands.
#[test]
fn a_reduced_filter_on_a_nested_rasterize_grid_keeps_the_outer_bands() {
    use super::RasterFx;
    use super::entries::Content;
    use super::pixels::FilterReach;
    use super::raster::{FILTER_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let outer = [RasterFx::Rasterize(effect)];
        let nested = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(36.0), ..effect })];
        let mut r = Renderer::new();
        let before = crate::rasterize_band_fallbacks();
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let budget = RASTERIZE_BUDGET.replace(108.0);
        let filter_budget = FILTER_PIXEL_BUDGET.replace(320.0);
        let mut bands = 0;
        let mut reduced_filters_in_bands = 0;
        r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &outer, &mut |r, ctx, f| {
            bands += usize::from(r.rasterize_band.is_some());
            r.pixel_content(ctx, f, &content, &nested, &mut |r, ctx, f| {
                r.with_filters(ctx, f, FilterReach::Spreads(rect), 6.0, None, |r, _, filtered, _| {
                    reduced_filters_in_bands += usize::from(r.rasterize_band.is_some() && filtered.px > f.px);
                });
            });
        });
        FILTER_PIXEL_BUDGET.set(filter_budget);
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(crate::rasterize_band_fallbacks() - before, 0);
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 0);
        assert!(bands > 1);
        assert_eq!(reduced_filters_in_bands, bands);
    });
}

/// A band uses a separate raster cache key for a nested Rasterize image's fixed grid, where
/// reduced filters can draw.
#[test]
fn a_nested_rasterize_grid_uses_a_separate_raster_cache_key() {
    use super::entries::Reads;

    with_small_banded_rasterize(|f, _| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let reads = Reads::default();
        let mut r = Renderer::new();
        r.rasterize_band = Some(crate::RasterizeBand::Drawing);
        r.rasterize_band_fixed_grid = true;
        let fixed_grid = r.raster_inputs(f, &node, reads);

        r.rasterize_band_fixed_grid = false;
        let band_grid = r.raster_inputs(f, &node, reads);

        assert_ne!(fixed_grid.key, band_grid.key);
    });
}

/// The places of a placed image share the art of its group, and each place records the warnings of
/// making it.
#[test]
fn shared_group_art_repeats_its_warnings_in_each_place() {
    use crate::addons::halftone::{add_uncut_strokes, uncut_strokes};
    use crate::effects::stroke::{note_lobe_fallback, with_lobe_fallback};

    let mut d = Document::new(100.0, 100.0);
    let group = Arc::new(Node::group(d.alloc_id(), vec![]));
    let places = super::StagePlaces::of(group.clone(), false);
    let mut made = 0;
    for place in 0..3 {
        let before = uncut_strokes();
        let (art, lobe_fallback) = with_lobe_fallback(|| {
            places.shared_art(|| {
                made += 1;
                note_lobe_fallback();
                add_uncut_strokes(2);
                group.clone()
            })
        });
        assert!(Arc::ptr_eq(&art, &group), "place {place}");
        assert!(lobe_fallback, "place {place}");
        assert_eq!(uncut_strokes() - before, 2, "place {place}");
    }
    assert_eq!(made, 1);
}

/// A frame shares nothing with the places of an image that an earlier frame stopped drawing part way.
#[test]
fn a_new_frame_lets_go_of_the_places_of_a_stopped_one() {
    let d = Document::new(100.0, 100.0);
    let mut r = Renderer::new();
    r.fx_places = Some(std::rc::Rc::new(super::StagePlaces::of(d.layers[0].clone(), true)));
    r.fx_placement = Some(std::rc::Rc::new(super::Kept::for_placements()));
    r.fx_placed = Some(super::PlacedImages::default());
    r.fx_place = 3;
    r.begin_frame();
    assert!(r.fx_places.is_none());
    assert!(r.fx_placement.is_none());
    assert!(r.fx_placed.is_none());
    assert_eq!(r.fx_place, 0);
}

/// A stroke outline fallback in a Rasterize band reaches the draw only when the bands are kept,
/// not when they are discarded for the frame-resolution retry.
#[test]
fn only_kept_rasterize_bands_report_stroke_lobe_fallbacks() {
    use super::RasterFx;
    use super::entries::Content;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use crate::effects::stroke::{note_lobe_fallback, with_lobe_fallback};

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let chain = [RasterFx::Rasterize(effect)];
        for reject in [false, true] {
            let mut r = Renderer::new();
            r.set_stack_budget(10);
            let before = crate::rasterize_band_fallbacks();
            let from_frame = RASTERIZED_FROM_FRAME.get();
            let mut painted_band = false;
            let budget = RASTERIZE_BUDGET.replace(72.0);
            let ((), lobe_fallback) = with_lobe_fallback(|| {
                r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &chain, &mut |r, _, _| {
                    if r.rasterize_band.is_some() {
                        painted_band = true;
                        note_lobe_fallback();
                        if reject {
                            assert!(!r.charge_stack_work(11));
                        }
                    }
                });
            });
            RASTERIZE_BUDGET.set(budget);

            assert!(painted_band);
            assert_eq!(crate::rasterize_band_fallbacks() - before, u64::from(reject));
            assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, u64::from(reject));
            assert_eq!(lobe_fallback, !reject, "only a kept band contributes its stroke warning");
        }
    });
}

/// Each draw of a Rasterize image over the band limit counts one frame-dependent band fallback
/// and draws the image at the frame's resolution.
#[test]
fn a_rasterize_image_over_the_band_limit_reports_one_fallback_per_draw() {
    use super::raster::{RASTERIZED_FROM_FRAME, band_work_fallbacks};
    use crate::rasterize_band_fallbacks;

    // At 2400 ppi this square has more than 64 million pixels on its own grid.
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    let d = doc_with(Rect::new(8.0, 8.0, 264.0, 264.0), Color::BLACK, vec![("rasterize", params)]);
    let opts = RenderOptions { rasterize_bands: true, artboards: false, ..Default::default() };
    let mut r = Renderer::new();
    let from_frame = RASTERIZED_FROM_FRAME.get();
    for _ in 0..2 {
        let before = rasterize_band_fallbacks();
        let work_before = band_work_fallbacks();
        r.render(&d, 72, 72, Affine::scale(0.25), &opts);
        assert_eq!(rasterize_band_fallbacks() - before, 1, "each draw reports one band fallback");
        assert_eq!(band_work_fallbacks() - work_before, 1, "each draw marks its fallback as frame-dependent");
    }
    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 2, "each draw rasterizes at the frame's resolution");
}

#[test]
fn a_rasterize_image_drawn_in_bands_composes_into_the_effect_raster() {
    use super::pixels::BAND_DESTINATION;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED};

    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    let d = doc_with(Rect::new(10.0, 10.0, 22.0, 22.0), Color::BLACK, vec![("rasterize", params)]);
    let opts = RenderOptions { rasterize_bands: true, ..Default::default() };
    let mut r = Renderer::new();
    let before = RASTERIZED.get();
    let budget = RASTERIZE_BUDGET.replace(55_000.0);
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    RASTERIZE_BUDGET.set(budget);

    assert!(RASTERIZED.get() - before > 1);
    let raster = &r.pixel_fx.values().next().unwrap().image;
    assert_eq!(BAND_DESTINATION.get(), raster.data().as_ptr() as usize, "the bands write directly into the retained effect raster");
}

/// Coverage keeps the live cutoff and uses the surviving geometry's alpha on either image grid.
#[test]
fn bitmap_coverage_keeps_live_pixels_on_whole_banded_and_fallback_grids() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};

    let mut d = Document::new(12.0, 12.0);
    let mut path = |rect, opacity| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().opacity = opacity;
        Arc::new(n)
    };
    let keep = path(Rect::new(1.0, 1.25, 5.0, 11.0), 0.6);
    let clear = path(Rect::new(7.0, 1.25, 11.0, 11.0), 0.4);
    let mut group = Node::group(d.alloc_id(), vec![keep, clear]);
    group.appearance.effects.push(Effect {
        id: "rasterize".into(),
        params: json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400}),
        visible: true,
    });
    d.insert(Some(d.layers[0].id), 0, group).unwrap();

    let mut r = Renderer::new();
    let region = Rect::new(0.0, 0.0, 12.0, 12.0);
    let opts = RenderOptions { coverage_opacity: true, rasterize_bands: true, ..Default::default() };
    let live_opts = RenderOptions { coverage_opacity: false, ..opts.clone() };
    r.render_region_with(&d, region, 1.0, &live_opts);
    let rasterized = RASTERIZED.get();
    let whole = r.render_region_with(&d, region, 1.0, &opts);
    assert_eq!(RASTERIZED.get() - rasterized, 1, "the whole image draws once for coverage");

    let budget = RASTERIZE_BUDGET.replace(55_000.0);
    let rasterized = RASTERIZED.get();
    Renderer::new().render_region_with(&d, region, 1.0, &live_opts);
    let live_draws = RASTERIZED.get() - rasterized;
    let (rasterized, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
    let banded = Renderer::new().render_region_with(&d, region, 1.0, &opts);
    RASTERIZE_BUDGET.set(budget);

    assert!(live_draws > 1, "the image needs more than one band");
    assert_eq!(RASTERIZED.get() - rasterized, live_draws, "each band draws once for coverage");
    assert_eq!(RASTERIZED_FROM_FRAME.get(), from_frame, "the bands stay on the image grid");
    assert_eq!(whole.pixels, banded.pixels);
    assert_eq!(whole.pixel(3, 5), [0, 0, 0, 255]);
    assert_eq!(whole.pixel(9, 5), [0; 4]);

    let budget = RASTERIZE_BUDGET.replace(55_000.0);
    let from_frame = RASTERIZED_FROM_FRAME.get();
    let fallback = Renderer::new().render_region_with(&d, region, 1.0, &RenderOptions { rasterize_bands: false, ..opts.clone() });
    let fallback_draws = RASTERIZED_FROM_FRAME.get() - from_frame;
    RASTERIZE_BUDGET.set(budget);
    assert_eq!(fallback_draws, 2, "the fallback draws both sources at output resolution");
    assert_eq!(fallback.pixel(3, 5), [0, 0, 0, 255]);
    let edge = fallback.pixel(3, 1);
    assert!(edge[3] > 0 && edge[3] < 255, "the fallback carries partial edge coverage, got {edge:?}");
}

/// A Bitmap whose cells are smaller than an output pixel and that falls back to the output grid
/// keeps coverage only where the live Bitmap keeps pixels: an opaque white fill that the live
/// Bitmap clears stays clear, though it is fully covered at full opacity.
#[test]
fn bitmap_coverage_on_the_fallback_grid_keeps_only_live_pixels() {
    use super::raster::RASTERIZE_BUDGET;

    let mut d = Document::new(12.0, 12.0);
    let mut path = |rect, color, opacity| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().opacity = opacity;
        Arc::new(n)
    };
    let keep = path(Rect::new(1.0, 1.25, 5.0, 11.0), Color::BLACK, 0.6);
    let clear = path(Rect::new(7.0, 1.25, 11.0, 11.0), Color::WHITE, 1.0);
    let mut group = Node::group(d.alloc_id(), vec![keep, clear]);
    group.appearance.effects.push(Effect {
        id: "rasterize".into(),
        params: json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400}),
        visible: true,
    });
    d.insert(Some(d.layers[0].id), 0, group).unwrap();

    let region = Rect::new(0.0, 0.0, 12.0, 12.0);
    let opts = RenderOptions { coverage_opacity: true, rasterize_bands: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(55_000.0);
    let live = Renderer::new().render_region_with(&d, region, 1.0, &RenderOptions { coverage_opacity: false, ..opts.clone() });
    let coverage = Renderer::new().render_region_with(&d, region, 1.0, &opts);
    RASTERIZE_BUDGET.set(budget);
    assert_eq!(live.pixel(9, 5)[3], 0, "the live Bitmap clears the white fill");
    assert_eq!(coverage.pixel(9, 5), [0; 4], "coverage keeps only the pixels the live Bitmap keeps");
    assert!(live.pixel(3, 5)[3] > 0 && coverage.pixel(3, 5)[3] > 0, "the black fill stays");
}

/// A large Rasterize inside a band uses the band's resolution, so only the outer Rasterize draws on its own grid.
#[test]
fn a_rasterize_image_drawn_in_bands_uses_the_band_resolution_for_a_large_child_image() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};

    let render = |nested| {
        let mut d = Document::new(12.0, 12.0);
        let mut square =
            |at| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(at), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let art = square(Rect::new(1.0, 1.0, 11.0, 11.0));
        let corners = [square(Rect::new(0.0, 0.0, 1.0, 1.0)), square(Rect::new(11.0, 11.0, 12.0, 12.0))];
        let mut child = Node::group(d.alloc_id(), vec![art]);
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
        let effect = Effect { id: "rasterize".into(), params, visible: true };
        if nested {
            child.appearance.effects.push(effect.clone());
        }
        let mut outer = Node::group(d.alloc_id(), corners.into_iter().chain([Arc::new(child)]).collect());
        outer.appearance.effects.push(effect);
        d.insert(Some(d.layers[0].id), 0, outer).unwrap();

        let opts = RenderOptions { rasterize_bands: true, ..Default::default() };
        let (before, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
        Renderer::new().render(&d, 400, 400, Affine::scale(400.0 / 12.0), &opts);
        let frame_draws = RASTERIZED_FROM_FRAME.get() - from_frame;
        (RASTERIZED.get() - before - frame_draws, frame_draws)
    };
    let budget = RASTERIZE_BUDGET.replace(55_000.0);
    let (outer_bands, _) = render(false);
    let (image_draws, frame_draws) = render(true);
    RASTERIZE_BUDGET.set(budget);

    assert!(outer_bands > 1, "the outer Rasterize draws in bands");
    assert_eq!(image_draws, outer_bands, "only the outer bands draw on their own grid");
    assert!(frame_draws > 0, "the child Rasterize draws at the band's resolution");
}

/// A Rasterize image inside a band that would need bands of its own is made at the band's
/// resolution and counts a fallback; a smaller one draws whole without one.
#[test]
fn a_nested_rasterize_reports_a_fallback_when_it_uses_the_band_resolution() {
    use super::RasterFx;
    use super::entries::Content;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME, band_work_fallbacks};

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let cached_child = Content { cache: Some(0), ..content };
        let outer = [RasterFx::Rasterize(effect)];
        let budget = RASTERIZE_BUDGET.replace(72.0);
        for (ppi, needs_bands) in [(72.0, true), (36.0, false)] {
            let child = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(ppi), ..effect })];
            let mut r = Renderer::new();
            if needs_bands {
                let opts = RenderOptions { rasterize_bands: false, anti_alias: crate::AntiAlias::Art, ..f.opts.clone() };
                let frame = crate::Frame { opts: &opts, ..*f };
                r.pixel_content(&mut frame.offscreen_context(12, 12), &frame, &cached_child, &child, &mut |_, _, _| {});
                assert!(r.pixel_fx.values().any(|e| e.view.is_none()), "the draw outside a band keeps the whole child raster");
            }
            let before = crate::rasterize_band_fallbacks();
            let work_fallbacks = band_work_fallbacks();
            let from_frame = RASTERIZED_FROM_FRAME.get();
            let mut bands = 0;
            r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &outer, &mut |r, ctx, f| {
                assert!(r.rasterize_band.is_some(), "the outer Rasterize stays on its own grid");
                bands += 1;
                r.pixel_content(ctx, f, &cached_child, &child, &mut |_, _, _| {});
            });

            assert!(bands > 1);
            let expected = if needs_bands { bands } else { 0 };
            assert_eq!(crate::rasterize_band_fallbacks() - before, expected);
            assert_eq!(band_work_fallbacks() - work_fallbacks, expected);
            assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, expected);
        }
        RASTERIZE_BUDGET.set(budget);
    });
}

fn rasterized_symbol_group() -> Document {
    use vectorcraft_doc::{NodeKind, Symbol};

    let mut d = Document::new(100.0, 100.0);
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144});
    group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    d
}

#[test]
fn a_rasterize_image_drawn_in_bands_charges_for_one_symbol_draw() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};
    use crate::renderer::SYMBOL_START;
    use vectorcraft_doc::MAX_SYMBOL_NODES;

    let d = rasterized_symbol_group();
    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let (before, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
    let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let budget = RASTERIZE_BUDGET.replace(15_000.0);
    let mut r = Renderer::new();
    let got = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    RASTERIZE_BUDGET.set(budget);
    SYMBOL_START.set(start);

    let draws = RASTERIZED.get() - before;
    assert!(draws > 1, "several bands draw the symbol on the image grid");
    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 0, "each band can use the last node in the frame's allowance");
    assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES, "the image charges one node to the frame");
    assert_eq!(r.band_extra_symbol_nodes, draws - 1, "each repeated draw charges one extra node");
    assert_eq!(got.pixel(50, 10), [0, 0, 0, 255], "the symbol covers the top of the image");
    assert_eq!(got.pixel(50, 90), [0, 0, 0, 255], "the symbol covers the bottom of the image");
}

#[test]
fn a_banded_rasterize_image_leaves_room_for_a_later_symbol() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};
    use crate::renderer::SYMBOL_START;
    use vectorcraft_doc::{MAX_SYMBOL_NODES, NodeKind};

    let mut d = rasterized_symbol_group();
    let later =
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((100.0, 0.0)) * Affine::scale(0.25) });
    d.insert(Some(d.layers[0].id), 1, later).unwrap();
    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - 2);
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let (before, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
    let mut banded = Renderer::new();
    let got = banded.render(&d, 125, 100, Affine::IDENTITY, &opts);
    let (band_draws, fallbacks) = (RASTERIZED.get() - before, RASTERIZED_FROM_FRAME.get() - from_frame);
    RASTERIZE_BUDGET.set(40_000.0);
    let before = RASTERIZED.get();
    let mut whole = Renderer::new();
    whole.render(&d, 125, 100, Affine::IDENTITY, &opts);
    let whole_draws = RASTERIZED.get() - before;
    RASTERIZE_BUDGET.set(budget);
    SYMBOL_START.set(start);

    assert_eq!(band_draws, 2, "the image draws in two bands");
    assert_eq!(fallbacks, 0, "both bands complete on the image grid");
    assert_eq!(whole_draws, 1, "the whole image draws once");
    assert_eq!(got.pixel(110, 10), [0, 0, 0, 255], "the later instance draws outside the banded image");
    assert_eq!(banded.symbol_nodes, whole.symbol_nodes, "both drawings charge the frame for the same two instances");
}

#[test]
fn a_rasterize_image_retries_bands_when_the_symbol_allowance_is_available() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};
    use crate::renderer::SYMBOL_START;

    let d = rasterized_symbol_group();
    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let mut r = Renderer::new();
    let from_frame = RASTERIZED_FROM_FRAME.get();
    let budget = RASTERIZE_BUDGET.replace(15_000.0);
    let start = SYMBOL_START.replace(vectorcraft_doc::MAX_SYMBOL_NODES);
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let fallback_draws = RASTERIZED_FROM_FRAME.get() - from_frame;

    SYMBOL_START.set(vectorcraft_doc::MAX_SYMBOL_NODES - 1);
    let before = RASTERIZED.get();
    let retried = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let retry_draws = RASTERIZED.get() - before;
    let retry_fallbacks = RASTERIZED_FROM_FRAME.get() - from_frame - fallback_draws;
    let fresh = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    SYMBOL_START.set(start);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(fallback_draws, 1, "the first frame falls back to the frame grid");
    assert!(retry_draws > 1, "the second frame draws on the image grid in bands");
    assert_eq!(retry_fallbacks, 0, "the second frame completes the bands");
    assert!(retried.pixels == fresh.pixels, "the retried bands match a fresh renderer");
}

pub(super) fn with_small_banded_rasterize(test: impl FnOnce(&crate::Frame<'_>, vectorcraft_effects::Rasterize)) {
    use crate::{Frame, ink::Ink};
    use vectorcraft_effects::Rasterize;

    let d = Document::new(12.0, 12.0);
    let symbols = d.symbol_boxes().quick();
    let opts = RenderOptions { rasterize_bands: true, ..Default::default() };
    let rect = Rect::new(0.0, 0.0, 12.0, 12.0);
    let f = Frame {
        mt: false,
        exact_pans: true,
        patch: None,
        doc: &d,
        brush_plate: None,
        symbols: &symbols,
        view: Affine::IDENTITY,
        visible: rect,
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
    let effect = Rasterize {
        ppi: Some(72.0),
        color_model: vectorcraft_doc::RasterColorModel::Document,
        white: true,
        anti_alias: true,
        hinted: false,
        clipping_mask: false,
        add_around: 0.0,
    };
    test(&f, effect);
}

#[test]
fn a_rasterize_image_drawn_in_bands_charges_for_one_image_stack_draw() {
    use super::raster::{RASTERIZE_BUDGET, image_bands};
    use vectorcraft_effects::{PixelSpace, pixel::Channels};

    with_small_banded_rasterize(|f, effect| {
        let rect = f.visible;
        let mut r = Renderer::new();
        r.set_stack_budget(10);
        r.stack_work = 2;
        r.band_extra_stack_work = 6;
        let space = PixelSpace {
            to_doc: Affine::IDENTITY,
            px: 1.0,
            center: rect.center(),
            size: rect.size().to_vec2(),
            painted: None,
            channels: Channels::Rgb,
            line: 1.0,
            extent: 0.0,
        };
        let bands = image_bands(rect, 1.0, space.to_doc, (12, 12), 72.0).unwrap();
        let mut data = vec![0; 12 * 12 * 4];
        let mut work = [4, 6].into_iter();
        let mut charges = Vec::new();
        let budget = RASTERIZE_BUDGET.replace(72.0);
        let composed = r.rasterize_bands(f, &effect, rect, &bands, (&mut data, 12, &space), &mut |r, _, _| {
            charges.push(r.charge_stack_work(work.next().unwrap()));
        });
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(charges, [true, true], "each band starts with the same frame allowance");
        assert!(composed, "a band can spend the exact remainder of the extra allowance");
        assert_eq!(r.stack_work, 8, "the largest band charge counts toward the frame allowance");
        assert_eq!(r.band_extra_stack_work, 10, "the smaller charge spends the remaining extra allowance");
    });
}

#[test]
fn extra_rasterize_band_work_skips_later_attempts_in_the_same_frame() {
    use super::RasterFx;
    use super::entries::Content;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME, band_work_fallbacks};
    use crate::rasterize_band_fallbacks;

    with_small_banded_rasterize(|f, effect| {
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let chain = [RasterFx::Rasterize(effect)];
        let mut r = Renderer::new();
        r.set_stack_budget(10);
        r.stack_work = 2;
        r.band_extra_stack_work = 6;
        let draw = |r: &mut Renderer| {
            let (before, from_frame, work_fallbacks) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get(), band_work_fallbacks());
            let band_fallbacks = rasterize_band_fallbacks();
            r.pixel_content(&mut f.offscreen_context(12, 12), f, &content, &chain, &mut |r, _, _| {
                if r.rasterize_band.is_some() {
                    let _ = r.charge_stack_work(5);
                }
            });
            let fallback_draws = RASTERIZED_FROM_FRAME.get() - from_frame;
            let work = (RASTERIZED.get() - before - fallback_draws, fallback_draws, band_work_fallbacks() - work_fallbacks);
            (work, rasterize_band_fallbacks() - band_fallbacks)
        };

        let budget = RASTERIZE_BUDGET.replace(72.0);
        let (denied, denied_warnings) = draw(&mut r);
        let (stack_work, extra) = (r.stack_work, r.band_extra_stack_work);
        let (skipped, skipped_warnings) = draw(&mut r);
        r.begin_frame();
        let ((resumed_bands, resumed_fallbacks, resumed_work_fallbacks), resumed_warnings) = draw(&mut r);
        // With room for a whole image, the same art no longer needs to try bands.
        RASTERIZE_BUDGET.set(144.0);
        let (whole, whole_warnings) = draw(&mut r);
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(denied, (2, 1, 1), "the second band exceeds the extra allowance and the image retries on the frame grid");
        assert_eq!(denied_warnings, 1, "discarding bands after a work denial reports one fallback");
        assert_eq!(stack_work, 2, "the discarded bands restore the frame allowance");
        assert_eq!(extra, 16, "all stack work in the discarded attempt counts as extra work");
        assert_eq!(skipped, (0, 1, 1), "once extra work reaches one allowance, skip bands and mark the retry as a work fallback");
        assert_eq!(skipped_warnings, 1, "skipping bands after spending the allowance reports one fallback");
        assert!(resumed_bands > 1, "a new frame can draw bands again");
        assert_eq!(resumed_fallbacks, 0, "the new frame completes the bands");
        assert_eq!(resumed_work_fallbacks, 0, "completed bands leave the work fallback count unchanged");
        assert_eq!(resumed_warnings, 0, "completed bands leave the public fallback count unchanged");
        assert_eq!(whole, (1, 0, 0), "a successful whole-image draw after band rejection adds no fallback");
        assert_eq!(whole_warnings, 0, "a successful whole-image draw reports no fallback");
    });
}

/// Both passes of a transparent Bitmap have to fit a tile that only one of them could reuse. The
/// tiles they charge are free in both passes of a later Bitmap with the same kind of passes.
#[test]
fn bitmap_passes_reuse_only_the_tiles_charged_in_both() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(90);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let id = TileId { art: 1, coverage: false };
    let mut r = Renderer::new();
    let kept = r.charge_tile_draw(tile.clone(), id, false, None, &Default::default());

    let start = r.band_pixels.clone();
    let (reused_left, reused) = r.bitmap_band_pass(&start, BitmapPasses::Inks, |r| {
        r.replay_band_pixels(&kept);
        r.band_pixels.left()
    });
    let (drawn_left, drawn) = r.bitmap_band_pass(&start, BitmapPasses::Inks, |r| {
        r.charge_tile_draw(tile, id, false, None, &Default::default());
        r.band_pixels.left()
    });
    r.charge_bitmap_passes(&start, BitmapPasses::Inks, [reused, drawn]);
    let left = r.band_pixels.left();

    // Leave less than the tile's 20 pixels.
    r.band_pixels.reserve(40);
    let start = r.band_pixels.clone();
    let [inks, coverage] =
        [BitmapPasses::Inks, BitmapPasses::Coverage].map(|passes| r.bitmap_band_pass(&start, passes, |r| r.band_pixels.admits(&kept)).0);
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!([reused_left, drawn_left], [50, 50], "both passes have the same pixels left after the tile");
    assert_eq!(left, 50, "the kept tile is charged once and the tile drawn again is charged again");
    assert!(inks, "a later Bitmap reuses the tiles of both ink planes");
    assert!(!coverage, "live and coverage passes have not both charged the tile");
}

/// Both passes of a transparent Bitmap have the same pixels left after a Bitmap inside it, whose own
/// live pass draws again in the outer coverage pass. The frame is charged for all three draws.
#[test]
fn a_nested_bitmap_leaves_both_outer_passes_the_same_pixels() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let mut r = Renderer::new();

    // Each draw of the nested Bitmap paints the tile, painted below it too, and plans 10 pixels more.
    let start = r.band_pixels.clone();
    let ((live_tile, live_left), live) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| {
        let kept = r.charge_tile_draw(tile.clone(), TileId { art: 1, coverage: false }, false, None, &Default::default());
        r.band_pixels.reserve(10);
        (kept, r.band_pixels.left())
    });
    let (coverage_left, coverage) = r.bitmap_coverage_pass(&start, |r| {
        let kept = r.charge_tile_draw(tile, TileId { art: 1, coverage: true }, false, Some(&live_tile), &Default::default());
        let start = r.band_pixels.clone();
        let ((), nested_live) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| {
            r.replay_band_pixels(&live_tile);
            r.band_pixels.reserve(10);
        });
        let ((), nested_coverage) = r.bitmap_coverage_pass(&start, |r| {
            r.replay_band_pixels(&kept);
            r.band_pixels.reserve(10);
        });
        r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [nested_live, nested_coverage]);
        r.band_pixels.left()
    });
    r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [live, coverage]);
    let left = r.band_pixels.left();
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!([live_left, coverage_left], [70, 70], "both passes count the tile and the nested image once");
    assert_eq!(left, 30, "the frame counts the live and coverage tiles and three nested images");
}

/// In a coverage pass, a tile drawn again in the other opacity mode is free only when it stands for
/// the kept tile that the pass drew first.
#[test]
fn coverage_tile_redraw_counts_unless_it_stands_for_the_live_tile() {
    use super::raster::{BandPixels, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let [redrawn_left, standing_left] = [false, true].map(|kept| {
        let (left, _) = r.bitmap_coverage_pass(&start, |r| {
            let live = r.charge_tile_draw(tile.clone(), TileId { art: 1, coverage: false }, false, None, &Default::default());
            r.charge_tile_draw(tile.clone(), TileId { art: 1, coverage: true }, false, kept.then_some(&live), &Default::default());
            r.band_pixels.left()
        });
        left
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(redrawn_left, 60, "a redraw without a reusable tile counts again");
    assert_eq!(standing_left, 80, "a redraw that stands for the kept live tile is free");
}

/// In a coverage pass, only the first draw of a tile in the other opacity mode is free. Drawing it
/// again in either mode, as when the tile cache dropped it, counts in full.
#[test]
fn coverage_tile_drawn_again_in_the_same_mode_counts() {
    use super::raster::{BandPixels, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let lefts = [[false, true, true, false], [true, false, false, true], [false, false, true, true]].map(|modes| {
        let (left, _) = r.bitmap_coverage_pass(&start, |r| {
            // The last tile drawn in each mode, as the tile cache keeps it.
            let mut kept: [Option<BandPixels>; 2] = [None, None];
            modes.map(|coverage| {
                let id = TileId { art: 1, coverage };
                let other = kept[usize::from(!coverage)].as_ref();
                let start = other.filter(|other| r.band_pixels.repeats_tile(id, other)).map(|other| r.band_pixels.tile_start(id, other));
                let room = start.as_ref().unwrap_or(&r.band_pixels).left();
                let drawn = r.charge_tile_draw(tile.clone(), id, false, other, &Default::default());
                kept[usize::from(coverage)] = Some(drawn);
                (room, r.band_pixels.left())
            })
        });
        left
    });
    // A kept tile that this pass drew in both modes needs room for its pixels when they are a new draw.
    let (admitted, _) = r.bitmap_coverage_pass(&start, |r| {
        let draw = |coverage, other: Option<&BandPixels>| {
            Renderer::new().charge_tile_draw(tile.clone(), TileId { art: 1, coverage }, false, other, &Default::default())
        };
        let live = draw(false, None);
        let kept = [live.clone(), draw(true, Some(&live)), draw(true, None)];
        r.band_pixels.reserve(70);
        let first = r.band_pixels.admits(&kept[0]);
        r.replay_band_pixels(&kept[0]);
        let other_mode = r.band_pixels.admits(&kept[1]);
        r.replay_band_pixels(&kept[1]);
        [first, other_mode, r.band_pixels.admits(&kept[1]), r.band_pixels.admits(&kept[2])]
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    let expected = [(100, 80), (100, 80), (80, 60), (60, 40)];
    assert_eq!(
        lefts,
        [expected, expected, [(100, 80), (80, 60), (80, 60), (60, 40)]],
        "pixels left before and after each draw, live first, coverage first, and two live draws first"
    );
    assert_eq!(admitted, [true, true, true, false], "only the new draw in the same mode needs more room");
}

/// Inside a coverage pass, the live pass of a nested Bitmap counts a tile that it draws again while
/// the nested coverage pass reuses its own. A redraw in both passes counts once.
#[test]
fn a_nested_live_pass_counts_the_tiles_it_alone_draws_again() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    // `other` is the kept tile in the other opacity mode.
    let draw = |r: &mut Renderer, coverage, other: Option<&BandPixels>| {
        r.charge_tile_draw(tile.clone(), TileId { art: 1, coverage }, false, other, &Default::default())
    };
    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    // A nested Bitmap whose live pass draws the tile again, and whose coverage pass draws it again
    // or reuses `kept`.
    let nested = |r: &mut Renderer, kept: Option<&BandPixels>| {
        let start = r.band_pixels.clone();
        let (live_tile, live) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| draw(r, false, kept));
        let ((), coverage) = r.bitmap_coverage_pass(&start, |r| match kept {
            Some(kept) => r.replay_band_pixels(kept),
            None => drop(draw(r, true, Some(&live_tile))),
        });
        r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [live, coverage]);
        r.band_pixels.left()
    };
    let (coverage_first, _) = r.bitmap_coverage_pass(&start, |r| {
        let kept = draw(r, true, None);
        [nested(r, Some(&kept)), nested(r, Some(&kept)), nested(r, None)]
    });
    let (live_first, _) = r.bitmap_coverage_pass(&start, |r| {
        draw(r, false, None);
        [nested(r, None), nested(r, None)]
    });
    let redraws = [1, 2].map(|coverage_draws| {
        let (left, _) = r.bitmap_coverage_pass(&start, |r| {
            let start = r.band_pixels.clone();
            let (live_tile, live) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| {
                draw(r, false, None);
                draw(r, false, None)
            });
            let ((), coverage) = r.bitmap_coverage_pass(&start, |r| {
                for _ in 0..coverage_draws {
                    draw(r, true, Some(&live_tile));
                }
            });
            r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [live, coverage]);
            r.band_pixels.left()
        });
        left
    });
    let replayed = [0, 1].map(|index| {
        let (left, _) = r.bitmap_coverage_pass(&start, |r| {
            let start = r.band_pixels.clone();
            let (draws, live) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| [draw(r, false, None), draw(r, false, None)]);
            let ((), coverage) = r.bitmap_coverage_pass(&start, |r| r.replay_band_pixels(&draws[index]));
            r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [live, coverage]);
            r.band_pixels.left()
        });
        left
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(coverage_first, [80, 60, 40], "the first live tile is free, and each redraw counts once");
    assert_eq!(live_first, [60, 40], "the first coverage tile is free and does not make the live redraw free");
    assert_eq!(redraws, [60, 60], "each coverage draw matches one live draw, including the first");
    assert_eq!(replayed, [60, 60], "both live draws count when coverage reuses either one");
}

/// Both passes of a transparent Bitmap count a tile that they draw again and the older tile that a
/// kept effect raster holds, whichever opacity mode the raster drew it in.
#[test]
fn a_kept_raster_of_an_older_tile_counts_in_both_bitmap_passes() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let draw = |r: &mut Renderer, coverage, other: Option<&BandPixels>| {
        r.charge_tile_draw(tile.clone(), TileId { art: 1, coverage }, false, other, &Default::default())
    };
    // The live and coverage tiles of an earlier frame, which the tile cache no longer holds.
    let old_live = draw(&mut Renderer::new(), false, None);
    let old_coverage = draw(&mut Renderer::new(), true, Some(&old_live));

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let ((live_tile, live_left), _) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| {
        let live_tile = draw(r, false, None);
        r.replay_band_pixels(&old_live);
        (live_tile, r.band_pixels.left())
    });
    let (after_live_raster, _) = r.bitmap_coverage_pass(&start, |r| {
        draw(r, true, Some(&live_tile));
        r.replay_band_pixels(&old_live);
        r.band_pixels.left()
    });
    // A nested Bitmap draws the live tile, and the raster holds the coverage tile.
    let (after_coverage_raster, _) = r.bitmap_coverage_pass(&start, |r| {
        r.replay_band_pixels(&live_tile);
        r.replay_band_pixels(&old_coverage);
        r.band_pixels.left()
    });
    // The new coverage tile is drawn after the raster and before the nested Bitmap's live tile.
    let (raster_first, _) = r.bitmap_coverage_pass(&start, |r| {
        r.replay_band_pixels(&old_coverage);
        draw(r, true, Some(&live_tile));
        r.replay_band_pixels(&live_tile);
        r.band_pixels.left()
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(live_left, 60, "the live pass counts the new tile and the raster's older one");
    assert_eq!(after_live_raster, live_left, "the raster's older live tile is not the live draw of the new coverage tile");
    assert_eq!(after_coverage_raster, live_left, "the raster's older coverage tile does not stand for the new live tile");
    assert_eq!(raster_first, live_left, "the new coverage tile stands for the new live tile after the raster's older one");
}

/// A Rasterize image that two pattern tiles show is charged once in each pass of a transparent
/// Bitmap, and the live and coverage images of the tiles count once in the coverage pass.
#[test]
fn a_rasterize_image_shared_by_two_pattern_tiles_is_charged_once() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut pixels = BandPixels::default();
    pixels.reserve(20);
    let [live_image, coverage_image] =
        [false, true].map(|coverage| Renderer::new().share_recorded_draw(pixels.clone(), TileId { art: 9, coverage }, None).0);

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let ((live_tiles, live_left), _) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| {
        let tiles = [1, 2].map(|art| r.charge_tile_draw(live_image.clone(), TileId { art, coverage: false }, false, None, &Default::default()));
        (tiles, r.band_pixels.left())
    });
    let ([coverage_left, both_left], _) = r.bitmap_coverage_pass(&start, |r| {
        for (art, live) in [1, 2].into_iter().zip(&live_tiles) {
            r.charge_tile_draw(coverage_image.clone(), TileId { art, coverage: true }, false, Some(live), &Default::default());
        }
        let coverage_left = r.band_pixels.left();
        live_tiles.iter().for_each(|tile| r.replay_band_pixels(tile));
        [coverage_left, r.band_pixels.left()]
    });
    // A nested Bitmap draws the first live tile, and the second tile is drawn for its coverage.
    let (mixed, _) = r.bitmap_coverage_pass(&start, |r| {
        r.replay_band_pixels(&live_tiles[0]);
        let id = TileId { art: 2, coverage: true };
        let room = r.band_pixels.tile_start(id, &live_tiles[1]).left();
        r.charge_tile_draw(coverage_image, id, false, Some(&live_tiles[1]), &Default::default());
        [room, r.band_pixels.left()]
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(live_left, 80, "the second tile shows the image that the first one charged");
    assert_eq!(coverage_left, 80, "the coverage pass charges its image once too");
    assert_eq!(both_left, 80, "the live tiles show the image that the coverage tiles stand for");
    assert_eq!(mixed, [100, 80], "the coverage image has the room that the live one had, and is free after it");
}

/// The images that one object has in two colors, as under a shadow with Darkness, are two draws in
/// the live pass. A nested transparent Bitmap that reuses both in the coverage pass charges neither again.
#[test]
fn a_nested_bitmap_reuses_the_images_of_one_object_in_two_colors_free() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};
    use crate::ink::Ink;

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut pixels = BandPixels::default();
    pixels.reserve(20);
    let [live, coverage] = [false, true].map(|coverage| {
        [Ink::Display, Ink::Display.darkened(0.5)]
            .map(|ink| Renderer::new().share_recorded_draw(pixels.clone(), TileId::image(9, (ink, false, false), coverage), None).0)
    });
    let draw = |r: &mut Renderer, images: &[BandPixels; 2]| {
        images.iter().for_each(|image| r.replay_band_pixels(image));
        r.band_pixels.left()
    };

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let (live_left, charged) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| draw(r, &live));
    let (lefts, _) = r.bitmap_coverage_pass(&start, |r| {
        r.band_pixels.set_live_draws(&charged);
        let before = draw(r, &coverage);
        let start = r.band_pixels.clone();
        let (_, first) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| draw(r, &live));
        let (_, second) = r.bitmap_coverage_pass(&start, |r| draw(r, &coverage));
        r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [first, second]);
        [before, r.band_pixels.left()]
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(live_left, 60, "the live pass charges the image in each color");
    assert_eq!(lefts, [60, 60], "the coverage pass charges both images once, before and after the nested Bitmap");
}

/// Inner Glow follows the pixels of an image, and of an image that a Transform effect places. A blend step
/// whose first member is an image is neither, although the step and the image both have the id 0.
#[test]
fn a_step_group_that_starts_with_an_image_is_not_the_group_of_that_image() {
    use super::renderer::paints_image;
    use vectorcraft_doc::{ImageObject, NodeId, NodeKind};

    for id in [0, 5] {
        let image =
            ImageObject { key: "k".into(), width: 20, height: 20, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(id), NodeKind::Image(Box::new(image)));
        let step = Node::group(NodeId(0), vec![Arc::new(n.clone())]);
        let moved = [("rasterize", json!({})), ("distort.transform", json!({"moveH": 5})), ("stylize.innerGlow", json!({}))];
        n.appearance.effects = moved.map(|(id, params)| Effect { id: id.into(), params, visible: true }).to_vec();
        let placed = effects::placed_image_group(&n).unwrap();
        assert_eq!([&n, &placed, &step].map(paints_image), [true, true, false], "the image has the id {id}");
    }
}

/// The Rasterize images placed inside one another on one path are different images, the same ones each
/// time the path is evaluated. A nested transparent Bitmap that reuses them in the coverage pass
/// charges none of them again.
#[test]
fn a_nested_bitmap_reuses_the_images_placed_in_a_placed_image_free() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId, image_owner};

    let mut d = Document::new(200.0, 200.0);
    let mut path = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    path.appearance.effects = [("rasterize", json!({"background": "transparent"})), ("distort.transform", json!({"moveH": 5, "copies": 1}))]
        .into_iter()
        .cycle()
        .take(6)
        .map(|(id, params)| Effect { id: id.into(), params, visible: true })
        .collect();
    // The path's last image, the one placed in it and the one placed in that.
    let owners = || {
        let (mut owners, mut n) = (vec![], path.clone());
        while let Some((stage, _)) = super::bounds::rasterize_stage(&d, &n) {
            let Some(group) = crate::effects::placed_image_group(&stage) else {
                owners.push(image_owner(&stage));
                break;
            };
            assert_eq!(group.id, path.id);
            owners.push(image_owner(&group));
            n = (*group.children().unwrap()[0]).clone();
        }
        owners
    };
    let images = owners();
    assert_eq!(images.len(), 3);
    assert_eq!(images, owners());
    let distinct: std::collections::BTreeSet<_> = images.iter().collect();
    assert_eq!(distinct.len(), 3, "{images:?}");

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut pixels = BandPixels::default();
    pixels.reserve(20);
    let colors = (crate::ink::Ink::Display, false, false);
    let [live, coverage] = [false, true].map(|coverage| {
        let charge = |owner: &u64| Renderer::new().share_recorded_draw(pixels.clone(), TileId::image(*owner, colors, coverage), None).0;
        images.iter().map(charge).collect::<Vec<_>>()
    });
    let draw = |r: &mut Renderer, images: &[BandPixels]| {
        images.iter().for_each(|image| r.replay_band_pixels(image));
        r.band_pixels.left()
    };

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let (live_left, charged) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| draw(r, &live));
    let (lefts, _) = r.bitmap_coverage_pass(&start, |r| {
        r.band_pixels.set_live_draws(&charged);
        let before = draw(r, &coverage);
        let start = r.band_pixels.clone();
        let (_, first) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| draw(r, &live));
        let (_, second) = r.bitmap_coverage_pass(&start, |r| draw(r, &coverage));
        r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [first, second]);
        [before, r.band_pixels.left()]
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(live_left, 40, "the live pass charges each image");
    assert_eq!(lefts, [40, 40], "the coverage pass charges each image once, before and after the nested Bitmap");
}

/// An image that holds pixels that only repeat others in a coverage pass is charged: the places
/// around it do not share it.
#[test]
fn repeated_band_pixels_are_a_charge() {
    use super::raster::{BandPixels, BitmapPasses};

    assert!(BandPixels::default().is_empty());
    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let mut pixels = BandPixels::default();
    pixels.reserve(20);
    let (repeated, _) = r.bitmap_coverage_pass(&start, |r| {
        let start = r.band_pixels.clone();
        r.record_band_pixels(|r| r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [pixels.clone(), BandPixels::default()])).1
    });
    assert!(!repeated.is_empty(), "the live pass of a Bitmap inside a coverage pass charges repeated pixels");
}

/// A kept coverage tile counts in a coverage pass for each draw of the live pass that it stands for.
/// A record that names a live tile that the live pass did not draw does not count again.
#[test]
fn a_kept_coverage_tile_counts_once_for_each_live_tile_that_was_drawn() {
    use super::raster::{BandPixels, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let draw = |coverage, other: Option<&BandPixels>| {
        Renderer::new().charge_tile_draw(tile.clone(), TileId { art: 1, coverage }, false, other, &Default::default())
    };
    let (old_live, live) = (draw(false, None), draw(false, None));
    let in_raster = draw(true, Some(&old_live));
    let direct = in_raster.standing_for(&live);
    let lefts = [&[&live][..], &[&old_live, &live]].map(|live_pass| {
        let mut r = Renderer::new();
        let start = r.band_pixels.clone();
        let ((), charged) = r.record_band_pixels(|r| live_pass.iter().for_each(|tile| r.replay_band_pixels(tile)));
        let live_left = r.band_pixels.left();
        let (left, _) = r.bitmap_coverage_pass(&start, |r| {
            r.band_pixels.set_live_draws(&charged);
            r.replay_band_pixels(&in_raster);
            r.replay_band_pixels(&direct);
            r.band_pixels.left()
        });
        [live_left, left]
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(lefts, [[80, 80], [60, 60]], "pixels left in the live and coverage passes, after one live tile and after two");
}

/// Drawing a tile in the other opacity mode frees the pixels of the tile, not those of a tile inside
/// it that the pass charged before.
#[test]
fn drawing_a_tile_in_the_other_mode_keeps_the_tiles_inside_it_charged() {
    use super::raster::{BandPixels, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let pixels = |n| {
        let mut pixels = BandPixels::default();
        pixels.reserve(n);
        pixels
    };
    let [inner, outer] = [1, 2].map(|art| TileId { art, coverage: false });
    let mut live = Renderer::new();
    let inner_live = live.charge_tile_draw(pixels(20), inner, false, None, &Default::default());
    let mut drawn = inner_live.clone();
    drawn.reserve(10);
    let outer_live = live.charge_tile_draw(drawn, outer, false, None, &Default::default());

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let (lefts, _) = r.bitmap_coverage_pass(&start, |r| {
        r.charge_tile_draw(pixels(20), TileId { coverage: true, ..inner }, false, Some(&inner_live), &Default::default());
        r.replay_band_pixels(&outer_live);
        let id = TileId { coverage: true, ..outer };
        [r.band_pixels.left(), r.band_pixels.tile_start(id, &outer_live).left()]
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(lefts, [70, 80], "pixels left after both tiles, and before the outer tile is drawn again");
}

/// The coverage image of a pattern tile stands for the tile's live image when a transparent Bitmap
/// inside the coverage tile draws a live image of its own first.
#[test]
fn a_coverage_tile_matches_its_image_around_a_nested_live_draw() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut pixels = BandPixels::default();
    pixels.reserve(20);
    let [live_image, nested_live_image, coverage_image] =
        [false, false, true].map(|coverage| Renderer::new().share_recorded_draw(pixels.clone(), TileId { art: 9, coverage }, None).0);
    let live_tile = Renderer::new().charge_tile_draw(live_image, TileId { art: 1, coverage: false }, false, None, &Default::default());

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let mut tile_renderer = Renderer::new();
    let ((), drawn) = tile_renderer.bitmap_coverage_pass(&start, |r| {
        let start = r.band_pixels.clone();
        let ((), live) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| r.replay_band_pixels(&nested_live_image));
        let ((), coverage) = r.bitmap_coverage_pass(&start, |r| r.replay_band_pixels(&coverage_image));
        r.charge_bitmap_passes(&start, BitmapPasses::Coverage, [live, coverage]);
    });
    let repeats = tile_renderer.band_pixels.repeated_draws(&drawn);
    let (lefts, _) = r.bitmap_coverage_pass(&start, |r| {
        r.replay_band_pixels(&live_tile);
        let live_left = r.band_pixels.left();
        r.charge_tile_draw(drawn, TileId { art: 1, coverage: true }, false, Some(&live_tile), &repeats);
        [live_left, r.band_pixels.left()]
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(lefts, [80, 80], "the coverage tile shows the image that the live tile charged");
}

/// A pattern tile that holds a Bitmap on its own grid draws that Bitmap's image live in its coverage
/// tile too. Both tiles count the image once.
#[test]
fn a_live_image_inside_a_coverage_tile_stands_for_the_live_tiles_image() {
    use super::raster::{BandPixels, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut pixels = BandPixels::default();
    pixels.reserve(20);
    let [first, second, third] = [(); 3].map(|()| Renderer::new().share_recorded_draw(pixels.clone(), TileId { art: 9, coverage: false }, None).0);
    let live_tile = Renderer::new().charge_tile_draw(first, TileId { art: 1, coverage: false }, false, None, &Default::default());

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let (lefts, _) = r.bitmap_coverage_pass(&start, |r| {
        r.replay_band_pixels(&live_tile);
        [second, third].map(|image| {
            r.charge_tile_draw(image, TileId { art: 1, coverage: true }, false, Some(&live_tile), &Default::default());
            r.band_pixels.left()
        })
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(lefts, [80, 60], "the first coverage tile repeats the live image, and a second one draws it again");
}

/// A kept live tile holds the tiles inside it as draws of their own, also when it was drawn in a
/// coverage pass where one of them repeated a coverage tile.
#[test]
fn a_kept_live_tile_does_not_keep_what_its_tiles_repeated() {
    use super::raster::{BandPixels, BitmapPasses, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let draw = |r: &mut Renderer, coverage, other: Option<&BandPixels>| {
        r.charge_tile_draw(tile.clone(), TileId { art: 1, coverage }, false, other, &Default::default())
    };
    let live = draw(&mut Renderer::new(), false, None);
    let coverage = draw(&mut Renderer::new(), true, Some(&live));

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let ((raster, outer), _) = r.bitmap_coverage_pass(&start, |r| {
        r.replay_band_pixels(&coverage);
        let (_, inner) = r.record_band_pixels(|r| draw(r, false, Some(&coverage)));
        (inner.clone(), r.charge_tile_draw(inner, TileId { art: 2, coverage: false }, false, None, &Default::default()))
    });
    let (left, _) = r.bitmap_coverage_pass(&start, |r| {
        r.replay_band_pixels(&outer);
        r.replay_band_pixels(&live);
        r.band_pixels.left()
    });
    // A later live pass reuses an effect raster that recorded the same tile, and the older live tile.
    let ((), live_pass) = r.bitmap_band_pass(&start, BitmapPasses::Coverage, |r| {
        r.replay_band_pixels(&raster);
        r.replay_band_pixels(&live);
    });
    let (raster_left, _) = r.bitmap_coverage_pass(&start, |r| {
        r.band_pixels.set_live_draws(&live_pass);
        r.replay_band_pixels(&raster);
        r.replay_band_pixels(&live);
        r.band_pixels.left()
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(left, 60, "the tile inside the kept tile and the older live tile are two draws");
    assert_eq!(raster_left, 60, "the raster's tile is a draw of its own when the live pass charged it");
}

/// A coverage tile stands for the live pass's draw of the tile when the live tile is no longer kept.
#[test]
fn a_coverage_tile_stands_for_a_live_draw_that_is_no_longer_kept() {
    use super::raster::{BandPixels, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(100);
    let mut tile = BandPixels::default();
    tile.reserve(20);
    let live = Renderer::new().charge_tile_draw(tile.clone(), TileId { art: 1, coverage: false }, false, None, &Default::default());

    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let (left, _) = r.bitmap_coverage_pass(&start, |r| {
        r.band_pixels.set_live_draws(&live);
        let live_pass = r.band_pixels.live_pass();
        r.charge_tile_draw(tile, TileId { art: 1, coverage: true }, false, Some(&live_pass), &Default::default());
        // An effect raster that holds the live tile.
        r.replay_band_pixels(&live);
        r.band_pixels.left()
    });
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(left, 80, "the raster's live tile is the one that the coverage tile stands for");
}

/// A kept draw that depends on the pixels left is reused only when the pass holds all its tiles or
/// drew each of them in the other opacity mode only, not counting the kept draw's own tiles twice.
#[test]
fn a_coverage_pass_holds_one_tile_in_the_other_mode() {
    use super::raster::{BandPixels, TileId};

    let mut tile = BandPixels::default();
    tile.reserve(20);
    let mut r = Renderer::new();
    let start = r.band_pixels.clone();
    let (held, _) = r.bitmap_coverage_pass(&start, |r| {
        let live = r.charge_tile_draw(tile.clone(), TileId { art: 1, coverage: false }, false, None, &Default::default());
        [1, 2].map(|draws| {
            let ((), kept) = Renderer::new().record_band_pixels(|other| {
                for _ in 0..draws {
                    other.charge_tile_draw(tile.clone(), TileId { art: 1, coverage: true }, false, Some(&live), &Default::default());
                }
            });
            r.band_pixels.holds(&kept)
        })
    });

    assert_eq!(held, [true, false], "a second draw in the same mode is not free");
}

/// Restoring the saved work takes back the band pixels charged since, own and shared, from the pass
/// and from the record of the draw around it.
#[test]
fn restored_draw_work_takes_back_the_band_pixels_charged_since() {
    use super::raster::{BandPixels, FRAME_BANDED_PIXEL_BUDGET, TileId};

    let budget = FRAME_BANDED_PIXEL_BUDGET.replace(90);
    let draw_tile = |r: &mut Renderer, art, pixels| {
        let mut tile = BandPixels::default();
        tile.reserve(pixels);
        r.charge_tile_draw(tile, TileId { art, coverage: false }, false, None, &Default::default());
    };
    let mut r = Renderer::new();
    let ((), record) = r.record_band_pixels(|r| {
        r.band_pixels.reserve(10);
        let before = r.draw_work();
        draw_tile(r, 1, 20);
        r.band_pixels.reserve(30);
        r.set_draw_work(&before);
        draw_tile(r, 2, 5);
    });
    let left = r.band_pixels.left();
    let mut reused = Renderer::new();
    reused.replay_band_pixels(&record);
    let reused_left = reused.band_pixels.left();
    FRAME_BANDED_PIXEL_BUDGET.set(budget);

    assert_eq!(left, 75, "the pass is charged for the draws before and after the restored one");
    assert_eq!(reused_left, 75, "the record holds the same charges");
}

/// Transform copies of a banded Rasterize image share one frame allowance of band pixels: a copy
/// past it is drawn at the frame's resolution and reported.
#[test]
fn transform_placements_share_the_frame_banded_pixel_allowance() {
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME, band_work_fallbacks};

    let mut d = Document::new(250.0, 100.0);
    let mut path = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    path.appearance.effects.extend([
        Effect {
            id: "rasterize".into(),
            params: json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144}),
            visible: true,
        },
        Effect { id: "distort.transform".into(), params: json!({"moveH": 125, "copies": 1}), visible: true },
    ]);
    d.insert(Some(d.layers[0].id), 0, path).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(60_000);
    let (before, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
    let (band_fallbacks, work_fallbacks) = (crate::rasterize_band_fallbacks(), band_work_fallbacks());
    let got = Renderer::new().render(&d, 250, 100, Affine::IDENTITY, &opts);
    FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
    RASTERIZE_BUDGET.set(budget);

    let fallback_draws = RASTERIZED_FROM_FRAME.get() - from_frame;
    assert!(RASTERIZED.get() - before - fallback_draws > 1, "the first placement draws several bands");
    assert_eq!(fallback_draws, 1, "the second placement draws at frame resolution");
    assert_eq!(crate::rasterize_band_fallbacks() - band_fallbacks, 1, "the second placement reports a band fallback");
    assert_eq!(band_work_fallbacks() - work_fallbacks, 1, "the fallback marks the raster as frame-dependent");
    assert_eq!(got.pixel(50, 50), [0, 0, 0, 255], "the original placement draws");
    assert_eq!(got.pixel(175, 50), [0, 0, 0, 255], "the translated placement draws");
}

/// Transform placements of a shared Rasterize grid all account for the bands in its pattern tile.
#[test]
fn shared_rasterize_grid_respects_a_smaller_frame_banded_pixel_allowance() {
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    let mut d = Document::new(250.0, 100.0);
    let mut art =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.opacity = 0.4;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
    let params = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    let mut pattern = PatternDef::new("Tile", vec![Arc::new(group)]);
    pattern.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(pattern);

    let mut path =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0));
    path.appearance.effects.extend([
        Effect {
            id: "rasterize".into(),
            params: json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72}),
            visible: true,
        },
        Effect { id: "distort.transform".into(), params: json!({"moveH": 125, "copies": 1}), visible: true },
    ]);
    d.insert(Some(d.layers[0].id), 0, path).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(40_000.0);
    let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(150_000);
    let draw = |r: &mut Renderer| {
        let before = crate::rasterize_band_fallbacks();
        let image = r.render(&d, 250, 100, Affine::IDENTITY, &opts);
        (image, crate::rasterize_band_fallbacks() - before)
    };
    let mut r = Renderer::new();
    let (large, large_fallbacks) = draw(&mut r);
    FRAME_BANDED_PIXEL_BUDGET.set(50_000);
    let (warm, warm_fallbacks) = draw(&mut r);
    let (fresh, fresh_fallbacks) = draw(&mut Renderer::new());
    FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(large_fallbacks, 0, "the shared tile fits in the larger allowance");
    assert!(fresh_fallbacks > 0, "the smaller allowance requires a fallback");
    assert_ne!(large.pixels, fresh.pixels, "the fallback changes the shared image");
    assert_eq!(warm_fallbacks, fresh_fallbacks);
    assert_eq!(warm.pixels, fresh.pixels);
}

/// A renderer that exported a larger region makes the same band decisions for a smaller one as a
/// fresh renderer.
#[test]
fn smaller_export_plans_rasterize_bands_for_its_own_crop() {
    compare_rasterize_band_allowance_across_export_crops(false);
}

/// Rasterize draws a child's whole Gaussian Blur raster once and reuses it across bands.
#[test]
fn rasterize_bands_reuse_a_childs_whole_blur_raster() {
    use super::pixels::GAUSSIAN_BLUR_DRAWS;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};

    let mut d = Document::new(100.0, 100.0);
    let mut child = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(20.0, 5.0, 80.0, 95.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    child.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 288});
    group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    d.insert(Some(d.layers[0].id), 0, group).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let (images, from_frame, blurs) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get(), GAUSSIAN_BLUR_DRAWS.get());
    let mut r = Renderer::new();
    r.threads = 0;
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    RASTERIZE_BUDGET.set(budget);

    assert!(RASTERIZED.get() - images > 2, "the image draws in several bands");
    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 0, "the banded image draws on its own grid");
    assert_eq!(GAUSSIAN_BLUR_DRAWS.get() - blurs, 1, "the bands share the child's blur raster");
}

/// Bands discarded for an incomplete opacity mask keep their planned charge, warm or fresh.
#[test]
fn rasterize_bands_rejected_by_an_incomplete_mask_reserve_the_full_plan() {
    compare_rasterize_band_allowance_across_export_crops(true);
}

fn compare_rasterize_band_allowance_across_export_crops(incomplete_mask: bool) {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind, OpacityMask};

    let mut d = Document::new(150.0, 100.0);
    let layer = Some(d.layers[0].id);
    let mut first = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    if incomplete_mask {
        d.images.insert("cut-mask".into(), ImageBlob::new("image/png", b"truncated mask PNG".to_vec()));
        let image = ImageObject {
            key: "cut-mask".into(),
            width: 1,
            height: 1,
            xf: Affine::translate((5.0, 5.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))));
        first.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(d.alloc_id(), vec![image]), false)));
        first = Node::group(d.alloc_id(), vec![Arc::new(first)]);
    }
    let first_id = first.id;
    let mut later = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(105.0, 5.0, 145.0, 45.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    for (node, resolution) in [(&mut first, 144), (&mut later, 288)] {
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": resolution});
        node.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    }
    d.insert(layer, 0, first).unwrap();
    d.insert(layer, 1, later).unwrap();

    // The large crop plans about 31,000 source pixels for the first image and the small crop
    // about 19,000. The later image plans 25,600 in both crops.
    let pixel_budget = PIXEL_CONTENT_BUDGET.replace(9_000.0);
    let raster_budget = RASTERIZE_BUDGET.replace(6_000.0);
    let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(if incomplete_mask { 34_000 } else { 50_000 });
    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let large = Rect::new(0.0, 0.0, 150.0, 75.0);
    let small = Rect::new(0.0, 0.0, 150.0, 45.0);
    let draw = |r: &mut Renderer, region| {
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let fallbacks = crate::rasterize_band_fallbacks();
        let image = r.render_region_with(&d, region, 1.0, &opts);
        (image, RASTERIZED_FROM_FRAME.get() - from_frame, crate::rasterize_band_fallbacks() - fallbacks)
    };
    let mut r = Renderer::new();
    let (_, large_retries, large_fallbacks) = draw(&mut r, large);
    let cropped = r.pixel_fx.values().any(|e| e.node.id() == first_id && e.view.is_some());
    let (warm, warm_retries, warm_fallbacks) = draw(&mut r, small);
    let (fresh, fresh_retries, fresh_fallbacks) = draw(&mut Renderer::new(), small);
    let (repeat, repeat_retries, repeat_fallbacks) = draw(&mut r, small);
    FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
    RASTERIZE_BUDGET.set(raster_budget);
    PIXEL_CONTENT_BUDGET.set(pixel_budget);

    assert!(cropped, "the first image fills a cropped cache entry");
    let expected_large = if incomplete_mask { 2 } else { 1 };
    let expected_small = if incomplete_mask { 2 } else { 0 };
    assert_eq!((warm_retries, warm_fallbacks), (fresh_retries, fresh_fallbacks));
    assert_eq!((large_retries, large_fallbacks), (expected_large, expected_large));
    assert_eq!((fresh_retries, fresh_fallbacks), (expected_small, expected_small));
    assert_eq!(warm.pixels, fresh.pixels);
    assert_eq!(repeat.pixels, fresh.pixels);
    assert_eq!(repeat_fallbacks, fresh_fallbacks);
    assert_eq!(repeat_retries, u64::from(incomplete_mask), "the repeated crop reuses the first image and draws any later retry");
}

/// The CMY and K passes of a CMYK frame make the same band decisions when the K pass reuses
/// cached rasters.
#[test]
fn cmyk_ink_passes_replay_cached_rasterize_band_pixel_charges() {
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};

    let mut d = cmyk_rasterized_symbol_group();
    let layer = Some(d.layers[0].id);
    let first = d.children_mut(layer).unwrap().remove(0);
    // Both export planes use the same ink rasters for the Bitmap's banded child.
    let mut bitmap = Node::group(d.alloc_id(), vec![first]);
    let params = json!({"background": "transparent", "colorModel": "bitmap", "useDocumentResolution": false, "resolution": 72});
    bitmap.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    d.insert(layer, 0, bitmap).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(60_000);
    let from_frame = RASTERIZED_FROM_FRAME.get();
    let band_fallbacks = crate::rasterize_band_fallbacks();
    Renderer::new().render_region_inks(&d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &opts);
    FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 2, "the second image draws at frame resolution in both ink passes");
    assert_eq!(crate::rasterize_band_fallbacks() - band_fallbacks, 2, "each ink pass reports the second image's band fallback");
}

/// Both ink passes of a transparent Bitmap charge the frame for the bands they draw, so a later
/// image has only what both leave.
#[test]
fn transparent_bitmap_ink_passes_both_charge_their_band_pixels() {
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};

    let mut d = cmyk_rasterized_symbol_group();
    let layer = Some(d.layers[0].id);
    let first = d.children_mut(layer).unwrap().remove(0);
    let mut bitmap = Node::group(d.alloc_id(), vec![first]);
    let params = json!({"background": "transparent", "colorModel": "bitmap", "useDocumentResolution": false, "resolution": 72});
    bitmap.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    d.insert(layer, 0, bitmap).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let mut r = Renderer::new();
    // Each plane of the Bitmap and the later image draw about 40,000 source pixels.
    for (frame_budget, expected) in [(100_000, 2), (100_000, 2), (130_000, 0)] {
        let budget = RASTERIZE_BUDGET.replace(20_000.0);
        let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(frame_budget);
        let from_frame = RASTERIZED_FROM_FRAME.get();
        r.render_region_inks(&d, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &opts);
        FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
        RASTERIZE_BUDGET.set(budget);
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, expected, "later images drawn at frame resolution in both ink passes");
    }
}

/// A transparent Bitmap that always falls back, over a Rasterize image of about 40,000 pixels, and a
/// later image of the same size beside it. The Bitmap's own image needs about 160,000 pixels.
fn doc_with_bitmap_and_later_image() -> Document {
    let mut d = Document::new(250.0, 100.0);
    let layer = Some(d.layers[0].id);
    let mut rasterized_path = |rect| {
        let mut path = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144});
        path.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
        path
    };
    let child = rasterized_path(Rect::new(0.0, 0.0, 100.0, 100.0));
    let later = rasterized_path(Rect::new(125.0, 0.0, 225.0, 100.0));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    let params = json!({"background": "transparent", "colorModel": "bitmap", "useDocumentResolution": false, "resolution": 288});
    group.appearance.effects.extend([
        Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true },
        Effect { id: "rasterize".into(), params, visible: true },
    ]);
    d.insert(layer, 0, group).unwrap();
    d.insert(layer, 1, later).unwrap();
    d
}

/// The live and coverage draws of a Bitmap that falls back to the frame's resolution both charge the
/// frame for the bands they draw.
#[test]
fn bitmap_live_and_coverage_draws_both_charge_their_band_pixels() {
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET};

    let d = doc_with_bitmap_and_later_image();
    let opts = RenderOptions { rasterize_bands: true, coverage_opacity: true, background: None, artboards: false, ..Default::default() };
    // The Bitmap's own image needs about 160,000 source pixels, more than either allowance, so it always falls back.
    // Each draw of the child and the later image take about 40,000.
    for (frame_budget, expected) in [(100_000, 2), (130_000, 1)] {
        let budget = RASTERIZE_BUDGET.replace(20_000.0);
        let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(frame_budget);
        let band_fallbacks = crate::rasterize_band_fallbacks();
        Renderer::new().render(&d, 250, 100, Affine::IDENTITY, &opts);
        FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
        RASTERIZE_BUDGET.set(budget);
        assert_eq!(crate::rasterize_band_fallbacks() - band_fallbacks, expected, "later images drawn at frame resolution");
    }
}

/// A region's art and coverage make the same choice for an image after a transparent Bitmap that falls
/// back: both draw it in bands, or both at the frame's resolution.
#[test]
fn region_art_and_coverage_draw_the_same_images_in_bands_after_a_bitmap() {
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET};

    let d = doc_with_bitmap_and_later_image();
    let region = Rect::new(0.0, 0.0, 250.0, 100.0);
    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    // The Bitmap falls back in both draws, and the smaller allowance leaves too little for the later image.
    for (frame_budget, expected) in [(100_000, 4), (130_000, 2)] {
        let budget = RASTERIZE_BUDGET.replace(20_000.0);
        let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(frame_budget);
        let before = crate::rasterize_band_fallbacks();
        let drawn = Renderer::new().render_region_and_coverage(&d, &d, region, 1.0, &opts, true);
        let fallbacks = crate::rasterize_band_fallbacks() - before;
        let live = Renderer::new().render_region_with(&d, region, 1.0, &opts);
        FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
        RASTERIZE_BUDGET.set(budget);
        assert!(drawn.coverage_bands, "the Bitmap falls back in the coverage");
        assert_eq!(fallbacks, expected, "the same images fall back in the art and in its coverage");
        if expected == 2 {
            assert!(drawn.art.pixels == live.pixels, "the art has the pixels of an ordinary draw of the same bands");
        }
    }
}

/// A drop shadow reused from its cache charges the band pixels of its silhouette again.
#[test]
fn drop_shadow_cache_hits_replay_rasterize_band_pixel_charges() {
    use super::raster::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};

    let mut d = Document::new(250.0, 120.0);
    let layer = Some(d.layers[0].id);
    let mut rasterized_path = |rect| {
        let mut path = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144});
        path.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
        path
    };
    let child = rasterized_path(Rect::new(5.0, 5.0, 105.0, 105.0));
    let later = rasterized_path(Rect::new(135.25, 5.25, 235.25, 105.25));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    let params = json!({"x": 5, "y": 5, "blur": 2, "opacity": 75});
    group.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
    d.insert(layer, 0, group).unwrap();
    d.insert(layer, 1, later).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    // The silhouette and the visible child each draw about 40,000 source pixels, leaving too little for the later path.
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(100_000);
    let mut r = Renderer::new();
    let mut draw = || {
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let band_fallbacks = crate::rasterize_band_fallbacks();
        let silhouettes = super::renderer::silhouettes();
        let image = r.render(&d, 250, 120, Affine::IDENTITY, &opts);
        (
            image,
            RASTERIZED_FROM_FRAME.get() - from_frame,
            crate::rasterize_band_fallbacks() - band_fallbacks,
            super::renderer::silhouettes() - silhouettes,
        )
    };
    let (cold, cold_from_frame, cold_fallbacks, cold_silhouettes) = draw();
    let (warm, warm_from_frame, warm_fallbacks, warm_silhouettes) = draw();
    FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(cold_silhouettes, 1, "the first render draws the shadow silhouette");
    assert_eq!(warm_silhouettes, 0, "the second render reuses the cached shadow");
    assert_eq!(cold_from_frame, 1, "the later path draws at frame resolution");
    assert_eq!(cold_fallbacks, 1, "the later path reports a band fallback");
    assert_eq!(warm_from_frame, cold_from_frame, "the cached shadow leaves the same allowance for the later path");
    assert_eq!(warm_fallbacks, cold_fallbacks, "both renders report the same band fallbacks");
    assert_eq!(warm.pixels, cold.pixels);
}

fn cmyk_rasterized_symbol_group() -> Document {
    let mut d = rasterized_symbol_group();
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let layer = Some(d.layers[0].id);
    let effect = d.children(layer).unwrap()[0].appearance.effects[0].clone();
    let mut path = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.5, 0.0, 0.0, 0.5)), Paint::None, 0.0),
    );
    path.appearance.effects.push(effect);
    d.insert(layer, 0, path).unwrap();
    d
}

#[test]
fn cmyk_ink_passes_make_the_same_rasterize_band_decisions() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use crate::renderer::{BAND_EXTRA_SYMBOL_START, SYMBOL_START};
    use vectorcraft_doc::MAX_SYMBOL_NODES;

    let draw = |bitmap| {
        let mut d = cmyk_rasterized_symbol_group();
        let layer = Some(d.layers[0].id);
        if bitmap {
            let children = std::mem::take(d.children_mut(layer).unwrap());
            let mut group = Node::group(d.alloc_id(), children);
            let params = json!({"background": "transparent", "colorModel": "bitmap", "useDocumentResolution": false, "resolution": 72});
            group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
            d.insert(layer, 0, group).unwrap();
        }

        let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
        let before = RASTERIZED_FROM_FRAME.get();
        let mut r = Renderer::new();
        r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        (RASTERIZED_FROM_FRAME.get() - before, r.band_extra_symbol_nodes)
    };

    let budget = RASTERIZE_BUDGET.replace(15_000.0);
    let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let extra_start = BAND_EXTRA_SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let [(page_fallbacks, page_extra), (bitmap_fallbacks, bitmap_extra)] = [false, true].map(draw);
    BAND_EXTRA_SYMBOL_START.set(extra_start);
    SYMBOL_START.set(start);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(page_extra, MAX_SYMBOL_NODES + 2, "all three discarded symbol draws count as extra work");
    assert_eq!(bitmap_extra, page_extra, "Bitmap ink passes start with the same extra allowance as page ink passes");
    assert_eq!(page_fallbacks, 2, "only the symbol group falls back in each page ink pass");
    assert_eq!(bitmap_fallbacks, 4, "only the symbol group falls back in each of the two Bitmap ink passes per page ink pass");
}

#[test]
fn cmyk_ink_passes_get_the_same_stack_allowance_for_rasterize_bands() {
    use super::pixels::BAND_STACK_WORK;
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};

    let mut d = rasterized_symbol_group();
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let region = Rect::new(0.0, 0.0, 100.0, 100.0);
    let opts = RenderOptions { rasterize_bands: true, ..Default::default() };
    let mut r = Renderer::new();
    let work = 6;
    r.set_stack_budget(10);
    // Each plane's two bands fit, but the two planes' charges together exceed the limit.
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let band_work = BAND_STACK_WORK.replace(work);
    let (before, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
    r.render_region_inks(&d, region, 1.0, &opts);
    BAND_STACK_WORK.set(band_work);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(
        (RASTERIZED.get() - before, RASTERIZED_FROM_FRAME.get() - from_frame),
        (4, 0),
        "CMY and K start with the same stack allowance so both complete on the Rasterize image grid"
    );
    assert_eq!(r.stack_work, 2 * work, "the frame counts the stack work of both ink planes");
}

#[test]
fn transparent_bitmap_ink_passes_get_the_same_symbol_allowance_in_a_rasterize_band() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use crate::renderer::SYMBOL_START;
    use vectorcraft_doc::MAX_SYMBOL_NODES;

    let mut d = rasterized_symbol_group();
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let outer = Some(d.layers[0].children().unwrap()[0].id);
    let children = std::mem::take(d.children_mut(outer).unwrap());
    let mut bitmap = Node::group(d.alloc_id(), children);
    let params = json!({"background": "transparent", "colorModel": "bitmap", "useDocumentResolution": false, "resolution": 72});
    bitmap.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    d.insert(outer, 0, bitmap).unwrap();

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let from_frame = RASTERIZED_FROM_FRAME.get();
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let mut r = Renderer::new();
    let got = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    SYMBOL_START.set(start);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 0, "both Bitmap planes fit in every band");
    assert!(r.band_extra_symbol_nodes > 0, "the repeated ink pass charges extra symbol work");
    for y in [10, 90] {
        let [red, green, blue, alpha] = got.pixel(50, y);
        assert!(alpha == 255 && red < 128 && green < 128 && blue < 128, "the symbol draws dark in the Bitmap at row {y}");
    }
}

#[test]
fn colored_separation_reference_gets_the_same_rasterize_band_allowance_as_display() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use crate::renderer::BAND_EXTRA_SYMBOL_START;
    use vectorcraft_doc::{MAX_SYMBOL_NODES, NodeKind};

    let mut d = rasterized_symbol_group();
    let group = Some(d.layers[0].children().unwrap()[0].id);
    let mut guide = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    d.insert(group, 1, guide).unwrap();

    let proof = crate::proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let opts = RenderOptions {
        rasterize_bands: true,
        background: None,
        artboards: false,
        color_single_plate: true,
        guide: ([255, 0, 0], false),
        proof: Some(proof),
        ..Default::default()
    };
    let from_frame = RASTERIZED_FROM_FRAME.get();
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let extra_start = BAND_EXTRA_SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    BAND_EXTRA_SYMBOL_START.set(extra_start);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(r.band_extra_symbol_nodes, MAX_SYMBOL_NODES, "the display draw spends the last extra symbol node");
    assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, 0, "the reference redraw can also complete on the image grid");
}

#[test]
fn cmyk_black_coverage_starts_with_the_same_rasterize_band_allowance_as_the_ink_passes() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED, RASTERIZED_FROM_FRAME};
    use crate::renderer::{BAND_EXTRA_SYMBOL_START, SYMBOL_START};
    use vectorcraft_doc::MAX_SYMBOL_NODES;

    let mut d = cmyk_rasterized_symbol_group();
    // A frame draws the coverage pass only when a pixel shows black ink alone.
    let black = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0),
    );
    d.insert(Some(d.layers[0].id), usize::MAX, black).unwrap();
    let opts = RenderOptions { rasterize_bands: true, rich_black: true, background: None, artboards: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(20_000.0);
    let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let extra_start = BAND_EXTRA_SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let (before, from_frame) = (RASTERIZED.get(), RASTERIZED_FROM_FRAME.get());
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    let fallbacks = RASTERIZED_FROM_FRAME.get() - from_frame;
    BAND_EXTRA_SYMBOL_START.set(extra_start);
    SYMBOL_START.set(start);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(fallbacks, 0, "both images complete in bands in the coverage pass as in the ink passes");
    assert_eq!(RASTERIZED.get() - before, 12, "each pass draws both images in two bands");
    assert_eq!(r.band_extra_symbol_nodes, MAX_SYMBOL_NODES, "the repeated symbol draw spends the last node of the coverage pass's extra allowance");
}

/// A top symbol uses the last node in the frame's allowance. When the spanning symbol is denied
/// during banding, the frame-resolution retry admits the same top symbol.
#[test]
fn a_rasterize_image_with_denied_bands_admits_the_same_symbols_as_the_whole_image() {
    use super::raster::{RASTERIZED, RASTERIZED_FROM_FRAME};
    use crate::renderer::SYMBOL_START;
    use vectorcraft_doc::{MAX_SYMBOL_NODES, NodeKind, Symbol};

    for (resolution, banded) in [(720, false), (2400, true)] {
        let mut d = Document::new(100.0, 100.0);
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
        let top = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::scale(0.2) });
        let spanning = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(top), Arc::new(spanning)]);
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": resolution});
        group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
        let before = RASTERIZED.get();
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let band_fallbacks = crate::rasterize_band_fallbacks();
        let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
        let got = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        SYMBOL_START.set(start);

        let retries = u64::from(banded);
        assert_eq!(RASTERIZED.get() - before, 1 + retries, "one image draw and any retry at {resolution} ppi");
        assert_eq!(RASTERIZED_FROM_FRAME.get() - from_frame, retries, "frame-resolution draws at {resolution} ppi");
        assert_eq!(crate::rasterize_band_fallbacks() - band_fallbacks, retries, "band fallbacks at {resolution} ppi");
        assert_eq!(got.pixel(10, 10), [0, 0, 0, 255], "the top symbol draws at {resolution} ppi");
        for y in [10, 90] {
            assert_eq!(got.pixel(50, y), [0; 4], "the spanning symbol is absent at row {y} at {resolution} ppi");
        }
    }
}

/// While interacting, an object that only moved draws its drop shadow and filtered content
/// from the rasters of an earlier frame, at the nearest whole pixel, without running the
/// effects again (#1257). The frame after the interaction runs them again: it is what a fresh
/// renderer draws.
#[test]
fn moved_objects_draw_their_effect_rasters_while_interacting() {
    let effects = vec![("stylize.dropShadow", json!({"x": 4, "y": 3, "blur": 2, "opacity": 80})), ("texture.craquelure", json!({"crackSpacing": 6}))];
    let base = doc_with(Rect::new(20.0, 20.0, 50.0, 46.0), Color::rgb(0.9, 0.4, 0.1), effects);
    let id = base.layers[0].children().unwrap()[0].id;
    // The object moved from where it started, as each frame of a drag moves it.
    let moved = |dx: f64, dy: f64| {
        let mut d = base.clone();
        d.node_mut(id).unwrap().transform(Affine::translate((dx, dy)), false);
        d
    };
    let (view, still) = (Affine::scale(2.0), RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    let live = RenderOptions { interacting: true, ..still.clone() };
    let fresh = |d: &Document| Renderer::new().render(d, 200, 200, view, &still).pixels;
    let mut r = Renderer::new();
    assert!(r.render(&base, 200, 200, view, &still).pixels == fresh(&base));
    assert_eq!(r.stats.moved, 0);
    let (mut d, mut last) = (base.clone(), vec![]);
    for (dx, dy) in [(3.0, 0.0), (3.3, 1.2), (5.15, 2.5), (6.3, 2.2)] {
        d = moved(dx, dy);
        last = r.render(&d, 200, 200, view, &live).pixels;
        assert_eq!(r.stats.moved, 2, "the shadow and the filtered content moved by ({dx}, {dy})");
        // At the nearest whole pixel (2 a point): what a fresh renderer draws there.
        let whole = moved((dx * 2.0).round() / 2.0, (dy * 2.0).round() / 2.0);
        assert!(last == fresh(&whole), "moved by ({dx}, {dy})");
    }
    // The frame after the drag, of the same document: the effects run again where the object is.
    let after = r.render(&d, 200, 200, view, &still).pixels;
    assert_eq!(r.stats.moved, 0);
    assert!(after == fresh(&d), "the frame after the drag");
    assert!(after != last, "6.3 is not on a whole pixel");
}

/// While dragging (#2558), filtered content and a drop shadow that the frame does not draw from a
/// raster of an earlier frame render within the drag's budget and keep no raster. At 6400% a
/// rectangle with Drop Shadow and Texturizer covers more than the raster budget, so the still
/// frame keeps rasters cropped to its view, which the moved rectangle can't take along, and a
/// 1600 × 1000 view near its corner needs more than the drag's budget. The
/// frame after the drag, of the same document, is what a fresh renderer draws, as is a frame
/// rendered while interacting without a drag (a dialog's preview).
#[test]
fn a_plain_patch_stops_at_a_raster_effect() {
    let mut doc = doc_with(Rect::new(20.0, 20.0, 80.0, 76.0), Color::BLACK, vec![("texture.texturizer", json!({}))]);
    let plain = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(94.0, 3.0, 96.0, 6.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    doc.insert(Some(doc.layers[0].id), usize::MAX, plain).unwrap();
    let (width, height) = (2000, 1600);
    let view = Affine::scale(20.0);
    let still = RenderOptions::default();
    let mut renderer = Renderer::new();
    renderer.threads = 0;
    renderer.render(&doc, width, height, view, &still);
    let total_drawn = renderer.stats.drawn;
    let mut scratch = Renderer::new();
    scratch.threads = 0;
    let patch_view = Affine::translate((-1850.0, -50.0)) * view;
    assert!(scratch.render_plain_patch(&doc, 100, 100, patch_view, &still).is_some(), "the distant patch does not draw the effect");
    assert!(scratch.render_plain_patch(&doc, width, height, view, &still).is_none(), "a patch that draws the effect needs the full render");
    assert!(scratch.stats.drawn < total_drawn, "the rejected patch does not draw the artwork after the effect");
}

#[test]
fn a_plain_patch_does_not_build_unrelated_3d_art_to_cull_it() {
    let mut doc = doc_with(Rect::new(20.0, 20.0, 80.0, 76.0), Color::BLACK, vec![("threeD.extrude", json!({"depth": 10}))]);
    let plain = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(290.0, 10.0, 300.0, 20.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    doc.insert(Some(doc.layers[0].id), usize::MAX, plain).unwrap();
    let opts = RenderOptions::default();
    let mut whole = Renderer::new();
    whole.threads = 0;
    whole.render(&doc, 350, 150, Affine::IDENTITY, &opts);
    assert!(whole.stats.three_d_built > 0, "the fixture generates 3D art");
    let mut scratch = Renderer::new();
    scratch.threads = 0;
    let patch = Affine::translate((-280.0, 0.0));
    let result = scratch.render_plain_patch(&doc, 40, 30, patch, &opts);
    assert_eq!(scratch.stats.three_d_built, 0, "fall back before rebuilding 3D art");
    assert!(result.is_none());

    let layer = doc.layers[0].id;
    let art = doc.layers[0].children().unwrap()[0].clone();
    doc.remove(art.id).unwrap();
    let mut group = Node::group(doc.alloc_id(), vec![art.clone()]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.innerGlow".into(), params: json!({"blur": 4}), visible: true });
    assert!(super::has_object_fx(&group), "this group uses the alternate bounds path");
    let group = doc.insert(Some(layer), 0, group).unwrap();
    assert!(scratch.render_plain_patch(&doc, 40, 30, patch, &opts).is_none(), "alternate group bounds also need the 3D child");
    doc.remove(group).unwrap();

    let mut template = Node::layer(doc.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(0));
    if let vectorcraft_doc::NodeKind::Layer { template: flag, children, .. } = &mut template.kind {
        *flag = true;
        children.push(art.clone());
    }
    let template = doc.insert(Some(layer), 0, template).unwrap();
    let hidden = RenderOptions { hide_templates: true, ..opts.clone() };
    assert!(scratch.render_plain_patch(&doc, 40, 30, patch, &hidden).is_none(), "layer bounds conservatively include hidden templates");
    assert_eq!(scratch.stats.three_d_built, 0);

    doc.remove(template).unwrap();
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Solid".into(), art });
    let instance = Node::new(doc.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Solid".into(), xf: Affine::IDENTITY });
    doc.insert(Some(layer), 0, instance).unwrap();
    assert!(scratch.render_plain_patch(&doc, 40, 30, patch, &opts).is_none(), "a symbol's definition also needs 3D bounds");
}

#[test]
fn a_drag_renders_raster_effects_within_the_drag_budget() {
    // Listed after the filter, the shadow is a raster of its own beside the filtered content.
    let effects = vec![("texture.texturizer", json!({})), ("stylize.dropShadow", json!({"x": 4, "y": 3, "blur": 7, "opacity": 80}))];
    let base = doc_with(Rect::new(20.0, 20.0, 80.0, 76.0), Color::rgb(0.9, 0.4, 0.1), effects);
    let id = base.layers[0].children().unwrap()[0].id;
    let mut d = base.clone();
    d.node_mut(id).unwrap().transform(Affine::translate((0.3, 0.2)), false);
    // The view is centered 10 pt inside the rectangle's right and bottom edges, and shows the
    // shadow beyond the right edge.
    let view = Affine::translate((800.0, 500.0)) * Affine::scale(64.0) * Affine::translate((-70.0, -66.0));
    let still = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let live = RenderOptions { interacting: true, ..still.clone() };
    let drag = RenderOptions { dragging: true, ..live.clone() };
    // Every renderer here has 3 threads on any machine. A drag renders drop shadows within its
    // budget only with `threads` above 0.
    let threaded = || {
        let mut r = Renderer::new();
        r.threads = 3;
        r
    };
    let fresh = threaded().render(&d, 1600, 1000, view, &still).pixels;
    let mut r = threaded();
    let _ = r.render(&base, 1600, 1000, view, &still);
    assert_eq!(r.stats.previewed, 0);
    let dragged = r.render(&d, 1600, 1000, view, &drag).pixels;
    // The shadow falls from an image of the filtered content, whose filter runs once more for it.
    assert_eq!(r.stats.previewed, 4, "the filtered content, the shadow, and its image of the content with the filter in it");
    assert_eq!(r.stats.moved, 4, "counted as moved: the frame after the drag renders them again");
    assert!(r.pixel_fx.values().all(|e| e.moved) && r.shadows.values().all(|e| e.stamp < r.stamp), "only rasters marked moved kept");
    assert!(dragged != fresh, "at the drag's lower resolution");
    let after = r.render(&d, 1600, 1000, view, &still).pixels;
    assert_eq!((r.stats.previewed, r.stats.moved), (0, 0));
    assert!(after == fresh, "the frame after the drag");
    assert!(r.render(&d, 1600, 1000, view, &live).pixels == fresh, "interacting without a drag");
    assert_eq!(r.stats.previewed, 0);
    // A drop shadow of about 2 million pixels at 4000%, within the shadow cache's limit: scaled
    // by a drag, it can't take its raster along, and renders within the drag's budget.
    let shadowed = doc_with(Rect::new(20.0, 20.0, 50.0, 46.0), Color::rgb(0.9, 0.4, 0.1), vec![("stylize.dropShadow", json!({"blur": 2}))]);
    let mut scaled = shadowed.clone();
    let id = scaled.layers[0].children().unwrap()[0].id;
    scaled.node_mut(id).unwrap().transform(Affine::scale_about(1.05, craft_geom::Point::new(35.0, 33.0)), false);
    let view = Affine::translate((800.0, 500.0)) * Affine::scale(40.0) * Affine::translate((-35.0, -33.0));
    let mut r = threaded();
    let _ = r.render(&shadowed, 1600, 1000, view, &still);
    let kept = r.shadows.len();
    assert_eq!((kept, r.stats.previewed), (1, 0), "a still frame keeps the shadow's raster");
    let _ = r.render(&scaled, 1600, 1000, view, &drag);
    assert_eq!((r.shadows.len(), r.stats.previewed), (kept, 1), "the scaled shadow");
    let after = r.render(&scaled, 1600, 1000, view, &still).pixels;
    assert!(after == threaded().render(&scaled, 1600, 1000, view, &still).pixels, "the frame after the drag");
}

/// At 6400% a Texturized 200 × 150 pt rectangle covers 12800 × 9600 px, past the pixel budget,
/// so its raster is cropped to the view. A drag filters it once, and the drag's later frames
/// move that raster with the object until the object leaves the raster's slack, also when the
/// view shows an edge of the object, and until a pan shows what the raster does not cover.
#[test]
fn a_zoomed_drag_moves_the_cropped_raster_with_its_object() {
    let base = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("texture.texturizer", json!({}))]);
    let id = base.layers[0].children().unwrap()[0].id;
    let still = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let drag = RenderOptions { interacting: true, dragging: true, ..still.clone() };
    // The rectangle moved by (`dx`, `dy`) device pixels.
    let moved = |dx: f64, dy: f64| {
        let mut d = base.clone();
        d.node_mut(id).unwrap().transform(Affine::translate((dx / 64.0, dy / 64.0)), false);
        d
    };
    // A still frame, then eight drag frames: the filters each ran.
    let drag_through = |r: &mut Renderer, view: Affine| {
        let _ = r.render(&base, 1600, 1000, view, &still);
        (1..=8).fold(0, |n, i| {
            let _ = r.render(&moved(20.0 * f64::from(i), 13.0 * f64::from(i)), 1600, 1000, view, &drag);
            n + r.stats.previewed
        })
    };
    // Centered on (290, 175), the view shows the rectangle's right edge.
    let edge = Affine::translate((800.0, 500.0)) * Affine::scale(64.0) * Affine::translate((-290.0, -175.0));
    assert_eq!(drag_through(&mut Renderer::new(), edge), 1, "with the object's edge in view");
    let view = Affine::translate((800.0, 500.0)) * Affine::scale(64.0) * Affine::translate((-200.0, -175.0));
    let mut panned = Renderer::new();
    assert_eq!(drag_through(&mut panned, view), 1, "the first drag frame filters the content, and the next seven move its raster");
    // The raster covers between 250 and 300 px around the view as it was when the drag began, and
    // the rectangle moved 160 px to the right of where it was.
    let held = moved(160.0, 104.0);
    let _ = panned.render(&held, 1600, 1000, view, &drag);
    assert_eq!(panned.stats.previewed, 0, "where the drag's last frame left it");
    for dx in [40.0, 10.5] {
        let _ = panned.render(&held, 1600, 1000, Affine::translate((dx, 0.0)) * view, &drag);
        assert_eq!(panned.stats.previewed, 0, "a pan within the raster's margin draws the kept raster ({dx} px)");
    }
    let _ = panned.render(&held, 1600, 1000, Affine::translate((200.0, 0.0)) * view, &drag);
    assert_eq!(panned.stats.previewed, 1, "a pan that shows what the moved raster does not cover filters the content again");
    let live = RenderOptions { dragging: false, ..drag.clone() };
    let pixels = panned.render(&held, 1600, 1000, view, &live).pixels;
    assert!(pixels == Renderer::new().render(&held, 1600, 1000, view, &live).pixels, "an interaction without a drag");
    let mut r = Renderer::new();
    assert_eq!(drag_through(&mut r, view), 1);
    let last = moved(1000.0, 0.0);
    let _ = r.render(&last, 1600, 1000, view, &drag);
    assert_eq!(r.stats.previewed, 1, "a move past the raster's slack filters the content again");
    let after = r.render(&last, 1600, 1000, view, &still).pixels;
    let mut fresh = Renderer::new();
    assert!(after == fresh.render(&last, 1600, 1000, view, &still).pixels, "the frame after the drag");
    let kept = r.pixel_fx.values().find(|e| e.node.is(last.node(id).unwrap()) && e.valid.is_none()).unwrap();
    let fresh = fresh.pixel_fx.values().next().unwrap();
    assert_eq!(
        (kept.image.width(), kept.image.height()),
        (fresh.image.width(), fresh.image.height()),
        "the first still frame keeps the same crop as a fresh renderer"
    );

    // Only a narrow strip at the rectangle's right edge lies in view, so its crop fits the drag budget.
    let strip = Affine::translate((300.0, 500.0)) * Affine::scale(64.0) * Affine::translate((-300.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&moved(20.0, 13.0), 1600, 1000, strip, &drag);
    assert_eq!(r.stats.previewed, 0, "the narrow crop keeps full resolution");
    assert_eq!(r.pixel_fx.values().filter(|e| e.valid.is_some()).count(), 1, "the drag keeps one cropped raster");
    assert!(r.pixel_fx.values().any(|e| e.valid.is_some() && e.k == 1.0), "the kept raster uses scale 1");
    let image = r.pixel_fx.values().find(|e| e.valid.is_some()).unwrap().image.clone();
    for i in 2..=4 {
        let _ = r.render(&moved(20.0 * f64::from(i), 13.0 * f64::from(i)), 1600, 1000, strip, &drag);
        assert_eq!(r.stats.previewed, 0, "a later frame within the slack keeps full resolution");
        assert_eq!(r.pixel_fx.values().filter(|e| e.valid.is_some()).count(), 1, "the drag keeps one cropped raster");
        let kept = r.pixel_fx.values().find(|e| e.valid.is_some()).unwrap();
        assert!(std::sync::Arc::ptr_eq(&image, &kept.image), "a later frame within the slack draws the kept raster");
    }
    // The crop grows past the drag budget while the visible content stays within the 255 px slack.
    let _ = r.render(&moved(120.0, 13.0), 1600, 1000, strip, &drag);
    assert_eq!(r.stats.previewed, 0, "crossing the drag budget draws the full-resolution raster");
    let kept = r.pixel_fx.values().find(|e| e.valid.is_some()).unwrap();
    assert!(std::sync::Arc::ptr_eq(&image, &kept.image), "crossing the drag budget draws the kept raster");
}

#[test]
fn a_zoomed_drag_keeps_the_sampling_footprint_inside_the_valid_crop() {
    let base = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("texture.texturizer", json!({}))]);
    let id = base.layers[0].children().unwrap()[0].id;
    let drag = RenderOptions { interacting: true, dragging: true, background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::translate((800.0, 500.0)) * Affine::scale(64.0) * Affine::translate((-200.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&base, 1600, 1000, view, &drag);
    let kept = r.pixel_fx.values().find(|e| e.valid.is_some()).unwrap();
    assert!(kept.k < 1.0, "the drag raster uses a lower resolution");
    let valid = kept.valid.unwrap();
    let at = view * kept.anchor;
    let footprint = 1.0 + (1.0 / kept.k).ceil();
    let gap = (1.0 + footprint) / 2.0;
    let dx = -at.x - valid.x0 - gap;
    let left = -(at.x + dx);
    assert!(left - 1.0 > valid.x0, "the visible edge and placement rounding stay inside the valid crop");
    assert!(left - footprint < valid.x0, "the sampling footprint reaches past the valid crop");
    let mut moved = base.clone();
    moved.node_mut(id).unwrap().transform(Affine::translate((dx / 64.0, 0.0)), false);
    let _ = r.render(&moved, 1600, 1000, view, &drag);
    assert_eq!(r.stats.previewed, 1, "the sampling footprint outside the valid crop filters the content again");
}

/// At 6400% a 200 × 150 pt rectangle with Torn Edges, which looks anywhere in the object, covers
/// 12800 × 9600 px, past the pixel budget, so its raster holds the whole object at a lower
/// resolution. The view shows its torn right edge. Pans by whole pixels with the same sampling
/// grid draw that raster again, and a frame through the same view copies its pixels resampled to
/// the view. Pans within rounding of whole pixels draw it resampled at their offset; a new fill,
/// color mode or zoom filters the content again.
#[test]
fn pans_draw_the_lower_resolution_raster_of_the_whole_object_again() {
    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let id = d.layers[0].children().unwrap()[0].id;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |zoom: f64, dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(zoom) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let first = r.render(&d, 1280, 800, view(64.0, 0.0), &opts);
    assert!(first.pixels.as_chunks::<4>().0.iter().any(|pixel| *pixel != first.pixel(0, 0)), "the view shows the torn edge");
    assert_eq!(r.pixel_fx.len(), 1);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
    let image = kept.image.clone();
    let drawn = |r: &Renderer, image: &Arc<vello_cpu::Pixmap>| r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, image));
    for dx in [40.0, 80.0, -40.0] {
        let pixels = r.render(&d, 1280, 800, view(64.0, dx), &opts).pixels;
        assert!(drawn(&r, &image), "a pan of {dx} px draws the kept raster");
        assert!(pixels == Renderer::new().render(&d, 1280, 800, view(64.0, dx), &opts).pixels, "a pan of {dx} px as a new renderer draws it");
    }
    let copy = |r: &Renderer| r.pixel_fx.values().next().and_then(|e| e.shown.as_ref()).map(|(_, copy, _)| copy.clone()).unwrap();
    let before = copy(&r);
    let _ = r.render(&d, 1280, 800, view(64.0, -40.0), &opts);
    assert!(Arc::ptr_eq(&before, &copy(&r)), "a frame through the same view copies the resampled pixels");
    for pan in [(39.9999999, 0.0), (0.0, 39.9999999), (40.0000001, 0.0), (0.0, 40.0000001)] {
        let _ = r.render(&d, 1280, 800, view(64.0, 0.0), &opts);
        let image = r.pixel_fx.values().next().unwrap().image.clone();
        let shifted = Affine::translate(pan) * view(64.0, 0.0);
        let pixels = r.render(&d, 1280, 800, shifted, &opts).pixels;
        assert!(drawn(&r, &image), "a nearly whole-pixel pan draws the kept raster resampled at its offset");
        let (most, _) = channel_differences(&pixels, &Renderer::new().render(&d, 1280, 800, shifted, &opts).pixels, 0);
        assert!(most <= 1, "after a nearly whole-pixel pan a channel differs from a fresh render's by {most}");
    }
    let _ = r.render(&d, 1280, 800, view(64.0, 40.0), &opts);
    let image = r.pixel_fx.values().next().unwrap().image.clone();
    let n = d.node_mut(id).unwrap();
    let effects = std::mem::take(&mut n.appearance.effects);
    n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.1, 0.4, 0.9)), Paint::None, 0.0).into();
    n.appearance.effects = effects;
    let pixels = r.render(&d, 1280, 800, view(64.0, 40.0), &opts).pixels;
    assert!(!drawn(&r, &image), "a new fill filters the content again");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view(64.0, 40.0), &opts).pixels, "with the new fill");
    let image = r.pixel_fx.values().next().unwrap().image.clone();
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let pixels = r.render(&d, 1280, 800, view(64.0, 40.0), &opts).pixels;
    assert!(!drawn(&r, &image), "a new color mode filters the content again");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view(64.0, 40.0), &opts).pixels, "in the new color mode");
    let image = r.pixel_fx.values().next().unwrap().image.clone();
    let pixels = r.render(&d, 1280, 800, view(48.0, 40.0), &opts).pixels;
    assert!(!drawn(&r, &image), "a new zoom filters the content again");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view(48.0, 40.0), &opts).pixels, "at the new zoom");
}

/// At 6400% a 2000 × 1 pt bar with Torn Edges is 128000 px wide, so its whole-object raster is
/// capped at the widest raster side and its scale stays the same across vertical pans. A vertical
/// pan by part of a pixel that leaves the raster's rounded origin and size unchanged draws the
/// raster resampled at the pan's offset, within the difference from a fresh render that
/// [`a_pan_by_part_of_a_pixel_draws_the_lower_resolution_raster_of_the_whole_object_again`]
/// allows.
#[test]
fn a_pan_by_part_of_a_pixel_draws_a_width_capped_whole_object_raster_again() {
    let d = doc_with(Rect::new(100.0, 100.0, 2100.0, 101.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |y: f64| Affine::translate((640.0, y)) * Affine::scale(64.0) * Affine::translate((-1100.0, -100.5));
    for (start, pan) in [(400.1, 40.2), (400.3, 40.7)] {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(start), &opts);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
        assert_eq!(u32::from(kept.image.width()), crate::MAX_RASTER_SIDE, "the raster is as wide as a raster can be");
        let image = kept.image.clone();
        let pixels = r.render(&d, 1280, 800, view(start + pan), &opts).pixels;
        assert!(r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "a pan of {pan} px from {start} draws the kept raster");
        let (most, over) = channel_differences(&pixels, &Renderer::new().render(&d, 1280, 800, view(start + pan), &opts).pixels, 8);
        assert!(most <= 64, "after a pan of {pan} px from {start} a channel differs from a fresh render's by {most}");
        assert!(over * 100 <= pixels.len(), "after a pan of {pan} px from {start}: {over} channel values differ by more than 8");
    }
}

/// A narrow bar's raster exceeds the side limit because its origin falls between pixels. A
/// half-pixel pan brings the rounded region within the limit, so it filters at full resolution.
#[test]
fn a_fractional_pan_filters_again_when_the_whole_object_fits_at_full_resolution() {
    let width = f64::from(crate::MAX_RASTER_SIDE) - 4.5;
    let d = doc_with(Rect::new(100.0, 100.0, 100.0 + width, 101.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { image_mips: true, ..Default::default() };
    let view = Affine::translate((-97.25, -60.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 80, view, &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.view.is_none() && kept.pan.is_some(), "the bar keeps a lower-resolution whole-object raster");
    let image = kept.image.clone();
    let panned = Affine::translate((-0.5, 0.0)) * view;
    let mut fresh = Renderer::new();
    let expected = fresh.render(&d, 1280, 80, panned, &opts).pixels;
    assert!(fresh.pixel_fx.values().next().unwrap().k >= 1.0, "the panned region fits at full resolution");
    let pixels = r.render(&d, 1280, 80, panned, &opts).pixels;
    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "the pan filters the bar again");
    assert!(pixels == expected, "the full-resolution pixels match a fresh renderer's");
}

/// The largest pixel found for art over the budget counts the two pixels the raster takes in past
/// each side of the art and the rounding of its origin.
#[test]
fn the_largest_effect_pixel_is_as_wide_as_the_rasters_with_its_padding() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    let square = Rect::new(10.9, 10.9, 100.9, 100.9);
    let d = doc_with(square, Color::rgb(0.9, 0.4, 0.1), vec![("artistic.cutout", json!({}))]);
    let budget = PIXEL_CONTENT_BUDGET.replace(5_000.0);
    let mut r = Renderer::new();
    let _ = r.render(&d, 110, 110, Affine::IDENTITY, &RenderOptions::default());
    let largest = super::effect_pixel(square, 1.0);
    PIXEL_CONTENT_BUDGET.set(budget);
    let drawn = 1.0 / r.pixel_fx.values().next().unwrap().k;
    assert!(drawn > 1.3, "the raster is over the budget: {drawn}");
    assert!(largest >= drawn && largest < drawn + 0.01, "{largest} for pixels {drawn} pt wide");
    // One that the padding alone takes past the widest raster.
    let side = f64::from(crate::MAX_RASTER_SIDE);
    assert!(super::effect_pixel(Rect::new(0.0, 0.0, side - 2.0, 1.0), 1.0) > 1.0);
    assert_eq!(super::effect_pixel(Rect::new(0.0, 0.0, side - 5.0, 1.0), 1.0), 1.0);
}

/// Raw CMYK ink output filters whole-object rasters after fractional region pans even with image
/// mips enabled and screen quality options, and matches a fresh renderer's ink amounts.
#[test]
fn panned_region_inks_filter_whole_object_rasters_again() {
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { image_mips: true, precise: false, skip_templates: false, ..Default::default() };
    let region = Rect::new(285.0, 168.75, 305.0, 181.25);
    let mut r = Renderer::new();
    let _ = r.render_region_inks(&d, region, 64.0, &opts);
    assert!(!r.pixel_fx.is_empty(), "the ink planes keep their effect rasters");
    let images: Vec<_> = r
        .pixel_fx
        .values()
        .map(|e| {
            assert!(e.k < 1.0 && e.view.is_none() && e.pan.is_some(), "the ink plane keeps a lower-resolution whole-object raster");
            e.image.clone()
        })
        .collect();
    let panned = region + Vec2::new(-0.5 / 64.0, -0.5 / 64.0);
    let inks = r.render_region_inks(&d, panned, 64.0, &opts);
    assert!(
        !r.pixel_fx.values().any(|e| images.iter().any(|image| Arc::ptr_eq(&e.image, image))),
        "the fractional pan filters both ink planes again"
    );
    assert!(inks == Renderer::new().render_region_inks(&d, panned, 64.0, &opts), "the ink amounts match a fresh renderer's");
}

/// A fractional group shadow leaves its child's lower-resolution Torn Edges raster at the foreground's own phase on the first frame.
#[test]
fn a_fractional_group_shadow_keeps_the_foreground_at_its_own_phase() {
    // The bar exceeds the child's raster side limit while keeping its pixel buffer small.
    let mut d = doc_with(Rect::new(100.0, 100.0, 2100.0, 101.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let layer = d.layers[0].id;
    let child = d.layers[0].children().unwrap()[0].clone();
    let child_id = child.id;
    d.remove(child_id).unwrap();
    let mut group = Node::group(d.alloc_id(), vec![child]);
    group.appearance.effects = vec![Effect {
        id: "stylize.dropShadow".into(),
        // At this zoom the shadow moves the source by 19.2 and 12.8 device pixels.
        params: json!({"x": 0.3, "y": 0.2, "blur": 0}),
        visible: true,
    }];
    d.insert(Some(layer), 0, group).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((4500.0, 64.0)) * Affine::scale(64.0) * Affine::translate((-1100.0, -100.5));
    let mut r = Renderer::new();
    // Keep the filter layer on the caller's grid so only the shadow offset changes its phase.
    r.threads = 0;
    // Even cropped to this view, the unblurred shadow exceeds its 8192-pixel raster side limit.
    let before = super::renderer::silhouettes();
    let pixels = r.render(&d, 9000, 128, view, &opts).pixels;
    assert_eq!(super::renderer::silhouettes() - before, 1, "the shadow draws its source once");
    assert!(r.shadows.is_empty(), "the shadow uses a filter layer instead of a shadow raster");
    assert!(
        r.pixel_fx.values().any(|e| e.node.id() == child_id && e.k < 1.0 && e.view.is_none() && e.pan.is_some()),
        "the child keeps a lower-resolution whole-object raster"
    );
    let exact = RenderOptions { skip_templates: true, ..opts };
    let mut fresh = Renderer::new();
    fresh.threads = 0;
    let expected = fresh.render(&d, 9000, 128, view, &exact).pixels;
    assert!(pixels == expected, "the first frame renders the shadow source and foreground at their own phases");
}

/// The canvas centers its view on a document point and pans by moving that point by the pan's
/// device pixels over the scale, here across and down in turn. At scales from 50 to 120, with
/// centers on whole points and between them, each whole-pixel pan keeps the raster's origin, scale
/// and size bit-identical to a fresh render's and draws the kept raster.
#[test]
fn pans_of_a_centered_view_draw_the_whole_object_raster_again() {
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = |scale: f64, c: Point| Affine::translate((640.0, 400.0)) * Affine::scale(scale) * Affine::translate((-c.x, -c.y));
    for (scale, c) in [
        (96.0, Point::new(295.3, 175.7)),
        (96.0, Point::new(291.137, 171.913)),
        (96.0, Point::new(150.0, 120.0)),
        (72.0, Point::new(200.0, 175.0)),
        (120.0, Point::new(295.3, 175.7)),
        (56.0, Point::new(150.0, 120.0)),
        (50.0, Point::new(291.137, 171.913)),
    ] {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(scale, c), &opts);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
        let image = kept.image.clone();
        let mut at = c;
        for i in 1..=4 {
            if i % 2 == 1 {
                at.x -= 40.0 / scale;
            } else {
                at.y -= 40.0 / scale;
            }
            let pixels = r.render(&d, 1280, 800, view(scale, at), &opts).pixels;
            assert!(r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "pan {i} of 40 px at scale {scale} from {c:?} draws the kept raster");
            let mut fresh = Renderer::new();
            assert!(pixels == fresh.render(&d, 1280, 800, view(scale, at), &opts).pixels, "pan {i} at scale {scale} from {c:?}");
            let made = fresh.pixel_fx.values().next().unwrap();
            let kept = r.pixel_fx.values().next().unwrap();
            assert_eq!(kept.k.to_bits(), made.k.to_bits(), "pan {i} at scale {scale} from {c:?}");
            assert_eq!((kept.image.width(), kept.image.height()), (made.image.width(), made.image.height()));
        }
    }
}

/// The largest difference of a channel of `a` from `b`, and how many of `a`'s channel values differ
/// from `b`'s by more than `by`.
fn channel_differences(a: &[u8], b: &[u8], by: u8) -> (u8, usize) {
    a.iter().zip(b).fold((0, 0), |(most, over), (x, y)| {
        let d = x.abs_diff(*y);
        (most.max(d), over + usize::from(d > by))
    })
}

/// At 6400% the Torn Edges raster of a 200 × 150 pt rectangle holds the whole object at a lower
/// resolution. A pan by part of a device pixel draws that raster again, resampled at the pan's
/// offset: each channel lies within 64 of a fresh render's, and at most 1% of the channel values
/// differ from it by more than 8. The frame differs from the frames of the whole-pixel pans around
/// it. A frame through the same view copies the resampled pixels, and pans back onto whole pixels
/// draw the raster as a fresh renderer does.
#[test]
fn a_pan_by_part_of_a_pixel_draws_the_lower_resolution_raster_of_the_whole_object_again() {
    // At a contrast of 10 the torn grain shows all over the fill, so a pan along the edge shows too.
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({"contrast": 10}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((640.0 + dx, 400.0 + dy)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let drawn = |r: &Renderer, image: &Arc<vello_cpu::Pixmap>| r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, image));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0, 0.0), &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
    let image = kept.image.clone();
    for (dx, dy) in [(0.5, 0.0), (0.0, 0.5), (40.25, -0.75), (-0.3, 12.6)] {
        let pixels = r.render(&d, 1280, 800, view(dx, dy), &opts).pixels;
        assert!(drawn(&r, &image), "a pan of ({dx}, {dy}) px draws the kept raster");
        assert_eq!(r.pixel_fx.len(), 1);
        let fresh = Renderer::new().render(&d, 1280, 800, view(dx, dy), &opts).pixels;
        let (most, over) = channel_differences(&pixels, &fresh, 8);
        assert!(most <= 64, "a pan of ({dx}, {dy}) px: a channel differs from a fresh render's by {most}");
        assert!(over * 100 <= pixels.len(), "a pan of ({dx}, {dy}) px: {over} of {} channel values differ by more than 8", pixels.len());
        let copy = |r: &Renderer| r.pixel_fx.values().next().and_then(|e| e.shown.as_ref()).map(|(_, copy, _)| copy.clone()).unwrap();
        let before = copy(&r);
        let again = r.render(&d, 1280, 800, view(dx, dy), &opts).pixels;
        assert!(Arc::ptr_eq(&before, &copy(&r)), "a frame through the same view copies the resampled pixels");
        assert!(again == pixels, "a pan of ({dx}, {dy}) px draws the same pixels again");
        for (x, y) in [(dx.floor(), dy.floor()), (dx.floor(), dy.ceil()), (dx.ceil(), dy.floor()), (dx.ceil(), dy.ceil())] {
            let whole = r.render(&d, 1280, 800, view(x, y), &opts).pixels;
            assert!(whole != pixels, "a pan of ({dx}, {dy}) px draws other pixels than a pan of ({x}, {y}) px");
        }
    }
    for (dx, dy) in [(40.0, 0.0), (0.0, -40.0)] {
        let pixels = r.render(&d, 1280, 800, view(dx, dy), &opts).pixels;
        assert!(drawn(&r, &image), "a pan of ({dx}, {dy}) px back onto whole pixels draws the kept raster");
        assert!(pixels == Renderer::new().render(&d, 1280, 800, view(dx, dy), &opts).pixels, "a pan of ({dx}, {dy}) px as a new renderer draws it");
    }
}

/// How many of `a`'s channel values lie more than `slack` outside the range of the values of the
/// same channel in the frames `b` within `r` pixels across and down (all `width` pixels wide, 4
/// bytes a pixel), and the farthest any lies outside that range.
fn outside_nearby_range(a: &[u8], b: &[&[u8]], width: usize, r: usize, slack: u8) -> (usize, u8) {
    let height = a.len() / 4 / width;
    let at = |x: usize, y: usize, c: usize| (y * width + x) * 4 + c;
    let mut rows = vec![(0u8, 0u8); a.len()];
    for y in 0..height {
        for x in 0..width {
            for c in 0..4 {
                let near = (x.saturating_sub(r)..=(x + r).min(width - 1)).flat_map(|i| b.iter().map(move |b| b[at(i, y, c)]));
                rows[at(x, y, c)] = near.fold((u8::MAX, 0), |(lo, hi), v| (lo.min(v), hi.max(v)));
            }
        }
    }
    let (mut over, mut most) = (0, 0);
    for y in 0..height {
        for x in 0..width {
            for c in 0..4 {
                let near = (y.saturating_sub(r)..=(y + r).min(height - 1)).map(|j| rows[at(x, j, c)]);
                let (lo, hi) = near.fold((u8::MAX, 0), |(lo, hi), (l, h)| (lo.min(l), hi.max(h)));
                let v = a[at(x, y, c)];
                let outside = lo.saturating_sub(v).max(v.saturating_sub(hi));
                most = most.max(outside);
                over += usize::from(outside > slack);
            }
        }
    }
    (over, most)
}

/// The frames `r` draws of `d` through `view` at the whole-pixel pans around (`dx`, `dy`).
fn whole_pans_around(
    r: &mut Renderer,
    d: &Document,
    (w, h): (u32, u32),
    view: impl Fn(f64, f64) -> Affine,
    (dx, dy): (f64, f64),
    opts: &RenderOptions,
) -> Vec<Vec<u8>> {
    let mut pans = Vec::new();
    for pan in [(dx.floor(), dy.floor()), (dx.ceil(), dy.floor()), (dx.floor(), dy.ceil()), (dx.ceil(), dy.ceil())] {
        if !pans.contains(&pan) {
            pans.push(pan);
        }
    }
    pans.into_iter().map(|(x, y)| r.render(d, w, h, view(x, y), opts).pixels).collect()
}

/// At 6400% the rasters of Torn Edges, Cutout and Radial Blur on a 200 × 150 pt rectangle hold the
/// whole object at a lower resolution, filled flat or with stripes 0.25 pt wide. A pan by part of a device pixel draws the kept raster resampled at the pan's offset. Each
/// channel value lies within 4 of the range the frames of the whole-pixel pans around it show
/// within one device pixel.
#[test]
fn a_pan_by_part_of_a_pixel_draws_kept_rasters_of_detailed_and_thresholded_content() {
    use craft_geom::PathData;

    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((320.0 + dx, 200.0 + dy)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let stripes = PathData::new(
        (0..400).flat_map(|i| shapes::rectangle(Rect::new(100.0 + f64::from(i) * 0.5, 100.0, 100.25 + f64::from(i) * 0.5, 250.0)).subpaths).collect(),
    );
    let effects = [("sketch.tornEdges", json!({})), ("artistic.cutout", json!({})), ("blur.radial", json!({"amount": 1, "quality": "draft"}))];
    let mut outside = Vec::new();
    for (id, params) in effects {
        for striped in [false, true] {
            let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![(id, params.clone())]);
            if striped {
                let node = d.layers[0].children().unwrap()[0].id;
                let vectorcraft_doc::NodeKind::Path { path, .. } = &mut d.node_mut(node).unwrap().kind else { panic!("the rectangle is a path") };
                *path = stripes.clone();
            }
            let mut r = Renderer::new();
            let _ = r.render(&d, 640, 400, view(0.0, 0.0), &opts);
            let kept = r.pixel_fx.values().next().unwrap();
            assert!(kept.k < 1.0 && kept.pan.is_some() && kept.view.is_none(), "{id}, striped {striped}: a lower-resolution whole-object raster");
            let image = kept.image.clone();
            for (dx, dy) in [(0.5, 0.0), (40.25, -0.75)] {
                let pixels = r.render(&d, 640, 400, view(dx, dy), &opts).pixels;
                assert!(
                    r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)),
                    "{id}, striped {striped}: a pan of ({dx}, {dy}) px draws the kept raster"
                );
                let whole = whole_pans_around(&mut r, &d, (640, 400), view, (dx, dy), &opts);
                let (over, most) = outside_nearby_range(&pixels, &whole.iter().map(Vec::as_slice).collect::<Vec<_>>(), 640, 1, 4);
                if over > 0 {
                    outside.push(format!("{id}, striped {striped}, pan ({dx}, {dy}): {over} channel values, up to {most} outside"));
                }
            }
        }
    }
    assert!(outside.is_empty(), "channel values outside the nearby range of the whole-pixel pans: {outside:#?}");
}

/// Returning from a fractional pan samples the kept raster at the original phase, including
/// offsets that the crop's whole-pixel tolerance accepts.
#[test]
fn returning_from_a_fractional_pan_rebuilds_the_view_copy_at_the_original_phase() {
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let fresh = Renderer::new().render(&d, 1280, 800, view, &opts).pixels;
    for pan in [(0.5, 0.0), (0.0, 0.5), (0.0000001, 0.0), (0.0, -0.0000001)] {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view, &opts);
        let image = r.pixel_fx.values().next().unwrap().image.clone();
        let _ = r.render(&d, 1280, 800, Affine::translate(pan) * view, &opts);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(Arc::ptr_eq(&kept.image, &image), "the fractional pan reuses the kept raster");
        let copy = kept.shown.as_ref().unwrap().1.clone();
        let pixels = r.render(&d, 1280, 800, view, &opts).pixels;
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(Arc::ptr_eq(&kept.image, &image), "the return pan reuses the kept raster");
        assert!(!Arc::ptr_eq(&kept.shown.as_ref().unwrap().1, &copy), "the return pan resamples at the original phase");
        assert!(pixels == fresh, "returning from {pan:?} draws the same frame as a fresh renderer");
    }
}

/// On a CMYK canvas, the CMY and K planes each keep a whole-object raster. A pan
/// by half a pixel draws both kept rasters resampled at the same offset, and each channel value
/// lies within 2 of the range the frames of the whole-pixel pans around it show within one device
/// pixel. A whole-pixel pan draws both kept rasters and matches a fresh renderer exactly.
#[test]
fn cmyk_pans_draw_both_planes_kept_rasters_at_fractional_and_whole_offsets() {
    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::cmyk(0.1, 0.6, 0.9, 0.3), vec![("sketch.tornEdges", json!({}))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let root = d.layers[0].children().unwrap()[0].id;
    d.node_mut(root).unwrap().opacity = 0.6;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((640.0 + dx, 400.0 + dy)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    for (dx, dy) in [(0.5, 0.5), (40.0, 0.0)] {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(0.0, 0.0), &opts);
        assert_eq!(r.pixel_fx.len(), 2, "a CMYK document draws separate CMY and K rasters");
        let images: Vec<_> = r
            .pixel_fx
            .values()
            .map(|e| {
                assert!(e.k < 1.0 && e.pan.is_some() && e.view.is_none(), "each plane keeps a lower-resolution whole-object raster");
                e.image.clone()
            })
            .collect();
        let pixels = r.render(&d, 1280, 800, view(dx, dy), &opts).pixels;
        assert_eq!(r.pixel_fx.len(), 2, "both ink planes keep a raster after the pan");
        for image in &images {
            assert!(r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, image)), "both planes draw their kept rasters after a pan of ({dx}, {dy}) px");
        }
        if dx.fract() == 0.0 && dy.fract() == 0.0 {
            let fresh = Renderer::new().render(&d, 1280, 800, view(dx, dy), &opts).pixels;
            assert!(pixels == fresh, "a pan of ({dx}, {dy}) px matches a fresh renderer exactly");
        } else {
            let whole = whole_pans_around(&mut r, &d, (1280, 800), view, (dx, dy), &opts);
            let (over, most) = outside_nearby_range(&pixels, &whole.iter().map(Vec::as_slice).collect::<Vec<_>>(), 1280, 1, 2);
            assert_eq!(over, 0, "a pan of ({dx}, {dy}) px: {over} channel values lie up to {most} outside the whole-pixel pans' nearby range");
        }
    }
}

/// Fractional CMYK pans reuse both cached ink planes without retrying when a symbol's Torn Edges effect filters on every frame.
#[test]
fn cmyk_pans_reuse_cached_planes_without_retrying_for_uncached_symbol_effects() {
    use vectorcraft_doc::{NodeKind, Symbol};

    let bounds = Rect::new(100.0, 100.0, 300.0, 250.0);
    let color = Color::cmyk(0.1, 0.6, 0.9, 0.3);
    let mut d = doc_with(bounds, color, vec![("sketch.tornEdges", json!({}))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let root = d.layers[0].children().unwrap()[0].id;
    d.node_mut(root).unwrap().opacity = 0.6;
    let art = Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Rectangle".into(), art: Arc::new(art) });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Rectangle".into(), xf: Affine::IDENTITY });
    instance.appearance.effects.push(Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true });
    instance.opacity = 0.6;
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((640.0 + dx, 400.0 + dy)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0, 0.0), &opts);
    assert_eq!(r.pixel_fx.len(), 2, "only the rectangle's CMY and K rasters are cached");
    let node_key = d.node(root).unwrap() as *const Node as usize;
    let images: Vec<_> = r
        .pixel_fx
        .iter()
        .map(|(key, e)| {
            assert_eq!(key.0, node_key, "the symbol effect has no pixel cache entry");
            assert!(e.k < 1.0 && e.pan.is_some() && e.view.is_none(), "each plane keeps a lower-resolution whole-object raster");
            (*key, e.image.clone())
        })
        .collect();
    for (dx, dy) in [(0.5, 0.5), (0.75, 0.25)] {
        let retries = crate::renderer::ink_retries();
        let pixels = r.render(&d, 1280, 800, view(dx, dy), &opts).pixels;
        assert_eq!(crate::renderer::ink_retries(), retries, "the uncached symbol effect does not cause a retry");
        assert!(r.ink_pan_reuse.is_none() && !r.ink_retry, "paired-pass tracking ends before the next frame");
        assert_eq!(r.pixel_fx.len(), 2, "the symbol effect remains uncached");
        for (key, image) in &images {
            assert!(Arc::ptr_eq(&r.pixel_fx[key].image, image), "both planes draw the rectangle's kept rasters");
        }
        let whole = whole_pans_around(&mut Renderer::new(), &d, (1280, 800), view, (dx, dy), &opts);
        let (over, most) = outside_nearby_range(&pixels, &whole.iter().map(Vec::as_slice).collect::<Vec<_>>(), 1280, 1, 2);
        assert_eq!(over, 0, "a pan of ({dx}, {dy}) px: {over} channel values lie up to {most} outside the whole-pixel pans' nearby range");
    }
}

/// Cache trimming reduces and evicts the CMY and K whole-object rasters that can draw resampled together, even when their stamps differ, and trims other entries one at a time.
#[test]
fn cmyk_cache_trimming_reduces_and_evicts_both_planes_together() {
    use super::entries::raster_bytes;
    use crate::ink::Ink;

    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::cmyk(0.1, 0.6, 0.9, 0.3), vec![("sketch.tornEdges", json!({}))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let root = d.layers[0].children().unwrap()[0].id;
    d.node_mut(root).unwrap().opacity = 0.6;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view, &opts);
    assert!(r.shadows.is_empty(), "the budget covers only the pixel rasters");
    assert_eq!(r.pixel_fx.len(), 2, "a CMYK document draws separate CMY and K rasters");
    let copies: Vec<_> = r
        .pixel_fx
        .iter_mut()
        .map(|(key, e)| {
            assert!(e.k < 1.0 && e.pan.is_some() && e.view.is_none(), "each plane keeps a lower-resolution whole-object raster");
            e.stamp = u64::from(key.2 == Ink::K);
            let copy = e.shown.as_ref().unwrap().1.clone();
            let reduced = raster_bytes(&copy) + e.made.bytes();
            (*key, copy, e.bytes(), reduced)
        })
        .collect();
    let total: usize = copies.iter().map(|(_, _, bytes, _)| bytes).sum();
    let reduction = copies.iter().map(|(_, _, bytes, reduced)| bytes - reduced).min().unwrap();
    assert!(reduction > 0, "reducing either plane alone meets the budget");
    r.trim_fx_rasters(total - reduction);
    assert_eq!(r.pixel_fx.len(), 2, "both planes retain their view copies");
    for (key, copy, _, reduced) in &copies {
        let e = &r.pixel_fx[key];
        assert!(e.pan.is_none() && e.view.is_some() && e.shown.is_none(), "both planes are reduced in the same step");
        assert!(Arc::ptr_eq(&e.image, copy), "each plane retains its own view copy");
        assert_eq!(e.bytes(), *reduced, "the entry accounts for only the view copy and effect data");
    }
    let total: usize = r.pixel_fx.values().map(|e| e.bytes()).sum();
    let eviction = r.pixel_fx.values().map(|e| e.bytes()).min().unwrap();
    assert!(eviction > 0, "evicting either plane alone meets the budget");
    r.trim_fx_rasters(total - eviction);
    assert_eq!(r.pixel_fx.len(), 1, "view copies are evicted independently on a later trimming call");
    assert!(r.pixel_fx.keys().all(|key| key.2 == Ink::K), "the newer view copy stays cached");

    for (exact_pans, evict) in [(false, true), (true, false), (true, true)] {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view, &opts);
        for (key, e) in &mut r.pixel_fx {
            assert!(e.pan.is_some() && e.k < 1.0 && !e.exact_pans, "both planes start eligible for resampling");
            e.stamp = u64::from(key.2 == Ink::K);
            e.exact_pans = exact_pans && key.2 == Ink::K;
            if evict && exact_pans {
                e.shown = None;
            }
        }
        if !evict {
            let total: usize = r.pixel_fx.values().map(|e| e.bytes()).sum();
            r.trim_fx_rasters(total - reduction);
            assert!(r.pixel_fx.iter().all(|(key, e)| e.pan.is_some() == (key.2 == Ink::K)), "only the older plane is reduced");
        } else if exact_pans {
            let total: usize = r.pixel_fx.values().map(|e| e.bytes()).sum();
            let eviction = r.pixel_fx.values().map(|e| e.bytes()).min().unwrap();
            r.trim_fx_rasters(total - eviction);
            assert_eq!(r.pixel_fx.len(), 1, "an exact-frame partner allows independent eviction");
            assert!(r.pixel_fx.keys().all(|key| key.2 == Ink::K), "the newer exact-frame raster stays cached");
        } else {
            let reduced: usize = copies.iter().map(|(_, _, _, reduced)| reduced).sum();
            let eviction = copies.iter().map(|(_, _, _, reduced)| *reduced).min().unwrap();
            r.trim_fx_rasters(reduced - eviction);
            assert!(r.pixel_fx.is_empty(), "pairing survives reduction before eviction in the same call");
        }
    }
}

/// A view copy sampled on whole pixels serves a later pan by whole pixels whose delta carries
/// floating-point rounding outside exact-pan frames, while exact-pan frames and copies at a
/// fractional phase still need an exact delta.
#[test]
fn whole_phase_view_copies_serve_pans_with_rounding() {
    use super::raster::ViewCrop;

    let screen = Rect::new(0.0, 0.0, 100.0, 100.0);
    let view = |t: f64| Affine::translate((t, t)) * Affine::scale(2.0);
    let delta = view(-4.1).translation() - view(-0.1).translation();
    assert_ne!(delta.x, delta.x.round(), "the pan's delta carries rounding");
    let panned = screen + Vec2::new(-4.0, -4.0);
    let whole = ViewCrop::sampled(view(-0.1), screen, (3.0, 7.0));
    assert!(whole.serves(view(-4.1), panned, false), "a whole-phase copy serves a pan of -4 pixels");
    assert!(!whole.serves(view(-4.1), panned, true), "an exact-pan frame needs an exact delta");
    let fractional = ViewCrop::sampled(view(-0.1), screen, (3.5, 7.0));
    assert!(!fractional.serves(view(-4.1), panned, false), "a fractional-phase copy needs an exact delta");
}

/// When only the CMY plane of a paired content has a view copy, trimming reduces neither plane:
/// both keep their whole rasters and are evicted together if the cache is still over budget.
#[test]
fn cmyk_cache_trimming_keeps_a_pair_whole_when_one_plane_lacks_a_view_copy() {
    use crate::ink::Ink;

    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::cmyk(0.1, 0.6, 0.9, 0.3), vec![("sketch.tornEdges", json!({}))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let root = d.layers[0].children().unwrap()[0].id;
    d.node_mut(root).unwrap().opacity = 0.6;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let prepare = || {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view, &opts);
        assert_eq!(r.pixel_fx.len(), 2, "a CMYK document draws separate CMY and K rasters");
        for (key, e) in &mut r.pixel_fx {
            assert!(e.pan.is_some() && e.k < 1.0 && !e.exact_pans && e.shown.is_some(), "both planes start eligible for resampling");
            e.stamp = u64::from(key.2 == Ink::K);
            if key.2 == Ink::K {
                e.shown = None;
            }
        }
        r
    };

    let mut r = prepare();
    let total: usize = r.pixel_fx.values().map(|e| e.bytes()).sum();
    r.trim_fx_rasters(total - 1);
    assert!(r.pixel_fx.is_empty(), "the pair is evicted together instead of reducing only the CMY plane");

    let mut r = prepare();
    let total: usize = r.pixel_fx.values().map(|e| e.bytes()).sum();
    r.trim_fx_rasters(total);
    assert_eq!(r.pixel_fx.len(), 2, "a cache within its budget is not trimmed");
    assert!(r.pixel_fx.values().all(|e| e.pan.is_some()), "both planes keep their whole rasters");
}

/// Reducing either ink plane to its view copy keeps both planes at the same sampling phase across fractional, whole, and return pans.
#[test]
fn cmyk_pans_keep_planes_in_phase_after_one_whole_raster_is_trimmed() {
    use crate::ink::Ink;

    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::cmyk(0.1, 0.6, 0.9, 0.3), vec![("sketch.tornEdges", json!({}))]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let root = d.layers[0].children().unwrap()[0].id;
    d.node_mut(root).unwrap().opacity = 0.6;
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((640.0 + dx, 400.0 + dy)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    for plane in [Ink::Cmy, Ink::K] {
        let mut r = Renderer::new();
        let initial = r.render(&d, 1280, 800, view(0.0, 0.0), &opts).pixels;
        assert_eq!(r.pixel_fx.len(), 2, "a CMYK document draws separate CMY and K rasters");
        let images: Vec<_> = r
            .pixel_fx
            .values()
            .map(|e| {
                assert!(e.k < 1.0 && e.pan.is_some() && e.view.is_none(), "each plane keeps a lower-resolution whole-object raster");
                e.image.clone()
            })
            .collect();
        assert!(r.render(&d, 1280, 800, view(0.0, 0.0), &opts).pixels == initial, "a stationary frame preserves the pixels");
        for image in &images {
            assert!(r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, image)), "a stationary frame keeps both source rasters");
        }
        let e = r.pixel_fx.iter_mut().find(|((_, _, ink, ..), _)| *ink == plane).unwrap().1;
        let (crop, copy, rel) = e.shown.take().unwrap();
        e.image = copy;
        e.k = 1.0;
        e.rel = rel;
        e.view = Some(crop);
        e.pan = None;
        assert_eq!(r.pixel_fx.values().filter(|e| e.pan.is_some()).count(), 1, "only one plane retains its whole raster");
        for (i, (dx, dy)) in [(0.5, 0.5), (0.75, 0.25), (1.5, 0.5), (0.0, 0.0), (0.5, 0.5)].into_iter().enumerate() {
            let kept: Vec<_> = r.pixel_fx.iter().map(|(key, e)| (*key, e.image.clone(), e.shown.as_ref().map(|(_, copy, _)| copy.clone()))).collect();
            let retries = crate::renderer::ink_retries();
            let pixels = r.render(&d, 1280, 800, view(dx, dy), &opts).pixels;
            assert_eq!(crate::renderer::ink_retries() - retries, u64::from(i == 0), "only the first pan retries the paired ink passes");
            assert!(!r.ink_retry, "the retry ends before the next frame");
            assert_eq!(r.pixel_fx.len(), 2, "both planes keep a raster after the pan");
            assert!(r.pixel_fx.values().all(|e| !e.exact_pans), "screen rasters remain eligible for fractional reuse");
            if i == 0 {
                for image in &images {
                    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, image)), "both planes filter again after asymmetric trimming");
                }
                let fresh = Renderer::new().render(&d, 1280, 800, view(dx, dy), &opts).pixels;
                assert!(pixels == fresh, "the retry after trimming {plane:?} matches a fresh renderer exactly");
            } else {
                for (key, image, copy) in &kept {
                    let e = &r.pixel_fx[key];
                    assert!(Arc::ptr_eq(&e.image, image), "{plane:?}, pan ({dx}, {dy}): each plane draws its kept raster");
                    let resampled = &e.shown.as_ref().unwrap().1;
                    assert!(!Arc::ptr_eq(resampled, copy.as_ref().unwrap()), "each plane resamples its view copy at the new offset");
                }
                let whole = whole_pans_around(&mut Renderer::new(), &d, (1280, 800), view, (dx, dy), &opts);
                let (over, most) = outside_nearby_range(&pixels, &whole.iter().map(Vec::as_slice).collect::<Vec<_>>(), 1280, 1, 2);
                assert_eq!(over, 0, "{plane:?}, pan ({dx}, {dy}): {over} channel values lie up to {most} outside the whole-pixel pans' nearby range");
            }
        }
    }
}

/// In a screen view a pan by part of a pixel draws the kept whole-object raster resampled, within
/// 2 of the range the frames of the whole-pixel pans around it show within one device pixel, for
/// hard edges, thresholded and grid effects, images, placed documents and rendered 3D. A frame
/// with export, supersampling or bitmap printing options, or without image mips, filters the
/// content again, as a fresh renderer draws it.
#[test]
fn a_pan_by_part_of_a_pixel_draws_screen_rasters_and_filters_export_rasters_again() {
    use vectorcraft_doc::{ImageBlob, ImageObject, LinkInfo, NodeKind, PlacedDocument};

    let _fonts = fonts_steady();
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    let torn = || ("sketch.tornEdges", json!({}));
    let plain = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![torn()]);
    let thresholded =
        doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({"contrast": 18.0}))]);
    let cutout = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("artistic.cutout", json!({}))]);
    let copied_cutout = doc_with(
        Rect::new(100.0, 100.0, 300.0, 250.0),
        Color::rgb(0.9, 0.4, 0.1),
        vec![("artistic.cutout", json!({})), ("distort.transform", json!({"moveH": 5, "copies": 1})), torn()],
    );
    // Torn Edges reads the whole object, keeping these local filters in a whole-object raster.
    let smart_edges = doc_with(
        Rect::new(100.0, 100.0, 300.0, 250.0),
        Color::rgb(0.9, 0.4, 0.1),
        vec![torn(), ("blur.smart", json!({"blurMode": "edgeOnly", "quality": "low"}))],
    );
    let poster_edges = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![torn(), ("artistic.posterEdges", json!({}))]);
    let mut hard_child = thresholded.clone();
    let layer = hard_child.layers[0].id;
    let child = hard_child.node_mut(layer).unwrap().children_mut().unwrap().remove(0);
    let mut group = Node::group(hard_child.alloc_id(), vec![child]);
    group.appearance.effects = vec![Effect { id: "blur.radial".into(), params: json!({"amount": 1, "quality": "draft"}), visible: true }];
    hard_child.insert(Some(layer), 0, group).unwrap();
    let rasterized =
        doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("rasterize", json!({"antiAlias": "none"})), torn()]);
    let interlaced = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![torn(), ("video.deinterlace", json!({}))]);
    let crystallized = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![torn(), ("pixelate.crystallize", json!({}))]);
    let rendered = doc_with(
        Rect::new(100.0, 100.0, 300.0, 250.0),
        Color::rgb(0.9, 0.4, 0.1),
        vec![
            ("threeD.extrude", json!({"depth": 20.0, "position": "front", "render": {"mode": "rendered", "quality": "low", "resolution": 36.0}})),
            torn(),
        ],
    );
    let mut nested = Document::new(100.0, 100.0);
    let mut child = Node::path(
        nested.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0),
    );
    child.appearance.effects = vec![Effect { id: "video.deinterlace".into(), params: json!({}), visible: true }];
    let mut group = Node::group(nested.alloc_id(), vec![Arc::new(child)]);
    group.appearance.effects = vec![Effect { id: torn().0.into(), params: torn().1, visible: true }];
    let layer = nested.layers[0].id;
    nested.insert(Some(layer), 0, group).unwrap();
    let mut halftone = nested.clone();
    let child_id = halftone.layers[0].children().unwrap()[0].children().unwrap()[0].id;
    halftone.node_mut(child_id).unwrap().appearance.effects =
        vec![Effect { id: crate::effects::addons::halftone::HALFTONE.into(), params: json!({}), visible: true }];
    let mut scribble = nested.clone();
    scribble.node_mut(child_id).unwrap().appearance.effects = vec![Effect { id: "stylize.scribble".into(), params: json!({}), visible: true }];
    let mut glowing = nested.clone();
    glowing.node_mut(child_id).unwrap().appearance.effects = vec![Effect { id: "stylize.glowingEdges".into(), params: json!({}), visible: true }];
    let mut masked = nested.clone();
    let dithered = vectorcraft_doc::color::Gradient { dither: true, ..Default::default() };
    let mut mask_art = Node::path(
        masked.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::Gradient(Box::new(vectorcraft_doc::color::GradientPaint::new(dithered))), Paint::None, 0.0),
    );
    mask_art.visible = false;
    let child = masked.node_mut(child_id).unwrap();
    child.appearance.effects.clear();
    child.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
    let mut meshed = nested.clone();
    let mesh = vectorcraft_doc::GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + u * 200.0, 100.0 + v * 150.0), &|u, v| {
        Color::rgb(u as f32, v as f32, 0.5)
    });
    let child = meshed.node_mut(child_id).unwrap();
    child.kind = NodeKind::Mesh(mesh);
    child.appearance.effects.clear();
    let mut placed = crate::tests::placed_document::doc_with("fractional-pan-placed", b"blue fractional pan");
    let layer = placed.layers[0].id;
    placed.node_mut(layer).unwrap().children_mut().unwrap().clear();
    let square = Node::path(
        placed.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0),
    );
    let page = Node::new(
        placed.alloc_id(),
        NodeKind::PlacedDocument(Box::new(PlacedDocument {
            link: LinkInfo::new("/art/card.vectorcraft"),
            key: "fractional-pan-placed".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::translate((280.0, 170.0)),
            placement: Default::default(),
        })),
    );
    let mut group = Node::group(placed.alloc_id(), vec![Arc::new(square), Arc::new(page)]);
    group.appearance.effects = vec![Effect { id: torn().0.into(), params: torn().1, visible: true }];
    let group_id = group.id;
    let l = placed.layers[0].id;
    placed.insert(Some(l), 0, group).unwrap();
    let mut imaged = placed.clone();
    let rgba = [0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255];
    let png = crate::encode::png::encode(&rgba, 2, 2, &Default::default()).unwrap();
    imaged.images.insert("checks".into(), ImageBlob::new("image/png", png));
    let image_id = imaged.alloc_id();
    let image = Node::new(
        image_id,
        NodeKind::Image(Box::new(ImageObject {
            key: "checks".into(),
            width: 2,
            height: 2,
            xf: Affine::translate((280.0, 170.0)) * Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    imaged.node_mut(group_id).unwrap().children_mut().unwrap()[1] = Arc::new(image);
    let mut pixelated = imaged.clone();
    pixelated.node_mut(image_id).unwrap().extras_mut().pixelated = true;
    let smooth = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let hard = RenderOptions { anti_alias: crate::AntiAlias::None, ..smooth.clone() };
    let export = RenderOptions { precise: true, ..smooth.clone() };
    let supersampled = RenderOptions { supersample: true, ..smooth.clone() };
    let print = RenderOptions { skip_templates: true, ..smooth.clone() };
    let texture = RenderOptions { image_mips: false, ..smooth.clone() };
    let nearest = RenderOptions { smooth_images: false, ..smooth.clone() };
    let mut mapped = plain.clone();
    let tile = Node::path(
        mapped.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let mut pattern = vectorcraft_doc::pattern::PatternDef::new("Tile", vec![Arc::new(tile)]);
    pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    mapped.patterns.push(pattern);
    let art = Node::path(
        mapped.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 150.0)),
        Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0),
    );
    mapped.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mapped".into(), art: Arc::new(art) });
    let root = mapped.layers[0].children().unwrap()[0].id;
    mapped.node_mut(root).unwrap().appearance.effects.insert(
        0,
        crate::effects::new_effect("threeD.extrude", &json!({"position": "front", "depth": 20, "graphics": [{"symbol": "Mapped"}]})).unwrap(),
    );
    let mut outside = Vec::new();
    for (what, d, opts, reuse) in [
        ("hard edges", &plain, &hard, true),
        ("Torn Edges at contrast 18", &thresholded, &smooth, true),
        ("Cutout", &cutout, &smooth, true),
        ("Cutout carried by Transform copies before Torn Edges", &copied_cutout, &smooth, true),
        ("Smart Blur Edge Only after Torn Edges", &smart_edges, &smooth, true),
        ("Poster Edges after Torn Edges", &poster_edges, &smooth, true),
        ("a smooth group holding Torn Edges at contrast 18", &hard_child, &smooth, true),
        ("a Rasterize without anti-aliasing", &rasterized, &smooth, true),
        ("De-Interlace after Torn Edges", &interlaced, &smooth, true),
        ("Crystallize after Torn Edges", &crystallized, &smooth, true),
        ("a group with Torn Edges holding a child with De-Interlace", &nested, &smooth, true),
        ("a group with Torn Edges holding a child with Vector Halftone", &halftone, &smooth, true),
        ("a group with Torn Edges holding a child with Scribble", &scribble, &smooth, true),
        ("a group with Torn Edges holding a child with default Glowing Edges", &glowing, &smooth, true),
        ("a group with Torn Edges holding a child masked by a hidden dithered gradient", &masked, &smooth, true),
        ("a group with Torn Edges holding a gradient mesh", &meshed, &smooth, true),
        ("a placed document", &placed, &smooth, true),
        ("a group holding an image", &imaged, &smooth, true),
        ("an image without smoothing", &imaged, &nearest, true),
        ("a rendered extrusion without image smoothing", &rendered, &nearest, true),
        ("a pixelated image", &pixelated, &smooth, true),
        ("a shaded extrusion with mapped pattern art", &mapped, &nearest, true),
        ("an export", &plain, &export, false),
        ("a supersampled export with image mips", &plain, &supersampled, false),
        ("bitmap printing", &plain, &print, false),
        ("a texture export without image mips", &plain, &texture, false),
    ] {
        // A supersampled render draws at the supersampling factor times the view's zoom; dividing
        // the zoom by it keeps the whole-object raster at a lower resolution.
        let sampling = if opts.supersample { f64::from(crate::supersample_factor(640, 400).unwrap()) } else { 1.0 };
        let view =
            |dx: f64, dy: f64| Affine::translate((320.0 + dx, 200.0 + dy)) * Affine::scale(64.0 / sampling) * Affine::translate((-295.0, -175.0));
        let (first, reused, pixels, comparisons) = with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            let first = r.render(d, 640, 400, view(0.0, 0.0), opts);
            let root = d.layers[0].children().unwrap()[0].id;
            let kept = r.pixel_fx.values().find(|e| e.node.id() == root && e.k < 1.0 && e.pan.is_some()).unwrap();
            assert!(kept.k < 1.0 && kept.pan.is_some(), "{what}: a raster of the whole object at a lower resolution");
            let image = kept.image.clone();
            let pixels = r.render(d, 640, 400, view(0.5, 0.5), opts).pixels;
            let reused = r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image));
            let comparisons = if reuse {
                whole_pans_around(&mut r, d, (640, 400), view, (0.5, 0.5), opts)
            } else {
                vec![Renderer::new().render(d, 640, 400, view(0.5, 0.5), opts).pixels]
            };
            (first, reused, pixels, comparisons)
        });
        if what == "a placed document" {
            let mut missing = d.clone();
            missing.images.remove("fractional-pan-placed");
            let without_art = Renderer::new().render(&missing, 640, 400, view(0.0, 0.0), opts);
            assert!(first.pixels != without_art.pixels, "the first frame shows the placed art through Torn Edges");
        }
        assert_eq!(reused, reuse, "{what}: a pan by part of a pixel draws the kept raster");
        if reuse {
            let (over, most) = outside_nearby_range(&pixels, &comparisons.iter().map(Vec::as_slice).collect::<Vec<_>>(), 640, 1, 2);
            if over > 0 {
                outside.push(format!("{what}: {over} channel values, up to {most} outside"));
            }
        } else {
            assert!(pixels == comparisons[0], "{what}: after a pan by part of a pixel");
        }
    }
    assert!(outside.is_empty(), "channel values outside the range the whole-pixel pans around draw: {outside:#?}");
}

/// A render that asks for supersampling but is too large to supersample filters the whole-object
/// raster again after a pan by part of a pixel, as a fresh renderer draws it, and does not draw
/// the fractional view copy that cache trimming keeps from a screen render.
#[test]
fn a_supersampled_render_too_large_to_supersample_filters_again_after_a_fractional_pan() {
    let (w, h) = (16_385, 32);
    assert!(crate::supersample_factor(w, h).is_none());
    let _fonts = fonts_steady();
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { supersample: true, image_mips: true, background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((8192.0 + dx, 16.0 + dy)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let _ = r.render(&d, w, h, view(0.0, 0.0), &opts);
        let root = d.layers[0].children().unwrap()[0].id;
        let kept = r.pixel_fx.values().find(|e| e.node.id() == root && e.k < 1.0 && e.pan.is_some()).unwrap();
        assert!(kept.k < 1.0 && kept.pan.is_some(), "a raster of the whole object at a lower resolution");
        let image = kept.image.clone();
        let pixels = r.render(&d, w, h, view(0.5, 0.5), &opts).pixels;
        assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "the fractional pan filters the content again");
        let fresh = Renderer::new().render(&d, w, h, view(0.5, 0.5), &opts);
        assert!(pixels == fresh.pixels, "the fractional pan matches a fresh renderer");

        let screen = RenderOptions { supersample: false, ..opts.clone() };
        let mut r = Renderer::new();
        let _ = r.render(&d, w, h, view(0.0, 0.0), &screen);
        let image = r.pixel_fx.values().find(|e| e.node.id() == root).unwrap().image.clone();
        let _ = r.render(&d, w, h, view(0.5, 0.5), &screen);
        let kept = r.pixel_fx.values().find(|e| e.node.id() == root).unwrap();
        assert!(Arc::ptr_eq(&kept.image, &image), "the fractional screen pan reuses the whole raster");
        let copy = kept.shown.as_ref().unwrap().1.clone();
        let budget = kept.bytes() - super::entries::raster_bytes(&kept.image);
        r.trim_fx_rasters(budget);
        assert_eq!(r.pixel_fx.len(), 1);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.view.is_some() && kept.pan.is_none() && kept.shown.is_none(), "the entry holds only its fractional view copy");
        assert!(Arc::ptr_eq(&kept.image, &copy), "the fractional copy replaces the whole raster");
        let pixels = r.render(&d, w, h, view(0.5, 0.5), &opts).pixels;
        assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &copy)), "the supersampled render does not draw the fractional copy");
        assert!(pixels == fresh.pixels, "the supersampled render after trimming matches a fresh renderer");
    });
}

/// A view-cropped blur filters fresh pixels from its child's whole-object Torn Edges raster after
/// a fractional pan and matches a fresh renderer. Turning image mips off through that view also
/// filters both rasters again and matches a fresh renderer with image mips off.
#[test]
fn a_cropped_parent_with_a_fractionally_panned_child_filters_again_without_image_mips() {
    let mut d = Document::new(100.0, 100.0);
    let mut child = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0),
    );
    child.appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    let child_id = child.id;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    group.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 0.125}), visible: true }];
    let group_id = group.id;
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let screen = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let exact = RenderOptions { image_mips: false, ..screen.clone() };
    // The top-left stays inside the view as the parent's crop grows, keeping the child's view
    // and output offsets together across the half-pixel pan.
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-105.0, -105.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view, &screen);
    let parent = r.pixel_fx.values().find(|e| e.node.id() == group_id).unwrap();
    assert!(parent.view.is_some() && parent.k >= 1.0, "the parent is cropped to the view at full resolution");
    let parent_image = parent.image.clone();
    let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
    assert!(child.view.is_none() && child.k < 1.0 && child.pan.is_some(), "the child holds a lower-resolution whole-object raster for pans");
    let child_image = child.image.clone();

    let panned = Affine::translate((0.5, 0.5)) * view;
    let pixels = r.render(&d, 1280, 800, panned, &screen).pixels;
    let parent = r.pixel_fx.values().find(|e| e.node.id() == group_id).unwrap();
    assert!(parent.view.is_some() && parent.k >= 1.0, "the panned parent is cropped at full resolution");
    assert!(!Arc::ptr_eq(&parent.image, &parent_image), "the fractional pan rebuilds the parent's crop");
    let parent_image = parent.image.clone();
    let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
    assert!(child.view.is_none() && child.k < 1.0 && child.pan.is_some(), "the panned child keeps its whole-object raster");
    assert!(!Arc::ptr_eq(&child.image, &child_image), "the blur's input filters the child again after a fractional pan");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, panned, &screen).pixels, "the panned blur matches a fresh renderer");
    let child_image = child.image.clone();

    let pixels = r.render(&d, 1280, 800, panned, &exact).pixels;
    let parent = r.pixel_fx.values().find(|e| e.node.id() == group_id).unwrap();
    assert!(!Arc::ptr_eq(&parent.image, &parent_image), "turning image mips off filters the parent again");
    let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
    assert!(!Arc::ptr_eq(&child.image, &child_image), "turning image mips off filters the child again");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, panned, &exact).pixels, "without image mips the pixels match a fresh renderer's");
}

/// Grid-dependent groups filter fresh child pixels after a fractional pan, including through
/// nested groups with smooth effects. Their frames match a fresh renderer's pixels.
#[test]
fn grid_dependent_parents_refuse_fractionally_resampled_child_rasters() {
    for effect in ["pixelate.crystallize", "video.deinterlace"] {
        for depth in [0, 2] {
            let mut d = Document::new(100.0, 100.0);
            let mut child = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
                Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0),
            );
            child.appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
            let child_id = child.id;
            for _ in 0..depth {
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
                group.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 0.125}), visible: true }];
                child = group;
            }
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
            group.appearance.effects = vec![Effect { id: effect.into(), params: json!({"cellSize": 3.0}), visible: true }];
            let group_id = group.id;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
            let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-105.0, -105.0));
            let mut r = Renderer::new();
            let _ = r.render(&d, 1280, 800, view, &opts);
            let parent = r.pixel_fx.values().find(|e| e.node.id() == group_id).unwrap();
            assert!(parent.view.is_some() && parent.k >= 1.0, "{effect}, depth {depth}: the parent is cropped at full resolution");
            let parent_image = parent.image.clone();
            let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
            assert!(child.view.is_none() && child.k < 1.0 && child.pan.is_some(), "the child keeps a lower-resolution whole-object raster");
            let child_image = child.image.clone();

            let panned = Affine::translate((0.5, 0.5)) * view;
            let pixels = r.render(&d, 1280, 800, panned, &opts).pixels;
            let parent = r.pixel_fx.values().find(|e| e.node.id() == group_id).unwrap();
            assert!(!Arc::ptr_eq(&parent.image, &parent_image), "{effect}, depth {depth}: the parent filters its input again");
            let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
            assert!(!Arc::ptr_eq(&child.image, &child_image), "{effect}, depth {depth}: the child filters fresh pixels");
            assert!(child.shown.is_some(), "{effect}, depth {depth}: the fresh child raster has a view copy");
            assert!(
                pixels == Renderer::new().render(&d, 1280, 800, panned, &opts).pixels,
                "{effect}, depth {depth}: the frame matches a fresh render"
            );
        }
    }
}

/// An Outer Glow with a blur too small for a coarser whole-reach raster crops to the view. Its
/// silhouette uses fresh child pixels after a fractional pan, whether the crop's origin moves
/// with the pan or stays fixed at the screen's margin. The frame matches a fresh renderer's pixels.
#[test]
fn a_cropped_outer_glow_filters_the_child_raster_again_after_a_fractional_pan() {
    let mut d = Document::new(100.0, 100.0);
    let mut child = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0),
    );
    child.appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    let child_id = child.id;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    group.appearance.effects = vec![Effect { id: "stylize.outerGlow".into(), params: json!({"blur": 0.125}), visible: true }];
    let group_id = group.id;
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    for (center, fixed_origin) in [((105.0, 105.0), false), ((200.0, 175.0), true)] {
        // At (200, 175) the rectangle extends beyond the screen and blur spread on every side,
        // so the screen's margin sets the crop's origin across the half-pixel pan.
        let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-center.0, -center.1));
        let mut r = Renderer::new();
        if fixed_origin {
            // A whole-pixel pan builds the crop with its pan margin before the fractional pan.
            let _ = r.render(&d, 1280, 800, Affine::translate((-1.0, -1.0)) * view, &opts);
        }
        let _ = r.render(&d, 1280, 800, view, &opts);
        let glow = r.shadows.values().find(|e| e.node.id() == group_id).unwrap();
        assert!(glow.view.is_some(), "the glow is cropped to the view");
        let origin = view * glow.anchor + Vec2::new(glow.rel.0, glow.rel.1);
        let glow_image = glow.image.clone();
        let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
        assert!(child.view.is_none() && child.k < 1.0 && child.pan.is_some(), "the child keeps a lower-resolution whole-object raster");
        let child_image = child.image.clone();

        let panned = Affine::translate((0.5, 0.5)) * view;
        let pixels = r.render(&d, 1280, 800, panned, &opts).pixels;
        let glow = r.shadows.values().find(|e| e.node.id() == group_id).unwrap();
        assert!(!Arc::ptr_eq(&glow.image, &glow_image), "the fractional pan rebuilds the glow's crop");
        assert!(glow.view.is_some(), "the panned glow is cropped to the view");
        if fixed_origin {
            assert_eq!(panned * glow.anchor + Vec2::new(glow.rel.0, glow.rel.1), origin, "the crop's origin stays at the screen's margin");
        }
        let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
        assert!(child.view.is_none() && child.k < 1.0 && child.pan.is_some(), "the panned child keeps a whole-object raster");
        assert!(!Arc::ptr_eq(&child.image, &child_image), "the child filters fresh pixels for the silhouette");
        assert!(pixels == Renderer::new().render(&d, 1280, 800, panned, &opts).pixels, "the frame matches a fresh render");
    }
}

/// Smooth and grid-dependent outer effects both filter exact child pixels. Changing the outer
/// effect draws the middle group's input as a fresh renderer does.
#[test]
fn a_grid_dependent_effect_replaces_a_smooth_groups_fractionally_resampled_input() {
    let mut d = Document::new(100.0, 100.0);
    let mut child = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0),
    );
    child.appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    let child_id = child.id;
    let mut middle = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    middle.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 0.125}), visible: true }];
    let middle_id = middle.id;
    let mut outer = Node::group(d.alloc_id(), vec![Arc::new(middle)]);
    outer.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 0.125}), visible: true }];
    let outer_id = outer.id;
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, outer).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-105.0, -105.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view, &opts);
    for id in [outer_id, middle_id] {
        let parent = r.pixel_fx.values().find(|e| e.node.id() == id).unwrap();
        assert!(parent.view.is_some() && parent.k >= 1.0, "both parents are cropped to the view at full resolution");
    }
    let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
    assert!(child.view.is_none() && child.k < 1.0 && child.pan.is_some(), "the child keeps a lower-resolution whole-object raster");
    let child_image = child.image.clone();

    let panned = Affine::translate((0.5, 0.5)) * view;
    let pixels = r.render(&d, 1280, 800, panned, &opts).pixels;
    for id in [outer_id, middle_id] {
        let parent = r.pixel_fx.values().find(|e| e.node.id() == id).unwrap();
        assert!(parent.view.is_some() && parent.k >= 1.0, "both panned parents are cropped at full resolution");
    }
    let child = r.pixel_fx.values().find(|e| e.node.id() == child_id).unwrap();
    assert!(child.view.is_none() && child.k < 1.0 && child.pan.is_some(), "the panned child keeps its whole-object raster");
    // The middle group's input frame has exact pans, so PixelEntry::draws_after_pan filters the
    // child again.
    assert!(!Arc::ptr_eq(&child.image, &child_image), "the middle group's input filters the child again after a fractional pan");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, panned, &opts).pixels, "the nested smooth effects match a fresh renderer");

    d.node_mut(outer_id).unwrap().appearance.effects =
        vec![Effect { id: "pixelate.crystallize".into(), params: json!({"cellSize": 3.0}), visible: true }];
    let pixels = r.render(&d, 1280, 800, panned, &opts).pixels;
    assert!(pixels == Renderer::new().render(&d, 1280, 800, panned, &opts).pixels, "Crystallize draws the same pixels as a fresh renderer");
}

/// After a whole-pixel pan of the view, a whole-object raster kept for pans draws again only while
/// its scale, its size, and the zoom and rotation of the output it was made for match the frame's,
/// and the output moved with the view.
#[test]
fn a_whole_object_raster_draws_after_a_pan_only_as_made_for_this_output_scale_and_size() {
    use super::linear_key;
    let d = doc_with(Rect::new(100.0, 100.0, 2100.0, 101.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |dy: f64| Affine::translate((640.0, 400.0 + dy)) * Affine::scale(64.0) * Affine::translate((-1100.0, -100.5));
    type Change = fn(&mut super::PixelEntry);
    let changes: [(&str, Change); 6] = [
        ("the same output scale and size", |_| {}),
        ("an output at another zoom", |e| {
            if let Some(pan) = &mut e.pan {
                pan.2 = linear_key(Affine::scale(2.0) * Affine::scale(64.0));
            }
        }),
        ("an output panned by part of a pixel", |e| {
            if let Some(pan) = &mut e.pan {
                pan.1.y += 0.5;
            }
        }),
        ("a scale off by a small relative amount", |e| e.k *= 1.0 + 1e-6),
        ("another width", |e| {
            e.image = Arc::new(vello_cpu::Pixmap::new(e.image.width() + 1, e.image.height()));
        }),
        ("another height", |e| {
            e.image = Arc::new(vello_cpu::Pixmap::new(e.image.width(), e.image.height() + 1));
        }),
    ];
    for (case, (what, change)) in changes.into_iter().enumerate() {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(0.0), &opts);
        let e = r.pixel_fx.values_mut().next().unwrap();
        assert!(e.k < 1.0 && e.pan.is_some(), "a raster of the whole object kept for pans");
        assert_eq!(u32::from(e.image.width()), crate::MAX_RASTER_SIDE, "the raster is as wide as a raster can be");
        change(e);
        let image = e.image.clone();
        let pixels = r.render(&d, 1280, 800, view(40.0), &opts).pixels;
        let reused = r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image));
        assert_eq!(reused, case == 0, "reuse after a pan, for {what}");
        assert!(pixels == Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels, "after a pan, for {what}");
    }
}

/// A width-capped whole-object raster draws on whole pixels after a whole-pixel pan, as a fresh
/// renderer draws it, and resampled at the pan's offset when the pan differs from whole pixels by
/// more than floating-point rounding.
#[test]
fn a_pan_near_a_whole_pixel_draws_a_width_capped_whole_object_raster_resampled() {
    let d = doc_with(Rect::new(100.0, 100.0, 2100.0, 101.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |y: f64| Affine::translate((640.0, y)) * Affine::scale(64.0) * Affine::translate((-1100.0, -100.5));
    let drawn = |r: &Renderer, image: &Arc<vello_cpu::Pixmap>| r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, image));
    for start in [400.1, 400.3] {
        for pan in [40.0000001, 39.9999999, 40.0] {
            let mut r = Renderer::new();
            let _ = r.render(&d, 1280, 800, view(start), &opts);
            let kept = r.pixel_fx.values().next().unwrap();
            assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
            assert_eq!(u32::from(kept.image.width()), crate::MAX_RASTER_SIDE, "the raster is as wide as a raster can be");
            let image = kept.image.clone();
            let pixels = r.render(&d, 1280, 800, view(start + pan), &opts).pixels;
            assert!(drawn(&r, &image), "a pan of {pan} px from {start} draws the kept raster");
            let fresh = Renderer::new().render(&d, 1280, 800, view(start + pan), &opts).pixels;
            if pan == 40.0 {
                assert!(pixels == fresh, "after a pan of {pan} px from {start}");
            } else {
                let (most, _) = channel_differences(&pixels, &fresh, 0);
                assert!(most <= 1, "after a pan of {pan} px from {start} a channel differs from a fresh render's by {most}");
            }
        }
    }
}

/// Hiding a member of a group filters its whole-object raster again after a pan by whole pixels.
#[test]
fn hiding_a_member_filters_the_whole_object_raster_again_after_a_pan() {
    let mut d = Document::new(100.0, 100.0);
    let mut square =
        |r: Rect, c: Color| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0)));
    let members = vec![square(Rect::new(100.0, 100.0, 300.0, 250.0), Color::WHITE), square(Rect::new(200.0, 100.0, 300.0, 250.0), Color::BLACK)];
    let id = members[1].id;
    let mut g = Node::group(d.alloc_id(), members);
    g.appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let mut opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0), &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
    opts.hidden.insert(id);
    let pixels = r.render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels, "hiding a member filters the content again");
}

/// Image smoothing changes the pixels of an effected stroke whose scatter brush holds an image.
#[test]
fn image_smoothing_filters_a_brushed_strokes_raster_again_after_a_pan() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};

    let mut d = Document::new(160.0, 100.0);
    let rgba = [0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255];
    let png = crate::encode::png::encode(&rgba, 2, 2, &Default::default()).unwrap();
    d.images.insert("checks".into(), ImageBlob::new("image/png", png));
    let art = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "checks".into(),
            width: 2,
            height: 2,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    vectorcraft_brush::store(
        &mut d,
        &[Brush { name: "Checks".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
    appearance.stroke_mut().unwrap().brush = Some("Checks".into());
    let mut n = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (100.0, 50.0).into()), appearance);
    n.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let mut opts = RenderOptions { background: Some([255, 255, 255, 255]), smooth_images: false, image_mips: false, ..Default::default() };
    let mut r = Renderer::new();
    let _ = r.render(&d, 160, 100, Affine::IDENTITY, &opts);
    let image = r.pixel_fx.values().next().unwrap().image.clone();
    let view = Affine::translate((4.0, 0.0));
    let unchanged = Renderer::new().render(&d, 160, 100, view, &opts).pixels;
    opts.smooth_images = true;
    let pixels = r.render(&d, 160, 100, view, &opts).pixels;
    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "image smoothing filters the content again");
    assert!(pixels != unchanged, "image smoothing changes the brush art through the effect");
    assert!(pixels == Renderer::new().render(&d, 160, 100, view, &opts).pixels, "image smoothing draws as a new renderer does");
}

/// A symbol's fill color changes the pixels of an effected stroke whose scatter brush shows it.
#[test]
fn editing_a_symbol_in_brush_art_filters_a_brushed_strokes_raster_again_after_a_pan() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_doc::{NodeKind, Symbol};

    let mut d = Document::new(160.0, 100.0);
    let mut art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.9, 0.1, 0.1)), Paint::None, 0.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Stamp".into(), art: Arc::new(art.clone()) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    vectorcraft_brush::store(
        &mut d,
        &[Brush {
            name: "Stamps".into(),
            kind: BrushKind::Scatter(Scatter { art: instance, colorization: Colorization::None, ..Default::default() }),
        }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
    let mut n = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (100.0, 50.0).into()), appearance);
    n.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let _ = r.render(&d, 160, 100, Affine::IDENTITY, &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.view.is_none(), "a raster of the whole object");
    let image = kept.image.clone();
    let view = Affine::translate((4.0, 0.0));
    let unchanged = Renderer::new().render(&d, 160, 100, view, &opts).pixels;
    art.appearance = Appearance::basic(Paint::solid(Color::rgb(0.1, 0.4, 0.9)), Paint::None, 0.0).into();
    d.symbols[0].art = Arc::new(art);
    let pixels = r.render(&d, 160, 100, view, &opts).pixels;
    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "editing a symbol in brush art filters the content again");
    assert!(pixels == Renderer::new().render(&d, 160, 100, view, &opts).pixels, "the edited symbol draws as a new renderer does");
    assert!(pixels != unchanged, "the edited symbol changes the brush art through the effect");
}

/// Removing a plug-in used only in brush art filters a stroke again after a whole-pixel pan.
#[test]
fn removing_a_plugin_in_brush_art_filters_a_brushed_strokes_raster_again_after_a_pan() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_plugins::wat as tpl;

    let _fonts = fonts_steady();
    const ID: &str = "test.render.fx.brush-art";
    let triangle = PathData::single(SubPath::polyline(&[Point::new(-4.0, -4.0), Point::new(4.0, -4.0), Point::new(0.0, 4.0)], true));
    let output = json!({"objects": [{"path": triangle}]}).to_string();
    let module = wat::parse_str(tpl::returning(&tpl::manifest(ID, "effect", "{}"), &output)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();

    let mut d = Document::new(160.0, 100.0);
    let mut r = Renderer::new();
    let mut art =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects = vec![Effect { id: format!("plugin.{ID}"), params: json!({}), visible: true }];
    vectorcraft_brush::store(
        &mut d,
        &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
    appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
    let mut n = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (100.0, 50.0).into()), appearance);
    n.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { precise: true, background: Some([255, 255, 255, 255]), ..Default::default() };
    let _ = r.render(&d, 160, 100, Affine::IDENTITY, &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.view.is_none(), "a raster of the whole object");
    let image = kept.image.clone();
    let view = Affine::translate((4.0, 0.0));
    let unchanged = Renderer::new().render(&d, 160, 100, view, &opts).pixels;
    assert!(vectorcraft_plugins::registry::remove(ID), "the plug-in was installed");
    let pixels = r.render(&d, 160, 100, view, &opts).pixels;
    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "removing the brush art's plug-in filters the content again");
    assert!(pixels != unchanged, "the plug-in changes the brush art through the effect");
    assert!(pixels == Renderer::new().render(&d, 160, 100, view, &opts).pixels, "removing the plug-in draws as a new renderer does");
}

/// Symbol editing leaves out the original instance inside a group's whole-object raster.
#[test]
fn symbol_editing_filters_the_whole_object_raster_again_after_a_pan() {
    use vectorcraft_doc::{NodeKind, Symbol, SymbolEdit};

    let mut d = Document::new(100.0, 100.0);
    let white = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(200.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Stamp".into(), art: Arc::new(art.clone()) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    let id = instance.id;
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(white), Arc::new(instance)]);
    g.appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let mut opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0), &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
    let image = kept.image.clone();
    let layer = d.add_layer(Some("Stamp"));
    let copy = d.reid(&art);
    d.insert(Some(layer), 0, copy).unwrap();
    d.symbol_edit = Some(SymbolEdit {
        symbol: "Stamp".into(),
        layer,
        instance: Some(id),
        xf: Affine::IDENTITY,
        group: false,
        changed: false,
        back_isolation: None,
        back_layer: None,
    });
    opts.isolated = Some(layer);
    let pixels = r.render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "symbol editing filters the content again");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels, "symbol editing draws as a new renderer does");
}

/// Hiding or skipping template layers filters the whole-object raster of a layer with effects
/// that holds a template sublayer again after a pan by whole pixels.
#[test]
fn hiding_templates_filters_the_whole_object_raster_again_after_a_pan() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let mut square =
        |r: Rect, c: Color| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0)));
    let white = square(Rect::new(100.0, 100.0, 300.0, 250.0), Color::WHITE);
    let black = square(Rect::new(200.0, 100.0, 300.0, 250.0), Color::BLACK);
    let mut template = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(0));
    if let vectorcraft_doc::NodeKind::Layer { template: flag, children, .. } = &mut template.kind {
        *flag = true;
        children.push(black);
    }
    d.insert(Some(l), 0, Arc::unwrap_or_clone(white)).unwrap();
    d.insert(Some(l), 1, template).unwrap();
    d.node_mut(l).unwrap().appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), dim_templates: false, ..Default::default() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    for (left_out, what) in
        [(RenderOptions { hide_templates: true, ..opts.clone() }, "hiding"), (RenderOptions { skip_templates: true, ..opts.clone() }, "skipping")]
    {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(0.0), &opts);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
        let fresh = Renderer::new().render(&d, 1280, 800, view(40.0), &left_out).pixels;
        assert!(fresh != Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels, "the template shows through the effect");
        let pixels = r.render(&d, 1280, 800, view(40.0), &left_out).pixels;
        assert!(pixels == fresh, "{what} templates filters the content again");
    }
}

/// Show Images in Outline Mode filters the whole-object raster of a layer with Torn Edges and
/// an embedded image in a sublayer with Preview off again after a pan by whole pixels.
#[test]
fn outline_images_filters_the_whole_object_raster_again_after_a_pan() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};

    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let white = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let rgba = [255, 0, 0, 255].repeat(200 * 150);
    let png = crate::encode::png::encode(&rgba, 200, 150, &Default::default()).unwrap();
    d.images.insert("red".into(), ImageBlob::new("image/png", png));
    let im = ImageObject {
        key: "red".into(),
        width: 200,
        height: 150,
        xf: Affine::translate((100.0, 100.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(im))));
    let mut outlined = Node::layer(d.alloc_id(), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
    if let NodeKind::Layer { preview, children, .. } = &mut outlined.kind {
        *preview = false;
        children.push(image);
    }
    d.insert(Some(l), 0, white).unwrap();
    d.insert(Some(l), 1, outlined).unwrap();
    d.node_mut(l).unwrap().appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0), &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.pan.is_some(), "a raster of the whole object at a lower resolution");
    let image = kept.image.clone();
    let unchanged = Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels;
    d.setup.outline_images = true;
    let pixels = r.render(&d, 1280, 800, view(40.0), &opts).pixels;
    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "Show Images in Outline Mode filters the content again");
    assert!(pixels != unchanged, "Show Images in Outline Mode changes the image through the effect");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels, "Show Images in Outline Mode draws as a new renderer does");
}

#[test]
fn separations_preview_reuses_effects_beside_editing_guides() {
    use vectorcraft_doc::NodeKind;

    let mut d =
        doc_with(Rect::new(15.0, 15.0, 50.0, 50.0), Color::cmyk(1.0, 0.0, 0.0, 0.0), vec![("blur.radial", json!({"amount": 1, "quality": "draft"}))]);
    let mut guide = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(6.5, 5.5, 60.5, 55.5)), Appearance::default());
    if let NodeKind::Path { guide: flag, .. } = &mut guide.kind {
        *flag = true;
    }
    d.insert(Some(d.layers[0].id), 1, guide).unwrap();
    let proof = crate::proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let opts = RenderOptions {
        background: Some([255; 4]),
        guide: ([235, 0, 35], false),
        proof: Some(proof),
        color_single_plate: true,
        ..Default::default()
    };
    let mut renderer = Renderer::new();
    let first = renderer.render(&d, 80, 70, Affine::IDENTITY, &opts);
    let effect = renderer.pixel_fx.values().next().unwrap().image.clone();
    let second = renderer.render(&d, 80, 70, Affine::IDENTITY, &opts);
    assert_eq!(second.pixels, first.pixels);
    assert!(renderer.pixel_fx.values().any(|entry| Arc::ptr_eq(&entry.image, &effect)));
}

/// Separations Preview builds a 3D object, and evaluates a blend of 3D objects, once for the frames
/// that draw the same plates.
#[test]
fn separations_preview_keeps_3d_art_between_frames() {
    use vectorcraft_doc::NodeKind;

    let extrude = || vec![("threeD.extrude", json!({"depth": 10}))];
    let mut d = doc_with(Rect::new(10.0, 10.0, 25.0, 25.0), Color::cmyk(1.0, 0.0, 0.0, 0.0), extrude());
    let keys = [40.0, 60.0].map(|y| {
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10.0, y, 25.0, y + 10.0)),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        n.appearance.effects = extrude().into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
        Arc::new(n)
    });
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
    d.insert(Some(d.layers[0].id), 1, blend).unwrap();
    let proof = crate::proof::ProofSetup { separations: Some(vec!["Cyan".into(), "Magenta".into()]), ..Default::default() };
    let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
    let mut r = Renderer::new();
    let mut frame = || {
        let pixels = r.render(&d, 80, 90, Affine::IDENTITY, &opts).pixels;
        (pixels, r.stats.three_d_built, r.live.evaluated)
    };
    let (first, built, evaluated) = frame();
    assert!(built > 1 && evaluated > 0, "{built} solids built, {evaluated} blends evaluated");
    let (second, built_again, evaluated_again) = frame();
    assert!(first == second);
    assert_eq!(evaluated_again, evaluated, "the blend is kept");
    assert_eq!(built_again, 0, "no solid is built again");
}

/// A new guide color or style, or turning the Layer Options' screen look on or off, filters the
/// whole-object raster of a layer with effects that holds a guide and a sublayer with Preview
/// off again after a pan by whole pixels.
#[test]
fn guide_style_and_layer_options_filter_the_whole_object_raster_again_after_a_pan() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let mut square =
        |r: Rect, c: Color| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0)));
    let white = square(Rect::new(100.0, 100.0, 300.0, 250.0), Color::WHITE);
    let black = square(Rect::new(200.0, 100.0, 300.0, 250.0), Color::BLACK);
    let mut guide = Arc::unwrap_or_clone(square(Rect::new(150.0, 120.0, 290.0, 230.0), Color::BLACK));
    if let vectorcraft_doc::NodeKind::Path { guide: flag, .. } = &mut guide.kind {
        *flag = true;
    }
    let mut outlined = Node::layer(d.alloc_id(), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
    if let vectorcraft_doc::NodeKind::Layer { preview, children, .. } = &mut outlined.kind {
        *preview = false;
        children.push(black);
    }
    d.insert(Some(l), 0, Arc::unwrap_or_clone(white)).unwrap();
    d.insert(Some(l), 1, outlined).unwrap();
    d.insert(Some(l), 2, guide).unwrap();
    d.node_mut(l).unwrap().appearance.effects =
        vec![Effect { id: "blur.radial".into(), params: json!({"amount": 1, "quality": "draft"}), visible: true }];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), guide: ([0, 200, 255], false), ..Default::default() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let changes = [
        (RenderOptions { guide: ([255, 0, 0], false), ..opts.clone() }, "a new guide color"),
        (RenderOptions { guide: ([0, 200, 255], true), ..opts.clone() }, "dotted guides"),
        (RenderOptions { dim_templates: false, ..opts.clone() }, "Layer Options turned off"),
    ];
    let unchanged = Renderer::new().render(&d, 1280, 800, view(40.0), &opts).pixels;
    for (changed, what) in changes {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(0.0), &opts);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
        let fresh = Renderer::new().render(&d, 1280, 800, view(40.0), &changed).pixels;
        assert!(fresh != unchanged, "{what} changes the effect's pixels");
        let pixels = r.render(&d, 1280, 800, view(40.0), &changed).pixels;
        assert!(pixels == fresh, "{what} filters the content again");
    }
}

/// Switching the render mode ([`crate::RenderOptions::precise`]) filters the whole-object raster
/// again after a pan by whole pixels.
#[test]
fn render_mode_filters_the_whole_object_raster_again_after_a_pan() {
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { precise: false, background: Some([255, 255, 255, 255]), ..Default::default() };
    let precise = RenderOptions { precise: true, ..opts.clone() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view(0.0), &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.pan.is_some(), "a raster of the whole object at a lower resolution");
    let image = kept.image.clone();
    let pixels = r.render(&d, 1280, 800, view(40.0), &precise).pixels;
    assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "the precise render mode filters the content again");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view(40.0), &precise).pixels, "in the precise render mode");
}

/// Art and Type edge smoothing share a coverage threshold, but Type snaps glyphs to the pixel
/// grid: switching between them filters the whole-object raster of a group with type again after
/// a pan by whole pixels.
#[test]
fn anti_aliasing_mode_filters_the_whole_object_text_raster_again_after_a_pan() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let mut d = Document::new(100.0, 100.0);
    let white = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 20.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(270.013, 180.017), "Hm", style))));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(white), Arc::new(text)]);
    group.appearance.effects = vec![Effect { id: "blur.radial".into(), params: json!({"amount": 1, "quality": "draft"}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let art = RenderOptions { background: Some([255, 255, 255, 255]), anti_alias: crate::AntiAlias::Art, ..Default::default() };
    let snapped = RenderOptions { anti_alias: crate::AntiAlias::Type, ..art.clone() };
    let view = |dx: f64| Affine::translate((640.0 + dx, 400.0)) * Affine::scale(64.0) * Affine::translate((-280.0, -175.0));
    with_fonts_unchanged(|| {
        let unchanged = Renderer::new().render(&d, 1280, 800, view(40.0), &art).pixels;
        let fresh = Renderer::new().render(&d, 1280, 800, view(40.0), &snapped).pixels;
        assert!(fresh != unchanged, "Art and Type anti-aliasing draw different text pixels");
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(0.0), &art);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.k < 1.0 && kept.view.is_none(), "a raster of the whole object at a lower resolution");
        let pixels = r.render(&d, 1280, 800, view(40.0), &snapped).pixels;
        assert!(pixels == fresh, "changing anti-aliasing mode filters the text again after a whole-pixel pan");
    });
}

/// A pan by part of a pixel draws the kept whole-object raster of a group with type resampled,
/// between the frames of the whole-pixel pans on either side.
#[test]
fn a_pan_by_part_of_a_pixel_draws_the_whole_object_text_raster_resampled() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let mut d = Document::new(100.0, 100.0);
    let white = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 20.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(270.013, 180.017), "Hm", style))));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(white), Arc::new(text)]);
    group.appearance.effects = vec![Effect { id: "blur.radial".into(), params: json!({"amount": 1, "quality": "draft"}), visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), anti_alias: crate::AntiAlias::Type, image_mips: true, ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((640.0 + dx, 400.0 + dy)) * Affine::scale(64.0) * Affine::translate((-280.0, -175.0));
    with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view(0.0, 0.0), &opts);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.k < 1.0 && kept.pan.is_some(), "a raster of the whole object at a lower resolution");
        let image = kept.image.clone();
        let pixels = r.render(&d, 1280, 800, view(0.5, 0.0), &opts).pixels;
        assert!(r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "a pan by part of a pixel draws the kept raster");
        let whole = whole_pans_around(&mut r, &d, (1280, 800), view, (0.5, 0.0), &opts);
        let (over, most) = outside_nearby_range(&pixels, &whole.iter().map(Vec::as_slice).collect::<Vec<_>>(), 1280, 1, 2);
        assert_eq!(over, 0, "channel values outside the range the whole-pixel pans around draw, up to {most}");
    });
}

/// A whole-object raster gives way to its view copy when the cache budget cannot hold both.
/// The same view draws the copy again without filtering the content.
#[test]
fn a_lower_resolution_whole_raster_keeps_its_view_copy_under_the_cache_budget() {
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view, &opts);
    let _ = r.render(&d, 1280, 800, view, &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.pan.is_some() && kept.k < 1.0, "the whole-object raster is kept at a lower resolution");
    let copy = kept.shown.as_ref().unwrap().1.clone();
    let budget = kept.bytes() - super::entries::raster_bytes(&kept.image);
    r.trim_fx_rasters(budget);
    assert_eq!(r.pixel_fx.len(), 1);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.view.is_some() && kept.pan.is_none() && kept.shown.is_none(), "the entry holds only its view copy");
    assert_eq!(kept.k, 1.0);
    assert!(Arc::ptr_eq(&kept.image, &copy), "the copy replaces the whole-object raster");
    let pixels = r.render(&d, 1280, 800, view, &opts).pixels;
    assert!(Arc::ptr_eq(&r.pixel_fx.values().next().unwrap().image, &copy), "the same view draws the copy without filtering again");
    assert!(pixels == Renderer::new().render(&d, 1280, 800, view, &opts).pixels, "the copy draws the same pixels as a new renderer");
}

/// A 60 × 60 pt page with `word` in black 33 pt type from `at`, with `effects` on the type object,
/// or when `grouped`, on a group of the type and a square in each of two opposite page corners: an
/// image that Rasterize makes of the group covers the page from its corner.
fn type_page(at: Point, word: &str, grouped: bool, effects: &[(&str, serde_json::Value)]) -> Document {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let mut d = Document::new(60.0, 60.0);
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(at, word, style))));
    if grouped {
        let mut members = vec![Arc::new(art)];
        for corner in [0.0, 59.0] {
            let square = shapes::rectangle(Rect::new(corner, corner, corner + 1.0, corner + 1.0));
            members.push(Arc::new(Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))));
        }
        art = Node::group(d.alloc_id(), members);
    }
    art.appearance.effects = effects.iter().map(|(id, p)| Effect { id: (*id).into(), params: p.clone(), visible: true }).collect();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, art).unwrap();
    d
}

/// The options of a transparent page drawn once per pixel, with `anti_alias`.
fn page_options(anti_alias: crate::AntiAlias) -> RenderOptions {
    RenderOptions { background: None, artboards: false, supersample: false, anti_alias, ..Default::default() }
}

/// The most that a channel of `a` is off the same one of `b`.
fn most_off(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
}

/// A Rasterize effect of one pixel per point with the edge smoothing `anti_alias`.
fn point_pixels(anti_alias: &str, clipping_mask: bool) -> (&'static str, serde_json::Value) {
    ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": anti_alias, "clippingMask": clipping_mask}))
}

/// Feather, Inner Glow and Create Clipping Mask clip type that is drawn on whole pixels to the
/// letters as drawn: a letter between pixels gives the pixels of the same letter at the whole pixel
/// it is drawn on. That holds for type on the frame's pixels and on those of a Rasterize image.
#[test]
fn effects_clip_type_on_whole_pixels_to_the_letters_as_drawn() {
    let _fonts = fonts_steady();
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let feather = ("stylize.feather", json!({"radius": 2}));
    let cases = [
        ("Feather on type", false, 1.0, vec![feather.clone()]),
        ("Feather on a group", true, 1.0, vec![feather.clone()]),
        ("Inner Glow on type", false, 1.0, vec![glow.clone()]),
        ("Inner Glow on a group", true, 1.0, vec![glow.clone()]),
        ("Create Clipping Mask", true, 8.0, vec![point_pixels("type", true)]),
        ("Feather after Rasterize", true, 8.0, vec![point_pixels("type", false), feather]),
        ("Inner Glow after Rasterize", true, 8.0, vec![point_pixels("type", false), glow]),
    ];
    for (name, grouped, scale, effects) in cases {
        let side = (60.0 * scale) as u32;
        // The image has its own edge smoothing, whatever the frame draws with.
        let anti_alias = if scale > 1.0 { crate::AntiAlias::Art } else { crate::AntiAlias::Type };
        let draw = |x: f64, y: f64| {
            let d = type_page(Point::new(x, y), "H", grouped, &effects);
            Renderer::new().render(&d, side, side, Affine::scale(scale), &page_options(anti_alias)).pixels
        };
        let (between, whole, next) = with_fonts_unchanged(|| (draw(10.37, 40.61), draw(10.0, 41.0), draw(11.0, 41.0)));
        assert!(most_off(&whole, &next) > 100, "{name}: the letter shows");
        let off = most_off(&between, &whole);
        assert!(off <= 4, "{name}: a pixel is {off} levels off that of the letter as drawn");
    }
}

/// An inline symbol that widens moves the letter after it, and Feather clips to the moved letter in
/// a renderer that drew the narrow one: the art it clips to is made again with the symbol.
#[test]
fn feather_follows_type_on_whole_pixels_when_an_inline_symbol_widens() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    let mut d = Document::new(120.0, 80.0);
    let bar = |id, width| {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, width, 8.0));
        Arc::new(Node::path(id, path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let id = d.alloc_id();
    d.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: bar(id, 6.0) });

    let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut t = TextObject::point(Point::new(15.37, 50.61), "H", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("Bar"), style.clone()));
    t.runs.push(TextRun::new("H", style));
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    text.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
    d.insert(Some(d.layers[0].id), 0, text).unwrap();

    let mut wider = d.clone();
    wider.symbols[0].art = bar(id, 38.0);
    let opts = page_options(crate::AntiAlias::Type);
    let draw = |r: &mut Renderer, doc: &Document| r.render(doc, 120, 80, Affine::IDENTITY, &opts).pixels;
    let (before, after, fresh) = with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        (draw(&mut r, &d), draw(&mut r, &wider), draw(&mut Renderer::new(), &wider))
    });
    assert!(before.iter().any(|v| *v > 0), "the original type shows");
    assert!(before != fresh, "the wider symbol moves the letter after it");
    assert!(after == fresh, "the kept renderer clips Feather to the same letters as a new renderer");
}

/// A Rasterize image that draws type where it lies clips it there, also in a frame that puts type
/// on whole pixels.
#[test]
fn a_rasterize_image_with_type_between_pixels_clips_it_there() {
    let _fonts = fonts_steady();
    let d = type_page(Point::new(10.37, 40.61), "H", true, &[point_pixels("art", true)]);
    let draw = |anti_alias| Renderer::new().render(&d, 480, 480, Affine::scale(8.0), &page_options(anti_alias)).pixels;
    let (art, snapped) = with_fonts_unchanged(|| (draw(crate::AntiAlias::Art), draw(crate::AntiAlias::Type)));
    let row_bytes = 480 * 4;
    assert!(art[160 * row_bytes..320 * row_bytes].iter().any(|v| *v > 0), "the letter shows");
    let off = most_off(&art, &snapped);
    assert!(off <= 1, "a pixel is {off} levels off");
}

/// Effects after a Rasterize image over its limits clip type where the frame's resolution draws it,
/// both without bands and when the image takes too many bands: the image's own grid draws nothing.
#[test]
fn effects_after_a_rasterize_image_over_its_limits_clip_type_as_the_frame_draws_it() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};

    let _fonts = fonts_steady();
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    for effect in [glow, ("stylize.feather", json!({"radius": 2}))] {
        for rasterize_bands in [false, true] {
            let opts = RenderOptions { rasterize_bands, ..page_options(crate::AntiAlias::Art) };
            let draw = |smoothing: &str| {
                let d = type_page(Point::new(10.37, 40.61), "H", true, &[point_pixels(smoothing, false), effect.clone()]);
                let from_frame = RASTERIZED_FROM_FRAME.get();
                let pixels = Renderer::new().render(&d, 480, 480, Affine::scale(8.0), &opts).pixels;
                (pixels, RASTERIZED_FROM_FRAME.get() - from_frame)
            };
            let ((native, on_grid), (snapped, over), (plain, _)) = with_fonts_unchanged(|| {
                let on_grid = draw("type");
                let budget = RASTERIZE_BUDGET.replace(50.0);
                let over = (draw("type"), draw("art"));
                RASTERIZE_BUDGET.set(budget);
                (on_grid, over.0, over.1)
            });
            assert_eq!(on_grid, 0, "{}: an image within its limits has its own grid", effect.0);
            assert!(over > 0, "{} with bands {rasterize_bands}: the image falls back to the frame's resolution", effect.0);
            assert!(most_off(&native, &snapped) > 40, "{}: the image's own grid gives different pixels than the frame's resolution", effect.0);
            let row_bytes = 480 * 4;
            assert!(snapped[160 * row_bytes..320 * row_bytes].iter().any(|v| *v > 0), "{}: the letter shows", effect.0);
            let off = most_off(&snapped, &plain);
            assert!(off <= 1, "{} with bands {rasterize_bands}: a pixel is {off} levels off", effect.0);
        }
    }
}

/// Inner Glow over filtered type whose raster is made at a lower resolution to fit its budget ends
/// at the baseline that the raster's pixels put the letter on, also when the kept raster draws.
#[test]
fn inner_glow_clips_filtered_type_to_the_reduced_grid() {
    use super::pixels::PIXEL_CONTENT_BUDGET;

    let _fonts = fonts_steady();
    let effects =
        [("sharpen.unsharpMask", json!({})), ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}))];
    let baseline = 40.61_f64;
    let d = type_page(Point::new(10.37, baseline), "H", false, &effects);
    let opts = page_options(crate::AntiAlias::Type);
    let mut apart = 0;
    for step in 0..12 {
        let budget = 14.0 + 4.0 * f64::from(step);
        let (first, second, source) = with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            let whole = PIXEL_CONTENT_BUDGET.replace(budget);
            let first = r.render(&d, 60, 60, Affine::IDENTITY, &opts).pixels;
            let source = r.pixel_fx.values().find_map(|e| e.drawn);
            let second = r.render(&d, 60, 60, Affine::IDENTITY, &opts).pixels;
            PIXEL_CONTENT_BUDGET.set(whole);
            (first, second, source)
        });
        let (view, _) = source.unwrap();
        let drawn = (view.inverse() * Point::new(0.0, (view * Point::new(0.0, baseline)).y.round())).y;
        let red = |row: &[u8; 240]| row.as_chunks::<4>().0.iter().any(|p| p[0] > p[1].saturating_add(8));
        let end = first.as_chunks::<240>().0.iter().rposition(red).unwrap() + 1;
        assert!((end as f64 - drawn).abs() < 1.3, "with {budget} pixels the glow ends at {end}, the letter at {drawn}");
        assert!(first == second, "with {budget} pixels the kept raster gives the same glow");
        apart += usize::from((drawn - baseline.round()).abs() > 1.5);
    }
    assert!(apart > 0, "a raster puts the letter on another baseline than the frame's pixels do");
}

/// Create Clipping Mask of a Rasterize after Feather clips to the letter where the raster that
/// Feather made at a lower resolution put it, not where the pixels of the image would.
#[test]
fn a_clipping_mask_after_feather_clips_to_the_letter_that_feather_drew() {
    use super::pixels::PIXEL_CONTENT_BUDGET;

    let _fonts = fonts_steady();
    let baseline = 40.61_f64;
    let d = type_page(Point::new(10.37, baseline), "H", false, &[("stylize.feather", json!({"radius": 2})), point_pixels("type", true)]);
    let opts = page_options(crate::AntiAlias::Art);
    let budget = PIXEL_CONTENT_BUDGET.replace(30.0);
    let (first, second, source) = with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let first = r.render(&d, 60, 60, Affine::IDENTITY, &opts).pixels;
        let source = r.pixel_fx.values().find_map(|e| e.drawn);
        (first, r.render(&d, 60, 60, Affine::IDENTITY, &opts).pixels, source)
    });
    PIXEL_CONTENT_BUDGET.set(budget);
    let (view, anti_alias) = source.unwrap();
    assert_eq!(anti_alias, crate::AntiAlias::Type, "the image puts its type on whole pixels");
    assert!(view.as_coeffs()[0] < 0.9, "Feather draws the letter on larger pixels than the image's");
    assert!(first.iter().any(|v| *v > 0), "the letter shows");
    assert!(first == second, "the kept raster gives the same pixels");
}

/// Create Clipping Mask after Feather leaves the letters down to the baseline that Feather's
/// lower-resolution raster put them on. The image's own pixels move the baseline by half a pixel at
/// most, so a mask that followed them, or the letters between pixels, would clear the rows below.
/// The view shows a few rows around the baseline, which fit the budget at full resolution.
#[test]
fn a_clipping_mask_after_feather_leaves_the_letters_down_to_the_baseline_that_feather_drew() {
    use super::pixels::PIXEL_CONTENT_BUDGET;

    let _fonts = fonts_steady();
    let effects = [("stylize.feather", json!({"radius": 2})), point_pixels("type", true)];
    let d = type_page(Point::new(10.37, 40.45), &"H".repeat(24), false, &effects);
    let opts = page_options(crate::AntiAlias::Art);
    let mut below = 0;
    for step in 0..24 {
        let budget = 400.0 + 15.0 * f64::from(step);
        let (pixels, regions) = with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            let whole = PIXEL_CONTENT_BUDGET.replace(budget);
            let pixels = r.render(&d, 24, 4, Affine::translate((-20.0, -40.0)), &opts).pixels;
            PIXEL_CONTENT_BUDGET.set(whole);
            let made = r.snapped_clips.used_in(r.stamp);
            let regions: Vec<Rect> = made.filter_map(|(_, region, ..)| Some(craft_geom::Shape::bounding_box(&region.as_ref()?.0))).collect();
            (pixels, regions)
        });
        // An H stands on its baseline, so the region ends there.
        let [region] = regions[..] else { panic!("with {budget} pixels both effects clip to one region: {regions:?}") };
        if region.y1 < 42.05 {
            continue;
        }
        below += 1;
        // The row from 41 to 42 lies below 40.95, the lowest baseline on the image's own pixels.
        let row = &pixels.as_chunks::<96>().0[1];
        assert!(row.iter().any(|v| *v > 0), "with {budget} pixels the mask clears letters that end at {}", region.y1);
    }
    assert!(below > 0, "a raster of Feather puts the letters more than a pixel lower");
}

/// A Drop Shadow after the clipping mask draws the Rasterize image first, and the art then draws the
/// image kept for it, without Feather. The mask still leaves the letters down to the baseline that
/// Feather's lower-resolution raster put them on.
#[test]
fn a_clipping_mask_after_feather_clips_the_kept_image_under_a_shadow_as_the_first_draw() {
    use super::pixels::PIXEL_CONTENT_BUDGET;

    let _fonts = fonts_steady();
    // The shadow is above the baseline, and its blue tells it from the black letters.
    let shadow = ("stylize.dropShadow", json!({"x": 0, "y": -2, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"}));
    let effects = [("stylize.feather", json!({"radius": 2})), point_pixels("type", true), shadow];
    let d = type_page(Point::new(10.37, 40.45), &"H".repeat(24), false, &effects);
    let opts = page_options(crate::AntiAlias::Art);
    let mut below = 0;
    for step in 0..24 {
        let budget = 400.0 + 15.0 * f64::from(step);
        let (pixels, ends) = with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            let whole = PIXEL_CONTENT_BUDGET.replace(budget);
            let pixels = r.render(&d, 24, 4, Affine::translate((-20.0, -40.0)), &opts).pixels;
            PIXEL_CONTENT_BUDGET.set(whole);
            let made = r.snapped_clips.used_in(r.stamp);
            let ends: Vec<f64> = made.filter_map(|(_, region, ..)| Some(craft_geom::Shape::bounding_box(&region.as_ref()?.0).y1)).collect();
            (pixels, ends)
        });
        // An H stands on its baseline, so the lowest region ends where Feather put the letters.
        let end = ends.iter().copied().reduce(f64::max).expect("Feather clips to the letters");
        if end < 42.05 {
            continue;
        }
        below += 1;
        // The row from 41 to 42 lies below 40.95, the lowest baseline on the image's own pixels.
        let row = &pixels.as_chunks::<96>().0[1];
        assert!(row.as_chunks::<4>().0.iter().any(|p| p[3] > p[2]), "with {budget} pixels the mask clears letters that end at {end}");
    }
    assert!(below > 0, "a raster of Feather puts the letters more than a pixel lower");
}

/// Type that is drawn on whole pixels moves against its letters and its anchor as the view pans by
/// part of a pixel: its shadow and its filtered content are made again there, as a new renderer
/// makes them. A pan by whole pixels draws the kept ones.
#[test]
fn effects_on_type_on_whole_pixels_follow_a_pan_by_part_of_a_pixel() {
    let _fonts = fonts_steady();
    let opts = page_options(crate::AntiAlias::Type);
    let effects = [
        ("stylize.dropShadow", json!({"x": 3, "y": 3, "blur": 1, "opacity": 100})),
        ("stylize.feather", json!({"radius": 2})),
        ("blur.gaussian", json!({"radius": 1})),
    ];
    let dragged = RenderOptions { interacting: true, ..opts.clone() };
    let view = |dx: f64, dy: f64| Affine::translate((dx, dy));
    for effect in effects {
        let name = effect.0;
        let d = type_page(Point::new(4.2, 40.3), "HI", false, &[effect]);
        for step in 1..10 {
            let part = f64::from(step) / 10.0;
            let (still, moving) = with_fonts_unchanged(|| {
                let mut kept = Renderer::new();
                let _ = kept.render(&d, 60, 60, view(0.0, 0.0), &opts);
                let still = kept.render(&d, 60, 60, view(part, part), &opts).pixels;
                let _ = kept.render(&d, 60, 60, view(0.0, 0.0), &dragged);
                let moving = kept.render(&d, 60, 60, view(part, part), &dragged).pixels;
                let fresh = Renderer::new().render(&d, 60, 60, view(part, part), &opts).pixels;
                (most_off(&still, &fresh), most_off(&moving, &fresh))
            });
            assert!(still <= 1, "{name}: a pixel is {still} levels off after a pan by {part}");
            assert!(moving <= 1, "{name}: a pixel is {moving} levels off after a pan by {part} while the view moves");
        }
        let (made, before, after, off) = with_fonts_unchanged(|| {
            let images = |r: &Renderer| r.pixel_fx.values().map(|e| e.image.clone()).collect::<Vec<_>>();
            let mut kept = Renderer::new();
            let _ = kept.render(&d, 60, 60, view(0.4, 0.4), &opts);
            let (before, silhouettes) = (images(&kept), super::renderer::silhouettes());
            let panned = kept.render(&d, 60, 60, view(3.4, 2.4), &opts).pixels;
            let made = super::renderer::silhouettes() - silhouettes;
            let fresh = Renderer::new().render(&d, 60, 60, view(3.4, 2.4), &opts).pixels;
            (made, before, images(&kept), most_off(&panned, &fresh))
        });
        assert_eq!(made, 0, "{name}: a pan by whole pixels makes no silhouette");
        assert_eq!(after.len(), before.len(), "{name}: a pan by whole pixels adds no raster");
        for image in &after {
            assert!(before.iter().any(|kept| Arc::ptr_eq(kept, image)), "{name}: a pan by whole pixels filters nothing again");
        }
        assert!(off <= 1, "{name}: a pixel is {off} levels off after a pan by whole pixels");
    }
}

/// Type that is not put on whole pixels keeps its shadow through a pan by part of a pixel.
#[test]
fn a_shadow_of_type_between_pixels_is_kept_through_a_pan_by_part_of_a_pixel() {
    let _fonts = fonts_steady();
    let d = type_page(Point::new(4.2, 40.3), "HI", false, &[("stylize.dropShadow", json!({"x": 3, "y": 3, "blur": 1}))]);
    let opts = page_options(crate::AntiAlias::Art);
    let made = with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let _ = r.render(&d, 60, 60, Affine::IDENTITY, &opts);
        let before = super::renderer::silhouettes();
        let _ = r.render(&d, 60, 60, Affine::translate((0.4, 0.4)), &opts);
        super::renderer::silhouettes() - before
    });
    assert_eq!(made, 0, "the kept shadow draws again");
}

/// A page `size` large with a black square of side 200 from `from`, clipped by type `clip` in a clip
/// group. With `effects`, the clip group is in a group that has them.
fn type_clip_page(size: (f64, f64), clip: vectorcraft_doc::text::TextObject, from: Point, effects: &[(&str, serde_json::Value)]) -> Document {
    use vectorcraft_doc::NodeKind;

    let mut d = Document::new(size.0, size.1);
    let clip = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(clip))));
    let square = shapes::rectangle(Rect::from_origin_size(from, (200.0, 200.0)));
    let shown = Arc::new(Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let mut art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip, shown], clip: true });
    if !effects.is_empty() {
        art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        art.appearance.effects = effects.iter().map(|(id, p)| Effect { id: (*id).into(), params: p.clone(), visible: true }).collect();
    }
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    d
}

/// A clip group whose clipping path is type drawn on whole pixels clips to the letters as drawn: a
/// letter between pixels gives the pixels of the same letter at the whole pixel it is drawn on. So
/// do the effects of a group around the clip group.
#[test]
fn a_clipping_path_of_type_on_whole_pixels_clips_to_the_letters_as_drawn() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let cases = [
        ("no fill", Paint::None, vec![]),
        ("a fill", Paint::solid(Color::rgb(1.0, 0.0, 0.0)), vec![]),
        ("Feather around it", Paint::None, vec![("stylize.feather", json!({"radius": 2}))]),
        ("Inner Glow around it", Paint::None, vec![glow]),
    ];
    let opts = page_options(crate::AntiAlias::Type);
    for (name, fill, effects) in cases {
        let draw = |x: f64, y: f64| {
            let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: fill.clone(), ..Default::default() };
            let d = type_clip_page((60.0, 60.0), TextObject::point(Point::new(x, y), "H", style), Point::new(20.0, 0.0), &effects);
            Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &opts).pixels
        };
        let (between, whole, next) = with_fonts_unchanged(|| (draw(10.37, 40.61), draw(10.0, 41.0), draw(11.0, 41.0)));
        assert!(most_off(&whole, &next) > 40, "{name}: the letter shows");
        let off = most_off(&between, &whole);
        assert!(off <= 4, "{name}: a pixel is {off} levels off that of the letter as drawn");
    }
}

/// A clipping path of type on whole pixels keeps its region at the same view and follows both
/// whole-pixel and fractional-pixel pans.
#[test]
fn a_clipping_path_of_type_on_whole_pixels_follows_a_pan() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::None, ..Default::default() };
    let clip = TextObject::point(Point::new(10.5, 40.61), "H", style);
    let d = type_clip_page((60.0, 60.0), clip, Point::ZERO, &[]);
    let opts = page_options(crate::AntiAlias::Type);
    let draw = |r: &mut Renderer, offset| r.render(&d, 60, 60, Affine::translate(offset), &opts).pixels;
    let region = |r: &Renderer| r.snapped_clips.used_in(r.stamp).find_map(|(_, region, ..)| region.clone()).unwrap();
    with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let start = (0.0, 0.0);
        let _ = draw(&mut r, start);
        let first = region(&r);
        let _ = draw(&mut r, start);
        assert!(Arc::ptr_eq(&first, &region(&r)), "the same view keeps the clipping region");

        // The whole-pixel pan takes the glyph origin from x = 10.5 to x = -0.5.
        let whole = (-11.0, -2.0);
        let panned = draw(&mut r, whole);
        assert!(panned == draw(&mut Renderer::new(), whole), "a whole-pixel pan matches a fresh renderer");

        let part = (-10.75, -1.75);
        assert!(draw(&mut r, part) == draw(&mut Renderer::new(), part), "a fractional-pixel pan matches a fresh renderer");
    });
}

/// Type with an inline symbol that is wider than when the type was last laid out clips to the
/// letters where they are drawn, after the wide symbol: as a clipping path and under Feather, level
/// and turned, with each edge smoothing, and in a renderer that drew the narrow symbol.
#[test]
fn type_clips_to_the_letters_after_an_inline_symbol_that_widened() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    let bar = |id, width| {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, width, 8.0));
        Arc::new(Node::path(id, path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    for (clips, turn) in [(true, 0.0), (true, 0.1), (false, 0.0), (false, 0.1)] {
        let mut t = TextObject::point(Point::new(15.37, 50.61), "H", style.clone());
        t.runs.push(TextRun::inline(InlineArt::new("Bar"), style.clone()));
        t.runs.push(TextRun::new("H", style.clone()));
        t.xf *= Affine::rotate(turn);
        let mut narrow = if clips {
            type_clip_page((120.0, 80.0), t, Point::ZERO, &[])
        } else {
            let mut d = Document::new(120.0, 80.0);
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            text.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
            d.insert(Some(d.layers[0].id), 0, text).unwrap();
            d
        };
        let id = narrow.alloc_id();
        narrow.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: bar(id, 6.0) });
        assert_eq!(narrow.resolve_inline_art().len(), 1, "the type is laid out around the narrow symbol");
        let mut wide = narrow.clone();
        wide.symbols[0].art = bar(id, 38.0);
        let mut laid_out = wide.clone();
        assert_eq!(laid_out.resolve_inline_art().len(), 1, "the wide symbol changes the layout");

        for anti_alias in [crate::AntiAlias::Art, crate::AntiAlias::Type] {
            let opts = page_options(anti_alias);
            let draw = |r: &mut Renderer, d: &Document| r.render(d, 120, 80, Affine::IDENTITY, &opts).pixels;
            let (before, kept, fresh, expected) = with_fonts_unchanged(|| {
                let mut r = Renderer::new();
                let before = draw(&mut r, &narrow);
                (before, draw(&mut r, &wide), draw(&mut Renderer::new(), &wide), draw(&mut Renderer::new(), &laid_out))
            });
            let case = format!("clipping path {clips}, turned {turn}, {anti_alias:?}");
            assert!(most_off(&before, &expected) > 40, "{case}: the letter after the symbol moves");
            let (fresh, kept) = (most_off(&fresh, &expected), most_off(&kept, &expected));
            assert!(fresh <= 1, "{case}: a pixel is {fresh} levels off");
            assert!(kept <= 1, "{case}: a pixel is {kept} levels off in a renderer that drew the narrow symbol");
        }
    }
}

/// Inner Glow after a Rasterize clips to the letters where a filter drew them at a lower resolution
/// before it. The drop shadow is drawn first and makes the image that Inner Glow is then drawn over.
#[test]
fn inner_glow_over_a_kept_image_clips_to_the_letters_that_a_filter_drew() {
    use super::pixels::PIXEL_CONTENT_BUDGET;

    let _fonts = fonts_steady();
    let effects = [
        ("sharpen.unsharpMask", json!({})),
        point_pixels("type", false),
        ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3})),
        ("stylize.dropShadow", json!({"x": 3, "y": 3, "blur": 1, "opacity": 100})),
    ];
    let d = type_page(Point::new(10.37, 40.61), "H", false, &effects);
    let (pixels, regions) = with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let budget = PIXEL_CONTENT_BUDGET.replace(30.0);
        let pixels = r.render(&d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels;
        PIXEL_CONTENT_BUDGET.set(budget);
        let regions: Vec<Rect> =
            r.snapped_clips.used_in(r.stamp).filter_map(|(_, region, ..)| Some(craft_geom::Shape::bounding_box(&region.as_ref()?.0))).collect();
        (pixels, regions)
    });
    let [region] = regions[..] else { panic!("Inner Glow clips to the letters on one grid, under the shadow and over it: {regions:?}") };
    // An H stands on its baseline, so the region and the glow end there.
    let red = |row: &[u8; 240]| row.as_chunks::<4>().0.iter().any(|p| p[0] > p[1].saturating_add(8));
    let end = pixels.as_chunks::<240>().0.iter().rposition(red).unwrap() + 1;
    assert!((end as f64 - region.y1).abs() < 1.3, "the glow ends at {end}, the letter at {}", region.y1);
}

/// The right edge of the bar at `x` in [`barred_group`].
fn bar_end(x: f64) -> f64 {
    x + 9.0 + 1.0 / 6.0
}

/// A 60 × 60 pt page with a group that Rasterize makes an image of with one pixel per point and type
/// on whole pixels. It holds a square of 1 pt in the page corner, where the image starts, and at `x`
/// on the baseline 40 the character "▬", a bar as wide as its advance of 0.304 em ([`bar_end`]).
fn barred_group(x: f64) -> Document {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let mut d = Document::new(60.0, 60.0);
    let size = bar_end(0.0) / 0.304;
    let style = CharStyle { font_family: "Source Sans 3".into(), size, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut t = TextObject::point(Point::new(x, 40.0), "\u{25ac}", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    let bar = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let square = shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
    let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(bar), Arc::new(square)]);
    let (id, params) = point_pixels("type", false);
    group.appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    d
}

/// A Rasterize image takes one more column of pixels when a letter that ends a third of a pixel
/// before its edge moves out by half a pixel, and the page shows that column. An image whose letter
/// stays inside keeps its size.
#[test]
fn a_rasterize_image_has_room_for_the_letters_it_moves_to_whole_pixels() {
    let _fonts = fonts_steady();
    // At 10.5 the bar ends at 19 2/3. It is drawn at 11, up to 20 1/6. At 10.25 and at 10 it is drawn
    // at 10, up to 19 1/6.
    for (x, right) in [(10.5, bar_end(10.5) + 1.0), (10.25, bar_end(10.25)), (10.0, bar_end(10.0))] {
        let d = barred_group(x);
        let (image, pixels) = with_fonts_unchanged(|| {
            let image = super::predicates::rasterize_bounds(&d.symbol_boxes(), &d.layers[0].children().unwrap()[0]).unwrap();
            (image, Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels)
        });
        assert_eq!(image.origin(), Point::ZERO, "at {x} the image starts at the page corner");
        assert!((image.x1 - right).abs() < 1e-3, "at {x} the image reaches {}, not {right}", image.x1);
        // Row 32 lies inside the bar, which covers 5.9 to 9.3 pt above the baseline.
        let row = &pixels.as_chunks::<4>().0[32 * 60..33 * 60];
        let end = if x < 10.5 { 19 } else { 20 };
        assert_eq!(row[end - 1][3], 255, "at {x} the bar covers the last whole column");
        assert!(row[end][3].abs_diff(43) <= 4, "at {x} the bar covers a sixth of column {end}: {}", row[end][3]);
        assert_eq!(row[end + 1][3], 0, "at {x} nothing is drawn past the bar");
    }
}

/// The image has the room for a letter in the art of a symbol, and none for one in a template layer
/// that the frame leaves out.
#[test]
fn a_rasterize_image_has_room_for_letters_in_symbols_and_not_for_hidden_templates() {
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    let mut d = barred_group(10.5);
    let group = Arc::clone(&d.layers[0].children().unwrap()[0]);
    let members = group.children().unwrap();
    let (bar, square) = (Arc::clone(&members[0]), Arc::clone(&members[1]));
    d.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: Arc::clone(&bar) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Bar".into(), xf: Affine::IDENTITY });
    let mut placed = (*group).clone();
    placed.children_mut().unwrap()[0] = Arc::new(instance);
    // A layer with the same effect holds the square and a template layer with the bar.
    let mut template = Node::new(d.alloc_id(), d.layers[0].kind.clone());
    if let NodeKind::Layer { children, template: is_template, .. } = &mut template.kind {
        (*children, *is_template) = (vec![bar], true);
    }
    let mut layer = Node::new(d.alloc_id(), d.layers[0].kind.clone());
    *layer.children_mut().unwrap() = vec![square, Arc::new(template)];
    layer.appearance.effects = group.appearance.effects.clone();

    let boxes = d.symbol_boxes();
    let b = Rect::new(0.0, 0.0, bar_end(10.5), 50.0);
    let ends = with_fonts_unchanged(|| {
        let in_symbol = super::predicates::rasterize_bounds(&boxes, &placed).unwrap().x1;
        let room = |hidden: bool| super::effects::with_letters_room(&boxes, &layer, b, &|n| hidden && n.is_template()).x1;
        [("a symbol", in_symbol, 1.0), ("a template layer", room(false), 1.0), ("a hidden template layer", room(true), 0.0)]
    });
    for (place, end, room) in ends {
        let right = bar_end(10.5) + room;
        assert!((end - right).abs() < 1e-3, "with the bar in {place} the image reaches {end}, not {right}");
    }
}

#[test]
fn the_output_image_grid_omits_guides_and_template_layers() {
    use vectorcraft_doc::NodeKind;

    let _fonts = fonts_steady();
    let mut d = barred_group(10.5);
    let group = Arc::clone(&d.layers[0].children().unwrap()[0]);
    let mut guide = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-5.25, -6.75, -2.0, -2.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let square = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-2.75, -3.25, -1.0, -1.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let mut template = Node::new(d.alloc_id(), d.layers[0].kind.clone());
    if let NodeKind::Layer { children, template, .. } = &mut template.kind {
        *children = vec![Arc::new(square)];
        *template = true;
    }

    with_fonts_unchanged(|| {
        let symbols = d.symbol_boxes();
        let expected = super::own_image_grid(&symbols, &group).unwrap();
        for item in [&guide, &template] {
            let mut with_item = (*group).clone();
            with_item.children_mut().unwrap().push(Arc::new(item.clone()));
            assert_eq!(super::own_image_grid(&symbols, &with_item), Some(expected));
        }
    });
}

/// A repeat of `source` that draws it and one copy, `pitch` to the right.
fn repeated(d: &mut Document, source: Arc<Node>, pitch: f64) -> Arc<Node> {
    use vectorcraft_doc::{NodeKind, RepeatKind, RepeatSpec};

    let source = vec![source];
    let width = vectorcraft_doc::live::nodes_bounds(&source).unwrap().width();
    let mut spec = RepeatSpec::grid(source, pitch - width, 0.0);
    if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
        (*rows, *cols) = (1, 2);
    }
    Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(spec)))
}

/// `n` moved by (`x`, `y`).
fn moved_by(n: &Node, x: f64, y: f64) -> Arc<Node> {
    let mut n = n.clone();
    n.transform(Affine::translate((x, y)), false);
    Arc::new(n)
}

/// A blend from `first` to `last` with one step between them.
fn blended(d: &mut Document, first: Arc<Node>, last: Arc<Node>) -> Arc<Node> {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeKind};

    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children: vec![first, last], spec }))
}

/// A Rasterize image has room for the letters at the edge of a repeat's copy and of a blend's step,
/// and for a letter that moves in the art of an inline symbol that stays in its place: it draws them
/// as an image that covers the whole page does.
#[test]
fn a_rasterize_image_has_room_for_letters_in_copies_and_inline_symbols() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    // The bar at 10.6 ends at 19 23/30. It is drawn at 11, up to 20 1/6.
    let mut d = barred_group(10.6);
    let members = d.layers[0].children().unwrap()[0].children().unwrap().clone();
    let (bar, square) = (Arc::clone(&members[0]), Arc::clone(&members[1]));
    let copies = repeated(&mut d, Arc::clone(&bar), 20.0);
    // The step has the baseline 40, between those of the two keys. The type box of the upper key starts
    // 30.15 pt above its baseline, on the page, so the image starts at the page corner and its pixels are
    // those of the page.
    let steps = blended(&mut d, moved_by(&bar, 0.0, -9.0), moved_by(&bar, 0.0, 9.0));
    // The symbol's art starts at 0, 2.6 pt before the bar in it. The type puts the art at 10, at the
    // art's own size: the characters are as large as the art is high. The bar at 12.6 ends at
    // 21 23/30. It is drawn at 13, up to 22 1/6.
    let art = Node::group(d.alloc_id(), vec![Arc::clone(&square), moved_by(&bar, -8.0, -20.0)]);
    d.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: Arc::new(art) });
    let size = d.symbol_art_bounds("Bar").unwrap().height();
    let style = CharStyle { font_family: "Source Sans 3".into(), size, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut t = TextObject::point(Point::new(10.0, 40.0), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("Bar"), style)];
    let inline = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));

    let page = |members: Vec<Arc<Node>>| {
        let mut d = d.clone();
        let group = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        *Arc::make_mut(group).children_mut().unwrap() = members;
        d.resolve_inline_art_with(&mut |t| t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds));
        d
    };
    let corner = moved_by(&square, 59.0, 59.0);
    // The column that each last letter covers a sixth of.
    for (name, member, column) in [("a repeat", copies, 40), ("a blend", steps, 20), ("an inline symbol", inline, 22)] {
        let own = page(vec![Arc::clone(&member), Arc::clone(&square)]);
        let whole = page(vec![member, Arc::clone(&square), Arc::clone(&corner)]);
        let draw = |d: &Document| Renderer::new().render(d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels;
        let (own, whole) = with_fonts_unchanged(|| (draw(&own), draw(&whole)));
        // The rows above the square in the lower corner of the page.
        let (own, whole) = (&own[..59 * 240], &whole[..59 * 240]);
        let most = |column: usize| whole.as_chunks::<240>().0.iter().map(|row| row[column * 4 + 3]).max().unwrap();
        assert!(most(column).abs_diff(43) <= 4, "{name}: a letter covers a sixth of column {column}: {}", most(column));
        assert_eq!(most(column + 1), 0, "{name}: nothing is drawn past the letter");
        let off = most_off(own, whole);
        assert!(off <= 1, "{name}: a pixel is {off} levels off in an image as large as the art");
    }
}

/// The output image leaves room for a letter moved by two inline placements and its own snap.
#[test]
fn a_rasterize_image_has_room_for_letters_moved_by_nested_inline_symbols() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    let mut d = barred_group(0.51);
    let group = &d.layers[0].children().unwrap()[0];
    let bar = Arc::clone(&group.children().unwrap()[0]);
    let raster = effects::raster_effects_of(&group.appearance.effects, group.id.0);
    let [effects::RasterFx::Rasterize(raster)] = raster.as_slice() else { panic!("expected one Rasterize effect") };
    let square = Arc::new(Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 50.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    ));
    let inline = |d: &mut Document, name: &str, members: Vec<Arc<Node>>| {
        let art = Arc::new(Node::group(d.alloc_id(), members));
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
        let size = d.symbol_art_bounds(name).unwrap().height();
        let style = CharStyle { font_family: "Source Sans 3".into(), size, ..Default::default() };
        let mut t = TextObject::point(Point::new(0.51, 40.0), "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt::new(name), style)];
        d.resolve_text_inline(&mut t);
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
        Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))))
    };
    let inner = inline(&mut d, "Bar", vec![Arc::clone(&square), bar]);
    let outer = inline(&mut d, "Inner", vec![square, inner]);
    let room = Rect::new(0.0, 0.0, 11.0, 80.0);
    // The bar starts at 1.53 and ends inside the room. Its three snaps put it at 3, past column 12.
    let grown =
        with_fonts_unchanged(|| effects::with_letters_room_of(&d.symbol_boxes(), std::slice::from_ref(outer.as_ref()), raster, room, Some(room)));
    let right = grown.x1;
    assert!(right >= bar_end(3.0), "the image ends at {right}, inside the snapped bar");
    assert!(right < bar_end(3.0) + 1.0, "the image ends at {right}, more than a pixel past the snapped bar");
}

/// Inner Glow and Feather on a group clip type in a repeat, a blend and an intertwine to the letters as
/// drawn on whole pixels: letters between pixels give the pixels of the same letters at the whole pixels
/// they are drawn on.
#[test]
fn effects_on_a_group_clip_letters_in_copies_to_where_they_are_drawn() {
    use vectorcraft_doc::NodeKind;

    let _fonts = fonts_steady();
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let feather = ("stylize.feather", json!({"radius": 2}));
    for (effect, copied) in [&glow, &feather].into_iter().flat_map(|effect| ["repeat", "blend", "intertwine"].map(|copied| (effect, copied))) {
        let name = format!("{} on a group with a {copied}", effect.0);
        let draw = |x: f64, y: f64| {
            let mut d = type_page(Point::new(x, y), "H", false, &[]);
            let letter = Arc::clone(&d.layers[0].children().unwrap()[0]);
            let last = moved_by(&letter, 24.0, 0.0);
            let copies = match copied {
                "repeat" => repeated(&mut d, letter, 24.0),
                "blend" => blended(&mut d, letter, last),
                _ => Arc::new(Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![letter, last] })),
            };
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = copies;
            let d = in_group(d, effect.clone());
            Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Type)).pixels
        };
        let (between, whole, next) = with_fonts_unchanged(|| (draw(10.37, 40.61), draw(10.0, 41.0), draw(11.0, 41.0)));
        assert!(most_off(&whole, &next) > 100, "{name}: the letters show");
        let off = most_off(&between, &whole);
        assert!(off <= 4, "{name}: a pixel is {off} levels off that of the letters as drawn");
    }
}

/// Inner Glow and Feather on a group clip type in a repeat, a blend, an intertwine and a symbol instance
/// that have Crop Marks to the letters as drawn on whole pixels. The marks follow the type between pixels,
/// so only the pixels inside them are compared.
#[test]
fn effects_on_a_group_clip_letters_in_copies_with_crop_marks_to_where_they_are_drawn() {
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let feather = ("stylize.feather", json!({"radius": 2}));
    let copied = ["repeat", "blend", "intertwine", "symbol"];
    for (effect, copied) in [&glow, &feather].into_iter().flat_map(|effect| copied.map(|copied| (effect, copied))) {
        let name = format!("{} on a group with a {copied}", effect.0);
        let draw = |x: f64, y: f64| {
            let mut d = type_page(Point::new(x, y), "H", false, &[]);
            let letter = Arc::clone(&d.layers[0].children().unwrap()[0]);
            let last = moved_by(&letter, 24.0, 0.0);
            let mut copies = match copied {
                "repeat" => repeated(&mut d, letter, 24.0),
                "blend" => blended(&mut d, letter, last),
                "intertwine" => Arc::new(Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![letter, last] })),
                _ => {
                    d.symbols.push(Symbol { dynamic: false, name: "Letter".into(), art: letter });
                    Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY }))
                }
            };
            Arc::make_mut(&mut copies).appearance.effects = vec![Effect { id: effects::CROP_MARKS.into(), params: json!({}), visible: true }];
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = copies;
            let d = in_group(d, effect.clone());
            let pixels = Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Type)).pixels;
            // Columns 12 to 53 of rows 16 to 43 hold the letters' ink and none of the marks.
            pixels.as_chunks::<240>().0[16..44].iter().flat_map(|row| row[48..216].to_vec()).collect::<Vec<u8>>()
        };
        let (between, whole, next) = with_fonts_unchanged(|| (draw(10.37, 40.61), draw(10.0, 41.0), draw(11.0, 41.0)));
        assert!(most_off(&whole, &next) > 100, "{name}: the letters show");
        let off = most_off(&between, &whole);
        assert!(off <= 4, "{name}: a pixel is {off} levels off that of the letters as drawn");
    }
}

/// Type with a Vector Bevel is drawn as outlines between pixels, so an effect on a group around it and a
/// clip group that it clips draw the same with and without Type anti-aliasing.
#[test]
fn beveled_type_clips_to_its_outlines_between_pixels() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let at = Point::new(10.37, 40.61);
    let bevel = ("stylize.vectorBevel", json!({"size": 3}));
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let feather = ("stylize.feather", json!({"radius": 2}));
    let member = |grouped| type_page(at, "H", grouped, std::slice::from_ref(&bevel));
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::None, ..Default::default() };
    let mut clipped = type_clip_page((60.0, 60.0), TextObject::point(at, "H", style), Point::new(20.0, 0.0), &[]);
    let group = Arc::make_mut(&mut Arc::make_mut(&mut clipped.layers[0]).children_mut().unwrap()[0]);
    Arc::make_mut(&mut group.children_mut().unwrap()[0]).appearance.effects =
        vec![Effect { id: bevel.0.into(), params: bevel.1.clone(), visible: true }];
    // A hidden clip group beside the type, which nothing draws.
    let mut hiding = member(true);
    let square = Node::path(hiding.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)), Appearance::default());
    let mut hidden = Node::new(hiding.alloc_id(), NodeKind::Group { children: vec![Arc::new(square)], clip: true });
    hidden.visible = false;
    let group = Arc::make_mut(&mut Arc::make_mut(&mut hiding.layers[0]).children_mut().unwrap()[0]);
    group.children_mut().unwrap().push(Arc::new(hidden));
    let cases = [
        ("Inner Glow around the type", in_group(member(false), glow.clone())),
        ("Feather around the type", in_group(member(false), feather)),
        ("Inner Glow around a group with a bevel", in_group(member(true), glow.clone())),
        ("Inner Glow around a group with a bevel and a hidden clip group", in_group(hiding, glow)),
        ("a clip group", clipped),
    ];
    for (name, d) in cases {
        let draw = |anti_alias| Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(anti_alias)).pixels;
        let (snapping, still) = with_fonts_unchanged(|| (draw(crate::AntiAlias::Type), draw(crate::AntiAlias::Art)));
        assert!(most_off(&still, &vec![0; still.len()]) > 100, "{name}: the letter shows");
        let off = most_off(&snapping, &still);
        assert!(off <= 1, "{name}: a pixel is {off} levels off that of the page without Type anti-aliasing");
    }
}

/// Inner Glow and Feather on type with a raster effect on a fill of its own clip to the letters and the
/// underline as drawn on whole pixels.
#[test]
fn effects_on_type_with_a_raster_effect_on_its_fill_clip_to_the_type_as_drawn() {
    use vectorcraft_doc::{AppearanceItem, NodeKind};

    let _fonts = fonts_steady();
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let feather = ("stylize.feather", json!({"radius": 2}));
    for (effect, underline) in [(&glow, false), (&glow, true), (&feather, false), (&feather, true)] {
        let name = format!("{}, underline {underline}", effect.0);
        let draw = |x: f64, y: f64, anti_alias| {
            let mut d = type_page(Point::new(x, y), "H", false, std::slice::from_ref(effect));
            let letter = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
            let NodeKind::Text(t) = &mut letter.kind else { panic!("the letter is type") };
            t.runs[0].style.underline = underline;
            letter.appearance.items = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
            let AppearanceItem::Fill(fill) = &mut letter.appearance.items[0] else { panic!("the first item is a fill") };
            // The fill keeps its sharp edges.
            fill.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 0}), visible: true }];
            assert!(super::draws_type_rows(letter));
            Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(anti_alias)).pixels
        };
        let snapped = |x, y| draw(x, y, crate::AntiAlias::Type);
        let (between, whole, next) = with_fonts_unchanged(|| (snapped(10.37, 40.61), snapped(10.0, 41.0), snapped(11.0, 41.0)));
        assert!(most_off(&whole, &next) > 100, "{name}: the letters show");
        let off = most_off(&between, &whole);
        assert!(off <= 4, "{name}: a pixel is {off} levels off that of the letters as drawn");
        // Type on whole pixels looks the same when nothing moves it there.
        let still = with_fonts_unchanged(|| draw(10.0, 41.0, crate::AntiAlias::Art));
        let off = most_off(&whole, &still);
        assert!(off <= 4, "{name}: a pixel is {off} levels off that of the type without Type anti-aliasing");
    }
}

/// One past the last row of `pixels`, 480 wide, with a pixel that `shows`.
fn last_row(pixels: &[u8], shows: &dyn Fn(&[u8; 4]) -> bool) -> usize {
    pixels.as_chunks::<1920>().0.iter().rposition(|row| row.as_chunks::<4>().0.iter().any(shows)).unwrap() + 1
}

/// Inner Glow on a group ends at the letters of a repeat in it where a Rasterize effect of the type
/// draws them, on the pixels of the image of each copy, in a second frame too.
#[test]
fn inner_glow_on_a_group_follows_the_images_of_letters_in_a_repeat() {
    let _fonts = fonts_steady();
    let baseline = 40.61_f64;
    let mut apart = 0;
    for resolution in [72, 54, 48, 40] {
        let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": "type"}));
        let mut d = type_page(Point::new(10.37, baseline), "H", false, &[image]);
        let alone = d.clone();
        let letter = Arc::clone(&d.layers[0].children().unwrap()[0]);
        let copies = repeated(&mut d, letter, 24.0);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = copies;
        let d = in_group(d, ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3})));
        let (alone, first, second) = with_fonts_unchanged(|| {
            let mut kept = Renderer::new();
            let draw = |r: &mut Renderer, d: &Document| r.render(d, 480, 480, Affine::scale(8.0), &page_options(crate::AntiAlias::Art)).pixels;
            (draw(&mut Renderer::new(), &alone), draw(&mut kept, &d), draw(&mut kept, &d))
        });
        let drawn = last_row(&alone, &|p| p[3] >= 128);
        let red = last_row(&first, &|p| p[0] > p[1].saturating_add(32));
        assert!(red.abs_diff(drawn) <= 1, "{resolution} ppi: the glow ends at {red}, the letters at {drawn}");
        assert!(first == second, "{resolution} ppi: the second frame draws the same glow");
        apart += usize::from((drawn as f64 - 8.0 * baseline).abs() > 2.6);
    }
    assert!(apart > 0, "an image puts the letters on another baseline than the type has");
}

/// Inner Glow on a group ends at type with a Rasterize effect as its image draws it when the type, or a
/// repeat of it, has Crop Marks, in a second frame too.
#[test]
fn inner_glow_on_a_group_follows_the_images_of_letters_with_crop_marks() {
    let _fonts = fonts_steady();
    let baseline = 40.61_f64;
    let marks = || Effect { id: effects::CROP_MARKS.into(), params: json!({}), visible: true };
    for in_repeat in [false, true] {
        let mut apart = 0;
        for resolution in [72, 54, 48, 40] {
            let name = format!("{resolution} ppi, in a repeat {in_repeat}");
            let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": "type"}));
            let mut d = type_page(Point::new(10.37, baseline), "H", false, &[image]);
            let alone = d.clone();
            let mut marked = Arc::clone(&d.layers[0].children().unwrap()[0]);
            if in_repeat {
                marked = repeated(&mut d, marked, 24.0);
            }
            Arc::make_mut(&mut marked).appearance.effects.push(marks());
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = marked;
            let d = in_group(d, ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3})));
            let (alone, first, second) = with_fonts_unchanged(|| {
                let mut kept = Renderer::new();
                let draw = |r: &mut Renderer, d: &Document| r.render(d, 480, 480, Affine::scale(8.0), &page_options(crate::AntiAlias::Art)).pixels;
                (draw(&mut Renderer::new(), &alone), draw(&mut kept, &d), draw(&mut kept, &d))
            });
            let drawn = last_row(&alone, &|p| p[3] >= 128);
            let red = last_row(&first, &|p| p[0] > p[1].saturating_add(32));
            assert!(red.abs_diff(drawn) <= 1, "{name}: the glow ends at {red}, the letters at {drawn}");
            assert!(first == second, "{name}: the second frame draws the same glow");
            apart += usize::from((drawn as f64 - 8.0 * baseline).abs() > 2.6);
        }
        assert!(apart > 0, "an image puts the letters on another baseline than the type has");
    }
}

/// Inner Glow on a group follows the letters in a Repeater whose cells fit the symbol art beside them:
/// a renderer that drew the small art draws the page of the large art as a new renderer does, with each
/// edge smoothing.
#[test]
fn inner_glow_on_a_group_follows_letters_that_symbol_art_moves_in_a_repeater() {
    use vectorcraft_doc::{NodeKind, RepeatKind, RepeatSpec, Symbol};

    let _fonts = fonts_steady();
    let mut small = type_page(Point::new(10.37, 40.61), "H", false, &[]);
    let letter = Arc::clone(&small.layers[0].children().unwrap()[0]);
    let square = |id, side: f64| {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, side, side));
        Arc::new(Node::path(id, path, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0)))
    };
    let id = small.alloc_id();
    small.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: square(id, 2.0) });
    let xf = Affine::translate((10.0, 15.0));
    let instance = Node::new(small.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf });
    // The letter is above the square, which covers it in the large art otherwise.
    let source = Node::group(small.alloc_id(), vec![Arc::new(instance), letter]);
    let boundary = Node::path(small.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default());
    let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
    if let RepeatKind::Repeater(grid) = &mut spec.kind {
        (grid.symbol_art, grid.clipped) = (true, false);
    }
    let repeater = Node::new(small.alloc_id(), NodeKind::Repeat(spec));
    Arc::make_mut(&mut small.layers[0]).children_mut().unwrap()[0] = Arc::new(repeater);
    let small = in_group(small, ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3})));
    let mut large = small.clone();
    large.symbols[0].art = square(id, 60.0);
    for anti_alias in [crate::AntiAlias::Type, crate::AntiAlias::Art] {
        let draw = |r: &mut Renderer, d: &Document| r.render(d, 60, 60, Affine::IDENTITY, &page_options(anti_alias)).pixels;
        let (before, kept, fresh) = with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            (draw(&mut r, &small), draw(&mut r, &large), draw(&mut Renderer::new(), &large))
        });
        assert!(most_off(&before, &fresh) > 100, "{anti_alias:?}: the letters change with the symbol");
        let off = most_off(&kept, &fresh);
        assert!(off <= 1, "{anti_alias:?}: a pixel is {off} levels off in a renderer that drew the small symbol");
    }
}

/// A Rasterize effect with Type anti-aliasing puts the letters on its own pixel grid, even when a
/// Transform effect moves the image or the outer image uses a different anti-aliasing mode.
#[test]
fn an_outline_on_pixels_has_rasterized_letters_on_the_pixels_of_their_image() {
    let _fonts = fonts_steady();
    let mut apart = 0;
    for resolution in [72, 54, 48, 40] {
        let mut group = Arc::clone(&barred_group(10.5).layers[0].children().unwrap()[0]);
        let params = json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": "type"});
        let members = Arc::make_mut(&mut group);
        members.appearance.effects.clear();
        let bar = Arc::make_mut(&mut members.children_mut().unwrap()[0]);
        bar.appearance.effects = vec![Effect { id: "rasterize".into(), params, visible: true }];
        let bar = bar.clone();
        let mut placed = bar.clone();
        placed.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveV": 7}), visible: true });
        let mut placed_group = group.as_ref().clone();
        placed_group.children_mut().unwrap()[0] = Arc::new(placed.clone());
        let d = Document::new(60.0, 60.0);
        let moved = with_fonts_unchanged(|| {
            let end = |outline: Option<(craft_geom::BezPath, _)>| craft_geom::Shape::bounding_box(&outline.unwrap().0).y1;
            let top = super::predicates::rasterize_bounds(&d.symbol_boxes(), &bar).unwrap().y0;
            // The baseline at 40 snaps to whole pixels of the image, which starts at the top of the type.
            let pixel = 72.0 / f64::from(resolution);
            let moved = top + ((40.0 - top) / pixel + 0.5).floor() * pixel - 40.0;
            for (name, art) in [("in a group", group.as_ref()), ("transformed", &placed), ("transformed in a group", &placed_group)] {
                let before = end(crate::drawn_outline(&d, art));
                for anti_alias in crate::AntiAlias::ALL {
                    let off = end(crate::drawn_outline_on_pixels(&d, art, Affine::IDENTITY, anti_alias)) - before;
                    assert!((off - moved).abs() < 1e-3, "{resolution} ppi, {anti_alias:?}, {name}: the outline moves by {off}, the bar by {moved}");
                }
            }
            moved
        });
        apart += usize::from(moved.abs() > 0.05);
    }
    assert!(apart > 0, "an image puts the bar on another baseline than the type has");
}

/// Type with a raster effect on a fill of its own has its letters on the whole pixels of the image, as
/// the same type without that effect has.
#[test]
fn an_outline_on_pixels_moves_type_with_a_raster_effect_on_its_fill() {
    use vectorcraft_doc::AppearanceItem;

    let _fonts = fonts_steady();
    let d = Document::new(60.0, 60.0);
    let mut plain = barred_group(10.5).layers[0].children().unwrap()[0].children().unwrap()[0].as_ref().clone();
    plain.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let mut blurred = plain.clone();
    let AppearanceItem::Fill(fill) = &mut blurred.appearance.items[0] else { panic!("the first item is a fill") };
    fill.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true }];
    assert!(effects::has_type_row_raster(&blurred));
    with_fonts_unchanged(|| {
        let end = |n: &Node, anti_alias| {
            let (outline, _) = crate::drawn_outline_on_pixels(&d, n, Affine::IDENTITY, anti_alias).unwrap();
            craft_geom::Shape::bounding_box(&outline).x1
        };
        let (still, moved) = (end(&blurred, crate::AntiAlias::Art), end(&blurred, crate::AntiAlias::Type));
        assert!((still - bar_end(10.5)).abs() < 1e-3, "without Type anti-aliasing the outline ends at {still}");
        assert!((moved - bar_end(11.0)).abs() < 1e-3, "on whole pixels the outline ends at {moved}");
        assert!((moved - end(&plain, crate::AntiAlias::Type)).abs() < 1e-3);
    });
}

/// The mask of type with a raster effect on a fill of its own has the underline too, in the place where
/// the image draws it. A clipping path uses the glyphs alone.
#[test]
fn an_outline_on_pixels_keeps_the_underline_of_type_with_a_raster_effect_on_its_fill() {
    use craft_geom::Shape;
    use vectorcraft_doc::{AppearanceItem, NodeKind};

    let _fonts = fonts_steady();
    let d = Document::new(60.0, 60.0);
    let mut bar = barred_group(10.5).layers[0].children().unwrap()[0].children().unwrap()[0].as_ref().clone();
    bar.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let AppearanceItem::Fill(fill) = &mut bar.appearance.items[0] else { panic!("the first item is a fill") };
    fill.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true }];
    let mut underlined = bar.clone();
    let NodeKind::Text(t) = &mut underlined.kind else { panic!("the bar is type") };
    t.runs[0].style.underline = true;
    for anti_alias in ["art", "type"] {
        let grid = (Affine::IDENTITY, if anti_alias == "type" { crate::AntiAlias::Type } else { crate::AntiAlias::Art });
        let start = if anti_alias == "type" { 11.0 } else { 10.5 };
        let mask = |n: &Node| crate::drawn_outline_on_pixels(&d, n, grid.0, grid.1).unwrap().0.bounding_box();
        let (alone, both) = with_fonts_unchanged(|| (mask(&bar), mask(&underlined)));
        assert!(both.y1 > alone.y1 + 0.5, "{anti_alias}: the mask ends at {}, without the underline at {}", both.y1, alone.y1);
        assert!((both.x1 - bar_end(start)).abs() < 1e-3, "{anti_alias}: the underline ends at {}", both.x1);

        let moved = |n: &Node| {
            let mut n = n.clone();
            let (id, params) = point_pixels(anti_alias, false);
            n.appearance.effects = vec![
                Effect { id: id.into(), params, visible: true },
                Effect { id: "distort.transform".into(), params: json!({"moveV": 7}), visible: true },
            ];
            let (outline, _) = crate::fx::placed_type_outline_on_pixels(&d.symbol_boxes(), &n, grid, true).unwrap();
            outline.bounding_box()
        };
        let (alone, both) = with_fonts_unchanged(|| (moved(&bar), moved(&underlined)));
        assert!((both.y1 - alone.y1).abs() < 1e-3, "{anti_alias}: a clipping path ends at {}, its glyphs at {}", both.y1, alone.y1);
    }
}

/// Outer Glow follows the moved letters on their image grid. A later white Rasterize clips to its box.
#[test]
fn an_outline_on_pixels_follows_a_single_transformed_type_image_under_raster_effects() {
    use craft_geom::Shape;

    let _fonts = fonts_steady();
    let d = Document::new(60.0, 60.0);
    let end = |art: &Node| {
        let (outline, _) = crate::drawn_outline_on_pixels(&d, art, Affine::IDENTITY, crate::AntiAlias::Art).unwrap();
        outline.bounding_box()
    };
    let mut moved = false;
    for resolution in [72, 54, 48, 40] {
        let mut image = barred_group(10.5).layers[0].children().unwrap()[0].children().unwrap()[0].as_ref().clone();
        let raster = json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": "type"});
        image.appearance.effects = vec![
            Effect { id: "rasterize".into(), params: raster, visible: true },
            Effect { id: "distort.transform".into(), params: json!({"moveV": 7}), visible: true },
        ];
        with_fonts_unchanged(|| {
            let expected = end(&image);
            let original = crate::drawn_outline(&d, &image).unwrap().0.bounding_box();
            moved |= (expected.y1 - original.y1).abs() > 0.05;
            let mut image = image.clone();
            image.appearance.effects.push(Effect { id: "stylize.outerGlow".into(), params: json!({"blur": 3}), visible: true });
            assert!(effects::placed_image_group(&image).is_some());
            assert!((end(&image).y1 - expected.y1).abs() < 1e-3, "{resolution} ppi");
            image.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
            let white = crate::drawn_outline(&d, &image).unwrap().0.bounding_box();
            assert!(white.width() > expected.width());
            assert_eq!(end(&image), white);
        });
    }
    assert!(moved, "an image moves the baseline");
}

/// Type that is a clipping path and has a Rasterize effect clips to the letters where the image of its
/// fill draws them, and so does Inner Glow on a group around the clip group.
#[test]
fn a_clipping_path_of_rasterized_type_clips_to_the_letters_of_its_image() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let baseline = 40.61_f64;
    let glow = ("stylize.innerGlow", json!({"color": "#0000ff", "mode": "normal", "opacity": 100, "blur": 3}));
    let mut apart = 0;
    for (resolution, anti_alias) in [72, 54, 48, 40].into_iter().flat_map(|ppi| [(ppi, crate::AntiAlias::Type), (ppi, crate::AntiAlias::Art)]) {
        let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": "type"}));
        let draw = |d: &Document| Renderer::new().render(d, 480, 480, Affine::scale(8.0), &page_options(anti_alias)).pixels;
        let clipped = |effects: &[(&str, serde_json::Value)]| {
            let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::WHITE), ..Default::default() };
            let mut d = type_clip_page((60.0, 60.0), TextObject::point(Point::new(10.37, baseline), "H", style), Point::ZERO, effects);
            let mut group = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
            if !effects.is_empty() {
                group = &mut Arc::make_mut(group).children_mut().unwrap()[0];
            }
            let clip = &mut Arc::make_mut(group).children_mut().unwrap()[0];
            let (id, params) = image.clone();
            Arc::make_mut(clip).appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
            d
        };
        let (alone, shown, glowing) = with_fonts_unchanged(|| {
            let alone = draw(&type_page(Point::new(10.37, baseline), "H", false, std::slice::from_ref(&image)));
            (alone, draw(&clipped(&[])), draw(&clipped(std::slice::from_ref(&glow))))
        });
        let drawn = last_row(&alone, &|p| p[3] >= 128);
        // The black square shows in the letter, and the glow is blue over it.
        let black = last_row(&shown, &|p| p[3] >= 128 && p[0] < 128);
        let blue = last_row(&glowing, &|p| p[2] > p[0].saturating_add(32));
        let case = format!("{resolution} ppi in a frame with {anti_alias:?}");
        assert!(black.abs_diff(drawn) <= 1, "{case}: the clipped art ends at {black}, the letter at {drawn}");
        assert!(blue.abs_diff(drawn) <= 1, "{case}: the glow ends at {blue}, the letter at {drawn}");
        apart += usize::from((drawn as f64 - 8.0 * baseline).abs() > 2.6);
    }
    assert!(apart > 0, "an image puts the letter on another baseline than the type has");
}

/// Type that is a clipping path clips to the letters of its Rasterize image where a Transform effect
/// moves that image, also with Outer Glow after it, on the page and in the outline for output.
#[test]
fn a_clipping_path_of_rasterized_type_clips_to_the_letters_where_a_transform_moves_them() {
    use craft_geom::Shape;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let mut apart = 0;
    for (resolution, glows) in [72, 54, 48, 40].into_iter().flat_map(|ppi| [(ppi, false), (ppi, true)]) {
        let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": "type"}));
        let moved = ("distort.transform", json!({"moveV": 7}));
        let alone = type_page(Point::new(10.37, 40.61), "H", false, &[image.clone(), moved.clone()]);
        let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::WHITE), ..Default::default() };
        let mut d = type_clip_page((60.0, 60.0), TextObject::point(Point::new(10.37, 40.61), "H", style), Point::ZERO, &[]);
        let group = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        let clip = Arc::make_mut(&mut Arc::make_mut(group).children_mut().unwrap()[0]);
        clip.appearance.effects = [image, moved].into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
        if glows {
            clip.appearance.effects.push(Effect { id: "stylize.outerGlow".into(), params: json!({"blur": 3}), visible: true });
        }
        let group = &d.layers[0].children().unwrap()[0];
        for anti_alias in [crate::AntiAlias::Type, crate::AntiAlias::Art] {
            let case = format!("{resolution} ppi in a frame with {anti_alias:?}, Outer Glow {glows}");
            let draw = |r: &mut Renderer, d: &Document| r.render(d, 480, 480, Affine::scale(8.0), &page_options(anti_alias)).pixels;
            let (letter, first, second, output, before) = with_fonts_unchanged(|| {
                let mut kept = Renderer::new();
                let end = |outline: Option<(craft_geom::BezPath, _)>| 8.0 * outline.unwrap().0.bounding_box().y1;
                let output = end(crate::drawn_outline_on_pixels(&d, group, Affine::IDENTITY, anti_alias));
                let letter = draw(&mut Renderer::new(), &alone);
                (letter, draw(&mut kept, &d), draw(&mut kept, &d), output, end(crate::drawn_outline(&d, group)))
            });
            let drawn = last_row(&letter, &|p| p[3] >= 128);
            // The black square shows in the letter.
            let black = last_row(&first, &|p| p[3] >= 128 && p[0] < 128);
            assert!(black.abs_diff(drawn) <= 1, "{case}: the clipped art ends at {black}, the letter at {drawn}");
            assert!((output - black as f64).abs() < 1.3, "{case}: the outline for output ends at {output}, the clipped art at {black}");
            assert!(first == second, "{case}: the second frame draws the same pixels");
            apart += usize::from((drawn as f64 - before).abs() > 2.6);
        }
    }
    assert!(apart > 0, "an image puts the letter on another baseline than the type has");
}

/// A clipping path of type whose Rasterize image is over its limits clips to the letters on the frame's
/// pixels in every place of the image, also where the places are on different parts of a pixel.
#[test]
fn a_clipping_path_of_type_with_an_image_over_its_limits_clips_to_the_letters_in_each_place() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let opts = page_options(crate::AntiAlias::Type);
    let cases = [
        ("one place", json!({"moveV": 7})),
        ("places whole pixels apart", json!({"moveH": 26, "copies": 1})),
        // Both letters start on the pixels 10 and 37.
        ("places on different parts of a pixel", json!({"moveH": 26.6, "copies": 1})),
    ];
    for (name, transform) in cases {
        let draw = |x: f64, y: f64| {
            let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::WHITE), ..Default::default() };
            let mut d = type_clip_page((60.0, 60.0), TextObject::point(Point::new(x, y), "H", style), Point::ZERO, &[]);
            let group = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
            let clip = Arc::make_mut(&mut Arc::make_mut(group).children_mut().unwrap()[0]);
            clip.appearance.effects = [point_pixels("type", false), ("distort.transform", transform.clone())]
                .into_iter()
                .map(|(id, params)| Effect { id: id.into(), params, visible: true })
                .collect();
            let pixels = Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &opts).pixels;
            // How much of each pixel the black square covers: the letter below it is white.
            pixels.as_chunks::<4>().0.iter().map(|p| p[3].saturating_sub(p[0])).collect::<Vec<u8>>()
        };
        let from_frame = RASTERIZED_FROM_FRAME.get();
        let (between, whole, next) = with_fonts_unchanged(|| {
            let budget = RASTERIZE_BUDGET.replace(50.0);
            let drawn = (draw(10.37, 40.61), draw(10.0, 41.0), draw(11.0, 41.0));
            RASTERIZE_BUDGET.set(budget);
            drawn
        });
        assert!(RASTERIZED_FROM_FRAME.get() > from_frame, "{name}: the image is drawn at the frame's resolution");
        assert!(most_off(&whole, &next) > 40, "{name}: the clipped art shows in the letter");
        let off = most_off(&between, &whole);
        assert!(off <= 4, "{name}: the clipped art in a pixel is {off} levels off that of the letter on whole pixels");
    }
}

/// Inner Glow on a group cuts to the letters as they are drawn in each place of a type member's Rasterize
/// image that is over its limits, where the places are on different parts of a pixel.
#[test]
fn inner_glow_on_a_group_cuts_to_type_in_places_on_different_parts_of_a_pixel() {
    use super::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};

    let _fonts = fonts_steady();
    let [glow, _] = outline_effects();
    let opts = page_options(crate::AntiAlias::Type);
    let draw = |x: f64, y: f64| {
        let copied = ("distort.transform", json!({"moveH": 26.6, "copies": 1}));
        let d = in_group(type_page(Point::new(x, y), "H", false, &[point_pixels("type", false), copied]), glow.clone());
        Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &opts).pixels
    };
    let from_frame = RASTERIZED_FROM_FRAME.get();
    let (between, whole, next) = with_fonts_unchanged(|| {
        let budget = RASTERIZE_BUDGET.replace(50.0);
        let drawn = (draw(10.37, 40.61), draw(10.0, 41.0), draw(11.0, 41.0));
        RASTERIZE_BUDGET.set(budget);
        drawn
    });
    assert!(RASTERIZED_FROM_FRAME.get() > from_frame, "the image is drawn at the frame's resolution");
    assert!(most_off(&whole, &next) > 40, "the letters show");
    let off = most_off(&between, &whole);
    assert!(off <= 4, "a pixel is {off} levels off that of the letters on whole pixels");
}

/// Places of type on different parts of a pixel each have their own grid, up to 32 of them, and places
/// whole pixels apart share one. Type with more grids than that has none, and a place that flattens the
/// type is left out.
#[test]
fn places_of_type_share_a_grid_and_have_at_most_32() {
    let stage = Arc::new(Node::group(vectorcraft_doc::NodeId(1), vec![]));
    let count = |maps: Vec<Affine>| {
        let grids = super::renderer::places_by_grid(&stage, &maps, |map| (map, crate::AntiAlias::Type))?;
        Some((grids.len(), grids.iter().map(|(_, placed)| placed.len()).sum::<usize>()))
    };
    let moved = |places: u32, step: f64| -> Vec<Affine> { (0..places).map(|i| Affine::translate((f64::from(i) * step, 0.0))).collect() };
    let step = 1.0 / 64.0;
    assert_eq!(count(moved(32, step)), Some((32, 32)));
    assert_eq!(count(moved(33, step)), None);
    assert_eq!(count(moved(33, 1.0)), Some((1, 33)));
    assert_eq!(count(vec![Affine::scale_non_uniform(1.0, 0.0), Affine::IDENTITY]), Some((1, 1)));
    assert_eq!(count(vec![Affine::scale(0.0)]), None);
}

/// Output clips to the fill's image grid when the text paints a fill, and to the stroke's grid
/// otherwise, also where a Transform effect moves the image.
#[test]
fn an_output_clip_of_rasterized_type_uses_the_grid_of_its_clip_paint() {
    use craft_geom::Shape;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let mut distinct = [false; 2];
    let cases = [(true, 0.8), (true, 1.4), (false, 1.4)];
    for (moves, (fill, width)) in [false, true].into_iter().flat_map(|moves| cases.map(|case| (moves, case))) {
        let style = CharStyle {
            font_family: "Source Sans 3".into(),
            size: 33.0,
            fill: if fill { Paint::solid(Color::WHITE) } else { Paint::None },
            stroke: Paint::solid(Color::BLACK),
            stroke_width: width,
            ..Default::default()
        };
        let mut d = type_clip_page((60.0, 60.0), TextObject::point(Point::new(10.37, 40.61), "H", style), Point::ZERO, &[]);
        let group = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        let clip = Arc::make_mut(&mut Arc::make_mut(group).children_mut().unwrap()[0]);
        let (id, params) = point_pixels("type", false);
        clip.appearance.effects = vec![
            Effect { id: id.into(), params, visible: true },
            Effect { id: "distort.transform".into(), params: json!({"moveV": 7}), visible: moves },
        ];
        let group = &d.layers[0].children().unwrap()[0];
        let clip = &group.children().unwrap()[0];
        let paint = clip.clip_paint();
        let paint = paint.fill.or(paint.stroke).unwrap();
        with_fonts_unchanged(|| {
            let end = |art: &Node| {
                let (outline, _) = crate::drawn_outline_on_pixels(&d, art, Affine::IDENTITY, crate::AntiAlias::Art).unwrap();
                outline.bounding_box().y1
            };
            let expected = end(&paint);
            distinct[usize::from(moves)] |= (expected - end(clip)).abs() > 0.05;
            assert!((end(group) - expected).abs() < 1e-3, "fill {fill}, stroke width {width}, moved {moves}");
        });
    }
    assert_eq!(distinct, [true; 2], "the whole text and its clip paint can put the letters on different grids");
}

/// A clip group whose clipping path is marked and lies above another member clips to the letters of that
/// path on whole pixels, for live type, for type with a Rasterize image that a Transform effect moves, and
/// for type in a repeat.
#[test]
fn an_outline_on_pixels_clips_to_the_marked_type_above_another_member() {
    use craft_geom::Shape;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{NodeKind, RepeatKind, RepeatSpec};

    let _fonts = fonts_steady();
    for case in ["live", "placed image", "repeat"] {
        let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::WHITE), ..Default::default() };
        let mut d = type_clip_page((60.0, 60.0), TextObject::point(Point::new(10.37, 40.61), "H", style), Point::ZERO, &[]);
        let mut group = d.layers[0].children().unwrap()[0].as_ref().clone();
        let mut clip = group.children().unwrap()[0].as_ref().clone();
        if case == "placed image" {
            let (id, params) = point_pixels("type", false);
            clip.appearance.effects = vec![
                Effect { id: id.into(), params, visible: true },
                Effect { id: "distort.transform".into(), params: json!({"moveV": 7}), visible: true },
            ];
        } else if case == "repeat" {
            let mut spec = RepeatSpec::grid(vec![Arc::new(clip)], 4.0, 0.0);
            if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
                (*rows, *cols) = (1, 2);
            }
            clip = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        }
        clip.set_clipping_path(true);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
        let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let members = group.children_mut().unwrap();
        members[0] = Arc::new(clip);
        members.insert(0, Arc::new(square));
        with_fonts_unchanged(|| {
            let area = |art: &Node| {
                let outline = crate::drawn_outline_on_pixels(&d, art, Affine::IDENTITY, crate::AntiAlias::Type);
                outline.unwrap_or_else(|| panic!("{case}: there is an outline")).0.bounding_box()
            };
            // The same clip group with its clipping path at the bottom.
            let mut alone = group.clone();
            alone.children_mut().unwrap().remove(0);
            let (clipped, letters) = (area(&group), area(&alone));
            assert!(letters.x0 > 6.0, "{case}: the letters are beside the small square, at {letters:?}");
            let off = (clipped.origin() - letters.origin()).hypot() + (clipped.x1 - letters.x1).hypot(clipped.y1 - letters.y1);
            assert!(off < 1e-6, "{case}: the group clips to {clipped:?}, the letters are at {letters:?}");
        });
    }
}

#[test]
fn an_output_clip_uses_the_glyphs_in_a_transformed_white_rasterize_image() {
    use craft_geom::Shape;
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _fonts = fonts_steady();
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::WHITE), ..Default::default() };
    let t = TextObject::point(Point::new(10.37, 40.61), "H", style);
    let mut d = type_clip_page((60.0, 60.0), t, Point::ZERO, &[]);
    let group = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
    let clip = Arc::make_mut(&mut Arc::make_mut(group).children_mut().unwrap()[0]);
    let (id, mut params) = point_pixels("type", false);
    params["addAround"] = json!(3);
    params["background"] = json!("transparent");
    clip.appearance.effects =
        vec![Effect { id: id.into(), params, visible: true }, Effect { id: "distort.transform".into(), params: json!({"moveV": 7}), visible: true }];
    let transparent = Arc::clone(group);
    let clip = Arc::make_mut(&mut Arc::make_mut(group).children_mut().unwrap()[0]);
    clip.appearance.effects[0].params["background"] = json!("white");

    with_fonts_unchanged(|| {
        let outline = |n: &Node| crate::drawn_outline_on_pixels(&d, n, Affine::IDENTITY, crate::AntiAlias::Art).unwrap();
        let group = &d.layers[0].children().unwrap()[0];
        let glyphs = outline(&transparent);
        assert_eq!(outline(group), glyphs);
        let painted = outline(&group.children().unwrap()[0]).0.bounding_box();
        assert!(painted.width() > glyphs.0.bounding_box().width(), "the painted white image includes the space around the glyphs");
    });
}

/// `d`, a page with one object, with that object in a group with `effect`.
fn in_group(mut d: Document, (id, params): (&str, serde_json::Value)) -> Document {
    let member = Arc::clone(&d.layers[0].children().unwrap()[0]);
    let mut group = Node::group(d.alloc_id(), vec![member]);
    group.appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = Arc::new(group);
    d
}

/// Inner Glow on a group ends at the baseline of a letter in it as drawn, when an effect of the
/// letter draws it on the larger pixels of a raster over the budget. A second frame at the same view
/// keeps the region that the glow clips to.
#[test]
fn inner_glow_on_a_group_clips_a_member_where_its_own_raster_drew_it() {
    use super::pixels::PIXEL_CONTENT_BUDGET;

    let _fonts = fonts_steady();
    let baseline = 40.61_f64;
    let opts = page_options(crate::AntiAlias::Type);
    let mut apart = 0;
    for effect in [("stylize.feather", json!({"radius": 2})), ("blur.gaussian", json!({"radius": 1}))] {
        let name = effect.0;
        let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
        let d = in_group(type_page(Point::new(10.37, baseline), "H", false, &[effect]), glow);
        let group = d.layers[0].children().unwrap()[0].id;
        for step in 0..12 {
            let budget = 14.0 + 4.0 * f64::from(step);
            let (first, second, source, regions) = with_fonts_unchanged(|| {
                let mut r = Renderer::new();
                let region = |r: &Renderer| {
                    let mut kept = r.snapped_clips.used_in(r.stamp);
                    kept.find_map(|(node, region, ..)| region.clone().filter(|_| node.upgrade().is_some_and(|n| n.id == group))).unwrap()
                };
                let whole = PIXEL_CONTENT_BUDGET.replace(budget);
                let first = r.render(&d, 60, 60, Affine::IDENTITY, &opts).pixels;
                let made = region(&r);
                let source = r.pixel_fx.values().find_map(|e| e.drawn);
                let second = r.render(&d, 60, 60, Affine::IDENTITY, &opts).pixels;
                PIXEL_CONTENT_BUDGET.set(whole);
                (first, second, source, (made, region(&r)))
            });
            let (view, _) = source.unwrap();
            let drawn = (view.inverse() * Point::new(0.0, (view * Point::new(0.0, baseline)).y.round())).y;
            let red = |row: &[u8; 240]| row.as_chunks::<4>().0.iter().any(|p| p[0] > p[1].saturating_add(8));
            let end = first.as_chunks::<240>().0.iter().rposition(red).unwrap() + 1;
            let case = format!("{name} with {budget} pixels");
            assert!((end as f64 - drawn).abs() < 1.3, "{case}: the glow ends at {end}, the letter at {drawn}");
            assert!(first == second, "{case}: the second frame draws the same glow");
            assert!(Arc::ptr_eq(&regions.0, &regions.1), "{case}: the second frame keeps the region");
            apart += usize::from((drawn - baseline.round()).abs() > 1.5);
        }
    }
    assert!(apart > 0, "a raster puts the letter on another baseline than the frame's pixels do");
}

/// Inner Glow on a group ends at the baseline of a letter in it as drawn, when a Rasterize effect of
/// the letter, or of a group around it, draws it on whole pixels of its image, whatever edge smoothing
/// the frame has. A masked letter draws into a crop away from the page origin. A second frame at the
/// same view keeps the region that the glow clips to.
#[test]
fn inner_glow_on_a_group_clips_a_member_where_its_rasterize_image_drew_it() {
    let _fonts = fonts_steady();
    let baseline = 40.61_f64;
    let frames = [crate::AntiAlias::Type, crate::AntiAlias::Art];
    let cases = [
        ("type", false, false, vec![72, 54, 48, 40]),
        ("masked type", false, true, vec![72, 54, 48, 40]),
        ("a group of type", true, false, vec![72]),
    ];
    for (name, grouped, masked, resolutions) in cases {
        let mut apart = 0;
        for (resolution, anti_alias) in resolutions.iter().flat_map(|ppi| frames.map(|anti_alias| (ppi, anti_alias))) {
            let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": "type"}));
            let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
            let mut d = type_page(Point::new(10.37, baseline), "H", grouped, &[image]);
            if masked {
                let white = Node::path(
                    d.alloc_id(),
                    shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)),
                    Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
                );
                let letter = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
                Arc::make_mut(letter).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true)));
            }
            let d = in_group(d, glow);
            let group = Arc::clone(&d.layers[0].children().unwrap()[0]);
            let member = group.children().unwrap()[0].id;
            let case = format!("{name} at {resolution} ppi in a frame with {anti_alias:?}");
            let draw = |r: &mut Renderer| {
                let pixels = r.render(&d, 480, 480, Affine::scale(8.0), &page_options(anti_alias)).pixels;
                let made = r.snapped_clips.used_in(r.stamp).find(|(node, ..)| node.upgrade().is_some_and(|n| n.id == group.id));
                let grid = r.letters_grids.used_in(r.stamp).find(|(node, _)| node.upgrade().is_some_and(|n| n.id == member));
                if masked {
                    assert!(
                        made.zip(grid).is_some_and(|((.., members), (_, grid))| members.values().any(|found| found == grid)),
                        "{case}: the group uses the grid from the masked member"
                    );
                }
                (pixels, made.and_then(|(_, region, ..)| region.clone()), grid.map(|(_, grid)| *grid))
            };
            let ((first, made, grid), (second, kept, _)) = with_fonts_unchanged(|| {
                let mut r = Renderer::new();
                (draw(&mut r), draw(&mut r))
            });
            let (view, _) = grid.unwrap_or_else(|| panic!("{case}: the pixels that drew the letter are known"));
            let drawn = 8.0 * (view.inverse() * Point::new(0.0, (view * Point::new(0.0, baseline)).y.round())).y;
            // The rows above the square in the lower corner of the page.
            let red = |row: &[u8; 1920]| row.as_chunks::<4>().0.iter().any(|p| p[0] > p[1].saturating_add(8));
            let end = first.as_chunks::<1920>().0[..440].iter().rposition(red).unwrap() + 1;
            assert!((end as f64 - drawn).abs() < 1.3, "{case}: the glow ends at {end}, the letter at {drawn}");
            assert!(first == second, "{case}: the second frame draws the same glow");
            assert!(Arc::ptr_eq(&made.unwrap(), &kept.unwrap()), "{case}: the second frame keeps the region");
            apart += usize::from((drawn - 8.0 * baseline).abs() > 2.6);
        }
        assert!(apart > 0, "{name}: an image puts the letter on another baseline than the type has");
    }
}

/// A blurred group that frames draw from its kept raster keeps the grid of a letter in it, also while
/// the renderer has so many grids that it drops the unused ones. An Inner Glow around the group added
/// after those frames then ends where a new renderer ends it.
#[test]
fn a_kept_raster_keeps_the_letter_grids_of_its_members() {
    let _fonts = fonts_steady();
    let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": "type"}));
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let d = in_group(type_page(Point::new(10.37, 40.61), "H", false, &[image]), ("blur.gaussian", json!({"radius": 1.0})));
    let member = d.layers[0].children().unwrap()[0].children().unwrap()[0].id;
    let glowing = in_group(d.clone(), glow);
    let opts = page_options(crate::AntiAlias::Art);
    let draw = |r: &mut Renderer, d: &Document| r.render(d, 480, 480, Affine::scale(8.0), &opts).pixels;
    let (kept, unused, again, new) = with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let _ = draw(&mut r, &d);
        for i in 0..1100 {
            r.letters_grids.insert((i, [0; 4], [0; 2]), (std::sync::Weak::new(), (Affine::IDENTITY, crate::AntiAlias::Type)), 1, r.stamp);
        }
        for _ in 0..6 {
            let _ = draw(&mut r, &d);
        }
        let kept = r.letters_grids.used_in(r.stamp).filter(|(node, _)| node.upgrade().is_some_and(|n| n.id == member)).count();
        let unused = r.letters_grids.len();
        (kept, unused, draw(&mut r, &glowing), draw(&mut Renderer::new(), &glowing))
    });
    assert!(unused < 1100, "the grids that no frame used are dropped: {unused} are left");
    assert_eq!(kept, 1, "the grid of the letter counts as used");
    assert!(again == new, "the glow ends where a new renderer ends it");
}

/// A blurred group that frames draw from its kept raster keeps the letters inside the Crop Marks of its
/// member, and the copies of a repeat inside them, while the renderer has so much other art that it drops
/// what is unused. An Inner Glow around the group added after those frames then ends where a new renderer
/// ends it.
#[test]
fn a_kept_raster_keeps_the_objects_inside_crop_marks_of_its_members() {
    let _fonts = fonts_steady();
    let image = ("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": "type"}));
    let glow = ("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3}));
    let opts = page_options(crate::AntiAlias::Art);
    let draw = |r: &mut Renderer, d: &Document| r.render(d, 480, 480, Affine::scale(8.0), &opts).pixels;
    for in_repeat in [false, true] {
        let mut d = type_page(Point::new(10.37, 40.61), "H", false, std::slice::from_ref(&image));
        let mut marked = Arc::clone(&d.layers[0].children().unwrap()[0]);
        if in_repeat {
            marked = repeated(&mut d, marked, 24.0);
        }
        Arc::make_mut(&mut marked).appearance.effects.push(Effect { id: effects::CROP_MARKS.into(), params: json!({}), visible: true });
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = marked;
        let d = in_group(d, ("blur.gaussian", json!({"radius": 1.0})));
        let glowing = in_group(d.clone(), glow.clone());
        let (unused, again, new) = with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            let _ = draw(&mut r, &d);
            let art = r.fx_arts.used_in(r.stamp).next().cloned().unwrap();
            let copies = r.live.expanded.used_in(r.stamp).next().cloned();
            // No node has these addresses.
            for i in 0..300 {
                r.fx_arts.insert(i, art.clone(), 1, r.stamp);
                if let Some(copies) = &copies {
                    r.live.expanded.insert(i, copies.clone(), 1, r.stamp);
                }
            }
            for _ in 0..8 {
                let _ = draw(&mut r, &d);
            }
            let unused = [r.fx_arts.len(), r.live.expanded.len()];
            (unused, draw(&mut r, &glowing), draw(&mut Renderer::new(), &glowing))
        });
        assert!(unused.iter().max().unwrap() < &256, "the art that no frame used is dropped, in a repeat {in_repeat}: {unused:?} are left");
        assert_eq!(unused[1] > 0, in_repeat, "the copies of the repeat count as used and are kept: {unused:?} are left");
        assert!(again == new, "the glow ends where a new renderer ends it, in a repeat {in_repeat}");
    }
}

/// Exact-pan frames and screen frames share a filtered source raster on whole-pixel-aligned grids,
/// in either draw order and after whole-pixel pans.
#[test]
fn exact_and_screen_frames_share_a_whole_object_raster_on_aligned_grids() {
    let d = doc_with(Rect::new(100.0, 100.0, 10100.0, 110.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((64.0, 40.0)) * Affine::scale(4.0) * Affine::translate((-100.0, -105.0));
    let screen = Rect::new(0.0, 0.0, 128.0, 80.0);
    for exact_first in [false, true] {
        let mut r = Renderer::new();
        let draw = |r: &mut Renderer, view: Affine, exact: bool| {
            if exact { r.render_region_with(&d, view.inverse().transform_rect_bbox(screen), 4.0, &opts) } else { r.render(&d, 128, 80, view, &opts) }
        };
        let _ = draw(&mut r, view, exact_first);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.k < 1.0 && kept.pan.is_some(), "the source raster covers the whole object at a lower resolution");
        let image = kept.image.clone();
        let copy = kept.shown.as_ref().unwrap().1.clone();
        let _ = draw(&mut r, view, !exact_first);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(Arc::ptr_eq(&kept.image, &image), "both frame modes share the filtered source");
        assert!(Arc::ptr_eq(&kept.shown.as_ref().unwrap().1, &copy), "both frame modes share the aligned view copy");
        let panned = Affine::translate((4.0, -4.0)) * view;
        for exact in [exact_first, !exact_first] {
            let pixels = draw(&mut r, panned, exact).pixels;
            let kept = r.pixel_fx.values().next().unwrap();
            assert!(Arc::ptr_eq(&kept.image, &image), "both frame modes keep the source after a whole-pixel pan");
            assert!(pixels == draw(&mut Renderer::new(), panned, exact).pixels, "the shared raster matches a fresh renderer");
        }
    }
}

/// Exact-pan frames filter fresh pixels when a screen frame has resampled a source at a fractional
/// offset, including when trimming keeps only that frame's view copy.
#[test]
fn exact_frames_refuse_fractional_screen_copies_before_and_after_trimming() {
    let d = doc_with(Rect::new(100.0, 100.0, 10100.0, 110.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((64.0, 40.0)) * Affine::scale(4.0) * Affine::translate((-100.0, -105.0));
    let panned = Affine::translate((0.5, 0.5)) * view;
    let region = panned.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, 128.0, 80.0));
    for trim in [false, true] {
        let mut r = Renderer::new();
        let _ = r.render(&d, 128, 80, view, &opts);
        let image = r.pixel_fx.values().next().unwrap().image.clone();
        let screen_pixels = r.render(&d, 128, 80, panned, &opts).pixels;
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(Arc::ptr_eq(&kept.image, &image), "the screen frame reuses the source after a fractional pan");
        let copy = kept.shown.as_ref().unwrap().1.clone();
        if trim {
            let budget = kept.bytes() - super::entries::raster_bytes(&kept.image);
            r.trim_fx_rasters(budget);
            let kept = r.pixel_fx.values().next().unwrap();
            assert!(Arc::ptr_eq(&kept.image, &copy) && kept.pan.is_none(), "trimming keeps only the fractional view copy");
        }
        let pixels = r.render(&d, 128, 80, panned, &opts).pixels;
        assert!(pixels == screen_pixels, "the screen frame keeps drawing the same sampled pixels");
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(Arc::ptr_eq(&kept.image, if trim { &copy } else { &image }), "the screen frame keeps its cached pixels");
        let pixels = r.render_region_with(&d, region, 4.0, &opts).pixels;
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(!Arc::ptr_eq(&kept.image, &image) && !Arc::ptr_eq(&kept.image, &copy), "the exact frame filters fresh pixels");
        assert!(pixels == Renderer::new().render_region_with(&d, region, 4.0, &opts).pixels, "the exact frame matches a fresh renderer");
    }
}

/// A fractional screen copy replaces its whole raster under cache pressure and draws again through
/// the same screen view. Frames without image mips, or with precise or skip_templates enabled,
/// filter again through that view and match a fresh renderer's pixels.
#[test]
fn trimming_keeps_a_fractional_view_copy_for_screen_frames_and_filters_export_frames_again() {
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let screen = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let panned = Affine::translate((0.5, 0.5)) * view;
    for opts in [
        RenderOptions { image_mips: false, ..screen.clone() },
        RenderOptions { precise: true, ..screen.clone() },
        RenderOptions { skip_templates: true, ..screen.clone() },
    ] {
        let mut r = Renderer::new();
        let _ = r.render(&d, 1280, 800, view, &screen);
        let image = r.pixel_fx.values().next().unwrap().image.clone();
        let screen_pixels = r.render(&d, 1280, 800, panned, &screen).pixels;
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(Arc::ptr_eq(&kept.image, &image), "the fractional screen pan reuses the whole raster");
        assert!(kept.shown.as_ref().unwrap().0.serves(panned, Rect::new(0.0, 0.0, 1280.0, 800.0), false), "the copy serves the panned view");
        let copy = kept.shown.as_ref().unwrap().1.clone();
        let budget = kept.bytes() - super::entries::raster_bytes(&kept.image);
        r.trim_fx_rasters(budget);
        assert_eq!(r.pixel_fx.len(), 1);
        let kept = r.pixel_fx.values().next().unwrap();
        assert!(kept.view.is_some() && kept.pan.is_none() && kept.shown.is_none(), "the entry holds only its fractional view copy");
        assert!(Arc::ptr_eq(&kept.image, &copy), "the fractional copy replaces the whole raster");
        let pixels = r.render(&d, 1280, 800, panned, &screen).pixels;
        assert!(Arc::ptr_eq(&r.pixel_fx.values().next().unwrap().image, &copy), "the same screen view draws the copy without filtering again");
        assert!(pixels == screen_pixels, "the promoted copy draws the same screen pixels");
        let pixels = r.render(&d, 1280, 800, panned, &opts).pixels;
        assert!(!r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &copy)), "the non-screen frame filters again");
        assert!(pixels == Renderer::new().render(&d, 1280, 800, panned, &opts).pixels, "the non-screen frame matches a fresh renderer");
    }
}

/// Symbols mapped onto shaded 3D faces count as read symbol art, with the pattern and image art
/// it can hold, on objects, visible appearance items, drawn descendants and opacity-mask art,
/// while the 3D effect is visible.
#[test]
fn mapped_3d_symbols_count_as_read_symbol_art_while_the_effect_is_visible() {
    use crate::effects::{CLASSIC_EXTRUDE, CLASSIC_REVOLVE, EXTRUDE, INFLATE, REVOLVE, ROTATE};

    for id in [EXTRUDE, REVOLVE, ROTATE, INFLATE, CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        for item in [false, true] {
            let mut d = doc_with(Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK, vec![]);
            let art = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0),
            );
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mapped".into(), art: Arc::new(art) });
            let node = d.layers[0].children().unwrap()[0].id;
            let params = if crate::effects::takes_map_art(id) {
                json!({"mapArt": [{"surface": 1, "symbol": "Mapped"}]})
            } else {
                json!({"graphics": [{"symbol": "Mapped"}]})
            };
            let n = d.node_mut(node).unwrap();
            let fx = if item { n.appearance.items[0].effects_mut() } else { &mut n.appearance.effects };
            fx.push(crate::effects::new_effect(id, &json!({})).unwrap());
            assert!(!super::Reads::of(d.node(node).unwrap()).images, "{id}, item {item}: unmapped faces read no symbol art");
            let n = d.node_mut(node).unwrap();
            let fx = if item { n.appearance.items[0].effects_mut() } else { &mut n.appearance.effects };
            fx[0].params = params;
            let reads = super::Reads::of(d.node(node).unwrap());
            assert!(reads.symbols && reads.images, "{id}, item {item}: mapped faces read the symbol art");
            assert!(super::Reads::of(&d.layers[0]).images, "{id}, item {item}: descendants read mapped art");
            let mut hidden = d.node(node).unwrap().clone();
            hidden.visible = false;
            let group = Node::group(d.alloc_id(), vec![Arc::new(hidden)]);
            assert!(!super::Reads::of(&group).symbols, "{id}, item {item}: a hidden child reads no mapped art");
            let mut hidden_group = Node::group(d.alloc_id(), vec![Arc::new(d.node(node).unwrap().clone())]);
            hidden_group.visible = false;
            let group = Node::group(d.alloc_id(), vec![Arc::new(hidden_group)]);
            assert!(!super::Reads::of(&group).symbols, "{id}, item {item}: a hidden ancestor hides mapped art");
            let mut masked = Node::group(d.alloc_id(), vec![]);
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(d.node(node).unwrap().clone(), true)));
            assert!(super::Reads::of(&masked).images, "{id}, item {item}: opacity masks read mapped art");
            {
                let mut extras = masked.extras_mut();
                Arc::make_mut(&mut extras.mask.as_deref_mut().unwrap().art).visible = false;
            }
            assert!(super::Reads::of(&masked).images, "{id}, item {item}: hidden mask roots read mapped art");
            masked.visible = false;
            let group = Node::group(d.alloc_id(), vec![Arc::new(masked)]);
            assert!(super::Reads::of(&group).symbols, "{id}, item {item}: a hidden child's opacity mask reads mapped art");
            if item {
                let mut hidden_item = d.node(node).unwrap().clone();
                match &mut hidden_item.appearance.items[0] {
                    vectorcraft_doc::AppearanceItem::Fill(f) => f.visible = false,
                    vectorcraft_doc::AppearanceItem::Stroke(s) => s.visible = false,
                }
                assert!(!super::Reads::of(&hidden_item).symbols, "{id}: a hidden appearance item reads no mapped art");
            }
            let n = d.node_mut(node).unwrap();
            let fx = if item { n.appearance.items[0].effects_mut() } else { &mut n.appearance.effects };
            fx[0].visible = false;
            assert!(!super::Reads::of(d.node(node).unwrap()).images, "{id}, item {item}: hidden effects do not read mapped art");
            assert!(!super::Reads::of(&d.layers[0]).images, "{id}, item {item}: hidden descendant effects do not read mapped art");
        }
    }
}

/// A visible blend's steps show mapped art inherited from a hidden key. Editing that art
/// filters a raster on the blend or its enclosing group again.
#[test]
fn editing_mapped_symbol_art_on_a_hidden_blend_key_filters_the_raster_again() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeKind, Symbol};

    let _fonts = fonts_steady();
    let _plugins = vectorcraft_plugins::steady::steady_plugins();
    for enclosing_group in [false, true] {
        let mut d = Document::new(200.0, 100.0);
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.9, 0.1, 0.1)), Paint::None, 0.0),
        );
        d.symbols.push(Symbol { dynamic: false, name: "Mapped".into(), art: Arc::new(art) });
        let mut key = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(20.0, 30.0, 40.0, 50.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        key.appearance.effects.push(
            crate::effects::new_effect(
                "threeD.extrude",
                &json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false, "depth": 10, "graphics": [{"symbol": "Mapped"}]}),
            )
            .unwrap(),
        );
        key.visible = false;
        let other = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(140.0, 30.0, 160.0, 50.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(key.clone()), Arc::new(other)], spec });
        assert!(super::Reads::of(&blend).symbols, "visible blend steps read the hidden key's mapped art");
        blend.visible = false;
        assert!(!super::Reads::of(&blend).symbols, "a hidden blend does not draw its keys' mapped art");
        blend.visible = true;
        let mut hidden_group = Node::group(d.alloc_id(), vec![Arc::new(key)]);
        hidden_group.visible = false;
        let mut nested = blend.clone();
        nested.children_mut().unwrap()[0] = Arc::new(hidden_group);
        assert!(super::Reads::of(&nested).symbols, "blend steps also read mapped art in hidden descendants of hidden keys");
        let mut single = blend.clone();
        single.children_mut().unwrap().truncate(1);
        assert!(!super::Reads::of(&single).symbols, "a blend with only one hidden key generates no visible steps");

        let mut root = if enclosing_group { Node::group(d.alloc_id(), vec![Arc::new(blend)]) } else { blend };
        root.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true });
        let root_id = root.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, root).unwrap();
        let opts = RenderOptions { precise: true, background: Some([255, 255, 255, 255]), ..Default::default() };
        let (reused, filtered) = with_fonts_unchanged(|| {
            let mut d = d.clone();
            let mut r = Renderer::new();
            let _ = r.render(&d, 200, 100, Affine::IDENTITY, &opts);
            let kept = r.pixel_fx.values().find(|e| e.node.id() == root_id).unwrap();
            assert!(kept.inputs.reads.symbols, "the kept raster reads the hidden key's mapped art");
            let image = kept.image.clone();
            let _ = r.render(&d, 200, 100, Affine::IDENTITY, &opts);
            let reused = r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image));
            let before = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts);
            Arc::make_mut(&mut d.symbols[0].art).appearance = Appearance::basic(Paint::solid(Color::rgb(0.1, 0.4, 0.9)), Paint::None, 0.0).into();
            let after = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts);
            assert!(before.pixels != after.pixels, "the hidden key's mapped art reaches the blend steps");
            let _ = r.render(&d, 200, 100, Affine::IDENTITY, &opts);
            let filtered = !r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image));
            (reused, filtered)
        });
        assert!(reused, "unchanged mapped art keeps the raster");
        assert!(filtered, "editing only mapped symbol art filters the raster again");
    }
}

/// A plug-in's painted pieces can carry effects that the original objects do not hold, here
/// De-Interlace. A fractional pan draws the parent's kept whole-object raster resampled, between
/// the frames of the whole-pixel pans around it.
#[test]
fn fractional_pans_draw_whole_rasters_containing_plugin_output_resampled() {
    use vectorcraft_plugins::wat as tpl;

    let _fonts = fonts_steady();
    const ID: &str = "test.render.fx.fractional-grid";
    let path = shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 250.0));
    let fill = Paint::solid(Color::BLACK);
    let output = json!({"objects": [{"path": path, "fills": [{"paint": fill,
        "effects": [{"id": "video.deinterlace", "params": {}, "visible": true}]}]}]})
    .to_string();
    let mut manifest: serde_json::Value = serde_json::from_str(&tpl::manifest(ID, "effect", "{}")).unwrap();
    manifest["api"] = json!(3);
    manifest["paintOutput"] = json!(true);
    manifest["appearanceOutput"] = json!(true);
    let module = wat::parse_str(tpl::returning(&manifest.to_string(), &output)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let plugins = vectorcraft_plugins::steady::steady_plugins();

    let mut d = Document::new(100.0, 100.0);
    let mut child = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    child.appearance.effects = vec![Effect { id: format!("plugin.{ID}"), params: json!({}), visible: true }];
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    group.appearance.effects = vec![Effect { id: "sketch.tornEdges".into(), params: json!({}), visible: true }];
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = |dx: f64, dy: f64| Affine::translate((640.0 + dx, 400.0 + dy)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let first = r.render(&d, 1280, 800, view(0.0, 0.0), &opts);
    assert!(lum(first.pixel(640, 400)) < 3 * 64, "the plug-in's black fill is drawn instead of the white source");
    let kept = r.pixel_fx.values().find(|e| e.pan.is_some() && e.k < 1.0).unwrap();
    assert!(kept.inputs.reads.plugins, "the content reads the installed plug-ins");
    let image = kept.image.clone();
    let pixels = r.render(&d, 1280, 800, view(0.5, 0.5), &opts).pixels;
    assert!(r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, &image)), "the fractional pan draws the kept raster");
    let whole = whole_pans_around(&mut r, &d, (1280, 800), view, (0.5, 0.5), &opts);
    let (over, most) = outside_nearby_range(&pixels, &whole.iter().map(Vec::as_slice).collect::<Vec<_>>(), 1280, 1, 2);
    assert_eq!(over, 0, "channel values outside the range the whole-pixel pans around draw, up to {most}");
    drop(plugins);
    assert!(vectorcraft_plugins::registry::remove(ID), "the test plug-in was installed");
}

/// An older shadow gives way before the newest whole-object raster loses its whole image.
#[test]
fn an_older_shadow_is_evicted_before_the_newest_whole_raster_loses_its_whole_image() {
    let shadow_fx = ("stylize.dropShadow", json!({"x": 4, "y": 3, "blur": 2, "opacity": 80}));
    let shadow = doc_with(Rect::new(20.0, 20.0, 40.0, 40.0), Color::BLACK, vec![shadow_fx]);
    let d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&shadow, 200, 200, Affine::scale(2.0), &opts);
    assert_eq!(r.shadows.len(), 1, "the first frame keeps a shadow");
    let _ = r.render(&d, 1280, 800, view, &opts);
    assert_eq!(r.pixel_fx.len(), 1);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.pan.is_some() && kept.k < 1.0 && kept.shown.is_some(), "the whole raster holds its view copy");
    assert!(r.shadows.values().all(|e| e.stamp < kept.stamp), "the shadow is older than the whole raster");
    let image = kept.image.clone();
    let budget = kept.bytes();
    assert!(r.shadows.values().all(|e| e.bytes() > 0), "the shadow and the whole raster together exceed the budget");
    r.trim_fx_rasters(budget);
    assert!(r.shadows.is_empty(), "the older shadow is evicted first");
    assert_eq!(r.pixel_fx.len(), 1);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.pan.is_some() && kept.view.is_none(), "the newest raster stays whole");
    assert!(Arc::ptr_eq(&kept.image, &image), "the newest raster keeps its whole image");
    assert!(kept.shown.is_some(), "the newest raster keeps its view copy");
    assert!(kept.bytes() <= budget, "the remaining entry fits the budget");
}

/// An older whole raster and its view copy give way before a newer whole raster is reduced. A
/// frame's start holds the previous frame's rasters, so the test marks one of two rasters older.
#[test]
fn an_older_whole_raster_is_evicted_before_a_newer_whole_raster_is_reduced() {
    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::BLACK, vec![("sketch.tornEdges", json!({}))]);
    let next = doc_with(Rect::new(300.0, 100.0, 500.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let mut n = (**next.layers[0].children().unwrap().first().unwrap()).clone();
    n.id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-300.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view, &opts);
    assert_eq!(r.pixel_fx.len(), 2, "the view shows both objects");
    assert!(r.pixel_fx.values().all(|e| e.pan.is_some() && e.shown.is_some()), "both whole rasters hold view copies");
    let older_stamp = r.stamp - 1;
    if let Some(e) = r.pixel_fx.values_mut().next() {
        e.stamp = older_stamp;
    }
    let old = r.pixel_fx.values().find(|e| e.stamp == older_stamp).unwrap();
    let kept = r.pixel_fx.values().find(|e| e.stamp > older_stamp).unwrap();
    let newest_stamp = kept.stamp;
    let image = kept.image.clone();
    let copy = kept.shown.as_ref().unwrap().1.clone();
    let budget = kept.bytes();
    assert!(old.bytes() > super::entries::raster_bytes(&old.image), "reducing the older raster leaves the cache over budget");
    r.trim_fx_rasters(budget);
    assert_eq!(r.pixel_fx.len(), 1, "the older entry is evicted");
    let kept = r.pixel_fx.values().next().unwrap();
    assert_eq!(kept.stamp, newest_stamp);
    assert!(kept.pan.is_some() && kept.view.is_none(), "the newer raster stays whole");
    assert!(Arc::ptr_eq(&kept.image, &image), "the newer raster keeps its whole image");
    assert!(Arc::ptr_eq(&kept.shown.as_ref().unwrap().1, &copy), "the newer raster keeps its view copy");
    assert!(kept.bytes() <= budget, "the remaining entry fits the budget");
}

/// A whole raster is reduced before a shadow drawn in the same frame is evicted.
#[test]
fn a_whole_raster_is_reduced_before_a_shadow_of_the_same_stamp_is_evicted() {
    let shadow_fx = ("stylize.dropShadow", json!({"x": 0.25, "y": 0.25, "blur": 0.5, "opacity": 80}));
    let shadow = doc_with(Rect::new(292.0, 174.0, 293.0, 175.0), Color::BLACK, vec![shadow_fx]);
    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), vec![("sketch.tornEdges", json!({}))]);
    let mut n = (**shadow.layers[0].children().unwrap().first().unwrap()).clone();
    n.id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::translate((640.0, 400.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 800, view, &opts);
    assert_eq!(r.shadows.len(), 1);
    assert_eq!(r.pixel_fx.len(), 1);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.pan.is_some() && kept.shown.is_some(), "the whole raster holds its view copy");
    let shadow = r.shadows.values().next().unwrap();
    assert_eq!(shadow.stamp, kept.stamp, "both effects are drawn in the same frame");
    let copy = kept.shown.as_ref().unwrap().1.clone();
    let budget = shadow.bytes() + kept.bytes() - super::entries::raster_bytes(&kept.image);
    assert!(shadow.bytes() > 0, "the shadow occupies cache space");
    r.trim_fx_rasters(budget);
    assert_eq!(r.shadows.len(), 1, "the shadow stays cached");
    assert_eq!(r.pixel_fx.len(), 1, "the reduced raster stays cached");
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.view.is_some() && kept.pan.is_none() && kept.shown.is_none(), "the entry holds only its view copy");
    assert_eq!(kept.k, 1.0);
    assert!(Arc::ptr_eq(&kept.image, &copy), "the copy replaces the whole raster");
    assert!(kept.bytes() + r.shadows.values().map(|e| e.bytes()).sum::<usize>() <= budget, "both entries fit the budget");
}

#[test]
fn a_drag_glow_fallback_cannot_be_spliced_into_a_still_frame() {
    let doc = doc_with(
        Rect::new(20.0, 20.0, 40.0, 40.0),
        Color::BLACK,
        vec![
            ("stylize.outerGlow", json!({"blur": 1.3, "color": "#ff0000", "opacity": 100, "mode": "normal"})),
            ("stylize.outerGlow", json!({"blur": 1.0, "color": "#0000ff", "opacity": 100, "mode": "normal"})),
        ],
    );
    let view = Affine::translate((600.0, 600.0)) * Affine::scale(40.0) * Affine::translate((-30.0, -30.0));
    let mut still = Renderer::new();
    still.threads = 2;
    let still_pixels = still.render(&doc, 1200, 1200, view, &RenderOptions::default()).pixels;
    assert_eq!(still.stats.view_sized, 0, "the still frame draws both whole rasters");

    let mut drag = Renderer::new();
    drag.threads = 2;
    let opts = RenderOptions { interacting: true, dragging: true, ..Default::default() };
    let drag_pixels = drag.render(&doc, 1200, 1200, view, &opts).pixels;
    assert_eq!(drag.stats.previewed, 0, "the fallback filter fits the drag budget without downsampling");
    assert!(drag_pixels != still_pixels, "a glow over the first glow differs from the fallback filter");
    assert!(drag.stats.view_sized > 0, "the fallback must replace the whole frame");
}

/// While interacting, a group holding a symbol instance whose art lies outside the 20 × 20
/// square around the origin draws its drop shadow from the raster of an earlier frame. The
/// shadow is made from the instance's art, which the renderer measures the group's content by.
#[test]
fn a_moved_group_draws_the_shadow_of_the_instance_art_in_it_while_interacting() {
    let _fonts = fonts_steady();
    let mut base = Document::new(100.0, 100.0);
    let orange = Appearance::basic(Paint::solid(Color::rgb(0.9, 0.4, 0.1)), Paint::None, 0.0);
    let art = Node::path(base.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 130.0, 126.0)), orange);
    base.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: std::sync::Arc::new(art) });
    // The instance draws the art from (20, 20) to (50, 46), and the 20 × 20 square around the
    // origin from (-90, -90) to (-70, -70).
    let xf = Affine::translate((-80.0, -80.0));
    let instance = Node::new(base.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Far".into(), xf });
    let mut group = Node::group(base.alloc_id(), vec![std::sync::Arc::new(instance)]);
    let shadow = json!({"x": 4, "y": 3, "blur": 2, "opacity": 80});
    group.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
    let (id, l) = (group.id, base.layers[0].id);
    base.insert(Some(l), 0, group).unwrap();
    // The group moved from where it started, as each frame of a drag moves it.
    let moved = |dx: f64, dy: f64| {
        let mut d = base.clone();
        d.node_mut(id).unwrap().transform(Affine::translate((dx, dy)), false);
        d
    };
    let (view, still) = (Affine::scale(2.0), RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    let live = RenderOptions { interacting: true, ..still.clone() };
    let fresh = |d: &Document| Renderer::new().render(d, 200, 200, view, &still);
    // Content that shows a symbol reads the fonts, so the frames come from a run in which the
    // fonts stayed the same.
    let moves = [(3.0, 0.0), (5.5, 2.0)];
    let (first, frames) = with_fonts_unchanged(|| {
        let mut r = Renderer::new();
        let first = r.render(&base, 200, 200, view, &still);
        let frames = moves.map(|(dx, dy)| {
            let d = moved(dx, dy);
            let frame = r.render(&d, 200, 200, view, &live).pixels;
            (r.stats.moved, frame == fresh(&d).pixels)
        });
        (first, frames)
    });
    assert!(first.pixels == fresh(&base).pixels);
    // The shadow, 4 pt right of the art's right edge at x 50, at (104, 70) in pixels.
    assert!(lum(first.pixel(104, 70)) < WHITE, "{:?}", first.pixel(104, 70));
    // Moves on whole pixels (2 a point): the moved shadow lies where a fresh renderer draws it.
    for ((dx, dy), (count, same)) in moves.into_iter().zip(frames) {
        assert_eq!(count, 1, "the shadow moved by ({dx}, {dy})");
        assert!(same, "moved by ({dx}, {dy})");
    }
}

/// A gradient bar with a drop shadow in a symbol with 9-slice guides, across the guides of an
/// instance scaled twice across: the bar is drawn cell by cell, and its shadow still shows past
/// the bar's right end, where the right cell ends.
#[test]
fn a_shadow_on_art_across_nine_slice_guides_reaches_past_the_outer_cells() {
    let _fonts = fonts_steady();
    let mut d = Document::new(300.0, 200.0);
    let gradient = Paint::Gradient(Box::new(vectorcraft_doc::color::GradientPaint::new(Default::default())));
    let frame = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let mut bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
    let shadow = json!({"x": 8, "y": 0, "blur": 0, "opacity": 100});
    bar.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
    let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(frame), std::sync::Arc::new(bar)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bar".into(), art: std::sync::Arc::new(art) });
    d.set_symbol_nine_slice("Bar", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let xf = Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.0);
    let instance = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Bar".into(), xf });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let out = Renderer::new().render(&d, 300, 200, Affine::IDENTITY, &opts);
    // The bar runs from x 20 to 220 and y 60 to 80; its shadow, 8 pt to the right, to x 228.
    assert!(lum(out.pixel(224, 70)) < WHITE, "{:?}", out.pixel(224, 70));
    assert_eq!(lum(out.pixel(232, 70)), WHITE, "{:?}", out.pixel(232, 70));
}

/// While interacting, a raster moves with its object only when the content's pixels (for a
/// shadow, their alpha) and the effects stayed the same (#1257): a new fill color under
/// Craquelure, other effect settings, a pattern fill that stays on the page, a resized object,
/// art added beyond the old raster, a changed Feather outline and De-Interlace run the effects
/// again. A shadow keeps its raster under a new fill color.
#[test]
fn moved_rasters_need_the_same_content_and_effects() {
    let _fonts = fonts_steady();
    let (view, still) = (Affine::scale(2.0), RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    let live = RenderOptions { interacting: true, ..still.clone() };
    // `before` drawn, then `after` while interacting: the rasters drawn moved, and whether the
    // frame is what a fresh renderer draws. Content painted with a pattern reads the fonts, so
    // the counts come from a run in which the fonts stayed the same.
    let drag = |before: &Document, after: &Document| {
        with_fonts_unchanged(|| {
            let mut r = Renderer::new();
            let _ = r.render(before, 200, 200, view, &still);
            let frame = r.render(after, 200, 200, view, &live).pixels;
            (r.stats.moved, frame == Renderer::new().render(after, 200, 200, view, &still).pixels)
        })
    };
    // `d`'s object moved 5, 3 (10, 6 pixels), then changed by `edit`.
    let moved = |d: &Document, patterns: bool, edit: &dyn Fn(&mut Node)| {
        let mut d = d.clone();
        let id = d.layers[0].children().unwrap()[0].id;
        let n = d.node_mut(id).unwrap();
        n.transform(Affine::translate((5.0, 3.0)), vectorcraft_doc::Scaling { patterns, ..Default::default() });
        edit(n);
        d
    };
    let cracks = || vec![("texture.craquelure", json!({"crackSpacing": 6}))];
    let base = doc_with(Rect::new(20.0, 20.0, 50.0, 46.0), Color::rgb(0.9, 0.4, 0.1), cracks());
    assert_eq!(drag(&base, &moved(&base, false, &|_| {})), (1, true), "moved");
    let recolor = |n: &mut Node| n.appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb(0.1, 0.4, 0.9));
    assert_eq!(drag(&base, &moved(&base, false, &recolor)), (0, true), "recolored");
    let spacing = |n: &mut Node| n.appearance.effects[0].params = json!({"crackSpacing": 9});
    assert_eq!(drag(&base, &moved(&base, false, &spacing)), (0, true), "other effect settings");
    let resize = |n: &mut Node| n.transform(Affine::scale_about(1.5, craft_geom::Point::new(25.0, 23.0)), false);
    assert_eq!(drag(&base, &moved(&base, false, &resize)), (0, true), "resized");
    // A square added beyond the old raster leaves the content inside it as it was.
    let beyond = |n: &mut Node| {
        if let vectorcraft_doc::NodeKind::Path { path, .. } = &mut n.kind {
            path.subpaths.extend(shapes::rectangle(Rect::new(75.0, 30.0, 80.0, 35.0)).subpaths);
        }
    };
    assert_eq!(drag(&base, &moved(&base, false, &beyond)), (0, true), "art added beyond the old raster");
    // At 72 ppi, De-Interlace works on lines 1 point tall. The object moves 3 points down, so
    // De-Interlace makes its other field again.
    let fields = doc_with(Rect::new(20.0, 20.0, 50.0, 46.0), Color::rgb(0.9, 0.4, 0.1), vec![("video.deinterlace", json!({}))]);
    assert_eq!(drag(&fields, &moved(&fields, false, &|_| {})), (0, true), "De-Interlace");
    // A pattern fill: its tiles stay on the page unless they move with the object.
    let mut tiled = base.clone();
    let red = Node::path(
        vectorcraft_doc::NodeId(900),
        shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let mut def = vectorcraft_doc::pattern::PatternDef::new("Dots", vec![std::sync::Arc::new(red)]);
    def.tile = Rect::new(0.0, 0.0, 7.0, 7.0);
    tiled.patterns.push(def);
    let id = tiled.layers[0].children().unwrap()[0].id;
    tiled.node_mut(id).unwrap().appearance.fill_mut().unwrap().paint = vectorcraft_doc::pattern::pattern_paint("Dots");
    assert_eq!(drag(&tiled, &moved(&tiled, false, &|_| {})), (0, true), "tiles that stay on the page");
    assert_eq!(drag(&tiled, &moved(&tiled, true, &|_| {})), (1, true), "tiles that move with the object");
    // Feather clips to the outline: a notch in the top edge where the tiles paint nothing
    // (x 29 to 33 and y 20 to 24 once moved) leaves the content's pixels as they were.
    let mut feathered = tiled.clone();
    feathered.node_mut(id).unwrap().appearance.effects = vec![Effect { id: "stylize.feather".into(), params: json!({"radius": 3}), visible: true }];
    assert_eq!(drag(&feathered, &moved(&feathered, true, &|_| {})), (1, true), "feathered");
    let notch = |n: &mut Node| {
        let mut bp = craft_geom::BezPath::new();
        bp.move_to((25.0, 23.0));
        for p in [(30.0, 23.0), (30.5, 23.6), (31.5, 23.6), (32.0, 23.0), (55.0, 23.0), (55.0, 49.0), (25.0, 49.0)] {
            bp.line_to(p);
        }
        bp.close_path();
        if let vectorcraft_doc::NodeKind::Path { path, .. } = &mut n.kind {
            *path = craft_geom::PathData::from_bezpath(&bp);
        }
    };
    assert_eq!(drag(&feathered, &moved(&feathered, true, &notch)), (0, true), "a notch in the feathered outline");
    // A shadow is made from the silhouette's alpha: recolored, the object takes its shadow
    // along; notched, the object makes its shadow again.
    let shadowed =
        doc_with(Rect::new(20.0, 20.0, 50.0, 46.0), Color::rgb(0.9, 0.4, 0.1), vec![("stylize.dropShadow", json!({"x": 4, "y": 3, "blur": 2}))]);
    assert_eq!(drag(&shadowed, &moved(&shadowed, false, &recolor)), (1, true), "a shadow under a new color");
    assert_eq!(drag(&shadowed, &moved(&shadowed, false, &notch)), (0, true), "a shadow under a notch");
    // A shadow with Darkness is made from the object's colors: recolored, it is made again.
    let shaded = doc_with(
        Rect::new(20.0, 20.0, 50.0, 46.0),
        Color::rgb(0.9, 0.4, 0.1),
        vec![("stylize.dropShadow", json!({"x": 4, "y": 3, "blur": 2, "shade": "darkness", "darkness": 50}))],
    );
    assert_eq!(drag(&shaded, &moved(&shaded, false, &|_| {})), (1, true), "a shadow with Darkness, moved");
    assert_eq!(drag(&shaded, &moved(&shaded, false, &recolor)), (0, true), "a shadow with Darkness under a new color");
}

/// A raster made over moved rasters counts as moved itself (#1257): a group with a drop shadow
/// and Gaussian Blur of its own, whose filtered member moves by parts of a pixel while the
/// other member stays, draws after the drag what a fresh renderer draws.
#[test]
fn rasters_made_over_moved_rasters_count_as_moved() {
    let mut d = Document::new(100.0, 100.0);
    let fill = |c: Color| Appearance::basic(Paint::solid(c), Paint::None, 0.0);
    let (sid, mid, gid) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let still = Node::path(sid, shapes::rectangle(Rect::new(60.0, 60.0, 80.0, 80.0)), fill(Color::rgb(0.1, 0.5, 0.2)));
    let mut member = Node::path(mid, shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 46.0)), fill(Color::rgb(0.9, 0.4, 0.1)));
    member.appearance.effects = vec![Effect { id: "texture.craquelure".into(), params: json!({"crackSpacing": 6}), visible: true }];
    let mut group = Node::group(gid, vec![std::sync::Arc::new(still), std::sync::Arc::new(member)]);
    group.appearance.effects = vec![
        Effect { id: "stylize.dropShadow".into(), params: json!({"x": 4, "y": 3, "blur": 2}), visible: true },
        Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true },
    ];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let (view, opts) = (Affine::scale(2.0), RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    let mut r = Renderer::new();
    let _ = r.render(&d, 200, 200, view, &opts);
    let mut moved = d.clone();
    moved.node_mut(mid).unwrap().transform(Affine::translate((3.3, 1.2)), false);
    let _ = r.render(&moved, 200, 200, view, &RenderOptions { interacting: true, ..opts.clone() });
    assert!(r.stats.moved > 0, "the member's filtered content moved");
    let after = r.render(&moved, 200, 200, view, &opts).pixels;
    assert!(after == Renderer::new().render(&moved, 200, 200, view, &opts).pixels, "the frame after the drag");
}

/// Reproduce #1257's moving, filtered rectangle: the first frame renders as before a drag,
/// and the next eight render as the canvas renders a drag's frames (`interacting`). Then the
/// eighth position renders as the canvas renders the frame after the drag, and that frame
/// renders once more with every raster cached. Both draw what a fresh renderer draws.
/// Run with `cargo test -p vectorcraft-render texture_drag_perf -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing probe; wall-clock performance depends on machine load"]
fn texture_drag_perf() {
    for effect in ["texture.craquelure", "texture.mosaicTiles", "texture.stainedGlass"] {
        let mut base = Document::new(600.0, 500.0);
        base.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let (layer, id) = (base.layers[0].id, base.alloc_id());
        let mut n = Node::path(
            id,
            shapes::rectangle(Rect::new(100.0, 100.0, 309.298, 370.938)),
            Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), Paint::solid(Color::BLACK), 1.0),
        );
        n.appearance.effects = vec![
            Effect { id: "stylize.roundCorners".into(), params: json!({"radius": 25.175}), visible: true },
            Effect { id: effect.into(), params: json!({}), visible: true },
        ];
        base.insert(Some(layer), 0, n).unwrap();
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let live = RenderOptions { interacting: true, ..opts.clone() };
        let view = Affine::scale(1.9007 * 1.5);
        let mut r = Renderer::new();
        r.threads = crate::default_threads();
        let (mut ms, mut doc) = (vec![], base.clone());
        for frame in 0..9 {
            doc = base.clone();
            doc.node_mut(id).unwrap().transform(Affine::translate((3.0 + f64::from(frame) * 0.75, f64::from(frame) * 0.5)), false);
            let start = std::time::Instant::now();
            let image = r.render(&doc, 1800, 1500, view, if frame > 0 { &live } else { &opts });
            let time = start.elapsed().as_secs_f64() * 1000.0;
            if frame > 0 {
                ms.push(time);
            }
            std::hint::black_box(image);
        }
        let mut time = |o: &RenderOptions| {
            let start = std::time::Instant::now();
            let image = r.render(&doc, 1800, 1500, view, o);
            (start.elapsed().as_secs_f64() * 1000.0, image.pixels)
        };
        let ((after, after_px), (again, again_px)) = (time(&opts), time(&opts));
        let fresh = Renderer::new().render(&doc, 1800, 1500, view, &opts).pixels;
        assert!(after_px == fresh && again_px == fresh, "{effect}: the frame after the drag draws what a fresh renderer draws");
        ms.sort_by(f64::total_cmp);
        println!(
            "{effect}: moved CMYK rounded rectangle at 190.07%, DPI 1.5, 1800x1500: median {:.2} ms; samples {ms:?}; the frame after the drag {after:.2} ms, that frame again {again:.2} ms",
            (ms[3] + ms[4]) * 0.5
        );
    }
}

/// Reproduce #2558's drag of a textured or blurred rectangle when zoomed in, in a 2560 × 1440
/// view centered on the rectangle: the first frame renders as before a drag, and the next eight
/// render as a drag's frames, once with `interacting` alone and once with `dragging` as well (as
/// the canvas renders them). Then the eighth position renders as the canvas renders the frame
/// after the drag, which draws what a fresh renderer draws.
/// Run with `cargo test -p vectorcraft-render zoomed_drag_perf -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing probe; wall-clock performance depends on machine load"]
fn zoomed_drag_perf() {
    let sets: [(&str, Vec<(&str, serde_json::Value)>); 3] = [
        ("Texturizer", vec![("texture.texturizer", json!({}))]),
        ("Gaussian Blur 8 pt", vec![("blur.gaussian", json!({"radius": 8}))]),
        ("Drop Shadow and Craquelure", vec![("stylize.dropShadow", json!({"blur": 7})), ("texture.craquelure", json!({}))]),
    ];
    for (name, effects) in sets {
        for zoom in [1.0, 4.0, 16.0, 64.0] {
            let base = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::rgb(0.9, 0.4, 0.1), effects.clone());
            let id = base.layers[0].children().unwrap()[0].id;
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let view = Affine::translate((1280.0, 720.0)) * Affine::scale(zoom) * Affine::translate((-200.0, -175.0));
            for dragging in [false, true] {
                let live = RenderOptions { interacting: true, dragging, ..opts.clone() };
                let mut r = Renderer::new();
                r.threads = crate::default_threads();
                let (mut ms, mut doc) = (vec![], base.clone());
                for frame in 0..9 {
                    doc = base.clone();
                    let by = (f64::from(frame) * 0.75 / zoom, f64::from(frame) * 0.5 / zoom);
                    doc.node_mut(id).unwrap().transform(Affine::translate(by), false);
                    let start = std::time::Instant::now();
                    std::hint::black_box(r.render(&doc, 2560, 1440, view, if frame > 0 { &live } else { &opts }));
                    if frame > 0 {
                        ms.push(start.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                let previewed = r.stats.previewed;
                let start = std::time::Instant::now();
                let still = r.render(&doc, 2560, 1440, view, &opts);
                let after = start.elapsed().as_secs_f64() * 1000.0;
                let fresh = Renderer::new().render(&doc, 2560, 1440, view, &opts);
                assert!(still.pixels == fresh.pixels, "{name} at {zoom}x, dragging {dragging}: the frame after the drag");
                ms.sort_by(f64::total_cmp);
                println!(
                    "{name} at {:.0}%, dragging {dragging}: drag frames median {:.1} ms (min {:.1}, max {:.1}), {previewed} previewed; the frame after the drag {after:.1} ms",
                    zoom * 100.0,
                    (ms[3] + ms[4]) * 0.5,
                    ms[0],
                    ms[7],
                );
            }
        }
    }
}

#[test]
fn photoshop_filters_on_content_larger_than_the_budget() {
    // Zoomed in 200×: the 40 pt square covers 8000 × 8000 px around a 200 × 200 view.
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let view = Affine::translate((100.0, 100.0)) * Affine::scale(200.0) * Affine::translate((-70.0, -50.0));
    for (id, p) in [("sharpen.unsharpMask", json!({"amount": 200})), ("blur.smart", json!({})), ("blur.radial", json!({"quality": "draft"}))] {
        let d = doc_with(Rect::new(30.0, 30.0, 70.0, 70.0), Color::rgb(0.2, 0.4, 0.8), vec![(id, p)]);
        let img = Renderer::new().render(&d, 200, 200, view, &opts);
        // The view shows the square's right side half way down: inside left, outside right.
        assert!(lum(img.pixel(40, 100)) < 600, "{id}: inside {:?}", img.pixel(40, 100));
        assert!(lum(img.pixel(190, 100)) >= WHITE - 3 * 25, "{id}: outside {:?}", img.pixel(190, 100));
    }
}

/// In a CMYK document, where each ink plane is drawn alone, Glowing Edges draws the line between
/// two colors without black ink, on black.
#[test]
fn glowing_edges_show_their_lines_in_a_cmyk_document() {
    let mut d = Document::new(100.0, 60.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let halves = [(10.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), (50.0, Color::cmyk(0.0, 1.0, 0.0, 0.0))].map(|(x, color)| {
        let half = shapes::rectangle(Rect::new(x, 10.0, x + 40.0, 50.0));
        Node::path(d.alloc_id(), half, Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    });
    let mut group = Node::group(d.alloc_id(), halves.map(Arc::new).to_vec());
    group.appearance.effects.push(Effect { id: "stylize.glowingEdges".into(), params: json!({}), visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let img = Renderer::new().render(&d, 400, 240, Affine::scale(4.0), &RenderOptions::default());
    let light = |x: u32| img.pixel(x, 120)[..3].iter().map(|v| u32::from(*v)).sum::<u32>();
    assert!(light(201) > 3 * 150, "the line between the halves: {:?}", img.pixel(201, 120));
    assert!(light(120) < 3 * 60 && light(280) < 3 * 60, "black beside it: {:?} {:?}", img.pixel(120, 120), img.pixel(280, 120));
}

/// Diffuse Glow leaves black ink alone in a CMYK document: it doesn't turn into other inks.
#[test]
fn diffuse_glow_keeps_black_ink_in_a_cmyk_document() {
    let color = |glow: bool| {
        let mut d = Document::new(100.0, 100.0);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let black = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), black);
        if glow {
            n.appearance.effects.push(Effect { id: "distort.diffuseGlow".into(), params: json!({"graininess": 0}), visible: true });
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default()).pixel(50, 50)
    };
    assert_eq!(color(true), color(false));
}

/// The content drawn for the effects after it holds all that they take colors from.
#[test]
fn a_view_keeps_the_content_that_glass_after_it_shifts_in() {
    let view = Rect::new(0.0, 0.0, 10.0, 10.0);
    let fx = |id: &str, params: serde_json::Value| vectorcraft_effects::raster_effects(&[Effect { id: id.into(), params, visible: true }]);
    let glass = fx("distort.glass", json!({"distortion": 20}));
    let whole = view.inflate(1000.0, 1000.0);
    let window = |fx: &[_], px: f64| super::raster::carried_window(view, whole, fx, 1.0, px);
    assert_eq!(window(&glass, 0.0), view.inflate(60.0, 60.0));
    let shadow = fx("stylize.dropShadow", json!({}));
    let past = window(&shadow, 0.0).x1 - view.x1;
    assert!(past > 0.0, "a shadow paints past the content");
    let both = window(&[glass, shadow].concat(), 0.0);
    assert_eq!(both, view.inflate(60.0 + past, 60.0 + past));
    // Half of a 1 pt line and half of a 1 pt square, a pixel of a coarse raster more, and the
    // coverage up to 2.5 pixels each way from there.
    let edges = fx("stylize.glowingEdges", json!({"edgeWidth": 1, "smoothness": 1}));
    let far = 4.0 + 7.5 * std::f64::consts::SQRT_2;
    assert!((window(&edges, 3.0).x1 - view.x1 - far).abs() < 1e-9, "{:?}", window(&edges, 3.0));
}

#[test]
fn the_window_before_a_narrow_step_reaches_the_adjacent_pixel() {
    let view = Rect::new(0.0, 0.0, 10.0, 10.0);
    let whole = view.inflate(100.0, 100.0);
    let fx = |id: &str, params: serde_json::Value| vectorcraft_effects::raster_effects(&[Effect { id: id.into(), params, visible: true }]);
    let window = |fx: &[_], px: f64| super::raster::carried_window(view, whole, fx, 1.0, px);
    for (id, params) in [
        ("blur.gaussian", json!({"radius": 0.5})),
        ("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 0.5})),
        ("sharpen.unsharpMask", json!({"radius": 0.1})),
        // Mosaic Tiles blurs nothing, but lights each pixel by the ones above and below it.
        ("texture.mosaicTiles", json!({})),
    ] {
        let after = fx(id, params);
        for px in [1.0, 4.0] {
            let needed = view.inflate(px, px);
            let drawn = window(&after, px);
            assert_eq!(drawn.intersect(needed), needed, "{id} with {px} pt pixels: {drawn:?}");
        }
    }
    let wide = fx("blur.gaussian", json!({"radius": 10.0}));
    assert_eq!(window(&wide, 1.0), window(&wide, 4.0));
    // Diffuse Glow blurs tones that the coverage around each pixel decides: past its 30 pt reach, the
    // adjacent pixel, and the pixels around that one.
    let glow = fx("distort.diffuseGlow", json!({"glowAmount": 10}));
    let around = glow[0].pixels_around();
    assert!(around > 0.0);
    let past = window(&glow, 40.0).x1 - view.x1;
    assert!((past - 40.0 * (1.0 + around)).abs() < 1e-9, "{past} pt around the view, for {around} pixels 40 pt wide");
    // Craquelure softens tones that it has softened, and reads its surface a pixel farther.
    let past = window(&fx("texture.craquelure", json!({"crackSpacing": 5})), 12.0).x1 - view.x1;
    assert!(past >= 3.0 * 12.0 - 1e-9, "{past} pt around the view, for pixels 12 pt wide");
}

/// Zoomed out to an eighth, Crosshatch's hatching reaches as many pixels as at full size, so a view
/// of part of an object too large to draw whole is drawn from more of it than the strokes are long.
/// The step in tone lies 6 pixels right of the last one in view.
#[test]
fn a_zoomed_out_view_of_crosshatch_matches_the_whole_object() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    let mut d = Document::new(1600.0, 480.0);
    let halves = [(0.0, 208.0, 128.0), (208.0, 1600.0, 255.0)].map(|(x0, x1, tone)| {
        let half = shapes::rectangle(Rect::new(x0, 0.0, x1, 480.0));
        let gray = Paint::solid(Color::rgb(tone / 255.0, tone / 255.0, tone / 255.0));
        Arc::new(Node::path(d.alloc_id(), half, Appearance::basic(gray, Paint::None, 0.0)))
    });
    let mut group = Node::group(d.alloc_id(), halves.to_vec());
    let params = json!({"strokeLength": 3, "sharpness": 20, "strength": 3});
    group.appearance.effects.push(Effect { id: "brushStrokes.crosshatch".into(), params, visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let opts = RenderOptions::default();
    let whole = Renderer::new().render(&d, 200, 60, Affine::scale(0.125), &opts);
    assert_ne!(whole.pixel(20, 30), whole.pixel(11, 30), "the step shows 6 pixels away");
    let mut r = Renderer::new();
    let budget = PIXEL_CONTENT_BUDGET.replace(5_000.0);
    let part = r.render(&d, 10, 10, Affine::translate((-11.0, -25.0)) * Affine::scale(0.125), &opts);
    PIXEL_CONTENT_BUDGET.set(budget);
    assert!(r.stats.view_sized > 0, "the view draws part of the object");
    for (x, y) in (0..10).flat_map(|x| (0..10).map(move |y| (x, y))) {
        assert_eq!(part.pixel(x, y), whole.pixel(x + 11, y + 25), "at {x}, {y}");
    }
}

/// The content drawn for the Brush Strokes filters after it holds the colors they carry into view,
/// some pixels more than the strokes are long.
#[test]
fn the_window_before_a_brush_stroke_filter_grows_by_its_pixels() {
    use super::raster::carried_window;
    let view = Rect::new(0.0, 0.0, 10.0, 10.0);
    let crosshatch = Effect { id: "brushStrokes.crosshatch".into(), params: json!({"strength": 3}), visible: true };
    let after = vectorcraft_effects::raster_effects(&[crosshatch]);
    let past = |px: f64| carried_window(view, view, &after, 1.0, px).x1 - view.x1;
    let (small, wide) = (past(1.0), past(8.0));
    assert!(wide - small >= 7.0 * 8.0, "{small} with pixels a point wide, {wide} with 8 points");
}

/// A raster cropped to a view holds the pixels its effects look across, as wide as they are in the
/// raster that goes that far around the view: after many effects, and past a wide blur zoomed far
/// in, where they are over 64 device pixels wide. When no raster can hold them, the content is not
/// cropped.
#[test]
fn a_raster_cropped_to_the_view_holds_the_pixels_its_effects_look_across() {
    use super::pixels::crop_budget;
    use super::raster::{looks_around, view_margin};
    let crosshatch = Effect { id: "brushStrokes.crosshatch".into(), params: json!({"strength": 3}), visible: true };
    let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 1000}), visible: true };
    let after_blur = vec![blur, crosshatch.clone()];
    let edges = Effect { id: "stylize.glowingEdges".into(), params: json!({"edgeWidth": 1, "smoothness": 1}), visible: true };
    let glass = Effect { id: "distort.glass".into(), params: json!({}), visible: true };
    let after_edges = [vec![edges; 6], vec![glass]].concat();
    let side = f64::from(crate::MAX_RASTER_SIDE);
    let (w, h) = (2000.0, 1000.0);
    for (name, effects, px, dragging, at_least) in [
        ("one", vec![crosshatch.clone()], 8.0, false, 1.0),
        ("a hundred", vec![crosshatch.clone(); 100], 8.0, false, 2.0),
        ("a blur zoomed in", after_blur.clone(), 1.0 / 640.0, false, 65.0),
        ("ten in a drag", vec![crosshatch.clone(); 10], 8.0, true, 2.0),
        ("a blur in a drag", after_blur, 1.0 / 640.0, true, 65.0),
        ("Glass after Glowing Edges", after_edges.clone(), 0.5, false, 1.0),
        ("Glass after Glowing Edges in a drag", after_edges, 0.5, true, 1.0),
    ] {
        let chain = vectorcraft_effects::raster_effects(&effects);
        assert_eq!(chain.len(), effects.len(), "{name}");
        let (margin, widest) = view_margin(&chain, 1.0, px, (w, h), crop_budget(dragging)).expect(name);
        // The raster around the view, its edges on whole pixels, and a pixel of it at the scale that fits.
        let (rw, rh) = (w + 2.0 * margin + 1.0, h + 2.0 * margin + 1.0);
        let wide = (rw * rh / crop_budget(dragging)).sqrt().max(rw / side).max(rh / side).max(1.0);
        let looks: f64 = chain.iter().map(|fx| looks_around(fx, 1.0).unwrap() / px).sum();
        let pixels: f64 = chain.iter().map(|fx| fx.pixels_around()).sum();
        assert!(margin >= looks + pixels * wide, "{name}: {margin} px around the view for {looks} px and {pixels} pixels {wide} px wide");
        assert!(widest >= wide && widest >= at_least, "{name}: pixels {wide} px wide, {widest} at most");
    }
    let many = vectorcraft_effects::raster_effects(&vec![crosshatch; 110]);
    assert_eq!(view_margin(&many, 1.0, 8.0, (w, h), crop_budget(false)), None, "their pixels alone take up the budget");
}

#[test]
fn a_raster_cropped_to_the_view_holds_the_neighbor_of_a_narrow_step() {
    use super::pixels::crop_budget;
    use super::raster::{split_window, view_margin, widest_pixel};

    let blur = vectorcraft_effects::RasterFx::GaussianBlur { radius: 0.5, linear: false };
    let budget = crop_budget(true);
    let side = 4.0 * budget.sqrt();
    // The width of the pixels of a raster `margin` around the view.
    let drawn = |side: f64, margin: f64, budget: f64| widest_pixel((side + 2.0 * margin, side + 2.0 * margin), 0.0, budget).unwrap();
    let (margin, widest) = view_margin([&blur], 1.0, 1.0, (side, side), budget).unwrap();
    let wide = drawn(side, margin, budget);
    assert!(wide > 4.0 && margin >= wide, "{margin} px around the view for a pixel {wide} px wide");
    assert!((widest - wide).abs() < 1e-6, "{widest} px at most for a pixel {wide} px wide");
    // The content kept before a split holds that pixel too.
    let (view, whole) = (Rect::new(0.0, 0.0, side, side), Rect::new(-1e6, -1e6, 1e6, 1e6));
    let past = split_window(view, whole, std::slice::from_ref(&blur), 1.0, 1.0, (side, side), budget).x1 - view.x1;
    assert!(past >= wide - 1e-6, "{past} px kept around the view for a pixel {wide} px wide");

    // Craquelure blurs what it has blurred, and reads its surface a pixel farther.
    let cracks = Effect { id: "texture.craquelure".into(), params: json!({"crackSpacing": 2}), visible: true };
    let (margin, _) = view_margin(&vectorcraft_effects::raster_effects(&[cracks]), 1.0, 1.0, (side, side), budget).unwrap();
    let wide = drawn(side, margin, budget);
    assert!(wide > 4.0 && margin >= 3.0 * wide, "{margin} px around the view for pixels {wide} px wide");

    // Mosaic Tiles lights each pixel by the ones above and below it, without a blur.
    let tiles = Effect { id: "texture.mosaicTiles".into(), params: json!({}), visible: true };
    let tiles = vectorcraft_effects::raster_effects(&vec![tiles; 3]);
    let (margin, _) = view_margin(&tiles[..1], 1.0, 1.0, (2.0 * side, 2.0 * side), budget).unwrap();
    let wide = drawn(2.0 * side, margin, budget);
    assert!(wide > 8.0 && margin >= wide, "{margin} px around the view for a pixel {wide} px wide");

    // The pixels that Crosshatch looks across make the raster's wider than the reach of the blur.
    let crosshatch = Effect { id: "brushStrokes.crosshatch".into(), params: json!({"strength": 3}), visible: true };
    let mut chain = vectorcraft_effects::raster_effects(&vec![crosshatch; 7]);
    let (hatching, _) = view_margin(&chain, 1.0, 1.0, (4000.0, 4000.0), 500_000.0).unwrap();
    chain.push(vectorcraft_effects::RasterFx::GaussianBlur { radius: 3.0, linear: false });
    let (margin, widest) = view_margin(&chain, 1.0, 1.0, (4000.0, 4000.0), 500_000.0).unwrap();
    let wide = drawn(4000.0, margin, 500_000.0);
    assert!(wide > 4.5 && (widest - wide).abs() < 1e-6, "{widest} px at most for a pixel {wide} px wide");
    assert!(margin - hatching >= wide - 1e-6, "{margin} px with the blur and {hatching} px without, for a pixel {wide} px wide");

    let side = budget.sqrt() / 2.0;
    // At full size too, a whole pixel for each step narrower than one, past the two spare ones.
    let (margin, widest) = view_margin([&blur], 1.0, 1.0, (side, side), budget).unwrap();
    assert_eq!((margin, widest), (3.0, 1.0));
    let (margin, widest) = view_margin(&tiles, 1.0, 12.0, (side, side), budget).unwrap();
    assert!((margin - 5.0).abs() < 1e-9 && widest == 1.0, "{margin} px around the view for three effects");
    // Steps wider than a pixel add nothing.
    let wide_blur = vectorcraft_effects::RasterFx::GaussianBlur { radius: 10.0, linear: false };
    assert_eq!(view_margin([&wide_blur], 1.0, 1.0, (side, side), budget), Some((17.0, 1.0)));
    // Shadows and glows blur what lies around the view too. An Outer Glow first grows its silhouette by
    // a quarter of a grid pixel.
    for (id, margin) in [("stylize.dropShadow", 17.0), ("stylize.innerGlow", 17.0), ("stylize.outerGlow", 17.25)] {
        let fx = vectorcraft_effects::raster_effects(&[Effect { id: id.into(), params: json!({"blur": 10}), visible: true }]);
        assert_eq!(view_margin(&fx, 1.0, 1.0, (side, side), budget), Some((margin, 1.0)), "{id}");
    }

    // At one raster pixel to the device pixel, each blur in a row reads one pixel farther too.
    let faint = vectorcraft_effects::RasterFx::GaussianBlur { radius: 0.1, linear: false };
    let (margin, widest) = view_margin(&vec![faint; 10], 1.0, 1.0, (100.0, 100.0), 500_000.0).unwrap();
    assert!((margin - 12.0).abs() < 1e-6 && widest == 1.0, "{margin} px around the view for ten blurs, in pixels {widest} px wide");
    let cracks = Effect { id: "texture.craquelure".into(), params: json!({"crackSpacing": 2}), visible: true };
    let chain = vectorcraft_effects::raster_effects(&vec![cracks; 2]);
    let steps: usize = chain.iter().map(|fx| fx.neighbor_steps(12.0).len()).sum();
    let (margin, _) = view_margin(&chain, 1.0, 12.0, (100.0, 100.0), 500_000.0).unwrap();
    assert!(steps >= 4 && margin >= 2.0 + steps as f64 - 1e-6, "{margin} px around the view for {steps} steps");

    // A blur that reaches past the pixel beside it keeps its own reach.
    let blur = vectorcraft_effects::RasterFx::GaussianBlur { radius: 2.0, linear: false };
    assert_eq!(view_margin([&blur], 1.0, 1.0, (100.0, 100.0), 500_000.0), Some((5.0, 1.0)));
}

/// A Rasterize image over the limits is drawn only as far around the view as the effects after it
/// need. Shadows and glows of it look the same in a view of part of the object as in the whole: also
/// where the edge that casts them lies outside the view, and without an edge at the view's own border.
#[test]
fn shadows_and_glows_of_a_cropped_rasterize_image_match_the_whole_object() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::RASTERIZE_BUDGET;
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    // The left third of the image is transparent.
    let rgba: Vec<u8> = (0..120 * 120).flat_map(|i| if i % 120 < 40 { [0, 0, 0, 0] } else { [0, 0, 0, 255] }).collect();
    let png = crate::encode::png::encode(&rgba, 120, 120, &Default::default()).unwrap();
    let opts = RenderOptions { background: Some([128, 128, 128, 255]), ..Default::default() };
    for (id, params, at) in [
        // The view starts 4 px inside the visible pixels, or ends 4 px before them.
        ("stylize.innerGlow", json!({"color": "#ffffff", "mode": "normal", "opacity": 100, "blur": 8}), 64),
        ("stylize.outerGlow", json!({"color": "#ffffff", "mode": "normal", "opacity": 100, "blur": 8}), 26),
        ("stylize.dropShadow", json!({"x": -20, "y": 0, "color": "#ffffff", "mode": "normal", "opacity": 100, "blur": 8}), 10),
    ] {
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("part".into(), ImageBlob::new("image/png", png.clone()));
        let im = ImageObject {
            key: "part".into(),
            width: 120,
            height: 120,
            xf: Affine::translate((20.0, 20.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        let rasterize = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72});
        n.appearance.effects = [("rasterize", rasterize), (id, params)].map(|(id, params)| Effect { id: id.into(), params, visible: true }).to_vec();
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        for threads in [0, 3] {
            let draw = |w: u32, h: u32, view: Affine| {
                let mut r = Renderer::new();
                r.threads = threads;
                let img = r.render(&d, w as _, h as _, view, &opts);
                (img, r.stats.view_sized)
            };
            let (whole, _) = draw(200, 200, Affine::IDENTITY);
            let budgets = (RASTERIZE_BUDGET.replace(5_000.0), PIXEL_CONTENT_BUDGET.replace(5_000.0));
            let (part, view_sized) = draw(30, 30, Affine::translate((-f64::from(at), -70.0)));
            RASTERIZE_BUDGET.set(budgets.0);
            PIXEL_CONTENT_BUDGET.set(budgets.1);
            assert!(view_sized > 0, "{id}, threads {threads}: the view draws part of the object");
            let shown: Vec<_> = (0..30).map(|x| lum(whole.pixel(x + at, 85))).collect();
            assert!(shown.iter().max().unwrap() - shown.iter().min().unwrap() > 20, "{id}, threads {threads}: it shows in the view: {shown:?}");
            for (x, y) in (0..30).flat_map(|x| (0..30).map(move |y| (x, y))) {
                let (a, b) = (lum(part.pixel(x, y)), lum(whole.pixel(x + at, y + 70)));
                assert!(a.abs_diff(b) <= 6, "{id}, threads {threads}, at {x}, {y}: {a} in the view and {b} in the whole object");
            }
        }
    }
}

/// The outline of a path casts its Inner Glow, and a shadow or glow at zero opacity does not show. A
/// wide one takes no room around the view from a Rasterize image over the limits, which stays sharp
/// where the view alone fits the budget.
#[test]
fn a_wide_glow_that_shows_no_pixels_keeps_a_cropped_rasterize_image_sharp() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::{RASTERIZE_BUDGET, shows_pixels};
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for (id, opacity) in [("stylize.innerGlow", 5), ("stylize.dropShadow", 0), ("stylize.outerGlow", 0)] {
        let rasterize = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72});
        let glow = json!({"x": 0, "y": 0, "color": "#ffffff", "mode": "normal", "opacity": opacity, "blur": 60});
        let d = doc_with(Rect::new(20.0, 20.0, 140.0, 140.0), Color::BLACK, vec![("rasterize", rasterize), (id, glow)]);
        let budgets = (RASTERIZE_BUDGET.replace(5_000.0), PIXEL_CONTENT_BUDGET.replace(5_000.0));
        let mut r = Renderer::new();
        // The right edge of the path lies in the middle of the view.
        let part = r.render(&d, 30, 30, Affine::translate((-125.0, -70.0)), &opts);
        RASTERIZE_BUDGET.set(budgets.0);
        PIXEL_CONTENT_BUDGET.set(budgets.1);
        assert!(r.stats.view_sized > 0, "{id}: the view draws part of the object");
        let (inside, outside) = (lum(part.pixel(14, 15)), lum(part.pixel(15, 15)));
        assert!(inside < 60 && outside == WHITE, "{id}: {inside} inside the edge and {outside} outside");
    }
    // The pixels of an image cast its Inner Glow, when that shows.
    for (id, opacity, pixels, outline) in [
        ("stylize.innerGlow", 5, true, false),
        ("stylize.innerGlow", 0, false, false),
        ("stylize.dropShadow", 5, true, true),
        ("stylize.dropShadow", 0, false, false),
        ("stylize.outerGlow", 5, true, true),
        ("stylize.outerGlow", 0, false, false),
    ] {
        let fx = vectorcraft_effects::raster_effects(&[Effect { id: id.into(), params: json!({"opacity": opacity}), visible: true }]);
        assert_eq!(fx.len(), 1, "{id}");
        assert_eq!((shows_pixels(&fx[0], false), shows_pixels(&fx[0], true)), (pixels, outline), "{id} at {opacity}%");
    }
}

/// The content drawn for a Brush Strokes filter after it reaches as far as the pixels of the
/// filter's own raster are wide, which goes past the view: over its budget when the view alone is
/// within it.
#[test]
fn the_window_before_a_brush_stroke_filter_counts_the_raster_past_the_view() {
    use super::raster::{split_window, view_margin};
    let crosshatch = Effect { id: "brushStrokes.crosshatch".into(), params: json!({"strength": 3}), visible: true };
    let after = vectorcraft_effects::raster_effects(&[crosshatch]);
    let (px, size, budget) = (8.0, (200.0, 200.0), 40_001.0);
    let visible = Rect::new(0.0, 0.0, 1600.0, 1600.0);
    let whole = visible.inflate(9000.0, 9000.0);
    let (margin, widest) = view_margin(&after, 1.0, px, size, budget).unwrap();
    assert!(widest > 1.1, "{widest}");
    // Two device pixels of the margin are the raster's own.
    let past = split_window(visible, whole, &after, 1.0, px, size, budget).x1 - visible.x1;
    assert!(past >= (margin - 2.0) * px - 1e-6, "{past} pt around the view, where the filter's raster looks at {margin} px of {px} pt");
    let many = vec![after[0].clone(); 10];
    assert_eq!(split_window(visible, whole, &many, 1.0, px, size, budget), whole, "no raster within the budget holds their pixels");
}

/// The content drawn for the effects after it holds what they look at past the view, and all of the
/// content when one of them looks anywhere in the object, whichever effects surround it.
#[test]
fn the_window_before_an_effect_that_looks_at_the_whole_object_is_the_whole_content() {
    let (view, whole) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(-500.0, -300.0, 900.0, 700.0));
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let window = |effects: &[Effect]| super::raster::carried_window(view, whole, &vectorcraft_effects::raster_effects(effects), 1.0, 1.0);
    // Unsharp Mask keeps the object's shape and looks at three radii around a pixel.
    assert_eq!(window(&[effect("sharpen.unsharpMask", json!({"radius": 10}))]), view.inflate(30.0, 30.0));
    let shadow = effect("stylize.dropShadow", json!({}));
    for id in [
        "brushStrokes.darkStrokes",
        "brushStrokes.inkOutlines",
        "brushStrokes.sumiE",
        "blur.radial",
        "artistic.cutout",
        "sketch.tornEdges",
        "sketch.halftonePattern",
        "sketch.reticulation",
    ] {
        assert_eq!(window(&[effect(id, json!({}))]), whole, "{id}");
        assert_eq!(window(&[shadow.clone(), effect(id, json!({})), shadow.clone()]), whole, "{id} between shadows");
    }
}

/// Dark Strokes turns a share of the whole object black, so a view of its darker part alone shows
/// that part black, also when the filter lies between a Rasterize image over the limits and a
/// shadow, which draw the image only as far as the effects after it need it.
#[test]
fn dark_strokes_after_a_large_rasterize_image_takes_its_shares_from_the_whole_object() {
    use super::pixels::PIXEL_CONTENT_BUDGET;
    use super::raster::RASTERIZE_BUDGET;
    let mut d = Document::new(1600.0, 480.0);
    let tones = [(0.0, 1200.0, 50.0), (1200.0, 1600.0, 100.0)].map(|(x0, x1, tone)| {
        let part = shapes::rectangle(Rect::new(x0, 0.0, x1, 480.0));
        let gray = Paint::solid(Color::rgb(tone / 255.0, tone / 255.0, tone / 255.0));
        Arc::new(Node::path(d.alloc_id(), part, Appearance::basic(gray, Paint::None, 0.0)))
    });
    let mut group = Node::group(d.alloc_id(), tones.to_vec());
    group.appearance.effects = [
        ("rasterize", json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72})),
        ("brushStrokes.darkStrokes", json!({"blackIntensity": 4, "whiteIntensity": 0})),
        ("stylize.dropShadow", json!({})),
    ]
    .map(|(id, params)| Effect { id: id.into(), params, visible: true })
    .to_vec();
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let budgets = (RASTERIZE_BUDGET.replace(5_000.0), PIXEL_CONTENT_BUDGET.replace(5_000.0));
    let scale = Affine::scale(0.125);
    let whole = Renderer::new().render(&d, 200, 60, scale, &RenderOptions::default());
    // The view lies 115 pixels from the lighter tone.
    let part = Renderer::new().render(&d, 10, 10, Affine::translate((-25.0, -25.0)) * scale, &RenderOptions::default());
    RASTERIZE_BUDGET.set(budgets.0);
    PIXEL_CONTENT_BUDGET.set(budgets.1);
    // Both show the darker rectangle, which is opaque.
    assert_eq!(whole.pixel(30, 30)[3], 255, "in the whole object: {:?}", whole.pixel(30, 30));
    assert_eq!(part.pixel(5, 5)[3], 255, "in a view of part of it: {:?}", part.pixel(5, 5));
    // The darker tone, 50 of 255 a channel, turns black.
    assert!(lum(whole.pixel(30, 30)) < 30, "in the whole object: {:?}", whole.pixel(30, 30));
    assert!(lum(part.pixel(5, 5)) < 30, "in a view of part of it: {:?}", part.pixel(5, 5));
}

/// Glowing Edges draws an edge as bright as the change across it, so a zoomed-in frame draws a
/// point's glow as the whole object draws it. The object is a light gray 4 × 80 pt bar beside
/// stripes 0.5 pt wide and 1 pt apart. At 400 % the whole object fits the pixel budget; at 6400 % a
/// 200 × 200 view shows only the bar's right edge, and the stripes lie beyond the view. The pans
/// move the view 10 and 20 pixels, the second within the margin a raster made again at the same
/// zoom keeps.
#[test]
fn glowing_edges_zoomed_in_glow_as_bright_as_in_the_whole_object() {
    use craft_geom::{PathData, SubPath};
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        SubPath::polyline(&[Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)], true)
    };
    let mut subpaths = vec![rect(10.0, 10.0, 14.0, 90.0)];
    subpaths.extend((0..30).map(|i| rect(16.0 + f64::from(i), 10.0, 16.5 + f64::from(i), 90.0)));
    let mut d = Document::new(100.0, 100.0);
    let mut ap = Appearance::basic(Paint::solid(Color::rgb(0.8, 0.8, 0.8)), Paint::None, 0.0);
    ap.effects =
        vec![Effect { id: "stylize.glowingEdges".into(), params: json!({"edgeWidth": 1, "edgeBrightness": 6, "smoothness": 1}), visible: true }];
    let n = Node::path(d.alloc_id(), PathData::new(subpaths), ap);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { background: Some([0, 0, 0, 255]), ..Default::default() };
    // Just inside the bar's right edge.
    let at = Point::new(13.875, 50.0);
    let glow = |img: &Rendered, view: Affine| {
        let p = view * at;
        img.pixel(p.x.floor() as u32, p.y.floor() as u32)[0]
    };
    let whole_view = Affine::scale(4.0);
    let mut whole = Renderer::new();
    let whole_img = whole.render(&d, 400, 400, whole_view, &opts);
    assert_eq!(whole.stats.view_sized, 0, "at 400 % the whole object is one raster");
    let whole = glow(&whole_img, whole_view);
    assert!((100..200).contains(&whole), "the edge glows, short of full brightness: {whole}");
    let zoomed = |dx: f64| Affine::translate((100.0 - dx, 100.0)) * Affine::scale(64.0) * Affine::translate((-at.x, -at.y));
    let mut r = Renderer::new();
    let mut seen = vec![];
    for dx in [0.0, 10.0, 20.0] {
        let view = zoomed(dx);
        let panned = glow(&r.render(&d, 200, 200, view, &opts), view);
        let fresh = glow(&Renderer::new().render(&d, 200, 200, view, &opts), view);
        seen.push((dx, panned, fresh));
        assert!(panned.abs_diff(fresh) <= 2, "panned {dx} px, the frame draws the glow a fresh renderer draws: {seen:?}");
    }
    assert!(r.stats.view_sized > 0, "at 6400 % the object is over the pixel budget");
    for (dx, panned, _) in &seen {
        assert!(panned.abs_diff(whole) <= 24, "panned {dx} px, the glow is as bright as the whole object's {whole}: {seen:?}");
    }
}

/// #5308: an image's Inner Glow follows its visible pixels, not its frame. A 40 × 40 image whose
/// left half is transparent and right half opaque black, on a black page, with a white glow from
/// the edges: the transparent half stays black, and the glow lights the opaque half's left edge
/// (inside the frame), on the single-threaded and the multithreaded renderer alike.
#[test]
fn an_image_inner_glow_follows_its_visible_pixels() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let rgba: Vec<u8> = (0..40 * 40).flat_map(|i| if i % 40 < 20 { [0, 0, 0, 0] } else { [0, 0, 0, 255] }).collect();
    let png = crate::encode::png::encode(&rgba, 40, 40, &Default::default()).unwrap();
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("half".into(), ImageBlob::new("image/png", png));
    let im = ImageObject {
        key: "half".into(),
        width: 40,
        height: 40,
        xf: Affine::translate((30.0, 30.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.appearance.effects = vec![Effect {
        id: "stylize.innerGlow".into(),
        params: json!({"color": "#ffffff", "mode": "normal", "opacity": 100, "blur": 4}),
        visible: true,
    }];
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { background: Some([0, 0, 0, 255]), ..Default::default() };
    for threads in [0, 3] {
        let mut r = Renderer::new();
        r.threads = threads;
        let img = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert_eq!(img.pixels.len(), 100 * 100 * 4);
        assert!(
            img.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
            "threads {threads}: the glow's alpha mask leaves the opaque canvas intact"
        );
        for (x, y) in [(31, 50), (40, 31), (45, 50)] {
            assert!(lum(img.pixel(x, y)) < 10, "threads {threads}: no glow on the transparent pixels at ({x}, {y}): {:?}", img.pixel(x, y));
        }
        assert!(lum(img.pixel(51, 50)) > 60, "threads {threads}: the glow lights the visible pixels' edge: {:?}", img.pixel(51, 50));
        assert!(lum(img.pixel(68, 50)) > 60, "threads {threads}: and the frame's edge where the pixels reach it: {:?}", img.pixel(68, 50));
        assert!(lum(img.pixel(60, 50)) < lum(img.pixel(51, 50)), "threads {threads}: fading inward");
    }
}

/// A 3D effect on a path's fill or stroke that builds nothing (Revolve after Roughen, in a paint
/// whose copies on the faces would pass the budget) draws the item as without it: the art made for the object is drawn without it, not as an object with
/// effects again, and that art again, without end. A stroked object draws exactly as without the
/// 3D effect, with a raster effect of its own (Drop Shadow, Gaussian Blur) too. An object with
/// only a fill and a raster effect draws from that art, where without the 3D effect it draws as a
/// path, whose raster effects are clipped to the path's own geometry: there Roughen's spikes are
/// cut off, so the two differ in a few pixels at the edge and match inside the path. That clipping
/// is an older bug on main of drawing without the 3D effect, not the design. Either
/// way the raster effect reaches past what the object draws without it.
#[test]
fn a_3d_effect_that_builds_nothing_draws_the_item_as_without_it() {
    let rough =
        Effect { id: "distort.roughen".into(), params: json!({"size": 10, "relative": false, "detail": 10, "points": "smooth"}), visible: true };
    let revolve = Effect { id: "threeD.revolve".into(), params: json!({}), visible: true };
    // A gradient of one color with 1,000 stops.
    let ramp = |c: Color| {
        use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
        let stops = (0..1000).map(|i| GradientStop::new(i as f32 / 1000.0, c)).collect();
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
    };
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true };
    let cases = [
        (vec![], true, true),
        (vec![], false, true),
        (vec![shadow.clone()], true, true),
        (vec![blur.clone()], false, true),
        (vec![], true, false),
        (vec![shadow], true, false),
        (vec![blur], true, false),
    ];
    for (object, on_fill, stroked) in cases {
        let draw = |object: &[Effect], three: bool| {
            let mut d = Document::new(100.0, 100.0);
            let stroke = if stroked { ramp(Color::rgb(0.0, 0.0, 1.0)) } else { Paint::None };
            let ap = Appearance::basic(ramp(Color::BLACK), stroke, 2.0);
            let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 30.0, 60.0, 60.0)), ap);
            let l = d.layers[0].id;
            let id = d.insert(Some(l), 0, n).unwrap();
            let n = d.node_mut(id).unwrap();
            n.appearance.effects = object.to_vec();
            let item = if on_fill {
                n.appearance.fill_mut().unwrap().effects = vec![];
                &mut n.appearance.items[0]
            } else {
                &mut n.appearance.items[1]
            };
            *item.effects_mut() = [Some(rough.clone()), three.then(|| revolve.clone())].into_iter().flatten().collect();
            assert!(crate::effects::revolve_art(d.node(id).unwrap()).is_none(), "builds nothing");
            Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default()).pixels
        };
        let what = format!("{object:?} on the fill {on_fill}, stroked {stroked}");
        let (with, without) = (draw(&object, true), draw(&object, false));
        if stroked || object.is_empty() {
            assert!(with == without, "{what}: as without it");
        } else {
            // Under 4% of the pixels, all at the edge, where Roughen's spikes are: inside the path
            // they match.
            let differ: Vec<(usize, usize)> =
                (0..100 * 100).filter(|i| with[i * 4..i * 4 + 4] != without[i * 4..i * 4 + 4]).map(|i| (i % 100, i / 100)).collect();
            assert!(differ.len() * 25 < 100 * 100, "{what}: {} pixels differ", differ.len());
            let inside = differ.iter().find(|(x, y)| (33..57).contains(x) && (33..57).contains(y));
            assert!(inside.is_none(), "{what}: differs inside the path at {inside:?}");
        }
        if !object.is_empty() {
            // Ink where the object without its raster effect draws none.
            let plain = draw(&[], true);
            let past = (0..100 * 100).filter(|i| plain[i * 4 + 3] == 0 && with[i * 4 + 3] > 0).count();
            assert!(past > 0, "{what}: drawn past the object");
        }
    }
}

/// Geometry effects work from the object's bounds, lone anchors included, as the selection's box
/// and Expand Appearance measure them: a Transform effect that scales a 10 pt line with a lone
/// anchor at (100, 50) by 200% scales it about (50, 25), the center of the box that holds the
/// anchor, and a path of one anchor stays where it is.
#[test]
fn geometry_effects_work_from_bounds_that_hold_lone_anchors() {
    use craft_geom::{PathData, PathEl, SubPath};
    let scale = Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 200}), visible: true };
    let line = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false);
    let lone = SubPath::polyline(&[Point::new(100.0, 50.0)], false);
    let d = Document::new(200.0, 200.0);
    for (path, first) in [(PathData::new(vec![line, lone.clone()]), Point::new(-50.0, -25.0)), (PathData::single(lone), Point::new(100.0, 50.0))] {
        let mut n = Node::path(vectorcraft_doc::NodeId(1), path.clone(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        n.appearance.effects.push(scale.clone());
        let bp = super::bounds::node_bezpath(&n).unwrap_or_default();
        let want = crate::effects::apply_geometry(std::slice::from_ref(&scale), &path, path.bounds().unwrap_or_default()).to_bezpath();
        let drawn = super::bounds::effected_path(&d, &n, &bp);
        let (carried, _) = super::bounds::effected_path_carrying(&d, &n, &bp);
        for g in [&drawn, &carried] {
            assert_eq!(g, &want, "{path:?}");
            let Some(PathEl::MoveTo(p)) = g.elements().first() else { panic!("{g:?} starts with no point") };
            assert!((p.x - first.x).abs() < 1e-9 && (p.y - first.y).abs() < 1e-9, "{path:?} starts at {p:?}, not {first:?}");
        }
    }
}

#[test]
fn rendered_art_follows_document_raster_resolution() {
    let mut d = Document::new(200.0, 200.0);
    d.raster_effects_ppi = 36.0;
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(50.0, 50.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    n.appearance.effects.push(crate::effects::new_effect("threeD.extrude", &json!({"render": {"mode": "rendered", "quality": "low"}})).unwrap());
    let n = Arc::new(n);
    let mut renderer = Renderer::new();
    // The width of the art's image, counted only when the image carries its pixels.
    let image_width = |art: &Node| {
        let mut width = 0;
        art.walk(&mut |n| {
            if let vectorcraft_doc::NodeKind::Image(image) = &n.kind {
                assert!(image.pixels.is_some(), "the rendered image has no pixels");
                width = image.width;
            }
        });
        width
    };
    let before = renderer.fx_art(&d.symbol_boxes(), &n, true);
    d.raster_effects_ppi = 144.0;
    renderer.stamp += 1;
    let measured = renderer.measured_fx_art(&d.symbol_boxes(), &n);
    let after = renderer.fx_art(&d.symbol_boxes(), &n, true);
    assert!(image_width(&before) > 0);
    assert!(image_width(&after) > image_width(&before));
    assert!(Arc::ptr_eq(&measured, &after));
}

/// Pattern editing draws Cutout art at each tile placement's own pixel phase after a camera pan
/// by part of a pixel and after an unchanged redraw, also when the pan brings a copy into view.
#[test]
fn pattern_editing_keeps_each_cutout_placement_at_its_own_phase() {
    use vectorcraft_doc::pattern::{PatternDef, PatternEdit};

    // The long, thin art reaches the raster side limit without needing a large pixel buffer.
    let mut d = doc_with(Rect::new(100.0, 100.0, 2100.0, 101.0), Color::rgb(0.9, 0.4, 0.1), vec![("artistic.cutout", json!({}))]);
    let layer = d.layers[0].id;
    let art = d.layers[0].children().unwrap()[0].clone();
    let mut def = PatternDef::new("Tile", vec![art]);
    // At this zoom the copies are 512.5 pixels apart horizontally and 64.5 vertically.
    def.tile = Rect::new(100.0, 100.0, 108.0078125, 101.0078125);
    def.copies = 3;
    def.dim_copies = 50.0;
    def.show_tile_edge = false;
    def.show_swatch_bounds = false;
    d.patterns.push(def);
    d.pattern_edit = Some(PatternEdit { pattern: "Tile".into(), layer, original: None });
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((640.0, 200.0)) * Affine::scale(64.0) * Affine::translate((-100.0, -100.0));
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 400, Affine::translate((-0.25, 0.25)) * view, &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.pan.is_some() && kept.view.is_none(), "the art keeps a lower-resolution whole-object raster");

    let fresh = Renderer::new().render(&d, 1280, 400, view, &opts).pixels;
    // No guides, templates or editing aids are shown, so this also supplies the same art with
    // fractional raster reuse disabled, catching a copy's phase leaking into the main tile.
    let exact = RenderOptions { skip_templates: true, ..opts.clone() };
    let expected = Renderer::new().render(&d, 1280, 400, view, &exact).pixels;
    assert!(fresh == expected, "a fresh frame renders every placement at its own phase");
    let pixels = r.render(&d, 1280, 400, view, &opts).pixels;
    assert!(pixels == fresh, "the frame after a fractional camera pan matches a fresh renderer");
    let pixels = r.render(&d, 1280, 400, view, &opts).pixels;
    assert!(pixels == fresh, "the unchanged redraw matches a fresh renderer");

    // Separate the copies so only the center tile is initially visible, including the two-pixel culling pad.
    let def = &mut d.patterns[0];
    def.tile = Rect::new(100.0, 100.0, 2200.0, 101.595703125);
    let (before, after) = def.preview_offsets_dimmed_sides();
    let entering = *after.iter().find(|o| o.x == 0.0 && o.y < 0.0).unwrap();
    let center_y = -64.0 * entering.y - 64.0 - 2.125;
    let view = Affine::translate((0.0, center_y)) * Affine::scale(64.0) * Affine::translate((-100.0, -100.0));
    let bounds = Rect::new(100.0, 100.0, 2100.0, 101.0);
    for offset in before.iter().chain(&after) {
        let b = view.transform_rect_bbox(bounds + *offset).inflate(2.0, 2.0);
        assert!(b.x1 <= 0.0 || b.x0 >= 1280.0 || b.y1 <= 0.0 || b.y0 >= 100.0, "every copy starts outside the view and culling pad");
    }
    let mut r = Renderer::new();
    let _ = r.render(&d, 1280, 100, view, &opts);
    let kept = r.pixel_fx.values().next().unwrap();
    assert!(kept.k < 1.0 && kept.pan.is_some() && kept.view.is_none(), "the center tile keeps a lower-resolution whole-object raster");

    // The fractional pan brings the upper copy past the culling pad and into the view after the center tile paints.
    let panned = Affine::translate((0.0, 2.25)) * view;
    let b = panned.transform_rect_bbox(bounds + entering);
    assert!(b.x0 < 1280.0 && b.x1 > 0.0 && b.y0 < 100.0 && b.y1 > 0.0, "a later-painted copy enters the view");
    let fresh = Renderer::new().render(&d, 1280, 100, panned, &opts).pixels;
    let pixels = r.render(&d, 1280, 100, panned, &opts).pixels;
    assert!(pixels == fresh, "the frame with a newly visible copy matches a fresh renderer");
    let pixels = r.render(&d, 1280, 100, panned, &opts).pixels;
    assert!(pixels == fresh, "the unchanged redraw with the newly visible copy matches a fresh renderer");
}

/// With `three_d_draft` a rendered 3D effect draws the image Low quality draws, also through a
/// Gaussian Blur after it; the next frame without it, of the same document on the same renderer,
/// draws the effect's own quality again.
#[test]
fn a_three_d_draft_draws_low_quality_until_it_ends() {
    let still = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let draft = RenderOptions { three_d_draft: true, ..still.clone() };
    let view = Affine::scale(2.0);
    for blur in [false, true] {
        let at = |quality: &str| {
            let mut effects = vec![(vectorcraft_effects::EXTRUDE, json!({"render": {"mode": "rendered", "quality": quality}}))];
            if blur {
                effects.push(("blur.gaussian", json!({"radius": 2})));
            }
            doc_with(Rect::new(20.0, 20.0, 80.0, 80.0), Color::rgb(0.2, 0.5, 0.8), effects)
        };
        let (low, high) = (at("low"), at("high"));
        let low_frame = Renderer::new().render(&low, 200, 200, view, &still).pixels;
        let high_frame = Renderer::new().render(&high, 200, 200, view, &still).pixels;
        assert!(low_frame != high_frame, "High draws its own image (blur {blur})");
        let mut r = Renderer::new();
        assert!(r.render(&high, 200, 200, view, &still).pixels == high_frame, "High before the draft (blur {blur})");
        assert!(r.render(&high, 200, 200, view, &draft).pixels == low_frame, "a draft draws the Low image (blur {blur})");
        assert!(r.render(&high, 200, 200, view, &still).pixels == high_frame, "the frame after the draft draws High again (blur {blur})");
    }
}

/// A retry after one ink raster is reduced must still draw every fitting symbol and carry
/// vector black eligibility at the new sampling phase, beside native CMYK image black.
#[test]
fn rich_black_retry_keeps_source_coverage_and_symbol_budgets() {
    use crate::ink::Ink;
    use vectorcraft_doc::{ColorMode, ImageBlob, ImageObject, NodeKind, Symbol};

    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::cmyk(0.0, 0.0, 0.0, 1.0), vec![("sketch.tornEdges", json!({}))]);
    d.color_mode = ColorMode::Cmyk;
    let inks = vectorcraft_doc::cmyk::Inks::new(20, 20, [0, 0, 0, 255].repeat(400)).unwrap();
    d.images.insert("black".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    let image = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "black".into(),
            width: 20,
            height: 20,
            xf: Affine::translate((285.0, 160.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    d.insert(Some(d.layers[0].id), usize::MAX, image).unwrap();
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(292.0, 172.0, 296.0, 176.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    d.symbols.push(Symbol { dynamic: false, name: "Black".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Black".into(), xf: Affine::IDENTITY });
    d.insert(Some(d.layers[0].id), usize::MAX, instance).unwrap();
    let opts = RenderOptions { rich_black: true, image_mips: true, ..Default::default() };
    let view = Affine::translate((320.0, 200.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    r.render(&d, 640, 400, view, &opts);
    let e = r.pixel_fx.iter_mut().find(|((_, _, ink, ..), _)| *ink == Ink::K).unwrap().1;
    let (crop, copy, rel) = e.shown.take().unwrap();
    e.image = copy;
    e.k = 1.0;
    e.rel = rel;
    e.view = Some(crop);
    e.pan = None;
    let view = Affine::translate((0.5, 0.5)) * view;
    let retries = crate::renderer::ink_retries();
    crate::renderer::SYMBOL_START.set(vectorcraft_doc::MAX_SYMBOL_NODES - 1);
    let got = r.render(&d, 640, 400, view, &opts);
    let fresh = Renderer::new().render(&d, 640, 400, view, &opts);
    crate::renderer::SYMBOL_START.set(0);
    assert!(crate::renderer::ink_retries() > retries, "asymmetric trimming retries the planes");
    assert!(got.pixels == fresh.pixels, "retry and fresh frame agree on image and vector black");
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0).to_rgba8(1.0);
    assert!(got.pixel(300, 190).iter().zip(cyan).all(|(a, b)| a.abs_diff(b) <= 1), "the fitting symbol draws on every pass");
    assert!(got.pixel(500, 190)[0] > 0, "native image black stays profile-colored");
}

/// A frame that retries its paired ink passes counts an undecodable image as often as a frame
/// drawn once: the failures of the discarded passes are not kept.
#[test]
fn ink_retry_counts_undecodable_images_once() {
    use crate::ink::Ink;
    use vectorcraft_doc::{ColorMode, ImageBlob, ImageObject, NodeKind};

    let mut d = doc_with(Rect::new(100.0, 100.0, 300.0, 250.0), Color::cmyk(0.1, 0.6, 0.9, 0.3), vec![("sketch.tornEdges", json!({}))]);
    d.color_mode = ColorMode::Cmyk;
    d.images.insert("cut".into(), ImageBlob::new("image/png", b"\x89PNG\r\n\x1a\n".to_vec()));
    let image = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "cut".into(),
            width: 20,
            height: 20,
            xf: Affine::translate((285.0, 160.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    d.insert(Some(d.layers[0].id), usize::MAX, image).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), image_mips: true, ..Default::default() };
    let view = Affine::translate((320.0, 200.0)) * Affine::scale(64.0) * Affine::translate((-295.0, -175.0));
    let mut r = Renderer::new();
    r.render(&d, 640, 400, view, &opts);
    let e = r.pixel_fx.iter_mut().find(|((_, _, ink, ..), _)| *ink == Ink::K).unwrap().1;
    let (crop, copy, rel) = e.shown.take().unwrap();
    e.image = copy;
    e.k = 1.0;
    e.rel = rel;
    e.view = Some(crop);
    e.pan = None;
    let view = Affine::translate((0.5, 0.5)) * view;
    let (retries, failed) = (crate::renderer::ink_retries(), crate::paint::decode_failures());
    r.render(&d, 640, 400, view, &opts);
    let (retried, counted) = (crate::renderer::ink_retries() - retries, crate::paint::decode_failures() - failed);
    let failed = crate::paint::decode_failures();
    Renderer::new().render(&d, 640, 400, view, &opts);
    let fresh = crate::paint::decode_failures() - failed;
    assert_eq!(retried, 1, "asymmetric trimming retries the planes");
    assert!(fresh > 0, "the image is counted as undecodable");
    assert_eq!(counted, fresh, "the retried frame counts the image as often as a frame drawn once");
}

#[test]
fn separation_shadow_cache_follows_black_simulation() {
    let doc =
        doc_with(Rect::new(15.0, 15.0, 50.0, 50.0), Color::WHITE, vec![("stylize.dropShadow", json!({"x": 10, "y": 0, "blur": 0, "opacity": 100}))]);
    let proof = crate::proof::ProofSetup {
        separations: Some(vec!["Cyan".into(), "Black".into()]),
        target: crate::proof::ProofTarget::Cmyk(vectorcraft_color::cms::GENERIC_CMYK.into()),
        ..Default::default()
    };
    let plain = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
    let mut simulated = plain.clone();
    simulated.interacting = true;
    simulated.proof.as_mut().unwrap().simulate_black = true;
    let mut renderer = Renderer::new();
    let before = renderer.render(&doc, 80, 70, Affine::IDENTITY, &plain);
    let fresh = Renderer::new().render(&doc, 80, 70, Affine::IDENTITY, &simulated);
    assert!(lum(fresh.pixel(55, 30)) > lum(before.pixel(55, 30)), "press black simulation lightens the shadow");
    let cached = renderer.render(&doc, 80, 70, Affine::IDENTITY, &simulated);
    assert_eq!(cached.pixels, fresh.pixels, "interaction invalidates a shadow made for another black simulation");
    assert_eq!(renderer.render(&doc, 80, 70, Affine::IDENTITY, &plain).pixels, before.pixels, "turning simulation off restores the original shadow");
}

/// Frame resources participate in raster dependencies only when the frame is drawable.
#[test]
fn review13_frame_raster_reads() {
    use super::Reads;
    use vectorcraft_doc::{CharStyle, NodeKind, TextKind, TextObject};
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    let mut ap = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }, Paint::solid(Color::BLACK), 2.0);
    ap.stroke_mut().unwrap().brush = Some("Brush".into());
    t.type_path_paint = Some(Box::new(ap));
    let mut n = Node::new(vectorcraft_doc::NodeId(10), NodeKind::Text(Box::new(t)));
    assert!(!Reads::of(&n).patterns && !Reads::of(&n).brushes);
    let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
    assert!(Reads::of(&n).patterns && Reads::of(&n).brushes);
    n.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
    assert!(!Reads::of(&n).patterns && !Reads::of(&n).brushes, "hidden perspective frames contribute no resource reads");
    n.extras_mut().perspective = None;
    let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
    t.type_path_paint = None;
    assert!(!Reads::of(&n).patterns && !Reads::of(&n).brushes);
}

/// Moving frame paint outside a glyph clip leaves it visible in a distant viewport.
#[test]
fn review13_clipping_frame_cull_bounds() {
    use vectorcraft_doc::{CharStyle, NodeKind, TextKind, TextObject};
    for moved in [false, true] {
        let mut d = Document::new(500.0, 100.0);
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
        let mut ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        if moved {
            ap.fill_mut().unwrap().effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH":300}), visible: true });
        }
        t.type_path_paint = Some(Box::new(ap));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(text)]);
        g.set_clips(true);
        d.insert(Some(d.layers[0].id), 0, g).unwrap();
        let g = &d.layers[0].children().unwrap()[0];
        let bounds = Renderer::new().bounds_of(&d.symbol_boxes(), g).unwrap();
        assert_eq!(bounds.x1 > 300.0, moved, "{bounds:?}");
        let image = Renderer::new().render(
            &d,
            100,
            100,
            Affine::translate((-300.0, 0.0)),
            &RenderOptions { background: None, artboards: false, ..Default::default() },
        );
        assert_eq!(image.pixel(50, 50)[3] > 0, moved);
    }
}

/// A red Inner Glow and a Feather, which clip to the outline of what they are drawn around.
fn outline_effects() -> [(&'static str, serde_json::Value); 2] {
    [("stylize.innerGlow", json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 3})), ("stylize.feather", json!({"radius": 2}))]
}

/// A 60 × 60 pt page with an instance at (20, 20) of the symbol "Stamp", whose art `art` makes. The page
/// also has the symbol "Box", a black square of side `side`.
fn stamp_page(side: f64, art: impl FnOnce(&mut Document, Arc<Node>) -> Node) -> Document {
    use vectorcraft_doc::{NodeKind, Symbol};

    let mut d = Document::new(60.0, 60.0);
    let square = shapes::rectangle(Rect::new(0.0, 0.0, side, side));
    let square = Arc::new(Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    d.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: Arc::clone(&square) });
    let art = art(&mut d, square);
    d.symbols.push(Symbol { dynamic: false, name: "Stamp".into(), art: Arc::new(art) });
    let stamp = NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::translate((20.0, 20.0)) };
    let stamp = Node::new(d.alloc_id(), stamp);
    d.insert(Some(d.layers[0].id), 0, stamp).unwrap();
    d
}

/// Inner Glow and Feather on a group treat the symbol instances in it as the art that they show: an
/// instance gives the pixels of a square drawn in its place, also when the symbol holds another
/// instance, when an effect moves the instance and in the copies of a Repeater.
#[test]
fn effects_on_a_group_follow_the_symbol_instances_in_it() {
    use vectorcraft_doc::{NodeKind, RepeatKind, RepeatSpec};

    let square = |by: f64| {
        let mut d = Document::new(60.0, 60.0);
        let path = shapes::rectangle(Rect::new(20.0 + by, 20.0, 34.0 + by, 34.0));
        let path = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(d.layers[0].id), 0, path).unwrap();
        d
    };
    let nested = |d: &mut Document, _: Arc<Node>| {
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY });
        Node::group(d.alloc_id(), vec![Arc::new(inner)])
    };
    let mut moved = stamp_page(14.0, |_, square| Node::clone(&square));
    let instance = &mut Arc::make_mut(&mut moved.layers[0]).children_mut().unwrap()[0];
    Arc::make_mut(instance).appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 7}), visible: true }];
    // A grid spaces an instance by the 20 pt square that stands for a symbol and a path by its own 14 pt
    // box, so these gaps put the second copy of each 24 pt to the right.
    let repeat = |mut d: Document, gap: f64| {
        let member = Arc::clone(&d.layers[0].children().unwrap()[0]);
        let mut spec = RepeatSpec::grid(vec![member], gap, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
            (*rows, *cols) = (1, 2);
        }
        let copies = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = Arc::new(copies);
        d
    };
    let cases = [
        ("an instance", stamp_page(14.0, |_, square| Node::clone(&square)), square(0.0)),
        ("an instance in a symbol", stamp_page(14.0, nested), square(0.0)),
        ("a moved instance", moved, square(7.0)),
        ("a repeated instance", repeat(stamp_page(14.0, |_, square| Node::clone(&square)), 4.0), repeat(square(0.0), 10.0)),
    ];
    for (name, instance, path) in cases {
        assert_group_effects_match(name, &instance, &path);
    }
}

/// Inner Glow and Feather on a group around the one object of `instance` give the pixels of the same
/// effects around the one object of `path`.
#[track_caller]
fn assert_group_effects_match(name: &str, instance: &Document, path: &Document) {
    let draw = |d: &Document| Renderer::new().render(d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels;
    let plain = draw(path);
    for effect in outline_effects() {
        let expected = draw(&in_group(path.clone(), effect.clone()));
        assert!(most_off(&plain, &expected) > 100, "{} on {name}: the effect shows", effect.0);
        let off = most_off(&draw(&in_group(instance.clone(), effect.clone())), &expected);
        assert!(off <= 2, "{} on {name}: a pixel is {off} levels off that of the square", effect.0);
    }
}

/// Inner Glow and Feather on a group follow the symbol instances in a blend and in an envelope: they give
/// the pixels of squares in the same places.
#[test]
fn effects_on_a_group_follow_the_instances_in_a_blend_and_in_an_envelope() {
    use vectorcraft_doc::{EnvelopeKind, NodeKind};

    // An envelope maps an instance from the 20 pt square about its origin, which this art fills.
    let art = |d: &mut Document| {
        let square = shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0));
        Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let instance = stamp_page(20.0, |d, _| art(d));
    let mut path = instance.clone();
    let square = art(&mut path);
    Arc::make_mut(&mut path.layers[0]).children_mut().unwrap()[0] = moved_by(&square, 20.0, 20.0);
    let blend = |mut d: Document| {
        let first = Arc::clone(&d.layers[0].children().unwrap()[0]);
        let last = moved_by(&first, 24.0, 16.0);
        let steps = blended(&mut d, first, last);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = steps;
        d
    };
    let envelope = |mut d: Document| {
        let points = vectorcraft_doc::live::grid_points(Rect::new(15.0, 12.0, 45.0, 48.0), 1, 1);
        let bent = NodeKind::Envelope {
            content: vec![Arc::clone(&d.layers[0].children().unwrap()[0])],
            kind: Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let bent = Node::new(d.alloc_id(), bent);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = Arc::new(bent);
        d
    };
    assert_group_effects_match("instances in a blend", &blend(instance.clone()), &blend(path.clone()));
    assert_group_effects_match("an instance in an envelope", &envelope(instance), &envelope(path));
}

/// A 60 × 60 pt page with a black triangle that has the corners (20, 20), (34, 20) and (34, 34) and the
/// Rasterize effect with the params `raster`, followed by `more`.
fn rasterized_triangle(raster: serde_json::Value, more: &[(&str, serde_json::Value)]) -> Document {
    let mut d = Document::new(60.0, 60.0);
    let mut path = craft_geom::BezPath::new();
    path.move_to((20.0, 20.0));
    path.line_to((34.0, 20.0));
    path.line_to((34.0, 34.0));
    path.close_path();
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut triangle = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&path), look);
    let effects = std::iter::once(("rasterize", raster)).chain(more.iter().cloned());
    triangle.appearance.effects = effects.map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
    d.insert(Some(d.layers[0].id), 0, triangle).unwrap();
    d
}

/// Inner Glow on a group reaches the corner of the image on white that a Rasterize effect draws a member
/// as, outside the member's own shape, for a path, a group, a symbol instance, the copies of a
/// Repeater and a path in a group with a Vector Bevel, and where a Transform effect puts the image. An
/// image without a background keeps the outline of the shape.
#[test]
fn inner_glow_on_a_group_reaches_the_edges_of_images_on_white() {
    use vectorcraft_doc::{NodeKind, Symbol};

    let [glow, _] = outline_effects();
    let raster = |background: &str| json!({"useDocumentResolution": false, "resolution": 72, "background": background});
    let page = |background: &str| rasterized_triangle(raster(background), &[]);
    // The page with its object replaced by what `make` returns for it.
    let with = |mut d: Document, make: &dyn Fn(&mut Document, Arc<Node>) -> Arc<Node>| {
        let member = Arc::clone(&d.layers[0].children().unwrap()[0]);
        let made = make(&mut d, member);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = made;
        d
    };
    let holder = |d: &mut Document, member: Arc<Node>| {
        let mut member = Node::clone(&member);
        let effects = std::mem::take(&mut member.appearance.effects);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        group.appearance.effects = effects;
        Arc::new(group)
    };
    let instance = |d: &mut Document, member: Arc<Node>| {
        d.symbols.push(Symbol { dynamic: false, name: "Triangle".into(), art: member });
        Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle".into(), xf: Affine::IDENTITY }))
    };
    let copies = |d: &mut Document, member: Arc<Node>| repeated(d, member, 20.0);
    let moved = rasterized_triangle(raster("white"), &[("distort.transform", json!({"moveH": 7}))]);
    let cases = [
        ("a path", page("white"), 20, true),
        ("a moved path", moved, 27, true),
        ("a group", with(page("white"), &holder), 20, true),
        ("a symbol instance", with(page("white"), &instance), 20, true),
        ("a repeat", with(page("white"), &copies), 20, true),
        ("a group with a bevel", in_group(page("white"), ("stylize.vectorBevel", json!({"size": 2}))), 20, true),
        ("a path without a background", page("transparent"), 20, false),
    ];
    for (name, d, x, paints) in cases {
        let image = Renderer::new().render(&in_group(d, glow.clone()), 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art));
        let corner = image.pixel(x, 33);
        assert_eq!(corner[3] > 128, paints, "{name}: whether the image has a background in its corner: {corner:?}");
        assert_eq!(corner[0] > corner[1].saturating_add(32), paints, "{name}: whether the corner glows: {corner:?}");
    }
}

/// `d`, a page with one path, with the effects of the path on its fill, or `stroked` on a black stroke of
/// 1 pt in the place of the fill.
fn effects_on_row(mut d: Document, stroked: bool) -> Document {
    let path = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
    let effects = std::mem::take(&mut path.appearance.effects);
    if stroked {
        path.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
        path.appearance.stroke_mut().unwrap().effects = effects;
    } else {
        path.appearance.fill_mut().unwrap().effects = effects;
    }
    d
}

/// `d`, a page with one object, with `effect` after the object's own effects.
fn with_effect(mut d: Document, (id, params): (&str, serde_json::Value)) -> Document {
    let object = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
    object.appearance.effects.push(Effect { id: id.into(), params, visible: true });
    d
}

/// Inner Glow on a path, and on a group around it, reaches the corner of the image on white that a
/// Rasterize effect on the path's fill or stroke makes, also for a compound path, a symbol instance and
/// the copies of a repeat. An image without a background keeps the outline of the shape.
#[test]
fn inner_glow_reaches_the_edges_of_images_on_white_of_fills_and_strokes() {
    use vectorcraft_doc::{NodeKind, Symbol};

    let [glow, _] = outline_effects();
    let page = |background: &str, stroked: bool| {
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": background});
        effects_on_row(rasterized_triangle(raster, &[]), stroked)
    };
    let with = |mut d: Document, make: &dyn Fn(&mut Document, Arc<Node>) -> Arc<Node>| {
        let member = Arc::clone(&d.layers[0].children().unwrap()[0]);
        let made = make(&mut d, member);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = made;
        d
    };
    let compound = |d: &mut Document, member: Arc<Node>| {
        let mut shape = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::clone(&member)], rule: Default::default() });
        shape.appearance = member.appearance.clone();
        Arc::new(shape)
    };
    let instance = |d: &mut Document, member: Arc<Node>| {
        d.symbols.push(Symbol { dynamic: false, name: "Triangle".into(), art: member });
        Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle".into(), xf: Affine::IDENTITY }))
    };
    let copies = |d: &mut Document, member: Arc<Node>| repeated(d, member, 20.0);
    let widened = |stroked| with_effect(page("white", stroked), ("path.offsetPath", json!({"offset": 0.5})));
    let mut cases = vec![];
    for (row, stroked) in [("a fill", false), ("a stroke", true)] {
        let group = |d: Document| in_group(d, glow.clone());
        cases.extend([
            (format!("{row}, on the path"), with_effect(page("white", stroked), glow.clone()), true),
            (format!("{row}, on the group"), group(page("white", stroked)), true),
            (format!("{row} of a compound path"), group(with(page("white", stroked), &compound)), true),
            (format!("{row} in a symbol instance"), group(with(page("white", stroked), &instance)), true),
            (format!("{row} in a repeat"), group(with(page("white", stroked), &copies)), true),
            (format!("{row} of an offset path"), group(widened(stroked)), true),
            (format!("{row} without a background, on the path"), with_effect(page("transparent", stroked), glow.clone()), false),
            (format!("{row} without a background, on the group"), group(page("transparent", stroked)), false),
        ]);
    }
    for (name, d, paints) in cases {
        let image = Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art));
        // The points of the offset path reach farther, and so does the corner of its image.
        let (x, y) = if name.ends_with("of an offset path") { (19, 35) } else { (20, 33) };
        let corner = image.pixel(x, y);
        assert_eq!(corner[3] > 128, paints, "{name}: whether the image has a background in its corner: {corner:?}");
        assert_eq!(corner[0] > corner[1].saturating_add(32), paints, "{name}: whether the corner glows: {corner:?}");
    }
}

/// The measured white image of a brushed stroke follows the pixels of its offset path.
#[test]
fn the_white_image_of_a_brushed_stroke_follows_its_offset_path() {
    use craft_geom::Shape;

    let mut d = Document::new(60.0, 60.0);
    let brush = "3 pt. Round";
    assert!(vectorcraft_brush::library(&d).iter().any(|b| b.name == brush));
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = look.stroke_mut().unwrap();
    stroke.brush = Some(brush.into());
    stroke.effects = vec![
        Effect { id: "path.offsetPath".into(), params: json!({"offset": 6, "joins": "miter"}), visible: true },
        Effect {
            id: "rasterize".into(),
            params: json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2}),
            visible: true,
        },
    ];
    let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), look);
    d.insert(Some(d.layers[0].id), 0, path).unwrap();
    let path = &d.layers[0].children().unwrap()[0];
    let (outline, _) = super::path_outline_with_images(&d.symbol_boxes(), path, super::Rows::drawn(false)).unwrap();
    let measured = outline.bounding_box();
    let image = Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art));
    let painted = image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, rgba)| rgba[3] > 127)
        .map(|(i, _)| {
            let (x, y) = ((i % 60) as f64, (i / 60) as f64);
            Rect::new(x, y, x + 1.0, y + 1.0)
        })
        .reduce(|a, b| a.union(b))
        .unwrap();
    let difference = [measured.x0 - painted.x0, measured.y0 - painted.y0, measured.x1 - painted.x1, measured.y1 - painted.y1];
    assert!(difference.iter().all(|edge| edge.abs() <= 1.0), "the outline {measured:?} follows the pixels {painted:?}");
}

/// Inner Glow on an open path, and on a group around it, reaches the end of the image on white of the path's
/// dashed stroke, where a gap ends the line, in a frame that draws dashed lines as solid lines.
/// The outline follows that image when Transform places a clipped raster of the path.
#[test]
fn inner_glow_reaches_the_image_on_white_of_a_stroke_whose_dashes_are_drawn_solid() {
    use craft_geom::{BezPath, FillRule, Shape};

    let [glow, _] = outline_effects();
    let mut d = Document::new(60.0, 60.0);
    let mut line = BezPath::new();
    line.move_to((10.0, 30.0));
    line.line_to((50.0, 30.0));
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    let stroke = look.stroke_mut().unwrap();
    stroke.dash = Some(vectorcraft_doc::Dash { pattern: vec![20.0, 100.0], ..Default::default() });
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
    stroke.effects = vec![Effect { id: "rasterize".into(), params: raster, visible: true }];
    let path = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&line), look);
    d.insert(Some(d.layers[0].id), 0, path).unwrap();
    let placed = with_effect(
        with_effect(d.clone(), ("rasterize", json!({"background": "transparent", "clippingMask": true}))),
        ("distort.transform", json!({"moveH": 5})),
    );
    let symbols = placed.symbol_boxes();
    let path = &placed.layers[0].children().unwrap()[0];
    let covers_end = |(outline, rule): (BezPath, FillRule)| {
        let winding = outline.winding(Point::new(54.0, 33.0));
        if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 }
    };
    for solid_dashes in [false, true] {
        let rows = super::Rows::drawn(solid_dashes);
        let path_outline = super::path_outline_with_images(&symbols, path, rows).unwrap();
        let object_outline = super::drawn_outline_in(&symbols, path, crate::view_items::ViewItems::EXPORT, rows).unwrap();
        assert_eq!(covers_end(path_outline), solid_dashes, "the placed path outline follows the stroke");
        assert_eq!(covers_end(object_outline), solid_dashes, "the placed object outline follows the stroke");
    }
    for (name, d) in [("the path", with_effect(d.clone(), glow.clone())), ("the group", in_group(d, glow))] {
        let mut kept = Renderer::new();
        let mut end = |solid_dashes| {
            let opts = RenderOptions { solid_dashes, ..page_options(crate::AntiAlias::Art) };
            kept.render(&d, 60, 60, Affine::IDENTITY, &opts).pixel(49, 30)
        };
        assert_eq!(end(false)[3], 0, "on {name}: the image ends with the first dash");
        let solid = end(true);
        assert!(solid[0] > solid[1].saturating_add(32), "on {name}: the end of the longer image glows: {solid:?}");
    }
}

/// Inner Glow on type, and on a group around it, reaches the corner of the image on white that a Rasterize
/// effect on the fill of the type makes.
#[test]
fn inner_glow_reaches_the_edges_of_images_on_white_of_the_fill_of_type() {
    let _fonts = fonts_steady();
    let [glow, _] = outline_effects();
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 4});
    let mut d = type_page(Point::new(10.37, 40.61), "H", false, &[]);
    let object = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
    let mut fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::appearance::FillLayer::new(Paint::solid(Color::BLACK)));
    fill.effects_mut().push(Effect { id: "rasterize".into(), params: raster, visible: true });
    object.appearance.items = vec![fill];
    for anti_alias in [crate::AntiAlias::Type, crate::AntiAlias::Art] {
        let draw = |d: &Document| Renderer::new().render(d, 60, 60, Affine::IDENTITY, &page_options(anti_alias));
        let pixels = with_fonts_unchanged(|| [draw(&d), draw(&with_effect(d.clone(), glow.clone())), draw(&in_group(d.clone(), glow.clone()))]);
        // The first pixel of the image in the middle row of the letter is left of the letter.
        let x = (0..60).find(|x| pixels[0].pixel(*x, 30)[3] == 255).unwrap();
        assert_eq!(pixels[0].pixel(x, 30), [255; 4], "{anti_alias:?}: the image has a white margin");
        for (name, image) in [("the type", &pixels[1]), ("the group", &pixels[2])] {
            let edge = image.pixel(x, 30);
            assert!(edge[3] > 128 && edge[0] > edge[1].saturating_add(32), "{anti_alias:?}, on {name}: the edge of the image glows: {edge:?}");
        }
    }
}

/// The selection highlight of a path follows its shape and leaves out the box of its fill's image on
/// white, which the outline that raster effects cut to has.
#[test]
fn the_highlight_of_a_path_leaves_out_the_images_of_its_fill() {
    use craft_geom::Shape;

    let still = effects_on_row(rasterized_triangle(json!({"background": "white"}), &[]), false);
    for (name, d, x) in [("a path", still.clone(), 0.0), ("a path whose image is moved", with_image_moved(still.clone()), 7.0)] {
        let path = &d.layers[0].children().unwrap()[0];
        let corner = Point::new(x + 20.5, 33.5);
        let (cut, _) = crate::drawn_outline(&d, path).unwrap();
        assert!(cut.contains(corner), "{name}: raster effects cut to the image: {cut:?}");
        let shown = highlight_of(&d);
        let [shape] = &shown[..] else { panic!("one outline: {shown:?}") };
        assert!(shape.contains(Point::new(x + 33.0, 21.0)) && !shape.contains(corner), "{name}: the highlight is a triangle: {shape:?}");
    }

    // A Transform effect alone moves the image of the fill beside the stroke of the same path.
    let mut two_rows = still.clone();
    let path = Arc::make_mut(&mut Arc::make_mut(&mut two_rows.layers[0]).children_mut().unwrap()[0]);
    let stroke = vectorcraft_doc::appearance::StrokeLayer::new(Paint::solid(Color::BLACK), 0.2);
    path.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
    let two_rows = with_effect(two_rows, ("distort.transform", json!({"moveH": 7})));
    let (cut, _) = crate::drawn_outline(&two_rows, &two_rows.layers[0].children().unwrap()[0]).unwrap();
    assert!(cut.contains(Point::new(27.5, 33.5)), "a fill and a stroke: raster effects cut to the image: {cut:?}");
    let shown = highlight_of(&two_rows);
    assert!(shown.iter().any(|shape| shape.contains(Point::new(40.0, 21.0))), "a fill and a stroke: {shown:?}");
    assert!(!shown.iter().any(|shape| shape.contains(Point::new(27.5, 33.5))), "a fill and a stroke: the highlight is a triangle: {shown:?}");

    // An instance whose image is moved follows the art of its symbol.
    let mut instance = still;
    let art = Arc::clone(&instance.layers[0].children().unwrap()[0]);
    instance.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Triangle".into(), art });
    let kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Triangle".into(), xf: Affine::IDENTITY };
    let shown = Node::new(instance.alloc_id(), kind);
    Arc::make_mut(&mut instance.layers[0]).children_mut().unwrap()[0] = Arc::new(shown);
    let shown = highlight_of(&with_image_moved(instance));
    let [shape] = &shown[..] else { panic!("one outline: {shown:?}") };
    assert!(shape.contains(Point::new(40.0, 21.0)) && !shape.contains(Point::new(27.5, 33.5)), "the art of an instance is a triangle: {shape:?}");
}

/// `d`, a page with one object, with a Rasterize image of the object 7 pt to the right.
fn with_image_moved(d: Document) -> Document {
    with_effect(with_effect(d, ("rasterize", json!({"background": "transparent"}))), ("distort.transform", json!({"moveH": 7})))
}

/// The outlines that highlight the first object of `d`.
fn highlight_of(d: &Document) -> Vec<craft_geom::BezPath> {
    let (mut left, mut shown) = (10_000, vec![]);
    super::drawn_outlines(d, &d.symbol_boxes(), &d.layers[0].children().unwrap()[0], &mut left, &mut shown).unwrap();
    shown
}

/// The selection highlight of type follows its letters and leaves out the box of its fill's image on
/// white, also where a Transform effect moves an image of the type.
#[test]
fn the_highlight_of_type_leaves_out_the_images_of_its_fill() {
    use craft_geom::Shape;

    let _fonts = fonts_steady();
    let mut plain = type_page(Point::new(10.37, 40.61), "H", false, &[]);
    let object = Arc::make_mut(&mut Arc::make_mut(&mut plain.layers[0]).children_mut().unwrap()[0]);
    let fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::appearance::FillLayer::new(Paint::solid(Color::BLACK)));
    object.appearance.items = vec![fill];
    let mut still = plain.clone();
    let object = Arc::make_mut(&mut Arc::make_mut(&mut still.layers[0]).children_mut().unwrap()[0]);
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 4});
    object.appearance.items[0].effects_mut().push(Effect { id: "rasterize".into(), params: raster, visible: true });
    with_fonts_unchanged(|| {
        let outline = |d: &Document| crate::drawn_outline(d, &d.layers[0].children().unwrap()[0]).unwrap().0;
        let letter = outline(&plain).bounding_box();
        for (name, d, x) in [("type", still.clone(), 0.0), ("type whose image is moved", with_image_moved(still.clone()), 7.0)] {
            // Between the stems of the letter above its bar, and in its left stem.
            let gap = Point::new(x + letter.center().x, letter.y0 + 2.0);
            let stem = Point::new(x + letter.x0 + 1.0, letter.center().y);
            assert!(outline(&d).contains(gap), "{name}: raster effects cut to the image");
            let shown = highlight_of(&d);
            let holds = |at: Point| shown.iter().any(|path| path.contains(at));
            assert_eq!([holds(stem), holds(gap)], [true, false], "{name}: the highlight is the letter: {shown:?}");
        }
    });
}

/// A renderer that drew Inner Glow or Feather on a path whose fill is an image on white follows a change of
/// the document's raster effects resolution, which the size of the image depends on.
#[test]
fn effects_on_a_path_follow_the_raster_effects_resolution_of_the_image_of_its_fill() {
    for effect in outline_effects() {
        let name = effect.0;
        let mut d = with_effect(effects_on_row(rasterized_triangle(json!({"background": "white"}), &[]), false), effect);
        d.raster_effects_ppi = 72.0;
        let draw = |r: &mut Renderer, d: &Document| r.render(d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels;
        let mut kept = Renderer::new();
        let before = draw(&mut kept, &d);
        // Pixels of 4 pt make the image 16 pt wide, not 14.
        d.raster_effects_ppi = 18.0;
        let after = draw(&mut kept, &d);
        let fresh = draw(&mut Renderer::new(), &d);
        assert!(most_off(&before, &fresh) > 100, "{name}: the image is larger");
        assert!(after == fresh, "{name}: the kept renderer draws the page of a new one");
    }
}

/// Inner Glow on a group ends where the image on white in it does, in a frame that shows the guide in the
/// image and in the next one, which hides it. So it does for an image in a group with a Vector Bevel.
#[test]
fn inner_glow_on_a_group_ends_at_an_image_without_its_hidden_guide() {
    use vectorcraft_doc::NodeKind;

    let [glow, _] = outline_effects();
    let mut d = rasterized_triangle(json!({"background": "white"}), &[]);
    let mut triangle = Node::clone(&d.layers[0].children().unwrap()[0]);
    let effects = std::mem::take(&mut triangle.appearance.effects);
    let mut guide = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 20.0, 55.0, 34.0)), Appearance::default());
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("a path") };
    *is_guide = true;
    let mut image = Node::group(d.alloc_id(), vec![Arc::new(triangle), Arc::new(guide)]);
    image.appearance.effects = effects;
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = Arc::new(image);
    let beveled = in_group(d.clone(), ("stylize.vectorBevel", json!({"size": 2})));
    for (name, d) in [("the image", d), ("the image in a group with a bevel", beveled)] {
        let d = in_group(d, glow.clone());
        let mut kept = Renderer::new();
        let mut beside = |hide_guides| {
            let opts = RenderOptions { hide_guides, ..page_options(crate::AntiAlias::Art) };
            kept.render(&d, 60, 60, Affine::IDENTITY, &opts).pixel(45, 30)[3]
        };
        assert_eq!([beside(false), beside(true)], [255, 0], "{name} holds the guide, and nothing is drawn past the smaller image");
    }
}

/// A guide draws without its Rasterize effect on white, and Inner Glow on the group around it paints
/// nothing in the box that the image would have.
#[test]
fn inner_glow_on_a_group_leaves_out_the_image_of_a_guide() {
    use vectorcraft_doc::NodeKind;

    let [glow, _] = outline_effects();
    let mut d = rasterized_triangle(json!({"background": "white"}), &[]);
    let mut guide = Node::clone(&d.layers[0].children().unwrap()[0]);
    let mut paint = Appearance::clone(&guide.appearance);
    paint.effects.clear();
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("a path") };
    *is_guide = true;
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(44.0, 20.0, 56.0, 34.0)), paint);
    let members = vec![Arc::new(guide), Arc::new(square)];
    let group = Node::group(d.alloc_id(), members);
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = Arc::new(group);
    let d = in_group(d, glow);
    for hide_guides in [false, true] {
        let opts = RenderOptions { hide_guides, ..page_options(crate::AntiAlias::Art) };
        let image = Renderer::new().render(&d, 60, 60, Affine::IDENTITY, &opts);
        assert_eq!(image.pixel(50, 27)[3], 255, "the square is drawn");
        assert_eq!(image.pixel(20, 33)[3], 0, "nothing is drawn in the corner of the guide's box, hidden: {hide_guides}");
    }
}

/// A member of a compound shape adds its own shape to the outline of the group around it, without the
/// image of its Rasterize effect.
#[test]
fn the_outline_of_a_group_leaves_images_out_of_a_compound_shape() {
    use craft_geom::Shape;

    let [glow, _] = outline_effects();
    let mut d = rasterized_triangle(json!({"background": "white"}), &[]);
    let area = |d: Document| crate::drawn_outline(&d, &d.layers[0].children().unwrap()[0]).unwrap().0;
    let (corner, inside) = (Point::new(20.5, 33.5), Point::new(33.0, 21.0));
    let boxed = area(in_group(d.clone(), glow.clone()));
    assert!(boxed.contains(corner) && boxed.contains(inside), "the image alone is a box: {boxed:?}");
    let member = Arc::clone(&d.layers[0].children().unwrap()[0]);
    let mut shape = Node::group(d.alloc_id(), vec![member]);
    shape.extras_mut().compound_shape = true;
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = Arc::new(shape);
    let shape = area(in_group(d, glow));
    assert!(shape.contains(inside) && !shape.contains(corner), "the compound shape is a triangle: {shape:?}");
}

/// A renderer that drew Inner Glow or Feather on a group with an image on white follows a change of the
/// document's raster effects resolution, which the size of the image depends on.
#[test]
fn effects_on_a_group_follow_the_raster_effects_resolution() {
    for effect in outline_effects() {
        let name = effect.0;
        let mut d = in_group(rasterized_triangle(json!({"background": "white"}), &[]), effect);
        d.raster_effects_ppi = 72.0;
        let draw = |r: &mut Renderer, d: &Document| r.render(d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels;
        let mut kept = Renderer::new();
        let before = draw(&mut kept, &d);
        // Pixels of 4 pt make the image 16 pt wide, not 14.
        d.raster_effects_ppi = 18.0;
        let after = draw(&mut kept, &d);
        let fresh = draw(&mut Renderer::new(), &d);
        assert!(most_off(&before, &fresh) > 100, "{name}: the image is larger");
        assert!(after == fresh, "{name}: the kept renderer draws the page of a new one");
    }
}

/// A group effect follows the painted triangle inside the generated nine-slice cells.
#[test]
fn effects_on_a_group_follow_the_art_inside_nine_slice_cells() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{NodeKind, Symbol};

    let triangle = |origin: f64, side: f64| {
        let mut path = craft_geom::BezPath::new();
        path.move_to((origin, origin));
        path.line_to((origin + side, origin));
        path.line_to((origin + side, origin + side));
        path.close_path();
        craft_geom::PathData::from_bezpath(&path)
    };
    let mut sliced = Document::new(60.0, 60.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let art = Node::path(sliced.alloc_id(), triangle(0.0, 40.0), Appearance::basic(gradient, Paint::None, 0.0));
    sliced.symbols.push(Symbol { dynamic: false, name: "Triangle".into(), art: Arc::new(art) });
    sliced.set_symbol_nine_slice("Triangle", Some(Default::default()));
    let xf = Affine::translate((5.0, 5.0)) * Affine::scale(1.25);
    let map = sliced.symbol_slice_map("Triangle", xf).unwrap();
    let (_, groups) = map.place_with_clip_groups(&sliced.symbols[0].art, &sliced.symbol_boxes());
    assert!(!groups.is_empty(), "the gradient triangle crosses the guides in generated cells");
    let instance = Node::new(sliced.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle".into(), xf });
    sliced.insert(Some(sliced.layers[0].id), 0, instance).unwrap();

    let mut plain = Document::new(60.0, 60.0);
    let art = Node::path(plain.alloc_id(), triangle(5.0, 50.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    plain.insert(Some(plain.layers[0].id), 0, art).unwrap();
    let draw = |d: &Document| Renderer::new().render(d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels;
    // Sample the diagonal edge inside the center cell, away from the seams between cells.
    let edge =
        |pixels: &[u8]| pixels.as_chunks::<240>().0.iter().skip(24).take(12).flat_map(|row| row[24 * 4..36 * 4].iter().copied()).collect::<Vec<_>>();
    let unstyled = edge(&draw(&plain));
    for effect in outline_effects() {
        let name = effect.0;
        let expected = edge(&draw(&in_group(plain.clone(), effect.clone())));
        let actual = edge(&draw(&in_group(sliced.clone(), effect)));
        assert!(most_off(&unstyled, &expected) > 32, "{name} is visible along the diagonal");
        let off = most_off(&actual, &expected);
        assert!(off <= 2, "{name}: a pixel is {off} levels off that of the plain triangle");
    }
}

/// A renderer that drew Inner Glow or Feather on a group follows a change of the symbol in the group, as
/// a new renderer does.
#[test]
fn effects_on_a_group_follow_a_symbol_that_changes() {
    for effect in outline_effects() {
        let name = effect.0;
        let small = in_group(stamp_page(8.0, |_, square| Node::clone(&square)), effect);
        let mut large = small.clone();
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 22.0, 22.0));
        let id = large.symbols[1].art.id;
        large.symbols[1].art = Arc::new(Node::path(id, path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let draw = |r: &mut Renderer, d: &Document| r.render(d, 60, 60, Affine::IDENTITY, &page_options(crate::AntiAlias::Art)).pixels;
        let mut kept = Renderer::new();
        let before = draw(&mut kept, &small);
        let after = draw(&mut kept, &large);
        let fresh = draw(&mut Renderer::new(), &large);
        assert!(most_off(&before, &fresh) > 100, "{name}: the larger symbol shows");
        assert!(after == fresh, "{name}: the kept renderer draws the page of a new one");
    }
}

/// The outline of a group with a symbol whose art holds an instance of the same symbol has the rest of
/// that art once, as the page draws it.
#[test]
fn the_outline_of_a_group_ends_at_a_symbol_inside_itself() {
    use craft_geom::Shape;
    use vectorcraft_doc::NodeKind;

    let [glow, _] = outline_effects();
    let d = stamp_page(14.0, |d, square| {
        let inner = NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::translate((9.0, 9.0)) };
        let inner = Node::new(d.alloc_id(), inner);
        Node::group(d.alloc_id(), vec![square, Arc::new(inner)])
    });
    let d = in_group(d, glow);
    let area = crate::drawn_outline(&d, &d.layers[0].children().unwrap()[0]).unwrap().0.bounding_box();
    let square = Rect::new(20.0, 20.0, 34.0, 34.0);
    let off = [area.x0 - square.x0, area.y0 - square.y0, area.x1 - square.x1, area.y1 - square.y1].map(f64::abs);
    assert!(off.into_iter().fold(0.0, f64::max) < 1e-3, "the outline is {area:?}");
}

/// Inner Glow and Feather reach the underline of type below its letters, on the type and on a group
/// around it, with the type on whole pixels and between them.
#[test]
fn effects_on_type_and_on_a_group_of_type_reach_the_underline() {
    use vectorcraft_doc::NodeKind;

    let _fonts = fonts_steady();
    let underlined = |mut d: Document| {
        let letter = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
        let NodeKind::Text(t) = &mut letter.kind else { panic!("the letter is type") };
        t.runs[0].style.underline = true;
        d
    };
    let at = Point::new(10.0, 41.0);
    for (anti_alias, grouped) in [crate::AntiAlias::Type, crate::AntiAlias::Art].into_iter().flat_map(|a| [(a, false), (a, true)]) {
        let draw = |d: &Document| with_fonts_unchanged(|| Renderer::new().render(d, 480, 480, Affine::scale(8.0), &page_options(anti_alias)).pixels);
        let shown = |p: &[u8; 4]| p[3] >= 128;
        let letter = last_row(&draw(&type_page(at, "H", false, &[])), &shown);
        let bar = last_row(&draw(&underlined(type_page(at, "H", false, &[]))), &shown);
        assert!(bar > letter + 8, "the underline ends at {bar}, below the letter at {letter}");
        for effect in outline_effects() {
            let case = format!("{} with {anti_alias:?}, on a group {grouped}", effect.0);
            let glows = effect.0 == "stylize.innerGlow";
            let d = if grouped {
                in_group(underlined(type_page(at, "H", false, &[])), effect)
            } else {
                underlined(type_page(at, "H", false, std::slice::from_ref(&effect)))
            };
            let seen = |p: &[u8; 4]| if glows { p[0] > p[1].saturating_add(32) } else { p[3] > 0 };
            let end = last_row(&draw(&d), &seen);
            // Feather fades the edges of the underline.
            assert!(end <= bar + 2 && end + 6 >= bar, "{case}: the effect ends at {end}, the underline at {bar}");
        }
    }
}

/// The outline of a group has the painted frame of area type and the inline graphics of type in it. A
/// clip group keeps the outline of the letters of its clipping path.
#[test]
fn the_outline_of_a_group_has_the_painted_parts_of_its_type() {
    use craft_geom::Shape;
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{NodeKind, TextKind};

    let _fonts = fonts_steady();
    let [glow, _] = outline_effects();
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 20.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let area = |d: &Document| crate::drawn_outline(d, &d.layers[0].children().unwrap()[0]).unwrap().0.bounding_box();
    let page = |t: TextObject| {
        let mut d = stamp_page(14.0, |_, square| Node::clone(&square));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0] = Arc::new(text);
        in_group(d, glow.clone())
    };
    with_fonts_unchanged(|| {
        let mut t = TextObject::point(Point::ZERO, "H", style.clone());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(5.0, 5.0, 55.0, 50.0)) };
        let letters = area(&page(t.clone()));
        assert!(letters.width() < 25.0, "the letter is narrower than its frame: {letters:?}");
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0)));
        let framed = area(&page(t));
        assert!((framed.width() - 50.0).abs() < 1e-3 && (framed.height() - 45.0).abs() < 1e-3, "the frame is in the outline: {framed:?}");

        let mut t = TextObject::point(Point::new(5.0, 40.0), "H", style.clone());
        let letters = area(&page(t.clone()));
        t.runs.push(TextRun::inline(InlineArt::new("Box"), style.clone()));
        let beside = area(&page(t));
        assert!(beside.x1 > letters.x1 + 10.0, "the outline ends at {}, the letter at {}", beside.x1, letters.x1);

        let clip = |underline| {
            let mut t = TextObject::point(Point::new(5.0, 40.0), "H", style.clone());
            t.runs[0].style.underline = underline;
            area(&type_clip_page((60.0, 60.0), t, Point::ZERO, std::slice::from_ref(&glow)))
        };
        let (plain, underlined) = (clip(false), clip(true));
        assert!((underlined.y1 - plain.y1).abs() < 1e-3, "an underline adds nothing to a clipping path: {underlined:?}, {plain:?}");
    });
}

/// Inner Glow on a group ends at the letters in it where a Transform effect puts the Rasterize image that
/// draws them, whether the type is a member of the group, clips a square in it or is the art of a symbol,
/// and at the edge of an image on white, also of one that no effect moves. A second frame draws the same
/// glow.
#[test]
fn inner_glow_on_a_group_follows_letters_whose_image_a_transform_moves() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{NodeKind, Symbol};

    let _fonts = fonts_steady();
    let at = Point::new(10.37, 40.61);
    let [glow, _] = outline_effects();
    let mut apart = 0;
    let uses = [
        ("member", "transparent", "type"),
        ("clipping path", "transparent", "type"),
        ("symbol", "transparent", "type"),
        ("member", "white", "type"),
        ("member", "white", "art"),
        ("member", "white", "none"),
        ("member in place", "white", "type"),
        ("member in place", "white", "art"),
    ];
    for (resolution, (used, background, image_aa)) in [72, 54, 48, 40].into_iter().flat_map(|ppi| uses.map(|used| (ppi, used))) {
        let image = json!({"useDocumentResolution": false, "resolution": resolution, "antiAlias": image_aa, "background": background});
        let mut effects = vec![("rasterize", image)];
        if used != "member in place" {
            effects.push(("distort.transform", json!({"moveV": 7})));
        }
        let alone = type_page(at, "H", false, &effects);
        let mut d = alone.clone();
        let letter = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        if used == "symbol" {
            let instance = Node::new(letter.id, NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
            let art = std::mem::replace(letter, Arc::new(instance));
            d.symbols.push(Symbol { dynamic: false, name: "Letter".into(), art });
        } else if used == "clipping path" {
            let style = CharStyle { font_family: "Source Sans 3".into(), size: 33.0, fill: Paint::solid(Color::WHITE), ..Default::default() };
            d = type_clip_page((60.0, 60.0), TextObject::point(at, "H", style), Point::ZERO, &[]);
            let group = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
            let clip = Arc::make_mut(&mut Arc::make_mut(group).children_mut().unwrap()[0]);
            clip.appearance.effects = effects.iter().map(|(id, p)| Effect { id: (*id).into(), params: p.clone(), visible: true }).collect();
        }
        let d = in_group(d, glow.clone());
        for anti_alias in [crate::AntiAlias::Type, crate::AntiAlias::Art] {
            let case = format!("{resolution} ppi, {background}, image smoothing {image_aa}, frame smoothing {anti_alias:?}, type as {used}");
            let draw = |r: &mut Renderer, d: &Document| r.render(d, 480, 480, Affine::scale(8.0), &page_options(anti_alias)).pixels;
            let (letter, first, second) = with_fonts_unchanged(|| {
                let mut kept = Renderer::new();
                (draw(&mut Renderer::new(), &alone), draw(&mut kept, &d), draw(&mut kept, &d))
            });
            let drawn = last_row(&letter, &|p| p[3] >= 128);
            let red = last_row(&first, &|p| p[0] > p[1].saturating_add(32));
            assert!(red.abs_diff(drawn) <= 1, "{case}: the glow ends at {red}, the drawn type at {drawn}");
            assert!(first == second, "{case}: the second frame draws the same glow");
            apart += usize::from(background != "white" && (drawn as f64 - 8.0 * (at.y + 7.0)).abs() > 2.6);
        }
    }
    assert!(apart > 0, "an image puts the letters on another baseline than the type has");
}

/// A complete child raster used to be kept between Rasterize bands while its placement
/// admissions were reset. Its following sibling could then draw more placements in a warm band.
#[test]
fn placement_work_in_a_child_raster_is_not_skipped_in_the_next_band() {
    use super::RasterFx;
    use super::entries::Content;
    use super::raster::{RASTERIZE_BUDGET, image_bands};
    use crate::placed_document::{ExpansionFrame, PLACEMENT_LIMIT};
    use vectorcraft_effects::{PixelSpace, pixel::Channels};

    with_small_banded_rasterize(|f, effect| {
        let _frame = ExpansionFrame::begin();
        let limit = PLACEMENT_LIMIT.replace(8);
        let budget = RASTERIZE_BUDGET.replace(72.0);
        let rect = f.visible;
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let child = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: Some(0),
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        // A 36ppi child fits in a single raster even when its enclosing 72ppi image needs bands.
        let chain = [RasterFx::Rasterize(vectorcraft_effects::Rasterize { ppi: Some(36.0), ..effect })];
        let space = PixelSpace {
            to_doc: Affine::IDENTITY,
            px: 1.0,
            center: rect.center(),
            size: rect.size().to_vec2(),
            painted: None,
            channels: Channels::Rgb,
            line: 1.0,
            extent: 0.0,
        };
        let bands = image_bands(rect, 1.0, space.to_doc, (12, 12), 72.0).unwrap();
        assert_eq!(bands.len(), 2);
        let mut data = vec![0; 12 * 12 * 4];
        let mut r = Renderer::new();
        let mut child_draws = 0;
        let mut sibling_counts = Vec::new();
        let composed = r.rasterize_bands(f, &effect, rect, &bands, (&mut data, 12, &space), &mut |r, ctx, f| {
            r.pixel_content(ctx, f, &child, &chain, &mut |r, _, _| {
                child_draws += 1;
                for _ in 0..6 {
                    assert!(r.placed_expanded.admit(1));
                }
            });
            sibling_counts.push((0..2).filter(|_| r.placed_expanded.admit(2)).count());
            assert_eq!(r.placed_expanded.snapshot().admitted(), 8);
        });
        RASTERIZE_BUDGET.set(budget);
        PLACEMENT_LIMIT.set(limit);
        assert!(composed);
        assert_eq!(child_draws, 1, "complete nested-placement rasters can be reused");
        assert_eq!(sibling_counts, [2, 2], "both bands leave the following sibling the same allowance");
        assert_eq!(r.pixel_fx.len(), 1, "the child raster retains its admission footprint");
    });
}

#[test]
fn repeated_effect_draw_keeps_placement_visits_from_both_draws() {
    use super::entries::Content;
    use crate::placed_document::{ExpansionFrame, PLACEMENT_LIMIT};

    with_small_banded_rasterize(|f, _| {
        let _frame = ExpansionFrame::begin();
        let limit = PLACEMENT_LIMIT.replace(5);
        let node = Node::group(f.doc.layers[0].id, vec![]);
        let rect = f.visible;
        let content = Content {
            node: &node,
            owner: None,
            instance: None,
            cache: None,
            reach: rect,
            object: rect,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let mut r = Renderer::new();
        assert!(r.placed_expanded.admit(0));
        let before = r.draw_work();
        let made = r.made_art();
        for _ in 0..2 {
            assert!(r.placed_expanded.admit(1));
        }
        assert!(r.placed_expanded.admit(2));
        let second_count = r.charge_with_last_draw(&content, f.opts, (made, &before), |r| (0..2).filter(|_| r.placed_expanded.admit(1)).count());
        assert_eq!(second_count, 2);
        assert!(r.placed_expanded.admit(0), "the earlier sibling's admission was not replayed");
        assert!(!r.placed_expanded.admit(2), "the first draw's distinct visit remains consumed");
        PLACEMENT_LIMIT.set(limit);
    });
}

#[test]
fn shadow_and_art_share_the_placement_limit_and_keep_large_footprints() {
    use crate::placed_document::{EXPANDED, PLACEMENT_LIMIT};
    use crate::tests::placed_document::{doc_with, serial};
    let _serial = serial();
    for count in [1, 129] {
        let key = format!("placement-budget-shadow-reuse-{count}");
        // A raster effect directly on a placed file first expands its live art.
        // Putting it on the surrounding group keeps the nested file draws live,
        // so this exercises the renderer's repeated-draw placement allowance.
        let d =
            in_group(doc_with(&key, format!("wide {count}").as_bytes()), ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 2, "opacity": 75})));
        let d = d.with_placed_art();
        let opts = RenderOptions { progressive_placed: false, background: None, artboards: false, ..Default::default() };
        let limit = PLACEMENT_LIMIT.replace(count);
        let mut r = Renderer::new();
        let before = crate::placed_document::refused_placed_expansions();
        let silhouettes = super::renderer::silhouettes();
        EXPANDED.set(0);
        let cold = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        let after = super::renderer::silhouettes();
        assert!(EXPANDED.get() >= 2 * u64::from(count), "the shadow and art both draw the placements");
        let warm = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        PLACEMENT_LIMIT.set(limit);
        assert_eq!(after - silhouettes, 1, "the first frame draws one shadow silhouette");
        assert_eq!(super::renderer::silhouettes(), after, "the second frame reuses the shadow");
        assert_eq!(crate::placed_document::refused_placed_expansions(), before);
        assert_eq!(warm.pixels, cold.pixels);
    }
}

#[test]
fn repeated_ink_effect_with_nested_placement_keeps_its_raster() {
    use crate::placed_document::{EXPANDED, PLACEMENT_LIMIT};
    use crate::tests::placed_document::{doc_with, serial};
    let _serial = serial();
    // Keep the placed object itself live in the raster's source, rather than
    // making outline art of it before either ink plane draws.
    let mut d = in_group(doc_with("placement-budget-cmyk-reuse", b"wide 1"), ("sketch.tornEdges", json!({})));
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let root = d.layers[0].children().unwrap()[0].id;
    d.node_mut(root).unwrap().opacity = 0.6;
    let d = d.with_placed_art();
    let opts = RenderOptions { progressive_placed: false, background: None, artboards: false, ..Default::default() };
    let limit = PLACEMENT_LIMIT.replace(1);
    let mut r = Renderer::new();
    let before = crate::placed_document::refused_placed_expansions();
    EXPANDED.set(0);
    let cold = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(EXPANDED.get() >= 2, "the whole-color effect draws multiple ink planes");
    let kept: Vec<_> = r.pixel_fx.values().map(|e| e.image.clone()).collect();
    assert!(!kept.is_empty(), "the complete color effect is cached");
    let warm = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    PLACEMENT_LIMIT.set(limit);
    assert!(kept.iter().all(|image| r.pixel_fx.values().any(|e| Arc::ptr_eq(&e.image, image))), "the warm frame reuses the exact rasters");
    assert_eq!(crate::placed_document::refused_placed_expansions(), before);
    assert_eq!(warm.pixels, cold.pixels);
}

/// A real tile is rasterized in the first band, then replayed from its cache
/// in the second. The subsequent sibling sees exactly the same allowance.
#[test]
fn pattern_tiles_charge_nested_placements_in_each_rasterize_band() {
    use super::raster::{RASTERIZE_BUDGET, image_bands};
    use crate::placed_document::{ExpansionFrame, PLACEMENT_LIMIT};
    use crate::tests::placed_document::{doc_with as placed_doc, serial};
    use vectorcraft_doc::pattern::PatternDef;
    use vectorcraft_effects::{PixelSpace, pixel::Channels};

    let _serial = serial();
    let mut doc = placed_doc("banded-placement-tile", b"wide 3");
    let placed = doc.remove(vectorcraft_doc::NodeId(50)).unwrap();
    let mut pattern = PatternDef::new("Band charge", vec![placed]);
    pattern.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
    doc.patterns.push(pattern);
    let doc = doc.with_placed_art();
    crate::pattern::release();

    with_small_banded_rasterize(|f, effect| {
        let _frame = ExpansionFrame::begin();
        let _tiles = crate::pattern::TileFrame::begin();
        let symbols = doc.symbol_boxes().quick();
        let f = crate::Frame { doc: &doc, symbols: &symbols, ..*f };
        let limit = PLACEMENT_LIMIT.replace(5);
        let budget = RASTERIZE_BUDGET.replace(72.0);
        let rect = f.visible;
        let space = PixelSpace {
            to_doc: Affine::IDENTITY,
            px: 1.0,
            center: rect.center(),
            size: rect.size().to_vec2(),
            painted: None,
            channels: Channels::Rgb,
            line: 1.0,
            extent: 0.0,
        };
        let bands = image_bands(rect, 1.0, space.to_doc, (12, 12), 72.0).unwrap();
        assert_eq!(bands.len(), 2);
        let mut data = vec![0; 12 * 12 * 4];
        let mut r = Renderer::new();
        let drawn = crate::pattern::tiles_drawn();
        let mut sibling_counts = Vec::new();
        let composed = r.rasterize_bands(&f, &effect, rect, &bands, (&mut data, 12, &space), &mut |r, ctx, f| {
            assert!(crate::pattern::set_pattern_paint(ctx, "Band charge", Affine::IDENTITY, f, r));
            assert_eq!(r.placed_expanded.snapshot().admitted(), 3, "the tile charges all of its work");
            sibling_counts.push((0..2).filter(|_| r.placed_expanded.admit(0)).count());
            assert_eq!(r.placed_expanded.snapshot().admitted(), 5);
        });
        RASTERIZE_BUDGET.set(budget);
        PLACEMENT_LIMIT.set(limit);
        assert!(composed);
        assert_eq!(crate::pattern::tiles_drawn() - drawn, 1, "the second band uses the cached tile");
        assert_eq!(sibling_counts, [2, 2]);
    });
}

/// A band-local shadow can visit a different subset of the whole content. If
/// the shared allowance runs out, no mixed version of the high-resolution
/// image may be written; the entire image is retried at frame resolution.
#[test]
fn a_band_with_a_cropped_shadow_and_refused_placements_is_discarded() {
    use super::entries::Content;
    use super::raster::{RASTERIZE_BUDGET, image_bands};
    use super::renderer::SHADOW_PIXEL_BUDGET;
    use crate::placed_document::{ExpansionFrame, PLACEMENT_LIMIT, refused_placed_expansions};
    use crate::tests::placed_document::{doc_with as placed_doc, serial};
    use vectorcraft_doc::{NodeId, NodeKind, color::BlendMode};
    use vectorcraft_effects::{PixelSpace, pixel::Channels};

    let _serial = serial();
    let mut doc = placed_doc("banded-shadow-placement-refusal", b"wide 2");
    let mut top = Arc::unwrap_or_clone(doc.remove(NodeId(50)).unwrap());
    let mut bottom = top.clone();
    bottom.id = doc.alloc_id();
    for (node, y) in [(&mut top, 10.0), (&mut bottom, 65.0)] {
        let NodeKind::PlacedDocument(p) = &mut node.kind else { panic!("a placed file") };
        p.xf = Affine::translate((10.0, y)) * Affine::scale(1.5);
    }
    let id = doc.alloc_id();
    let group = Node::group(id, vec![Arc::new(top), Arc::new(bottom)]);
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
    let doc = doc.with_placed_art();
    let group = doc.layers[0].children().unwrap()[0].clone();

    with_small_banded_rasterize(|f, effect| {
        let _frame = ExpansionFrame::begin();
        let symbols = doc.symbol_boxes().quick();
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let f = crate::Frame { doc: &doc, symbols: &symbols, visible: rect, ..*f };
        let reach = Rect::new(10.0, 10.0, 70.0, 95.0);
        let content = Content {
            node: &group,
            owner: Some(&group),
            instance: None,
            cache: Some(0),
            reach,
            object: reach,
            painted: &|| None,
            outline: None,
            letters: None,
            loose: false,
            bounds: None,
            kept: None,
            split: None,
            blend: Default::default(),
            part: Default::default(),
        };
        let shadow =
            [super::RasterFx::DropShadow { mode: BlendMode::Normal, opacity: 1.0, dx: 0.0, dy: 0.0, blur: 0.2, color: Color::BLACK, darkness: None }];
        let space = PixelSpace {
            to_doc: Affine::IDENTITY,
            px: 1.0,
            center: rect.center(),
            size: rect.size().to_vec2(),
            painted: None,
            channels: Channels::Rgb,
            line: 1.0,
            extent: 0.0,
        };
        let bands = image_bands(rect, 1.0, space.to_doc, (100, 100), 5_000.0).unwrap();
        assert_eq!(bands.len(), 2);
        let mut data = vec![0; 100 * 100 * 4];
        let mut r = Renderer::new();
        let limit = PLACEMENT_LIMIT.replace(3);
        let raster_budget = RASTERIZE_BUDGET.replace(5_000.0);
        let shadow_budget = SHADOW_PIXEL_BUDGET.replace(4_000.0);
        let refused = refused_placed_expansions();
        let silhouettes = super::renderer::silhouettes();
        let mut saw_refusal = false;
        let mut saw_crop = false;
        let composed = r.rasterize_bands(&f, &effect, rect, &bands, (&mut data, 100, &space), &mut |r, ctx, f| {
            r.raster_fx(ctx, f, &content, &shadow, false, &mut |r, ctx, f| {
                for child in group.children().unwrap() {
                    r.draw_arc(ctx, f, child);
                }
            });
            saw_refusal |= refused_placed_expansions() != refused;
            saw_crop |= r.shadows.values().any(|entry| entry.view.is_some());
        });
        SHADOW_PIXEL_BUDGET.set(shadow_budget);
        RASTERIZE_BUDGET.set(raster_budget);
        PLACEMENT_LIMIT.set(limit);
        assert!(super::renderer::silhouettes() > silhouettes, "a shadow silhouette draws");
        assert!(saw_crop, "the band crops the shadow rather than making its whole image");
        assert!(saw_refusal, "the spatially separated content reaches the lowered cap");
        assert!(!composed, "a refusal must discard every band rather than splice different admissions");
        assert_eq!(r.placed_expanded.snapshot().admitted(), 0, "the retry starts with the original budget");
        assert_eq!(refused_placed_expansions(), refused, "discarded bands do not report a final refusal");
        assert_eq!(data, vec![0; 100 * 100 * 4]);
    });
}
