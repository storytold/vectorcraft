//! Separations of a gradient mesh that a geometry effect cuts into flat pieces: each plate has the
//! amounts of its ink that the mesh without the effect prints.

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, Node, NodeId, NodeKind};
use vectorcraft_testkit::raster::render_region;

use crate::*;

const ORANGE: Color = Color::Cmyk { c: 0.0, m: 0.5, y: 1.0, k: 0.0 };
const CYAN: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
const BLACK: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 };

fn linked(name: &str, color: Color) -> Paint {
    Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 }
}

fn offset() -> Effect {
    Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true }
}

/// A 200 × 100 pt CMYK document with the spot swatches `spots` and a gradient mesh from x = 20 to
/// 180 and y = 20 to 80 with `effect`, whose left points have the paint `left` and whose right
/// points have `right`.
fn mesh_doc(left: &Paint, right: &Paint, spots: &[(&str, Color)], effect: Option<Effect>) -> Document {
    let bounds = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0));
    let mut mesh = GradientMesh::for_path(&bounds, 1, 1, ORANGE, MeshAppearance::Flat, 0.0).unwrap();
    for r in 0..=1 {
        for (c, paint) in [left, right].into_iter().enumerate() {
            let i = mesh.idx(r, c);
            mesh.points[i].set_paint(paint);
        }
    }
    let mut d = Document::new_with_mode(200.0, 100.0, ColorMode::Cmyk);
    d.swatches.clear();
    d.swatches.extend(spots.iter().map(|(name, color)| Swatch { name: (*name).into(), paint: Paint::solid(*color), global: true, spot: true }));
    let mut n = Node::new(NodeId(900), NodeKind::Mesh(mesh));
    n.appearance.effects.extend(effect);
    d.insert(d.default_layer(), 0, n).unwrap();
    d
}

fn separations() -> PrintSettings {
    serde_json::from_value(json!({"output": {"mode": "separations"}})).unwrap()
}

/// The gray of plate `plate` near the left side, in the middle and near the right side of the mesh:
/// at the centers of three of the eight columns of pieces it is cut into, whose color is taken there.
fn grays(plate: &Document) -> [u8; 3] {
    let page = render_region(plate, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
    [30, 90, 170].map(|x| page.over_white(x, 50)[0])
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 8)
}

/// The plate of each ink of a mesh with a geometry effect is the plate of the same mesh without it,
/// in the plates of a job and in the preview of one plate.
#[test]
fn a_mesh_that_a_geometry_effect_cuts_keeps_its_inks_on_the_plates() {
    let set = separations();
    let gold = linked("Gold", ORANGE);
    let cases = [
        ("a spot ink to cyan", gold.clone(), Paint::solid(CYAN), [("Cyan", true), ("Gold", true), ("Black", false)]),
        ("Registration to cyan", Paint::registration(), Paint::solid(CYAN), [("Cyan", true), ("Gold", true), ("Black", true)]),
        ("two inks of one color", gold, linked("Rust", ORANGE), [("Gold", true), ("Rust", true), ("Yellow", false)]),
    ];
    for (what, left, right, inks) in cases {
        let doc = |effect| mesh_doc(&left, &right, &[("Gold", ORANGE), ("Rust", ORANGE)], effect);
        let (live, cut) = (doc(None), doc(Some(offset())));
        let options = PrintOptions { settings: set.clone(), ..Default::default() };
        let job = plan(&cut, &options).unwrap();
        for (ink, prints) in inks {
            let want = grays(&plate_document(&live, &set, ink));
            assert_eq!(want.iter().any(|g| *g < 200), prints, "{what}: {ink} without the effect: {want:?}");
            let got = grays(&plate_document(&cut, &set, ink));
            assert!(near(got, want), "{what}: {ink}: {got:?}, not {want:?}");
            let i = print_inks(&cut, &set).0.iter().position(|p| p.name == ink).unwrap();
            let got = grays(&job.plates[i]);
            assert!(near(got, want), "{what}: {ink} of the job: {got:?}, not {want:?}");
        }
    }
}

