//! Appearance stacks: the active item that paint, stroke, gradient and transparency edits target
//! (`appearance.setActiveItem`, the `item` param).

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};
use vectorcraft_doc::{AppearanceItem, FillLayer, LineJoin, Node};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

/// A selected 100×100 rectangle with the default appearance `[Fill white, Stroke black]`.
fn rect(s: &mut Session, x: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 100, "height": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    id
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn stroke(n: &Node, i: usize) -> &vectorcraft_doc::StrokeLayer {
    n.appearance.stroke_at(Some(i)).unwrap_or_else(|| panic!("item {i} is not a stroke"))
}

fn fill_paint(n: &Node, i: usize) -> &Paint {
    &n.appearance.fill_at(Some(i)).unwrap_or_else(|| panic!("item {i} is not a fill")).paint
}

/// A Contents edit reaches a selected group's leaves even when a compound owns its visible appearance.
#[test]
fn compound_appearance_keeps_a_selected_groups_contents_edit_scoped() {
    let mut s = session();
    let (a, b, other) = (rect(&mut s, 10.0), rect(&mut s, 30.0), rect(&mut s, 55.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [group.0, other.0]}));
    let owner = NodeId(run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [group.0]}));
    let row_counts = |s: &Session| [a, b, other, owner].map(|id| node(s, id).appearance.items.len());
    let before = row_counts(&s);
    run(&mut s, "appearance.addFill", json!({"target": "contents"}));
    assert_eq!(row_counts(&s), [before[0] + 1, before[1] + 1, before[2], before[3]]);
}

#[test]
fn compound_appearance_targets_the_selected_groups_direct_children() {
    let mut s = session();
    let (a, b, other) = (rect(&mut s, 10.0), rect(&mut s, 30.0), rect(&mut s, 55.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [group, other.0]}));
    run(&mut s, "object.compoundShape.make", json!({}));
    run(&mut s, "select.set", json!({"ids": [group]}));
    assert_eq!(run(&mut s, "appearance.targetContents", json!({}))["ids"], json!([a.0, b.0]));
}

#[test]
fn target_displayed_contents_replays_on_the_current_compound() {
    const C: &str = "appearance.targetContents";
    let mut s = session();
    let compound = |s: &mut Session, x| {
        let (a, b, other) = (rect(s, x), rect(s, x + 20.0), rect(s, x + 40.0));
        run(s, "select.set", json!({"ids": [a.0, b.0]}));
        let group = run(s, "object.group", json!({}))["id"].as_u64().unwrap();
        run(s, "select.set", json!({"ids": [group, other.0]}));
        run(s, "object.compoundShape.make", json!({}));
        (group, other.0, [a.0, b.0])
    };
    let (first, first_other, children) = compound(&mut s, 10.0);
    let (second, second_other, _) = compound(&mut s, 200.0);
    run(&mut s, "select.set", json!({"ids": [first]}));
    assert_eq!(run(&mut s, C, json!({}))["ids"], json!(children));
    run(&mut s, "select.set", json!({"ids": [first]}));
    assert_eq!(run(&mut s, C, json!({"displayed": true}))["ids"], json!([first, first_other]));
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(first), NodeId(first_other)]);
    let (cmd, params) = s.journal.last().unwrap().clone();
    assert_eq!(cmd, C);
    assert_eq!(params, json!({"displayed": true}));

    run(&mut s, "select.set", json!({"ids": [second]}));
    let selection = s.doc().unwrap().selection.clone();
    for invalid in [
        json!({"displayed": "true"}),
        json!({"displayed": null}),
        json!({"displayed": true, "ids": [first]}),
        json!({"displayed": false, "id": first}),
        json!({"displayed": true, "target": "contents"}),
    ] {
        assert!(s.execute(C, &invalid).is_err(), "{invalid}");
        assert_eq!(s.doc().unwrap().selection, selection);
    }
    assert_eq!(s.replay(&cmd, &params).unwrap()["ids"], json!([second, second_other]));
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(second), NodeId(second_other)]);
}

#[test]
fn target_displayed_contents_stays_inside_an_isolated_group() {
    let mut s = session();
    let (a, b, other) = (rect(&mut s, 10.0), rect(&mut s, 30.0), rect(&mut s, 55.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [group, other.0]}));
    run(&mut s, "object.compoundShape.make", json!({}));
    run(&mut s, "object.isolate", json!({"id": group}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));

    assert_eq!(run(&mut s, "appearance.targetContents", json!({"displayed": true}))["ids"], json!([a.0, b.0]));
    assert_eq!(s.doc().unwrap().selection.objects, [a, b]);

    let doc = s.doc().unwrap().doc.clone();
    let layer = doc.layer_containing(NodeId(group)).unwrap();
    for id in [NodeId(group), layer] {
        for (visible, locked) in [(false, false), (true, true)] {
            // Keep the selected members so the displayed stack still resolves through isolation.
            let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
            n.visible = visible;
            n.locked = locked;
            let err = s.execute("appearance.targetContents", &json!({"displayed": true})).unwrap_err();
            assert!(matches!(err, EngineError::BadParams { msg, .. } if msg == "select a container with selectable members"));
            assert_eq!(s.doc().unwrap().selection.objects, [a, b]);
            s.doc_mut().unwrap().doc = doc.clone();
        }
    }
}

#[test]
fn target_displayed_contents_stays_inside_an_isolated_compound_path() {
    const C: &str = "appearance.targetContents";
    let mut s = session();
    let (a, b, other) = (rect(&mut s, 10.0), rect(&mut s, 30.0), rect(&mut s, 55.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let path = run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "object.isolate", json!({"id": path}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert!(s.execute(C, &json!({"displayed": true})).is_err());
    run(&mut s, "object.exitIsolation", json!({}));

    run(&mut s, "select.set", json!({"ids": [path, other.0]}));
    run(&mut s, "object.compoundShape.make", json!({}));
    run(&mut s, "object.isolate", json!({"id": path}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert_eq!(run(&mut s, C, json!({"displayed": true}))["ids"], json!([a.0, b.0]));
    assert_eq!(s.doc().unwrap().selection.objects, [a, b]);
}

fn compound_with_color_rows(s: &mut Session) -> (NodeId, NodeId) {
    let (a, b) = (rect(s, 10.0), rect(s, 30.0));
    run(s, "select.set", json!({"ids": [a.0, b.0]}));
    let owner = NodeId(run(s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap());
    for (index, color) in [(2, "#ff0000"), (3, "#0000ff")] {
        run(s, "appearance.addFill", json!({"ids": [owner.0]}));
        run(s, "appearance.setItem", json!({"ids": [owner.0], "index": index, "color": color}));
    }
    (a, owner)
}

#[test]
fn compound_appearance_contrast_measures_the_active_fill() {
    let mut s = session();
    let (member, _) = compound_with_color_rows(&mut s);
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    let red = run(&mut s, "color.contrast", json!({"color": "#ff0000", "against": "#ffffff"}));
    let active = run(&mut s, "color.contrast", json!({"against": "#ffffff"}));
    assert!(red["ratio"].is_number());
    assert_eq!(active["ratio"], red["ratio"]);
}

#[test]
fn compound_appearance_matches_the_active_fill_across_stacks() {
    let mut s = session();
    let (first, _) = compound_with_color_rows(&mut s);
    let (second, owner) = compound_with_color_rows(&mut s);
    run(&mut s, "appearance.addFill", json!({"ids": [owner.0]}));
    run(&mut s, "appearance.setItem", json!({"ids": [owner.0], "index": 4, "color": "#00ff00"}));
    run(&mut s, "appearance.moveItem", json!({"ids": [owner.0], "from": 4, "to": 2}));
    run(&mut s, "select.set", json!({"ids": [first.0, second.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    assert!(!s.proxy_mixed().0);
    let red = run(&mut s, "color.contrast", json!({"color": "#ff0000", "against": "#ffffff"}));
    let active = run(&mut s, "color.contrast", json!({"against": "#ffffff"}));
    assert_eq!(active["ratio"], red["ratio"]);
}

#[test]
fn compound_appearance_compares_other_paints_when_no_rows_match() {
    let mut s = session();
    let (member, _) = compound_with_color_rows(&mut s);
    let other = rect(&mut s, 200.0);
    run(&mut s, "appearance.setItem", json!({"ids": [other.0], "index": 0, "color": "#008000"}));
    run(&mut s, "select.set", json!({"ids": [member.0, other.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    assert!(s.proxy_mixed().0);
    let error = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err();
    assert!(error.to_string().contains("colors differ"), "{error}");
}

#[test]
fn compound_appearance_select_same_uses_the_active_fill() {
    let mut s = session();
    let (member, _) = compound_with_color_rows(&mut s);
    let (red, blue) = (rect(&mut s, 210.0), rect(&mut s, 280.0));
    for (id, color) in [(red, "#ff0000"), (blue, "#0000ff")] {
        run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": 0, "color": color}));
    }
    run(&mut s, "select.set", json!({"ids": [member.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    assert!(s.execute("select.same.appearanceAttribute", &json!({"item": null})).is_err());
    assert_eq!(s.doc().unwrap().selection.objects, [member]);
    assert_eq!(s.appearance_item(), Some(2));
    // The active row and the same row given as `item` name the compound's fill.
    for (active, params) in [(json!(2), json!({})), (json!(null), json!({"item": 2}))] {
        run(&mut s, "select.set", json!({"ids": [member.0]}));
        run(&mut s, "appearance.setActiveItem", json!({"index": active}));
        run(&mut s, "select.same.appearanceAttribute", params.clone());
        let selected = &s.doc().unwrap().selection.objects;
        assert!(selected.contains(&red) && !selected.contains(&blue), "{params}: {selected:?}");
    }
}

#[test]
fn isolated_compound_select_same_uses_the_displayed_active_fill() {
    const C: &str = "select.same.appearanceAttribute";
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let compound = run(&mut s, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "appearance.setItem", json!({"ids": [compound], "index": 0, "color": "#ff0000"}));
    run(&mut s, "object.isolate", json!({"id": compound}));
    for id in [a, b] {
        assert!(node(&s, id).appearance.items.is_empty());
    }
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, C, json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [a, b]);

    for (id, color) in [(a, "#0000ff"), (b, "#00ff00")] {
        run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
        run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": 0, "color": color}));
    }
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, C, json!({"item": 0}));
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
}

#[test]
fn isolated_compound_shape_select_same_uses_the_displayed_fill() {
    const C: &str = "select.same.appearanceAttribute";
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
    for id in [a, b] {
        run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": 0, "color": "#0000ff"}));
    }
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let compound = run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "appearance.setItem", json!({"ids": [compound], "index": 0, "color": "#ff0000"}));
    run(&mut s, "object.isolate", json!({"id": compound}));
    assert_eq!(*fill_paint(&node(&s, NodeId(compound)), 0), Paint::solid(Color::from_hex("#ff0000").unwrap()));
    for id in [a, b] {
        assert_eq!(*fill_paint(&node(&s, id), 0), Paint::solid(Color::from_hex("#0000ff").unwrap()));
    }
    for (active, params) in [(json!(0), json!({})), (json!(null), json!({"item": 0}))] {
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        run(&mut s, "appearance.setActiveItem", json!({"index": active}));
        run(&mut s, C, params);
        assert_eq!(s.doc().unwrap().selection.objects, [a, b]);
    }
}

#[test]
fn isolated_compound_shape_select_same_uses_the_type_paths_fill() {
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 20, "text": "Hi", "area": {"width": 160, "height": 120}}));
    let text = text["id"].as_u64().unwrap();
    let (red, blue) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
    for (id, color) in [(red, "#ff0000"), (blue, "#0000ff")] {
        run(&mut s, "appearance.setItem", json!({"ids": [id.0], "index": 0, "color": color}));
    }
    run(&mut s, "select.set", json!({"ids": [text, red.0, blue.0]}));
    let compound = run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "appearance.setItem", json!({"ids": [compound], "index": 0, "color": "#0000ff"}));
    run(&mut s, "object.isolate", json!({"id": compound}));
    run(&mut s, "select.typePath", json!({"ids": [text]}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    for (active, params) in [(json!(0), json!({})), (json!(null), json!({"item": 0}))] {
        run(&mut s, "select.typePath", json!({"ids": [text]}));
        run(&mut s, "appearance.setActiveItem", json!({"index": active}));
        run(&mut s, "select.same.appearanceAttribute", params);
        assert_eq!(s.doc().unwrap().selection.objects, [red]);
    }
}

#[test]
fn compound_appearance_can_reorder_effects_for_selected_members() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.compoundShape.make", json!({}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    assert!(s.can_reorder_selected_effects());
}

#[test]
fn stroke_set_with_item_changes_only_that_stroke() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.addStroke", json!({})); // [Fill, Stroke, Stroke]
    run(&mut s, "stroke.set", json!({"item": 1, "dash": [4, 2], "weight": 6}));
    let n = node(&s, id);
    assert_eq!(stroke(&n, 1).dash.as_ref().unwrap().pattern, vec![4.0, 2.0]);
    assert_eq!(stroke(&n, 1).width, 6.0);
    assert!(stroke(&n, 2).dash.is_none());
    assert_eq!(stroke(&n, 2).width, 1.0);
    run(&mut s, "stroke.setAdvanced", json!({"item": 1, "arrowScale": [50, 200]}));
    let n = node(&s, id);
    assert_eq!((stroke(&n, 1).arrow_scale, stroke(&n, 2).arrow_scale), ((50.0, 200.0), (100.0, 100.0)));
    // An explicit item must be a stroke; nothing changes when it is not.
    assert!(s.execute("stroke.set", &json!({"item": 0, "weight": 9})).is_err());
    assert!(s.execute("stroke.set", &json!({"item": 7, "weight": 9})).is_err());
    assert!(s.execute("stroke.set", &json!({"item": "top", "weight": 9})).is_err());
    assert_eq!(stroke(&node(&s, id), 2).width, 1.0);
    // Without an item the top stroke changes.
    run(&mut s, "stroke.set", json!({"weight": 3}));
    let n = node(&s, id);
    assert_eq!((stroke(&n, 1).width, stroke(&n, 2).width), (6.0, 3.0));
}

#[test]
fn stroke_mixed_follows_the_active_stroke_row() {
    for (lower, top, active_mixed) in [([2, 2], [4, 6], false), ([2, 3], [4, 4], true)] {
        let mut s = session();
        let a = rect(&mut s, 50.0);
        let b = rect(&mut s, 200.0);
        for (i, id) in [a, b].into_iter().enumerate() {
            run(&mut s, "appearance.addStroke", json!({"ids": [id.0]}));
            run(&mut s, "stroke.set", json!({"ids": [id.0], "item": 1, "weight": lower[i]}));
            run(&mut s, "stroke.set", json!({"ids": [id.0], "item": 2, "weight": top[i]}));
        }
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
        // In the second case, a's lower weight differs from both strokes on b.
        assert_eq!(s.stroke_mixed().weight, active_mixed, "the active row uses the strokes stroke.set edits");
        run(&mut s, "appearance.setActiveItem", json!({"index": null}));
        assert_eq!(s.stroke_mixed().weight, !active_mixed, "without an active row, compare the top strokes");
    }

    let mut s = session();
    let t = run(&mut s, "text.create", json!({"x": 200, "y": 100, "text": "Type"}))["id"].as_u64().unwrap();
    run(&mut s, "stroke.set", json!({"ids": [t], "weight": 4}));
    let a = rect(&mut s, 50.0);
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "stroke.set", json!({"item": 1, "weight": 2}));
    run(&mut s, "stroke.set", json!({"item": 2, "weight": 4}));
    run(&mut s, "select.set", json!({"ids": [a.0, t]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    assert!(s.stroke_mixed().weight, "the lower stroke differs from the character stroke");
    run(&mut s, "appearance.setActiveItem", json!({"index": null}));
    assert!(!s.stroke_mixed().weight, "the top stroke matches the character stroke");
}

/// Stroke alignment follows the active row's objects, including a compound shape's members.
#[test]
fn stroke_mixed_alignment_follows_the_active_stroke_rows_objects() {
    for compound in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 50.0);
        let b = NodeId(run(&mut s, "shape.line", json!({"x1": 250, "y1": 100, "x2": 350, "y2": 200}))["id"].as_u64().unwrap());
        if compound {
            run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
            run(&mut s, "object.compoundShape.make", json!({}));
        }
        for include_open in [true, false] {
            let ids = if include_open { vec![a.0, b.0] } else { vec![a.0] };
            run(&mut s, "select.set", json!({"ids": ids}));
            run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
            assert_eq!(s.stroke_mixed().can_align, !include_open, "alignment follows the active rows, compound: {compound}");
        }
    }
}

#[test]
fn scaled_character_strokes_match_document_stroke_weights() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 200, "y": 100, "text": "Type"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "stroke.set", json!({"weight": 2}));
    run(&mut s, "object.scale", json!({"sx": 200, "sy": 200, "strokes": true}));
    let weight = crate::inspect::node_stroke(&node(&s, t)).unwrap().width;
    assert!(weight > 2.0, "the transform scales the character stroke in document space");
    let a = rect(&mut s, 50.0);
    run(&mut s, "stroke.set", json!({"weight": weight}));
    run(&mut s, "select.none", json!({}));
    s.paint.stroke_width = 0.5;
    run(&mut s, "select.add", json!({"ids": [a.0]}));
    assert_eq!(s.paint.stroke_width, weight);
    s.paint.stroke_width = 0.5;
    run(&mut s, "select.add", json!({"ids": [t.0]}));
    assert_eq!(s.paint.stroke_width, weight, "matching selected weights load the weight for new art");
    assert!(!s.active().unwrap().stroke_mixed().weight);
    assert!(!s.stroke_mixed().weight, "the top stroke matches the scaled character stroke");
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    assert!(!s.stroke_mixed().weight, "the active stroke row matches the scaled character stroke");
    run(&mut s, "appearance.setActiveItem", json!({"index": null}));
    assert!(!s.stroke_mixed().weight);
}

#[test]
fn edit_gradient_on_the_lower_fill() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.addFill", json!({})); // [Fill, Stroke, Fill]
    run(&mut s, "paint.editGradient", json!({"item": 0, "kind": "radial"}));
    let n = node(&s, id);
    let Paint::Gradient(g) = fill_paint(&n, 0) else { panic!("lower fill is not a gradient") };
    assert_eq!(g.gradient.kind, GradientKind::Radial);
    assert_eq!(*fill_paint(&n, 2), Paint::solid(Color::WHITE));
    // The gradient vector of the lower fill, through the active item (the gradient tool's path).
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setGradientGeom", json!({"start": [100, 150], "end": [200, 150]}));
    let n = node(&s, id);
    let Paint::Gradient(g) = fill_paint(&n, 0) else { panic!() };
    assert_eq!(g.geom.unwrap().end.x, 200.0);
    assert_eq!(*fill_paint(&n, 2), Paint::solid(Color::WHITE));
    // A stroke row makes the gradient vector a stroke gradient.
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "paint.setGradientGeom", json!({"start": [100, 150], "end": [100, 250]}));
    assert!(matches!(stroke(&node(&s, id), 1).paint, Paint::Gradient(_)));
}

#[test]
fn active_item_targets_paint_and_proxies_and_clears_on_selection_change() {
    let mut s = session();
    let other = rect(&mut s, 250.0);
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.addFill", json!({})); // [Fill, Stroke, Fill]
    assert!(s.execute("appearance.setActiveItem", &json!({"index": 5})).is_err());
    assert_eq!(run(&mut s, "appearance.setActiveItem", json!({"index": 0}))["index"], 0);
    assert_eq!(s.appearance_item(), Some(0));
    assert_eq!(inspect::document(&s)["paint"]["appearanceItem"], 0);
    assert!(s.fill_active);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let n = node(&s, id);
    assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#ff0000");
    assert_eq!(*fill_paint(&n, 2), Paint::solid(Color::WHITE));
    // The stroke edits fall back to the top stroke while a fill row is active.
    run(&mut s, "paint.setStroke", json!({"color": "#00ff00"}));
    assert_eq!(stroke(&node(&s, id), 1).paint.color().unwrap().to_hex(), "#00ff00");
    // The proxies show the active row for its kind and the top one for the other.
    let (f, st) = s.proxy_paints();
    assert_eq!((f.color().unwrap().to_hex(), st.color().unwrap().to_hex()), ("#ff0000".to_string(), "#00ff00".to_string()));
    // A stroke row brings the Stroke proxy forward.
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    assert!(!s.fill_active);
    // Changing the selection clears it, also when the same object is selected again.
    run(&mut s, "select.set", json!({"ids": [other.0]}));
    assert_eq!(s.appearance_item(), None);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert_eq!(s.appearance_item(), None);
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    let n = node(&s, id);
    assert_eq!(fill_paint(&n, 2).color().unwrap().to_hex(), "#0000ff");
    assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#ff0000");
    // Explicit ids never use the active item, and `null` forces the top one.
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#222222", "ids": [id.0]}));
    assert_eq!(fill_paint(&node(&s, id), 2).color().unwrap().to_hex(), "#222222");
    run(&mut s, "paint.setFill", json!({"color": "#111111", "item": null}));
    let n = node(&s, id);
    assert_eq!(fill_paint(&n, 2).color().unwrap().to_hex(), "#111111");
    assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#ff0000");
    run(&mut s, "appearance.setActiveItem", json!({"index": null}));
    assert_eq!(s.appearance_item(), None);
}

#[test]
fn item_rows_follow_remove_and_move() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.addFill", json!({})); // [Fill, Stroke, Fill]
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "appearance.moveItem", json!({"from": 1, "to": 2}));
    assert_eq!(s.appearance_item(), Some(2));
    assert!(matches!(node(&s, id).appearance.items[2], AppearanceItem::Stroke(_)));
    run(&mut s, "appearance.removeItem", json!({"index": 0}));
    assert_eq!(s.appearance_item(), Some(1));
    run(&mut s, "appearance.removeItem", json!({"index": 1}));
    assert_eq!(s.appearance_item(), None);
}

#[test]
fn moving_a_single_row_keeps_the_active_objects_landing() {
    let mut s = session();
    let short = rect(&mut s, 50.0);
    let long = rect(&mut s, 200.0);
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "select.set", json!({"ids": [short.0, long.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));

    let moved = run(&mut s, "appearance.moveItem", json!({"ids": [short.0, long.0], "from": 0, "to": 2}));

    assert_eq!(moved["index"], 2, "the command still reports the last target's landing");
    assert!(matches!(node(&s, short).appearance.items[1], AppearanceItem::Fill(_)));
    assert!(matches!(node(&s, long).appearance.items[0], AppearanceItem::Stroke(_)));
    assert_eq!(s.appearance_item(), Some(1), "the active row follows its own object's landing");
}

#[test]
fn transparency_goes_to_the_targeted_item() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "transparency.set", json!({"item": 1, "opacity": 40, "blend": "multiply"}));
    let n = node(&s, id);
    assert_eq!((stroke(&n, 1).opacity, stroke(&n, 1).blend), (0.4, BlendMode::Multiply));
    assert_eq!((n.opacity, n.blend), (1.0, BlendMode::Normal));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    // Opacity and blend go to the active item, isolate stays on the object.
    run(&mut s, "transparency.set", json!({"opacity": 1, "isolate": true}));
    let n = node(&s, id);
    assert!((n.appearance.items[0].opacity() - 0.01).abs() < 1e-6);
    assert!(n.isolate);
    assert_eq!(n.opacity, 1.0);
    run(&mut s, "transparency.set", json!({"item": null, "opacity": 50}));
    assert_eq!(node(&s, id).opacity, 0.5);
    assert!(s.execute("transparency.set", &json!({"item": 9, "opacity": 50})).is_err());
}

#[test]
fn group_rows_are_the_groups_own_stack() {
    let mut s = session();
    let a = rect(&mut s, 100.0);
    let b = rect(&mut s, 250.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({}));
    assert_eq!(node(&s, g).appearance.items.len(), 1);
    assert_eq!(node(&s, a).appearance.items.len(), 2);
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    assert_eq!(fill_paint(&node(&s, g), 0).color().unwrap().to_hex(), "#ff0000");
    assert_eq!(*fill_paint(&node(&s, a), 0), Paint::solid(Color::WHITE));
    // Without a targeted item, a group's fill edit still recolours its contents.
    run(&mut s, "appearance.setActiveItem", json!({"index": null}));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    assert_eq!(fill_paint(&node(&s, b), 0).color().unwrap().to_hex(), "#00ff00");
}

/// #6739: `stroke.set` without an item on a group with a stroke row of its own edits that row;
/// its members, which have no stroke (as paths a PDF import brings in), are left alone instead of
/// each getting a black 1 pt stroke. Options alone never make a stroke visible: a row created for
/// a join has no paint, while a weight still gives the usual black stroke.
#[test]
fn stroke_options_on_a_group_with_its_own_stroke_edit_that_stroke() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 250.0));
    for id in [a, b] {
        run(&mut s, "appearance.removeItem", json!({"ids": [id.0], "index": 1}));
        assert!(node(&s, id).appearance.stroke().is_none(), "the member has no stroke row");
    }
    let g = NodeId(run(&mut s, "object.group", json!({"ids": [a.0, b.0]}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [g.0]}));
    run(&mut s, "appearance.setItem", json!({"ids": [g.0], "index": 0, "color": "#ffffff", "weight": 2}));
    let r = run(&mut s, "stroke.set", json!({"ids": [g.0], "join": "round"}));
    assert_eq!(r["objects"], 1, "{r}");
    let gs = node(&s, g).appearance.stroke().unwrap().clone();
    assert_eq!((gs.join, gs.width, gs.paint.color().map(|c| c.to_hex())), (LineJoin::Round, 2.0, Some("#ffffff".to_string())));
    for id in [a, b] {
        assert!(node(&s, id).appearance.stroke().is_none(), "a member keeps no stroke");
    }
    // A group without a stroke of its own still reaches its members; for a join alone the row
    // made on each has no paint, so nothing becomes visible.
    let (c, d) = (rect(&mut s, 400.0), rect(&mut s, 550.0));
    for id in [c, d] {
        run(&mut s, "appearance.removeItem", json!({"ids": [id.0], "index": 1}));
    }
    let h = NodeId(run(&mut s, "object.group", json!({"ids": [c.0, d.0]}))["id"].as_u64().unwrap());
    run(&mut s, "stroke.set", json!({"ids": [h.0], "join": "bevel"}));
    for id in [c, d] {
        let st = node(&s, id).appearance.stroke().cloned().expect("a stroke row for the join");
        assert_eq!((st.paint, st.join), (Paint::None, LineJoin::Bevel), "no paint for a join alone");
    }
    // A weight is a visible stroke: an object without one gets the black stroke, as before.
    let e = rect(&mut s, 700.0);
    run(&mut s, "appearance.removeItem", json!({"ids": [e.0], "index": 1}));
    run(&mut s, "stroke.set", json!({"ids": [e.0], "weight": 3}));
    let st = node(&s, e).appearance.stroke().cloned().unwrap();
    assert_eq!((st.paint, st.width), (Paint::solid(Color::BLACK), 3.0));
}

/// A selected group with a stroke of its own shows that stroke in the Stroke panel, and the weight
/// steps and the arrowhead options edit it too, as `stroke.set` does. `target: "contents"` and a brush
/// go to the members, and the Stroke proxy, whose paint goes to the members, shows theirs.
#[test]
fn the_stroke_panel_shows_and_edits_a_groups_own_stroke() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 250.0));
    run(&mut s, "stroke.set", json!({"ids": [a.0, b.0], "weight": 2}));
    let g = NodeId(run(&mut s, "object.group", json!({"ids": [a.0, b.0]}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addStroke", json!({"ids": [g.0]}));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    let width = |s: &Session, id: NodeId| node(s, id).appearance.stroke().unwrap().width;
    run(&mut s, "stroke.set", json!({"weight": 5}));
    assert_eq!((s.shown_stroke().unwrap().width, width(&s, g), width(&s, a)), (5.0, 5.0, 2.0));
    run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": 3}));
    assert!(!s.active().unwrap().stroke_mixed().weight, "one stroke is shown, whatever the members have");
    run(&mut s, "stroke.weightUp", json!({}));
    assert_eq!((s.shown_stroke().unwrap().width, width(&s, g), width(&s, a)), (6.0, 6.0, 2.0));
    run(&mut s, "stroke.weightDown", json!({"ids": [g.0, g.0]}));
    assert_eq!(width(&s, g), 5.0, "a group given twice takes one step");
    run(&mut s, "stroke.setAdvanced", json!({"arrowScale": [50, 200]}));
    assert_eq!(s.shown_stroke().unwrap().arrow_scale, (50.0, 200.0));
    assert_eq!(node(&s, a).appearance.stroke().unwrap().arrow_scale, (100.0, 100.0));
    let own = node(&s, g).appearance.stroke().unwrap().clone();
    run(&mut s, "stroke.setAdvanced", json!({"arrowScale": [75, 150], "target": "contents"}));
    for id in [a, b] {
        assert_eq!(node(&s, id).appearance.stroke().unwrap().arrow_scale, (75.0, 150.0));
    }
    assert_eq!(node(&s, g).appearance.stroke().unwrap(), &own, "the group's own stroke stays unchanged");
    run(&mut s, "stroke.set", json!({"weight": 4, "target": "contents"}));
    assert_eq!((width(&s, g), width(&s, a), width(&s, b)), (5.0, 4.0, 4.0));
    run(&mut s, "stroke.setAdvanced", json!({"brush": "3 pt. Round"}));
    assert_eq!(node(&s, a).appearance.stroke().unwrap().brush.as_deref(), Some("3 pt. Round"));
    assert!(node(&s, g).appearance.stroke().unwrap().brush.is_none());
    // New art takes the stroke's color and weight from one place: the members, which the proxy shows.
    run(&mut s, "select.none", json!({}));
    s.paint.stroke_width = 0.5;
    run(&mut s, "select.add", json!({"ids": [g.0]}));
    assert_eq!(s.paint.stroke_width, 4.0);
    // The group targeted in the Layers panel, with members whose weights differ, leaves it as it is.
    run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": 3}));
    run(&mut s, "select.none", json!({}));
    s.paint.stroke_width = 0.5;
    run(&mut s, "layer.target", json!({"id": g.0}));
    assert_eq!((s.active().unwrap().selection.objects.as_slice(), s.paint.stroke_width), (&[g][..], 0.5));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "paint.setStroke", json!({"gradient": {}}));
    run(&mut s, "paint.editGradient", json!({"stroke": true, "strokeMode": "along"}));
    assert_eq!(s.proxy_stroke_mode(), Some(vectorcraft_doc::StrokeGradientMode::Along), "the gradient is on the members");
    assert_eq!(s.shown_stroke().unwrap().gradient_mode, vectorcraft_doc::StrokeGradientMode::Within, "the group's own stroke keeps its mode");
}

/// A group's own stroke can align inside or outside only when all its painted objects enclose an area.
#[test]
fn a_groups_own_stroke_aligns_only_when_its_contents_enclose_an_area() {
    for open in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 100.0);
        let b = if open {
            NodeId(run(&mut s, "shape.line", json!({"x1": 250, "y1": 100, "x2": 350, "y2": 200}))["id"].as_u64().unwrap())
        } else {
            rect(&mut s, 250.0)
        };
        let g = NodeId(run(&mut s, "object.group", json!({"ids": [a.0, b.0]}))["id"].as_u64().unwrap());
        run(&mut s, "appearance.addStroke", json!({"ids": [g.0]}));
        run(&mut s, "select.set", json!({"ids": [g.0]}));
        assert_eq!(s.active().unwrap().stroke_mixed().can_align, !open);
    }
}

