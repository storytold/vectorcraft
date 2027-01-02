use super::*;
use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::pattern::{PatternEdit, RepeatSpec, pattern_paint};
use vectorcraft_doc::{Appearance, ColorMode, NodeId, NodeKind};

thread_local! {
    /// Report a fallback on the next tile rasterization, independently of the path union budget.
    pub(super) static REPORT_LOBE_FALLBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Count a brush stroke cut at the limit on the next tile rasterization, without making art that large.
    pub(super) static REPORT_BRUSH_CUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A 20×20 tile with a red 10×10 square in its top-left corner.
fn doc_with_pattern(tt: TileType) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let red = Node::path(
        NodeId(900),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let mut def = PatternDef::new("Checks", vec![Arc::new(red)]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    def.tile_type = tt;
    d.patterns.push(def);
    let id = d.alloc_id();
    let n = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn render(d: &Document, scale: f64) -> Rendered {
    let px = (200.0 * scale) as u32;
    Renderer::new().render(d, px, px, Affine::scale(scale), &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

/// Releasing a renderer drops the pattern art and tiles once drawing ends. The tiles can be drawn again.
#[test]
fn release_drops_pattern_art_between_tile_draws() {
    let doc = doc_with_pattern(TileType::Grid);
    let art = Arc::downgrade(&doc.patterns[0].art[0]);
    let mut renderer = Renderer::new();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let draw = |renderer: &mut Renderer, doc: &Document| renderer.render(doc, 200, 200, Affine::IDENTITY, &opts);
    let first = draw(&mut renderer, &doc);
    drop(doc);
    assert!(art.strong_count() > 0, "the pattern cache holds the art");

    let tiles = || CACHE.with_borrow(|cache| cache.tiles.iter().map(FrameCache::len).sum::<usize>());
    let drawn = tiles();
    assert!(drawn > 0);
    with_tile_renderer(|_| {
        renderer.release();
        assert_eq!(tiles(), drawn);
        assert!(art.strong_count() > 0, "the art stays while a tile draws");
        assert!(CACHE.with_borrow(|cache| cache.page.renderer.is_some()));
    });

    renderer.release();
    assert_eq!(tiles(), 0);
    assert_eq!(art.strong_count(), 0, "the cache releases the art");
    let again = draw(&mut renderer, &doc_with_pattern(TileType::Grid));
    assert!(again.pixels == first.pixels);
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 60 && p[2] < 60
}
fn is_white(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] > 200 && p[2] > 200
}

/// #1536: a raster effect drawn after a pattern fill is the same as without the pattern (the
/// pattern's paint transform must not resample the effect's raster).
#[test]
fn effects_after_a_pattern_fill_keep_their_place_and_size() {
    let fx = |id: &str, params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    for effect in [
        fx("blur.gaussian", serde_json::json!({"radius": 4.0})),
        fx("stylize.dropShadow", serde_json::json!({"x": 6, "y": 6, "blur": 3, "opacity": 100})),
    ] {
        let make = |with_pattern: bool| {
            let mut d = doc_with_pattern(TileType::Grid);
            let l = d.layers[0].id;
            let filled = d.children(Some(l)).unwrap()[0].id;
            d.remove(filled).unwrap();
            if with_pattern {
                let id = d.alloc_id();
                let n =
                    Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
                d.insert(Some(l), 0, n).unwrap();
            }
            let id = d.alloc_id();
            let mut n = Node::path(
                id,
                shapes::ellipse(Rect::new(120.0, 110.0, 180.0, 170.0)),
                Appearance::basic(Paint::solid(Color::rgb(0.5, 0.5, 0.5)), Paint::None, 0.0),
            );
            n.appearance.effects.push(effect.clone());
            let at = d.children(Some(l)).map_or(0, Vec::len);
            d.insert(Some(l), at, n).unwrap();
            d
        };
        // Supersampled, as raster exports draw.
        let one = |d: &Document| {
            let mut r = Renderer::new();
            r.render(
                d,
                200,
                200,
                Affine::IDENTITY,
                &RenderOptions { background: Some([255, 255, 255, 255]), supersample: true, ..Default::default() },
            )
        };
        let (with, without) = (one(&make(true)), one(&make(false)));
        for (x, y) in [(150, 140), (125, 140), (176, 160), (150, 172), (184, 176)] {
            assert_eq!(with.pixel(x, y), without.pixel(x, y), "{} at ({x}, {y})", effect.id);
        }
    }
}

fn doc_with_rasterized_pattern() -> Document {
    let mut d = doc_with_pattern(TileType::Grid);
    let mut art = (*d.patterns[0].art[0]).clone();
    art.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    art.opacity = 0.4;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
    let params = serde_json::json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
    d.patterns[0].art = vec![Arc::new(group)];
    d
}

#[test]
fn a_rasterize_image_drawn_in_bands_uses_the_export_mode_inside_pattern_tiles() {
    use crate::encode::{RasterExportOptions, RasterFormat};
    use crate::fx::RASTERIZE_BUDGET;

    let d = doc_with_rasterized_pattern();
    let png = RasterExportOptions::default().render_options(RasterFormat::Png);
    let export = RenderOptions { supersample: false, artboards: false, ..png };
    let canvas = RenderOptions { rasterize_bands: false, ..export.clone() };
    let interacting = RenderOptions { interacting: true, ..export.clone() };
    let dragging = RenderOptions { dragging: true, ..export.clone() };
    let mut r = Renderer::new();
    let budget = RASTERIZE_BUDGET.replace(40_000.0);
    let drawn = DRAWN.get();
    let samples = [&canvas, &export, &interacting, &dragging, &canvas, &export].map(|opts| r.render(&d, 40, 40, Affine::IDENTITY, opts).pixel(5, 5));
    RASTERIZE_BUDGET.set(budget);

    let [screen, png, live, drag, screen_again, png_again] = samples;
    assert!(screen[3] > 0, "the canvas tile retains partially transparent black");
    assert_eq!(png, [0; 4], "the PNG tile applies the Bitmap cutoff on its own grid");
    assert_eq!([live, drag, screen_again], [screen; 3], "interacting and dragging use the canvas tile");
    assert_eq!(png_again, png, "the cached export tile retains the cutoff");
    assert_eq!(DRAWN.get() - drawn, 2, "only one tile is drawn for each effective mode");
}

/// A pattern tile drawn inside a Rasterize band draws its own large Rasterize image in bands, on
/// the image's own grid.
#[test]
fn pattern_tiles_inside_a_rasterize_band_draw_large_images_on_their_own_grid() {
    use crate::fx::RASTERIZE_BUDGET;

    let mut d = doc_with_rasterized_pattern();
    let id = d.layers[0].children().unwrap()[0].id;
    let params = serde_json::json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144});
    d.node_mut(id).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(40_000.0);
    let before = crate::rasterize_band_fallbacks();
    let pixel = Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts).pixel(5, 5);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(crate::rasterize_band_fallbacks() - before, 0, "both Rasterize images complete in bands");
    assert_eq!(pixel, [0; 4], "the tile applies the Bitmap cutoff on its own grid");
}

/// Both planes of a transparent Bitmap in a Rasterize band have the same pixels left for the bands
/// of the pattern tiles they paint.
#[test]
fn transparent_bitmap_planes_in_a_rasterize_band_give_pattern_tiles_the_same_allowance() {
    let mut d = doc_with_rasterized_pattern();
    d.color_mode = ColorMode::Cmyk;
    let layer = Some(d.layers[0].id);
    let filled = d.children_mut(layer).unwrap().remove(0);
    let rasterize = |params| vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true };
    let mut bitmap = Node::group(d.alloc_id(), vec![filled]);
    let params = serde_json::json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 72});
    bitmap.appearance.effects.push(rasterize(params));
    let mut outer = Node::group(d.alloc_id(), vec![Arc::new(bitmap)]);
    outer.appearance.effects.push(rasterize(serde_json::json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144})));
    d.insert(layer, 0, outer).unwrap();

    // The outer image plans about 160,000 pixels and each plane's tile about 111,000.
    let (_, fallbacks) = render_with_band_budgets(&mut Renderer::new(), &d, 340_000);
    assert_eq!(fallbacks, 0, "the tiles of both planes complete in bands");
}

/// Render `d` in bands of at most 40,000 pixels with `frame_budget` band pixels for the frame, and
/// count the Rasterize images drawn without their bands.
fn render_with_band_budgets(r: &mut Renderer, d: &Document, frame_budget: u64) -> (Rendered, u64) {
    with_band_budgets(frame_budget, |opts| r.render(d, 200, 200, Affine::IDENTITY, opts))
}

/// Draw with the budgets and count of [`render_with_band_budgets`].
fn with_band_budgets<T>(frame_budget: u64, draw: impl FnOnce(&RenderOptions) -> T) -> (T, u64) {
    use crate::fx::{FRAME_BANDED_PIXEL_BUDGET, RASTERIZE_BUDGET};

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(40_000.0);
    let frame_budget = FRAME_BANDED_PIXEL_BUDGET.replace(frame_budget);
    let before = crate::rasterize_band_fallbacks();
    let drawn = draw(&opts);
    let fallbacks = crate::rasterize_band_fallbacks() - before;
    FRAME_BANDED_PIXEL_BUDGET.set(frame_budget);
    RASTERIZE_BUDGET.set(budget);
    (drawn, fallbacks)
}

/// Put the document's object `index` into a group with a transparent Bitmap Rasterize at
/// `resolution` ppi, after the `effects` before it. Below the object, the group holds 40% black
/// over the same box.
fn put_in_transparent_bitmap(d: &mut Document, index: usize, rect: Rect, resolution: u32, mut effects: Vec<vectorcraft_doc::Effect>) {
    let layer = Some(d.layers[0].id);
    let filled = d.children_mut(layer).unwrap().remove(index);
    let mut under = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    under.opacity = 0.4;
    let mut bitmap = Node::group(d.alloc_id(), vec![Arc::new(under), filled]);
    let params = serde_json::json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": resolution});
    effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
    bitmap.appearance.effects = effects;
    d.insert(layer, index, bitmap).unwrap();
}

/// Rectangles over the boxes in `fills`, bottom first, each filled with the pattern named beside it.
/// The patterns "Checks" and "Other" each hold a Bitmap image of about 111,000 pixels.
fn doc_with_two_rasterized_patterns(fills: &[(&str, Rect)]) -> Document {
    let mut d = doc_with_rasterized_pattern();
    let mut other = d.patterns[0].clone();
    other.name = "Other".into();
    d.patterns.push(other);
    let layer = Some(d.layers[0].id);
    d.children_mut(layer).unwrap().clear();
    for (i, (pattern, rect)) in fills.iter().enumerate() {
        let n = Node::path(d.alloc_id(), shapes::rectangle(*rect), Appearance::basic(pattern_paint(pattern), Paint::None, 0.0));
        d.insert(layer, i, n).unwrap();
    }
    d
}

/// The pattern tiles of a frame share its allowance of band pixels: a tile past it draws its
/// Rasterize image at the tile's own resolution, in a first render and in one that reuses the
/// earlier tile.
#[test]
fn pattern_tiles_share_the_frame_banded_pixel_allowance() {
    let d = doc_with_two_rasterized_patterns(&[("Checks", Rect::new(0.0, 0.0, 100.0, 200.0)), ("Other", Rect::new(100.0, 0.0, 200.0, 200.0))]);
    let mut r = Renderer::new();
    let (cold, cold_fallbacks) = render_with_band_budgets(&mut r, &d, 150_000);
    let (warm, warm_fallbacks) = render_with_band_budgets(&mut r, &d, 150_000);
    assert_eq!(cold_fallbacks, 1, "the second tile's bands go past the frame's allowance");
    assert_eq!(cold.pixel(5, 5), [0; 4], "the first tile applies the Bitmap cutoff on its own grid");
    assert!(cold.pixel(105, 5)[3] > 0, "the second tile draws at its own resolution");
    assert_eq!(warm_fallbacks, cold_fallbacks, "a reused tile charges the frame again");
    assert!(warm.pixels == cold.pixels, "both renders draw the same tiles");

    let (_, fallbacks) = render_with_band_budgets(&mut r, &d, 250_000);
    assert_eq!(fallbacks, 0, "both tiles fit in a larger allowance");
}

/// A tile draws its Rasterize image once when the image ends inside the tile, so the image takes its
/// band pixels from the frame once.
#[test]
fn a_rasterize_image_inside_its_tile_takes_its_band_pixels_once() {
    let d = doc_with_rasterized_pattern();
    // The image has about 111,000 pixels.
    let (shown, fallbacks) = render_with_band_budgets(&mut Renderer::new(), &d, 120_000);
    assert_eq!(fallbacks, 0, "the image completes in bands");
    assert_eq!(shown.pixel(5, 5), [0; 4], "the tile applies the Bitmap cutoff on its own grid");
}

/// The painted bounds include an object that an effect moves out of the tile while it is visible.
/// A hidden object contributes no paint, including inside a group.
#[test]
fn the_painted_boxes_of_a_tile_leave_out_hidden_art() {
    let d = doc_with_pattern(TileType::Grid);
    let square = |id: u64| {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(NodeId(id), shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0)), black)
    };
    let measured = |visible: bool, grouped: bool| {
        let mut moved = square(901);
        let params = serde_json::json!({"moveH": 90});
        moved.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        moved.visible = visible;
        let art = vec![Arc::new(square(900)), Arc::new(moved)];
        let mut def = d.patterns[0].clone();
        def.art = if grouped { vec![Arc::new(Node::group(NodeId(902), art))] } else { art };
        let painted = painted_boxes(&mut Renderer::new(), &d.symbol_boxes(), &def);
        assert!(!painted.is_empty(), "the square in the tile paints");
        (painted, def.tile)
    };
    for grouped in [false, true] {
        let (painted, _) = measured(true, grouped);
        assert!(painted.iter().any(|b| b.x1 > 104.0), "grouped {grouped}, shown: {painted:?}");
        let (painted, tile) = measured(false, grouped);
        assert!(painted.iter().all(|&b| tile.contains_rect(b)), "grouped {grouped}, hidden: {painted:?}");
    }
}

