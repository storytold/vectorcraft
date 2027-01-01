//! Artwork Cleanup's commands: Simplify Anchors (Keep Shape), the health check's kinds found and
//! fixed one by one, Fix as one undo step, scopes, Show, Deep Ungroup and Rejoin Path Pieces.

use craft_geom::{FillRule, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Effect, LayerColor, Node, NodeId, NodeKind};

use crate::Session;

include!("../../../../../engine/src/tests/support/cmd/addons/cleanup/tests.rs");

fn line(s: &mut Session, pts: &[(f64, f64)]) -> NodeId {
    path(s, pts.iter().map(|(x, y)| json!({"x": x, "y": y})).collect(), false)
}

fn node(s: &Session, id: NodeId) -> Option<Node> {
    s.doc().unwrap().doc.node(id).cloned()
}

fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut Node)) {
    s.edit("t", |d, _| {
        f(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

/// Put `id` inside a new container that `kind` makes of its members.
fn wrap(s: &mut Session, id: NodeId, kind: fn(Vec<std::sync::Arc<Node>>) -> NodeKind) -> NodeId {
    s.edit("t", |d, _| {
        let w = d.alloc_id();
        Ok(d.wrap(&[id], |c| Node::new(w, kind(c)))?)
    })
    .unwrap()
}

fn anchors(s: &Session, id: NodeId) -> usize {
    node(s, id).unwrap().path_data().unwrap().anchor_count()
}

/// How many issues of `kind` a check of `scope` finds.
fn found(s: &mut Session, kind: &str, scope: &str) -> usize {
    let r = s.execute("addon.cleanup.check", &json!({"kinds": [kind], "scope": scope})).unwrap();
    r["findings"].as_array().unwrap().iter().find(|f| f["kind"] == kind).map_or(0, |f| f["count"].as_u64().unwrap() as usize)
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn simplify_keeps_the_shape_with_fewer_anchors_in_one_step() {
    let mut s = session();
    let e = id_of(&s.execute("shape.ellipse", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    assert_eq!(anchors(&s, e), 16);
    let bounds = node(&s, e).unwrap().geometric_bounds().unwrap();
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.simplify", &json!({})).unwrap();
    assert_eq!((r["before"].as_u64(), r["after"].as_u64()), (Some(16), Some(anchors(&s, e) as u64)));
    assert!(anchors(&s, e) <= 8, "{r}");
    let now = node(&s, e).unwrap().geometric_bounds().unwrap();
    for (a, b) in [(bounds.x0, now.x0), (bounds.y0, now.y0), (bounds.x1, now.x1), (bounds.y1, now.y1)] {
        assert!((a - b).abs() < 0.4, "{bounds:?} → {now:?}");
    }
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(anchors(&s, e), 16);
    // A rectangle's corners stay; the anchors on its sides go.
    let r = rect(&mut s, 200.0, 50.0, 100.0, 60.0);
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    assert_eq!(anchors(&s, r), 8);
    s.execute("addon.cleanup.simplify", &json!({"protectCorners": true})).unwrap();
    assert_eq!(anchors(&s, r), 4);
    // Nothing left to remove: no undo step.
    let steps = undo_steps(&s);
    s.execute("addon.cleanup.simplify", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), steps);
    for bad in [json!({"tolerance": 0}), json!({"tolerance": 101}), json!({"tolerance": "20"}), json!({"protectCorners": 1})] {
        assert!(s.execute("addon.cleanup.simplify", &bad).is_err(), "{bad}");
    }
}

#[test]
fn simplify_leaves_locked_and_hidden_paths_alone() {
    let mut s = session();
    let mut ids = vec![];
    for x in [20.0, 140.0, 260.0] {
        ids.push(id_of(&s.execute("shape.ellipse", &json!({"x": x, "y": 50, "width": 100, "height": 100})).unwrap()));
        s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
        s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    }
    select(&mut s, &ids);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    change(&mut s, ids[1], |n| n.locked = true);
    change(&mut s, ids[2], |n| n.visible = false);
    select(&mut s, &[g]);
    let r = s.execute("addon.cleanup.simplify", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([ids[0].0]));
    assert_eq!(r["before"], 16);
    assert!(anchors(&s, ids[0]) < 16);
    assert_eq!((anchors(&s, ids[1]), anchors(&s, ids[2])), (16, 16));
    // In a selected locked group, a path stays too, with no undo step.
    change(&mut s, ids[1], |n| n.locked = false);
    change(&mut s, g, |n| n.locked = true);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.simplify", &json!({})).unwrap();
    assert_eq!((r["before"].as_u64(), r["after"].as_u64()), (Some(0), Some(0)));
    assert_eq!(anchors(&s, ids[1]), 16);
    assert_eq!(undo_steps(&s), steps);
    // Named by `ids`, the locked group's paths, its hidden one included, are simplified.
    let r = s.execute("addon.cleanup.simplify", &json!({"ids": [g.0]})).unwrap();
    assert_eq!(r["ids"], json!([ids[0].0, ids[1].0, ids[2].0]));
    assert!(anchors(&s, ids[1]) < 16 && anchors(&s, ids[2]) < 16);
    assert_eq!(undo_steps(&s), steps + 1);
}

/// A path of 16 anchors at (`x`, `y`): an ellipse with anchors added twice.
fn ellipse16(s: &mut Session, x: f64, y: f64) -> NodeId {
    let e = id_of(&s.execute("shape.ellipse", &json!({"x": x, "y": y, "width": 50, "height": 50})).unwrap());
    select(s, &[e]);
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    e
}

/// Simplify Anchors takes the locked and hidden paths `ids` names, those in the locked or hidden
/// groups and layers it names (their locked and hidden members too) and a hidden compound path's
/// member, as one undo step, without selecting them; from the selection it leaves them alone, and a
/// path on a locked artboard stays even when named.
#[test]
fn simplify_named_locked_and_hidden_paths() {
    let mut s = session();
    let locked = ellipse16(&mut s, 10.0, 10.0);
    let hidden = ellipse16(&mut s, 70.0, 10.0);
    change(&mut s, locked, |n| n.locked = true);
    change(&mut s, hidden, |n| n.visible = false);
    // A locked group with a hidden member, and a hidden group with a locked member.
    let in_locked = ellipse16(&mut s, 130.0, 10.0);
    let locked_group = wrap(&mut s, in_locked, |c| NodeKind::Group { children: c, clip: false });
    change(&mut s, locked_group, |n| n.locked = true);
    change(&mut s, in_locked, |n| n.visible = false);
    let in_hidden = ellipse16(&mut s, 190.0, 10.0);
    let hidden_group = wrap(&mut s, in_hidden, |c| NodeKind::Group { children: c, clip: false });
    change(&mut s, hidden_group, |n| n.visible = false);
    change(&mut s, in_hidden, |n| n.locked = true);
    // A member of a hidden compound path.
    let member = ellipse16(&mut s, 250.0, 10.0);
    let compound = wrap(&mut s, member, |c| NodeKind::Compound { children: c, rule: FillRule::NonZero });
    change(&mut s, compound, |n| n.visible = false);
    // A path in a locked layer, named itself.
    let layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let in_layer = ellipse16(&mut s, 10.0, 100.0);
    let on_board = ellipse16(&mut s, 10.0, 200.0);
    change(&mut s, layer, |n| n.locked = true);
    let all = [locked, hidden, in_locked, in_hidden, member, in_layer];
    select(&mut s, &[locked, hidden, locked_group, hidden_group, compound]);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.simplify", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([]), "from the selection, none is taken");
    assert_eq!(undo_steps(&s), steps);
    assert!(all.iter().all(|id| anchors(&s, *id) == 16));
    select(&mut s, &[]);
    s.edit("Select Anchors", |_, sel| {
        sel.anchors.insert(locked, [(0, 1)].into());
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.simplify", &json!({"ids": [locked.0, hidden.0, locked_group.0, hidden_group.0, member.0, in_layer.0]})).unwrap();
    assert_eq!(r["ids"], json!(all.iter().map(|i| i.0).collect::<Vec<_>>()));
    assert_eq!(r["before"], 16 * 6);
    assert_eq!(r["after"].as_u64(), Some(all.iter().map(|id| anchors(&s, *id) as u64).sum::<u64>()));
    assert!(all.iter().all(|id| anchors(&s, *id) < 16), "{r}");
    assert_eq!(undo_steps(&s), steps + 1);
    let sel = &s.doc().unwrap().selection;
    assert!(sel.objects.is_empty() && sel.anchors.is_empty(), "nothing is selected, and the changed path's anchors are not");
    let n = node(&s, in_hidden).unwrap();
    assert!(n.locked && n.visible && !node(&s, hidden_group).unwrap().visible);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(all.iter().all(|id| anchors(&s, *id) == 16));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(all.iter().all(|id| anchors(&s, *id) < 16));
    // Nothing left to remove: no undo step.
    let steps = undo_steps(&s);
    s.execute("addon.cleanup.simplify", &json!({"ids": [locked.0]})).unwrap();
    assert_eq!(undo_steps(&s), steps);
    // On a locked artboard, a named path stays as it is.
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.simplify", &json!({"ids": [on_board.0]})).unwrap();
    assert_eq!((r["ids"].clone(), anchors(&s, on_board), undo_steps(&s)), (json!([]), 16, steps));
}

/// Each kind: what makes the issue in a fresh document (beside a clean rectangle).
fn make_issue(s: &mut Session, kind: &str) {
    match kind {
        "emptyText" => {
            s.execute("text.create", &json!({"x": 20, "y": 20, "text": "  "})).unwrap();
        }
        "strayPoints" => {
            path(s, json!([{"x": 30, "y": 30}]), false);
        }
        "unpainted" => {
            let id = rect(s, 20.0, 150.0, 30.0, 30.0);
            change(s, id, |n| n.appearance = Appearance::default().into());
        }
        "zeroOpacity" => {
            let id = rect(s, 20.0, 150.0, 30.0, 30.0);
            change(s, id, |n| n.opacity = 0.0);
        }
        "duplicateObjects" => {
            let id = rect(s, 20.0, 150.0, 30.0, 30.0);
            s.edit("t", |d, _| {
                let mut copy = d.node(id).unwrap().clone();
                copy.id = d.alloc_id();
                let (parent, i, _) = d.position(id).unwrap();
                Ok(d.insert(parent, i + 1, copy)?)
            })
            .unwrap();
        }
        "offArtboard" => {
            rect(s, -500.0, -500.0, 30.0, 30.0);
        }
        "duplicateAnchors" => {
            line(s, &[(10.0, 150.0), (50.0, 150.0), (50.005, 150.0), (50.0, 190.0)]);
        }
        "tinyHandles" => {
            path(s, json!([{"x": 10, "y": 150, "out": [10.004, 150]}, {"x": 60, "y": 190}]), false);
        }
        "collinearAnchors" => {
            line(s, &[(10.0, 150.0), (30.0, 150.0), (50.0, 150.0), (50.0, 190.0)]);
        }
        "nearPoints" => {
            line(s, &[(10.0, 150.0), (50.0, 150.0)]);
            line(s, &[(50.005, 150.0), (90.0, 190.0)]);
        }
        "nearlyClosed" => {
            line(s, &[(10.0, 150.0), (50.0, 150.0), (50.0, 190.0), (10.005, 150.0)]);
        }
        "filledOpenPaths" => {
            let id = line(s, &[(10.0, 150.0), (50.0, 150.0), (50.0, 190.0)]);
            change(s, id, |n| n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 1.0).into());
        }
        "needlessClipGroups" => {
            let inner = rect(s, 30.0, 160.0, 20.0, 20.0);
            let clip = rect(s, 20.0, 150.0, 50.0, 50.0);
            select(s, &[inner, clip]);
            s.execute("object.clippingMask.make", &json!({})).unwrap();
        }
        "needlessCompounds" => {
            // A compound path holds the paint of its paths.
            let id = rect(s, 20.0, 150.0, 30.0, 30.0);
            let look = node(s, id).unwrap().appearance;
            let compound = wrap(s, id, |children| NodeKind::Compound { children, rule: FillRule::NonZero });
            change(s, compound, |n| n.appearance = look);
        }
        "needlessGroups" => {
            let id = rect(s, 20.0, 150.0, 30.0, 30.0);
            wrap(s, id, |children| NodeKind::Group { children, clip: false });
        }
        "emptyArtboards" => {
            s.edit("t", |d, _| {
                let mut a = d.artboards[0].clone();
                a.id = d.next_artboard_id();
                a.rect = Rect::new(1000.0, 1000.0, 1100.0, 1100.0);
                d.artboards.push(a);
                Ok(())
            })
            .unwrap();
        }
        _ => panic!("no setup for {kind}"),
    }
}

const KINDS: &[&str] = &[
    "emptyText",
    "strayPoints",
    "unpainted",
    "zeroOpacity",
    "duplicateObjects",
    "offArtboard",
    "duplicateAnchors",
    "tinyHandles",
    "collinearAnchors",
    "nearPoints",
    "nearlyClosed",
    "filledOpenPaths",
    "needlessClipGroups",
    "needlessCompounds",
    "needlessGroups",
    "emptyArtboards",
];

#[test]
fn each_check_finds_and_fixes_its_issue_and_leaves_clean_art_alone() {
    let mut clean = session();
    let r = rect(&mut clean, 200.0, 20.0, 80.0, 60.0);
    let before = node(&clean, r).unwrap();
    assert_eq!(clean.execute("addon.cleanup.check", &json!({})).unwrap()["total"], 0, "clean art has no issues");
    assert_eq!(clean.execute("addon.cleanup.fix", &json!({"scope": "document"})).unwrap()["total"], 0);
    assert_eq!(node(&clean, r).unwrap(), before);
    for &kind in KINDS {
        let mut s = session();
        let r = rect(&mut s, 200.0, 20.0, 80.0, 60.0);
        make_issue(&mut s, kind);
        select(&mut s, &[]);
        assert!(found(&mut s, kind, "document") > 0, "{kind} not found");
        let fixed = s.execute("addon.cleanup.fix", &json!({"kinds": [kind], "scope": "document"})).unwrap();
        assert!(fixed["fixed"][kind].as_u64().unwrap() > 0, "{kind}: {fixed}");
        assert_eq!(found(&mut s, kind, "document"), 0, "{kind} still found after Fix");
        assert_eq!(s.execute("addon.cleanup.check", &json!({})).unwrap()["total"], 0, "{kind} left other issues");
        assert_eq!(node(&s, r).unwrap(), before, "{kind} changed the clean rectangle");
    }
}

/// A file may hold a mapped surface's number as `1.0`, which the 3D effect does not read, so that copy
/// draws without its mapped art. Opened from a file, the mapped rectangle and its unmapped copy are
/// different objects: not equal, not what Select > Same > Appearance selects and not a duplicate to
/// remove. Two copies stored alike are.
#[test]
fn a_copy_whose_mapped_surface_is_stored_as_a_float_is_no_duplicate() {
    let mut s = session();
    let mark = rect(&mut s, 300.0, 200.0, 10.0, 10.0);
    select(&mut s, &[mark]);
    s.execute("symbol.new", &json!({"name": "Logo"})).unwrap();
    let a = rect(&mut s, 20.0, 20.0, 80.0, 60.0);
    select(&mut s, &[a]);
    let maps = json!([{"surface": 1, "symbol": "Logo"}]);
    s.execute("effect.apply", &json!({"effect": "threeD.classicExtrude", "params": {"mapArt": maps}})).unwrap();
    let b = s
        .edit("t", |d, _| {
            let mut copy = d.node(a).unwrap().clone();
            copy.id = d.alloc_id();
            let (parent, i, _) = d.position(a).unwrap();
            let id = copy.id;
            d.insert(parent, i + 1, copy)?;
            Ok(id)
        })
        .unwrap();
    // The file, with the copy's surface written as a float.
    let file = String::from_utf8(vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let (as_int, as_float) = (r#""surface":1,"#, r#""surface":1.0,"#);
    assert_eq!(file.matches(as_int).count(), 2, "both copies store the integer");
    let at = file.rfind(as_int).unwrap();
    let edited = format!("{}{as_float}{}", &file[..at], &file[at + as_int.len()..]);
    for (file, alike) in [(file, true), (edited, false)] {
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "maps.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(file.as_bytes())})).unwrap();
        let (na, nb) = (node(&s, a).unwrap(), node(&s, b).unwrap());
        let drawn = |n: &Node| vectorcraft_render::effects::surface_maps(&n.appearance.effects[0].params).len();
        assert_eq!(drawn(&na) == drawn(&nb), alike, "the maps each copy draws");
        assert_eq!(na.appearance == nb.appearance, alike);
        select(&mut s, &[a]);
        s.execute("select.same.appearance", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects.contains(&b), alike, "Select > Same > Appearance");
        select(&mut s, &[]);
        assert_eq!(found(&mut s, "duplicateObjects", "document") > 0, alike, "Clean Up's Duplicate Objects");
    }
}

/// Two stacked rectangles moved by the same Transform effect, its distance stored as `100` and as
/// `100.0`, are duplicates. With Random on, each object draws at its own place, so neither is one,
/// unless the effect has nothing to move.
#[test]
fn doubled_paths_that_a_random_transform_moves_apart_are_no_duplicates() {
    for (random, distances, duplicates) in
        [(false, [json!(100), json!(100.0)], 1), (true, [json!(100), json!(100.0)], 0), (true, [json!(0), json!(0.0)], 1)]
    {
        let mut s = session();
        for distance in &distances {
            let r = rect(&mut s, 20.0, 20.0, 80.0, 60.0);
            select(&mut s, &[r]);
            s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": distance, "random": random}})).unwrap();
        }
        assert_eq!(found(&mut s, "duplicateObjects", "document"), duplicates, "random {random}, {distances:?}");
    }
}

/// Filled Open Paths closes a path along the line its fill ends at, also when its end anchors have
/// handles on the side away from it, so the fill looks the same.
#[test]
fn closing_a_filled_open_path_keeps_the_area_of_its_fill() {
    let mut s = session();
    let anchors = vec![json!({"x": 10, "y": 150, "in": [-70, 240]}), json!({"x": 50, "y": 150}), json!({"x": 50, "y": 190, "out": [-40, 280]})];
    let id = path(&mut s, anchors.into(), false);
    change(&mut s, id, |n| n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 1.0).into());
    let fixed = s.execute("addon.cleanup.fix", &json!({"kinds": ["filledOpenPaths"], "scope": "document"})).unwrap();
    assert_eq!(fixed["fixed"]["filledOpenPaths"], 1, "{fixed}");
    let closed = node(&s, id).unwrap().path_data().unwrap().subpaths[0].clone();
    assert!(closed.closed && closed.segment_is_line(2), "{closed:?}");
    assert!((closed.area().abs() - 800.0).abs() < 1e-9, "{}", closed.area());
}

/// With Don't Fill Open Paths on, a fill that is not drawn is no issue, and closing the path would
/// make it draw. The path stays in the document, since it keeps the fill.
#[test]
fn an_open_path_whose_fill_is_hidden_is_neither_closed_nor_removed() {
    let mut s = session();
    make_issue(&mut s, "filledOpenPaths");
    select(&mut s, &[]);
    assert_eq!(found(&mut s, "filledOpenPaths", "document"), 1);
    s.execute("document.setup", &json!({"dontFillOpenPaths": true})).unwrap();
    for kind in ["filledOpenPaths", "unpainted"] {
        assert_eq!(found(&mut s, kind, "document"), 0, "{kind}");
    }
    let (before, steps) = (s.doc().unwrap().doc.layers.clone(), undo_steps(&s));
    let kinds = json!({"kinds": ["filledOpenPaths", "unpainted"], "scope": "document"});
    assert_eq!(s.execute("addon.cleanup.fix", &kinds).unwrap()["total"], 0);
    assert!(s.doc().unwrap().doc.layers == before);
    assert_eq!(undo_steps(&s), steps);
}

/// A clip group whose clipping path lies away from its art is needless though the clipping path
/// also holds a symbol instance over the art, which adds nothing to the region. So is one whose
/// clipping path is that instance alone.
#[test]
fn a_clip_group_is_needless_when_only_an_instance_in_its_clipping_path_meets_the_art() {
    for square in [true, false] {
        let mut s = session();
        let art = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
        s.edit("t", |d, _| {
            let away = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
            let xf = craft_geom::Affine::translate((225.0, 225.0));
            let over = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
            let members = [square.then_some(away), Some(over)].into_iter().flatten().map(std::sync::Arc::new).collect();
            let mask = Node::group(d.alloc_id(), members);
            let clip = d.alloc_id();
            d.wrap(&[art], |c| {
                let children = std::iter::once(std::sync::Arc::new(mask)).chain(c).collect();
                Node::new(clip, NodeKind::Group { children, clip: true })
            })?;
            Ok(())
        })
        .unwrap();
        assert_eq!(found(&mut s, "needlessClipGroups", "document"), 1, "a square beside the instance: {square}");
    }
}

/// Clipped art is measured where its live effects draw it: a clip group shows art that a Transform
/// effect moves into its clipping path, and hides part of art that one moves out of it.
#[test]
fn a_clip_group_is_kept_when_an_effect_moves_its_art_across_the_clipping_path() {
    // The last art is drawn past the clipping path, off its other side.
    for (x, move_h, needless) in [(200.0, -190.0, 0), (5.0, 20.0, 0), (200.0, -400.0, 1)] {
        let mut s = session();
        let mask = rect(&mut s, 0.0, 0.0, 30.0, 30.0);
        change(&mut s, mask, |n| *n.appearance = Appearance::default());
        let art = rect(&mut s, x, 10.0, 10.0, 10.0);
        let clip = wrap_all(&mut s, &[mask, art], |children| NodeKind::Group { children, clip: true });
        assert_eq!(found(&mut s, "needlessClipGroups", "document"), 1, "art at {x} without an effect");
        s.execute("effect.apply", &json!({"ids": [art.0], "effect": "distort.transform", "item": null, "params": {"moveH": move_h}})).unwrap();
        assert_eq!(found(&mut s, "needlessClipGroups", "document"), needless, "art at {x} moved by {move_h}");
        s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessClipGroups"], "scope": "document"})).unwrap();
        assert_eq!(node(&s, clip).is_some(), needless == 0, "art at {x} moved by {move_h}");
    }
}

/// An object beside the artboard that a Transform effect draws on it is not off the artboards.
#[test]
fn an_object_an_effect_moves_onto_the_artboard_is_not_off_it() {
    // Moved onto the artboard, then past it.
    for (move_h, off) in [(-500, 0), (-800, 1)] {
        let mut s = session();
        let art = rect(&mut s, 600.0, 10.0, 10.0, 10.0);
        assert_eq!(found(&mut s, "offArtboard", "document"), 1);
        s.execute("effect.apply", &json!({"ids": [art.0], "effect": "distort.transform", "item": null, "params": {"moveH": move_h}})).unwrap();
        assert_eq!(found(&mut s, "offArtboard", "document"), off, "moved by {move_h}");
    }
}

/// Move what `id` draws right by `by` with a Transform effect.
fn move_by_effect(s: &mut Session, id: NodeId, by: f64) {
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "item": null, "params": {"moveH": by}})).unwrap();
}

/// An unpainted 20 pt square at (`x`, 0) that clips a 10 pt square at (10, 5) → (the clipping
/// path, the clip group).
fn clipped_square(s: &mut Session, x: f64) -> (NodeId, NodeId) {
    let mask = rect(s, x, 0.0, 20.0, 20.0);
    change(s, mask, |n| *n.appearance = Appearance::default());
    let art = rect(s, 10.0, 5.0, 10.0, 10.0);
    (mask, wrap_all(s, &[mask, art], |children| NodeKind::Group { children, clip: true }))
}

/// Put `art` in a clip group whose clipping path is an unpainted rectangle at (0, 0), 30 pt wide and
/// high.
fn clip_at_origin(s: &mut Session, art: NodeId) -> NodeId {
    let outer = rect(s, 0.0, 0.0, 30.0, 30.0);
    change(s, outer, |n| *n.appearance = Appearance::default());
    wrap_all(s, &[outer, art], |children| NodeKind::Group { children, clip: true })
}

/// A nested clip group is measured by the region it shows once a Transform effect has moved its
/// clipping path, on its own or in a group: Fix keeps the clip group around it, and a clip group
/// whose clipping path starts off the artboard.
#[test]
fn art_shown_by_a_clipping_path_an_effect_moves_is_kept() {
    for grouped in [false, true] {
        for (moved, needless) in [(false, 1), (true, 0)] {
            let mut s = session();
            let (mask, inner) = clipped_square(&mut s, 200.0);
            let art = if grouped { wrap(&mut s, inner, plain_group) } else { inner };
            let outer = clip_at_origin(&mut s, art);
            if moved {
                move_by_effect(&mut s, mask, -190.0);
            }
            let what = format!("in a group: {grouped}, moved: {moved}");
            assert_eq!(found(&mut s, "needlessClipGroups", "document"), needless, "{what}");
            s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessClipGroups"], "scope": "document"})).unwrap();
            assert_eq!(node(&s, outer).is_some(), moved, "{what}");
        }
    }
    let mut s = session();
    let (mask, _) = clipped_square(&mut s, 600.0);
    assert_eq!(found(&mut s, "offArtboard", "document"), 1);
    move_by_effect(&mut s, mask, -590.0);
    assert_eq!(found(&mut s, "offArtboard", "document"), 0, "the clipping path moved onto the artboard");

    // What a hidden member's effect would draw on the artboard does not show.
    let mut s = session();
    let ids = [rect(&mut s, 600.0, 0.0, 20.0, 20.0), rect(&mut s, 600.0, 40.0, 20.0, 20.0)];
    move_by_effect(&mut s, ids[0], -590.0);
    change(&mut s, ids[0], |n| n.visible = false);
    wrap_all(&mut s, &ids, plain_group);
    assert_eq!(found(&mut s, "offArtboard", "document"), 1, "hidden");
}

/// The clipping rectangle and its plain stroke are off the artboard. A visible brush can still
/// reach it unless an enclosing mask hides the overlap.
#[test]
fn cleanup_keeps_an_off_artboard_clip_group_when_its_brush_reaches_the_artboard() {
    for (ys, visible, clipped, kept) in [
        (&[20.0][..], true, false, true),
        (&[20.0][..], true, true, false),
        (&[20.0][..], false, false, false),
        (&[-80.0, 330.0][..], true, false, false),
    ] {
        let mut s = session();
        s.execute("brush.options", &json!({"name": "3 pt. Round", "params": {"size": 20}})).unwrap();
        let groups: Vec<_> = ys
            .iter()
            .map(|&y| {
                let art = rect(&mut s, 406.0, y + 10.0, 6.0, 25.0);
                let mask = rect(&mut s, 404.0, y, 12.0, 50.0);
                change(&mut s, mask, |n| {
                    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
                    let stroke = n.appearance.stroke_mut().unwrap();
                    stroke.brush = Some("3 pt. Round".into());
                    stroke.visible = visible;
                });
                wrap_all(&mut s, &[mask, art], |children| NodeKind::Group { children, clip: true })
            })
            .collect();
        // Two brush bounds can enclose part of the artboard without either touching it.
        let group = if groups.len() == 1 {
            groups[0]
        } else {
            let group = wrap_all(&mut s, &groups, plain_group);
            change(&mut s, group, |n| {
                n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": -100}), visible: false });
            });
            group
        };
        if clipped {
            // The layer shows the group's paths but masks the part of the brush that reaches the artboard.
            let layer = s.doc().unwrap().doc.layers[0].id;
            let mask = rect(&mut s, 402.0, 0.0, 30.0, 100.0);
            change(&mut s, mask, |n| n.set_clipping_path(true));
            change(&mut s, layer, |n| n.set_clips(true));
            assert_eq!(node(&s, layer).unwrap().clipping_path().unwrap().id, mask);
        }
        let case = format!("brushes at {ys:?}, visible: {visible}, inside a clipping layer: {clipped}");
        assert_eq!(found(&mut s, "offArtboard", "document"), usize::from(!kept), "{case}");
        s.execute("addon.cleanup.fix", &json!({"kinds": ["offArtboard"], "scope": "document"})).unwrap();
        assert_eq!(node(&s, group).is_some(), kept, "{case}");
    }
}

/// An envelope or a repeat clips by the paths in it with their effects: a Transform effect on such a
/// path that moves the region onto the artboard, or into the clipping path around it, keeps the art
/// the region shows. One that moves the region elsewhere does not.
#[test]
fn art_shown_by_a_live_clipping_path_an_effect_moves_is_kept() {
    use vectorcraft_doc::RepeatSpec;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, WARP_NET};

    /// Makes a live object of its contents.
    type Live = fn(Vec<std::sync::Arc<Node>>) -> NodeKind;

    fn envelope(content: Vec<std::sync::Arc<Node>>) -> NodeKind {
        let flat = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let options = EnvelopeOptions::default();
        NodeKind::Envelope { content, kind: Box::new(flat), fidelity: 50.0, options, frame: Box::default(), editing: false }
    }
    fn repeat(source: Vec<std::sync::Arc<Node>>) -> NodeKind {
        NodeKind::Repeat(RepeatSpec::grid(source, 2.0, 2.0))
    }
    /// An unpainted 20 pt square at (`x`, 0) moved right by `by` with a Transform effect, in a live
    /// object that clips a 10 pt square at (10, 5) → the clip group.
    fn clipped(s: &mut Session, live: Live, x: f64, by: f64) -> NodeId {
        let mask = rect(s, x, 0.0, 20.0, 20.0);
        change(s, mask, |n| *n.appearance = Appearance::default());
        if by != 0.0 {
            move_by_effect(s, mask, by);
        }
        let mask = wrap(s, mask, live);
        let art = rect(s, 10.0, 5.0, 10.0, 10.0);
        wrap_all(s, &[mask, art], |children| NodeKind::Group { children, clip: true })
    }

    let kinds: [(&str, Live); 2] = [("envelope", envelope), ("repeat", repeat)];
    for (name, live) in kinds {
        for (by, off) in [(0.0, 1), (-590.0, 0), (400.0, 1)] {
            let mut s = session();
            let clip = clipped(&mut s, live, 600.0, by);
            assert_eq!(found(&mut s, "offArtboard", "document"), off, "{name}, moved by {by}");
            s.execute("addon.cleanup.fix", &json!({"kinds": ["offArtboard"], "scope": "document"})).unwrap();
            assert_eq!(node(&s, clip).is_some(), off == 0, "{name}, moved by {by}");
        }
        for (by, needless) in [(0.0, 1), (-190.0, 0)] {
            let mut s = session();
            let inner = clipped(&mut s, live, 200.0, by);
            let outer = clip_at_origin(&mut s, inner);
            assert_eq!(found(&mut s, "needlessClipGroups", "document"), needless, "{name}, moved by {by}");
            s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessClipGroups"], "scope": "document"})).unwrap();
            assert_eq!(node(&s, outer).is_some(), needless == 0, "{name}, moved by {by}");
        }
    }

    // The live object is a member of the group that clips.
    fn grouped_envelope(content: Vec<std::sync::Arc<Node>>) -> NodeKind {
        plain_group(vec![std::sync::Arc::new(Node::new(NodeId(900_000), envelope(content)))])
    }
    for (by, off) in [(0.0, 1), (-590.0, 0)] {
        let mut s = session();
        clipped(&mut s, grouped_envelope, 600.0, by);
        assert_eq!(found(&mut s, "offArtboard", "document"), off, "in a group, moved by {by}");
    }

    // Too large to evaluate: the region is not known, so the art stays.
    let mut s = session();
    let clip = clipped(&mut s, repeat, 200.0, -190.0);
    vectorcraft_doc::live::with_generation_budget(1, || {
        assert_eq!(found(&mut s, "needlessClipGroups", "document"), 0, "refused");
        s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessClipGroups"], "scope": "document"})).unwrap();
    });
    assert!(node(&s, clip).is_some(), "refused");

    // So does art off the artboard, and art in a clip group that lies away from it.
    let mut s = session();
    clipped(&mut s, repeat, 600.0, 400.0);
    assert_eq!(found(&mut s, "offArtboard", "document"), 1);
    assert_eq!(vectorcraft_doc::live::with_generation_budget(1, || found(&mut s, "offArtboard", "document")), 0, "refused");
    let mut s = session();
    let inner = clipped(&mut s, repeat, 200.0, 10.0);
    change(&mut s, inner, |n| n.opacity = 0.5);
    clip_at_origin(&mut s, inner);
    assert_eq!(found(&mut s, "needlessClipGroups", "document"), 1);
    assert_eq!(vectorcraft_doc::live::with_generation_budget(1, || found(&mut s, "needlessClipGroups", "document")), 0, "refused");
}

/// The area of a compound shape takes the art that a clip group in it hides: art that a compound
/// shape clips there is kept, and art that a plain group clips by the same clip group is not.
#[test]
fn art_shown_by_the_hidden_art_of_a_clipping_compound_shape_is_kept() {
    for (compound, off) in [(false, 1), (true, 0)] {
        let mut s = session();
        let (_, inner) = clipped_square(&mut s, 600.0);
        let mask = wrap(&mut s, inner, plain_group);
        change(&mut s, mask, |n| n.extras_mut().compound_shape = compound);
        let art = rect(&mut s, 5.0, 0.0, 20.0, 20.0);
        wrap_all(&mut s, &[mask, art], |children| NodeKind::Group { children, clip: true });
        assert_eq!(found(&mut s, "offArtboard", "document"), off, "a compound shape: {compound}");
    }
}

/// A placed document in a live object clips by its frame, also when its file has not been read: a
/// clip group is kept when the frame shows its art, and is needless when the art lies beside the
/// frame.
#[test]
fn a_live_clip_with_an_unread_placed_document_is_measured_by_its_frame() {
    for (x, needless) in [(5.0, 0), (100.0, 1)] {
        let mut s = session();
        let mask = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
        change(&mut s, mask, |n| {
            *n.appearance = Appearance::default();
            n.kind = NodeKind::PlacedDocument(Box::new(vectorcraft_doc::PlacedDocument {
                link: vectorcraft_doc::LinkInfo::new("/art/unread.vectorcraft"),
                key: "cleanup-unread".into(),
                bounding: false,
                page_box: Default::default(),
                width: 40.0,
                height: 40.0,
                xf: craft_geom::Affine::IDENTITY,
                placement: Default::default(),
            }));
        });
        let live = wrap(&mut s, mask, |children| NodeKind::Intertwine { children });
        let art = rect(&mut s, x, 5.0, 20.0, 20.0);
        let clip = wrap_all(&mut s, &[live, art], |children| NodeKind::Group { children, clip: true });
        assert_eq!(found(&mut s, "needlessClipGroups", "document"), needless, "art at {x}");
        s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessClipGroups"], "scope": "document"})).unwrap();
        assert_eq!(node(&s, clip).is_some(), needless == 0, "art at {x}");
    }
}

/// Art is kept when the region a clip group in a live object or a symbol shows is not known: type
/// with a Transform effect clips there.
#[test]
fn art_with_a_clip_that_cannot_be_measured_is_kept() {
    for in_symbol in [false, true] {
        for typed in [false, true] {
            let mut s = session();
            let mask = if typed {
                id_of(&s.execute("text.create", &json!({"x": 600, "y": 20, "text": "H", "size": 20})).unwrap())
            } else {
                rect(&mut s, 600.0, 0.0, 20.0, 20.0)
            };
            let art = rect(&mut s, 0.0, 0.0, 30.0, 30.0);
            let clip = wrap_all(&mut s, &[mask, art], |children| NodeKind::Group { children, clip: true });
            if typed {
                move_by_effect(&mut s, mask, -590.0);
            }
            let live = wrap(&mut s, clip, |children| NodeKind::Intertwine { children });
            if in_symbol {
                s.edit("t", |d, _| {
                    let art = std::sync::Arc::new(d.node(live).unwrap().clone());
                    let art = std::sync::Arc::new(Node::group(d.alloc_id(), vec![art]));
                    d.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art, dynamic: false });
                    d.node_mut(live).unwrap().kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
                    Ok(())
                })
                .unwrap();
            }
            let off = usize::from(!typed);
            assert_eq!(found(&mut s, "offArtboard", "document"), off, "in a symbol: {in_symbol}, type: {typed}");
            clip_at_origin(&mut s, live);
            assert_eq!(found(&mut s, "needlessClipGroups", "document"), off, "in a symbol: {in_symbol}, type: {typed}");
        }
    }
}

/// Art in a symbol or an Intertwine is kept when the clipping path there is a Repeater whose boundary's
/// Transform effect moves the region onto the artboard. Without that effect, or with the Repeater hidden
/// beside the path that clips, the art does not show.
#[test]
fn art_clipped_by_a_distorted_repeater_is_kept() {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, RepeatKind, RepeatSpec, repeater::BoundaryDistortion};

    for in_symbol in [false, true] {
        for (distorted, hidden) in [(false, false), (true, false), (true, true)] {
            let mut s = session();
            let mask = rect(&mut s, 600.0, 0.0, 20.0, 20.0);
            let art = rect(&mut s, 0.0, 0.0, 30.0, 30.0);
            let group = wrap_all(&mut s, &[mask, art], |children| NodeKind::Group { children, clip: true });
            s.edit("t", |d, _| {
                let shape = d.node(mask).unwrap().clone();
                let mut boundary = Node { id: d.alloc_id(), ..shape.clone() };
                let shape = Node { id: d.alloc_id(), ..shape };
                let beside = Arc::new(Node { id: d.alloc_id(), ..shape.clone() });
                // The effect is on the boundary, from which an edit makes the distortion again.
                let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": -590}), visible: true };
                let effects = if distorted { vec![moved] } else { vec![] };
                boundary.appearance.effects.clone_from(&effects);
                let mut spec = RepeatSpec::repeater(vec![Arc::new(shape)], Arc::new(boundary));
                let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
                (grid.clipped, grid.distorted) = (true, distorted);
                grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
                let clip = if hidden {
                    let repeater = Node { visible: false, ..Node::new(d.alloc_id(), NodeKind::Repeat(spec)) };
                    Node::group(mask, vec![beside, Arc::new(repeater)])
                } else {
                    Node::new(mask, NodeKind::Repeat(spec))
                };
                *d.node_mut(mask).unwrap() = clip;
                Ok(())
            })
            .unwrap();
            let live = wrap(&mut s, group, |children| NodeKind::Intertwine { children });
            if in_symbol {
                s.edit("t", |d, _| {
                    let art = Arc::new(d.node(group).unwrap().clone());
                    let art = Arc::new(Node::group(d.alloc_id(), vec![art]));
                    d.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art, dynamic: false });
                    d.node_mut(live).unwrap().kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
                    Ok(())
                })
                .unwrap();
            }
            let off = usize::from(!distorted || hidden);
            let what = format!("in a symbol: {in_symbol}, distorted: {distorted}, hidden: {hidden}");
            assert_eq!(found(&mut s, "offArtboard", "document"), off, "{what}");
        }
    }
}

