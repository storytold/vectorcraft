//! Fill and stroke commands on a selected blend change its key objects, as on a group, so the
//! steps follow the keys and the blend gets no paint row of its own (#12843).

use serde_json::{Value, json};
use vectorcraft_color::{Color, GradientKind, Paint};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_tools::Overlay;

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn sel(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

/// Two squares with red and blue 1 pt strokes, blended in 3 steps and selected: (blend, keys).
fn blend(s: &mut Session) -> (NodeId, [NodeId; 2]) {
    let mut keys = [NodeId(0); 2];
    for (k, (x, color)) in keys.iter_mut().zip([(0.0, "#ff0000"), (100.0, "#0000ff")]) {
        *k = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap());
        s.execute("paint.setStroke", &json!({"ids": [k.0], "color": color})).unwrap();
        s.execute("stroke.set", &json!({"ids": [k.0], "weight": 1})).unwrap();
    }
    let b = id_of(&s.execute("object.blend.make", &json!({"ids": [keys[0].0, keys[1].0], "steps": 3})).unwrap());
    sel(s, &[b]);
    (b, keys)
}

fn weight(s: &Session, id: NodeId) -> Option<f64> {
    node(s, id).appearance.stroke().map(|l| l.width)
}

/// The leaves of the group that Expand made of blend `b`.
fn expanded_leaves(s: &mut Session, b: NodeId) -> Vec<Node> {
    sel(s, &[b]);
    s.execute("object.blend.expand", &json!({})).unwrap();
    let g = node(s, b);
    assert!(matches!(g.kind, NodeKind::Group { .. }), "Expand made a group");
    assert!(g.appearance.stroke().is_none(), "the expanded blend carries no stroke of its own");
    let mut out = vec![];
    g.walk(&mut |c| {
        if !c.is_container() {
            out.push(c.clone());
        }
    });
    out
}

#[test]
fn stroke_weight_on_a_selected_blend_changes_its_keys_and_steps() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("stroke.set", &json!({"weight": 6})).unwrap();
    assert!(node(&s, b).appearance.stroke().is_none(), "no stroke row on the blend itself");
    for k in keys {
        assert_eq!(weight(&s, k), Some(6.0), "key {k:?}");
    }
    let leaves = expanded_leaves(&mut s, b);
    assert!(leaves.len() > keys.len(), "the steps are there");
    for n in &leaves {
        assert_eq!(n.appearance.stroke().map(|l| l.width), Some(6.0), "{:?} follows its keys", n.id);
    }
}

#[test]
fn release_after_a_stroke_edit_gives_back_the_keys_without_a_black_stroke() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    let before = keys.map(|k| node(&s, k).appearance.stroke_paint());
    s.execute("stroke.set", &json!({"weight": 6})).unwrap();
    s.execute("object.blend.release", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(b).is_none(), "no group of the blend's own paint stays around the keys");
    for (k, was) in keys.iter().zip(&before) {
        let n = d.node(*k).unwrap();
        assert_eq!(&n.appearance.stroke_paint(), was, "key {k:?} keeps its colored stroke");
        assert_eq!(n.appearance.stroke().map(|l| l.width), Some(6.0));
    }
}

#[test]
fn weight_steps_and_stroke_color_on_a_selected_blend_change_its_keys() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("stroke.weightUp", &json!({})).unwrap();
    assert!(node(&s, b).appearance.stroke().is_none(), "weightUp adds no row to the blend");
    let up = weight(&s, keys[0]).unwrap();
    assert!(up > 1.0, "the key's weight rose: {up}");
    assert_eq!(weight(&s, keys[1]), Some(up));
    s.execute("stroke.weightDown", &json!({})).unwrap();
    assert_eq!(keys.map(|k| weight(&s, k)), [Some(1.0); 2]);
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    assert!(node(&s, b).appearance.items.is_empty(), "the blend keeps no paint of its own");
    for k in keys {
        assert_eq!(node(&s, k).appearance.stroke_paint(), green(), "key {k:?}");
    }
}

fn green() -> Paint {
    Paint::solid(Color::rgb8(0, 255, 0))
}

#[test]
fn fill_on_a_selected_blend_fills_its_keys() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    assert!(node(&s, b).appearance.fill().is_none(), "no fill row on the blend itself");
    for k in keys {
        assert_eq!(node(&s, k).appearance.fill_paint(), green(), "key {k:?}");
    }
}

/// `target: "contents"` reaches the keys past a stroke of the blend's own, and one undo puts them back.
#[test]
fn a_contents_edit_of_a_blend_with_its_own_stroke_changes_its_keys() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("appearance.addStroke", &json!({"ids": [b.0]})).unwrap();
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 9})).unwrap();
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 4, "target": "contents"})).unwrap();
    assert_eq!(weight(&s, b), Some(9.0), "the blend's own stroke keeps its weight");
    assert_eq!(keys.map(|k| weight(&s, k)), [Some(4.0); 2]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(weight(&s, b), Some(9.0));
    assert_eq!(keys.map(|k| weight(&s, k)), [Some(1.0); 2]);
}

