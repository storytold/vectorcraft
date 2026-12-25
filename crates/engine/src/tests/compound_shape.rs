//! Pathfinder panel › compound shapes (`object.compoundShape.*`): Make Compound Shape in each
//! shape mode, a member's mode, Release, Expand, Undo, saving and exporting; blends, envelopes and
//! warped objects as members.

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color};
use vectorcraft_doc::{Node, ShapeMode};
use vectorcraft_render::effects;

use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

fn area(path: &craft_geom::PathData) -> f64 {
    craft_pathops::area(path, craft_geom::FillRule::NonZero).abs()
}

/// The area a path or compound path fills.
fn node_area(n: &Node) -> f64 {
    area(&crate::cmd::pathops::node_path(n).unwrap().0)
}

fn square(s: &mut Session, x: f64, color: &str) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 0, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"color": color}));
    id
}

/// A red square (0–100) behind a blue one (50–150), both 100 high and selected → (session, back, front).
fn two_squares() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let back = square(&mut s, 0.0, "#ff0000");
    let front = square(&mut s, 50.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    (s, back, front)
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.objects.clone()
}

#[test]
fn optical_center_aligns_the_remaining_area_of_a_live_subtract_shape() {
    let (mut s, _, _) = two_squares();
    let shape = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap());
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let drawn = effects::compound_shape_area(None, &node(&s, shape), None).unwrap();
    let center = drawn.bounds().unwrap().center();
    assert!((center.x - 200.0).abs() < 1e-6 && (center.y - 150.0).abs() < 1e-6, "{center:?}");
}

#[test]
fn optical_center_uses_bounds_for_an_unpainted_live_compound_shape() {
    let (mut s, _, _) = two_squares();
    let shape = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(shape).unwrap().appearance = Default::default();
    run(&mut s, "prefs.set", json!({"key": "alignOpticalCenters", "value": true}));
    run(&mut s, "object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard"}));
    let center = node(&s, shape).geometric_bounds().unwrap().center();
    assert!(center.distance(craft_geom::Point::new(200.0, 150.0)) < 1e-6, "{center:?}");
}

/// Make Compound Shape (Alt-clicking a Shape Mode gives its mode) keeps both squares as members in
/// the mode, takes the paint of the topmost member not subtracting, draws the area the modes make,
/// and Expand turns it into that area as one path; Undo brings each step back.
#[test]
fn make_and_expand_each_shape_mode() {
    for (mode, want, fill, kind) in [
        ("add", 15_000.0, Color::rgb(0.0, 0.0, 1.0), "Path"),
        ("subtract", 5_000.0, Color::rgb(1.0, 0.0, 0.0), "Path"),
        ("intersect", 5_000.0, Color::rgb(0.0, 0.0, 1.0), "Path"),
        ("exclude", 10_000.0, Color::rgb(0.0, 0.0, 1.0), "Compound Path"),
    ] {
        let (mut s, back, front) = two_squares();
        let before = s.doc().unwrap().doc.clone();
        let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": mode}))["id"].as_u64().unwrap());
        assert_eq!(selected(&s), vec![id]);
        let shape = node(&s, id);
        assert!(shape.is_compound_shape(), "{mode}");
        assert_eq!(shape.kind_label(), "Compound Shape");
        let members: Vec<NodeId> = shape.children().unwrap().iter().map(|m| m.id).collect();
        assert_eq!(members, vec![back, front], "the members, in their stacking order");
        assert!(shape.children().unwrap().iter().all(|m| m.extras().shape_mode.name() == mode));
        assert_eq!(shape.appearance.fill_paint().color(), Some(fill), "{mode}");
        let drawn = effects::compound_shape_area(None, &shape, None).unwrap();
        assert!((area(&drawn) - want).abs() < 0.5, "{mode}: {}", area(&drawn));
        // Expand: the path, or compound path, of the area, painted as the compound shape.
        let made = run(&mut s, "object.compoundShape.expand", json!({}));
        let path = NodeId(made["ids"][0].as_u64().unwrap());
        let n = node(&s, path);
        assert_eq!(n.kind_label(), kind, "{mode}");
        assert!((node_area(&n) - want).abs() < 0.5, "{mode}");
        assert_eq!(n.appearance.fill_paint().color(), Some(fill));
        assert_eq!(selected(&s), vec![path]);
        assert!(s.doc().unwrap().doc.node(back).is_none() && s.doc().unwrap().doc.node(id).is_none());
        run(&mut s, "edit.undo", json!({}));
        assert!(node(&s, id).is_compound_shape());
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc.layers, before.layers, "{mode}: Undo leaves the squares as they were");
    }
}

/// Make Compound Shape from the panel menu gives every member Add; Release gives the members back
/// as they were, selected, in one undo step.
#[test]
fn release_returns_the_members_as_they_were() {
    let (mut s, back, front) = two_squares();
    let before = s.doc().unwrap().doc.clone();
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    assert!(node(&s, id).children().unwrap().iter().all(|m| m.extras().shape_mode == ShapeMode::Add));
    run(&mut s, "object.compoundShape.setMode", json!({"mode": "subtract", "ids": [front.0]}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let undo = s.doc().unwrap().history.undo.len();
    let out = run(&mut s, "object.compoundShape.release", json!({}));
    assert_eq!(out["ids"], json!([back.0, front.0]));
    assert_eq!(selected(&s), vec![back, front]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(s.doc().unwrap().doc.layers, before.layers, "the members' paint and place, no shape modes");
    // Nothing selected is in a compound shape: Release and Expand are off.
    assert!(s.execute("object.compoundShape.release", &json!({})).is_err());
    assert!(s.execute("object.compoundShape.expand", &json!({})).is_err());
    assert!(s.execute("object.compoundShape.setMode", &json!({"mode": "add"})).is_err());
}

/// A member selected (Direct Selection) takes the mode of the Shape Mode clicked; the area follows,
/// and Undo puts the mode back. Release and Expand act on the compound shape it is in.
#[test]
fn a_selected_member_takes_a_shape_mode() {
    let (mut s, _, front) = two_squares();
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [front.0]}));
    assert_eq!(cmd::selected_member_modes(&s), vec![ShapeMode::Add]);
    run(&mut s, "object.compoundShape.setMode", json!({"mode": "intersect"}));
    assert_eq!(cmd::selected_member_modes(&s), vec![ShapeMode::Intersect]);
    assert!((area(&effects::compound_shape_area(None, &node(&s, id), None).unwrap()) - 5_000.0).abs() < 0.5);
    // The same mode again is no edit.
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.compoundShape.setMode", json!({"mode": "intersect"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(s.execute("object.compoundShape.setMode", &json!({"mode": "divide"})).is_err());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, front).extras().shape_mode, ShapeMode::Add);
    run(&mut s, "select.set", json!({"ids": [front.0]}));
    let made = run(&mut s, "object.compoundShape.expand", json!({}));
    assert!((node_area(&node(&s, NodeId(made["ids"][0].as_u64().unwrap()))) - 15_000.0).abs() < 0.5);
}