/// Type on a path clips by its glyphs, which stand above the path: art over the glyphs that does
/// not touch the path is shown, and art above them is not.
#[test]
fn a_clip_group_is_kept_when_only_the_glyphs_of_type_on_a_path_meet_the_art() {
    for (y, needless) in [(180.0, 0), (20.0, 1)] {
        let mut s = session();
        let art = rect(&mut s, 20.0, y, 300.0, 5.0);
        let base = line(&mut s, &[(20.0, 200.0), (320.0, 200.0)]);
        let made = s.execute("text.createInPath", &json!({"path": base.0, "mode": "onPath", "text": "HHHHHH", "size": 60})).unwrap();
        let text = id_of(&made);
        select(&mut s, &[art, text]);
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        assert_eq!(found(&mut s, "needlessClipGroups", "document"), needless, "art at {y}");
    }
}

/// The clipping path of a clip group stays, though on its own it is a clip group that hides its art,
/// an empty group or an empty compound path: without it the next object would clip.
#[test]
fn a_clipping_path_is_not_removed_as_a_needless_container() {
    let empty = [
        ("needlessClipGroups", NodeKind::Group { children: vec![], clip: true }),
        ("needlessGroups", NodeKind::Group { children: vec![], clip: false }),
        ("needlessCompounds", NodeKind::Compound { children: vec![], rule: FillRule::NonZero }),
    ];
    for (kind, container) in empty {
        for clips in [false, true] {
            let mut s = session();
            let first = rect(&mut s, 0.0, 0.0, 30.0, 30.0);
            change(&mut s, first, |n| *n = Node::new(n.id, container.clone()));
            let art = rect(&mut s, 0.0, 0.0, 30.0, 30.0);
            if clips {
                wrap_all(&mut s, &[first, art], |children| NodeKind::Group { children, clip: true });
            }
            assert_eq!(found(&mut s, kind, "document"), usize::from(!clips || kind == "needlessClipGroups"), "{kind}, clips: {clips}");
        }
    }

    // A nested clip group clips by its own clipping path, whatever it clips itself.
    let mut s = session();
    let shown = rect(&mut s, 195.0, 0.0, 30.0, 30.0);
    let (_, inner) = clipped_square(&mut s, 200.0);
    let outer = wrap_all(&mut s, &[inner, shown], |children| NodeKind::Group { children, clip: true });
    s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessClipGroups"], "scope": "document"})).unwrap();
    assert_eq!(node(&s, outer).unwrap().children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [inner, shown]);
}

