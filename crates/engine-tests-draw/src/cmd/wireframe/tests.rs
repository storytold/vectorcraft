#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

include!("../../../../engine/src/tests/support/cmd/wireframe/tests.rs");

#[test]
fn the_group_keeps_the_object_s_transparency() {
    let (mut s, id) = setup(Some("threeD.extrude"));
    s.execute("transparency.set", &json!({"opacity": 50, "knockout": "on"})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().bbox_angle = 0.25;
    let before = s.doc().unwrap().doc.node(id).unwrap().clone();
    run(&mut s, json!({})).unwrap();
    let group = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!((group.opacity - 0.5).abs() < 1e-6, "{}", group.opacity);
    assert_eq!((group.opacity, group.blend, group.knockout), (before.opacity, before.blend, before.knockout));
    assert_eq!(group.bbox_angle, 0.25, "the bounding box keeps its angle");
}

#[test]
fn a_layer_with_a_3d_effect_stays_a_layer_holding_the_edges() {
    let (mut s, _) = setup(None);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("effect.apply", &json!({"ids":[layer.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    let history = undo_len(&s);
    // An id given twice is expanded once.
    let out = run(&mut s, json!({"ids":[layer.0, layer.0]})).unwrap();
    assert_eq!(out["ids"], json!([layer.0]));
    let st = s.doc().unwrap();
    let node = st.doc.node(layer).unwrap();
    assert!(matches!(node.kind, NodeKind::Layer { .. }));
    assert!(node.appearance.effects.is_empty());
    let children = node.children().unwrap();
    assert!(!children.is_empty() && children.iter().all(|c| c.path_data().is_some()));
    assert_eq!(st.selection.objects, children.iter().map(|c| c.id).collect::<Vec<_>>());
    assert_eq!(undo_len(&s), history + 1);
}

/// A layer's ruler guides are not art: they stay on the layer, after the edges, and are not selected.
#[test]
fn a_layer_keeps_its_ruler_guides() {
    let (mut s, _) = setup(None);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap();
    let guides = |s: &Session| -> Vec<NodeId> {
        s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().iter().filter(|c| c.is_ruler_guide()).map(|c| c.id).collect()
    };
    let before = guides(&s);
    assert_eq!(before.len(), 1);
    s.execute("effect.apply", &json!({"ids":[layer.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    run(&mut s, json!({"ids":[layer.0]})).unwrap();
    assert_eq!(guides(&s), before);
    let st = s.doc().unwrap();
    let children = st.doc.node(layer).unwrap().children().unwrap();
    assert!(children.len() > 1 && children.last().is_some_and(|c| c.is_ruler_guide()));
    assert!(!st.selection.objects.is_empty() && st.selection.objects.iter().all(|id| !before.contains(id)));
}

/// A path made into a guide is not art either: it stays on the layer, after the edges, and is not
/// selected.
#[test]
fn a_layer_keeps_its_path_guides() {
    let (mut s, id) = setup(None);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("path.create", &json!({"d":"M0 300L300 300"})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    let guides = |s: &Session| -> Vec<NodeId> {
        s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().iter().filter(|c| c.is_guide()).map(|c| c.id).collect()
    };
    let before = guides(&s);
    assert_eq!(before.len(), 1);
    assert_ne!(before[0], id);
    s.execute("effect.apply", &json!({"ids":[layer.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    run(&mut s, json!({"ids":[layer.0]})).unwrap();
    assert_eq!(guides(&s), before);
    let st = s.doc().unwrap();
    let children = st.doc.node(layer).unwrap().children().unwrap();
    assert!(children.len() > 1 && children.last().is_some_and(|c| c.is_guide()));
    assert!(!st.selection.objects.is_empty() && st.selection.objects.iter().all(|i| !before.contains(i)));
}

/// The number of segments in the wireframe group `id`.
fn segments(s: &Session, id: NodeId) -> usize {
    let st = s.doc().unwrap();
    st.doc.node(id).unwrap().children().unwrap().iter().flat_map(|c| &c.path_data().unwrap().subpaths).map(|sp| sp.segment_count()).sum()
}

#[test]
fn a_box_expands_to_the_nine_edges_of_its_three_faces() {
    let (mut s, id) = setup(Some("threeD.extrude"));
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    run(&mut s, json!({"ids":[id.0]})).unwrap();
    assert_eq!(segments(&s, id), 9);
    // A stroke is outlined before the effect, so its own solid adds its edges.
    let (mut s, id) = setup(Some("threeD.extrude"));
    run(&mut s, json!({"ids":[id.0]})).unwrap();
    assert!(segments(&s, id) > 9);
}

/// How many paths the square of a new document with `effect` and the default stroke becomes with the
/// preference at `on` and params `p`.
fn paths(on: bool, p: Value) -> usize {
    let (mut s, id) = setup(Some("threeD.rotate"));
    s.execute("prefs.set", &json!({"key": "wireframesTraceStrokesAsLines", "value": on})).unwrap();
    run(&mut s, p).unwrap();
    s.doc().unwrap().doc.node(id).unwrap().children().unwrap().len()
}

/// #14001: the flat square is one path with the preference `wireframesTraceStrokesAsLines` on, and
/// `singleLineStrokes` overrides the preference either way.
#[test]
fn a_stroked_plane_is_one_path_with_the_preference_or_the_param() {
    assert!(!crate::Prefs::default().wireframes_trace_strokes_as_lines);
    let both = paths(false, json!({}));
    assert!(both > 1, "{both}");
    assert_eq!(paths(true, json!({})), 1);
    assert_eq!(paths(false, json!({"singleLineStrokes": true})), 1);
    assert_eq!(paths(true, json!({"singleLineStrokes": false})), both);
}

/// The journal holds the value used, and a played-back step without it outlines the strokes.
#[test]
fn the_journal_records_what_the_strokes_gave() {
    let (mut s, id) = setup(Some("threeD.rotate"));
    s.execute("prefs.set", &json!({"key": "wireframesTraceStrokesAsLines", "value": true})).unwrap();
    run(&mut s, json!({})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["singleLineStrokes"], json!(true));
    s.execute("edit.undo", &json!({})).unwrap();
    let was = s.set_replaying(true);
    run(&mut s, json!({"ids": [id.0]})).unwrap();
    s.set_replaying(was);
    assert!(s.doc().unwrap().doc.node(id).unwrap().children().unwrap().len() > 1);
}

#[test]
fn single_line_strokes_must_be_true_or_false() {
    let (mut s, _) = setup(Some("threeD.rotate"));
    let (history, before) = (undo_len(&s), s.doc().unwrap().doc.clone());
    for (p, says) in [
        (json!({"singleLineStrokes": "yes"}), "`singleLineStrokes` must be true or false"),
        (json!({"singleLineStrokes": 1}), "`singleLineStrokes` must be true or false"),
        (json!([]), "params must be an object"),
    ] {
        let e = run(&mut s, p.clone()).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
    // A batch is refused before its first step.
    let steps = json!({"commands": [{"command": "select.none"}, {"command": "effect.expandAsWireframes", "params": {"singleLineStrokes": 1}}]});
    let e = crate::cmd::params::check_params("command.batch", &steps).unwrap_err().to_string();
    assert!(e.contains("`singleLineStrokes` must be true or false"), "{e}");
    assert_eq!((undo_len(&s), &s.doc().unwrap().doc), (history, &before));
}

#[test]
fn objects_without_a_3d_effect_are_left_and_none_at_all_is_an_error() {
    let (mut s, plain) = setup(None);
    let history = undo_len(&s);
    let before = s.doc().unwrap().doc.clone();
    let e = run(&mut s, json!({})).unwrap_err().to_string();
    assert!(e.contains("no selected or given object has a visible 3D effect"), "{e}");
    assert_eq!(undo_len(&s), history, "no undo step when nothing changes");
    assert_eq!(s.doc().unwrap().doc, before);

    // A hidden 3D effect draws nothing to expand.
    s.execute("effect.apply", &json!({"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    s.execute("effect.setParams", &json!({"index":0,"item":null,"visible":false})).unwrap();
    assert!(run(&mut s, json!({})).is_err());

    // With nothing selected.
    s.execute("select.none", &json!({})).unwrap();
    let e = run(&mut s, json!({})).unwrap_err().to_string();
    assert!(e.contains("select an object with a 3D effect"), "{e}");

    // A second object with a 3D effect expands; the plain one is left as it is.
    let other = NodeId(s.execute("path.create", &json!({"d":"M250 250L300 250L300 300Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.remove", &json!({"ids":[plain.0],"index":0,"item":null})).unwrap();
    s.execute("paint.setFill", &json!({"ids":[other.0],"color":"#ff0000"})).unwrap();
    s.execute("effect.apply", &json!({"ids":[other.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    let kept = s.doc().unwrap().doc.node(plain).unwrap().clone();
    let out = run(&mut s, json!({"ids":[plain.0, other.0]})).unwrap();
    assert_eq!(out["ids"], json!([other.0]));
    assert_eq!(s.doc().unwrap().doc.node(plain).unwrap(), &kept);
}

/// A live-effect plug-in after a fill's 3D effect that links its pieces to one of the document's
/// swatches reshapes the edges, as it reshapes the drawn surface.
#[test]
fn a_painted_effect_after_a_fill_s_3d_effect_finds_the_document_s_swatches() {
    use craft_geom::{PathData, Point, SubPath};
    let mut leaf = serde_json::to_value(vectorcraft_color::Paint::solid(vectorcraft_color::Color::from_hex("#00ff00").unwrap())).unwrap();
    leaf["swatch"] = json!("Leaf");
    let corners = [Point::new(300.0, 300.0), Point::new(320.0, 300.0), Point::new(320.0, 320.0), Point::new(300.0, 320.0)];
    let output = json!({"objects": [{"path": PathData::single(SubPath::polyline(&corners, true)), "fills": [leaf]}]}).to_string();
    let manifest = r#"{"id":"test.engine.wireleaf","name":"Test wireleaf","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{}}"#;
    let wasm = wat::parse_str(vectorcraft_plugins::wat::returning(manifest, &output)).unwrap();
    for effect in ["threeD.extrude", "threeD.revolve"] {
        let (mut s, id) = setup(None);
        s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("swatch.new", &json!({"name": "Leaf", "color": "#00ff00", "global": true})).unwrap();
        let items = &s.doc().unwrap().doc.node(id).unwrap().appearance.items;
        let fill = items.iter().position(|i| matches!(i, AppearanceItem::Fill(_))).unwrap();
        for e in [effect, "plugin.test.engine.wireleaf"] {
            s.execute("effect.apply", &json!({"ids": [id.0], "effect": e, "item": fill, "params": {}})).unwrap();
        }
        run(&mut s, json!({"ids": [id.0]})).unwrap_or_else(|e| panic!("{effect}: {e}"));
        let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (300.0, 300.0, 320.0, 320.0), "{effect}: the plug-in's square");
        assert_eq!(segments(&s, id), 4, "{effect}");
    }
}

/// A path inside a compound path in `ids` stands for the compound path: the compound path becomes
/// the group, and no member is replaced by a group inside it.
#[test]
fn a_compound_path_member_in_ids_expands_the_compound_path() {
    let (mut s, a) = setup(None);
    let b = NodeId(s.execute("path.create", &json!({"d":"M250 100L350 100L350 200L250 200Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids":[a.0, b.0]})).unwrap();
    let c = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids":[c.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    let member = s.doc().unwrap().doc.node(c).unwrap().children().unwrap()[0].id;
    let out = run(&mut s, json!({"ids":[member.0]})).unwrap();
    assert_eq!(out["ids"], json!([c.0]));
    let st = s.doc().unwrap();
    let NodeKind::Group { children, clip: false } = &st.doc.node(c).unwrap().kind else { panic!("the compound path is a group") };
    assert!(!children.is_empty() && children.iter().all(|ch| ch.path_data().is_some()));
}

/// Wireframes use the 3D compound shape for normal selection and the member for Layers targeting.
#[test]
fn a_selected_compound_shape_member_expands_the_compound_shape() {
    let (mut s, a) = setup(None);
    let b = NodeId(s.execute("path.create", &json!({"d":"M150 100L250 100L250 200L150 200Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids":[a.0, b.0]})).unwrap();
    let shape = NodeId(s.execute("object.compoundShape.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids":[shape.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    s.execute("layer.target", &json!({"id":a.0})).unwrap();
    let history = undo_len(&s);
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let error = run(&mut s, json!({})).unwrap_err().to_string();
    assert!(error.contains("no selected or given object has a visible 3D effect"), "{error}");
    assert_eq!(undo_len(&s), history);
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before));
    assert_eq!(s.doc().unwrap().selection, selection);

    s.execute("select.set", &json!({"ids":[a.0]})).unwrap();
    let error = run(&mut s, json!({"ids":[a.0]})).unwrap_err().to_string();
    assert!(error.contains("no selected or given object has a visible 3D effect"), "{error}");
    let out = run(&mut s, json!({})).unwrap();
    assert_eq!(out["ids"], json!([shape.0]));
    assert_eq!(undo_len(&s), history + 1);

    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"ids":[b.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    for ids in [&[b.0][..], &[b.0, a.0][..]] {
        s.execute("select.set", &json!({"ids":ids})).unwrap();
        assert_eq!(run(&mut s, json!({})).unwrap()["ids"], json!([shape.0]));
        s.execute("edit.undo", &json!({})).unwrap();
    }

    s.execute("layer.target", &json!({"id":b.0})).unwrap();
    assert_eq!(run(&mut s, json!({})).unwrap()["ids"], json!([b.0]));

    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("effect.remove", &json!({"ids":[shape.0],"index":0,"item":null})).unwrap();
    s.execute("select.set", &json!({"ids":[b.0]})).unwrap();
    assert_eq!(run(&mut s, json!({})).unwrap()["ids"], json!([b.0]));
}

/// A 3D effect on the fill of a compound shape draws no solid, so a selected member with its own effect is expanded.
#[test]
fn a_member_expands_when_the_compound_shape_has_its_effect_on_a_fill() {
    let (mut s, a) = setup(None);
    let b = NodeId(s.execute("path.create", &json!({"d":"M150 100L250 100L250 200L150 200Z"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids":[a.0, b.0]})).unwrap();
    let shape = NodeId(s.execute("object.compoundShape.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids":[a.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    s.execute("appearance.addFill", &json!({"ids":[shape.0]})).unwrap();
    s.execute("effect.apply", &json!({"ids":[shape.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    s.edit("fill", |d, _| {
        let n = d.node_mut(shape).unwrap();
        let fx = n.appearance.effects.remove(0);
        n.appearance.fill_mut().unwrap().effects.push(fx);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids":[a.0]})).unwrap();
    assert_eq!(run(&mut s, json!({})).unwrap()["ids"], json!([a.0]));
}

/// A path of a compound path inside a compound shape, targeted in the Layers panel, expands the compound path and leaves
/// the compound shape around it.
#[test]
fn a_targeted_path_expands_its_compound_path_inside_a_compound_shape() {
    let (mut s, a) = setup(None);
    let mut square = |x: i32| {
        let d = format!("M{x} 100L{} 100L{} 200L{x} 200Z", x + 40, x + 40);
        NodeId(s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap())
    };
    let (b, c) = (square(220), square(280));
    s.execute("select.set", &json!({"ids":[b.0, c.0]})).unwrap();
    let inner = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids":[a.0, inner.0]})).unwrap();
    let shape = NodeId(s.execute("object.compoundShape.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    for id in [inner, shape] {
        s.execute("effect.apply", &json!({"ids":[id.0],"effect":"threeD.extrude","item":null,"params":{}})).unwrap();
    }
    let path = s.doc().unwrap().doc.node(inner).unwrap().children().unwrap()[0].id;
    s.execute("layer.target", &json!({"id":path.0})).unwrap();
    assert_eq!(run(&mut s, json!({})).unwrap()["ids"], json!([inner.0]));
    assert!(s.doc().unwrap().doc.node(shape).unwrap().is_compound_shape());
}

#[test]
fn bad_ids_are_errors() {
    let (mut s, _) = setup(Some("threeD.extrude"));
    for p in [json!({"ids":[9999]}), json!({"ids":"x"}), json!({"ids":[-1]})] {
        let history = undo_len(&s);
        assert!(run(&mut s, p.clone()).is_err(), "{p}");
        assert_eq!(undo_len(&s), history, "{p}");
    }
}