/// A group that holds an Intertwine adds the area of the Intertwine's members to a compound shape and
/// gives it the paint of the frontmost one.
#[test]
fn an_intertwine_in_a_group_gives_its_area_and_paint() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let green = square(&mut s, 200.0, "#00ff00");
    let members = [square(&mut s, 0.0, "#ff0000"), square(&mut s, 50.0, "#0000ff")];
    run(&mut s, "select.set", json!({"ids": members.map(|id| id.0)}));
    let woven = run(&mut s, "object.intertwine.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [woven]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [green.0, group]}));
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    let shape = node(&s, id);
    assert_eq!(shape.appearance.fill_paint().color(), Some(Color::rgb(0.0, 0.0, 1.0)));
    let drawn = effects::compound_shape_area(None, &shape, None).unwrap();
    assert!((area(&drawn) - 25_000.0).abs() < 0.5, "{}", area(&drawn));
}

/// A 200 pt square and, in front of it, a group of an Intertwine of two 100 pt squares that cover 150 by
/// 100 pt of it: `(square, group)`. When `raise` is set, the back one is raised in an area that reaches
/// 50 pt past both above and below.
fn square_and_woven(s: &mut Session, raise: bool) -> (NodeId, NodeId) {
    run(s, "file.new", json!({"width": 400, "height": 300}));
    let base = NodeId(run(s, "shape.rectangle", json!({"x": 0, "y": -50, "width": 200, "height": 200}))["id"].as_u64().unwrap());
    let members = [square(s, 0.0, "#ff0000"), square(s, 50.0, "#0000ff")];
    // Without strokes, which Expand would outline with Distort Appearance on.
    run(s, "paint.setStroke", json!({"ids": [base.0, members[0].0, members[1].0], "none": true}));
    run(s, "select.set", json!({"ids": members.map(|id| id.0)}));
    run(s, "object.intertwine.make", json!({}));
    let group = NodeId(run(s, "object.group", json!({}))["id"].as_u64().unwrap());
    if raise {
        let raised = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, -50.0, 100.0, 150.0));
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(members[0]).unwrap().extras_mut().intertwine = Some(Box::new(raised));
    }
    (base, group)
}

/// The area of compound shape `n`, and how many clip groups and marked copies of raised members are in it.
fn area_and_copies(n: &Node) -> (f64, usize, usize) {
    let (mut clips, mut marked) = (0, 0);
    n.walk(&mut |c| {
        clips += usize::from(c.clips());
        marked += usize::from(c.extras().raised_copy);
    });
    (area(&effects::compound_shape_area(None, n, None).unwrap()), clips, marked)
}

/// Expand of an Intertwine, and of an envelope around one, in a compound shape leaves the area of the
/// shape as it was: the area where a member is raised does not become a shape.
#[test]
fn expanding_an_intertwine_in_a_compound_shape_keeps_the_area() {
    for bent in [false, true] {
        let mut s = Session::new();
        let (base, mut front) = square_and_woven(&mut s, true);
        if bent {
            run(&mut s, "select.set", json!({"ids": [front.0]}));
            front = NodeId(run(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20}))["id"].as_u64().unwrap());
        }
        run(&mut s, "select.set", json!({"ids": [base.0, front.0]}));
        let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap());
        let before = area_and_copies(&node(&s, id)).0;
        assert!(bent || (before - 25_000.0).abs() < 0.5, "{before}");
        run(&mut s, "select.set", json!({"ids": [front.0]}));
        if bent {
            run(&mut s, "object.envelope.expand", json!({}));
        } else {
            run(&mut s, "object.expand", json!({"fill": false, "stroke": false}));
        }
        let shape = node(&s, id);
        assert!(shape.is_compound_shape(), "bent {bent}");
        let mut live = 0;
        shape.walk(&mut |n| live += usize::from(vectorcraft_doc::live::is_live(n)));
        assert_eq!(live, 0, "bent {bent}: expanded");
        let (after, clips, marked) = area_and_copies(&shape);
        assert!((after - before).abs() < 0.5, "bent {bent}: {after}, not {before}");
        // The copy of the raised member stays, marked as one that adds no shape.
        assert_eq!((clips, marked), (1, 1), "bent {bent}");
        let saved: Node = serde_json::from_value(serde_json::to_value(&shape).unwrap()).unwrap();
        let (reopened, clips, marked) = area_and_copies(&saved);
        assert!((reopened - before).abs() < 0.5, "bent {bent}: {reopened} saved, not {before}");
        assert_eq!((clips, marked), (1, 1), "bent {bent}: saved");
        // Released, it is a clip group like any other.
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let released = run(&mut s, "object.compoundShape.release", json!({}))["ids"][1].as_u64().unwrap();
        let (mut clips, mut marked) = (0, 0);
        node(&s, NodeId(released)).walk(&mut |c| {
            clips += usize::from(c.clips());
            marked += usize::from(c.extras().raised_copy);
        });
        assert_eq!((clips, marked), (1, 0), "bent {bent}: released");
    }
}

/// The marked copy of a raised member in a compound shape adds nothing to Offset Path, and no paint to
/// a compound shape made of its group: that is the blue of the frontmost member, not the red of the copy.
#[test]
fn a_marked_copy_adds_no_offset_and_no_paint() {
    let expanded = |s: &mut Session| {
        let (base, group) = square_and_woven(s, true);
        let woven = node(s, group).children().unwrap()[0].id;
        run(s, "select.set", json!({"ids": [base.0, group.0]}));
        let shape = NodeId(run(s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
        run(s, "select.set", json!({"ids": [woven.0]}));
        run(s, "object.expand", json!({"fill": false, "stroke": false}));
        let (_, clips, marked) = area_and_copies(&node(s, shape));
        assert_eq!((clips, marked), (1, 1));
        (base, group, woven)
    };
    let mut s = Session::new();
    let (_, _, woven) = expanded(&mut s);
    run(&mut s, "select.set", json!({"ids": [woven.0]}));
    let made = run(&mut s, "object.path.offsetPath", json!({"offset": 5}));
    let mut paths = 0;
    for id in made["ids"].as_array().unwrap() {
        node(&s, NodeId(id.as_u64().unwrap())).walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    }
    assert_eq!(paths, 2);

    let mut s = Session::new();
    let (base, group, _) = expanded(&mut s);
    run(&mut s, "select.set", json!({"ids": [base.0, group.0]}));
    let made = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    assert_eq!(node(&s, made).appearance.fill_paint().color(), Some(Color::rgb(0.0, 0.0, 1.0)));
}

/// A Transform effect on a group in a compound shape measures the area where a member of an Intertwine
/// in the group is raised. Expand of the Intertwine, and Expand and Expand Appearance of the group,
/// leave the shape where it was, with the same area.
#[test]
fn expanding_under_an_effect_in_a_compound_shape_keeps_the_shape_in_place() {
    for (target, command) in [("Intertwine", "object.expand"), ("group", "object.expand"), ("group", "effect.expandAppearance")] {
        let what = format!("{command} of the {target}");
        let mut s = Session::new();
        let (base, group) = square_and_woven(&mut s, true);
        let woven = node(&s, group).children().unwrap()[0].clone();
        let back = woven.children().unwrap()[0].id;
        // 150 pt past the squares on one side only, so the center of the group moves with it.
        let raised = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, -150.0, 100.0, 100.0));
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(back).unwrap().extras_mut().intertwine = Some(Box::new(raised));
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"scaleH": 200, "scaleV": 200}, "ids": [group.0]}));
        run(&mut s, "select.set", json!({"ids": [base.0, group.0]}));
        let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap());
        let drawn = |s: &Session| {
            let path = effects::compound_shape_area(None, &node(s, id), None).unwrap();
            (area(&path), path.bounds().unwrap())
        };
        let (before, at) = drawn(&s);
        // The squares cover the base from y = 25 down.
        assert!((before - 15_000.0).abs() < 0.5, "{what}: {before}");
        run(&mut s, "select.set", json!({"ids": [if target == "group" { group.0 } else { woven.id.0 }]}));
        let params = if command == "object.expand" { json!({"fill": false, "stroke": false}) } else { json!({}) };
        run(&mut s, command, params);
        let shape = node(&s, id);
        let mut live = 0;
        shape.walk(&mut |n| live += usize::from(vectorcraft_doc::live::is_live(n)));
        assert_eq!(live, 0, "{what}");
        let (_, clips, marked) = area_and_copies(&shape);
        assert_eq!((clips, marked), (1, 1), "{what}");
        let (after, now) = drawn(&s);
        assert!((after - before).abs() < 0.5, "{what}: {after}, not {before}");
        let corners = (now.origin() - at.origin()).hypot() + (now.x1 - at.x1).abs() + (now.y1 - at.y1).abs();
        assert!(corners < 1e-6, "{what}: {now:?}, not {at:?}");
    }
}

