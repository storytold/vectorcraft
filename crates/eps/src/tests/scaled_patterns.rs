//! The strokes in the tiles of a scaled pattern: EPS and legacy `.ai` files draw them at the
//! pattern's scale, as the canvas does.

use vectorcraft_brush::{Brush, BrushKind, Calligraphic};
use vectorcraft_doc::{NodeId, PatternDef, Symbol};
use vectorcraft_testkit::raster::{Image, render_artboard};

use super::*;

/// What makes the art of a 10 × 10 pt tile.
type Art = fn(&mut Document) -> Node;

/// A tile's vertical line in the middle of its 10 pt.
fn line() -> PathData {
    shapes::line(Point::new(5.0, 0.0), Point::new(5.0, 10.0))
}

fn red() -> Paint {
    Paint::solid(Color::rgb8(255, 0, 0))
}

/// The line 2 pt wide in red.
fn stroked(_: &mut Document) -> Node {
    Node::path(NodeId(0), line(), Appearance::basic(Paint::None, red(), 2.0))
}

/// The same line in an instance of a symbol.
fn instance(d: &mut Document) -> Node {
    let art = stroked(d);
    d.symbols.push(Symbol { dynamic: false, name: "Line".into(), art: Arc::new(art) });
    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY })
}

/// The same line as a round 2 pt brush paints it.
fn brushed(d: &mut Document) -> Node {
    let nib = Calligraphic { size: 2.0, ..Default::default() };
    vectorcraft_brush::store(d, &[Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(nib) }]);
    let mut n = stroked(d);
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.width, stroke.brush) = (1.0, Some("Nib".into()));
    n
}

/// A square filled with "Lines" at half its size: the art of a tile twice as large.
fn nested(d: &mut Document) -> Node {
    let art = stroked(d);
    define(d, "Lines", art);
    let paint = Paint::Pattern { pattern: "Lines".into(), xf: Affine::scale(0.5) };
    Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0))
}

fn define(d: &mut Document, name: &str, art: Node) {
    let mut def = PatternDef::new(name, vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(def);
}

/// An 80 × 80 document filled with a pattern of `art` in a 10 pt tile, painted through `xf`.
fn tiled(art: Art, xf: Affine) -> Document {
    let mut d = Document::new(80.0, 80.0);
    let art = art(&mut d);
    define(&mut d, "Tile", art);
    let layer = d.layers[0].id;
    let paint = Paint::Pattern { pattern: "Tile".into(), xf };
    let square = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), paint, Paint::None, 0.0);
    d.insert(Some(layer), usize::MAX, square).unwrap();
    d
}

fn eps(d: &Document) -> Document {
    crate::import(&export(d, &opts(d), None, None).unwrap().bytes).unwrap().document
}

fn legacy(d: &Document) -> Document {
    let options = LegacyAiOptions { title: "Sample".into(), created: Some(0), ..Default::default() };
    crate::import(&export_legacy_ai(d, &options).unwrap().bytes).unwrap().document
}

/// Is pixel (`x`, `y`) red (`true`) or white?
fn is_red(image: &Image, x: u32, y: u32, case: &str) -> bool {
    match image.over_white(x, y) {
        [230..=255, 0..=25, 0..=25] => true,
        [230..=255, 230..=255, 230..=255] => false,
        other => panic!("{case}: ({x}, {y}) is {other:?}"),
    }
}

/// `d` shows red lines from x = 16 to 24 and 56 to 64: 2 pt wide at x = 5 in a tile drawn four
/// times as wide.
fn assert_wide_lines(d: &Document, case: &str) {
    let image = render_artboard(d);
    for x in [0, 40] {
        let row = [13, 17, 22, 26].map(|at| is_red(&image, x + at, 25, case));
        assert_eq!(row, [false, true, true, false], "{case}, the tile at x = {x}");
    }
}

#[test]
fn an_eps_draws_the_strokes_of_a_scaled_pattern_as_wide_as_the_canvas_does() {
    let stretched = Affine::scale_non_uniform(4.0, 1.0);
    let cases: [(&str, Art, Affine); 5] = [
        ("a stroke", stroked, Affine::scale(4.0)),
        ("a symbol", instance, Affine::scale(4.0)),
        ("a brush", brushed, Affine::scale(4.0)),
        ("a stretched brush", brushed, stretched),
        ("a pattern in a pattern", nested, Affine::scale(8.0)),
    ];
    for (name, art, xf) in cases {
        let d = tiled(art, xf);
        assert_wide_lines(&d, &format!("{name} on the canvas"));
        assert_wide_lines(&eps(&d), &format!("{name} in the EPS"));
    }
}