/// Adds a pattern whose tile is filled with "Checks".
fn add_outer_pattern(d: &mut Document) {
    let inner =
        Node::path(NodeId(910), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
    let mut outer = d.patterns[0].clone();
    outer.name = "Outer".into();
    outer.art = vec![Arc::new(inner)];
    d.patterns.push(outer);
}

/// The bands of a tile inside another pattern's tile are charged to the frame too.
#[test]
fn nested_pattern_tiles_share_the_frame_banded_pixel_allowance() {
    let mut d = doc_with_two_rasterized_patterns(&[("Outer", Rect::new(0.0, 0.0, 100.0, 200.0)), ("Other", Rect::new(100.0, 0.0, 200.0, 200.0))]);
    add_outer_pattern(&mut d);
    let mut r = Renderer::new();
    for turn in ["cold", "warm"] {
        let (_, fallbacks) = render_with_band_budgets(&mut r, &d, 150_000);
        assert_eq!(fallbacks, 1, "{turn}: the nested tile leaves too little for the second pattern");
    }
}

/// A tile painted by several objects is charged once a frame, also when one of them draws from a
/// cached effect raster that holds the tile.
#[test]
fn a_pattern_tile_painted_by_several_objects_is_charged_once_a_frame() {
    let mut d = doc_with_two_rasterized_patterns(&[
        ("Checks", Rect::new(0.0, 0.0, 100.0, 60.0)),
        ("Checks", Rect::new(0.0, 70.0, 100.0, 130.0)),
        ("Checks", Rect::new(0.0, 140.0, 100.0, 200.0)),
        ("Other", Rect::new(100.0, 0.0, 200.0, 200.0)),
    ]);
    let id = d.layers[0].children().unwrap()[0].id;
    let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
    d.node_mut(id).unwrap().appearance.effects.push(blur);
    let mut r = Renderer::new();
    for turn in ["cold", "warm"] {
        let drawn = DRAWN.get();
        let (_, fallbacks) = render_with_band_budgets(&mut r, &d, 250_000);
        assert_eq!(fallbacks, 0, "{turn}: both tiles fit in the frame's allowance");
        assert_eq!(DRAWN.get() - drawn, if turn == "cold" { 2 } else { 0 }, "{turn}: each tile is drawn once");
    }
}

/// Add a second Bitmap image to the given pattern, with the appearance of the first image in "Checks".
fn add_second_bitmap(d: &mut Document, pattern: usize, rect: Rect) {
    let mut black = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    black.opacity = 0.4;
    let mut second = Node::group(d.alloc_id(), vec![Arc::new(black)]);
    second.appearance = d.patterns[0].art[0].appearance.clone();
    d.patterns[pattern].art.push(Arc::new(second));
}

/// An effect raster that holds a tile with all its bands is drawn again in a frame that has drawn
/// the tile with only some of them.
#[test]
fn a_cached_raster_of_a_whole_tile_is_not_reused_after_a_partly_banded_one() {
    let left = Rect::new(0.0, 0.0, 100.0, 200.0);
    let mut d = doc_with_two_rasterized_patterns(&[("Checks", Rect::new(100.0, 0.0, 200.0, 200.0))]);
    let blurred = d.layers[0].children().unwrap()[0].id;
    let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
    d.node_mut(blurred).unwrap().appearance.effects.push(blur);
    // "Checks" gets a second Bitmap image, of about 71,000 pixels.
    add_second_bitmap(&mut d, 0, Rect::new(11.0, 11.0, 19.0, 19.0));

    let mut r = Renderer::new();
    let (_, fallbacks) = render_with_band_budgets(&mut r, &d, 250_000);
    assert_eq!(fallbacks, 0, "the blurred object's tile draws both images in bands");

    // Below it, "Other" leaves room for only the first image of the "Checks" tile.
    let layer = Some(d.layers[0].id);
    for (i, pattern) in ["Other", "Checks"].into_iter().enumerate() {
        let n = Node::path(d.alloc_id(), shapes::rectangle(left), Appearance::basic(pattern_paint(pattern), Paint::None, 0.0));
        d.insert(layer, i, n).unwrap();
    }
    let (warm, warm_fallbacks) = render_with_band_budgets(&mut r, &d, 250_000);
    let (fresh, fresh_fallbacks) = render_with_band_budgets(&mut Renderer::new(), &d, 250_000);
    assert_eq!(fresh_fallbacks, 2, "both objects draw the tile whose second image has no bands");
    assert_eq!(warm_fallbacks, fresh_fallbacks, "the cached raster does not fit in what is left");
    assert!(warm.pixels == fresh.pixels, "both renderers draw the same tile");
}

/// Both ink passes of a transparent Bitmap draw the same images of a tile in bands when an earlier
/// object has painted the tile in the page's ink plane, so both page planes hold the same Bitmap.
/// The Bitmap uses "Checks" directly or inside "Outer".
#[test]
fn transparent_bitmap_ink_passes_make_the_same_choice_for_a_tile_painted_earlier() {
    for (pattern, outer, second_bitmap, budget, at) in
        [("Checks", false, false, 260_000, 105), ("Outer", true, false, 260_000, 105), ("Outer", true, true, 370_000, 115)]
    {
        let bitmap = Rect::new(100.0, 100.0, 200.0, 200.0);
        let mut d = doc_with_two_rasterized_patterns(&[
            ("Checks", Rect::new(0.0, 0.0, 100.0, 100.0)),
            ("Other", Rect::new(0.0, 100.0, 100.0, 200.0)),
            (pattern, bitmap),
            ("Checks", Rect::new(100.0, 0.0, 200.0, 100.0)),
        ]);
        if outer {
            add_outer_pattern(&mut d);
        }
        if second_bitmap {
            add_second_bitmap(&mut d, 2, Rect::new(11.0, 11.0, 19.0, 19.0));
        }
        d.color_mode = ColorMode::Cmyk;
        put_in_transparent_bitmap(&mut d, 2, bitmap, 72, vec![]);

        // "Checks" and "Other" leave about 36,000 or 146,000 pixels. Each pass has to fit "Checks", of
        // about 112,000, again. With the second image it does, and leaves too little for that image's
        // 71,000.
        let mut r = Renderer::new();
        let (image, fallbacks) = render_with_band_budgets(&mut r, &d, budget);
        assert_eq!(fallbacks, 4, "{pattern} at {budget}: one image falls back in each pass of the Bitmap, in each page plane");
        // The image that falls back keeps its 40% black, and with the 40% black under it reaches
        // the Bitmap's cutoff. Drawn in bands it is clear, and the black under it alone is not enough.
        assert_eq!(image.pixel(at, at)[3], 255, "{pattern} at {budget}: the page's CMY plane has the pixel");
        let (inks, _) = with_band_budgets(budget, |opts| r.render_region_inks(&d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, opts));
        let k = inks[(at as usize * 200 + at as usize) * 4 + 3];
        assert!(k > 0, "{pattern} at {budget}: the page's K plane has the pixel too");
        for (x, y) in [(5, 5), (105, 5)] {
            assert_eq!(image.pixel(x, y), [0; 4], "{pattern} at {budget}: the tile outside the Bitmap at ({x}, {y}) keeps all its bands");
        }
    }
}

/// The live and coverage draws of a transparent Bitmap that falls back to the frame's resolution make
/// the same choice for a tile that an earlier object has painted at full coverage.
#[test]
fn bitmap_live_and_coverage_draws_make_the_same_choice_for_a_tile_painted_earlier() {
    let bitmap = Rect::new(100.0, 0.0, 200.0, 200.0);
    let mut d = doc_with_two_rasterized_patterns(&[("Checks", Rect::new(0.0, 0.0, 100.0, 200.0)), ("Checks", bitmap)]);
    let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
    put_in_transparent_bitmap(&mut d, 1, bitmap, 288, vec![blur]);

    // The first object's tile takes about 112,000 pixels, and each draw of the Bitmap as many again.
    // The Bitmap's own image needs about 320,000, more than either allowance has left, so it always
    // falls back and both draws run.
    for (budget, expected) in [(150_000, 3), (350_000, 1)] {
        let (_, fallbacks) = with_band_budgets(budget, |opts| {
            let opts = RenderOptions { coverage_opacity: true, ..opts.clone() };
            Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
        });
        assert_eq!(fallbacks, expected, "with {budget} pixels, the Bitmap falls back, and its tile in both draws or in neither");
    }
}

/// The live and coverage draws of a transparent Bitmap make the same choice for each tile when they
/// hold another transparent Bitmap, which draws its content live in the coverage draw too.
#[test]
fn bitmap_live_and_coverage_draws_make_the_same_choice_around_a_nested_bitmap() {
    // The objects in the outer Bitmap, bottom first: the pattern, and the resolution of the nested
    // Bitmap that holds it. A tile takes about 112,000 pixels, so 250,000 hold two and 150,000 one.
    // The outer Bitmap's image needs about 640,000, so it always falls back and both draws run.
    type Objects<'a> = &'a [(&'a str, Option<u32>)];
    let cases: [(&str, Objects, u64, u64); 6] = [
        ("tile before the nested Bitmap", &[("Checks", None), ("Checks", Some(72)), ("Other", None)], 250_000, 1),
        ("tile after the nested Bitmap", &[("Checks", Some(72)), ("Other", None), ("Checks", None)], 250_000, 1),
        // The coverage tile of "Outer" repeats the live "Checks" tile inside the nested Bitmap.
        ("nested tile after the nested Bitmap", &[("Checks", Some(72)), ("Outer", None), ("Other", None)], 250_000, 1),
        // "Other" falls back in both draws.
        ("room for one tile", &[("Checks", None), ("Checks", Some(72)), ("Other", None)], 150_000, 3),
        // The nested image needs more than 1,000,000 pixels, so it falls back in both draws, and in
        // the coverage draw it has a live and a coverage draw of its own.
        ("nested Bitmap at the drawing's resolution", &[("Checks", Some(576)), ("Other", None)], 250_000, 3),
        // Both of those draws reuse the tile painted below the nested Bitmap.
        ("tile before a nested Bitmap at the drawing's resolution", &[("Checks", None), ("Checks", Some(576))], 150_000, 3),
    ];
    for (name, objects, budget, expected) in cases {
        let width = 200.0 / objects.len() as f64;
        let column = |i: usize| Rect::new(i as f64 * width, 0.0, (i + 1) as f64 * width, 200.0);
        let fills: Vec<_> = objects.iter().enumerate().map(|(i, (pattern, _))| (*pattern, column(i))).collect();
        let mut d = doc_with_two_rasterized_patterns(&fills);
        if objects.iter().any(|(pattern, _)| *pattern == "Outer") {
            add_outer_pattern(&mut d);
        }
        for (i, (_, nested)) in objects.iter().enumerate() {
            if let Some(resolution) = nested {
                put_in_transparent_bitmap(&mut d, i, column(i), *resolution, vec![]);
            }
        }
        let layer = Some(d.layers[0].id);
        let children = std::mem::take(d.children_mut(layer).unwrap());
        let mut outer = Node::group(d.alloc_id(), children);
        let params = serde_json::json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 288});
        outer.appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
        d.insert(layer, 0, outer).unwrap();

        let (_, fallbacks) = with_band_budgets(budget, |opts| {
            let opts = RenderOptions { coverage_opacity: true, ..opts.clone() };
            Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
        });
        assert_eq!(fallbacks, expected, "{name}: apart from the outer Bitmap, each image falls back in both draws or in neither");

        // Flatten Transparency draws the art after its coverage, with the coverage's plan for bands.
        let (drawn, fallbacks) =
            with_band_budgets(budget, |opts| Renderer::new().render_region_and_coverage(&d, &d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, opts, true));
        assert!(drawn.coverage_bands, "{name}: the outer Bitmap falls back in the coverage");
        assert_eq!(fallbacks, 2 * expected, "{name}: the same images fall back in a region's art and in its coverage");
    }
}

/// The live and coverage draws of a transparent Bitmap make the same choice for a tile when the tile
/// cache dropped the tiles of an effect raster that the renderer still keeps.
#[test]
fn bitmap_draws_make_the_same_choice_after_the_tile_cache_drops_the_tiles_of_a_kept_raster() {
    let fills = [
        ("Checks", Rect::new(0.0, 0.0, 60.0, 200.0)),
        ("Checks", Rect::new(70.0, 0.0, 130.0, 200.0)),
        ("Other", Rect::new(140.0, 0.0, 200.0, 200.0)),
    ];
    let mut d = doc_with_two_rasterized_patterns(&fills);
    put_in_transparent_bitmap(&mut d, 1, fills[1].1, 72, vec![]);
    let layer = Some(d.layers[0].id);
    let children = std::mem::take(d.children_mut(layer).unwrap());
    let mut outer = Node::group(d.alloc_id(), children);
    let params = serde_json::json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 288});
    outer.appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
    d.insert(layer, 0, outer).unwrap();

    // The outer Bitmap's image needs about 640,000 pixels, so it falls back and both draws run. A tile
    // takes about 112,000.
    let mut r = Renderer::new();
    let mut render = || {
        let (_, fallbacks) = with_band_budgets(250_000, |opts| {
            let opts = RenderOptions { coverage_opacity: true, ..opts.clone() };
            r.render(&d, 200, 200, Affine::IDENTITY, &opts)
        });
        fallbacks
    };
    let cold = render();
    CACHE.with(|c| c.borrow_mut().tiles.iter_mut().for_each(FrameCache::clear));
    let drawn = DRAWN.get();
    let warm = render();

    assert_eq!(cold, 1, "only the outer Bitmap falls back while the nested one shares the tile");
    assert!(DRAWN.get() > drawn, "the second render draws the tiles again");
    assert_eq!(warm % 2, 1, "apart from the outer Bitmap, the last tile falls back in both draws or in neither");
}

/// A region's art and coverage make the same choice for a tile after a pattern that is painted both
/// directly and in a transparent Bitmap on its own grid, which the coverage draws as two tiles.
#[test]
fn region_art_and_coverage_make_the_same_choice_for_a_tile_after_a_bitmap() {
    let bitmap = Rect::new(100.0, 100.0, 200.0, 200.0);
    let mut d = doc_with_two_rasterized_patterns(&[
        ("Checks", Rect::new(0.0, 0.0, 100.0, 200.0)),
        ("Checks", bitmap),
        ("Other", Rect::new(100.0, 0.0, 200.0, 100.0)),
    ]);
    put_in_transparent_bitmap(&mut d, 1, bitmap, 72, vec![]);

    // Each tile takes about 112,000 pixels.
    for (budget, expected) in [(250_000, 1), (350_000, 0)] {
        let (drawn, fallbacks) =
            with_band_budgets(budget, |opts| Renderer::new().render_region_and_coverage(&d, &d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, opts, true));
        assert_eq!(drawn.coverage_bands, expected > 0, "with {budget} pixels");
        assert_eq!(fallbacks, 2 * expected, "with {budget} pixels, the last tile falls back in both draws or in neither");
        assert_eq!(drawn.art.pixel(5, 5), [0; 4], "with {budget} pixels, the first tile applies the Bitmap cutoff on its own grid");
        assert_eq!(drawn.art.pixel(105, 5)[3] > 0, expected > 0, "with {budget} pixels, the last tile's resolution");
    }
}

/// A transparent Bitmap reuses the tiles that an earlier one charged in both ink planes, so two
/// Bitmaps of the same pattern look the same when the allowance holds one tile of each plane.
#[test]
fn transparent_bitmaps_with_the_same_pattern_share_its_tiles() {
    let (first, second) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(100.0, 100.0, 200.0, 200.0));
    let mut d = doc_with_two_rasterized_patterns(&[("Checks", first), ("Checks", second)]);
    d.color_mode = ColorMode::Cmyk;
    put_in_transparent_bitmap(&mut d, 0, first, 72, vec![]);
    put_in_transparent_bitmap(&mut d, 1, second, 72, vec![]);
    let (image, fallbacks) = render_with_band_budgets(&mut Renderer::new(), &d, 260_000);
    assert_eq!(fallbacks, 0, "the second Bitmap reuses the tiles of both planes");
    assert_eq!(image.pixel(105, 105), image.pixel(5, 5));
}

