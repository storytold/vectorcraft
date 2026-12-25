//! Blend fidelity (M8.20): start points that don't twist, strokes, groups, compound paths, text
//! and symbols interpolating, knockout on the canvas, and Expand / Release keeping what the
//! blend carries.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Knockout, Node, NodeKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn steps(s: &Session, g: NodeId) -> Vec<Node> {
    vectorcraft_doc::live::expand_live(&node(s, g))
}

fn make(s: &mut Session, ids: &[NodeId], steps: u32) -> NodeId {
    id_of(&s.execute("object.blend.make", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "steps": steps})).unwrap())
}

#[test]
fn closed_shapes_start_where_they_dont_twist() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    // The same square drawn from its bottom right corner.
    let b = id_of(&s.execute("path.create", &json!({"d": "M240 40 L200 40 L200 0 L240 0 Z"})).unwrap());
    let g = make(&mut s, &[a, b], 1);
    let mid = steps(&s, g)[1].geometric_bounds().unwrap();
    assert!((mid.width() - 40.0).abs() < 1e-6 && (mid.height() - 40.0).abs() < 1e-6, "no twist: {mid:?}");
}

#[test]
fn dashes_caps_and_width_profiles_interpolate() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    s.execute("stroke.set", &json!({"ids": [a.0], "weight": 2, "dash": [10, 10], "cap": "butt"})).unwrap();
    let b = rect(&mut s, 200.0, 0.0, 40.0, 40.0);
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 6, "cap": "round", "profile": "lens"})).unwrap();
    let g = make(&mut s, &[a, b], 3);
    let st = steps(&s, g);
    let stroke = |n: &Node| n.appearance.stroke().cloned().unwrap();
    let (first, last) = (stroke(&st[1]), stroke(&st[3]));
    assert_eq!(first.dash.as_ref().unwrap().pattern, vec![12.5, 7.5], "the gaps close towards the solid key");
    assert!(last.dash.as_ref().unwrap().pattern[1] < first.dash.as_ref().unwrap().pattern[1]);
    assert_eq!((first.cap, last.cap), (vectorcraft_doc::LineCap::Butt, vectorcraft_doc::LineCap::Round), "caps switch halfway");
    assert_eq!(stroke(&st[2]).profile.unwrap().at(0.0), (0.5, 0.5), "the lens profile comes in gradually");
}

#[test]
fn groups_with_different_member_counts_interpolate_member_by_member() {
    let mut s = session();
    let a1 = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let a2 = rect(&mut s, 0.0, 40.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [a1.0, a2.0]})).unwrap();
    let ga = id_of(&s.execute("object.group", &json!({})).unwrap());
    let b1 = rect(&mut s, 200.0, 0.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [b1.0]})).unwrap();
    let gb = id_of(&s.execute("object.group", &json!({})).unwrap());
    let g = make(&mut s, &[ga, gb], 1);
    let mid = &steps(&s, g)[1];
    let NodeKind::Group { children, .. } = &mid.kind else { panic!("a group step") };
    assert_eq!(children.len(), 2, "both members blend into the other group's only one");
    for c in children {
        let c = c.geometric_bounds().unwrap();
        assert!((c.x0 - 100.0).abs() < 1e-6 && (c.width() - 20.0).abs() < 1e-6, "{c:?}");
    }
}

#[test]
fn compound_steps_stay_compound_paths() {
    let mut s = session();
    let mk = |s: &mut Session, x: f64| {
        let o = rect(s, x, 0.0, 40.0, 40.0);
        let i = rect(s, x + 10.0, 10.0, 20.0, 20.0);
        s.execute("select.set", &json!({"ids": [o.0, i.0]})).unwrap();
        id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap())
    };
    let (a, b) = (mk(&mut s, 0.0), mk(&mut s, 200.0));
    let g = make(&mut s, &[a, b], 1);
    let mid = &steps(&s, g)[1];
    assert!(matches!(&mid.kind, NodeKind::Compound { children, .. } if children.len() == 2), "{}", mid.kind_label());
}