/// The format has no brushes, and no line that is wider in one direction than in another: such a
/// stroke is written as its outline.
#[test]
fn a_legacy_file_draws_the_strokes_of_a_scaled_pattern_as_wide_as_the_canvas_does() {
    let stretched = Affine::scale_non_uniform(4.0, 1.0);
    let cases: [(&str, Art, Affine); 4] = [
        ("a stroke", stroked, Affine::scale(4.0)),
        ("a symbol", instance, Affine::scale(4.0)),
        ("a stretched stroke", stroked, stretched),
        ("a pattern in a pattern", nested, Affine::scale(8.0)),
    ];
    for (name, art, xf) in cases {
        let d = tiled(art, xf);
        assert_wide_lines(&d, &format!("{name} on the canvas"));
        assert_wide_lines(&legacy(&d), &format!("{name} in the file"));
    }
}

/// Dashes of 3 pt with gaps of 2 pt are 12 and 8 pt long in a tile drawn four times as large.
#[test]
fn the_dashes_of_a_scaled_pattern_scale_with_it() {
    let dashed = |d: &mut Document| {
        let mut n = stroked(d);
        n.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![3.0, 2.0], offset: 0.0, align_corners: false });
        n
    };
    let d = tiled(dashed, Affine::scale(4.0));
    for (name, d) in [("the canvas", d.clone()), ("the EPS", eps(&d)), ("the legacy file", legacy(&d))] {
        let image = render_artboard(&d);
        let column = [3, 9, 14, 17, 23, 29, 34, 37].map(|y| is_red(&image, 20, y, name));
        assert_eq!(column, [true, true, false, false, true, true, false, false], "{name}");
    }
}

/// Type drawn at twice its size and written as outlines strokes them with dashes twice as long, as
/// its strokes are twice as wide.
#[test]
fn the_dashes_of_enlarged_type_scale_with_its_outlines() {
    let mut style = vectorcraft_doc::CharStyle { size: 18.0, stroke: red(), stroke_width: 1.0, ..Default::default() };
    style.stroke_dash = Some(Dash { pattern: vec![3.0, 2.0], offset: 1.0, align_corners: false });
    let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "I", style);
    t.xf = Affine::translate((10.0, 60.0)) * Affine::scale(2.0);
    let mut d = Document::new(80.0, 80.0);
    let layer = d.layers[0].id;
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(Some(layer), usize::MAX, n).unwrap();
    let options = LegacyAiOptions { outline_text: true, ..Default::default() };
    let back = crate::import(&export_legacy_ai(&d, &options).unwrap().bytes).unwrap().document;
    let mut strokes = vec![];
    back.walk(|n| strokes.extend(n.appearance.stroke().map(|s| (s.width, s.dash.clone()))));
    let scaled = Dash { pattern: vec![6.0, 4.0], offset: 2.0, align_corners: false };
    assert_eq!(strokes, [(2.0, Some(scaled))]);
}

/// The left half of a tile filled with a pattern that needs too many tiles of its own is red, the
/// color of that pattern's art, over the size the tile is drawn at.
#[test]
fn a_dense_pattern_in_a_scaled_tile_is_written_as_one_color() {
    let art = |d: &mut Document| {
        let dot = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(red(), Paint::None, 0.0));
        define(d, "Dots", dot);
        let dense = Paint::Pattern { pattern: "Dots".into(), xf: Affine::scale(1e-3) };
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 10.0)), Appearance::basic(dense, Paint::None, 0.0))
    };
    // The canvas draws the pattern's tiles, not the color that stands in for them.
    let d = tiled(art, Affine::scale(4.0));
    let (eps_file, ai_file) = (export(&d, &opts(&d), None, None).unwrap(), export_legacy_ai(&d, &LegacyAiOptions::default()).unwrap());
    for (name, bytes, warnings) in [("the EPS", eps_file.bytes, eps_file.warnings), ("the legacy file", ai_file.bytes, ai_file.warnings)] {
        assert!(warnings.iter().any(|w| w == crate::scene::PATTERN_TILES), "{name}: {warnings:?}");
        let image = render_artboard(&crate::import(&bytes).unwrap().document);
        let row = [3, 17, 23, 37, 43, 57, 63, 77].map(|x| is_red(&image, x, 25, name));
        assert_eq!(row, [true, true, false, false, true, true, false, false], "{name}");
    }
}