/// With nothing selected the Gradient panel's stroke mode is the next object's, and it is none for a
/// selected object without a stroke.
#[test]
fn proxy_stroke_mode_without_a_stroke_on_the_selection() {
    use vectorcraft_doc::StrokeGradientMode;
    let mut s = session();
    let a = rect(&mut s, 100.0);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setStroke", json!({"gradient": {}}));
    run(&mut s, "paint.editGradient", json!({"stroke": true, "strokeMode": "across"}));
    assert_eq!(s.proxy_stroke_mode(), Some(StrokeGradientMode::Across));
    run(&mut s, "appearance.removeItem", json!({"ids": [a.0], "index": 1}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert_eq!(s.proxy_stroke_mode(), None);
    assert_eq!(Session::new().proxy_stroke_mode(), None, "no document");
}

/// `brushed_strokes_profiled` reads the strokes `stroke.set` edits: a group's own stroke when it
/// has one, else its members'. It answers only while each of them draws with a brush, and not
/// while an object has no stroke row, which `stroke.set` would give a plain stroke.
#[test]
fn brushed_strokes_profiled_reads_the_strokes_stroke_set_edits() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 250.0));
    run(&mut s, "brush.apply", json!({"ids": [a.0, b.0], "name": "Bristle Round"}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    assert_eq!(s.brushed_strokes_profiled(), Some(false), "both draw with a brush, neither has a profile");
    run(&mut s, "stroke.set", json!({"ids": [b.0], "profile": "lens"}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    assert_eq!(s.brushed_strokes_profiled(), Some(true), "one has a profile");
    let g = NodeId(run(&mut s, "object.group", json!({"ids": [a.0, b.0]}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert_eq!(s.brushed_strokes_profiled(), Some(true), "a group without its own stroke: its members'");
    run(&mut s, "appearance.addStroke", json!({"ids": [g.0]}));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert_eq!(s.brushed_strokes_profiled(), None, "the group's own plain stroke takes the profile");
    let c = rect(&mut s, 400.0);
    run(&mut s, "appearance.removeItem", json!({"ids": [c.0], "index": 1}));
    assert!(node(&s, c).appearance.stroke().is_none());
    run(&mut s, "select.set", json!({"ids": [a.0, c.0]}));
    assert_eq!(s.brushed_strokes_profiled(), None, "an object without a stroke row takes a plain stroke");
}

/// `edited_strokes_profiled` reads the same strokes, with or without a brush: one profiled member
/// counts, and a group's own uniform stroke, which `stroke.set` edits instead, hides its members'
/// profiles. With an object without a stroke row among the targets the answer is false, since a
/// profile from `stroke.set` would give that object a plain stroke. Type without an Appearance row
/// is left out.
#[test]
fn edited_strokes_profiled_reads_the_strokes_stroke_set_edits() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 250.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    assert!(!s.edited_strokes_profiled(), "neither has a profile");
    run(&mut s, "stroke.set", json!({"ids": [b.0], "profile": "lens"}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    assert!(s.edited_strokes_profiled(), "the second one has a profile");
    let g = NodeId(run(&mut s, "object.group", json!({"ids": [a.0, b.0]}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert!(s.edited_strokes_profiled(), "a group without its own stroke: its members'");
    run(&mut s, "appearance.addStroke", json!({"ids": [g.0]}));
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert!(!s.edited_strokes_profiled(), "the group's own uniform stroke");
    let c = rect(&mut s, 400.0);
    run(&mut s, "appearance.removeItem", json!({"ids": [c.0], "index": 1}));
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    assert!(s.edited_strokes_profiled(), "the profiled member alone");
    run(&mut s, "select.set", json!({"ids": [b.0, c.0]}));
    assert!(!s.edited_strokes_profiled(), "an object without a stroke row");
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Hi"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [t.0, b.0]}));
    assert!(s.edited_strokes_profiled(), "type is left out");
    run(&mut s, "select.set", json!({"ids": []}));
    assert!(!s.edited_strokes_profiled(), "nothing selected");
}

/// A compound shape's own stroke is the one `stroke.set` edits: brushed members do not count.
#[test]
fn brushed_strokes_profiled_reads_a_compound_shapes_own_stroke() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 120.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let c = NodeId(run(&mut s, "object.compoundShape.make", json!({"mode": "add"}))["id"].as_u64().unwrap());
    assert!(node(&s, c).appearance.stroke().is_some_and(|st| st.brush.is_none()), "the compound shape's own plain stroke");
    s.edit("Brush", |d, _| {
        for id in [a, b] {
            if let Some(st) = d.node_mut(id).and_then(|n| n.appearance.stroke_mut()) {
                st.brush = Some("Bristle Round".into());
            }
        }
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    assert_eq!(s.brushed_strokes_profiled(), None);
    s.edit("Brush", |d, _| {
        d.node_mut(c).unwrap().appearance.stroke_mut().unwrap().brush = Some("Bristle Round".into());
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    assert_eq!(s.brushed_strokes_profiled(), Some(false));
}

/// A targeted layer with its own plain Stroke row active: `stroke.set` edits that row, so the
/// brushed path inside the layer does not count.
#[test]
fn brushed_strokes_profiled_reads_a_targeted_layers_active_stroke_row() {
    let mut s = session();
    let a = rect(&mut s, 100.0);
    run(&mut s, "brush.apply", json!({"ids": [a.0], "name": "Bristle Round"}));
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "layer.target", json!({"id": layer.0}));
    run(&mut s, "appearance.addStroke", json!({}));
    let rows = &node(&s, layer).appearance.items;
    let index = rows.iter().position(|it| matches!(it, AppearanceItem::Stroke(st) if st.brush.is_none())).expect("the layer's own stroke row");
    run(&mut s, "appearance.setActiveItem", json!({"index": index}));
    assert_eq!(s.brushed_strokes_profiled(), None, "the layer's plain stroke takes the profile");
    run(&mut s, "stroke.set", json!({"profile": "lens"}));
    assert!(node(&s, layer).appearance.items.get(index).is_some_and(|it| matches!(it, AppearanceItem::Stroke(st) if st.profile.is_some())));
    assert!(node(&s, a).appearance.stroke().is_some_and(|st| st.profile.is_none()), "the brushed path is left as it was");
}

/// A symbol instance selected with a brushed path takes no stroke from `stroke.set`, so it does
/// not count; the brushed path alone decides.
#[test]
fn brushed_strokes_profiled_leaves_out_symbol_instances() {
    let mut s = session();
    let a = rect(&mut s, 100.0);
    run(&mut s, "brush.apply", json!({"ids": [a.0], "name": "Bristle Round"}));
    let r = rect(&mut s, 300.0);
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    let inst = NodeId(run(&mut s, "symbol.new", json!({"name": "Dot"}))["id"].as_u64().unwrap());
    assert!(matches!(node(&s, inst).kind, NodeKind::SymbolInstance { .. }));
    run(&mut s, "select.set", json!({"ids": [a.0, inst.0]}));
    assert_eq!(s.brushed_strokes_profiled(), Some(false));
}

/// With the active row a stroke of the first object that another selected object has no equal
/// row for, `stroke.set` edits that object's top stroke, so its top stroke decides.
#[test]
fn brushed_strokes_profiled_falls_back_to_the_top_stroke_where_the_active_row_has_no_match() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 250.0));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "brush.apply", json!({"ids": [a.0, b.0], "name": "Bristle Round"}));
    run(&mut s, "stroke.set", json!({"ids": [b.0], "weight": 5}));
    let rows = &node(&s, a).appearance.items;
    let index = rows.iter().position(|it| matches!(it, AppearanceItem::Stroke(st) if st.brush.is_some())).expect("a's brushed stroke");
    assert!(index >= node(&s, b).appearance.items.len() || node(&s, b).appearance.items[index].is_fill(), "{rows:?}");
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": index}));
    assert_eq!(s.brushed_strokes_profiled(), Some(false), "b's top stroke has the brush too");
}

#[test]
fn text_items_take_item_paint() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Hi"}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "paint.setFill", json!({"item": 0, "color": "#ff0000"}));
    let n = node(&s, t);
    assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#ff0000");
    let vectorcraft_doc::NodeKind::Text(tx) = &n.kind else { panic!() };
    assert_ne!(tx.first_style().fill, Paint::solid(Color::from_hex("#ff0000").unwrap()));
}

#[test]
fn effects_land_on_the_targeted_item() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    let r = run(&mut s, "effect.apply", json!({"effect": "distort.roughen", "item": 1}));
    assert_eq!((r["index"].clone(), r["item"].clone()), (json!(0), json!(1)));
    let n = node(&s, id);
    assert_eq!(stroke(&n, 1).effects.len(), 1);
    assert!(n.appearance.effects.is_empty() && n.appearance.items[0].effects().is_empty());
    run(&mut s, "edit.undo", json!({}));
    assert!(stroke(&node(&s, id), 1).effects.is_empty());
    assert!(s.execute("effect.apply", &json!({"effect": "distort.roughen", "item": 9})).is_err());
    assert!(s.execute("effect.apply", &json!({"effect": "distort.roughen", "item": -1})).is_err());
    // The active item takes the Effect menu's effects (and its alias).
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    run(&mut s, "appearance.addEffect", json!({"effect": "stylize.roundCorners"}));
    let n = node(&s, id);
    assert_eq!(n.appearance.items[0].effects().iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["distort.twist", "stylize.roundCorners"]);
    let l = run(&mut s, "effect.list", json!({}));
    assert_eq!(l["activeItem"], 0);
    assert_eq!(l["applied"][0]["items"][0]["kind"], "fill");
    assert_eq!(l["applied"][0]["items"][0]["effects"].as_array().unwrap().len(), 2);
    // Sub-row eye, duplicate and delete address the item's list.
    run(&mut s, "effect.setParams", json!({"index": 1, "visible": false}));
    run(&mut s, "effect.duplicate", json!({"index": 0}));
    run(&mut s, "effect.remove", json!({"index": 2}));
    let fx = node(&s, id).appearance.items[0].effects().clone();
    assert_eq!(fx.iter().map(|e| (e.id.as_str(), e.visible)).collect::<Vec<_>>(), [("distort.twist", true), ("distort.twist", true)]);
    assert!(s.execute("effect.remove", &json!({"index": 5})).is_err());
    // `item: null` addresses the object's own effects.
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "item": null}));
    assert_eq!(node(&s, id).appearance.effects.len(), 1);
}

#[test]
fn per_fill_offset_path_renders() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let render =
        |s: &Session| vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
    assert_eq!(render(&s).pixel(90, 150)[3], 0);
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 20}, "item": 0}));
    assert_eq!(node(&s, id).appearance.items[0].effects().len(), 1);
    let px = render(&s).pixel(90, 150);
    assert!(px[0] > 200 && px[3] > 200, "{px:?}");
}

