//! Repeater command refusals, boundary roles, and atomic option updates.

use std::sync::Arc;

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind, RepeatKind, SymbolRegistration};
use vectorcraft_engine::{Prefs, Session};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
    s
}
fn id_of(value: &Value) -> NodeId {
    NodeId(value["id"].as_u64().unwrap())
}
fn rect(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x":x,"y":y,"width":width,"height":height})).unwrap())
}
fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids":ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
}
fn shapes(s: &mut Session) -> (NodeId, NodeId) {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let art = rect(s, 0.0, 0.0, 10.0, 10.0);
    select(s, &[boundary, art]);
    (boundary, art)
}
fn info(s: &mut Session) -> Value {
    s.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0].clone()
}
fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn style_edits_sources_as_one_step_without_touching_the_boundary() {
    let mut s = session();
    for (name, w) in [("Block", 9.0), ("Dash", 12.0)] {
        let art = rect(&mut s, 180.0, 0.0, w, 8.0);
        select(&mut s, &[art]);
        s.execute("symbol.new", &json!({ "name": name, "keepArt": true, "registration": 0 })).unwrap();
    }
    let (boundary, square) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap()).0;
    let before = undo_steps(&s);
    let added = s.execute("object.repeater.editSources", &json!({ "id": id, "action": "add", "symbol": "Block" })).unwrap();
    let block = added["sources"][1]["id"].as_u64().unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(added["sources"][0]["id"], square.0);
    assert_ne!(block, boundary.0);
    let doc = &s.doc().unwrap().doc;
    let NodeKind::Repeat(spec) = &doc.node(NodeId(id)).unwrap().kind else { panic!("missing Repeater") };
    let symbols = doc.symbol_boxes();
    let centers: Vec<_> = spec.repeated().iter().map(|source| source.geometric_bounds_with(&symbols).unwrap().center()).collect();
    assert!(centers[0].distance(centers[1]) < 1e-9, "registration does not move the added source away from the selection");
    let moved = s.execute("object.repeater.editSources", &json!({ "action": "move", "source": block, "to": 0 })).unwrap();
    assert_eq!(moved["sources"][0]["symbol"], "Block");
    assert_eq!(undo_steps(&s), before + 2);
    let replaced = s.execute("object.repeater.editSources", &json!({ "action": "replace", "source": block, "symbol": "Dash" })).unwrap();
    assert_eq!(replaced["sources"][0]["id"], block);
    assert_eq!(replaced["sources"][0]["symbol"], "Dash");
    assert!(s.execute("object.repeater.editSources", &json!({ "action": "remove", "source": boundary.0 })).is_err());
    assert_eq!(undo_steps(&s), before + 3);
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = s.execute("object.repeater.sources", &json!({ "id": id })).unwrap();
    assert_eq!(undone, moved);
    s.execute("object.repeater.editSources", &json!({ "action": "remove", "source": block })).unwrap();
    assert!(s.execute("object.repeater.editSources", &json!({ "action": "remove", "source": square.0 })).is_err());
    assert_eq!(info(&mut s)["boundary"], boundary.0);
}

