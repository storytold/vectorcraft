//! Pathfinder panel › compound shapes (`object.compoundShape.*`): Make Compound Shape in each
//! shape mode, a member's mode, Release, Expand, Undo, saving and exporting; blends, envelopes and
//! warped objects as members.

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color};
use vectorcraft_doc::{Node, ShapeMode};
use vectorcraft_render::effects;

use crate::*;

include!("../../../engine/src/tests/support/compound_shape.rs");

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

/// Expand gives the area that the canvas shows of a member group whose effects are a Transform and a plug-in that
/// is not installed: the Transform is applied, and the reply warns about the plug-in.
#[test]
fn expand_applies_the_transform_of_a_member_with_a_missing_plug_in() {
    use crate::cmd::INCOMPLETE_EFFECT_WARNING;
    let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let (mut s, back, front) = two_squares();
    run(&mut s, "select.set", json!({"ids": [front.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    let effects = [effect("distort.transform", json!({"moveH": 100})), effect("plugin.test.engine.compoundabsent", json!({}))];
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(group).unwrap().appearance.effects.extend(effects);
    run(&mut s, "select.set", json!({"ids": [back.0, group.0]}));
    let shape = make(&mut s, "add");
    assert!((drawn(&s, shape) - 20_000.0).abs() < 0.01);
    let reply = run(&mut s, "object.compoundShape.expand", json!({}));
    let expanded = NodeId(reply["ids"][0].as_u64().unwrap());
    let warning = INCOMPLETE_EFFECT_WARNING;
    assert_eq!(reply, json!({"ids": [expanded.0], "warning": warning, "warningDetails": [warning]}));
    let bounds = node(&s, expanded).geometric_bounds().unwrap();
    assert!((bounds.x0 - 0.0).abs() < 1e-6 && (bounds.x1 - 250.0).abs() < 1e-6, "{bounds:?}");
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

/// A compound shape that subtracts an expanded Intertwine: the shape, the raised member and its marked copy.
fn shape_with_a_raised_copy(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let (base, group) = square_and_woven(s, true);
    run(s, "select.set", json!({"ids": [base.0, group.0]}));
    let shape = make(s, "subtract");
    run(s, "select.set", json!({"ids": [group.0]}));
    run(s, "object.expand", json!({"fill": false, "stroke": false}));
    let mut copy = None;
    node(s, shape).walk(&mut |n| copy = copy.or_else(|| n.extras().raised_copy.then_some(n.id)));
    let copy = copy.unwrap();
    let d = &s.doc().unwrap().doc;
    let beside = d.node(d.parent_of(copy).unwrap()).unwrap().children().unwrap();
    let member = beside.iter().find(|n| !n.extras().raised_copy && n.geometric_bounds().is_some_and(|b| b.x0.abs() < 1e-6)).unwrap().id;
    (shape, member, copy)
}

/// The marked copy of a raised member that an edit moves or duplicates by itself, or whose member it
/// deletes, adds its shape to the compound shape like any other clip group. So does one in a group of its
/// own when that group is moved or duplicated.
#[test]
fn a_raised_copy_edited_by_itself_adds_its_shape_again() {
    // The base has 40,000, 15,000 of it under the two members. A compound shape takes the art of a clip group
    // whole, over the clipping path: here the 100 by 100 of the raised member. Moved 100 down, 50 of its height
    // stay on the base, and the clipping path takes nothing more of it.
    let wanted = 20_000.0;
    for (command, grouped) in [("object.move", false), ("edit.duplicate", false), ("object.move", true), ("edit.duplicate", true)] {
        let case = format!("{command}, grouped: {grouped}");
        let mut s = Session::new();
        let (shape, _, copy) = shape_with_a_raised_copy(&mut s);
        run(&mut s, "select.set", json!({"ids": [copy.0]}));
        if grouped {
            run(&mut s, "object.group", json!({}));
        }
        let (before, clips, marked) = area_and_copies(&node(&s, shape));
        assert!((before - 25_000.0).abs() < 0.5, "{case}: {before}");
        assert_eq!((clips, marked), (1, 1), "{case}");
        run(&mut s, command, json!({"dx": 0, "dy": 100}));
        let (after, clips, marked) = area_and_copies(&node(&s, shape));
        assert!((after - wanted).abs() < 0.5, "{case}: {after}, not {wanted}");
        assert_eq!(clips - marked, 1, "{case}: one clip group is a shape now");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(area_and_copies(&node(&s, shape)), (before, 1, 1), "{case}: undone");
    }

    // Two groups with a marked copy each, duplicated together.
    let mut s = Session::new();
    let (shape, _, copy) = shape_with_a_raised_copy(&mut s);
    run(&mut s, "select.set", json!({"ids": [copy.0]}));
    run(&mut s, "edit.duplicate", json!({}));
    let twin = selected(&s)[0];
    let groups = [copy, twin].map(|id| {
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "object.group", json!({}))["id"].clone()
    });
    assert_eq!(area_and_copies(&node(&s, shape)).1, 2, "a copy in each group");
    run(&mut s, "select.set", json!({"ids": groups}));
    run(&mut s, "edit.duplicate", json!({"dx": 0, "dy": 100}));
    let (after, clips, marked) = area_and_copies(&node(&s, shape));
    assert!((after - wanted).abs() < 0.5, "two groups: {after}, not {wanted}");
    assert_eq!((clips, marked), (4, 2), "both duplicates are shapes");

    // Without the member, the other one (50 to 150) takes 10,000 of the base, and the copy the same 5,000 as above.
    let mut s = Session::new();
    let (shape, member, copy) = shape_with_a_raised_copy(&mut s);
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    run(&mut s, "edit.clear", json!({}));
    assert!(!node(&s, copy).extras().raised_copy, "its member is gone");
    run(&mut s, "select.set", json!({"ids": [copy.0]}));
    run(&mut s, "object.move", json!({"dx": 0, "dy": 100}));
    let (after, ..) = area_and_copies(&node(&s, shape));
    assert!((after - 25_000.0).abs() < 0.5, "{after}");
}

/// The mark goes with a geometry effect on the art in the copy, with a move of only its clipping path, and
/// when the member is deleted while the copy is hidden. It stays when the copy has no member beside it and the
/// whole shape moves, when an object in a copy that no longer draws like its member is only renamed, and when
/// only the order of the art and the clipping path changes, also with an effect on the art or without a member
/// that it draws like.
#[test]
fn a_raised_copy_keeps_its_mark_until_it_is_edited_apart() {
    let cases = [
        ("effect", false),
        ("clipping path", false),
        ("hidden", false),
        ("grouped", true),
        ("renamed", true),
        ("reordered with an effect", true),
        ("reordered without a member", true),
    ];
    for (case, marked) in cases {
        let mut s = Session::new();
        let (shape, member, copy) = shape_with_a_raised_copy(&mut s);
        let art = node(&s, copy).children().unwrap().iter().find(|c| !c.is_clipping_path()).unwrap().id;
        let reorder = |s: &mut Session| {
            assert!(node(s, copy).extras().raised_copy, "{case}: not reordered yet");
            let was = node(s, copy).clipping_path_index().unwrap();
            let clip = node(s, copy).clipping_path().unwrap().id;
            run(s, "node.move", json!({"id": clip.0, "parent": copy.0, "index": 1 - was}));
            assert_eq!(node(s, copy).clipping_path_index(), Some(1 - was), "{case}");
        };
        match case {
            "clipping path" => {
                let clip = node(&s, copy).clipping_path().unwrap().id;
                run(&mut s, "select.set", json!({"ids": [clip.0]}));
                run(&mut s, "object.move", json!({"dx": 0, "dy": 100}));
            }
            "reordered with an effect" => {
                let ids = [member.0, art.0];
                run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 100}, "ids": ids, "item": null}));
                reorder(&mut s);
            }
            "reordered without a member" => {
                run(&mut s, "select.set", json!({"ids": [member.0]}));
                run(&mut s, "object.move", json!({"dx": 0, "dy": 30}));
                reorder(&mut s);
            }
            "effect" => {
                run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 100}, "ids": [art.0], "item": null}));
            }
            "hidden" => {
                run(&mut s, "object.setProps", json!({"id": copy.0, "visible": false}));
                run(&mut s, "select.set", json!({"ids": [member.0]}));
                run(&mut s, "edit.clear", json!({}));
                run(&mut s, "object.setProps", json!({"id": copy.0, "visible": true}));
            }
            "grouped" => {
                run(&mut s, "object.group", json!({"ids": [copy.0]}));
                run(&mut s, "select.set", json!({"ids": [shape.0]}));
                run(&mut s, "object.move", json!({"dx": 40, "dy": 0}));
            }
            _ => {
                run(&mut s, "select.set", json!({"ids": [member.0]}));
                run(&mut s, "object.move", json!({"dx": 0, "dy": 30}));
                run(&mut s, "object.setProps", json!({"id": art.0, "name": "Over"}));
            }
        }
        assert_eq!(node(&s, copy).extras().raised_copy, marked, "{case}");
    }
}

