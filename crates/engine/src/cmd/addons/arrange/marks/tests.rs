//! Mark Bounds of Each: the marks each object gets, where they go in the stacking order, how
//! groups, clip groups, strokes and guides are measured, one undo step, and bad params refused.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use super::COMMAND;
use crate::Session;
use crate::tests::calls::undo_len;

/// A new document whose new art has no stroke, so visual and geometric bounds agree.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn ids_of(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect()
}

/// The ids of the children of `parent`, in stacking order from the back.
fn children(s: &Session, parent: NodeId) -> Vec<NodeId> {
    node(s, parent).children().unwrap().iter().map(|n| n.id).collect()
}

fn parent(s: &Session, id: NodeId) -> NodeId {
    s.doc().unwrap().doc.parent_of(id).unwrap()
}

/// Each path of the mark `id` (a group's members, or the path itself) as its points.
fn lines(s: &Session, id: NodeId) -> Vec<Vec<(f64, f64)>> {
    let n = node(s, id);
    let paths: Vec<Node> = match n.children() {
        Some(c) => c.iter().map(|c| (**c).clone()).collect(),
        None => vec![n],
    };
    paths
        .iter()
        .map(|p| {
            let path = p.path_data().unwrap();
            path.subpaths[0].anchors.iter().map(|a| ((a.p.x * 1e6).round() / 1e6, (a.p.y * 1e6).round() / 1e6)).collect()
        })
        .collect()
}

fn near(a: Rect, b: (f64, f64, f64, f64)) -> bool {
    [(a.x0, b.0), (a.y0, b.1), (a.x1, b.2), (a.y1, b.3)].iter().all(|(x, y)| (x - y).abs() < 1e-6)
}

fn marks_bounds(s: &Session, id: NodeId) -> Rect {
    node(s, id).geometric_bounds().unwrap()
}

#[test]
fn each_object_gets_inward_corner_marks_above_it_in_one_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    let b = rect(&mut s, 200.0, 100.0, 40.0, 40.0);
    let layer = parent(&s, a);
    select(&mut s, &[a, b]);
    let n = undo_len(&s);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one undo step");
    let marks = ids_of(&r);
    assert_eq!((marks.len(), r["count"].as_u64()), (2, Some(2)));
    // Directly above each object, not around the selection.
    assert_eq!(children(&s, layer), vec![a, marks[0], b, marks[1]]);
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), marks, "the marks are selected");
    assert_eq!(node(&s, marks[0]).name.as_deref(), Some("Corner Marks"));
    assert_eq!(
        lines(&s, marks[0]),
        vec![
            vec![(10.0, 0.0), (0.0, 0.0), (0.0, 10.0)],
            vec![(90.0, 0.0), (100.0, 0.0), (100.0, 10.0)],
            vec![(90.0, 50.0), (100.0, 50.0), (100.0, 40.0)],
            vec![(10.0, 50.0), (0.0, 50.0), (0.0, 40.0)],
        ]
    );
    assert!(near(marks_bounds(&s, marks[1]), (200.0, 100.0, 240.0, 140.0)));
    // A red 1 pt stroke and no fill.
    let group = node(&s, marks[1]);
    let ap = &group.children().unwrap()[0].appearance;
    assert_eq!((ap.fill_paint(), ap.stroke_paint(), ap.stroke_width()), (Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(children(&s, layer), vec![a, b]);
}

#[test]
fn length_weight_color_and_the_rectangle_style() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 30.0, 100.0);
    select(&mut s, &[a]);
    let r = s.execute(COMMAND, &json!({"length": 40, "weight": 2.5, "color": "#0000ff"})).unwrap();
    let marks = ids_of(&r);
    // A leg is never longer than half its side, so opposite marks do not overlap.
    assert_eq!(lines(&s, marks[0])[0], vec![(15.0, 0.0), (0.0, 0.0), (0.0, 40.0)]);
    let group = node(&s, marks[0]);
    let ap = &group.children().unwrap()[0].appearance;
    assert_eq!((ap.stroke_paint(), ap.stroke_width()), (Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.5));
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute(COMMAND, &json!({"style": "rectangle"})).unwrap();
    let mark = ids_of(&r)[0];
    let rect = node(&s, mark);
    assert!(rect.children().is_none() && rect.path_data().unwrap().subpaths[0].closed, "one closed path");
    assert_eq!(rect.name.as_deref(), Some("Bounds"));
    assert!(near(marks_bounds(&s, mark), (0.0, 0.0, 30.0, 100.0)));
}

