//! Object → Path items that work on paths are disabled while only non-path objects are selected.

use serde_json::json;

use crate::*;

const PATH_ITEMS: [&str; 9] = [
    "path.reverse",
    "path.join",
    "path.average",
    "path.averageJoin",
    "object.path.simplify",
    "object.path.smooth",
    "object.path.addAnchorPoints",
    "object.path.divideObjectsBelow",
    "object.path.splitIntoGrid",
];

fn enabled(s: &Session, id: &str) -> bool {
    command_specs().iter().find(|c| c.id == id).is_some_and(|c| (c.enabled)(s).is_ok())
}

#[test]
fn path_items_need_a_path_selected() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap();
    for id in PATH_ITEMS {
        assert!(!enabled(&s, id), "{id} enabled for text");
    }
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    for id in PATH_ITEMS {
        assert!(enabled(&s, id), "{id} disabled for a path");
    }
}

/// Commands outside Object → Path that work on paths and leave guides alone.
const PATH_COMMANDS: &[&str] = &[
    "view.guides.make",
    "addon.packaging.setRole",
    "path.mirrorCut",
    "path.lineCut",
    "path.rectCut",
    "addon.pathtools.setAnchor",
    "addon.pathtools.smooth",
    "addon.pathtools.corner",
    "addon.pathtools.equalize",
    "addon.pathtools.addPoints",
    "addon.pathtools.close",
    "addon.pathtools.divideDashes",
    "addon.pathtools.expandDashes",
];

const PARAMETRIC_SHAPE_COMMANDS: &[&str] =
    &["addon.pathtools.shape.convert", "addon.pathtools.shape.reverseSlice", "addon.pathtools.shape.duplicateReverseSlice"];

/// Commands that work on paths and are also on for a guide path.
const PATH_OR_GUIDE_COMMANDS: &[&str] = &[
    "object.shape.convertToShape",
    "addon.contour.set",
    "addon.pathtools.tangentCircle",
    "addon.pathtools.commonTangents",
    "addon.pathtools.centerline",
    "path.convertAnchors",
];

/// Why command `id` is off; `None` while it is on.
fn why_off(s: &Session, id: &str) -> Option<String> {
    (find_command(id).unwrap_or_else(|| panic!("no command {id}")).enabled)(s).err()
}

/// Places a 4 × 4 px image, which is then the selection.
fn placed_image(s: &mut Session) -> u64 {
    vectorcraft_engine_test_support::menucmds::place_png_sized(s, 4, 4).0
}

fn select(s: &mut Session, ids: &[u64]) {
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects.len(), ids.len(), "{ids:?} is the selection");
}

#[test]
fn path_commands_are_off_until_the_selection_holds_a_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let image = placed_image(&mut s);
    let text = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let all = [PATH_COMMANDS, PARAMETRIC_SHAPE_COMMANDS, PATH_OR_GUIDE_COMMANDS].concat();
    let rows: [(&str, &[u64], Option<&str>); _] = [
        ("nothing", &[], Some("nothing selected")),
        ("an image", &[image], Some("select a path")),
        ("type", &[text], Some("select a path")),
        ("an image and type", &[image, text], Some("select a path")),
        ("a path", &[path], None),
        ("a path and an image", &[path, image], None),
    ];
    for (selected, ids, why) in rows {
        select(&mut s, ids);
        for id in &all {
            assert_eq!(why_off(&s, id).as_deref(), why, "{id} with {selected}");
        }
    }

    select(&mut s, &[path, text]);
    s.execute("object.group", &json!({})).unwrap();
    for id in &all {
        assert_eq!(why_off(&s, id), None, "{id} with a group that holds a path");
    }
}

