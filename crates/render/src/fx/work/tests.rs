use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, MAX_SYMBOL_NODES, Node, NodeId, NodeKind, Symbol, SymbolNineSlice};

use crate::fx::renderer::silhouettes;
use crate::renderer::{BAND_EXTRA_SYMBOL_START, REPEAT_SYMBOL_START, SYMBOL_START};
use crate::{RenderOptions, Rendered, Renderer};

const BLACK: [u8; 4] = [0, 0, 0, 255];

/// A 100 by 60 document whose symbol "Square" is a black square of 20 points.
fn doc() -> Document {
    let mut d = Document::new(100.0, 60.0);
    let art =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    d
}

/// Adds an instance of "Square" at (`x`, 10) above the other art, in a group with `effects`
/// when there are any.
fn add(d: &mut Document, x: f64, effects: &[(&str, Value)]) {
    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((x, 10.0)) });
    if !effects.is_empty() {
        n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        n.appearance.effects = effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
    }
    let layer = Some(d.layers[0].id);
    d.insert(layer, usize::MAX, n).unwrap();
}

fn blur() -> (&'static str, Value) {
    ("blur.gaussian", json!({"radius": 1}))
}

fn shadow() -> (&'static str, Value) {
    ("stylize.dropShadow", json!({"x": 2, "y": 2, "blur": 2, "opacity": 75}))
}

fn rasterize() -> (&'static str, Value) {
    ("rasterize", json!({"background": "transparent", "useDocumentResolution": false, "resolution": 144}))
}

fn plain() -> RenderOptions {
    RenderOptions { background: None, artboards: false, ..Default::default() }
}

/// `d` drawn by `r` in a frame whose symbol allowance has room for `room` more objects.
fn draw(r: &mut Renderer, d: &Document, room: u64, opts: &RenderOptions) -> Rendered {
    let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - room);
    let out = r.render(d, 100, 60, Affine::IDENTITY, opts);
    SYMBOL_START.set(start);
    out
}

/// Whether the plain instance at `x` drew.
fn drew(out: &Rendered, x: u32) -> bool {
    out.pixel(x + 10, 20) == BLACK
}

/// A filtered raster reused from its cache charges the symbols in it again, so a later symbol is
/// left out of the second frame as it is of the first.
#[test]
fn a_reused_pixel_raster_charges_its_symbols_again() {
    let mut d = doc();
    add(&mut d, 10.0, &[blur()]);
    add(&mut d, 60.0, &[]);
    let mut r = Renderer::new();
    let cold = draw(&mut r, &d, 1, &plain());
    assert!(!drew(&cold, 60), "the blurred instance takes the last of the allowance");
    let warm = draw(&mut r, &d, 1, &plain());
    assert_eq!(drew(&warm, 60), drew(&cold, 60), "both frames admit the same symbols");
    assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES, "the reused raster charges its instance");
    assert!(warm.pixels == cold.pixels);
}

fn feather() -> (&'static str, Value) {
    ("stylize.feather", json!({"radius": 1}))
}

/// A document with a line whose stroke scatters instances of "Square" and has `effects`.
fn scattered(effects: Vec<(&str, Value)>) -> Document {
    let mut d = doc();
    let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    scatter(d, art, shapes::line((20.0, 30.0).into(), (80.0, 30.0).into()), effects)
}

/// `d` with a stroke along `line` that scatters `art` and has `effects`.
fn scatter(mut d: Document, art: Node, line: craft_geom::PathData, effects: Vec<(&str, Value)>) -> Document {
    let mut lib = vectorcraft_brush::library(&d);
    let scatter = vectorcraft_brush::Scatter { art, ..Default::default() };
    lib.push(vectorcraft_brush::Brush { name: "Squares".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) });
    vectorcraft_brush::store(&mut d, &lib);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let st = ap.stroke_mut().unwrap();
    st.brush = Some("Squares".into());
    st.effects = effects.into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
    let n = Node::path(d.alloc_id(), line, ap);
    let layer = Some(d.layers[0].id);
    d.insert(layer, 0, n).unwrap();
    d
}

/// The symbols that a first drawing of `d` charges.
fn charged(d: &Document) -> u64 {
    let mut r = Renderer::new();
    draw(&mut r, d, 1000, &plain());
    r.symbol_nodes - (MAX_SYMBOL_NODES - 1000)
}

/// Feather on a stroke that scatters symbols draws them a second time to measure what they cover.
/// It charges them once, as a blur of the same stroke does, also when a shadow has drawn the
/// Rasterize image of the stroke before it.
#[test]
fn feather_on_scattered_symbols_charges_them_once() {
    let blurred = charged(&scattered(vec![blur()]));
    assert!(blurred > 0, "the brush draws symbols");
    assert_eq!(charged(&scattered(vec![feather()])), blurred);
    let after_shadow = |last| charged(&scattered(vec![rasterize(), shadow(), last]));
    assert_eq!(after_shadow(feather()), after_shadow(blur()), "after Rasterize and Drop Shadow");
}

