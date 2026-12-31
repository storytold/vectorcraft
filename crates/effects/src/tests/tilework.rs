//! How much a pattern's tiles hold, and what an exporter reserves for them ([`TileWork`]).

use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, CharStyle, Dash, Document, InlineArt, Node, NodeId, NodeKind, OpacityMask, PatternDef, RepeatKind, RepeatSpec, StrokeAlign,
    StrokeGradientMode, StrokeLayer, Symbol, TextObject, TextRun, TileType, pattern::MAX_TILE_WORK,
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

/// The copies that one period holds count when there are more than art reaching into the next tiles
/// takes, in a grid or a brick tiling, and always in a pattern inside other tiles.
#[test]
fn a_period_counts_when_its_art_repeats_across_many_tiles() {
    let of = |reach: f64, tile_type: TileType| {
        let area = Rect::new(0.0, 0.0, 10.0, 10.0).inflate(reach - 1.0, reach - 1.0);
        let art = Node::path(NodeId(1), shapes::rectangle(area), Appearance::basic(red(), Paint::None, 0.0));
        PatternDef { tile_type, ..tile("p", art) }
    };
    let brick = TileType::BrickByRow { offset: 0.5 };
    // Art inside its tile, and art that reaches 1, 2, 3 and 10 tiles farther on every side.
    for (reach, copies) in [(0.0, 1), (10.0, 9), (20.0, 25), (30.0, 49), (100.0, 441)] {
        let (def, periods) = (of(reach, TileType::Grid), PeriodCopies::default());
        assert!(!periods.refused(&def), "{reach}");
        assert_eq!(periods.counted(&def, 0), (copies > FREE_PERIOD_COPIES).then_some(copies), "{reach}");
        assert_eq!(periods.counted(&def, 1), Some(copies), "{reach}, inside a tile");
    }
    assert_eq!(PeriodCopies::default().counted(&of(10.0, brick), 0), None);
    assert!(PeriodCopies::default().counted(&of(100.0, brick), 0).is_some_and(|copies| copies > 441), "its period is two tiles");

    let (def, periods) = (of(3_000.0, TileType::Grid), PeriodCopies::default());
    let empty = PatternDef { art: vec![], ..def.clone() };
    assert_eq!([periods.counted(&def, 0), periods.counted(&def, 1)], [None, None]);
    assert_eq!([periods.refused(&def), periods.refused(&empty)], [true, false]);
}

/// Type that is one inline graphic showing `symbol`.
fn marked(symbol: &str) -> Node {
    let mut t = TextObject::point(kurbo::Point::ZERO, "", CharStyle::default());
    t.runs = vec![TextRun::inline(InlineArt::new(symbol), CharStyle::default())];
    Node::new(NodeId(5), NodeKind::Text(Box::new(t)))
}

