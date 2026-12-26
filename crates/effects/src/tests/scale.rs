//! Scale Strokes & Effects on effects: the catalogue's distance parameters and `scale_effect`, and
//! the strokes in symbol art under `place_from_file`.

use craft_geom::Affine;
use serde_json::json;
use vectorcraft_doc::{Effect, Node, NodeId, NodeKind};

use crate::*;

// test-lint: allow census a length key that names no parameter of its effect never scales, so every key is looked up
#[test]
fn every_distance_parameter_is_a_parameter() {
    for e in effect_catalog() {
        for k in e.lengths.always.iter().chain(e.lengths.absolute) {
            assert!(e.defaults.get(*k).is_some() || e.params.contains(&format!("{k}?:")), "{}: `{k}` is not a parameter", e.id);
        }
        if !e.lengths.absolute.is_empty() {
            assert!(e.defaults.get("relative").is_some(), "{}: absolute lengths need a `relative` param", e.id);
        }
    }
}

#[test]
fn scale_effect_scales_distances_only() {
    let mut e = new_effect("stylize.dropShadow", &json!({"x": 3, "y": "4 pt"})).unwrap();
    scale_effect(&mut e, 2.0);
    assert_eq!((&e.params["x"], &e.params["y"], &e.params["blur"]), (&json!(6.0), &json!(8.0), &json!(10.0)));
    assert_eq!(e.params["opacity"], json!(75.0));
    // Rasterize's Add Around Object is a distance; its resolution isn't.
    let mut r = new_effect(RASTERIZE, &json!({"addAround": 10, "resolution": 150})).unwrap();
    scale_effect(&mut r, 2.0);
    assert_eq!((&r.params["addAround"], &r.params["resolution"]), (&json!(20.0), &json!(150)));
    // Outline Stroke without a weight follows its stroke's: nothing to scale.
    let mut o = Effect { id: "path.outlineStroke".into(), params: json!(null), visible: true };
    scale_effect(&mut o, 2.0);
    assert_eq!(o.params, json!(null));
    // Relative tweaks are percentages of the object's size.
    let mut t = new_effect("distort.tweak", &json!({"h": 10, "relative": true})).unwrap();
    scale_effect(&mut t, 2.0);
    assert_eq!(t.params["h"], json!(10));
    // Mosaic Tiles' grout keeps its share of the tiles.
    let mut m = new_effect("texture.mosaicTiles", &json!({"tileSize": 12, "groutWidth": 3})).unwrap();
    scale_effect(&mut m, 2.0);
    assert_eq!((&m.params["tileSize"], &m.params["groutWidth"]), (&json!(24.0), &json!(6.0)));
    // Patchwork's squares are 5 pt wider than their size: 9 pt squares become 13.5 pt ones, and back.
    let mut p = new_effect("texture.patchwork", &json!({"squareSize": 4})).unwrap();
    scale_effect(&mut p, 1.5);
    assert_eq!(p.params["squareSize"], json!(8.5));
    scale_effect(&mut p, 1.0 / 1.5);
    assert_eq!(p.params["squareSize"], json!(4.0));
}

/// Placing a symbol instance from its file scales the strokes in its symbol's art, and placing it
/// back by the inverse gives them their width in the file.
#[test]
fn placing_from_a_file_scales_the_strokes_in_symbol_art_and_back() {
    let start = Affine::translate((3.0, 4.0));
    let mut n = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Art".into(), xf: start });
    for xf in [Affine::translate((10.0, 5.0)) * Affine::scale(1.6), Affine::scale_non_uniform(4.0, 1.0)] {
        let k = xf.determinant().sqrt();
        place_from_file(&mut n, xf, effect_reach(xf));
        assert!((n.art_stroke_scale() - k).abs() < 1e-9, "{} for {k}", n.art_stroke_scale());
        place_from_file(&mut n, xf.inverse(), 1.0 / effect_reach(xf));
        assert!((n.art_stroke_scale() - 1.0).abs() < 1e-9, "{} back from {k}", n.art_stroke_scale());
    }
}