fn inner_glow() -> (&'static str, Value) {
    ("stylize.innerGlow", json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#ff0000", "source": "edge"}))
}

/// Inner Glow draws a stroke's scattered symbols for the source of the glow and again for its mask.
/// They share one charge with the stroke, and the mask shows them also when the stroke takes the last
/// of the room.
#[test]
fn the_mask_of_an_inner_glow_holds_the_symbols_that_cast_it() {
    let once = charged(&scattered(vec![blur()]));
    assert!(once > 0, "the brush draws symbols");
    let d = scattered(vec![inner_glow()]);
    let whole = draw(&mut Renderer::new(), &d, 1000, &plain());
    assert!(whole.pixels.as_chunks::<4>().0.iter().any(|p| p[0] > 40), "the glow paints red");
    let full = draw(&mut Renderer::new(), &d, once, &plain());
    assert!(full.pixels == whole.pixels, "the stroke and its glow show with room for the symbols once");
    assert_eq!(charged(&d), once);
}

/// A shadow or glow of a scattered stroke, or of its path, shares one charge with the symbols that cast
/// it, in the first frame and in one that reuses its raster. The symbols show whenever it does. Past the
/// limit on repeated draws the frame is charged for it too.
#[test]
fn a_shadow_of_a_scattered_stroke_shares_a_charge_with_its_symbols() {
    let once = charged(&scattered(vec![]));
    assert!(once > 0, "the brush draws symbols");
    let cases = [("a shadow", 1, vec![shadow()]), ("an outer glow", 1, vec![outer_glow()]), ("two shadows", 2, vec![shadow(), shadow()])];
    for (what, again, effects) in cases {
        let mut of_path = scattered(vec![]);
        let layer = Some(of_path.layers[0].id);
        Arc::make_mut(&mut of_path.children_mut(layer).unwrap()[0]).appearance.effects = applied(&effects);
        for (on, d) in [("stroke", scattered(effects)), ("path", of_path)] {
            let what = format!("{what} on the {on}");
            assert_eq!(repeated(&d, 1_000, 1_000), [(once, again * once); 2], "{what}: each one draws the symbols again");
            assert_eq!(repeated(&d, 1_000, 0), [(once + again * once, 0); 2], "{what}: the frame is charged for them");
            let roomy = draw(&mut Renderer::new(), &d, 1_000, &plain());
            assert!(roomy.pixels.as_chunks::<4>().0.contains(&BLACK), "{what}: the symbols paint");
            let mut r = Renderer::new();
            for frame in ["first", "second"] {
                let exact = draw(&mut r, &d, once, &plain());
                assert!(exact.pixels == roomy.pixels, "{what}: all of it shows with room for one charge, in the {frame} frame");
            }
            let none = draw(&mut r, &d, 0, &plain());
            assert_eq!(none.pixels.iter().filter(|&&v| v != 0).count(), 0, "{what}: nothing shows without room for the symbols");
        }
    }
}

/// The source of a glow drawn offscreen also holds the symbols just outside the canvas. The mask
/// takes the room for symbols in the same order, so it shows no symbol that the source left out.
#[test]
fn the_mask_of_an_inner_glow_leaves_out_the_symbols_its_source_does() {
    let mut d = doc();
    let mut square =
        |x: f64| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((x, 0.0)) }));
    let squares = vec![square(0.0), square(63.0)];
    // One copy: the squares are at x -23 to -3 and 40 to 60, and y 20 to 40.
    let art = Node::group(d.alloc_id(), squares);
    let d = scatter(d, art, shapes::line((-33.0, 20.0).into(), (27.0, 20.0).into()), vec![inner_glow()]);
    let glow = |room| {
        let mut r = Renderer::new();
        r.threads = 1;
        let out = draw(&mut r, &d, room, &plain());
        (out.pixel(50, 30), r.symbol_nodes - (MAX_SYMBOL_NODES - room))
    };
    assert_eq!(glow(1000), (BLACK, 2), "the stroke draws the square on the canvas, and its glow both");
    assert_eq!(glow(1).0, BLACK, "the glow has room for the first square only and leaves the second as it is");
}

/// Inner Glow draws the full-opacity image that Feather made. When the feathered raster is reused,
/// it makes that image again with the room Feather had.
#[test]
fn an_inner_glow_over_a_reused_feather_shows_the_same_symbols() {
    let d = scattered(vec![rasterize(), shadow(), feather(), inner_glow()]);
    let room = charged(&d);
    let mut r = Renderer::new();
    let cold = draw(&mut r, &d, room, &plain());
    let warm = draw(&mut r, &d, room, &plain());
    assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES, "the second frame charges the symbols once");
    assert!(warm.pixels == cold.pixels, "the glow of the second frame follows every symbol");
}

/// A drop shadow reused from its cache charges the symbols of its silhouette again.
#[test]
fn a_reused_shadow_charges_its_symbols_again() {
    let mut d = doc();
    add(&mut d, 10.0, &[shadow()]);
    add(&mut d, 60.0, &[]);
    let mut r = Renderer::new();
    // One for the instance and its silhouette together.
    let cold = draw(&mut r, &d, 1, &plain());
    assert!(drew(&cold, 10), "the shadowed instance shows with its shadow");
    assert!(!drew(&cold, 60), "the shadowed instance takes the last of the allowance");
    let before = silhouettes();
    let warm = draw(&mut r, &d, 1, &plain());
    assert_eq!(silhouettes(), before, "the second frame reuses the shadow");
    assert_eq!(drew(&warm, 60), drew(&cold, 60), "both frames admit the same symbols");
    assert!(warm.pixels == cold.pixels);
}

/// A raster drawn without a symbol for lack of room is not reused in a frame with room for it.
#[test]
fn a_raster_that_left_out_a_symbol_is_drawn_again_when_there_is_room() {
    for effect in [blur(), shadow()] {
        let mut d = doc();
        add(&mut d, 10.0, std::slice::from_ref(&effect));
        let mut r = Renderer::new();
        let empty = draw(&mut r, &d, 0, &plain());
        assert!(!empty.pixels.is_empty());
        assert!(empty.pixels.iter().all(|&v| v == 0), "{}: no room for the instance", effect.0);
        let warm = draw(&mut r, &d, 10, &plain());
        let fresh = draw(&mut Renderer::new(), &d, 10, &plain());
        assert!(warm.pixels == fresh.pixels, "{}: the raster is drawn again with its instance", effect.0);
    }
}

/// A raster whose symbols no longer fit what is left of the allowance is drawn again without them.
#[test]
fn a_raster_whose_symbols_do_not_fit_is_not_reused() {
    for effect in [blur(), shadow()] {
        let mut d = doc();
        add(&mut d, 10.0, std::slice::from_ref(&effect));
        let mut r = Renderer::new();
        draw(&mut r, &d, 10, &plain());
        let warm = draw(&mut r, &d, 0, &plain());
        assert!(!warm.pixels.is_empty());
        assert!(warm.pixels.iter().all(|&v| v == 0), "{}: a fresh frame has no room for the instance", effect.0);
    }
}

/// A shadow over another one is drawn again when the lower one is drawn without its symbols, also
/// when it starts from the same allowance itself.
#[test]
fn a_shadow_over_one_that_lost_its_symbols_is_drawn_again() {
    let mut d = doc();
    add(&mut d, 10.0, &[shadow(), shadow()]);
    let mut r = Renderer::new();
    // Both silhouettes and the instance over them share the last of the allowance.
    let cold = draw(&mut r, &d, 1, &plain());
    assert!(drew(&cold, 10), "the instance draws over its shadows");
    let warm = draw(&mut r, &d, 0, &plain());
    assert!(!warm.pixels.is_empty());
    assert!(warm.pixels.iter().all(|&v| v == 0), "a fresh frame has no room for the instance");
}

/// The image that a Rasterize before a shadow makes is drawn once in a frame and charged once,
/// also when the shadow is reused and the content over it draws the image again.
#[test]
fn a_rasterize_image_under_a_reused_shadow_is_charged_once() {
    let mut d = doc();
    add(&mut d, 10.0, &[rasterize(), shadow()]);
    add(&mut d, 60.0, &[]);
    let mut r = Renderer::new();
    let cold = draw(&mut r, &d, 2, &plain());
    assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES, "one for the image and one for the later instance");
    assert!(drew(&cold, 60), "the later instance fits");
    let before = silhouettes();
    let warm = draw(&mut r, &d, 2, &plain());
    assert_eq!(silhouettes(), before, "the second frame reuses the shadow");
    assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES, "the reused shadow and the image over it charge one instance");
    assert!(warm.pixels == cold.pixels, "the later instance draws again");

    // With room for the image alone, the content over a reused shadow still draws it.
    let mut d = doc();
    add(&mut d, 10.0, &[rasterize(), shadow()]);
    let mut r = Renderer::new();
    let cold = draw(&mut r, &d, 1, &plain());
    let warm = draw(&mut r, &d, 1, &plain());
    assert!(drew(&warm, 10), "the image over the shadow draws");
    assert!(warm.pixels == cold.pixels);
}

