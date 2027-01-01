//! Release All Containers: every level taken apart as one undo step, the kinds asked for only,
//! the selection, the document and named objects, clipping layers, what stays whole, and refusals.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, LiveShape, Node, NodeId, NodeKind};

use crate::Session;

include!("../../../../../../engine/src/tests/support/cmd/addons/cleanup/release/tests.rs");

const C: &str = "addon.cleanup.releaseAll";

fn selected(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.objects.to_vec()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The objects directly in layer `k`.
fn layer(s: &Session, k: usize) -> Vec<NodeId> {
    s.doc().unwrap().doc.layers[k].children().unwrap().iter().map(|n| n.id).collect()
}

fn compound(s: &mut Session, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap())
}

/// A clipping group of `ids`, the last of them the clipping path.
fn clip_group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    select(s, ids);
    id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap())
}

#[test]
fn releasing_separated_paint_keeps_it_out_of_clipping_bounds() {
    for name_paint in [false, true] {
        let mut s = session();
        let contents = rect(&mut s, 10.0, 10.0);
        let mask = rect(&mut s, 15.0, 15.0);
        let clip = clip_group(&mut s, &[contents, mask]);
        let paint = [rect(&mut s, 0.0, 0.0), rect(&mut s, 30.0, 30.0)];
        let group = group(&mut s, &paint);
        let holder = s.doc().unwrap().doc.layers[0].id;
        change(&mut s, holder, |n| {
            n.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip, paint: vec![group, group, paint[0]] }));
        });

        let root = if name_paint { group } else { holder };
        s.execute(C, &json!({"ids": [root.0], "groups": true, "clipGroups": false, "compoundPaths": false})).unwrap();
        let holder = node(&s, holder).unwrap();
        let bounds = holder.clip_paint_bounds().unwrap();
        assert_eq!(bounds.clip, clip);
        assert_eq!(bounds.paint, paint);
    }
}

/// Separated clipping paint in a group nested in another one stays out of the layer's effect bounds,
/// whichever of the two is released.
#[test]
fn releasing_nested_separated_paint_keeps_it_out_of_clipping_bounds() {
    for release_outer in [false, true] {
        let mut s = session();
        let contents = rect(&mut s, 10.0, 10.0);
        let mask = rect(&mut s, 15.0, 15.0);
        let clip = clip_group(&mut s, &[contents, mask]);
        let paint = [rect(&mut s, 0.0, 0.0), rect(&mut s, 30.0, 30.0)];
        let inner = group(&mut s, &paint);
        let other = rect(&mut s, 60.0, 60.0);
        let outer = group(&mut s, &[inner, other]);
        let holder = s.doc().unwrap().doc.layers[0].id;
        change(&mut s, holder, |n| {
            n.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip, paint: vec![inner] }));
        });

        let root = if release_outer { outer } else { inner };
        s.execute(C, &json!({"ids": [root.0], "groups": true, "clipGroups": false, "compoundPaths": false})).unwrap();
        assert!(node(&s, inner).is_none());
        assert_eq!(node(&s, holder).unwrap().clip_paint_bounds().unwrap().paint, paint, "outer {release_outer}");
    }
}

/// A layer that keeps the paint of `paint`, one object, out of its effect bounds, beside the clip group it
/// goes with. With `nested`, `paint` is in a group with another object. → the layer.
fn paint_holder(s: &mut Session, paint: NodeId, nested: bool) -> NodeId {
    let contents = rect(s, 10.0, 10.0);
    let mask = rect(s, 15.0, 15.0);
    let clip = clip_group(s, &[contents, mask]);
    if nested {
        let other = rect(s, 60.0, 60.0);
        group(s, &[paint, other]);
    }
    let holder = s.doc().unwrap().doc.layers[0].id;
    change(s, holder, |n| {
        n.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip, paint: vec![paint] }));
    });
    holder
}

/// Object › Ungroup and Release Clipping Mask of separated clipping paint, directly in the layer that keeps
/// it out of its effect bounds or in a group there, keep the objects they leave out of those bounds.
#[test]
fn ungroup_and_clip_release_keep_separated_paint_out_of_clipping_bounds() {
    for nested in [false, true] {
        for clips in [false, true] {
            let mut s = session();
            let members = [rect(&mut s, 0.0, 0.0), rect(&mut s, 5.0, 5.0)];
            let paint = if clips { clip_group(&mut s, &members) } else { group(&mut s, &members) };
            let holder = paint_holder(&mut s, paint, nested);
            select(&mut s, &[paint]);
            s.execute(if clips { "object.clippingMask.release" } else { "object.ungroup" }, &json!({})).unwrap();
            assert!(node(&s, paint).is_none());
            let mut kept_out = node(&s, holder).unwrap().clip_paint_bounds().unwrap().paint.clone();
            kept_out.sort_unstable();
            assert_eq!(kept_out, members, "nested {nested} clips {clips}");
        }
    }
}

/// Whether `holder` keeps `id` out of its effect bounds.
fn keeps_out(s: &Session, holder: NodeId, id: NodeId) -> bool {
    node(s, holder).unwrap().clip_paint_bounds().unwrap().excludes_node(&node(s, id).unwrap())
}