#[test]
fn a_leg_is_at_most_half_the_side_it_runs_along_vertically() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 200.0, 20.0);
    select(&mut s, &[a]);
    let r = s.execute(COMMAND, &json!({"length": 30})).unwrap();
    assert_eq!(
        lines(&s, ids_of(&r)[0]),
        vec![
            vec![(30.0, 0.0), (0.0, 0.0), (0.0, 10.0)],
            vec![(170.0, 0.0), (200.0, 0.0), (200.0, 10.0)],
            vec![(170.0, 20.0), (200.0, 20.0), (200.0, 10.0)],
            vec![(30.0, 20.0), (0.0, 20.0), (0.0, 10.0)],
        ]
    );
}

#[test]
fn geometric_bounds_leave_strokes_out_and_visual_bounds_count_them() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    let r = s.execute(COMMAND, &json!({"style": "rectangle"})).unwrap();
    assert!(near(marks_bounds(&s, ids_of(&r)[0]), (0.0, 0.0, 20.0, 20.0)), "{:?}", marks_bounds(&s, ids_of(&r)[0]));
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute(COMMAND, &json!({"style": "rectangle", "bounds": "visual"})).unwrap();
    assert!(near(marks_bounds(&s, ids_of(&r)[0]), (-2.0, -2.0, 22.0, 22.0)), "{:?}", marks_bounds(&s, ids_of(&r)[0]));
}

#[test]
fn visual_bounds_enclose_a_drop_shadow_and_geometric_bounds_leave_it_out() {
    let mut s = session();
    let a = rect(&mut s, 50.0, 50.0, 20.0, 20.0);
    select(&mut s, &[a]);
    let geometry = marks_bounds(&s, a);
    let (dx, dy) = (12.0, 8.0);
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "item": null, "params": {"x": dx, "y": dy, "blur": 0}})).unwrap();
    let shadow = Rect::new(geometry.x0 + dx, geometry.y0 + dy, geometry.x1 + dx, geometry.y1 + dy);
    let reach = geometry.union(shadow);
    let encloses = |r: Rect| r.x0 <= reach.x0 && r.y0 <= reach.y0 && r.x1 >= reach.x1 && r.y1 >= reach.y1;

    let r = s.execute(COMMAND, &json!({"style": "rectangle", "bounds": "geometric"})).unwrap();
    let geometric = marks_bounds(&s, ids_of(&r)[0]);
    assert!(near(geometric, (geometry.x0, geometry.y0, geometry.x1, geometry.y1)));
    assert!(!encloses(geometric), "the geometric mark leaves the shadow outside");
    s.execute("edit.undo", &json!({})).unwrap();

    let r = s.execute(COMMAND, &json!({"style": "rectangle", "bounds": "visual"})).unwrap();
    let visual = marks_bounds(&s, ids_of(&r)[0]);
    assert!(encloses(visual), "the visual mark encloses the artwork and its shadow: {visual:?}");
}

