//! The art of a brush on an overprinting stroke in Separations Preview and Overprint Preview: each paint of
//! it overprints by itself, as on the printed plates.

use std::collections::BTreeSet;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, SubPath, shapes};
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic, Colorization, PatternBrush, Scatter};
use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
use vectorcraft_doc::overprint::{DiscardWhite, clear_appearance_overprints, darken_overprints};
use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
use vectorcraft_doc::{
    Appearance, AppearanceItem, BrushPlate, ColorMode, Document, Effect, FillLayer, Knockout, Node, NodeId, NodeKind, OpacityMask, StrokeLayer,
    Symbol,
};
use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_PPEM, colour_bitmap_font_as, colr_family, colr_font, solid_png};

use crate::{Arc, RenderOptions, Renderer, proof};

const PAGE: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

fn filled(id: u64, r: Rect, fill: Paint) -> Node {
    Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0))
}

fn cmyk(c: f32, m: f32, y: f32, k: f32) -> Paint {
    Paint::solid(Color::cmyk(c, m, y, k))
}

fn spot(name: &str, color: Color, tint: f32) -> Paint {
    Paint::Solid { color, swatch: Some(name.into()), tint }
}

fn white_ink() -> Paint {
    spot("White Ink", Color::cmyk(0.0, 0.0, 0.0, 0.0), 1.0)
}

fn art(art: Node) -> BrushKind {
    BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() })
}

/// The kinds of brush that draw art of their own.
const KINDS: [fn(Node) -> BrushKind; 3] = [
    art,
    |art| BrushKind::Scatter(Scatter { art, spacing: (100.0, 100.0), ..Default::default() }),
    |side| BrushKind::Pattern(PatternBrush { side, colorization: Colorization::None, ..Default::default() }),
];

