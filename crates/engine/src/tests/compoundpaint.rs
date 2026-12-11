//! Fill and stroke given to a path of a compound path paint the compound path (#3692): the
//! compound holds the paint, so a member's own appearance is never drawn.

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::Knockout;

use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 0, "width": 40, "height": 40}))["id"].as_u64().unwrap())
}

/// A compound path of two black rectangles and a loose black rectangle → (compound, members, loose).
fn compound() -> (Session, NodeId, Vec<NodeId>, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.compoundPath.make", json!({}));
    let compound = s.doc().unwrap().selection.objects[0];
    let loose = rect(&mut s, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#000000", "ids": [compound.0, loose.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [compound.0, loose.0]}));
    let doc = &s.doc().unwrap().doc;
    let members: Vec<NodeId> = doc.node(compound).unwrap().children().into_iter().flatten().map(|m| m.id).collect();
    assert_eq!(members.len(), 2);
    (s, compound, members, loose)
}

/// The hex of `id`'s own top fill (`fill`) or stroke, `None` when it has none or it isn't solid.
fn paint(s: &Session, id: NodeId, fill: bool) -> Option<String> {
    match s.doc().unwrap().doc.node(id).unwrap().appearance.paint_at(None, fill)? {
        Paint::Solid { color, .. } => Some(color.to_hex()),
        _ => None,
    }
}

fn solid(hex: &str) -> Option<String> {
    Some(hex.to_string())
}

#[test]
fn a_fill_given_to_a_member_id_paints_its_compound() {
    let (mut s, compound, members, loose) = compound();
    let member_paint = paint(&s, members[0], true);
    run(&mut s, "paint.setFill", json!({"color": "#ff00ff", "ids": [members[0].0, members[1].0, loose.0]}));
    assert_eq!(paint(&s, compound, true), solid("#ff00ff"), "the compound path takes the fill");
    assert_eq!(paint(&s, loose, true), solid("#ff00ff"));
    assert_eq!(paint(&s, members[0], true), member_paint, "the member's own appearance is left alone");
    assert_eq!(paint(&s, compound, false), solid("#000000"), "the stroke stays");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(paint(&s, compound, true), solid("#000000"), "one undo step");
}

#[test]
fn a_stroke_given_to_a_selected_member_paints_its_compound() {
    let (mut s, compound, members, _) = compound();
    run(&mut s, "select.set", json!({"ids": [members[1].0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#00ff00"}));
    assert_eq!(paint(&s, compound, false), solid("#00ff00"));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    assert_eq!(paint(&s, compound, true), solid("#0000ff"));
}

#[test]
fn the_members_of_one_compound_are_one_target() {
    let (mut s, compound, members, _) = compound();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [compound.0]}));
    // Swapped once per id, the two members would swap the compound path back.
    run(&mut s, "paint.swap", json!({"ids": [members[0].0, members[1].0]}));
    assert_eq!(paint(&s, compound, true), solid("#000000"), "swapped once, not once per member");
    assert_eq!(paint(&s, compound, false), solid("#ff0000"));
}

#[test]
fn a_group_with_a_compound_still_paints_the_compound_once() {
    let (mut s, compound, _, loose) = compound();
    run(&mut s, "select.set", json!({"ids": [compound.0, loose.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [group.0]}));
    run(&mut s, "paint.swap", json!({"ids": [group.0]}));
    assert_eq!(paint(&s, compound, true), solid("#000000"));
    assert_eq!(paint(&s, compound, false), solid("#ff0000"));
    assert_eq!(paint(&s, loose, false), solid("#ff0000"));
}

/// The opacity, blend mode, Isolate Blending, Knockout Group and Knockout Shape of `id`.
fn transparency(s: &Session, id: NodeId) -> (f32, BlendMode, bool, Knockout, bool) {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape)
}

/// The id and the clip and invert settings of `id`'s opacity mask, `None` when it has none.
fn mask(s: &Session, id: NodeId) -> Option<(NodeId, bool, bool)> {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    n.extras().mask.as_deref().map(|m| (m.art.id, m.clip, m.invert))
}

/// An opacity mask made from a new rectangle for `id`, with Invert Mask on → the mask art's id.
fn give_mask(s: &mut Session, id: NodeId) -> NodeId {
    let art = rect(s, 5.0);
    run(s, "select.set", json!({"ids": [id.0, art.0]}));
    run(s, "transparency.makeOpacityMask", json!({}));
    run(s, "transparency.setOpacityMask", json!({"ids": [id.0], "invert": true}));
    art
}

#[test]
fn release_gives_each_path_the_compound_paths_transparency() {
    let (mut s, compound, members, _) = compound();
    let set = json!({"ids": [compound.0], "opacity": 50, "blend": "multiply", "isolate": true, "knockout": "on", "knockoutShape": true});
    run(&mut s, "object.setProps", set);
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "object.compoundPath.release", json!({}));
    let released = s.doc().unwrap().selection.objects.clone();
    assert_eq!(released, members);
    for id in released {
        assert_eq!(transparency(&s, id), (0.5, BlendMode::Multiply, true, Knockout::On, true), "path {id:?}");
        assert_eq!(paint(&s, id, true), solid("#000000"));
    }
}

#[test]
fn release_gives_each_path_the_compound_paths_opacity_mask() {
    let (mut s, compound, members, _) = compound();
    let art = give_mask(&mut s, compound);
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "object.compoundPath.release", json!({}));
    // The mask art is in document coordinates, so each path masked by it draws as its part of the
    // masked compound path did. The first path keeps the art; the others get copies with ids of
    // their own, since stored art is in the document once.
    let masks: Vec<_> = members.iter().map(|id| mask(&s, *id)).collect();
    assert_eq!(masks[0], Some((art, true, true)));
    let (copy, clip, invert) = masks[1].unwrap();
    assert!((clip, invert) == (true, true) && copy != art, "{masks:?}");
    let geometry = |id: NodeId, art: NodeId| {
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let m = n.extras().mask.as_deref().unwrap();
        assert_eq!(m.art.id, art);
        m.art.geometric_bounds()
    };
    assert_eq!(geometry(members[0], art), geometry(members[1], copy));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(mask(&s, compound), Some((art, true, true)), "one undo step gives the compound path its mask back");
}