#[test]
fn visual_bounds_enclose_brush_art_on_paths_and_in_groups() {
    for grouped in [false, true] {
        let mut s = session();
        let path = NodeId(s.execute("shape.line", &json!({"x1": 50, "y1": 50, "x2": 150, "y2": 50})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[path]);
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 1})).unwrap();
        s.execute("brush.apply", &json!({"name": "Dots"})).unwrap();
        let target = if grouped {
            s.execute("object.group", &json!({})).unwrap();
            parent(&s, path)
        } else {
            path
        };
        select(&mut s, &[target]);
        let geometry = marks_bounds(&s, path);
        let d = &s.doc().unwrap().doc;
        let source = d.node(target).unwrap();
        let painted = vectorcraft_render::painted_bounds(d, source).unwrap();
        let drawn = vectorcraft_render::drawn_bounds(d, source).unwrap();
        let base = vectorcraft_render::effect_bounds(&d.symbol_boxes(), source).unwrap();
        assert!(drawn.y0 < base.y0 && drawn.y1 > base.y1, "brush art reaches past the base stroke: {drawn:?}, {base:?}");
        let encloses = |r: Rect| r.x0 <= drawn.x0 && r.y0 <= drawn.y0 && r.x1 >= drawn.x1 && r.y1 >= drawn.y1;

        let r = s.execute(COMMAND, &json!({"style": "rectangle", "bounds": "geometric"})).unwrap();
        let geometric = marks_bounds(&s, ids_of(&r)[0]);
        assert!(near(geometric, (geometry.x0, geometry.y0, geometry.x1, geometry.y1)));
        assert!(!encloses(geometric), "the geometric mark leaves brush art outside");
        s.execute("edit.undo", &json!({})).unwrap();

        let r = s.execute(COMMAND, &json!({"style": "rectangle", "bounds": "visual"})).unwrap();
        let visual = marks_bounds(&s, ids_of(&r)[0]);
        assert!(near(visual, (drawn.x0, drawn.y0, drawn.x1, drawn.y1)), "the visual mark follows the drawn bounds: {visual:?}, {drawn:?}");
        assert!(encloses(visual), "the visual mark encloses the brush art: {visual:?}, {drawn:?}");
        assert!(
            visual.x0 > painted.x0 && visual.y0 > painted.y0 && visual.x1 < painted.x1 && visual.y1 < painted.y1,
            "the visual mark stays inside the culling margin: {visual:?}, {painted:?}"
        );
    }
}