/// The mark goes when the art in the copy is repainted, and when the member goes to another object. In a group,
/// the copy still belongs to the member it draws like: its mark goes when the group is moved or gets a geometry
/// effect without that member, and stays when the member is in the group too. Directly in a live Intertwine,
/// it goes when the copy is moved without its member and stays when both are moved.
#[test]
fn a_raised_copy_keeps_its_mark_only_with_the_member_it_draws_like() {
    let cases = [
        ("repainted", false),
        ("member away", false),
        ("group effect", false),
        ("with the other", false),
        ("with its own", true),
        ("both edited", true),
        ("in an Intertwine", true),
        ("a member of an Intertwine, alone", false),
        ("a member of an Intertwine, with its own", true),
    ];
    for (case, marked) in cases {
        let mut s = Session::new();
        let (_, member, copy) = shape_with_a_raised_copy(&mut s);
        let art = node(&s, copy).children().unwrap().iter().find(|c| !c.is_clipping_path()).unwrap().id;
        let (around, other) = {
            let d = &s.doc().unwrap().doc;
            let woven = d.parent_of(copy).unwrap();
            let others = d.node(woven).unwrap().children().unwrap();
            (d.parent_of(woven).unwrap(), others.iter().find(|c| c.id != member && c.id != copy).unwrap().id)
        };
        let grouped = |s: &mut Session, ids: &[u64]| {
            run(s, "select.set", json!({"ids": ids}));
            let group = run(s, "object.group", json!({}))["id"].as_u64().unwrap();
            assert!(node(s, copy).extras().raised_copy, "{case}: grouped only");
            group
        };
        match case {
            "repainted" => {
                // Without `target`, the paint goes to the compound shape and the art keeps its own.
                run(&mut s, "paint.setFill", json!({"ids": [art.0], "color": "#00ff00", "target": "contents"}));
                assert_eq!(node(&s, art).appearance.fill_paint().color(), Some(Color::rgb(0.0, 1.0, 0.0)));
            }
            "member away" => {
                run(&mut s, "node.move", json!({"id": member.0, "parent": around.0, "index": 0}));
            }
            "group effect" => {
                let group = grouped(&mut s, &[copy.0]);
                run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 100}, "ids": [group], "item": null}));
            }
            "both edited" => {
                grouped(&mut s, &[other.0, copy.0]);
                run(&mut s, "select.set", json!({"ids": [member.0, copy.0]}));
                run(&mut s, "object.move", json!({"dx": 0, "dy": 30}));
            }
            "in an Intertwine" => {
                let group = grouped(&mut s, &[copy.0]);
                run(&mut s, "select.set", json!({"ids": [member.0, other.0, group]}));
                run(&mut s, "object.intertwine.make", json!({}));
                run(&mut s, "object.move", json!({"dx": 0, "dy": 100}));
            }
            "a member of an Intertwine, alone" | "a member of an Intertwine, with its own" => {
                run(&mut s, "select.set", json!({"ids": [member.0, other.0, copy.0]}));
                run(&mut s, "object.intertwine.make", json!({}));
                assert!(node(&s, copy).extras().raised_copy, "{case}: intertwined only");
                let moved = if marked { vec![member.0, copy.0] } else { vec![copy.0] };
                run(&mut s, "select.set", json!({"ids": moved}));
                run(&mut s, "object.move", json!({"dx": 0, "dy": 100}));
            }
            _ => {
                let beside = if marked { member } else { other };
                grouped(&mut s, &[beside.0, copy.0]);
                run(&mut s, "object.move", json!({"dx": 0, "dy": 100}));
            }
        }
        assert_eq!(node(&s, copy).extras().raised_copy, marked, "{case}");
    }
}

