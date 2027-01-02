//! Layer clipping masks (M3.75): the Layers panel button makes the top object of the current layer
//! (or of the selected group) clip the rest, and pressing it again releases the mask.

use serde_json::json;

use crate::tests_clip::{assert_outputs_agree, hit, id_of, opaque, render, select, session};
use crate::*;

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn toggle(s: &mut Session) -> bool {
    s.execute("layer.clippingMask.toggle", &json!({})).unwrap()["clip"].as_bool().unwrap()
}

fn layer(s: &Session) -> vectorcraft_doc::Node {
    let st = s.doc().unwrap();
    st.doc.node(st.current_layer().unwrap()).unwrap().clone()
}

/// A full-page square under a 50 × 50 square at 25..75 (the clip to be), nothing selected.
fn art_and_clip(s: &mut Session) -> (NodeId, NodeId) {
    let art = rect(s, 0.0, 0.0, 100.0, 100.0);
    let clip = rect(s, 25.0, 25.0, 50.0, 50.0);
    s.execute("select.none", &json!({})).unwrap();
    (art, clip)
}

#[test]
fn the_top_object_clips_the_layer_and_pressing_again_releases_it() {
    let mut s = session();
    let (art, clip) = art_and_clip(&mut s);
    assert!(toggle(&mut s));
    let l = layer(&s);
    assert!(l.clips());
    // The clipping path loses its paint and stays on top; art added later goes over it and is
    // clipped too.
    let c = l.children().unwrap().last().unwrap();
    assert_eq!(c.id, clip);
    assert!(c.appearance.fill_paint().is_none() && matches!(c.kind, NodeKind::Path { clipping: true, .. }));
    let r = render(&s);
    assert!(opaque(&r, 50, 50) && !opaque(&r, 10, 10));
    // Clicks only reach the art inside the clip.
    assert_eq!(hit(&s, 50.0, 50.0), Some(art));
    assert_eq!(hit(&s, 10.0, 10.0), None);
    rect(&mut s, 0.0, 80.0, 100.0, 20.0);
    assert!(!opaque(&render(&s), 50, 90), "new art is clipped");
    // Again: released, the clipping path stays unpainted.
    s.execute("select.none", &json!({})).unwrap();
    assert!(!toggle(&mut s));
    let l = layer(&s);
    assert!(!l.clips());
    let c = l.children().unwrap().iter().find(|c| c.id == clip).unwrap();
    assert!(c.appearance.fill_paint().is_none() && matches!(c.kind, NodeKind::Path { clipping: false, .. }));
    let r = render(&s);
    assert!(opaque(&r, 10, 10) && opaque(&r, 50, 90));
}

#[test]
fn making_a_layer_clipping_mask_is_one_undo_step() {
    let mut s = session();
    let (_, clip) = art_and_clip(&mut s);
    let before = layer(&s);
    toggle(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(layer(&s), before, "the clip path is back on top with its paint");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(layer(&s).clips());
    assert_eq!(layer(&s).children().unwrap().last().unwrap().id, clip);
    assert_eq!(layer(&s).clipping_path().map(|n| n.id), Some(clip));
}

#[test]
fn layer_clipping_masks_save_and_export() {
    let mut s = session();
    art_and_clip(&mut s);
    toggle(&mut s);
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert!(back.layers[0].clips());
    assert_eq!(back, **doc);
    // An unclipped layer writes no `clip` key (older files stay as they were).
    let plain = String::from_utf8(vectorcraft_format::save(&session().doc().unwrap().doc, false)).unwrap();
    assert!(!plain.contains("\"clip\""), "{plain}");
    // SVG and PDF clip the same way as the canvas.
    assert_outputs_agree(&mut s, &[(50, 50), (10, 10), (30, 30), (80, 80), (74, 26)]);
}

#[test]
fn a_selected_group_becomes_a_clip_group() {
    let mut s = session();
    let (art, clip) = art_and_clip(&mut s);
    select(&mut s, &[art, clip]);
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(&mut s, &[g]);
    assert!(toggle(&mut s));
    let n = s.doc().unwrap().doc.node(g).unwrap().clone();
    assert!(matches!(n.kind, NodeKind::Group { clip: true, .. }));
    assert_eq!(n.children().unwrap().last().unwrap().id, clip);
    assert!(!layer(&s).clips(), "the layer is left alone");
    assert!(!opaque(&render(&s), 10, 10));
    assert!(!toggle(&mut s));
    assert!(!s.doc().unwrap().doc.node(g).unwrap().clips());
}

#[test]
fn the_top_object_must_be_able_to_clip() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 50.0, 50.0);
    let b = rect(&mut s, 50.0, 50.0, 50.0, 50.0);
    select(&mut s, &[a, b]);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let before = layer(&s);
    assert!(s.execute("layer.clippingMask.toggle", &json!({})).is_err(), "a group on top");
    assert_eq!(layer(&s), before);
    // An explicit id picks the layer even with a group selected.
    let l = before.id;
    let sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": l.0})).unwrap());
    assert_eq!(s.doc().unwrap().doc.node(l).unwrap().children().unwrap().last().unwrap().id, sub, "on top of the layer's contents");
    let err = s.execute("layer.clippingMask.toggle", &json!({"id": sub.0}));
    assert!(err.is_err(), "an empty sublayer has nothing to clip by");
}