/// A negative Offset Path keeps a ring whose counter is narrower than twice the offset (#12686).
#[test]
fn negative_offset_path_keeps_a_ring_with_a_narrow_counter() {
    let mut s = session();
    let ring = "M100 100L200 100L200 140L100 140ZM120 118L120 122L180 122L180 118Z";
    let id = NodeId(run(&mut s, "path.create", json!({"d": ring}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": -5}, "item": null}));
    let pixels = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
    // The walls above and below the counter were 18 high and are now 8 high.
    for (y, alpha) in [(102, 0), (109, 255), (116, 0), (120, 0), (124, 0), (131, 255), (138, 0)] {
        assert_eq!(pixels.pixel(150, y)[3], alpha, "row {y}");
    }
    // The walls beside it were 20 wide and are now 10 wide.
    for (x, alpha) in [(102, 0), (110, 255), (118, 0), (182, 0), (190, 255), (198, 0)] {
        assert_eq!(pixels.pixel(x, 120)[3], alpha, "column {x}");
    }
}

/// A small negative Offset Path thins a letter that has a counter and does not remove it (#12686).
#[test]
fn small_negative_offset_path_keeps_letters_with_counters() {
    let inked = |offset: Option<f64>| {
        let mut s = session();
        let text = json!({"x": 100, "y": 200, "text": "g", "size": 72, "font": "Source Sans 3"});
        let id = NodeId(run(&mut s, "text.create", text)["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        if let Some(offset) = offset {
            run(&mut s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": offset}, "item": null}));
        }
        let pixels = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
        (0..400).flat_map(|y| (0..400).map(move |x| (x, y))).filter(|&(x, y)| pixels.pixel(x, y)[3] > 0).collect::<Vec<(u32, u32)>>()
    };
    let plain = inked(None);
    let mut last = plain.clone();
    for inset in [0.5, 1.0, 1.5_f64] {
        let left = inked(Some(-inset));
        assert!(left.len() < last.len() && left.iter().all(|p| last.contains(p)), "an inset of {inset} thins the letter");
        // No part of the letter is gone: each of its pixels is near one that is left.
        let reach = inset.ceil() as u32 + 2;
        let lost = plain.iter().find(|p| !left.iter().any(|q| p.0.abs_diff(q.0) <= reach && p.1.abs_diff(q.1) <= reach));
        assert_eq!(lost, None, "an inset of {inset} removes the letter there");
        last = left;
    }
}

#[test]
fn text_fill_items_composite_with_their_opacity() {
    let mut s = session();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 200, "text": "HIM", "size": 150}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [t.0]}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "color": "#ff0000"}));
    let render =
        |s: &Session| vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
    let opaque = render(&s);
    // A pixel the red fill covers fully (over the black character fill).
    let (x, y) = (0..400u32).flat_map(|y| (0..400u32).map(move |x| (x, y))).find(|&(x, y)| opaque.pixel(x, y) == [255, 0, 0, 255]).expect("red text");
    run(&mut s, "appearance.setItem", json!({"index": 0, "opacity": 50, "blend": "multiply"}));
    let px = render(&s).pixel(x, y);
    // Half of red multiplied over black: black.
    assert!(px[0] < 20 && px[3] == 255, "{px:?}");
    run(&mut s, "appearance.setItem", json!({"index": 0, "blend": "normal"}));
    let px = render(&s).pixel(x, y);
    assert!((110..=145).contains(&px[0]) && px[1] < 10, "{px:?}");
}

#[test]
fn add_fill_and_stroke_copy_the_top_ones() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.addStroke", json!({})); // [Fill, Stroke, Fill, Stroke]
    let n = node(&s, id);
    assert_eq!(n.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "stroke", "fill", "stroke"]);
    assert_eq!(fill_paint(&n, 2).color().unwrap().to_hex(), "#ff0000");
    assert_eq!(stroke(&n, 3).width, 4.0);
    assert!(!n.appearance.is_basic());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, id).appearance.items.len(), 3);
}

/// With a fill row active, Add New Fill puts a fill with that row's paint right above it and makes
/// the new fill the active row; the rows above it stay where they are.
#[test]
fn add_fill_copies_the_active_fill_row_right_above_it() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#0000ff"})); // [red, Stroke, blue]
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "appearance.addFill", json!({}));
    let n = node(&s, id);
    assert_eq!(n.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "fill", "stroke", "fill"]);
    let hex = |i: usize| fill_paint(&n, i).color().unwrap().to_hex();
    assert_eq!((hex(0), hex(1), hex(3)), ("#ff0000".to_string(), "#ff0000".to_string(), "#0000ff".to_string()));
    assert_eq!(s.appearance_item(), Some(1), "the new fill is the active row");
    // The next edit goes to the new fill.
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    let n = node(&s, id);
    assert_eq!((fill_paint(&n, 0).color().unwrap().to_hex(), fill_paint(&n, 1).color().unwrap().to_hex()), ("#ff0000".into(), "#00ff00".into()));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, id).appearance.items.len(), 3);
    // An active stroke row, or ids, leave the new fill on top.
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "appearance.addFill", json!({}));
    assert_eq!(node(&s, id).appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "stroke", "fill", "fill"]);
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    assert_eq!(fill_paint(&node(&s, id), 4).color().unwrap().to_hex(), "#0000ff");
    assert_eq!(s.appearance_item(), Some(0));
}

/// With a fill row active, Add New Fill given `id` alone also puts a copy of the top fill on top,
/// and the active row stays.
#[test]
fn add_fill_with_id_leaves_the_active_fill_row_alone() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#0000ff"})); // [red, Stroke, blue]
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "appearance.addFill", json!({"id": id.0}));
    let n = node(&s, id);
    assert_eq!(n.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "stroke", "fill", "fill"]);
    assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#ff0000");
    assert_eq!(fill_paint(&n, 3).color().unwrap().to_hex(), "#0000ff");
    assert_eq!(s.appearance_item(), Some(0));
}

/// Add New Stroke copies the top stroke's weight but makes the new stroke at least 1 pt.
#[test]
fn add_stroke_is_at_least_one_point() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "stroke.set", json!({"weight": 0.5}));
    run(&mut s, "appearance.addStroke", json!({})); // [Fill, Stroke, Stroke]
    let n = node(&s, id);
    assert_eq!(stroke(&n, 1).width, 0.5);
    assert_eq!(stroke(&n, 2).width, 1.0);
}

/// The new fill above the active fill row takes only the row's paint: the row's opacity, blend
/// mode, visibility, overprint and effects are not copied (Duplicate Item copies those).
#[test]
fn add_fill_takes_only_the_active_fill_rows_paint() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "opacity": 40, "blend": "multiply", "visible": false}));
    run(&mut s, "effect.apply", json!({"effect": "distort.roughen", "item": 0}));
    run(&mut s, "object.setOverprint", json!({"fill": true, "item": 0}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "appearance.addFill", json!({}));
    let n = node(&s, id);
    assert_eq!(n.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "fill", "stroke"]);
    let (AppearanceItem::Fill(row), AppearanceItem::Fill(copy)) = (&n.appearance.items[0], &n.appearance.items[1]) else {
        panic!("the first two rows are not fills")
    };
    assert_eq!((row.opacity, row.blend, row.visible, row.overprint), (0.4, BlendMode::Multiply, false, true));
    assert_eq!(row.effects.len(), 1);
    assert_eq!(copy, &FillLayer::new(row.paint.clone()));
}

/// In a mixed selection the active fill row goes above itself in the first object; an object that
/// doesn't share that row gets a fill with its top fill's paint on top, as without an active row.
#[test]
fn add_fill_above_an_unshared_active_row_tops_the_other_objects() {
    let mut s = session();
    let (a, b) = mixed_circles(&mut s, true); // a [yellow, Stroke], b [red, green, Stroke]
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "appearance.addFill", json!({}));
    let (na, nb) = (node(&s, a), node(&s, b));
    assert_eq!(na.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "fill", "stroke"]);
    assert_eq!(fill_paint(&na, 1).color().unwrap().to_hex(), "#ffff00");
    assert_eq!(nb.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "fill", "stroke", "fill"]);
    assert_eq!(fill_paint(&nb, 3).color().unwrap().to_hex(), "#00ff00");
    assert_eq!(s.appearance_item(), Some(1));
}

/// The active row is a row of the first selected object, also when that object paints above the
/// others.
#[test]
fn add_fill_goes_above_the_active_row_of_the_first_selected_object() {
    let mut s = session();
    let (a, b) = mixed_circles(&mut s, true); // a [yellow, Stroke], b [red, green, Stroke]
    run(&mut s, "select.set", json!({"ids": [b.0, a.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 1})); // b's green fill
    run(&mut s, "appearance.addFill", json!({}));
    let (na, nb) = (node(&s, a), node(&s, b));
    assert_eq!(nb.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "fill", "fill", "stroke"]);
    assert_eq!(fill_paint(&nb, 2).color().unwrap().to_hex(), "#00ff00");
    assert_eq!(na.appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["fill", "stroke", "fill"]);
    assert_eq!(fill_paint(&na, 2).color().unwrap().to_hex(), "#ffff00");
    assert_eq!(s.appearance_item(), Some(2));
}

#[test]
fn set_item_and_remove_item() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.setItem", json!({"index": 1, "opacity": 50, "blend": "screen", "weight": 3, "color": "#0000ff"}));
    let n = node(&s, id);
    let st = stroke(&n, 1);
    assert_eq!((st.opacity, st.blend, st.width), (0.5, BlendMode::Screen, 3.0));
    assert_eq!(st.paint.color().unwrap().to_hex(), "#0000ff");
    run(&mut s, "appearance.setItem", json!({"index": 0, "visible": false, "opacity": 25}));
    let n = node(&s, id);
    assert!(!n.appearance.items[0].visible() && n.appearance.items[0].opacity() == 0.25);
    assert!(s.execute("appearance.setItem", &json!({})).is_err());
    run(&mut s, "appearance.removeItem", json!({"index": 0}));
    let n = node(&s, id);
    assert_eq!(n.appearance.items.len(), 1);
    assert!(n.appearance.fill().is_none() && n.appearance.stroke().is_some());
}

/// An invalid blend rejects an ordinary row edit before opacity, the document, or history changes.
#[test]
fn set_item_refuses_invalid_blends_on_ordinary_objects_atomically() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    select_with_a_step_to_redo(&mut s, &[id]);
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let steps = history(&s);
    for blend in [json!("bogus"), json!(42), json!(false), json!([]), json!({})] {
        let params = json!({"index": 0, "opacity": 40, "blend": blend});
        let err = s.execute("appearance.setItem", &params).unwrap_err().to_string();
        assert!(err.contains(&format!("unknown blend mode {blend}")), "{params}: {err}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(history(&s), steps);
    }
}

/// Null blend leaves an ordinary row's mode unchanged, including an opacity-only transparency edit.
#[test]
fn set_item_null_blend_keeps_the_ordinary_row_blend() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.setItem", json!({"index": 0, "blend": "multiply"}));
    let before = node(&s, id).appearance;
    let steps = history(&s);
    run(&mut s, "appearance.setItem", json!({"index": 0, "opacity": 40, "blend": null}));
    let after = node(&s, id).appearance;
    assert!(after.items[0].opacity() < before.items[0].opacity());
    assert_eq!(after.fill().unwrap().blend, before.fill().unwrap().blend);
    assert_eq!(history(&s).0, steps.0 + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, id).appearance, before);
    run(&mut s, "transparency.set", json!({"item": 0, "opacity": 40}));
    assert_eq!(node(&s, id).appearance, after);
}

#[test]
fn clear_and_reduce_to_basic() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "visible": false, "color": "#00ff00"}));
    run(&mut s, "appearance.setItem", json!({"index": 1, "opacity": 50}));
    run(&mut s, "effect.apply", json!({"effect": "distort.roughen", "item": 1}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "item": null}));
    run(&mut s, "transparency.set", json!({"opacity": 40, "blend": "multiply"}));
    // Reduce keeps the topmost visible fill and stroke, plain, and the object's transparency.
    run(&mut s, "appearance.reduceToBasic", json!({}));
    let n = node(&s, id);
    assert!(n.appearance.is_basic(), "{:?}", n.appearance);
    assert_eq!(stroke(&n, 1).paint, Paint::solid(Color::BLACK));
    assert_eq!((n.opacity, n.blend), (0.4, BlendMode::Multiply));
    // Clear leaves one None fill and stroke, and resets the object's Opacity row.
    run(&mut s, "appearance.clear", json!({}));
    let n = node(&s, id);
    assert_eq!(n.appearance, vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 1.0));
    assert_eq!((n.opacity, n.blend), (1.0, BlendMode::Normal));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, id).opacity, 0.4);
}

/// Reduce to Basic Appearance keeps the Appearance panel's active fill or stroke row instead of the
/// topmost one of its kind, in each selected object with the same stack. With `ids` it keeps the
/// topmost ones.
#[test]
fn reduce_to_basic_keeps_the_active_row() {
    let mut s = session();
    let a = rect(&mut s, 50.0);
    let b = rect(&mut s, 200.0);
    let c = rect(&mut s, 300.0);
    let stack = |s: &mut Session| {
        run(s, "appearance.addFill", json!({}));
        run(s, "appearance.addStroke", json!({})); // [Fill, Stroke, Fill, Stroke]
        run(s, "appearance.setItem", json!({"index": 0, "color": "#00ff00"}));
        run(s, "appearance.setItem", json!({"index": 2, "color": "#ff0000"}));
        run(s, "appearance.setItem", json!({"index": 1, "weight": 7}));
    };
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    stack(&mut s);
    // The lower, green fill row is active: both objects keep it and their top stroke.
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "appearance.reduceToBasic", json!({}));
    for id in [a, b] {
        let n = node(&s, id);
        assert!(n.appearance.is_basic(), "{:?}", n.appearance);
        assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#00ff00");
        assert_eq!(stroke(&n, 1).width, 1.0);
    }
    // The lower stroke row is active: it stays, with the top fill.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "appearance.reduceToBasic", json!({}));
    let n = node(&s, a);
    assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#ff0000");
    assert_eq!(stroke(&n, 1).width, 7.0);
    // Given ids, the topmost fill and stroke stay.
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    stack(&mut s);
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "appearance.reduceToBasic", json!({"ids": [c.0]}));
    let n = node(&s, c);
    assert_eq!(fill_paint(&n, 0).color().unwrap().to_hex(), "#ff0000");
    assert_eq!(stroke(&n, 1).width, 1.0);
}