/// Release to Layers of a group of separated clipping paint keeps the new layers out of the effect bounds
/// of the layer that holds it, whether that layer lists the group, a group around it or its members.
#[test]
fn released_layers_of_separated_paint_stay_out_of_clipping_bounds() {
    for listed in ["group", "around", "members"] {
        for build in [false, true] {
            let mut s = session();
            let members = [rect(&mut s, 0.0, 0.0), rect(&mut s, 5.0, 5.0)];
            let released = group(&mut s, &members);
            let paint = match listed {
                "group" => vec![released],
                "around" => {
                    let other = rect(&mut s, 40.0, 40.0);
                    vec![group(&mut s, &[released, other])]
                }
                _ => members.to_vec(),
            };
            let holder = paint_holder(&mut s, paint[0], false);
            change(&mut s, holder, |n| {
                n.extras_mut().clip_paint_bounds.as_mut().unwrap().paint.clone_from(&paint);
            });
            assert!(listed == "around" || keeps_out(&s, holder, released), "{listed}");
            let r = s.execute("layer.releaseToLayers", &json!({"id": released.0, "build": build})).unwrap();
            let new: Vec<NodeId> = r["ids"].as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect();
            let out: Vec<bool> = new.iter().map(|l| keeps_out(&s, holder, *l)).collect();
            assert_eq!(out, [true, true], "{listed} build {build}");
            // A layer of listed members needs no entry of its own, and the only object of a layer is listed in its
            // place. The lower layer of Build holds a copy.
            let lower = node(&s, new[0]).unwrap().children().unwrap()[0].id;
            let kept_out = match (listed, build) {
                ("group", false) => members.to_vec(),
                ("group", true) => vec![lower, new[1]],
                ("around", false) => vec![paint[0], members[0], members[1]],
                ("around", true) => vec![paint[0], lower, new[1]],
                (_, false) => members.to_vec(),
                (_, true) => vec![members[0], members[1], lower],
            };
            assert_eq!(node(&s, holder).unwrap().clip_paint_bounds().unwrap().paint, kept_out, "{listed} build {build}");
            // Ordinary art that enters the lower layer counts, also beside the paint.
            let other = std::sync::Arc::new(Node::group(NodeId(9_000), vec![]));
            change(&mut s, new[0], |n| n.children_mut().unwrap().push(other));
            assert!(!keeps_out(&s, holder, new[0]), "{listed} build {build}");
        }
    }
}

/// Outline Stroke of separated clipping paint in a group or sublayer, which puts a new object in its place,
/// keeps it out of the effect bounds of the layer around it that lists it.
#[test]
fn outlined_separated_paint_stays_out_of_clipping_bounds() {
    for sublayer in [false, true] {
        let mut s = session();
        let paint = rect(&mut s, 0.0, 0.0);
        let parent = group(&mut s, &[paint]);
        let holder = paint_holder(&mut s, paint, false);
        let parent = if sublayer {
            let r = s.execute("layer.releaseToLayers", &json!({"id": parent.0})).unwrap();
            NodeId(r["ids"][0].as_u64().unwrap())
        } else {
            parent
        };
        assert!(keeps_out(&s, holder, parent));
        select(&mut s, &[paint]);
        s.execute("object.path.outlineStroke", &json!({})).unwrap();
        let outlined: Vec<NodeId> = node(&s, parent).unwrap().children().unwrap().iter().map(|c| c.id).collect();
        assert_ne!(outlined, [paint], "the paint has a new id");
        assert_eq!(node(&s, holder).unwrap().clip_paint_bounds().unwrap().paint, outlined, "sublayer {sublayer}");
        assert!(keeps_out(&s, holder, parent), "sublayer {sublayer}");
    }
}

/// Collect in New Layer of separated clipping paint keeps the new sublayer out of the effect bounds of the
/// layer that holds it. With other art in it, the sublayer counts. A ruler guide in it is not art.
#[test]
fn a_layer_of_collected_separated_paint_stays_out_of_clipping_bounds() {
    for with_art in [false, true] {
        let mut s = session();
        let (paint, art) = (rect(&mut s, 0.0, 0.0), rect(&mut s, 80.0, 80.0));
        let holder = paint_holder(&mut s, paint, false);
        let ids = if with_art { vec![paint.0, art.0] } else { vec![paint.0] };
        let new = id_of(&s.execute("layer.collectInNew", &json!({ "ids": ids })).unwrap());
        assert_eq!(keeps_out(&s, holder, new), !with_art, "with art {with_art}");
        s.execute("guide.add", &json!({"layer": new.0, "vertical": true, "pos": 20})).unwrap();
        assert!(node(&s, new).unwrap().holds_ruler_guides());
        assert_eq!(keeps_out(&s, holder, new), !with_art, "with art {with_art} and a guide");
    }
}

fn counts(r: &Value) -> (u64, u64, u64) {
    (r["groups"].as_u64().unwrap(), r["clipGroups"].as_u64().unwrap(), r["compoundPaths"].as_u64().unwrap())
}