/// A partly banded tile keeps its pixels when an unrelated pattern spends more of the allowance.
#[test]
fn a_partly_banded_tile_is_reused_after_another_pattern_spends_band_pixels() {
    let mut d = doc_with_two_rasterized_patterns(&[
        ("Other", Rect::new(0.0, 0.0, 100.0, 100.0)),
        ("Checks", Rect::new(100.0, 0.0, 200.0, 100.0)),
        ("Third", Rect::new(0.0, 100.0, 100.0, 200.0)),
        ("Checks", Rect::new(100.0, 100.0, 200.0, 200.0)),
    ]);
    d.color_mode = ColorMode::Rgb;
    add_second_bitmap(&mut d, 0, Rect::new(11.0, 11.0, 17.5, 17.5));
    let mut third = d.patterns[0].clone();
    third.name = "Third".into();
    third.art.remove(0);
    d.patterns.push(third);

    // At 0.03 pt per pixel, the first image plans about 112,000 pixels (334² plus band overlap)
    // and the second about 48,000 (up to 218² plus overlap). After "Other", 214,000 leaves about
    // 102,000, too little for the first "Checks" image but enough for both smaller images.
    let drawn = DRAWN.get();
    let (image, fallbacks) = render_with_band_budgets(&mut Renderer::new(), &d, 214_000);
    assert_eq!(DRAWN.get() - drawn, 3, "the second Checks object reuses the partly banded tile");
    assert_eq!(fallbacks, 2, "only the first image in each Checks object falls back");
    assert_eq!(image.pixel(105, 5), image.pixel(105, 105));
    assert_eq!(image.pixel(115, 15), image.pixel(115, 115));
}

/// An effect raster or type pixels reused from a cache charge the tiles they were drawn from.
#[test]
fn cached_rasters_charge_the_bands_of_their_pattern_tiles() {
    use vectorcraft_doc::text::{CharStyle, TextObject, TypeAntiAlias};

    let mut blurred =
        doc_with_two_rasterized_patterns(&[("Checks", Rect::new(0.0, 0.0, 100.0, 200.0)), ("Other", Rect::new(100.0, 0.0, 200.0, 200.0))]);
    let mut typed = doc_with_two_rasterized_patterns(&[("Other", Rect::new(100.0, 0.0, 200.0, 200.0))]);
    let id = blurred.layers[0].children().unwrap()[0].id;
    let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true };
    blurred.node_mut(id).unwrap().appearance.effects.push(blur);
    let style = CharStyle { size: 40.0, fill: pattern_paint("Checks"), ..Default::default() };
    let mut text = TextObject::point(craft_geom::Point::new(5.0, 60.0), "HHH", style);
    text.anti_alias = TypeAntiAlias::Crisp;
    let n = Node::new(typed.alloc_id(), NodeKind::Text(Box::new(text)));
    typed.insert(Some(typed.layers[0].id), 0, n).unwrap();

    for (what, d) in [("effect raster", blurred), ("type pixels", typed)] {
        let mut r = Renderer::new();
        let (cold, cold_fallbacks) = render_with_band_budgets(&mut r, &d, 150_000);
        let (warm, warm_fallbacks) = render_with_band_budgets(&mut r, &d, 150_000);
        assert_eq!(cold_fallbacks, 1, "{what}: the tile leaves too little for the second pattern");
        assert_eq!(warm_fallbacks, cold_fallbacks, "{what}: the cached pixels leave the same allowance");
        assert!(warm.pixels == cold.pixels, "{what}: both renders draw the same tiles");
        let (_, smaller) = render_with_band_budgets(&mut r, &d, 100_000);
        assert_eq!(smaller, 2, "{what}: pixels whose charge does not fit are drawn again");
        let (_, larger) = render_with_band_budgets(&mut r, &d, 250_000);
        assert_eq!(larger, 0, "{what}: pixels drawn without their bands are not kept");
    }
}

/// A pattern tile whose Rasterize image follows the document resolution is drawn again when that
/// resolution changes.
#[test]
fn pattern_tiles_redraw_when_document_raster_effects_ppi_changes() {
    let mut d = doc_with_rasterized_pattern();
    let art = Arc::make_mut(&mut d.patterns[0].art[0]);
    art.appearance.effects[0].params["useDocumentResolution"] = serde_json::json!(true);
    d.raster_effects_ppi = 72.0;

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let mut r = Renderer::new();
    r.render(&d, 40, 40, Affine::IDENTITY, &opts);
    let drawn = DRAWN.get();
    r.render(&d, 40, 40, Affine::IDENTITY, &opts);
    assert_eq!(DRAWN.get(), drawn, "the tile is reused at the same document resolution");

    d.raster_effects_ppi = 144.0;
    r.render(&d, 40, 40, Affine::IDENTITY, &opts);
    assert!(DRAWN.get() > drawn, "the document resolution change redraws the tile");
}

/// The first band draws the tile, and later bands reuse it. Each use reports the tile's Rasterize
/// fallbacks. The next render draws the tile again.
#[test]
fn a_pattern_tile_reuses_its_rasterize_fallback_across_bands_in_one_render() {
    use crate::fx::RASTERIZE_BUDGET;
    use crate::renderer::SYMBOL_START;
    use vectorcraft_doc::{MAX_SYMBOL_NODES, Symbol};

    let mut d = doc_with_rasterized_pattern();
    let art = d.patterns[0].art[0].children().unwrap()[0].clone();
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    Arc::make_mut(&mut d.patterns[0].art[0]).children_mut().unwrap()[0] = Arc::new(instance);
    let id = d.layers[0].children().unwrap()[0].id;
    let params = serde_json::json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144});
    d.node_mut(id).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });

    let opts = RenderOptions { rasterize_bands: true, background: None, artboards: false, ..Default::default() };
    let budget = RASTERIZE_BUDGET.replace(80_000.0);
    let start = SYMBOL_START.replace(MAX_SYMBOL_NODES);
    let mut r = Renderer::new();
    let drawn = DRAWN.get();
    let hits = HITS.get();
    let warnings = crate::rasterize_band_fallbacks();
    r.render(&d, 200, 200, Affine::IDENTITY, &opts);
    let fallback_draws = DRAWN.get() - drawn;
    let tile_hits = HITS.get() - hits;
    let fallbacks_per_draw = LAST_DRAW_FALLBACKS.get();
    let fallback_warnings = crate::rasterize_band_fallbacks() - warnings;
    SYMBOL_START.set(start);

    let drawn = DRAWN.get();
    let warnings = crate::rasterize_band_fallbacks();
    r.render(&d, 200, 200, Affine::IDENTITY, &opts);
    RASTERIZE_BUDGET.set(budget);

    assert_eq!(fallback_draws, 1, "the tile tries bands once in the render");
    assert!(tile_hits > 0, "later bands reuse the tile");
    assert!(fallbacks_per_draw > 0, "the tile draw reports Rasterize fallbacks");
    assert_eq!(fallback_warnings, (fallback_draws + tile_hits) * fallbacks_per_draw, "each tile use reports all of its fallbacks");
    assert_eq!(DRAWN.get() - drawn, 1, "the next render draws the tile again");
    assert_eq!(crate::rasterize_band_fallbacks() - warnings, 0, "the tile's bands complete with symbol work available");
}

#[test]
fn pattern_fill_is_periodic() {
    let d = doc_with_pattern(TileType::Grid);
    let r = render(&d, 1.0);
    for (x, y) in [(5, 5), (25, 5), (125, 145), (185, 65)] {
        assert!(is_red(r.pixel(x, y)), "({x},{y}) {:?}", r.pixel(x, y));
    }
    for (x, y) in [(15, 5), (5, 15), (135, 135), (175, 195)] {
        assert!(is_white(r.pixel(x, y)), "({x},{y}) {:?}", r.pixel(x, y));
    }
    // Periodic: pixel (x, y) equals (x + 20k, y + 20m).
    for y in (1..20).step_by(3) {
        for x in (1..20).step_by(3) {
            if x == 10 || y == 10 {
                continue;
            }
            assert_eq!(r.pixel(x, y), r.pixel(x + 60, y + 100));
        }
    }
}

/// A tile shows the art that an effect moves into another tile, and the art of a symbol that lies
/// there, as it shows the same art drawn there: on the page and in the swatch, for every tile type.
#[test]
fn a_tile_shows_art_that_lands_in_another_tile() {
    let square = |x: f64| {
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        Node::path(NodeId(900), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), red)
    };
    let half = 0.5;
    let types =
        [TileType::Grid, TileType::BrickByRow { offset: half }, TileType::BrickByColumn { offset: half }, TileType::HexByColumn, TileType::HexByRow];
    for tile_type in types {
        // One and a half tiles to the right, and farther than the tiles beside it.
        for by in [30.0, 90.0] {
            let doc = |art: Node| {
                let mut d = doc_with_pattern(tile_type);
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(square(by)) });
                d.patterns[0].art = vec![Arc::new(art)];
                d
            };
            let mut moved = square(0.0);
            let params = serde_json::json!({"moveH": by});
            moved.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            let instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::IDENTITY });
            let drawn = doc(square(by));
            let page = render(&drawn, 1.0);
            let swatch = render_pattern_swatch(&drawn, "Checks", 20).unwrap();
            let reds = |r: &Rendered| (0..r.height).flat_map(|y| (0..r.width).map(move |x| (x, y))).filter(|&(x, y)| is_red(r.pixel(x, y))).count();
            assert!(reds(&page) > 1000 && reds(&swatch) > 20, "{tile_type:?}, {by} pt: the art drawn there shows");
            for (name, art) in [("moved by an effect", moved), ("in a symbol", instance)] {
                let d = doc(art);
                let same =
                    |a: &Rendered, b: &Rendered| a.pixels.len() == b.pixels.len() && a.pixels.iter().zip(&b.pixels).all(|(a, b)| a.abs_diff(*b) <= 3);
                assert!(same(&render(&d, 1.0), &page), "{tile_type:?}, {by} pt, {name}: the page");
                assert!(same(&render_pattern_swatch(&d, "Checks", 20).unwrap(), &swatch), "{tile_type:?}, {by} pt, {name}: the swatch");
            }
        }
    }
}

/// A tile shows both its mark at the origin and a symbol whose art lies far away.
#[test]
fn a_tile_shows_a_mark_and_a_diagonally_distant_symbol() {
    let mut d = doc_with_pattern(TileType::Grid);
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let art = Node::path(NodeId(901), shapes::rectangle(Rect::new(12010.0, 12010.0, 12020.0, 12020.0)), blue);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(art) });
    let instance = Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::IDENTITY });
    d.patterns[0].art.push(Arc::new(instance));

    let page = render(&d, 1.0);
    assert!(is_red(page.pixel(5, 5)));
    let [r, g, b, _] = page.pixel(15, 15);
    assert!(r < 60 && g < 60 && b > 200, "the symbol paints blue at (15, 15)");
    assert!(is_white(page.pixel(5, 15)));
}

#[test]
fn pattern_fill_is_clipped_to_shape() {
    let mut d = doc_with_pattern(TileType::Grid);
    let id = d.layers[0].children().unwrap()[0].id;
    *d.node_mut(id).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
    let r = render(&d, 1.0);
    assert!(is_red(r.pixel(45, 45)));
    assert!(is_white(r.pixel(65, 65)));
}

#[test]
fn brick_pattern_shifts_rows() {
    let d = doc_with_pattern(TileType::BrickByRow { offset: 0.5 });
    let r = render(&d, 1.0);
    assert!(is_red(r.pixel(5, 5)));
    // Row 1 is shifted by half a tile.
    assert!(is_white(r.pixel(5, 25)) && is_red(r.pixel(15, 25)), "{:?} {:?}", r.pixel(5, 25), r.pixel(15, 25));
    assert!(is_red(r.pixel(5, 45)));
}

#[test]
fn pattern_follows_zoom_and_paint_transform() {
    let d = doc_with_pattern(TileType::Grid);
    let r = render(&d, 2.0);
    assert!(is_red(r.pixel(10, 10)) && is_white(r.pixel(30, 10)) && is_red(r.pixel(50, 10)));
    let mut d2 = d.clone();
    let id = d2.layers[0].children().unwrap()[0].id;
    vectorcraft_doc::pattern::transform_pattern_paints(d2.node_mut(id).unwrap(), Affine::translate((10.0, 0.0)));
    let r = render(&d2, 1.0);
    assert!(is_white(r.pixel(5, 5)) && is_red(r.pixel(15, 5)));
}

/// `doc_with_pattern(TileType::Grid)` with a 40×40 square on top of its rectangle, filled with
/// the same pattern scaled by `s`, as Transform Pattern Tiles leaves it.
fn doc_with_two_scales(s: f64) -> Document {
    let mut d = doc_with_pattern(TileType::Grid);
    let square = shapes::rectangle(Rect::new(120.0, 120.0, 160.0, 160.0));
    let mut n = Node::path(d.alloc_id(), square, Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
    vectorcraft_doc::pattern::transform_pattern_paints(&mut n, Affine::scale(s));
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    d
}

/// `d` drawn by `r` at `scale`.
fn frame(r: &mut Renderer, d: &Document, scale: f64) -> Rendered {
    let px = (200.0 * scale) as u32;
    r.render(d, px, px, Affine::scale(scale), &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

/// The tiles rasterized for renders on this thread so far: the tile renderer counts a frame for each.
fn tiles_rasterized() -> u64 {
    CACHE.with(|c| c.borrow().page.renderer.as_ref().map_or(0, |r| r.stamp))
}

#[test]
fn objects_at_two_pattern_scales_keep_their_tiles_between_frames() {
    // At 100% the rectangle's tile is rasterized at scale 1, and the square's tile is
    // rasterized at 0.25, or at 2 when its tiles are scaled to 101%.
    for s in [0.25, 1.01] {
        let d = doc_with_two_scales(s);
        let mut r = Renderer::new();
        let start = tiles_rasterized();
        let first = frame(&mut r, &d, 1.0).pixels;
        assert_eq!(tiles_rasterized() - start, 2, "tiles scaled by {s}: a tile for each object");
        for _ in 0..3 {
            assert!(frame(&mut r, &d, 1.0).pixels == first, "tiles scaled by {s}");
        }
        assert_eq!(tiles_rasterized() - start, 2, "tiles scaled by {s}: later frames draw both objects from their tiles");
        // After a frame at 200%, the next frame at 100% draws from the tiles made at 100%.
        frame(&mut r, &d, 2.0);
        let zoomed = tiles_rasterized();
        assert!(frame(&mut r, &d, 1.0).pixels == first, "tiles scaled by {s}");
        assert_eq!(tiles_rasterized(), zoomed, "tiles scaled by {s}: back at 100%");
    }
}

/// How many objects the renderer of swatches (when `swatch`) or of the tiles of renders keeps bounds
/// and paths for, and whether `n` is one of them.
fn tile_geometry(swatch: bool, n: &Arc<Node>) -> (usize, bool) {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let r = c.kept(swatch).renderer.as_ref().expect("a tile was drawn");
        (r.geom.len(), r.geom.contains_key(&(Arc::as_ptr(n) as usize)))
    })
}

/// Give the pattern of `d` new art, as an edit does, and return the art it had.
fn move_tile_art(d: &mut Document) -> std::sync::Weak<Node> {
    let mut art = (*d.patterns[0].art[0]).clone();
    art.transform(Affine::translate((0.25, 0.0)), false);
    let old = std::mem::replace(&mut d.patterns[0].art, vec![Arc::new(art)]);
    Arc::downgrade(&old[0])
}

/// The tile renderer lets go of the versions of a pattern's art that it no longer draws, whether the
/// tiles are drawn for a page or a swatch, in one pass or in a pass for each ink plane.
#[test]
fn edits_of_a_pattern_do_not_pile_up_in_the_tile_renderer() {
    type Draw = fn(&mut Renderer, &Document);
    let page: Draw = |r, d| drop(frame(r, d, 1.0));
    let swatch: Draw = |_, d| drop(render_pattern_swatch(d, "Checks", 20));
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        for (name, draw) in [("page", page), ("swatch", swatch)] {
            let mut d = doc_with_pattern(TileType::Grid);
            d.color_mode = mode;
            let mut r = Renderer::new();
            draw(&mut r, &d);
            let oldest = move_tile_art(&mut d);
            for _ in 0..12 {
                draw(&mut r, &d);
                move_tile_art(&mut d);
            }
            draw(&mut r, &d);
            let (kept, newest) = tile_geometry(name == "swatch", &d.patterns[0].art[0]);
            assert!(newest, "{mode:?} {name}: the art drawn last stays");
            assert!(kept <= 4, "{mode:?} {name}: {kept} versions kept");
            assert!(oldest.upgrade().is_none(), "{mode:?} {name}: nothing keeps the art drawn first");
        }
    }
}

