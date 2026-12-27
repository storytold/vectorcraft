//! Overprinting art on 3D objects in Overprint Preview and Separations Preview: the faces of a 3D
//! effect and the symbols mapped onto them knock out, as they do in exported and printed art.

use super::*;
use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{ColorMode, Symbol};

const CYAN: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
const MAGENTA: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 };
const YELLOW: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 1.0, k: 0.0 };

/// The middle of the 3D object ([`mapped`]) and of the instance of the same symbol ([`placed`]).
const ON_FACE: (u32, u32) = (30, 30);
const ON_INSTANCE: (u32, u32) = (80, 30);

/// Rectangle `r` filled with `color`, whose fill overprints when `overprint`.
fn rect(id: u64, r: Rect, color: Color, overprint: bool) -> Node {
    let mut n = Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    n.appearance.fill_mut().unwrap().overprint = overprint;
    n
}

/// The 3D effects that map symbol `name` onto the face turned to the viewer, unshaded and seen
/// straight on.
fn mapping_effects(name: &str) -> [(&'static str, Value); 3] {
    let graphics = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "shade": false, "graphics": [{"symbol": name}]});
    let map_art = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "mapArt": [{"surface": 1, "symbol": name}]});
    [(effects::EXTRUDE, graphics.clone()), (effects::ROTATE, graphics), (effects::CLASSIC_EXTRUDE, map_art)]
}

/// A CMYK page with symbol "Mark", an overprinting yellow square of 20 pt, symbol "Outer", which
/// holds an instance of it, and a cyan square of 40 pt with 3D effect `id`.
fn mapped(id: &str, params: &Value) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    let mark = rect(1001, Rect::new(0.0, 0.0, 20.0, 20.0), YELLOW, true);
    let inner = Node::new(NodeId(1002), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(Node::group(NodeId(1003), vec![Arc::new(inner)])) });
    let mut solid = rect(1004, Rect::new(10.0, 10.0, 50.0, 50.0), CYAN, false);
    solid.appearance.effects.push(effects::new_effect(id, params).unwrap());
    add(&mut d, solid);
    d
}

/// Add `n` above the other art of `d`.
fn add(d: &mut Document, n: Node) {
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, n).unwrap();
}

/// Add an instance of symbol "Mark" over a cyan square beside the 3D object.
fn placed(d: &mut Document) {
    add(d, rect(1005, Rect::new(60.0, 10.0, 100.0, 50.0), CYAN, false));
    add(d, Node::new(NodeId(1006), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((70.0, 20.0)) }));
}

/// The options of an ordinary frame, of Overprint Preview, and of Separations Preview showing the
/// cyan plate only.
fn views() -> [RenderOptions; 3] {
    let normal = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let overprint = RenderOptions { overprint_preview: true, ..normal.clone() };
    let plates = proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let separations = RenderOptions { proof: Some(plates), ..overprint.clone() };
    [normal, overprint, separations]
}

fn frame(r: &mut Renderer, d: &Document, opts: &RenderOptions) -> Rendered {
    r.render(d, 100, 100, Affine::IDENTITY, opts)
}

fn at(image: &Rendered, (x, y): (u32, u32)) -> [i32; 4] {
    image.pixel(x, y).map(i32::from)
}

/// The pixels at five places on the 3D object, three of them on the art mapped onto it.
fn on_object(image: &Rendered) -> [[i32; 4]; 5] {
    [(15, 15), (22, 22), ON_FACE, (38, 38), (45, 45)].map(|p| at(image, p))
}

fn is_yellow([r, g, b, _]: [i32; 4]) -> bool {
    r > 180 && g > 180 && b < 120
}

/// Cyan and yellow ink together.
fn is_green([r, g, b, _]: [i32; 4]) -> bool {
    g > r + 60 && g > b + 60
}

fn is_cyan([r, g, b, _]: [i32; 4]) -> bool {
    b > r + 60 && b > 150 && b >= g
}

