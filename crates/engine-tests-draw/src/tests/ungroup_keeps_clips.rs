//! General › Ungroup Keeps Clipping Masks (`ungroupKeepsClippingMasks`). With it on, Ungroup
//! (`object.ungroup`) leaves selected clip groups whole and selected. Off (the default), Ungroup
//! takes them apart as Release Clipping Mask does. `includeClipGroups` overrides the preference.

use serde_json::{Value, json};

use super::history;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn keep_clips(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "ungroupKeepsClippingMasks", "value": on})).unwrap();
}

fn id(v: Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    id(s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 80, "height": 80})).unwrap())
}

/// A clip group of a rectangle clipped by a smaller one in front of it.
fn clip_group(s: &mut Session, x: f64) -> NodeId {
    let art = rect(s, x);
    let mask = id(s.execute("shape.rectangle", &json!({"x": x + 10.0, "y": 110, "width": 40, "height": 40})).unwrap());
    id(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap())
}

/// A plain group of two rectangles.
fn plain_group(s: &mut Session, x: f64) -> NodeId {
    let (a, b) = (rect(s, x), rect(s, x + 90.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.doc().unwrap().doc.parent_of(a).unwrap()
}

fn exists(s: &Session, id: NodeId) -> bool {
    s.doc().unwrap().doc.node(id).is_some()
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.objects.clone()
}

fn ungroup(s: &mut Session, ids: &[NodeId], p: Value) -> Result<Value> {
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    s.execute("object.ungroup", &p)
}

#[test]
fn catalog_offers_ungroup_and_release_only_for_their_selection_targets() {
    let mut s = session();
    let path = rect(&mut s, 0.0);
    let group = plain_group(&mut s, 100.0);
    let clip = clip_group(&mut s, 400.0);
    let enabled = |s: &Session, id: &str| {
        let info = find_command(id).unwrap().info(s);
        assert_eq!(info.disabled_reason.is_none(), info.enabled, "{id}");
        info.enabled
    };
    keep_clips(&mut s, true);
    for (ids, can_ungroup, can_release) in
        [(vec![path.0], false, false), (vec![group.0], true, false), (vec![clip.0], false, true), (vec![group.0, clip.0], true, true)]
    {
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        assert_eq!(enabled(&s, "object.ungroup"), can_ungroup, "{ids:?}");
        assert_eq!(enabled(&s, "object.clippingMask.release"), can_release, "{ids:?}");
    }
    keep_clips(&mut s, false);
    s.execute("select.set", &json!({"ids": [clip.0]})).unwrap();
    assert!(enabled(&s, "object.ungroup"));
}

/// A path marked as a clipping path outside a clip group is offered Release Clipping Mask, which takes the mark off.
#[test]
fn catalog_offers_release_for_a_stray_clipping_path() {
    let mut s = session();
    let path = rect(&mut s, 0.0);
    s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
    let release = find_command("object.clippingMask.release").unwrap();
    assert!(release.offered(&s).is_err());
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(path).unwrap().set_clipping_path(true);
    assert_eq!(release.offered(&s), Ok(()));
    s.execute("object.clippingMask.release", &json!({})).unwrap();
    assert!(!s.doc().unwrap().doc.node(path).unwrap().is_clipping_path());
    assert!(release.offered(&s).is_err());
}

/// Ungroup and Release Clipping Mask run with `ids` or `includeClipGroups` while the catalogue does not offer them for
/// the selection, and Ungroup's reason for a kept clip group is the warning that running it gives.
#[test]
fn commands_not_offered_for_the_selection_run_with_their_own_params() {
    let mut s = session();
    let path = rect(&mut s, 0.0);
    let group = plain_group(&mut s, 100.0);
    let clips = [300.0, 400.0].map(|x| clip_group(&mut s, x));
    let offered = |s: &Session, id: &str| find_command(id).unwrap().offered(s);
    keep_clips(&mut s, true);

    s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
    assert!(offered(&s, "object.ungroup").is_err());
    s.execute("object.ungroup", &json!({"ids": [group.0]})).unwrap();
    assert!(!exists(&s, group), "the group named in ids is taken apart");

    s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
    assert!(offered(&s, "object.clippingMask.release").is_err());
    s.execute("object.clippingMask.release", &json!({"ids": [clips[0].0]})).unwrap();
    assert!(!exists(&s, clips[0]), "the clip group named in ids is released");

    let kept = ungroup(&mut s, &[clips[1]], json!({})).unwrap();
    let reason = offered(&s, "object.ungroup").unwrap_err();
    assert_eq!(kept["warning"], json!(reason));
    ungroup(&mut s, &[clips[1]], json!({"includeClipGroups": true})).unwrap();
    assert!(!exists(&s, clips[1]), "includeClipGroups takes the clip group apart");
}

#[test]
fn off_by_default_ungroup_takes_a_clip_group_apart() {
    let mut s = session();
    assert!(!s.prefs.ungroup_keeps_clipping_masks);
    let g = clip_group(&mut s, 100.0);
    ungroup(&mut s, &[g], json!({})).unwrap();
    assert!(!exists(&s, g), "the clip group is gone");
    let doc = &s.doc().unwrap().doc;
    let members = selected(&s);
    assert_eq!(members.len(), 2);
    assert!(members.iter().all(|m| doc.node(*m).is_some_and(|n| !n.is_clipping_path())), "no member keeps the clipping mark");
}

#[test]
fn with_the_preference_on_a_clip_group_stays_whole_with_no_undo_step_and_a_warning() {
    let mut s = session();
    keep_clips(&mut s, true);
    let g = clip_group(&mut s, 100.0);
    let before = history(&s).0;
    let r = ungroup(&mut s, &[g], json!({})).unwrap();
    assert!(exists(&s, g), "the clip group stays");
    assert!(s.doc().unwrap().doc.node(g).unwrap().clips());
    assert_eq!(selected(&s), vec![g], "the clip group stays selected");
    assert_eq!(history(&s).0, before, "no undo step");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("Release")), "{r}");
}

