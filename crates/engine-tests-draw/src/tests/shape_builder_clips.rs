//! Shape Builder and Live Paint on clipped art, and Escape while a merge is computed.

use craft_geom::{FillRule, PathData};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::appearance::{Dash, StrokeLayer};
use vectorcraft_doc::{Appearance, AppearanceItem, Arrowhead, Node, NodeKind};
use vectorcraft_tools::builder::{self, is_clip_input, node_outline};
use vectorcraft_tools::{Mods, Overlay, PointerEvent, PointerKind, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

/// The area that clip group `n` shows in the document of `s`, with its fill rule.
fn clip_area(s: &Session, n: &Node) -> Option<(craft_geom::PathData, craft_geom::FillRule)> {
    builder::clip_area(&s.doc().unwrap().doc, n)
}

fn paint(s: &mut Session, id: NodeId, fill: Paint, stroke: Paint) {
    s.edit("t", |d, _| {
        let look = &mut d.node_mut(id).unwrap().appearance;
        look.set_fill(fill);
        look.set_paint_at(None, false, stroke);
        Ok(())
    })
    .unwrap();
}

/// A strip of [`strips`]: red grows from left to right.
fn shade(k: usize) -> Paint {
    Paint::solid(Color::rgb(0.1 * k as f32, 0.0, 0.0))
}

/// Ten filled strips 10 pt wide from (0, -50) to (100, 150), the back ones reaching under all in
/// front of them, as an expanded gradient has them.
fn strips(s: &mut Session) -> Vec<NodeId> {
    (0..10)
        .map(|k| {
            let x = k as f64 * 10.0;
            let id = rect(s, x, -50.0, 100.0 - x, 200.0);
            paint(s, id, shade(k), Paint::None);
            id
        })
        .collect()
}

/// `art` clipped by the rectangle (`x`, 0) to (`x` + `w`, 100).
fn clip(s: &mut Session, art: &[NodeId], x: f64, w: f64) -> NodeId {
    let mask = rect(s, x, 0.0, w, 100.0);
    let ids: Vec<u64> = art.iter().chain([&mask]).map(|i| i.0).collect();
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
    NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap())
}

fn regions(s: &mut Session, ids: &[NodeId]) -> Vec<Value> {
    let ids: Vec<u64> = ids.iter().map(|i| i.0).collect();
    s.execute("shapeBuilder.regions", &json!({ "ids": ids })).unwrap()["regions"].as_array().unwrap().clone()
}

fn total(regions: &[Value]) -> f64 {
    regions.iter().map(|r| r["area"].as_f64().unwrap()).sum()
}

fn area((path, rule): (PathData, FillRule)) -> f64 {
    craft_pathops::area(&path, rule)
}

fn is_input(s: &Session, n: &Node) -> bool {
    is_clip_input(&s.doc().unwrap().doc, n)
}

fn members(n: &Node) -> usize {
    n.children().unwrap().len()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1.0
}

/// A clip group of ten strips and a square over its right half, as one session.
fn clipped_and_square() -> (Session, NodeId, NodeId) {
    let mut s = session();
    let art = strips(&mut s);
    let g = clip(&mut s, &art, 0.0, 100.0);
    let b = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    paint(&mut s, b, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None);
    (s, g, b)
}

/// A clip group with filled art is one input, the area of its clipping path, however many paths it
/// clips.
#[test]
fn a_clip_group_is_one_shape_builder_input() {
    let (mut s, g, b) = clipped_and_square();
    let r = regions(&mut s, &[g, b]);
    assert_eq!(r.len(), 3, "the group alone, the overlap and the square alone: {r:?}");
    let mut sources: Vec<_> = r.iter().map(|r| r["sources"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect::<Vec<_>>()).collect();
    sources.sort();
    let mut expected = vec![vec![g.0], vec![g.0, b.0], vec![b.0]];
    expected.sort();
    assert_eq!(sources, expected);
}

/// Deleting a region of a clip group makes its clipping path smaller and keeps the art inside;
/// deleting all of it deletes the group.
#[test]
fn shape_builder_delete_cuts_the_clipping_path() {
    let (mut s, g, b) = clipped_and_square();
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [g.0, b.0], "points": [[25, 50]], "erase": true})).unwrap();
    let ids: Vec<NodeId> = r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(ids.len(), 2, "{r}");
    assert!(ids.contains(&b), "the square is not touched");
    let left = node(&s, *ids.iter().find(|i| **i != b).unwrap());
    assert!(is_input(&s, &left) && near(area(clip_area(&s, &left).unwrap()), 5000.0), "{left:?}");
    assert_eq!(members(&left), 11, "the ten strips and the clipping path");
    assert!(left.clipping_path().unwrap().is_clipping_path());
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [left.id.0], "points": [[75, 50]], "erase": true})).unwrap();
    assert_eq!(r["ids"], json!([]));
    assert!(s.doc().unwrap().doc.node(left.id).is_none());
}