/// A compound path draws its paths shown or hidden, so the one path that takes its place is shown.
#[test]
fn the_path_of_a_needless_compound_path_is_shown() {
    let mut s = session();
    make_issue(&mut s, "needlessCompounds");
    let path = s.doc().unwrap().doc.layers[0].children().unwrap()[0].children().unwrap()[0].id;
    change(&mut s, path, |n| n.visible = false);
    select(&mut s, &[]);
    s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessCompounds"], "scope": "document"})).unwrap();
    assert!(node(&s, path).unwrap().visible);
}

/// The pixel at (100, 100) of the document drawn on white.
fn pixel(s: &Session) -> [u8; 4] {
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 300, craft_geom::Affine::IDENTITY, &opts).pixel(100, 100)
}

/// A clipping path hides the art outside it: empty type that clips a group, and type off every
/// artboard that clips a layer, stay, and the art stays hidden.
#[test]
fn clipping_type_stays_with_the_art_it_hides() {
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    let mut s = session();
    let art = rect(&mut s, 50.0, 50.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let t = id_of(&s.execute("text.create", &json!({"x": 60, "y": 80, "text": "  ", "size": 40})).unwrap());
    select(&mut s, &[art, t]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    select(&mut s, &[]);
    assert_eq!(pixel(&s), WHITE);
    assert_eq!(found(&mut s, "emptyText", "document"), 0);
    assert_eq!(s.execute("addon.cleanup.fix", &json!({"scope": "document"})).unwrap()["total"], 0);
    select(&mut s, &[t]);
    assert_eq!(found(&mut s, "emptyText", "selection"), 0, "the clipping path selected");
    assert_eq!(s.execute("addon.cleanup.fix", &json!({"scope": "selection"})).unwrap()["total"], 0);
    assert!(node(&s, t).is_some());
    assert_eq!(pixel(&s), WHITE);

    let mut s = session();
    rect(&mut s, 50.0, 50.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let t = id_of(&s.execute("text.create", &json!({"x": -300, "y": -300, "text": "Clip", "size": 40})).unwrap());
    s.execute("layer.clippingMask.toggle", &json!({})).unwrap();
    select(&mut s, &[]);
    assert_eq!(pixel(&s), WHITE);
    assert_eq!(found(&mut s, "offArtboard", "document"), 0);
    assert_eq!(s.execute("addon.cleanup.fix", &json!({"scope": "document"})).unwrap()["total"], 0);
    select(&mut s, &[t]);
    assert_eq!(found(&mut s, "offArtboard", "selection"), 0, "the clipping path selected");
    assert_eq!(s.execute("addon.cleanup.fix", &json!({"scope": "selection"})).unwrap()["total"], 0);
    assert!(node(&s, t).is_some());
    assert_eq!(pixel(&s), WHITE);
}

/// White space that draws a line or a tab leader is no empty text: the check leaves it out, and Fix removes the type
/// of plain spaces beside it in one undo step.
#[test]
fn type_whose_white_space_draws_is_not_empty() {
    use vectorcraft_doc::{TabAlign, TabStop, TextObject};

    type Case = (&'static str, &'static str, fn(&mut TextObject), bool);
    let cases: [Case; _] = [
        ("plain spaces", "  ", |_| {}, false),
        ("underlined spaces", "  ", |t| t.runs[0].style.underline = true, true),
        ("struck spaces", "  ", |t| t.runs[0].style.strikethrough = true, true),
        (
            "a tab with a leader",
            "\t",
            |t| t.para.tabs = vec![TabStop { position: 100.0, align: TabAlign::Left, leader: ".".into(), align_on: '.' }],
            true,
        ),
    ];
    let mut s = session();
    let ids = cases.map(|(_, characters, mark, _)| {
        let id = id_of(&s.execute("text.create", &json!({"x": 20, "y": 80, "text": "Type", "size": 20})).unwrap());
        change(&mut s, id, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.runs[0].text = characters.into();
            mark(t);
        });
        id
    });
    select(&mut s, &[]);
    assert_eq!(found(&mut s, "emptyText", "document"), 1);
    let steps = undo_steps(&s);
    let fixed = s.execute("addon.cleanup.fix", &json!({"kinds": ["emptyText"], "scope": "document"})).unwrap();
    assert_eq!((&fixed["fixed"]["emptyText"], undo_steps(&s)), (&json!(1), steps + 1), "{fixed}");
    for ((what, _, _, stays), id) in cases.into_iter().zip(ids) {
        assert_eq!(node(&s, id).is_some(), stays, "{what}");
    }
}

/// Type set twice in the same place (from a PDF, or for a fake bold) is a duplicate within a point:
/// Show selects the upper copy and Fix removes it. Other text, or the same text further off, stays.
#[test]
fn doubled_type_within_a_point_is_a_duplicate() {
    let mut s = session();
    let text = |s: &mut Session, x: f64, text: &str| id_of(&s.execute("text.create", &json!({"x": x, "y": 100, "text": text})).unwrap());
    let base = text(&mut s, 20.0, "Total");
    let doubled = text(&mut s, 20.4, "Total");
    let other = text(&mut s, 20.0, "Subtotal");
    let far = text(&mut s, 23.0, "Subtotal");
    assert_eq!(found(&mut s, "duplicateObjects", "document"), 1);
    let shown = s.execute("addon.cleanup.show", &json!({"kind": "duplicateObjects", "scope": "document"})).unwrap();
    assert_eq!(shown["ids"], json!([doubled.0]));
    s.execute("addon.cleanup.fix", &json!({"kinds": ["duplicateObjects"], "scope": "document"})).unwrap();
    assert!(node(&s, doubled).is_none());
    for id in [base, other, far] {
        assert!(node(&s, id).is_some(), "{id:?} stays");
    }
}

/// Type set twice whose path has a fill moved by a Transform effect is a duplicate, unless Random
/// moves the fill of each copy to its own place.
#[test]
fn doubled_type_whose_path_paint_moves_at_random_is_no_duplicate() {
    for (random, duplicates) in [(false, 1), (true, 0)] {
        let mut s = session();
        for _ in 0..2 {
            let id = id_of(&s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Total", "area": {"width": 160, "height": 60}})).unwrap());
            change(&mut s, id, |n| {
                let NodeKind::Text(t) = &mut n.kind else { panic!("not type") };
                let mut paint = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 1.0);
                *paint.items[0].effects_mut() =
                    vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 100, "random": random}), visible: true }];
                t.type_path_paint = Some(Box::new(paint));
            });
        }
        assert_eq!(found(&mut s, "duplicateObjects", "document"), duplicates, "random {random}");
    }
}