/// The bands inside a Rasterize image are charged once in a frame that reuses the shadow of the
/// image and draws the image again over it.
#[test]
fn the_bands_in_a_rasterize_image_under_a_reused_shadow_are_charged_once() {
    use crate::fx::raster::RASTERIZE_BUDGET;

    let mut d = doc();
    add(&mut d, 10.0, &[rasterize()]);
    let layer = Some(d.layers[0].id);
    let inner = d.children_mut(layer).unwrap().remove(0);
    let mut outer = Node::group(d.alloc_id(), vec![inner]);
    let coarse = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 36});
    outer.appearance.effects =
        [("rasterize", coarse), shadow()].into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
    d.insert(layer, 0, outer).unwrap();
    let opts = RenderOptions { rasterize_bands: true, ..plain() };
    // The inner image of about 40 by 40 pixels is drawn in bands, and the outer one of about 10 by 10 whole.
    let budget = RASTERIZE_BUDGET.replace(800.0);
    let empty = Renderer::new().band_pixels.left();
    let mut r = Renderer::new();
    let cold = draw(&mut r, &d, 1_000, &opts);
    let cold_left = r.band_pixels.left();
    let before = silhouettes();
    let warm = draw(&mut r, &d, 1_000, &opts);
    RASTERIZE_BUDGET.set(budget);
    assert_eq!(silhouettes(), before, "the second frame reuses the shadow");
    assert!(cold_left < empty, "the inner image plans bands");
    assert_eq!(r.band_pixels.left(), cold_left, "the reused shadow and the image over it charge the bands once");
    assert!(warm.pixels == cold.pixels);
}

/// A shadow over content that draws a cached raster charges the symbols of that raster as often
/// when both are reused as when both were made.
#[test]
fn nested_reused_rasters_charge_their_symbols_as_often_as_new_ones() {
    let mut d = doc();
    add(&mut d, 10.0, &[blur()]);
    let layer = Some(d.layers[0].id);
    let inner = d.children_mut(layer).unwrap().remove(0);
    let mut outer = Node::group(d.alloc_id(), vec![inner]);
    outer.appearance.effects = vec![Effect { id: "stylize.dropShadow".into(), params: shadow().1, visible: true }];
    d.insert(layer, 0, outer).unwrap();
    let mut r = Renderer::new();
    draw(&mut r, &d, 1_000, &plain());
    let cold = r.symbol_nodes;
    for frame in ["second", "third"] {
        draw(&mut r, &d, 1_000, &plain());
        assert_eq!(r.symbol_nodes, cold, "the {frame} frame charges the same symbols");
    }
}

/// Repeated bands spend the frame's extra symbol allowance again when their raster is reused.
#[test]
fn a_reused_banded_raster_charges_its_repeated_bands_again() {
    use crate::fx::raster::{RASTERIZE_BUDGET, RASTERIZED_FROM_FRAME};

    let mut d = doc();
    add(&mut d, 10.0, &[rasterize()]);
    add(&mut d, 60.0, &[rasterize()]);
    let opts = RenderOptions { rasterize_bands: true, ..plain() };
    // Each image of about 40 by 40 pixels takes several bands.
    let budget = RASTERIZE_BUDGET.replace(800.0);
    let extra = BAND_EXTRA_SYMBOL_START.get();
    let mut probe = Renderer::new();
    draw(&mut probe, &d, 1_000, &opts);
    let each = probe.band_extra_symbol_nodes / 2;
    BAND_EXTRA_SYMBOL_START.set(MAX_SYMBOL_NODES - each);
    let mut r = Renderer::new();
    let mut frame = || {
        let before = RASTERIZED_FROM_FRAME.get();
        let out = draw(&mut r, &d, 1_000, &opts);
        (out, RASTERIZED_FROM_FRAME.get() - before)
    };
    let (cold, cold_from_frame) = frame();
    let (warm, warm_from_frame) = frame();
    BAND_EXTRA_SYMBOL_START.set(extra);
    RASTERIZE_BUDGET.set(budget);
    assert!(each > 0, "each image repeats its instance in several bands");
    assert_eq!(cold_from_frame, 1, "the second image draws at frame resolution");
    assert_eq!(warm_from_frame, cold_from_frame, "the reused image leaves the second one the same allowance");
    assert!(warm.pixels == cold.pixels);
}

/// A shadow with Darkness draws an image of its own of the Rasterize image before it. The bands of both
/// images count toward the frame's extra symbol allowance, and the symbols in them are charged once.
#[test]
fn the_bands_of_a_darkened_image_of_a_symbol_instance_are_counted() {
    use crate::fx::raster::RASTERIZE_BUDGET;

    let darkened = ("stylize.dropShadow", json!({"shade": "darkness", "darkness": 25, "x": 2, "y": 2, "blur": 2, "opacity": 75}));
    // The image of about 40 by 40 pixels takes several bands.
    let budget = RASTERIZE_BUDGET.replace(800.0);
    let opts = RenderOptions { rasterize_bands: true, ..plain() };
    let work = [shadow(), darkened].map(|last| {
        let mut d = doc();
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(inner)]));
        d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art });
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::translate((10.0, 10.0)) });
        n.appearance.effects = [rasterize(), last].into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
        let layer = Some(d.layers[0].id);
        d.insert(layer, 0, n).unwrap();
        let mut r = Renderer::new();
        draw(&mut r, &d, 1_000, &opts);
        (r.symbol_nodes - (MAX_SYMBOL_NODES - 1_000), r.band_extra_symbol_nodes, r.repeat_symbol_nodes)
    });
    RASTERIZE_BUDGET.set(budget);
    let [(one_charge, one_image, one_repeats), (two_charge, two_images, two_repeats)] = work;
    assert_eq!((one_charge, two_charge), (3, 3), "a group, the instance in it and the square it shows");
    assert!(one_image > 0, "the image draws its nested instance in several bands");
    assert!(two_images > one_image, "the darkened image counts its bands too: {two_images} after {one_image}");
    // Repeat work counts every band of the darkened image. Band work counts only the extra bands.
    let (bands, repeats) = (two_images - one_image, two_repeats - one_repeats);
    assert!(repeats > bands, "every band of the darkened image is a repeated draw: {repeats} objects, {bands} in band work");
}