/// `stroke.setAdvanced` picks its targets as `stroke.set` does: the keys, or the blend's own stroke
/// when it has one, and the keys past it with `target: "contents"`.
#[test]
fn advanced_stroke_options_on_a_blend_go_to_its_keys_or_its_own_stroke() {
    let scale = |s: &Session, id: NodeId| node(s, id).appearance.stroke().map(|l| l.arrow_scale);
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("stroke.setAdvanced", &json!({"arrowScale": [50, 60]})).unwrap();
    assert_eq!(scale(&s, b), None, "no stroke row on the blend itself");
    assert_eq!(keys.map(|k| scale(&s, k)), [Some((50.0, 60.0)); 2]);
    s.execute("appearance.addStroke", &json!({"ids": [b.0]})).unwrap();
    s.execute("stroke.setAdvanced", &json!({"ids": [b.0], "arrowScale": [70, 80]})).unwrap();
    assert_eq!(scale(&s, b), Some((70.0, 80.0)));
    assert_eq!(keys.map(|k| scale(&s, k)), [Some((50.0, 60.0)); 2], "the keys keep theirs");
    s.execute("stroke.setAdvanced", &json!({"ids": [b.0], "arrowScale": [90, 95], "target": "contents"})).unwrap();
    assert_eq!(scale(&s, b), Some((70.0, 80.0)));
    assert_eq!(keys.map(|k| scale(&s, k)), [Some((90.0, 95.0)); 2]);
}

/// Align Stroke applies to a blend of closed paths and not to one with an open key, also when the
/// blend has a stroke of its own.
#[test]
fn align_stroke_applies_to_a_blend_of_closed_keys() {
    let can_align = |s: &Session| s.active().unwrap().stroke_mixed().can_align;
    for own in [false, true] {
        let mut s = session();
        let (b, _) = blend(&mut s);
        let lines = [100, 200].map(|y| id_of(&s.execute("shape.line", &json!({"x1": 0, "y1": y, "x2": 90, "y2": y})).unwrap()));
        let open = id_of(&s.execute("object.blend.make", &json!({"ids": lines.map(|l| l.0), "steps": 1})).unwrap());
        if own {
            s.execute("appearance.addStroke", &json!({"ids": [b.0, open.0]})).unwrap();
        }
        sel(&mut s, &[b]);
        assert!(can_align(&s), "closed keys, own stroke {own}");
        sel(&mut s, &[open]);
        assert!(!can_align(&s), "open keys, own stroke {own}");
    }
}

/// Clear Appearance and Reduce to Basic Appearance give a blend no fill or stroke row, so the
/// stroke commands still reach its keys.
#[test]
fn clear_and_reduce_keep_a_blends_stack_empty() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("appearance.reduceToBasic", &json!({"ids": [b.0]})).unwrap();
    assert!(node(&s, b).appearance.items.is_empty(), "Reduce adds no row");
    s.execute("appearance.addStroke", &json!({"ids": [b.0]})).unwrap();
    s.execute("appearance.clear", &json!({"ids": [b.0]})).unwrap();
    assert!(node(&s, b).appearance.items.is_empty(), "Clear leaves no row");
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 5})).unwrap();
    assert_eq!(keys.map(|k| weight(&s, k)), [Some(5.0); 2]);
}

/// Edit Colors › Blend Front to Back grades the key objects of a selected blend, as those of a group.
#[test]
fn edit_colors_blend_grades_the_keys_of_a_blend() {
    let mut s = session();
    let keys = [(0, "#000000"), (100, "#ff0000"), (200, "#ffffff")].map(|(x, color)| {
        let k = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap());
        s.execute("paint.setFill", &json!({"ids": [k.0], "color": color})).unwrap();
        k
    });
    let b = id_of(&s.execute("object.blend.make", &json!({"ids": keys.map(|k| k.0), "steps": 1})).unwrap());
    sel(&mut s, &[b]);
    s.execute("edit.colors.blendFrontToBack", &json!({})).unwrap();
    let fills = keys.map(|k| node(&s, k).appearance.fill_paint());
    assert_eq!([&fills[0], &fills[2]], [&Paint::solid(Color::rgb8(0, 0, 0)), &Paint::solid(Color::rgb8(255, 255, 255))], "the ends stay");
    let Paint::Solid { color, .. } = &fills[1] else { panic!("{fills:?}") };
    assert_eq!(color.to_rgb().map(|c| (c * 100.0).round()), [50.0; 3], "the middle key is halfway between them: {color:?}");
}