/// The active row is a row of the first selected object even when that object paints above the
/// others; another object without an equal row keeps its topmost fill.
#[test]
fn reduce_to_basic_keeps_the_active_row_of_the_first_selected_object() {
    let mut s = session();
    let a = rect(&mut s, 50.0);
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#0000ff"})); // [Fill, Stroke, Fill blue]
    let b = rect(&mut s, 200.0);
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "color": "#00ff00"}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#ff0000"})); // [Fill green, Stroke, Fill red]
    run(&mut s, "select.set", json!({"ids": [b.0, a.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "appearance.reduceToBasic", json!({}));
    assert_eq!(fill_paint(&node(&s, b), 0).color().unwrap().to_hex(), "#00ff00");
    assert_eq!(fill_paint(&node(&s, a), 0).color().unwrap().to_hex(), "#0000ff");
}

/// Three objects with equal stacks, the third's lower fill changed; the lower, green fill row of
/// the first is active, selected a, b, c.
fn three_with_one_changed(s: &mut Session) -> [NodeId; 3] {
    let ids = [rect(s, 50.0), rect(s, 200.0), rect(s, 300.0)];
    run(s, "select.set", json!({"ids": ids.map(|id| id.0)}));
    run(s, "appearance.addFill", json!({}));
    run(s, "appearance.setItem", json!({"index": 0, "color": "#00ff00"}));
    run(s, "appearance.setItem", json!({"index": 2, "color": "#ff0000"})); // [Fill green, Stroke, Fill red]
    run(s, "appearance.setItem", json!({"index": 0, "color": "#0000ff", "ids": [ids[2].0]}));
    run(s, "appearance.setActiveItem", json!({"index": 0}));
    ids
}

/// The active row is matched in each other object on its own: one object without an equal row
/// does not stop another that has one from keeping it.
#[test]
fn reduce_to_basic_keeps_the_active_row_in_each_object_that_has_it() {
    let mut s = session();
    let [a, b, c] = three_with_one_changed(&mut s);
    run(&mut s, "appearance.reduceToBasic", json!({}));
    assert_eq!(fill_paint(&node(&s, a), 0).color().unwrap().to_hex(), "#00ff00");
    assert_eq!(fill_paint(&node(&s, b), 0).color().unwrap().to_hex(), "#00ff00");
    assert_eq!(fill_paint(&node(&s, c), 0).color().unwrap().to_hex(), "#ff0000");
}

/// Add New Fill puts its copy of the active row right above that row in each object that has an
/// equal row, even when another selected object has none.
#[test]
fn add_fill_copies_the_active_row_in_each_object_that_has_it() {
    let mut s = session();
    let [a, b, _] = three_with_one_changed(&mut s);
    run(&mut s, "appearance.addFill", json!({}));
    for id in [a, b] {
        let n = node(&s, id);
        assert_eq!(fill_paint(&n, 1).color().unwrap().to_hex(), "#00ff00", "{:?}", n.appearance);
        assert_eq!(fill_paint(&n, 3).color().unwrap().to_hex(), "#ff0000", "{:?}", n.appearance);
    }
}

/// A paint edit of the active row changes the equal row of each object that has one, even when
/// another selected object has none; that object's row stands for itself, as with only it and the
/// first selected object selected.
#[test]
fn paint_edits_change_the_active_row_in_each_object_that_has_it() {
    let mut s = session();
    let [a, b, c] = [rect(&mut s, 50.0), rect(&mut s, 200.0), rect(&mut s, 300.0)];
    run(&mut s, "select.set", json!({"ids": [a.0, b.0, c.0]}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "color": "#00ff00"}));
    run(&mut s, "appearance.setItem", json!({"index": 2, "color": "#ff0000"})); // [Fill green, Stroke, Fill red]
    // b gets a yellow fill below the others: [Fill yellow, Fill green, Stroke, Fill red].
    run(&mut s, "appearance.addFill", json!({"ids": [b.0]}));
    run(&mut s, "appearance.moveItem", json!({"ids": [b.0], "from": 3, "to": 0}));
    run(&mut s, "appearance.setItem", json!({"ids": [b.0], "index": 0, "color": "#ffff00"}));
    run(&mut s, "appearance.setItem", json!({"ids": [c.0], "index": 0, "color": "#0000ff"})); // [Fill blue, Stroke, Fill red]
    run(&mut s, "select.set", json!({"ids": [a.0, b.0, c.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "paint.setFill", json!({"color": "#ff00ff"}));
    let (na, nb, nc) = (node(&s, a), node(&s, b), node(&s, c));
    assert_eq!(fill_paint(&na, 0).color().unwrap().to_hex(), "#ff00ff");
    assert_eq!(fill_paint(&nb, 1).color().unwrap().to_hex(), "#ff00ff", "{:?}", nb.appearance);
    assert_eq!(fill_paint(&nb, 0).color().unwrap().to_hex(), "#ffff00", "{:?}", nb.appearance);
    assert_eq!(fill_paint(&nc, 0).color().unwrap().to_hex(), "#ff00ff", "{:?}", nc.appearance);
}

/// An object-level effect is removed from each object that has an equal one, even when another
/// selected object has none.
#[test]
fn removing_an_effect_reaches_each_object_that_has_it() {
    let mut s = session();
    let [a, b, c] = [rect(&mut s, 50.0), rect(&mut s, 200.0), rect(&mut s, 300.0)];
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "stylize.feather", "item": null}));
    run(&mut s, "effect.apply", json!({"ids": [a.0, b.0], "effect": "distort.twist", "item": null}));
    // a has [feather, twist], b [twist], c none.
    run(&mut s, "select.set", json!({"ids": [a.0, b.0, c.0]}));
    run(&mut s, "effect.remove", json!({"index": 1, "item": null, "aligned": true}));
    let ids = |id: NodeId| node(&s, id).appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(a), ["stylize.feather"]);
    assert!(ids(b).is_empty(), "b loses its twist: {:?}", ids(b));
    assert!(ids(c).is_empty());
}

#[test]
fn aligned_multi_index_effect_edits_match_each_target_once() {
    use crate::cmd::{appearance::stacks_matched, effect_lists_matched};

    let mut s = session();
    let (first, other) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    run(&mut s, "appearance.setItem", json!({"id": other.0, "index": 0, "color": "#123456"}));
    for (id, effects) in [(first, &["distort.twist", "distort.roughen"][..]), (other, &["distort.roughen"][..])] {
        for effect in effects {
            run(&mut s, "effect.apply", json!({"id": id.0, "item": 0, "effect": effect}));
        }
    }
    run(&mut s, "select.set", json!({"ids": [first.0, other.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let params = json!({"aligned": true, "indices": [0, 1]});
    for (cmd, sizes) in [("effect.duplicate", [4, 2]), ("effect.remove", [0, 0])] {
        let (stacks, effects) = (stacks_matched(), effect_lists_matched());
        let result = run(&mut s, cmd, params.clone());
        assert_eq!(stacks_matched() - stacks, 1, "{cmd} aligned the same stacks again");
        assert_eq!(effect_lists_matched() - effects, 1, "{cmd} aligned the same effect lists again");
        assert_eq!(result["ids"], json!([first.0, other.0]));
        for (id, size) in [first, other].into_iter().zip(sizes) {
            assert_eq!(node(&s, id).appearance.effects_at(Some(0)).unwrap().len(), size);
        }
        run(&mut s, "edit.undo", json!({}));
    }

    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    let bad_indices = json!({"aligned": true, "indices": [0, 2]});
    assert!(s.execute("effect.remove", &bad_indices).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(history(&s), steps);

    let reply = run(&mut s, "effect.duplicate", json!({"ids": [first.0, first.0], "item": 0, "indices": [0, 1]}));
    assert_eq!(reply["ids"], json!([first.0]));
    assert_eq!(node(&s, first).appearance.effects_at(Some(0)).unwrap().len(), 4);
}

#[test]
fn aligned_active_row_edits_match_effects_within_the_resolved_row() {
    let mut s = session();
    let [shifted, first, different, missing] = [rect(&mut s, 10.0), rect(&mut s, 130.0), rect(&mut s, 250.0), rect(&mut s, 370.0)];
    run(&mut s, "appearance.addFill", json!({"ids": [first.0, shifted.0, different.0]}));
    run(&mut s, "effect.apply", json!({"ids": [shifted.0, different.0], "item": 2, "effect": "stylize.feather"}));
    run(&mut s, "effect.apply", json!({"ids": [first.0, shifted.0], "item": 2, "effect": "distort.twist"}));
    run(&mut s, "effect.apply", json!({"ids": [missing.0], "item": null, "effect": "distort.twist"}));
    run(&mut s, "select.set", json!({"ids": [first.0, shifted.0, different.0, missing.0]}));

    for (command, params) in [
        ("effect.setParams", json!({"index": 0, "visible": false, "aligned": true})),
        ("effect.duplicate", json!({"index": 0, "aligned": true})),
        ("effect.remove", json!({"index": 0, "aligned": true})),
    ] {
        run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
        let before = [first, shifted, different, missing].map(|id| node(&s, id).appearance);
        let reply = run(&mut s, command, params);
        for (id, original, index) in [(first, &before[0], 0), (shifted, &before[1], 1)] {
            let mut expected = original.clone();
            let effects = expected.effects_mut(Some(2)).unwrap();
            match command {
                "effect.setParams" => effects[index].visible = false,
                "effect.duplicate" => effects.insert(index + 1, effects[index].clone()),
                "effect.remove" => {
                    effects.remove(index);
                }
                _ => panic!("unexpected command {command}"),
            }
            assert_eq!(node(&s, id).appearance, expected, "{command} on {id:?}");
        }
        assert_eq!(reply["ids"], json!([shifted.0, first.0]), "{command}");
        assert_eq!(node(&s, different).appearance, before[2], "{command} on a different effect");
        assert_eq!(node(&s, missing).appearance, before[3], "{command} on an object without the row");
        run(&mut s, "edit.undo", json!({}));
    }
}

#[test]
fn an_aligned_effect_edit_uses_the_reference_index_above_the_alignment_limit() {
    let mut s = session();
    let id = rect(&mut s, 10.0);
    run(&mut s, "effect.apply", json!({"item": null, "effect": "distort.twist"}));
    s.edit("Seed a large effect stack", |d, _| {
        let effects = &mut d.node_mut(id).unwrap().appearance.effects;
        effects[0].visible = false;
        effects.resize(1025, effects[0].clone());
        effects[1024].visible = true;
        Ok(())
    })
    .unwrap();
    let before = node(&s, id).appearance;
    let err = s.execute("effect.remove", &json!({"index": 1025, "item": null, "aligned": true})).unwrap_err();
    assert!(err.to_string().contains("no effect at index 1025"));
    assert_eq!(node(&s, id).appearance, before);

    let reply = run(&mut s, "effect.remove", json!({"index": 1024, "item": null, "aligned": true}));
    assert_eq!(reply["ids"], json!([id.0]));
    assert_eq!(node(&s, id).appearance.effects, before.effects[..1024]);
}

/// b `[Fill red, Fill white, Stroke]` above a `[Fill white, Stroke]`, selected b first: b's rows 1
/// and 2 equal a's rows 0 and 1.
fn reversed_pair(s: &mut Session) -> (NodeId, NodeId) {
    let a = rect(s, 50.0);
    let b = rect(s, 200.0);
    run(s, "appearance.addFill", json!({}));
    run(s, "appearance.moveItem", json!({"from": 2, "to": 0}));
    run(s, "appearance.setItem", json!({"index": 0, "color": "#ff0000"}));
    run(s, "select.set", json!({"ids": [b.0, a.0]}));
    (a, b)
}

/// The active row is a row of the first selected object also for paint, stroke and effect edits
/// when that object paints above the others.
#[test]
fn edits_change_the_active_row_of_the_first_selected_object() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "appearance.setActiveItem", json!({"index": 0})); // b's red fill
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    let (na, nb) = (node(&s, a), node(&s, b));
    assert_eq!(fill_paint(&nb, 0).color().unwrap().to_hex(), "#00ff00");
    assert_eq!(*fill_paint(&nb, 1), Paint::solid(Color::WHITE));
    // a shares no red row, so its fill row 0 changes, as for an active row the objects don't share.
    assert_eq!(fill_paint(&na, 0).color().unwrap().to_hex(), "#00ff00");
    run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    let nb = node(&s, b);
    assert_eq!((nb.appearance.items[0].effects().len(), nb.appearance.items[1].effects().len()), (1, 0));

    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "appearance.setActiveItem", json!({"index": 1})); // b's white fill, a's row 0
    run(&mut s, "paint.editGradient", json!({"kind": "radial"}));
    let (na, nb) = (node(&s, a), node(&s, b));
    assert!(matches!(fill_paint(&nb, 1), Paint::Gradient(_)), "b's white fill takes the gradient");
    assert!(matches!(fill_paint(&na, 0), Paint::Gradient(_)), "so does a's equal fill");
    assert_eq!(fill_paint(&nb, 0).color().unwrap().to_hex(), "#ff0000");
    assert!(!matches!(stroke(&nb, 2).paint, Paint::Gradient(_)) && !matches!(stroke(&na, 1).paint, Paint::Gradient(_)));
    // The effect goes on the equal rows, and the reply names the active row of b.
    run(&mut s, "appearance.setActiveItem", json!({"index": 2})); // b's stroke, a's row 1
    let r = run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    assert_eq!(r["item"], 2);
    let (na, nb) = (node(&s, a), node(&s, b));
    assert_eq!((stroke(&nb, 2).effects.len(), stroke(&na, 1).effects.len()), (1, 1));
    // With nothing selected an aligned item is an error, not a crash.
    run(&mut s, "select.set", json!({"ids": []}));
    let e = s.execute("effect.remove", &json!({"index": 0, "item": 0, "aligned": true})).unwrap_err().to_string();
    assert!(!e.contains("internal error"), "{e}");
}

/// After an aligned Remove Item or Duplicate Item, the active row follows the rows that changed in
/// the first selected object, also when that object paints above the others.
#[test]
fn aligned_remove_and_duplicate_keep_the_active_row_of_the_first_selected_object() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "appearance.setActiveItem", json!({"index": 2})); // b's stroke
    // b's white fill, row 1, is a's row 0. The stroke moves down to row 1 in b.
    run(&mut s, "appearance.removeItem", json!({"indices": [1], "aligned": true}));
    assert_eq!((node(&s, a).appearance.items.len(), node(&s, b).appearance.items.len()), (1, 2));
    assert_eq!(s.appearance_item(), Some(1));
    assert_eq!(fill_paint(&node(&s, b), 0).color().unwrap().to_hex(), "#ff0000");

    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "appearance.setActiveItem", json!({"index": 1})); // b's white fill, a's row 0
    // The copy goes above b's white fill, at 2; the active row stays on the original.
    run(&mut s, "appearance.duplicateItem", json!({"indices": [1], "aligned": true}));
    assert_eq!((node(&s, a).appearance.items.len(), node(&s, b).appearance.items.len()), (3, 4));
    assert_eq!(s.appearance_item(), Some(1));
}

/// An aligned row of the selection is a row of the first selected object's stack, which the panel lists, also when that
/// object paints above the others: the white fill, row 1 of b and row 0 of a, changes in both, and no other row does.
#[test]
fn aligned_rows_are_rows_of_the_first_selected_object() {
    let edits = [
        ("appearance.setItem", json!({"index": 1, "visible": false})),
        ("appearance.setItem", json!({"index": 1, "color": "#00ff00"})),
        ("paint.setFill", json!({"item": 1, "color": "#00ff00"})),
        ("paint.editGradient", json!({"item": 1, "kind": "radial"})),
        ("transparency.set", json!({"item": 1, "opacity": 40})),
        ("effect.apply", json!({"item": 1, "effect": "distort.twist"})),
    ];
    for (command, mut params) in edits {
        let mut s = session();
        let (a, b) = reversed_pair(&mut s);
        let rows = |s: &Session| [a, b].map(|id| node(s, id).appearance.items.clone());
        let [a_was, b_was] = rows(&s);
        params["aligned"] = json!(true);
        run(&mut s, command, params.clone());
        let [a_now, b_now] = rows(&s);
        assert_eq!(a_now[0], b_now[1], "{command} {params} changes the shared fill alike");
        assert_ne!(b_now[1], b_was[1], "{command} {params} changes the row the panel lists");
        assert_eq!((&b_now[0], &b_now[2], &a_now[1]), (&b_was[0], &b_was[2], &a_was[1]), "{command} {params} leaves the other rows");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(rows(&s), [a_was, b_was], "{command} {params} is one undo step");
    }
}

/// Ids given with an aligned row keep their order: the row is in the first one's stack, whatever is selected first.
#[test]
fn aligned_rows_of_given_ids_are_rows_of_the_first_id() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "appearance.removeItem", json!({"ids": [a.0, b.0], "index": 0, "aligned": true}));
    assert_eq!((node(&s, a).appearance.items.len(), node(&s, b).appearance.items.len()), (1, 2));
    assert_eq!(fill_paint(&node(&s, b), 0).color().unwrap().to_hex(), "#ff0000", "b loses the white fill");
}

/// An aligned stroke row changes the stroke of both objects, and the same index names a fill in the other one.
#[test]
fn an_aligned_stroke_row_is_a_row_of_the_first_selected_object() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "stroke.set", json!({"item": 2, "weight": 9, "aligned": true}));
    assert_eq!((stroke(&node(&s, a), 1).width, stroke(&node(&s, b), 2).width), (9.0, 9.0));
}

/// The active row's opacity changes in the equal row of each object when the first selected one paints above the others.
#[test]
fn the_active_rows_opacity_reaches_the_equal_row_of_the_objects_below() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "transparency.set", json!({"opacity": 40}));
    let opacities = |id| node(&s, id).appearance.items.iter().map(AppearanceItem::opacity).collect::<Vec<_>>();
    assert_eq!((opacities(a), opacities(b)), (vec![0.4, 1.0], vec![1.0, 0.4, 1.0]));
}

/// An aligned effect of the objects themselves is an effect of the first selected object's list.
#[test]
fn an_aligned_object_effect_is_one_of_the_first_selected_object() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "stylize.feather", "item": null}));
    run(&mut s, "effect.apply", json!({"ids": [a.0, b.0], "effect": "distort.twist", "item": null}));
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "distort.roughen", "item": null}));
    // b lists [feather, twist] and a has [twist, roughen]: effect 1 is the twist of both.
    run(&mut s, "effect.remove", json!({"index": 1, "item": null, "aligned": true}));
    let effects = |id| node(&s, id).appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!((effects(a), effects(b)), (vec!["distort.roughen".to_string()], vec!["stylize.feather".to_string()]));
}