#[test]
fn shape_builder_delete_replaces_a_group_mask_with_a_clipping_path() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    paint(&mut s, art, shade(2), Paint::None);
    let a = rect(&mut s, 0.0, 0.0, 80.0, 100.0);
    let b = rect(&mut s, 20.0, 0.0, 80.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let mask = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    let group = s.execute("object.clippingMask.make", &json!({})).unwrap();
    let group = NodeId(group["id"].as_u64().unwrap());
    let clipped = node(&s, group);
    assert!(matches!(clipped.clipping_path().unwrap().kind, NodeKind::Group { .. }));
    assert!(near(area(clip_area(&s, &clipped).unwrap()), 6000.0));

    let cutter = rect(&mut s, 50.0, 0.0, 50.0, 100.0);
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [group.0, cutter.0], "points": [[65, 50]], "erase": true})).unwrap();
    let left = r["ids"].as_array().unwrap().iter().filter_map(Value::as_u64).map(|id| node(&s, NodeId(id))).find(|n| n.clips()).unwrap();
    let mask = left.clipping_path().unwrap();
    assert!(mask.is_clipping_path() && matches!(mask.kind, NodeKind::Path { .. }));
    let (path, rule) = clip_area(&s, &left).unwrap();
    let bounds = path.bounds().unwrap();
    assert!(near(bounds.x0, 20.0) && near(bounds.x1, 50.0), "{bounds:?}");
    assert!(near(area((path, rule)), 3000.0));
}

#[test]
fn shape_builder_erase_keeps_the_stroked_outline_under_a_mask() {
    let mut s = session();
    let square = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    paint(&mut s, square, shade(2), Paint::solid(Color::BLACK));
    let group = clip(&mut s, &[square], 0.0, 60.0);
    let cutter = rect(&mut s, 0.0, 0.0, 30.0, 100.0);
    paint(&mut s, cutter, shade(3), Paint::None);
    let erase = |s: &mut Session, x: f64| {
        let r = s.execute("shapeBuilder.merge", &json!({"ids": [square.0, cutter.0], "points": [[x, 50]], "erase": true})).unwrap();
        assert_eq!(r["regions"], 1);
        let group = node(s, group);
        let art: Vec<_> = group.children().unwrap().iter().filter(|n| !n.is_clipping_path()).collect();
        assert_eq!(art.len(), 1);
        assert!(art[0].appearance.has_drawn_stroke());
        node_outline(art[0]).unwrap().0
    };

    let right = erase(&mut s, 15.0);
    let bounds = right.bounds().unwrap();
    assert!(near(bounds.x0, 30.0) && near(bounds.x1, 100.0), "{bounds:?}");
    assert!(right.nearest(craft_geom::Point::new(100.0, 50.0)).is_some_and(|(.., d)| near(d, 0.0)));
    assert!(right.anchors().all(|(.., a)| !near(a.p.x, 60.0)));

    s.execute("edit.undo", &json!({})).unwrap();
    let left = erase(&mut s, 45.0);
    let bounds = left.bounds().unwrap();
    assert!(near(bounds.x0, 0.0) && near(bounds.x1, 30.0), "{bounds:?}");
}

