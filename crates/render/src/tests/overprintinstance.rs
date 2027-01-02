//! Overprinting symbol art that an instance recolors, in Separations Preview and Overprint Preview: it
//! overprints or knocks out by the color that the instance draws it in, as on printed plates.

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic, Colorization};
use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, ColorMode, Document, Effect, EnvelopeKind, Knockout, Node, NodeId, NodeKind, RepeatKind, RepeatSpec, Symbol, SymbolOverride, TileType,
};

use crate::{Arc, RenderOptions, Renderer, proof};

const PAGE: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

fn cmyk(c: f32, m: f32, y: f32) -> Paint {
    Paint::solid(Color::cmyk(c, m, y, 0.0))
}

fn white() -> Paint {
    cmyk(0.0, 0.0, 0.0)
}

fn magenta() -> Paint {
    cmyk(0.0, 1.0, 0.0)
}

fn white_ink() -> Paint {
    Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 0.0), swatch: Some("White Ink".into()), tint: 1.0 }
}

/// The page as a path filled with `fill`.
fn sheet(fill: Paint) -> Node {
    Node::path(NodeId(900), shapes::rectangle(PAGE), Appearance::basic(fill, Paint::None, 0.0))
}

fn overprinting(mut n: Node) -> Node {
    n.appearance.items.iter_mut().for_each(|i| *i.overprint_mut() = true);
    n
}

fn instance(symbol: &str) -> Node {
    Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
}

fn recolored(mut n: Node, change: SymbolOverride) -> Node {
    n.extras_mut().symbol_overrides = vec![change];
    n
}

/// A page of 100% cyan with the spot color "White Ink", below `top`. Symbol "Mark" has the art `mark`, and
/// symbol "Holder" holds `held`.
fn over_cyan(mark: Node, held: Node, top: Node) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.color_mode = ColorMode::Cmyk;
    assert!(d.setup.discard_white_overprint, "on by default");
    d.swatches.push(Swatch { name: "White Ink".into(), paint: white(), global: true, spot: true });
    d.symbols.push(Symbol { dynamic: true, name: "Mark".into(), art: Arc::new(mark) });
    d.symbols.push(Symbol { dynamic: true, name: "Holder".into(), art: Arc::new(Node::group(NodeId(902), vec![Arc::new(held)])) });
    let layer = d.layers[0].id;
    for mut n in [sheet(cmyk(1.0, 0.0, 0.0)), top] {
        n.id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

/// The cyan and magenta in the middle of `d` in percent, and whether Overprint Preview shows cyan there.
fn shown(d: &Document) -> ([f64; 2], bool) {
    let mut r = Renderer::new();
    let inks = ["Cyan", "Magenta"]
        .map(|plate| proof::sample_plate(&mut r, d, &proof::ProofSetup::default(), plate, Point::new(50.0, 50.0)).unwrap().round());
    let opts = RenderOptions { overprint_preview: true, background: Some([255, 255, 255, 255]), ..Default::default() };
    // Only cyan takes the red away.
    (inks, r.render(d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 50)[0] < 128)
}

/// An instance's own fill and its stain decide, for the instance by itself, with an effect, in another symbol
/// and when an instance of that symbol gives the color. Without them the symbol's own color does.
#[test]
fn recolored_symbol_art_overprints_by_the_color_it_is_drawn_in() {
    for (own, given, cyan, magenta_ink) in [
        (white(), None, 0.0, 0.0),
        (magenta(), None, 100.0, 100.0),
        (white(), Some(magenta()), 100.0, 100.0),
        (magenta(), Some(white()), 0.0, 0.0),
        (magenta(), Some(white_ink()), 100.0, 0.0),
    ] {
        let fill = || SymbolOverride { fill: given.clone(), ..Default::default() };
        let mut stained = instance("Mark");
        if let Some(paint) = given.clone() {
            stained.appearance.set_fill(paint);
        }
        let mut moved = recolored(instance("Mark"), fill());
        moved.appearance.effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true }];
        let plain = || instance("Mark");
        for (what, held, top) in [
            ("its own fill", plain(), recolored(plain(), fill())),
            ("a stain", plain(), stained),
            ("a moved copy", plain(), moved),
            ("in another symbol", recolored(plain(), fill()), instance("Holder")),
            ("from the symbol around it", plain(), recolored(instance("Holder"), SymbolOverride { path: vec![0], ..fill() })),
        ] {
            let d = over_cyan(overprinting(sheet(own.clone())), held, top);
            assert_eq!(shown(&d), ([cyan, magenta_ink], cyan > 0.0), "{what}: {own:?} given {given:?}");
        }
    }
}

/// With Discard White Overprint off, the white that an instance gives leaves the cyan. Art that does not
/// overprint knocks out in any color.
#[test]
fn a_recolored_instance_follows_the_overprint_settings() {
    for (overprints, discards, given, cyan) in
        [(true, true, white(), 0.0), (true, false, white(), 100.0), (false, false, white(), 0.0), (false, true, magenta(), 0.0)]
    {
        let art = if overprints { overprinting(sheet(magenta())) } else { sheet(white()) };
        let top = recolored(instance("Mark"), SymbolOverride { fill: Some(given.clone()), ..Default::default() });
        let mut d = over_cyan(art, instance("Mark"), top);
        d.setup.discard_white_overprint = discards;
        let (inks, shows_cyan) = shown(&d);
        assert_eq!((inks[0], shows_cyan), (cyan, cyan > 0.0), "overprints {overprints}, discards {discards}, {given:?}");
    }
}

