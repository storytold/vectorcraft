#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::Session;

/// A 100 × 100 square with `effect` seen straight on, and a 10 × 20 red rectangle beside it kept
/// as symbol "Mark" (11 × 21 with its stroke).
fn setup(effect: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let mark = s.execute("path.create", &json!({"d":"M300 300L310 300L310 320L300 320Z"})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color":"#ff0000"})).unwrap();
    s.execute("threeD.addGraphic", &json!({"name": "Mark", "ids": [mark]})).unwrap();
    let id = NodeId(s.execute("path.create", &json!({"d":"M100 100L200 100L200 200L100 200Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color":"#338ad6"})).unwrap();
    s.execute("effect.apply", &json!({"effect":effect,"item":null,"params":{"rotationX":0.0,"rotationY":0.0,"rotationZ":0.0}})).unwrap();
    (s, id)
}

fn params(s: &Session, id: NodeId) -> Value {
    s.doc().unwrap().doc.node(id).unwrap().appearance.effects[0].params.clone()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn map(surface: u64, x: f64, scale: (f64, f64), rotation: f64) -> Value {
    json!({"surface": surface, "symbol": "Mark", "x": x, "y": 0.0, "scaleX": scale.0, "scaleY": scale.1, "rotation": rotation})
}

#[test]
fn map_art_sets_edits_and_removes_a_surfaces_map_one_undo_step_each() {
    let (mut s, id) = setup("threeD.classicExtrude");
    let before = s.doc().unwrap().doc.clone();
    let history = undo_len(&s);
    let r = s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark", "x": 5.0, "rotation": 30.0})).unwrap();
    assert_eq!(r["ids"], json!([id.0]));
    assert_eq!(r["maps"], json!([map(1, 5.0, (100.0, 100.0), 30.0)]));
    assert_eq!(params(&s, id)["mapArt"], json!([map(1, 5.0, (100.0, 100.0), 30.0)]));
    assert_eq!(undo_len(&s), history + 1);
    // Without a symbol the surface's map keeps its own, and only the values given change.
    s.execute("threeD.mapArt", &json!({"surface": 1, "scaleX": 50.0})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([map(1, 5.0, (50.0, 100.0), 30.0)]));
    // Another surface takes a map of its own, kept in the order of the surfaces.
    s.execute("threeD.mapArt", &json!({"surface": 4, "symbol": "Mark"})).unwrap();
    s.execute("threeD.mapArt", &json!({"surface": 2, "symbol": "Mark"})).unwrap();
    let surfaces: Vec<u64> = params(&s, id)["mapArt"].as_array().unwrap().iter().map(|m| m["surface"].as_u64().unwrap()).collect();
    assert_eq!(surfaces, [1, 2, 4]);
    // Shade Artwork and Invisible Geometry are the effect's own flags.
    s.execute("threeD.mapArt", &json!({"shade": true, "invisible": true})).unwrap();
    assert_eq!((params(&s, id)["mapShade"].clone(), params(&s, id)["mapInvisible"].clone()), (json!(true), json!(true)));
    // Turning them on again changes nothing, also when a file stores them as numbers.
    let unchanged_history = undo_len(&s);
    for stored in [json!(1), json!(true)] {
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        node.appearance.effects[0].params["mapShade"] = stored.clone();
        node.appearance.effects[0].params["mapInvisible"] = stored.clone();
        let again = s.execute("threeD.mapArt", &json!({"shade": true, "invisible": true})).unwrap();
        assert_eq!((again["ids"].clone(), undo_len(&s)), (json!([]), unchanged_history), "{stored}");
    }
    // A null symbol clears one surface, and clearAll every surface.
    s.execute("threeD.mapArt", &json!({"surface": 2, "symbol": null})).unwrap();
    assert_eq!(params(&s, id)["mapArt"].as_array().unwrap().len(), 2);
    let r = s.execute("threeD.mapArt", &json!({"clearAll": true})).unwrap();
    assert_eq!((r["maps"].clone(), params(&s, id)["mapArt"].clone()), (json!([]), json!([])));
    // With a surface, clearAll leaves that surface's new map alone.
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap();
    s.execute("threeD.mapArt", &json!({"surface": 3, "symbol": "Mark", "clearAll": true})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([map(3, 0.0, (100.0, 100.0), 0.0)]));
    // Without a symbol, clearAll keeps the surface's own map and edits it.
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap();
    s.execute("threeD.mapArt", &json!({"surface": 3, "x": 4.0, "clearAll": true})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([map(3, 4.0, (100.0, 100.0), 0.0)]));
    assert_eq!(undo_len(&s), history + 11);
    for _ in 0..11 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
}

/// A map stored with its surface as `1.0` is not drawn, so giving it again with `1` changes the effect,
/// in one undo step. Giving the stored map again changes nothing.
#[test]
fn a_map_stored_with_a_float_surface_is_repaired_by_the_whole_number() {
    let (mut s, id) = setup("threeD.classicExtrude");
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap();
    s.edit("t", |d, _| {
        d.node_mut(id).unwrap().appearance.effects[0].params["mapArt"][0]["surface"] = json!(1.0);
        Ok(())
    })
    .unwrap();
    let history = undo_len(&s);
    let given = json!({"index": 0, "item": null, "params": {"mapArt": [map(1, 0.0, (100.0, 100.0), 0.0)]}});
    for _ in 0..2 {
        s.execute("effect.setParams", &given).unwrap();
        assert_eq!(params(&s, id)["mapArt"][0]["surface"], json!(1));
        assert_eq!(undo_len(&s), history + 1);
    }
    let mut invalid = given;
    invalid["params"]["mapArt"][0]["surface"] = json!(1.0);
    let error = s.execute("effect.setParams", &invalid).unwrap_err().to_string();
    assert!(error.contains("`surface`, a whole number"), "{error}");
    assert_eq!(params(&s, id)["mapArt"][0]["surface"].as_u64(), Some(1));
    assert_eq!(undo_len(&s), history + 1);
}

#[test]
fn a_map_past_the_surface_count_can_still_be_removed() {
    let (mut s, id) = setup("threeD.classicExtrude");
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap();
    s.execute("threeD.mapArt", &json!({"surface": 6, "symbol": "Mark"})).unwrap();
    // With no depth the solid is a plane with fewer surfaces, and the map of surface 6 stays.
    s.execute("effect.setParams", &json!({"index": 0, "item": null, "params": {"depth": 0}})).unwrap();
    let e = s.execute("threeD.mapArt", &json!({"surface": 6, "symbol": "Mark", "x": 3.0})).unwrap_err().to_string();
    assert!(e.contains("the object's surface count"), "{e}");
    s.execute("threeD.mapArt", &json!({"surface": 6, "symbol": null})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([map(1, 0.0, (100.0, 100.0), 0.0)]));
    // A surface past the count with no map is still refused.
    let e = s.execute("threeD.mapArt", &json!({"surface": 9, "symbol": null})).unwrap_err().to_string();
    assert!(e.contains("the object's surface count"), "{e}");
}

#[test]
fn a_map_of_a_deleted_symbol_keeps_it_only_while_the_request_leaves_symbol_out() {
    let (mut s, id) = setup("threeD.classicExtrude");
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap();
    s.execute("symbol.delete", &json!({"name": "Mark"})).unwrap();
    let ids = json!([id.0]);
    // Naming the deleted symbol is refused, and nothing changes.
    let e = s.execute("threeD.mapArt", &json!({"ids": ids, "surface": 1, "symbol": "Mark", "x": 10.0})).unwrap_err().to_string();
    assert!(e.contains("no symbol named `Mark`"), "{e}");
    assert_eq!(params(&s, id)["mapArt"], json!([map(1, 0.0, (100.0, 100.0), 0.0)]));
    // Leaving it out edits the map and keeps its symbol, and `symbol: null` removes the map.
    s.execute("threeD.mapArt", &json!({"ids": ids, "surface": 1, "x": 10.0})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([map(1, 10.0, (100.0, 100.0), 0.0)]));
    s.execute("threeD.mapArt", &json!({"ids": ids, "surface": 1, "symbol": null})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([]));
}

#[test]
fn scale_to_fit_centers_the_art_and_fills_the_surface() {
    let (mut s, id) = setup("threeD.classicExtrude");
    // The cap is 100 × 100 and the symbol's art 11 × 21.
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark", "x": 20.0, "y": 3.0, "fit": true})).unwrap();
    let m = &params(&s, id)["mapArt"][0];
    assert_eq!((m["x"].as_f64(), m["y"].as_f64()), (Some(0.0), Some(0.0)));
    assert!((m["scaleX"].as_f64().unwrap() - 100.0 / 11.0 * 100.0).abs() < 1e-6, "{m}");
    assert!((m["scaleY"].as_f64().unwrap() - 100.0 / 21.0 * 100.0).abs() < 1e-6, "{m}");
    // A side wall is 100 along the outline and as deep as the solid, 50.
    s.execute("threeD.mapArt", &json!({"surface": 3, "symbol": "Mark", "fit": true})).unwrap();
    let m = &params(&s, id)["mapArt"][1];
    assert!((m["scaleY"].as_f64().unwrap() - 50.0 / 21.0 * 100.0).abs() < 1e-6, "{m}");
}

#[test]
fn a_change_that_changes_nothing_records_no_undo_step() {
    let (mut s, id) = setup("threeD.classicExtrude");
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap();
    let history = undo_len(&s);
    let same = params(&s, id);
    for p in [
        json!({"surface": 1, "symbol": "Mark"}),
        json!({"surface": 1, "x": 0.0, "scaleX": 100.0}),
        json!({"surface": 2, "symbol": null}),
        json!({"shade": false}),
        json!({"invisible": false}),
    ] {
        let r = s.execute("threeD.mapArt", &p).unwrap();
        assert_eq!(r["ids"], json!([]), "{p}");
        assert_eq!((undo_len(&s), params(&s, id)), (history, same.clone()), "{p}");
    }
    // Clearing an object with no map records nothing either.
    let (mut s, _) = setup("threeD.classicRevolve");
    let history = undo_len(&s);
    assert_eq!(s.execute("threeD.mapArt", &json!({"clearAll": true})).unwrap()["ids"], json!([]));
    assert_eq!(undo_len(&s), history);
}

#[test]
fn bad_surfaces_symbols_and_values_are_refused() {
    let (mut s, id) = setup("threeD.classicExtrude");
    let history = undo_len(&s);
    let maps = params(&s, id)["mapArt"].clone();
    for (p, error) in [
        (json!({}), "give `surface`, `clearAll`, `shade`, `invisible` or `split`"),
        (json!({"split": 1}), "split"),
        (json!({"split": true, "surface": 1, "symbol": "Mark"}), "`split` takes only"),
        (json!({"split": true, "shade": true}), "`split` takes only"),
        (json!({"split": true, "fit": false}), "`split` takes only"),
        (json!({"split": true, "clearAll": false}), "`split` takes only"),
        (json!({"split": true}), "`split` needs a Revolve (Classic)"),
        (json!({"surface": 0, "symbol": "Mark"}), "`surface` must be a whole number"),
        (json!({"surface": 1.5, "symbol": "Mark"}), "`surface` must be a whole number"),
        (json!({"surface": "front", "symbol": "Mark"}), "`surface` must be a whole number"),
        // The fill's solid has 6 surfaces and the stroke's, a square ring, 10: two caps and the
        // four walls of each of its two outlines.
        (json!({"surface": 17, "symbol": "Mark"}), "`surface` must be from 1 to 16"),
        (json!({"surface": 1, "symbol": "Gone"}), "no symbol named `Gone`"),
        (json!({"surface": 1, "symbol": 3}), "needs `symbol`"),
        (json!({"surface": 1}), "surface 1 has no map: give `symbol`"),
        (json!({"surface": 1, "symbol": "Mark", "scaleX": 0}), "scaleX must be a number from 1 to 10000"),
        (json!({"surface": 1, "symbol": "Mark", "scaleY": 10001}), "scaleY must be a number from 1 to 10000"),
        (json!({"surface": 1, "symbol": "Mark", "rotation": -361}), "rotation must be a number from -360 to 360"),
        (json!({"surface": 1, "symbol": "Mark", "x": 1e7}), "x must be a number"),
        (json!({"surface": 1, "symbol": "Mark", "y": "up"}), "y must be a number"),
        (json!({"surface": 1, "symbol": "Mark", "fit": 1}), "fit"),
        (json!({"surface": 1, "symbol": null, "x": 4.0}), "`symbol: null` removes the map"),
        (json!({"surface": 1, "symbol": null, "rotation": 30.0}), "`symbol: null` removes the map"),
        (json!({"surface": 1, "symbol": null, "fit": true}), "`symbol: null` removes the map"),
        (json!({"symbol": "Mark"}), "need `surface`"),
        (json!({"fit": true}), "need `surface`"),
        (json!({"shade": "on"}), "shade"),
        (json!({"invisible": 1}), "invisible"),
        (json!({"clearAll": "yes"}), "clearAll"),
        (json!({"surface": 1, "symbol": "Mark", "face": "front"}), "unknown parameter `face`"),
        (json!({"surface": 1, "symbol": "Mark", "item": null}), "`item` needs `index`"),
        (json!({"surface": 1, "symbol": "Mark", "index": 3}), "needs a 3D effect at index 3"),
    ] {
        let e = s.execute("threeD.mapArt", &p).unwrap_err().to_string();
        assert!(e.contains(error), "{p}: {e}");
    }
    assert_eq!((undo_len(&s), params(&s, id)["mapArt"].clone()), (history, maps));
    // The square touches the axis: Revolve (Classic) sweeps its other three sides.
    let (mut s, _) = revolved(json!({}));
    s.execute("threeD.mapArt", &json!({"surface": 3, "symbol": "Mark"})).unwrap();
    let e = s.execute("threeD.mapArt", &json!({"surface": 4, "symbol": "Mark"})).unwrap_err().to_string();
    assert!(e.contains("`surface` must be from 1 to 3"), "{e}");
    // The other 3D effects take no map.
    for effect in ["threeD.classicRotate", "threeD.extrude", "threeD.revolve"] {
        let (mut s, _) = setup(effect);
        for p in [json!({"surface": 1, "symbol": "Mark"}), json!({"surface": 1, "symbol": "Mark", "index": 0})] {
            let e = s.execute("threeD.mapArt", &p).unwrap_err().to_string();
            assert!(e.contains("Map Art maps symbols onto Extrude & Bevel (Classic) and Revolve (Classic)"), "{effect}: {e}");
        }
        // The effect's own parameters refuse a map too.
        let e = s.execute("effect.setParams", &json!({"index": 0, "item": null, "params": {"mapArt": [{"surface": 1, "symbol": "Mark"}]}}));
        assert!(e.is_err(), "{effect}");
    }
}

/// [`setup`] with a filled square of no stroke, with a Revolve (Classic) that has `extra` parameters.
fn revolved(extra: Value) -> (Session, NodeId) {
    let (mut s, id) = setup("threeD.classicRevolve");
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("effect.setParams", &json!({"index": 0, "item": null, "params": extra})).unwrap();
    (s, id)
}

#[test]
fn a_new_map_on_revolve_is_placed_on_a_part_of_the_profile() {
    let (mut s, id) = revolved(json!({}));
    s.execute("threeD.mapArt", &json!({"surface": 2, "symbol": "Mark"})).unwrap();
    assert_eq!(params(&s, id)["mapRuns"], json!(true));
    // A request that clears the maps first counts its surface among the same ones.
    s.execute("threeD.mapArt", &json!({"surface": 3, "symbol": "Mark", "clearAll": true})).unwrap();
    assert_eq!((params(&s, id)["mapRuns"].clone(), params(&s, id)["mapArt"][0]["surface"].clone()), (json!(true), json!(3)));
}

/// A first map on a side with too many parts to list is marked as around the whole side, so it stays there once the
/// profile has fewer parts.
#[test]
fn a_first_map_on_a_side_that_stays_whole_is_kept_around_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let mark = s.execute("path.create", &json!({"d":"M300 300L310 300L310 320L300 320Z"})).unwrap()["id"].clone();
    s.execute("threeD.addGraphic", &json!({"name": "Mark", "ids": [mark]})).unwrap();
    let zigzag = (1..=300).fold("M100 0".to_string(), |d, i| format!("{d}L{} {i}", 100 + i % 2 * 10));
    let id = NodeId(s.execute("path.create", &json!({"d": zigzag})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("effect.apply", &json!({"effect":"threeD.classicRevolve","item":null,"params":{}})).unwrap();
    for clear in [false, true] {
        s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark", "scaleX": if clear { 50.0 } else { 100.0 }, "clearAll": clear})).unwrap();
        assert_eq!(params(&s, id)["mapRuns"], json!(false), "clearAll {clear}");
    }
}

#[test]
fn map_art_reports_surface_errors_for_placement_and_still_removes_stored_maps() {
    use craft_geom::{Anchor, AnchorKind, PathData, Point, SubPath};
    use std::sync::Arc;
    use vectorcraft_doc::NodeKind;
    use vectorcraft_render::effects;

    let (mut s, id) = revolved(json!({"angle": 1, "cap": false, "surface": "none"}));
    // Subdivide the top edges of two nested rectangles without adding corners.
    let mut contours = Vec::new();
    for (near, far) in [(0.0, 4000.0), (100.0, 3900.0)] {
        let mut anchors = vec![Anchor::corner(Point::new(near, near))];
        for i in 1..3100 {
            let mut anchor = Anchor::corner(Point::new(near + (far - near) * f64::from(i) / 3100.0, near));
            anchor.kind = AnchorKind::Smooth;
            anchors.push(anchor);
        }
        anchors.extend([Anchor::corner(Point::new(far, near)), Anchor::corner(Point::new(far, far)), Anchor::corner(Point::new(near, far))]);
        contours.push(SubPath::new(anchors, true));
    }
    let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let NodeKind::Path { path, .. } = &mut node.kind else { panic!("expected a path") };
    *path = PathData::new(contours);
    let (before, history) = (params(&s, id), undo_len(&s));
    let doc = &s.doc().unwrap().doc;
    effects::validate_three_d_at_in(Some(doc), doc.node(id).unwrap(), effects::CLASSIC_REVOLVE, &before, (None, 0)).unwrap();
    let err = s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap_err();
    assert!(err.to_string().contains("Revolve profile is too complex"), "{err}");
    assert_eq!(params(&s, id), before);
    assert_eq!(undo_len(&s), history);

    let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let maps = [map(1, 0.0, (100.0, 100.0), 0.0), map(2, 0.0, (100.0, 100.0), 0.0)];
    node.appearance.effects[0].params["mapArt"] = json!(maps);
    node.appearance.effects[0].params["mapRuns"] = json!(true);
    let err = s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": null, "shade": true})).unwrap_err();
    assert!(err.to_string().contains("Revolve profile is too complex"), "{err}");
    assert_eq!(params(&s, id)["mapArt"], json!(maps));
    assert_eq!(undo_len(&s), history);

    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": null})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([maps[1]]));
    assert_eq!(undo_len(&s), history + 1);
    s.execute("threeD.mapArt", &json!({"surface": 2, "symbol": null})).unwrap();
    assert_eq!(params(&s, id)["mapArt"], json!([]));
    assert_eq!(undo_len(&s), history + 2);

    let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    node.appearance.effects[0].params["mapArt"] = json!(maps);
    node.appearance.effects[0].params["angle"] = json!(-1);
    let err = s.execute("threeD.mapArt", &json!({"clearAll": true, "shade": true})).unwrap_err();
    assert!(err.to_string().contains("angle"), "{err}");
    assert_eq!(params(&s, id)["mapArt"], json!(maps));
    assert_eq!(undo_len(&s), history + 2);

    let result = s.execute("threeD.mapArt", &json!({"clearAll": true})).unwrap();
    assert_eq!(result["maps"], json!([]));
    assert_eq!(params(&s, id)["mapArt"], json!([]));
    assert_eq!(undo_len(&s), history + 3);
}

#[test]
fn a_map_saved_around_the_whole_side_stays_there_until_it_is_split() {
    let (mut s, id) = revolved(json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]}));
    // Edits, a copy and a graphic style keep it around the whole side, whose one surface is surface 1.
    s.execute("threeD.mapArt", &json!({"surface": 1, "scaleX": 50.0})).unwrap();
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark", "clearAll": true})).unwrap();
    assert_eq!(params(&s, id)["mapRuns"], json!(false));
    let e = s.execute("threeD.mapArt", &json!({"surface": 2, "symbol": "Mark"})).unwrap_err().to_string();
    assert!(e.contains("`surface` must be from 1 to 1"), "{e}");
    s.execute("graphicStyle.new", &json!({"name": "Wrapped", "id": id.0})).unwrap();
    let other = NodeId(s.execute("path.create", &json!({"d":"M0 0L50 0L50 50L0 50Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("graphicStyle.apply", &json!({"name": "Wrapped", "ids": [other.0]})).unwrap();
    assert_eq!(params(&s, other)["mapRuns"], json!(false));

    let (history, before) = (undo_len(&s), params(&s, id));
    let r = s.execute("threeD.mapArt", &json!({"split": true, "ids": [id.0]})).unwrap();
    assert_eq!(r["ids"], json!([id.0]));
    assert_eq!(undo_len(&s), history + 1);
    let split = params(&s, id);
    // The middle of the square's outer side is the middle of the whole side, and its second part.
    assert_eq!((split["mapRuns"].clone(), split["mapArt"][0]["surface"].clone()), (json!(true), json!(2)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(params(&s, id), before);
    s.execute("edit.redo", &json!({})).unwrap();
    // A side that is split already is refused, and so is one without a map.
    let history = undo_len(&s);
    assert!(s.execute("threeD.mapArt", &json!({"split": true, "ids": [id.0]})).unwrap_err().to_string().contains("not mapped around the whole side"));
    let (mut plain, _) = revolved(json!({}));
    assert!(plain.execute("threeD.mapArt", &json!({"split": true})).is_err());
    assert_eq!(undo_len(&s), history);
}

#[test]
fn a_mapped_symbol_is_drawn_expanded_renamed_and_kept_in_use() {
    let (mut s, id) = setup("threeD.classicExtrude");
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark", "scaleX": 300.0})).unwrap();
    // effect.setParams takes the same maps and refuses a symbol the document does not have.
    let e = s.execute("effect.setParams", &json!({"index": 0, "item": null, "params": {"mapArt": [{"surface": 1, "symbol": "Gone"}]}}));
    assert!(e.unwrap_err().to_string().contains("Gone"));
    // The symbol counts as used, and renaming it renames it in the map.
    assert_eq!(s.execute("symbol.unused", &json!({})).unwrap()["names"], json!([]));
    s.execute("symbol.options", &json!({"name": "Mark", "newName": "Logo"})).unwrap();
    assert_eq!(params(&s, id)["mapArt"][0]["symbol"], "Logo");
    // Expand Appearance keeps the mapped art: the red fill is among the expanded paths.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mut red = 0;
    for l in &d.layers {
        l.walk(&mut |n| {
            for item in &n.appearance.items {
                if let vectorcraft_doc::AppearanceItem::Fill(f) = item
                    && f.paint.color().is_some_and(|c| c.to_rgb()[0] > 0.9 && c.to_rgb()[1] < 0.1 && c.to_rgb()[2] < 0.1)
                    && n.visual_bounds().is_some_and(|b| b.x0 < 250.0)
                {
                    red += 1;
                }
            }
        });
    }
    assert!(red > 0, "the expanded art holds the mapped symbol's red fill");
}

#[test]
fn pasted_into_another_document_a_map_brings_its_symbol() {
    let (mut s, id) = setup("threeD.classicExtrude");
    s.execute("threeD.mapArt", &json!({"surface": 1, "symbol": "Mark"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    // The symbol the pasted object's map names, and the size of that symbol's art.
    let pasted = |s: &mut Session| {
        s.execute("edit.paste", &json!({})).unwrap();
        let st = s.doc().unwrap();
        let n = st.doc.node(st.selection.objects[0]).unwrap();
        let name = n.appearance.effects[0].params["mapArt"][0]["symbol"].as_str().unwrap().to_string();
        let size = vectorcraft_render::effects::graphic_bounds(&st.doc, &name).map(|r| (r.width(), r.height()));
        (name, size)
    };
    // A document without the symbol gets it.
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    assert_eq!(pasted(&mut s), ("Mark".to_string(), Some((11.0, 21.0))));
    // A document whose symbol "Mark" is other art gets the copied symbol under a free name, and
    // the map names it.
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let other = s.execute("path.create", &json!({"d":"M0 0L50 0L50 50L0 50Z"})).unwrap()["id"].clone();
    s.execute("threeD.addGraphic", &json!({"name": "Mark", "ids": [other]})).unwrap();
    let (name, size) = pasted(&mut s);
    assert_ne!(name, "Mark");
    assert_eq!(size, Some((11.0, 21.0)));
}
