//! Patterns inside the tiles of other patterns: EPS, editing data and legacy `.ai` files draw them
//! as the canvas does, wherever in pattern space the outer pattern's tile starts.

use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{NodeId, PatternDef, RepeatKind, RepeatSpec, Symbol};
use vectorcraft_testkit::raster::render_artboard;

use super::*;

/// What makes the art of a tile that spans x = 33 to 53, painted with "Stripe".
type Art = fn(&mut Document) -> Node;
const ARTS: [(&str, Art); 4] = [("path", plain), ("symbol", instance), ("live", live), ("brush", brushed)];

fn filled(r: Rect, paint: Paint) -> Node {
    Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
}

fn plain(_: &mut Document) -> Node {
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

fn define(d: &mut Document, name: &str, tile: Rect, art: Node) {
    let mut def = PatternDef::new(name, vec![Arc::new(art)]);
    def.tile = tile;
    d.patterns.push(def);
}

/// A 40 × 40 document whose square is filled with "Wrap", a 20 × 20 tile filled with "Tile", whose
/// tile holds `art`. "Stripe" is red from x = 0 to 4 in every 10. The canvas draws the stripes at
/// x = 7 to 11 and 17 to 21 of each tile.
fn striped(art: Art) -> Document {
    let mut d = Document::new(40.0, 40.0);
    let red = filled(Rect::new(0.0, 0.0, 4.0, 10.0), Paint::solid(Color::rgb8(255, 0, 0)));
    define(&mut d, "Stripe", Rect::new(0.0, 0.0, 10.0, 10.0), red);
    let art = art(&mut d);
    define(&mut d, "Tile", Rect::new(33.0, 0.0, 53.0, 20.0), art);
    let cell = Rect::new(0.0, 0.0, 20.0, 20.0);
    define(&mut d, "Wrap", cell, filled(cell, pattern_paint("Tile")));
    let layer = d.layers[0].id;
    let square = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), pattern_paint("Wrap"), Paint::None, 0.0);
    d.insert(Some(layer), usize::MAX, square).unwrap();
    d
}

/// `d` shows the stripes of all four tiles where the canvas draws those of [`striped`].
fn assert_stripes(d: &Document, case: &str) {
    let image = render_artboard(d);
    for (tx, ty) in [(0, 0), (20, 0), (0, 20), (20, 20)] {
        let row = [2, 5, 9, 13, 15, 18].map(|x| match image.over_white(tx + x, ty + 5) {
            [250..=255, 0..=5, 0..=5] => true,
            [250..=255, 250..=255, 250..=255] => false,
            other => panic!("{case}: ({}, {}) is {other:?}", tx + x, ty + 5),
        });
        assert_eq!(row, [false, false, true, false, false, true], "{case}, the tile at ({tx}, {ty})");
    }
}

#[test]
fn an_eps_draws_a_pattern_in_a_tile_where_the_canvas_does() {
    for (name, art) in ARTS {
        let d = striped(art);
        assert_stripes(&d, &format!("{name} on the canvas"));
        let out = export(&d, &opts(&d), None, None).unwrap();
        assert_stripes(&crate::import(&out.bytes).unwrap().document, &format!("{name} in the EPS"));
    }
}

/// "Wrap" is written as a pattern, and "Tile" and "Stripe" as their tiles in it.
#[test]
fn editing_data_draws_a_pattern_in_a_tile_where_the_canvas_does() {
    for (name, art) in ARTS {
        let options = AiEditingOptions { title: "Sample".into(), created: Some(0), ..Default::default() };
        let (data, _) = ai_private_data(&striped(art), &options).unwrap();
        let back = ai_alone(&data.data).unwrap().0;
        assert!(back.pattern("Wrap").is_some(), "{name}: {:?}", back.patterns);
        assert_stripes(&back, name);
    }
}

/// A 40 × 40 document whose square is filled with the first of `levels` patterns, whose tiles make
/// bricks when `bricks`. Each is painted with the next, and the last is red from x = 0 to 4 in every
/// 10.
fn nested(levels: u32, bricks: bool) -> Document {
    let mut d = Document::new(40.0, 40.0);
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    for level in 1..=levels {
        let name = format!("Level {level}");
        if level == levels {
            let red = filled(Rect::new(0.0, 0.0, 4.0, 10.0), Paint::solid(Color::rgb8(255, 0, 0)));
            define(&mut d, &name, Rect::new(0.0, 0.0, 10.0, 10.0), red);
        } else {
            define(&mut d, &name, page, filled(page, pattern_paint(&format!("Level {}", level + 1))));
        }
    }
    if bricks {
        d.pattern_mut("Level 1").unwrap().tile_type = vectorcraft_doc::TileType::BrickByRow { offset: 0.5 };
    }
    let layer = d.layers[0].id;
    let square = path(&mut d, shapes::rectangle(page), pattern_paint("Level 1"), Paint::None, 0.0);
    d.insert(Some(layer), usize::MAX, square).unwrap();
    d
}