/// The bands of an image each start from the same repeat charges. A drawn image keeps the largest of
/// them, and a discarded one leaves them as they were.
#[test]
fn rasterize_bands_keep_the_largest_repeat_charges_only_when_admitted() {
    use crate::fx::raster::{RASTERIZE_BUDGET, image_bands};
    use crate::fx::tests::with_small_banded_rasterize;
    use vectorcraft_effects::{PixelSpace, pixel::Channels};

    with_small_banded_rasterize(|f, effect| {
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
        for extra_room in [2, 0] {
            let mut r = Renderer::new();
            r.band_extra_symbol_nodes = MAX_SYMBOL_NODES - extra_room;
            r.repeat_charge.most = 2;
            r.repeat_charge.past_limit = 1;
            let mut data = vec![0; 12 * 12 * 4];
            let mut draws = [(5, 2), (3, 4)].into_iter();
            let mut starts = Vec::new();
            let budget = RASTERIZE_BUDGET.replace(72.0);
            let composed = r.rasterize_bands(f, &effect, rect, &bands, (&mut data, 12, &space), &mut |r, _, _| {
                starts.push((r.repeat_charge.most, r.repeat_charge.past_limit));
                let (nested, fallback) = draws.next().unwrap();
                r.repeat_charge.most = r.repeat_charge.most.max(nested);
                r.repeat_charge.past_limit += fallback;
                r.symbol_nodes += fallback;
            });
            RASTERIZE_BUDGET.set(budget);

            assert_eq!(starts, [(2, 1), (2, 1)], "both bands start with the same repeat charges");
            let charge = (r.repeat_charge.most, r.repeat_charge.past_limit);
            if extra_room > 0 {
                assert!(composed, "the smaller band fits in the extra allowance");
                assert_eq!(charge, (5, 5), "each field keeps its largest band charge");
            } else {
                assert!(!composed, "the smaller band exceeds the extra allowance");
                assert_eq!(charge, (2, 1), "a discarded image restores the starting charges");
            }
        }
    });
}

/// A cached raster charges the symbol draws its shadows repeat. It is redrawn when the repeat
/// allowance changes which draws are charged to the frame.
#[test]
fn a_reused_raster_counts_the_repeated_draws_in_it_again() {
    let mut d = doc();
    add(&mut d, 10.0, &[blur()]);
    let layer = Some(d.layers[0].id);
    let group = Arc::make_mut(&mut d.children_mut(layer).unwrap()[0]);
    let instance = Arc::make_mut(&mut group.children_mut().unwrap()[0]);
    instance.appearance.effects = [shadow(), shadow()].into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
    let mut r = Renderer::new();
    let mut counted = |repeats: u64| {
        let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES - repeats);
        draw(&mut r, &d, 1_000, &plain());
        REPEAT_SYMBOL_START.set(start);
        (r.symbol_nodes - (MAX_SYMBOL_NODES - 1_000), r.repeat_symbol_nodes - (MAX_SYMBOL_NODES - repeats))
    };
    assert_eq!(counted(1_000), (1, 2), "each shadow draws the square again");
    let before = silhouettes();
    assert_eq!(counted(1_000), (1, 2), "the reused raster counts the same");
    assert_eq!(silhouettes(), before, "the second frame reuses the raster");
    assert_eq!(counted(0), (3, 0), "without room for repeated draws, the frame is charged for them");
    assert_eq!(counted(1_000), (1, 2), "with room again, they are counted apart");
}

/// A repeated draw needs room for the instance and its nested symbols, and counts the instance alone
/// before it draws.
#[test]
fn a_repeat_checks_room_for_nested_objects_before_charging_its_own() {
    let mut d = doc();
    add(&mut d, 10.0, &[]);
    let instance = d.layers[0].children().unwrap()[0].clone();
    let mut r = Renderer::new();
    let mut repeats = r.symbol_repeats(&d.symbol_boxes(), &instance, &[drop_shadow()]).unwrap();
    assert!(repeats.once && !repeats.nested, "no object is drawn around the instance");
    repeats.own = 2;
    r.repeat_charge.most = 3;
    r.repeat_symbol_nodes = MAX_SYMBOL_NODES - 5;

    assert!(!r.passes_repeat_limit(&repeats));
    r.hold_symbol_repeat(repeats.own);
    assert_eq!(r.repeat_symbol_nodes, MAX_SYMBOL_NODES - 3);
    assert_eq!(r.work_asked.most.repeat_symbols, MAX_SYMBOL_NODES);

    assert!(r.passes_repeat_limit(&repeats), "the room left is for less than the instance and its nested symbols");
    assert!(!r.leaves_out_symbol_repeat(&repeats), "the frame has room for it");
    repeats.nested = true;
    assert!(r.leaves_out_symbol_repeat(&repeats), "in the draws of another object it does not charge the frame");
    repeats.own = 0;
    assert!(!r.leaves_out_symbol_repeat(&repeats), "a group can hold other art, which the shadow shows");
}

fn drop_shadow() -> vectorcraft_effects::RasterFx {
    vectorcraft_effects::raster_effects_of(&applied(&[shadow()]), 0).remove(0)
}

fn applied(effects: &[(&str, Value)]) -> Vec<Effect> {
    effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect()
}

/// Puts the lowest object of `d` in a group with `effects`.
fn wrap(d: &mut Document, effects: &[(&str, Value)]) {
    let layer = Some(d.layers[0].id);
    let inner = d.children_mut(layer).unwrap().remove(0);
    let mut outer = Node::group(d.alloc_id(), vec![inner]);
    outer.appearance.effects = applied(effects);
    d.insert(layer, 0, outer).unwrap();
}

/// Makes the lowest object of `d` the art of a new symbol called `name`, shown by an instance in its place.
fn into_symbol(d: &mut Document, name: &str) {
    let layer = Some(d.layers[0].id);
    let art = d.children_mut(layer).unwrap().remove(0);
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    d.insert(layer, 0, instance).unwrap();
}

fn outer_glow() -> (&'static str, Value) {
    ("stylize.outerGlow", json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#ff0000"}))
}

/// The objects of `d` that two frames of one renderer charge to the frame and count as repeated
/// draws, with room for `room` and `repeats` objects. The second frame reuses the rasters of the first.
fn repeated(d: &Document, room: u64, repeats: u64) -> [(u64, u64); 2] {
    let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES - repeats);
    let mut r = Renderer::new();
    let counts = [0, 1].map(|_| {
        draw(&mut r, d, room, &plain());
        (r.symbol_nodes - (MAX_SYMBOL_NODES - room), r.repeat_symbol_nodes - (MAX_SYMBOL_NODES - repeats))
    });
    REPEAT_SYMBOL_START.set(start);
    counts
}

