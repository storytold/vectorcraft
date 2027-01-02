//! The limit that the 3D effects of one plug-in's output share on building their geometry.

use vectorcraft_doc::Node;
use vectorcraft_render::effects;

use super::*;
use crate::cmd::plugin::GeometryLimit;

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// Runs a new filter `name` on objects `ids` that gives each of them `value` for `key`.
fn set_key(s: &mut Session, name: &str, ids: &[NodeId], key: &str, value: &Value) -> Result<Value> {
    let objects: Vec<Value> = ids.iter().map(|id| json!({"id": id.0, key: value})).collect();
    install_wat(s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &json!({"objects": objects}).to_string()));
    s.execute("plugin.run", &json!({"id": name, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}))
}

/// Runs a new filter `name` on objects `ids` that gives each of them the effects `effects`.
fn set_effects(s: &mut Session, name: &str, ids: &[NodeId], effects: &Value) -> Result<Value> {
    set_key(s, name, ids, "effects", effects)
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

/// `count` rectangles that each have an Extrude & Bevel.
fn extruded(s: &mut Session, count: u8) -> Vec<NodeId> {
    let ids: Vec<NodeId> = (0..count).map(|i| rect(s, 10.0 + 40.0 * f64::from(i), "#ff0000")).collect();
    let list: Vec<u64> = ids.iter().map(|id| id.0).collect();
    run(s, "effect.apply", json!({"effect": "threeD.extrude", "ids": list, "params": {"depth": 20}}));
    ids
}

/// Objects that an output gives new paths and makes guides are not drawn with the 3D effects they
/// keep, so those do not count.
#[test]
fn new_guide_paths_do_not_count_the_3d_effects_they_keep() {
    let mut s = session();
    let ids = extruded(&mut s, 2);
    let _limit = GeometryLimit::new(1);
    let name = "test.engine.reshapedguides";
    let objects: Vec<Value> = ids.iter().map(|id| json!({"id": id.0, "path": triangle(), "guide": true})).collect();
    let output = json!({"objects": objects});
    install_wat(&mut s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &output.to_string()));
    run(&mut s, "plugin.run", json!({"id": name, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    for id in ids {
        let n = node(&s, id);
        assert!(n.is_guide());
        assert_eq!(n.path_data(), Some(&triangle()));
        assert_eq!(n.appearance.effects.len(), 1);
    }
}

/// The solids that objects with a 3D effect get from the new paths of one output count together: an
/// output that takes the limit exactly is applied, and one step more is refused with the document as
/// it was. Paths given as they were, and new colors, do not count.
#[test]
fn a_filters_new_paths_of_3d_objects_build_a_limited_amount_of_geometry() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let ids = extruded(&mut s, 4);
    let before = s.doc().unwrap().doc.clone();
    // The steps that the solids of the new paths take.
    set_key(&mut s, "test.engine.paths", &ids, "path", &json!(triangle())).unwrap();
    let start = effects::geometry_work();
    for id in &ids {
        let n = node(&s, *id);
        let e = &n.appearance.effects[0];
        effects::validate_three_d_at_in(None, &n, &e.id, &e.params, (None, 0)).unwrap();
    }
    let needed = effects::geometry_work() - start;
    assert!(needed > 4 * 32, "each solid has faces: {needed}");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, before);
    let limit = GeometryLimit::new(needed - 1);
    let e = set_key(&mut s, "test.engine.pathspast", &ids, "path", &json!(triangle())).unwrap_err().to_string();
    assert!(e.contains(&format!("object {}:", ids[3].0)) && e.contains(&format!("more than {} steps", needed - 1)), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    drop(limit);
    let limit = GeometryLimit::new(needed);
    set_key(&mut s, "test.engine.pathsat", &ids, "path", &json!(triangle())).unwrap();
    assert_eq!(ids.iter().filter(|id| node(&s, **id).path_data() == Some(&triangle())).count(), ids.len());
    drop(limit);
    // The same paths again, and other colors, build no other solids.
    let _limit = GeometryLimit::new(1);
    set_key(&mut s, "test.engine.samepaths", &ids, "path", &json!(triangle())).unwrap();
    let green = Paint::solid(Color::from_hex("#00ff00").unwrap());
    set_key(&mut s, "test.engine.recolor", &ids, "fills", &json!([green])).unwrap();
    assert_eq!(ids.iter().filter(|id| node(&s, **id).appearance.fill_paint() == green).count(), ids.len());
}

/// A 3D effect after a plug-in effect that paints its pieces counts the solids that it draws: those of the pieces, or
/// those of the object's own path when the pieces name a swatch.
#[test]
fn a_kept_3d_effect_counts_the_solids_it_draws_after_painted_pieces() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#00ff00", "global": true}));
    let plain = serde_json::to_value(Paint::solid(Color::from_hex("#00ff00").unwrap())).unwrap();
    let mut ink = plain.clone();
    ink["swatch"] = json!("Ink");
    let mut counted = vec![];
    for (name, fill, from_path) in [("inkpieces", ink, true), ("plainpieces", plain, false)] {
        let pieces: Vec<Value> = [40.0, 80.0, 120.0]
            .map(|x| {
                let corners = [Point::new(x, 40.0), Point::new(x + 20.0, 40.0), Point::new(x + 20.0, 60.0), Point::new(x, 60.0)];
                json!({"path": PathData::single(SubPath::polyline(&corners, true)), "fills": [fill]})
            })
            .into();
        let painting =
            json!({"id": format!("test.engine.{name}"), "name": name, "version": "1", "kind": "effect", "api": 2, "paintOutput": true, "params": {}});
        install_wat(&mut s, &tpl::returning(&painting.to_string(), &json!({"objects": pieces}).to_string()));
        let ids = [10.0, 50.0].map(|x| rect(&mut s, x, "#ff0000"));
        for effect in [format!("plugin.test.engine.{name}"), "threeD.extrude".into()] {
            run(&mut s, "effect.apply", json!({"effect": effect, "ids": ids.map(|id| id.0), "item": null}));
        }
        let before = s.doc().unwrap().doc.clone();
        set_key(&mut s, &format!("test.engine.{name}paths"), &ids, "path", &json!(triangle())).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        // The steps that the solids of the new paths take.
        let start = effects::geometry_work();
        for id in &ids {
            let n = node(&s, *id);
            let e = &n.appearance.effects[1];
            effects::validate_three_d_at_in(Some(&doc), &n, &e.id, &e.params, (None, 1)).unwrap();
        }
        let needed = effects::geometry_work() - start;
        // The solid that is drawn, beside the one of the path without the plug-in effect.
        let n = node(&s, ids[0]);
        let mut alone = n.clone();
        alone.appearance.effects.remove(0);
        let [drawn, of_path] = [&n, &alone].map(|n| effects::solid_art_in(Some(&doc), n).unwrap());
        assert_eq!(drawn == of_path, from_path, "{name}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before);
        let limit = GeometryLimit::new(needed - 1);
        let e = set_key(&mut s, &format!("test.engine.{name}past"), &ids, "path", &json!(triangle())).unwrap_err().to_string();
        assert!(e.contains(&format!("object {}:", ids[1].0)) && e.contains(&format!("more than {} steps", needed - 1)), "{e}");
        assert_eq!(s.doc().unwrap().doc, before);
        drop(limit);
        let _limit = GeometryLimit::new(needed);
        set_key(&mut s, &format!("test.engine.{name}at"), &ids, "path", &json!(triangle())).unwrap();
        assert_eq!(s.doc().unwrap().doc, doc);
        counted.push(needed);
    }
    assert!(counted[1] > counted[0], "three pieces take more steps than one path: {counted:?}");
}

/// A 3D effect counts what a plug-in effect before it makes of the paints as they are drawn, with the swatch of the
/// document that a Duotone on the fill links them to.
#[test]
fn a_kept_3d_effect_counts_what_a_plugin_makes_of_a_fill_linked_to_a_swatch() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#00ff00", "global": true}));
    let squares = [40.0, 80.0, 120.0].map(|x| {
        let corners = [Point::new(x, 40.0), Point::new(x + 20.0, 40.0), Point::new(x + 20.0, 60.0), Point::new(x, 60.0)];
        SubPath::polyline(&corners, true)
    });
    let linked = json!({"objects": [{"path": PathData::new(squares.into())}]}).to_string();
    let other = json!({"objects": [{"path": triangle()}]}).to_string();
    let manifest = tpl::manifest("test.engine.inkshape", "effect", "{}");
    install_wat(&mut s, &tpl::when_given_else(&manifest, tpl::Given::Input, r#""swatch":"Ink""#, &linked, &other));
    let ids = [10.0, 50.0].map(|x| rect(&mut s, x, "#ff0000"));
    for effect in ["plugin.test.engine.inkshape", "threeD.extrude"] {
        run(&mut s, "effect.apply", json!({"effect": effect, "ids": ids.map(|id| id.0), "item": null}));
    }
    let duotone = effects::new_effect("addon.color.duotone", &json!({"tones": [{"color": "#00ff00", "swatch": "Ink"}]})).unwrap();
    s.edit("Set up", |d, _| {
        for id in &ids {
            d.node_mut(*id).unwrap().appearance.items[0].effects_mut().push(duotone.clone());
        }
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    set_key(&mut s, "test.engine.inkshapepaths", &ids, "path", &json!(triangle())).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    // The steps that the solids of the new paths take, with the swatches of the document and without them.
    let steps = |within: Option<&vectorcraft_doc::Document>| {
        let start = effects::geometry_work();
        for id in &ids {
            let n = node(&s, *id);
            let e = &n.appearance.effects[1];
            effects::validate_three_d_at_in(within, &n, &e.id, &e.params, (None, 1)).unwrap();
        }
        effects::geometry_work() - start
    };
    let needed = steps(Some(&doc));
    assert!(needed > steps(None) + 1, "three squares take more steps than one triangle: {needed}");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, before);
    let _limit = GeometryLimit::new(needed - 1);
    let e = set_key(&mut s, "test.engine.inkshapepast", &ids, "path", &json!(triangle())).unwrap_err().to_string();
    assert!(e.contains(&format!("object {}:", ids[1].0)) && e.contains(&format!("more than {} steps", needed - 1)), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A 3D effect an object keeps counts again when the output puts a geometry effect before it.
#[test]
fn a_kept_3d_effect_counts_after_a_new_geometry_effect() {
    let mut s = session();
    let ids = extruded(&mut s, 2);
    let kept = node(&s, ids[0]).appearance.effects[0].clone();
    assert_eq!(node(&s, ids[1]).appearance.effects[0], kept);
    let _limit = GeometryLimit::new(1);
    let before = s.doc().unwrap().doc.clone();
    let copied = json!([{"id": "distort.transform", "params": {"moveH": 15, "copies": 3}}, kept]);
    let e = set_effects(&mut s, "test.engine.copybefore", &ids, &copied).unwrap_err().to_string();
    assert!(e.contains(&format!("object {}:", ids[1].0)) && e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    // After the 3D effect, another effect leaves its solid as it is.
    let shaded = json!([kept, {"id": "stylize.dropShadow"}]);
    set_effects(&mut s, "test.engine.shadeafter", &ids, &shaded).unwrap();
    assert_eq!(node(&s, ids[1]).appearance.effects.len(), 2);
    // So do a hidden effect and a change of color before it.
    let hidden = json!([
        {"id": "distort.transform", "params": {"moveH": 15, "copies": 3}, "visible": false},
        {"id": "adjust.brightnessContrast", "params": {"brightness": 10}},
        kept,
    ]);
    set_effects(&mut s, "test.engine.hiddenbefore", &ids, &hidden).unwrap();
    assert_eq!(node(&s, ids[1]).appearance.effects.len(), 3);
}

/// The object's own geometry effects shape its fills too, so a 3D effect that a fill keeps counts
/// again when the output adds one.
#[test]
fn a_kept_3d_effect_of_a_fill_counts_after_a_new_geometry_effect() {
    let mut s = session();
    let ids = extruded(&mut s, 2);
    s.edit("Set up", |d, _| {
        for id in &ids {
            let ap = &mut d.node_mut(*id).unwrap().appearance;
            let own = std::mem::take(&mut ap.effects);
            ap.items[0].effects_mut().extend(own);
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(node(&s, ids[1]).appearance.items[0].effects().len(), 1);
    let _limit = GeometryLimit::new(1);
    let before = s.doc().unwrap().doc.clone();
    let copied = json!([{"id": "distort.transform", "params": {"moveH": 15, "copies": 3}}]);
    let e = set_effects(&mut s, "test.engine.copyfills", &ids, &copied).unwrap_err().to_string();
    assert!(e.contains(&format!("object {}:", ids[1].0)) && e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// An output that gives a new path and the 3D effect the object already has, with the defaults left
/// out of its parameters, has one effect.
#[test]
fn a_3d_effect_given_again_with_a_new_path_counts_once() {
    let mut s = session();
    let ids = extruded(&mut s, 1);
    let short = json!([{"id": "threeD.extrude", "params": {"depth": 20}}]);
    assert_ne!(node(&s, ids[0]).appearance.effects[0].params, short[0]["params"], "the stored effect has its defaults");
    let _limit = GeometryLimit::new(1);
    let name = "test.engine.givenagain";
    let output = json!({"objects": [{"id": ids[0].0, "path": triangle(), "effects": short}]});
    install_wat(&mut s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &output.to_string()));
    run(&mut s, "plugin.run", json!({"id": name, "ids": [ids[0].0]}));
    let n = node(&s, ids[0]);
    assert_eq!((n.path_data(), n.appearance.effects.len()), (Some(&triangle()), 1));
}

/// Groups `ids` and gives the group an Extrude & Bevel → the group's id.
fn extruded_group(s: &mut Session, ids: &[NodeId]) -> u64 {
    let list: Vec<u64> = ids.iter().map(|id| id.0).collect();
    let group = run(s, "object.group", json!({"ids": list}))["id"].as_u64().unwrap();
    run(s, "effect.apply", json!({"effect": "threeD.extrude", "ids": [group], "params": {"depth": 20}}));
    group
}

/// The 3D effects of groups count for an output that deletes members of them or makes guides of
/// them: the groups build from the members left.
#[test]
fn the_3d_effects_of_groups_count_when_an_output_takes_members_from_them() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..4).map(|i| rect(&mut s, 10.0 + 40.0 * f64::from(i), "#ff0000")).collect();
    extruded_group(&mut s, &ids[..2]);
    let second = extruded_group(&mut s, &ids[2..]);
    let _limit = GeometryLimit::new(1);
    let before = s.doc().unwrap().doc.clone();
    let name = "test.engine.deletes";
    let output = json!({"objects": [{"id": ids[0].0}, {"id": ids[2].0}]});
    install_wat(&mut s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &output.to_string()));
    let e = s.execute("plugin.run", &json!({"id": name, "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap_err().to_string();
    assert!(e.contains(&format!("object {second}:")) && e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    let e = set_key(&mut s, "test.engine.guides", &[ids[0], ids[2]], "guide", &json!(true)).unwrap_err().to_string();
    assert!(e.contains(&format!("object {second}:")) && e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    // The groups do not build from guides, so new ones in them do not count.
    let name = "test.engine.newguides";
    let guide = json!({"path": triangle(), "guide": true});
    let output = json!({"objects": [{"id": ids[0].0}, guide, {"id": ids[2].0}, guide]});
    install_wat(&mut s, &tpl::returning(&tpl::manifest(name, "filter", "{}"), &output.to_string()));
    run(&mut s, "plugin.run", json!({"id": name, "ids": [ids[0].0, ids[2].0]}));
    let group = node(&s, NodeId(second));
    assert_eq!(group.children().unwrap().iter().filter(|c| c.is_guide()).count(), 1);
}

/// Replacing generated art with guides counts the surrounding groups' 3D effects.
/// Replacing guides with other guides adds no work for those effects.
#[test]
fn redrawing_generated_art_as_guides_counts_the_surrounding_groups_3d_effect() {
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let id = "test.engine.generatedguides";
    let manifest = tpl::generator(id, r#"{"size":{"type":"int","min":1,"max":100,"default":10}}"#);
    let fill = Paint::solid(Color::from_hex("#ff0000").unwrap());
    let art = json!({"objects": [{"path": triangle(), "fills": [fill]}]});
    let guides = json!({"objects": [{"path": triangle(), "guide": true}]});
    install_wat(&mut s, &tpl::when_given_else(&manifest, tpl::Given::Params, r#""size":10"#, &art.to_string(), &guides.to_string()));
    let generated = NodeId(run(&mut s, "plugin.generate", json!({"id": id}))["id"].as_u64().unwrap());
    let others = [rect(&mut s, 50.0, "#ff0000"), rect(&mut s, 90.0, "#ff0000")];
    let inner = extruded_group(&mut s, &[generated, others[0]]);
    let outer = extruded_group(&mut s, &[NodeId(inner), others[1]]);
    let edit = json!({"id": generated.0, "params": {"size": 20}});
    let before = s.doc().unwrap().doc.clone();
    let limit = GeometryLimit::new(1);
    let e = s.execute("plugin.editGenerated", &edit).unwrap_err().to_string();
    assert!(e.contains(&format!("object {outer}:")) && e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    drop(limit);
    run(&mut s, "plugin.editGenerated", edit);
    assert_eq!(node(&s, generated).children().unwrap().iter().map(|c| c.is_guide()).collect::<Vec<_>>(), [true]);
    let _limit = GeometryLimit::new(1);
    let edited = run(&mut s, "plugin.editGenerated", json!({"id": generated.0, "params": {"size": 30}}));
    assert_eq!(edited["changed"], true);
    assert_eq!(node(&s, generated).children().unwrap().iter().map(|c| c.is_guide()).collect::<Vec<_>>(), [true]);
}

/// The 3D effects of groups count when an output changes the opacity of members to 0, which casts no
/// shadow, and not when it changes it to another value.
#[test]
fn a_members_opacity_crossing_zero_counts_the_groups_3d_effect() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..4).map(|i| rect(&mut s, 10.0 + 40.0 * f64::from(i), "#ff0000")).collect();
    extruded_group(&mut s, &ids[..2]);
    let second = extruded_group(&mut s, &ids[2..]);
    let _limit = GeometryLimit::new(1);
    let members = [ids[0], ids[2]];
    set_key(&mut s, "test.engine.fade", &members, "opacity", &json!(0.5)).unwrap();
    assert_eq!(node(&s, ids[2]).opacity, 0.5);
    let e = set_key(&mut s, "test.engine.fadeout", &members, "opacity", &json!(0.0)).unwrap_err().to_string();
    assert!(e.contains(&format!("object {second}:")) && e.contains("steps to build together"), "{e}");
    assert_eq!(node(&s, ids[2]).opacity, 0.5);
}

/// The 3D effect of a group counts once for an output that changes members of it.
#[test]
fn a_filters_new_paths_count_the_3d_effects_of_the_groups_around_them() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..3).map(|i| rect(&mut s, 10.0 + 40.0 * f64::from(i), "#ff0000")).collect();
    extruded_group(&mut s, &ids[..2]);
    let second = extruded_group(&mut s, &ids[2..]);
    let _limit = GeometryLimit::new(1);
    // Both members of the first group: its effect is the one effect of the output.
    set_key(&mut s, "test.engine.onegroup", &ids[..2], "path", &json!(triangle())).unwrap();
    assert_eq!(node(&s, ids[1]).path_data(), Some(&triangle()));
    run(&mut s, "edit.undo", json!({}));
    let before = s.doc().unwrap().doc.clone();
    let e = set_key(&mut s, "test.engine.twogroups", &ids[1..], "path", &json!(triangle())).unwrap_err().to_string();
    assert!(e.contains(&format!("object {second}:")) && e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// New objects from a plug-in tool take the current look when the tool supplies no look.
/// The 3D effect counts for drawn objects. Guides add no work for that effect.
#[test]
fn a_tools_objects_with_the_3d_effect_of_the_current_look_count() {
    let mut s = session();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    let ids = extruded(&mut s, 1);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.set", json!({"ids": [ids[0].0]}));
    let id = "test.engine.looks";
    let permissions = json!(["doc.read", "doc.write", "ui.tool"]);
    let manifest = json!({
        "id": id, "name": "Looks", "version": "1.0.0", "abi": 1, "api": 8, "kind": "tool", "toolGroup": "rectangle", "permissions": permissions,
    });
    let wasm = wat::parse_str(tpl::tool(&manifest.to_string(), &[("down", "{}")])).unwrap();
    let data = vectorcraft_format::base64_encode(&wasm);
    run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": permissions, "replace": true}));
    let edit = json!({"id": id, "objects": [{"path": triangle()}, {"path": triangle()}]});
    let before = s.doc().unwrap().doc.clone();
    let limit = GeometryLimit::new(1);
    let e = s.execute("plugin.toolEdit", &edit).unwrap_err().to_string();
    assert!(e.contains("steps to build together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    drop(limit);
    let made = run(&mut s, "plugin.toolEdit", edit);
    let look = node(&s, ids[0]).appearance.effects.clone();
    let made: Vec<NodeId> = made["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    assert_eq!(made.iter().map(|id| node(&s, *id).appearance.effects.clone()).collect::<Vec<_>>(), [look.clone(), look.clone()]);

    let _limit = GeometryLimit::new(1);
    let guide = json!({"path": triangle(), "guide": true});
    let made = run(&mut s, "plugin.toolEdit", json!({"id": id, "objects": [guide, guide]}));
    let made = made["ids"].as_array().unwrap();
    assert_eq!(made.len(), 2);
    for id in made {
        let guide = node(&s, NodeId(id.as_u64().unwrap()));
        assert!(guide.is_guide());
        assert_eq!(guide.appearance.effects, look);
    }
}
