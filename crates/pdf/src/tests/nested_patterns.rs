//! Patterns inside the tiles of other patterns, drawn as the canvas draws them wherever in pattern
//! space the outer pattern's tile starts.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{
    Appearance, Document, ImageBlob, ImageObject, Node, NodeId, NodeKind, OpacityMask, PatternDef, RepeatKind, RepeatSpec, Symbol,
};
use vectorcraft_testkit::raster::{Image, render_artboard};

use super::{add, roundtrip};
use crate::{PdfOptions, PdfSettings, export_with_report};

fn filled(r: Rect, paint: Paint) -> Node {
    Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
}

/// A 40 × 40 document whose square is filled with "Tile", placed by `xf`. Its tile spans x = 33 to
/// 53 and holds what `art` makes, which is painted with "Stripe": red from x = 0 to 4 in every 10.
/// The canvas draws the tile at x = 0 with the stripes at x = 7 to 11 and 17 to 21.
fn striped(xf: Affine, art: Art) -> Document {
    let mut d = Document::new(40.0, 40.0);
    let mut stripe = PatternDef::new("Stripe", vec![Arc::new(filled(Rect::new(0.0, 0.0, 4.0, 10.0), Paint::solid(Color::rgb8(255, 0, 0))))]);
    stripe.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(stripe);
    let art = art(&mut d);
    let mut tile = PatternDef::new("Tile", vec![Arc::new(art)]);
    tile.tile = Rect::new(33.0, 0.0, 53.0, 20.0);
    d.patterns.push(tile);
    add(&mut d, filled(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::Pattern { pattern: "Tile".into(), xf }));
    d
}

/// The tile's art, painted with the stripes.
fn path(_: &mut Document) -> Node {
    filled(Rect::new(33.0, 0.0, 53.0, 20.0), pattern_paint("Stripe"))
}

/// The same art as an instance of a symbol.
fn instance(d: &mut Document) -> Node {
    let art = filled(Rect::new(0.0, 0.0, 20.0, 20.0), pattern_paint("Stripe"));
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((33.0, 0.0)) })
}

/// The same art as the one copy of a live Grid Repeat of a symbol's instance.
fn live(d: &mut Document) -> Node {
    let mut repeat = RepeatSpec::grid(vec![Arc::new(instance(d))], 0.0, 0.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
    (*rows, *cols) = (1, 1);
    Node::new(NodeId(0), NodeKind::Repeat(repeat))
}

/// The same art as the one copy a scatter brush places on a line.
fn brushed(d: &mut Document) -> Node {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let art = filled(Rect::new(0.0, 0.0, 20.0, 20.0), pattern_paint("Stripe"));
    vectorcraft_brush::store(d, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Stamp".into());
    Node::path(NodeId(0), shapes::line(Point::new(33.0, 10.0), Point::new(53.0, 10.0)), look)
}

type Art = fn(&mut Document) -> Node;
const ARTS: [(&str, Art); 4] = [("path", path), ("symbol", instance), ("live", live), ("brush", brushed)];

/// Is pixel (`x`, `y`) of `image` red? It is white otherwise.
fn red(image: &Image, x: u32, y: u32) -> bool {
    match image.over_white(x, y) {
        [250..=255, 0..=5, 0..=5] => true,
        [250..=255, 250..=255, 250..=255] => false,
        other => panic!("({x}, {y}) is {other:?}"),
    }
}

/// `image` shows the stripes of all four tiles where the canvas draws them.
fn assert_stripes(image: &Image, case: &str) {
    for (tx, ty) in [(0, 0), (20, 0), (0, 20), (20, 20)] {
        let row = [2, 5, 9, 13, 15, 18].map(|x| red(image, tx + x, ty + 5));
        assert_eq!(row, [false, false, true, false, false, true], "{case}, the tile at ({tx}, {ty})");
    }
}

#[test]
fn a_pattern_in_a_tile_away_from_the_origin_is_drawn_where_the_canvas_draws_it() {
    for (name, art) in ARTS {
        let d = striped(Affine::IDENTITY, art);
        assert_stripes(&render_artboard(&d), &format!("{name} on the canvas"));
        assert_stripes(&render_artboard(&roundtrip(&d)), &format!("{name} in the PDF"));
    }
}

/// A placement past the PDF number limits is written as the tiles that reach the shape, whose own
/// patterns are drawn in the tile's space too. It is a whole number of tiles, so the stripes are
/// where they are without it.
#[test]
fn a_pattern_in_tile_instances_is_drawn_in_its_tile() {
    for (name, art) in ARTS {
        let d = striped(Affine::translate((2e9, 0.0)), art);
        let report = crate::export_with_report(&d, &crate::PdfOptions::default()).unwrap();
        assert!(report.warnings.iter().any(|w| w.contains("written as their tiles")), "{name}: {:?}", report.warnings);
        assert_stripes(&render_artboard(&crate::import(&report.bytes).unwrap()), name);
    }
}

/// Pattern space's own coordinates don't limit what is drawn: art past the PDF number limits is
/// written near 0, with the patterns in it, as a tiling and as tile instances, in a tile that is
/// there too and in one that isn't.
#[test]
fn tile_art_far_from_the_origin_keeps_its_place_and_patterns() {
    // A whole number of tiles and stripes, so they are where they are without it.
    let far = Vec2::new(2e9, 0.0);
    for (name, art) in ARTS {
        for (xf, tile_far) in [(Affine::IDENTITY, true), (Affine::IDENTITY, false), (Affine::translate(far), true), (Affine::translate(far), false)] {
            let mut d = striped(xf, art);
            let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
            if tile_far {
                tile.tile = tile.tile + far;
            }
            for n in &mut tile.art {
                Arc::make_mut(n).transform(Affine::translate(far), false);
            }
            assert_stripes(&render_artboard(&roundtrip(&d)), &format!("{name}, placed by {xf:?}, its tile far: {tile_far}"));
        }
    }
}

/// Tile art that a PDF's numbers can't hold, by its placement or its own size, is left out, and the
/// export says so. A red square masked by it is left out too: the mask's white backdrop would show
/// what the art hides.
#[test]
fn tile_art_past_the_number_limits_is_reported_and_leaves_no_partial_mask() {
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    for (side, scale, reported) in [(0.004, 1e10, true), (4e9, 1e-8, true), (10.0, 4.0, false)] {
        let mut d = Document::new(40.0, 40.0);
        let tile = Rect::new(0.0, 0.0, side, side);
        let mut def = PatternDef::new("Tile", vec![Arc::new(filled(tile, Paint::solid(Color::WHITE)))]);
        def.tile = tile;
        d.patterns.push(def);
        let mut square = filled(page, Paint::solid(Color::rgb8(255, 0, 0)));
        let art = filled(page, Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(scale) });
        square.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        add(&mut d, square);
        let warnings = export_with_report(&d, &PdfOptions::default()).unwrap().warnings;
        assert_eq!(warnings.iter().any(|w| w.contains("beyond the PDF number limits")), reported, "{side} pt at {scale}: {warnings:?}");
        assert_eq!(red(&render_artboard(&roundtrip(&d)), 20, 20), !reported, "{side} pt at {scale}");
    }
}

/// A group in a tile loses art only when an object it draws is past the number limits: a hidden or
/// unpainted one doesn't count.
#[test]
fn only_drawn_members_of_a_group_in_a_tile_are_reported_past_the_number_limits() {
    let far = Rect::new(0.0, 0.0, 2e9, 4e8);
    let shown = filled(far, Paint::solid(Color::WHITE));
    let hidden = Node { visible: false, ..shown.clone() };
    for (member, reported) in [(shown, true), (hidden, false), (filled(far, Paint::None), false)] {
        let mut d = Document::new(40.0, 40.0);
        let tile = Rect::new(0.0, 0.0, 4e8, 4e8);
        let group = Node::group(NodeId(0), vec![Arc::new(member), Arc::new(filled(tile, Paint::solid(Color::WHITE)))]);
        let mut def = PatternDef::new("Tile", vec![Arc::new(group)]);
        def.tile = tile;
        d.patterns.push(def);
        // So small a scale is written as tile instances.
        add(&mut d, filled(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(1e-7) }));
        let warnings = export_with_report(&d, &PdfOptions::default()).unwrap().warnings;
        assert_eq!(warnings.iter().any(|w| w.contains("beyond the PDF number limits")), reported, "{warnings:?}");
    }
}