/// The symbols in a group or layer with shadows and glows are charged once. With room for one charge the
/// symbols show with the effects around them, and with less room neither does. The same holds for an
/// object with a shadow in the art of a symbol.
#[test]
fn the_symbols_in_a_group_show_whenever_its_shadow_does() {
    let mut cases: Vec<(&str, u64, Document)> = [
        ("a shadow", vec![shadow()]),
        ("an outer glow", vec![outer_glow()]),
        ("two shadows and a glow", vec![shadow(), shadow(), outer_glow()]),
        ("a shadow and an inner glow", vec![shadow(), inner_glow()]),
        ("a shadow inside a Rasterize image", vec![shadow(), rasterize()]),
        ("a shadow of a blurred group", vec![blur(), shadow()]),
    ]
    .into_iter()
    .map(|(what, effects)| {
        let mut d = doc();
        add(&mut d, 10.0, &effects);
        (what, 1, d)
    })
    .collect();
    let mut nested = doc();
    add(&mut nested, 10.0, &[shadow()]);
    wrap(&mut nested, &[shadow()]);
    cases.push(("a group with a shadow in another one", 1, nested));
    let mut layer = doc();
    add(&mut layer, 10.0, &[]);
    Arc::make_mut(&mut layer.layers[0]).appearance.effects = applied(&[shadow()]);
    cases.push(("a layer with a shadow", 1, layer));
    // The instance of "Outer" takes room for a group and the instance in it, and that one for the square.
    let mut in_art = doc();
    add(&mut in_art, 10.0, &[shadow()]);
    into_symbol(&mut in_art, "Outer");
    wrap(&mut in_art, &[shadow()]);
    cases.push(("a group with a shadow in the art of a symbol", 3, in_art));
    // The instances of "Outer" and "Inner" each take room for the instance in their art.
    let mut instance = doc();
    add(&mut instance, 10.0, &[]);
    into_symbol(&mut instance, "Inner");
    Arc::make_mut(&mut instance.children_mut(Some(instance.layers[0].id)).unwrap()[0]).appearance.effects = applied(&[shadow()]);
    into_symbol(&mut instance, "Outer");
    wrap(&mut instance, &[shadow()]);
    cases.push(("an instance with a shadow in the art of a symbol", 3, instance));

    for (what, once, mut d) in cases {
        for mode in [vectorcraft_doc::ColorMode::Rgb, vectorcraft_doc::ColorMode::Cmyk] {
            d.color_mode = mode;
            let what = format!("{what}, {mode:?}");
            let roomy = draw(&mut Renderer::new(), &d, 1_000, &plain());
            let [red, green, blue, alpha] = roomy.pixel(20, 20);
            assert!(alpha == 255 && red < 80 && green < 80 && blue < 80, "{what}: the square is dark");
            let mut r = Renderer::new();
            for frame in ["first", "second"] {
                let exact = draw(&mut r, &d, once, &plain());
                assert!(exact.pixels == roomy.pixels, "{what}: all of it shows with room for one charge, in the {frame} frame");
            }
            let short = draw(&mut r, &d, once - 1, &plain());
            assert_eq!(short.pixels.iter().filter(|&&v| v != 0).count(), 0, "{what}: nothing shows without room for the square");
        }
    }
}

/// The symbols that a brushed stroke in a group scatters are charged once with the group's shadow.
#[test]
fn a_shadow_of_a_group_charges_the_scattered_symbols_in_it_once() {
    let mut d = scattered(vec![]);
    let alone = charged(&d);
    assert!(alone > 0, "the brush draws symbols");
    wrap(&mut d, &[shadow()]);
    assert_eq!(charged(&d), alone);
}

/// The draws that stacked shadows of a group add have a limit of their own. Past it they are charged to
/// the frame, which stops them, and the group itself still shows. A reused raster counts the same.
#[test]
fn the_draws_that_stacked_shadows_add_to_a_group_are_limited() {
    let mut d = doc();
    add(&mut d, 10.0, &[(); 40].map(|()| shadow()));
    assert_eq!(repeated(&d, 1_000, 1_000), [(1, 40); 2], "every shadow draws the square again");
    assert_eq!(repeated(&d, 1_000, 10), [(1 + 30, 10); 2], "the frame is charged for 30 of the 40 shadows");
    assert_eq!(repeated(&d, 3, 0), [(3, 0); 2], "the frame has room for three draws");
    let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES);
    let full = draw(&mut Renderer::new(), &d, 3, &plain());
    REPEAT_SYMBOL_START.set(start);
    assert!(drew(&full, 10), "the square shows over the shadows that have room");
}

/// Groups with shadows in one another double the draws at every level. Each draw is either counted as
/// a repeated one or charged to the frame, and past the limit on repeated draws the shadows inside
/// other ones draw no symbols.
#[test]
fn the_draws_of_nested_groups_with_shadows_are_limited() {
    let mut d = doc();
    add(&mut d, 10.0, &[shadow()]);
    for _ in 1..6 {
        wrap(&mut d, &[shadow()]);
    }
    // The two groups past the limit on levels draw the square four times for the frame.
    assert_eq!(repeated(&d, 1_000, 1_000), [(4, 60); 2], "2 to the power of 6 draws");
    assert_eq!(repeated(&d, 1_000, 0), [(8, 0); 2], "the outermost shadow and the group charge the frame");
    // The innermost two of the four levels fill the room and pass it by two objects. The two levels
    // around them, let in before that, each add the four objects of their own shadow.
    assert_eq!(repeated(&d, 1_000, 10), [(4, 12 + 2 * 4); 2], "no other shadow in them draws the square");

    let mut d = doc();
    add(&mut d, 10.0, &[shadow()]);
    wrap(&mut d, &[shadow()]);
    let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES);
    let full = draw(&mut Renderer::new(), &d, 1, &plain());
    REPEAT_SYMBOL_START.set(start);
    assert!(drew(&full, 10), "the square shows without the shadow of the inner group");
}