#[test]
fn groups_by_their_members_and_clip_groups_by_the_clipping_path() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 50.0, 30.0, 10.0, 10.0);
    select(&mut s, &[a, b]);
    s.execute("object.group", &json!({})).unwrap();
    let group = parent(&s, a);
    let art = rect(&mut s, 100.0, 100.0, 200.0, 150.0);
    let clip = rect(&mut s, 150.0, 120.0, 50.0, 40.0);
    select(&mut s, &[art, clip]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let clip_group = parent(&s, art);
    let layer = parent(&s, group);
    select(&mut s, &[group, clip_group]);
    let r = s.execute(COMMAND, &json!({"style": "rectangle"})).unwrap();
    let marks = ids_of(&r);
    assert!(near(marks_bounds(&s, marks[0]), (0.0, 0.0, 60.0, 40.0)), "the members together");
    assert!(near(marks_bounds(&s, marks[1]), (150.0, 120.0, 200.0, 160.0)), "the clipping path");
    assert_eq!(children(&s, layer), vec![group, marks[0], clip_group, marks[1]]);
    s.execute("edit.undo", &json!({})).unwrap();
    // An object inside the clip group: its marks go above the clip group, where it does not hide them.
    select(&mut s, &[art]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let mark = ids_of(&r)[0];
    assert_eq!(children(&s, layer), vec![group, clip_group, mark]);
    assert!(near(marks_bounds(&s, mark), (100.0, 100.0, 300.0, 250.0)), "the object's own bounds");
    s.execute("edit.undo", &json!({})).unwrap();
    // And when a plain group lies between the object and the clip group.
    select(&mut s, &[art]);
    s.execute("object.group", &json!({})).unwrap();
    let inner = parent(&s, art);
    let clip_group = parent(&s, clip);
    assert_eq!(parent(&s, inner), clip_group);
    select(&mut s, &[art]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    assert_eq!(children(&s, layer), vec![group, clip_group, ids_of(&r)[0]]);
}

#[test]
fn marks_go_outside_a_clipping_sublayer_but_stay_in_a_clipping_top_layer() {
    let mut s = session();
    let top = s.doc().unwrap().current_layer().unwrap();
    let sub = NodeId(s.execute("layer.newSublayer", &json!({"parent": top.0})).unwrap()["id"].as_u64().unwrap());
    s.execute("layer.setCurrent", &json!({"id": sub.0})).unwrap();
    let art = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    rect(&mut s, 20.0, 20.0, 10.0, 10.0);
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("layer.clippingMask.toggle", &json!({"id": sub.0})).unwrap()["clip"].as_bool().unwrap());
    select(&mut s, &[art]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    assert_eq!(children(&s, top), vec![sub, ids_of(&r)[0]], "above the clipping sublayer");

    // A clipping top-level layer has nothing outside it to hold them: they go above the object.
    let mut s = session();
    let top = s.doc().unwrap().current_layer().unwrap();
    let art = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    rect(&mut s, 20.0, 20.0, 10.0, 10.0);
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("layer.clippingMask.toggle", &json!({"id": top.0})).unwrap()["clip"].as_bool().unwrap());
    select(&mut s, &[art]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let mark = ids_of(&r)[0];
    let stack = children(&s, top);
    assert_eq!(stack.iter().position(|id| *id == mark), stack.iter().position(|id| *id == art).map(|i| i + 1), "{stack:?}");
}

/// The visual mark on a repeat or a symbol instance of a brushed line ends with the brush art.
#[test]
fn visual_bounds_of_a_repeat_and_an_instance_end_with_their_brush_art() {
    for (command, params) in [("object.repeat.grid", json!({"rows": 1, "cols": 1})), ("symbol.new", json!({"name": "Nib"}))] {
        let mut s = session();
        let line = NodeId(s.execute("shape.line", &json!({"x1": 50, "y1": 50, "x2": 150, "y2": 50})).unwrap()["id"].as_u64().unwrap());
        select(&mut s, &[line]);
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 1})).unwrap();
        s.execute("brush.apply", &json!({"name": "3 pt. Round"})).unwrap();
        let made = NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap());
        assert!(matches!(node(&s, made).kind, NodeKind::Repeat(_) | NodeKind::SymbolInstance { .. }), "{command}");
        select(&mut s, &[made]);
        let r = s.execute(COMMAND, &json!({"style": "rectangle", "bounds": "visual"})).unwrap();
        let mark = marks_bounds(&s, ids_of(&r)[0]);
        // The 3 pt nib paints 1.5 pt around the line.
        let off = [mark.x0 - 48.5, mark.y0 - 48.5, mark.x1 - 151.5, mark.y1 - 51.5];
        assert!(off.iter().fold(0.0_f64, |most, d| most.max(d.abs())) < 0.1, "{command}: the mark is on the brush art: {mark:?}");
    }
}

#[test]
fn marks_on_envelope_sources_follow_the_drawn_bounds_once_per_live_object() {
    for nested in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let b = rect(&mut s, 20.0, 0.0, 20.0, 20.0);
        let top = rect(&mut s, 180.0, 120.0, 100.0, 60.0);
        select(&mut s, &[a, b, top]);
        let r = s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap();
        let envelope = NodeId(r["id"].as_u64().unwrap());
        let outermost = if nested {
            let r = s.execute("object.repeat.grid", &json!({"ids": [envelope.0], "rows": 2, "cols": 2})).unwrap();
            NodeId(r["id"].as_u64().unwrap())
        } else {
            envelope
        };
        let layer = parent(&s, outermost);
        let before = node(&s, outermost);
        let d = &s.doc().unwrap().doc;
        let drawn = vectorcraft_render::drawn_bounds(d, d.node(outermost).unwrap()).unwrap();
        assert!(drawn.x0 > marks_bounds(&s, b).x1, "the visible art is away from its sources");
        for selected in [vec![a], vec![a, b], vec![a, envelope]] {
            for style in ["corners", "rectangle"] {
                for bounds in ["geometric", "visual"] {
                    select(&mut s, &selected);
                    let n = undo_len(&s);
                    let r = s.execute(COMMAND, &json!({"style": style, "bounds": bounds})).unwrap();
                    let marks = ids_of(&r);
                    assert_eq!(r["count"], 1, "one set of marks for the live object");
                    assert_eq!(marks.len(), 1);
                    assert_eq!(children(&s, layer), vec![outermost, marks[0]]);
                    assert_eq!(node(&s, outermost), before);
                    assert!(near(marks_bounds(&s, marks[0]), (drawn.x0, drawn.y0, drawn.x1, drawn.y1)), "{nested}, {style}, {bounds}");
                    assert_eq!(undo_len(&s), n + 1);
                    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), marks);
                    s.execute("edit.undo", &json!({})).unwrap();
                    assert_eq!(children(&s, layer), vec![outermost]);
                    assert_eq!(node(&s, outermost), before);
                }
            }
        }
    }
}