/// Fills, strokes and characters in a scaled tile: with a missing pattern they are gray on a
/// composite page and left out of a plate, and with a pattern that needs too many tiles they take
/// its art's color on both. The square beside them is drawn at the tile's scale each time.
#[test]
fn missing_and_dense_patterns_in_a_scaled_tile_are_told_apart_on_plates() {
    let looks: [fn(Paint) -> Node; 3] = [
        |p| Node::path(NodeId(0), shapes::rectangle(Rect::new(4.0, 1.0, 9.0, 9.0)), Appearance::basic(p, Paint::None, 0.0)),
        |p| Node::path(NodeId(0), shapes::rectangle(Rect::new(5.0, 2.0, 8.0, 8.0)), Appearance::basic(Paint::None, p, 1.0)),
        |p| {
            let style = vectorcraft_doc::CharStyle { size: 8.0, fill: p, ..Default::default() };
            Node::new(NodeId(0), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(Point::new(4.0, 8.0), "H", style))))
        },
    ];
    for (i, look) in looks.into_iter().enumerate() {
        for missing in [true, false] {
            let mut d = Document::new(80.0, 80.0);
            let dot = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(red(), Paint::None, 0.0));
            define(&mut d, "Dots", dot);
            let name = if missing { "gone" } else { "Dots" };
            let item = look(Paint::Pattern { pattern: name.into(), xf: Affine::scale(1e-4) });
            let blue = Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0);
            let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 10.0)), blue);
            define(&mut d, "Tile", Node::group(NodeId(0), vec![Arc::new(square), Arc::new(item)]));
            let layer = d.layers[0].id;
            let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(4.0) };
            let page = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), paint, Paint::None, 0.0);
            d.insert(Some(layer), usize::MAX, page).unwrap();
            for plate in [false, true] {
                let case = format!("item {i}, missing: {missing}, plate: {plate}");
                let out = crate::scene::Scene::new(&d, &opts(&d)).on_plate(plate).run();
                assert!(out.body.contains("[4 0 0 4 ") && out.body.contains("0 0 1 rg"), "{case}: {}", out.body);
                assert_eq!(out.body.contains("0.5 g\n"), missing && !plate, "{case}: {}", out.body);
                assert_eq!(out.body.contains("1 0 0 rg"), !missing, "{case}: {}", out.body);
                let warned = |text: &str| out.warnings.iter().any(|w| w.contains(text));
                let got = [warned(crate::scene::MISSING_PATTERN_OFF_PLATE), warned("mid-grey"), warned(crate::scene::PATTERN_TILES)];
                assert_eq!(got, [missing && plate, missing && !plate, !missing], "{case}: {:?}", out.warnings);
            }
        }
    }
}

/// A stroke outside two crossing bars leaves the crossing clear in a tile drawn four times as large,
/// as on the canvas.
#[test]
fn an_outside_stroke_in_a_scaled_tile_stays_off_where_the_shape_crosses_itself() {
    let art = |_: &mut Document| {
        let mut cross = shapes::rectangle(Rect::new(1.0, 4.0, 9.0, 6.0));
        cross.subpaths.extend(shapes::rectangle(Rect::new(4.0, 1.0, 6.0, 9.0)).subpaths);
        let mut look = Appearance::basic(Paint::solid(Color::WHITE), red(), 1.0);
        look.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Outside;
        Node::path(NodeId(0), cross, look)
    };
    let d = tiled(art, Affine::scale(4.0));
    for (name, d) in [("the canvas", d.clone()), ("the EPS", eps(&d)), ("the legacy file", legacy(&d))] {
        let image = render_artboard(&d);
        // The left end of a bar with its stroke from x = 0 to 4, the bar, the crossing, and the
        // stroke along the other bar.
        let at = [(2, 20), (10, 20), (20, 20), (13, 10)].map(|(x, y)| is_red(&image, x, y, name));
        assert_eq!(at, [true, false, false, true], "{name}");
    }
}

/// The clip outside bars too thin to unite at their own size leaves out their crossing when it is
/// drawn large enough to show them.
#[test]
fn the_clip_outside_a_shape_is_as_fine_as_its_size_on_the_page() {
    use kurbo::Shape;
    let mut cross = Rect::new(0.0, 499.998, 1000.0, 500.002).to_path(0.1);
    cross.extend(Rect::new(499.998, 0.0, 500.002, 1000.0).to_path(0.1));
    let frame = Rect::new(-1.0, -1.0, 1001.0, 1001.0);
    let (clip, exact) = vectorcraft_effects::stroke::outside_clip(&cross, craft_geom::FillRule::NonZero, frame, 100.0);
    assert!(exact, "the bars are united");
    // By the even-odd rule.
    let open = |x: f64, y: f64| clip.winding(Point::new(x, y)) % 2 != 0;
    assert!(!open(500.0, 500.0) && !open(200.0, 500.0), "the crossing and a bar");
    assert!(open(200.0, 200.0), "beside them");
}