/// A warp cuts the mesh too, and the left side has the spot ink and the right side cyan.
#[test]
fn a_warped_mesh_prints_its_spot_ink_on_the_spot_plate() {
    let warp = Effect { id: "warp.arc".into(), params: json!({"bend": 10.0}), visible: true };
    let d = mesh_doc(&linked("Gold", ORANGE), &Paint::solid(CYAN), &[("Gold", ORANGE)], Some(warp));
    let [left, middle, right] = grays(&plate_document(&d, &separations(), "Gold"));
    assert!(left < 80 && middle > left && right > middle, "Gold: {left}, {middle}, {right}");
    let [left, middle, right] = grays(&plate_document(&d, &separations(), "Cyan"));
    assert!(right < 80 && middle > right && left > middle, "Cyan: {left}, {middle}, {right}");
}

/// A spot ink that prints as process has no plate, and its corners print the process amounts of its color.
#[test]
fn a_cut_mesh_prints_a_converted_spot_ink_on_the_process_plates() {
    let set: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations", "spotsToProcess": true}})).unwrap();
    let doc = |effect| mesh_doc(&linked("Gold", ORANGE), &Paint::solid(CYAN), &[("Gold", ORANGE)], effect);
    let want = grays(&plate_document(&doc(None), &set, "Yellow"));
    assert!(want[0] < 80, "{want:?}");
    let got = grays(&plate_document(&doc(Some(offset())), &set, "Yellow"));
    assert!(near(got, want), "{got:?}, not {want:?}");
}

fn fills<T>(n: &Node, of: &impl Fn(&vectorcraft_doc::FillLayer) -> T, out: &mut Vec<T>) {
    out.extend(n.appearance.items.iter().filter_map(|it| if let AppearanceItem::Fill(f) = it { Some(of(f)) } else { None }));
    for c in n.children().into_iter().flatten() {
        fills(c, of, out);
    }
}

/// The pieces of a black spot ink and process black look black and knock out, as the mesh does;
/// Overprint Black covers the pieces of a mesh in process black.
#[test]
fn overprint_black_leaves_out_mesh_pieces_that_mix_a_spot_ink() {
    for (left, overprints) in [(linked("Ink", BLACK), false), (linked(REGISTRATION, BLACK), false), (Paint::solid(BLACK), true)] {
        let d = mesh_doc(&left, &Paint::solid(BLACK), &[("Ink", BLACK)], Some(offset()));
        let set: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations", "overprintBlack": true}})).unwrap();
        let printed = printed_document(&d, &set);
        let mut found = vec![];
        for layer in &printed.layers {
            fills(layer, &|f| f.overprint, &mut found);
        }
        assert!(!found.is_empty(), "{left:?}");
        assert!(found.iter().all(|o| *o == overprints), "{left:?}: {found:?}");
    }
}

/// How many warnings the job that prints `d` with `set` gives about ink that a mesh loses.
fn ink_warnings(d: &Document, set: &PrintSettings) -> usize {
    let (printed, warnings) = printed_document_noting(d, set);
    let job = plan(d, &PrintOptions { settings: set.clone(), ..Default::default() }).unwrap();
    let count = |warnings: &[String]| warnings.iter().filter(|w| *w == crate::print::MESH_INKS_LOST).count();
    assert!(!printed.layers.is_empty());
    assert_eq!(count(&warnings), count(&job.warnings), "the plan has the warnings of the prepared art");
    count(&warnings)
}

/// A 3D effect draws the mesh in shaded colors without the spot ink, and separations say so once.
#[test]
fn separations_warn_about_a_mesh_that_a_3d_effect_recolors() {
    let extrude = Effect { id: "threeD.extrude".into(), params: json!({}), visible: true };
    let to_process: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations", "spotsToProcess": true}})).unwrap();
    let gold = linked("Gold", ORANGE);
    for (what, left, effect, set, expected) in [
        ("recolored", gold.clone(), extrude.clone(), separations(), 1),
        ("cut into pieces that keep their inks", gold.clone(), offset(), separations(), 0),
        ("in a converted ink", gold, extrude.clone(), to_process, 0),
        ("in process colors", Paint::solid(ORANGE), extrude, separations(), 0),
    ] {
        let d = mesh_doc(&left, &Paint::solid(CYAN), &[("Gold", ORANGE)], Some(effect));
        assert_eq!(ink_warnings(&d, &set), expected, "a mesh {what}");
    }
}