/// Two overlapping squares at `x`, selected.
fn squares(s: &mut Session, x: f64) -> [NodeId; 2] {
    let pair = [rect(s, x, 20.0, 30.0, 40.0), rect(s, x + 20.0, 20.0, 30.0, 40.0)];
    select(s, &pair);
    pair
}

/// Runs `command`, which makes a new object → its id.
fn made(s: &mut Session, command: &str, params: serde_json::Value) -> NodeId {
    id_of(&s.execute(command, &params).unwrap())
}

/// Makes group `id` the generated art of a plug-in.
fn generate(s: &mut Session, id: NodeId) {
    s.edit("Generated Art", |d, _| {
        let settings = vectorcraft_doc::generated::GeneratedArt::new("test.plugin", "Test", serde_json::Map::new());
        d.node_mut(id).unwrap().extras_mut().generated = Some(Box::new(settings));
        Ok(())
    })
    .unwrap();
}

/// The Layers panel's button and `layer.clippingMask.toggle` make no mask in a group that draws its contents from a source
/// or from settings of its own, nor in a group inside one. Object > Clipping Mask > Make refuses the members of such a
/// group for the same reason.
#[test]
fn no_clipping_mask_is_made_in_a_group_that_draws_its_own_contents() {
    let mut s = session();
    let plain = {
        squares(&mut s, 0.0);
        made(&mut s, "object.group", json!({}))
    };
    squares(&mut s, 100.0);
    let paint = made(&mut s, "livePaint.make", json!({}));
    squares(&mut s, 200.0);
    let shaper = made(&mut s, "shaper.scribble", json!({"points": [[215, 40], [240, 40]]}));
    let inner = squares(&mut s, 300.0);
    let member = made(&mut s, "object.group", json!({}));
    let front = rect(&mut s, 340.0, 20.0, 30.0, 40.0);
    select(&mut s, &[member, front]);
    let shape = made(&mut s, "object.compoundShape.make", json!({}));
    let params = json!({"type": "column", "x": 100, "y": 200, "width": 300, "height": 200, "csv": ",2024\nQ1,3\nQ2,5"});
    let graph = made(&mut s, "graph.create", params);
    let dimension = made(&mut s, "dimension.create", json!({"a": [20, 250], "b": [120, 250]}));
    let flare = made(&mut s, "shape.flare", json!({"cx": 60, "cy": 220, "diameter": 20}));
    let (path, bead) = (rect(&mut s, 20.0, 150.0, 60.0, 40.0), rect(&mut s, 150.0, 150.0, 8.0, 8.0));
    let beads = made(&mut s, "object.objectsOnPath.attach", json!({"path": path.0, "ids": [bead.0]}));
    let drawn = squares(&mut s, 400.0);
    let generated = made(&mut s, "object.group", json!({}));
    generate(&mut s, generated);
    // A black square on white, traced.
    let image = vectorcraft_trace::Raster::from_fn(60, 60, |x, y| {
        if (20..40).contains(&x) && (20..40).contains(&y) { [0, 0, 0, 255] } else { [255, 255, 255, 255] }
    });
    let image = vectorcraft_format::base64_encode(&image.encode_png());
    let image = s.execute("file.place", &json!({"name": "square.png", "dataBase64": image})).unwrap()["ids"][0].clone();
    let tracing = made(&mut s, "imageTrace.make", json!({"id": image}));

    let (before, steps) = (layer(&s), s.doc().unwrap().history.undo.len());
    for (group, members, says) in [
        (graph, None, "is a graph"),
        (shaper, None, "is a Shaper group"),
        (paint, None, "is a Live Paint group"),
        (shape, Some([member, front]), "is a compound shape"),
        (member, Some(inner), "is inside a compound shape"),
        (tracing, None, "is an Image Trace object"),
        (dimension, None, "is a dimension"),
        (flare, None, "is a flare"),
        (beads, Some([path, bead]), "is an Objects on Path group"),
        (generated, Some(drawn), "is a plug-in's generated art"),
    ] {
        select(&mut s, &[group]);
        assert!(!cmd::can_toggle_layer_clip(s.doc().unwrap()), "{says}");
        let why = s.execute("layer.clippingMask.toggle", &json!({})).unwrap_err().to_string();
        assert!(why.contains(says), "{says}: {why}");
        if let Some(members) = members {
            select(&mut s, &members);
            let why = s.execute("object.clippingMask.make", &json!({})).unwrap_err().to_string();
            assert!(why.contains(says), "the members, {says}: {why}");
        }
        assert_eq!(layer(&s), before, "{says}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{says}");
    }
    // Such a group is no clipping path for other objects.
    for (group, says) in [(flare, "is a flare"), (beads, "is an Objects on Path group")] {
        select(&mut s, &[plain, group]);
        let why = s.execute("object.clippingMask.make", &json!({})).unwrap_err().to_string();
        assert!(why.contains(says), "on top, {says}: {why}");
        assert_eq!(layer(&s), before, "on top, {says}");
    }
    select(&mut s, &[plain]);
    assert!(cmd::can_toggle_layer_clip(s.doc().unwrap()), "a plain group");
    assert!(toggle(&mut s));
}

