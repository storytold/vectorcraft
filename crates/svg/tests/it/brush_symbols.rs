//! Brushed strokes in symbols export as the canvas draws them: the instance places the path, and
//! the brush then follows it at its own size.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Rect, SubPath, shapes};
use craft_svg::tree::draw::resvg;
use serde_json::json;
use vectorcraft_brush::{ArtBrush, ArtScale, Bristle, Brush, BrushKind, Calligraphic, Colorization, PatternBrush, Scatter};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{
    Appearance, CharStyle, Document, InlineArt, Node, NodeId, NodeKind, OpacityMask, PatternDef, SYMBOL_SIZES, Symbol, TextObject, TextRun,
};
use vectorcraft_svg::{ExportOptions, export};
use vectorcraft_testkit::raster::{Image, perceptual_diff, render_artboard};

const SIZE: (u32, u32) = (300, 200);

/// What New Symbol does to two 120 pt lines: the art fits a 20 unit box and the instance's uneven
/// scale brings it back to size.
fn natural() -> Affine {
    Affine::new([8.5, 0.0, 0.0, 6.0, 115.0, 100.0])
}

fn resvg_render(svg: &str) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(SIZE.0, SIZE.1).unwrap();
    pm.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
    Image { width: SIZE.0, height: SIZE.1, rgba: pm.data().to_vec() }
}

fn black_box(w: f64, h: f64) -> Node {
    Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, w, h)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

fn brushes() -> Vec<Brush> {
    let bar = ArtBrush { art: black_box(100.0, 20.0), scale: ArtScale::Stretch, colorization: Colorization::None, ..Default::default() };
    let kinds = [
        ("Art", BrushKind::Art(bar)),
        ("Pattern", BrushKind::Pattern(PatternBrush { side: black_box(20.0, 20.0), ..Default::default() })),
        ("Scatter", BrushKind::Scatter(Scatter { art: black_box(20.0, 10.0), spacing: (150.0, 150.0), ..Default::default() })),
        ("Calligraphic", BrushKind::Calligraphic(Calligraphic { angle: 30.0, roundness: 30.0, size: 16.0, ..Default::default() })),
        ("Bristle", BrushKind::Bristle(Bristle { size: 16.0, opacity: 100.0, ..Default::default() })),
    ];
    kinds.map(|(name, kind)| Brush { name: name.into(), kind }).into()
}

/// A page with the brushes.
fn page() -> Document {
    let mut d = Document::new(f64::from(SIZE.0), f64::from(SIZE.1));
    vectorcraft_brush::store(&mut d, &brushes());
    d
}

/// A horizontal line from (30, 50) and a vertical one from (200, 40), 120 pt long, moved by `xf`.
fn lines(d: &mut Document, brush: Option<&str>, xf: Affine) -> Node {
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = brush.map(Into::into);
    let line = |a: (f64, f64), b: (f64, f64)| SubPath::polyline(&[a.into(), b.into()], false);
    let mut path = PathData { subpaths: vec![line((30.0, 50.0), (150.0, 50.0)), line((200.0, 40.0), (200.0, 160.0))] };
    path.transform(xf);
    Node::path(d.alloc_id(), path, ap)
}

fn symbol(d: &mut Document, name: &str, art: Node) {
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
}

fn instance(d: &mut Document, symbol: &str, xf: Affine) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

fn add(d: &mut Document, n: Node) {
    d.insert(d.default_layer(), usize::MAX, n).unwrap();
}

/// How thick the horizontal and the vertical of [`lines`] are drawn, half way along them. Where an
/// instance turns or flips them, it is the extent of the ink in the same places.
fn thickness(image: &Image) -> [u32; 2] {
    let extent = |inked: Vec<u32>| inked.first().zip(inked.last()).map_or(0, |(a, b)| b - a + 1);
    let ink = |x: u32, y: u32| image.over_white(x, y)[0] < 128;
    [
        extent((0..SIZE.1).filter(|y| (75..105).any(|x| ink(x, *y))).collect()),
        extent((165..SIZE.0).filter(|x| (85..115).any(|y| ink(*x, y))).collect()),
    ]
}