/// The index an aligned `effect.apply` on the selection replies with names the new effect in the next aligned command,
/// also when the first selected object paints above the others and has more effects.
#[test]
fn an_aligned_effect_apply_replies_with_an_index_aligned_commands_take() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "stylize.feather", "item": null}));
    let reply = run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": null, "aligned": true}));
    assert_eq!(reply["ids"], json!([b.0, a.0]));
    assert_eq!(reply["index"], json!(1));
    run(&mut s, "effect.remove", json!({"ids": reply["ids"], "item": reply["item"], "index": reply["index"], "aligned": true}));
    let effects = |id| node(&s, id).appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!((effects(a), effects(b)), (vec![], vec!["stylize.feather".to_string()]));
}

#[test]
fn an_aligned_effect_move_replies_with_a_row_aligned_commands_take() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "stylize.feather", "item": null}));
    for (id, item) in [(a, 1), (b, 2)] {
        for effect in ["distort.twist", "distort.roughen"] {
            run(&mut s, "effect.apply", json!({"ids": [id.0], "item": item, "effect": effect}));
        }
    }
    let reply = run(&mut s, "effect.move", json!({"fromItem": 2, "from": 1, "to": 0, "aligned": true}));
    assert_eq!(reply["ids"], json!([b.0, a.0]));
    assert_eq!(reply["item"], json!(2));
    assert_eq!(reply["index"], json!(0));
    run(&mut s, "effect.remove", json!({"ids": reply["ids"], "item": reply["item"], "index": reply["index"], "aligned": true}));
    for (id, item) in [(a, 1), (b, 2)] {
        let n = node(&s, id);
        let effects: Vec<_> = n.appearance.items[item].effects().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(effects, ["distort.twist"]);
    }
}

#[test]
fn aligned_row_edits_reject_a_row_missing_from_the_first_selected_object() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    select_with_a_step_to_redo(&mut s, &[a, b]);
    assert!(node(&s, a).appearance.items.get(2).is_none());
    assert!(node(&s, b).appearance.items.get(2).is_some());
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    for (command, params) in [
        ("transparency.set", json!({"item": 2, "opacity": 40, "aligned": true})),
        ("appearance.setItem", json!({"index": 2, "opacity": 40, "aligned": true})),
        ("appearance.removeItem", json!({"index": 2, "aligned": true})),
        ("appearance.duplicateItem", json!({"indices": [0, 2], "aligned": true})),
    ] {
        let err = s.execute(command, &params).unwrap_err();
        assert!(err.to_string().contains("no appearance item 2"), "{command}: {err}");
        assert_eq!(s.doc().unwrap().doc, before, "{command} changed the document");
        assert_eq!(history(&s), steps, "{command} changed history");
    }
}

#[test]
fn aligned_effect_edits_reject_an_index_missing_from_the_first_selected_object() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    for item in [Value::Null, json!(0)] {
        run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "distort.twist", "item": item}));
    }
    select_with_a_step_to_redo(&mut s, &[b, a]);
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    for item in [Value::Null, json!(0)] {
        for (command, params) in [
            ("effect.remove", json!({"index": 0, "item": item, "aligned": true})),
            ("effect.setParams", json!({"index": 0, "item": item, "visible": false, "aligned": true})),
            ("effect.duplicate", json!({"index": 0, "item": item, "aligned": true})),
            ("effect.move", json!({"from": 0, "fromItem": item, "to": 0, "aligned": true})),
        ] {
            let err = s.execute(command, &params).unwrap_err();
            assert!(err.to_string().contains("no effect at index 0"), "{command}: {err}");
            assert_eq!(s.doc().unwrap().doc, before, "{command} changed the document");
            assert_eq!(history(&s), steps, "{command} changed history");
        }
    }
}

fn select_child_before_group() -> (Session, NodeId, NodeId, NodeId) {
    let mut s = session();
    let (other, child, sibling) = (rect(&mut s, 10.0), rect(&mut s, 130.0), rect(&mut s, 250.0));
    run(&mut s, "select.set", json!({"ids": [child.0, sibling.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [other.0], "effect": "distort.twist", "item": null}));
    select_with_a_step_to_redo(&mut s, &[child, group, other]);
    assert_eq!(s.doc().unwrap().selection.subjects(), &[child, group, other]);
    (s, child, group, other)
}

#[test]
fn aligned_edits_use_the_first_effective_group_when_its_child_was_selected_first() {
    let (mut s, child, group, other) = select_child_before_group();
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    for (command, params, message) in [
        ("appearance.removeItem", json!({"index": 0, "aligned": true}), "no appearance item 0"),
        ("appearance.setItem", json!({"index": 0, "opacity": 40, "aligned": true}), "no appearance item 0"),
        ("effect.remove", json!({"index": 0, "item": null, "aligned": true}), "no effect at index 0"),
        ("paint.setFill", json!({"item": 0, "color": "#ff0000", "aligned": true}), "no appearance item 0"),
        ("transparency.set", json!({"item": 0, "opacity": 40, "aligned": true}), "no appearance item 0"),
    ] {
        let err = s.execute(command, &params).unwrap_err();
        assert!(err.to_string().contains(message), "{command}: {err}");
        assert_eq!(s.doc().unwrap().doc, before, "{command} changed the document");
        assert_eq!(history(&s), steps, "{command} changed history");
    }

    let effect = run(&mut s, "effect.apply", json!({"effect": "stylize.feather", "item": null, "aligned": true}));
    assert_eq!(effect["ids"], json!([group.0, other.0]));
    assert_eq!(effect["index"], json!(0));
    run(&mut s, "effect.remove", json!({"index": 0, "item": null, "aligned": true}));
    assert!(node(&s, group).appearance.effects.is_empty());
    let other_node = node(&s, other);
    let other_effects: Vec<_> = other_node.appearance.effects.iter().map(|effect| effect.id.as_str()).collect();
    assert_eq!(other_effects, ["distort.twist"]);

    run(&mut s, "appearance.addStroke", json!({"id": group.0}));
    run(&mut s, "appearance.addFill", json!({"id": group.0}));
    run(&mut s, "appearance.setItem", json!({"id": group.0, "index": 0, "color": "#008800", "weight": 7}));
    run(&mut s, "appearance.setItem", json!({"id": group.0, "index": 1, "color": "#ffffff"}));
    run(&mut s, "appearance.setItem", json!({"index": 1, "opacity": 60, "aligned": true}));
    assert_eq!(node(&s, group).appearance.fill_at(Some(1)).unwrap().opacity, 0.6);
    assert_eq!(node(&s, other).appearance.fill_at(Some(0)).unwrap().opacity, 0.6);

    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "transparency.set", json!({"opacity": 40}));
    assert_eq!(node(&s, group).appearance.fill_at(Some(1)).unwrap().opacity, 0.4);
    assert_eq!(node(&s, other).appearance.fill_at(Some(0)).unwrap().opacity, 0.4);
    assert_eq!(node(&s, child).appearance, before.node(child).unwrap().appearance);

    run(&mut s, "select.set", json!({"ids": [group.0, other.0]}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "opacity": 60, "target": "contents", "aligned": true}));
    assert_eq!(node(&s, child).appearance.fill_at(Some(0)).unwrap().opacity, 0.6);
}