/// A mask that is already in a plug-in's generated art is released, in the group itself and in a group inside it.
#[test]
fn a_clipping_mask_in_generated_art_is_released() {
    for nested in [false, true] {
        let mut s = session();
        squares(&mut s, 0.0);
        let clip = made(&mut s, "object.clippingMask.make", json!({}));
        let generated = if nested {
            let beside = rect(&mut s, 60.0, 20.0, 30.0, 40.0);
            select(&mut s, &[clip, beside]);
            made(&mut s, "object.group", json!({}))
        } else {
            clip
        };
        generate(&mut s, generated);
        select(&mut s, &[clip]);
        assert!(cmd::can_toggle_layer_clip(s.doc().unwrap()), "nested: {nested}");
        assert!(!toggle(&mut s), "nested: {nested}");
        assert!(!s.doc().unwrap().doc.node(clip).unwrap().clips(), "nested: {nested}");
    }
}

#[test]
fn send_to_back_in_a_clipping_layer_goes_below_the_clipping_path_which_still_clips() {
    // #3188, for a clipping layer: the art went under the clipping path and became the clip. Now
    // it goes under it, and the layer still clips by the same path.
    let mut s = session();
    let (art, clip) = art_and_clip(&mut s);
    assert!(toggle(&mut s));
    let top = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    select(&mut s, &[top]);
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let ids: Vec<NodeId> = layer(&s).children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(ids, [top, art, clip]);
    assert_eq!(layer(&s).clipping_path().map(|c| c.id), Some(clip));
    let r = render(&s);
    assert!(opaque(&r, 50, 50) && opaque(&r, 30, 30), "the art inside the clip still shows");
    assert!(!opaque(&r, 10, 10), "and is still clipped");
}