/// Type set twice is a duplicate also when a person set the language of one copy or of a part of it,
/// to the default language that the other was made in. A copy in another language stays.
#[test]
fn doubled_type_is_a_duplicate_whoever_set_its_language() {
    let mut s = session();
    s.prefs.hyphenation_language = "German".into();
    let text = json!({"x": 20, "y": 100, "text": "Total"});
    let base = id_of(&s.execute("text.create", &text).unwrap());
    let doubled = id_of(&s.execute("text.create", &text).unwrap());
    s.execute("text.setRangeStyle", &json!({"id": doubled.0, "start": 0, "end": 2, "language": "de"})).unwrap();
    assert_eq!(found(&mut s, "duplicateObjects", "document"), 1, "a part of it");
    for (language, duplicates) in [("de", 1), ("fr", 0)] {
        s.execute("text.setFormat", &json!({"ids": [doubled.0], "language": language})).unwrap();
        assert_eq!(found(&mut s, "duplicateObjects", "document"), duplicates, "{language}");
    }
    assert!(node(&s, base).is_some());
}

#[test]
fn fix_all_is_one_undo_step() {
    let mut s = session();
    for &kind in KINDS {
        make_issue(&mut s, kind);
    }
    select(&mut s, &[]);
    let total = s.execute("addon.cleanup.check", &json!({})).unwrap()["total"].as_u64().unwrap();
    assert!(total >= 16, "{total}");
    let (steps, doc) = (undo_steps(&s), s.doc().unwrap().doc.clone());
    let r = s.execute("addon.cleanup.fix", &json!({})).unwrap();
    assert_eq!(r["scope"], "document");
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(s.execute("addon.cleanup.check", &json!({})).unwrap()["total"], 0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers, doc.layers);
    assert_eq!(s.doc().unwrap().doc.artboards.len(), doc.artboards.len());
}