/// The clip outside parts too thin to unite at their own size is exact in the file when a pattern or
/// the type's transform enlarges them.
#[test]
fn a_file_clips_outside_enlarged_art_as_finely_as_it_shows() {
    use vectorcraft_doc::{CharStyle, StrokeAlign, TextObject};
    let inexact = |mut d: Document, n: Node| {
        d.insert(d.default_layer(), 0, n).unwrap();
        let warnings = export(&d, &opts(&d), None, None).unwrap().warnings;
        warnings.iter().any(|w| w == vectorcraft_effects::stroke::OUTSIDE_CLIP_INEXACT)
    };
    for (scale, want) in [(1.0, true), (100.0, false)] {
        // Bars that cross in the middle of a 100 pt tile.
        let mut cross = shapes::rectangle(Rect::new(0.0, 49.9998, 100.0, 50.0002));
        cross.subpaths.extend(shapes::rectangle(Rect::new(49.9998, 0.0, 50.0002, 100.0)).subpaths);
        let mut look = Appearance::basic(Paint::None, red(), 0.01);
        look.stroke_mut().unwrap().align = StrokeAlign::Outside;
        let mut d = Document::new(80.0, 80.0);
        define(&mut d, "Tile", Node::path(NodeId(0), cross, look));
        d.patterns[0].tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        let xf = Affine::translate((40.0, 40.0)) * Affine::scale(scale) * Affine::translate((-50.0, -50.0));
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0));
        let square = path(&mut d, square, Paint::Pattern { pattern: "Tile".into(), xf }, Paint::None, 0.0);
        assert_eq!(inexact(d, square), want, "a tile drawn {scale} times as large");
    }
    for (scale, want) in [(1.0, true), (200.0, false)] {
        // A strikethrough 0.0005 pt thick crosses two letters 100 pt apart.
        let style = CharStyle {
            size: 0.01,
            tracking: 1e7,
            strikethrough: true,
            stroke: red(),
            stroke_width: 0.001,
            stroke_align: StrokeAlign::Outside,
            ..Default::default()
        };
        let mut t = TextObject::point(Point::new(60.0, 150.0), "II", style);
        t.xf *= Affine::scale(scale);
        let mut d = Document::new(200.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        assert_eq!(inexact(d, n), want, "type drawn {scale} times as large");
    }
}

/// A freeform gradient in a tile has the pixels its size on the page asks for, across and down:
/// a 10 pt square is placed 40 × 2.5 pt large at 72 ppi.
#[test]
fn a_freeform_gradient_in_a_stretched_tile_keeps_the_resolution_of_the_page() {
    let art = |d: &mut Document| freeform_square(d, 0.0, 0.0, 10.0, Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
    let d = tiled(art, Affine::scale_non_uniform(4.0, 0.25));
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("/Width 40 /Height 3 "), "{page}");
}

/// The same for type: its own scale counts too. A "W" of 1 pt drawn 100 times as large, in a tile
/// drawn at a tenth of its size, is about 10 pt wide on the page.
#[test]
fn a_freeform_gradient_on_scaled_type_in_a_tile_keeps_the_resolution_of_the_page() {
    let fill = freeform(&[(0.2, -0.3, Color::rgb8(255, 0, 0)), (0.8, -0.3, Color::rgb8(0, 0, 255))]);
    let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "W", vectorcraft_doc::CharStyle { size: 1.0, fill, ..Default::default() });
    t.xf = Affine::translate((0.0, 100.0)) * Affine::scale(100.0);
    let mut d = tiled(stroked, Affine::scale(0.1));
    let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
    (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 200.0, 200.0), vec![Arc::new(Node::new(NodeId(0), NodeKind::Text(Box::new(t))))]);
    let page = page_of(&d, &opts(&d));
    let width = page.split("/Width ").nth(1).and_then(|rest| rest.split(' ').next()?.parse::<u32>().ok()).unwrap();
    assert!((5..=20).contains(&width), "{width} pixels across: {page}");
}

/// Type whose own scale is tiny is written, with the digits of that scale, in a tile that enlarges it
/// to about 20 pt on the page.
#[test]
fn type_with_a_tiny_scale_in_an_enlarged_tile_is_written() {
    let style = vectorcraft_doc::CharStyle { size: 1000.0, fill: red(), ..Default::default() };
    let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "I", style);
    t.xf = Affine::translate((3e-4, 8e-4)) * Affine::scale(5.432e-7);
    let mut d = tiled(stroked, Affine::scale(4e4));
    let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
    (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 1e-3, 1e-3), vec![Arc::new(Node::new(NodeId(0), NodeKind::Text(Box::new(t))))]);
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("[0.0000005432 0 0 0.0000005432 0.0003 0.0008] cm"), "{page}");
}

