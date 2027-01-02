//! A path that is a key of a blend stays one key when a command cuts it into pieces: the keys stay
//! where the blend draws them, and the blend makes no steps between the pieces.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::hit::drawn_object;
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn path(s: &mut Session, d: &str) -> NodeId {
    id_of(&s.execute("path.create", &json!({"d": d})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

/// An open zigzag. Its bounds stay without its middle anchor.
const ZIGZAG: &str = "M320 100 L335 120 L350 100 L365 120 L380 100";
/// A closed path.
const BOX: &str = "M320 90 L380 90 L380 130 L320 130 Z";

/// The path `d` as the middle one of three keys of a blend: the blend, then its keys.
fn blend_of_three(s: &mut Session, d: &str) -> (NodeId, [NodeId; 3]) {
    let keys = [path(s, "M90 100 L110 100 L110 120 Z"), path(s, d), path(s, "M590 100 L610 100 L610 120 Z")];
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": keys.map(|k| k.0), "steps": 2, "orientation": "path"})).unwrap());
    (g, keys)
}

/// [`blend_of_three`] on a curved spine from Replace Spine, which turns its middle key.
fn placed_blend(s: &mut Session, d: &str) -> (NodeId, [NodeId; 3]) {
    let (g, keys) = blend_of_three(s, d);
    let spine = path(s, "M100 500 C100 200 600 200 600 500");
    select(s, &[g, spine]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    assert!(drawn(s, keys[1]).height() > 50.0 && node(s, keys[1]).geometric_bounds().unwrap().height() < 50.0, "the spine turns the key");
    (g, keys)
}

/// The bounds of object `id` where the canvas draws it.
fn drawn(s: &Session, id: NodeId) -> Rect {
    drawn_object(&s.doc().unwrap().doc, id).unwrap().geometric_bounds().unwrap()
}

fn keys_of(s: &Session, g: NodeId) -> Vec<NodeId> {
    node(s, g).children().unwrap().iter().map(|c| c.id).collect()
}

/// How many objects the blend draws, its keys included.
fn made(s: &Session, g: NodeId) -> usize {
    vectorcraft_doc::live::expand_live(&node(s, g)).len()
}

#[track_caller]
fn assert_near(at: Rect, want: Rect, why: &str) {
    let off = [at.x0 - want.x0, at.y0 - want.y0, at.x1 - want.x1, at.y1 - want.y1];
    assert!(off.iter().all(|d| d.abs() < 1e-3), "{why}: {at:?}, not {want:?}");
}

/// Runs `cut` on the middle key of a placed blend and checks that the blend keeps its three keys
/// where they were drawn, that the middle one holds `pieces` subpaths, and that one undo step takes
/// the cut back.
#[track_caller]
fn assert_one_key(d: &str, name: &str, pieces: usize, cut: impl Fn(&mut Session, NodeId)) {
    let mut s = session();
    let (g, keys) = placed_blend(&mut s, d);
    let (blend, places, objects) = (node(&s, g), keys.map(|k| drawn(&s, k)), made(&s, g));
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    select(&mut s, &[keys[1]]);
    let before = steps(&s);
    cut(&mut s, keys[1]);
    let now = keys_of(&s, g);
    assert_eq!(now.len(), 3, "{name}: the blend keeps its keys");
    assert_eq!((now[0], now[2]), (keys[0], keys[2]), "{name}");
    for (id, place) in now.iter().zip(places) {
        assert_near(drawn(&s, *id), place, name);
    }
    let subpaths = match &node(&s, now[1]).kind {
        NodeKind::Path { path, .. } => path.subpaths.len(),
        NodeKind::Compound { children, .. } => children.iter().map(|c| c.path_data().unwrap().subpaths.len()).sum(),
        _ => 0,
    };
    assert_eq!(subpaths, pieces, "{name}: the pieces");
    assert_eq!(made(&s, g), objects, "{name}: no steps between the pieces");
    assert_eq!(steps(&s), before + 1, "{name}: one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, g), blend, "{name}: undone");
}

/// Direct-selects anchor `a` of path `id`.
fn pick(s: &mut Session, id: NodeId, a: usize) {
    s.execute("select.anchorsMany", &json!({"items": [{"id": id.0, "anchors": [[0, a]]}], "mode": "set"})).unwrap();
}

/// The stored point halfway along segment `seg` of path `id`.
fn on_segment(s: &Session, id: NodeId, seg: usize) -> Point {
    let n = node(s, id);
    let a = &n.path_data().unwrap().subpaths[0].anchors;
    a[seg].p.midpoint(a[(seg + 1) % a.len()].p)
}

#[test]
fn deleting_an_anchor_or_a_segment_of_a_key_keeps_one_key() {
    for command in ["path.deleteAnchors", "edit.clear", "edit.cut"] {
        assert_one_key(ZIGZAG, command, 2, |s, key| {
            pick(s, key, 2);
            s.execute(command, &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, vec![key], "{command}: what remains is selected");
        });
    }
    assert_one_key(ZIGZAG, "path.editSegment", 2, |s, key| {
        s.execute("path.editSegment", &json!({"id": key.0, "segment": 1, "operation": "delete"})).unwrap();
    });
}

/// Scissors and Cut Path leave one of the two ends of the cut selected, in the key they cut.
#[test]
fn cutting_a_key_at_an_anchor_keeps_one_key() {
    assert_one_key(ZIGZAG, "path.split", 2, |s, key| {
        assert_eq!(s.execute("path.split", &json!({"id": key.0, "anchor": 2})).unwrap()["ids"], json!([key.0]));
        assert_eq!(s.doc().unwrap().selection.anchors, [(key, [(1, 0)].into())].into());
    });
    assert_one_key(ZIGZAG, "path.cutAtAnchors", 2, |s, key| {
        pick(s, key, 2);
        assert_eq!(s.execute("path.cutAtAnchors", &json!({})).unwrap()["ids"], json!([key.0]));
        assert_eq!(s.doc().unwrap().selection.anchors, [(key, [(1, 0)].into())].into());
    });
}

#[test]
fn erasing_and_slicing_a_key_keeps_one_key() {
    assert_one_key(ZIGZAG, "path.eraseSegments", 2, |s, key| {
        let p = on_segment(s, key, 1);
        s.execute("path.eraseSegments", &json!({"points": [[p.x, p.y]], "width": 4})).unwrap();
    });
    for (d, name) in [(ZIGZAG, "path.lineCut, open"), (BOX, "path.lineCut, closed")] {
        assert_one_key(d, name, 2, |s, key| {
            let x = node(s, key).geometric_bounds().unwrap().center().x + 5.0;
            s.execute("path.lineCut", &json!({"from": [x, 0], "to": [x, 600]})).unwrap();
        });
    }
    assert_one_key(BOX, "path.knife", 2, |s, key| {
        let x = node(s, key).geometric_bounds().unwrap().center().x;
        s.execute("path.knife", &json!({"points": [[x, 0], [x, 600]]})).unwrap();
    });
    assert_one_key(BOX, "path.eraseRegion", 2, |s, key| {
        let x = node(s, key).geometric_bounds().unwrap().center().x;
        s.execute("path.eraseRegion", &json!({"points": [[x, 0], [x, 600]], "size": 4})).unwrap();
    });
    assert_one_key(ZIGZAG, "addon.pathtools.divideDashes", 5, |s, _| {
        // Four segments of 25 pt each.
        s.execute("addon.pathtools.divideDashes", &json!({"dash": 20})).unwrap();
    });
}

/// Divide Objects Below leaves a key its id, its name, its axes and a gradient that fits it.
#[test]
fn dividing_a_key_below_a_path_keeps_one_key() {
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, BOX);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    s.edit("Name", |d, _| {
        let n = d.node_mut(keys[1]).unwrap();
        (n.name, n.bbox_angle) = (Some("Key".into()), 30.0);
        n.appearance.set_fill(gradient.clone());
        Ok(())
    })
    .unwrap();
    let (places, objects) = (keys.map(|k| drawn(&s, k)), made(&s, g));
    let cutter = path(&mut s, "M350 50 L450 50 L450 200 L350 200 Z");
    select(&mut s, &[cutter]);
    let r = s.execute("object.path.divideObjectsBelow", &json!({})).unwrap();
    assert_eq!((keys_of(&s, g), made(&s, g)), (keys.to_vec(), objects));
    assert_eq!(r["ids"], json!([keys[1].0]));
    for (id, place) in keys.iter().zip(places) {
        assert_near(drawn(&s, *id), place, "the keys stay in place");
    }
    let key = node(&s, keys[1]);
    assert_eq!((key.name.as_deref(), key.bbox_angle), (Some("Key"), 30.0));
    assert_eq!(key.path_data().unwrap().subpaths.len(), 2);
    assert_eq!(key.appearance.fill_paint(), gradient);
}

/// A trim or a split where other paths cross a key keeps the key, and the key anchor on it follows
/// its anchor to the piece that holds it.
#[test]
fn crossings_cut_a_key_into_subpaths_and_the_key_anchor_follows() {
    for (command, pieces) in [("addon.pathtools.trim", 2), ("addon.pathtools.crossings", 3)] {
        let mut s = session();
        let (g, keys) = blend_of_three(&mut s, "M320 100 L380 100");
        let (a, b) = (path(&mut s, "M340 50 L340 150"), path(&mut s, "M360 50 L360 150"));
        select(&mut s, &[keys[1]]);
        s.doc_mut().unwrap().selection.key_anchor = Some((keys[1], (0, 1)));
        let params = if pieces == 2 { json!({"at": [350, 100]}) } else { json!({"cut": true, "ids": [keys[1].0, a.0, b.0]}) };
        s.execute(command, &params).unwrap();
        assert_eq!(keys_of(&s, g), keys, "{command}");
        assert_eq!(node(&s, keys[1]).path_data().unwrap().subpaths.len(), pieces, "{command}");
        assert_eq!(s.doc().unwrap().selection.key_anchor, Some((keys[1], (pieces - 1, 1))), "{command}");
    }
}

/// Pieces with paint of their own go in one group in the place of the key.
#[test]
fn pieces_of_a_key_with_different_paint_become_one_group() {
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    // The dashes lie above the fill they leave on the path.
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, BOX);
    let objects = made(&s, g);
    select(&mut s, &[keys[1]]);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2, "dash": [10, 5]})).unwrap();
    s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    let now = keys_of(&s, g);
    assert_eq!((now.len(), made(&s, g)), (3, objects));
    let group = node(&s, now[1]);
    assert!(matches!(group.kind, NodeKind::Group { clip: false, .. }));
    let parts = group.children().unwrap();
    assert!(parts.len() > 2 && parts[0].id == keys[1], "the filled path and its dashes");

    // A click of the Shape Builder on the top side gives that side the color.
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, BOX);
    select(&mut s, &[keys[1]]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let before = node(&s, g);
    let r = s.execute("shapeBuilder.merge", &json!({"points": [[350, 89]], "splitStroke": true, "fill": "#ff0000"})).unwrap();
    let now = keys_of(&s, g);
    assert_eq!((now.len(), made(&s, g)), (3, objects));
    assert_eq!(s.doc().unwrap().selection.objects, vec![now[1]]);
    let group = node(&s, now[1]);
    let sides = group.children().unwrap();
    assert_eq!(sides.len(), 2);
    assert_eq!(sides[0].id, keys[1], "the rest of the path keeps its id");
    assert_eq!(r["split"], json!(sides[1].id.0));
    assert_eq!(sides[1].appearance.stroke_paint(), red);
    assert_ne!(sides[0].appearance.stroke_paint(), red, "the other sides keep their paint");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, g), before, "one undo step");
}