/// An ink that is set not to print has no plate that could lose it, and an object at 0% opacity, or in a group at
/// 0%, has none to lose.
#[test]
fn separations_warn_only_about_a_mesh_and_an_ink_that_print() {
    let extrude = Effect { id: "threeD.extrude".into(), params: json!({}), visible: true };
    let d = mesh_doc(&linked("Gold", ORANGE), &Paint::solid(CYAN), &[("Gold", ORANGE), ("Green", CYAN)], Some(extrude));
    for (off, expected) in [("Gold", 0), ("Green", 1), ("Cyan", 1)] {
        let output = json!({"mode": "separations", "inks": [{"name": off, "print": false}]});
        let set: PrintSettings = serde_json::from_value(json!({"output": output})).unwrap();
        assert_eq!(ink_warnings(&d, &set), expected, "without the plate of {off}");
    }
    for (object, group, expected) in [(1.0, 1.0, 1), (0.5, 0.5, 1), (0.0, 1.0, 0), (1.0, 0.0, 0)] {
        let mut d = d.clone();
        let mut mesh = d.remove(NodeId(900)).unwrap();
        std::sync::Arc::make_mut(&mut mesh).opacity = object;
        let mut holder = Node::group(NodeId(910), vec![mesh]);
        holder.opacity = group;
        d.insert(d.default_layer(), 0, holder).unwrap();
        assert_eq!(ink_warnings(&d, &separations()), expected, "an object at {object} in a group at {group}");
    }
}

/// A pattern whose tile lost the ink of a mesh gives the warning where a fill, or a character of type, draws it. At 0%
/// opacity the fill, the character, and the art in the tile give none.
#[test]
fn separations_warn_about_a_mesh_in_a_pattern_that_shows() {
    use std::sync::Arc;
    use vectorcraft_doc::{CharStyle, PatternDef, TextObject};

    let square = |id: u64, paint: Paint| {
        let shape = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        Node::path(NodeId(id), shape, Appearance::basic(paint, Paint::None, 0.0))
    };
    let tiled = || Paint::Pattern { pattern: "Lost".into(), xf: craft_geom::Affine::IDENTITY };
    for (what, art, type_, paint, expected) in [
        ("a fill", 1.0, false, 1.0, 1),
        ("a clear fill", 1.0, false, 0.0, 0),
        ("a fill with clear art", 0.0, false, 1.0, 0),
        ("a character", 1.0, true, 1.0, 1),
        ("a clear character", 1.0, true, 0.0, 0),
    ] {
        let mut d = mesh_doc(&Paint::solid(CYAN), &Paint::solid(CYAN), &[("Gold", ORANGE)], None);
        d.insert(d.default_layer(), 0, square(901, linked("Gold", ORANGE))).unwrap();
        let mut piece = square(1, Paint::solid(CYAN));
        piece.extras_mut().mesh_ink_sources = Some(Arc::new(vec![(ORANGE, Some("Gold".into()))]));
        piece.opacity = art;
        d.patterns.push(PatternDef::new("Lost", vec![Arc::new(piece)]));
        let drawn = if type_ {
            let style = CharStyle { fill: tiled(), fill_opacity: paint, ..Default::default() };
            Node::new(NodeId(902), NodeKind::Text(Box::new(TextObject::point((20.0, 50.0).into(), "A", style))))
        } else {
            let mut n = square(902, tiled());
            n.appearance.fill_mut().unwrap().opacity = paint;
            n
        };
        d.insert(d.default_layer(), 0, drawn).unwrap();
        assert_eq!(ink_warnings(&d, &separations()), expected, "{what}");
    }
}