/// On the Cyan plate, an overprinting square that an instance paints magenta leaves 50% cyan as it is in a group
/// that blends, as the same square without a symbol does. In a knockout group over white it hides the solid cyan
/// member below it.
#[test]
fn a_recolored_instance_in_a_blending_group_leaves_the_inks_below_it() {
    for (mode, knockout, below) in [(BlendMode::Screen, false, 0.5), (BlendMode::Multiply, false, 0.5), (BlendMode::Multiply, true, 0.0)] {
        for from_symbol in [true, false] {
            let recolor = SymbolOverride { fill: Some(magenta()), ..Default::default() };
            let mut member = if from_symbol { recolored(instance("Mark"), recolor) } else { overprinting(sheet(magenta())) };
            member.id = NodeId(905);
            let mut sibling = sheet(cmyk(1.0, 0.0, 0.0));
            sibling.visible = knockout;
            let mut group = Node::group(NodeId(904), vec![Arc::new(sibling), Arc::new(member)]);
            group.blend = mode;
            group.knockout = if knockout { Knockout::On } else { Knockout::Off };
            let mut d = over_cyan(overprinting(sheet(white())), instance("Mark"), group);
            let under = d.layers[0].children().unwrap()[0].id;
            d.node_mut(under).unwrap().appearance.set_fill(cmyk(below, 0.0, 0.0));
            let ([cyan, _], _) = shown(&d);
            let expected = f64::from(below) * 100.0;
            assert!((cyan - expected).abs() <= 1.0, "{mode:?}, knockout {knockout}, from a symbol {from_symbol}: {cyan}");
        }
    }
}

/// On the Cyan plate, a square of a symbol with a blend mode of its own hides the cyan member below it in a
/// knockout group over white, when its instance paints it magenta or gray. So does an instance in a Repeat or an
/// envelope, and one in a symbol that these show.
#[test]
fn recolored_art_that_blends_knocks_out_in_a_knockout_group() {
    let gray = Paint::solid(Color::Gray { k: 0.5 });
    let live = |kind| Node::new(NodeId(906), kind);
    let in_repeat = |n: Node| {
        let kind =
            RepeatKind::Grid { h_spacing: 0.0, v_spacing: 0.0, rows: 1, cols: 1, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
        live(NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(n)] }))
    };
    // The unpainted page gives the envelope its size.
    let in_envelope = |n: Node| {
        live(NodeKind::Envelope {
            content: vec![Arc::new(Node::group(NodeId(907), vec![Arc::new(sheet(Paint::None)), Arc::new(n)]))],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        })
    };
    for (what, given) in [("object", magenta()), ("fill", gray.clone()), ("object", gray)] {
        let mut mark = overprinting(sheet(white()));
        if what == "object" {
            mark.blend = BlendMode::Multiply;
        } else {
            mark.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        }
        let direct = || recolored(instance("Mark"), SymbolOverride { fill: Some(given.clone()), ..Default::default() });
        for (place, member) in [
            ("by itself", direct()),
            ("in a Repeat", in_repeat(direct())),
            ("in a symbol in a Repeat", in_repeat(instance("Holder"))),
            ("in an envelope", in_envelope(direct())),
            ("in a symbol in an envelope", in_envelope(instance("Holder"))),
        ] {
            let mut group = Node::group(NodeId(904), vec![Arc::new(sheet(cmyk(1.0, 0.0, 0.0))), Arc::new(member)]);
            group.knockout = Knockout::On;
            let mut d = over_cyan(mark.clone(), direct(), group);
            let under = d.layers[0].children().unwrap()[0].id;
            d.node_mut(under).unwrap().appearance.set_fill(white());
            assert!(shown(&d).0[0] <= 1.0, "{what} {place} given {given:?}");
        }
    }
}

/// The stroke color that an instance gives decides for a brush that draws in it, and for one whose art takes
/// tints of it, also under an effect. A brush with art in colors of its own overprints by the colors of that art.
#[test]
fn a_recolored_brushed_stroke_overprints_as_its_brush_draws() {
    let pen = || BrushKind::Calligraphic(Calligraphic { size: 20.0, ..Default::default() });
    let yellow = || BrushKind::Art(ArtBrush { art: sheet(cmyk(0.0, 0.0, 1.0)), colorization: Colorization::None, ..Default::default() });
    let tints = || BrushKind::Art(ArtBrush { art: sheet(cmyk(0.0, 1.0, 0.0)), colorization: Colorization::Tints, ..Default::default() });
    for (what, kind, own, given, cyan) in [
        ("feathered tints", tints(), magenta(), white(), 0.0),
        ("feathered tints", tints(), white(), magenta(), 100.0),
        ("pen", pen(), white(), magenta(), 100.0),
        ("pen", pen(), magenta(), white(), 0.0),
        ("yellow art", yellow(), white(), magenta(), 100.0),
        ("yellow art", yellow(), magenta(), white(), 100.0),
    ] {
        let line = shapes::line(Point::new(0.0, 50.0), Point::new(100.0, 50.0));
        let mut line = overprinting(Node::path(NodeId(903), line, Appearance::basic(Paint::None, own.clone(), 1.0)));
        let stroke = line.appearance.stroke_mut().unwrap();
        stroke.brush = Some("Bar".into());
        if what.starts_with("feathered") {
            stroke.effects = vec![Effect { id: "stylize.feather".into(), params: serde_json::json!({"radius": 5}), visible: true }];
        }
        let top = recolored(instance("Mark"), SymbolOverride { stroke: Some(given.clone()), ..Default::default() });
        let mut d = over_cyan(line, instance("Mark"), top);
        vectorcraft_brush::store(&mut d, &[Brush { name: "Bar".into(), kind }]);
        let (inks, shows_cyan) = shown(&d);
        assert_eq!((inks[0], shows_cyan), (cyan, cyan > 0.0), "{what}: {own:?} given {given:?}");
    }
}