/// A symbol that shows itself inline is an empty slot, and graphics inside others count only as deep
/// as the writer draws them.
#[test]
fn a_tile_counts_inline_graphics_as_deep_as_they_are_drawn() {
    let mut doc = Document::new(100.0, 100.0);
    let framed = |inside: &str| Node::group(NodeId(6), vec![Arc::new(square(red(), Paint::None)), Arc::new(marked(inside))]);
    for (name, art) in [("Loop", framed("Loop")), ("Outer", framed("Inner")), ("Inner", square(red(), Paint::None))] {
        doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let of = |symbol: &str, inline_depth: u32| size(&doc, marked(symbol), TileWriter { inline_depth, ..TileWriter::default() });
    let empty = of("Missing", 4);
    assert_eq!(of("Loop", 4), empty);
    assert_eq!(of("Outer", 0), empty);
    // The group, its square with four points, and the type.
    let outer = empty + 6 + (empty - 1);
    assert_eq!(of("Outer", 1), outer);
    assert_eq!(of("Outer", 2), outer + 5);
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
    // The graphics in type count where the writer draws them, whether or not the type is outlined.
    for (type_outlines, inline_depth) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
        let writer = TileWriter { type_outlines, inline_depth, ..plain };
        let marked = |symbol: &str| of(marked(symbol), writer);
        let square = if inline_depth == 0 { 0 } else { 5 };
        assert_eq!(marked("S"), marked("Missing") + square, "outlined {type_outlines}, {inline_depth} deep");
    }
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
    assert_eq!(of(brushed("Missing"), TileWriter { clipped_strokes: true, ..plain }), 6, "a plain line");
    assert!(of(brushed("Missing"), plain) > 6, "its outline");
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
    assert!(of(dashed(), TileWriter { stroke_outlines: true, ..plain }) >= 86);
    // One on a side of the path is an outline too, unless the writer clips the stroke.
    let mut inside = dashed();
    inside.appearance.stroke_mut().unwrap().align = StrokeAlign::Inside;
    assert!(of(inside.clone(), plain) >= 86);
    assert_eq!(of(inside, TileWriter { clipped_strokes: true, ..plain }), 6);
    // Dashes the format's pen can't draw are lines of their own.
    let drawn_by = |pen: DashPen| of(dashed(), TileWriter { dash_pen: Some(pen), ..plain });
    assert_eq!(drawn_by(DashPen::from_start(2, 1.0, 1.0)), 6);
    assert_eq!(drawn_by(DashPen::from_start(1, 1.0, 1.0)), 86, "more dashes and gaps than the pen takes");
    assert_eq!(drawn_by(DashPen::from_start(2, 1.5, 1.0)), 86, "shorter ones than the pen takes");
    assert_eq!(drawn_by(DashPen::from_start(2, 1.5, 2.0)), 6, "long enough where they are drawn");
    assert_eq!(DashPen::from_start(16, 1.0, 1.01), DashPen::from_start(16, 1.0, 1.02), "one measurement for near scales");
    // A pen starts at the start of the path, so where the tile is drawn the offset has to be none.
    for (offset, scale, points) in [(0.5, 1.0, 86), (5e-10, 1.0, 6), (5e-10, 100.0, 86), (5e-8, 1.0, 86), (5e-8, 0.01, 6)] {
        let mut shifted = dashed();
        shifted.appearance.stroke_mut().unwrap().dash.as_mut().unwrap().offset = offset;
        let pen = DashPen::from_start(2, 1e-3, scale);
        assert_eq!(of(shifted, TileWriter { dash_pen: Some(pen), ..plain }), points, "{offset} at {scale}");
    }
    // Eight dashes and gaps that repeat two are a list of two; ten of ten points are a list of ten.
    let listed = |pattern: &[f64]| {
        let mut n = dashed();
        n.appearance.stroke_mut().unwrap().dash.as_mut().unwrap().pattern = pattern.to_vec();
        of(n, TileWriter { dash_pen: Some(DashPen::Repeating(6)), ..plain })
    };
    assert_eq!(listed(&[1.0; 8]), 6);
    assert_eq!(listed(&[1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 1.5]), 86);
    // One dash along a turn tighter than half the width is a shape where inner lobes are left out.
    let turn = || {
        let mut bp = BezPath::new();
        bp.move_to((30.0, 0.0));
        let arc = kurbo::Arc::new(kurbo::Point::ZERO, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
        arc.to_cubic_beziers(0.01, |a, b, c| bp.curve_to(a, b, c));
        let mut n = Node::path(NodeId(1), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, red(), 150.0));
        n.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![1000.0, 1.0], offset: 0.0, align_corners: false });
        n
    };
    let trimmed = |on: bool, writer: TileWriter| stroke::with_trim_inner_lobes(on, || of(turn(), writer));
    let outlines = TileWriter { trimmed_outlines: true, ..plain };
    assert!(trimmed(true, outlines) >= trimmed(false, outlines) + 4);
    assert_eq!(trimmed(true, plain), trimmed(false, plain), "a writer that keeps it a line");
    // Without dashes, only a turn that is that tight at the size it is drawn makes the line a shape.
    let solid = |width: f64| {
        let mut n = turn();
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.dash, stroke.width) = (None, width);
        move |on: bool| stroke::with_trim_inner_lobes(on, || size(&Document::new(100.0, 100.0), n.clone(), outlines))
    };
    assert!(solid(150.0)(true) > solid(150.0)(false));
    assert_eq!(solid(1.0)(true), solid(1.0)(false));
    let mut disabled = masked();
    disabled.extras_mut().mask.as_mut().unwrap().disabled = true;
    assert_eq!(of(disabled.clone(), TileWriter { masks: true, ..plain }), 6);
    assert_eq!(of(disabled, TileWriter { masks: true, disabled_masks: true, ..plain }), 11);
    let shaded = |kind: GradientKind| square(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.clone())))), Paint::None);
    let conic = || shaded(GradientKind::Conic);
    assert_eq!(of(conic(), plain), 6);
    assert_eq!(of(conic(), TileWriter { conic_wedges: 360, ..plain }), 6 + 4 * 360);
    // Four shapes, of 18, 14, 14 and 10 points.
    let quadrants = TileWriter { diamond_quadrants: true, ..plain };
    assert_eq!(of(shaded(GradientKind::Diamond), plain), 6);
    assert_eq!(of(shaded(GradientKind::Diamond), quadrants), 6 + 4 + 56);
    assert_eq!(of(shaded(GradientKind::Radial), quadrants), 6);
}