#[test]
fn style_centers_added_and_replaced_symbols_by_their_art() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let target = rect(&mut s, 10.0, 15.0, 6.0, 4.0);
    let art = rect(&mut s, 45.0, 35.0, 18.0, 8.0);
    select(&mut s, &[art]);
    let existing = id_of(&s.execute("symbol.new", &json!({ "name": "Offset", "registration": 0 })).unwrap());
    s.edit("Displace the symbol art and name the target", |doc, _| {
        Arc::make_mut(&mut doc.symbols[0].art).transform(Affine::translate((18.0, -12.0)), false);
        doc.node_mut(target).unwrap().name = Some("Keep this name".into());
        Ok(())
    })
    .unwrap();

    let (add_at, replace_at, existing_center, existing_xf) = {
        let doc = &s.doc().unwrap().doc;
        let symbols = doc.symbol_boxes();
        let target = doc.node(target).unwrap().geometric_bounds_with(&symbols).unwrap();
        let existing = doc.node(existing).unwrap();
        let NodeKind::SymbolInstance { xf, .. } = &existing.kind else { panic!("missing symbol instance") };
        let actual = existing.geometric_bounds_with(&symbols).unwrap();
        let add_at = target.union(actual).center();
        let nominal = target.union(existing.geometric_bounds().unwrap()).center();
        assert!(add_at.distance(nominal) > 1.0, "the displaced art changes the center of the source bounds");
        (add_at, target.center(), actual.center(), *xf)
    };
    let id = id_of(&s.execute("object.repeater.make", &json!({ "ids": [boundary.0, target.0, existing.0], "boundary": boundary.0 })).unwrap());
    let check_source = |s: &Session, source: NodeId, at: Point| {
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("missing Repeater") };
        let source = spec.repeated().iter().find(|node| node.id == source).unwrap();
        let NodeKind::SymbolInstance { symbol, xf } = &source.kind else { panic!("missing symbol instance") };
        assert_eq!(symbol, "Offset");
        let bounds = source.geometric_bounds_with(&doc.symbol_boxes()).unwrap();
        assert!(bounds.center().distance(at) < 1e-9, "expected center {at:?}, got {bounds:?}");
        assert_eq!(doc.symbol_registration(symbol), SymbolRegistration(0));
        let expected = Affine::translate(at - existing_center) * existing_xf;
        let error: f64 = xf.as_coeffs().into_iter().zip(expected.as_coeffs()).map(|(got, want)| (got - want).abs()).sum();
        assert!(error < 1e-9, "centering preserves the natural scale and moves the registration point with the art: {error}");
    };

    let added = s.execute("object.repeater.editSources", &json!({ "id": id.0, "action": "add", "symbol": "Offset" })).unwrap();
    let sources = added["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 3);
    check_source(&s, id_of(&sources[2]), add_at);
    let replaced =
        s.execute("object.repeater.editSources", &json!({ "id": id.0, "action": "replace", "source": target.0, "symbol": "Offset" })).unwrap();
    let replaced = replaced["sources"].as_array().unwrap().iter().find(|source| source["id"] == target.0).unwrap();
    assert_eq!(replaced["name"], "Keep this name");
    check_source(&s, target, replace_at);
}

#[test]
fn style_geometry_copies_applies_and_round_trips_without_replacing_art() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({ "spaceX": 19 })).unwrap()).0;
    let packet = s.execute("object.repeater.geometry.copy", &json!({ "id": id })).unwrap();
    s.execute("object.repeater.geometry.save", &json!({ "id": id, "name": "Open grid" })).unwrap();
    s.execute("object.repeater.geometry.save", &json!({ "id": id, "name": "Wide grid", "scope": "preset" })).unwrap();
    let drawing = serde_json::to_vec(&s.doc().unwrap().doc).unwrap();
    let file: Document = serde_json::from_slice(&drawing).unwrap();
    assert!(file.repeater_styles.contains_key("Open grid"));
    assert!(!file.repeater_styles.contains_key("Wide grid"));
    let prefs: Prefs = serde_json::from_slice(&serde_json::to_vec(&s.prefs).unwrap()).unwrap();
    assert!(prefs.repeater_presets.contains_key("Wide grid"));
    s.execute("object.repeater.options", &json!({ "spaceX": 3, "ids": [id] })).unwrap();
    let before = undo_steps(&s);
    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({ "id": id, "data": packet })).unwrap()["changed"], true);
    assert_eq!(info(&mut s)["spaceX"], 19.0);
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(s.execute("object.repeater.geometry.apply", &json!({ "id": id, "name": "Open grid" })).unwrap()["changed"], false);
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(s.execute("object.repeater.sources", &json!({ "id": id })).unwrap()["sources"][0]["id"], square.0);
    assert_eq!(info(&mut s)["boundary"], boundary.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], 3.0);
}