/// A page with 100% magenta on its left half and the spot color "Red Ink" on its right half, below an
/// overprinting stroke. Its brush covers the page with 50% black, and that with `top` but for 20 at each side.
fn under_brush(kind: impl Fn(Node) -> BrushKind, top: Paint) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.color_mode = ColorMode::Cmyk;
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    for (name, color) in [("Red Ink", red), ("White Ink", Color::cmyk(0.0, 0.0, 0.0, 0.0))] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    let mut line = Node::path(
        NodeId(903),
        shapes::line(Point::new(0.0, 50.0), Point::new(100.0, 50.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
    );
    let stroke = line.appearance.stroke_mut().unwrap();
    (stroke.brush, stroke.overprint) = (Some("Bar".into()), true);
    let halves = [(Rect::new(0.0, 0.0, 50.0, 100.0), cmyk(0.0, 1.0, 0.0, 0.0)), (Rect::new(50.0, 0.0, 100.0, 100.0), spot("Red Ink", red, 1.0))];
    let layer = d.layers[0].id;
    for mut n in halves.map(|(r, fill)| filled(0, r, fill)).into_iter().chain([line]) {
        n.id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let members = [filled(901, PAGE, cmyk(0.0, 0.0, 0.0, 0.5)), filled(902, Rect::new(20.0, 0.0, 80.0, 100.0), top)];
    let bar = Node::group(NodeId(904), members.map(Arc::new).to_vec());
    vectorcraft_brush::store(&mut d, &[Brush { name: "Bar".into(), kind: kind(bar) }]);
    d
}

/// The brushed stroke of [`under_brush`].
fn stroke(d: &mut Document) -> &mut StrokeLayer {
    let line = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[2]);
    line.appearance.stroke_mut().unwrap()
}

/// The magenta, yellow, black and Red Ink of `d` beside the top art of the brush on the magenta, and in it on
/// the magenta and on the spot color, in percent.
fn inks(r: &mut Renderer, d: &Document) -> [[f64; 4]; 3] {
    [10.0, 35.0, 65.0].map(|x| {
        ["Magenta", "Yellow", "Black", "Red Ink"]
            .map(|plate| proof::sample_plate(r, d, &proof::ProofSetup::default(), plate, Point::new(x, 50.0)).unwrap().round())
    })
}

/// With Discard White Overprint on, a white of the brush knocks out what is below it, the document's art too.
/// With it off, the white puts no ink down and leaves all of it. One renderer shows both by turns.
#[test]
fn a_white_in_overprinting_brush_art_shows_as_it_prints() {
    let whites = [cmyk(0.0, 0.0, 0.0, 0.0), Paint::solid(Color::WHITE), Paint::solid(Color::gray(0.0))];
    for (kind, name) in KINDS.into_iter().zip(["art", "scatter", "pattern"]) {
        for white in &whites {
            let mut d = under_brush(kind, white.clone());
            let mut r = Renderer::new();
            for on in [true, false, true] {
                d.setup.discard_white_overprint = on;
                let beside = [100.0, 0.0, 50.0, 0.0];
                let want = if on { [beside, [0.0; 4], [0.0; 4]] } else { [beside, beside, [0.0, 0.0, 50.0, 100.0]] };
                assert_eq!(inks(&mut r, &d), want, "{name} brush, {white:?}, discard {on}");
            }
        }
    }
}

/// Another color of the brush leaves the black of the brush below it, and so does a white ink.
#[test]
fn a_color_in_overprinting_brush_art_leaves_the_inks_below_it() {
    for (top, yellow) in [(cmyk(0.0, 0.0, 1.0, 0.0), 100.0), (white_ink(), 0.0)] {
        let d = under_brush(art, top.clone());
        let want = [[100.0, 0.0, 50.0, 0.0], [100.0, yellow, 50.0, 0.0], [0.0, yellow, 50.0, 100.0]];
        assert_eq!(inks(&mut Renderer::new(), &d), want, "{top:?}");
    }
}

/// A brush that draws in the paint of its stroke, over the whole sampled part of the page.
fn pen() -> BrushKind {
    BrushKind::Calligraphic(Calligraphic { size: 20.0, ..Default::default() })
}

/// Under a white stroke the art that a brush has of its own overprints by its marks, with Discard White Overprint on
/// too: a color leaves the inks below it and a white knocks out. A brush that draws in the paint of the stroke knocks
/// out with it, and so does a stroke whose brush is missing.
#[test]
fn the_marks_of_a_brush_on_a_white_stroke_decide_what_knocks_out() {
    let white = || cmyk(0.0, 0.0, 0.0, 0.0);
    let mut r = Renderer::new();
    let mut shown = |top: Paint, discard_white: bool, change: &dyn Fn(&mut Document)| {
        let mut d = under_brush(art, top);
        d.setup.discard_white_overprint = discard_white;
        stroke(&mut d).paint = white();
        change(&mut d);
        inks(&mut r, &d)
    };
    let with_pen = |d: &mut Document| vectorcraft_brush::store(d, &[Brush { name: "Bar".into(), kind: pen() }]);
    let without_brush = |d: &mut Document| {
        (stroke(d).brush, stroke(d).width) = (Some("Gone".into()), 20.0);
    };
    let (beside, on_spot) = ([100.0, 0.0, 50.0, 0.0], [0.0, 0.0, 50.0, 100.0]);
    for on in [true, false] {
        let yellow = [beside, [100.0, 100.0, 50.0, 0.0], [0.0, 100.0, 50.0, 100.0]];
        assert_eq!(shown(cmyk(0.0, 0.0, 1.0, 0.0), on, &|_| {}), yellow, "a yellow mark, discard {on}");
        let want = if on { [beside, [0.0; 4], [0.0; 4]] } else { [beside, beside, on_spot] };
        assert_eq!(shown(white(), on, &|_| {}), want, "a white mark, discard {on}");
        let below = [[100.0, 0.0, 0.0, 0.0], [100.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 100.0]];
        let knocked_out = if on { [[0.0; 4]; 3] } else { below };
        assert_eq!(shown(white(), on, &with_pen), knocked_out, "pen, discard {on}");
        assert_eq!(shown(white(), on, &without_brush), knocked_out, "missing brush, discard {on}");
    }
}

/// Which tiles a Pattern brush draws depends on the path, and that of a compound path is in its members. Under a white
/// stroke its tiles decide there as they do along a plain path.
#[test]
fn the_tiles_along_a_compound_path_decide_what_a_white_stroke_knocks_out() {
    let (white, yellow) = (cmyk(0.0, 0.0, 0.0, 0.0), cmyk(0.0, 0.0, 1.0, 0.0));
    let beside = [100.0, 0.0, 50.0, 0.0];
    for (name, top, want) in [
        ("a yellow mark", yellow, [beside, [100.0, 100.0, 50.0, 0.0], [0.0, 100.0, 50.0, 100.0]]),
        ("a white mark", white.clone(), [beside, [0.0; 4], [0.0; 4]]),
    ] {
        let mut d = under_brush(KINDS[2], top);
        d.setup.discard_white_overprint = true;
        stroke(&mut d).paint = white.clone();
        assert_eq!(inks(&mut Renderer::new(), &d), want, "{name} along a path");
        let id = d.alloc_id();
        let line = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[2]);
        let member = Node::new(id, line.kind.clone());
        line.kind = NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero };
        assert_eq!(inks(&mut Renderer::new(), &d), want, "{name} along a compound path");
    }
}

/// A renderer that has drawn a white stroke follows a change of its brush, which decides whether the stroke knocks out.
#[test]
fn a_changed_brush_decides_again_what_a_white_stroke_knocks_out() {
    let mut d = under_brush(art, cmyk(0.0, 0.0, 1.0, 0.0));
    stroke(&mut d).paint = cmyk(0.0, 0.0, 0.0, 0.0);
    let mut r = Renderer::new();
    let mut magenta = |kind: BrushKind| {
        vectorcraft_brush::store(&mut d, &[Brush { name: "Bar".into(), kind }]);
        proof::sample_plate(&mut r, &d, &proof::ProofSetup::default(), "Magenta", Point::new(35.0, 50.0)).unwrap().round()
    };
    let yellow = art(filled(904, PAGE, cmyk(0.0, 0.0, 1.0, 0.0)));
    assert_eq!([magenta(pen()), magenta(yellow), magenta(pen())], [0.0, 100.0, 0.0]);
}