/// A curved stroke written as its outline counts the points that the writers outline it with at the
/// size its tile is drawn, however large, and a gradient along it the slices they cut it into there.
#[test]
fn a_tile_counts_a_curved_stroke_at_the_size_it_is_drawn() {
    let doc = Document::new(100.0, 100.0);
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.curve_to((30.0, 0.0), (60.0, 30.0), (60.0, 60.0));
    let curve = Node::path(NodeId(1), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, red(), 5.0));
    let at = |n: &Node, writer: TileWriter, scale: f64| size(&doc, n.clone(), writer.drawn_under(Affine::scale(scale)));
    let outlined = TileWriter { stroke_outlines: true, ..TileWriter::default() };
    let st = curve.appearance.stroke().unwrap();
    for scale in [1.0, 16.0, 128.0, 16_384.0, 1_048_576.0] {
        let large = StrokeLayer { width: 5.0 * scale, ..st.clone() };
        let written = stroke::line_outline(&(Affine::scale(scale) * &bp), &large, 5.0 * scale, stroke::OUTLINE_TOL);
        // The tile, the object and the curve's two points, beside the outline's beyond the curve.
        assert_eq!(at(&curve, outlined, scale), 4 + written.elements().len() - 2, "{scale}");
    }
    assert!(at(&curve, outlined, 1_048_576.0) > at(&curve, outlined, 128.0), "more points in a larger tile");
    // Where more than fits comes of it, the tile is refused.
    let mut work = TileWork::with_limit(20);
    assert!(!work.reserve(&doc, &tile("p", curve.clone()), 1, outlined.drawn_under(Affine::scale(1_048_576.0)), &mut |_, _, _| None));
    assert_eq!(work.left(), 20);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let mut along = curve.clone();
    let stroke = along.appearance.stroke_mut().unwrap();
    stroke.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    stroke.gradient_mode = StrokeGradientMode::Along;
    let clipped = TileWriter { clipped_strokes: true, ..TileWriter::default() };
    assert!(at(&along, clipped, 1024.0) > 2 * at(&along, clipped, 1.0), "the slices of a gradient along the line");
}

/// A line that a writer writes as its outline counts the outline's points, also where one dash goes round
/// many corners, and an arrowhead counts its own.
#[test]
fn a_tile_counts_the_points_of_a_stroke_written_as_its_outline() {
    let doc = Document::new(100.0, 100.0);
    let of = |n: &Node, writer: TileWriter| size(&doc, n.clone(), writer);
    let (plain, clipped) = (TileWriter::default(), TileWriter { clipped_strokes: true, ..TileWriter::default() });
    let line = square(Paint::None, red());
    let with = |edit: &dyn Fn(&mut StrokeLayer)| {
        let mut n = line.clone();
        edit(n.appearance.stroke_mut().unwrap());
        n
    };
    assert_eq!(of(&line, plain), 6);
    assert!(of(&line, TileWriter { stroke_outlines: true, ..plain }) > 6);
    let inside = with(&|st| st.align = StrokeAlign::Inside);
    assert!(of(&inside, plain) > 6);
    assert_eq!(of(&inside, clipped), 6);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let shaded = with(&|st| st.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.clone())))));
    assert!(of(&shaded, plain) > 6);
    assert_eq!(of(&shaded, clipped), 6, "a line painted with a gradient");
    // More corners make a longer outline, and a finer one has more points around a curve.
    let star = |points: usize, dash: Option<Dash>| {
        let mut bp = BezPath::new();
        for i in 0..points {
            let at = std::f64::consts::TAU * i as f64 / points as f64;
            let p = (kurbo::Vec2::from_angle(at) * if i % 2 == 0 { 50.0 } else { 40.0 }).to_point();
            if i == 0 { bp.move_to(p) } else { bp.line_to(p) }
        }
        bp.close_path();
        let mut n = Node::path(NodeId(1), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, red(), 1.0));
        n.appearance.stroke_mut().unwrap().dash = dash;
        of(&n, TileWriter { stroke_outlines: true, ..plain })
    };
    assert!(star(200, None) > star(20, None) + 2 * 180, "both sides of the line");
    let long = || Some(Dash { pattern: vec![100_000.0, 1.0], offset: 0.0, align_corners: false });
    assert!(star(200, long()) > star(20, long()) + 2 * 180, "both sides of one dash");
    // An open line with an arrowhead, which is a shape of its own.
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.line_to((100.0, 0.0));
    let mut open = Node::path(NodeId(1), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, red(), 1.0));
    let without = of(&open, clipped);
    open.appearance.stroke_mut().unwrap().end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle);
    assert!(of(&open, clipped) > without);
}