#[test]
fn a_guide_path_counts_only_for_the_commands_that_take_guides() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let guide = s.execute("path.create", &json!({"d": "M10 10 L50 10 L50 30 L10 30 Z"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.execute("view.guides.make", &json!({})).unwrap()["count"], 1);
    select(&mut s, &[guide]);
    for id in PATH_COMMANDS.iter().chain(PARAMETRIC_SHAPE_COMMANDS) {
        assert_eq!(why_off(&s, id).as_deref(), Some("select a path"), "{id}");
    }
    for id in PATH_OR_GUIDE_COMMANDS {
        assert_eq!(why_off(&s, id), None, "{id}");
    }
    assert_eq!(s.execute("object.shape.convertToShape", &json!({})).unwrap()["converted"], 1);
}

#[test]
fn the_clipping_path_of_an_image_is_no_path_to_cut_or_to_make_a_guide_of() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let image = placed_image(&mut s);
    let mask = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    select(&mut s, &[image, mask]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects.len(), 1, "the clip group is selected");
    assert_eq!(why_off(&s, "object.path.simplify"), None, "the group holds its clipping path");
    for id in ["view.guides.make", "addon.packaging.setRole", "path.mirrorCut", "path.lineCut", "path.rectCut"] {
        assert_eq!(why_off(&s, id).as_deref(), Some("select a path"), "{id}");
    }
}

#[test]
fn a_compound_path_of_guides_can_be_cut_and_take_a_fold_line_role() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let members = ["M10 10 L90 10 L90 90 L10 90 Z", "M30 30 L60 30 L60 60 L30 60 Z"]
        .map(|d| s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &members);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = s.doc().unwrap().selection.objects[0].0;
    assert_eq!(s.execute("view.guides.make", &json!({})).unwrap()["count"], 2);
    select(&mut s, &[compound]);
    assert_eq!(why_off(&s, "view.guides.make").as_deref(), Some("select a path"));
    for id in ["addon.packaging.setRole", "path.mirrorCut", "path.lineCut", "path.rectCut"] {
        assert_eq!(why_off(&s, id), None, "{id}");
    }
    let role = |ids: u64| json!({"role": "cut", "ids": [ids]});
    assert_eq!(s.execute("addon.packaging.setRole", &role(members[0])).unwrap()["ids"], json!([compound]), "a member stands for its compound path");
}

/// A compound containing one guide and one ordinary rectangular path, with just the guide selected.
fn mixed_compound() -> (Session, u64, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let [guide, path] = ["M10 10 L90 10 L90 90 L10 90 Z", "M30 30 L60 30 L60 60 L30 60 Z"]
        .map(|d| s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[guide, path]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    assert_eq!(s.execute("view.guides.make", &json!({})).unwrap()["count"], 2);
    s.execute("view.guides.release", &json!({"ids": [path]})).unwrap();
    select(&mut s, &[guide]);
    (s, guide, path)
}

/// A selected guide stands for its compound for commands that act on the whole compound.
#[test]
fn a_guide_in_a_compound_path_with_a_path_counts_as_the_compound_path() {
    let (mut s, guide, _) = mixed_compound();
    for id in PATH_COMMANDS.iter().chain(&PATH_ITEMS[4..]) {
        assert_eq!(why_off(&s, id), None, "{id}");
    }
    for id in &PATH_ITEMS[..4] {
        assert_eq!(why_off(&s, id).as_deref(), Some("select a path"), "{id}");
    }
    assert_eq!(s.execute("addon.pathtools.addPoints", &json!({"count": 1})).unwrap()["added"], 4, "the path's segments");
    select(&mut s, &[guide]);
    assert_eq!(s.execute("view.guides.make", &json!({})).unwrap()["count"], 1);
}

#[test]
fn parametric_shape_commands_are_disabled_for_a_selected_guide_member() {
    let (mut s, guide, _) = mixed_compound();
    for &id in PARAMETRIC_SHAPE_COMMANDS {
        assert_eq!(why_off(&s, id).as_deref(), Some("select a path"), "{id}");
        let result = s.execute(id, &json!({"ids": [guide]}));
        assert!(matches!(&result, Err(EngineError::Disabled(cmd, why)) if cmd == id && why == "select a path"), "{id}: {result:?}");
    }
}

#[test]
fn a_named_guide_member_does_not_enable_expand_dashes_or_smooth() {
    let (mut s, guide, _) = mixed_compound();
    let compound = s.doc().unwrap().doc.parent_of(NodeId(guide)).unwrap().0;
    select(&mut s, &[compound]);
    s.execute("stroke.set", &json!({"weight": 2, "dash": [10, 5]})).unwrap();
    select(&mut s, &[guide]);
    for id in ["addon.pathtools.expandDashes", "object.path.smooth"] {
        assert_eq!(why_off(&s, id), None, "{id} uses the compound for the default selection");
        let result = s.execute(id, &json!({"ids": [guide]}));
        assert!(matches!(&result, Err(EngineError::Disabled(cmd, why)) if cmd == id && why == "select a path"), "{id}: {result:?}");
    }
    let expanded = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    assert!(expanded["dashes"].as_u64().unwrap() > 0);
}

#[test]
fn remove_points_requires_picked_anchors_on_an_ordinary_path() {
    const REMOVE: &str = "addon.pathtools.removeKeepShape";
    let (mut s, guide, path) = mixed_compound();
    s.execute("select.anchors", &json!({"id": guide, "anchors": [[0, 1]]})).unwrap();
    assert!(s.doc().unwrap().selection.anchors.contains_key(&NodeId(guide)));
    assert_eq!(why_off(&s, REMOVE).as_deref(), Some("direct-select the anchor points to remove"));
    select(&mut s, &[path]);
    assert!(why_off(&s, REMOVE).is_some(), "whole paths have no picked anchors");
    s.execute("select.anchors", &json!({"id": path, "anchors": [[0, 1]]})).unwrap();
    assert_eq!(why_off(&s, REMOVE), None);
    assert_eq!(s.execute(REMOVE, &json!({})).unwrap()["removed"], 1);
}

#[test]
fn a_fold_line_role_can_be_removed_after_emptying_its_compound_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let members =
        ["M10 10 L90 10 L90 90 Z", "M30 30 L60 30 L60 60 Z"].map(|d| s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &members);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = s.doc().unwrap().selection.objects[0];
    s.execute("addon.packaging.setRole", &json!({"role": "cut"})).unwrap();
    s.execute("script.run", &json!({"source": "app.activeDocument.compoundPathItems[0].pathItems.removeAll();", "name": "t.js"})).unwrap();
    assert!(s.doc().unwrap().doc.node(compound).unwrap().children().unwrap().is_empty());
    select(&mut s, &[compound.0]);
    let roles = |s: &mut Session| s.execute("addon.packaging.roles", &json!({})).unwrap();
    assert_eq!(roles(&mut s)["roles"][0]["count"], 1);
    assert_eq!(s.execute("addon.packaging.setRole", &json!({"role": "none"})).unwrap()["ids"], json!([compound.0]));
    assert_eq!(roles(&mut s)["roles"][0]["count"], 0);
}

