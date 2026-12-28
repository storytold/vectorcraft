//! Patterns inside the tiles of other patterns, drawn as the canvas draws them wherever in pattern
//! space the outer pattern's tile starts.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, Node, NodeId, NodeKind, PatternDef, RepeatKind, RepeatSpec, Symbol};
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

/// A 40 × 40 document whose square is filled with the first of `levels` patterns, placed by `xf`.
/// Each is painted with the next, and the last is red from x = 0 to 4 in every 10.
fn nested(levels: u32, xf: Affine) -> Document {
    let mut d = Document::new(40.0, 40.0);
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    for level in 1..=levels {
        let (art, side) = if level == levels {
            (filled(Rect::new(0.0, 0.0, 4.0, 10.0), Paint::solid(Color::rgb8(255, 0, 0))), 10.0)
        } else {
            (filled(page, pattern_paint(&format!("Level {}", level + 1))), 40.0)
        };
        let mut def = PatternDef::new(&format!("Level {level}"), vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, side, side);
        d.patterns.push(def);
    }
    add(&mut d, filled(page, Paint::Pattern { pattern: "Level 1".into(), xf }));
    d
}

/// The fifth pattern is painted in the color of its art, on the canvas and in the PDF, also where
/// the first is written as its tiles, and the export says so.
#[test]
fn a_pattern_nested_too_deep_is_one_color_on_the_canvas_and_in_the_pdf() {
    for (levels, between) in [(4, false), (5, true)] {
        for xf in [Affine::IDENTITY, Affine::translate((2e9, 0.0))] {
            let d = nested(levels, xf);
            let report = export_with_report(&d, &PdfOptions::default()).unwrap();
            for (name, image) in [("canvas", render_artboard(&d)), ("PDF", render_artboard(&crate::import(&report.bytes).unwrap()))] {
                assert_eq!(
                    [2, 7, 12, 17].map(|x| red(&image, x, 25)),
                    [true, between, true, between],
                    "{levels} levels in the {name}, placed by {xf:?}"
                );
            }
            let warned = report.warnings.iter().any(|w| w == vectorcraft_doc::pattern::NESTED_WARNING);
            assert_eq!(warned, levels == 5, "{levels} levels placed by {xf:?}: {:?}", report.warnings);
        }
    }
}

/// A pattern nested too deep that is itself painted with a pattern has no color to take. It is gray on
/// the canvas and in the PDF, and is left out of a plate, where gray is ink.
#[test]
fn a_pattern_nested_too_deep_without_a_color_is_gray_and_left_out_of_plates() {
    let mut d = nested(6, Affine::IDENTITY);
    let report = export_with_report(&d, &PdfOptions::default()).unwrap();
    for (name, image) in [("canvas", render_artboard(&d)), ("PDF", render_artboard(&crate::import(&report.bytes).unwrap()))] {
        assert!(image.over_white(20, 20).iter().all(|v| (126..=130).contains(v)), "{name}: {:?}", image.over_white(20, 20));
    }
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let plate = crate::print::plate_document(&d, &Default::default(), "Magenta");
    let report = export_with_report(&plate, &PdfOptions::default()).unwrap();
    assert!(report.warnings.iter().any(|w| w == vectorcraft_doc::pattern::NESTED_OFF_PLATE_WARNING), "{:?}", report.warnings);
    assert!(!red(&render_artboard(&crate::import(&report.bytes).unwrap()), 20, 20));
}