fn plain(s: &Session, id: NodeId) -> bool {
    matches!(node(s, id).unwrap().kind, NodeKind::Path { clipping: false, ref path, .. } if path.subpaths.len() == 1)
}

fn red() -> Appearance {
    Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 1.0)
}

#[test]
fn release_all_takes_apart_every_level_as_one_step() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let p = rect(&mut s, 70.0, 10.0);
    let q = rect(&mut s, 75.0, 15.0);
    let holes = compound(&mut s, &[p, q]);
    change(&mut s, holes, |n| n.appearance = red().into());
    let inner = group(&mut s, &[b, holes]);
    change(&mut s, inner, |n| n.opacity = 0.5);
    let clipped = rect(&mut s, 110.0, 10.0);
    let clip = rect(&mut s, 105.0, 5.0);
    let masked = clip_group(&mut s, &[clipped, clip]);
    let outer = group(&mut s, &[a, inner, masked]);
    select(&mut s, &[outer]);
    let steps = undo_steps(&s);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!(counts(&r), (2, 1, 1), "{r}");
    assert_eq!(r["scope"], "selection");
    assert_eq!(undo_steps(&s), steps + 1, "one undo step");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Release All Containers");
    assert_eq!(layer(&s, 0), [a, b, p, q, clipped, clip], "only paths are left, in their stacking order");
    assert!([a, b, p, q, clip, clipped].iter().all(|id| plain(&s, *id)), "the clipping path is a plain path");
    assert!(node(&s, outer).is_none() && node(&s, inner).is_none() && node(&s, holes).is_none() && node(&s, masked).is_none());
    assert_eq!((node(&s, b).unwrap().opacity, node(&s, p).unwrap().opacity), (0.5, 0.5), "members keep their groups' opacity");
    assert_eq!(*node(&s, q).unwrap().appearance, red(), "a compound path's paths take its paint");
    assert_eq!(selected(&s), [a, b, p, q, clipped, clip], "what the selected group left is selected");
    assert_eq!(r["ids"], json!([a.0, b.0, p.0, q.0, clipped.0, clip.0]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(layer(&s, 0), [outer]);
}

#[test]
fn release_all_takes_only_the_kinds_asked_for() {
    let mut s = session();
    let p = rect(&mut s, 10.0, 10.0);
    let q = rect(&mut s, 15.0, 15.0);
    let holes = compound(&mut s, &[p, q]);
    let clipped = rect(&mut s, 110.0, 10.0);
    let e = rect(&mut s, 105.0, 5.0);
    let f = rect(&mut s, 108.0, 8.0);
    let clip = compound(&mut s, &[e, f]);
    let masked = clip_group(&mut s, &[clipped, clip]);
    let outer = group(&mut s, &[holes, masked]);
    // Without groups, the group stays and what is inside it is still released, but for the
    // clipping path of the clipping group that stays.
    select(&mut s, &[outer]);
    let r = s.execute(C, &json!({"groups": false, "clipGroups": false})).unwrap();
    assert_eq!(counts(&r), (0, 0, 1), "{r}");
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(p), Some(outer));
    assert!(d.node(holes).is_none() && d.node(clip).is_some() && d.node(masked).is_some());
    assert_eq!(selected(&s), [outer]);
    // Without compound paths, the groups go and the compound path stays.
    let r = s.execute(C, &json!({"compoundPaths": false})).unwrap();
    assert_eq!(counts(&r), (1, 1, 0), "{r}");
    assert_eq!(layer(&s, 0), [p, q, clipped, clip]);
    assert!(matches!(node(&s, clip).unwrap().kind, NodeKind::Compound { .. }));
    // Then only compound paths: the clipping path's paths, unpainted as it was.
    select(&mut s, &[clip]);
    let r = s.execute(C, &json!({"groups": false, "clipGroups": false})).unwrap();
    assert_eq!(counts(&r), (0, 0, 1), "{r}");
    assert_eq!(layer(&s, 0), [p, q, clipped, e, f]);
}

#[test]
fn release_all_splits_paths_of_several_subpaths() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let second = node(&s, b).unwrap().path_data().unwrap().subpaths[0].clone();
    change(&mut s, a, |n| {
        if let NodeKind::Path { path, .. } = &mut n.kind {
            path.subpaths.push(second);
        }
    });
    s.edit("t", |d, _| Ok(d.remove_many(&[b])?)).unwrap();
    select(&mut s, &[a]);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!(counts(&r), (0, 0, 1), "{r}");
    let left = layer(&s, 0);
    assert_eq!(left.len(), 2);
    assert_eq!(left[0], a, "the first subpath keeps the path's id");
    assert!(left.iter().all(|id| plain(&s, *id)));
    assert_eq!(selected(&s), left);
    assert_eq!(node(&s, left[1]).unwrap().appearance, node(&s, a).unwrap().appearance, "each part keeps the path's paint");
}