/// What the tiles of one render made stays after it, however many tiles it draws: later renders that
/// draw from those tiles leave it alone, and so do three that draw one of the patterns again, and any
/// number of swatches.
#[test]
fn a_render_keeps_what_all_its_tiles_used() {
    let mut d = doc_with_pattern(TileType::Grid);
    let l = d.layers[0].id;
    for i in 0..8u8 {
        let mut def = d.patterns[0].clone();
        def.name = format!("Checks {i}");
        def.art = vec![Arc::new((*def.art[0]).clone())];
        let at = f64::from(i) * 20.0;
        let square = shapes::rectangle(Rect::new(at, 0.0, at + 20.0, 20.0));
        let n = Node::path(d.alloc_id(), square, Appearance::basic(pattern_paint(&def.name), Paint::None, 0.0));
        d.patterns.push(def);
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    let mut r = Renderer::new();
    let start = tiles_rasterized();
    for _ in 0..6 {
        frame(&mut r, &d, 1.0);
        assert_eq!(tiles_rasterized() - start, 9, "each tile is drawn once");
        for p in &d.patterns {
            render_pattern_swatch(&d, &p.name, 20).unwrap();
        }
        for p in &d.patterns {
            assert!(tile_geometry(false, &p.art[0]).1, "the art of {} stays", p.name);
        }
    }
    let edits = 3;
    for edit in 1..=edits {
        move_tile_art(&mut d);
        frame(&mut r, &d, 1.0);
        assert_eq!(tiles_rasterized() - start, 9 + edit, "only the edited pattern's tile is drawn again");
        for p in &d.patterns {
            assert!(tile_geometry(false, &p.art[0]).1, "edit {edit}: the art of {} stays", p.name);
        }
    }
    // The next edit is the fourth render since the first one, whose other art is let go.
    move_tile_art(&mut d);
    frame(&mut r, &d, 1.0);
    let (kept, newest) = tile_geometry(false, &d.patterns[0].art[0]);
    assert!(newest && kept <= 4, "{kept} objects kept");
}

/// A panic while a tile is drawn drops the kept renderer. The one made in its place keeps what the
/// tiles of a render used as long as the first one did, also when the same render goes on with it.
#[test]
fn a_tile_renderer_made_after_a_panic_keeps_the_last_renders_too() {
    type Draw = fn(&mut Renderer, &Document);
    let page: Draw = |r, d| drop(frame(r, d, 1.0));
    let swatch: Draw = |_, d| drop(render_pattern_swatch(d, "Checks", 20));
    for (name, draw) in [("page", page), ("swatch", swatch)] {
        let is_swatch = name == "swatch";
        let mut d = doc_with_pattern(TileType::Grid);
        let mut r = Renderer::new();
        for _ in 0..8 {
            draw(&mut r, &d);
            move_tile_art(&mut d);
        }
        // The page's tiles are drawn inside a render, swatches outside one.
        let render = (!is_swatch).then(TileFrame::begin);
        assert!(std::panic::catch_unwind(|| with_tile_renderer(|_| panic!("tile boom"))).is_err());
        let first = d.patterns[0].art[0].clone();
        draw(&mut r, &d);
        drop(render);
        for later in 1..=3 {
            move_tile_art(&mut d);
            draw(&mut r, &d);
            assert!(tile_geometry(is_swatch, &first).1, "{name}: the first art stays after {later} later renders");
        }
        move_tile_art(&mut d);
        draw(&mut r, &d);
        let (kept, stays) = tile_geometry(is_swatch, &first);
        assert!(!stays && kept <= 4, "{name}: the fourth later render lets the first art go, {kept} objects kept");
    }
}

#[test]
fn kept_tiles_draw_what_a_new_renderer_draws() {
    // A new renderer on a thread of its own starts with no tiles.
    let fresh = |d: &Document, zoom: f64| {
        let d = d.clone();
        std::thread::spawn(move || frame(&mut Renderer::new(), &d, zoom).pixels).join().unwrap()
    };
    let mut d = doc_with_two_scales(0.25);
    let mut r = Renderer::new();
    // Pixel (130, 130) is red in the square's tiles and clear in the rectangle's, (133, 133) is
    // clear in both, and (103, 103), outside the square, is red in the rectangle's.
    let first = frame(&mut r, &d, 1.0);
    assert!(is_red(first.pixel(130, 130)) && is_white(first.pixel(133, 133)) && is_red(first.pixel(103, 103)));
    for zoom in [1.0, 2.0, 1.0, 0.5, 2.0, 1.0] {
        assert!(frame(&mut r, &d, zoom).pixels == fresh(&d, zoom), "zoom {zoom}");
    }
    // Change the tile type as Pattern Options does.
    d.patterns[0].tile_type = TileType::BrickByRow { offset: 0.5 };
    for zoom in [2.0, 1.0] {
        assert!(frame(&mut r, &d, zoom).pixels == fresh(&d, zoom), "brick, zoom {zoom}");
    }
    // Replace the art as Done Editing Pattern does.
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    d.patterns[0].art = vec![Arc::new(Node::path(NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), blue))];
    for zoom in [1.0, 2.0] {
        assert!(frame(&mut r, &d, zoom).pixels == fresh(&d, zoom), "new art, zoom {zoom}");
    }
}

/// A pattern placed a whole number of periods away is drawn as one placed at the origin, also where
/// that is farther than the painter's `f32` tells one pixel from the next.
#[test]
fn a_pattern_placed_far_away_is_drawn_as_one_placed_near() {
    let draw = |tt: TileType, at: Vec2, zoom: f64| {
        let mut d = doc_with_pattern(tt);
        let id = d.children(Some(d.layers[0].id)).unwrap()[0].id;
        let paint = Paint::Pattern { pattern: "Checks".into(), xf: Affine::translate(at) };
        d.node_mut(id).unwrap().appearance = Appearance::basic(paint, Paint::None, 0.0).into();
        frame(&mut Renderer::new(), &d, zoom)
    };
    // The brick's period is 20 × 40.
    for tt in [TileType::Grid, TileType::BrickByRow { offset: 0.5 }] {
        for zoom in [1.0, 2.0] {
            let near = draw(tt, Vec2::ZERO, zoom);
            let px = zoom as u32;
            assert!(is_red(near.pixel(5 * px, 5 * px)) && is_white(near.pixel(15 * px, 15 * px)), "{tt:?} at {zoom}");
            for at in [Vec2::new(2e9, 0.0), Vec2::new(-2e6, 3e9), Vec2::new(20.0, -40.0)] {
                assert!(draw(tt, at, zoom).pixels == near.pixels, "{tt:?} moved by {at:?} at {zoom}");
            }
        }
    }
}

#[test]
fn kept_tiles_stay_within_the_budget() {
    // The rectangle's tile is 20 pixels a side per 100% of zoom, and the square's tile is 5
    // pixels a side per 100% of zoom. The budget holds the rectangle's tile at 400% and both
    // tiles at 200%; the tiles drawn from 100% to 400% need more.
    let d = doc_with_two_scales(0.25);
    let tile = |side: usize| size_of::<TileEntry>() + side * side * 4;
    let budget = tile(80) + tile(40) + tile(10);
    CACHE.with(|c| c.borrow_mut().tiles[Ink::Display.index()] = FrameCache::new(budget, usize::MAX));
    let kept = || {
        CACHE.with(|c| {
            let c = c.borrow();
            let tiles = &c.tiles[Ink::Display.index()];
            (tiles.len(), tiles.bytes())
        })
    };
    let mut r = Renderer::new();
    for zoom in [1.0, 2.0, 4.0] {
        frame(&mut r, &d, zoom);
        let drawn = tiles_rasterized();
        frame(&mut r, &d, zoom);
        assert_eq!(tiles_rasterized(), drawn, "zoom {zoom}: the next frame draws from the tiles just made");
        let (len, bytes) = kept();
        assert!(len >= 2 && bytes <= budget, "zoom {zoom}: {len} tiles, {bytes} bytes");
    }
    // Tiles were rasterized at five scales (0.25, 0.5, 1, 2 and 4); the cache dropped the least
    // recently used tiles first.
    assert!(kept().0 < 5, "{:?}", kept());
    let before = tiles_rasterized();
    frame(&mut r, &d, 1.0);
    assert!(tiles_rasterized() > before, "a tile of 100% was dropped");
    assert!(kept().1 <= budget, "{:?}", kept());
}