/// A hidden object of a tile's art is left out, as on the canvas, of a tiling and of tile instances.
#[test]
fn a_hidden_object_of_a_tile_is_not_drawn() {
    for xf in [Affine::IDENTITY, Affine::translate((2e9, 0.0))] {
        let mut d = striped(xf, path);
        let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
        let mut hidden = filled(tile.tile, Paint::solid(Color::rgb8(255, 0, 0)));
        hidden.visible = false;
        tile.art.push(Arc::new(hidden));
        assert_stripes(&render_artboard(&d), &format!("the canvas, placed by {xf:?}"));
        assert_stripes(&render_artboard(&roundtrip(&d)), &format!("the PDF, placed by {xf:?}"));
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

/// Tiles whose placement or own size is past a PDF's number limits are drawn already placed, so a
/// pattern that fits the page once placed is written.
#[test]
fn tiles_past_the_number_limits_are_drawn_already_placed() {
    for (side, scale) in [(0.004, 1e10), (4e9, 1e-8)] {
        let mut d = Document::new(40.0, 40.0);
        let tile = Rect::new(0.0, 0.0, side, side);
        let mut def = PatternDef::new("Tile", vec![Arc::new(filled(tile, Paint::solid(Color::rgb8(255, 0, 0))))]);
        def.tile = tile;
        d.patterns.push(def);
        add(&mut d, filled(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(scale) }));
        assert!(red(&render_artboard(&roundtrip(&d)), 20, 20), "{side} pt at {scale}");
    }
}

/// A stroke too wide for a PDF's numbers, as a pattern can enlarge one to, is left out with a warning.
#[test]
fn a_stroke_past_the_number_limits_is_left_out_with_a_warning() {
    let mut line = craft_geom::BezPath::new();
    line.move_to((0.0, 20.0));
    line.line_to((40.0, 20.0));
    for (width, left_out) in [(4.0, false), (4e9, true)] {
        let mut d = Document::new(40.0, 40.0);
        let look = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), width);
        add(&mut d, Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line), look));
        let warnings = export_with_report(&d, &PdfOptions::default()).unwrap().warnings;
        assert_eq!(warnings.iter().any(|w| w.contains("strokes that reach past PDF's number limits")), left_out, "{width}: {warnings:?}");
    }
}

/// The strokes of tiles drawn already placed take the scale of the pattern, as in other tiles. One
/// that stretches them gives them its mean scale, and the export warns of it.
#[test]
fn a_stroke_in_a_tile_drawn_already_placed_is_scaled_with_it() {
    let mut line = craft_geom::BezPath::new();
    line.move_to((2e9, 0.0));
    line.line_to((2e9, 4e9));
    let look = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 1e9);
    let mut d = Document::new(40.0, 40.0);
    let mut def = PatternDef::new("Tile", vec![Arc::new(Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&line), look))]);
    def.tile = Rect::new(0.0, 0.0, 4e9, 4e9);
    d.patterns.push(def);
    // The same with the line in the art of a symbol.
    let mut of_symbol = d.clone();
    let line = std::mem::replace(
        &mut of_symbol.patterns[0].art[0],
        Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY })),
    );
    of_symbol.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: line });
    for d in [d, of_symbol] {
        let written = |xf| {
            let mut d = d.clone();
            add(&mut d, filled(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::Pattern { pattern: "Tile".into(), xf }));
            let report = export_with_report(&d, &PdfOptions::default()).unwrap();
            (render_artboard(&crate::import(&report.bytes).unwrap()), report.warnings)
        };
        // The line is 10 pt wide on the page, down the middle of the tile.
        let (image, warnings) = written(Affine::scale(1e-8));
        assert_eq!([10, 17, 22, 30].map(|x| red(&image, x, 20)), [false, true, true, false]);
        assert!(!warnings.iter().any(|w| w.contains("even width")), "{warnings:?}");
        let (_, warnings) = written(Affine::scale_non_uniform(1e-8, 4e-8));
        assert!(warnings.iter().any(|w| w.contains("even width")), "{warnings:?}");
    }
}