#[test]
fn text_moves_and_recolours_while_its_words_switch_halfway() {
    let mut s = session();
    let a = id_of(&s.execute("text.create", &json!({"x": 0, "y": 100, "text": "Hi", "size": 20, "color": "#000000"})).unwrap());
    let b = id_of(&s.execute("text.create", &json!({"x": 200, "y": 100, "text": "Yo", "size": 40, "color": "#ffffff"})).unwrap());
    let g = make(&mut s, &[a, b], 3);
    let st = steps(&s, g);
    let NodeKind::Text(t) = &st[2].kind else { panic!("a text step") };
    assert!((t.xf.as_coeffs()[4] - 100.0).abs() < 1e-6, "halfway along");
    let run = &t.runs[0];
    assert!((run.style.size - 30.0).abs() < 1e-6);
    assert!((run.style.fill.color().unwrap().to_rgb()[0] - 0.5).abs() < 1e-3, "colour halfway");
    let NodeKind::Text(t1) = &st[1].kind else { panic!() };
    assert_eq!(t1.plain_text(), "Hi", "the words switch only halfway");
}

#[test]
fn symbol_instances_interpolate_their_transforms() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let a = id_of(&s.execute("symbol.new", &json!({"name": "Dot"})).unwrap());
    let b = id_of(&s.execute("symbol.place", &json!({"name": "Dot", "x": 210, "y": 10})).unwrap());
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let g = make(&mut s, &[a, b], 1);
    let mid = &steps(&s, g)[1];
    let NodeKind::SymbolInstance { xf, .. } = &mid.kind else { panic!("{}", mid.kind_label()) };
    let c = xf.as_coeffs();
    assert!((c[1].atan2(c[0]).to_degrees().abs() - 45.0).abs() < 1e-6, "turned halfway: {c:?}");
    assert!((mid.geometric_bounds().unwrap().center().x - 110.0).abs() < 1e-6);
}

#[test]
fn knockout_blends_draw_as_they_export() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let b = rect(&mut s, 20.0, 0.0, 40.0, 40.0);
    for id in [a, b] {
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": null})).ok();
        s.execute("object.setProps", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    }
    let g = make(&mut s, &[a, b], 3);
    assert_eq!(node(&s, g).knockout, Knockout::On, "blends knock out by default");
    let px = |s: &Session| {
        vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 60.0, 40.0), 1.0, true).pixel(30, 20)
    };
    let on = px(&s);
    assert!((i32::from(on[1]) - 128).abs() <= 3, "one layer of 50 % red over white: {on:?}");
    s.execute("object.setProps", &json!({"ids": [g.0], "knockout": "off"})).unwrap();
    let off = px(&s);
    assert!(off[1] < 100, "the steps build up without knockout: {off:?}");
    // Opaque steps don't need a knockout group in the outputs.
    let mut t = session();
    let (c, d) = (rect(&mut t, 0.0, 0.0, 10.0, 10.0), rect(&mut t, 100.0, 0.0, 10.0, 10.0));
    let h = make(&mut t, &[c, d], 3);
    assert_eq!(vectorcraft_doc::live::expanded_group(&node(&t, h), None).knockout, Knockout::Off);
}