#[test]
fn release_all_keeps_a_path_of_several_subpaths_with_live_corners_whole() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let plain_path = rect(&mut s, 80.0, 10.0);
    let second = node(&s, b).unwrap().path_data().unwrap().subpaths[0].clone();
    for id in [a, plain_path] {
        let second = second.clone();
        change(&mut s, id, |n| {
            if let NodeKind::Path { path, live, .. } = &mut n.kind {
                path.subpaths.push(second);
                *live = None;
            }
        });
    }
    change(&mut s, a, |n| {
        if let NodeKind::Path { path, live, .. } = &mut n.kind {
            let base = path.clone();
            *live = Some(Box::new(LiveShape::Path { base, radii: vec![4.0], kinds: vec![], radii_relative: false }));
        }
    });
    s.edit("t", |d, _| Ok(d.remove_many(&[b])?)).unwrap();
    select(&mut s, &[a, plain_path]);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!(counts(&r), (0, 0, 1), "only the plain path is split: {r}");
    let kept = node(&s, a).unwrap();
    assert!(matches!(kept.kind, NodeKind::Path { live: Some(_), ref path, .. } if path.subpaths.len() == 2), "Live Corners stay");
    assert_eq!(layer(&s, 0).len(), 3);
}

#[test]
fn release_all_runs_on_the_document_while_nothing_is_selected() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let c = rect(&mut s, 70.0, 10.0);
    let e = rect(&mut s, 100.0, 10.0);
    let plain_group = group(&mut s, &[a]);
    let locked = group(&mut s, &[b]);
    change(&mut s, locked, |n| n.locked = true);
    let hidden = group(&mut s, &[c]);
    change(&mut s, hidden, |n| n.visible = false);
    // A second layer that clips its art by its first path.
    let second = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let mask = rect(&mut s, 0.0, 100.0);
    let art = rect(&mut s, 10.0, 110.0);
    let art_group = group(&mut s, &[art]);
    s.edit("t", |d, _| {
        let layer = d.node_mut(second).unwrap();
        layer.set_clips(true);
        if let Some(NodeKind::Path { clipping, .. }) = layer.children_mut().unwrap().first_mut().map(|c| &mut std::sync::Arc::make_mut(c).kind) {
            *clipping = true;
        }
        Ok(())
    })
    .unwrap();
    select(&mut s, &[]);
    assert!(s.execute(C, &json!({"scope": "selection"})).is_err(), "nothing selected");
    let steps = undo_steps(&s);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!(r["scope"], "document");
    assert_eq!(counts(&r), (2, 1, 0), "{r}");
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(layer(&s, 0), [a, locked, hidden, e], "locked and hidden groups stay whole");
    assert!(node(&s, plain_group).is_none() && node(&s, art_group).is_none());
    let d = &s.doc().unwrap().doc;
    assert!(!d.node(second).unwrap().clips(), "the layer stays and stops clipping");
    assert!(plain(&s, mask), "its clipping path is a plain path");
    assert_eq!(layer(&s, 1), [mask, art]);
    assert!(selected(&s).is_empty(), "nothing was selected");
    // Asked for the document with a selection, the selection keeps what it held.
    let g = group(&mut s, &[e]);
    select(&mut s, &[g]);
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r}");
    assert_eq!(selected(&s), [e]);
}

#[test]
fn release_all_takes_named_locked_and_hidden_containers() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let locked = group(&mut s, &[a]);
    change(&mut s, locked, |n| n.locked = true);
    let hidden = group(&mut s, &[b]);
    change(&mut s, hidden, |n| n.visible = false);
    select(&mut s, &[locked, hidden]);
    let steps = undo_steps(&s);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps), "from the selection, they stay whole");
    let r = s.execute(C, &json!({"ids": [locked.0, hidden.0]})).unwrap();
    assert_eq!(r["scope"], "ids");
    assert_eq!(counts(&r), (2, 0, 0), "{r}");
    assert_eq!(undo_steps(&s), steps + 1);
    let (na, nb) = (node(&s, a).unwrap(), node(&s, b).unwrap());
    assert!(na.locked && na.visible && !nb.visible && !nb.locked, "their objects become locked or hidden as they were");
    assert!(selected(&s).is_empty(), "locked and hidden objects are not selected");
    // On a locked artboard, a named group stays whole.
    let c = rect(&mut s, 10.0, 200.0);
    let on_board = group(&mut s, &[c]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let r = s.execute(C, &json!({"ids": [on_board.0]})).unwrap();
    assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps));
    assert!(node(&s, on_board).is_some());
    // Nor does one inside a named layer.
    let layer_id = s.doc().unwrap().doc.layers[0].id;
    let r = s.execute(C, &json!({"ids": [layer_id.0]})).unwrap();
    assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps));
}

#[test]
fn release_all_leaves_masked_groups_whole_and_changes_nothing_without_a_container() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 15.0, 15.0);
    let held = group(&mut s, &[a, b]);
    let m = rect(&mut s, 0.0, 0.0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [held.0, m.0]})).unwrap();
    let masked = layer(&s, 0)[0];
    assert!(node(&s, masked).unwrap().extras().mask.is_some());
    let c = rect(&mut s, 100.0, 10.0);
    select(&mut s, &[masked, c]);
    let steps = undo_steps(&s);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps), "no step when nothing is released");
    assert_eq!(r["ids"], json!([masked.0, c.0]), "the selection stays");
    assert_eq!(layer(&s, 0), [masked, c]);
    // A compound shape is a group that stays whole too.
    let e = rect(&mut s, 200.0, 10.0);
    let f = rect(&mut s, 210.0, 15.0);
    select(&mut s, &[e, f]);
    s.execute("object.compoundShape.make", &json!({})).unwrap();
    let shape = selected(&s)[0];
    assert!(node(&s, shape).unwrap().is_compound_shape());
    let steps = undo_steps(&s);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps));
    assert!(node(&s, shape).unwrap().is_compound_shape());
}