/// Don't Fill Open Paths hides the fills of the open paths in a brush too. With an open yellow mark beside white ones, the
/// setting changes whether the brush has ink, so a renderer that has drawn the white stroke decides again.
#[test]
fn dont_fill_open_paths_decides_again_what_a_white_stroke_knocks_out() {
    let white = cmyk(0.0, 0.0, 0.0, 0.0);
    let corners = [(20.0, 0.0), (80.0, 0.0), (80.0, 100.0), (20.0, 100.0)].map(|(x, y)| Point::new(x, y));
    let look = Appearance::basic(cmyk(0.0, 0.0, 1.0, 0.0), Paint::None, 0.0);
    let open = Node::path(NodeId(905), PathData::single(SubPath::polyline(&corners, false)), look);
    let [left, right] = [(906, 0.0), (907, 80.0)].map(|(id, x)| filled(id, Rect::new(x, 0.0, x + 20.0, 100.0), white.clone()));
    let marks = Node::group(NodeId(908), [left, open, right].map(Arc::new).to_vec());
    let mut d = under_brush(|_| art(marks.clone()), Paint::None);
    d.setup.discard_white_overprint = true;
    stroke(&mut d).paint = white;
    let mut r = Renderer::new();
    for hidden in [true, false, true] {
        d.setup.dont_fill_open_paths = hidden;
        let yellow = if hidden { 0.0 } else { 100.0 };
        let want = [[0.0; 4], [100.0, yellow, 0.0, 0.0], [0.0, yellow, 0.0, 100.0]];
        assert_eq!(inks(&mut Renderer::new(), &d), want, "a new renderer, open fills hidden: {hidden}");
        // What is kept for the next frame is for one plate.
        let magenta = proof::sample_plate(&mut r, &d, &proof::ProofSetup::default(), "Magenta", Point::new(35.0, 50.0)).unwrap().round();
        assert_eq!(magenta, 100.0, "the same renderer, open fills hidden: {hidden}");
    }
}

/// Editing the symbol a brush draws changes whether its marks overprint under a white stroke.
#[test]
fn a_changed_symbol_decides_again_what_a_white_stroke_knocks_out() {
    let white = cmyk(0.0, 0.0, 0.0, 0.0);
    let instance = Node::new(NodeId(904), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let mut d = under_brush(
        |_| BrushKind::Scatter(Scatter { art: instance.clone(), spacing: (100.0, 100.0), colorization: Colorization::None, ..Default::default() }),
        Paint::None,
    );
    d.setup.discard_white_overprint = true;
    stroke(&mut d).paint = white.clone();
    let bounds = Rect::new(-10.0, -10.0, 10.0, 10.0);
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(filled(905, bounds, white.clone())), dynamic: false });
    let mut r = Renderer::new();
    let mut magenta =
        |d: &Document| proof::sample_plate(&mut r, d, &proof::ProofSetup::default(), "Magenta", Point::new(45.0, 50.0)).unwrap().round();
    assert_eq!([magenta(&d), magenta(&d)], [0.0, 0.0]);
    d.symbols[0].art = Arc::new(filled(905, bounds, cmyk(0.0, 0.0, 1.0, 0.0)));
    assert_eq!([magenta(&d), magenta(&d)], [100.0, 100.0]);
    d.symbols[0].art = Arc::new(filled(905, bounds, white));
    assert_eq!(magenta(&d), 0.0);
}

/// A font that is added later can draw a white letter of a brush as a color glyph, which overprints under a white stroke.
#[test]
fn an_added_font_decides_again_what_a_white_stroke_knocks_out() {
    let _adding = crate::tests_fontchange::adding_fonts();
    let family = "Brush Overprint Font Change";
    let white = cmyk(0.0, 0.0, 0.0, 0.0);
    let style = CharStyle { font_family: family.into(), size: 55.0, fill: white.clone(), ..Default::default() };
    let text = TextObject::point(Point::new(5.0, 70.0), &COLOUR_CHAR.to_string(), style);
    let letters = Node::new(NodeId(905), NodeKind::Text(Box::new(text)));
    let marks = Node::group(NodeId(906), vec![Arc::new(filled(907, PAGE, Paint::None)), Arc::new(letters)]);
    let mut d = under_brush(|_| KINDS[1](marks.clone()), Paint::None);
    d.setup.discard_white_overprint = true;
    stroke(&mut d).paint = white;
    let draw = |renderer: &mut Renderer, plate: &str| {
        let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
        let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
        renderer.render(&d, 100, 100, Affine::IDENTITY, &opts)
    };
    let mut renderer = Renderer::new();
    let fallback = draw(&mut renderer, "Magenta");
    let png = solid_png(COLOUR_PPEM.into(), [0, 255, 255, 255]);
    assert!(vectorcraft_text::FontDb::global().add_font(colour_bitmap_font_as(family, true, &png).unwrap()) > 0);
    let magenta = draw(&mut renderer, "Magenta");
    let mut fresh = Renderer::new();
    assert!(magenta.pixels == draw(&mut fresh, "Magenta").pixels, "the next frame draws as a new renderer does");
    let cyan = draw(&mut fresh, "Cyan");
    let under_glyph: Vec<_> = (0..100)
        .flat_map(|y| (0..48).map(move |x| (x, y)))
        .filter(|&(x, y)| cyan.pixel(x, y)[0] < 200)
        .map(|(x, y)| (fallback.pixel(x, y)[0], magenta.pixel(x, y)[0]))
        .collect();
    assert!(!under_glyph.is_empty(), "the glyph prints Cyan");
    assert!(under_glyph.iter().any(|&(before, _)| before > 250), "the fallback letter knocks out Magenta");
    assert!(under_glyph.iter().all(|&(_, after)| after < 5), "the color glyph leaves Magenta");
}

/// `d` with its overprints simulated, as a composite print has them: darkened, with no marks left on the rows.
fn simulated(mut d: Document) -> Document {
    let white = DiscardWhite::of(&d);
    let brushes = vectorcraft_brush::BrushLookup::default();
    for mut layer in std::mem::take(&mut d.layers) {
        darken_overprints(&mut layer, &white, &d.images, &|n, st| brushes.marks_overprint(&d, n, st, &mut |p| white.discards(p)));
        clear_appearance_overprints(&mut layer);
        d.layers.push(layer);
    }
    d
}