#[test]
fn expand_and_release_keep_what_the_blend_carries() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
    let g = make(&mut s, &[a, b], 2);
    s.execute("object.setProps", &json!({"ids": [g.0], "name": "Fade", "opacity": 40, "isolate": true})).unwrap();
    s.edit("mask", |d, _| {
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 10.0)), Default::default());
        let mask = vectorcraft_doc::OpacityMask::new(art, false);
        d.node_mut(g).unwrap().extras_mut().mask = Some(Box::new(mask));
        Ok(())
    })
    .unwrap();
    let before = node(&s, g);
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("object.blend.expand", &json!({})).unwrap();
    let e = node(&s, g);
    assert!(matches!(e.kind, NodeKind::Group { .. }));
    assert_eq!((e.name.as_deref(), e.opacity, e.isolate, e.knockout), (Some("Fade"), before.opacity, true, Knockout::On));
    assert_eq!(e.extras().mask, before.extras().mask);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let r = s.execute("object.blend.release", &json!({})).unwrap();
    let grp = NodeId(r["groups"][0].as_u64().unwrap());
    let n = node(&s, grp);
    assert_eq!((n.name.as_deref(), n.opacity, n.isolate), (Some("Fade"), before.opacity, true));
    assert_eq!(n.extras().mask, before.extras().mask);
    assert_eq!(n.children().unwrap().len(), 3, "spine and keys inside");
}

#[test]
fn object_expand_expands_blends_inside_the_selection() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
    let g = make(&mut s, &[a, b], 2);
    let c = rect(&mut s, 0.0, 100.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [g.0, c.0]})).unwrap();
    let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert_eq!(s.execute("object.expand.info", &json!({})).unwrap()["object"], json!(true));
    s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false})).unwrap();
    let inner = node(&s, g);
    assert!(matches!(inner.kind, NodeKind::Group { .. }), "the blend inside the group expanded");
    assert_eq!(inner.children().unwrap().len(), 4);
    assert!(s.doc().unwrap().doc.node(outer).is_some());
    let _ = Paint::None;
    let _ = Point::ZERO;
}

#[test]
fn object_expand_expands_generated_steps_of_nested_blends() {
    let mut s = session();
    let mut blend = |y| {
        let (a, b) = (rect(&mut s, 0.0, y, 10.0, 10.0), rect(&mut s, 100.0, y, 10.0, 10.0));
        let blend = make(&mut s, &[a, b], 1);
        // Grouping makes the blend a key itself, instead of adding its rectangles to the outer blend.
        s.execute("select.set", &json!({"ids": [blend.0]})).unwrap();
        id_of(&s.execute("object.group", &json!({})).unwrap())
    };
    let (a, b) = (blend(0.0), blend(100.0));
    let outer = make(&mut s, &[a, b], 2);
    let drawn = steps(&s, outer);
    assert!(drawn.len() > 2, "the outer blend draws intermediate steps");
    let child_blend = |step: &Node| step.children().and_then(|children| children.first()).cloned().unwrap();
    let step_sizes: Vec<_> = drawn.iter().map(|step| vectorcraft_render::expand_live(&child_blend(step)).len()).collect();
    assert!(step_sizes.iter().all(|&size| size > 2), "every outer step is itself a blend of rectangles");
    s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
    s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false})).unwrap();
    let expanded = node(&s, outer);
    let mut live = 0;
    expanded.walk(&mut |n| live += usize::from(matches!(n.kind, NodeKind::Blend { .. })));
    assert_eq!(live, 0, "Expand must also expand the live blends created as intermediate steps");
    let NodeKind::Group { children, .. } = expanded.kind else { panic!("the outer blend became a group") };
    assert_eq!(children.len(), step_sizes.len());
    for (step, expected) in children.iter().zip(step_sizes) {
        let blend = child_blend(step);
        let NodeKind::Group { children, .. } = &blend.kind else { panic!("each step's blend became a group") };
        assert_eq!(children.len(), expected, "the expanded step keeps all its rectangles");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(node(&s, outer).kind, NodeKind::Blend { .. }), "one undo restores the live blend");
}