/// The warning is about art that the job prints: a mesh on an artboard outside the print range, or in a symbol placed
/// there, gives none. One that reaches into the bleed of a printed artboard does.
#[test]
fn separations_warn_about_a_mesh_on_the_artboards_that_print() {
    let extrude = Effect { id: "threeD.extrude".into(), params: json!({}), visible: true };
    let range = |range: &str, bleed: f64| -> PrintSettings {
        let bleed = json!({"useDocument": false, "top": 0, "bottom": 0, "left": 0, "right": bleed});
        serde_json::from_value(json!({"output": {"mode": "separations"}, "artboards": "range", "range": range, "bleed": bleed})).unwrap()
    };
    let mut direct = mesh_doc(&linked("Gold", ORANGE), &Paint::solid(CYAN), &[("Gold", ORANGE)], Some(extrude));
    let mut second = direct.artboards[0].clone();
    // The mesh is on the first artboard, which starts where this one ends, with its spot ink on that side.
    second.id += 1;
    second.rect = Rect::new(-200.0, 0.0, 0.0, 100.0);
    direct.artboards.push(second);
    let mut placed = direct.clone();
    let art = placed.remove(NodeId(900)).unwrap();
    placed.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art, dynamic: false });
    let instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
    placed.insert(placed.default_layer(), 0, instance).unwrap();
    for (what, d) in [("on the layer", &direct), ("in a symbol", &placed)] {
        for (set, expected) in [(range("1", 0.0), 1), (range("2", 0.0), 0), (range("1-2", 0.0), 1), (range("2", 72.0), 1)] {
            assert_eq!(ink_warnings(d, &set), expected, "{what}, range {}, bleed {:?}", set.range, set.bleed);
        }
    }
    // An artboard that is skipped as blank prints no bleed either.
    let mut third = direct.artboards[0].clone();
    third.id += 2;
    third.rect = Rect::new(1000.0, 0.0, 1200.0, 100.0);
    direct.artboards.push(third);
    let look = Appearance::basic(Paint::solid(CYAN), Paint::None, 0.0);
    let square = Node::path(NodeId(902), shapes::rectangle(Rect::new(1010.0, 10.0, 1050.0, 50.0)), look);
    direct.insert(direct.default_layer(), 0, square).unwrap();
    for (skip_blank, expected) in [(false, 1), (true, 0)] {
        let set = PrintSettings { skip_blank, ..range("2-3", 72.0) };
        assert_eq!(ink_warnings(&direct, &set), expected, "skip blank artboards: {skip_blank}");
    }
}