#[test]
fn with_the_preference_on_a_mixed_selection_ungroups_only_the_plain_group_in_one_step() {
    let mut s = session();
    keep_clips(&mut s, true);
    let plain = plain_group(&mut s, 300.0);
    let members: Vec<NodeId> = s.doc().unwrap().doc.node(plain).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(members.len(), 2);
    let clip = clip_group(&mut s, 100.0);
    let before = history(&s).0;
    let r = ungroup(&mut s, &[plain, clip], json!({})).unwrap();
    assert!(r.get("warning").is_none(), "{r}");
    assert!(!exists(&s, plain), "the plain group is taken apart");
    assert!(exists(&s, clip), "the clip group stays");
    assert_eq!(history(&s).0, before + 1, "one undo step");
    let sel = selected(&s);
    assert!(sel.contains(&clip) && members.iter().all(|m| sel.contains(m)), "{sel:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(exists(&s, plain) && exists(&s, clip), "one undo brings the plain group back");
}

/// A clip group whose clipping path is a group of two small rectangles; returns the clip group and the mask group.
fn clip_group_with_a_group_mask(s: &mut Session) -> (NodeId, NodeId) {
    let art = id(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 80})).unwrap());
    let (a, b) = (rect(s, 110.0), rect(s, 200.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let mask = s.doc().unwrap().doc.parent_of(a).unwrap();
    let g = id(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap());
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.position(mask).map(|(parent, i, _)| (parent, i)), Some((Some(g), 1)), "the group is the clipping path");
    assert_eq!(doc.node(g).unwrap().clipping_path().map(|c| c.id), Some(mask));
    (g, mask)
}

#[test]
fn with_the_preference_on_a_group_used_as_a_clipping_path_stays_whole() {
    let mut s = session();
    keep_clips(&mut s, true);
    let (g, mask) = clip_group_with_a_group_mask(&mut s);
    let before = history(&s).0;
    let r = ungroup(&mut s, &[mask], json!({})).unwrap();
    assert!(exists(&s, mask), "the mask group stays");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.position(mask).map(|(parent, i, _)| (parent, i)), Some((Some(g), 1)));
    assert_eq!(doc.node(g).unwrap().clipping_path().map(|c| c.id), Some(mask), "it still clips the group");
    assert_eq!(history(&s).0, before, "no undo step");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("select the clip group")), "{r}");
    assert!(!crate::cmd::selection_has_ungroup_target(&s), "Ungroup is not offered for it");

    keep_clips(&mut s, false);
    assert!(crate::cmd::selection_has_ungroup_target(&s), "with the preference off Ungroup is offered");
    ungroup(&mut s, &[mask], json!({})).unwrap();
    assert!(!exists(&s, mask), "with the preference off Ungroup takes the mask group apart as before");
}

/// Moves `id` to the bottom of clipping layer `layer` and makes it the layer's clipping path.
/// Make/Release Clipping Mask clips by a path, so a group takes that role directly.
fn clip_layer_by(s: &mut Session, layer: NodeId, id: NodeId) {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let was = doc.node(layer).unwrap().clipping_path().unwrap().id;
    doc.node_mut(was).unwrap().set_clipping_path(false);
    doc.move_node(id, Some(layer), 0).unwrap();
    doc.node_mut(id).unwrap().set_clipping_path(true);
    assert_eq!(doc.node(layer).unwrap().clipping_path().map(|c| c.id), Some(id));
}