/// The Shape Builder deletes the middle of an open key: the two ends that stay are one key.
#[test]
fn deleting_the_middle_of_a_key_with_the_shape_builder_keeps_one_key() {
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, "M320 100 L380 100");
    let objects = made(&s, g);
    let (a, b) = (path(&mut s, "M340 50 L340 150"), path(&mut s, "M360 50 L360 150"));
    select(&mut s, &[keys[1], a, b]);
    s.execute("shapeBuilder.merge", &json!({"points": [[350, 100]], "erase": true})).unwrap();
    let now = keys_of(&s, g);
    assert_eq!((now.len(), made(&s, g)), (3, objects));
    let key = node(&s, now[1]);
    let mut ends: Vec<Vec<f64>> = key.path_data().unwrap().subpaths.iter().map(|sp| sp.anchors.iter().map(|a| a.p.x).collect()).collect();
    ends.iter_mut().for_each(|xs| xs.sort_by(f64::total_cmp));
    assert_eq!(ends, [[320.0, 340.0], [360.0, 380.0]]);
}

/// Pieces that look alike are one path, so the blend still steps between paths.
#[test]
fn pieces_of_a_key_that_look_alike_become_one_path() {
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, "M320 100 L380 100");
    let objects = made(&s, g);
    select(&mut s, &[keys[1]]);
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2, "dash": [10, 5]})).unwrap();
    let r = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    assert_eq!((keys_of(&s, g), made(&s, g)), (keys.to_vec(), objects));
    assert_eq!((&r["ids"], &r["dashes"]), (&json!([keys[1].0]), &json!(4)));
    assert_eq!(s.doc().unwrap().selection.objects, vec![keys[1]]);
    assert_eq!(node(&s, keys[1]).path_data().unwrap().subpaths.len(), 4);

    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, BOX);
    select(&mut s, &[keys[1]]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let r = s.execute("shapeBuilder.merge", &json!({"points": [[350, 89]], "splitStroke": true})).unwrap();
    assert_eq!(keys_of(&s, g), keys);
    assert_eq!(r["split"], json!(keys[1].0));
    assert_eq!(node(&s, keys[1]).path_data().unwrap().subpaths.len(), 2);

    // The middle run of an open path leaves two contours of it.
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, ZIGZAG);
    select(&mut s, &[keys[1]]);
    let p = on_segment(&s, keys[1], 1);
    s.execute("shapeBuilder.merge", &json!({"points": [[p.x, p.y]], "splitStroke": true})).unwrap();
    assert_eq!(keys_of(&s, g), keys);
    assert_eq!(node(&s, keys[1]).path_data().unwrap().subpaths.len(), 3);
}