#[test]
fn ids_of_no_object_are_reported_before_the_missing_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let image = placed_image(&mut s);
    for (id, mut params) in
        [("addon.pathtools.shape.convert", json!({})), ("addon.pathtools.centerline", json!({})), ("addon.packaging.setRole", json!({"role": "cut"}))]
    {
        for ids in [json!([999_999]), json!([image, 999_999])] {
            params["ids"] = ids;
            let refused = s.execute(id, &params).unwrap_err().to_string();
            assert!(refused.contains("no such object id 999999"), "{id}: {refused}");
        }
    }
}

#[test]
fn ids_of_a_path_count_while_an_image_is_selected() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let path = s.execute("path.create", &json!({"d": "M10 10 L50 10 L50 30 L10 30 Z"})).unwrap()["id"].as_u64().unwrap();
    let image = placed_image(&mut s);
    select(&mut s, &[image]);
    let before = s.doc().unwrap().doc.clone();
    for (id, mut params) in [("addon.pathtools.shape.convert", json!({})), ("addon.packaging.setRole", json!({"role": "cut"}))] {
        params["ids"] = json!([image]);
        let refused = s.execute(id, &params);
        assert!(matches!(&refused, Err(EngineError::Disabled(cmd, why)) if cmd == id && why == "select a path"), "{id}: {refused:?}");
        assert_eq!(s.doc().unwrap().doc, before, "{id}");
    }
    for (id, mut params) in [("addon.pathtools.shape.convert", json!({})), ("addon.packaging.setRole", json!({"role": "cut"}))] {
        params["ids"] = json!([path]);
        assert_eq!(s.execute(id, &params).unwrap()["ids"], json!([path]), "{id}");
        assert_eq!(s.doc().unwrap().selection.objects, [vectorcraft_doc::NodeId(image)], "{id} leaves the selection");
    }
}