#[test]
fn marks_on_a_blend_key_or_compound_shape_operand_go_above_the_live_object() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    let b = rect(&mut s, 60.0, 0.0, 20.0, 20.0);
    select(&mut s, &[a, b]);
    s.execute("object.blend.make", &json!({})).unwrap();
    let blend = s.doc().unwrap().selection.objects[0];
    let layer = parent(&s, blend);
    select(&mut s, &[a]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let mark = ids_of(&r)[0];
    assert_eq!(children(&s, blend), vec![a, b], "the blend keeps its keys");
    assert_eq!(children(&s, layer), vec![blend, mark]);
    assert!(near(marks_bounds(&s, mark), (0.0, 0.0, 20.0, 20.0)), "the key's own bounds");
    s.execute("edit.undo", &json!({})).unwrap();

    for stored_spine in [false, true] {
        s.execute("object.blend.options", &json!({"id": blend.0, "orientation": if stored_spine { "page" } else { "path" }})).unwrap();
        if stored_spine {
            s.execute("object.blend.spine.reshapeSegment", &json!({"id": blend.0, "segment": 0, "t": 0.5, "dx": 0, "dy": 60})).unwrap();
        }
        let before = node(&s, blend);
        let vectorcraft_doc::NodeKind::Blend { children: keys, spec } = &before.kind else { panic!("a blend") };
        let drawn = vectorcraft_doc::live::blend_expand(keys, spec).iter().filter_map(Node::visual_bounds).reduce(|a, b| a.union(b)).unwrap();
        select(&mut s, &[a, b]);
        let r = s.execute(COMMAND, &json!({"bounds": "visual"})).unwrap();
        let marks = ids_of(&r);
        assert_eq!(r["count"], 1, "repositioned keys are measured as one live object");
        assert_eq!(marks.len(), 1);
        assert_eq!(children(&s, layer), vec![blend, marks[0]]);
        assert_eq!(node(&s, blend), before);
        assert!(near(marks_bounds(&s, marks[0]), (drawn.x0, drawn.y0, drawn.x1, drawn.y1)));
        s.execute("edit.undo", &json!({})).unwrap();
    }

    let c = rect(&mut s, 100.0, 100.0, 30.0, 30.0);
    let d = rect(&mut s, 110.0, 100.0, 30.0, 30.0);
    select(&mut s, &[c, d]);
    s.execute("object.compoundShape.make", &json!({"mode": "subtract"})).unwrap();
    let shape = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[d]);
    let r = s.execute(COMMAND, &json!({"style": "rectangle"})).unwrap();
    let mark = ids_of(&r)[0];
    assert_eq!(children(&s, shape), vec![c, d], "the compound shape keeps its operands");
    assert!(near(marks_bounds(&s, mark), (110.0, 100.0, 140.0, 130.0)), "the operand's own bounds");
    let stack = children(&s, parent(&s, shape));
    assert_eq!(stack.iter().position(|id| *id == mark), stack.iter().position(|id| *id == shape).map(|i| i + 1), "{stack:?}");
    s.execute("edit.undo", &json!({})).unwrap();

    // With the compound shape isolated, the marks could only go outside the isolated art: refused.
    s.execute("object.isolate", &json!({"id": shape.0})).unwrap();
    select(&mut s, &[d]);
    let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let refused = s.execute(COMMAND, &json!({})).unwrap_err().to_string();
    assert!(refused.contains("outside the isolated art"), "{refused}");
    assert_eq!(undo_len(&s), n, "no undo step");
    assert!(*s.doc().unwrap().doc == *before);
}