#[test]
fn release_all_leaves_a_picked_clipping_path_of_a_clipping_group_that_stays() {
    let mut s = session();
    let clipped = rect(&mut s, 10.0, 10.0);
    let e = rect(&mut s, 5.0, 5.0);
    let f = rect(&mut s, 8.0, 8.0);
    let clip = compound(&mut s, &[e, f]);
    let masked = clip_group(&mut s, &[clipped, clip]);
    let steps = undo_steps(&s);
    for p in [json!({"ids": [clip.0]}), json!({"ids": [clip.0], "clipGroups": false})] {
        let r = s.execute(C, &p).unwrap();
        assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps), "{p}");
    }
    select(&mut s, &[clip]);
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(clip), Some(masked));
    assert!(matches!(d.node(clip).unwrap().kind, NodeKind::Compound { .. }));
}

#[test]
fn release_all_keeps_a_directly_named_descendant_of_a_live_object() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let inner = group(&mut s, &[a]);
    let sources = group(&mut s, &[inner]);
    change(&mut s, sources, |n| n.name = Some("Live Paint Sources".into()));
    let live = group(&mut s, &[sources]);
    change(&mut s, live, |n| n.name = Some("Live Paint Group".into()));
    change(&mut s, sources, |n| n.visible = false);
    assert!(vectorcraft_tools::builder::is_live_paint(&node(&s, live).unwrap()));
    let steps = undo_steps(&s);
    for id in [sources, inner] {
        let r = s.execute(C, &json!({"ids": [id.0]})).unwrap();
        assert_eq!((counts(&r), undo_steps(&s)), ((0, 0, 0), steps));
        assert!(vectorcraft_tools::builder::is_live_paint(&node(&s, live).unwrap()));
        assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(sources));
        assert_eq!(s.doc().unwrap().doc.parent_of(a), Some(inner));
    }
}

#[test]
fn release_all_keeps_appearance_effects_and_directly_targeted_descendants() {
    for item in [None, Some(0), Some(1)] {
        let mut s = session();
        let a = rect(&mut s, 10.0, 10.0);
        let b = rect(&mut s, 15.0, 15.0);
        let inner = compound(&mut s, &[a, b]);
        let c = rect(&mut s, 20.0, 20.0);
        select(&mut s, &[inner, c]);
        let applied = s.execute("effect.apply", &json!({"effect": "pathfinder.add"})).unwrap();
        assert_eq!(applied["grouped"], true);
        let live = selected(&s)[0];
        assert!(matches!(node(&s, live).unwrap().kind, NodeKind::Group { clip: false, .. }));
        assert!(!node(&s, live).unwrap().is_compound_shape());
        assert_eq!(node(&s, live).unwrap().appearance.effects[0].id, "pathfinder.add");
        if let Some(item) = item {
            change(&mut s, live, |n| {
                let effects = n.appearance.effects.clone();
                *n.appearance = red();
                *n.appearance.effects_mut(Some(item)).unwrap() = effects;
            });
        }
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        for (target, params) in [
            (live, json!({})),
            (live, json!({"scope": "document"})),
            (live, json!({"ids": [live.0]})),
            (inner, json!({})),
            (inner, json!({"ids": [inner.0]})),
        ] {
            select(&mut s, &[target]);
            let r = s.execute(C, &params).unwrap();
            assert_eq!(counts(&r), (0, 0, 0), "{item:?}: {params}: {r}");
            assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc));
            assert_eq!(selected(&s), [target]);
            assert_eq!(undo_steps(&s), steps);
            assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(live));
            assert_eq!(s.doc().unwrap().doc.parent_of(a), Some(inner));
        }
    }
}

#[test]
fn release_all_keeps_a_layer_mask_over_locked_artboard_artwork() {
    for named in [false, true] {
        let mut s = session();
        let mask = rect(&mut s, 0.0, 0.0);
        let art = rect(&mut s, 10.0, 10.0);
        let outside = rect(&mut s, 500.0, 10.0);
        let g = group(&mut s, &[outside]);
        let layer_id = s.doc().unwrap().doc.layers[0].id;
        change(&mut s, layer_id, |n| n.set_clips(true));
        change(&mut s, mask, |n| {
            if let NodeKind::Path { clipping, .. } = &mut n.kind {
                *clipping = true;
            }
        });
        select(&mut s, &[]);
        s.edit("Lock Artboard", |d, _| {
            d.artboards[0].locked = true;
            Ok(())
        })
        .unwrap();
        let p = if named { json!({"ids": [layer_id.0]}) } else { json!({"scope": "document"}) };
        let r = s.execute(C, &p).unwrap();
        assert_eq!(counts(&r), (1, 0, 0), "{p}: {r}");
        assert!(node(&s, layer_id).unwrap().clips());
        assert!(matches!(node(&s, mask).unwrap().kind, NodeKind::Path { clipping: true, .. }));
        assert_eq!(layer(&s, 0), [mask, art, outside]);
        assert!(node(&s, g).is_none());
    }
}