#[test]
fn style_geometry_keeps_target_source_rotation_history() {
    let mut s = session();
    let make_rotated = |s: &mut Session, angle| {
        let boundary = rect(s, 0.0, 0.0, 100.0, 60.0);
        let art = rect(s, 10.0, 10.0, 12.0, 4.0);
        select(s, &[boundary, art]);
        let id = id_of(&s.execute("object.repeater.make", &json!({"geometry":"alongPath","pathOptions":{"rotateByPath":true}})).unwrap());
        s.execute("object.rotate", &json!({"angle":angle,"origin":[0,0]})).unwrap();
        id.0
    };
    let art_angle = |s: &Session, id| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("missing Repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("missing Repeater geometry") };
        grid.guide_art_angle
    };
    let donor = make_rotated(&mut s, 90);
    let target = make_rotated(&mut s, 180);
    s.execute("object.repeater.options", &json!({"ids":[donor],"pathOptions":{"fixedCount":7}})).unwrap();
    let donor_angle = art_angle(&s, donor);
    let target_angle = art_angle(&s, target);
    assert_ne!(donor_angle, 0.0);
    assert_ne!(target_angle, 0.0);
    assert_ne!(donor_angle, target_angle);

    let mut packet = s.execute("object.repeater.geometry.copy", &json!({"id":donor})).unwrap();
    assert!(packet["geometry"].get("guideArtAngle").is_none());
    for scope in ["style", "preset"] {
        s.execute("object.repeater.geometry.save", &json!({"id":donor,"name":"Along Path","scope":scope})).unwrap();
        let saved = if scope == "style" { &s.doc().unwrap().doc.repeater_styles } else { &s.prefs.repeater_presets };
        assert_eq!(saved["Along Path"].guide_art_angle, 0.0);
        assert_eq!(s.execute("object.repeater.geometry.apply", &json!({"id":target,"name":"Along Path","scope":scope})).unwrap()["changed"], true);
        assert_eq!(art_angle(&s, target), target_angle);
        assert_eq!(s.execute("object.repeater.info", &json!({"ids":[target]})).unwrap()["repeaters"][0]["pathOptions"]["fixedCount"], 7);
        s.execute("edit.undo", &json!({})).unwrap();
    }

    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({"id":target})).unwrap()["changed"], true);
    assert_eq!(art_angle(&s, target), target_angle);
    s.execute("edit.undo", &json!({})).unwrap();
    packet["geometry"]["guideArtAngle"] = json!(donor_angle);
    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({"id":target,"data":packet})).unwrap()["changed"], true);
    assert_eq!(art_angle(&s, target), target_angle);
}

#[test]
fn style_distorted_switch_applies_boundary_effects_to_the_repeated_art() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    s.edit("Move Boundary Appearance", |doc, _| {
        doc.node_mut(boundary).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({ "moveH": 40 }),
            visible: true,
        });
        Ok(())
    })
    .unwrap();
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let evaluated = |session: &Session| {
        let doc = &session.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("missing Repeater") };
        spec.expand(Some(doc))
    };
    let artwork = evaluated(&s);
    assert!(artwork[0].appearance.effects.is_empty());
    let clip = &artwork[0].children().unwrap()[0];
    assert!(clip.geometric_bounds().unwrap().x0 > 0.0);
    let steps = undo_steps(&s);
    s.execute("object.repeater.options", &json!({ "distorted": true })).unwrap();
    let distorted = evaluated(&s);
    assert_eq!(distorted[0].appearance.effects[0].id, "distort.transform");
    assert_eq!(distorted[0].appearance.effects[0].params["moveH"], 40);
    assert_eq!(distorted[0].children().unwrap()[0].geometric_bounds().unwrap().x0, 0.0);
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn repeater_review_duplicate_ids_change_one_repeater_once() {
    let mut s = session();
    shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let before = undo_steps(&s);
    assert_eq!(s.execute("object.repeater.options", &json!({"ids":[id.0,id.0],"extentW":30})).unwrap()["changed"], json!(1));
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(s.execute("object.repeater.options", &json!({"ids":[id.0,id.0],"extentW":30})).unwrap()["changed"], json!(0));
    assert!(s.execute("object.repeater.options", &json!({"ids":[id.0,999999],"extentW":40})).is_err());
    assert_eq!(info(&mut s)["extentW"], json!(30.0));
}