#[test]
fn a_long_straight_run_loses_its_inner_anchors_in_one_step() {
    let mut s = session();
    let n: u32 = 5_000;
    let mut pts: Vec<(f64, f64)> = (0..n).map(|i| (10.0 + f64::from(i) * 0.05, 150.0)).collect();
    pts.push((260.0, 190.0));
    let id = line(&mut s, &pts);
    let other = rect(&mut s, 300.0, 20.0, 40.0, 40.0);
    select(&mut s, &[other]);
    let check = s.execute("addon.cleanup.check", &json!({"kinds": ["collinearAnchors"], "scope": "document"})).unwrap();
    assert_eq!(check["total"], n - 2, "{check}");
    assert_eq!(check["findings"][0]["ids"], json!([id.0]));
    let shown = s.execute("addon.cleanup.show", &json!({"kind": "collinearAnchors", "scope": "document"})).unwrap();
    assert_eq!(shown["count"], n - 2);
    assert_eq!(s.doc().unwrap().selection.objects, [id], "Show selects the path");
    select(&mut s, &[other]);
    let (steps, before) = (undo_steps(&s), node(&s, id).unwrap());
    let r = s.execute("addon.cleanup.fix", &json!({"kinds": ["collinearAnchors"], "scope": "document"})).unwrap();
    assert_eq!((r["total"].as_u64(), r["fixed"]["collinearAnchors"].as_u64()), (Some(u64::from(n) - 2), Some(u64::from(n) - 2)));
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(s.doc().unwrap().selection.objects, [other], "Fix keeps the selection");
    let ends: Vec<(f64, f64)> = node(&s, id).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|a| (a.p.x, a.p.y)).collect();
    assert_eq!(ends, [(10.0, 150.0), (10.0 + f64::from(n - 1) * 0.05, 150.0), (260.0, 190.0)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id).unwrap(), before);
}