/// Past the limit on repeated draws, the shadow of a group in another one shows the other art of the
/// group and leaves out its symbols, with rasters kept from a frame that had room and without. A hidden
/// symbol makes no difference to it.
#[test]
fn a_nested_shadow_at_the_repeat_limit_shows_the_art_that_is_no_symbol() {
    for visible in [false, true] {
        let mut d = doc();
        add(&mut d, 10.0, &[]);
        Arc::make_mut(&mut d.children_mut(Some(d.layers[0].id)).unwrap()[0]).visible = visible;
        // Below the group, where the shadow of the outer one does not reach.
        wrap(&mut d, &[("stylize.dropShadow", json!({"x": 0, "y": 24, "blur": 2, "opacity": 75}))]);
        let square = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let group = d.layers[0].children().unwrap()[0].id;
        d.insert(Some(group), 0, square).unwrap();
        wrap(&mut d, &[shadow()]);
        let mut kept = Renderer::new();
        let roomy = draw(&mut kept, &d, 10, &plain());
        let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES);
        let warm = draw(&mut kept, &d, 10, &plain());
        let cold = draw(&mut Renderer::new(), &d, 10, &plain());
        REPEAT_SYMBOL_START.set(start);
        assert!(cold.pixel(50, 45)[3] > 0, "the path casts its shadow, with the symbol visible: {visible}");
        assert_eq!(roomy.pixel(20, 45)[3] > 0, visible, "with room, a visible symbol casts one too");
        assert_eq!(cold.pixel(20, 45)[3], 0, "without room, the symbol casts none, visible: {visible}");
        assert_eq!(cold.pixels == roomy.pixels, !visible, "only the shadow of a visible symbol needs room");
        assert!(warm.pixels == cold.pixels, "the kept rasters are the ones of a new frame, visible: {visible}");
    }
}

/// A nested shadow of pattern-painted art shows at the repeat limit even when the tile draws a symbol.
#[test]
fn a_pattern_keeps_its_nested_shadow_at_the_repeat_limit() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    for with_symbol in [false, true] {
        let mut d = doc();
        let tile = if with_symbol {
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::scale(0.5) })
        } else {
            Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            )
        };
        let mut pattern = PatternDef::new("Squares", vec![Arc::new(tile)]);
        pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(pattern);
        let square = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
            Appearance::basic(pattern_paint("Squares"), Paint::None, 0.0),
        );
        let layer = Some(d.layers[0].id);
        d.insert(layer, 0, square).unwrap();
        let offset = ("stylize.dropShadow", json!({"x": 14, "y": 0, "blur": 2, "opacity": 75}));
        wrap(&mut d, &[offset]);
        wrap(&mut d, &[shadow()]);

        let roomy = draw(&mut Renderer::new(), &d, 10, &plain());
        let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES);
        let mut r = Renderer::new();
        let cold = draw(&mut r, &d, 10, &plain());
        let warm = draw(&mut r, &d, 10, &plain());
        REPEAT_SYMBOL_START.set(start);
        assert!(roomy.pixel(40, 20)[3] > 0, "the offset shadow extends past the group");
        assert!(cold.pixels == roomy.pixels, "the inner shadow needs no repeat room");
        assert!(warm.pixels == cold.pixels);
    }
}

/// A nested shadow of a calligraphic stroke shows at the repeat limit in both frames, also when another
/// brush of the document scatters symbols.
#[test]
fn a_calligraphic_stroke_keeps_its_nested_shadow_at_the_repeat_limit() {
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic, Scatter};

    let mut d = doc();
    let nib = Calligraphic { size: 8.0, ..Default::default() };
    let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    let squares = Scatter { art, ..Default::default() };
    let brushes = [("Nib", BrushKind::Calligraphic(nib)), ("Squares", BrushKind::Scatter(squares))];
    vectorcraft_brush::store(&mut d, &brushes.map(|(name, kind)| Brush { name: name.into(), kind }));
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Nib".into());
    let line = Node::path(d.alloc_id(), shapes::line((10.0, 20.0).into(), (30.0, 20.0).into()), appearance);
    d.insert(Some(d.layers[0].id), 0, line).unwrap();
    let offset = ("stylize.dropShadow", json!({"x": 14, "y": 0, "blur": 2, "opacity": 75}));
    wrap(&mut d, &[offset]);
    wrap(&mut d, &[shadow()]);

    let roomy = draw(&mut Renderer::new(), &d, 10, &plain());
    let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES);
    let mut r = Renderer::new();
    let cold = draw(&mut r, &d, 10, &plain());
    let warm = draw(&mut r, &d, 10, &plain());
    REPEAT_SYMBOL_START.set(start);
    assert!(roomy.pixel(40, 20)[3] > 0, "the offset shadow extends past the stroke");
    assert!(cold.pixels == roomy.pixels, "the inner shadow needs no repeat room");
    assert!(warm.pixels == cold.pixels);
}

/// A shadow with Darkness draws a Rasterize image of its own of a group. The bands of both images draw
/// the symbols, which are charged once.
#[test]
fn the_bands_of_a_darkened_image_of_a_group_charge_its_symbols_once() {
    use crate::fx::raster::RASTERIZE_BUDGET;

    let darkened = ("stylize.dropShadow", json!({"shade": "darkness", "darkness": 25, "x": 2, "y": 2, "blur": 2, "opacity": 75}));
    // The image of about 40 by 40 pixels takes several bands.
    let budget = RASTERIZE_BUDGET.replace(800.0);
    let opts = RenderOptions { rasterize_bands: true, ..plain() };
    let [one, two] = [shadow(), darkened].map(|last| {
        let mut d = doc();
        add(&mut d, 10.0, &[rasterize(), last]);
        let mut r = Renderer::new();
        draw(&mut r, &d, 1_000, &opts);
        (r.symbol_nodes - (MAX_SYMBOL_NODES - 1_000), r.band_extra_symbol_nodes, r.repeat_symbol_nodes)
    });
    RASTERIZE_BUDGET.set(budget);
    assert_eq!((one.0, two.0), (1, 1), "the square is charged once");
    assert!(one.1 > 0, "the image draws the square in several bands");
    assert!(two.1 > one.1, "the darkened image counts its bands too: {} after {}", two.1, one.1);
    assert!(two.2 > one.2, "its bands are repeated draws: {} after {}", two.2, one.2);
}

