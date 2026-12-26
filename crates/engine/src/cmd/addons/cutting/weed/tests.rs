//! Tests for `addon.cutting.weed`: a weed box around the selected art and weeding lines across it
//! that stop at the art's outlines.

use std::sync::Arc;

use craft_geom::{BezPath, PathData, Point, Rect, Shape, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::{Appearance, Node, NodeKind};

use super::super::super::super::pathops::text_outline;
use crate::*;

include!("../../../../tests/support/cmd/addons/cutting/weed/tests.rs");

#[test]
fn type_is_measured_by_its_glyph_outlines() {
    let mut s = session();
    let t = id_of(&s.execute("text.create", &json!({"x": 100, "y": 200, "text": "OHO", "size": 72})).unwrap());
    let glyphs = match &node(&s, t).kind {
        NodeKind::Text(t) => text_outline(t),
        _ => panic!("not type"),
    };
    let ink = glyphs.bounds().unwrap();
    let (_, g) = weed(&mut s, json!({"margin": 10, "count": 3, "direction": "horizontal"}));
    let b = weed_box(&g).unwrap();
    for (got, want) in [(b.x0, ink.x0 - 10.0), (b.y0, ink.y0 - 10.0), (b.x1, ink.x1 + 10.0), (b.y1, ink.y1 + 10.0)] {
        assert!((got - want).abs() < 0.05, "the box is 10 pt around the glyphs: {b:?} vs {ink:?}");
    }
    // No piece of line runs over a glyph: each piece's middle is outside the ink.
    let shape = glyphs.to_bezpath();
    let pieces = lines(&g);
    assert!(pieces.len() > 3, "the letters break the lines: {pieces:?}");
    for ((x0, y0), (x1, y1)) in pieces {
        let mid = Point::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        assert_eq!(shape.winding(mid), 0, "{mid:?} is outside the glyphs");
    }
}

#[test]
fn art_selected_inside_a_clip_group_is_measured_by_what_shows() {
    // The rectangle runs far outside the clipping path; selected on its own, it still shows only
    // inside it.
    let mut s = session();
    let clip = shapes::rectangle(Rect::new(100.0, 100.0, 150.0, 140.0));
    let g = clip_group(&mut s, clip, shapes::rectangle(Rect::new(120.0, 0.0, 220.0, 300.0)));
    let art = node(&s, g).children().unwrap()[1].id;
    select(&mut s, &[art]);
    let (_, w) = weed(&mut s, json!({"margin": 10, "direction": "horizontal"}));
    assert_eq!(weed_box(&w), Some(Rect::new(110.0, 90.0, 160.0, 150.0)));
    assert_eq!(lines(&w), [((110.0, 120.0), (120.0, 120.0)), ((150.0, 120.0), (160.0, 120.0))]);
    // The clipping path selected on its own is measured by the art it shows.
    let clip_path = node(&s, g).children().unwrap()[0].id;
    select(&mut s, &[clip_path]);
    let (_, w) = weed(&mut s, json!({"margin": 10, "direction": "horizontal"}));
    assert_eq!(weed_box(&w), Some(Rect::new(110.0, 90.0, 160.0, 150.0)));
    // With the art selected too, or the group, the group is measured once.
    let d = &s.doc().unwrap().doc;
    let outline = |ids: &[NodeId]| super::geometry::Reader::new(d).read_ids(ids).unwrap().unwrap().outline().unwrap().len();
    assert_eq!(outline(&[clip_path, art]), outline(&[g]));
    assert_eq!(outline(&[g, art, g]), outline(&[g]));
}

#[test]
fn art_in_a_hidden_group_is_not_measured() {
    // Selected art in a hidden group with more outline points than the limit doesn't count toward
    // it.
    let mut s = session();
    let shown = rect(&mut s, 300.0, 300.0, 20.0, 20.0);
    let mut p = BezPath::new();
    p.move_to((100.0, 100.0));
    for i in 1..=super::geometry::MAX_POINTS as u32 {
        p.line_to((100.0 + f64::from(i) * 0.001, if i % 2 == 0 { 100.0 } else { 101.0 }));
    }
    let dense = insert(&mut s, |id| Node::path(id, PathData::from_bezpath(&p), Appearance::default()));
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.edit("hide", |d, _| {
        if let Some(n) = d.node_mut(g) {
            n.visible = false;
        }
        Ok(())
    })
    .unwrap();
    select(&mut s, &[dense, shown]);
    let (_, w) = weed(&mut s, json!({"margin": 10}));
    assert_eq!(weed_box(&w), Some(Rect::new(290.0, 290.0, 330.0, 330.0)));
}

/// Each weeding line's stretches inside the art, found from the crossings indexed once for all the
/// lines, match those found by measuring the whole art along that line.
#[test]
fn indexed_crossings_find_the_same_stretches() {
    let mut s = session();
    let mut ids = vec![];
    let outer = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let inner = rect(&mut s, 130.0, 130.0, 40.0, 40.0);
    select(&mut s, &[outer, inner]);
    ids.push(id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap()));
    let big = rect(&mut s, 220.0, 50.0, 200.0, 200.0);
    let window = id_of(&s.execute("shape.ellipse", &json!({"x": 260, "y": 80, "width": 90, "height": 120})).unwrap());
    select(&mut s, &[big, window]);
    ids.push(id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap()));
    ids.push(id_of(&s.execute("text.create", &json!({"x": 100, "y": 320, "text": "WEED 8", "size": 60})).unwrap()));
    ids.push(line(&mut s, &[(90.0, 40.0), (450.0, 380.0)]));
    let a = rect(&mut s, 300.0, 300.0, 30.0, 30.0);
    let b = id_of(&s.execute("shape.ellipse", &json!({"x": 320, "y": 310, "width": 60, "height": 40})).unwrap());
    select(&mut s, &[a, b]);
    ids.push(id_of(&s.execute("object.group", &json!({})).unwrap()));
    let d = &s.doc().unwrap().doc;
    let nodes: Vec<&Node> = ids.iter().filter_map(|id| d.node(*id)).collect();
    let region = super::geometry::Reader::new(d).read(&nodes).unwrap().unwrap();
    let (layout, _) = super::geometry::Layout::of(&region);
    let count = 97;
    for vertical in [false, true] {
        let (v0, v1) = (30.0, 400.0);
        let step = (v1 - v0) / (count as f64 + 1.0);
        let crossed = super::geometry::crossings(&region, vertical, v0, step, count).unwrap();
        assert_eq!(crossed.len(), count);
        let mut hit = 0;
        for (k, line) in crossed.iter().enumerate() {
            let c = v0 + step * (k as f64 + 1.0);
            let want = region.spans(vertical, c);
            hit += usize::from(!want.is_empty());
            assert_eq!(region.spans_on(&layout, line, 0), want, "line {k}, vertical {vertical}");
        }
        assert!(hit > count / 2, "most lines cross the art ({hit})");
    }
}