/// A linear gradient's bands lean with the tile that is stretched: its vector stays across them.
#[test]
fn a_legacy_file_keeps_the_bands_of_a_gradient_in_a_stretched_tile() {
    let art = |_: &mut Document| {
        let stops = vec![GradientStop::new(0.0, Color::rgb8(0, 0, 0)), GradientStop::new(1.0, Color::rgb8(255, 255, 255))];
        let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
        g.geom = Some(vectorcraft_color::GradientGeom { start: Point::ZERO, end: Point::new(10.0, 10.0), aspect: 1.0, focal: None });
        let look = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0);
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
    };
    let d = tiled(art, Affine::scale_non_uniform(4.0, 1.0));
    let (canvas, file) = (render_artboard(&d), render_artboard(&legacy(&d)));
    // The corners that the band through the middle of the tile joins, and the two it lies between.
    for (x, y) in [(35, 1), (5, 8), (3, 1), (36, 8)] {
        let ([want, ..], [got, ..]) = (canvas.over_white(x, y), file.over_white(x, y));
        assert!(want.abs_diff(got) <= 16, "({x}, {y}): {got}, on the canvas {want}");
    }
}

/// Art in a tile of 0.01 pt, drawn 4,000 times as large, keeps its place and its size on the page:
/// its lines, its stroke and the ends of its gradient.
#[test]
fn tiny_art_in_an_enlarged_tile_keeps_its_place_on_the_page() {
    let mut d = tiled(stroked, Affine::scale(4000.0));
    let shrink = Affine::scale(1e-3);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.geom = Some(vectorcraft_color::GradientGeom { start: Point::ZERO, end: Point::new(0.001_23, 0.0), aspect: 1.0, focal: None });
    let ramp = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(0.0, 0.0, 0.001_23, 0.01)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    let mut line = stroked(&mut Document::new(1.0, 1.0));
    line.transform(shrink, true);
    line.appearance.stroke_mut().unwrap().width = 0.002;
    let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
    (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 0.01, 0.01), vec![Arc::new(ramp), Arc::new(line)]);
    let page = page_of(&d, &opts(&d));
    for text in ["[4000 0 0 4000 ", "0.005 0 m\n", "0.002 w ", "0.00123 0 l\n", "/Coords [0 0 1.23 0 ]", "[0.001 0 0 0.001 0 0] cm\n"] {
        assert!(page.contains(text), "{text:?}: {page}");
    }
    let image = render_artboard(&eps(&d));
    for x in [0, 40] {
        let row = [13, 17, 22, 26].map(|at| is_red(&image, x + at, 25, "the EPS"));
        assert_eq!(row, [false, true, true, false], "the tile at x = {x}");
    }
}

/// Type, images and a freeform gradient whose own scale is too small to see are drawn in a tile that
/// enlarges them, and not on the page.
#[test]
fn art_at_a_very_small_scale_is_written_in_an_enlarged_tile() {
    type Kind = (&'static str, fn(&mut Document) -> Node, &'static str);
    let kinds: [Kind; 4] = [
        (
            "type",
            |_| {
                let style = vectorcraft_doc::CharStyle { size: 8.0, fill: red(), ..Default::default() };
                let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "I", style);
                t.xf = Affine::translate((2e-7, 9e-7)) * Affine::scale(1.234_5e-7);
                Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
            },
            "[0.00000012345 0 0 0.00000012345 ",
        ),
        ("an image", |d| pic_node(d, Pic::Placed, 0.0, 0.0, 1e-7), "[0.0000008 0 0 0.0000008 0 0] cm\n"),
        ("a colorized image", |d| pic_node(d, Pic::Colorized, 0.0, 0.0, 1.25e-7), "[0.000000375 0 0 0.000000125 0 0] cm\n"),
        (
            "a freeform gradient",
            |d| freeform_square(d, 0.0, 0.0, 9e-7, Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255)),
            "[0.0000009 0 0 0.0000009 0 0] cm\n",
        ),
    ];
    for (name, art, matrix) in kinds {
        // On the page the art is too small to see: the page's own matrix is the only one.
        let mut d = image_doc_with(|d| vec![art(d)]);
        assert_eq!(page_of(&d, &opts(&d)).matches(" cm\n").count(), 1, "{name} on the page");
        let art = art(&mut d);
        let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 1e-6, 1e-6);
        d.patterns.push(def);
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(1e8) };
        let square = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), paint, Paint::None, 0.0);
        d.insert(Some(d.layers[0].id), usize::MAX, square).unwrap();
        let page = page_of(&d, &opts(&d));
        assert!(page.contains(matrix), "{name}: {page}");
    }
}

/// A scale too small for four decimals is written with its digits also where the art is not enlarged
/// enough for more decimals, so no matrix is flat.
#[test]
fn a_small_scale_in_a_slightly_enlarged_tile_is_not_written_as_zero() {
    let mut d = image_doc_with(|_| vec![]);
    let art = pic_node(&mut d, Pic::Placed, 0.0, 0.0, 6.25e-8);
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(art)]));
    let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(5.0) };
    let square = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 1e-3, 1e-3)), paint, Paint::None, 0.0);
    d.insert(Some(d.layers[0].id), usize::MAX, square).unwrap();
    let page = page_of(&d, &opts(&d));
    assert!(page.contains("[0.0000005 0 0 0.0000005 0 0] cm\n"), "{page}");
}