/// A Pathfinder effect draws nothing on a blend, so the visual bounds of the blend stay the same with
/// one after another effect: its keys and steps with their shadows, not what they have in common.
#[test]
fn visual_marks_of_a_blend_take_no_pathfinder_effect_into_account() {
    for id in ["pathfinder.intersect", "pathfinder.subtract"] {
        let mut s = session();
        let a = rect(&mut s, 50.0, 50.0, 40.0, 40.0);
        let b = rect(&mut s, 70.0, 50.0, 40.0, 40.0);
        select(&mut s, &[a, b]);
        s.execute("object.blend.make", &json!({})).unwrap();
        let blend = s.doc().unwrap().selection.objects[0];
        let mut marked = |effect: &str, params: Value| {
            select(&mut s, &[blend]);
            s.execute("effect.apply", &json!({"effect": effect, "item": null, "params": params})).unwrap();
            let r = s.execute(COMMAND, &json!({"style": "rectangle", "bounds": "visual"})).unwrap();
            let bounds = marks_bounds(&s, ids_of(&r)[0]);
            s.execute("edit.undo", &json!({})).unwrap();
            bounds
        };
        let plain = marked("stylize.dropShadow", json!({"x": 12, "y": 8, "blur": 0}));
        let with = marked(id, json!({}));
        assert!(plain.x0 <= 50.0 && plain.x1 >= 110.0, "{id}: both keys are marked: {plain:?}");
        assert!(near(with, (plain.x0, plain.y0, plain.x1, plain.y1)), "{id}: {with:?}, without it {plain:?}");
        let effects: Vec<String> = node(&s, blend).appearance.effects.iter().map(|e| e.id.clone()).collect();
        assert_eq!(effects, ["stylize.dropShadow", id], "the blend has both effects");
    }
}

#[test]
fn marks_on_an_outlined_glyph_stay_directly_above_it_inside_the_outlines_group() {
    for isolated in [false, true] {
        let mut s = session();
        let text =
            s.execute("text.create", &json!({"x": 20, "y": 60, "text": "AB", "size": 24, "font": "Source Sans 3", "style": "Regular"})).unwrap();
        select(&mut s, &[NodeId(text["id"].as_u64().unwrap())]);
        let outlines = ids_of(&s.execute("type.createOutlines", &json!({})).unwrap())[0];
        let glyphs = children(&s, outlines);
        if isolated {
            s.execute("object.isolate", &json!({"id": outlines.0})).unwrap();
        }
        select(&mut s, &[glyphs[0]]);
        let bounds = marks_bounds(&s, glyphs[0]);
        let mark = ids_of(&s.execute(COMMAND, &json!({})).unwrap())[0];
        assert_eq!(parent(&s, mark), outlines);
        let mut expected = glyphs;
        expected.insert(1, mark);
        assert_eq!(children(&s, outlines), expected);
        assert!(near(marks_bounds(&s, mark), (bounds.x0, bounds.y0, bounds.x1, bounds.y1)));
    }
}