/// An outline that lies on a weeding line stops it even when the line's position rounds just past
/// the outline's: the one line across 0.1 to 0.5 lies at 0.1 + 0.2, which is 0.30000000000000004,
/// and (0.30000000000000004 - 0.1) / 0.2 is 1.0000000000000002.
#[test]
fn an_outline_on_a_rounded_line_position_stops_the_line() {
    let doc = vectorcraft_doc::Document::new(800.0, 600.0);
    let c = 0.1 + 0.2;
    let mut p = BezPath::new();
    p.move_to((20.0, c));
    p.line_to((80.0, c));
    let n = Node::path(NodeId(1), PathData::from_bezpath(&p), Appearance::default());
    let region = super::geometry::Reader::new(&doc).read(&[&n]).unwrap().unwrap();
    let outline = region.outline().unwrap();
    let counts = super::geometry::Counts { horizontal: 1, vertical: 0 };
    let pieces = super::geometry::lines(&region, &outline, Rect::new(0.0, 0.1, 100.0, 0.5), counts, 0.0, 100).unwrap();
    assert_eq!(pieces, [(Point::new(0.0, c), Point::new(20.0, c)), (Point::new(80.0, c), Point::new(100.0, c))]);
}

#[test]
fn art_nested_too_deep_is_refused() {
    // A rectangle inside `levels` groups, each holding the next. A document keeps none this deep,
    // but the art symbol instances and live objects draw nests further.
    let doc = vectorcraft_doc::Document::new(800.0, 600.0);
    let nested = |levels: usize| {
        let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(100.0, 100.0, 150.0, 140.0)), Appearance::default());
        for i in 0..levels {
            n = Node::group(NodeId(i as u64 + 2), vec![Arc::new(n)]);
        }
        n
    };
    let read = |n: &Node| super::geometry::Reader::new(&doc).read(&[n]);
    assert!(read(&nested(super::geometry::MAX_DEPTH)).unwrap().is_some());
    let e = read(&nested(super::geometry::MAX_DEPTH + 1)).unwrap_err();
    assert!(e.contains("nested more than"), "{e}");
}

/// Adds one path of `count` open vertical subpaths 2 pt apart, from (100, 100) down to y = 200.
fn bars(s: &mut Session, count: u32) -> NodeId {
    let mut p = BezPath::new();
    for i in 0..count {
        let x = 100.0 + f64::from(i) * 2.0;
        p.move_to((x, 100.0));
        p.line_to((x, 200.0));
    }
    insert(s, |id| Node::path(id, PathData::from_bezpath(&p), Appearance::default()))
}

#[test]
fn more_than_the_most_pieces_of_line_is_refused() {
    // 1,000 lines each cut into 100 pieces by 101 bars: as many as one run adds.
    let mut s = session();
    bars(&mut s, 101);
    let r = s.execute("addon.cutting.weed", &json!({"margin": 0, "count": 1000, "direction": "horizontal"})).unwrap();
    assert_eq!(r["lines"], json!(super::MAX_PIECES));
    // One bar more makes 1,000 pieces more.
    let mut s = session();
    bars(&mut s, 102);
    let n = s.doc().unwrap().doc.node_count();
    let e = s.execute("addon.cutting.weed", &json!({"margin": 0, "count": 1000, "direction": "horizontal"})).unwrap_err();
    assert!(e.to_string().contains("more than 100000 pieces"), "{e}");
    assert_eq!(s.doc().unwrap().doc.node_count(), n);
}

#[test]
fn art_with_more_than_the_most_outline_points_is_refused() {
    // An open zigzag of `points` points: one subpath, measured by its points.
    let zigzag = |s: &mut Session, points: u32| {
        let mut p = BezPath::new();
        p.move_to((100.0, 100.0));
        for i in 1..points {
            p.line_to((100.0 + f64::from(i) * 0.001, if i % 2 == 0 { 100.0 } else { 101.0 }));
        }
        insert(s, |id| Node::path(id, PathData::from_bezpath(&p), Appearance::default()));
    };
    let mut s = session();
    zigzag(&mut s, super::geometry::MAX_POINTS as u32);
    s.execute("addon.cutting.weed", &json!({"count": 0})).unwrap();
    let mut s = session();
    zigzag(&mut s, super::geometry::MAX_POINTS as u32 + 1);
    let e = s.execute("addon.cutting.weed", &json!({"count": 0})).unwrap_err();
    assert!(e.to_string().contains("too many outline points"), "{e}");
}