/// The fifth pattern is written in the color of its art, as the canvas draws it, and the export says
/// so. In editing data the first pattern is a definition, or its tiles where they make bricks.
#[test]
fn a_pattern_nested_too_deep_is_written_in_the_color_the_canvas_draws() {
    for bricks in [false, true] {
        for (levels, between) in [(4, false), (5, true)] {
            let d = nested(levels, bricks);
            let eps = export(&d, &opts(&d), None, None).unwrap();
            let options = AiEditingOptions { title: "Sample".into(), created: Some(0), ..Default::default() };
            let (data, _) = ai_private_data(&d, &options).unwrap();
            let editing = export_ai_editing(&d, &options).unwrap();
            let legacy = export_legacy_ai(&d, &LegacyAiOptions { title: "Sample".into(), created: Some(0), ..Default::default() }).unwrap();
            for (name, back) in [
                ("canvas", d.clone()),
                ("EPS", crate::import(&eps.bytes).unwrap().document),
                ("editing data", ai_alone(&data.data).unwrap().0),
                ("legacy file", crate::import(&legacy.bytes).unwrap().document),
            ] {
                let image = render_artboard(&back);
                let row = [2, 7, 12, 17].map(|x| image.over_white(x, 25)[1] < 128);
                assert_eq!(row, [true, between, true, between], "{levels} levels in the {name}, bricks: {bricks}");
            }
            for (name, warnings) in [("EPS", &eps.warnings), ("editing data", &editing.warnings), ("legacy file", &legacy.warnings)] {
                let warned = warnings.iter().any(|w| w.starts_with("patterns nested more than 4 deep"));
                assert_eq!(warned, levels == 5, "{levels} levels in the {name}, bricks: {bricks}: {warnings:?}");
            }
        }
    }
}

/// The definition of a pattern that nests four deep draws it on the page, and not in the tiles of
/// another pattern, where the canvas draws the deepest one in one color. The outer pattern's tiles
/// are written, since they make bricks. An instance in the tile that paints its symbol's art with the
/// next pattern (`overridden`) counts as art painted with it.
#[test]
fn a_definition_in_editing_data_does_not_serve_where_its_patterns_nest_too_deep() {
    for overridden in [false, true] {
        let mut d = nested(4, false);
        let page = Rect::new(0.0, 0.0, 40.0, 40.0);
        if overridden {
            let art = Arc::new(filled(page, Paint::solid(Color::BLACK)));
            d.symbols.push(Symbol { dynamic: true, name: "Sheet".into(), art });
            let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Sheet".into(), xf: Affine::IDENTITY });
            let fill = Some(pattern_paint("Level 2"));
            n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { fill, ..Default::default() }];
            d.pattern_mut("Level 1").unwrap().art = vec![Arc::new(n)];
        }
        define(&mut d, "Outer", page, filled(page, pattern_paint("Level 1")));
        d.pattern_mut("Outer").unwrap().tile_type = vectorcraft_doc::TileType::BrickByRow { offset: 0.5 };
        let right = path(&mut d, shapes::rectangle(Rect::new(20.0, 0.0, 40.0, 40.0)), pattern_paint("Outer"), Paint::None, 0.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, right).unwrap();
        let options = AiEditingOptions { title: "Sample".into(), created: Some(0), ..Default::default() };
        let (data, _) = ai_private_data(&d, &options).unwrap();
        let back = ai_alone(&data.data).unwrap().0;
        assert!(back.pattern("Level 1").is_some(), "{:?}", back.patterns);
        for (name, doc) in [("canvas", &d), ("editing data", &back)] {
            let image = render_artboard(doc);
            let row = [2, 7, 22, 27].map(|x| image.over_white(x, 25)[1] < 128);
            assert_eq!(row, [true, false, true, true], "{name}, overridden: {overridden}");
        }
    }
}

/// The format has no brushes: a brushed stroke is written without its brush's art.
#[test]
fn a_legacy_file_draws_a_pattern_in_a_tile_where_the_canvas_does() {
    for (name, art) in &ARTS[..3] {
        let options = LegacyAiOptions { title: "Sample".into(), created: Some(0), ..Default::default() };
        let out = export_legacy_ai(&striped(*art), &options).unwrap();
        assert_stripes(&crate::import(&out.bytes).unwrap().document, name);
    }
}