/// Shadows with Darkness that each draw a banded image of the group share one charge with it. One past the
/// repeat limit then has room in the frame for the symbols that cast it. The group is in another one with
/// a blur, whose raster charges the same when the next frame reuses it.
#[test]
fn banded_shadows_leave_room_in_the_frame_for_one_past_the_repeat_limit() {
    use crate::fx::raster::{RASTERIZE_BUDGET, RASTERIZED};

    let darkened = |darkness, x| ("stylize.dropShadow", json!({"shade": "darkness", "darkness": darkness, "x": x, "y": 2, "blur": 2, "opacity": 75}));
    // The shadows are made first to last, so the last one in the list is the one past the limit.
    let blurred = |shadows: &[(&'static str, Value)]| {
        let mut d = doc();
        let mut effects = vec![rasterize()];
        effects.extend_from_slice(shadows);
        add(&mut d, 10.0, &effects);
        wrap(&mut d, &[blur()]);
        d
    };
    let opts = RenderOptions { rasterize_bands: true, ..plain() };
    let budget = RASTERIZE_BUDGET.replace(800.0);
    let mut probe = Renderer::new();
    draw(&mut probe, &blurred(&[darkened(50, 4), darkened(75, 2)]), 10, &opts);
    let (repeat_room, extra) = (probe.repeat_symbol_nodes, probe.band_extra_symbol_nodes);

    let d = blurred(&[darkened(50, 4), darkened(75, 2), darkened(25, 16)]);
    let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES - repeat_room);
    let mut r = Renderer::new();
    let mut frame = || {
        let before = RASTERIZED.get();
        let out = draw(&mut r, &d, 2, &opts);
        (out, RASTERIZED.get() - before, r.symbol_nodes, r.repeat_symbol_nodes, r.band_extra_symbol_nodes)
    };
    let (cold, warm) = (frame(), frame());
    REPEAT_SYMBOL_START.set(start);
    RASTERIZE_BUDGET.set(budget);
    assert!(extra > 0 && repeat_room > 0, "the images of the shadows draw in bands");
    assert!(cold.1 > 0, "the first frame draws the images");
    assert_eq!(warm.1, 0, "the second frame reuses the blurred raster");
    for (what, (out, _, charged, repeated, _)) in [("first", &cold), ("second", &warm)] {
        // Only the shadow offset by 16 points reaches this pixel.
        assert!(out.pixel(43, 20)[3] > 0, "the shadow past the limit shows in the {what} frame");
        // The two shadows under the square are 94 percent opaque together.
        assert!(out.pixel(20, 20)[3] > 250, "the square shows in the {what} frame");
        assert_eq!(*charged, MAX_SYMBOL_NODES, "the {what} frame charges one shared draw and the one past the limit");
        assert_eq!(*repeated, MAX_SYMBOL_NODES, "the other two shadows take the repeat room in the {what} frame");
    }
    assert_eq!(warm.4, cold.4, "the reused raster charges the bands again");
    assert!(warm.0.pixels == cold.0.pixels);
}

/// Kept shadows over a banded image charge the symbols in it as new ones do: the first counts as a
/// repeated draw, and the second, past the repeat limit, is charged to the frame.
#[test]
fn reused_shadows_over_a_banded_image_charge_its_symbols_as_new_ones_do() {
    use crate::fx::raster::RASTERIZE_BUDGET;

    let mut d = doc();
    add(&mut d, 10.0, &[rasterize()]);
    wrap(&mut d, &[shadow(), ("stylize.dropShadow", json!({"x": 16, "y": 2, "blur": 2, "opacity": 75}))]);
    let opts = RenderOptions { rasterize_bands: true, ..plain() };
    // The image of about 40 by 40 pixels takes several bands.
    let budget = RASTERIZE_BUDGET.replace(800.0);
    let start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES - 1);
    let mut r = Renderer::new();
    let mut frame = || {
        let before = silhouettes();
        let out = draw(&mut r, &d, 2, &opts);
        (out, silhouettes() - before, r.symbol_nodes, r.repeat_symbol_nodes, r.band_extra_symbol_nodes)
    };
    let (cold, warm) = (frame(), frame());
    REPEAT_SYMBOL_START.set(start);
    RASTERIZE_BUDGET.set(budget);
    assert_eq!((cold.1, warm.1), (2, 0), "the second frame reuses both shadows");
    assert!(cold.4 > 0, "the image draws in bands");
    for (what, (out, _, charged, repeated, _)) in [("first", &cold), ("second", &warm)] {
        assert!(drew(out, 10), "the square shows in the {what} frame");
        assert!(out.pixel(43, 20)[3] > 0, "the shadow past the limit shows in the {what} frame");
        assert_eq!((*charged, *repeated), (MAX_SYMBOL_NODES, MAX_SYMBOL_NODES), "both allowances are used up in the {what} frame");
    }
    assert_eq!(warm.4, cold.4, "the reused shadows charge the bands again");
    assert!(warm.0.pixels == cold.0.pixels);
}

/// A frame that moves a kept raster with its object charges its symbols once: the drawing that
/// compares the content with the kept one leaves the allowance as it was.
#[test]
fn a_raster_moved_with_its_object_charges_its_symbols_once() {
    for effects in [vec![blur()], vec![shadow()], vec![rasterize(), shadow()]] {
        // Copies of one document, whose rasters read the same symbols.
        let base = doc();
        let at = |x: f64| {
            let mut d = base.clone();
            add(&mut d, x, &effects);
            d
        };
        let live = RenderOptions { interacting: true, ..plain() };
        let mut r = Renderer::new();
        draw(&mut r, &at(10.0), 1_000, &live);
        let still = r.symbol_nodes;
        draw(&mut r, &at(13.0), 1_000, &live);
        assert!(r.stats.moved > 0, "{effects:?}: the raster moves with the object");
        assert_eq!(r.symbol_nodes, still, "{effects:?}: the frame of the move charges the same symbols");
        draw(&mut r, &at(13.5), 1_000, &live);
        assert_eq!(r.symbol_nodes, still, "{effects:?}: so does one that compares the content");
    }
}

/// The places of an image share the images in it that charge nothing. One that charges symbols is
/// made again for the next place, whose rasters then hold its charge, and so is one drawn in a
/// Rasterize band, which can be discarded.
#[test]
fn places_share_the_images_in_them_that_charge_nothing() {
    use crate::fx::PlacedImages;
    use std::rc::Rc;

    let colors = (crate::ink::Ink::default(), false, false);
    let images = PlacedImages::default();
    let free = images.drawn_in(colors).0;
    images.drop_unshared(colors, false);
    assert!(Rc::ptr_eq(&images.drawn_in(colors).0, &free), "an image without charges is shared");

    let charge = super::ImageCharge { start: Default::default(), repeats: Default::default(), left_out: false, grid: true, band_draw: None };
    free.charge(super::KeptMode::Live).set(Some(charge));
    images.drop_unshared((colors.0, true, false), false);
    assert!(Rc::ptr_eq(&images.drawn_in(colors).0, &free), "the images in other colors stay");
    images.drop_unshared(colors, false);
    let next = images.drawn_in(colors).0;
    assert!(!Rc::ptr_eq(&next, &free), "a charged image is made again");
    images.drop_unshared(colors, true);
    assert!(!Rc::ptr_eq(&images.drawn_in(colors).0, &next), "so is one drawn in a band");
}

/// A draw of a kept image that was made from moved rasters counts as moved, so the raster around it
/// is drawn again once nothing moves.
#[test]
fn a_kept_image_made_from_moved_rasters_counts_as_moved() {
    use crate::fx::{Kept, TileId};

    let mut r = Renderer::new();
    for moved in [1, 0] {
        let kept = Kept::for_placements();
        r.stats.moved = 0;
        r.charge_image_once(Some(&kept), super::KeptMode::Live, TileId { art: 1, coverage: false }, |r| r.stats.moved += moved);
        r.charge_kept_image(&kept, super::KeptMode::Live);
        assert_eq!(r.stats.moved, 2 * moved);
    }
}