#[test]
fn aligned_active_paint_uses_the_effective_group_anchor() {
    let (mut s, child, group, other) = select_child_before_group();
    run(&mut s, "appearance.addFill", json!({"id": group.0}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    for (command, params) in [
        ("paint.setFill", json!({"color": "#ff0000"})),
        ("paint.editGradient", json!({"kind": "linear", "stroke": false})),
        ("paint.setGradientGeom", json!({"start": [10, 30], "end": [60, 30], "stroke": false})),
        ("paint.invert", json!({"stroke": false})),
        ("paint.complement", json!({"stroke": false})),
    ] {
        let mut aligned = params.clone();
        aligned["aligned"] = json!(true);
        run(&mut s, command, aligned);
        assert_eq!(
            node(&s, group).appearance.fill_paint(),
            node(&s, other).appearance.fill_paint(),
            "{command} must edit corresponding group and peer rows"
        );
        assert_eq!(node(&s, child).appearance, before.node(child).unwrap().appearance, "{command} changed the covered child");
    }
    assert!(history(&s).0 > steps.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    assert_eq!(node(&s, other).appearance.fill_paint(), Paint::solid(Color::rgb8(255, 0, 0)));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00", "item": null, "aligned": true}));
    assert_eq!(node(&s, child).appearance.fill_paint(), Paint::solid(Color::rgb8(0, 255, 0)));
}

#[test]
fn aligned_active_transparency_uses_the_effective_group_anchor() {
    let (mut s, child, group, other) = select_child_before_group();
    run(&mut s, "appearance.addFill", json!({"id": group.0}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    run(&mut s, "transparency.set", json!({"opacity": 40, "aligned": true}));
    assert_eq!(node(&s, group).appearance.fill_at(Some(0)).unwrap().opacity, 0.4);
    assert_eq!(node(&s, other).appearance.fill_at(Some(0)).unwrap().opacity, 0.4);
    assert_eq!(node(&s, child).appearance, before.node(child).unwrap().appearance);
    assert_eq!(history(&s).0, steps.0 + 1);
    // Isolation is object-level and does not read the active row.
    run(&mut s, "transparency.set", json!({"isolate": true, "aligned": true}));
    assert!(node(&s, other).isolate);
    run(&mut s, "transparency.set", json!({"opacity": 40}));
    assert_eq!(node(&s, other).appearance.fill_at(Some(0)).unwrap().opacity, 0.4);
}

#[test]
fn aligned_active_transparency_treats_null_opacity_and_blend_as_omitted() {
    for params in [
        json!({"aligned": true, "isolate": true}),
        json!({"opacity": null, "aligned": true, "isolate": true}),
        json!({"blend": null, "aligned": true, "isolate": true}),
    ] {
        let (mut s, _, group, other) = select_child_before_group();
        run(&mut s, "appearance.addFill", json!({"id": group.0}));
        run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
        let rows = [group, other].map(|id| node(&s, id).appearance);
        let steps = history(&s).0;
        run(&mut s, "transparency.set", params);
        assert!(node(&s, group).isolate);
        assert!(node(&s, other).isolate);
        assert_eq!([group, other].map(|id| node(&s, id).appearance), rows);
        assert_eq!(history(&s).0, steps + 1);
    }
}

#[test]
fn aligned_explicit_transparency_flags_do_not_require_the_listed_anchor() {
    let (mut s, child, group, other) = select_child_before_group();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("transparency.set", &json!({"item": 0, "opacity": 40, "aligned": true})).unwrap_err();
    assert!(err.to_string().contains("no appearance item 0"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    run(&mut s, "appearance.addFill", json!({"id": group.0}));
    // Isolation and knockout are object-level, so an explicit row does not need the listed anchor.
    run(&mut s, "transparency.set", json!({"item": 0, "isolate": true, "aligned": true}));
    assert!(node(&s, other).isolate);
    run(&mut s, "transparency.set", json!({"item": 0, "knockout": "on", "aligned": true}));
    assert_eq!(node(&s, other).knockout, vectorcraft_doc::Knockout::On);

    let index = node(&s, group).appearance.items.len();
    run(&mut s, "appearance.addFill", json!({"id": child.0}));
    run(&mut s, "appearance.addFill", json!({"id": group.0}));
    run(&mut s, "transparency.set", json!({"item": index, "knockoutShape": true, "aligned": true}));
    assert!(node(&s, other).knockout_shape);
    let err = s.execute("transparency.set", &json!({"item": index + 1, "knockoutShape": false, "aligned": true})).unwrap_err();
    assert!(err.to_string().contains(&format!("no appearance item {}", index + 1)), "{err}");
    assert!(node(&s, other).knockout_shape);
}

#[test]
fn effect_lookup_uses_the_effective_group_when_its_child_is_selected_first() {
    let mut s = session();
    let (child, sibling) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    run(&mut s, "select.set", json!({"ids": [child.0, sibling.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({"id": group.0}));
    run(&mut s, "effect.apply", json!({"id": group.0, "item": 0, "effect": "distort.twist"}));
    run(&mut s, "select.set", json!({"ids": [child.0, group.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    assert_eq!(s.doc().unwrap().selection.subjects(), &[child, group]);
    assert_eq!(s.appearance_item(), Some(0));
    let before = s.doc().unwrap().doc.clone();

    assert!(s.appearance_effect_target(&json!({"aligned": true})).is_some());
    let result = run(&mut s, "effect.setParams", json!({"index": 0, "aligned": true, "visible": false}));
    assert_eq!(result["ids"], json!([group.0]));
    assert_eq!(node(&s, child).appearance, before.node(child).unwrap().appearance);
    for params in [json!({}), json!({"aligned": false}), json!({"aligned": true})] {
        let (target, effects) = s.appearance_effect_target(&params).expect("the remaining target has an effect on the active row");
        assert_eq!(target["ids"], json!([group.0]));
        assert_eq!(target["item"], json!(0));
        assert_eq!(effects[0].id, "distort.twist");
        assert!(!effects[0].visible);
    }
}

#[test]
fn effect_dialog_with_a_missing_captured_row_keeps_object_effects_untouched() {
    let mut s = session();
    let id = rect(&mut s, 10.0);
    for item in [json!(0), Value::Null] {
        run(&mut s, "effect.apply", json!({"item": item, "effect": "distort.twist"}));
    }
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let (mut target, _) = s.appearance_effect_target(&json!({})).unwrap();
    run(&mut s, "appearance.removeItem", json!({"id": id.0, "indices": [0, 1]}));
    assert!(node(&s, id).appearance.items.is_empty());
    assert!(s.appearance_effect_target(&target).is_none());
    target["index"] = json!(0);
    target["visible"] = json!(false);
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    let err = s.execute("effect.setParams", &target).unwrap_err();
    assert!(err.to_string().contains("no appearance item"), "{err}");
    target["aligned"] = json!(false);
    let err = s.execute("effect.setParams", &target).unwrap_err();
    assert!(err.to_string().contains("itemFallback"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(history(&s), steps);
}

#[test]
fn aligned_remove_item_rejects_an_index_outside_the_graph_design_stack() {
    let mut s = session();
    let csv = ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6";
    let graph = run(&mut s, "graph.create", json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv}));
    let graph = NodeId(graph["id"].as_u64().unwrap());
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "graph.design", json!({"new": "Square"}));
    run(&mut s, "graph.column", json!({"id": graph.0, "seriesIndexes": [0], "design": "Square"}));

    let graph = node(&s, graph);
    let series = |index| graph.children().unwrap().iter().find(|n| n.extras().series_index == Some(index)).unwrap();
    let copy = &series(0).children().unwrap()[0];
    let mut paths = Vec::new();
    copy.walk(&mut |n| {
        if n.path_data().is_some() {
            paths.push(n.id);
        }
    });
    let art = paths[0];
    let mark = series(1).children().unwrap()[0].id;
    run(&mut s, "select.set", json!({"ids": [art.0, mark.0]}));
    assert_eq!(s.doc().unwrap().selection.subjects(), &[art, mark]);
    let index = node(&s, art).appearance.items.len();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("appearance.removeItem", &json!({"index": index, "aligned": true})).unwrap_err();
    assert!(err.to_string().contains(&format!("no appearance item {index}")), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn aligned_contents_edits_use_the_backmost_child_when_a_graph_is_present() {
    let mut s = session();
    run(&mut s, "graph.create", json!({"type": "column", "x": 0, "y": 0, "width": 100, "height": 80, "rows": [[1], [2]]}));
    let (front, back) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    run(&mut s, "select.set", json!({"ids": [front.0, back.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [back.0]}));
    run(&mut s, "object.arrange.sendToBack", json!({}));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    s.edit("Add Fill", |d, _| {
        let items = &mut d.node_mut(back).unwrap().appearance.items;
        let mut fill = items[0].clone();
        *fill.paint_mut() = red.clone();
        items.insert(0, fill);
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(front < back && d.index_path(back).unwrap() < d.index_path(front).unwrap());
    run(&mut s, "select.set", json!({"ids": [group.0]}));

    for (command, key) in [("paint.setFill", "item"), ("appearance.setItem", "index")] {
        let mut params = json!({"target": "contents", "aligned": true, "color": "#00ff00"});
        params[key] = json!(1);
        run(&mut s, command, params);
        assert_eq!(fill_paint(&node(&s, back), 0), &red, "{command}");
        assert_eq!(fill_paint(&node(&s, back), 1), &green, "{command}");
        assert_eq!(fill_paint(&node(&s, front), 0), &green, "{command}");
        run(&mut s, "edit.undo", json!({}));
    }
}

#[test]
fn aligned_topmost_edits_reach_the_painted_leaves_when_the_first_selected_child_is_dropped() {
    let mut s = session();
    let (child, sibling) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    run(&mut s, "appearance.addFill", json!({"id": child.0}));
    run(&mut s, "select.set", json!({"ids": [child.0, sibling.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [child.0, group.0]}));
    assert_eq!(s.doc().unwrap().selection.subjects(), &[child, group]);

    run(&mut s, "paint.setFill", json!({"item": null, "aligned": true, "color": "#ff0000"}));
    for id in [child, sibling] {
        assert_eq!(node(&s, id).appearance.fill_at(None).unwrap().paint.color().unwrap().to_hex(), "#ff0000");
    }
    assert_eq!(*fill_paint(&node(&s, child), 0), Paint::solid(Color::WHITE));
    run(&mut s, "stroke.set", json!({"item": null, "aligned": true, "weight": 4}));
    run(&mut s, "paint.editGradient", json!({"item": null, "aligned": true, "stroke": false, "kind": "radial"}));
    for id in [child, sibling] {
        let n = node(&s, id);
        assert_eq!(n.appearance.stroke_at(None).unwrap().width, 4.0);
        let Paint::Gradient(g) = &n.appearance.fill_at(None).unwrap().paint else { panic!("top fill is not a gradient") };
        assert_eq!(g.gradient.kind, GradientKind::Radial);
    }
}

#[test]
fn aligned_fill_item_rejects_a_first_selected_live_paint_group_without_faces() {
    let mut s = session();
    let other = rect(&mut s, 130.0);
    let line = run(&mut s, "shape.line", json!({"x1": 0, "y1": 0, "x2": 100, "y2": 0}))["id"].as_u64().unwrap();
    let group = NodeId(run(&mut s, "livePaint.make", json!({"ids": [line]}))["id"].as_u64().unwrap());
    select_with_a_step_to_redo(&mut s, &[group, other]);
    assert_eq!(s.doc().unwrap().selection.subjects(), &[group, other]);
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);

    let params = json!({"item": 0, "target": "contents", "aligned": true, "color": "#ff0000"});
    let err = s.execute("paint.setFill", &params).unwrap_err();
    assert!(err.to_string().contains("first selected appearance object"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(history(&s), steps);
}

/// Selected members of two compounds: an aligned row is a row of the compound that draws the first selected member.
#[test]
fn aligned_rows_of_compound_members_are_rows_of_the_first_members_compound() {
    let mut s = session();
    let (below, below_owner) = compound_with_color_rows(&mut s);
    let (above, above_owner) = compound_with_color_rows(&mut s);
    run(&mut s, "appearance.removeItem", json!({"ids": [above_owner.0], "index": 2}));
    let colors =
        |s: &Session, id| node(s, id).appearance.items.iter().skip(2).filter_map(|it| it.paint().color().map(|c| c.to_hex())).collect::<Vec<_>>();
    assert_eq!((colors(&s, below_owner), colors(&s, above_owner)), (vec!["#ff0000".into(), "#0000ff".into()], vec!["#0000ff".to_string()]));
    run(&mut s, "select.set", json!({"ids": [above.0, below.0]}));
    // Row 2 is the blue fill of the compound above and the red fill of the one below, whose blue fill is row 3.
    run(&mut s, "appearance.removeItem", json!({"index": 2, "aligned": true}));
    assert_eq!((colors(&s, below_owner), colors(&s, above_owner)), (vec!["#ff0000".to_string()], vec![]));
}

#[test]
fn aligned_contents_rows_use_the_first_selected_compound_members_stack() {
    let mut s = session();
    let (back, front) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
    run(&mut s, "select.set", json!({"ids": [back.0, front.0]}));
    run(&mut s, "object.compoundShape.make", json!({}));
    for (id, color) in [(back, "#ff0000"), (front, "#0000ff")] {
        run(&mut s, "appearance.setItem", json!({"id": id.0, "target": "contents", "index": 0, "color": color}));
    }
    run(&mut s, "select.set", json!({"ids": [front.0, back.0]}));
    assert_eq!(s.doc().unwrap().selection.subjects(), &[front, back]);
    run(&mut s, "appearance.setItem", json!({"target": "contents", "aligned": true, "index": 0, "visible": false}));
    assert!(!node(&s, front).appearance.items[0].visible());
    assert!(node(&s, back).appearance.items[0].visible());
}

/// `effect.apply`'s reply names the new effect by its index in the object whose row `item` is,
/// also when the objects painted after it already have effects there.
#[test]
fn apply_reports_the_index_in_the_object_whose_row_it_names() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    let c = rect(&mut s, 350.0);
    run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": 0}));
    // b's red fill row is not shared, so each object's row 0 takes the effect: c's second one.
    run(&mut s, "select.set", json!({"ids": [b.0, a.0, c.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let r = run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    assert_eq!(node(&s, c).appearance.items[0].effects().len(), 2);
    assert_eq!((r["item"].clone(), r["index"].clone()), (json!(0), json!(0)), "b's row 0 holds one effect");
    // An explicit item is a row of the first target, a, which paints below c.
    run(&mut s, "select.set", json!({"ids": [c.0, a.0]}));
    let r = run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": 0}));
    assert_eq!(node(&s, c).appearance.items[0].effects().len(), 3);
    assert_eq!((r["item"].clone(), r["index"].clone()), (json!(0), json!(1)), "a's row 0 holds two effects");
}

#[test]
fn aligned_effect_move_uses_the_shared_fill_or_stroke_in_each_target() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    for (id, item) in [(a, 1), (b, 2)] {
        for effect in ["distort.twist", "distort.roughen"] {
            run(&mut s, "effect.apply", json!({"ids": [id.0], "item": item, "effect": effect}));
        }
    }
    run(&mut s, "select.set", json!({"ids": [b.0, a.0]}));
    let appearances = |s: &Session| [a, b].map(|id| node(s, id).appearance.clone());
    let before = appearances(&s);
    for params in [json!({"from": 1, "to": 0, "aligned": true}), json!({"from": 1, "to": 0, "toItem": 2, "aligned": true})] {
        run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
        let moved = run(&mut s, "effect.move", params);
        assert_eq!(moved["item"], json!(2), "the reply names the row of the first selected object");
        assert_eq!(moved["index"], json!(0));
        for (appearance, item) in appearances(&s).iter().zip([1, 2]) {
            let ids: Vec<_> = appearance.effects_at(Some(item)).unwrap().iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, ["distort.roughen", "distort.twist"]);
            assert!(appearance.effects_at(Some(0)).unwrap().is_empty());
        }
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(appearances(&s), before);
    }

    run(&mut s, "appearance.setActiveItem", json!({"index": 2}));
    for destination in [0, 1] {
        assert!(s.execute("effect.move", &json!({"from": 1, "to": 0, "toItem":destination, "aligned":true})).is_err());
        assert_eq!(appearances(&s), before, "a different or invalid destination must not change either list");
    }

    run(&mut s, "effect.apply", json!({"ids": [a.0], "item": 1, "effect": "stylize.feather"}));
    let before = appearances(&s);
    assert!(s.execute("effect.move", &json!({"ids": [b.0, a.0], "fromItem": 2, "from": 1, "to": 0, "aligned": true})).is_err());
    assert_eq!(appearances(&s), before, "no effect moves if a target lacks the shared row");
}

/// `effect.move`'s reply names where the effect landed in the object whose row the active item is
/// (the first selected object), also when that object paints above the others.
#[test]
fn move_reports_the_index_in_the_object_whose_row_it_names() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": 0}));
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": 0}));
    run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": 0}));
    run(&mut s, "select.set", json!({"ids": [b.0, a.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    // Row 0's first effect goes to the end of the row: index 1 in b, 0 in a, which paints first.
    let r = run(&mut s, "effect.move", json!({"from": 0, "to": 9}));
    assert_eq!((node(&s, a).appearance.items[0].effects().len(), node(&s, b).appearance.items[0].effects().len()), (1, 2));
    assert_eq!((r["item"].clone(), r["index"].clone()), (json!(0), json!(1)), "b's row 0 holds two effects");
    // An explicit item is a row of the first target, a.
    let r = run(&mut s, "effect.move", json!({"from": 0, "to": 9, "fromItem": 0}));
    assert_eq!((r["item"].clone(), r["index"].clone()), (json!(0), json!(0)), "a's row 0 holds one effect");
    // When the first selected object has no effect to move, the reply names the first object that moved.
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let r = run(&mut s, "effect.move", json!({"from": 1, "to": 0}));
    assert_eq!(r["ids"], json!([b.0]), "only b has a second effect in row 0");
    assert_eq!((r["item"].clone(), r["index"].clone()), (json!(0), json!(0)), "b's effect moved to the start of its row 0");
    // From the active row to an explicit destination (here the object's effects, where b already
    // has one), the reply names the first target, a.
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": null}));
    run(&mut s, "select.set", json!({"ids": [b.0, a.0]}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    let r = run(&mut s, "effect.move", json!({"from": 0, "to": 9, "toItem": null}));
    assert_eq!((node(&s, a).appearance.effects.len(), node(&s, b).appearance.effects.len()), (1, 2));
    assert_eq!((r["item"].clone(), r["index"].clone()), (json!(null), json!(0)), "a's effects hold one effect");
}

/// How many steps there are to undo and to redo, and whether the document has unsaved changes.
fn history(s: &Session) -> (usize, usize, bool) {
    let st = s.doc().unwrap();
    (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
}

/// Select `ids` with a move of them left to redo, and mark the document saved.
fn select_with_a_step_to_redo(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
}

/// Fill, stroke and gradient edits that leave every object as it was (the color, stroke options,
/// gradient or item values the objects have already) record no undo step: the step to redo stays
/// and the document stays unmodified. A fill that changes one of them is one step.
#[test]
fn fill_stroke_and_gradient_edits_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 50.0);
    let b = rect(&mut s, 200.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    run(&mut s, "stroke.set", json!({"weight": 3, "dash": [4, 2], "cap": "round"}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "appearance.addFill", json!({})); // [Fill, Stroke, Fill, Fill], every fill red
    run(&mut s, "paint.setGradientGeom", json!({"item": 0, "start": [60, 150], "end": [140, 150]}));
    run(&mut s, "paint.editGradient", json!({"item": 2, "kind": "freeform"}));
    run(&mut s, "paint.freeform.setPoint", json!({"item": 2, "index": 0, "color": "#00ff00"}));
    select_with_a_step_to_redo(&mut s, &[a, b]);
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
    for (id, p) in [
        ("paint.setFill", json!({"color": "#ff0000"})),
        ("paint.setStroke", json!({"color": "#0000ff"})),
        ("paint.setFill", json!({"color": "#ff0000", "ids": [a.0]})),
        ("paint.lastColor", json!({"stroke": false})),
        ("stroke.set", json!({"weight": 3, "dash": [4, 2], "cap": "round"})),
        ("stroke.setAdvanced", json!({"arrowScale": [100, 100]})),
        ("paint.setGradientGeom", json!({"item": 0, "start": [60, 150], "end": [140, 150]})),
        ("paint.editGradient", json!({"item": 0, "kind": "linear"})),
        ("paint.freeform.setPoint", json!({"item": 2, "index": 0, "color": "#00ff00"})),
        ("transparency.set", json!({"item": 1, "opacity": 100, "blend": "normal"})),
    ] {
        run(&mut s, id, p.clone());
        assert_eq!(history(&s), before, "{id} {p}");
    }
    run(&mut s, "paint.setFill", json!({"color": "#00ff00", "ids": [b.0]}));
    assert_eq!(history(&s), (before.0 + 1, 0, true));
    assert_eq!(fill_paint(&node(&s, b), 3).color().unwrap().to_hex(), "#00ff00");
}

/// Appearance panel commands that leave every object as it was record no undo step: Reduce to Basic
/// Appearance on a basic appearance, an item set to the values it has or to an index no object has,
/// Remove Item past every stack, Move Item to where the item is, the Eyedropper and Move Appearance
/// between objects that look the same, and Clear Appearance on cleared objects. Clearing objects that
/// have something to clear is one step.
#[test]
fn appearance_commands_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 50.0);
    let b = rect(&mut s, 200.0);
    select_with_a_step_to_redo(&mut s, &[a, b]);
    let before = history(&s);
    for (id, p) in [
        ("appearance.reduceToBasic", json!({})),
        ("appearance.setItem", json!({"index": 1, "opacity": 100, "blend": "normal", "visible": true, "weight": 1})),
        ("appearance.setItem", json!({"index": 5, "opacity": 50})),
        ("appearance.removeItem", json!({"index": 5})),
        ("appearance.moveItem", json!({"from": 1, "to": 1})),
        ("appearance.copyFrom", json!({"source": b.0, "ids": [a.0]})),
        ("appearance.transfer", json!({"source": b.0, "target": a.0, "copy": true})),
    ] {
        run(&mut s, id, p.clone());
        assert_eq!(history(&s), before, "{id} {p}");
    }
    run(&mut s, "appearance.clear", json!({}));
    assert_eq!(history(&s), (before.0 + 1, 0, true), "the first Clear is one step");
    s.doc_mut().unwrap().mark_saved();
    let cleared = history(&s);
    for (id, p) in [("appearance.clear", json!({})), ("appearance.transfer", json!({"source": b.0, "target": a.0}))] {
        run(&mut s, id, p.clone());
        assert_eq!(history(&s), cleared, "{id} {p}");
    }
}

/// The Appearance panel's commands refuse a weight or opacity that is not a number and an on/off
/// option that is not true or false, given as text or as another value of the wrong kind; the
/// objects and the undo history stay as they were. A null is refused the same way. Numbers, true
/// and false still work.
#[test]
fn appearance_commands_refuse_a_number_or_boolean_given_as_text() {
    use crate::tests::{not_a_number, not_a_switch, not_refused};
    let mut s = session();
    let a = rect(&mut s, 50.0);
    let b = rect(&mut s, 200.0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let calls = [
        not_a_number("appearance.setItem", json!({"index": 1, "weight": "3"}), "weight"),
        not_a_number("appearance.setItem", json!({"index": 0, "opacity": "50"}), "opacity"),
        not_a_switch("appearance.setItem", json!({"index": 0, "visible": "false"}), "visible"),
        not_a_switch("appearance.setItem", json!({"index": 1, "weight": 3, "visible": null}), "visible"),
        not_a_switch("appearance.transfer", json!({"source": b.0, "target": a.0, "copy": "true"}), "copy"),
        not_a_switch("appearance.copyFrom", json!({"source": b.0, "ids": [a.0], "reverse": "true"}), "reverse"),
        not_a_switch("appearance.copyFrom", json!({"source": b.0, "ids": [a.0], "append": 1}), "append"),
    ];
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    run(&mut s, "appearance.setItem", json!({"index": 1, "weight": 3}));
    run(&mut s, "appearance.transfer", json!({"source": b.0, "target": a.0, "copy": true}));
    assert_eq!((stroke(&node(&s, a), 1).width, fill_paint(&node(&s, a), 0)), (stroke(&node(&s, b), 1).width, fill_paint(&node(&s, b), 0)));
}

#[test]
fn graphic_style_apply_replaces_the_stack() {
    let mut s = session();
    let a = rect(&mut s, 100.0);
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "distort.roughen"}));
    let name = run(&mut s, "graphicStyle.new", json!({"name": "Rough"}))["name"].clone();
    let b = rect(&mut s, 250.0);
    run(&mut s, "graphicStyle.apply", json!({ "name": name }));
    assert_eq!(node(&s, b).appearance, node(&s, a).appearance);
    assert!(s.execute("graphicStyle.apply", &json!({"name": "nope"})).is_err());
}

#[test]
fn an_active_row_of_the_other_kind_leaves_edits_on_the_painted_leaves() {
    let mut s = session();
    let a = rect(&mut s, 100.0);
    let b = rect(&mut s, 250.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.addFill", json!({}));
    // The group's own fill row is active: stroke edits still go to the members' strokes.
    run(&mut s, "appearance.setActiveItem", json!({"index": 0}));
    run(&mut s, "stroke.set", json!({"weight": 5}));
    run(&mut s, "paint.setStroke", json!({"color": "#00ff00"}));
    assert_eq!(node(&s, g).appearance.items.len(), 1, "no stroke row added to the group");
    for id in [a, b] {
        assert_eq!(stroke(&node(&s, id), 1).width, 5.0);
        assert_eq!(stroke(&node(&s, id), 1).paint.color().unwrap().to_hex(), "#00ff00");
    }
}

#[test]
fn the_active_row_follows_only_edits_of_its_object() {
    let mut s = session();
    let other = rect(&mut s, 250.0);
    rect(&mut s, 100.0);
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    run(&mut s, "appearance.removeItem", json!({"index": 0, "ids": [other.0]}));
    run(&mut s, "appearance.duplicateItem", json!({"index": 0, "ids": [other.0]}));
    assert_eq!(s.appearance_item(), Some(1));
}

#[test]
fn item_transparency_is_one_step_and_checks_the_blend_mode() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    run(&mut s, "transparency.set", json!({"knockout": true}));
    assert_eq!(steps(&s), before + 1, "isolate/knockout alone do not touch the item");
    assert_eq!(node(&s, id).knockout, vectorcraft_doc::Knockout::On);
    assert!(s.execute("transparency.set", &json!({"blend": "nope"})).is_err());
    assert_eq!(stroke(&node(&s, id), 1).blend, BlendMode::Normal);
}

#[test]
fn clear_and_reduce_keep_a_groups_stack_empty() {
    let mut s = session();
    let a = rect(&mut s, 100.0);
    let b = rect(&mut s, 250.0);
    let members = node(&s, a).appearance;
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "appearance.reduceToBasic", json!({}));
    assert!(node(&s, g).appearance.items.is_empty());
    run(&mut s, "appearance.addStroke", json!({}));
    run(&mut s, "appearance.reduceToBasic", json!({}));
    assert_eq!(node(&s, g).appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["stroke"]);
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    run(&mut s, "appearance.clear", json!({}));
    let n = node(&s, g);
    assert!(n.appearance.items.is_empty() && n.opacity == 1.0);
    // The members keep their own appearance.
    assert_eq!(node(&s, a).appearance, members);
}

/// #4174: two circles with different fills, the same 11 pt blue stroke and the same Feather,
/// both selected. Their default stacks are `[Fill, Stroke]`; the second gets a second fill under
/// its stroke when `extra_fill`, so the shared stroke sits at another index there.
fn mixed_circles(s: &mut Session, extra_fill: bool) -> (NodeId, NodeId) {
    let mut circle = |x: f64, color: &str| {
        let id = NodeId(run(s, "shape.ellipse", json!({"x": x, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
        run(s, "paint.setFill", json!({"ids": [id.0], "color": color}));
        run(s, "appearance.setItem", json!({"ids": [id.0], "index": 1, "color": "#0000ff", "weight": 11}));
        run(s, "effect.apply", json!({"ids": [id.0], "effect": "stylize.feather", "item": null}));
        id
    };
    let (a, b) = (circle(0.0, "#ffff00"), circle(150.0, "#ff0000"));
    if extra_fill {
        // Another fill on top of b's fill and moved under its stroke: [Fill, Fill, Stroke].
        run(s, "appearance.addFill", json!({"ids": [b.0]}));
        run(s, "appearance.moveItem", json!({"ids": [b.0], "from": 2, "to": 1}));
        run(s, "appearance.setItem", json!({"ids": [b.0], "index": 1, "color": "#00ff00"}));
    }
    run(s, "select.set", json!({"ids": [a.0, b.0]}));
    (a, b)
}

#[test]
fn overprint_uses_the_equal_active_stroke_without_editing_an_unmatched_stroke() {
    let mut s = session();
    let (a, b) = mixed_circles(&mut s, true);
    run(&mut s, "appearance.addStroke", json!({"ids": [b.0]}));
    run(&mut s, "appearance.setItem", json!({"ids": [b.0], "index": 3, "weight": 13}));
    run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
    for (command, params) in [("object.setOverprint", json!({"stroke": true})), ("attributes.set", json!({"overprintStroke": true}))] {
        run(&mut s, command, params);
        assert!(stroke(&node(&s, a), 1).overprint, "{command}");
        assert!(stroke(&node(&s, b), 2).overprint, "{command}");
        assert!(!stroke(&node(&s, b), 3).overprint, "{command} must leave the unmatched stroke alone");
        assert_eq!(run(&mut s, "attributes.info", json!({}))["overprintStroke"], true, "reads and writes must address the same shared row");
        run(&mut s, "edit.undo", json!({}));
        assert!(!stroke(&node(&s, a), 1).overprint);
        assert!(!stroke(&node(&s, b), 2).overprint);
    }
}

/// The shared stroke row edits the stroke of both circles, whatever its index in each, as one undo
/// step, leaving their fills alone; undo restores both.
#[test]
fn a_shared_row_edits_every_selected_object() {
    for extra in [false, true] {
        let mut s = session();
        let (a, b) = mixed_circles(&mut s, extra);
        let b_stroke = if extra { 2 } else { 1 };
        let fills = (node(&s, a).appearance.items.clone(), node(&s, b).appearance.items.clone());
        let steps = s.doc().unwrap().history.undo.len();
        // The panel lists the first object's rows: the stroke is a's item 1.
        run(&mut s, "appearance.setItem", json!({"index": 1, "weight": 4, "aligned": true}));
        assert_eq!(stroke(&node(&s, a), 1).width, 4.0);
        assert_eq!(stroke(&node(&s, b), b_stroke).width, 4.0, "extra fill: {extra}");
        assert_eq!(node(&s, a).appearance.items[0], fills.0[0], "a's fill untouched");
        assert_eq!(node(&s, b).appearance.items.len(), fills.1.len());
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((node(&s, a).appearance.items.clone(), node(&s, b).appearance.items.clone()), fills, "undo restores both");
        // The active row (a's item 1) carries paint edits from other panels to both strokes too.
        run(&mut s, "appearance.setActiveItem", json!({"index": 1}));
        run(&mut s, "stroke.set", json!({"weight": 7}));
        assert_eq!(stroke(&node(&s, b), b_stroke).width, 7.0, "extra fill: {extra}");
    }
}

/// Removing the shared effect removes it from both; adding a fill adds one to both.
#[test]
fn shared_effects_and_new_fills_reach_every_selected_object() {
    let mut s = session();
    let (a, b) = mixed_circles(&mut s, true);
    run(&mut s, "effect.remove", json!({"index": 0, "item": null, "aligned": true}));
    assert!(node(&s, a).appearance.effects.is_empty() && node(&s, b).appearance.effects.is_empty());
    let (na, nb) = (node(&s, a).appearance.items.len(), node(&s, b).appearance.items.len());
    run(&mut s, "appearance.addFill", json!({}));
    assert_eq!((node(&s, a).appearance.items.len(), node(&s, b).appearance.items.len()), (na + 1, nb + 1));
    // Rows of different stacks aren't reordered together.
    assert!(s.execute("appearance.moveItem", &json!({"from": 1, "to": 0, "aligned": true})).is_err());
}

/// Aligned rows copied to `to`: refused when the selected stacks differ, and placed at `to` in each object when the
/// stacks are the same, as an aligned move is.
#[test]
fn aligned_copies_go_to_to_when_the_stacks_are_the_same() {
    let mut s = session();
    let (a, b) = mixed_circles(&mut s, true);
    let was = (node(&s, a).appearance.clone(), node(&s, b).appearance.clone());
    assert!(s.execute("appearance.duplicateItem", &json!({"index": 1, "to": 0, "aligned": true})).is_err());
    assert_eq!((node(&s, a).appearance.clone(), node(&s, b).appearance.clone()), was, "nothing changed");

    let mut s = session();
    let (a, b) = mixed_circles(&mut s, false);
    run(&mut s, "paint.setFill", json!({"ids": [b.0], "color": "#ffff00"}));
    assert_eq!(node(&s, a).appearance, node(&s, b).appearance);
    let steps = s.doc().unwrap().history.undo.len();
    // The stroke (row 1) copied to the bottom of each stack: [Stroke, Fill, Stroke].
    run(&mut s, "appearance.duplicateItem", json!({"index": 1, "to": 0, "aligned": true}));
    for id in [a, b] {
        assert_eq!(node(&s, id).appearance.items.iter().map(AppearanceItem::kind_name).collect::<Vec<_>>(), ["stroke", "fill", "stroke"]);
        assert_eq!(stroke(&node(&s, id), 0).width, 11.0);
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
}

/// An effect applied to the first object's stroke row goes on the equal stroke of the other
/// object, which sits lower in a longer stack there.
#[test]
fn an_effect_on_a_shared_row_reaches_it_at_another_index() {
    let mut s = session();
    let (a, b) = mixed_circles(&mut s, true);
    run(&mut s, "effect.apply", json!({"effect": "distort.twist", "item": 1, "aligned": true}));
    assert_eq!((stroke(&node(&s, a), 1).effects.len(), stroke(&node(&s, b), 2).effects.len()), (1, 1));
}

/// Rows deleted together, one shared (the stroke) and one not (a's fill): each object loses its
/// own copy of the shared row, and the other object keeps the items at those indices of a's stack.
#[test]
fn removing_shared_and_unshared_rows_removes_only_the_shared_ones_elsewhere() {
    let mut s = session();
    let (a, b) = mixed_circles(&mut s, true);
    // b is [Fill, Fill, Stroke]; a's rows 0 (its fill) and 1 (the shared stroke).
    let fills_b: Vec<_> = node(&s, b).appearance.items.iter().take(2).cloned().collect();
    run(&mut s, "appearance.removeItem", json!({"indices": [0, 1], "aligned": true}));
    assert!(node(&s, a).appearance.items.is_empty(), "a loses both");
    assert_eq!(node(&s, b).appearance.items, fills_b, "b loses only its stroke, keeping both fills");
}

#[test]
fn invalid_aligned_flags_leave_the_appearance_alone() {
    let mut s = session();
    let id = rect(&mut s, 100.0);
    run(&mut s, "effect.apply", json!({"effect": "distort.twist"}));
    let before = node(&s, id);
    let before_undo = s.doc().unwrap().history.undo.len();
    for (command, params) in [
        ("appearance.setItem", json!({"index": 0, "opacity": 50, "aligned": "true"})),
        ("appearance.removeItem", json!({"index": 0, "aligned": 1})),
        ("appearance.duplicateItem", json!({"index": 0, "aligned": "false"})),
        ("appearance.moveItem", json!({"from": 0, "to": 1, "aligned": 0})),
        ("stroke.set", json!({"item": 1, "weight": 5, "aligned": "true"})),
        ("stroke.set", json!({"weight": 5, "aligned": "true"})),
        ("transparency.set", json!({"item": 0, "opacity": 50, "aligned": "true"})),
        ("effect.apply", json!({"effect": "distort.roughen", "item": 0, "aligned": "true"})),
        ("effect.remove", json!({"index": 0, "aligned": "true"})),
    ] {
        assert!(s.execute(command, &params).is_err(), "{command} accepted {params}");
        assert_eq!(node(&s, id), before, "{command} changed the object");
        assert_eq!(s.doc().unwrap().history.undo.len(), before_undo, "{command} recorded an undo step");
    }
    // Null is refused too; leaving `aligned` out removes the item.
    assert!(s.execute("appearance.removeItem", &json!({"index": 0, "aligned": null})).is_err());
    assert_eq!(node(&s, id), before);
    run(&mut s, "appearance.removeItem", json!({"index": 0}));
    assert_eq!(node(&s, id).appearance.items.len(), before.appearance.items.len() - 1);
    // A Pathfinder effect on loose objects groups them first: the flag is checked before that.
    let other = rect(&mut s, 250.0);
    run(&mut s, "select.set", json!({"ids": [id.0, other.0]}));
    let before_undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute("effect.apply", &json!({"effect": "pathfinder.add", "aligned": "true"})).is_err());
    assert_eq!(s.doc().unwrap().history.undo.len(), before_undo, "grouped the objects");
}

#[test]
fn review_aligned_explicit_rows_skip_unmatched_targets() {
    for (cmd, mut params) in [
        ("paint.setFill", json!({"color": "#00ff00"})),
        ("paint.editGradient", json!({"kind": "radial"})),
        ("transparency.set", json!({"opacity": 40})),
        ("effect.apply", json!({"effect": "distort.twist"})),
    ] {
        let mut s = session();
        let (a, b) = reversed_pair(&mut s);
        let before = [node(&s, a), node(&s, b)];
        params["aligned"] = json!(true);
        params["item"] = json!(99);
        assert!(s.execute(cmd, &params).is_err(), "{cmd}");
        assert_eq!([node(&s, a), node(&s, b)], before, "{cmd}");
        params["item"] = json!(0);
        run(&mut s, cmd, params);
        assert_eq!(node(&s, a).appearance, before[0].appearance, "{cmd} changed an unmatched object");
        assert_ne!(node(&s, b).appearance.items[0], before[1].appearance.items[0], "{cmd}");
    }
}

#[test]
fn review_aligned_object_effects_skip_unmatched_targets() {
    let mut s = session();
    let (a, b) = reversed_pair(&mut s);
    for (id, effect) in [(a, "distort.roughen"), (b, "distort.twist")] {
        run(&mut s, "effect.apply", json!({"id": id.0, "effect": effect}));
    }
    let params = |index| json!({"item": null, "index": index, "aligned": true, "visible": false});
    assert!(s.execute("effect.setParams", &params(1)).is_err());
    run(&mut s, "effect.setParams", params(0));
    assert!(node(&s, a).appearance.effects[0].visible);
    assert!(!node(&s, b).appearance.effects[0].visible);
}

#[test]
fn aligned_effect_params_keep_a_shifted_exact_match_available() {
    let mut s = session();
    let (first, other) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    for (id, detail) in [(first, 3), (first, 8), (other, 8)] {
        run(&mut s, "effect.apply", json!({"id": id.0, "effect": "distort.roughen", "params": {"detail": detail}}));
    }

    let before = node(&s, other).appearance;
    let targets = json!({"ids": [first.0, other.0], "item": null, "aligned": true, "index": 0, "visible": false});
    run(&mut s, "effect.setParams", targets.clone());
    assert_eq!(node(&s, other).appearance, before);
    assert!(!node(&s, first).appearance.effects[0].visible);

    let mut targets = targets;
    targets["index"] = json!(1);
    run(&mut s, "effect.setParams", targets);
    assert!(!node(&s, other).appearance.effects[0].visible);
    assert!(!node(&s, first).appearance.effects[1].visible);
}

#[test]
fn review_contents_rejects_ineligible_members_before_replacing_selection() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
    run(&mut s, "select.set", json!({"ids": [a.0,b.0]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    let outside = rect(&mut s, 250.0);
    run(&mut s, "artboard.new", json!({"x": 0, "y": 90, "width": 150, "height": 130}));
    let lock = |s: &mut Session, locked| run(s, "artboard.setProps", json!({"index": 1, "locked": locked}));
    lock(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [outside.0]}));
    let before = s.doc().unwrap().selection.clone();
    let params = json!({"id": group});
    assert!(s.execute("appearance.targetContents", &params).is_err());
    assert_eq!(s.doc().unwrap().selection, before);
    lock(&mut s, false);
    run(&mut s, "object.setProps", json!({"ids": [a.0], "visible": false}));
    assert_eq!(run(&mut s, "appearance.targetContents", params.clone())["ids"], json!([b.0]));
    run(&mut s, "view.guides.make", json!({}));
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    run(&mut s, "select.set", json!({"ids": [outside.0]}));
    assert!(s.execute("appearance.targetContents", &params).is_err());
    assert_eq!(s.doc().unwrap().selection.objects, [outside]);
    run(&mut s, "view.guides.lock", json!({"locked": false}));
    assert_eq!(run(&mut s, "appearance.targetContents", params)["ids"], json!([b.0]));
}

#[test]
fn displayed_target_contents_selects_members_of_a_selected_layer() {
    let mut s = session();
    let layer = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    let child = rect(&mut s, 10.0);
    run(&mut s, "select.set", json!({"ids": [layer.0]}));
    assert_eq!(s.doc().unwrap().selection.target, None);

    run(&mut s, "appearance.targetContents", json!({"displayed": true}));
    assert_eq!(s.doc().unwrap().selection.objects, [child]);
}

#[test]
fn the_appearance_selection_lists_several_layers_selected_by_id() {
    let mut s = session();
    let a = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    rect(&mut s, 10.0);
    let b = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    rect(&mut s, 30.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    assert_eq!(s.doc().unwrap().selection.target, None);

    let listed: Vec<_> = s.appearance_selection().map(|n| n.id).collect();
    assert_eq!(listed, [a, b]);
    assert_eq!(s.first_appearance_subject().map(|n| n.id), Some(a));

    // A sublayer selected with its parent is left out, as appearance.targetContents leaves it out.
    let sublayer = NodeId(run(&mut s, "layer.newSublayer", json!({"parent": a.0}))["id"].as_u64().unwrap());
    rect(&mut s, 50.0);
    run(&mut s, "select.set", json!({"ids": [sublayer.0, a.0]}));
    let listed: Vec<_> = s.appearance_selection().map(|n| n.id).collect();
    assert_eq!(listed, [a]);
}

#[test]
fn displayed_target_contents_selects_only_direct_members_of_the_outermost_selected_layer() {
    let mut s = session();
    let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
    let child = rect(&mut s, 10.0);
    let sublayer = NodeId(run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap());
    let nested = rect(&mut s, 30.0);
    assert_eq!(node(&s, sublayer).children().unwrap()[0].id, nested);
    run(&mut s, "select.set", json!({"ids": [layer, sublayer.0]}));

    run(&mut s, "appearance.targetContents", json!({"displayed": true}));
    let selected = &s.doc().unwrap().selection.objects;
    assert_eq!(selected.len(), 2);
    assert!(selected.contains(&child));
    assert!(selected.contains(&sublayer));
}

#[test]
fn contents_paint_keeps_a_layer_selected_by_id() {
    let mut s = session();
    let outside = rect(&mut s, 250.0);
    let layer = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
    let outside_paint = node(&s, outside).appearance.fill_paint();
    let layer_appearance = node(&s, layer).appearance;

    run(&mut s, "select.set", json!({"ids": [layer.0]}));
    assert_eq!(s.doc().unwrap().selection.objects, [layer]);
    let result = run(&mut s, "paint.setFill", json!({"target": "contents", "color": "#123456"}));
    assert_eq!(result["objects"], 2);
    for id in [a, b] {
        assert_eq!(node(&s, id).appearance.fill_paint(), Paint::solid(Color::rgb8(0x12, 0x34, 0x56)));
    }
    assert_eq!(node(&s, outside).appearance.fill_paint(), outside_paint);
    assert_eq!(node(&s, layer).appearance, layer_appearance);
}

#[test]
fn contents_paint_on_a_targeted_layer_leaves_hidden_and_locked_art_untouched() {
    let mut s = session();
    let layer = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    let (editable, locked, hidden, nested) = (rect(&mut s, 10.0), rect(&mut s, 120.0), rect(&mut s, 230.0), rect(&mut s, 50.0));
    let group = run(&mut s, "object.group", json!({"ids": [editable.0, nested.0]}))["id"].as_u64().unwrap();
    run(&mut s, "object.lock", json!({"ids": [locked.0, nested.0]}));
    run(&mut s, "object.hide", json!({"ids": [hidden.0]}));
    let protected = [locked, hidden, nested].map(|id| (id, node(&s, id).appearance));
    let targeted = run(&mut s, "layer.target", json!({"id": layer.0}));
    assert_eq!(targeted["selected"], json!([group]));

    for cmd in ["paint.setFill", "paint.setStroke"] {
        let reply = run(&mut s, cmd, json!({"target": "contents", "color": "#123456"}));
        assert_eq!(reply["objects"], 1, "{cmd}");
        for (id, appearance) in &protected {
            assert_eq!(&node(&s, *id).appearance, appearance, "{cmd} changed protected art");
        }
    }
    let appearance = node(&s, editable).appearance;
    let color = Paint::solid(Color::rgb8(0x12, 0x34, 0x56));
    assert_eq!(appearance.fill_paint(), color);
    assert_eq!(appearance.stroke().unwrap().paint, color);

    let reply = run(&mut s, "paint.invert", json!({"target": "contents", "stroke": false}));
    assert_eq!(reply["changed"], 1);
    assert_ne!(node(&s, editable).appearance.fill_paint(), color);
    for (id, appearance) in &protected {
        assert_eq!(&node(&s, *id).appearance, appearance, "invert changed protected art");
    }
    run(&mut s, "object.lock", json!({"ids": [group]}));
    run(&mut s, "layer.target", json!({"id": layer.0}));
    let before = s.doc().unwrap().doc.clone();
    let default = s.paint.fill.clone();
    let reply = run(&mut s, "paint.invert", json!({"target": "contents", "stroke": false}));
    assert_eq!(reply["changed"], 0);
    assert_eq!(s.paint.fill, default);
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn layer_contents_recolor_honors_defaults_only() {
    let mut s = session();
    let layer = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    let _id = rect(&mut s, 10.0);
    run(&mut s, "layer.target", json!({"id": layer.0}));
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    for command in ["paint.invert", "paint.complement"] {
        let original = Paint::solid(Color::rgb8(0x12, 0x34, 0x56));
        s.paint.fill = original.clone();
        let params = json!({"target": "contents", "stroke": false, "defaultsOnly": true});
        let reply = run(&mut s, command, params.clone());
        assert_eq!(reply["changed"], 1, "{command}");
        let recolored = s.paint.fill.clone();
        assert_ne!(recolored, original, "{command}");
        let mut invalid = params;
        invalid["aligned"] = json!("yes");
        assert!(s.execute(command, &invalid).is_err());
        assert_eq!(s.paint.fill, recolored);
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(history(&s), steps);
    }
}

#[test]
fn gradient_contents_geometry_rejects_invalid_explicit_ids_before_editing() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 130.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 60}));
    let guide = s.doc().unwrap().doc.ruler_guides()[0].id.unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = history(&s);
    let mut params = json!({"target": "contents", "stroke": false, "start": [10, 100], "end": [100, 100]});

    for (invalid, message) in [(u64::MAX, "no such object id"), (guide.0, "is a ruler guide")] {
        params["ids"] = json!([group.0, invalid]);
        let err = s.execute("paint.setGradientGeom", &params).unwrap_err();
        assert!(err.to_string().contains(message), "{err}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(history(&s), steps);
    }

    params["ids"] = json!([group.0]);
    let result = run(&mut s, "paint.setGradientGeom", params);
    assert_eq!(result["ids"].as_array().unwrap().len(), 2);
    for id in [a, b] {
        assert_ne!(node(&s, id).appearance.fill_paint(), before.node(id).unwrap().appearance.fill_paint());
    }
    assert_eq!(node(&s, group).appearance, before.node(group).unwrap().appearance);
}

#[test]
fn review_explicit_contents_keeps_compound_members_as_edit_targets() {
    for kind in ["object.compoundPath.make", "object.compoundShape.make"] {
        for named in [false, true] {
            let mut s = session();
            let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 30.0));
            run(&mut s, "select.set", json!({"ids": [a.0,b.0]}));
            let owner = NodeId(run(&mut s, kind, json!({}))["id"].as_u64().unwrap());
            run(&mut s, "select.set", json!({"ids": [a.0]}));
            let mut params = json!({"target": "contents"});
            if named {
                params["ids"] = json!([a.0]);
            }
            let before = [a, b, owner].map(|id| node(&s, id).appearance.items.len());
            run(&mut s, "appearance.addFill", params.clone());
            assert_eq!([a, b, owner].map(|id| node(&s, id).appearance.items.len()), [before[0] + 1, before[1], before[2]], "{kind}, named={named}");
            run(&mut s, "appearance.setItem", json!({"id": a.0, "index": before[0], "color": "#123456"}));
            let before = [a, b, owner].map(|id| node(&s, id).appearance);
            params["stroke"] = json!(false);
            run(&mut s, "paint.invert", params);
            assert_ne!(node(&s, a).appearance, before[0]);
            assert_eq!(node(&s, b).appearance, before[1]);
            assert_eq!(node(&s, owner).appearance, before[2]);
            let rows = before[2].items.len();
            run(&mut s, "appearance.addFill", json!({}));
            assert_eq!(node(&s, owner).appearance.items.len(), rows + 1);
        }
    }
}

/// The reply of an aligned effect edit that left `left_out` as they were: `skipped` lists each of them once, and the
/// two numbers in the first sentence of `warning` are the objects it changed and all the objects it was given.
fn assert_lists_left_out(reply: &Value, left_out: &[NodeId], context: &str) {
    let ids = |key: &str| reply[key].as_array().into_iter().flatten().filter_map(Value::as_u64).collect::<Vec<_>>();
    let changed: std::collections::BTreeSet<u64> = ids("ids").into_iter().collect();
    let mut expected: Vec<u64> = left_out.iter().map(|id| id.0).collect();
    expected.sort_unstable();
    let mut skipped = ids("skipped");
    skipped.sort_unstable();
    assert_eq!(skipped, expected, "{context}: {reply}");
    let warning = reply["warning"].as_str().unwrap_or_default();
    // The edit's own sentence comes first; another warning may follow it after a semicolon.
    let own = warning.split(';').next().unwrap_or_default();
    let counts: Vec<usize> = own.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
    assert_eq!(counts, [changed.len(), changed.len() + skipped.len()], "{context}: {reply}");
}

/// An object without the fill or stroke row at all has no effect of it to edit: it is left out
/// like one with another effect there, the edit of the others goes through, and the reply lists it.
#[test]
fn an_aligned_edit_of_a_rows_effect_leaves_out_an_object_without_the_row() {
    let mut s = session();
    let [a, b] = [rect(&mut s, 50.0), rect(&mut s, 200.0)];
    run(&mut s, "appearance.addFill", json!({"ids": [a.0]}));
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "blur.gaussian", "item": 2}));
    assert!(node(&s, a).appearance.items.len() > node(&s, b).appearance.items.len());
    let before = node(&s, b);
    let reply = run(&mut s, "effect.setParams", json!({"ids": [a.0, b.0], "index": 0, "item": 2, "aligned": true, "params": {"radius": 12}}));
    assert_eq!(node(&s, a).appearance.items[2].effects()[0].params["radius"].as_f64(), Some(12.0));
    assert_eq!(node(&s, b), before);
    assert_eq!(reply["ids"], json!([a.0]), "{reply}");
    assert_lists_left_out(&reply, &[b], "b has no third row");
}

/// Several indices at once: every one of them is removed where the object has them, and a target
/// left out of each of them is as it was, listed once, and counted once in the warning.
#[test]
fn an_aligned_remove_of_several_effects_lists_each_object_left_out_once() {
    let mut s = session();
    let [a, b, c] = [rect(&mut s, 50.0), rect(&mut s, 200.0), rect(&mut s, 300.0)];
    for effect in ["blur.gaussian", "distort.twist"] {
        run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": effect, "item": null}));
    }
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "stylize.feather", "item": null}));
    run(&mut s, "effect.apply", json!({"ids": [c.0], "effect": "distort.roughen", "item": null}));
    let effects = |s: &Session, id: NodeId| node(s, id).appearance.effects.clone();
    let before = [b, c].map(|id| effects(&s, id));
    let reply = run(&mut s, "effect.remove", json!({"ids": [a.0, b.0, c.0], "indices": [0, 1], "item": null, "aligned": true}));
    assert!(effects(&s, a).is_empty(), "a loses its blur and its twist: {:?}", effects(&s, a));
    assert_eq!([b, c].map(|id| effects(&s, id)), before, "a feather and a roughen are neither");
    assert_eq!(reply["ids"], json!([a.0]), "{reply}");
    assert_lists_left_out(&reply, &[b, c], "two indices, three objects");
}

/// The objects inside groups count one by one, and each once however it was reached: through a group, through a group
/// in a group, beside its own group, or by an id given twice. A call that leaves nothing out, and a call without
/// `aligned`, answer with their `ids` alone.
#[test]
fn an_aligned_effect_edit_counts_each_object_once_through_groups_and_repeated_ids() {
    for (command, edit) in [("effect.setParams", json!({"visible": false})), ("effect.remove", json!({})), ("effect.duplicate", json!({}))] {
        let mut s = session();
        let [a, b, c, d, e] = [0.0, 60.0, 120.0, 180.0, 240.0].map(|x| rect(&mut s, x));
        run(&mut s, "effect.apply", json!({"ids": [a.0, b.0, e.0], "effect": "blur.gaussian", "item": null}));
        run(&mut s, "effect.apply", json!({"ids": [c.0], "effect": "stylize.feather", "item": null}));
        run(&mut s, "effect.apply", json!({"ids": [d.0], "effect": "distort.roughen", "item": null}));
        // a [blur] and d [roughen] are loose; the outer group holds e [blur] and the inner group of b [blur] and c [feather].
        run(&mut s, "select.set", json!({"ids": [b.0, c.0]}));
        let inner = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [inner, e.0]}));
        let outer = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": []}));
        let effects = |s: &Session| [a, b, c, d, e].map(|id| node(s, id).appearance.effects.clone());
        let before = effects(&s);
        let call = |ids: Value, aligned: bool| {
            let mut p = edit.clone();
            p["ids"] = ids;
            p["target"] = json!("contents");
            p["index"] = json!(0);
            p["item"] = Value::Null;
            if aligned {
                p["aligned"] = json!(true);
            }
            p
        };
        let reply = run(&mut s, command, call(json!([a.0, outer, inner, c.0, d.0, d.0]), true));
        let after = effects(&s);
        for k in [0, 1, 4] {
            assert_ne!(after[k], before[k], "{command}: object {k} has a's blur");
        }
        assert_eq!((&after[2], &after[3]), (&before[2], &before[3]), "{command}: the feather and the roughen stay");
        assert_lists_left_out(&reply, &[c, d], command);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(effects(&s), before, "{command}: undone");
        let only = |reply: &Value| reply.as_object().is_some_and(|o| o.keys().all(|key| key == "ids"));
        let reply = run(&mut s, command, call(json!([a.0, b.0, e.0]), true));
        assert!(only(&reply), "{command}: every object has a's blur: {reply}");
        run(&mut s, "edit.undo", json!({}));
        let reply = run(&mut s, command, call(json!([a.0, outer, d.0]), false));
        assert!(only(&reply), "{command}: without aligned each object is edited at the index: {reply}");
    }
}

/// A partial aligned `effect.setParams` of a rendered 3D effect says both things: its own sentence about the object left
/// out, then the rendered effect's warning, which the same edit of that object alone gives.
#[test]
fn a_partial_aligned_edit_keeps_the_rendered_3d_warning_after_its_own() {
    let mut s = session();
    let [a, b] = [rect(&mut s, 50.0), rect(&mut s, 250.0)];
    let stops = json!([{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "threeD.extrude", "item": null, "params": {"render": {"mode": "rendered"}}}));
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "stylize.feather", "item": null}));
    let edit =
        |ids: Value| json!({"ids": ids, "index": 0, "item": null, "aligned": true, "params": {"render": {"mode": "rendered", "quality": "low"}}});
    let alone = run(&mut s, "effect.setParams", edit(json!([a.0])));
    let rendered = alone["warning"].as_str().expect("a rendered 3D effect over a gradient warns").to_owned();
    assert!(alone.get("skipped").is_none(), "{alone}");
    run(&mut s, "edit.undo", json!({}));
    let reply = run(&mut s, "effect.setParams", edit(json!([a.0, b.0])));
    assert_eq!(reply["ids"], json!([a.0]), "{reply}");
    assert_lists_left_out(&reply, &[b], "b has a feather");
    let warning = reply["warning"].as_str().unwrap_or_default();
    assert!(warning.len() > rendered.len() && warning.ends_with(&rendered), "the rendered effect's warning follows: {reply}");
}

/// An aligned `effect.setParams` that changes nothing answers as it did, with no object changed and none listed as left
/// out: the 3D effect's current values change nothing in the one object that has it.
#[test]
fn an_aligned_edit_that_changes_nothing_lists_no_object_as_left_out() {
    let mut s = session();
    let [a, b] = [rect(&mut s, 50.0), rect(&mut s, 250.0)];
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "threeD.extrude", "item": null}));
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "stylize.feather", "item": null}));
    let current = node(&s, a).appearance.effects[0].params.clone();
    let before = [node(&s, a), node(&s, b)];
    let edit = |params: Value| json!({"ids": [a.0, b.0], "index": 0, "item": null, "aligned": true, "params": params});
    let reply = run(&mut s, "effect.setParams", edit(current));
    assert_eq!([node(&s, a), node(&s, b)], before);
    assert_eq!(reply, json!({"ids": []}));
    // The same call with a new value is an edit, and lists b.
    let reply = run(&mut s, "effect.setParams", edit(json!({"render": {"quality": "low"}})));
    assert_ne!(node(&s, a), before[0]);
    assert_lists_left_out(&reply, &[b], "b has a feather");
}

/// Five rectangles for an aligned edit of a Gaussian Blur: `a` and `b` have one, after a Twist in `b` with
/// `twist_first`, and the other three have none: a Feather, a Roughen and no effect at all. Three are left out so that
/// the number left out is never the number changed or the number the blur is found in.
fn two_blurs_and_three_without(s: &mut Session, twist_first: bool) -> [NodeId; 5] {
    let all = [0.0, 60.0, 120.0, 180.0, 240.0].map(|x| rect(s, x));
    let [a, b, c, d, _] = all;
    if twist_first {
        run(s, "effect.apply", json!({"ids": [b.0], "effect": "distort.twist", "item": null}));
    }
    run(s, "effect.apply", json!({"ids": [a.0, b.0], "effect": "blur.gaussian", "item": null}));
    run(s, "effect.apply", json!({"ids": [c.0], "effect": "stylize.feather", "item": null}));
    run(s, "effect.apply", json!({"ids": [d.0], "effect": "distort.roughen", "item": null}));
    all
}

/// Run the aligned `effect.setParams` `edit` on `all`, the first being the reference, and check its reply against the
/// objects themselves. `ids` holds the objects with a matching effect (`found`). With an object changed, `skipped`
/// holds the others, and the numbers in the warning are how many objects' appearance is stored differently after the
/// edit and how many were given, then, when an object the effect was found in is stored as before, how many those are
/// and how many were left out. With no object changed the reply is `ids` alone. Returns the reply.
fn assert_warning_counts_the_changed(s: &mut Session, all: &[NodeId], found: &[NodeId], mut edit: Value, context: &str) -> Value {
    let looks = |s: &Session| all.iter().map(|id| (*node(s, *id).appearance).clone()).collect::<Vec<_>>();
    let numbers = |ids: &[NodeId]| ids.iter().map(|id| id.0).collect::<Vec<_>>();
    edit["ids"] = json!(numbers(all));
    edit["aligned"] = json!(true);
    let before = looks(s);
    let reply = run(s, "effect.setParams", edit);
    let changed = before.iter().zip(looks(s)).filter(|(before, after)| *before != after).count();
    let left_out: Vec<NodeId> = all.iter().copied().filter(|id| !found.contains(id)).collect();
    assert_eq!(reply["ids"], json!(numbers(found)), "{context}: {reply}");
    if changed == 0 {
        assert!(reply.as_object().is_some_and(|o| o.keys().all(|key| key == "ids")), "{context}: no object changed: {reply}");
        return reply;
    }
    assert_eq!(reply["skipped"], json!(numbers(&left_out)), "{context}: {reply}");
    let warning = reply["warning"].as_str().unwrap_or_default();
    let counts: Vec<usize> = warning.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
    let as_before = found.len() - changed;
    let expected = if as_before == 0 { vec![changed, all.len()] } else { vec![changed, all.len(), as_before, left_out.len()] };
    assert_eq!(counts, expected, "{context}: {reply}");
    reply
}

/// The warning of a partial aligned `effect.setParams` counts the objects whose stored effect the edit changed. An
/// object whose matching effect is stored as asked already (hidden already, or with the radius already) is in `ids`,
/// as it was, and is counted as unchanged, not as edited and not as lacking the effect. A value the effect stores in
/// another number form is written to it and counts as a change. Each object is compared where its own effect is: at
/// another index than the reference's, or on a fill row.
#[test]
fn a_partial_aligned_edit_warns_of_the_objects_it_changed_not_of_those_already_as_asked() {
    type Setup = fn(&mut Session, NodeId, NodeId);
    let object = |ids: Value, index: usize, edit: Value| {
        let mut p = edit;
        p["ids"] = ids;
        p["index"] = json!(index);
        p["item"] = Value::Null;
        p
    };
    let cases: [(&str, bool, Setup, Value); 5] = [
        (
            "b is hidden already",
            false,
            |s, _, b| drop(run(s, "effect.setParams", json!({"ids": [b.0], "index": 0, "item": null, "visible": false}))),
            object(Value::Null, 0, json!({"visible": false})),
        ),
        (
            "b has the radius already",
            false,
            |s, _, b| drop(run(s, "effect.setParams", json!({"ids": [b.0], "index": 0, "item": null, "params": {"radius": 12}}))),
            object(Value::Null, 0, json!({"params": {"radius": 12}})),
        ),
        (
            "a has the radius already, stored as 5.0 and given as 5",
            false,
            |s, _, b| drop(run(s, "effect.setParams", json!({"ids": [b.0], "index": 0, "item": null, "params": {"radius": 12}}))),
            object(Value::Null, 0, json!({"params": {"radius": 5}})),
        ),
        (
            "b's blur is second in its list",
            true,
            |s, a, b| {
                for (id, index) in [(a, 0), (b, 1)] {
                    run(s, "effect.setParams", json!({"ids": [id.0], "index": index, "item": null, "visible": false}));
                }
            },
            object(Value::Null, 0, json!({"visible": true})),
        ),
        (
            "the blur is on a fill row",
            false,
            |s, a, b| {
                run(s, "appearance.addFill", json!({"ids": [a.0, b.0]}));
                run(s, "effect.apply", json!({"ids": [a.0, b.0], "effect": "blur.gaussian", "item": 2}));
            },
            json!({"index": 0, "item": 2, "visible": false}),
        ),
    ];
    for (context, twist_first, setup, edit) in cases {
        let mut s = session();
        let all = two_blurs_and_three_without(&mut s, twist_first);
        let [a, b, ..] = all;
        setup(&mut s, a, b);
        let radius = |s: &Session| node(s, a).appearance.effects[0].params["radius"].clone();
        let stored = radius(&s);
        let reply = assert_warning_counts_the_changed(&mut s, &all, &[a, b], edit, context);
        // Every case changes an object: this fails if the check above took its path for an edit that changes none.
        assert!(reply.get("skipped").is_some(), "{context}: {reply}");
        if context.starts_with("a has the radius already") {
            // The comparison is of what is stored: the same radius in another number form is a change, and is counted.
            assert_eq!((stored.as_f64(), stored.is_f64()), (radius(&s).as_f64(), !radius(&s).is_f64()), "{context}");
            assert!(reply["warning"].as_str().is_some_and(|w| w.contains("the rest")), "{context}: a and b are both counted: {reply}");
        }
    }
}

/// An aligned `effect.setParams` that finds every matching effect stored as asked already changes no object, so it
/// lists none as left out and warns of nothing, whatever it was given: a visibility or a value. Its `ids` are as they
/// were.
#[test]
fn an_aligned_edit_that_finds_every_effect_already_as_asked_warns_of_nothing() {
    for (context, edit) in [("hidden already", json!({"visible": false})), ("the radius already", json!({"params": {"radius": 12}}))] {
        let mut s = session();
        let all = two_blurs_and_three_without(&mut s, false);
        let [a, b, ..] = all;
        let mut edit = edit;
        edit["index"] = json!(0);
        edit["item"] = Value::Null;
        let mut same = edit.clone();
        same["ids"] = json!([a.0, b.0]);
        run(&mut s, "effect.setParams", same);
        let before = all.map(|id| node(&s, id));
        assert_warning_counts_the_changed(&mut s, &all, &[a, b], edit, context);
        assert_eq!(all.map(|id| node(&s, id)), before, "{context}");
    }
}

/// Soft Mix's check for a `mixingRate` its effects already have is of the whole call. With one object at the rate given, in
/// another number form, and one at another rate, the call is an edit of both: the rate is written to both in the form
/// given, and the warning counts both.
#[test]
fn an_aligned_soft_mix_rate_one_effect_has_already_is_written_to_it_when_another_differs() {
    let mut s = session();
    let [a, b, c] = [rect(&mut s, 0.0), rect(&mut s, 100.0), rect(&mut s, 200.0)];
    run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "pathfinder.softMix", "item": null, "params": {"mixingRate": 50.0}}));
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "pathfinder.softMix", "item": null, "params": {"mixingRate": 60.0}}));
    run(&mut s, "effect.apply", json!({"ids": [c.0], "effect": "stylize.feather", "item": null}));
    let rate = |s: &Session, id: NodeId| node(s, id).appearance.effects[0].params["mixingRate"].clone();
    let stored = rate(&s, a);
    let edit = json!({"ids": [a.0, b.0, c.0], "index": 0, "item": null, "aligned": true, "params": {"mixingRate": 50}});
    let reply = run(&mut s, "effect.setParams", edit);
    assert_eq!(reply["ids"], json!([a.0, b.0]), "{reply}");
    assert_lists_left_out(&reply, &[c], "c has a feather");
    assert_eq!((rate(&s, a).as_f64(), rate(&s, b).as_f64()), (stored.as_f64(), stored.as_f64()));
    assert_ne!(rate(&s, a).is_f64(), stored.is_f64(), "a's rate is stored in the form given");
}

/// An aligned `effect.setParams` that changes no object still gives a rendered 3D effect's warning, alone: no object is
/// listed as left out and the reply has no sentence about the edit.
#[test]
fn an_aligned_edit_that_changes_nothing_still_gives_the_rendered_3d_warning_alone() {
    let mut s = session();
    let [a, b] = [rect(&mut s, 50.0), rect(&mut s, 250.0)];
    let stops = json!([{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
    let rendered = json!({"render": {"mode": "rendered"}});
    let applied = run(&mut s, "effect.apply", json!({"ids": [a.0], "effect": "threeD.extrude", "item": null, "params": rendered}));
    assert!(applied["warning"].is_string(), "a rendered 3D effect over a gradient warns: {applied}");
    run(&mut s, "effect.apply", json!({"ids": [b.0], "effect": "stylize.feather", "item": null}));
    let before = [node(&s, a), node(&s, b)];
    let reply = run(&mut s, "effect.setParams", json!({"ids": [a.0, b.0], "index": 0, "item": null, "aligned": true, "params": rendered}));
    assert_eq!([node(&s, a), node(&s, b)], before);
    assert_eq!(reply, json!({"ids": [], "warning": applied["warning"]}));
}
