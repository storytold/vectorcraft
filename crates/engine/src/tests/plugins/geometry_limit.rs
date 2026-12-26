//! The limit that the 3D effects of one plug-in's output share on building their geometry.

use vectorcraft_doc::Node;
use vectorcraft_render::effects;

use super::*;
use crate::cmd::plugin::GeometryLimit;

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// Runs a new filter `name` on objects `ids` that gives each of them the effects `effects`.
fn set_effects(s: &mut Session, name: &str, ids: &[NodeId], effects: &Value) -> Result<Value> {
    let objects: Vec<Value> = ids.iter().map(|id| json!({"id": id.0, "effects": effects})).collect();
    install_wat(s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &json!({"objects": objects}).to_string()));
    s.execute("plugin.run", &json!({"id": name, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}))
}

/// The 3D effects one output adds build a limited amount of geometry together. An output that takes
/// the limit exactly is applied, and one step more is refused with the document as it was: many
/// small solids are refused where one larger solid alone is taken.
#[test]
fn a_filters_3d_effects_build_a_limited_amount_of_geometry() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..6).map(|i| rect(&mut s, 10.0 + 40.0 * f64::from(i), "#ff0000")).collect();
    let extruded = json!([{"id": "threeD.extrude", "params": {"depth": 20}}]);
    // The steps that checking the effect takes on each object.
    let params = effects::new_effect("threeD.extrude", &json!({"depth": 20})).unwrap().params;
    let before_steps = effects::geometry_work();
    for id in &ids {
        effects::validate_three_d_in(None, &node(&s, *id), "threeD.extrude", &params).unwrap();
    }
    let needed = effects::geometry_work() - before_steps;
    assert!(needed > 6 * 32, "each solid has faces: {needed}");
    let before = s.doc().unwrap().doc.clone();
    let limit = GeometryLimit::new(needed - 1);
    let undo = s.doc().unwrap().history.undo.len();
    let e = set_effects(&mut s, "test.engine.solidspast", &ids, &extruded).unwrap_err().to_string();
    assert!(e.contains("objects[5].effects") && e.contains(&format!("more than {} steps", needed - 1)), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    drop(limit);
    let limit = GeometryLimit::new(needed);
    set_effects(&mut s, "test.engine.solidsat", &ids, &extruded).unwrap();
    assert_eq!(ids.iter().filter(|id| node(&s, **id).appearance.effects.len() == 1).count(), ids.len());
    run(&mut s, "edit.undo", json!({}));
    // The solid is counted from the shape after the geometry effects the output puts before it.
    let copied = json!([{"id": "distort.transform", "params": {"moveH": 15, "copies": 20}}, {"id": "threeD.extrude", "params": {"depth": 20}}]);
    let e = set_effects(&mut s, "test.engine.solidscopied", &ids[..2], &copied).unwrap_err().to_string();
    assert!(e.contains("objects[1].effects") && e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    // One effect has only the limits of one effect.
    drop(limit);
    let _limit = GeometryLimit::new(1);
    let twisted = json!([{"id": "threeD.extrude", "params": {"depth": 20, "twist": 180}}]);
    set_effects(&mut s, "test.engine.solidone", &ids[..1], &twisted).unwrap();
    assert_eq!(node(&s, ids[0]).appearance.effects[0].params["twist"].as_f64(), Some(180.0));
}

/// The region of a clipping path measured while the geometry of an output is limited is whole: it is
/// kept for later clicks and measurements. Its steps count.
#[test]
fn a_clipping_region_kept_for_clicks_is_whole_inside_a_geometry_limit() {
    use craft_geom::{Rect, shapes};
    // A session registers how the document measures such a region.
    let _s = Session::new();
    let member =
        |id: u64, x: f64| std::sync::Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Default::default()));
    let mut mask = Node::group(NodeId(1), vec![member(2, 0.0), member(3, 4.0)]);
    mask.extras_mut().clip_intersect = true;
    let before = effects::geometry_work();
    let limited = effects::within_geometry_work(0, || mask.clip_box(None)).expect("the members overlap");
    assert!(effects::geometry_work() > before);
    assert!((limited.x0 - 4.0).abs() < 0.01 && (limited.x1 - 10.0).abs() < 0.01, "{limited:?}");
    assert_eq!(mask.clip_box(None), Some(limited), "the same region after the limit");
}

/// The limit on the geometry of one output counts only the 3D effects the output adds: those the
/// objects already had are not built again, and other effects build none.
#[test]
fn a_filters_geometry_limit_counts_only_the_3d_effects_it_adds() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..4).map(|i| rect(&mut s, 10.0 + 40.0 * f64::from(i), "#ff0000")).collect();
    let _limit = GeometryLimit::new(1);
    let roughened = json!([{"id": "distort.roughen"}]);
    set_effects(&mut s, "test.engine.roughall", &ids, &roughened).unwrap();
    assert_eq!(ids.iter().filter(|id| node(&s, **id).appearance.effects[0].id == "distort.roughen").count(), ids.len());
    run(&mut s, "edit.undo", json!({}));
    // Two objects get a solid each, one output at a time.
    let extruded = json!([{"id": "threeD.extrude", "params": {"depth": 20}}]);
    set_effects(&mut s, "test.engine.firstsolid", &ids[..1], &extruded).unwrap();
    set_effects(&mut s, "test.engine.secondsolid", &ids[1..2], &extruded).unwrap();
    // With what those two have kept, a third object's is the first the output adds.
    let kept = json!(node(&s, ids[0]).appearance.effects);
    assert_eq!(kept, json!(node(&s, ids[1]).appearance.effects));
    set_effects(&mut s, "test.engine.thirdsolid", &ids[..3], &kept).unwrap();
    assert_eq!(node(&s, ids[2]).appearance.effects, node(&s, ids[0]).appearance.effects);
    // Two objects without one add two.
    let more = [rect(&mut s, 200.0, "#ff0000"), ids[3]];
    let before = s.doc().unwrap().doc.clone();
    let e = set_effects(&mut s, "test.engine.twomore", &more, &kept).unwrap_err().to_string();
    assert!(e.contains("].effects") && e.contains("more than 1 steps"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
}