/// A document that prints its overprints simulated shows the marks of a brush the same without a preview: a white
/// covers what is below it, and the paints and letters beside one darken it.
#[test]
fn simulated_overprints_darken_the_marks_of_a_brush() {
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let mut d = under_brush(art, cmyk(0.0, 0.0, 0.0, 0.0));
    stroke(&mut d).paint = cmyk(0.0, 0.0, 0.0, 0.0);
    let shown = Renderer::new().render(&simulated(d), 100, 100, Affine::IDENTITY, &opts);
    assert_eq!([35, 65].map(|x| shown.pixel(x, 50)), [[255; 4]; 2], "the white mark");
    assert!(shown.pixel(10, 50)[1] < 60, "the black of the brush leaves the magenta: {:?}", shown.pixel(10, 50));

    let style = |fill: Paint| CharStyle { font_family: "Source Sans 3".into(), size: 55.0, fill, ..Default::default() };
    let mut text = TextObject::point(Point::new(5.0, 70.0), "H", style(cmyk(1.0, 0.0, 0.0, 0.0)));
    text.runs.push(TextRun::new("  H", style(cmyk(0.0, 0.0, 0.0, 0.0))));
    let letters = Node::new(NodeId(905), NodeKind::Text(Box::new(text)));
    let marks = Node::group(NodeId(906), vec![Arc::new(filled(907, PAGE, Paint::None)), Arc::new(letters)]);
    let d = under_brush(|_| KINDS[1](marks.clone()), Paint::None);
    // Without a preview the cyan letter covers the magenta. With the overprint simulated, those pixels show both inks. At an
    // edge of the letter they can hold a little less of the cyan.
    let [covering, shown] = [d.clone(), simulated(d)].map(|d| Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts));
    let [cyan, both] = [0.0, 1.0].map(|magenta| Color::cmyk(1.0, magenta, 0.0, 0.0).to_rgba8(1.0));
    let near = |a: [u8; 4], b: [u8; 4], most: u8| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= most);
    let on_magenta = (0..100).flat_map(|y| (0..48).map(move |x| (x, y)));
    let letter: BTreeSet<[u8; 4]> = on_magenta.filter(|&(x, y)| near(covering.pixel(x, y), cyan, 1)).map(|(x, y)| shown.pixel(x, y)).collect();
    assert!(!letter.is_empty() && letter.iter().all(|&pixel| near(pixel, both, 8)), "the cyan letter leaves the magenta: {letter:?}, not {both:?}");
    assert!((0..100).any(|y| (52..100).any(|x| shown.pixel(x, y) == [255; 4])), "the white letter covers the spot color");
}

/// Overprinting brush art at half opacity leaves the inks below it, and a white of it knocks out half of
/// them, in more nested isolated groups than are drawn offscreen too.
#[test]
fn half_opaque_overprinting_brush_art_in_nested_groups_leaves_the_inks_below_it() {
    let grouped = |top: Paint, depth: u64| {
        let mut d = under_brush(art, top);
        stroke(&mut d).opacity = 0.5;
        for id in (0..depth).map(|i| NodeId(920 + i)) {
            let members = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
            let mut group = Node::group(id, std::mem::take(members));
            group.isolate = true;
            members.push(Arc::new(group));
        }
        inks(&mut Renderer::new(), &d)
    };
    for depth in [0, 1, 8] {
        let want = [[100.0, 0.0, 25.0, 0.0], [100.0, 50.0, 25.0, 0.0], [0.0, 50.0, 25.0, 100.0]];
        assert_eq!(grouped(cmyk(0.0, 0.0, 1.0, 0.0), depth), want, "in {depth} groups");
        let white = grouped(cmyk(0.0, 0.0, 0.0, 0.0), depth);
        assert_eq!(white[1..], [[50.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 50.0]], "a white, in {depth} groups");
    }
}

/// A stroke at half opacity, or an object at half opacity with that stroke, fades its art as a whole over the art
/// below.
#[test]
fn half_opaque_overprinting_brush_art_knocks_out_half() {
    for of_object in [false, true] {
        let mut d = under_brush(art, cmyk(0.0, 0.0, 0.0, 0.0));
        if of_object {
            Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[2]).opacity = 0.5;
        } else {
            stroke(&mut d).opacity = 0.5;
        }
        let want = [[100.0, 0.0, 25.0, 0.0], [50.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 50.0]];
        assert_eq!(inks(&mut Renderer::new(), &d), want, "of the object: {of_object}");
    }
}