#[test]
fn repeater_review_boundary_cannot_move_or_be_removed_before_release() {
    let mut s = session();
    let (boundary, shape) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let layer = s.doc().unwrap().doc.layers[0].id;
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let extra = d.alloc_id();
        let node = vectorcraft_doc::Node::path(
            extra,
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 2.0, 2.0)),
            vectorcraft_doc::Appearance::default_art(),
        );
        d.insert(Some(id), usize::MAX, node).unwrap();
        d.move_node(extra, Some(id), usize::MAX).unwrap();
        let NodeKind::Repeat(spec) = &d.node(id).unwrap().kind else { panic!("a Repeater") };
        assert_eq!(spec.boundary().unwrap().id, boundary);
        assert!(d.remove(boundary).is_err());
    }
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("node.move", &json!({"id":boundary.0,"parent":layer.0})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(info(&mut s)["boundary"], json!(boundary.0));
    assert!(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).remove_many(&[boundary]).is_err());
    assert!(s.execute("node.move", &json!({"id":shape.0,"parent":layer.0})).is_ok());
    select(&mut s, &[id]);
    s.execute("object.repeat.release", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(boundary).is_some());
}

#[test]
fn repeater_review_make_and_options_reject_overflow_without_an_undo_step() {
    let mut s = session();
    let b = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let a = rect(&mut s, 0.0, 0.0, 1.0, 1.0);
    select(&mut s, &[a, b]);
    let before = undo_steps(&s);
    let bad = json!({"extentW":1e308,"extentH":1e308,"content":1000,"spaceX":0,"spaceY":0,"fixedTileCount":true});
    assert!(s.execute("object.repeater.make", &bad).is_err());
    assert_eq!(undo_steps(&s), before);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &bad).is_err());
    assert_eq!(undo_steps(&s), before);
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

#[test]
fn repeater_review_make_validates_filled_area_and_final_frame() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    *std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(boundary).unwrap() = vectorcraft_doc::Node::path(
        boundary,
        craft_geom::shapes::line(craft_geom::Point::ZERO, craft_geom::Point::new(80.0, 80.0)),
        vectorcraft_doc::Appearance::default_art(),
    );
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &json!({"boundary": boundary.0})).is_err());
    assert_eq!(undo_steps(&s), before);
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 1e-10, 10.0);
    let source = rect(&mut s, 20.0, 0.0, 1.0, 1.0);
    select(&mut s, &[boundary, source]);
    s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap();
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

#[test]
fn repeater_review_work_limit_refuses_make_and_options_atomically() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    let mut path = craft_geom::BezPath::new();
    path.move_to((-100.0, -100.0));
    path.curve_to((-100.0, 100.0), (100.0, -100.0), (100.0, 100.0));
    path.line_to((100.01, 100.0));
    path.curve_to((100.01, -100.0), (-99.99, 100.0), (-99.99, -100.0));
    path.close_path();
    *std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(boundary).unwrap() =
        vectorcraft_doc::Node::path(boundary, craft_geom::PathData::from_bezpath(&path), vectorcraft_doc::Appearance::default_art());
    let dense = json!({"boundary":boundary.0,"extentW":0.0001,"extentH":0.0001,"spaceX":0,"spaceY":0,"clipped":false});
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &dense).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.repeater.make", &json!({"boundary":boundary.0})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &dense).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    assert!(info(&mut s)["copies"].as_u64().unwrap() > 0);
}

fn geometry_replay_session(doc: &Document) -> Session {
    let mut replay = session();
    replay
        .edit("Restore drawing", |drawing, _| {
            *drawing = doc.clone();
            Ok(())
        })
        .unwrap();
    replay
}

#[test]
fn style_geometry_clipboard_paste_records_replay_data() {
    let mut s = session();
    shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({"spaceX":19})).unwrap()).0;
    let mut packet = s.execute("object.repeater.geometry.copy", &json!({"id":id})).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX":3})).unwrap();
    let drawing = s.doc().unwrap().doc.clone();
    s.execute("object.repeater.geometry.paste", &json!({"id":id})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    let mut replay = geometry_replay_session(&drawing);
    assert!(replay.execute(&command, &json!({"id":id})).unwrap_err().to_string().contains("copy Repeater geometry first"));
    replay.replay(&command, &params).unwrap();
    select(&mut replay, &[NodeId(id)]);
    assert_eq!(info(&mut replay)["spaceX"], 19.0);
    // Explicit packets win over the clipboard and retain extra fields verbatim.
    packet["geometry"]["spaceX"] = json!(7.0);
    packet["note"] = json!("explicit packet");
    s.execute(&command, &json!({"id":id,"data":packet})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["data"], packet);
    assert_eq!(info(&mut s)["spaceX"], 7.0);
    let before = s.doc().unwrap().doc.clone();
    let entries = s.journal.len();
    for data in [json!({"format":"bad"}), json!({"format":"vectorcraft.repeater.geometry","geometry":{}})] {
        assert!(s.execute(&command, &json!({"id":id,"data":data})).is_err());
    }
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.journal.len(), entries);
}