/// The marked copy stays one, without a shape of its own, while an edit changes it together with its member,
/// changes only that member, or changes nothing that it draws; so does an exact duplicate.
#[test]
fn a_raised_copy_edited_with_its_member_adds_no_shape() {
    // Moved 30 down from beside the other member, the raised one covers 1,500 more of the base.
    for (case, wanted) in [("shape", 25_000.0), ("both", 23_500.0), ("member", 23_500.0), ("name", 25_000.0), ("in place", 25_000.0)] {
        let mut s = Session::new();
        let (shape, member, copy) = shape_with_a_raised_copy(&mut s);
        let ids = match case {
            "shape" => json!([shape.0]),
            "both" => json!([member.0, copy.0]),
            "member" => json!([member.0]),
            _ => json!([copy.0]),
        };
        run(&mut s, "select.set", json!({"ids": ids}));
        match case {
            "name" => run(&mut s, "object.setProps", json!({"id": copy.0, "name": "Over"})),
            "in place" => run(&mut s, "edit.duplicate", json!({})),
            _ => run(&mut s, "object.move", json!({"dx": 0, "dy": 30})),
        };
        assert!(node(&s, copy).extras().raised_copy, "{case}");
        let (area, clips, marked) = area_and_copies(&node(&s, shape));
        assert_eq!(clips, marked, "{case}: no clip group is a shape");
        assert!((area - wanted).abs() < 0.5, "{case}: {area}, not {wanted}");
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
    fn line_with_end_handles_of(s: &mut Session) -> NodeId {
        // Any area from a curved closing edge would lie entirely to the right of the square.
        let anchors = json!([{"x": 120, "y": 50, "in": [120, 190]}, {"x": 180, "y": 50, "out": [180, 190]}]);
        let id = NodeId(run(s, "path.create", json!({ "anchors": anchors }))["id"].as_u64().unwrap());
        let line = node(s, id);
        let anchors = &line.path_data().unwrap().subpaths[0].anchors;
        assert_eq!(anchors[0].h_in, craft_geom::Point::new(120.0, 190.0));
        assert_eq!(anchors[1].h_out, craft_geom::Point::new(180.0, 190.0));
        id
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
    fn two_open_squares_one_with_end_handles_of(s: &mut Session) -> NodeId {
        let id = two_open_squares_of(s);
        s.edit("Set end handles", |d, _| {
            let square = &mut d.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[1];
            square.anchors[0].h_in = craft_geom::Point::new(50.0, 40.0);
            square.anchors[3].h_out = craft_geom::Point::new(50.0, 60.0);
            Ok(())
        })
        .unwrap();
        id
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
    let cases: [Case; _] = [
        ("a line with handles past its ends", "add", line_with_end_handles_of, false, true, Some(10_000.0)),
        ("an open evenodd square traced twice", "add", twice_around_of, false, true, Some(10_000.0)),
        ("two open evenodd squares on one another", "add", two_open_squares_of, false, true, Some(10_000.0)),
        ("two open evenodd squares, one with handles past its ends", "add", two_open_squares_one_with_end_handles_of, false, true, Some(10_000.0)),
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

/// The document's art within 40 pt of its artboard, on white.
fn picture(s: &Session) -> vectorcraft_render::Rendered {
    let area = craft_geom::Rect::new(-40.0, -40.0, 400.0, 300.0);
    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, area, 1.0, true)
}

/// Outline Stroke and Expand make the stroke of a compound shape a filled outline, and the shape draws
/// the same afterwards: in every shape mode, with the stroke on each side, joined, dashed or under an
/// effect, and with another compound shape in it. The strokes its members keep paint nothing before
/// or after, and don't make it larger.
#[test]
fn outlining_the_stroke_of_a_compound_shape_keeps_its_size() {
    let offset = json!({"effect": "path.offsetPath", "params": {"offset": 8}});
    let copies = json!({"effect": "distort.transform", "params": {"copies": 2, "moveH": 30, "moveV": 12}});
    let cases = [
        ("add", json!({"join": "round"}), None, false),
        ("subtract", json!({}), None, false),
        ("intersect", json!({"join": "bevel"}), None, false),
        ("exclude", json!({"align": "inside"}), None, false),
        ("subtract", json!({"align": "outside"}), None, false),
        ("subtract", json!({"dash": [12, 6], "alignDashes": true}), None, false),
        ("subtract", json!({}), Some(offset), false),
        ("add", json!({}), Some(copies), false),
        ("add", json!({}), Some(json!({"effect": "pathfinder.outline"})), false),
        ("subtract", json!({}), None, true),
    ];
    for (mode, stroke, effect, nested) in cases {
        for command in ["object.path.outlineStroke", "object.expand"] {
            let what = format!("{mode} {stroke} {effect:?}, nested {nested}, {command}");
            let (mut s, _, _) = two_squares();
            run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
            run(&mut s, "stroke.set", json!({"weight": 10}));
            let shape = make(&mut s, mode);
            if nested {
                let other = square(&mut s, 120.0, "#00ff00");
                run(&mut s, "select.set", json!({"ids": [shape.0, other.0]}));
                make(&mut s, "add");
            }
            // The shape's own stroke, not its members'.
            run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
            run(&mut s, "stroke.set", json!({"weight": 10}));
            run(&mut s, "stroke.set", stroke.clone());
            if let Some(effect) = effect.clone() {
                run(&mut s, "effect.apply", effect);
            }
            assert_eq!(run(&mut s, "object.expand.info", json!({}))["stroke"], true, "{what}");
            let before = picture(&s);
            run(&mut s, command, json!({}));
            let after = picture(&s);
            let off = before.pixels.iter().zip(after.pixels.iter()).filter(|(a, b)| a.abs_diff(**b) > 40).count();
            assert!(off < 40, "{what}: {off} values differ");
            let out = selected(&s);
            assert_eq!(out.len(), 1, "{what}");
            let mut strokes = 0;
            node(&s, out[0]).walk(&mut |n| {
                strokes += n.appearance.items.iter().filter(|i| !i.is_fill() && i.visible() && !i.paint().is_none()).count();
            });
            assert_eq!(strokes, 0, "{what}: a stroke is left");
        }
    }
}

/// Outline Stroke leaves the fill of a compound shape where the fill's own random Transform effect moved it
/// on the canvas, also with an effect on the shape itself.
#[test]
fn outlining_the_stroke_of_a_compound_shape_keeps_its_random_fill_in_place() {
    let (mut s, _, _) = two_squares();
    let id = make(&mut s, "add");
    run(&mut s, "paint.setFill", json!({"color": "#33aa55"}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    run(&mut s, "stroke.set", json!({"weight": 10}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 8}}));
    let shape = node(&s, id);
    let fill = shape.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    let random = json!({"moveH": 150, "moveV": 150, "random": true});
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": random, "item": fill}));
    let before = picture(&s);
    run(&mut s, "object.path.outlineStroke", json!({}));
    let after = picture(&s);
    let off = before.pixels.iter().zip(after.pixels.iter()).filter(|(a, b)| a.abs_diff(**b) > 40).count();
    assert!(off < 40, "{off} values differ");
}

/// A compound shape without a stroke has nothing to outline, whatever its members keep.
#[test]
fn a_compound_shape_without_a_stroke_keeps_its_members() {
    let (mut s, back, front) = two_squares();
    run(&mut s, "paint.setStroke", json!({"ids": [back.0], "color": "#0000ff"}));
    run(&mut s, "paint.setStroke", json!({"ids": [front.0], "none": true}));
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    let id = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "add"}))["id"].as_u64().unwrap());
    let shape = node(&s, id);
    assert!(s.execute("object.path.outlineStroke", &json!({})).is_err());
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["stroke"], false);
    assert_eq!(node(&s, id), shape);
    // Nor has one whose member is a compound shape with a stroke.
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    let other = square(&mut s, 120.0, "#00ff00");
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "select.set", json!({"ids": [id.0, other.0]}));
    make(&mut s, "add");
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["stroke"], false);
    assert!(s.execute("object.path.outlineStroke", &json!({})).is_err());
}

/// Fill reaches the gradient fill of a compound shape with a stroke only with Stroke on, and
/// `object.expand.info` says so unless something else has a gradient too.
#[test]
fn the_fill_of_a_stroked_compound_shape_expands_with_its_stroke() {
    let (mut s, _, _) = two_squares();
    let shape = make(&mut s, "add");
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear"}}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["strokeArt"], json!({"fill": true, "gradient": true}));
    assert!(s.execute("object.expand", &json!({"object": false, "stroke": false})).is_err(), "Fill alone has nothing to expand");
    let other = square(&mut s, 200.0, "#00ff00");
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear"}}));
    run(&mut s, "select.set", json!({"ids": [shape.0, other.0]}));
    assert!(run(&mut s, "object.expand.info", json!({}))["strokeArt"].is_null());
    run(&mut s, "select.set", json!({"ids": [shape.0]}));
    let before = picture(&s);
    run(&mut s, "object.expand", json!({}));
    let after = picture(&s);
    let off = before.pixels.iter().zip(after.pixels.iter()).filter(|(a, b)| a.abs_diff(**b) > 40).count();
    assert!(off < 40, "{off} values differ");
    assert_eq!(run(&mut s, "object.expand.info", json!({}))["gradient"], false, "it is expanded");
}