/// A fill that the brush's group has of its own overprints as the fills of its members do, but for a white that
/// knocks out.
#[test]
fn a_fill_of_the_group_in_overprinting_brush_art_leaves_the_inks_below_it() {
    let filled_group = |fill: Paint| {
        move |mut n: Node| {
            n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(fill.clone())));
            art(n)
        }
    };
    let mut r = Renderer::new();
    let d = under_brush(filled_group(cmyk(0.0, 0.0, 1.0, 0.0)), cmyk(0.0, 0.0, 0.0, 0.2));
    assert_eq!(inks(&mut r, &d), [[100.0, 100.0, 50.0, 0.0], [100.0, 100.0, 50.0, 0.0], [0.0, 100.0, 50.0, 100.0]]);
    for isolate in [false, true] {
        let white = filled_group(cmyk(0.0, 0.0, 0.0, 0.0));
        let isolated = |mut n: Node| {
            n.isolate = isolate;
            white(n)
        };
        let mut d = under_brush(isolated, cmyk(0.0, 0.0, 0.0, 0.2));
        assert_eq!(inks(&mut r, &d), [[0.0; 4]; 3], "a discarded white, isolated {isolate}");
        d.setup.discard_white_overprint = false;
        assert_eq!(inks(&mut r, &d)[2][3], 100.0, "an overprinting white, isolated {isolate}");
    }
    // As the only paint of a see-through or masked group, and of one in another see-through group.
    let half = |mut n: Node| {
        n.opacity = 0.5;
        n
    };
    let masked = |mut n: Node| {
        let white = filled(910, Rect::new(-50.0, -50.0, 150.0, 150.0), Paint::solid(Color::WHITE));
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
        n
    };
    let in_half = |n: Node| half(Node::group(NodeId(908), vec![Arc::new(half(n))]));
    type Change<'a> = &'a dyn Fn(Node) -> Node;
    let cases: [(&str, Change, f64); _] = [("see-through", &half, 50.0), ("masked", &masked, 100.0), ("in a see-through group", &in_half, 25.0)];
    for (what, change, yellow) in cases {
        let only_fill = |mut n: Node| {
            for member in n.children_mut().unwrap() {
                Arc::make_mut(member).appearance.items.clear();
            }
            n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(cmyk(0.0, 0.0, 1.0, 0.0))));
            art(change(n))
        };
        let on_magenta = [100.0, yellow, 0.0, 0.0];
        assert_eq!(inks(&mut r, &under_brush(only_fill, Paint::None)), [on_magenta, on_magenta, [0.0, yellow, 0.0, 100.0]], "{what}");
    }
}

/// An effect that makes pixels draws the object over nothing: the pixels darken what is below them. With a white
/// that knocks out in it, the object covers what is below.
#[test]
fn pixels_in_overprinting_brush_art_leave_the_inks_below_them() {
    let effects = [
        ("rasterize", serde_json::json!({"background": "transparent"})),
        ("blur.gaussian", serde_json::json!({"radius": 1})),
        ("stylize.feather", serde_json::json!({"radius": 1})),
    ];
    for (id, params) in effects {
        // On the box over the bar, and on the group of both.
        for on_group in [false, true] {
            let with_effect = |mut n: Node| {
                let object = if on_group { &mut n } else { Arc::make_mut(&mut n.children_mut().unwrap()[1]) };
                object.appearance.effects.push(Effect { id: id.into(), params: params.clone(), visible: true });
                art(n)
            };
            let [_, on_magenta, on_spot] = inks(&mut Renderer::new(), &under_brush(with_effect, cmyk(0.0, 0.0, 1.0, 0.0)));
            let close = |a: f64, b: f64| (a - b).abs() <= 1.0;
            let kept = [on_magenta[0], on_magenta[1], on_spot[1], on_spot[3]].map(|ink| close(ink, 100.0));
            assert_eq!(kept, [true; 4], "{id}, on the group {on_group}: {on_magenta:?}, {on_spot:?}");
            let [_, on_magenta, on_spot] = inks(&mut Renderer::new(), &under_brush(with_effect, cmyk(0.0, 0.0, 0.0, 0.0)));
            assert_eq!([on_magenta, on_spot].map(|v| v.map(|ink| close(ink, 0.0))), [[true; 4]; 2], "{id}, on the group {on_group}: white");
        }
    }
}