/// Expand of an envelope around a compound shape with an Intertwine gives a compound shape of the area
/// that the envelope draws, which is the one it draws when no member is raised.
#[test]
fn expanding_an_envelope_around_a_compound_shape_leaves_raised_areas_out() {
    let areas = [true, false].map(|raised| {
        let mut s = Session::new();
        let (base, front) = square_and_woven(&mut s, raised);
        run(&mut s, "select.set", json!({"ids": [base.0, front.0]}));
        let shape = run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [shape]}));
        let id = NodeId(run(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20}))["id"].as_u64().unwrap());
        let drawn = effects::expand_live_for_drawing(None, &node(&s, id));
        assert_eq!(drawn.len(), 1);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.envelope.expand", json!({}));
        // The generated pieces may get new ids, so the shape is taken from the group in place of the envelope.
        let expanded = (*node(&s, id).children().unwrap()[0]).clone();
        assert!(expanded.is_compound_shape());
        let (after, clips, marked) = area_and_copies(&expanded);
        assert_eq!((clips, marked), (usize::from(raised), usize::from(raised)), "raised {raised}");
        [area_and_copies(&drawn[0]).0, after]
    });
    let want = areas[1][1];
    assert!(want > 0.0);
    for (what, got) in [("drawn", areas[0][0]), ("expanded", areas[0][1]), ("drawn without a raised member", areas[1][0])] {
        assert!((got - want).abs() < 0.5, "{what}: {got}, not {want}");
    }
}

/// A hidden object in a group gives a compound shape no paint, as it adds no area.
#[test]
fn a_hidden_object_in_a_group_gives_no_paint() {
    let (mut s, back, front) = two_squares();
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    let green = square(&mut s, 200.0, "#00ff00");
    run(&mut s, "object.arrange.sendToBack", json!({"ids": [green.0]}));
    run(&mut s, "object.hide", json!({"ids": [front.0]}));
    assert!(!node(&s, front).visible && node(&s, back).visible);
    run(&mut s, "select.set", json!({"ids": [green.0, group]}));
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    let shape = node(&s, id);
    assert_eq!(shape.appearance.fill_paint().color(), Some(Color::rgb(1.0, 0.0, 0.0)));
    let drawn = effects::compound_shape_area(None, &shape, None).unwrap();
    assert!((area(&drawn) - 20_000.0).abs() < 0.5, "{}", area(&drawn));
}

/// A compound shape holds its paint: a fill given to it (or to a member) paints the compound shape,
/// whose members keep theirs.
#[test]
fn paint_goes_to_the_compound_shape() {
    let (mut s, back, front) = two_squares();
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    let out = run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    assert_eq!(out["objects"], 1);
    assert_eq!(node(&s, id).appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)));
    run(&mut s, "paint.setFill", json!({"color": "#ffff00", "ids": [front.0]}));
    assert_eq!(node(&s, id).appearance.fill_paint().color(), Some(Color::rgb(1.0, 1.0, 0.0)));
    assert_eq!(node(&s, back).appearance.fill_paint().color(), Some(Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(node(&s, front).appearance.fill_paint().color(), Some(Color::rgb(0.0, 0.0, 1.0)));
}

/// Make Compound Shape needs two or more objects it can take.
#[test]
fn make_needs_two_objects_it_can_take() {
    let (mut s, back, _) = two_squares();
    run(&mut s, "select.set", json!({"ids": [back.0]}));
    assert!(s.execute("object.compoundShape.make", &json!({})).is_err());
    let (mut s, back, front) = two_squares();
    assert!(s.execute("object.compoundShape.make", &json!({"mode": "divide"})).is_err());
    assert_eq!(selected(&s), vec![back, front], "nothing changed");
}

/// Saved and opened again, a compound shape keeps its members and their modes; a mode a file names
/// that isn't one reads as Add.
#[test]
fn compound_shapes_survive_a_save() {
    let (mut s, _, front) = two_squares();
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap());
    let doc = s.doc().unwrap().doc.clone();
    let bytes = vectorcraft_format::save(&doc, false);
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(back.node(id), doc.node(id));
    assert!(back.node(id).unwrap().is_compound_shape());
    assert_eq!(back.node(front).unwrap().extras().shape_mode, ShapeMode::Subtract);
    let text = String::from_utf8(bytes).unwrap().replace("\"shape_mode\":\"subtract\"", "\"shape_mode\":\"divide\"");
    let odd = vectorcraft_format::load(text.as_bytes()).unwrap();
    assert_eq!(odd.node(front).unwrap().extras().shape_mode, ShapeMode::Add);
}

/// SVG export draws the area, painted as the compound shape, not the members.
#[test]
fn svg_export_draws_the_area() {
    let (mut s, _, _) = two_squares();
    run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}));
    let svg = vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    assert!(svg.contains("#ff0000"), "the back square's red paints the area");
    assert!(!svg.contains("#0000ff"), "the front square isn't drawn: {svg}");
}

/// The Shape Modes and Pathfinders take a compound shape as the area it draws.
#[test]
fn pathfinder_operations_take_the_area() {
    let (mut s, _, _) = two_squares();
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap());
    let r = NodeId(run(&mut s, "shape.rectangle", json!({"x": 200, "y": 0, "width": 50, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0, r.0]}));
    let out = run(&mut s, "object.pathfinder.unite", json!({}));
    let n = node(&s, NodeId(out["ids"][0].as_u64().unwrap()));
    assert!((node_area(&n) - 10_000.0).abs() < 0.5, "the 50 × 100 area and the 50 × 100 rectangle: {}", node_area(&n));
}