/// An overprinting square mapped onto a cyan face hides the face's cyan with Overprint Preview on
/// as it does with it off, from a symbol and from a symbol inside a symbol. An instance of the
/// symbol on the page still shows its yellow over the cyan below.
#[test]
fn mapped_art_knocks_out_in_overprint_preview_and_an_instance_overprints() {
    let [normal, overprint, _] = views();
    for name in ["Mark", "Outer"] {
        for (id, params) in mapping_effects(name) {
            let mut d = mapped(id, &params);
            let off = frame(&mut Renderer::new(), &d, &normal);
            let on = frame(&mut Renderer::new(), &d, &overprint);
            assert!(is_yellow(at(&off, ON_FACE)), "{id} {name}: the symbol is on the face: {:?}", at(&off, ON_FACE));
            assert!(is_cyan(at(&off, (15, 15))), "{id} {name}: the face is around it: {:?}", at(&off, (15, 15)));
            assert_eq!(on_object(&on), on_object(&off), "{id} {name}: the preview draws the 3D object as the page does");
            placed(&mut d);
            let (off, on) = (frame(&mut Renderer::new(), &d, &normal), frame(&mut Renderer::new(), &d, &overprint));
            assert!(is_yellow(at(&off, ON_INSTANCE)), "{id} {name}: {:?}", at(&off, ON_INSTANCE));
            assert!(is_green(at(&on, ON_INSTANCE)), "{id} {name}: the instance overprints: {:?}", at(&on, ON_INSTANCE));
            assert!(is_yellow(at(&on, ON_FACE)), "{id} {name}: and the mapped art does not: {:?}", at(&on, ON_FACE));
        }
    }
}

/// With only the cyan plate shown, a mapped yellow square clears the cyan of the face under it,
/// and an instance of the same symbol leaves the cyan below it.
#[test]
fn mapped_art_clears_the_face_on_a_plate_without_its_ink() {
    let [_, _, separations] = views();
    for (id, params) in mapping_effects("Mark") {
        let mut d = mapped(id, &params);
        placed(&mut d);
        let plate = frame(&mut Renderer::new(), &d, &separations);
        let gray = |p| at(&plate, p)[0];
        assert!(gray((15, 15)) < 80, "{id}: the face prints cyan: {}", gray((15, 15)));
        assert!(gray(ON_FACE) > 220, "{id}: the mapped square clears it: {}", gray(ON_FACE));
        assert!(gray(ON_INSTANCE) < 80, "{id}: the instance leaves the cyan: {}", gray(ON_INSTANCE));
    }
}

/// A mapped fill that has Darken as its own blend mode keeps it, whether or not it overprints and
/// whether or not Overprint Preview is on.
#[test]
fn a_mapped_fill_keeps_its_own_darken() {
    let [normal, overprint, _] = views();
    for overprints in [false, true] {
        for (id, params) in mapping_effects("Mark") {
            let mut d = mapped(id, &params);
            let fill = Arc::make_mut(&mut d.symbols[0].art).appearance.fill_mut().unwrap();
            (fill.overprint, fill.blend) = (overprints, BlendMode::Darken);
            for opts in [&normal, &overprint] {
                let p = at(&frame(&mut Renderer::new(), &d, opts), ON_FACE);
                assert!(is_green(p), "{id}, overprint {overprints}, preview {}: {p:?}", opts.overprint_preview);
            }
        }
    }
}

/// The faces a 3D effect makes from an overprinting fill hide the art below in Overprint Preview,
/// as they do on the page.
#[test]
fn the_faces_of_an_overprinting_fill_knock_out_in_overprint_preview() {
    let [normal, overprint, _] = views();
    let straight = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "shade": false});
    let unlit = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none"});
    let cases = [
        (effects::EXTRUDE, &straight),
        (effects::ROTATE, &straight),
        (effects::REVOLVE, &straight),
        (effects::CLASSIC_EXTRUDE, &unlit),
        (effects::CLASSIC_REVOLVE, &unlit),
    ];
    for (id, params) in cases {
        let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        add(&mut d, rect(1001, Rect::new(0.0, 0.0, 100.0, 100.0), YELLOW, false));
        let mut solid = rect(1002, Rect::new(10.0, 10.0, 50.0, 50.0), CYAN, true);
        solid.appearance.effects.push(effects::new_effect(id, params).unwrap());
        add(&mut d, solid);
        let off = frame(&mut Renderer::new(), &d, &normal);
        let on = frame(&mut Renderer::new(), &d, &overprint);
        assert!(is_cyan(at(&off, ON_FACE)), "{id}: the face hides the yellow: {:?}", at(&off, ON_FACE));
        assert_eq!(on_object(&on), on_object(&off), "{id}: and in the preview");
    }
}