/// Invert changes the keys' strokes and a stroke of the blend's own, as it does for a group.
#[test]
fn invert_on_a_blend_changes_its_own_stroke_and_its_keys() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("appearance.addStroke", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [b.0], "item": 0, "color": "#ff00ff"})).unwrap();
    s.execute("paint.invert", &json!({"ids": [b.0], "stroke": true})).unwrap();
    assert_eq!(node(&s, b).appearance.stroke_paint(), green(), "the blend's own stroke");
    assert_eq!(node(&s, keys[0]).appearance.stroke_paint(), Paint::solid(Color::rgb8(0, 255, 255)), "the red key");
    assert_eq!(node(&s, keys[1]).appearance.stroke_paint(), Paint::solid(Color::rgb8(255, 255, 0)), "the blue key");
    assert_eq!(s.last_solid, Color::rgb8(0, 255, 0), "the color remembered is the blend's own");
}

/// The Gradient tool draws no stops for a fill of the blend's own, which a gradient edit does not change.
#[test]
fn the_gradient_tool_skips_a_fill_of_the_blends_own() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    s.execute("appearance.addFill", &json!({"ids": [b.0]})).unwrap();
    let fill = node(&s, b).appearance.items.iter().position(|i| i.is_fill()).unwrap();
    s.execute("paint.setFill", &json!({"ids": [b.0], "item": fill, "gradient": {"kind": "linear"}})).unwrap();
    assert!(matches!(node(&s, b).appearance.fill_paint(), Paint::Gradient(_)), "the blend has a gradient fill of its own");
    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    let handles = |s: &mut Session| s.overlays(view).into_iter().filter(|o| matches!(o, Overlay::Swatch { .. })).count();
    sel(&mut s, &[b]);
    assert_eq!(handles(&mut s), 0);
    let own = node(&s, b).appearance.fill_paint();
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "radial"})).unwrap();
    assert_eq!(node(&s, b).appearance.fill_paint(), own, "the edit leaves the blend's own gradient");
    for k in keys {
        assert!(matches!(node(&s, k).appearance.fill_paint(), Paint::Gradient(g) if g.gradient.kind == GradientKind::Radial), "key {k:?}");
    }
    sel(&mut s, &[keys[0]]);
    assert!(handles(&mut s) > 0, "a key with a gradient shows its stops");
}

#[test]
fn the_proxies_of_a_selected_blend_show_its_first_key() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    let of_blend = s.execute("paint.proxies", &json!({})).unwrap();
    sel(&mut s, &[keys[0]]);
    let of_key = s.execute("paint.proxies", &json!({})).unwrap();
    assert_eq!(of_blend["stroke"], of_key["stroke"]);
    assert_eq!(of_blend["strokeMixed"], json!(true), "the keys' strokes differ");
    assert_ne!(of_blend["stroke"], json!(null));
    assert!(node(&s, b).appearance.items.is_empty(), "reading the proxies changes nothing");
}

/// A contents edit of a blend or group in a compound shape changes the objects inside it, and leaves
/// its own stack and the compound shape's as they are.
#[test]
fn a_contents_edit_of_a_blend_in_a_compound_shape_changes_its_keys() {
    for make in ["object.blend.make", "object.group"] {
        let mut s = session();
        let (_, keys) = blend(&mut s);
        s.execute("object.blend.release", &json!({})).unwrap();
        sel(&mut s, &keys);
        let member = id_of(&s.execute(make, &json!({})).unwrap());
        s.execute("appearance.addStroke", &json!({"ids": [member.0]})).unwrap();
        let other = id_of(&s.execute("shape.rectangle", &json!({"x": 300, "y": 0, "width": 10, "height": 10})).unwrap());
        sel(&mut s, &[member, other]);
        let shape = id_of(&s.execute("object.compoundShape.make", &json!({})).unwrap());
        let own = |s: &Session| [member, shape, other].map(|id| node(s, id).appearance);
        let before = own(&s);
        let key_weights = |s: &Session| keys.map(|k| weight(s, k));
        assert_eq!(key_weights(&s), [Some(1.0); 2], "{make}");
        s.execute("stroke.set", &json!({"ids": [member.0], "weight": 4, "target": "contents"})).unwrap();
        assert_eq!(key_weights(&s), [Some(4.0); 2], "{make}: named");
        sel(&mut s, &[member]);
        s.execute("stroke.set", &json!({"weight": 6, "target": "contents"})).unwrap();
        assert_eq!(key_weights(&s), [Some(6.0); 2], "{make}: selected");
        assert_eq!(own(&s), before, "{make}: the member, the compound shape and its other member keep theirs");
    }
}

#[test]
fn a_blend_with_its_own_stroke_row_edits_that_row() {
    let mut s = session();
    let (b, keys) = blend(&mut s);
    // Add a stroke row to the blend's own appearance.
    s.execute("appearance.addStroke", &json!({"ids": [b.0]})).unwrap();
    assert!(node(&s, b).appearance.stroke().is_some(), "the blend has its own stroke");
    sel(&mut s, &[b]);
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    assert_eq!(weight(&s, b), Some(4.0));
    for k in keys {
        assert_eq!(weight(&s, k), Some(1.0), "key {k:?} keeps its weight");
    }
}