/// A file whose mesh lost its ink gives the warning when a brush on the printed artboard shows it, itself or in a symbol
/// or a pattern, also when the file is placed on another artboard too. A stroke with that brush on another artboard gives
/// none. A symbol that draws a brushed stroke is left out of the brush, and so is the file in it.
#[test]
fn separations_warn_about_a_mesh_in_a_file_that_a_brush_shows() {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_doc::{ImageBlob, LinkInfo, PatternDef, PlacedDocument, Symbol, placed_document};

    let set: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations"}, "artboards": "range", "range": "1"})).unwrap();
    let square = |id: u64, paint: Paint| {
        let look = Appearance::basic(paint, Paint::None, 0.0);
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look)
    };
    for (key, stroke, tile, beside, expected) in [
        ("mesh-in-brush", Some((20.0, 1.0)), "file", false, 1),
        ("mesh-in-brush-and-beside", Some((20.0, 1.0)), "file", true, 1),
        ("mesh-in-symbol-in-brush", Some((20.0, 1.0)), "symbol", false, 1),
        ("mesh-in-pattern-in-brush", Some((20.0, 1.0)), "pattern", false, 1),
        ("mesh-in-brushed-symbol-in-brush", Some((20.0, 1.0)), "brushed symbol", false, 0),
        ("mesh-in-brush-elsewhere", Some((1020.0, 1.0)), "file", false, 0),
        ("mesh-in-clear-brush", Some((20.0, 0.0)), "file", false, 0),
        ("mesh-beside", None, "file", true, 0),
    ] {
        let mut d = mesh_doc(&Paint::solid(CYAN), &Paint::solid(CYAN), &[("Gold", ORANGE)], None);
        let mut second = d.artboards[0].clone();
        second.id += 1;
        second.rect = Rect::new(1000.0, 0.0, 1200.0, 100.0);
        d.artboards.push(second);
        d.insert(d.default_layer(), 0, square(901, linked("Gold", ORANGE))).unwrap();
        let placed = |x: f64| PlacedDocument {
            link: LinkInfo::new("/art/mesh.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: craft_geom::Affine::translate((x, 0.0)),
            placement: Default::default(),
        };
        let mut piece = square(1, Paint::solid(CYAN));
        piece.extras_mut().mesh_ink_sources = Some(Arc::new(vec![(ORANGE, Some("Gold".into()))]));
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        let art = Node::group(NodeId(0), vec![Arc::new(piece)]);
        placed_document::prime(&placed(0.0), blob.bytes.clone(), (Document::new(20.0, 20.0), art, Rect::new(0.0, 0.0, 20.0, 20.0)));
        d.images.insert(key.into(), blob);
        let file = |id: u64, x: f64| Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(x))));
        let line = |id: u64, x: f64, opacity: f32| {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let brushed = look.stroke_mut().unwrap();
            (brushed.brush, brushed.opacity) = (Some("Files".into()), opacity);
            Node::path(NodeId(id), shapes::line((x, 50.0).into(), (x + 160.0, 50.0).into()), look)
        };
        let mut held = vec![Arc::new(file(3, 0.0))];
        if tile == "brushed symbol" {
            held.push(Arc::new(line(4, 20.0, 1.0)));
        }
        d.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(Node::group(NodeId(2), held)), dynamic: false });
        d.patterns.push(PatternDef::new("Files", vec![Arc::new(file(5, 0.0))]));
        let art = match tile {
            "file" => file(1, 0.0),
            "pattern" => square(1, Paint::Pattern { pattern: "Files".into(), xf: craft_geom::Affine::IDENTITY }),
            _ => Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Holder".into(), xf: craft_geom::Affine::IDENTITY }),
        };
        store(&mut d, &[Brush { name: "Files".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        if let Some((x, opacity)) = stroke {
            d.insert(d.default_layer(), 0, line(902, x, opacity)).unwrap();
        }
        if beside {
            d.insert(d.default_layer(), 0, file(903, 1050.0)).unwrap();
        }
        assert_eq!(ink_warnings(&d, &set), expected, "{key}");
    }
}

/// A 3D effect on an instance, or on a group that holds it, draws a stained mesh, which has no spot
/// ink to lose. An unstained instance beside it still loses the ink of its mesh.
#[test]
fn separations_warn_about_a_symbols_mesh_only_where_no_stain_covers_its_ink() {
    let extrude = Effect { id: "threeD.extrude".into(), params: json!({}), visible: true };
    let mut plain = mesh_doc(&linked("Gold", ORANGE), &Paint::solid(CYAN), &[("Gold", ORANGE)], None);
    let art = plain.remove(NodeId(900)).unwrap();
    plain.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art, dynamic: false });
    let instance = |id, stain: Option<f32>| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
        n.appearance.items.extend(stain.map(|opacity| {
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(BLACK));
            fill.opacity = opacity;
            AppearanceItem::Fill(fill)
        }));
        n
    };
    let group = |members: Vec<Node>| Node::group(NodeId(910), members.into_iter().map(std::sync::Arc::new).collect());
    for (what, mut n, expected) in [
        ("an instance", instance(901, None), 1),
        ("a half stained instance", instance(901, Some(0.5)), 0),
        ("a stained instance", instance(901, Some(1.0)), 0),
        ("a group of an instance", group(vec![instance(901, None)]), 1),
        ("a group of a half stained instance", group(vec![instance(901, Some(0.5))]), 0),
        ("a group of a stained instance", group(vec![instance(901, Some(1.0))]), 0),
        ("a group of a stained and an unstained instance", group(vec![instance(901, Some(1.0)), instance(902, None)]), 1),
    ] {
        n.appearance.effects.push(extrude.clone());
        let mut d = plain.clone();
        d.insert(d.default_layer(), 0, n).unwrap();
        assert_eq!(ink_warnings(&d, &separations()), expected, "{what}");
    }
}