/// The Compression settings resample an image in a pattern written as tile instances for its size
/// under the pattern's transform: half an inch here, at 150 ppi.
#[test]
fn an_image_in_tile_instances_is_resampled_for_its_placed_size() {
    use image::ImageEncoder;
    let gray: Vec<u8> = (0..600u32 * 600).map(|i| ((i % 600 + i / 600) % 200) as u8).collect();
    let mut png = vec![];
    image::codecs::png::PngEncoder::new(&mut png).write_image(&gray, 600, 600, image::ExtendedColorType::L8).unwrap();
    let mut d = Document::new(36.0, 36.0);
    d.images.insert("pic".into(), ImageBlob::png(png));
    let xf = Affine::scale(72.0 / 600.0);
    let im = ImageObject { key: "pic".into(), width: 600, height: 600, xf, link: None, placement: Default::default(), pixels: None };
    let mut pic = PatternDef::new("Pic", vec![Arc::new(Node::new(NodeId(0), NodeKind::Image(Box::new(im))))]);
    pic.tile = Rect::new(0.0, 0.0, 72.0, 72.0);
    d.patterns.push(pic);
    // A placement past the PDF number limits, a whole number of 36 pt tiles away.
    let xf = Affine::translate((3.6e9, 0.0)) * Affine::scale(0.5);
    add(&mut d, filled(Rect::new(0.0, 0.0, 36.0, 36.0), Paint::Pattern { pattern: "Pic".into(), xf }));
    let mut settings: PdfSettings =
        serde_json::from_value(serde_json::json!({"compression": {"gray": {"downsample": "bicubic", "ppi": 150}}})).unwrap();
    settings.compression.compress_text = false;
    let out = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
    let text = String::from_utf8_lossy(&out);
    let widths: Vec<&str> = text.split("/Width ").skip(1).map(|t| t.split(|c: char| !c.is_ascii_digit()).next().unwrap()).collect();
    assert_eq!(widths, ["75"]);
}

/// A turned and scaled outer pattern turns and scales the pattern in its tile with it.
#[test]
fn a_turned_pattern_turns_the_pattern_in_its_tile() {
    // (x, y) in the pattern is (40 - 2y, 2x) on the page: the stripes run across it at y = 14 to 22
    // and 34 to 42.
    let turned = Affine::translate((40.0, 0.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(2.0);
    for (name, art) in ARTS {
        let d = striped(turned, art);
        for (how, image) in [("canvas", render_artboard(&d)), ("PDF", render_artboard(&roundtrip(&d)))] {
            let column = [5, 11, 18, 25, 31, 37].map(|y| red(&image, 10, y));
            assert_eq!(column, [false, false, true, false, false, true], "{name}: {how}");
        }
    }
}
