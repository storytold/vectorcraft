//! How much a pattern's tiles hold, and what an exporter reserves for them ([`TileWork`]).

use std::sync::Arc;

use craft_geom::{Affine, BezPath, Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, Dash, Document, Node, NodeId, NodeKind, OpacityMask, PatternDef, RepeatKind, RepeatSpec, StrokeAlign, StrokeLayer, Symbol,
    pattern::MAX_TILE_WORK,
};

use crate::*;

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

/// A 10 pt square, four points.
fn square(fill: Paint, stroke: Paint) -> Node {
    Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, stroke, 1.0))
}

fn tile(name: &str, art: Node) -> PatternDef {
    PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new(name, vec![Arc::new(art)]) }
}

/// What one tile of `art` takes, with each brushed stroke drawn as three squares.
fn size(doc: &Document, art: Node, writer: TileWriter) -> usize {
    let mut work = TileWork::with_limit(100_000);
    let mut brush = |path: Option<&BezPath>, st: &StrokeLayer, _: &mut usize| {
        path.filter(|_| st.brush.as_deref() == Some("Three")).map(|_| vec![square(red(), Paint::None); 3])
    };
    assert!(work.reserve(doc, &tile("p", art), 1, writer, &mut brush));
    100_000 - work.left()
}

#[test]
fn a_tile_counts_its_objects_and_the_points_of_each_paint() {
    let mut doc = Document::new(100.0, 100.0);
    doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(square(red(), Paint::None)), dynamic: false });
    let of = |art: Node, writer: TileWriter| size(&doc, art, writer);
    let plain = TileWriter::default();
    // The tile, the object and the points.
    assert_eq!(of(square(red(), Paint::None), plain), 6);
    assert_eq!(of(square(red(), red()), plain), 10);
    assert_eq!(of(square(Paint::None, Paint::None), plain), 6, "it can clip");
    let hidden = || Node { visible: false, ..square(red(), Paint::None) };
    assert_eq!(of(hidden(), plain), 1);
    assert_eq!(of(hidden(), TileWriter { hidden: true, ..plain }), 6);
    let mask = OpacityMask::new(square(red(), Paint::None), true);
    let masked = || square(red(), Paint::None).with_mask(Some(Box::new(mask.clone())));
    assert_eq!(of(masked(), plain), 6);
    assert_eq!(of(masked(), TileWriter { masks: true, ..plain }), 11);
    // A group's own fill paints its members' shapes once more.
    let mut group = Node::group(NodeId(2), vec![Arc::new(square(red(), Paint::None))]);
    assert_eq!(of(group.clone(), plain), 7);
    group.appearance = Appearance::basic(red(), Paint::None, 0.0).into();
    assert_eq!(of(group, plain), 12);
    let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    assert!(of(instance, plain) >= 7, "the symbol's art");
    let mut repeat = RepeatSpec::grid(vec![Arc::new(square(red(), Paint::None))], 5.0, 5.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a grid") };
    (*rows, *cols) = (3, 3);
    assert!(of(Node::new(NodeId(4), NodeKind::Repeat(repeat)), plain) >= 47, "the nine copies");
    let brushed = |name: &str| {
        let mut n = square(Paint::None, red());
        n.appearance.stroke_mut().unwrap().brush = Some(name.into());
        n
    };
    assert_eq!(of(brushed("Three"), plain), 17, "the brush's three squares");
    assert_eq!(of(brushed("Missing"), plain), 6, "a plain line");
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    // Art that isn't written, unless the writer writes it.
    let clear = || {
        let mut n = square(red(), Paint::None);
        n.opacity = 0.0;
        n
    };
    assert_eq!(of(clear(), plain), 1);
    assert_eq!(of(clear(), TileWriter { clear: true, ..plain }), 6);
    let guide = || {
        let mut n = square(Paint::None, Paint::None);
        let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("expected a path") };
        *guide = true;
        n
    };
    assert_eq!(of(guide(), plain), 1);
    assert_eq!(of(guide(), TileWriter { guides: true, ..plain }), 6);
    // An overprinting stroke without a paint, as a plate that it puts no ink on holds it.
    let mut off_plate = square(red(), Paint::None);
    off_plate.appearance.stroke_mut().unwrap().overprint = true;
    assert_eq!(of(off_plate, plain), 10);
    // Forty points of outline with a dash and a gap of 1 pt each: twenty dashes of four points.
    let dashed = || {
        let mut n = square(Paint::None, red());
        n.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![1.0, 1.0], offset: 0.0, align_corners: false });
        n
    };
    assert_eq!(of(dashed(), plain), 6);
    assert_eq!(of(dashed(), TileWriter { stroke_outlines: true, ..plain }), 86);
    // One on a side of the path is an outline too, unless the writer clips the stroke.
    let mut inside = dashed();
    inside.appearance.stroke_mut().unwrap().align = StrokeAlign::Inside;
    assert_eq!(of(inside.clone(), plain), 86);
    assert_eq!(of(inside, TileWriter { clipped_strokes: true, ..plain }), 6);
    let mut disabled = masked();
    disabled.extras_mut().mask.as_mut().unwrap().disabled = true;
    assert_eq!(of(disabled, TileWriter { masks: true, ..plain }), 6);
    let conic = || square(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Conic, stops.clone())))), Paint::None);
    assert_eq!(of(conic(), plain), 6);
    assert_eq!(of(conic(), TileWriter { conic_wedges: 360, ..plain }), 6 + 4 * 360);
}