/// A stained instance prints on the plates of a path in the paint that the stain gives its art: a full
/// stain in a spot ink on that ink, half black on a spot ink in process colors, and half black on black
/// on Black alone. An effect that reshapes the instance and Overprint Black, which both place the art
/// first, change none of its plates.
#[test]
fn a_stained_instance_prints_as_a_path_in_its_stained_paint() {
    let gold = linked("Gold", ORANGE);
    let paint_doc = |paint: &Paint| {
        let mut d = mesh_doc(&gold, &gold, &[("Gold", ORANGE)], None);
        d.remove(NodeId(900)).unwrap();
        let square = |id, paint: Paint| {
            let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0));
            Node::path(NodeId(id), shape, vectorcraft_doc::Appearance::basic(paint, Paint::None, 0.0))
        };
        d.insert(d.default_layer(), 0, square(910, Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)))).unwrap();
        (d, square(900, paint.clone()))
    };
    let mix = Paint::solid(Color::cmyk(0.0, 0.25, 0.5, 0.5));
    for (art, stain, opacity, shown, prints) in [
        (Paint::solid(CYAN), gold.clone(), 1.0, gold.clone(), "Gold"),
        (gold.clone(), Paint::solid(BLACK), 0.5, mix, "Yellow"),
        (Paint::solid(BLACK), Paint::solid(BLACK), 0.5, Paint::solid(BLACK), "Black"),
    ] {
        for (effect, overprint_black) in [(false, false), (false, true), (true, false), (true, true)] {
            let set: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations", "overprintBlack": overprint_black}})).unwrap();
            let (mut stained, mark) = paint_doc(&art);
            stained.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: std::sync::Arc::new(mark), dynamic: false });
            let mut instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
            let mut fill = vectorcraft_doc::FillLayer::new(stain.clone());
            fill.opacity = opacity;
            instance.appearance.items.push(AppearanceItem::Fill(fill));
            let (mut painted, mut path) = paint_doc(&shown);
            if effect {
                instance.appearance.effects.push(offset());
                path.appearance.effects.push(offset());
            }
            stained.insert(stained.default_layer(), 1, instance).unwrap();
            painted.insert(painted.default_layer(), 1, path).unwrap();
            for ink in ["Cyan", "Magenta", "Yellow", "Black", "Gold"] {
                let [got, want] = [&stained, &painted].map(|d| grays(&plate_document(d, &set, ink)));
                assert!(near(got, want), "{ink}, {stain:?} at {opacity}, effect {effect}, black {overprint_black}: {got:?}, not {want:?}");
                assert!(ink != prints || got[1] < 200, "{ink} holds the art: {got:?}");
            }
        }
    }
}