/// A pattern whose art is an image that can't be decoded: every frame that draws the pattern
/// counts the failure ([`crate::paint::decode_failures`]), from a new tile or from the
/// tile kept.
#[test]
fn kept_tiles_count_the_images_they_could_not_decode() {
    use vectorcraft_doc::{ImageBlob, ImageObject};
    // A tile of art with an image is drawn again when the fonts change, and other tests add
    // fonts, so the frames come from a run in which the fonts stayed the same. Each run draws a
    // new document, whose first frame finds no tile kept from an earlier run.
    let _fonts = crate::tests_fontchange::fonts_steady();
    let (failures, rasterized) = crate::tests_fontchange::with_fonts_unchanged(|| {
        let mut d = doc_with_pattern(TileType::Grid);
        // A PNG signature with nothing after it.
        d.images.insert("cut".into(), ImageBlob::new("image/png", b"\x89PNG\r\n\x1a\n".to_vec()));
        let im =
            ImageObject { key: "cut".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.patterns[0].art = vec![Arc::new(Node::new(NodeId(901), NodeKind::Image(Box::new(im))))];
        let mut r = Renderer::new();
        let start = tiles_rasterized();
        let failures = [0, 1, 2].map(|_| {
            let before = crate::paint::decode_failures();
            frame(&mut r, &d, 1.0);
            crate::paint::decode_failures() > before
        });
        (failures, tiles_rasterized() - start)
    });
    for (n, failed) in failures.into_iter().enumerate() {
        assert!(failed, "frame {n}");
    }
    assert_eq!(rasterized, 1, "the later frames draw from the tile kept");
}

/// A pattern whose art is an image there is no room to decode: every frame that draws the pattern
/// names it ([`crate::DecodeFailures`]), from a new tile or from the tile kept.
#[test]
fn kept_tiles_name_the_images_there_was_no_room_to_decode() {
    use vectorcraft_doc::{ImageBlob, ImageObject};
    let mut png = vec![];
    image::RgbaImage::from_pixel(10, 10, image::Rgba([151, 22, 93, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let blob = ImageBlob::new("image/png", png);
    let _fonts = crate::tests_fontchange::fonts_steady();
    let (named, rasterized) = crate::tests_fontchange::with_fonts_unchanged(|| {
        let mut d = doc_with_pattern(TileType::Grid);
        d.images.insert("plum".into(), blob.clone());
        let im =
            ImageObject { key: "plum".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.patterns[0].art = vec![Arc::new(Node::new(NodeId(901), NodeKind::Image(Box::new(im))))];
        let mut r = Renderer::new();
        let start = tiles_rasterized();
        let named = crate::with_decode_room(0, || {
            [0, 1, 2].map(|_| {
                let before = crate::decode_failures();
                frame(&mut r, &d, 1.0);
                crate::DecodeFailures::since(before).no_room_for(&blob)
            })
        });
        (named, tiles_rasterized() - start)
    });
    assert_eq!(named, [true; 3]);
    assert_eq!(rasterized, 1, "the later frames draw from the tile kept");
}

/// A tile kept without an image there was no room to decode is drawn again when there is more room,
/// and only then: with the same room, or once it has the image, later frames draw the tile kept.
#[test]
fn a_tile_that_left_out_an_image_is_drawn_again_when_there_is_more_room() {
    use vectorcraft_doc::{ImageBlob, ImageObject};
    let _fonts = crate::tests_fontchange::fonts_steady();
    let mut run = 0;
    let (frames, colors, blue) = crate::tests_fontchange::with_fonts_unchanged(|| {
        // Each run has an image that nothing has decoded.
        run += 1;
        let mut png = vec![];
        image::RgbaImage::from_pixel(10, 10, image::Rgba([19, 71, run, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let blob = ImageBlob::new("image/png", png);
        let mut d = doc_with_pattern(TileType::Grid);
        d.images.insert("pine".into(), blob.clone());
        let im =
            ImageObject { key: "pine".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.patterns[0].art = vec![Arc::new(Node::new(NodeId(901), NodeKind::Image(Box::new(im))))];
        let mut r = Renderer::new();
        let mut colors = vec![];
        // The image takes 400 bytes as RGBA.
        let frames = [0, 0, 399, 399, 400, 0].map(|room| {
            crate::with_decode_room(room, || {
                let (before, drawn) = (crate::decode_failures(), tiles_rasterized());
                colors.push(frame(&mut r, &d, 1.0).pixel(5, 5));
                (tiles_rasterized() - drawn, crate::DecodeFailures::since(before).no_room_for(&blob))
            })
        });
        (frames, colors, run)
    });
    assert_eq!(frames, [(1, true), (0, true), (1, true), (0, true), (1, false), (0, false)]);
    let (paper, image) = ([255; 4], [19, 71, blue, 255]);
    assert_eq!(colors, [paper, paper, paper, paper, image, image]);
}

/// A tile without a CMYK image there wasn't enough memory to read is drawn again once there is, with
/// the same room for decoded pixels as before.
#[test]
fn a_tile_that_left_out_a_cmyk_image_is_drawn_again_once_its_inks_can_be_read() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    use vectorcraft_doc::{ImageBlob, ImageObject};
    let _fonts = crate::tests_fontchange::fonts_steady();
    let mut run = 0;
    let (short, enough, colors) = crate::tests_fontchange::with_fonts_unchanged(|| {
        // Each run has an image that nothing has decoded.
        run += 1;
        let blob = ImageBlob::cmyk_tiff(&Inks::new(10, 10, [204, 31, 9, run].repeat(100)).unwrap()).unwrap();
        let mut d = doc_with_pattern(TileType::Grid);
        d.images.insert("teal".into(), blob.clone());
        let im =
            ImageObject { key: "teal".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.patterns[0].art = vec![Arc::new(Node::new(NodeId(901), NodeKind::Image(Box::new(im))))];
        let mut r = Renderer::new();
        let mut colors = vec![];
        let mut draw = || {
            let (before, drawn) = (crate::decode_failures(), tiles_rasterized());
            colors.push(frame(&mut r, &d, 1.0).pixel(5, 5));
            (tiles_rasterized() - drawn, crate::DecodeFailures::since(before).no_room_for(&blob))
        };
        let short = with_image_room(1, &mut draw);
        let enough = [draw(), draw()];
        (short, enough, colors)
    });
    assert_eq!(short, (1, true));
    assert_eq!(enough, [(1, false), (0, false)], "drawn again once, then kept");
    assert_eq!(colors[0], [255; 4], "left out");
    assert!(colors[1][0] < 128 && colors[1] == colors[2], "cyan ink: {colors:?}");
}

/// A tile of a pattern without images, drawn again at each new zoom, doesn't add up the bytes of
/// the shared store's images.
#[test]
fn tiles_without_images_do_not_read_the_image_store() {
    use crate::images::PINNED_SCANS;
    let _fonts = crate::tests_fontchange::fonts_steady();
    let (scans, tiles) = crate::tests_fontchange::with_fonts_unchanged(|| {
        let d = doc_with_pattern(TileType::Grid);
        let mut r = Renderer::new();
        let (scans, tiles) = (PINNED_SCANS.get(), tiles_rasterized());
        for zoom in [1.0, 2.0, 3.0] {
            frame(&mut r, &d, zoom);
        }
        (PINNED_SCANS.get() - scans, tiles_rasterized() - tiles)
    });
    assert!(tiles >= 3, "each zoom draws the tile again");
    assert_eq!(scans, 0);
}

/// A tile warmed outside a reporting scope still reports its stroke fallback when reused.
#[test]
fn kept_tiles_report_a_stroke_lobe_fallback() {
    use crate::effects::stroke::with_trim_inner_lobes;

    let _fonts = crate::tests_fontchange::fonts_steady();
    let (fallback, rasterized) = crate::tests_fontchange::with_fonts_unchanged(|| {
        with_trim_inner_lobes(true, || {
            let d = doc_with_pattern(TileType::Grid);
            let mut r = Renderer::new();
            let start = tiles_rasterized();
            REPORT_LOBE_FALLBACK.set(true);
            frame(&mut r, &d, 1.0);
            let (_, fallback) = with_lobe_fallback(|| frame(&mut r, &d, 1.0));
            (fallback, tiles_rasterized() - start)
        })
    });
    assert_eq!(rasterized, 1, "the second render reuses the tile");
    assert!(fallback);
}

/// The images in a pattern's tile are drawn as the frame draws images (File Handling › Display
/// Bitmaps as Anti-aliased Images, #10712): smoothed, a scaled-up 2×2 checker shows greys between
/// its squares; not smoothed, every pixel is one of its own colors. Tiles drawn each way are kept
/// apart.
#[test]
fn tiles_smooth_their_images_when_the_frame_does() {
    use vectorcraft_doc::{ImageBlob, ImageObject};
    let img = image::RgbaImage::from_fn(2, 2, |x, y| image::Rgba(if (x + y) % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut d = doc_with_pattern(TileType::Grid);
    d.images.insert("checker".into(), ImageBlob::new("image/png", png));
    // The 2×2 image fills the 20×20 tile.
    let im =
        ImageObject { key: "checker".into(), width: 2, height: 2, xf: Affine::scale(10.0), link: None, placement: Default::default(), pixels: None };
    d.patterns[0].art = vec![Arc::new(Node::new(NodeId(901), NodeKind::Image(Box::new(im))))];
    let mut r = Renderer::new();
    let mut greys = |smooth_images: bool, smooth_shrunk_images: bool| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), smooth_images, smooth_shrunk_images, ..Default::default() };
        let out = r.render(&d, 80, 80, Affine::scale(4.0), &opts);
        // Across the first tile, 80 pixels wide at this zoom.
        (2..78).filter(|x| (16..240).contains(&out.pixel(*x, 20)[0])).count()
    };
    assert_eq!(greys(false, false), 0, "not smoothed: black, then white");
    assert!(greys(true, false) >= 4, "smoothed: a ramp from black to white");
    assert_eq!(greys(false, true), 0, "not smoothed when enlarged: the smoothed tile is not shown");
}

/// Art without images in a turned pattern is drawn on screen as it is with image smoothing on.
#[test]
fn a_turned_pattern_without_images_is_smooth_with_smooth_shrunk_images() {
    let d = doc_with_pattern(TileType::Grid);
    let draw = |smooth_images: bool, smooth_shrunk_images: bool| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), smooth_images, smooth_shrunk_images, ..Default::default() };
        Renderer::new().render(&d, 80, 80, Affine::rotate(0.3) * Affine::scale(1.3), &opts).pixels
    };
    assert!(draw(false, true) == draw(true, false));
    assert!(draw(false, false) != draw(true, false), "hard tile pixels differ in this view");
}

/// The template layers and guides in a pattern's tile, and in the tile of a pattern that fills its
/// art, are drawn when the frame draws them, and left out when an export or the view leaves them
/// out. A layer with Preview off is an outline on screen only. Tiles drawn each way are kept apart.
#[test]
fn tiles_leave_out_the_templates_and_guides_the_frame_does() {
    use vectorcraft_doc::LayerColor;
    let square = |id: u64, r: Rect, c: Color| Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0));
    let layer = |id: u64, held: Node, set: &dyn Fn(&mut NodeKind)| {
        let mut n = Node::layer(NodeId(id), "Sublayer", LayerColor::Preset(1));
        n.children_mut().unwrap().push(Arc::new(held));
        set(&mut n.kind);
        Arc::new(n)
    };
    let notes = layer(910, square(911, Rect::new(10.0, 0.0, 20.0, 10.0), Color::rgb(0.0, 0.0, 1.0)), &|k| {
        if let NodeKind::Layer { template, .. } = k {
            *template = true;
        }
    });
    let outlined = layer(920, square(921, Rect::new(0.0, 10.0, 10.0, 20.0), Color::rgb(0.0, 1.0, 0.0)), &|k| {
        if let NodeKind::Layer { preview, .. } = k {
            *preview = false;
        }
    });
    let mut guide = square(930, Rect::new(12.0, 12.0, 18.0, 18.0), Color::BLACK);
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let guide = Arc::new(guide);
    let tile = |added: &[&Arc<Node>], nested: bool| {
        let mut d = doc_with_pattern(TileType::Grid);
        d.patterns[0].art.extend(added.iter().map(|n| (*n).clone()));
        if nested {
            let mut cover = square(940, Rect::new(0.0, 0.0, 20.0, 20.0), Color::BLACK);
            cover.appearance = Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0).into();
            d.patterns.push(PatternDef::new("Outer", vec![Arc::new(cover)]));
            let filled = d.layers[0].children().unwrap()[0].id;
            d.node_mut(filled).unwrap().appearance = Appearance::basic(pattern_paint("Outer"), Paint::None, 0.0).into();
        }
        d
    };
    let screen = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let export = RenderOptions { skip_templates: true, ..screen.clone() };
    let no_templates = RenderOptions { hide_templates: true, ..screen.clone() };
    let no_guides = RenderOptions { hide_guides: true, ..screen.clone() };
    let mut r = Renderer::new();
    let mut draw = |d: &Document, opts: &RenderOptions| r.render(d, 80, 80, Affine::scale(2.0), opts);
    for nested in [false, true] {
        let all = tile(&[&notes, &outlined, &guide], nested);
        let shown = draw(&all, &screen);
        assert_eq!(shown.pixel(30, 10), [0, 0, 255, 255], "nested {nested}: the canvas shows the template");
        assert_eq!(shown.pixel(10, 30), [255; 4], "nested {nested}: Preview is off");
        let exported = draw(&all, &export);
        assert_eq!(exported.pixel(10, 30), [0, 255, 0, 255], "nested {nested}: an export ignores Preview");
        assert!(exported.pixels == draw(&tile(&[&outlined], nested), &export).pixels, "nested {nested}: an export leaves out both");
        assert!(draw(&all, &no_templates).pixels == draw(&tile(&[&outlined, &guide], nested), &screen).pixels, "nested {nested}: Hide Template");
        let without_guide = draw(&tile(&[&notes, &outlined], nested), &screen);
        assert!(shown.pixels != without_guide.pixels, "nested {nested}: the canvas shows the guide");
        assert!(draw(&all, &no_guides).pixels == without_guide.pixels, "nested {nested}: Hide Guides");
        assert!(draw(&all, &screen).pixels == shown.pixels, "nested {nested}: the canvas shows both again");
    }
}

/// The tiles of patterns whose art holds nothing that a view or an export leaves out are drawn once
/// for all of them. A template layer in the art of a symbol that the inner pattern shows makes each
/// view that leaves it out draw its own tiles, which are kept as well.
#[test]
fn a_tile_that_leaving_templates_out_does_not_change_serves_every_view() {
    use vectorcraft_doc::{LayerColor, Symbol};
    // `repeated`: the color a Repeater gives a symbol instance paints the inner pattern.
    let doc = |template: bool, repeated: bool| {
        let mut d = doc_with_pattern(TileType::Grid);
        let mut layer = Node::layer(NodeId(950), "Art", LayerColor::Preset(1));
        if let NodeKind::Layer { template: is, children, .. } = &mut layer.kind {
            *is = template;
            children.append(&mut d.patterns[0].art);
        }
        d.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(Node::group(NodeId(951), vec![Arc::new(layer)])), dynamic: false });
        let shown = Node::new(NodeId(952), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        d.patterns[0].art = vec![Arc::new(shown)];
        let fill = if repeated { Paint::solid(Color::BLACK) } else { pattern_paint("Checks") };
        let mut cover = Node::path(NodeId(953), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(fill, Paint::None, 0.0));
        if repeated {
            d.symbols.push(Symbol { name: "Cover".into(), art: Arc::new(cover), dynamic: false });
            cover = Node::new(NodeId(954), NodeKind::SymbolInstance { symbol: "Cover".into(), xf: Affine::IDENTITY });
            cover.extras_mut().repeater_color = Some(Box::new(pattern_paint("Checks")));
        }
        // (Without the document, an instance is measured as a square around the origin.)
        let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Outer", vec![Arc::new(cover)]) });
        let filled = d.layers[0].children().unwrap()[0].id;
        d.node_mut(filled).unwrap().appearance = Appearance::basic(pattern_paint("Outer"), Paint::None, 0.0).into();
        d
    };
    let screen = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let views = [
        screen.clone(),
        RenderOptions { skip_templates: true, ..screen.clone() },
        RenderOptions { hide_templates: true, ..screen.clone() },
        RenderOptions { hide_guides: true, ..screen },
    ];
    for (template, repeated) in [(false, false), (true, false), (false, true), (true, true)] {
        let (d, mut r) = (doc(template, repeated), Renderer::new());
        let mut draws = || {
            views.each_ref().map(|opts| {
                let drawn = DRAWN.get();
                let red = is_red(r.render(&d, 80, 80, Affine::scale(2.0), opts).pixel(5, 5));
                (red, DRAWN.get() - drawn)
            })
        };
        let first = draws();
        let shown = first.map(|(red, _)| red);
        let case = format!("template {template}, by a Repeater's color {repeated}");
        assert_eq!(shown, if template { [true, false, false, true] } else { [true; 4] }, "{case}");
        let drawn = first.map(|(_, drawn)| drawn);
        assert_eq!(drawn, if template { [2; 4] } else { [2, 0, 0, 0] }, "{case}: the outer and the inner tile");
        let again = draws();
        assert_eq!(again, shown.map(|red| (red, 0)), "{case}: every tile is kept");
    }
}

/// A black-and-white colorized image (a 1-bit image mask) in a pattern's tile is drawn as the
/// frame draws such images ([`RenderOptions::hard_image_masks`]): magnified, hard with the option
/// on, smoothed with it off, as the import's page check draws it, the same as a plain RGBA image of
/// the same pixels in the tile. Tiles drawn each way are kept apart.
#[test]
fn tiles_draw_image_masks_as_the_frame_does() {
    use vectorcraft_doc::{Document, ImageBlob, ImageObject};
    let black = |x: u32, y: u32| (x + y).is_multiple_of(2);
    let png = |img: image::DynamicImage| {
        let mut out = vec![];
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    };
    let mask = png(image::GrayImage::from_fn(2, 2, |x, y| image::Luma([if black(x, y) { 0 } else { 255 }])).into());
    let plain = png(image::RgbaImage::from_fn(2, 2, |x, y| image::Rgba([0, 0, 255, if black(x, y) { 255 } else { 0 }])).into());
    // The 2×2 image fills the 20×20 tile: the mask colorized blue (blue where it's black, clear
    // where white), or the same pixels as a plain RGBA image, which is always smoothed.
    let tile_of = |key: &str, png: Vec<u8>, colorized: bool| {
        let mut d = doc_with_pattern(TileType::Grid);
        d.images.insert(key.into(), ImageBlob::new("image/png", png));
        let im =
            ImageObject { key: key.into(), width: 2, height: 2, xf: Affine::scale(10.0), link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(901), NodeKind::Image(Box::new(im)));
        if colorized {
            n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        }
        d.patterns[0].art = vec![Arc::new(n)];
        d
    };
    let (d, reference) = (tile_of("mask", mask, true), tile_of("plain", plain, false));
    let draw = |r: &mut Renderer, d: &Document, hard_image_masks: bool| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), hard_image_masks, ..Default::default() };
        r.render(d, 80, 80, Affine::scale(4.0), &opts)
    };
    // Across the first tile, 80 pixels wide at this zoom: neither the blue nor the white.
    let blended = |out: &Rendered| (2..78).filter(|x| (16..240).contains(&out.pixel(*x, 20)[0])).count();
    let mut r = Renderer::new();
    assert_eq!(blended(&draw(&mut r, &d, true)), 0, "hard: blue, then white");
    let smoothed = draw(&mut r, &reference, true);
    assert!(blended(&smoothed) >= 4, "the plain image is smoothed");
    let soft = draw(&mut r, &d, false);
    assert_eq!(soft.pixels.len(), smoothed.pixels.len());
    let apart = soft.pixels.iter().zip(&smoothed.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    assert!(apart <= 2, "hard image masks off: as the plain image draws, at most 2 apart, not {apart}");
    assert_eq!(blended(&draw(&mut r, &d, true)), 0, "hard again: the smoothed tile is not shown");
}