fn rect(s: &mut Session, x: f64, y: f64, width: f64, height: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": y, "width": width, "height": height}))["id"].as_u64().unwrap())
}

fn make(s: &mut Session, mode: &str) -> NodeId {
    NodeId(run(s, "object.compoundShape.make", json!({"mode": mode}))["id"].as_u64().unwrap())
}

/// The area compound shape `id` draws, symbol instances among its members as their symbols' art.
fn drawn(s: &Session, id: NodeId) -> f64 {
    let d = &s.doc().unwrap().doc;
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    area(&effects::compound_shape_area(None, &node(s, id), Some(&hook)).unwrap())
}

/// A bar (0–100 across, 10–30 down) behind a blend of two 20 pt squares at 0 and 80 (0–20 down)
/// with one step between them, both selected → (session, bar, blend).
fn bar_and_blend() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 80.0, 0.0, 20.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [bar.0, blend.0]}));
    (s, bar, blend)
}

/// A blend is a member as its steps: the area takes each step in its shape mode, follows a change
/// of the blend's steps, survives a save, and Expand turns it into that area; Release gives the
/// blend back as a blend.
#[test]
fn a_blend_is_a_member_as_its_steps() {
    // Each square covers 20 × 10 of the bar; five squares 20 apart cover all 100 of it.
    for (mode, want, more) in [("add", 2_600.0, 3_000.0), ("subtract", 1_400.0, 1_000.0)] {
        let (mut s, bar, blend) = bar_and_blend();
        let id = make(&mut s, mode);
        let members: Vec<NodeId> = node(&s, id).children().unwrap().iter().map(|m| m.id).collect();
        assert_eq!(members, vec![bar, blend]);
        assert!((drawn(&s, id) - want).abs() < 0.5, "{mode}: {}", drawn(&s, id));
        run(&mut s, "select.set", json!({"ids": [blend.0]}));
        run(&mut s, "object.blend.options", json!({"spacing": "steps", "value": 3}));
        assert!((drawn(&s, id) - more).abs() < 0.5, "{mode}, three steps: {}", drawn(&s, id));
        let doc = s.doc().unwrap().doc.clone();
        let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
        assert_eq!(back.node(id), doc.node(id));
        assert!((area(&effects::compound_shape_area(None, back.node(id).unwrap(), None).unwrap()) - more).abs() < 0.5);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let made = run(&mut s, "object.compoundShape.expand", json!({}));
        assert!((node_area(&node(&s, NodeId(made["ids"][0].as_u64().unwrap()))) - more).abs() < 0.5, "{mode}");
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.compoundShape.release", json!({}));
        assert_eq!(selected(&s), vec![bar, blend]);
        assert!(matches!(node(&s, blend).kind, NodeKind::Blend { .. }), "{mode}: still a blend");
    }
}

/// An envelope is a member as its distorted art: moving a point of its mesh reshapes the area, and
/// Release gives the envelope back.
#[test]
fn an_envelope_is_a_member_as_its_distorted_art() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let content = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    run(&mut s, "select.set", json!({"ids": [content.0]}));
    let env = NodeId(run(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [env.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - 10_100.0).abs() < 1.0, "{}", drawn(&s, id));
    // The corner at (100, 100) moved 100 to the right: a trapezoid of (100 + 200) / 2 × 100.
    let NodeKind::Envelope { kind, .. } = node(&s, env).kind else { panic!("an envelope") };
    let vectorcraft_doc::live::EnvelopeKind::Mesh { points, .. } = *kind else { panic!("a mesh envelope") };
    let index = points.iter().position(|p| (p.x - 100.0).abs() < 1e-6 && (p.y - 100.0).abs() < 1e-6).unwrap();
    run(&mut s, "object.envelope.setMeshPoint", json!({"id": env.0, "index": index, "x": 200, "y": 100}));
    assert!((drawn(&s, id) - 15_100.0).abs() < 1.0, "{}", drawn(&s, id));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.compoundShape.release", json!({}));
    assert_eq!(selected(&s), vec![env, dot]);
    assert!(matches!(node(&s, env).kind, NodeKind::Envelope { .. }), "still an envelope");
}

/// An object with a warp is a member as it draws: the area follows the warp's bend, and Release
/// gives the object back with its warp.
#[test]
fn a_warped_object_is_a_member_as_it_draws() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let r = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    run(&mut s, "effect.apply", json!({"effect": "warp.bulge", "params": {"bend": 50}}));
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [r.0, dot.0]}));
    let id = make(&mut s, "add");
    // The rectangle as the canvas draws it.
    let warped = |s: &Session| {
        let n = node(s, r);
        let (path, _) = crate::cmd::pathops::node_path(&n).unwrap();
        let bounds = craft_geom::Shape::bounding_box(&path.to_bezpath());
        area(&effects::apply_geometry_with(&n.appearance.effects, &path, bounds, &effects::GeomContext::of(&n)))
    };
    let bulged = warped(&s);
    assert!((bulged - 5_000.0).abs() > 100.0, "the warp changes the area: {bulged}");
    assert!((drawn(&s, id) - (bulged + 100.0)).abs() < 1.0, "{} vs {}", drawn(&s, id), bulged + 100.0);
    run(&mut s, "effect.setParams", json!({"ids": [r.0], "index": 0, "item": null, "params": {"bend": -50}}));
    let pinched = warped(&s);
    assert!((pinched - bulged).abs() > 100.0, "{pinched} vs {bulged}");
    assert!((drawn(&s, id) - (pinched + 100.0)).abs() < 1.0, "{} vs {}", drawn(&s, id), pinched + 100.0);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.compoundShape.release", json!({}));
    assert_eq!(selected(&s), vec![r, dot]);
    assert_eq!(node(&s, r).appearance.effects.first().map(|e| e.id.as_str()), Some("warp.bulge"), "it keeps its warp");
}

/// A session with a green 20 pt square (0–20 across and down) made into the symbol "Dot", its
/// instance selected → (session, instance).
fn dot_symbol() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    let a = NodeId(run(&mut s, "symbol.new", json!({"name": "Dot"}))["id"].as_u64().unwrap());
    (s, a)
}

