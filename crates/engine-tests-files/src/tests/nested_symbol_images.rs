//! The images that an export makes of symbols and pattern tiles that show other symbols and patterns: the same
//! for any order of the definitions, and with the limit on nested placed images that the canvas has.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeKind, PatternDef, Symbol};

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A black square from the origin, 10 pt wide, with `effects`.
fn square(d: &mut Document, effects: Vec<Effect>) -> Node {
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), black);
    n.appearance.effects = effects;
    n
}

fn instance(d: &mut Document, symbol: &str, xf: Affine, effects: Vec<Effect>) -> Node {
    let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
    n.appearance.effects = effects;
    n
}

/// Adds the symbols "Inner" and "Outer" in that order, or the other way round, and an instance of
/// "Outer" on the page.
fn add_symbols(d: &mut Document, inner: Node, outer: Node, inner_first: bool) {
    let mut symbols = vec![("Inner", inner), ("Outer", outer)];
    if !inner_first {
        symbols.reverse();
    }
    d.symbols.extend(symbols.into_iter().map(|(name, art)| Symbol { dynamic: false, name: name.into(), art: Arc::new(art) }));
    let shown = instance(d, "Outer", Affine::IDENTITY, vec![]);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, shown).unwrap();
}

/// One image of an export: its size in pixels, its place and its file.
type Placed = (u32, u32, Affine, Vec<u8>);

/// The images in `art`, the lowest first.
fn images<'a>(d: &Document, art: impl IntoIterator<Item = &'a Arc<Node>>) -> Vec<Placed> {
    let mut found = vec![];
    for n in art {
        n.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                found.push((im.width, im.height, im.xf, d.image_blob(im).unwrap().bytes.to_vec()));
            }
        });
    }
    found
}

/// The images in the art of the symbol "Outer" of `d`.
fn outer_images(d: &Document) -> Vec<Placed> {
    images(d, d.symbols.iter().filter(|s| s.name == "Outer").map(|s| &s.art))
}

/// How opaque `image` is at `at`, from 0 to 255.
fn alpha((width, height, xf, png): &Placed, at: Point) -> u8 {
    let p = xf.inverse() * at;
    let (x, y) = (p.x.floor() as u32, p.y.floor() as u32);
    assert!(x < *width && y < *height, "{at:?} is in the image: {x}, {y} of {width} × {height}");
    let (_, _, pixels) = vectorcraft_doc::ImageBlob::png(png.clone()).rgba().unwrap();
    pixels[((y * width + x) * 4 + 3) as usize]
}

/// The symbol "Inner" places 1001 images of a square on white along a diagonal, 150 pt each way, and
/// the symbol "Outer" and the pattern tile each place an image of an instance of "Inner" `copies` + 1
/// times.
fn nested_places(copies: u32, inner_first: bool) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let raster = |background: &str| effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": background}));
    let inner = square(&mut d, vec![raster("white"), effect("distort.transform", json!({"moveH": 0.15, "moveV": 0.15, "copies": 1000}))]);
    let placed = || vec![raster("transparent"), effect("distort.transform", json!({"moveH": 2, "copies": copies}))];
    let member = instance(&mut d, "Inner", Affine::IDENTITY, placed());
    let outer = Node::group(d.alloc_id(), vec![Arc::new(member)]);
    let tile = instance(&mut d, "Inner", Affine::IDENTITY, placed());
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
    add_symbols(&mut d, inner, outer, inner_first);
    d
}

/// An export counts the images that a symbol places inside an image of its instance as the canvas does,
/// in a symbol and in a pattern tile, wherever the definition of that symbol is in the list. 1001 × 4
/// draws are the most: each square then has white around it alone. Past them, the one white image of all
/// the squares covers the corner beside the diagonal.
#[test]
fn exports_count_the_images_of_nested_symbols_in_any_order_of_the_definitions() {
    for (copies, corner) in [(3, 0), (4, 255)] {
        let mut exports = vec![];
        for inner_first in [true, false] {
            let what = format!("{} places, the inner symbol first: {inner_first}", copies + 1);
            let d = nested_places(copies, inner_first);
            let canvas = vectorcraft_render::Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &Default::default());
            assert_eq!((canvas.pixel(140, 20)[3], canvas.pixel(85, 85)[3]), (corner, 255), "{what}, the canvas");
            let mut made = vec![];
            for flat in [crate::flatten_raster_effects(&d), crate::cmd::rasterfx::flatten_pixel_effects(&d)] {
                let flat = flat.unwrap();
                for (at, found) in [("a symbol", outer_images(&flat)), ("a tile", images(&flat, &flat.patterns[0].art))] {
                    assert_eq!(found.len(), copies as usize + 1, "{what}, {at}");
                    // The image where the instance itself is, over those of the copies.
                    let top = found.last().unwrap();
                    let alphas = (alpha(top, Point::new(140.5, 20.5)), alpha(top, Point::new(85.5, 85.5)));
                    assert_eq!(alphas, (corner, 255), "{what}, {at}");
                    made.push(found);
                }
            }
            exports.push(made);
        }
        assert!(exports[0] == exports[1], "{} places: the same images in both orders", copies + 1);
    }
}