/// Art that reaches past a PDF's number limits where it is stored, but not where one of the tiles in
/// a tiling pattern's cell puts it, is written there. So is art that shows within the limits, but
/// has control points, clipped members or mask art past them.
#[test]
fn oversized_art_that_a_tile_brings_within_the_limits_is_written_in_a_cell() {
    let look = || Paint::solid(Color::rgb8(255, 0, 0));
    // The tile to the right of the first spans x = -1e9 to 5e8 + 10, all of the cell.
    let wide = filled(Rect::new(-1.5e9, 0.0, 10.0, 20.0), look());
    // It reaches x = 8.25e8. The tile to the left of the first holds its control points.
    let mut arc = craft_geom::BezPath::new();
    arc.move_to((0.0, 0.0));
    arc.curve_to((1.1e9, 0.0), (1.1e9, 20.0), (0.0, 20.0));
    arc.close_path();
    let curve = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&arc), Appearance::basic(look(), Paint::None, 0.0));
    // The tile to the right of the first shows it from x = 0 to 1e8.
    let (shown, past) = (Rect::new(-5e8, 0.0, -4e8, 20.0), Rect::new(-1.45e9, 0.0, 10.0, 20.0));
    let children = vec![Arc::new(filled(shown, Paint::None)), Arc::new(filled(past, look()))];
    let clipped = Node::new(NodeId(0), NodeKind::Group { children, clip: true });
    // So does this one, whose mask hides nothing of it.
    let mut masked = filled(shown, look());
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(filled(past, Paint::solid(Color::WHITE)), true)));
    for (name, art, width, shows) in [
        ("wide", wide, 5e8, [true, true]),
        ("curve", curve, 2e8, [true, true]),
        ("clipped", clipped, 5e8, [true, false]),
        ("masked", masked, 5e8, [true, false]),
    ] {
        let mut d = Document::new(40.0, 40.0);
        let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, width, 20.0);
        d.patterns.push(def);
        let xf = Affine::scale_non_uniform(1e-7, 1.0);
        add(&mut d, filled(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::Pattern { pattern: "Tile".into(), xf }));
        let report = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert!(!report.warnings.iter().any(|w| w.contains("written as their tiles")), "{name}: {:?}", report.warnings);
        let image = render_artboard(&crate::import(&report.bytes).unwrap());
        assert_eq!([5, 15].map(|x| red(&image, x, 10)), shows, "{name}");
    }
}

/// One object of a tile that is past the number limits where it is stored shows where a tile brings
/// it within them. The patterns beside it stay in place, also in a group with it, which is drawn
/// already placed as a whole.
#[test]
fn oversized_art_in_a_tile_leaves_the_patterns_beside_it_in_place() {
    for (name, art) in ARTS {
        for grouped in [false, true] {
            // Four tiles away, which is past the number limits for a tiling pattern's placement.
            let mut d = striped(Affine::translate((2e9, 0.0)), art);
            let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
            tile.tile = Rect::new(33.0, 0.0, 33.0 + 5e8, 20.0);
            // It lies over the stripes' lowest quarter, and the next tile's reaches here.
            tile.art.push(Arc::new(filled(Rect::new(33.0 - 1.4e9, 15.0, 63.0, 20.0), Paint::solid(Color::rgb8(255, 0, 0)))));
            if grouped {
                tile.art = vec![Arc::new(Node::group(NodeId(0), std::mem::take(&mut tile.art)))];
            }
            let image = render_artboard(&roundtrip(&d));
            let row = [2, 5, 9, 13, 15, 18, 30].map(|x| red(&image, x, 5));
            assert_eq!(row, [false, false, true, false, false, true, false], "{name}, grouped: {grouped}");
            assert!(red(&image, 5, 17) && red(&image, 35, 17), "{name}, grouped: {grouped}: the oversized art");
        }
    }
}