#[test]
fn make_takes_the_backmost_objects_transparency_and_release_gives_it_back() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "object.setProps", json!({"ids": [back.0], "opacity": 50, "blend": "screen", "knockout": "off"}));
    run(&mut s, "object.setProps", json!({"ids": [front.0], "opacity": 80}));
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(transparency(&s, compound), (0.5, BlendMode::Screen, false, Knockout::Off, false));
    run(&mut s, "object.compoundPath.release", json!({}));
    for id in [back, front] {
        assert_eq!(transparency(&s, id), (0.5, BlendMode::Screen, false, Knockout::Off, false), "path {id:?}");
    }
}

#[test]
fn make_takes_the_backmost_objects_opacity_mask() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    let art = give_mask(&mut s, back);
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(mask(&s, compound), Some((art, true, true)));
    // The backmost path gives its mask to the compound path rather than keeping a second one.
    assert_eq!(mask(&s, back), None);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(mask(&s, back), Some((art, true, true)), "one undo step gives the path its mask back");
}

#[test]
fn make_from_a_group_takes_the_groups_transparency() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "object.setProps", json!({"ids": [back.0], "opacity": 80}));
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "object.setProps", json!({"ids": [group.0], "opacity": 50, "blend": "multiply"}));
    let art = give_mask(&mut s, group);
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    // The group's 50% applied to the backmost path's 80%.
    assert_eq!(transparency(&s, compound), (0.4, BlendMode::Multiply, false, Knockout::Neutral, false));
    assert_eq!(mask(&s, compound), Some((art, true, true)));
}

#[test]
fn release_of_an_unmasked_compound_path_keeps_a_front_paths_own_mask() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100}));
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    let art = give_mask(&mut s, front);
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let compound = NodeId(run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(mask(&s, compound), None);
    run(&mut s, "select.set", json!({"ids": [compound.0]}));
    run(&mut s, "object.compoundPath.release", json!({}));
    assert_eq!(mask(&s, front), Some((art, true, true)));
    assert_eq!(mask(&s, back), None);
}