#[test]
fn convert_anchor_points_is_on_for_a_blend_without_a_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let keys = [placed_image(&mut s), placed_image(&mut s)];
    let blend = s.execute("object.blend.make", &json!({ "ids": keys })).unwrap()["id"].as_u64().unwrap();
    select(&mut s, &[blend]);
    assert_eq!(why_off(&s, "path.convertAnchors"), None);
    assert_eq!(why_off(&s, "path.lineCut").as_deref(), Some("select a path"));
}

#[test]
fn join_availability_follows_selected_paths_and_coincident_anchors() {
    let mut s = Session::new();
    let can_join = |s: &Session| crate::cmd::can_join_selection(s).is_ok();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    assert!(!can_join(&s), "a closed shape has no open path to join");

    s.execute("path.create", &json!({"d": "M100 10 L140 10 L140 60"})).unwrap();
    assert!(can_join(&s), "one open path can be closed");
    s.execute("path.join", &json!({})).unwrap();
    assert!(!can_join(&s));

    let closed = s.execute("path.create", &json!({"d": "M10 10 L50 10 L50 10 L50 60 L10 60 Z"})).unwrap();
    let id = vectorcraft_doc::NodeId(closed["id"].as_u64().unwrap());
    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (0, 1)].into());
    assert!(!can_join(&s), "selected neighboring anchors at different points cannot merge");
    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 1), (0, 2)].into());
    assert!(can_join(&s), "selected neighboring anchors at the same point can merge");
    s.execute("path.join", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len(), 4);

    let line = s.execute("path.create", &json!({"d": "M100 10 L140 10 L140 60"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("path.join", &json!({"ids": [line["id"]]})).unwrap();
}

#[test]
fn join_availability_rejects_missing_paths_and_invalid_anchor_indices() {
    let mut s = Session::new();
    assert!(crate::cmd::can_join_selection(&s).is_err());
    s.execute("file.new", &json!({})).unwrap();
    assert!(crate::cmd::can_join_selection(&s).is_err());
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap();
    assert!(crate::cmd::can_join_selection(&s).is_err());

    let closed = s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 20, "y": 0}, {"x": 0, "y": 0}], "closed": true})).unwrap();
    let id = vectorcraft_doc::NodeId(closed["id"].as_u64().unwrap());
    s.doc_mut().unwrap().selection.anchors.insert(id, [(usize::MAX, 0), (0, usize::MAX)].into());
    let before = s.doc().unwrap().doc.clone();
    assert!(crate::cmd::can_join_selection(&s).is_err());
    assert!(s.execute("path.join", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);

    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (0, 2)].into());
    assert!(crate::cmd::can_join_selection(&s).is_ok(), "the closing pair of coincident anchors can merge");
    s.execute("path.join", &json!({})).unwrap();
    assert!(crate::cmd::can_join_selection(&s).is_err(), "the closing pair was merged");

    s.edit("Empty subpath", |doc, _| {
        let sp = &mut doc.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0];
        sp.closed = false;
        sp.anchors.clear();
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    assert!(crate::cmd::can_join_selection(&s).is_err(), "an empty open subpath has no ends");
    assert!(s.execute("path.join", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn join_availability_follows_direct_selected_ends() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let path = s.execute("path.create", &json!({"d": "M0 0 L20 0 M40 0 L60 0 M80 0 L100 0"})).unwrap();
    let id = vectorcraft_doc::NodeId(path["id"].as_u64().unwrap());
    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (1, 0), (2, 0)].into());
    let before = s.doc().unwrap().doc.clone();
    assert!(crate::cmd::can_join_selection(&s).is_err(), "three picked ends cannot name a join");
    assert!(s.execute("path.join", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);

    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 1), (1, 0)].into());
    assert!(crate::cmd::can_join_selection(&s).is_ok());
    s.execute("path.join", &json!({})).unwrap();
    assert!(
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths.len() < before.node(id).unwrap().path_data().unwrap().subpaths.len()
    );

    s.doc_mut().unwrap().selection.anchors.insert(id, [(0, 0), (0, 3)].into());
    assert!(crate::cmd::can_join_selection(&s).is_ok(), "both ends of one subpath can close it");
    s.execute("path.join", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].closed);
}