/// A key of which one piece is left keeps its id and its name too.
#[test]
fn a_key_with_one_piece_left_keeps_its_id() {
    let named = |s: &mut Session, id: NodeId| {
        s.edit("Name", |d, _| {
            d.node_mut(id).unwrap().name = Some("Key".into());
            Ok(())
        })
        .unwrap();
    };
    // A path shorter than its dash.
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, "M320 100 L328 100");
    named(&mut s, keys[1]);
    select(&mut s, &[keys[1]]);
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2, "dash": [10, 5]})).unwrap();
    let r = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    assert_eq!((&r["ids"], &r["dashes"]), (&json!([keys[1].0]), &json!(1)));
    assert_eq!(keys_of(&s, g), keys);
    assert_eq!(node(&s, keys[1]).name.as_deref(), Some("Key"));

    // One half of a key deleted with the Shape Builder.
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, BOX);
    named(&mut s, keys[1]);
    let line = path(&mut s, "M350 50 L350 150");
    select(&mut s, &[keys[1], line]);
    s.execute("shapeBuilder.merge", &json!({"points": [[335, 110]], "erase": true})).unwrap();
    assert_eq!(keys_of(&s, g), keys);
    let key = node(&s, keys[1]);
    assert_eq!((key.name.as_deref(), key.geometric_bounds()), (Some("Key"), Some(Rect::new(350.0, 90.0, 380.0, 130.0))));
}