/// Dashes too short to draw at their own size leave a line solid, as on the canvas.
#[test]
fn dashes_too_short_to_draw_are_left_out_of_an_enlarged_tile() {
    // The tile's line 2 pt wide on the page, and one drawn a million times as large as it is stored.
    for (scale, length, dashes) in [(1.0, 1e-6, " M [] 0 d\n"), (1e6, 1e-6, " M [] 0 d\n"), (1e6, 2e-6, " M [0.000002 0.000002 ] 0 d\n")] {
        let mut d = tiled(stroked, Affine::scale(scale));
        let mut line = stroked(&mut d);
        line.transform(Affine::scale(1.0 / scale), true);
        let stroke = line.appearance.stroke_mut().unwrap();
        (stroke.width, stroke.dash) = (2.0 / scale, Some(Dash { pattern: vec![length; 2], ..Default::default() }));
        d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap().art = vec![Arc::new(line)];
        let page = page_of(&d, &opts(&d));
        assert!(page.contains(dashes), "dashes of {length} pt at {scale}: {page}");
    }
}

/// The dashes of tiny type written as outlines are kept where a tile enlarges it, by their length in
/// the type and not by the one they have before the tile is placed.
#[test]
fn a_legacy_file_keeps_the_dashes_of_tiny_type_in_an_enlarged_tile() {
    let options = LegacyAiOptions { outline_text: true, ..Default::default() };
    // The strokes, and the most contours in a red fill, of type with dashes of `lengths` that is drawn
    // 1e-7 times as large in a tile that `xf` enlarges.
    let written = |lengths: [f64; 2], xf: Affine| {
        let mut style = vectorcraft_doc::CharStyle { size: 18.0, stroke: red(), stroke_width: 1.0, ..Default::default() };
        style.stroke_dash = Some(Dash { pattern: lengths.to_vec(), offset: 0.0, align_corners: false });
        let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "I", style);
        t.xf = Affine::translate((5e-7, 3e-6)) * Affine::scale(1e-7);
        let mut d = tiled(stroked, xf);
        let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
        (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 4e-6, 4e-6), vec![Arc::new(Node::new(NodeId(0), NodeKind::Text(Box::new(t))))]);
        let back = crate::import(&export_legacy_ai(&d, &options).unwrap().bytes).unwrap().document;
        let (mut strokes, mut contours) = (vec![], 0);
        back.walk(|n| {
            strokes.extend(n.appearance.stroke().filter(|s| !s.paint.is_none()).map(|s| (s.width, s.dash.clone())));
            if n.appearance.fill_paint().color().is_some_and(|c| c.to_rgba8(1.0) == [255, 0, 0, 255]) {
                let shapes = match &n.kind {
                    NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).map(|p| p.subpaths.len()).sum(),
                    _ => n.path_data().map_or(0, |p| p.subpaths.len()),
                };
                contours = contours.max(shapes);
            }
        });
        strokes.dedup();
        (strokes, contours)
    };
    let dash = |lengths: [f64; 2]| Some(Dash { pattern: lengths.to_vec(), offset: 0.0, align_corners: false });
    assert_eq!(written([3.0, 2.0], Affine::scale(2e7)).0, [(2.0, dash([6.0, 4.0]))]);
    // Dashes too short to draw in the type leave the line solid, also at the size they are stored in.
    for (scale, width) in [(1e7, 1.0), (2e7, 2.0)] {
        assert_eq!(written([5e-7, 5e-7], Affine::scale(scale)).0, [(width, None)], "a tile drawn {scale} times as large");
    }
    // A stretched tile has the outlines of the dashes, more than there are around a solid line.
    let stretched = Affine::scale_non_uniform(2e7, 1e7);
    let ((strokes, dashes), (_, solid)) = (written([3.0, 2.0], stretched), written([5e-7, 5e-7], stretched));
    assert!(strokes.is_empty(), "{strokes:?}");
    assert!(solid > 0 && dashes > solid, "{dashes} contours of dashes and {solid} of a solid line");
}

/// A legacy file writes such type at its size on the page.
#[test]
fn a_legacy_file_keeps_type_at_a_very_small_scale_in_an_enlarged_tile() {
    let art = |_: &mut Document| {
        let style = vectorcraft_doc::CharStyle { size: 40.0, fill: red(), ..Default::default() };
        let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "I", style);
        t.xf = Affine::translate((3e-7, 9e-7)) * Affine::scale(1e-7 / 4.0);
        Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
    };
    let mut d = tiled(art, Affine::scale(4e7));
    d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap().tile = Rect::new(0.0, 0.0, 1e-6, 1e-6);
    let image = render_artboard(&legacy(&d));
    let red = (0..80 * 80).filter(|at| matches!(image.over_white(at % 80, at / 80), [230..=255, 0..=25, 0..=25])).count();
    assert!(red > 0, "the type shows");
}