/// Symbol instances count as their symbols' art: a blend of two instances is a member as its
/// steps and gives the compound shape their paint, an envelope around an instance is a member as
/// its distorted art, and an instance inside a group as its art; Expand makes the same area.
#[test]
fn symbol_instances_in_members_count_as_their_art() {
    for (mode, want) in [("add", 2_600.0), ("subtract", 1_400.0)] {
        let (mut s, a) = dot_symbol();
        let b = NodeId(run(&mut s, "symbol.place", json!({"name": "Dot", "x": 90, "y": 10}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
        let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
        run(&mut s, "select.set", json!({"ids": [bar.0]}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "object.arrange.sendToBack", json!({}));
        run(&mut s, "select.set", json!({"ids": [bar.0, blend.0]}));
        let id = make(&mut s, mode);
        assert!((drawn(&s, id) - want).abs() < 0.5, "blend, {mode}: {}", drawn(&s, id));
        if mode == "add" {
            assert_eq!(node(&s, id).appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "the blend's paint");
        }
        assert!((expanded(&mut s, id) - want).abs() < 0.5, "expanded, {mode}");
    }
    let (mut s, _) = dot_symbol();
    let env = NodeId(run(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [env.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - 500.0).abs() < 1.0, "envelope: {}", drawn(&s, id));
    // The corner at (20, 20) moved 20 to the right: a trapezoid of (20 + 40) / 2 × 20.
    let NodeKind::Envelope { kind, .. } = node(&s, env).kind else { panic!("an envelope") };
    let vectorcraft_doc::live::EnvelopeKind::Mesh { points, .. } = *kind else { panic!("a mesh envelope") };
    let index = points.iter().position(|p| (p.x - 20.0).abs() < 1e-6 && (p.y - 20.0).abs() < 1e-6).unwrap();
    run(&mut s, "object.envelope.setMeshPoint", json!({"id": env.0, "index": index, "x": 40, "y": 20}));
    assert!((drawn(&s, id) - 700.0).abs() < 1.0, "envelope, distorted: {}", drawn(&s, id));
    assert!((expanded(&mut s, id) - 700.0).abs() < 1.0, "envelope, expanded");
    let (mut s, _) = dot_symbol();
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - 500.0).abs() < 1.0, "group: {}", drawn(&s, id));
    assert!((expanded(&mut s, id) - 500.0).abs() < 1.0, "group, expanded");
}

/// The 20 pt square symbol "Dot", a symbol "Ring" whose art is an instance of "Dot" and a symbol
/// "Halo" whose art is an instance of "Ring", with an instance of "Halo" in the square's place →
/// (session, the instance of "Halo").
fn halo_symbol() -> (Session, NodeId) {
    let (mut s, dot) = dot_symbol();
    let ring = NodeId(run(&mut s, "symbol.new", json!({"name": "Ring", "ids": [dot.0]}))["id"].as_u64().unwrap());
    let halo = NodeId(run(&mut s, "symbol.new", json!({"name": "Halo", "ids": [ring.0]}))["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    for (outer, inner) in [("Halo", "Ring"), ("Ring", "Dot")] {
        let Some(sym) = d.symbols.iter().find(|x| x.name == outer) else { panic!("the symbol {outer}") };
        let mut holds = false;
        sym.art.walk(&mut |c| holds |= matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == inner));
        assert!(holds, "{outer} holds an instance of {inner}");
    }
    (s, halo)
}

/// Instances of a symbol whose art holds instances of other symbols, nested three deep, count as
/// the innermost symbol's art: in a blend and inside a group.
#[test]
fn nested_symbol_instances_in_members_count_as_their_art() {
    for (mode, want) in [("add", 2_600.0), ("subtract", 1_400.0)] {
        let (mut s, a) = halo_symbol();
        let b = NodeId(run(&mut s, "symbol.place", json!({"name": "Halo", "x": 90, "y": 10}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
        let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
        run(&mut s, "select.set", json!({"ids": [bar.0]}));
        run(&mut s, "object.arrange.sendToBack", json!({}));
        run(&mut s, "select.set", json!({"ids": [bar.0, blend.0]}));
        let id = make(&mut s, mode);
        assert!((drawn(&s, id) - want).abs() < 0.5, "blend, {mode}: {}", drawn(&s, id));
        assert!((expanded(&mut s, id) - want).abs() < 0.5, "blend, expanded, {mode}");
    }
    let (mut s, halo) = halo_symbol();
    run(&mut s, "select.set", json!({"ids": [halo.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - 500.0).abs() < 1.0, "group: {}", drawn(&s, id));
    assert!((expanded(&mut s, id) - 500.0).abs() < 1.0, "group, expanded");
}

/// A symbol whose art holds two instances of itself counts as its art once, in a blend and inside
/// a group, without evaluating forever.
#[test]
fn a_symbol_holding_itself_counts_once() {
    let holding_itself = |s: &mut Session| {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(sym) = d.symbols.iter_mut().find(|x| x.name == "Dot") else { panic!("the symbol Dot") };
        let me = |id| std::sync::Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Default::default() }));
        sym.art = std::sync::Arc::new(Node::group(NodeId(9_997), vec![sym.art.clone(), me(9_998), me(9_999)]));
    };
    let (mut s, a) = dot_symbol();
    let b = NodeId(run(&mut s, "symbol.place", json!({"name": "Dot", "x": 90, "y": 10}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
    let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [bar.0, blend.0]}));
    let id = make(&mut s, "add");
    holding_itself(&mut s);
    assert!((drawn(&s, id) - 2_600.0).abs() < 0.5, "blend: {}", drawn(&s, id));
    let (mut s, a) = dot_symbol();
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    holding_itself(&mut s);
    assert!((drawn(&s, id) - 500.0).abs() < 1.0, "group: {}", drawn(&s, id));
}

/// Symbols whose art holds two instances of the next symbol, 32 deep (2³¹ squares in all), stop at
/// the symbol art budget: the area of a compound shape with an instance of the first in a member
/// is left as past its budget, and the member's shapes stop there.
#[test]
fn branching_symbol_art_stops_at_its_budget() {
    let (mut s, a) = dot_symbol();
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(first) = d.symbols.iter().position(|x| x.name == "Dot") else { panic!("the symbol Dot") };
        let square = d.symbols[first].art.clone();
        let two = |level: u64| {
            let one = |k: u64| {
                let symbol = format!("Level {level}");
                std::sync::Arc::new(Node::new(NodeId(20_000 + 2 * level + k), NodeKind::SymbolInstance { symbol, xf: Default::default() }))
            };
            std::sync::Arc::new(Node::group(NodeId(10_000 + level), vec![one(0), one(1)]))
        };
        d.symbols[first].art = two(1);
        for level in 1..32 {
            let mut sym = d.symbols[first].clone();
            sym.name = format!("Level {level}");
            sym.art = if level == 31 { square.clone() } else { two(level + 1) };
            d.symbols.push(sym);
        }
    }
    let d = &s.doc().unwrap().doc;
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    assert!(effects::compound_shape_area(None, &node(&s, id), Some(&hook)).is_none(), "past the budget");
    let leaves = effects::member_leaves(None, &node(&s, group), Some(&hook));
    assert!(!leaves.is_empty() && leaves.len() as u64 <= effects::SYMBOL_ART_MAX_NODES, "{} shapes", leaves.len());
}

/// A group whose frontmost member is a blend or a symbol instance gives the compound shape the
/// paint of that member's art, not that of a member below it.
#[test]
fn a_group_of_a_blend_or_an_instance_gives_its_paint() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 80.0, 0.0, 20.0, 20.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    run(&mut s, "object.blend.make", json!({"steps": 1}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [bar.0, group.0]}));
    let id = make(&mut s, "add");
    assert_eq!(node(&s, id).appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "the blend's paint");
    let (mut s, a) = dot_symbol();
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "object.arrange.sendToBack", json!({}));
    run(&mut s, "select.set", json!({"ids": [bar.0, group.0]}));
    let id = make(&mut s, "add");
    assert_eq!(node(&s, id).appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)), "the instance's paint");
}

