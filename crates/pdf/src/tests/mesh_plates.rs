//! Separations of a gradient mesh that a geometry effect cuts into flat pieces: each plate has the
//! amounts of its ink that the mesh without the effect prints.

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
use vectorcraft_doc::{AppearanceItem, ColorMode, Document, Effect, Node, NodeId, NodeKind};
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