#[test]
fn release_all_keeps_a_layer_mask_that_alone_overlaps_a_locked_artboard() {
    for named in [false, true] {
        let mut s = session();
        let mask = rect(&mut s, 0.0, 0.0);
        let outside = rect(&mut s, 500.0, 10.0);
        let g = group(&mut s, &[outside]);
        let layer_id = s.doc().unwrap().doc.layers[0].id;
        change(&mut s, layer_id, |n| n.set_clips(true));
        change(&mut s, mask, |n| {
            if let NodeKind::Path { clipping, .. } = &mut n.kind {
                *clipping = true;
            }
        });
        select(&mut s, &[]);
        s.edit("Lock Artboard", |d, _| {
            d.artboards[0].locked = true;
            Ok(())
        })
        .unwrap();
        let original_mask = s.doc().unwrap().doc.node_arc(mask).unwrap().clone();
        let steps = undo_steps(&s);
        let p = if named { json!({"ids": [layer_id.0]}) } else { json!({"scope": "document"}) };
        let r = s.execute(C, &p).unwrap();
        assert_eq!(counts(&r), (1, 0, 0), "{p}: {r}");
        assert_eq!(undo_steps(&s), steps + 1);
        assert!(node(&s, layer_id).unwrap().clips());
        assert!(matches!(node(&s, mask).unwrap().kind, NodeKind::Path { clipping: true, .. }));
        assert!(std::sync::Arc::ptr_eq(&original_mask, s.doc().unwrap().doc.node_arc(mask).unwrap()));
        assert_eq!(layer(&s, 0), [mask, outside]);
        assert!(node(&s, g).is_none());
    }
}

#[test]
fn release_all_keeps_a_clipping_group_whose_clipped_art_overlaps_a_locked_artboard() {
    let mut s = session();
    let art = rect(&mut s, 10.0, 10.0);
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[art, mask]);
    let container = node(&s, g).unwrap();
    assert_eq!(container.children().unwrap().last().unwrap().id, mask);
    assert_eq!(container.clipping_path().unwrap().id, mask);
    assert!(node(&s, mask).unwrap().is_clipping_path());
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (0, 0, 0), "{r}");
    assert_eq!(s.doc().unwrap().doc.parent_of(art), Some(g));
    assert!(node(&s, g).unwrap().clips());
}

#[test]
fn release_all_keeps_a_named_group_in_a_clipping_group_over_a_locked_artboard() {
    let mut s = session();
    let art = rect(&mut s, 10.0, 10.0);
    let other = rect(&mut s, 40.0, 10.0);
    let inner = group(&mut s, &[art, other]);
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[inner, mask]);
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"ids": [inner.0]})).unwrap();
    assert_eq!(counts(&r), (0, 0, 0), "{r}");
    assert_eq!(s.doc().unwrap().doc.parent_of(art), Some(inner));
    assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(g));
}

#[test]
fn release_all_takes_apart_a_named_hidden_clipping_group_with_visible_art() {
    let mut s = session();
    let art = rect(&mut s, 10.0, 10.0);
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[art, mask]);
    change(&mut s, g, |n| n.visible = false);
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"ids": [g.0]})).unwrap();
    assert_eq!(counts(&r), (0, 1, 0), "{r}");
    assert!(node(&s, g).is_none());
    assert!(!node(&s, art).unwrap().visible);
}

#[test]
fn release_all_takes_apart_a_clipping_group_in_a_named_hidden_group() {
    let mut s = session();
    let art = rect(&mut s, 10.0, 10.0);
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[art, mask]);
    let other = rect(&mut s, 40.0, 10.0);
    let outer = group(&mut s, &[g, other]);
    change(&mut s, outer, |n| n.visible = false);
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"ids": [outer.0]})).unwrap();
    assert_eq!(counts(&r), (1, 1, 0), "{r}");
    assert!(node(&s, g).is_none());
}

#[test]
fn release_all_ignores_hidden_clipped_art_over_a_locked_artboard() {
    let mut s = session();
    let hidden = rect(&mut s, 10.0, 10.0);
    let shown = rect(&mut s, 600.0, 10.0);
    let inner = group(&mut s, &[hidden, shown]);
    change(&mut s, hidden, |n| n.visible = false);
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[inner, mask]);
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (1, 1, 0), "{r}");
    assert!(node(&s, g).is_none());
    assert!(!node(&s, hidden).unwrap().visible);
}

#[test]
fn release_all_keeps_a_clipping_group_whose_group_stroke_reaches_a_locked_artboard() {
    let mut s = session();
    let a = rect(&mut s, 600.0, 10.0);
    let b = rect(&mut s, 640.0, 10.0);
    let inner = group(&mut s, &[a, b]);
    change(&mut s, inner, |n| n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 0.0)), 500.0).into());
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[inner, mask]);
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (0, 0, 0), "{r}");
    assert_eq!(s.doc().unwrap().doc.parent_of(inner), Some(g));
}