/// A writer that writes type as text also draws the art beside its characters, which counts as the
/// writer describes it. One that writes type as outlines doesn't ask.
#[test]
fn a_tile_counts_the_art_that_type_is_written_with() {
    let doc = Document::new(100.0, 100.0);
    let text = |fill: Paint, stroke: Option<Paint>| {
        let style = CharStyle { fill, stroke: stroke.unwrap_or(Paint::None), stroke_width: 1.0, ..CharStyle::default() };
        Node::new(NodeId(5), NodeKind::Text(Box::new(TextObject::point(kurbo::Point::ZERO, "gab", style))))
    };
    let of_drawn_at = |n: &Node, type_outlines: bool, items: &[AppearanceItem], shown: bool, scale: f64| {
        let mut work = TileWork::with_limit(100_000);
        let mut type_art = |n: &Node, t: &TextObject| {
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            Some(type_beside_text(n, t, &layout, items, &mut |_, _, _| shown))
        };
        let writer = TileWriter { type_outlines, ..TileWriter::default() }.drawn_under(Affine::scale(scale));
        assert!(work.reserve_typed(&doc, &tile("p", n.clone()), 1, writer, &mut |_, _, _| None, &mut type_art));
        100_000 - work.left()
    };
    let of = |n: &Node, type_outlines: bool, items: &[AppearanceItem], shown: bool| of_drawn_at(n, type_outlines, items, shown, 1.0);
    let filled = text(red(), None);
    let shown = of(&filled, false, &[], true);
    // The tile, the type, its three characters, and the empty group beside them.
    assert_eq!(shown, 6);
    let outlined = of(&filled, false, &[], false);
    assert!(outlined > shown + 20, "the outlines of the characters: {outlined}");
    assert_eq!(of(&filled, true, &[], true), of(&filled, true, &[], false), "outlined type");
    assert!(of(&text(red(), Some(red())), false, &[], true) >= outlined, "the characters' stroke is drawn along their outlines");
    let fill = |paint: Paint| [AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))];
    assert_eq!(of(&filled, false, &fill(red()), true), outlined, "a fill of the object's own");
    assert_eq!(of(&filled, false, &fill(Paint::None), true), shown, "a fill without paint");
    // The art of a color glyph is drawn where the glyph isn't text, or is text without a paint.
    vectorcraft_text::FontDb::global().add_font(vectorcraft_text::test_fonts::colr_font(false).unwrap());
    let color = |fill: Paint, shown: bool| {
        let family = vectorcraft_text::test_fonts::colr_family(false).to_string();
        let style = CharStyle { fill, font_family: family, ..CharStyle::default() };
        let glyph = vectorcraft_text::test_fonts::COLOUR_CHAR.to_string();
        of(&Node::new(NodeId(5), NodeKind::Text(Box::new(TextObject::point(kurbo::Point::ZERO, &glyph, style)))), false, &[], shown)
    };
    assert!(color(red(), false) > color(red(), true) && color(Paint::None, true) > color(red(), true));
    // The object's own dashes keep their size on type that is scaled, so larger type has more of them.
    let dash = Some(Dash { pattern: vec![1.0, 1.0], offset: 0.0, align_corners: false });
    let dashed = [AppearanceItem::Stroke(StrokeLayer { dash, align: StrokeAlign::Outside, ..StrokeLayer::new(red(), 1.0) })];
    let scaled = |n: &Node, items: &[AppearanceItem], scale: f64, drawn_at: f64| {
        let mut n = n.clone();
        let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
        t.xf = Affine::scale(scale);
        of_drawn_at(&n, false, items, true, drawn_at)
    };
    let (large, small) = (scaled(&filled, &dashed, 10.0, 1.0), scaled(&filled, &dashed, 1.0, 1.0));
    assert!(large > small + 1000, "{large} and {small}");
    // A character's stroke that is painted as its area is outlined as finely as its size in the tile needs.
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let shaded = text(red(), Some(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))));
    let (large, small) = (scaled(&shaded, &[], 128.0, 1.0), scaled(&shaded, &[], 1.0, 1.0));
    assert!(large > small, "{large} and {small}");
    assert_eq!(scaled(&shaded, &[], 128.0, 1.0 / 128.0), small, "large type in a tile drawn small");
}