/// Art of 0.0000000001 pt, smaller than the decimals of a number, is written at its size on the page.
#[test]
fn art_smaller_than_a_number_holds_is_written_at_its_size_on_the_page() {
    let mut d = tiled(stroked, Affine::scale(4e11));
    let mut line = stroked(&mut Document::new(1.0, 1.0));
    line.transform(Affine::scale(1e-11), true);
    line.appearance.stroke_mut().unwrap().width = 2e-11;
    let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
    (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 1e-10, 1e-10), vec![Arc::new(line)]);
    let page = page_of(&d, &opts(&d));
    for text in ["[400000000000 0 0 400000000000 ", "0.00000000005 0 m\n", "0.00000000002 w "] {
        assert!(page.contains(text), "{text:?}: {page}");
    }
    let image = render_artboard(&eps(&d));
    let row = [13, 17, 22, 26].map(|x| is_red(&image, x, 25, "the EPS"));
    assert_eq!(row, [false, true, true, false]);
}

/// A gradient of 0.00000000005 pt keeps its colors along it in a tile that makes it 20 pt long.
#[test]
fn a_tiny_gradient_in_an_enlarged_tile_runs_along_its_art() {
    let mut d = tiled(stroked, Affine::scale(4e11));
    let stops = vec![GradientStop::new(0.0, Color::rgb8(255, 0, 0)), GradientStop::new(1.0, Color::rgb8(0, 0, 255))];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    g.geom = Some(vectorcraft_color::GradientGeom { start: Point::ZERO, end: Point::new(5e-11, 0.0), aspect: 1.0, focal: None });
    let look = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0);
    let n = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5e-11, 1e-10)), look);
    let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
    (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 1e-10, 1e-10), vec![Arc::new(n)]);
    let page = page_of(&d, &opts(&d));
    // The shading is written enlarged by 10^11, in a space as much smaller.
    assert!(page.contains("[0.00000000001 0 0 0.00000000001 0 0] cm\n"), "{page}");
    assert!(page.contains("/Coords [0 0 5 0 ]"), "{page}");
}

/// An image far narrower than it is high keeps its width: rounded to nothing, the matrix would have no
/// inverse.
#[test]
fn an_image_scaled_to_almost_no_width_keeps_it() {
    let mut png = vec![];
    image::GrayImage::from_pixel(1, 1, image::Luma([0])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    for (width, want) in [(1e-5, "[0.00001 0 0 50 10 10] cm\n"), (0.00015, "[0.00015 0 0 50 10 10] cm\n"), (0.5, "[0.5 0 0 50 10 10] cm\n")] {
        let xf = Affine::new([width, 0.0, 0.0, 50.0, 10.0, 10.0]);
        let im = ImageObject { key: "dot".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        let mut d = doc_with(|d| vec![Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))]);
        d.images.insert("dot".into(), ImageBlob::png(png.clone()));
        let page = page_of(&d, &opts(&d));
        assert!(page.contains(want), "{want}: {page}");
    }
}

/// Images and type whose own transforms are nearly flat are drawn where the tile around them makes
/// them large enough to see.
#[test]
fn tiny_images_and_type_in_an_enlarged_tile_are_drawn() {
    let image = |d: &mut Document, colorize: Option<Paint>| {
        let mut png = vec![];
        image::GrayImage::from_pixel(1, 1, image::Luma([0])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        d.images.insert("dot".into(), ImageBlob::png(png));
        let xf = Affine::scale(8e-7);
        let im = ImageObject { key: "dot".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(0), NodeKind::Image(Box::new(im)));
        n.extras_mut().colorize = colorize.map(Box::new);
        n
    };
    let letter = || {
        let style = vectorcraft_doc::CharStyle { size: 100.0, fill: red(), ..Default::default() };
        let mut t = vectorcraft_doc::TextObject::point(Point::new(0.0, 100.0), "H", style);
        t.xf = Affine::scale(1e-7);
        Node::new(NodeId(0), NodeKind::Text(Box::new(t)))
    };
    let drawn = |name: &str, d: &mut Document, art: Node| {
        let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
        (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 1e-3, 1e-3), vec![Arc::new(art)]);
        // The placement of a tile that draws nothing is taken back.
        let page = page_of(d, &opts(d));
        assert!(page.contains("[1000000 0 0 1000000 "), "{name}: {page}");
    };
    let mut d = tiled(stroked, Affine::scale(1e6));
    let picture = image(&mut d, None);
    drawn("an image", &mut d, picture);
    let colorized = image(&mut d, Some(red()));
    drawn("a colorized image", &mut d, colorized);
    let field = freeform_square(&mut d, 0.0, 0.0, 8e-7, Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
    drawn("a freeform gradient", &mut d, field);
    drawn("type", &mut d, letter());
    // Type at its own size in a tile at a very small scale is as large on the page.
    let mut huge = tiled(stroked, Affine::scale(4e-7));
    let mut large = letter();
    if let NodeKind::Text(t) = &mut large.kind {
        t.xf = Affine::translate((0.0, 8e7));
        t.runs[0].style.size = 5e7;
    }
    let tile = huge.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
    (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 1e8, 1e8), vec![Arc::new(large)]);
    let page = page_of(&huge, &opts(&huge));
    assert!(page.contains("[0.0000004 0 0 0.0000004 "), "large type: {page}");
    let options = LegacyAiOptions { outline_text: true, ..Default::default() };
    let back = crate::import(&export_legacy_ai(&d, &options).unwrap().bytes).unwrap().document;
    let mut reds = 0;
    back.walk(|n| reds += usize::from(n.appearance.items.iter().any(|i| i.is_fill() && *i.paint() == red())));
    assert!(reds > 0, "type in the legacy file");
}