#[test]
fn shape_builder_erases_an_edge_without_stroking_the_mask_edge() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    paint(&mut s, art, shade(2), Paint::solid(Color::BLACK));
    let group = clip(&mut s, &[art], 0.0, 60.0);
    // Its outline crosses the square's left side at y 20 and 80, so the side between is an edge, and
    // the rest of the visible outline, with the mask's side, is another.
    let across = rect(&mut s, -30.0, 20.0, 60.0, 60.0);
    for (at, gone, kept) in [([0, 50], (0.0, 50.0), (30.0, 0.0)), ([30, 0], (30.0, 0.0), (0.0, 50.0))] {
        let r = s.execute("shapeBuilder.merge", &json!({"ids": [art.0, across.0], "points": [at], "erase": true})).unwrap();
        assert_eq!((r["regions"].as_u64(), r["edges"].as_u64()), (Some(0), Some(1)), "{at:?}");
        let group = node(&s, group);
        let left = group.children().unwrap().iter().find(|n| !n.is_clipping_path()).unwrap();
        let (path, _) = node_outline(left).unwrap();
        let distance = |(x, y): (f64, f64)| {
            let (.., distance) = path.nearest(craft_geom::Point::new(x, y)).unwrap();
            distance
        };
        assert!(left.appearance.has_drawn_stroke());
        assert!(distance(gone) > 1.0, "the erased edge is gone: {at:?}");
        assert!(near(distance(kept), 0.0), "the other edge stays: {at:?}");
        assert!(distance((60.0, 50.0)) > 1.0, "the mask adds no edge: {at:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A merge inside a clip group keeps the group's art in the new shape. A merge that goes past the
/// group makes a path with the color of the clipped art where the drag starts, and a given fill
/// makes a path too.
#[test]
fn shape_builder_merge_takes_the_look_of_clipped_art() {
    let (mut s, g, b) = clipped_and_square();
    let ids = json!([g.0, b.0]);
    let r = s.execute("shapeBuilder.merge", &json!({"ids": ids, "points": [[25, 50]]})).unwrap();
    let merged = node(&s, NodeId(r["merged"].as_u64().unwrap()));
    assert!(is_input(&s, &merged) && near(area(clip_area(&s, &merged).unwrap()), 5000.0), "{merged:?}");
    assert_eq!(members(&merged), 11);
    s.execute("edit.undo", &json!({})).unwrap();

    let r = s.execute("shapeBuilder.merge", &json!({"ids": ids, "points": [[25, 50], [125, 50]]})).unwrap();
    let merged = node(&s, NodeId(r["merged"].as_u64().unwrap()));
    assert!(near(area(node_outline(&merged).expect("a path")), 15000.0));
    assert_eq!(merged.appearance.fill_paint(), shade(2), "the strip at x 25");
    s.execute("edit.undo", &json!({})).unwrap();

    let r = s.execute("shapeBuilder.merge", &json!({"ids": ids, "points": [[25, 50]], "fill": "#00ff00"})).unwrap();
    let merged = node(&s, NodeId(r["merged"].as_u64().unwrap()));
    assert!(near(area(node_outline(&merged).expect("a path")), 5000.0));
    assert_eq!(merged.appearance.fill_paint(), Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
}

/// A clip group that holds only a clip group shows the overlap of both masks, and what a delete
/// leaves stays in the outer group.
#[test]
fn nested_clip_groups_show_the_overlap_of_their_masks() {
    let mut s = session();
    let art = strips(&mut s);
    let inner = clip(&mut s, &art, 0.0, 100.0);
    let outer = clip(&mut s, &[inner], 40.0, 200.0);
    let r = regions(&mut s, &[outer]);
    assert_eq!((r.len(), near(total(&r), 6000.0)), (1, true), "{r:?}");
    let cutter = rect(&mut s, 80.0, 0.0, 50.0, 100.0);
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [outer.0, cutter.0], "points": [[90, 50]], "erase": true})).unwrap();
    assert_eq!(r["regions"], 1);
    let left = node(&s, outer).children().unwrap().iter().find(|c| is_input(&s, c)).cloned().expect("the inner group");
    assert!(near(area(clip_area(&s, &left).unwrap()), 4000.0), "{left:?}");
}

#[test]
fn shape_builder_places_the_merge_where_the_whole_shape_shows() {
    let mut s = session();
    let art = strips(&mut s);
    let inner = clip(&mut s, &art, 0.0, 100.0);
    let outer = clip(&mut s, &[inner], 0.0, 75.0);
    let back = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    let square = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    let marker = rect(&mut s, 190.0, 0.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [square.0, marker.0]})).unwrap();
    let parent = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let outside = rect(&mut s, 250.0, 0.0, 10.0, 10.0);
    let ids = [outer.0, back.0, square.0, outside.0];
    let r = s.execute("shapeBuilder.merge", &json!({"ids": ids, "points": [[25, 50], [125, 50]]})).unwrap();
    let merged = NodeId(r["merged"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(merged), Some(parent));
    assert!(near(area(node_outline(&node(&s, merged)).unwrap()), 15000.0));
    assert_eq!(node(&s, merged).appearance.fill_paint(), shade(2));
}