/// A topmost blend, envelope or group with its own opacity and blend mode gives them to the
/// compound shape, multiplied by the opacity of the shape inside it.
#[test]
fn a_topmost_blend_envelope_or_group_gives_its_transparency() {
    for member in ["blend", "envelope", "group"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300}));
        let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
        let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let ids = if member == "blend" {
            let b = rect(&mut s, 80.0, 0.0, 20.0, 20.0);
            json!([a.0, b.0])
        } else {
            json!([a.0])
        };
        run(&mut s, "select.set", json!({"ids": ids}));
        let top = match member {
            "blend" => run(&mut s, "object.blend.make", json!({"steps": 1})),
            "envelope" => run(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1})),
            _ => {
                run(&mut s, "transparency.set", json!({"item": null, "opacity": 80}));
                run(&mut s, "object.group", json!({}))
            }
        };
        let top = NodeId(top["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [top.0]}));
        run(&mut s, "transparency.set", json!({"item": null, "opacity": 50, "blend": "multiply"}));
        run(&mut s, "select.set", json!({"ids": [bar.0, top.0]}));
        let id = make(&mut s, "add");
        let n = node(&s, id);
        let want = if member == "group" { 0.4 } else { 0.5 };
        assert!((n.opacity - want).abs() < 1e-6, "{member}: {}", n.opacity);
        assert_eq!(n.blend, BlendMode::Multiply, "{member}");
    }
}