/// The art of an inline graphic counts at the size the type shows it at, where its strokes keep their
/// weight in the type.
#[test]
fn a_tile_counts_an_inline_graphic_at_the_size_it_is_shown() {
    let mut doc = Document::new(100.0, 100.0);
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.curve_to((30.0, 0.0), (60.0, 30.0), (60.0, 60.0));
    let curve = Node::path(NodeId(1), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, red(), 5.0));
    doc.symbols.push(Symbol { name: "Curve".into(), art: Arc::new(curve), dynamic: false });
    let at = |scale: f64| {
        let mut n = marked("Curve");
        let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
        t.xf = Affine::scale(scale);
        size(&doc, n, TileWriter { inline_depth: 1, stroke_outlines: true, ..TileWriter::default() })
    };
    assert!(at(1000.0) > at(1.0), "{} and {}", at(1000.0), at(1.0));
}

/// A distorted image in a tile is cut as finely as the size it is drawn at needs.
#[test]
fn a_tile_counts_the_pieces_of_an_image_at_the_size_it_is_drawn() {
    let image = vectorcraft_doc::ImageObject {
        key: "photo".into(),
        width: 100,
        height: 100,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
    let corners = [(40.0, 0.0), (60.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(|(x, y)| kurbo::Point::new(x, y));
    image.set_image_corners(corners).unwrap();
    let doc = Document::new(100.0, 100.0);
    let at = |scale: f64| {
        let mut work = TileWork::with_limit(MAX_TILE_WORK);
        let writer = TileWriter::default().drawn_under(Affine::scale(scale));
        assert!(work.reserve(&doc, &tile("p", image.clone()), 1, writer, &mut |_, _, _| None));
        MAX_TILE_WORK - work.left()
    };
    assert!(at(4.0) > at(1.0), "{} and {}", at(4.0), at(1.0));
    assert_eq!(at(0.25), at(1.0), "no coarser than at its own size");
    let writer = |scale: f64| TileWriter::default().drawn_under(Affine::scale(scale));
    assert_eq!(writer(2.05), writer(2.08), "one measurement for near scales");
    // One measurement does for all the scales below the tile's own.
    let mut line = square(Paint::None, red());
    line.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
    let (mut work, mut measured) = (TileWork::with_limit(100_000), 0);
    let mut brush = |_: Option<&BezPath>, _: &StrokeLayer, _: &mut usize| {
        measured += 1;
        None
    };
    for scale in [1.0, 0.5, 0.1, 0.01] {
        assert!(work.reserve(&doc, &tile("p", line.clone()), 1, writer(scale), &mut brush));
    }
    assert_eq!(measured, 1);
}

/// Live objects inside one another are followed all the way down, and symbols inside symbols as deep
/// as the writer follows them: all the way in an inline graphic.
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
    // Each level of an inline graphic adds as much as the one before it.
    let inline = |i: usize| size(&doc, marked(&format!("S{i}")), TileWriter { inline_depth: 1, ..TileWriter::default() });
    let (first, second) = (inline(1), inline(2));
    assert!(second > first);
    assert_eq!(inline(9), first + 8 * (second - first), "the innermost symbol of an inline graphic");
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

/// Patterns with one name in two documents, such as a document and one placed in it, are measured apart.
#[test]
fn patterns_of_one_name_in_two_documents_are_measured_apart() {
    let docs = [Document::new(100.0, 100.0), Document::new(100.0, 100.0)];
    let defs = [tile("p", square(red(), Paint::None)), tile("p", square(red(), red()))];
    let mut work = TileWork::with_limit(100);
    let mut left = vec![];
    for (doc, def) in docs.iter().zip(&defs).chain(docs.iter().zip(&defs)) {
        assert!(work.reserve(doc, def, 1, TileWriter::default(), &mut |_, _, _| None));
        left.push(work.left());
    }
    assert_eq!(left, [94, 84, 78, 68]);
}

/// The fills and strokes of a group count as they are written on its members' shapes: a dashed stroke
/// as the outline of its dashes, and a brushed one as the brush's art.
#[test]
fn a_tile_counts_the_strokes_of_a_group_as_they_are_written() {
    let doc = Document::new(100.0, 100.0);
    let group = |edit: &dyn Fn(&mut StrokeLayer)| {
        let mut stroke = StrokeLayer::new(red(), 1.0);
        edit(&mut stroke);
        let mut group = Node::group(NodeId(2), vec![Arc::new(square(Paint::None, Paint::None))]);
        group.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
        group
    };
    let outlined = TileWriter { stroke_outlines: true, ..TileWriter::default() };
    let dashed = group(&|st| st.dash = Some(Dash { pattern: vec![1.0, 1.0], offset: 0.0, align_corners: false }));
    // The tile, the group and its member take seven, and the stroke's object one.
    assert_eq!(size(&doc, dashed.clone(), TileWriter::default()), 12);
    assert!(size(&doc, dashed, outlined) >= 8 + 80, "twenty dashes of four points");
    let brushed = group(&|st| st.brush = Some("Three".into()));
    assert!(size(&doc, brushed, TileWriter::default()) >= 7 + 15, "the brush's three squares");
}

/// The strokes of characters that the type's transform stretches count as the writer of outlined type
/// writes them: at the size they are drawn at, or as strokes in the type's space.
#[test]
fn a_tile_counts_the_strokes_of_stretched_characters_at_the_size_they_are_drawn() {
    let doc = Document::new(100.0, 100.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let shaded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let of = |stroke: &Paint, type_strokes: TypeStrokes, scale: f64| {
        let style = CharStyle { fill: red(), stroke: stroke.clone(), stroke_width: 1.0, ..CharStyle::default() };
        let mut t = TextObject::point(kurbo::Point::ZERO, "gab", style);
        t.xf = Affine::scale_non_uniform(2.0 * scale, scale);
        let n = Node::new(NodeId(5), NodeKind::Text(Box::new(t)));
        size(&doc, n, TileWriter { type_outlines: true, type_strokes, ..TileWriter::default() })
    };
    for (name, stroke, strokes) in [("outlined", red(), TypeStrokes::Outlined), ("a gradient", shaded, TypeStrokes::InType)] {
        let (large, small) = (of(&stroke, strokes, 128.0), of(&stroke, strokes, 1.0));
        assert!(large > small, "{name}: {large} and {small}");
    }
    assert_eq!(of(&red(), TypeStrokes::InType, 128.0), of(&red(), TypeStrokes::InType, 1.0), "a plain line at any size");
}

/// A gradient that a writer steps counts the bands it is written in, which are more the larger it is
/// drawn, up to the most the writer writes.
#[test]
fn a_tile_counts_the_bands_of_a_stepped_gradient() {
    let doc = Document::new(100.0, 100.0);
    let shaded = |kind: GradientKind, end: Color| {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, end)];
        square(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops)))), Paint::None)
    };
    let at = |n: Node, gradient_bands: usize, scale: f64| {
        size(&doc, n, TileWriter { gradient_bands, ..TileWriter::default() }.drawn_under(Affine::scale(scale)))
    };
    for kind in [GradientKind::Linear, GradientKind::Radial] {
        let of = |bands: usize, scale: f64| at(shaded(kind, Color::WHITE), bands, scale);
        assert_eq!(of(0, 1.0), 6, "{kind:?}, smooth");
        // Eight bands and the padding at both ends, each an object of four points.
        assert_eq!(of(8, 1.0), 6 + 10 * 5, "{kind:?}");
        let (small, large) = (of(1024, 1.0), of(1024, 1000.0));
        assert!(large > small, "{kind:?}: {small} and {large}");
        assert_eq!(large, 6 + 257 * 5, "{kind:?}: a band for each of 255 levels");
        assert!(of(1024, 0.05) < small, "{kind:?}: fewer where the tile is drawn small");
    }
    let near = Color::rgb(0.02, 0.02, 0.02);
    assert!(at(shaded(GradientKind::Linear, near), 1024, 1000.0) < 6 + 50 * 5, "colors a few levels apart");
    // One budget measures such a tile at each scale it is drawn at.
    let (mut work, def) = (TileWork::with_limit(100_000), tile("p", shaded(GradientKind::Linear, Color::WHITE)));
    let mut taken = vec![];
    for scale in [1.0, 0.05] {
        let before = work.left();
        let writer = TileWriter { gradient_bands: 1024, ..TileWriter::default() }.drawn_under(Affine::scale(scale));
        assert!(work.reserve(&doc, &def, 1, writer, &mut |_, _, _| None));
        taken.push(before - work.left());
    }
    assert!(taken[1] < taken[0], "{taken:?}");
    assert_eq!(at(shaded(GradientKind::Linear, Color::BLACK), 1024, 1000.0), 6 + 3 * 5, "one color");
    assert_eq!(at(shaded(GradientKind::Diamond, Color::WHITE), 8, 1.0), 6 + 4 * 10 * 5, "four quadrants");
    assert_eq!(at(shaded(GradientKind::Conic, Color::WHITE), 8, 1.0), 6, "a kind without bands");
}