/// Live objects inside one another are followed all the way down, and symbols inside symbols as deep
/// as the writer follows them.
#[test]
fn a_tile_counts_art_nested_in_live_objects_and_symbols() {
    let mut doc = Document::new(100.0, 100.0);
    let mut live = square(red(), Paint::None);
    for id in 0..12 {
        let mut repeat = RepeatSpec::grid(vec![Arc::new(live)], 5.0, 5.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, if id == 0 { 3 } else { 1 });
        live = Node::new(NodeId(10 + id), NodeKind::Repeat(repeat));
    }
    assert!(size(&doc, live, TileWriter::default()) > 3 * 5, "the innermost copies");
    let instance = |i: usize| Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY });
    let detailed = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(red(), red(), 1.0));
    doc.symbols.push(Symbol { name: "S0".into(), art: Arc::new(detailed), dynamic: false });
    for i in 1..10 {
        doc.symbols.push(Symbol { name: format!("S{i}"), art: Arc::new(instance(i - 1)), dynamic: false });
    }
    let (eight, all) =
        (size(&doc, instance(9), TileWriter::default()), size(&doc, instance(9), TileWriter { deep_symbols: true, ..TileWriter::default() }));
    assert!(all >= eight + 8, "the points of the innermost symbol: {eight}, {all}");
}

#[test]
fn tiles_are_reserved_whole_or_not_at_all() {
    let doc = Document::new(100.0, 100.0);
    let (def, other) = (tile("p", square(red(), Paint::None)), tile("q", square(red(), red())));
    let mut brush = |_: Option<&BezPath>, _: &StrokeLayer, _: &mut usize| None;
    let plain = TileWriter::default();
    assert_eq!(TileWork::default().left(), MAX_TILE_WORK);
    let mut work = TileWork::with_limit(70);
    // Six for each tile of `def`.
    assert!(!work.reserve(&doc, &def, 12, plain, &mut brush));
    assert!(!work.reserve(&doc, &def, usize::MAX, plain, &mut brush), "a count that would overflow");
    assert_eq!(work.left(), 70, "a refused fill takes nothing");
    assert!(work.reserve(&doc, &def, 0, plain, &mut brush));
    assert_eq!(work.left(), 70);
    assert!(work.reserve(&doc, &def, 10, plain, &mut brush), "a fill of fewer tiles fits after a refused one");
    assert_eq!(work.left(), 10);
    // Ten for each tile of `other`.
    assert!(!work.reserve(&doc, &other, 2, plain, &mut brush));
    assert!(work.reserve(&doc, &other, 1, plain, &mut brush));
    assert_eq!(work.left(), 0);
    assert!(!work.reserve(&doc, &def, 1, plain, &mut brush));
    work.give_back(10);
    assert!(work.reserve(&doc, &def, 1, plain, &mut brush));
}