/// A merged shape that goes out of the style source's group keeps the opacity and blending mode the
/// group gave it, and makes up for the opacity of the group it goes into.
#[test]
fn shape_builder_keeps_the_group_look_of_a_merge_placed_elsewhere() {
    for (grouped, expected) in [(false, 0.5), (true, 0.625)] {
        let mut s = session();
        let a = rect(&mut s, -10.0, -10.0, 85.0, 120.0);
        paint(&mut s, a, shade(2), Paint::None);
        let from = clip(&mut s, &[a], 0.0, 60.0);
        let b = rect(&mut s, 25.0, 0.0, 100.0, 100.0);
        paint(&mut s, b, shade(3), Paint::None);
        let marker = rect(&mut s, 190.0, 0.0, 10.0, 10.0);
        let to = grouped.then(|| {
            s.execute("select.set", &json!({"ids": [b.0, marker.0]})).unwrap();
            NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap())
        });
        s.edit("t", |d, _| {
            let group = d.node_mut(from).unwrap();
            group.opacity = 0.5;
            group.blend = vectorcraft_color::BlendMode::Multiply;
            if let Some(to) = to {
                d.node_mut(to).unwrap().opacity = 0.8;
            }
            Ok(())
        })
        .unwrap();
        let place = s.doc().unwrap().doc.parent_of(b);
        let r = s.execute("shapeBuilder.merge", &json!({"ids": [a.0, b.0], "points": [[10, 50], [100, 50]]})).unwrap();
        let merged = NodeId(r["merged"].as_u64().unwrap());
        assert_eq!(s.doc().unwrap().doc.parent_of(merged), place, "in a group: {grouped}");
        let merged = node(&s, merged);
        assert_eq!(merged.appearance.fill_paint(), shade(2));
        assert!((merged.opacity - expected).abs() < 1e-6, "in a group: {grouped}, opacity {}", merged.opacity);
        assert_eq!(merged.blend, vectorcraft_color::BlendMode::Multiply);
    }
}

/// A face of a Live Paint group that a mask around the group hides stays when a face that shows is
/// cut.
#[test]
fn shape_builder_keeps_a_live_paint_face_that_a_mask_hides() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 100.0);
    let b = rect(&mut s, 60.0, 0.0, 40.0, 100.0);
    paint(&mut s, a, shade(2), Paint::None);
    paint(&mut s, b, shade(3), Paint::None);
    let live = NodeId(s.execute("livePaint.make", &json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    clip(&mut s, &[live], -10.0, 60.0);
    let cutter = rect(&mut s, 20.0, 0.0, 30.0, 100.0);
    s.execute("shapeBuilder.merge", &json!({"ids": [live.0, cutter.0], "points": [[30, 50]], "erase": true})).unwrap();
    for (fill, expected, what) in [(shade(2), 2000.0, "the rest of the cut face"), (shade(3), 4000.0, "the hidden face")] {
        let mut left = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) && n.appearance.fill_paint() == fill {
                left.push(area(node_outline(n).unwrap()));
            }
        });
        assert_eq!(left.len(), 1, "{what}: {left:?}");
        assert!(near(left[0], expected), "{what}: {left:?}");
    }
}