/// The 3D effects in a pattern's tile draw at Low quality in a frame drawn with
/// [`RenderOptions::three_d_draft`], and at their own quality in the frames before and after it.
/// Tiles drawn each way are kept apart.
#[test]
fn tiles_draw_their_3d_effects_at_low_quality_in_a_draft() {
    let at = |quality: &str| {
        let mut d = doc_with_pattern(TileType::Grid);
        let mut art = Node::path(
            NodeId(901),
            shapes::rectangle(Rect::new(2.0, 2.0, 16.0, 16.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0),
        );
        let extrude = serde_json::json!({"render": {"mode": "rendered", "quality": quality}});
        art.appearance.effects = vec![vectorcraft_doc::Effect { id: vectorcraft_effects::EXTRUDE.into(), params: extrude, visible: true }];
        d.patterns[0].art = vec![Arc::new(art)];
        d
    };
    let still = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let draft = RenderOptions { three_d_draft: true, ..still.clone() };
    let view = Affine::scale(4.0);
    let (low, high) = (at("low"), at("high"));
    let low_frame = Renderer::new().render(&low, 160, 160, view, &still).pixels;
    let high_frame = Renderer::new().render(&high, 160, 160, view, &still).pixels;
    assert!(low_frame != high_frame, "High draws its own image");
    let mut r = Renderer::new();
    assert!(r.render(&high, 160, 160, view, &still).pixels == high_frame, "High before the draft");
    assert!(r.render(&high, 160, 160, view, &draft).pixels == low_frame, "a draft draws the Low tile");
    assert!(r.render(&high, 160, 160, view, &still).pixels == high_frame, "the frame after the draft draws the High tile again");
    // A tile without 3D effects is drawn once and shown in both kinds of frame.
    // Another test that installs a plug-in or changes the fonts between the two frames drops the
    // kept tiles: the frames are drawn again until neither changed.
    let kept_in_draft = |d: &Document| loop {
        let inputs = (vectorcraft_text::layout_inputs(), crate::effects::plugin_revision());
        let mut r = Renderer::new();
        let still_px = r.render(d, 160, 160, view, &still).pixels;
        let start = tiles_rasterized();
        let draft_px = r.render(d, 160, 160, view, &draft).pixels;
        let drawn = tiles_rasterized() - start;
        if (vectorcraft_text::layout_inputs(), crate::effects::plugin_revision()) == inputs {
            return (draft_px == still_px, drawn);
        }
    };
    let plain = doc_with_pattern(TileType::Grid);
    let (same, drawn) = kept_in_draft(&plain);
    assert!(same, "a draft draws the plain tile as it is");
    assert_eq!(drawn, 0, "a draft shows the plain tile kept for the still frame");
    // So is a tile whose art is filled with a pattern without 3D effects.
    let mut nested = doc_with_pattern(TileType::Grid);
    let mut outer = PatternDef::new(
        "Outer",
        vec![Arc::new(Node::path(
            NodeId(903),
            shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
            Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0),
        ))],
    );
    outer.tile = Rect::new(0.0, 0.0, 40.0, 40.0);
    nested.patterns.push(outer);
    let filled = nested.layers[0].children().unwrap()[0].id;
    nested.node_mut(filled).unwrap().appearance = Appearance::basic(pattern_paint("Outer"), Paint::None, 0.0).into();
    let (same, drawn) = kept_in_draft(&nested);
    assert!(same, "a draft draws the nested tiles as they are");
    assert_eq!(drawn, 0, "a draft shows the nested tiles kept for the still frame");
}

/// A document without objects whose 20×20 pattern tiles are P5 (a red 10×10 square), P4 filled with
/// P5 under `effects`, P3 filled with P4, P2 filled with P3, P1 filled with P2, and apart from those
/// Q2 filled with P3 and Q1 filled with Q2. P5 is inside the most tiles in P1 and Q1.
fn doc_with_nested_patterns(effects: Vec<vectorcraft_doc::Effect>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let square = |id: u64, side: f64, paint: Paint| {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let mut p4 = square(951, 20.0, pattern_paint("P5"));
    p4.appearance.effects = effects;
    let tiles = [
        ("P5", square(950, 10.0, Paint::solid(Color::rgb(1.0, 0.0, 0.0)))),
        ("P4", p4),
        ("P3", square(956, 20.0, pattern_paint("P4"))),
        ("P2", square(952, 20.0, pattern_paint("P3"))),
        ("P1", square(953, 20.0, pattern_paint("P2"))),
        ("Q2", square(954, 20.0, pattern_paint("P3"))),
        ("Q1", square(955, 20.0, pattern_paint("Q2"))),
    ];
    for (name, art) in tiles {
        let mut def = PatternDef::new(name, vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(def);
    }
    d
}

/// `d`, whose patterns it shares, with one square of 200 filled with pattern `name`.
fn page_filled_with(d: &Document, name: &str) -> Document {
    let mut d = d.clone();
    let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(pattern_paint(name), Paint::None, 0.0));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A pattern nested past the most tiles is painted in the color its art shows, and one nested less
/// shows its tiles, whichever is drawn first, in a draft too. P4's tile drawn inside P1 holds P5 in
/// one color, and drawn inside P2 or on the page it holds P5's square.
#[test]
fn a_pattern_nested_past_the_most_tiles_is_one_color_whatever_was_drawn_before() {
    for three_d_draft in [false, true] {
        for deep_first in [false, true] {
            let d = doc_with_nested_patterns(vec![]);
            let mut r = Renderer::new();
            let opts = RenderOptions { background: Some([255; 4]), three_d_draft, ..Default::default() };
            let mut order = [("P5", false), ("P3", false), ("Q2", false), ("P2", false), ("P1", true), ("Q1", true)];
            if deep_first {
                order.reverse();
            }
            for (name, one_color) in order {
                let img = r.render(&page_filled_with(&d, name), 200, 200, Affine::IDENTITY, &opts);
                let (inside, outside) = (img.pixel(5, 5), img.pixel(15, 15));
                let case = format!("{name}, draft {three_d_draft}, deepest first {deep_first}");
                assert!(is_red(inside), "{case}: the square of P5: {inside:?}");
                let expected = if one_color { is_red(outside) } else { is_white(outside) };
                assert!(expected, "{case}: beside the square of P5: {outside:?}");
            }
        }
    }
}

/// The color of a pattern nested past the most tiles keeps the opacity of the art it comes from.
#[test]
fn the_color_of_a_pattern_nested_past_the_most_tiles_keeps_its_opacity() {
    let mut d = doc_with_nested_patterns(vec![]);
    Arc::make_mut(&mut d.patterns[0].art[0]).opacity = 0.5;
    let [r, g, b, _] = render(&page_filled_with(&d, "P1"), 1.0).pixel(15, 15);
    assert!(r > 250 && (120..=136).contains(&g) && (120..=136).contains(&b), "half red on white: {r}, {g}, {b}");
}

/// The page's rectangle at `rect`, filled with "Checks" placed by `xf`.
fn doc_with_placed_checks(rect: Rect, xf: Affine) -> Document {
    let mut d = doc_with_pattern(TileType::Grid);
    let id = d.children(Some(d.layers[0].id)).unwrap()[0].id;
    let paint = Paint::Pattern { pattern: "Checks".into(), xf };
    *d.node_mut(id).unwrap() = Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
    d
}

/// A stretched tile is as sharp along each axis as its size there asks for: the red square ends
/// between two pixels. Each placement gets a tile of its own.
#[test]
fn a_stretched_pattern_is_sharp_along_both_axes() {
    let page = Rect::new(0.0, 0.0, 200.0, 200.0);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), smooth_images: true, ..Default::default() };
    let plain = doc_with_placed_checks(page, Affine::IDENTITY);
    let id = plain.children(Some(plain.layers[0].id)).unwrap()[0].id;
    for (across, down) in [(1, 1), (8, 1), (1, 8)] {
        // The same pattern art in each document, so that a tile kept from the one before can serve.
        let mut d = plain.clone();
        let xf = Affine::scale_non_uniform(f64::from(across), f64::from(down));
        let paint = Paint::Pattern { pattern: "Checks".into(), xf };
        *d.node_mut(id).unwrap() = Node::path(id, shapes::rectangle(page), Appearance::basic(paint, Paint::None, 0.0));
        let img = Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts);
        let (x, y) = (10 * across, 10 * down);
        let case = format!("{across} by {down}");
        assert!(is_red(img.pixel(x - 1, 5 * down)) && is_white(img.pixel(x, 5 * down)), "{case}, across");
        assert!(is_red(img.pixel(5 * across, y - 1)) && is_white(img.pixel(5 * across, y)), "{case}, down");
    }
}

/// A pattern squeezed to thousands of tiles a pixel in one direction, and stretched in the other,
/// is the mean of its tile in the squeezed direction. Half of a row through the red square is red.
#[test]
fn a_pattern_squeezed_far_below_a_pixel_is_drawn_as_its_mean_color() {
    let page = Rect::new(0.0, 0.0, 200.0, 200.0);
    // Row or column 5 of the tile, inside its red square, all over the page.
    let rows = Affine::scale_non_uniform(1e-5, 1e5) * Affine::translate((0.0, -5.0));
    let columns = Affine::scale_non_uniform(1e5, 1e-5) * Affine::translate((-5.0, 0.0));
    for xf in [rows, columns] {
        let d = doc_with_placed_checks(page, xf);
        for smooth_images in [true, false] {
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), smooth_images, ..Default::default() };
            let img = Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts);
            for p in img.pixels.as_chunks::<4>().0 {
                assert!(p[0] > 250 && (120..136).contains(&p[1]) && (120..136).contains(&p[2]), "{p:?}, {xf:?}, smooth {smooth_images}");
            }
        }
    }
}

/// Two opaque halves that meet in a tile squeezed to a fraction of a pixel cover it: the page is an
/// even mix of them, with nothing of the background.
#[test]
fn an_opaque_pattern_squeezed_far_below_a_pixel_stays_opaque() {
    let mut d = doc_with_placed_checks(Rect::new(0.0, 0.0, 200.0, 200.0), Affine::scale_non_uniform(1e-5, 1e5));
    let half = |id: u64, x: f64, color: Color| {
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 20.0)), look))
    };
    d.patterns[0].art = vec![half(900, 0.0, Color::rgb(1.0, 0.0, 0.0)), half(901, 10.0, Color::rgb(0.0, 0.0, 1.0))];
    let [r, g, b, _] = render(&d, 1.0).pixel(100, 100);
    assert!((120..136).contains(&r) && g < 8 && (120..136).contains(&b), "red {r}, green {g}, blue {b}");
}

/// A quarter-pixel repeat of two opaque halves fills the page with their even mix.
#[test]
fn a_subpixel_pattern_with_a_long_period_blends_its_opaque_halves() {
    let page = Rect::new(0.0, 0.0, 200.0, 200.0);
    let mut d = doc_with_placed_checks(page, Affine::scale_non_uniform(0.25, 64.0));
    let tile = Rect::new(0.0, 0.0, 1.0, 2048.0);
    let stripe = |id, rect, color| {
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(rect), look))
    };
    d.patterns[0].tile = tile;
    // Draw blue over red to keep their shared edge opaque.
    d.patterns[0].art = vec![stripe(900, tile, Color::rgb(1.0, 0.0, 0.0)), stripe(901, Rect::new(0.5, 0.0, 1.0, 2048.0), Color::rgb(0.0, 0.0, 1.0))];
    let img = render(&d, 1.0);
    for &[r, g, b, a] in img.pixels.as_chunks::<4>().0 {
        assert!((120..136).contains(&r) && g < 8 && (120..136).contains(&b) && a == 255, "red {r}, green {g}, blue {b}, alpha {a}");
    }
}

/// A tile averaged down to a pixel per device pixel keeps its period up to a wide frame's far edge.
#[test]
fn a_pattern_averaged_down_keeps_its_period_and_requires_a_full_redraw() {
    let page = Rect::new(0.0, 0.0, 4000.0, 4.0);
    let xf = Affine::scale_non_uniform(0.2, 1e5) * Affine::translate((0.0, -5.0));
    let d = doc_with_placed_checks(page, xf);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let img = r.render(&d, 4000, 4, Affine::IDENTITY, &opts);
    assert!(r.stats.view_sized > 0);
    for x in 0..4000 {
        let p = img.pixel(x, 2);
        assert!(if x % 4 < 2 { is_red(p) } else { is_white(p) }, "column {x}: {p:?}");
    }
    r.render(&d, 8, 4, Affine::IDENTITY, &opts);
    assert!(r.stats.view_sized > 0);
    let unsqueezed = doc_with_placed_checks(page, Affine::IDENTITY);
    r.render(&unsqueezed, 4000, 4, Affine::IDENTITY, &opts);
    assert_eq!(r.stats.view_sized, 0);
}

/// Turned by 45°, a pattern with a period of 1.9 pixels repeats about every 2.7 pixels along a row,
/// which its averaged tile still shows.
#[test]
fn a_diagonal_pattern_with_a_period_under_two_pixels_still_repeats() {
    // The 20-unit tile repeats every 1.9 device pixels along the squeezed axis.
    let xf = Affine::rotate(std::f64::consts::FRAC_PI_4) * Affine::scale_non_uniform(0.095, 1e5) * Affine::translate((0.0, -5.0));
    let d = doc_with_placed_checks(Rect::new(0.0, 0.0, 200.0, 200.0), xf);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = Renderer::new().render(&d, 3000, 200, Affine::IDENTITY, &opts);
    let (darkest, lightest) = (4..64).map(|x| img.pixel(x, 32)[1]).fold((u8::MAX, u8::MIN), |(lo, hi), g| (lo.min(g), hi.max(g)));
    assert!(lightest - darkest > 64, "green channel ranges from {darkest} to {lightest}");
}

#[test]
fn a_pattern_squeezed_across_diagonal_bands_keeps_its_bands_in_a_small_frame() {
    let xf = Affine::scale_non_uniform(0.01, 10.0) * Affine::rotate(std::f64::consts::FRAC_PI_4);
    let mut d = doc_with_placed_checks(Rect::new(0.0, 0.0, 200.0, 200.0), xf);
    // Fill where (x + y) mod 20 is less than 10.
    let bands = craft_geom::PathData::new(vec![
        craft_geom::SubPath::polyline(&[(0.0, 0.0).into(), (10.0, 0.0).into(), (0.0, 10.0).into()], true),
        craft_geom::SubPath::polyline(&[(20.0, 0.0).into(), (20.0, 10.0).into(), (10.0, 20.0).into(), (0.0, 20.0).into()], true),
    ]);
    let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    d.patterns[0].art = vec![Arc::new(Node::path(NodeId(900), bands, fill))];
    let img = render(&d, 1.0);
    let (darkest, lightest) = (0..200).map(|y| img.pixel(32, y)[1]).fold((u8::MAX, u8::MIN), |(lo, hi), g| (lo.min(g), hi.max(g)));
    assert!(lightest - darkest > 128, "green channel ranges from {darkest} to {lightest}");
}

#[test]
fn averaging_a_row_splits_its_center_pixel_evenly() {
    let pixels = (0..17)
        .map(|x| {
            let shade = if x == 8 { 0 } else { 255 };
            vello_cpu::color::PremulRgba8 { r: shade, g: shade, b: shade, a: 255 }
        })
        .collect();
    let row = Pixmap::from_parts(pixels, 17, 1);
    let averaged = repeat::averaged(&row, 2, 1);
    let left = averaged.sample(0, 0);
    assert_eq!(left, averaged.sample(1, 0));
    assert!(left.r > 0 && left.r < 255, "{left:?}");
}