#[test]
fn style_geometry_apply_records_resolved_style_and_preset() {
    for scope in ["style", "preset"] {
        let mut s = session();
        shapes(&mut s);
        let id = id_of(&s.execute("object.repeater.make", &json!({"spaceX":19})).unwrap()).0;
        s.execute("object.repeater.geometry.save", &json!({"id":id,"name":"Wide","scope":scope})).unwrap();
        s.execute("object.repeater.options", &json!({"spaceX":3})).unwrap();
        let drawing = s.doc().unwrap().doc.clone();
        s.execute("object.repeater.geometry.apply", &json!({"id":id,"name":"Wide","scope":scope})).unwrap();
        let (command, params) = s.journal.last().unwrap().clone();
        for conflicting in [false, true] {
            let mut replay = geometry_replay_session(&drawing);
            replay
                .edit("Clear styles", |doc, _| {
                    doc.repeater_styles.clear();
                    Ok(())
                })
                .unwrap();
            select(&mut replay, &[NodeId(id)]);
            if conflicting {
                replay.execute("object.repeater.geometry.save", &json!({"id":id,"name":"Wide","scope":scope})).unwrap();
            }
            replay.replay(&command, &params).unwrap();
            assert_eq!(info(&mut replay)["spaceX"], 19.0);
            let packet = params["data"].clone();
            assert_eq!(replay.execute(&command, &json!({"id":id,"data":packet})).unwrap()["changed"], false);
            assert_eq!(replay.journal.last().unwrap().1["data"], packet);
        }
        let before = s.doc().unwrap().doc.clone();
        let entries = s.journal.len();
        assert!(s.execute(&command, &json!({"id":id,"name":"Missing","scope":scope})).is_err());
        for data in [json!({"format":"bad"}), json!({"format":"vectorcraft.repeater.geometry","geometry":{}})] {
            assert!(s.execute(&command, &json!({"id":id,"data":data})).is_err());
        }
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.journal.len(), entries);
    }
}

#[test]
fn style_source_edits_protect_locked_and_hidden_sources() {
    let mut s = session();
    let art = rect(&mut s, 150.0, 0.0, 10.0, 10.0);
    select(&mut s, &[art]);
    s.execute("symbol.new", &json!({"name":"Block"})).unwrap();
    let (_, source) = shapes(&mut s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap()).0;
    s.execute("object.repeater.editSources", &json!({"id":id,"action":"add","symbol":"Block"})).unwrap();
    for hidden in [false, true] {
        s.edit("Protect source", |doc, _| {
            let node = doc.node_mut(source).unwrap();
            node.locked = !hidden;
            node.visible = !hidden;
            Ok(())
        })
        .unwrap();
        for action in ["remove", "replace", "move"] {
            let before = s.doc().unwrap().doc.clone();
            let steps = undo_steps(&s);
            assert!(
                s.execute("object.repeater.editSources", &json!({"id":id,"action":action,"source":source.0,"symbol":"Block","to":1})).is_err(),
                "{action}"
            );
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(undo_steps(&s), steps);
        }
        s.execute("object.repeater.editSources", &json!({"id":id,"action":"add","symbol":"Block"})).unwrap();
    }
    s.edit("Unlock source", |doc, _| {
        let node = doc.node_mut(source).unwrap();
        node.locked = false;
        node.visible = true;
        Ok(())
    })
    .unwrap();
    s.execute("object.repeater.editSources", &json!({"id":id,"action":"remove","source":source.0})).unwrap();
}