/// The bands of a stepped gradient are those of the box it is fitted to: a stroke's own, and for
/// characters the whole type's. Each slice of a gradient along or across a stroke has bands too.
#[test]
fn the_bands_of_strokes_and_characters_count_where_their_gradients_run() {
    let doc = Document::new(100.0, 100.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let shaded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut bp = BezPath::new();
    bp.move_to((0.0, 0.0));
    bp.line_to((0.0, 10.0));
    let line = |mode: StrokeGradientMode, gradient_bands: usize| {
        let mut n = Node::path(NodeId(1), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, shaded.clone(), 20.0));
        n.appearance.stroke_mut().unwrap().gradient_mode = mode;
        size(&doc, n, TileWriter { gradient_bands, clipped_strokes: true, ..TileWriter::default() })
    };
    assert!(line(StrokeGradientMode::Within, 1024) > 60 * 5, "twenty points across a line without a width of its own");
    for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
        assert!(line(mode, 1024) > line(mode, 0), "{mode:?}");
    }
    let style = CharStyle { fill: shaded.clone(), ..CharStyle::default() };
    let mut t = TextObject::point(kurbo::Point::ZERO, "", style.clone());
    t.runs = vec![TextRun { text: "g".into(), style, inline: None }; 10];
    t.xf = Affine::scale_non_uniform(1.0, 2.0);
    let n = Node::new(NodeId(5), NodeKind::Text(Box::new(t)));
    let writer = TileWriter { type_outlines: true, type_strokes: TypeStrokes::InType, gradient_bands: 1024, ..TileWriter::default() };
    assert!(size(&doc, n, writer) > 10 * 100 * 5, "each run in the bands of the whole line");
}