/// An instance with effects of its own that is placed through 9-slice guides is charged by the most
/// objects placing its art can make, not by the symbol's own objects, whether its reshaped art is
/// new or kept. At its natural size, or with its art recolored so that no part of it is clipped,
/// it is charged by the objects it holds.
#[test]
fn a_nine_slice_instance_with_effects_needs_the_room_of_its_placed_art() {
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let sliced = Affine::translate((10.0, 10.0)) * Affine::scale_non_uniform(2.0, 1.5);
    for effect in [("distort.roughen", json!({})), shadow()] {
        let mut base = doc();
        Arc::make_mut(&mut base.symbols[0].art).appearance = Appearance::basic(gradient.clone(), Paint::None, 0.0).into();
        base.set_symbol_nine_slice("Square", Some(SymbolNineSlice::default()));
        let most = base.symbol_slice_map("Square", sliced).unwrap().most_placed(&base.symbols[0].art, &base);
        assert!(most > 1, "a gradient square is drawn in clip groups, one for each cell");
        let natural = Affine::translate((10.0, 10.0));
        assert!(base.symbol_slice_map("Square", natural).is_none());
        for (case, xf, recolored, need) in [("sliced", sliced, false, most), ("recolored", sliced, true, 1), ("natural size", natural, false, 1)] {
            let case = format!("{}, {case}", effect.0);
            let mut d = base.clone();
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf });
            n.appearance.effects = vec![Effect { id: effect.0.into(), params: effect.1.clone(), visible: true }];
            if recolored {
                n.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
            }
            let layer = Some(d.layers[0].id);
            d.insert(layer, usize::MAX, n).unwrap();
            let mut r = Renderer::new();
            let first = draw(&mut r, &d, need, &plain());
            assert!(first.pixels.iter().any(|&v| v != 0), "{case}: the instance fits");
            assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES, "{case}: and takes all {need} objects");
            let again = draw(&mut r, &d, need, &plain());
            assert!(again.pixels == first.pixels, "{case}: the kept art draws the same");
            assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES, "{case}: and is charged the same");
            let mut fresh = Renderer::new();
            for r in [&mut fresh, &mut r] {
                let short = draw(r, &d, need - 1, &plain());
                assert!(!short.pixels.is_empty());
                assert!(short.pixels.iter().all(|&v| v == 0), "{case}: no room for the instance");
                assert_eq!(r.symbol_nodes, MAX_SYMBOL_NODES - (need - 1), "{case}: nothing is charged");
            }
        }
    }
}

/// Charging many 9-slice instances with effects in one frame reads the symbol list and measures the
/// symbol's art once.
#[test]
fn charging_nine_slice_instances_with_effects_measures_their_symbol_once() {
    let mut d = doc();
    d.set_symbol_nine_slice("Square", Some(SymbolNineSlice::default()));
    let mut r = Renderer::new();
    let symbols = d.symbol_boxes().quick();
    let before = vectorcraft_doc::symbols_read();
    for i in 1..=50_u32 {
        let xf = Affine::scale_non_uniform(1.0 + f64::from(i), 2.0);
        let mut n = Node::new(NodeId(1_000), NodeKind::SymbolInstance { symbol: "Square".into(), xf });
        n.appearance.effects = vec![Effect { id: "distort.roughen".into(), params: json!({}), visible: true }];
        assert!(symbols.slice_map("Square", xf).is_some());
        assert!(r.charge_fx_instance(&symbols, &n));
    }
    let read = vectorcraft_doc::symbols_read() - before;
    assert!(read <= d.symbols.len(), "{read} symbols read, {} in the document", d.symbols.len());
    assert_eq!(symbols.art_measured(), 1);
}

/// A 9-slice instance whose placed art is kept from an earlier frame needs the same room as one
/// placed for the first time, though its art holds fewer objects than placing it allows for: a
/// frame draws the same with a renderer that kept the art as with a new one. So does a blurred
/// raster, whether it was made while the art was placed or from the kept art.
#[test]
fn a_kept_nine_slice_instance_needs_the_room_of_a_new_one() {
    let mut base = doc();
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let bar = Node::path(base.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0));
    let art = Arc::new(Node::group(base.alloc_id(), vec![Arc::new(bar)]));
    base.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: art.clone() });
    base.set_symbol_nine_slice("Bar", Some(SymbolNineSlice::default()));
    // Too narrow for both outer columns at their own width: the middle one is empty, and the
    // gradient bar is not drawn in it.
    let xf = Affine::translate((60.0, 10.0)) * Affine::scale_non_uniform(0.25, 1.0);
    let map = base.symbol_slice_map("Bar", xf).unwrap();
    let (most, count) = (map.most_placed(&art, &base), map.place(&art, &base).count_with_masks() as u64);
    assert!(count < most, "placing makes {count} objects of at most {most}");
    // One renderer draws every document: the first places the art, and the others draw the art
    // kept from it. The plain frames use no raster, so the last document's is made from kept art.
    let mut r = Renderer::new();
    let kept =
        |r: &Renderer| -> Vec<Arc<Node>> { r.placed_arts.used_in(r.stamp).filter(|e| e.slice.is_some()).filter_map(|e| e.placed.clone()).collect() };
    let mut placed: Option<Arc<Node>> = None;
    for effects in [vec![blur()], vec![], vec![blur()]] {
        let mut d = base.clone();
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Bar".into(), xf });
        if !effects.is_empty() {
            n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
            n.appearance.effects = effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        }
        let layer = Some(d.layers[0].id);
        d.insert(layer, usize::MAX, n).unwrap();
        let first = draw(&mut r, &d, most, &plain());
        assert!(first.pixels.iter().any(|&v| v != 0), "{effects:?}: the instance fits");
        let charged = r.symbol_nodes;
        let art = kept(&r);
        assert_eq!(art.len(), 1, "{effects:?}: the frame draws art that is kept");
        assert!(placed.is_none_or(|p| Arc::ptr_eq(&p, &art[0])), "{effects:?}: placed for the first document");
        placed = Some(art[0].clone());
        let again = draw(&mut r, &d, most, &plain());
        assert!(again.pixels == first.pixels, "{effects:?}: the kept art fits the same room");
        assert_eq!(r.symbol_nodes, charged, "{effects:?}: and charges the same objects");
        let fresh = draw(&mut Renderer::new(), &d, most - 1, &plain());
        assert!(fresh.pixels.iter().all(|&v| v == 0), "{effects:?}: a new renderer has no room for the instance");
        let warm = draw(&mut r, &d, most - 1, &plain());
        assert!(warm.pixels == fresh.pixels, "{effects:?}: nor has one that kept its art");
    }
}