/// A stroke that a clip group in a Shaper group hides stays hidden, in a copy of the clip group, when
/// another member is cut.
#[test]
fn shape_builder_keeps_a_hidden_stroke_of_a_shaper_group_clipped() {
    let mut s = session();
    let source = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let a = rect(&mut s, 0.0, 0.0, 40.0, 100.0);
    paint(&mut s, a, shade(2), Paint::None);
    let line = rect(&mut s, 200.0, 0.0, 40.0, 100.0);
    paint(&mut s, line, Paint::None, shade(4));
    let inner = clip(&mut s, &[line], 100.0, 50.0);
    s.execute("select.set", &json!({"ids": [source.0, a.0, inner.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.edit("t", |d, _| {
        d.node_mut(group).unwrap().extras_mut().shaper = Some(Box::default());
        Ok(())
    })
    .unwrap();
    let cutter = rect(&mut s, 20.0, 0.0, 30.0, 100.0);
    s.execute("shapeBuilder.merge", &json!({"ids": [group.0, cutter.0], "points": [[30, 50]], "erase": true})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut strokes = vec![];
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) && n.appearance.stroke_paint() == shade(4) {
            strokes.push(n.id);
        }
    });
    assert_eq!(strokes.len(), 1);
    let around = doc.node(doc.parent_of(strokes[0]).unwrap()).unwrap();
    assert!(matches!(around.kind, NodeKind::Group { clip: true, .. }), "{around:?}");
    assert!(near(area(clip_area(&s, around).unwrap()), 5000.0));
}

/// Two hidden members of one clip group in a Shaper group stay in one copy of it when another member is cut, so
/// the stroke of its clipping path paints once.
#[test]
fn shape_builder_keeps_the_hidden_members_of_a_clip_group_together() {
    let mut s = session();
    let source = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let a = rect(&mut s, 0.0, 0.0, 40.0, 100.0);
    paint(&mut s, a, shade(2), Paint::None);
    let lines = [200.0, 300.0].map(|x| rect(&mut s, x, 0.0, 40.0, 100.0));
    for line in lines {
        paint(&mut s, line, Paint::None, shade(4));
    }
    let inner = clip(&mut s, &lines, 100.0, 50.0);
    let mask = node(&s, inner).clipping_path().unwrap().id;
    paint(&mut s, mask, Paint::None, shade(6));
    s.execute("select.set", &json!({"ids": [source.0, a.0, inner.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.edit("t", |d, _| {
        d.node_mut(group).unwrap().extras_mut().shaper = Some(Box::default());
        Ok(())
    })
    .unwrap();
    let cutter = rect(&mut s, 20.0, 0.0, 30.0, 100.0);
    s.execute("shapeBuilder.merge", &json!({"ids": [group.0, cutter.0], "points": [[30, 50]], "erase": true})).unwrap();
    let mut clips = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if n.clips() {
            clips.push(n.clone());
        }
    });
    assert_eq!(clips.len(), 1);
    let stroked = |paint: Paint| clips[0].children().unwrap().iter().filter(|c| c.appearance.stroke_paint() == paint).count();
    assert_eq!((stroked(shade(4)), stroked(shade(6)), members(&clips[0])), (2, 1, 3));
}

/// A merge that goes in place of a Live Paint group goes beside it, outside the group's opacity.
#[test]
fn shape_builder_leaves_out_the_opacity_of_a_replaced_live_paint_group() {
    let mut s = session();
    let a = rect(&mut s, -10.0, -10.0, 85.0, 120.0);
    paint(&mut s, a, shade(2), Paint::None);
    let from = clip(&mut s, &[a], 0.0, 60.0);
    let b = rect(&mut s, 25.0, 0.0, 100.0, 100.0);
    paint(&mut s, b, shade(3), Paint::None);
    let live = NodeId(s.execute("livePaint.make", &json!({"ids": [b.0]})).unwrap()["id"].as_u64().unwrap());
    s.edit("t", |d, _| {
        d.node_mut(from).unwrap().opacity = 0.5;
        d.node_mut(live).unwrap().opacity = 0.8;
        Ok(())
    })
    .unwrap();
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [a.0, live.0], "points": [[10, 50], [100, 50]]})).unwrap();
    let merged = node(&s, NodeId(r["merged"].as_u64().unwrap()));
    assert_eq!(merged.appearance.fill_paint(), shade(2));
    assert!((merged.opacity - 0.5).abs() < 1e-6, "{}", merged.opacity);
}

#[test]
fn shape_builder_refuses_a_merge_when_every_placement_hides_part() {
    let mut s = session();
    let a = rect(&mut s, -10.0, -10.0, 170.0, 120.0);
    paint(&mut s, a, shade(2), Paint::None);
    clip(&mut s, &[a], 0.0, 100.0);
    let b = rect(&mut s, -10.0, -10.0, 170.0, 120.0);
    paint(&mut s, b, shade(3), Paint::None);
    clip(&mut s, &[b], 50.0, 100.0);
    let revision = s.doc().unwrap().revision;
    let err = s.execute("shapeBuilder.merge", &json!({"ids": [a.0, b.0], "points": [[25, 50], [125, 50]]})).unwrap_err();
    assert!(matches!(err, EngineError::Other(message) if message == "Shape Builder: no clipping path here shows the whole merged shape"));
    assert_eq!(s.doc().unwrap().revision, revision);
}

#[test]
fn shape_builder_merges_members_inside_one_clip_group() {
    let mut s = session();
    let a = rect(&mut s, -10.0, -10.0, 85.0, 120.0);
    let b = rect(&mut s, 25.0, -10.0, 85.0, 120.0);
    paint(&mut s, a, shade(2), Paint::None);
    paint(&mut s, b, shade(3), Paint::None);
    let group = clip(&mut s, &[a, b], 0.0, 100.0);
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [a.0, b.0], "points": [[10, 50], [90, 50]]})).unwrap();
    let merged = NodeId(r["merged"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(merged), Some(group));
    assert!(near(area(node_outline(&node(&s, merged)).unwrap()), 10000.0));
}