/// Type in a brush leaves the inks below it, with its inline symbols, and so do paths, in every group that is drawn
/// apart from what is below it, and when the type the brush was made from, which doesn't overprint, is still on the
/// page. With a white that knocks out in the type, its other characters do.
#[test]
fn art_drawn_apart_in_overprinting_brush_art_leaves_the_inks_below_it() {
    let style = |fill: Paint| CharStyle { font_family: "Source Sans 3".into(), size: 60.0, fill, ..Default::default() };
    let yellow = || cmyk(0.0, 0.0, 1.0, 0.0);
    let typed = |runs: Vec<TextRun>| {
        let mut text = TextObject::point(Point::new(0.0, 60.0), "", style(yellow()));
        text.runs = runs;
        text.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).bounds);
        Node::new(NodeId(905), NodeKind::Text(Box::new(text)))
    };
    let letter = |fill: Paint| TextRun::new("H", style(fill));
    let plain = |id: u64, fill: Paint| filled(id, Rect::new(0.0, 0.0, 60.0, 60.0), fill);
    let wide = |id: u64, fill: Paint| filled(id, Rect::new(-50.0, -50.0, 150.0, 150.0), fill);
    // In blue, which has no yellow: only the art itself shows on the Yellow plate.
    let shadow = || {
        let params = serde_json::json!({"x": 5, "y": 5, "blur": 0, "opacity": 75, "color": "#0000ff"});
        Effect { id: "stylize.dropShadow".into(), params, visible: true }
    };
    // Type with it is drawn as outlines.
    let offset = || Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 1}), visible: true };
    // What draws an object, or a group around it, apart from what is below.
    type Change<'a> = &'a dyn Fn(&mut Node);
    let apart: [(&str, Change); _] = [
        ("as it is", &|_| {}),
        ("see-through", &|n| n.opacity = 0.5),
        ("masked", &|n| n.extras_mut().mask = Some(Box::new(OpacityMask::new(wide(910, Paint::solid(Color::WHITE)), true)))),
        ("isolated", &|n| n.isolate = true),
        ("a knockout group", &|n| n.knockout = Knockout::On),
        ("with a shadow", &|n| n.appearance.effects.push(shadow())),
        ("with an Offset Path", &|n| n.appearance.effects.push(offset())),
        ("clipped", &|n| {
            if let NodeKind::Group { children, clip } = &mut n.kind {
                // Its box places the copies of the brush.
                let mut path = filled(911, Rect::new(-20.0, -20.0, 137.0, 80.0), Paint::None);
                path.set_clipping_path(true);
                children.push(Arc::new(path));
                *clip = true;
            }
        }),
    ];
    let objects = [
        ("an inline symbol", typed(vec![TextRun::inline(InlineArt::new("Dot"), style(yellow()))])),
        ("letters", typed(vec![letter(yellow()), letter(yellow())])),
        ("a path", plain(906, yellow())),
        ("letters around a white one", typed(vec![letter(yellow()), letter(cmyk(0.0, 0.0, 0.0, 0.0)), letter(yellow())])),
        (
            "an inline symbol beside a white letter",
            typed(vec![TextRun::inline(InlineArt::new("Dot"), style(yellow())), letter(cmyk(0.0, 0.0, 0.0, 0.0))]),
        ),
    ];
    let mut arts = vec![];
    for (what, object) in &objects {
        for (how, change) in apart {
            // In an isolated group with such a white, everything knocks out, as on the PDF plates. The symbol beside
            // a white one is there for its outlines.
            let left_out = match *what {
                "letters around a white one" => how == "isolated",
                "an inline symbol beside a white letter" => !matches!(how, "as it is" | "with an Offset Path"),
                _ => false,
            };
            if left_out {
                continue;
            }
            let (mut alone, mut group) = (object.clone(), Node::group(NodeId(908), vec![Arc::new(object.clone())]));
            change(&mut alone);
            change(&mut group);
            arts.push((format!("{what}, {how}"), alone));
            arts.push((format!("{what} in a group, {how}"), group));
        }
    }
    let mut covers = vec![];
    for (what, art) in arts {
        let mut d = under_brush(|_| BrushKind::Scatter(Scatter { art: art.clone(), spacing: (100.0, 100.0), ..Default::default() }), Paint::None);
        d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(plain(907, yellow())) });
        // The object the brush was made from, off the part of the page that is drawn.
        let mut source = art.clone();
        source.transform(Affine::translate((1000.0, 0.0)), false);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, source).unwrap();
        let ink = |plate: &str| -> Vec<u8> {
            let proof = proof::ProofSetup { separations: Some(vec![plate.to_string()]), ..Default::default() };
            let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
            let shown = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
            shown.pixels.as_chunks::<4>().0.iter().map(|p| 255 - p[0]).collect()
        };
        let [yellow, magenta, red] = ["Yellow", "Magenta", "Red Ink"].map(ink);
        // The least of the ink below where the yellow shows on a half of the page, away from the edge between them. See
        // through, it is half there.
        let least = |below: &[u8], columns: std::ops::Range<usize>| {
            let on = (0..below.len()).filter(|i| columns.contains(&(i % 100)) && yellow[*i] > 100);
            on.map(|i| below[i]).min()
        };
        let least = [least(&magenta, 0..48), least(&red, 52..100)];
        if least != [Some(255); 2] {
            covers.push(format!("{what}: {least:?}"));
        }
    }
    assert_eq!(covers, Vec::<String>::new(), "the least magenta and Red Ink below");
}

/// A color glyph overprints even when the white letter beside it knocks out.
#[test]
fn a_color_glyph_beside_a_white_letter_in_overprinting_brush_art_leaves_the_inks_below_it() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let style = CharStyle { font_family: colr_family(false).into(), size: 55.0, fill: cmyk(1.0, 0.0, 0.0, 0.0), ..Default::default() };
    let mut text = TextObject::point(Point::new(5.0, 70.0), &COLOUR_CHAR.to_string(), style.clone());
    text.runs.push(TextRun::new("  H", CharStyle { fill: cmyk(0.0, 0.0, 0.0, 0.0), ..style }));
    for outlined in [false, true] {
        let mut letters = Node::new(NodeId(905), NodeKind::Text(Box::new(text.clone())));
        if outlined {
            letters.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 1}), visible: true });
        }
        let art = Node::group(NodeId(906), vec![Arc::new(filled(907, PAGE, Paint::None)), Arc::new(letters)]);
        let d = under_brush(|_| KINDS[1](art.clone()), Paint::None);
        let mut renderer = Renderer::new();
        let [cyan, magenta, red] = ["Cyan", "Magenta", "Red Ink"].map(|plate| {
            let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
            let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
            renderer.render(&d, 100, 100, Affine::IDENTITY, &opts)
        });
        let glyph = (0..100).flat_map(|y| (0..48).map(move |x| (x, y))).filter(|&(x, y)| cyan.pixel(x, y)[0] < 55);
        let underneath: Vec<_> = glyph.map(|(x, y)| magenta.pixel(x, y)[0]).collect();
        assert!(!underneath.is_empty(), "the glyph prints Cyan, outlines {outlined}");
        assert!(underneath.iter().all(|&level| level < 5), "the glyph leaves Magenta, outlines {outlined}");
        assert!((0..100).any(|y| (52..100).any(|x| red.pixel(x, y)[0] > 250)), "the white letter knocks out Red Ink, outlines {outlined}");
    }
}