#[test]
fn with_the_preference_on_a_clipping_layer_group_stays_whole_and_the_warning_names_the_layers_panel() {
    let mut s = session();
    keep_clips(&mut s, true);
    rect(&mut s, 100.0);
    let mask = plain_group(&mut s, 120.0);
    rect(&mut s, 140.0);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    clip_layer_by(&mut s, layer, mask);
    assert_eq!(s.doc().unwrap().doc.position(mask).map(|(parent, i, _)| (parent, i)), Some((Some(layer), 0)), "the group clips the layer");
    let before = history(&s).0;
    let r = ungroup(&mut s, &[mask], json!({})).unwrap();
    assert!(exists(&s, mask), "the mask group stays");
    assert_eq!(history(&s).0, before, "no undo step");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("Layers panel") && !w.contains("select the clip group")), "{r}");

    let (_, clip_mask) = clip_group_with_a_group_mask(&mut s);
    let r = ungroup(&mut s, &[mask, clip_mask], json!({})).unwrap();
    assert!(exists(&s, mask) && exists(&s, clip_mask), "both mask groups stay");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("Layers panel") && w.contains("Object › Clipping Mask › Release")), "{r}");

    // A clip group in the clipping path's place holds both masks.
    let g = clip_group(&mut s, 300.0);
    clip_layer_by(&mut s, layer, g);
    let r = ungroup(&mut s, &[g], json!({})).unwrap();
    assert!(exists(&s, g), "the clip group stays");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("Layers panel") && w.contains("Object › Clipping Mask › Release")), "{r}");
}

#[test]
fn include_clip_groups_overrides_the_preference() {
    let mut s = session();
    keep_clips(&mut s, true);
    let g = clip_group(&mut s, 100.0);
    ungroup(&mut s, &[g], json!({"includeClipGroups": true})).unwrap();
    assert!(!exists(&s, g), "true takes the clip group apart with the preference on");

    keep_clips(&mut s, false);
    let g = clip_group(&mut s, 300.0);
    let before = history(&s).0;
    let r = ungroup(&mut s, &[g], json!({"includeClipGroups": false})).unwrap();
    assert!(exists(&s, g), "false keeps the clip group with the preference off");
    assert_eq!(history(&s).0, before);
    assert!(r["warning"].is_string(), "{r}");
}

/// `ids` stands in for the selection beside `includeClipGroups`, with nothing selected.
#[test]
fn ids_stand_in_for_the_selection_beside_include_clip_groups() {
    let mut s = session();
    let (c, p) = (clip_group(&mut s, 100.0), plain_group(&mut s, 300.0));
    s.execute("select.none", &json!({})).unwrap();
    let r = s.execute("object.ungroup", &json!({"ids": [c.0, p.0], "includeClipGroups": false})).unwrap();
    assert!(exists(&s, c), "false keeps the clip group given in ids: {r}");
    assert!(!exists(&s, p), "the plain group given in ids is taken apart: {r}");
}

#[test]
fn include_clip_groups_must_be_true_or_false() {
    let mut s = session();
    let g = clip_group(&mut s, 100.0);
    let before = history(&s).0;
    for bad in [json!("yes"), json!(1), json!([])] {
        let e = ungroup(&mut s, &[g], json!({"includeClipGroups": bad})).unwrap_err();
        assert!(e.to_string().contains("`includeClipGroups` must be true or false"), "{e}");
    }
    // Params the journal could not note `includeClipGroups` in are refused too.
    for bad in [json!([]), json!("x")] {
        let e = ungroup(&mut s, &[g], bad).unwrap_err();
        assert!(e.to_string().contains("params must be an object"), "{e}");
    }
    assert!(exists(&s, g));
    assert_eq!(history(&s).0, before);
}

/// A batch refuses an Ungroup step whose `includeClipGroups` is not true or false before its first step runs.
#[test]
fn a_batch_refuses_a_bad_include_clip_groups_before_it_starts() {
    let steps = |v: Value| json!({"commands": [{"command": "object.unlockAll"}, {"command": "object.ungroup", "params": {"includeClipGroups": v}}]});
    crate::cmd::params::check_params("action.batch", &steps(json!(true))).unwrap();
    let e = crate::cmd::params::check_params("action.batch", &steps(json!("yes"))).unwrap_err().to_string();
    assert!(e.contains("action step 2 (`object.ungroup`)") && e.contains("`includeClipGroups` must be true or false"), "{e}");
    let e = crate::cmd::params::check_params("command.batch", &steps(json!(1))).unwrap_err().to_string();
    assert!(e.contains("`includeClipGroups` must be true or false"), "{e}");
}

#[test]
fn a_replayed_step_without_the_param_takes_clip_groups_apart_as_before() {
    let mut s = session();
    keep_clips(&mut s, true);
    let g = clip_group(&mut s, 100.0);
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let was = s.set_replaying(true);
    s.execute("object.ungroup", &json!({})).unwrap();
    s.set_replaying(was);
    assert!(!exists(&s, g), "a step recorded before the preference existed ungroups the clip group");
}

#[test]
fn the_preference_is_off_by_default_and_saves_and_loads() {
    let older: Prefs = serde_json::from_value(json!({"keyboardIncrement": 4})).unwrap();
    assert!(!older.ungroup_keeps_clipping_masks, "a preferences file without the key reads as off");
    let mut s = session();
    keep_clips(&mut s, true);
    let saved = s.prefs.to_json();
    assert_eq!(saved["ungroupKeepsClippingMasks"], true);
    let read: Prefs = serde_json::from_value(saved).unwrap();
    assert!(read.ungroup_keeps_clipping_masks);
}