#[test]
fn object_expand_keeps_all_blends_live_if_they_exceed_the_shared_budget() {
    let mut s = session();
    let mut blend = |y| {
        let (a, b) = (rect(&mut s, 0.0, y, 10.0, 10.0), rect(&mut s, 100.0, y, 10.0, 10.0));
        make(&mut s, &[a, b], 1)
    };
    let (a, b) = (blend(0.0), blend(100.0));
    let first = node(&s, a);
    let second = node(&s, b);
    let one_blend = steps(&s, a).len() + 1;
    assert!(one_blend > 1, "a blend fits on its own");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let result = vectorcraft_doc::live::with_generation_budget(one_blend, || {
        s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false}))
    });
    assert!(result.unwrap_err().to_string().contains("the blends would make too many objects"));
    assert_eq!(node(&s, a), first, "a blend that fit before the refusal is restored");
    assert_eq!(node(&s, b), second, "the other blend stays live");
}

/// A dimension with the shape it measures and two blends, all selected, and the generation budget
/// that one of the blends fits. Expand lifts the dimension out first, and is then refused.
fn dimension_and_two_blends(s: &mut Session) -> (NodeId, NodeId, NodeId, usize) {
    let shape = rect(s, 0.0, 300.0, 100.0, 100.0);
    let source = json!({"kind": "segment", "edge": {"node": shape.0, "subpath": 0, "segment": 0}});
    let dimension = id_of(&s.execute("dimension.create", &json!({"source": source})).unwrap());
    let mut blend = |y| {
        let (a, b) = (rect(s, 0.0, y, 10.0, 10.0), rect(s, 100.0, y, 10.0, 10.0));
        make(s, &[a, b], 1)
    };
    let (a, b) = (blend(0.0), blend(100.0));
    let one_blend = steps(s, a).len() + 1;
    s.execute("select.set", &json!({"ids": [dimension.0, shape.0, a.0, b.0]})).unwrap();
    (dimension, a, b, one_blend)
}

/// A refused Expand during a move puts the art back, and the move's step still names its objects.
#[test]
fn a_refused_object_expand_leaves_the_name_of_the_interactions_step() {
    let mut s = session();
    let (.., one_blend) = dimension_and_two_blends(&mut s);
    s.begin_interaction("Move").unwrap();
    let before = s.doc().unwrap().doc.clone();
    let result = vectorcraft_doc::live::with_generation_budget(one_blend, || {
        s.run_nested(|s| s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false})))
    });
    assert!(result.unwrap_err().to_string().contains("the blends would make too many objects"));
    let st = s.doc().unwrap();
    assert!(st.doc == before);
    assert!(!st.interaction.as_ref().unwrap().suppress_subject, "the step of the move names its objects");
}

#[test]
fn failed_object_expand_preview_puts_back_a_lifted_dimension() {
    let mut s = session();
    let (dimension, a, b, one_blend) = dimension_and_two_blends(&mut s);
    let measured = node(&s, dimension);
    let (first, second) = (node(&s, a), node(&s, b));
    s.begin_interaction("Expand").unwrap();
    let result = vectorcraft_doc::live::with_generation_budget(one_blend, || {
        s.preview("object.expand", &json!({"object": true, "fill": false, "stroke": false}))
    });
    assert!(result.unwrap_err().to_string().contains("the blends would make too many objects"));
    assert_eq!(s.doc().unwrap().doc.node(dimension).cloned(), Some(measured), "the failed preview puts the dimension back");
    assert_eq!(node(&s, a), first, "a blend that fit before the refusal is restored");
    assert_eq!(node(&s, b), second, "the other blend stays live");
}

pub(crate) fn stretched_blend(d: &mut vectorcraft_doc::Document) -> Node {
    use craft_geom::{Affine, PathData, SubPath};
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let mut children: Vec<_> = [[(-4.0, 0.0), (4.0, -1.0), (0.0, 2.0)], [(0.0, -2.0), (2.0, 1.0), (-1.0, 1.0)]]
        .into_iter()
        .map(|points| {
            let path = PathData::single(SubPath::polyline(&points.map(|(x, y)| Point::new(x, y)), true));
            Arc::new(Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art()))
        })
        .collect();
    let mut spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
    spec.matches = vectorcraft_doc::blend::blend_matches(&children, &spec);
    for child in &mut children {
        Arc::make_mut(child).transform(Affine::scale_non_uniform(1.0, 4.0), false);
    }
    let mut fresh = spec.clone();
    fresh.matches.clear();
    assert_ne!(
        vectorcraft_doc::blend::blend_expand(&children, &spec)[1].path_data(),
        vectorcraft_doc::blend::blend_expand(&children, &fresh)[1].path_data()
    );
    Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) })
}