/// PDF 1.4 files hold no fractions past 32,767: a tile that far from pattern space's origin is
/// written near 0, with the pattern in it, so the file can be made. Farther still, the numbers of
/// the inner pattern's placement keep it in place too.
#[test]
fn a_tile_far_from_the_origin_is_written_in_pdf_1_4() {
    // The tile starts 0.5 pt into a stripe, which spans x = -0.5 to 3.5 in every 10.
    for x in [40_000.5, 100_000_010.5] {
        let mut d = striped(Affine::IDENTITY, |_| filled(Rect::ZERO, Paint::None));
        let tile = Rect::new(x, 0.0, x + 20.0, 20.0);
        let def = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
        (def.tile, def.art) = (tile, vec![Arc::new(filled(tile, pattern_paint("Stripe")))]);
        let settings = PdfSettings { compatibility: crate::Compatibility::Pdf14, ..PdfSettings::default() };
        let report = export_with_report(&d, &PdfOptions { settings, ..PdfOptions::default() }).unwrap();
        let image = render_artboard(&crate::import(&report.bytes).unwrap());
        assert_eq!([1, 5, 8, 11, 15, 22].map(|px| red(&image, px, 5)), [true, false, false, true, false, true], "tile at {x}");
    }
}

/// A symbol's art stored far from the symbol's origin, which its instance brings back into the
/// tile, is drawn about its own place, not the instance's origin.
#[test]
fn a_symbol_with_far_art_in_a_tile_is_drawn_where_its_art_is() {
    for far in [1e7, 2e9] {
        let mut d = Document::new(40.0, 40.0);
        let art = filled(Rect::new(far, 0.0, far + 20.0, 20.0), Paint::solid(Color::rgb8(255, 0, 0)));
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((-far, 0.0)) });
        let mut def = PatternDef::new("Tile", vec![Arc::new(instance)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(def);
        add(&mut d, filled(Rect::new(0.0, 0.0, 40.0, 40.0), pattern_paint("Tile")));
        assert!(red(&render_artboard(&roundtrip(&d)), 10, 10), "art at {far}");
    }
}

/// An image of 600 × 600 gray pixels, one inch large, whose file `d` takes as "pic".
fn gray_inch(d: &mut Document) -> Node {
    use image::ImageEncoder;
    let gray: Vec<u8> = (0..600u32 * 600).map(|i| ((i % 600 + i / 600) % 200) as u8).collect();
    let mut png = vec![];
    image::codecs::png::PngEncoder::new(&mut png).write_image(&gray, 600, 600, image::ExtendedColorType::L8).unwrap();
    d.images.insert("pic".into(), ImageBlob::png(png));
    let xf = Affine::scale(72.0 / 600.0);
    let im = ImageObject { key: "pic".into(), width: 600, height: 600, xf, link: None, placement: Default::default(), pixels: None };
    Node::new(NodeId(0), NodeKind::Image(Box::new(im)))
}

/// The widths in pixels of the images in the PDF of `d` with gray images resampled to 150 ppi.
fn widths_at_150_ppi(d: &Document) -> Vec<String> {
    let mut settings: PdfSettings =
        serde_json::from_value(serde_json::json!({"compression": {"gray": {"downsample": "bicubic", "ppi": 150}}})).unwrap();
    settings.compression.compress_text = false;
    let out = export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
    let text = String::from_utf8_lossy(&out);
    text.split("/Width ").skip(1).map(|t| t.chars().take_while(char::is_ascii_digit).collect()).collect()
}

/// The Compression settings resample an image in a pattern for its size under the pattern's transform,
/// written as a tiling pattern or as tile instances: half an inch here, at 150 ppi.
#[test]
fn an_image_in_a_tile_is_resampled_for_its_placed_size() {
    // The second placement is past the PDF number limits, a whole number of 36 pt tiles away.
    for x in [0.0, 3.6e9] {
        let mut d = Document::new(36.0, 36.0);
        let image = gray_inch(&mut d);
        let mut pic = PatternDef::new("Pic", vec![Arc::new(image)]);
        pic.tile = Rect::new(0.0, 0.0, 72.0, 72.0);
        d.patterns.push(pic);
        let xf = Affine::translate((x, 0.0)) * Affine::scale(0.5);
        add(&mut d, filled(Rect::new(0.0, 0.0, 36.0, 36.0), Paint::Pattern { pattern: "Pic".into(), xf }));
        assert_eq!(widths_at_150_ppi(&d), ["75"], "placed at x = {x}");
    }
}