/// The bands between tints of a spot ink count though its color looks the same, those between global
/// process colors as between any others, and an overprinting gradient's once for each ink where the
/// writer writes them so.
#[test]
fn the_bands_of_a_stepped_gradient_count_its_inks() {
    let mut doc = Document::new(100.0, 100.0);
    for (name, spot) in [("White Ink", true), ("Process", false)] {
        doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::WHITE), global: true, spot });
    }
    let of = |swatch: Option<&str>, [start, end]: [Color; 2], overprint: bool, writer: TileWriter| {
        let stop = |offset: f32, color: Color| GradientStop { swatch: swatch.map(str::to_string), tint: offset, ..GradientStop::new(offset, color) };
        let gradient = Gradient::new(GradientKind::Linear, vec![stop(0.0, start), stop(1.0, end)]);
        let mut n = square(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None);
        n.appearance.fill_mut().unwrap().overprint = overprint;
        size(&doc, n, writer.drawn_under(Affine::scale(1000.0)))
    };
    let stepped = |gradient_bands: usize| TileWriter { gradient_bands, ..TileWriter::default() };
    let white = [Color::WHITE; 2];
    assert_eq!(of(Some("White Ink"), white, false, stepped(1024)), 6 + 257 * 5);
    assert_eq!(of(Some("Process"), white, false, stepped(1024)), 6 + 3 * 5);
    let inks = [Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)];
    let by_ink = TileWriter { gradients_by_ink: true, ..stepped(8) };
    assert_eq!(of(None, inks, false, by_ink), 6 + 10 * 5);
    assert_eq!(of(None, inks, true, by_ink), 6 + 2 * 10 * 5, "cyan and magenta");
    assert_eq!(of(None, inks, false, TileWriter { overprinting: true, ..by_ink }), 6 + 2 * 10 * 5, "in a fill that overprints");
}

/// A gradient between two amounts of black ink with a moved midpoint is written in that ink alone, so
/// its bands count once where it overprints too.
#[test]
fn the_bands_of_a_black_gradient_with_a_moved_midpoint_count_one_ink() {
    let doc = Document::new(100.0, 100.0);
    let black = |offset: f32, k: f32| GradientStop::new(offset, Color::cmyk(0.0, 0.0, 0.0, k));
    let gradient = Gradient::new(GradientKind::Linear, vec![GradientStop { midpoint: 0.3, ..black(0.0, 0.2) }, black(1.0, 1.0)]);
    let filled = square(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None);
    let writer = TileWriter { gradients_by_ink: true, gradient_bands: 8, ..TileWriter::default() }.drawn_under(Affine::scale(1000.0));
    // Four bands on each side of the midpoint and the padding past each end.
    assert_eq!(size(&doc, filled.clone(), writer), 6 + 10 * 5);
    assert_eq!(size(&doc, filled, TileWriter { overprinting: true, ..writer }), 6 + 10 * 5, "in a fill that overprints");
}