#[test]
fn release_all_ungroups_off_artboard_groups_in_a_kept_clipping_group() {
    let mut s = session();
    let a = rect(&mut s, 600.0, 10.0);
    let b = rect(&mut s, 640.0, 10.0);
    let inner = group(&mut s, &[a, b]);
    let on = rect(&mut s, 10.0, 10.0);
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[inner, on, mask]);
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"scope": "document", "clipGroups": false})).unwrap();
    assert_eq!(counts(&r), (1, 0, 0), "{r}");
    assert!(node(&s, inner).is_none());
    assert_eq!(s.doc().unwrap().doc.parent_of(a), Some(g));
}

#[test]
fn release_all_takes_apart_pattern_editing_art_over_a_locked_artboard() {
    let mut s = session();
    let art = rect(&mut s, 10.0, 10.0);
    let mask = rect(&mut s, 500.0, 10.0);
    let g = clip_group(&mut s, &[art, mask]);
    select(&mut s, &[]);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        let layer = d.layers[0].id;
        d.pattern_edit = Some(vectorcraft_doc::PatternEdit { pattern: "Checks".into(), layer, original: None });
        Ok(())
    })
    .unwrap();
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (0, 1, 0), "{r}");
    assert!(node(&s, g).is_none());
}

#[test]
fn release_all_keeps_a_group_with_its_own_fill_or_stroke() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let g = group(&mut s, &[a, b]);
    change(&mut s, g, |n| n.appearance = red().into());
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (0, 0, 0), "{r}");
    assert_eq!(s.doc().unwrap().doc.parent_of(a), Some(g));
    assert_eq!(*node(&s, g).unwrap().appearance, red());
}

#[test]
fn release_all_reuses_unchanged_siblings_when_rebuilding_a_layer() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let g = group(&mut s, &[b]);
    let original = s.doc().unwrap().doc.node_arc(a).unwrap().clone();
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (1, 0, 0));
    assert!(node(&s, g).is_none());
    assert!(std::sync::Arc::ptr_eq(&original, s.doc().unwrap().doc.node_arc(a).unwrap()));
}

#[test]
fn release_all_keeps_selection_details_for_untouched_artwork() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let c = rect(&mut s, 70.0, 10.0);
    let g = group(&mut s, &[c]);
    s.execute("guide.add", &json!({"vertical": true, "pos": 150})).unwrap();
    let guide = s.doc().unwrap().doc.ruler_guides()[0].id.unwrap();
    s.select(|_, sel| {
        sel.set([a, b, g]);
        sel.anchors.insert(a, [(0, 0), (0, 2)].into_iter().collect());
        sel.anchors.insert(b, [(0, 0), (0, 1)].into_iter().collect());
        sel.segments.insert(b, [(0, 0)].into_iter().collect());
        sel.guides.push(guide);
        sel.key_anchor = Some((a, (0, 0)));
    })
    .unwrap();
    let before = s.doc().unwrap().selection.clone();
    let r = s.execute(C, &json!({"scope": "document"})).unwrap();
    assert_eq!(counts(&r), (1, 0, 0));
    let after = &s.doc().unwrap().selection;
    assert_eq!(after.objects, [a, b, c]);
    assert_eq!(after.anchors, before.anchors);
    assert_eq!(after.segments, before.segments);
    assert_eq!(after.guides, before.guides);
    assert_eq!(after.key_anchor, before.key_anchor);
    assert!(!after.objects.contains(&g));
    change(&mut s, c, |n| {
        if let NodeKind::Path { path, live, .. } = &mut n.kind {
            path.subpaths.push(path.subpaths[0].clone());
            *live = None;
        }
    });
    s.select(|_, sel| {
        sel.anchors.insert(c, [(0, 0), (0, 1)].into_iter().collect());
        sel.segments.insert(c, [(0, 0)].into_iter().collect());
    })
    .unwrap();
    let r = s.execute(C, &json!({"ids": [c.0]})).unwrap();
    assert_eq!(counts(&r), (0, 0, 1));
    let after = &s.doc().unwrap().selection;
    assert_eq!(after.anchors, before.anchors);
    assert_eq!(after.segments, before.segments);
    assert_eq!(after.guides, before.guides);
}