#[test]
fn shape_builder_keeps_connector_bindings_in_the_clip_remnant() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 10.0, 10.0);
    let b = rect(&mut s, 30.0, 20.0, 10.0, 10.0);
    paint(&mut s, a, shade(2), Paint::None);
    paint(&mut s, b, shade(3), Paint::None);
    let wire = s.execute("connector.create", &json!({"start": {"object": a.0, "port": "right"}, "end": {"object": b.0, "port": "left"}})).unwrap();
    let g = clip(&mut s, &[a, b, NodeId(wire["id"].as_u64().unwrap())], 0.0, 100.0);
    let cutter = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [g.0, cutter.0], "points": [[75, 50]], "erase": true})).unwrap();
    let remnant = r["ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_u64)
        .map(|id| node(&s, NodeId(id)))
        .find(|n| is_input(&s, n))
        .expect("the remaining clip group");
    let members = remnant.children().unwrap();
    let member_with_fill = |k| members.iter().find(|n| n.appearance.fill_paint() == shade(k)).unwrap().id;
    let wire = members.iter().find_map(|n| n.extras().connector).expect("the remaining connector");
    assert_eq!(wire.start.unwrap().object, member_with_fill(2));
    assert_eq!(wire.end.unwrap().object, member_with_fill(3));
}

#[test]
fn shape_builder_erase_skips_the_edges_of_clip_group_inputs() {
    for count in [1, 33] {
        let mut s = session();
        let art = rect(&mut s, 0.0, 0.0, 140.0, 100.0);
        paint(&mut s, art, shade(2), Paint::None);
        let g = clip(&mut s, &[art], 20.0, 100.0);
        let ids: Vec<_> = std::iter::once(g.0).chain((0..count).map(|i| rect(&mut s, 200.0 + f64::from(i) * 16.0, 0.0, 10.0, 10.0).0)).collect();
        let r = s.execute("shapeBuilder.regions", &json!({"ids": ids})).unwrap();
        let edges = r["edges"].as_array().unwrap();
        assert!(!edges.is_empty() && edges.iter().all(|e| e["source"] != json!(g.0)), "{r}");
        assert!(s.execute("shapeBuilder.merge", &json!({"ids": ids, "points": [[121, 50]], "erase": true})).is_err());

        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let view = ViewInfo::default();
        s.select_tool("shapeBuilder", view).unwrap();
        let mut pointer = PointerEvent::new(PointerKind::Move, 121.0, 50.0);
        pointer.mods.alt = true;
        s.pointer(&pointer, view).unwrap();
        s.tool_poll(view, true).unwrap();
        let erase_highlight = |o: &Overlay| matches!(o, Overlay::Path { color, .. } if *color == vectorcraft_tools::builder::HIGHLIGHT_RED);
        assert!(!s.overlays(view).iter().any(erase_highlight));
        pointer.pos = craft_geom::Point::new(199.0, 5.0);
        s.pointer(&pointer, view).unwrap();
        assert!(s.overlays(view).iter().any(erase_highlight));
    }
}

/// A clip group with only stroked paths gives those paths, and so does a clipped layer; each is cut
/// to the mask. The paths of a filled clip group given on their own are cut too.
#[test]
fn other_clipped_paths_are_cut_to_the_mask() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    paint(&mut s, a, Paint::None, Paint::solid(Color::BLACK));
    let g = clip(&mut s, &[a], 0.0, 60.0);
    let r = regions(&mut s, &[g]);
    assert_eq!((r.len(), &r[0]["sources"]), (1, &json!([a.0])));
    assert!(near(total(&r), 6000.0), "{r:?}");

    let (mut s, g, _) = clipped_and_square();
    let front = node(&s, g).children().unwrap().iter().rev().find(|c| !c.is_clipping_path()).unwrap().id;
    let r = regions(&mut s, &[front]);
    assert_eq!((r.len(), &r[0]["sources"]), (1, &json!([front.0])));
    assert!(near(total(&r), 1000.0), "the strip inside the mask: {r:?}");

    let mut s = session();
    let art = strips(&mut s);
    rect(&mut s, 0.0, 0.0, 60.0, 100.0);
    s.edit("t", |d, _| {
        let layer = d.default_layer().unwrap();
        let NodeKind::Layer { clip, children, .. } = &mut d.node_mut(layer).unwrap().kind else { panic!("a layer") };
        *clip = true;
        let mut mask = (*children.pop().unwrap()).clone();
        mask.set_clipping_path(true);
        children.insert(0, std::sync::Arc::new(mask));
        Ok(())
    })
    .unwrap();
    let r = regions(&mut s, &art);
    assert_eq!(r.len(), 6, "the strips under the mask: {r:?}");
    assert!(near(total(&r), 6000.0), "{r:?}");
}