#[test]
fn the_scope_is_the_selection_or_the_document() {
    let mut s = session();
    let a = path(&mut s, json!([{"x": 30, "y": 30}]), false);
    let b = path(&mut s, json!([{"x": 60, "y": 30}]), false);
    select(&mut s, &[a]);
    let r = s.execute("addon.cleanup.check", &json!({"kinds": ["strayPoints"]})).unwrap();
    assert_eq!((r["scope"].as_str(), r["total"].as_u64()), (Some("selection"), Some(1)));
    assert_eq!(found(&mut s, "strayPoints", "document"), 2);
    s.execute("addon.cleanup.fix", &json!({"kinds": ["strayPoints"]})).unwrap();
    assert!(node(&s, a).is_none() && node(&s, b).is_some(), "only the selection is fixed");
    // Nothing selected: the document.
    let r = s.execute("addon.cleanup.check", &json!({})).unwrap();
    assert_eq!((r["scope"].as_str(), r["total"].as_u64()), (Some("document"), Some(1)));
    assert!(s.execute("addon.cleanup.check", &json!({"scope": "selection"})).is_err(), "nothing selected");
    for bad in [json!({"scope": "page"}), json!({"kinds": ["nope"]}), json!({"kinds": "strayPoints"}), json!({"kinds": [1]})] {
        assert!(s.execute("addon.cleanup.check", &bad).is_err(), "{bad}");
        assert!(s.execute("addon.cleanup.fix", &bad).is_err(), "{bad}");
    }
}

/// A plain group of the one object `id`.
fn group(s: &mut Session, id: NodeId) -> NodeId {
    wrap(s, id, |children| NodeKind::Group { children, clip: false })
}

#[test]
fn unwrapping_selected_groups_keeps_their_places_and_order() {
    let mut s = session();
    let c1 = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let a = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let g1 = group(&mut s, a);
    let c2 = rect(&mut s, 70.0, 10.0, 20.0, 20.0);
    let empty = s
        .edit("t", |d, _| {
            let (parent, i, _) = d.position(c2).unwrap();
            let g = d.alloc_id();
            Ok(d.insert(parent, i + 1, Node::new(g, NodeKind::Group { children: vec![], clip: false }))?)
        })
        .unwrap();
    let c3 = rect(&mut s, 100.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 130.0, 10.0, 20.0, 20.0);
    let inner = group(&mut s, b);
    let outer = group(&mut s, inner);
    let c4 = rect(&mut s, 160.0, 10.0, 20.0, 20.0);
    let x = rect(&mut s, 190.0, 10.0, 20.0, 20.0);
    let unselected = group(&mut s, x);
    assert_eq!(layer_ids(&s), [c1, g1, c2, empty, c3, outer, c4, unselected]);
    select(&mut s, &[c1, g1, c2, empty, c3, outer, c4]);
    let check = s.execute("addon.cleanup.check", &json!({"kinds": ["needlessGroups"], "scope": "selection"})).unwrap();
    let r = s.execute("addon.cleanup.fix", &json!({"kinds": ["needlessGroups"], "scope": "selection"})).unwrap();
    // The inner group is found only once its outer group is gone: on a later pass, as a root.
    assert_eq!(r["fixed"]["needlessGroups"], 4, "{r}");
    assert_eq!(check["total"], 4, "the check finds what Fix fixes: {check}");
    let mut listed: Vec<u64> = check["findings"][0]["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    listed.sort_unstable();
    let mut gone: Vec<u64> = [g1, empty, outer, inner].iter().map(|i| i.0).collect();
    gone.sort_unstable();
    assert_eq!(listed, gone);
    assert_eq!(layer_ids(&s), [c1, a, c2, c3, b, c4, unselected], "each member takes its group's place");
    for id in [g1, empty, outer, inner] {
        assert!(node(&s, id).is_none(), "{id:?} unwrapped");
    }
}

#[test]
fn fix_all_reaches_the_members_of_unwrapped_selected_groups() {
    let mut s = session();
    rect(&mut s, 200.0, 20.0, 80.0, 60.0);
    let below = rect(&mut s, 20.0, 150.0, 30.0, 30.0);
    let copy = s
        .edit("t", |d, _| {
            let mut copy = d.node(below).unwrap().clone();
            copy.id = d.alloc_id();
            let (parent, i, _) = d.position(below).unwrap();
            Ok(d.insert(parent, i + 1, copy)?)
        })
        .unwrap();
    let g = group(&mut s, copy);
    select(&mut s, &[below, g]);
    // The copy sits apart from the object it doubles until its group is unwrapped.
    assert_eq!(found(&mut s, "duplicateObjects", "selection"), 0);
    assert_eq!(found(&mut s, "needlessGroups", "selection"), 1);
    let r = s.execute("addon.cleanup.fix", &json!({"scope": "selection"})).unwrap();
    assert_eq!((r["fixed"]["needlessGroups"].as_u64(), r["fixed"]["duplicateObjects"].as_u64()), (Some(1), Some(1)), "{r}");
    assert!(node(&s, g).is_none() && node(&s, copy).is_none());
    assert!(node(&s, below).is_some());
}

#[test]
fn show_selects_the_objects_with_the_issue() {
    let mut s = session();
    rect(&mut s, 200.0, 20.0, 80.0, 60.0);
    let stray = path(&mut s, json!([{"x": 30, "y": 30}]), false);
    select(&mut s, &[]);
    let r = s.execute("addon.cleanup.show", &json!({"kind": "strayPoints"})).unwrap();
    assert_eq!(r["count"], 1);
    assert_eq!(s.doc().unwrap().selection.objects, [stray]);
    assert!(s.execute("addon.cleanup.show", &json!({"kind": "emptyText", "scope": "document"})).is_err(), "no such issue");
    assert!(s.execute("addon.cleanup.show", &json!({})).is_err() && s.execute("addon.cleanup.show", &json!({"kind": "x"})).is_err());
}

#[test]
fn deep_ungroup_takes_apart_every_level_but_clipping_groups() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let c = rect(&mut s, 70.0, 10.0, 20.0, 20.0);
    select(&mut s, &[b, c]);
    let inner = id_of(&s.execute("object.group", &json!({})).unwrap());
    change(&mut s, inner, |n| n.opacity = 0.5);
    let clipped = rect(&mut s, 100.0, 10.0, 10.0, 10.0);
    let clip = rect(&mut s, 95.0, 5.0, 30.0, 30.0);
    select(&mut s, &[clipped, clip]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let clip_group = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[a, inner, clip_group]);
    let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({})).unwrap();
    assert_eq!(r["ungrouped"], 2);
    assert_eq!(undo_steps(&s), steps + 1);
    let d = &s.doc().unwrap().doc;
    let layer: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(layer, [a, b, c, clip_group]);
    assert!(d.node(outer).is_none() && d.node(inner).is_none());
    assert_eq!(d.node(b).unwrap().opacity, 0.5, "members keep their groups' opacity");
    assert_eq!(s.doc().unwrap().selection.objects.len(), 4);
    // Asked to, clipping groups come apart too, their clipping paths kept as plain paths.
    select(&mut s, &[clip_group]);
    s.execute("addon.cleanup.deepUngroup", &json!({"includeClipGroups": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(clip_group).is_none());
    assert!(matches!(d.node(clip).unwrap().kind, NodeKind::Path { clipping: false, .. }));
}

#[test]
fn deep_ungroup_keeps_hidden_art_hidden_and_locked_art_locked() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let c = rect(&mut s, 70.0, 10.0, 20.0, 20.0);
    let e = rect(&mut s, 100.0, 10.0, 20.0, 20.0);
    select(&mut s, &[b]);
    let hidden = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(&mut s, &[c]);
    let locked = id_of(&s.execute("object.group", &json!({})).unwrap());
    change(&mut s, hidden, |n| n.visible = false);
    change(&mut s, locked, |n| n.locked = true);
    change(&mut s, e, |n| n.locked = true);
    s.edit("t", |d, _| {
        let w = d.alloc_id();
        Ok(d.wrap(&[a, hidden, locked, e], |ch| Node::group(w, ch))?)
    })
    .unwrap();
    let outer = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    select(&mut s, &[outer]);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({})).unwrap();
    assert_eq!(r["ungrouped"], 1);
    assert_eq!(r["ids"], json!([a.0]));
    let d = &s.doc().unwrap().doc;
    let layer: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(layer, [a, hidden, locked, e], "the hidden and locked groups stay whole");
    assert!(!d.node(hidden).unwrap().visible && d.node(b).unwrap().visible);
    assert!(d.node(locked).unwrap().locked && d.node(e).unwrap().locked);
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
    // Named by `ids`, a locked group is taken apart as one undo step; its member becomes locked
    // and is not selected.
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"ids": [locked.0]})).unwrap();
    assert_eq!(r["ungrouped"], 1);
    assert!(node(&s, locked).is_none() && node(&s, c).unwrap().locked);
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(r["ids"], json!([]));
    // With nothing ungrouped, the selection stays and the reply lists it.
    let f = rect(&mut s, 130.0, 10.0, 20.0, 20.0);
    select(&mut s, &[a]);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"ids": [f.0]})).unwrap();
    assert_eq!((r["ids"].clone(), r["ungrouped"].clone()), (json!([a.0]), json!(0)));
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
}