#[test]
fn release_all_keeps_a_directly_named_blend_key() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let b = rect(&mut s, 40.0, 10.0);
    let key = group(&mut s, &[a, b]);
    let c = rect(&mut s, 100.0, 10.0);
    select(&mut s, &[key, c]);
    let blend = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(key), Some(blend));
    let before = s.doc().unwrap().doc.clone();
    let selection = selected(&s);
    let steps = undo_steps(&s);
    let r = s.execute(C, &json!({"ids": [key.0]})).unwrap();
    assert_eq!(counts(&r), (0, 0, 0));
    assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc));
    assert_eq!(selected(&s), selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn release_all_keeps_a_top_compound_mask_while_releasing_an_ordinary_compound() {
    for clipping_layer in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 10.0, 10.0);
        let b = rect(&mut s, 40.0, 10.0);
        let art = compound(&mut s, &[a, b]);
        let p = rect(&mut s, 5.0, 5.0);
        let q = rect(&mut s, 8.0, 8.0);
        let mask = compound(&mut s, &[p, q]);
        let container = if clipping_layer {
            change(&mut s, mask, |n| n.set_clipping_path(true));
            let id = s.doc().unwrap().doc.layers[0].id;
            change(&mut s, id, |n| n.set_clips(true));
            id
        } else {
            clip_group(&mut s, &[art, mask])
        };
        let before = node(&s, mask).unwrap();
        assert_eq!(node(&s, container).unwrap().children().unwrap().last().unwrap().id, mask);
        assert_eq!(node(&s, container).unwrap().clipping_path().unwrap().id, mask);
        assert!(before.is_clipping_path());
        select(&mut s, &[container]);
        let r = s.execute(C, &json!({"ids": [container.0], "clipGroups": false})).unwrap();
        assert_eq!(counts(&r), (0, 0, 1));
        assert!(node(&s, art).is_none());
        assert_eq!(node(&s, mask).unwrap(), before, "the entire compound mask stays intact");
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.parent_of(a), Some(container));
        assert_eq!(d.parent_of(b), Some(container));
        assert_eq!(d.node(container).unwrap().children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [a, b, mask]);
        if clipping_layer {
            let r = s.execute(C, &json!({"ids": [container.0]})).unwrap();
            assert_eq!(counts(&r), (0, 1, 1));
            assert!(!node(&s, container).unwrap().clips());
            assert!(node(&s, mask).is_none());
            assert!([a, b, p, q].iter().all(|id| !node(&s, *id).unwrap().is_clipping_path()));
        }
    }
}

#[test]
fn release_all_keeps_a_direct_target_inside_a_compound_clipping_mask() {
    for clipping_layer in [false, true] {
        let mut s = session();
        let art = rect(&mut s, 10.0, 10.0);
        let a = rect(&mut s, 5.0, 5.0);
        let b = rect(&mut s, 8.0, 8.0);
        change(&mut s, a, |n| {
            if let NodeKind::Path { path, live, .. } = &mut n.kind {
                path.subpaths.push(path.subpaths[0].clone());
                *live = None;
            }
        });
        let mask = compound(&mut s, &[a, b]);
        let container = if clipping_layer {
            let id = s.doc().unwrap().doc.layers[0].id;
            change(&mut s, id, |n| {
                n.children_mut().unwrap().swap(0, 1);
                n.set_clips(true);
            });
            id
        } else {
            clip_group(&mut s, &[art, mask])
        };
        assert_eq!(node(&s, container).unwrap().clipping_path().map(|c| c.id), Some(mask));
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        for named in [false, true] {
            select(&mut s, &[a]);
            let p = if named { json!({"ids": [a.0]}) } else { json!({"clipGroups": false}) };
            let r = s.execute(C, &p).unwrap();
            assert_eq!(counts(&r), (0, 0, 0), "{p}");
            assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc));
            assert_eq!(selected(&s), [a]);
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn release_all_rejects_null_options_without_editing_artwork() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let g = group(&mut s, &[a]);
    for selection in [vec![], vec![g]] {
        select(&mut s, &selection);
        let before = s.doc().unwrap().doc.clone();
        let steps = undo_steps(&s);
        for key in ["scope", "groups", "clipGroups", "compoundPaths"] {
            let mut p = json!({});
            p[key] = Value::Null;
            let error = s.execute(C, &p).unwrap_err();
            assert!(matches!(error, crate::EngineError::BadParams { ref cmd, .. } if cmd == C), "{p}: {error}");
            assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc));
            assert_eq!(selected(&s), selection);
            assert_eq!(undo_steps(&s), steps);
        }
    }
}

#[test]
fn release_all_rejects_duplicate_ids_before_traversal() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let g = group(&mut s, &[a]);
    let b = rect(&mut s, 50.0, 10.0);
    select(&mut s, &[g]);
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    for ids in [vec![g.0, g.0], vec![b.0, b.0], vec![g.0, a.0, a.0]] {
        let error = s.execute(C, &json!({"ids": ids})).unwrap_err();
        assert!(matches!(error, crate::EngineError::BadParams { ref cmd, ref msg } if cmd == C && msg.contains("duplicate")), "{error}");
        assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc));
        assert_eq!(selected(&s), [g]);
        assert_eq!(undo_steps(&s), steps);
    }
}

#[test]
fn release_all_refuses_bad_params() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0);
    let g = group(&mut s, &[a]);
    select(&mut s, &[g]);
    let steps = undo_steps(&s);
    for bad in [
        json!({"groups": false, "clipGroups": false, "compoundPaths": false}),
        json!({"groups": "yes"}),
        json!({"compoundPaths": 1}),
        json!({"scope": "layer"}),
        json!({"scope": "document", "ids": [g.0]}),
        json!({"ids": [999_999]}),
    ] {
        assert!(s.execute(C, &bad).is_err(), "{bad}");
    }
    assert_eq!(undo_steps(&s), steps);
    assert!(node(&s, g).is_some());
}