/// A tile of 100,000,000 pt drawn at a very small scale is as large on the page as any other.
#[test]
fn a_huge_tile_at_a_very_small_scale_is_written() {
    let mut d = tiled(stroked, Affine::scale(4e-7));
    let mut line = stroked(&mut Document::new(1.0, 1.0));
    line.transform(Affine::scale(1e7), true);
    line.appearance.stroke_mut().unwrap().width = 2e7;
    let tile = d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap();
    (tile.tile, tile.art) = (Rect::new(0.0, 0.0, 1e8, 1e8), vec![Arc::new(line)]);
    let page = page_of(&d, &opts(&d));
    for text in ["[0.0000004 0 0 0.0000004 ", "50000000 0 m\n", "20000000 w "] {
        assert!(page.contains(text), "{text:?}: {page}");
    }
    assert_wide_lines(&legacy(&d), "the legacy file");
}

/// A hidden object at the top of a tile's art is not drawn, as on the canvas.
#[test]
fn an_eps_leaves_out_a_hidden_object_of_a_tile() {
    let mut d = tiled(stroked, Affine::scale(4.0));
    let look = Appearance::basic(red(), Paint::None, 0.0);
    let mut hidden = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
    hidden.visible = false;
    d.patterns.iter_mut().find(|p| p.name == "Tile").unwrap().art.push(Arc::new(hidden));
    assert_wide_lines(&d, "the canvas");
    assert_wide_lines(&eps(&d), "the EPS");
}

/// A circle that clips a gradient gets more arcs in an enlarged tile, and no more than its radius
/// needs in an extremely enlarged one.
#[test]
fn a_gradients_circle_is_split_into_a_bounded_number_of_arcs() {
    let arcs = |stretch: f64| crate::scene::circle(Point::new(5.0, 5.0), 10.0, stretch).segments().count();
    let (plain, large, extreme) = (arcs(1.0), arcs(1e4), arcs(1e100));
    assert!(plain < large && large <= extreme && extreme < 100, "{plain}, {large} and {extreme} arcs");
}

/// An object hidden in a tile goes to the file's hidden layer at the size and place the pattern
/// draws the tile's art.
#[test]
fn a_hidden_object_in_a_scaled_tile_is_placed_in_the_hidden_layer() {
    let art = |d: &mut Document| {
        let mut hidden = stroked(d);
        hidden.visible = false;
        let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(red(), Paint::None, 0.0));
        Node::group(NodeId(0), vec![Arc::new(square), Arc::new(hidden)])
    };
    let back = legacy(&tiled(art, Affine::scale(4.0)));
    let layer = back.layers.iter().find(|l| l.name.as_deref().is_some_and(|n| n.ends_with("(hidden)"))).expect("a hidden layer");
    let lines = layer.children().unwrap();
    assert!(!lines.is_empty());
    let mut columns = vec![];
    for line in lines {
        let stroke = line.appearance.stroke().unwrap();
        assert!((stroke.width - 8.0).abs() < 1e-3, "{} pt wide", stroke.width);
        let anchors = &line.path_data().unwrap().subpaths[0].anchors;
        let (from, to) = (anchors[0].p, anchors[1].p);
        assert!((from.distance(to) - 40.0).abs() < 1e-3 && (from.x - to.x).abs() < 1e-3, "{from:?} to {to:?}");
        columns.push(from.x.round());
    }
    assert!(columns.contains(&20.0) && columns.contains(&60.0), "{columns:?}");
}