/// Draws each case on the canvas and from its SVG, which must look alike.
#[track_caller]
fn assert_drawn_alike(cases: impl IntoIterator<Item = (String, Document)>) {
    let mut differ = Vec::new();
    for (case, d) in cases {
        let (canvas, readback) = (render_artboard(&d), resvg_render(&export(&d, &ExportOptions::default())));
        assert!(canvas.ink() > 200, "{case}: the canvas draws the brush");
        let (want, got) = (thickness(&canvas), thickness(&readback));
        let unlike = perceptual_diff(&canvas, &readback, 24.0).bad_pixels;
        if unlike > canvas.ink() / 50 || want.iter().zip(&got).any(|(a, b)| a.abs_diff(*b) > 1) {
            differ.push(format!("{case}: {got:?} pt thick, {want:?} on the canvas, {unlike} pixels differ"));
        }
    }
    assert!(differ.is_empty(), "{differ:#?}");
}

/// A page with one instance, `xf` from natural size, of a symbol of [`lines`].
fn placed_lines(brush: &str, xf: Affine) -> Document {
    let mut d = page();
    let art = lines(&mut d, Some(brush), natural().inverse());
    symbol(&mut d, "Lines", art);
    let n = instance(&mut d, "Lines", xf * natural());
    add(&mut d, n);
    d
}

/// `xf` about the middle of the page.
fn about_center(xf: Affine) -> Affine {
    let center = Affine::translate((150.0, 100.0));
    center * xf * center.inverse()
}

#[test]
fn brush_art_in_a_symbol_is_as_thick_as_on_the_canvas() {
    let placements = [
        ("natural size", Affine::IDENTITY),
        ("40% of its height", Affine::scale_non_uniform(1.0, 0.4)),
        ("half size", Affine::scale(0.5)),
        ("flipped", Affine::scale_non_uniform(-1.0, 1.0)),
        ("turned", Affine::rotate(0.5)),
        ("sheared", Affine::new([1.0, 0.0, 0.3, 0.9, 0.0, 0.0])),
    ];
    let cases = brushes()
        .into_iter()
        .flat_map(|Brush { name, .. }| placements.map(|(placed, xf)| (format!("{name}, {placed}"), placed_lines(&name, about_center(xf)))));
    assert_drawn_alike(cases);

    // Art kept at full size, in an instance that only turns it: a nib keeps its angle to the page.
    let mut d = page();
    let art = lines(&mut d, Some("Calligraphic"), Affine::IDENTITY);
    symbol(&mut d, "Lines", art);
    let n = instance(&mut d, "Lines", about_center(Affine::rotate(0.5)));
    add(&mut d, n);
    assert_drawn_alike([("Calligraphic, turned alone".to_string(), d)]);
}