/// The stain of an instance reaches the half stained instances in its symbol also when type shows that
/// symbol as an inline graphic, whose art is placed on its own.
#[test]
fn a_stain_reaches_a_half_stain_in_a_symbol_that_type_shows_too() {
    use std::sync::Arc;
    use vectorcraft_doc::{CharStyle, InlineArt, TextObject, TextRun};

    let gold = linked("Gold", ORANGE);
    let mut d = mesh_doc(&gold, &gold, &[("Gold", ORANGE)], None);
    d.remove(NodeId(900)).unwrap();
    let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0));
    let mark = Node::path(NodeId(900), shape, vectorcraft_doc::Appearance::basic(Paint::solid(CYAN), Paint::None, 0.0));
    let instance = |id, symbol: &str, stain: Option<(&Paint, f32)>| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
        n.appearance.items.extend(stain.map(|(paint, opacity)| {
            let mut fill = vectorcraft_doc::FillLayer::new(paint.clone());
            fill.opacity = opacity;
            AppearanceItem::Fill(fill)
        }));
        n
    };
    let group = |id, member: Node| Node::group(NodeId(id), vec![Arc::new(member)]);
    let black = Paint::solid(BLACK);
    for (name, art) in [
        ("Mark", mark),
        ("Half", group(901, instance(902, "Mark", Some((&black, 0.5))))),
        ("Outer", group(903, instance(904, "Half", Some((&gold, 1.0))))),
    ] {
        d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let style = CharStyle { size: 10.0, ..Default::default() };
    let mut text = TextObject::point(craft_geom::Point::new(0.0, 400.0), "", style.clone());
    text.runs = vec![TextRun::inline(InlineArt::new("Half"), style)];
    d.insert(d.default_layer(), 0, Node::new(NodeId(905), NodeKind::Text(Box::new(text)))).unwrap();
    d.insert(d.default_layer(), 1, instance(906, "Outer", None)).unwrap();

    // Half of the gold stain over cyan is in process inks.
    let set = separations();
    let gold_plate = grays(&plate_document(&d, &set, "Gold"));
    assert!(near(gold_plate, [255; 3]), "{gold_plate:?}");
    let cyan_plate = grays(&plate_document(&d, &set, "Cyan"));
    assert!(near(cyan_plate, [128; 3]), "{cyan_plate:?}");
}

/// An instance's fill stains the meshes of its symbol as it stains solid fills, so the pieces that an
/// effect cuts a mesh into print the stained color and not the spot ink of the mesh, without a warning.
#[test]
fn a_cut_mesh_in_a_stained_instance_prints_the_stained_color() {
    let set: PrintSettings = serde_json::from_value(json!({"output": {"mode": "separations", "overprintBlack": true}})).unwrap();
    let plain = mesh_doc(&linked("Gold", ORANGE), &Paint::solid(CYAN), &[("Gold", ORANGE)], Some(offset()));
    let unstained = grays(&plate_document(&plain, &set, "Gold"));
    assert!(unstained[0] < 80, "{unstained:?}");
    for opacity in [0.5, 1.0] {
        let mut d = plain.clone();
        let art = d.remove(NodeId(900)).unwrap();
        d.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art, dynamic: false });
        let mut instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
        let mut stain = vectorcraft_doc::FillLayer::new(Paint::solid(BLACK));
        stain.opacity = opacity;
        instance.appearance.items.push(AppearanceItem::Fill(stain));
        d.insert(d.default_layer(), 0, instance).unwrap();
        let got = grays(&plate_document(&d, &set, "Gold"));
        assert!(near(got, [255; 3]), "a stain at {opacity}: {got:?}");
        if opacity == 1.0 {
            let black = grays(&plate_document(&d, &set, "Black"));
            assert!(black.into_iter().max() < Some(128), "{black:?}");
        }
        assert_eq!(ink_warnings(&d, &set), 0, "a stain at {opacity}");
    }
}

/// Only a separation keeps the inks of pieces, and only those that have a plate.
#[test]
fn mesh_pieces_keep_their_inks_only_in_separations_with_a_plate_for_them() {
    let gold = linked("Gold", ORANGE);
    for (left, mode, to_process, kept) in [
        (gold.clone(), "separations", false, true),
        (gold.clone(), "separations", true, false),
        (gold, "composite", false, false),
        (Paint::solid(ORANGE), "separations", false, false),
    ] {
        let d = mesh_doc(&left, &Paint::solid(CYAN), &[("Gold", ORANGE)], Some(offset()));
        let set: PrintSettings = serde_json::from_value(json!({"output": {"mode": mode, "spotsToProcess": to_process}})).unwrap();
        let mut found = vec![];
        for layer in &printed_document(&d, &set).layers {
            fills(layer, &|f| f.mesh_inks.is_some(), &mut found);
        }
        assert!(!found.is_empty(), "{left:?}, {mode}");
        assert!(found.iter().all(|k| *k == kept), "{left:?}, {mode}, to process {to_process}");
    }
}