#[test]
fn marks_measure_blend_keys_and_steps_placed_on_a_bent_spine() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 30.0, 40.0, 10.0);
    let b = rect(&mut s, 120.0, 130.0, 20.0, 40.0);
    select(&mut s, &[a, b]);
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 8})).unwrap();
    s.execute("object.blend.make", &json!({"spacing": "steps", "steps": 3, "orientation": "path"})).unwrap();
    let blend = s.doc().unwrap().selection.objects[0];
    // Right from the first key's center and then down to the second's: Align to Path turns the
    // second key a quarter turn, past the keys' and the spine's bounds.
    let spine = NodeId(s.execute("path.create", &json!({"d": "M40 35 L130 35 L130 150"})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[blend, spine]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let before = node(&s, blend);
    let vectorcraft_doc::NodeKind::Blend { children: keys, spec } = &before.kind else { panic!("a blend") };
    let placed = vectorcraft_doc::live::blend_expand(keys, spec);
    assert!(placed.len() > keys.len());
    let geometry = placed.iter().map(|n| n.path_data().unwrap().bounds().unwrap()).reduce(|a, b| a.union(b)).unwrap();
    let visual = placed.iter().map(|n| n.visual_bounds().unwrap()).reduce(|a, b| a.union(b)).unwrap();
    let stored = before.geometric_bounds().unwrap();
    assert!(geometry.x0 < stored.x0 || geometry.y0 < stored.y0 || geometry.x1 > stored.x1 || geometry.y1 > stored.y1);
    assert!(visual.x0 < geometry.x0 && visual.y0 < geometry.y0 && visual.x1 > geometry.x1 && visual.y1 > geometry.y1);

    for selected in [vec![a], vec![a, b], vec![blend]] {
        for style in ["corners", "rectangle"] {
            for (bounds, expected) in [("geometric", geometry), ("visual", visual)] {
                select(&mut s, &selected);
                let n = undo_len(&s);
                let r = s.execute(COMMAND, &json!({"style": style, "bounds": bounds})).unwrap();
                let marks = ids_of(&r);
                assert_eq!(r["count"], 1);
                assert_eq!(marks.len(), 1);
                let actual = marks_bounds(&s, marks[0]);
                assert!(
                    near(actual, (expected.x0, expected.y0, expected.x1, expected.y1)),
                    "{selected:?}, {style}, {bounds}: {actual:?}, {expected:?}"
                );
                for shape in &placed {
                    let r = if bounds == "visual" { shape.visual_bounds().unwrap() } else { shape.path_data().unwrap().bounds().unwrap() };
                    assert!(actual.x0 <= r.x0 + 1e-6 && actual.y0 <= r.y0 + 1e-6 && actual.x1 >= r.x1 - 1e-6 && actual.y1 >= r.y1 - 1e-6);
                }
                assert_eq!(node(&s, blend), before);
                assert_eq!(undo_len(&s), n + 1);
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(node(&s, blend), before);
            }
        }
    }
}

#[test]
fn marks_on_a_dimension_part_go_above_the_live_object() {
    let mut s = session();
    let r = s.execute("dimension.create", &json!({"a": [0, 0], "b": [100, 0]})).unwrap();
    let dimension = NodeId(r["id"].as_u64().unwrap());
    let layer = parent(&s, dimension);
    let parts = children(&s, dimension);
    let before = node(&s, dimension);
    select(&mut s, &[parts[0]]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let mark = ids_of(&r)[0];
    assert_eq!(children(&s, dimension), parts, "the dimension keeps its generated parts");
    assert_eq!(node(&s, dimension), before);
    assert_eq!(children(&s, layer), vec![dimension, mark]);

    let before = node(&s, mark);
    s.execute("dimension.update", &json!({"ids": [dimension.0], "offset": 40})).unwrap();
    assert_eq!(children(&s, layer), vec![dimension, mark]);
    assert_eq!(node(&s, mark), before, "updating the dimension preserves the mark");
}

#[test]
fn marks_on_an_image_trace_part_go_above_the_live_object() {
    let mut s = session();
    let art = rect(&mut s, 20.0, 30.0, 60.0, 40.0);
    select(&mut s, &[art]);
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    let r = s.execute("imageTrace.make", &json!({"params": {"ignoreWhite": true}})).unwrap();
    let trace = NodeId(r["id"].as_u64().unwrap());
    let layer = parent(&s, trace);
    let parts = children(&s, trace);
    let before = node(&s, trace);
    let part = before.children().unwrap().iter().find(|n| n.path_data().is_some()).unwrap().id;
    select(&mut s, &[part]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    let mark = ids_of(&r)[0];
    assert_eq!(children(&s, trace), parts, "the trace keeps its generated parts");
    assert_eq!(node(&s, trace), before);
    assert_eq!(children(&s, layer), vec![trace, mark]);

    let before = node(&s, mark);
    let r = s.execute("imageTrace.make", &json!({"id": trace.0, "params": {"ignoreWhite": true, "threshold": 100}})).unwrap();
    let retraced = NodeId(r["id"].as_u64().unwrap());
    assert_eq!(children(&s, layer), vec![retraced, mark]);
    assert_eq!(node(&s, mark), before, "retracing preserves the mark");
}

#[test]
fn flat_objects_get_lines_and_guides_and_empty_groups_none() {
    let mut s = session();
    let line = NodeId(s.execute("shape.line", &json!({"x1": 0, "y1": 50, "x2": 100, "y2": 50})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[line]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    // No height: one mark at each end, along the line.
    assert_eq!(lines(&s, ids_of(&r)[0]), vec![vec![(10.0, 50.0), (0.0, 50.0)], vec![(90.0, 50.0), (100.0, 50.0)]]);
    s.execute("edit.undo", &json!({})).unwrap();

    let guide = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    select(&mut s, &[guide]);
    s.execute("view.guides.make", &json!({})).unwrap();
    select(&mut s, &[guide]);
    let layer = s.doc().unwrap().target_parent().unwrap();
    let empty = s
        .edit("test", |d, _| {
            let g = Node::group(d.alloc_id(), vec![]);
            let id = g.id;
            d.insert(layer, usize::MAX, g)?;
            Ok(id)
        })
        .unwrap();
    select(&mut s, &[guide, empty]);
    let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let refused = s.execute(COMMAND, &json!({})).unwrap_err().to_string();
    assert!(refused.contains("nothing to mark"), "{refused}");
    assert_eq!(undo_len(&s), n, "no undo step");
    assert!(*s.doc().unwrap().doc == *before);
    // With a real object as well, only it gets marks.
    let a = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    select(&mut s, &[guide, empty, a]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    assert_eq!(r["count"], 1);
    assert!(near(marks_bounds(&s, ids_of(&r)[0]), (100.0, 100.0, 120.0, 120.0)));
}

#[test]
fn an_object_too_small_for_corner_legs_gets_no_empty_group() {
    let mut s = session();
    // Wider than the flat limit, but each leg (half the side at most) is shorter than it.
    let tiny = NodeId(s.execute("shape.line", &json!({"x1": 0, "y1": 50, "x2": 1.5e-9, "y2": 50})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[tiny]);
    let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let refused = s.execute(COMMAND, &json!({})).unwrap_err().to_string();
    assert!(refused.contains("nothing to mark") && refused.contains("too small for corner marks"), "{refused}");
    assert_eq!(undo_len(&s), n, "no undo step");
    assert!(*s.doc().unwrap().doc == *before);
    // The rectangle style still marks it, and a real object beside it gets its corner marks alone.
    let r = s.execute(COMMAND, &json!({"style": "rectangle"})).unwrap();
    assert_eq!(r["count"], 1);
    s.execute("edit.undo", &json!({})).unwrap();
    let a = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    select(&mut s, &[tiny, a]);
    let r = s.execute(COMMAND, &json!({})).unwrap();
    assert_eq!(r["count"], 1);
    assert!(near(marks_bounds(&s, ids_of(&r)[0]), (100.0, 100.0, 120.0, 120.0)));
}

#[test]
fn bad_params_are_refused_and_it_is_off_without_a_selection() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    select(&mut s, &[a]);
    let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    for p in [
        json!({"style": "cross"}),
        json!({"bounds": "preview"}),
        json!({"length": 0}),
        json!({"length": 1e7}),
        json!({"length": "10"}),
        json!({"weight": 0}),
        json!({"weight": 1001}),
        json!({"color": "not a color"}),
        json!({"color": "#ff000080"}),
        json!({"color": 3}),
    ] {
        assert!(s.execute(COMMAND, &p).is_err(), "{p}");
    }
    assert_eq!(undo_len(&s), n);
    assert!(*s.doc().unwrap().doc == *before);
    s.execute("select.none", &json!({})).unwrap();
    assert!(!s.commands().into_iter().find(|c| c.id == COMMAND).unwrap().enabled);
    assert!(s.execute(COMMAND, &json!({})).is_err());
}