/// A merge with the Shape Builder inside a key leaves it one path, which the response names.
#[test]
fn merging_a_region_of_a_key_with_the_shape_builder_keeps_one_key() {
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, BOX);
    let objects = made(&s, g);
    s.edit("Name", |d, _| {
        d.node_mut(keys[1]).unwrap().name = Some("Key".into());
        Ok(())
    })
    .unwrap();
    let line = path(&mut s, "M350 50 L350 150");
    select(&mut s, &[keys[1], line]);
    let r = s.execute("shapeBuilder.merge", &json!({"points": [[335, 110]]})).unwrap();
    assert_eq!((keys_of(&s, g), made(&s, g)), (keys.to_vec(), objects));
    assert_eq!(r["merged"], json!(keys[1].0));
    let key = node(&s, keys[1]);
    assert_eq!((key.path_data().unwrap().subpaths.len(), key.name.as_deref()), (2, Some("Key")));
}

/// A run takes the gradient the key has too: each piece fits it to its own bounds, so they differ.
#[test]
fn a_run_of_a_key_takes_the_gradient_the_key_has() {
    let mut s = session();
    let (g, keys) = blend_of_three(&mut s, BOX);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    s.edit("Stroke", |d, _| {
        d.node_mut(keys[1]).unwrap().appearance.set_stroke(gradient.clone());
        Ok(())
    })
    .unwrap();
    select(&mut s, &[keys[1]]);
    s.paint.fill = gradient.clone();
    let r = s.execute("shapeBuilder.merge", &json!({"points": [[350, 89]], "splitStroke": true, "pickColorFrom": "swatches"})).unwrap();
    assert_eq!(keys_of(&s, g).len(), 3);
    let run = node(&s, NodeId(r["split"].as_u64().unwrap()));
    assert_eq!(run.appearance.stroke_paint(), gradient);
    assert_eq!(run.path_data().unwrap().subpaths.len(), 1);
    assert_ne!(node(&s, keys[1]).appearance.stroke_paint(), gradient, "the rest keeps its gradient where it was");
}

/// A path inside a group that is a key is cut into paths of that group, as anywhere else.
#[test]
fn a_path_inside_a_group_key_is_cut_into_paths_of_the_group() {
    let mut s = session();
    let (a, b) = (path(&mut s, ZIGZAG), path(&mut s, "M320 140 L380 140"));
    select(&mut s, &[a, b]);
    let key = id_of(&s.execute("object.group", &json!({})).unwrap());
    let other = path(&mut s, "M590 100 L610 100 L610 120 Z");
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [key.0, other.0], "steps": 2})).unwrap());
    pick(&mut s, a, 2);
    s.execute("path.deleteAnchors", &json!({})).unwrap();
    assert_eq!(keys_of(&s, g), [key, other]);
    assert_eq!(node(&s, key).children().unwrap().len(), 3);
}