pub(crate) fn blend_middle(node: &Node) -> craft_geom::PathData {
    let NodeKind::Blend { children, spec } = &node.kind else { panic!("expected a live blend") };
    vectorcraft_doc::blend::blend_expand(children, spec)[1].path_data().unwrap().clone()
}

#[test]
fn expanding_a_pattern_keeps_the_tiles_blend_middle_step() {
    let mut s = session();
    let blend = s
        .edit("Make stretched blend", |d, _| {
            let blend = stretched_blend(d);
            Ok(d.insert(d.default_layer(), 0, blend)?)
        })
        .unwrap();
    let expected = blend_middle(&node(&s, blend));
    s.execute("object.pattern.make", &json!({"ids": [blend.0], "name": "Blend tile", "width": 20, "height": 20, "edit": false})).unwrap();
    s.execute("select.set", &json!({"ids": [blend.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    s.execute("paint.setFill", &json!({"swatch": "Blend tile"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.expand", &json!({})).unwrap();

    let state = s.doc().unwrap();
    let expanded = state.doc.node(state.selection.objects[0]).unwrap();
    let mut found = false;
    expanded.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Blend { .. }) {
            found = true;
            let actual = blend_middle(n);
            // Tiles translate the blend. Compare the anchor offsets within the step.
            let a = &actual.subpaths[0].anchors;
            let b = &expected.subpaths[0].anchors;
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b).map(|(x, y)| (x.p - a[0].p, y.p - b[0].p)) {
                assert!((a - b).hypot() < 1e-8);
            }
        }
    });
    assert!(found, "the expanded tiles contain live blends");
}

#[test]
fn expanding_an_outer_blend_keeps_the_generated_inner_blend_middle_step() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let mut s = session();
    let outer = s
        .edit("Make nested blends", |d, _| {
            let a = stretched_blend(d);
            let mut b = d.reid(&a);
            b.transform(craft_geom::Affine::translate((0.0, 100.0)), false);
            let children = vec![Arc::new(Node::group(d.alloc_id(), vec![Arc::new(a)])), Arc::new(Node::group(d.alloc_id(), vec![Arc::new(b)]))];
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            let outer = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
            Ok(d.insert(d.default_layer(), 0, outer)?)
        })
        .unwrap();
    let drawn = steps(&s, outer);
    let generated = &drawn[1].children().unwrap()[0];
    let expected = blend_middle(generated);
    let mut fresh = (**generated).clone();
    let NodeKind::Blend { spec, .. } = &mut fresh.kind else { panic!("expected an inner blend") };
    spec.matches.clear();
    assert_ne!(blend_middle(&fresh), expected);
    s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
    s.execute("object.blend.expand", &json!({})).unwrap();
    let expanded = node(&s, outer);
    let inner = &expanded.children().unwrap()[1].children().unwrap()[0];
    assert_eq!(blend_middle(inner), expected);
}

#[test]
fn numbering_effect_copies_keeps_blend_middle_steps() {
    use std::sync::Arc;

    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    let blend = Arc::new(stretched_blend(&mut d));
    let expected = blend_middle(&blend);
    let mut group = Node::group(d.alloc_id(), vec![blend.clone(), blend]);
    vectorcraft_render::effects::fresh_ids(&mut d, &mut group, &mut Default::default());
    let children = group.children().unwrap();
    assert_ne!(children[0].id, children[1].id);
    assert_eq!(blend_middle(&children[1]), expected);
}