/// A mapped symbol names two others that share one art, of which the document has one. A kept
/// renderer draws that art where the instance with a symbol is after the other name takes the art.
#[test]
fn a_kept_renderer_follows_which_of_two_mapped_names_has_a_symbol() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let [normal, ..] = views();
    let shared = Arc::new(rect(1010, Rect::new(0.0, 0.0, 20.0, 20.0), YELLOW, false));
    let half = |id: u64, name: &str, x: f64| {
        Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((x, 0.0)) }))
    };
    for (id, params) in mapping_effects("Both") {
        let mut d = mapped(id, &params);
        let base = Arc::new(rect(1011, Rect::new(0.0, 0.0, 40.0, 20.0), MAGENTA, false));
        let both = Node::group(NodeId(1012), vec![base, half(1013, "Left", 0.0), half(1014, "Right", 20.0)]);
        d.symbols.push(Symbol { dynamic: false, name: "Both".into(), art: Arc::new(both) });
        let named = |name: &str| {
            let mut d = d.clone();
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::clone(&shared) });
            d
        };
        let mut r = Renderer::new();
        for (name, yellow, plain) in [("Left", (20, 30), (40, 30)), ("Right", (40, 30), (20, 30))] {
            let image = frame(&mut r, &named(name), &normal);
            assert!(is_yellow(at(&image, yellow)), "{id}, {name}: {:?}", at(&image, yellow));
            assert!(!is_yellow(at(&image, plain)), "{id}, {name}: {:?}", at(&image, plain));
        }
    }
}

/// One renderer makes the art of a 3D object with a mapped symbol once for an unchanged document.
/// It draws what a new renderer draws after the symbol is edited, another plate is shown, and
/// Overprint Preview is turned off and on.
#[test]
fn a_kept_renderer_draws_mapped_art_once_and_follows_a_symbol_edit() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let made = || crate::fx::FX_ARTS_MADE.get();
    let [normal, overprint, separations] = views();
    for (id, params) in mapping_effects("Outer") {
        let d = mapped(id, &params);
        let mut edited = d.clone();
        Arc::make_mut(&mut edited.symbols[0].art).appearance.fill_mut().unwrap().paint = Paint::solid(MAGENTA);
        for opts in [&normal, &overprint, &separations] {
            let mut r = Renderer::new();
            r.threads = 1;
            let before = made();
            let first = frame(&mut r, &d, opts).pixels;
            let after = made();
            assert!(after > before, "{id}: the first frame makes the 3D art");
            assert!(frame(&mut r, &d, opts).pixels == first);
            assert_eq!(made(), after, "{id}: the second frame draws the kept art");
            assert!(frame(&mut r, &edited, opts).pixels == frame(&mut Renderer::new(), &edited, opts).pixels, "{id}: after the edit");
        }
        let changed = at(&frame(&mut Renderer::new(), &edited, &normal), ON_FACE);
        assert!(changed[0] > changed[1] + 60, "{id}: the edit shows on the face: {changed:?}");
        let mut other_plate = separations.clone();
        other_plate.proof.as_mut().unwrap().separations = Some(vec!["Yellow".into()]);
        let mut r = Renderer::new();
        let turns = [("cyan", &separations), ("yellow", &other_plate), ("preview", &overprint), ("page", &normal), ("preview again", &overprint)];
        for (what, opts) in turns {
            assert!(frame(&mut r, &d, opts).pixels == frame(&mut Renderer::new(), &d, opts).pixels, "{id}: {what}");
        }
    }
}