/// Paints that squeeze the same tile share the one averaged down from it, and another tile of the
/// same size gets its own. A tile within the painter's reach is used as it is.
#[test]
fn paints_that_squeeze_a_tile_share_its_average() {
    let tile = |r: u8| {
        let p = vello_cpu::color::PremulRgba8 { r, g: 0, b: 0, a: 255 };
        Arc::new(Pixmap::from_parts(vec![p; 64 * 64], 64, 64))
    };
    let fitted = |pm: &Arc<Pixmap>, xf: Affine| repeat::fit(Affine::IDENTITY, pm.clone(), xf, (1.0, 1.0), (200, 200)).unwrap().pixmap;
    let squeezed = Affine::scale_non_uniform(1e-6, 1.0);
    let (dark, light) = (tile(40), tile(200));
    let first = fitted(&dark, squeezed);
    assert!(first.width() < dark.width() && first.height() == dark.height());
    assert!(Arc::ptr_eq(&first, &fitted(&dark, squeezed * Affine::translate((3.0, 0.0)))));
    assert_eq!((first.sample(0, 5).r, fitted(&light, squeezed).sample(0, 5).r), (40, 200));
    assert!(Arc::ptr_eq(&dark, &fitted(&dark, Affine::IDENTITY)));
}

/// A tile whose placement has an inverse and loses it in the frame's own scale sets no paint.
#[test]
fn a_tile_without_an_inverse_in_the_frame_sets_no_paint() {
    let mut ctx = RenderContext::new(8, 8);
    let xf = Affine::scale(1e-100);
    let set = |ctx: &mut RenderContext| set_tile_paint(ctx, Arc::new(Pixmap::new(2, 2)), xf, (1.0, 1.0), true);
    assert!(xf.inverse().is_finite() && set(&mut ctx).is_some());
    ctx.set_transform(Affine::scale(1e-100));
    assert!(set(&mut ctx).is_none());
}

/// A pattern placed by a transform without an inverse draws nothing, also in its own tile, where
/// drawing its tiles would have no end.
#[test]
fn a_pattern_placed_without_an_inverse_in_its_own_tile_draws_nothing() {
    let mut d = doc_with_nested_patterns(vec![]);
    let flat = Paint::Pattern { pattern: "P5".into(), xf: Affine::scale(0.0) };
    let own = Node::path(NodeId(959), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(flat, Paint::None, 0.0));
    d.patterns[0].art.push(Arc::new(own));
    let img = render(&page_filled_with(&d, "P5"), 1.0);
    let (square, beside) = (img.pixel(5, 5), img.pixel(15, 15));
    assert!(is_red(square) && is_white(beside), "the square of P5: {square:?}, beside it: {beside:?}");
}

/// A pattern nested past the most tiles whose art gives no color draws gray in a document and
/// nothing on a separation's plate, where gray is ink. One whose art paints nothing draws nothing.
#[test]
fn a_pattern_nested_past_the_most_tiles_without_a_color_draws_nothing_on_a_plate() {
    let mut d = doc_with_nested_patterns(vec![]);
    let dot = d.patterns[0].art[0].clone();
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: dot });
    d.patterns[0].art = vec![Arc::new(Node::new(NodeId(957), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY }))];
    let page = page_filled_with(&d, "P1");
    assert_eq!(render(&page, 1.0).pixel(5, 5), [128, 128, 128, 255]);
    let mut plate = page.clone();
    plate.brush_plate = Some(vectorcraft_doc::BrushPlate::new(|_| {}, None));
    assert_eq!(render(&plate, 1.0).pixel(5, 5), [255; 4]);
    let unpainted = Appearance::basic(Paint::None, Paint::None, 0.0);
    d.patterns[0].art = vec![Arc::new(Node::path(NodeId(958), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), unpainted))];
    assert_eq!(render(&page_filled_with(&d, "P1"), 1.0).pixel(5, 5), [255; 4]);
}

/// A render that requires complete outlines counts a pattern nested past the most tiles in every
/// frame, also where a later frame draws the object from its kept pixels or art.
#[test]
fn a_strict_render_counts_a_nested_pattern_in_kept_pixels() {
    let effects = [
        ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72})),
        ("blur.gaussian", serde_json::json!({"radius": 2})),
        (vectorcraft_effects::addons::halftone::HALFTONE, serde_json::json!({"frequency": 18})),
    ];
    for (id, params) in effects {
        let d = doc_with_nested_patterns(vec![]);
        let page = |name: &str| {
            let mut page = page_filled_with(&d, name);
            let object = page.layers[0].children().unwrap()[0].id;
            let effect = vectorcraft_doc::Effect { id: id.into(), params: params.clone(), visible: true };
            page.node_mut(object).unwrap().appearance.effects.push(effect);
            page
        };
        let mut r = Renderer::new();
        let mut counted = |page: &Document| {
            let before = strict_pattern_nesting_failures();
            crate::effects::try_live_outlines(|| r.render(page, 200, 200, Affine::IDENTITY, &RenderOptions::default())).unwrap();
            strict_pattern_nesting_failures() != before
        };
        let (deep, shallow) = (page("P1"), page("P2"));
        assert!(counted(&deep), "{id}: the first frame");
        assert!(counted(&deep), "{id}: the frame that can use what the first kept");
        assert!(!counted(&shallow), "{id}: a pattern whose tiles are all drawn");
    }
}

/// An object filled with a pattern shows it alike whether its tile was drawn at the top level or
/// inside other patterns first, when the tile's art has an effect made from its pixels: neither an
/// effect image nor halftone art made around the one color of a pattern nested past the most tiles is
/// used where that pattern is nested less deeply. Drawn at 200% after 100%, the tiles inside P1 are
/// new, and one drawn with the halftone art kept from 100% holds the one color too.
#[test]
fn effects_around_a_pattern_nested_past_the_most_tiles_are_made_again_where_it_is_nested_less() {
    let effects = [
        ("rasterize", serde_json::json!({"useDocumentResolution": false, "resolution": 72})),
        ("stylize.dropShadow", serde_json::json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 1, "color": "#0000ff"})),
        (vectorcraft_effects::addons::halftone::HALFTONE, serde_json::json!({"frequency": 18, "fromArt": true})),
    ];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for (id, params) in effects {
        let doc = || doc_with_nested_patterns(vec![vectorcraft_doc::Effect { id: id.into(), params: params.clone(), visible: true }]);
        let pixels = |d: &Document, name: &str, scale: u32| {
            let side = 200 * scale;
            Renderer::new().render(&page_filled_with(d, name), side, side, Affine::scale(f64::from(scale)), &opts).pixels
        };
        for (earlier, scale) in [(None, 1), (Some(1), 2)] {
            let (fresh, d) = (doc(), doc());
            // First: the two documents' tiles have the same keys, so drawing one drops the other's.
            let expected = pixels(&fresh, "P3", scale);
            if let Some(earlier) = earlier {
                pixels(&d, "P1", earlier);
            }
            assert!(pixels(&d, "P1", scale) != expected, "{id} at scale {scale}: P1 shows P5 in one color");
            assert!(pixels(&d, "P3", scale) == expected, "{id} at scale {scale}: P3 shows P5 after P1 was drawn");
        }
    }
}

/// Tiles that hold the one color of a pattern nested past the most tiles are kept: once every tile
/// of two objects that nest a pattern to different depths is drawn, later frames draw none.
#[test]
fn tiles_that_hold_a_pattern_nested_past_the_most_tiles_are_kept_between_frames() {
    // Another test that installs a plug-in or changes the fonts during the frames drops the kept
    // tiles: the frames are drawn again, from new art, until neither changed.
    loop {
        let inputs = (vectorcraft_text::layout_inputs(), crate::effects::plugin_revision());
        let d = doc_with_nested_patterns(vec![]);
        let pages = [page_filled_with(&d, "P1"), page_filled_with(&d, "P3")];
        let mut r = Renderer::new();
        let mut frames = || {
            let start = DRAWN.with(std::cell::Cell::get);
            for page in &pages {
                r.render(page, 200, 200, Affine::IDENTITY, &RenderOptions::default());
            }
            DRAWN.with(std::cell::Cell::get) - start
        };
        let drawn = [frames(), frames()];
        if (vectorcraft_text::layout_inputs(), crate::effects::plugin_revision()) == inputs {
            assert_eq!(drawn[0], 7, "P1, P2, P3 and P4 around the one color, then P3 and P4 again and P5");
            assert_eq!(drawn[1], 0, "every tile is kept");
            return;
        }
    }
}

/// Low-quality 3D can change a tile through a character fill or stroke with a pattern that holds a
/// 3D effect and through opacity-mask art with a 3D effect; a pattern without one changes nothing.
#[test]
fn draft_can_change_finds_3d_effects_behind_type_paints_and_opacity_masks() {
    let mut d = doc_with_pattern(TileType::Grid);
    let rect =
        |id: u64, fill: Paint| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0));
    let mut solid = rect(910, Paint::solid(Color::rgb(0.2, 0.5, 0.8)));
    let extrude = serde_json::json!({"render": {"mode": "rendered", "quality": "high"}});
    solid.appearance.effects = vec![vectorcraft_doc::Effect { id: vectorcraft_effects::EXTRUDE.into(), params: extrude, visible: true }];
    d.patterns.push(PatternDef::new("Solid", vec![Arc::new(solid.clone())]));
    let text = |fill: Paint, stroke: Paint| {
        let style = vectorcraft_doc::text::CharStyle { fill, stroke, ..Default::default() };
        Arc::new(Node::new(NodeId(911), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(craft_geom::Point::new(0.0, 10.0), "A", style)))))
    };
    let masked = |art: Node| Arc::new(rect(912, Paint::solid(Color::BLACK)).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)))));
    let symbols = d.symbol_boxes();
    assert!(draft_can_change(&symbols, &[text(pattern_paint("Solid"), Paint::None)]), "a character fill");
    assert!(draft_can_change(&symbols, &[text(Paint::None, pattern_paint("Solid"))]), "a character stroke");
    assert!(!draft_can_change(&symbols, &[text(pattern_paint("Checks"), Paint::None)]), "a character fill without 3D");
    assert!(draft_can_change(&symbols, &[masked(solid)]), "opacity-mask art");
    assert!(!draft_can_change(&symbols, &[masked(rect(913, pattern_paint("Checks")))]), "opacity-mask art without 3D");
}

/// A 10 pt square, object `id`, filled with `fill`.
fn filled_square(id: u64, fill: Paint) -> Node {
    Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0))
}

/// Adds the symbol "Shared", a group of 100 squares.
fn add_shared_symbol(d: &mut Document) {
    let squares = (0..100).map(|i| Arc::new(filled_square(1100 + i, Paint::solid(Color::BLACK)))).collect();
    let art = Arc::new(Node::group(NodeId(1099), squares));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shared".into(), art });
}

fn shared_instance(id: u64) -> Node {
    Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Shared".into(), xf: Affine::IDENTITY })
}

/// Ten instances show one symbol of 100 squares, and ten squares are filled with one pattern of 100
/// squares. The check of whether the view can change them looks once at the art they share. The check
/// for Low-quality 3D looks once at the art of the pattern.
#[test]
fn art_that_many_objects_show_is_looked_at_once() {
    let mut d = doc_with_pattern(TileType::Grid);
    add_shared_symbol(&mut d);
    let squares = (0..100).map(|i| Arc::new(filled_square(1300 + i, Paint::solid(Color::BLACK)))).collect();
    d.patterns.push(PatternDef::new("Squares", squares));
    let symbols = d.symbol_boxes();
    let looked_at = |can_change: fn(&SymbolBoxes, &[Arc<Node>]) -> bool, art: &dyn Fn(u64) -> Node| {
        let before = LOOKED_AT.get();
        for id in 1500..1510 {
            assert!(!can_change(&symbols, &[Arc::new(art(id))]), "object {id}");
        }
        LOOKED_AT.get() - before
    };
    let filled = |id: u64| filled_square(id, pattern_paint("Squares"));
    assert_eq!(looked_at(view_can_change, &shared_instance), 111, "10 instances, and the group and squares of the symbol");
    assert_eq!(looked_at(view_can_change, &filled), 110, "10 objects, and the squares of the pattern");
    assert_eq!(looked_at(draft_can_change, &filled), 110, "10 objects, and the squares of the pattern");
}

/// A guide in a symbol that a pattern shows changes the tile, whichever of the patterns and symbols on
/// the way to it is checked first. A symbol and a pattern of one name have answers of their own.
#[test]
fn view_can_change_keeps_the_right_answers_for_nested_art() {
    let mut d = doc_with_pattern(TileType::Grid);
    let mut guide = filled_square(1000, Paint::None);
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("filled_square makes a path") };
    *is_guide = true;
    let instance = |id: u64, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Guide".into(), art: Arc::new(guide) });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Checks".into(), art: Arc::new(instance(1001, "Guide")) });
    d.patterns.push(PatternDef::new("Holder", vec![Arc::new(instance(1002, "Checks"))]));
    let holder = filled_square(1003, pattern_paint("Holder"));
    let symbol = instance(1004, "Checks");
    let pattern = filled_square(1005, pattern_paint("Checks"));
    for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
        let symbols = d.symbol_boxes();
        for i in order {
            let (what, art, can) =
                [("a pattern", &holder, true), ("a symbol", &symbol, true), ("the pattern named like the symbol", &pattern, false)][i];
            assert_eq!(view_can_change(&symbols, &[Arc::new(art.clone())]), can, "{what} in {order:?}");
        }
    }
    // The object looked at first, the last one, shows art that can change: the squares are left out.
    let symbols = d.symbol_boxes();
    let art: Vec<_> = (1010..1030).map(|id| filled_square(id, Paint::None)).chain([symbol]).map(Arc::new).collect();
    let before = LOOKED_AT.get();
    assert!(view_can_change(&symbols, &art));
    assert_eq!(LOOKED_AT.get() - before, 3, "the instance, the instance in \"Checks\" and the guide");
}

/// The tiles made inside another tile use the answers of the frame around it: a render of a pattern
/// that shows a symbol of 100 squares, itself and through another pattern, looks at the squares once.
#[test]
fn nested_tiles_look_at_a_shared_symbol_once() {
    let mut d = doc_with_pattern(TileType::Grid);
    add_shared_symbol(&mut d);
    d.patterns.push(PatternDef::new("Inner", vec![Arc::new(shared_instance(1200))]));
    let outer = [shared_instance(1201), filled_square(1202, pattern_paint("Inner"))].map(Arc::new).to_vec();
    d.patterns.push(PatternDef::new("Outer", outer));
    let page = page_filled_with(&d, "Outer");
    let (drawn, looked_at) = (DRAWN.get(), LOOKED_AT.get());
    render(&page, 1.0);
    assert!(DRAWN.get() - drawn >= 2, "the tiles of both patterns are drawn");
    let looked_at = LOOKED_AT.get() - looked_at;
    assert!((101..202).contains(&looked_at), "the symbol's group and 100 squares are looked at once: {looked_at}");
}

