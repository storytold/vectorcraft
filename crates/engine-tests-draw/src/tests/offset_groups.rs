//! Offset Path on groups that change how their members are drawn (#14155): the new paths go inside
//! the group, so its clipping path, opacity, blending, opacity mask and effects apply to them.

use serde_json::json;
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Effect, Knockout, Node, NodeKind, OpacityMask};

use super::clip::{id_of, opaque, render, select, session};
use super::history;
use crate::*;

/// A filled square without a stroke, `w` wide, with its top left corner at (`at`, `at`).
fn square(s: &mut Session, at: f64, w: f64) -> NodeId {
    let id = id_of(&s.execute("shape.rectangle", &json!({"x": at, "y": at, "width": w, "height": w})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [id.0]})).unwrap();
    id
}

/// `cmd` (Group, Make Clipping Mask, …) of `ids`: the object it makes.
fn made(s: &mut Session, cmd: &str, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    id_of(&s.execute(cmd, &json!({})).unwrap())
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.doc().unwrap().doc.node(id).unwrap()
}

fn members(s: &Session, id: NodeId) -> Vec<NodeId> {
    node(s, id).children().unwrap().iter().map(|c| c.id).collect()
}

/// The ids of the objects directly in the first layer, bottom first.
fn top(s: &Session) -> Vec<NodeId> {
    members(s, s.doc().unwrap().doc.layers[0].id)
}

fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut Node)) {
    s.edit("Change", |d, _| {
        f(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

/// Offset Path of `ids`: the new objects, which are selected.
fn offset(s: &mut Session, ids: &[NodeId], by: f64) -> Vec<NodeId> {
    select(s, ids);
    let r = s.execute("object.path.offsetPath", &json!({"offset": by})).unwrap();
    let new: Vec<_> = r["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
    assert_eq!(s.doc().unwrap().selection.objects, new);
    new
}

/// A 20 pt square at 40 clipped by a 40 pt square at 30: the square, the clipping path and the
/// clip group.
fn clipped(s: &mut Session) -> [NodeId; 3] {
    let (art, mask) = (square(s, 40.0, 20.0), square(s, 30.0, 40.0));
    [art, mask, made(s, "object.clippingMask.make", &[art, mask])]
}

/// The offset of a clipped path shows only inside the clipping path, and is as see-through as the
/// group at 50% opacity. One undo takes it away.
#[test]
fn the_offset_of_a_clip_group_is_clipped_and_as_see_through_as_the_group() {
    let mut s = session();
    let [art, mask, group] = clipped(&mut s);
    change(&mut s, group, |g| g.opacity = 0.5);
    let (before, layer) = (render(&s), top(&s));
    let undo = history(&s).0;

    let new = offset(&mut s, &[group], 20.0);
    assert_eq!(new.len(), 1);
    assert_eq!(top(&s), layer, "nothing is added outside the clip group");
    assert_eq!(members(&s, group), [mask, art, new[0]], "directly above its original");
    assert_eq!(history(&s).0, undo + 1);
    let after = render(&s);
    assert_eq!(after.pixel(25, 50)[3], 0, "the offset reaches past the clipping path, where it is hidden");
    assert_eq!(before.pixel(35, 50)[3], 0);
    assert_eq!(after.pixel(35, 50), before.pixel(50, 50), "the offset at the group's opacity");
    assert_eq!(after.pixel(50, 50), before.pixel(50, 50), "the group's opacity applies once to both");

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(members(&s, group), [mask, art]);
}

/// In a group that holds a clip group, each offset goes above its own original, inside the group that
/// one is in; a plain group inside the clip group gives a group of offsets there.
#[test]
fn a_clip_group_nested_in_a_selected_group_keeps_its_offsets() {
    let mut s = session();
    let inner = [square(&mut s, 40.0, 10.0), square(&mut s, 50.0, 10.0)];
    let pair = made(&mut s, "object.group", &inner);
    let mask = square(&mut s, 30.0, 40.0);
    let clip = made(&mut s, "object.clippingMask.make", &[pair, mask]);
    let beside = square(&mut s, 0.0, 10.0);
    let outer = made(&mut s, "object.group", &[clip, beside]);

    let new = offset(&mut s, &[outer], 2.0);
    assert_eq!(new.len(), 2);
    assert_eq!(top(&s), [outer]);
    assert_eq!(members(&s, outer), [clip, beside, new[1]]);
    assert_eq!(members(&s, clip), [mask, pair, new[0]]);
    assert_eq!(members(&s, pair), inner);
    assert_eq!(members(&s, new[0]).len(), 2, "one group of the plain group's two offsets");
}

/// An opacity mask, a blending mode and an effect of a group apply to the offsets of its paths.
#[test]
fn a_mask_blending_mode_or_effect_of_a_group_applies_to_its_offsets() {
    type Look = fn(&mut Node, &Node);
    let looks: [(&str, Look); 3] = [
        ("opacity mask", |g, art| g.extras_mut().mask = Some(Box::new(OpacityMask::new(art.clone(), true)))),
        ("blending mode", |g, _| g.blend = BlendMode::Multiply),
        ("effect", |g, _| {
            g.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        }),
    ];
    for (name, look) in looks {
        let mut s = session();
        let paths = [square(&mut s, 10.0, 10.0), square(&mut s, 40.0, 10.0)];
        let group = made(&mut s, "object.group", &paths);
        let mut art = node(&s, paths[0]).clone();
        art.id = NodeId(9_000);
        change(&mut s, group, |g| look(g, &art));
        let new = offset(&mut s, &[group], 3.0);
        assert_eq!(top(&s), [group], "{name}");
        assert_eq!(members(&s, group), [paths[0], new[0], paths[1], new[1]], "{name}");
    }
}

/// A 40 pt white square at 30 as an opacity mask that hides what is outside it.
fn white_mask(s: &mut Session) -> Box<OpacityMask> {
    let id = square(s, 30.0, 40.0);
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [id.0]})).unwrap();
    let art = node(s, id).clone();
    select(s, &[id]);
    s.execute("edit.clear", &json!({})).unwrap();
    Box::new(OpacityMask::new(art, true))
}

/// The offset of a path or compound path that has an opacity mask of its own shows only through a
/// copy of that mask, whether the path or the plain group it is in is selected. It keeps the path's
/// isolated blending and knockout too.
#[test]
fn the_offset_of_a_path_keeps_the_opacity_mask_of_the_path() {
    for (compound, grouped) in [(false, false), (true, false), (false, true)] {
        let case = format!("compound {compound}, grouped {grouped}");
        let mut s = session();
        let mask = white_mask(&mut s);
        let mut path = square(&mut s, 40.0, 20.0);
        if compound {
            let hole = square(&mut s, 47.0, 6.0);
            path = made(&mut s, "object.compoundPath.make", &[path, hole]);
        }
        change(&mut s, path, |n| {
            (n.isolate, n.knockout) = (true, Knockout::On);
            n.extras_mut().mask = Some(mask);
        });
        let selected = if grouped { made(&mut s, "object.group", &[path]) } else { path };

        let mut new = offset(&mut s, &[selected], 20.0)[0];
        if grouped {
            new = members(&s, new)[0];
        }
        let after = render(&s);
        assert_eq!(after.pixel(25, 35)[3], 0, "{case}: the offset reaches past the mask, where it is hidden");
        assert!(opaque(&after, 35, 35), "{case}: the offset shows through the mask");
        let offset = node(&s, new);
        assert_eq!((offset.isolate, offset.knockout), (true, Knockout::On), "{case}");
        let art = |n: &Node| n.extras().mask.as_ref().unwrap().art.id;
        assert_ne!(art(offset), art(node(&s, path)), "{case}: the mask's art is a copy with an id of its own");
    }
}

/// A compound shape and a Pathfinder effect draw their result without the opacity masks of the paths
/// they take, so the offsets of those paths have none either. A Trap effect only adds to what its
/// members draw, so those offsets keep theirs.
#[test]
fn the_offsets_of_a_pathfinder_group_leave_out_the_masks_of_its_paths() {
    for (effect, masked) in [(None, false), (Some("pathfinder.add"), false), (Some("pathfinder.trap"), true)] {
        let mut s = session();
        let mask = white_mask(&mut s);
        let paths = [square(&mut s, 40.0, 20.0), square(&mut s, 50.0, 20.0)];
        change(&mut s, paths[0], |n| n.extras_mut().mask = Some(mask));
        let shape = made(&mut s, if effect.is_some() { "object.group" } else { "object.compoundShape.make" }, &paths);
        if let Some(id) = effect {
            change(&mut s, shape, |n| n.appearance.effects.push(Effect { id: id.into(), params: json!({}), visible: true }));
        }
        let new = offset(&mut s, &[shape], 2.0);
        let offsets = node(&s, new[0]).children().unwrap();
        assert_eq!(offsets.len(), 2, "{effect:?}");
        assert_eq!(offsets[0].extras().mask.is_some(), masked, "{effect:?}");
    }
}

/// A compound path in a clip group gives one offset, and a compound path that clips gives none.
#[test]
fn a_clipping_compound_path_is_not_offset_with_its_group() {
    let mut s = session();
    let compound = |s: &mut Session, at: f64, w: f64| {
        let ids = [square(s, at, w), square(s, at + w / 4.0, w / 2.0)];
        made(s, "object.compoundPath.make", &ids)
    };
    let art = compound(&mut s, 40.0, 20.0);
    let mask = compound(&mut s, 20.0, 60.0);
    let group = made(&mut s, "object.clippingMask.make", &[art, mask]);
    // Zero gives a copy of each path, in the group as any other offset.
    for by in [2.0, 0.0] {
        let new = offset(&mut s, &[group], by);
        assert_eq!(members(&s, group), [mask, art, new[0]], "offset {by}");
        assert_eq!(new.len(), 1, "offset {by}");
        assert!(matches!(node(&s, new[0]).kind, NodeKind::Compound { .. }), "offset {by}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// Another member would change the region a clipping group clips to, so its offsets go above it.
#[test]
fn a_selected_clipping_group_keeps_its_members() {
    let mut s = session();
    let shapes = [square(&mut s, 30.0, 30.0), square(&mut s, 40.0, 30.0)];
    let mask = made(&mut s, "object.group", &shapes);
    let art = square(&mut s, 0.0, 100.0);
    select(&mut s, &[mask]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let group = made(&mut s, "object.clippingMask.make", &[art, mask]);
    change(&mut s, mask, |n| n.opacity = 0.5);
    // A group in an imported file can clip without the mark of a clipping path.
    for marked in [true, false] {
        change(&mut s, mask, |n| n.set_clipping_path(marked));
        let new = offset(&mut s, &[mask], -5.0);
        assert_eq!(members(&s, mask), shapes, "marked {marked}");
        assert_eq!(members(&s, group), [mask, new[0], art], "marked {marked}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// Turning Knockout Group off leaves a plain group, whose offsets go in one group above it.
#[test]
fn a_group_with_knockout_off_is_a_plain_group() {
    let mut s = session();
    let paths = [square(&mut s, 10.0, 10.0), square(&mut s, 40.0, 10.0)];
    let group = made(&mut s, "object.group", &paths);
    change(&mut s, group, |g| g.knockout = Knockout::Off);
    let new = offset(&mut s, &[group], 2.0);
    assert_eq!(top(&s), [group, new[0]]);
    s.execute("edit.undo", &json!({})).unwrap();
    change(&mut s, group, |g| g.knockout = Knockout::On);
    let new = offset(&mut s, &[group], 2.0);
    assert_eq!(members(&s, group), [paths[0], new[0], paths[1], new[1]]);
}

/// In a group that knocks out, the offset of a path whose opacity defines its knockout shape has its
/// knockout shape defined that way too, and the offset of another path does not.
#[test]
fn an_offset_keeps_the_knockout_shape_of_its_path() {
    let mut s = session();
    let paths = [square(&mut s, 10.0, 10.0), square(&mut s, 40.0, 10.0)];
    change(&mut s, paths[0], |n| (n.opacity, n.knockout_shape) = (0.5, true));
    let group = made(&mut s, "object.group", &paths);
    change(&mut s, group, |g| g.knockout = Knockout::On);
    let new = offset(&mut s, &[group], 2.0);
    assert_eq!(members(&s, group), [paths[0], new[0], paths[1], new[1]]);
    assert_eq!((node(&s, new[0]).opacity, node(&s, new[0]).knockout_shape), (0.5, true));
    assert!(!node(&s, new[1]).knockout_shape);
}

/// A Pathfinder effect does not change what a clip group draws, so the offsets go inside it, as
/// they do in a group that has its Pathfinder effect hidden and is see-through.
#[test]
fn a_pathfinder_effect_that_draws_nothing_leaves_the_offsets_inside() {
    let mut s = session();
    let [art, mask, group] = clipped(&mut s);
    let effect = |visible| Effect { id: "pathfinder.add".into(), params: json!({}), visible };
    change(&mut s, group, |g| g.appearance.effects.push(effect(true)));
    let new = offset(&mut s, &[group], 20.0);
    assert_eq!(members(&s, group), [mask, art, new[0]]);
    assert_eq!(render(&s).pixel(25, 50)[3], 0, "the offset is clipped");

    let paths = [square(&mut s, 0.0, 5.0), square(&mut s, 10.0, 5.0)];
    let hidden = made(&mut s, "object.group", &paths);
    change(&mut s, hidden, |g| {
        g.opacity = 0.5;
        g.appearance.effects.push(effect(false));
    });
    let new = offset(&mut s, &[hidden], 1.0);
    assert_eq!(members(&s, hidden), [paths[0], new[0], paths[1], new[1]]);
}

/// The source shapes of a Shaper Group are not drawn and get no offset.
#[test]
fn the_sources_of_a_shaper_group_get_no_offset() {
    let mut s = session();
    let sources = [square(&mut s, 30.0, 20.0), square(&mut s, 40.0, 20.0)];
    select(&mut s, &sources);
    let shaper = id_of(&s.execute("shaper.scribble", &json!({"points": [[35, 35], [45, 45]]})).unwrap());
    let unseen = |s: &Session, id| node(s, id).children().unwrap().iter().filter(|c| c.opacity == 0.0).count();
    assert_eq!(unseen(&s, shaper), 1, "the group of source shapes");
    let new = offset(&mut s, &[shaper], 2.0);
    assert_eq!(top(&s), [shaper, new[0]]);
    assert_eq!(unseen(&s, new[0]), 0);
}

/// A see-through compound shape in a plain group gets its offsets beside it, as see-through.
#[test]
fn a_see_through_compound_shape_in_a_plain_group_has_see_through_offsets() {
    let mut s = session();
    let paths = [square(&mut s, 35.0, 20.0), square(&mut s, 45.0, 20.0)];
    let shape = made(&mut s, "object.compoundShape.make", &paths);
    change(&mut s, shape, |n| n.opacity = 0.5);
    let beside = square(&mut s, 0.0, 10.0);
    let group = made(&mut s, "object.group", &[shape, beside]);
    let new = offset(&mut s, &[group], 2.0);
    assert_eq!(members(&s, group), [shape, new[0], beside, new[1]]);
    assert_eq!(node(&s, new[0]).opacity, 0.5);
}

/// A compound shape made of see-through paths takes their opacity, which applies once to its
/// offsets: with an offset of 0 they look as the shape does.
#[test]
fn the_opacity_of_a_compound_shape_applies_once_to_its_offsets() {
    let mut s = session();
    let paths = [square(&mut s, 30.0, 20.0), square(&mut s, 60.0, 20.0)];
    for id in paths {
        change(&mut s, id, |n| n.opacity = 0.5);
    }
    let shape = made(&mut s, "object.compoundShape.make", &paths);
    let before = render(&s);
    offset(&mut s, &[shape], 0.0);
    change(&mut s, shape, |n| n.visible = false);
    assert_eq!(render(&s).pixel(40, 40), before.pixel(40, 40));
}

/// A Pathfinder operation takes the paths of a see-through group in it without that group's
/// opacity, and so are their offsets drawn.
#[test]
fn offsets_of_a_pathfinder_group_leave_out_the_looks_of_groups_in_it() {
    let mut s = session();
    let paths = [square(&mut s, 30.0, 20.0), square(&mut s, 40.0, 20.0)];
    let inner = made(&mut s, "object.group", &paths);
    let beside = square(&mut s, 50.0, 20.0);
    let outer = made(&mut s, "object.group", &[inner, beside]);
    change(&mut s, inner, |g| g.opacity = 0.5);
    change(&mut s, outer, |g| {
        g.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
    });
    let new = offset(&mut s, &[outer], 2.0);
    let offsets = node(&s, new[0]).children().unwrap();
    assert_eq!(offsets.len(), 3);
    assert_eq!(offsets.iter().filter(|c| c.opacity < 1.0 || c.children().is_some()).count(), 0);
}

/// A Pathfinder operation draws the art of a symbol instance with the opacity and blend mode of its
/// group and of the groups in it, and so are its offsets drawn: those of the Pathfinder group, of the
/// art and of a group in the art.
#[test]
fn offsets_of_symbol_art_in_a_pathfinder_group_keep_its_opacity() {
    let mut s = session();
    let paths = [30.0, 35.0, 38.0, 40.0, 50.0].map(|at| square(&mut s, at, 20.0));
    let deepest = made(&mut s, "object.group", &paths[..2]);
    let nested = made(&mut s, "object.group", &[deepest, paths[2]]);
    let art = made(&mut s, "object.group", &[nested, paths[3]]);
    let outer = made(&mut s, "object.group", &[art, paths[4]]);
    change(&mut s, deepest, |g| g.opacity = 0.5);
    change(&mut s, nested, |g| g.opacity = 0.5);
    change(&mut s, art, |g| {
        (g.opacity, g.blend) = (0.5, BlendMode::Multiply);
        g.extras_mut().instance_art = true;
    });
    change(&mut s, outer, |g| {
        g.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
    });
    let looks = |s: &Session, id: NodeId| -> Vec<_> { node(s, id).children().unwrap().iter().map(|c| (c.opacity, c.blend)).collect() };
    let multiply = |opacity: f32| (opacity, BlendMode::Multiply);
    let of_art = [multiply(0.125), multiply(0.125), multiply(0.25), multiply(0.5)];

    let new = offset(&mut s, &[outer], 2.0);
    let mut of_outer = of_art.to_vec();
    of_outer.push((1.0, BlendMode::Normal));
    assert_eq!(looks(&s, new[0]), of_outer, "the Pathfinder group");

    // The Pathfinder operation leaves out the look of the new group, which is not marked.
    let new = offset(&mut s, &[art], 2.0);
    assert_eq!(looks(&s, new[0]), of_art, "the art");
    assert_eq!(node(&s, new[0]).opacity, 1.0, "the art's opacity applies once");

    // In the art, the operation gives the look of the new group and of the art to the new paths.
    let new = offset(&mut s, &[nested], 2.0);
    assert_eq!(node(&s, new[0]).opacity, 0.5, "a group in the art");
    let half = (0.5, BlendMode::Normal);
    assert_eq!(looks(&s, new[0]), [half, half, (1.0, BlendMode::Normal)], "the paths of a group in the art");

    // An art group of full opacity still counts the opacity of the groups in it.
    change(&mut s, art, |g| (g.opacity, g.blend) = (1.0, BlendMode::Normal));
    let new = offset(&mut s, &[outer], 2.0);
    assert_eq!(looks(&s, new[0])[0], (0.25, BlendMode::Normal), "art of full opacity");
}

/// A Pathfinder operation in the art of a symbol instance takes the paths of a see-through group
/// without its opacity, unless another operation takes the paths of the art. A Transform effect on
/// the art makes the operation in it run first, on its own. The offsets of each group are drawn the
/// same way.
#[test]
fn offsets_of_a_pathfinder_group_in_symbol_art_follow_the_operation_around_the_art() {
    let opacities = |s: &Session, id: NodeId| -> Vec<f32> { node(s, id).children().unwrap().iter().map(|c| c.opacity).collect() };
    for (around, moved) in [(true, false), (true, true), (false, false)] {
        let mut s = session();
        let paths = [30.0, 35.0, 38.0, 40.0, 45.0, 50.0].map(|at| square(&mut s, at, 20.0));
        let see_through = made(&mut s, "object.group", &paths[..2]);
        let nested = made(&mut s, "object.group", &[see_through, paths[2]]);
        let inner = made(&mut s, "object.group", &[nested, paths[3]]);
        let art = made(&mut s, "object.group", &[inner, paths[4]]);
        let outer = made(&mut s, "object.group", &[art, paths[5]]);
        change(&mut s, see_through, |g| g.opacity = 0.5);
        change(&mut s, art, |g| g.extras_mut().instance_art = true);
        let add = Effect { id: "pathfinder.add".into(), params: json!({}), visible: true };
        change(&mut s, inner, |g| g.appearance.effects.push(add.clone()));
        if moved {
            let step = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
            change(&mut s, art, |g| g.appearance.effects.push(step));
        }
        let seen = if around && !moved { 0.5 } else { 1.0 };
        let case = format!("with an operation around the art: {around}, with the art moved: {moved}");
        if around {
            change(&mut s, outer, |g| g.appearance.effects.push(add));
            let new = offset(&mut s, &[outer], 2.0);
            assert_eq!(opacities(&s, new[0]), [seen, seen, 1.0, 1.0, 1.0, 1.0], "the operation around the art, {case}");
        }
        let new = offset(&mut s, &[inner], 2.0);
        assert_eq!(opacities(&s, new[0]), [seen, seen, 1.0, 1.0], "the operation in the art, {case}");
        let new = offset(&mut s, &[nested], 2.0);
        assert_eq!(opacities(&s, new[0]), [seen, seen, 1.0], "a group in it, {case}");
    }
}

/// The operation around the art of a symbol instance gives the paths in the art the looks of their
/// groups before a Transform effect on a group in the art runs, so the operation in that group takes
/// see-through paths. The offsets are drawn the same way.
#[test]
fn offsets_in_a_moved_group_of_symbol_art_keep_the_looks_the_operation_around_the_art_gives() {
    let opacities = |s: &Session, id: NodeId| -> Vec<f32> { node(s, id).children().unwrap().iter().map(|c| c.opacity).collect() };
    let mut s = session();
    let paths = [30.0, 35.0, 38.0, 40.0, 45.0, 50.0].map(|at| square(&mut s, at, 20.0));
    let see_through = made(&mut s, "object.group", &paths[..2]);
    let inner = made(&mut s, "object.group", &[see_through, paths[2]]);
    let moved = made(&mut s, "object.group", &[inner, paths[3]]);
    let art = made(&mut s, "object.group", &[moved, paths[4]]);
    let outer = made(&mut s, "object.group", &[art, paths[5]]);
    change(&mut s, see_through, |g| g.opacity = 0.5);
    change(&mut s, art, |g| g.extras_mut().instance_art = true);
    for (group, effect, params) in
        [(inner, "pathfinder.add", json!({})), (moved, "distort.transform", json!({"moveH": 5})), (outer, "pathfinder.add", json!({}))]
    {
        change(&mut s, group, |g| g.appearance.effects.push(Effect { id: effect.into(), params, visible: true }));
    }

    let new = offset(&mut s, &[outer], 2.0);
    assert_eq!(opacities(&s, new[0]), [0.5, 0.5, 1.0, 1.0, 1.0, 1.0], "the operation around the art");
    let new = offset(&mut s, &[inner], 2.0);
    assert_eq!(opacities(&s, new[0]), [0.5, 0.5, 1.0], "the operation in the moved group");
}

/// A Pathfinder operation takes the clipping path of a clip group in it as one more path, so the
/// offsets of that clip group, selected by itself, come without a copy of it. A Trap effect only adds
/// to what its members draw, so they keep theirs.
#[test]
fn offsets_of_a_clip_group_in_a_pathfinder_group_have_no_clipping_path() {
    for (effect, clips) in [("pathfinder.add", false), ("pathfinder.trap", true)] {
        let mut s = session();
        let [_, _, group] = clipped(&mut s);
        let beside = square(&mut s, 0.0, 10.0);
        let outer = made(&mut s, "object.group", &[group, beside]);
        change(&mut s, outer, |g| {
            g.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
        });
        let new = offset(&mut s, &[group], 2.0);
        assert_eq!(members(&s, outer), [group, new[0], beside], "{effect}");
        assert_eq!(node(&s, new[0]).clips(), clips, "{effect}");
        assert_eq!(members(&s, new[0]).len(), 1 + usize::from(clips), "{effect}");
    }
}

/// Glyph outlines are paths like others: a see-through group of them takes the offsets inside it.
#[test]
fn a_see_through_group_of_glyph_outlines_takes_its_offsets() {
    let mut s = session();
    let glyphs = [square(&mut s, 30.0, 10.0), square(&mut s, 50.0, 10.0)];
    let group = made(&mut s, "object.group", &glyphs);
    change(&mut s, group, |g| {
        g.opacity = 0.5;
        g.extras_mut().type_outlines = true;
    });
    let new = offset(&mut s, &[group], 2.0);
    assert_eq!(members(&s, group), [glyphs[0], new[0], glyphs[1], new[1]]);
}

/// The clipping path of a clip group in a group with a Trap effect is copied as the region it clips
/// to, with an effect on its fill, and the copy paints nothing.
#[test]
fn the_copied_clipping_path_clips_as_the_original_and_paints_nothing() {
    let mut s = session();
    let [_, mask, group] = clipped(&mut s);
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [mask.0]})).unwrap();
    s.execute("effect.apply", &json!({"ids": [mask.0], "effect": "path.offsetPath", "params": {"offset": 5}, "item": 0})).unwrap();
    let beside = square(&mut s, 0.0, 10.0);
    let outer = made(&mut s, "object.group", &[group, beside]);
    change(&mut s, outer, |g| {
        g.appearance.effects.push(Effect { id: "pathfinder.trap".into(), params: json!({}), visible: true });
    });
    let new = offset(&mut s, &[outer], 20.0);
    assert_eq!(members(&s, outer), [group, beside]);
    let inner = members(&s, new[0])[0];
    assert!(node(&s, inner).clips());
    let region = |id: NodeId| {
        let clip = &node(&s, id).children().unwrap()[0];
        let (path, _) = vectorcraft_render::effects::clip_outline(clip).unwrap();
        craft_geom::Shape::bounding_box(&path)
    };
    let (own, copy) = (region(group), region(inner));
    assert!((own.x0 - copy.x0).abs() < 0.1 && (own.x1 - copy.x1).abs() < 0.1, "{own:?} {copy:?}");
    assert!(own.width() > 45.0, "the effect on the fill enlarges the region: {own:?}");
    assert!(!vectorcraft_render::effects::clip_paints(&node(&s, inner).children().unwrap()[0]));
}

/// A group with knockout off, in a group with it on, gets a group of offsets with it off too, so
/// that they do not knock each other out.
#[test]
fn a_group_of_offsets_keeps_the_knockout_of_its_original() {
    let mut s = session();
    let paths = [square(&mut s, 35.0, 20.0), square(&mut s, 45.0, 20.0)];
    let inner = made(&mut s, "object.group", &paths);
    let beside = square(&mut s, 0.0, 10.0);
    let outer = made(&mut s, "object.group", &[inner, beside]);
    change(&mut s, inner, |g| g.knockout = Knockout::Off);
    change(&mut s, outer, |g| g.knockout = Knockout::On);
    let new = offset(&mut s, &[outer], 2.0);
    assert_eq!(members(&s, outer), [inner, new[0], beside, new[1]]);
    assert_eq!(node(&s, new[0]).knockout, Knockout::Off);
}

/// A group with knockout off keeps a group of its own when another plain group is between it and
/// the group that knocks out.
#[test]
fn knockout_off_deeper_in_a_plain_group_is_kept() {
    let mut s = session();
    let paths = [square(&mut s, 35.0, 20.0), square(&mut s, 45.0, 20.0)];
    let off = made(&mut s, "object.group", &paths);
    let beside = square(&mut s, 0.0, 10.0);
    let plain = made(&mut s, "object.group", &[off, beside]);
    let last = square(&mut s, 80.0, 10.0);
    let outer = made(&mut s, "object.group", &[plain, last]);
    change(&mut s, off, |g| g.knockout = Knockout::Off);
    change(&mut s, outer, |g| g.knockout = Knockout::On);
    let new = offset(&mut s, &[outer], 2.0);
    assert_eq!(members(&s, outer), [plain, new[0], last, new[1]]);
    let kept = members(&s, new[0]);
    assert_eq!(kept.len(), 2, "the group with knockout off and the path beside it");
    assert_eq!(node(&s, kept[0]).knockout, Knockout::Off);
    assert_eq!(members(&s, kept[0]).len(), 2);
}

/// A hidden path in a plain group in a clip group gets no offset either.
#[test]
fn a_hidden_path_deeper_in_a_clip_group_gets_no_offset() {
    let mut s = session();
    let inner = [square(&mut s, 40.0, 10.0), square(&mut s, 50.0, 10.0)];
    let pair = made(&mut s, "object.group", &inner);
    let mask = square(&mut s, 30.0, 40.0);
    let group = made(&mut s, "object.clippingMask.make", &[pair, mask]);
    change(&mut s, inner[1], |n| n.visible = false);
    let new = offset(&mut s, &[group], 2.0);
    assert_eq!(members(&s, new[0]).len(), 1);
    s.execute("edit.undo", &json!({})).unwrap();
    change(&mut s, inner[0], |n| n.visible = false);
    select(&mut s, &[group]);
    assert!(s.execute("object.path.offsetPath", &json!({"offset": 2})).is_err());
}

/// Hidden and locked members of a clip group get no offset, which would be hidden or locked too
/// inside a group of theirs. With no other path, the command is disabled.
#[test]
fn hidden_and_locked_members_of_a_clip_group_get_no_offset() {
    let mut s = session();
    let (shown, hidden, locked) = (square(&mut s, 40.0, 10.0), square(&mut s, 45.0, 10.0), square(&mut s, 50.0, 10.0));
    let mask = square(&mut s, 30.0, 40.0);
    let group = made(&mut s, "object.clippingMask.make", &[shown, hidden, locked, mask]);
    change(&mut s, hidden, |n| n.visible = false);
    change(&mut s, locked, |n| n.locked = true);
    let new = offset(&mut s, &[group], 2.0);
    assert_eq!(members(&s, group), [mask, shown, new[0], hidden, locked]);

    s.execute("edit.undo", &json!({})).unwrap();
    change(&mut s, shown, |n| n.visible = false);
    select(&mut s, &[group]);
    let undo = history(&s).0;
    let e = s.execute("object.path.offsetPath", &json!({"offset": 2})).unwrap_err();
    assert!(matches!(e, EngineError::Disabled(..)), "{e}");
    assert_eq!(history(&s).0, undo);
}

/// A locked member of a compound shape, also one in a group in it, is part of the shape, so it gets
/// an offset with the others. A hidden one is not.
#[test]
fn locked_members_of_a_compound_shape_get_offsets() {
    let mut s = session();
    let deeper = [square(&mut s, 30.0, 20.0), square(&mut s, 40.0, 20.0)];
    let inner = made(&mut s, "object.group", &deeper);
    let (locked, hidden) = (square(&mut s, 50.0, 20.0), square(&mut s, 60.0, 20.0));
    let shape = made(&mut s, "object.compoundShape.make", &[inner, locked, hidden]);
    for id in [deeper[0], locked] {
        change(&mut s, id, |n| n.locked = true);
    }
    change(&mut s, hidden, |n| n.visible = false);
    let new = offset(&mut s, &[shape], 2.0);
    assert_eq!(top(&s), [shape, new[0]]);
    assert_eq!(members(&s, new[0]).len(), 3);

    // With no other member, the command still has a path to work on.
    s.execute("edit.undo", &json!({})).unwrap();
    change(&mut s, deeper[1], |n| n.visible = false);
    let new = offset(&mut s, &[shape], 2.0);
    assert_eq!(members(&s, new[0]).len(), 2);

    // The group in it, selected by itself, keeps its members as well.
    s.execute("edit.undo", &json!({})).unwrap();
    change(&mut s, inner, |n| n.opacity = 0.5);
    let new = offset(&mut s, &[inner], 2.0);
    assert_eq!(members(&s, inner), deeper);
    assert_eq!(members(&s, new[0]).len(), 1);
}

/// The members of a compound shape and of a group with a Pathfinder effect stay as they are, since
/// another member would change the shape: their offsets go in a group above it, inside the clip
/// group around it, with its opacity, blending mode and opacity mask.
#[test]
fn a_compound_shape_in_a_clip_group_keeps_its_members() {
    for live_effect in [false, true] {
        let mut s = session();
        let paths = [square(&mut s, 35.0, 20.0), square(&mut s, 45.0, 20.0)];
        let shape = made(&mut s, if live_effect { "object.group" } else { "object.compoundShape.make" }, &paths);
        let mut art = node(&s, paths[0]).clone();
        art.id = NodeId(9_000);
        change(&mut s, shape, |n| {
            (n.opacity, n.blend) = (0.5, BlendMode::Multiply);
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            if live_effect {
                n.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
            }
        });
        let mask = square(&mut s, 30.0, 40.0);
        let group = made(&mut s, "object.clippingMask.make", &[shape, mask]);

        let new = offset(&mut s, &[group], 2.0);
        assert_eq!(members(&s, shape), paths, "live effect {live_effect}");
        assert_eq!(members(&s, group), [mask, shape, new[0]], "live effect {live_effect}");
        let offsets = node(&s, new[0]);
        assert_eq!((offsets.opacity, offsets.blend), (0.5, BlendMode::Multiply));
        assert_eq!(offsets.children().unwrap().len(), 2);
        let own = |n: &Node| n.extras().mask.as_ref().unwrap().art.id;
        assert_ne!(own(offsets), own(node(&s, shape)), "the opacity mask's art is a copy with an id of its own");
    }
}