/// They resample an image in a linked file for its size in the frame the file is placed in: half an
/// inch here, on the page and in a tile that is drawn twice as large.
#[test]
fn an_image_in_a_linked_file_is_resampled_for_its_placed_size() {
    use vectorcraft_doc::{LinkInfo, PlacedDocument, placed_document};
    let page = Rect::new(0.0, 0.0, 36.0, 36.0);
    let cases = [("scaled-file", 36.0, 1.0, 0.0), ("scaled-file-in-a-cell", 18.0, 2.0, 0.0), ("scaled-file-in-a-tile", 18.0, 2.0, 3.6e9)];
    for (key, side, scale, x) in cases {
        let mut source = Document::new(72.0, 72.0);
        let art = Node::group(NodeId(0), vec![Arc::new(gray_inch(&mut source))]);
        let placed = PlacedDocument {
            link: LinkInfo::new("/art/placed.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: placed_document::PageBox::Crop,
            width: side,
            height: side,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![]);
        placed_document::prime(&placed, blob.bytes.clone(), (source, art, Rect::new(0.0, 0.0, 72.0, 72.0)));
        let mut d = Document::new(36.0, 36.0);
        d.images.insert(placed.key.clone(), blob);
        let file = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed)));
        if scale == 1.0 {
            add(&mut d, file);
        } else {
            let mut def = PatternDef::new("File", vec![Arc::new(file)]);
            def.tile = Rect::new(0.0, 0.0, side, side);
            d.patterns.push(def);
            // A tiling pattern, or tile instances where the placement is past the PDF number limits.
            let xf = Affine::translate((x, 0.0)) * Affine::scale(scale);
            add(&mut d, filled(page, Paint::Pattern { pattern: "File".into(), xf }));
        }
        assert_eq!(widths_at_150_ppi(&d), ["75"], "{key}");
    }
}

/// A 40 × 40 document filled with a pattern of `art` in a tile that is 40 pt large on the page at
/// `scale`, placed past the PDF number limits, so it is written as tile instances.
fn in_an_instance(mut d: Document, art: Node, scale: f64) -> Document {
    let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 40.0 / scale, 40.0 / scale);
    d.patterns.push(def);
    // A whole number of tiles away.
    let xf = Affine::translate((4e9, 0.0)) * Affine::scale(scale);
    add(&mut d, filled(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::Pattern { pattern: "Tile".into(), xf }));
    d
}

/// A small stroke with a width profile is written as its outline, which is as round on the page
/// that tile instances enlarge it on as any other.
#[test]
fn a_stroke_in_enlarged_tile_instances_is_outlined_for_the_page() {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 0.01);
    look.stroke_mut().unwrap().profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    let circle = Node::path(NodeId(0), shapes::ellipse(Rect::new(0.02, 0.02, 0.06, 0.06)), look);
    let back = roundtrip(&in_an_instance(Document::new(40.0, 40.0), circle, 500.0));
    // The ring is 5 pt wide round a circle of 10 pt in the middle of each 40 pt tile.
    let (mut inner, mut outer) = (0, 0);
    back.walk(|n| {
        let red = n.appearance.fill_paint().color().is_some_and(|c| c.to_rgba8(1.0) == [255, 0, 0, 255]);
        let Some(path) = n.path_data().filter(|_| red) else { return };
        for seg in path.to_bezpath().segments() {
            for i in 0..8 {
                let p = kurbo::ParamCurve::eval(&seg, f64::from(i) / 8.0);
                let r = (p.x.rem_euclid(40.0) - 20.0).hypot(p.y.rem_euclid(40.0) - 20.0);
                let (edge, count) = if r < 10.0 { (7.5, &mut inner) } else { (12.5, &mut outer) };
                assert!((r - edge).abs() < 0.1, "{r} pt from the middle");
                *count += 1;
            }
        }
    });
    assert!(inner > 0 && outer > 0, "{inner} and {outer} points");
}