/// The art of a tile in a fill that overprints counts once for each ink where the writer writes it so,
/// whatever it says itself: the wedges and quadrants of gradients, solid process colors, the art of
/// brushed strokes and the characters of type. The other fills of the pattern are counted apart.
#[test]
fn a_tile_counts_its_inks_as_its_fill_overprints() {
    let mut doc = Document::new(100.0, 100.0);
    doc.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::BLACK), global: true, spot: true });
    let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let shaded = |kind: GradientKind| {
        let stops = vec![GradientStop::new(0.0, cyan), GradientStop::new(1.0, magenta)];
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops))))
    };
    let by_ink = TileWriter { gradients_by_ink: true, solids_by_ink: true, conic_wedges: 8, diamond_quadrants: true, ..TileWriter::default() };
    let over = TileWriter { overprinting: true, ..by_ink };
    for kind in [GradientKind::Conic, GradientKind::Diamond] {
        let of = |writer: TileWriter| size(&doc, square(shaded(kind), Paint::None), writer) - 6;
        assert!(of(by_ink) > 0, "{kind:?}");
        assert_eq!(of(over), 2 * of(by_ink), "{kind:?}");
        // One along a stroke is written as its slices, without wedges or quadrants.
        let along = |writer: TileWriter| {
            let mut n = square(Paint::None, shaded(kind));
            n.appearance.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Along;
            size(&doc, n, TileWriter { clipped_strokes: true, ..writer })
        };
        assert_eq!(along(over), along(TileWriter { conic_wedges: 0, diamond_quadrants: false, ..over }), "{kind:?}");
    }
    // Tints of a spot ink are written in that ink alone, whatever its color, and a mix with a process
    // color in both, or in the process inks of the two colors without a color space for several inks.
    let to_spot = |start: Color| {
        let spot = GradientStop { swatch: Some("Ink".into()), ..GradientStop::new(1.0, Color::cmyk(0.0, 0.9, 0.8, 0.1)) };
        let first = if start == Color::WHITE { GradientStop { tint: 0.0, offset: 0.0, ..spot.clone() } } else { GradientStop::new(0.0, start) };
        square(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Conic, vec![first, spot])))), Paint::None)
    };
    let several = TileWriter { solids_by_ink: false, ..over };
    for (start, writer, inks) in [(Color::WHITE, over, 1), (Color::WHITE, several, 1), (cyan, several, 2), (cyan, over, 4)] {
        assert_eq!(size(&doc, to_spot(start), writer), 6 + inks * 8 * 4, "{start:?}, {writer:?}");
    }
    let green = Color::cmyk(0.5, 0.0, 0.5, 0.0);
    let solid = |swatch: Option<&str>| Paint::Solid { color: green, swatch: swatch.map(str::to_string), tint: 1.0 };
    let of = |swatch: Option<&str>, writer: TileWriter| size(&doc, square(solid(swatch), Paint::None), writer);
    assert_eq!([of(None, by_ink), of(None, over)], [6, 6 + 4], "the four points in cyan and in yellow");
    assert_eq!(of(None, TileWriter { solids_by_ink: false, ..over }), 6);
    assert_eq!(of(Some("Ink"), over), 6, "a spot ink");

    let brushed = |overprint: bool, writer: TileWriter| {
        let mut n = square(Paint::None, red());
        let stroke = n.appearance.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint) = (Some("Three".into()), overprint);
        size(&doc, n, writer)
    };
    assert_eq!(brushed(false, by_ink), 17, "the brush's three squares");
    assert!(brushed(true, by_ink) > 17, "all of an overprinting stroke's art overprints");
    assert_eq!(brushed(true, by_ink), brushed(false, over));

    let typed = |overprint_fill: bool, writer: TileWriter| {
        let style = CharStyle { fill: shaded(GradientKind::Linear), overprint_fill, ..CharStyle::default() };
        let mut t = TextObject::point(kurbo::Point::ZERO, "g", style);
        t.xf = Affine::scale_non_uniform(2.0, 1.0);
        let writer = TileWriter { type_outlines: true, type_strokes: TypeStrokes::InType, gradient_bands: 8, ..writer };
        size(&doc, Node::new(NodeId(5), NodeKind::Text(Box::new(t))), writer)
    };
    assert_eq!(typed(true, by_ink), typed(false, by_ink) + 10 * 5, "the bands of the characters' own overprint");
    assert_eq!(typed(true, by_ink), typed(false, over));

    // One budget measures such a tile in a fill that overprints and in one that does not.
    let (mut work, def) = (TileWork::with_limit(1000), tile("p", square(solid(None), Paint::None)));
    for (writer, left) in [(by_ink, 994), (over, 984), (by_ink, 978)] {
        assert!(work.reserve(&doc, &def, 1, writer, &mut |_, _, _| None));
        assert_eq!(work.left(), left);
    }
}