/// The shadow of an object in a symbol becomes an image as large as an instance of it in another symbol
/// draws it, and not a small one scaled up, also when the definition of the inner symbol comes first.
#[test]
fn a_shadow_in_a_scaled_nested_symbol_exports_at_the_size_it_is_drawn_in_any_order() {
    let shadow = || vec![effect("stylize.dropShadow", json!({"x": 6, "y": 6, "blur": 3, "opacity": 75}))];
    let made = |inner_first: bool| {
        let mut d = Document::new(200.0, 200.0);
        let inner = square(&mut d, shadow());
        // The square is 80 pt wide there.
        let member = instance(&mut d, "Inner", Affine::scale(8.0), shadow());
        let outer = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        add_symbols(&mut d, inner, outer, inner_first);
        outer_images(&crate::flatten_raster_effects(&d).unwrap())
    };
    let (first, last) = (made(true), made(false));
    for found in [&first, &last] {
        let [instance, object] = &found[..] else { panic!("the shadows of the instance and of the square: {}", found.len()) };
        assert!(instance.0 >= 80 && object.0 >= 80, "{} and {} pixels wide at 72 ppi", instance.0, object.0);
    }
    assert!(first == last, "the same images in both orders");
}

/// The image of a raster effect in a pattern tile that another pattern paints shows the raster effects in the
/// tile of that pattern as the canvas draws them, also when the other pattern comes first in the list.
#[test]
fn a_shadow_in_a_tile_painted_with_another_pattern_exports_the_same_in_any_order_of_the_patterns() {
    let shadow = |offset: f64| effect("stylize.dropShadow", json!({"x": offset, "y": offset, "blur": 1.5, "opacity": 75}));
    let painted = |d: &mut Document, pattern: &str, side: f64, xf: Affine, effects: Vec<Effect>| {
        let fill = Paint::Pattern { pattern: pattern.into(), xf };
        let outline = shapes::rectangle(Rect::new(0.0, 0.0, side, side));
        let mut n = Node::path(d.alloc_id(), outline, Appearance::basic(fill, Paint::None, 0.0));
        n.appearance.effects = effects;
        n
    };
    let made = |dot_effects: Vec<Effect>, dots_first: bool| {
        let mut d = Document::new(200.0, 200.0);
        let dot = square(&mut d, dot_effects);
        // Half of the tile is empty each way, so the shadow of the dot shows in it.
        let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
        dots.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        let cover = painted(&mut d, "Dots", 40.0, Affine::scale(3.0), vec![shadow(6.0)]);
        let cover = PatternDef::new("Cover", vec![Arc::new(cover)]);
        d.patterns.extend(if dots_first { [dots, cover] } else { [cover, dots] });
        let shown = painted(&mut d, "Cover", 100.0, Affine::IDENTITY, vec![]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, shown).unwrap();
        let flat = crate::flatten_raster_effects(&d).unwrap();
        ["Cover", "Dots"].map(|name| images(&flat, &flat.pattern(name).unwrap().art))
    };
    let (first, last) = (made(vec![shadow(4.0)], true), made(vec![shadow(4.0)], false));
    assert_eq!([first[0].len(), first[1].len()], [1, 1], "the shadow in each tile is an image");
    assert!(first == last, "the same images in both orders");
    let plain = made(vec![], true);
    assert_eq!([plain[0].len(), plain[1].len()], [1, 0], "the dot has no shadow");
    assert!(plain[0] != first[0], "the image in the outer tile shows the shadow of the dot");
}