/// The pieces of a distorted image in tile instances overlap by as much on the page as those of an
/// image placed directly, however much the instances enlarge it.
#[test]
fn a_distorted_image_in_enlarged_tile_instances_is_cut_for_the_page() {
    use image::ImageEncoder;
    let mut png = vec![];
    image::codecs::png::PngEncoder::new(&mut png).write_image(&[90; 100 * 100], 100, 100, image::ExtendedColorType::L8).unwrap();
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("pic".into(), ImageBlob::png(png));
    let xf = Affine::scale(0.02);
    let im = ImageObject { key: "pic".into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
    let mut pic = Node::new(NodeId(0), NodeKind::Image(Box::new(im)));
    pic.set_image_corners([(1.6, 1.0), (2.4, 1.0), (3.5, 3.0), (0.5, 3.0)].map(|(x, y)| Point::new(x, y))).unwrap();
    let back = roundtrip(&in_an_instance(d, pic, 10.0));
    // How far the clips of the pieces reach past the image's top edge, at y = 10.
    let mut past = f64::NEG_INFINITY;
    back.walk(|n| {
        if let NodeKind::Group { children, clip: true } = &n.kind
            && let Some(b) = children.first().and_then(|c| c.path_data()).and_then(|p| p.bounds())
            && b.width() < 39.0
            && b.x0 >= 0.0
            && b.x1 <= 40.0
        {
            past = past.max(10.0 - b.y0);
        }
    });
    assert!(past > 0.0 && past < 2.0, "{past} pt");
}

/// A pattern whose tile holds an instance of a symbol shows the symbol's art in every fill: in one
/// inside that symbol's own art, and in one outside it that is written later as a tiling or as tiles.
#[test]
fn a_pattern_in_a_symbols_art_shows_that_symbol_in_its_tile() {
    // The symbol is a red square from x = 0 to 10 and one from 20 to 30 that the pattern fills. The
    // tile, 40 pt wide, holds the symbol moved 20 pt to the right: its red square is where the
    // pattern's square is, and that square's own fill is in the next tile, from x = 0 to 10. The
    // symbol also holds an instance of itself after the filled square, which draws nothing.
    let mut d = Document::new(40.0, 40.0);
    let instance = |x: f64| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::translate((x, 0.0)) });
    let solid = filled(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb8(255, 0, 0)));
    let patterned = |y: f64, xf| filled(Rect::new(20.0, y, 30.0, y + 10.0), Paint::Pattern { pattern: "Tile".into(), xf });
    let art = Node::group(NodeId(0), vec![Arc::new(solid), Arc::new(patterned(0.0, Affine::IDENTITY)), Arc::new(instance(10.0))]);
    d.symbols = vec![Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(art) }];
    let mut tile = PatternDef::new("Tile", vec![Arc::new(instance(20.0))]);
    tile.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
    d.patterns.push(tile);
    add(&mut d, instance(0.0));
    // The second placement shifts by a whole number of tiles and exceeds the PDF number limits.
    for xf in [Affine::IDENTITY, Affine::translate((2e9, 0.0))] {
        let mut d = d.clone();
        add(&mut d, patterned(20.0, xf));
        let out = vectorcraft_testkit::with_stack(8 << 20, || {
            let report = export_with_report(&d, &PdfOptions::default()).unwrap();
            if xf != Affine::IDENTITY {
                assert!(report.warnings.iter().any(|w| w.contains("written as their tiles")), "{:?}", report.warnings);
            }
            crate::import(&report.bytes).unwrap()
        });
        let image = render_artboard(&out);
        assert!(red(&image, 5, 5), "the symbol's own square, with the outer fill placed by {xf:?}");
        assert!(red(&image, 25, 5), "the fill in the symbol's art, with the outer fill placed by {xf:?}");
        assert!(red(&image, 25, 25), "the fill outside it, placed by {xf:?}");
        assert!(!red(&image, 15, 5), "between the squares, with the outer fill placed by {xf:?}");
    }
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