/// A clip group that holds a locked object gives nothing.
#[test]
fn a_clip_group_with_a_locked_member_is_left_alone() {
    let (mut s, g, b) = clipped_and_square();
    let locked = node(&s, g).children().unwrap().iter().find(|c| !c.is_clipping_path()).unwrap().id;
    s.execute("object.lock", &json!({"ids": [locked.0]})).unwrap();
    let before = node(&s, g);
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [g.0, b.0], "points": [[75, 50]], "erase": true})).unwrap();
    assert_eq!(node(&s, g), before);
    assert_eq!(r["ids"], json!([g.0]), "the square went whole: {r}");
}

/// Live Paint makes faces from what the clipping path shows, and gives no stroke to the edges the
/// mask makes.
#[test]
fn live_paint_make_cuts_clipped_paths_to_the_mask() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    paint(&mut s, a, shade(5), Paint::solid(Color::BLACK));
    let g = clip(&mut s, &[a], 0.0, 60.0);
    let r = s.execute("livePaint.make", &json!({"ids": [g.0]})).unwrap();
    assert_eq!(r["faces"], 1);
    let live = node(&s, NodeId(r["id"].as_u64().unwrap()));
    let face = vectorcraft_tools::builder::faces(&live)[0].clone();
    assert!(near(area(node_outline(&face).unwrap()), 6000.0), "{face:?}");
    assert_eq!(face.appearance.fill_paint(), shade(5));
    let edges = vectorcraft_tools::builder::edges(&live);
    let stroked = |x: f64| {
        let on = |p: &PathData| p.nearest(craft_geom::Point::new(x, 50.0)).is_some_and(|(.., d)| d < 0.01);
        let at = edges.iter().find(|e| node_outline(e).is_some_and(|(p, _)| on(&p)));
        at.unwrap_or_else(|| panic!("an edge at x {x}: {edges:?}")).appearance.has_drawn_stroke()
    };
    assert!(stroked(0.0), "the square's own side");
    assert!(!stroked(60.0), "the mask's side");
}

#[test]
fn live_paint_uses_the_front_most_stroke_behind_a_mask_edge() {
    let mut s = session();
    let mut ids = vec![];
    for (x, stroke) in [(0.0, shade(2)), (10.0, shade(4)), (20.0, Paint::None)] {
        let back = rect(&mut s, x, 0.0, 60.0 - x, 100.0);
        paint(&mut s, back, shade(1), stroke);
        ids.push(back.0);
    }
    let front = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    paint(&mut s, front, shade(8), shade(9));
    let g = clip(&mut s, &[front], 0.0, 60.0);
    ids.push(g.0);
    let r = s.execute("livePaint.make", &json!({"ids": ids})).unwrap();
    let live = node(&s, NodeId(r["id"].as_u64().unwrap()));
    let edges = vectorcraft_tools::builder::edges(&live);
    let stroke_at = |x| {
        let q = craft_geom::Point::new(x, 50.0);
        let edge = edges.iter().find(|e| node_outline(e).unwrap().0.nearest(q).is_some_and(|(.., d)| d < 0.01)).unwrap();
        edge.appearance.stroke_paint()
    };
    assert_eq!(stroke_at(60.0), shade(4));
    assert_eq!(stroke_at(0.0), shade(9));
}

/// The stroke of a line keeps its place in Live Paint when a mask hides both ends of the line: no
/// arrowhead at the mask, and dashes that go on from the line's own start.
#[test]
fn live_paint_make_keeps_a_clipped_stroke_in_place() {
    let mut s = session();
    let r = s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 50}, {"x": 200, "y": 50}], "closed": false})).unwrap();
    let line = NodeId(r["id"].as_u64().unwrap());
    s.edit("t", |d, _| {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        stroke.start_arrow = Some(Arrowhead::Triangle);
        stroke.dash = Some(Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false });
        d.node_mut(line).unwrap().appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
        Ok(())
    })
    .unwrap();
    let g = clip(&mut s, &[line], 50.0, 100.0);
    let r = s.execute("livePaint.make", &json!({"ids": [g.0]})).unwrap();
    let live = node(&s, NodeId(r["id"].as_u64().unwrap()));
    let edges = vectorcraft_tools::builder::edges(&live);
    assert_eq!(edges.len(), 1);
    let stroke = edges[0].appearance.stroke().expect("the line's stroke");
    assert!(stroke.start_arrow.is_none());
    assert!(near(stroke.dash.as_ref().unwrap().offset, 50.0), "{:?}", stroke.dash);
}