/// Instances that change or mask their brushed art, and brushed instances shown by other art.
#[test]
fn brush_art_deeper_in_an_instance_is_as_thick_as_on_the_canvas() {
    let mut cases: Vec<(String, Document)> = Vec::new();
    let mut case = |name: &str, d: Document| cases.push((name.into(), d));

    // The outer instance stretches art that holds the brush in a symbol of its own, only moved.
    let mut d = page();
    let art = lines(&mut d, Some("Art"), natural().inverse());
    symbol(&mut d, "Lines", art);
    let shift = Affine::translate((3.0, 2.0));
    let inner = instance(&mut d, "Lines", shift);
    let group = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    symbol(&mut d, "Outer", group);
    let n = instance(&mut d, "Outer", natural() * shift.inverse());
    add(&mut d, n);
    case("nested", d);

    // The instance gives the brushed stroke its paint and enlarges its weight.
    let mut d = page();
    let mut art = lines(&mut d, Some("Calligraphic"), natural().inverse());
    art.appearance.set_stroke(Paint::None);
    symbol(&mut d, "Lines", art);
    let mut n = instance(&mut d, "Lines", natural());
    let stroke = Some(Paint::solid(Color::BLACK));
    n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { stroke, ..Default::default() }];
    n.extras_mut().art_stroke_scale = Some(1.5);
    add(&mut d, n);
    case("changed by the instance", d);

    // A mask in the art that stays on the page, and one on the instance.
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let half = shapes::rectangle(Rect::new(80.0, 0.0, 300.0, 110.0));
    for on_instance in [false, true] {
        let mut d = page();
        let mut mask = OpacityMask::new(Node::path(d.alloc_id(), half.clone(), white.clone()), true);
        mask.linked = on_instance;
        let mut art = lines(&mut d, Some("Art"), natural().inverse());
        let mut n = instance(&mut d, "Lines", natural());
        let masked = if on_instance { &mut n } else { &mut art };
        masked.extras_mut().mask = Some(Box::new(mask));
        symbol(&mut d, "Lines", art);
        add(&mut d, n);
        case(if on_instance { "masked instance" } else { "unlinked mask in the art" }, d);
    }

    // 9-slice guides place the art of a resized instance piece by piece, and leave one at natural
    // size to the instance's transform.
    for (name, xf) in [("9-slice, natural size", Affine::IDENTITY), ("9-slice, resized", Affine::scale_non_uniform(1.0, 0.8))] {
        let mut d = placed_lines("Art", about_center(xf));
        d.unknown.insert(SYMBOL_SIZES.into(), json!({ "Lines": [170.0, 120.0] }));
        d.set_symbol_nine_slice("Lines", Some(Default::default()));
        case(name, d);
    }

    // A pattern tile that holds an instance, painted in the art of a resized one.
    let mut d = page();
    let art = lines(&mut d, Some("Art"), natural().inverse());
    symbol(&mut d, "Lines", art);
    let n = instance(&mut d, "Lines", natural());
    let whole = Rect::new(0.0, 0.0, 300.0, 200.0);
    let mut tile = PatternDef::new("Tile", vec![Arc::new(n)]);
    tile.tile = whole;
    d.patterns.push(tile);
    let filled = Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0);
    let filled = Node::path(d.alloc_id(), shapes::rectangle(whole), filled);
    symbol(&mut d, "Filled", filled);
    let n = instance(&mut d, "Filled", Affine::scale_non_uniform(1.0, 0.9));
    add(&mut d, n);
    case("in a pattern", d);

    assert_drawn_alike(cases);
}

/// Type with an inline graphic of a symbol of [`lines`], on the page or in a symbol "Type" that an
/// instance places with `outer`.
fn inline_lines(brush: Option<&str>, outer: Option<Affine>) -> Document {
    let mut d = page();
    let mut art = lines(&mut d, brush, natural().inverse());
    art.appearance.stroke_mut().unwrap().width = 1.5;
    symbol(&mut d, "Lines", art);
    d.unknown.insert(SYMBOL_SIZES.into(), json!({ "Lines": [170.0, 120.0] }));
    let style = CharStyle { size: 60.0, ..Default::default() };
    let mut t = TextObject::point((30.0, 80.0).into(), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("Lines"), style)];
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    if let Some(xf) = outer {
        symbol(&mut d, "Type", text);
        text = instance(&mut d, "Type", xf);
    }
    add(&mut d, text);
    d
}

#[test]
fn brush_art_in_type_is_as_thick_as_on_the_canvas() {
    let outers = [
        ("on the page", None),
        ("stretched", Some(Affine::scale_non_uniform(1.0, 2.0))),
        ("enlarged", Some(Affine::scale(1.5))),
        ("flipped", Some(about_center(Affine::scale_non_uniform(-1.0, 1.0)))),
        ("turned", Some(Affine::rotate(0.3))),
    ];
    let cases = ["Art", "Calligraphic"]
        .into_iter()
        .flat_map(|brush| outers.map(|(placed, outer)| (format!("{brush}, in type {placed}"), inline_lines(Some(brush), outer))));
    assert_drawn_alike(cases);
}

/// Stretching brushed art means writing it once per instance; other filled art stays shared.
#[test]
fn stretched_symbols_without_a_brush_still_share_their_art() {
    let stretch = Affine::scale_non_uniform(0.5, 0.25);
    let uses = |d: &Document| export(d, &ExportOptions::default()).matches("<use ").count();
    let mut d = page();
    symbol(&mut d, "Box", black_box(100.0, 50.0));
    for y in [0.0, 60.0, 120.0] {
        let n = instance(&mut d, "Box", Affine::translate((10.0, y)) * stretch);
        add(&mut d, n);
    }
    assert_eq!(uses(&d), 3, "filled art");
    let shared_type = |brush| export(&inline_lines(brush, Some(stretch)), &ExportOptions::default()).contains("<symbol id=\"Type\"");
    assert!(shared_type(None), "type that shows art without a brush");
    assert!(!shared_type(Some("Art")), "type that shows brushed art");
}