/// Put `ids` inside a new container that `kind` makes of its members.
fn wrap_all(s: &mut Session, ids: &[NodeId], kind: fn(Vec<std::sync::Arc<Node>>) -> NodeKind) -> NodeId {
    s.edit("t", |d, _| {
        let w = d.alloc_id();
        Ok(d.wrap(ids, |c| Node::new(w, kind(c)))?)
    })
    .unwrap()
}

fn plain_group(c: Vec<std::sync::Arc<Node>>) -> NodeKind {
    NodeKind::Group { children: c, clip: false }
}

fn sublayer(c: Vec<std::sync::Arc<Node>>) -> NodeKind {
    NodeKind::Layer {
        color: LayerColor::Preset(0),
        template: false,
        printable: true,
        children: c,
        clip: false,
        preview: true,
        dim_images: None,
        dim_all_art: false,
    }
}

/// Named by `ids`, Deep Ungroup takes apart locked and hidden groups, those nested in a group it
/// names and those in a layer it names (its sublayers included, the layer staying), as one undo
/// step; their members become locked or hidden as the groups were, keep the groups' opacity and are
/// not selected. From the selection those groups stay whole, as do a clipping group and a group on a
/// locked artboard even when named.
#[test]
fn deep_ungroup_named_locked_and_hidden_groups() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let locked = wrap_all(&mut s, &[a], plain_group);
    let hidden = wrap_all(&mut s, &[b], plain_group);
    change(&mut s, locked, |n| n.locked = true);
    change(&mut s, hidden, |n| {
        n.visible = false;
        n.opacity = 0.5;
    });
    select(&mut s, &[locked, hidden]);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({})).unwrap();
    assert_eq!((r["ungrouped"].clone(), undo_steps(&s)), (json!(0), steps), "from the selection, they stay whole");
    assert!(node(&s, locked).is_some() && node(&s, hidden).is_some());
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"ids": [locked.0, hidden.0]})).unwrap();
    assert_eq!((r["ungrouped"].clone(), r["ids"].clone()), (json!(2), json!([])));
    assert_eq!(undo_steps(&s), steps + 1);
    assert!(node(&s, locked).is_none() && node(&s, hidden).is_none());
    let (na, nb) = (node(&s, a).unwrap(), node(&s, b).unwrap());
    assert!(na.locked && na.visible && !nb.visible && !nb.locked);
    assert_eq!(nb.opacity, 0.5);
    assert!(s.doc().unwrap().selection.objects.is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(node(&s, locked).is_some() && !node(&s, a).unwrap().locked && node(&s, b).unwrap().visible);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(node(&s, locked).is_none() && node(&s, a).unwrap().locked);
    // Locked and hidden groups nested in a named group that can be edited.
    let c = rect(&mut s, 70.0, 10.0, 20.0, 20.0);
    let e = rect(&mut s, 100.0, 10.0, 20.0, 20.0);
    let f = rect(&mut s, 130.0, 10.0, 20.0, 20.0);
    let inner_locked = wrap_all(&mut s, &[e], plain_group);
    let inner_hidden = wrap_all(&mut s, &[f], plain_group);
    change(&mut s, inner_locked, |n| n.locked = true);
    change(&mut s, inner_hidden, |n| n.visible = false);
    let outer = wrap_all(&mut s, &[c, inner_locked, inner_hidden], plain_group);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"ids": [outer.0]})).unwrap();
    assert_eq!((r["ungrouped"].clone(), r["ids"].clone()), (json!(3), json!([c.0])));
    assert!(node(&s, e).unwrap().locked && !node(&s, f).unwrap().visible);
    assert_eq!(s.doc().unwrap().selection.objects, [c]);
    // In a named layer and its sublayer; the layers and a clipping group stay.
    let layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let g = rect(&mut s, 10.0, 100.0, 20.0, 20.0);
    let h = rect(&mut s, 40.0, 100.0, 20.0, 20.0);
    let layer_locked = wrap_all(&mut s, &[g], plain_group);
    change(&mut s, layer_locked, |n| n.locked = true);
    let layer_hidden = wrap_all(&mut s, &[h], plain_group);
    change(&mut s, layer_hidden, |n| n.visible = false);
    let sub = wrap_all(&mut s, &[layer_hidden], sublayer);
    let clipped = rect(&mut s, 100.0, 100.0, 10.0, 10.0);
    let clip = rect(&mut s, 95.0, 95.0, 30.0, 30.0);
    select(&mut s, &[clipped, clip]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let clip_group = s.doc().unwrap().selection.objects[0];
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"ids": [layer.0]})).unwrap();
    assert_eq!((r["ungrouped"].clone(), undo_steps(&s)), (json!(2), steps + 1));
    assert!(node(&s, layer_locked).is_none() && node(&s, layer_hidden).is_none());
    assert!(node(&s, layer).is_some() && node(&s, clip_group).is_some());
    assert!(node(&s, g).unwrap().locked && !node(&s, h).unwrap().visible);
    assert_eq!(s.doc().unwrap().doc.parent_of(h), Some(sub));
    // On a locked artboard, a named group stays whole, with the selection as it was.
    let k = rect(&mut s, 10.0, 200.0, 20.0, 20.0);
    let on_board = wrap_all(&mut s, &[k], plain_group);
    let off_board = rect(&mut s, 500.0, 10.0, 20.0, 20.0);
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    select(&mut s, &[off_board]);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"ids": [on_board.0]})).unwrap();
    assert_eq!((r["ungrouped"].clone(), r["ids"].clone(), undo_steps(&s)), (json!(0), json!([off_board.0]), steps));
    assert!(node(&s, on_board).is_some());
    assert_eq!(s.doc().unwrap().selection.objects, [off_board]);
}

/// A clip group that clips by the first of `c`.
fn clipping_group(mut c: Vec<std::sync::Arc<Node>>) -> NodeKind {
    std::sync::Arc::make_mut(&mut c[0]).set_clipping_path(true);
    NodeKind::Group { children: c, clip: true }
}

fn child_ids(s: &Session, id: NodeId) -> Vec<NodeId> {
    node(s, id).unwrap().children().unwrap().iter().map(|c| c.id).collect()
}