/// An isolated group of a brush darkens as one picture, with an effect of its own too: an inline symbol of type in
/// it covers the group's black, and leaves the inks below the brush.
#[test]
fn an_inline_symbol_in_an_isolated_group_of_overprinting_brush_art_covers_the_group_below_it() {
    let yellow = || cmyk(0.0, 0.0, 1.0, 0.0);
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 60.0, fill: yellow(), ..Default::default() };
    let mut text = TextObject::point(Point::new(0.0, 60.0), "", style.clone());
    text.runs = vec![TextRun::inline(InlineArt::new("Dot"), style)];
    text.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).bounds);
    let members =
        [filled(906, Rect::new(-10.0, -10.0, 70.0, 70.0), cmyk(0.0, 0.0, 0.0, 0.5)), Node::new(NodeId(905), NodeKind::Text(Box::new(text)))];
    let mut group = Node::group(NodeId(908), members.map(Arc::new).to_vec());
    group.isolate = true;
    let shadow = serde_json::json!({"x": 5, "y": 5, "blur": 0, "opacity": 75, "color": "#0000ff"});
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let effects = [None, Some(effect("stylize.dropShadow", shadow)), Some(effect("blur.gaussian", serde_json::json!({"radius": 1})))];
    // Alone, the group is a copy of the brush, and in another group it is a member of one. They are drawn on two paths.
    for (effect, in_group) in effects.iter().flat_map(|effect| [(effect, false), (effect, true)]) {
        let mut art = group.clone();
        art.appearance.effects.extend(effect.clone());
        if in_group {
            art = Node::group(NodeId(909), vec![Arc::new(art)]);
        }
        let mut d = under_brush(|_| BrushKind::Scatter(Scatter { art: art.clone(), spacing: (100.0, 100.0), ..Default::default() }), Paint::None);
        d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(filled(907, Rect::new(0.0, 0.0, 60.0, 60.0), yellow())) });
        let [_, on_magenta, on_spot] = inks(&mut Renderer::new(), &d);
        let wanted = [[100.0, 100.0, 0.0, 0.0], [0.0, 100.0, 0.0, 100.0]];
        let off = [on_magenta, on_spot].as_flattened().iter().zip(wanted.as_flattened()).any(|(ink, want)| (ink - want).abs() > 1.0);
        assert!(!off, "{effect:?}, in a group {in_group}: {on_magenta:?}, {on_spot:?}");
    }
}

/// The knockout setting has no effect on a path, whose paints overprint each other all the same.
#[test]
fn a_path_with_the_knockout_setting_in_overprinting_brush_art_overprints_paint_by_paint() {
    let two_fills = |n: Node| {
        let mut path = Node::clone(&n.children().unwrap()[0]);
        path.appearance.items.push(AppearanceItem::Fill(FillLayer::new(cmyk(0.0, 0.0, 1.0, 0.0))));
        path.knockout = Knockout::On;
        art(path)
    };
    let d = under_brush(two_fills, cmyk(0.0, 0.0, 0.0, 0.0));
    let on_magenta = [100.0, 100.0, 50.0, 0.0];
    assert_eq!(inks(&mut Renderer::new(), &d), [on_magenta, on_magenta, [0.0, 100.0, 50.0, 100.0]]);
}

/// An isolated group starts from nothing, so its members can't darken the art below it. Its picture does.
#[test]
fn an_isolated_group_in_overprinting_brush_art_darkens_as_one_picture() {
    let isolated = |mut n: Node| {
        n.isolate = true;
        art(n)
    };
    let d = under_brush(isolated, cmyk(0.0, 0.0, 1.0, 0.0));
    assert_eq!(inks(&mut Renderer::new(), &d), [[100.0, 0.0, 50.0, 0.0], [100.0, 100.0, 0.0, 0.0], [0.0, 100.0, 0.0, 100.0]]);
}

/// The magenta in percent at the points of [`inks`], on the Magenta plate of `d` for separations to PDF: its art in
/// the gray of that ink, and its brush drawn for the plate.
fn magenta_plate(d: &Document) -> [f64; 3] {
    fn separate(n: &mut Node) {
        for item in &mut n.appearance.items {
            let AppearanceItem::Fill(fill) = item else { continue };
            if let Paint::Solid { color: Color::Cmyk { m, .. }, swatch, .. } = &fill.paint {
                let paper = if swatch.is_some() { 1.0 } else { 1.0 - m };
                fill.paint = Paint::solid(Color::rgb(paper, paper, paper));
            }
        }
        for child in n.children_mut().into_iter().flatten() {
            separate(Arc::make_mut(child));
        }
    }
    let mut plate = d.clone();
    plate.layers.iter_mut().for_each(|layer| separate(Arc::make_mut(layer)));
    plate.color_mode = ColorMode::Rgb;
    plate.brush_plate = Some(BrushPlate::new(separate, Some(DiscardWhite::of(d))));
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let shown = Renderer::new().render(&plate, 100, 100, Affine::IDENTITY, &opts);
    [10, 35, 65].map(|x| (f64::from(255 - shown.pixel(x, 50)[0]) * 100.0 / 255.0).round())
}