/// A tile whose art carries a painted live-effect plug-in that fills its piece with another
/// pattern draws that pattern's 3D effects at Low quality in a draft too.
#[test]
fn tiles_with_plugin_painted_patterns_draw_their_3d_effects_at_low_quality_in_a_draft() {
    const ID: &str = "test.render.pattern.paints-inner";
    let piece = json_piece();
    let manifest = format!(r#"{{"id":"{ID}","name":"Test {ID}","version":"1","kind":"effect","api":3,"paintOutput":true,"params":{{}}}}"#);
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &piece)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
    let at = |quality: &str| {
        let mut d = doc_with_pattern(TileType::Grid);
        let mut solid = Node::path(
            NodeId(902),
            shapes::rectangle(Rect::new(2.0, 2.0, 16.0, 16.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.2, 0.5, 0.8)), Paint::None, 0.0),
        );
        let extrude = serde_json::json!({"render": {"mode": "rendered", "quality": quality}});
        solid.appearance.effects = vec![vectorcraft_doc::Effect { id: vectorcraft_effects::EXTRUDE.into(), params: extrude, visible: true }];
        let mut inner = PatternDef::new("Inner", vec![Arc::new(solid)]);
        inner.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(inner);
        let mut ap = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
        ap.effects = vec![vectorcraft_doc::Effect { id: format!("plugin.{ID}"), params: serde_json::json!({}), visible: true }];
        d.patterns[0].art = vec![Arc::new(Node::path(NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), ap))];
        d
    };
    let still = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let draft = RenderOptions { three_d_draft: true, ..still.clone() };
    let view = Affine::scale(4.0);
    let (low, high) = (at("low"), at("high"));
    let low_frame = Renderer::new().render(&low, 160, 160, view, &still).pixels;
    let high_frame = Renderer::new().render(&high, 160, 160, view, &still).pixels;
    assert!(low_frame != high_frame, "High draws its own image");
    let mut r = Renderer::new();
    assert!(r.render(&high, 160, 160, view, &still).pixels == high_frame, "High before the draft");
    assert!(r.render(&high, 160, 160, view, &draft).pixels == low_frame, "a draft draws the inner pattern's Low image");
}

/// The output of a plug-in that returns one piece: the 20 × 20 tile filled with pattern `Inner`.
fn json_piece() -> String {
    let fill = serde_json::to_value(pattern_paint("Inner")).unwrap();
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    serde_json::json!({ "objects": [{"path": path, "fills": [fill]}] }).to_string()
}

#[test]
fn missing_pattern_is_grey() {
    let mut d = doc_with_pattern(TileType::Grid);
    d.patterns.clear();
    let p = render(&d, 1.0).pixel(50, 50);
    assert_eq!(p, [128, 128, 128, 255]);
}

#[test]
fn swatch_thumbnail_renders() {
    let d = doc_with_pattern(TileType::Grid);
    let r = render_pattern_swatch(&d, "Checks", 20).unwrap();
    assert!(is_red(r.pixel(3, 3)));
    assert_eq!(r.pixel(15, 15)[3], 0);
    assert!(render_pattern_swatch(&d, "Nope", 20).is_none());
}

/// Each swatch and tile ink pass starts with its own symbol allowance, while instances past
/// that allowance stay absent on both planes. Reuse the persistent renderer across layouts.
#[test]
fn pattern_swatches_give_each_pass_a_fresh_symbol_budget() {
    // Reset the injected starting count even if an assertion fails.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            crate::renderer::SYMBOL_START.set(0);
        }
    }
    let _reset = Reset;
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        let mut d = Document::new_with_mode(40.0, 40.0, mode);
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0)),
            Appearance::basic(Paint::solid(Color::cmyk(0.2, 0.3, 0.1, 0.8)), Paint::None, 0.0),
        );
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Ink".into(), art: Arc::new(art) });
        // Keep the instances' fallback bounds inside the tile, so neighboring tiles spend no allowance.
        let instances = [12.0, 24.0]
            .map(|x| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Ink".into(), xf: Affine::translate((x, 12.0)) })));
        let mut def = PatternDef::new("Symbols", instances.into());
        def.tile = Rect::new(0.0, 0.0, 40.0, 40.0);
        d.patterns.push(def);
        crate::renderer::SYMBOL_START.set(0);
        let full = render_pattern_swatch(&d, "Symbols", 40).unwrap();
        assert!(full.pixel(16, 16)[3] > 0 && full.pixel(28, 16)[3] > 0, "both instances fit normally");
        crate::renderer::SYMBOL_START.set(vectorcraft_doc::MAX_SYMBOL_NODES - 1);
        for _ in 0..2 {
            with_tile_renderer(|r| r.symbol_nodes = vectorcraft_doc::MAX_SYMBOL_NODES);
            let limited = render_pattern_swatch(&d, "Symbols", 40).unwrap();
            assert_eq!(limited.pixel(16, 16), full.pixel(16, 16), "the fitting instance has every ink plane in {mode:?}");
            assert_eq!(limited.pixel(28, 16), [0; 4], "the next instance exceeds the allowance on both planes");
            let words = render_pattern_swatch_words(&d, "Symbols", 40).unwrap();
            assert_eq!(bytemuck::cast_slice::<u32, u8>(&words.pixels), limited.pixels, "word swatches get a fresh allowance too");
        }
        assert!(render_pattern_swatch(&d, "Missing", 20).is_none());
    }
}

/// A pattern swatch in a CMYK document shows a Gray and an RGB color as the page draws them
/// through ink planes, in bytes and in words, and leaves the tile's empty part clear; in an RGB
/// document the Gray swatch keeps its screen color.
#[test]
fn a_cmyk_pattern_swatch_shows_colors_as_the_page_does() {
    let tile = |mode: ColorMode| {
        let mut d = doc_with_pattern(TileType::Grid);
        d.color_mode = mode;
        let gray = Node::path(
            NodeId(901),
            shapes::rectangle(Rect::new(10.0, 0.0, 20.0, 10.0)),
            Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0),
        );
        d.patterns[0].art.push(Arc::new(gray));
        d
    };
    let d = tile(ColorMode::Cmyk);
    let page = render(&d, 1.0);
    let swatch = render_pattern_swatch(&d, "Checks", 20).unwrap();
    for (x, y) in [(5, 5), (15, 5)] {
        let (got, want) = (swatch.pixel(x, y), page.pixel(x, y));
        let off = (0..4).map(|i| got[i].abs_diff(want[i])).max();
        assert!(off <= Some(1), "({x}, {y}): {got:?} vs the page's {want:?}");
    }
    assert_eq!(swatch.pixel(5, 15)[3], 0, "the tile's empty part stays clear");
    let words = render_pattern_swatch_words(&d, "Checks", 20).unwrap();
    assert!(bytemuck::cast_slice::<u32, u8>(&words.pixels) == swatch.pixels.as_slice(), "both pixel layouts draw the same");
    // Screen colors draw the Gray fill darker than its black ink shows.
    let rgb = render_pattern_swatch(&tile(ColorMode::Rgb), "Checks", 20).unwrap().pixel(15, 5);
    assert_eq!(rgb, Color::gray(0.9).to_rgba8(1.0), "an RGB document's swatch keeps the screen color");
    assert!(swatch.pixel(15, 5) != rgb, "the CMYK swatch shows the ink color instead");
}

#[test]
fn edit_mode_draws_only_tile_layer_with_copies() {
    let mut d = doc_with_pattern(TileType::Grid);
    let l = d.add_layer(Some("Pattern Editing Mode"));
    let art = d.patterns[0].art[0].clone();
    d.insert(Some(l), 0, (*art).clone()).unwrap();
    d.pattern_edit = Some(PatternEdit { pattern: "Checks".into(), layer: l, original: None });
    d.patterns[0].dim_copies = 50.0;
    d.patterns[0].show_tile_edge = false;
    let r = render(&d, 1.0);
    // The tile itself at full strength, copies dimmed, the filled document rect hidden.
    assert!(is_red(r.pixel(5, 5)));
    let c = r.pixel(25, 5);
    assert!(c[0] > 200 && c[1] > 100 && c[1] < 160, "{c:?}");
    assert!(is_white(r.pixel(15, 5)));
    assert!(is_white(r.pixel(125, 125)), "outside the copies");
}

#[test]
fn repeat_renders_instances() {
    let mut d = Document::new(200.0, 200.0);
    let sq =
        Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Node::new(id, NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(sq)], 10.0, 10.0)))).unwrap();
    let r = render(&d, 1.0);
    for (x, y) in [(5, 5), (25, 5), (45, 45)] {
        assert_eq!(r.pixel(x, y), [0, 0, 0, 255], "({x},{y})");
    }
    assert!(is_white(r.pixel(15, 5)) && is_white(r.pixel(65, 5)));
}

#[test]
fn tile_renderer_depth_survives_caught_panics() {
    for _ in 0..4 {
        let r = std::panic::catch_unwind(|| with_tile_renderer(|_| panic!("tile boom")));
        assert!(r.is_err());
    }
    assert_eq!(tile_depth(), 0, "depth leaked after caught panics");
}

/// A missing pattern draws its gray in a document and nothing on a separation's plate, where gray is
/// ink. Mask art has no inks, so a missing pattern in an opacity mask masks alike on both.
#[test]
fn a_missing_pattern_draws_nothing_on_a_plate() {
    let mut filled = doc_with_pattern(TileType::Grid);
    filled.patterns.clear();
    let mut masked = filled.clone();
    let layer = Some(masked.layers[0].id);
    let mask = Arc::unwrap_or_clone(masked.children_mut(layer).unwrap().remove(0));
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = Node::path(NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), black)
        .with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
    masked.insert(layer, 0, square).unwrap();
    let on_plate = |d: &Document| {
        let mut plate = d.clone();
        plate.brush_plate = Some(vectorcraft_doc::BrushPlate::new(|_| {}, None));
        plate
    };
    let at = |d: &Document| render(d, 1.0).pixel(100, 100);
    assert_eq!(at(&filled), [128, 128, 128, 255]);
    assert_eq!(at(&on_plate(&filled)), [255; 4]);
    let half = at(&masked);
    assert!(half[0] > 0 && half[0] < 255, "the mask's gray shows part of the square: {half:?}");
    assert_eq!(at(&on_plate(&masked)), half);
}

#[test]
fn pattern_swatch_uses_the_brush_plate_in_each_color_mode() {
    let mut doc = doc_with_pattern(TileType::Grid);
    let art = Arc::unwrap_or_clone(doc.patterns[0].art[0].clone());
    let brush = vectorcraft_brush::Brush {
        name: "Swatch brush".into(),
        kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush {
            art,
            colorization: vectorcraft_brush::Colorization::None,
            ..Default::default()
        }),
    };
    vectorcraft_brush::store(&mut doc, &[brush]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    look.stroke_mut().unwrap().brush = Some("Swatch brush".into());
    let line = craft_geom::SubPath::polyline(&[(2.0, 10.0).into(), (18.0, 10.0).into()], false);
    let path = Node::path(NodeId(901), craft_geom::PathData::new(vec![line]), look);
    doc.patterns[0].art = vec![Arc::new(path)];
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        doc.color_mode = mode;
        let before = render_pattern_swatch(&doc, "Checks", 40).unwrap().pixel(20, 20);
        assert!(before[0] > before[1].saturating_add(60));
        doc.brush_plate = Some(vectorcraft_doc::BrushPlate::new(
            |piece| {
                piece.appearance.set_fill(Paint::solid(Color::BLACK));
            },
            None,
        ));
        let after = render_pattern_swatch(&doc, "Checks", 40).unwrap().pixel(20, 20);
        assert!(after[0] < 40 && after[1] < 40 && after[2] < 40 && after[3] > 224, "{mode:?}: {after:?}");
        assert!(render_pattern_swatch(&doc, "Missing", 40).is_none());
        doc.brush_plate = None;
    }
}

#[test]
fn pattern_tiles_replay_contour_fallbacks_when_cached() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

    for over_budget in [true, false] {
        let mut doc = doc_with_pattern(TileType::Grid);
        let def = &mut doc.patterns[0];
        let mut path = shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0));
        if over_budget {
            for _ in 0..1000 {
                path.subpaths.extend(shapes::rectangle(Rect::new(2.0, 2.0, 3.0, 3.0)).subpaths);
            }
        }
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
        def.art = vec![Arc::new(Node::path(NodeId(901), path, Appearance::basic(paint, Paint::None, 0.0)))];
        let mut renderer = Renderer::new();
        let draws = DRAWN.with(std::cell::Cell::get);
        let first = renderer.render(&doc, 200, 200, Affine::IDENTITY, &Default::default());
        let fallbacks = renderer.stats.contour_fallbacks;
        let after = DRAWN.with(std::cell::Cell::get);
        assert!(after > draws, "the tile was rasterized");
        assert_eq!(fallbacks > 0, over_budget);
        let second = renderer.render(&doc, 200, 200, Affine::IDENTITY, &Default::default());
        assert_eq!(DRAWN.with(std::cell::Cell::get), after, "second draw used the cached tile");
        assert_eq!(renderer.stats.contour_fallbacks, fallbacks);
        assert!(first.pixels == second.pixels);
    }
}

/// Each draw of a kept tile counts the brush stroke that was cut at the limit in it.
#[test]
fn pattern_tiles_replay_brush_cuts_when_cached() {
    use vectorcraft_brush::strokes_cut;

    let doc = doc_with_pattern(TileType::Grid);
    let mut renderer = Renderer::new();
    let mut draw = || {
        let before = (strokes_cut(), DRAWN.get());
        frame(&mut renderer, &doc, 1.0);
        (strokes_cut() - before.0, DRAWN.get() - before.1)
    };
    REPORT_BRUSH_CUT.set(true);
    assert_eq!([draw(), draw()], [(1, 1), (1, 0)], "the second frame draws the tile kept from the first");
}

/// Each draw of a kept tile counts the contour gradient that was drawn in it at a lower resolution.
#[test]
fn pattern_tiles_replay_reduced_contours_when_cached() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

    let mut doc = doc_with_pattern(TileType::Grid);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let square = shapes::rectangle(Rect::new(1.0, 1.0, 19.0, 19.0));
    doc.patterns[0].art = vec![Arc::new(Node::path(NodeId(901), square, Appearance::basic(paint, Paint::None, 0.0)))];
    let mut renderer = Renderer::new();
    // The tile is 200 pixels a side.
    let mut draw = || {
        renderer.render(&doc, 400, 400, Affine::scale(10.0), &Default::default());
        assert_eq!(renderer.stats.contour_fallbacks, 0, "the gradient is drawn");
        (renderer.stats.contour_reduced, DRAWN.with(std::cell::Cell::get))
    };
    let before = DRAWN.with(std::cell::Cell::get);
    let (first, drawn) = crate::contour::with_contour_work_limit(1 << 13, &mut draw);
    assert!(first > 0 && drawn > before, "the tile is rasterized, and its gradient takes too much work");
    assert_eq!(draw(), (first, drawn), "the kept tile counts its gradient again");
}