/// A group that is the clipping path of a clipping group, and a group inside that path, stay whole
/// with no undo step, `includeClipGroups` or not: without the group, its first object alone would
/// clip. With the clipping group itself taken apart, the groups in its clipping path go too.
#[test]
fn deep_ungroup_keeps_a_group_that_clips() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let art = rect(&mut s, 5.0, 5.0, 100.0, 50.0);
    let inner = wrap_all(&mut s, &[b], plain_group);
    let mask = wrap_all(&mut s, &[a, inner], plain_group);
    let clip = wrap_all(&mut s, &[mask, art], clipping_group);
    assert!(node(&s, mask).unwrap().is_clipping_path());
    for (group, clips) in [(mask, false), (mask, true), (inner, false), (inner, true)] {
        select(&mut s, &[group]);
        let steps = undo_steps(&s);
        let r = s.execute("addon.cleanup.deepUngroup", &json!({"includeClipGroups": clips})).unwrap();
        assert_eq!((r["ungrouped"].clone(), r["ids"].clone(), undo_steps(&s)), (json!(0), json!([group.0]), steps));
        assert_eq!((child_ids(&s, clip), child_ids(&s, mask), child_ids(&s, inner)), (vec![mask, art], vec![a, inner], vec![b]));
    }
    select(&mut s, &[clip]);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"includeClipGroups": true})).unwrap();
    assert_eq!((r["ungrouped"].clone(), r["ids"].clone()), (json!(3), json!([a.0, b.0, art.0])));
}

/// In a named clipping layer, the group that clips the layer stays and the other groups go, as one
/// undo step.
#[test]
fn deep_ungroup_of_a_clipping_layer_keeps_its_clipping_path() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let art = rect(&mut s, 5.0, 5.0, 100.0, 50.0);
    let mask = wrap_all(&mut s, &[a, b], plain_group);
    let above = wrap_all(&mut s, &[art], plain_group);
    change(&mut s, layer, |n| {
        n.set_clips(true);
        std::sync::Arc::make_mut(&mut n.children_mut().unwrap()[0]).set_clipping_path(true);
    });
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.deepUngroup", &json!({"ids": [layer.0]})).unwrap();
    assert_eq!((r["ungrouped"].clone(), r["ids"].clone(), undo_steps(&s)), (json!(1), json!([art.0]), steps + 1));
    assert_eq!((child_ids(&s, layer), child_ids(&s, mask)), (vec![mask, art], vec![a, b]));
    assert!(node(&s, mask).unwrap().is_clipping_path());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(child_ids(&s, layer), [mask, above]);
}

/// Separated clipping paint in the groups taken apart stays out of the bounds that the effects of a
/// layer above them measure: the layer lists the objects left in place of each group, also of a
/// group inside another one.
#[test]
fn deep_ungroup_keeps_separated_clipping_paint_out_of_effect_bounds() {
    for (nested, whole) in [(false, true), (true, true), (true, false)] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let mask = rect(&mut s, 15.0, 15.0, 20.0, 20.0);
        let art = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        let clip = wrap_all(&mut s, &[mask, art], clipping_group);
        let (a, b) = (rect(&mut s, 0.0, 0.0, 20.0, 20.0), rect(&mut s, 30.0, 30.0, 20.0, 20.0));
        let inner = wrap_all(&mut s, &[a, b], plain_group);
        let other = rect(&mut s, 60.0, 60.0, 20.0, 20.0);
        let outer = wrap_all(&mut s, &[inner, other], plain_group);
        let listed = if nested { inner } else { outer };
        change(&mut s, layer, |n| {
            n.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip, paint: vec![listed] }));
        });
        let paint = |s: &Session| node(s, layer).unwrap().clip_paint_bounds().unwrap().paint.clone();
        select(&mut s, &[if whole { outer } else { inner }]);
        s.execute("addon.cleanup.deepUngroup", &json!({})).unwrap();
        assert!(node(&s, inner).is_none());
        let left = if nested { vec![a, b] } else { vec![a, b, other] };
        assert_eq!(paint(&s), left, "nested {nested}, whole {whole}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(paint(&s), [listed]);
    }
}

#[test]
fn rejoin_joins_pieces_within_the_gap_only() {
    let mut s = session();
    let a = line(&mut s, &[(10.0, 10.0), (50.0, 10.0)]);
    let b = line(&mut s, &[(50.05, 10.0), (90.0, 50.0)]);
    let far = line(&mut s, &[(92.0, 50.0), (120.0, 50.0)]);
    select(&mut s, &[a, b, far]);
    let r = s.execute("addon.cleanup.rejoin", &json!({})).unwrap();
    assert_eq!((r["joined"].as_u64(), r["removed"].as_u64()), (Some(1), Some(1)));
    // The topmost piece takes the joined path.
    assert!(node(&s, a).is_none());
    assert_eq!(anchors(&s, b), 3);
    assert_eq!(anchors(&s, far), 2, "beyond the gap");
    select(&mut s, &[b, far]);
    let r = s.execute("addon.cleanup.rejoin", &json!({"gap": 3})).unwrap();
    assert_eq!(r["joined"], 1);
    assert_eq!(anchors(&s, far), 4);
    for bad in [json!({"gap": -1}), json!({"gap": 7}), json!({"gap": "1"})] {
        assert!(s.execute("addon.cleanup.rejoin", &bad).is_err(), "{bad}");
    }
}

/// Named by `ids`, Rejoin Path Pieces takes locked and hidden pieces (in a locked group or layer
/// too) and joins only pieces alike in being hidden and in being locked, whichever is topmost, as one
/// undo step; a locked or hidden path it makes is not selected. From the selection it takes only
/// pieces that can be edited, and compound path members and pieces on a locked artboard stay out.
#[test]
fn rejoin_named_locked_and_hidden_pieces() {
    let mut s = session();
    let a = line(&mut s, &[(10.0, 10.0), (50.0, 10.0)]);
    let b = line(&mut s, &[(50.05, 10.0), (90.0, 10.0)]);
    let g = wrap_all(&mut s, &[a, b], plain_group);
    change(&mut s, g, |n| n.locked = true);
    select(&mut s, &[g]);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.rejoin", &json!({})).unwrap();
    assert_eq!((r["joined"].clone(), undo_steps(&s)), (json!(0), steps), "from the selection, none is taken");
    let r = s.execute("addon.cleanup.rejoin", &json!({"ids": [g.0]})).unwrap();
    assert_eq!((r["joined"].clone(), r["removed"].clone(), r["ids"].clone()), (json!(1), json!(1), json!([b.0])));
    assert_eq!(undo_steps(&s), steps + 1);
    assert!(node(&s, a).is_none() && anchors(&s, b) == 3);
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the locked path is not selected");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(node(&s, a).is_some() && anchors(&s, b) == 2);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(node(&s, a).is_none() && anchors(&s, b) == 3);
    // A shown piece and two hidden ones, the hidden on top: only the hidden pair joins.
    let c = line(&mut s, &[(10.0, 40.0), (50.0, 40.0)]);
    let e = line(&mut s, &[(50.05, 40.0), (90.0, 40.0)]);
    let h = line(&mut s, &[(90.05, 40.0), (130.0, 40.0)]);
    change(&mut s, e, |n| n.visible = false);
    change(&mut s, h, |n| n.visible = false);
    let r = s.execute("addon.cleanup.rejoin", &json!({"ids": [c.0, e.0, h.0]})).unwrap();
    assert_eq!((r["joined"].clone(), r["removed"].clone(), r["ids"].clone()), (json!(1), json!(1), json!([h.0])));
    assert!(node(&s, e).is_none() && anchors(&s, c) == 2 && anchors(&s, h) == 3);
    assert!(!node(&s, h).unwrap().visible && node(&s, c).unwrap().visible);
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the hidden path is not selected");
    // An unlocked piece under a locked one, and a hidden piece under a shown one: none joins.
    let k = line(&mut s, &[(10.0, 70.0), (50.0, 70.0)]);
    let m = line(&mut s, &[(50.05, 70.0), (90.0, 70.0)]);
    let n = line(&mut s, &[(10.0, 100.0), (50.0, 100.0)]);
    let o = line(&mut s, &[(50.05, 100.0), (90.0, 100.0)]);
    change(&mut s, m, |x| x.locked = true);
    change(&mut s, n, |x| x.visible = false);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.rejoin", &json!({"ids": [k.0, m.0, n.0, o.0]})).unwrap();
    assert_eq!((r["joined"].clone(), r["removed"].clone(), undo_steps(&s)), (json!(0), json!(0), steps));
    assert!([k, m, n, o].iter().all(|id| anchors(&s, *id) == 2));
    // Named pieces in a locked layer join; members of a compound path stay out.
    let layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
    let p = line(&mut s, &[(10.0, 130.0), (50.0, 130.0)]);
    let q = line(&mut s, &[(50.05, 130.0), (90.0, 130.0)]);
    let u = line(&mut s, &[(10.0, 160.0), (50.0, 160.0)]);
    let v = line(&mut s, &[(50.05, 160.0), (90.0, 160.0)]);
    wrap_all(&mut s, &[u, v], |c| NodeKind::Compound { children: c, rule: FillRule::NonZero });
    let w = line(&mut s, &[(10.0, 200.0), (50.0, 200.0)]);
    let x = line(&mut s, &[(50.05, 200.0), (90.0, 200.0)]);
    change(&mut s, layer, |l| l.locked = true);
    let r = s.execute("addon.cleanup.rejoin", &json!({"ids": [p.0, q.0, u.0, v.0]})).unwrap();
    assert_eq!((r["joined"].clone(), r["ids"].clone()), (json!(1), json!([q.0])));
    assert!(node(&s, p).is_none() && anchors(&s, u) == 2 && anchors(&s, v) == 2);
    // On a locked artboard, named pieces stay as they are.
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.rejoin", &json!({"ids": [w.0, x.0]})).unwrap();
    assert_eq!((r["joined"].clone(), undo_steps(&s)), (json!(0), steps));
    assert!(node(&s, w).is_some() && node(&s, x).is_some());
}