/// A clip group with only type in it gives a merged path the paint asked for, without the type.
#[test]
fn a_fill_replaces_clipped_type() {
    let mut s = session();
    let t = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Label"})).unwrap();
    let g = clip(&mut s, &[NodeId(t["id"].as_u64().unwrap())], 0.0, 100.0);
    // Without a fill, a merge past the group has no look to take, and changes nothing.
    let b = rect(&mut s, 50.0, 0.0, 100.0, 100.0);
    let revision = s.doc().unwrap().revision;
    assert!(s.execute("shapeBuilder.merge", &json!({"ids": [b.0, g.0], "points": [[25, 90], [125, 90]]})).is_err());
    assert_eq!(s.doc().unwrap().revision, revision);
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [g.0], "points": [[50, 90]], "fill": "#00ff00"})).unwrap();
    let merged = node(&s, NodeId(r["merged"].as_u64().unwrap()));
    assert!(near(area(node_outline(&merged).expect("a path")), 10000.0));
    assert_eq!(merged.appearance.fill_paint(), Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
}

/// Select enough paths to build the region map and compute merges on another thread.
fn large_builder_selection() -> (Session, ViewInfo) {
    let mut s = session();
    let ids: Vec<u64> = (0..40).map(|k| rect(&mut s, f64::from(k) * 10.0, 0.0, 20.0, 20.0).0).collect();
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
    let v = ViewInfo::default();
    s.select_tool("shapeBuilder", v).unwrap();
    (s, v)
}

fn builder_pointer(s: &mut Session, v: ViewInfo, kind: PointerKind, x: f64) {
    s.pointer(&PointerEvent::new(kind, x, 10.0), v).unwrap();
}

fn builder_click(s: &mut Session, v: ViewInfo, x: f64) {
    builder_pointer(s, v, PointerKind::Down, x);
    builder_pointer(s, v, PointerKind::Up, x);
}

/// Escape cancels a pending merge and the clicks waiting for it.
#[test]
fn escape_cancels_a_shape_builder_merge() {
    let (mut s, v) = large_builder_selection();
    s.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 10.0), v).unwrap();
    s.tool_poll(v, true).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    builder_click(&mut s, v, 15.0);
    builder_click(&mut s, v, 55.0);
    assert!(s.tool_editing() && s.tool_claims_key(ToolKey::Escape, v));
    let from = s.input_count();
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    assert_eq!(s.input_count(), from + 1, "the key counts as input");
    assert!(s.input_applied(from, from + 1));
    assert!(!s.tool_editing());
    s.tool_poll(v, true).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "nothing merged");
    assert!(!s.tool_claims_key(ToolKey::Escape, v));
    builder_click(&mut s, v, 15.0);
    s.tool_poll(v, true).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "the next click merges");
}

#[test]
fn escape_cancels_a_held_press_queued_during_a_merge() {
    let (mut s, v) = large_builder_selection();
    builder_pointer(&mut s, v, PointerKind::Move, 15.0);
    s.tool_poll(v, true).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    builder_click(&mut s, v, 15.0);
    assert!(s.tool_editing());
    builder_pointer(&mut s, v, PointerKind::Down, 55.0);
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    builder_pointer(&mut s, v, PointerKind::Up, 55.0);
    s.tool_poll(v, true).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "the first merge is applied");
    s.tool_poll(v, true).unwrap();
    s.finish_tool_edit().unwrap();
    assert!(!s.tool_editing());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "the queued press changes nothing");
}

#[test]
fn escape_cancels_a_released_gesture_waiting_for_its_first_map() {
    let (mut s, v) = large_builder_selection();
    let revision = s.doc().unwrap().revision;
    let undo = s.doc().unwrap().history.undo.len();
    builder_click(&mut s, v, 15.0);
    assert!(s.tool_editing() && s.tool_waiting());
    assert_eq!(s.doc().unwrap().revision, revision);
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    assert!(!s.tool_editing());
    s.tool_poll(v, true).unwrap();
    assert_eq!(s.doc().unwrap().revision, revision, "the released gesture is dropped");
    builder_click(&mut s, v, 15.0);
    s.tool_poll(v, true).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "the next click merges");
}