/// A symbol instance with a warp is a member as it draws: its symbol's art reshaped by the warp,
/// inside a group and as the shapes the instance gives alone.
#[test]
fn a_warped_symbol_instance_is_a_member_as_it_draws() {
    let (mut s, a) = dot_symbol();
    run(&mut s, "effect.apply", json!({"effect": "warp.bulge", "params": {"bend": 50}}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    let d = &s.doc().unwrap().doc;
    let Some(sym) = d.symbols.iter().find(|x| x.name == "Dot") else { panic!("the symbol Dot") };
    let Some(art) = effects::reshape(Some(d), &node(&s, a), Some(&sym.art)) else { panic!("the warped art") };
    let mut warped = 0.0;
    art.walk(&mut |c| {
        if matches!(c.kind, NodeKind::Path { .. }) {
            warped += node_area(c);
        }
    });
    assert!((warped - 400.0).abs() > 10.0, "the warp changes the area: {warped}");
    assert!((drawn(&s, id) - (warped + 100.0)).abs() < 1.0, "{} vs {}", drawn(&s, id), warped + 100.0);
    let hook = |c: &Node| effects::outline_object(Some(d), c);
    let alone: f64 = effects::member_leaves(None, &node(&s, a), Some(&hook)).iter().map(node_area).sum();
    assert!((alone - warped).abs() < 1.0, "the instance alone: {alone} vs {warped}");
}

/// A symbol instance gives the compound shape the transparency its art is drawn with: that of an
/// instance of another symbol inside the art, within the instance's own.
#[test]
fn an_instance_gives_the_transparency_of_its_art() {
    let (mut s, a) = dot_symbol();
    run(&mut s, "transparency.set", json!({"item": null, "opacity": 50, "blend": "multiply"}));
    let outer = NodeId(run(&mut s, "symbol.new", json!({"name": "Outer", "ids": [a.0]}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [outer.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let bar = rect(&mut s, 0.0, 10.0, 100.0, 20.0);
    run(&mut s, "object.arrange.sendToBack", json!({}));
    run(&mut s, "select.set", json!({"ids": [bar.0, group.0]}));
    let NodeKind::SymbolInstance { .. } = node(&s, outer).kind else { panic!("an instance of Outer") };
    let id = make(&mut s, "add");
    let n = node(&s, id);
    assert!((n.opacity - 0.5).abs() < 1e-6, "{}", n.opacity);
    assert_eq!(n.blend, BlendMode::Multiply);
}

/// The area the paths and compound paths in `art` fill, at every depth of its groups.
fn art_area(art: &Node) -> f64 {
    match &art.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => node_area(art),
        _ => art.children().map_or(0.0, |ch| ch.iter().map(|c| art_area(c)).sum()),
    }
}

/// A session with the type "Hello bo" made into the symbol "Word", its instance selected →
/// (session, instance).
fn word_symbol() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Hello bo", "size": 36}));
    let a = NodeId(run(&mut s, "symbol.new", json!({"name": "Word"}))["id"].as_u64().unwrap());
    let Some(sym) = s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Word").cloned() else { panic!("the symbol Word") };
    let mut holds = false;
    sym.art.walk(&mut |c| holds |= matches!(c.kind, NodeKind::Text(_)));
    assert!(holds, "Word holds type");
    (s, a)
}

/// Type inside a symbol's art counts as its outlines: an instance in a group gives the area of the
/// glyphs, and a warped instance the area of the glyphs reshaped by the warp.
#[test]
fn type_in_symbol_art_counts_as_its_outlines() {
    let (mut s, a) = word_symbol();
    let unwarped = {
        let d = &s.doc().unwrap().doc;
        let hook = |c: &Node| effects::outline_object(Some(d), c);
        effects::member_leaves(None, &node(&s, a), Some(&hook)).iter().map(node_area).sum::<f64>()
    };
    assert!(unwarped > 200.0, "the glyphs: {unwarped}");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    assert!((drawn(&s, id) - (unwarped + 100.0)).abs() < 1.0, "group: {} vs {}", drawn(&s, id), unwarped + 100.0);

    let (mut s, a) = word_symbol();
    run(&mut s, "effect.apply", json!({"effect": "warp.bulge", "params": {"bend": 50}}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let dot = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids": [group.0, dot.0]}));
    let id = make(&mut s, "add");
    let d = &s.doc().unwrap().doc;
    let Some(sym) = d.symbols.iter().find(|x| x.name == "Word") else { panic!("the symbol Word") };
    let Some(art) = effects::reshape(Some(d), &node(&s, a), Some(&sym.art)) else { panic!("the warped art") };
    let warped = art_area(&art);
    assert!((warped - unwarped).abs() > 10.0, "the warp changes the area: {warped} vs {unwarped}");
    assert!((drawn(&s, id) - (warped + 100.0)).abs() < 1.0, "warped: {} vs {}", drawn(&s, id), warped + 100.0);
}

/// The Pathfinder panel counts a compound shape of two blends by its members, so the operations
/// that take one shape (Outline, Divide) are available for it.
#[test]
fn a_compound_shape_of_blends_counts_its_members() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let mut blends = vec![];
    for y in [0.0, 50.0] {
        let a = rect(&mut s, 0.0, y, 20.0, 20.0);
        let b = rect(&mut s, 80.0, y, 20.0, 20.0);
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        blends.push(run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().unwrap());
    }
    run(&mut s, "select.set", json!({"ids": blends}));
    let id = make(&mut s, "add");
    assert_eq!(crate::cmd::pathops::shape_count(&node(&s, id)), 2);
}

/// Expand compound shape `id` → the area of the path it makes.
fn expanded(s: &mut Session, id: NodeId) -> f64 {
    run(s, "select.set", json!({"ids": [id.0]}));
    let made = run(s, "object.compoundShape.expand", json!({}));
    node_area(&node(s, NodeId(made["ids"][0].as_u64().unwrap())))
}

/// Locking (or hiding) the layer of an isolated compound shape locks its members too: a click or
/// a marquee with the Selection tool selects none of them, as outside isolation mode (#5309).
#[test]
fn a_locked_or_hidden_layer_keeps_the_isolated_compound_shape_from_clicks() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for (prop, value) in [("locked", true), ("visible", false)] {
        let (mut s, back, _front) = two_squares();
        let id = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "object.isolate", json!({"id": id.0}));
        let layer = s.doc().unwrap().doc.parent_of(id).unwrap();
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        let click = |s: &mut Session, x: f64, y: f64| {
            for k in [PointerKind::Down, PointerKind::Up] {
                s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
            }
        };
        click(&mut s, 25.0, 50.0);
        assert_eq!(selected(&s), vec![back], "isolated, a click selects a member");
        run(&mut s, "select.none", json!({}));
        run(&mut s, "layer.setProps", json!({"id": layer.0, prop: value}));
        click(&mut s, 25.0, 50.0);
        assert!(selected(&s).is_empty(), "{prop}: the layer's art isn't selected by a click");
        for (k, x, y) in
            [(PointerKind::Down, -10.0, -10.0), (PointerKind::Drag, 60.0, 60.0), (PointerKind::Drag, 120.0, 120.0), (PointerKind::Up, 120.0, 120.0)]
        {
            s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
        }
        assert!(selected(&s).is_empty(), "{prop}: nor by a marquee");
    }
}

/// A click hits a compound shape only where its area is drawn: the Selection tool selects the shape
/// there and nothing where a member's area is taken away or left out, and Direct Selection selects
/// the member under the click inside the area and no member outside it.
#[test]
fn clicks_hit_the_area_a_compound_shape_draws() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    // Down the middle of the red square (0–100), their overlap (50–100), the blue square alone
    // (100–150) and outside both.
    let xs = [25.0, 75.0, 125.0, 175.0];
    for (mode, hits, members) in [
        ("add", [true, true, true, false], [Some(false), Some(true), Some(true), None]),
        ("subtract", [true, false, false, false], [Some(false), None, None, None]),
        ("intersect", [false, true, false, false], [None, Some(true), None, None]),
        ("exclude", [true, false, true, false], [Some(false), None, Some(true), None]),
    ] {
        let (mut s, back, front) = two_squares();
        let id = make(&mut s, mode);
        let v = ViewInfo::default();
        let click = |s: &mut Session, tool: &str, x: f64| {
            run(s, "select.none", json!({}));
            s.select_tool(tool, v).unwrap();
            for k in [PointerKind::Down, PointerKind::Up] {
                s.pointer(&PointerEvent::new(k, x, 50.0), v).unwrap();
            }
            selected(s)
        };
        for ((x, hit), member) in xs.into_iter().zip(hits).zip(members) {
            let want = if hit { vec![id] } else { vec![] };
            assert_eq!(click(&mut s, "selection", x), want, "{mode}: Selection at {x}");
            let want: Vec<NodeId> = member.map(|front_one| if front_one { front } else { back }).into_iter().collect();
            assert_eq!(click(&mut s, "directSelection", x), want, "{mode}: Direct Selection at {x}");
            // Select Behind steps through no member outside the area, and inside it through the
            // members alone, not the shape after them.
            let leaves = vectorcraft_doc::hit::leaves_at(&s.doc().unwrap().doc, craft_geom::Point::new(x, 50.0), Default::default());
            assert_eq!(leaves.is_empty(), !hit, "{mode}: objects under {x}");
            assert!(leaves.iter().all(|h| h.leaf != id), "{mode}: the members under {x} stand for the shape");
        }
        // The shape's own 20 pt stroke round the area is hit where no member is: 5 pt left of the
        // area's left edge at 0 (in Intersect that edge is inside the red square).
        if mode != "intersect" {
            assert!(click(&mut s, "selection", -5.0).is_empty(), "{mode}: no stroke yet");
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
            run(&mut s, "stroke.set", json!({"weight": 20}));
            assert_eq!(click(&mut s, "selection", -5.0), vec![id], "{mode}: the stroke");
        }
        // A locked member is listed under a click only inside the area, too.
        run(&mut s, "select.set", json!({"ids": [front.0]}));
        run(&mut s, "object.lock", json!({}));
        for ((x, hit), member) in xs.into_iter().zip(hits).zip(members) {
            let locked = vectorcraft_doc::hit::locked_objects_at(&s.doc().unwrap().doc, craft_geom::Point::new(x, 50.0), Default::default());
            let want = if hit && member == Some(true) { vec![front] } else { vec![] };
            assert_eq!(locked, want, "{mode}: locked member at {x}");
        }
    }
}

#[test]
fn path_only_hits_an_internal_compound_shape_member_path() {
    use craft_geom::Point;
    use vectorcraft_doc::hit::{HitKind, HitOptions, hit_test, leaves_at, locked_objects_at};

    let (mut s, _, front) = two_squares();
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let shape = make(&mut s, "add");
    let opt = HitOptions { path_only: true, ..Default::default() };
    let p = Point::new(50.0, 50.0);
    let doc = &s.doc().unwrap().doc;
    let hit = hit_test(doc, p, opt).unwrap();
    assert_eq!((hit.leaf, hit.kind), (front, HitKind::Outline));
    assert_eq!(leaves_at(doc, p, opt), vec![hit]);
    assert!(hit_test(doc, Point::new(75.0, 50.0), opt).is_none(), "Path Only skips the shape's fill");
    assert!(leaves_at(doc, Point::new(75.0, 50.0), opt).is_empty(), "Select Behind skips the fill too");

    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    run(&mut s, "stroke.set", json!({"weight": 20}));
    let doc = &s.doc().unwrap().doc;
    let stroke = Point::new(-5.0, 50.0);
    let hit = hit_test(doc, stroke, opt).unwrap();
    assert_eq!((hit.leaf, hit.kind), (shape, HitKind::Stroke));
    assert_eq!(leaves_at(doc, stroke, opt), vec![hit]);

    run(&mut s, "select.set", json!({"ids": [front.0]}));
    run(&mut s, "object.lock", json!({}));
    assert_eq!(locked_objects_at(&s.doc().unwrap().doc, p, opt), vec![front]);
}

#[test]
fn select_behind_keeps_unfilled_compound_members_in_stacking_order() {
    use craft_geom::Point;
    use vectorcraft_doc::hit::{Hit, HitOptions, hit_test_visible_skipping, leaves_at};

    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let bottom = square(&mut s, 0.0, "#00ff00");
    let back = square(&mut s, 0.0, "#ff0000");
    let front = square(&mut s, 50.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let shape = make(&mut s, "add");
    let top = square(&mut s, 50.0, "#ffff00");
    let p = Point::new(75.0, 50.0);
    let want = [top, front, back, bottom];
    let opt = HitOptions { unfilled_interiors: true, ..Default::default() };

    let doc = &s.doc().unwrap().doc;
    let mut repeated: Vec<Hit> = Vec::new();
    while repeated.len() <= want.len()
        && let Some(hit) = hit_test_visible_skipping(doc, p, opt, &|id| repeated.iter().any(|h| h.leaf == id))
    {
        repeated.push(hit);
    }
    assert_eq!(repeated.iter().map(|h| h.leaf).collect::<Vec<_>>(), want);
    assert_eq!(leaves_at(doc, p, opt), repeated);

    for id in [back, front, shape] {
        run(&mut s, "paint.setFill", json!({"ids": [id.0], "none": true}));
        run(&mut s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    }
    let hits = leaves_at(&s.doc().unwrap().doc, p, opt);
    assert_eq!(hits.iter().map(|h| h.leaf).collect::<Vec<_>>(), want);
}

/// A straight line, closed as a compound shape closes open paths, encloses no area, so it
/// contributes no area to the shape: Make Compound Shape still makes it, in any mode and at any
/// place in the stack, and its reply carries a warning that names Outline Stroke. The shape draws
/// the area the other members make in that mode: the square alone in Add, or on top in Subtract,
/// and nothing in Intersect or when the line is the backmost member in Subtract. A line in a group,
/// beside a closed path too, an open evenodd square traced twice, and open evenodd subpaths that cancel one another or a closed
/// subpath of the same path are the same. An open path that encloses an area once closed (a bow tie
/// whose lobes cancel in signed area included) and closed shapes alone give no warning (#7849).
#[test]
fn lines_that_add_no_area_are_reported() {
    use crate::cmd::OPEN_PATHS_ADD_NO_AREA;
    fn line_of(s: &mut Session) -> NodeId {
        NodeId(run(s, "shape.line", json!({"x1": 20, "y1": 50, "x2": 180, "y2": 50}))["id"].as_u64().unwrap())
    }
    fn vee_of(s: &mut Session) -> NodeId {
        let anchors = json!([{"x": 20, "y": 50}, {"x": 100, "y": 150}, {"x": 180, "y": 50}]);
        NodeId(run(s, "path.create", json!({ "anchors": anchors }))["id"].as_u64().unwrap())
    }
    fn bow_tie_of(s: &mut Session) -> NodeId {
        let anchors = json!([{"x": 20, "y": 0}, {"x": 180, "y": 100}, {"x": 180, "y": 0}, {"x": 20, "y": 100}]);
        NodeId(run(s, "path.create", json!({ "anchors": anchors }))["id"].as_u64().unwrap())
    }
    fn twice_around_of(s: &mut Session) -> NodeId {
        let d = "M20 20 L80 20 L80 80 L20 80 L20 20 L80 20 L80 80 L20 80";
        let id = NodeId(run(s, "path.create", json!({ "d": d }))["id"].as_u64().unwrap());
        run(s, "path.setFillRule", json!({"rule": "evenOdd"}));
        id
    }
    fn evenodd_of(s: &mut Session, d: &str) -> NodeId {
        let id = NodeId(run(s, "path.create", json!({ "d": d }))["id"].as_u64().unwrap());
        run(s, "path.setFillRule", json!({"rule": "evenOdd"}));
        id
    }
    fn two_open_squares_of(s: &mut Session) -> NodeId {
        evenodd_of(s, "M20 20 L80 20 L80 80 L20 80 M20 20 L80 20 L80 80 L20 80")
    }
    fn open_over_closed_of(s: &mut Session) -> NodeId {
        evenodd_of(s, "M20 20 L80 20 L80 80 L20 80 Z M20 20 L80 20 L80 80 L20 80")
    }
    fn group_of(s: &mut Session, ids: &[NodeId]) -> NodeId {
        run(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
        NodeId(run(s, "object.group", json!({}))["id"].as_u64().unwrap())
    }
    type Build = fn(&mut Session) -> NodeId;
    // (case, mode, the other member, whether it goes behind the 100 pt square, warned, area drawn)
    type Case = (&'static str, &'static str, Build, bool, bool, Option<f64>);
    let cases: [Case; 13] = [
        ("an open evenodd square traced twice", "add", twice_around_of, false, true, Some(10_000.0)),
        ("two open evenodd squares on one another", "add", two_open_squares_of, false, true, Some(10_000.0)),
        ("an open evenodd square on the same closed square", "add", open_over_closed_of, false, true, Some(10_000.0)),
        ("a line", "add", line_of, false, true, Some(10_000.0)),
        ("a line, subtracting", "subtract", line_of, false, true, Some(10_000.0)),
        ("a line, intersecting", "intersect", line_of, false, true, Some(0.0)),
        ("a line behind, subtracting", "subtract", line_of, true, true, Some(0.0)),
        (
            "a group of lines",
            "add",
            |s| {
                let ids = [line_of(s), line_of(s)];
                group_of(s, &ids)
            },
            false,
            true,
            Some(10_000.0),
        ),
        (
            "a group of a line and a square",
            "add",
            |s| {
                let ids = [line_of(s), square(s, 200.0, "#00ff00")];
                group_of(s, &ids)
            },
            false,
            true,
            Some(20_000.0),
        ),
        ("an open path that encloses an area", "add", vee_of, false, false, None),
        ("an open bow tie, whose signed area is zero", "add", bow_tie_of, false, false, None),
        ("a square", "add", |s| square(s, 50.0, "#0000ff"), false, false, Some(15_000.0)),
        ("a square, subtracting", "subtract", |s| square(s, 50.0, "#0000ff"), false, false, Some(5_000.0)),
    ];
    for (what, mode, build, behind, warned, want) in cases {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300}));
        let (back, front) = if behind {
            let other = build(&mut s);
            (other, square(&mut s, 0.0, "#ff0000"))
        } else {
            let sq = square(&mut s, 0.0, "#ff0000");
            (sq, build(&mut s))
        };
        run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
        let r = run(&mut s, "object.compoundShape.make", json!({ "mode": mode }));
        let id = NodeId(r["id"].as_u64().unwrap_or_else(|| panic!("{what}: {r}")));
        assert_eq!(node(&s, id).children().unwrap().len(), 2, "{what}: both are members");
        assert_eq!(r.get("warning").and_then(Value::as_str), warned.then_some(OPEN_PATHS_ADD_NO_AREA), "{what}: {r}");
        if let Some(want) = want {
            let d = &s.doc().unwrap().doc;
            let hook = |c: &Node| effects::outline_object(Some(d), c);
            let got = effects::compound_shape_area(None, &node(&s, id), Some(&hook)).map_or(0.0, |p| area(&p));
            assert!((got - want).abs() < 0.5, "{what}: draws {got}, not {want}");
        }
    }
}