/// A white that knocks out anywhere in the brush, also in an object in Multiply or as a group's own fill, makes an
/// isolated group of it cover the inks below, as on the plates of separations to PDF. A knockout group that isn't
/// isolated leaves them.
#[test]
fn a_group_beside_a_white_in_overprinting_brush_art_shows_as_it_prints() {
    let beside = |n: &mut Node, change: fn(&mut Node)| {
        let bar = &mut n.children_mut().unwrap()[0];
        let mut group = Node::group(NodeId(905), vec![bar.clone()]);
        change(&mut group);
        *bar = Arc::new(group);
    };
    let isolate: fn(&mut Node) = |n| n.isolate = true;
    let knockout: fn(&mut Node) = |n| n.knockout = Knockout::On;
    let multiply = |n: &mut Node| Arc::make_mut(&mut n.children_mut().unwrap()[1]).blend = BlendMode::Multiply;
    type Change<'a> = &'a dyn Fn(&mut Node);
    let multiplied = |n: &mut Node, change: fn(&mut Node)| {
        multiply(n);
        change(n);
    };
    let multiplied_beside = |n: &mut Node| {
        multiply(n);
        beside(n, isolate);
    };
    // The white as the own fill of a group, whose member has no paint.
    let beside_group_fill = |n: &mut Node| {
        beside(n, isolate);
        let top = &mut n.children_mut().unwrap()[1];
        let mut member = Node::clone(top);
        let fill = member.appearance.fill().unwrap().clone();
        member.appearance.items.clear();
        let mut group = Node::group(NodeId(906), vec![Arc::new(member)]);
        group.appearance.items.push(AppearanceItem::Fill(fill));
        *top = Arc::new(group);
    };
    let cases: [(&str, Change, [f64; 3]); _] = [
        ("an isolated group", &|n| beside(n, isolate), [0.0; 3]),
        ("a knockout group", &|n| beside(n, knockout), [100.0, 0.0, 0.0]),
        ("an isolated group beside a white in Multiply", &multiplied_beside, [0.0; 3]),
        ("an isolated group beside a white fill of a group", &beside_group_fill, [0.0; 3]),
        ("an isolated group with a white in Multiply", &|n| multiplied(n, isolate), [0.0; 3]),
        ("a knockout group with a white in Multiply", &|n| multiplied(n, knockout), [100.0, 100.0, 0.0]),
    ];
    for (what, change, magenta) in cases {
        let changed = |mut n: Node| {
            change(&mut n);
            art(n)
        };
        let mut d = under_brush(changed, cmyk(0.0, 0.0, 0.0, 0.0));
        assert_eq!(magenta_plate(&d), magenta, "{what}: the plate");
        assert_eq!(inks(&mut Renderer::new(), &d).map(|inks| inks[0]), magenta, "{what}: the preview");
        // Without a white that knocks out, every group leaves the inks below.
        d.setup.discard_white_overprint = false;
        assert_eq!(magenta_plate(&d), [100.0, 100.0, 0.0], "{what}: the plate, with the setting off");
        assert_eq!(inks(&mut Renderer::new(), &d).map(|inks| inks[0]), [100.0, 100.0, 0.0], "{what}: the preview, with the setting off");
    }
}

/// A white object in Multiply puts no ink down and knocks nothing out itself.
#[test]
fn a_white_in_multiply_in_overprinting_brush_art_leaves_the_inks_below_it() {
    let multiplied = |mut n: Node| {
        Arc::make_mut(&mut n.children_mut().unwrap()[1]).blend = BlendMode::Multiply;
        art(n)
    };
    let d = under_brush(multiplied, cmyk(0.0, 0.0, 0.0, 0.0));
    let on_magenta = [100.0, 0.0, 50.0, 0.0];
    assert_eq!(inks(&mut Renderer::new(), &d), [on_magenta, on_magenta, [0.0, 0.0, 50.0, 100.0]]);
}

/// An object of the brush in Multiply blends in that mode, over the brush's own black too.
#[test]
fn an_object_in_multiply_in_overprinting_brush_art_multiplies() {
    let multiplied = |mut n: Node| {
        Arc::make_mut(&mut n.children_mut().unwrap()[1]).blend = BlendMode::Multiply;
        art(n)
    };
    let d = under_brush(multiplied, cmyk(0.0, 0.0, 1.0, 0.0));
    assert_eq!(inks(&mut Renderer::new(), &d), [[100.0, 0.0, 50.0, 0.0], [100.0, 100.0, 50.0, 0.0], [0.0, 100.0, 50.0, 100.0]]);
}

/// A stroke with a blend mode of its own blends its art as a whole.
#[test]
fn brush_art_of_a_stroke_in_multiply_blends_as_a_whole() {
    let mut d = under_brush(art, cmyk(0.0, 0.0, 0.0, 0.0));
    stroke(&mut d).blend = BlendMode::Multiply;
    assert_eq!(inks(&mut Renderer::new(), &d)[1], [100.0, 0.0, 0.0, 0.0]);
}

/// Overprint Preview shows the same: paper where the white knocks out, the art below where it overprints, and
/// neither while the preview is off.
#[test]
fn overprint_preview_shows_the_white_of_a_brush_as_it_prints() {
    let mut d = under_brush(art, cmyk(0.0, 0.0, 0.0, 0.0));
    let mut r = Renderer::new();
    let mut shown = |d: &Document, overprint_preview| {
        let opts = RenderOptions { background: Some([255; 4]), overprint_preview, ..Default::default() };
        let shown = r.render(d, 100, 100, Affine::IDENTITY, &opts);
        [10, 35].map(|x| shown.pixel(x, 50))
    };
    assert_eq!(shown(&d, true)[1], [255; 4], "discarded");
    d.setup.discard_white_overprint = false;
    let [beside, white] = shown(&d, true);
    assert_eq!(white, beside, "overprinting");
    assert_ne!(white, [255; 4]);
    assert_eq!(shown(&d, false)[1], [255; 4], "without the preview");
}
