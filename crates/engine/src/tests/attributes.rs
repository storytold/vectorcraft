//! Window → Attributes (`attributes.set`, `attributes.info`, `path.setFillRule`, `path.reverse`,
//! and `select.byNote`, which selects objects by their note),
//! the links SVG export writes for objects with a URL, and what objects keep for other software
//! (their `data-*` attributes and their attributes in other applications' namespaces).

use craft_geom::{Affine, FillRule};
use serde_json::{Value, json};
use vectorcraft_doc::{ImageMap, NodeKind};
use vectorcraft_render::{RenderOptions, Renderer};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap())
}

fn info(s: &mut Session, p: Value) -> Value {
    run(s, "attributes.info", p)
}

#[test]
fn each_attribute_sets_reads_back_and_undoes_in_one_step() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let i = info(&mut s, json!({}));
    assert_eq!((i["overprintFill"].clone(), i["showCenter"].clone(), i["imageMap"].clone()), (json!(false), json!(true), json!("none")));
    assert_eq!((i["url"].clone(), i["note"].clone(), i["fillRule"].clone()), (json!(""), json!(""), json!("nonZero")));
    let changed = run(
        &mut s,
        "attributes.set",
        json!({"overprintFill": true, "overprintStroke": true, "showCenter": false, "imageMap": "Rectangle", "url": " https://example.com ", "note": "hello"}),
    );
    assert_eq!(changed["changed"], 1);
    let i = info(&mut s, json!({}));
    for (k, v) in [
        ("overprintFill", json!(true)),
        ("overprintStroke", json!(true)),
        ("showCenter", json!(false)),
        ("imageMap", json!("rectangle")),
        ("url", json!("https://example.com")),
        ("note", json!("hello")),
        ("recentUrls", json!(["https://example.com"])),
    ] {
        assert_eq!(i[k], v, "{k}");
    }
    let n = s.doc().unwrap().doc.node(a).unwrap().clone();
    let at = n.extras().attrs.as_deref().unwrap();
    assert_eq!((at.show_center, at.image_map, n.url()), (Some(false), ImageMap::Rectangle, Some("https://example.com")));
    assert!(!n.shows_center());
    // One undo step takes everything back, and the attributes go away entirely.
    run(&mut s, "edit.undo", json!({}));
    let n = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert!(n.extras().attrs.is_none() && !n.has_overprint());
    // Nothing to change: no undo step; bad values are refused.
    let before = s.doc().unwrap().revision;
    assert_eq!(run(&mut s, "attributes.set", json!({"showCenter": true}))["changed"], 0);
    assert_eq!(s.doc().unwrap().revision, before);
    assert!(s.execute("attributes.set", &json!({"imageMap": "circle"})).is_err());
    assert!(s.execute("attributes.set", &json!({})).is_err());
    // Clearing the URL and note drops the attributes.
    run(&mut s, "attributes.set", json!({"url": "u", "note": "n"}));
    run(&mut s, "attributes.set", json!({"url": "", "note": ""}));
    assert!(s.doc().unwrap().doc.node(a).unwrap().extras().attrs.is_none());
}

#[test]
fn values_that_differ_read_null_and_recent_urls_keep_the_newest_first() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    let b = rect(&mut s, 50.0);
    run(&mut s, "attributes.set", json!({"ids": [a.0], "url": "https://a.example", "note": "a"}));
    run(&mut s, "attributes.set", json!({"ids": [b.0], "url": "https://b.example"}));
    run(&mut s, "attributes.set", json!({"ids": [a.0], "url": "https://a.example"}));
    let i = info(&mut s, json!({"ids": [a.0, b.0]}));
    assert_eq!((i["url"].clone(), i["note"].clone(), i["imageMap"].clone()), (Value::Null, Value::Null, json!("none")));
    assert_eq!(i["recentUrls"], json!(["https://a.example", "https://b.example"]));
    // A pen path doesn't show its centre by default; a rectangle does.
    let p = NodeId(run(&mut s, "path.create", json!({"anchors": [{"x": 0, "y": 0}, {"x": 10, "y": 10}]}))["id"].as_u64().unwrap());
    assert_eq!(info(&mut s, json!({"ids": [p.0]}))["showCenter"], false);
    assert_eq!(info(&mut s, json!({"ids": [p.0, a.0]}))["showCenter"], Value::Null);
}

/// The recent URLs keep the 30 newest distinct URLs, the most the panel's URL menu can list, and
/// a URL given again moves to the front without taking a second place.
#[test]
fn recent_urls_keep_the_thirty_newest() {
    let mut s = session();
    rect(&mut s, 0.0);
    for i in 0..35 {
        run(&mut s, "attributes.set", json!({"url": format!("https://example.com/{i}")}));
    }
    let want: Vec<String> = (5..35).rev().map(|i| format!("https://example.com/{i}")).collect();
    assert_eq!(info(&mut s, json!({}))["recentUrls"], json!(want));
    run(&mut s, "attributes.set", json!({"url": "https://example.com/20"}));
    let urls = info(&mut s, json!({}))["recentUrls"].as_array().unwrap().clone();
    assert_eq!((urls.len(), urls[0].as_str(), urls[1].as_str()), (30, Some("https://example.com/20"), Some("https://example.com/34")));
    assert_eq!(urls.iter().filter(|u| *u == "https://example.com/20").count(), 1);
}

/// A five-pointed star drawn as one self-intersecting path (its centre is wound twice).
fn star(s: &mut Session) -> NodeId {
    let (c, r) = (50.0f64, 45.0f64);
    let anchors: Vec<Value> = (0..5)
        .map(|i| {
            let a = (-90.0 + 144.0 * i as f64).to_radians();
            json!({"x": c + r * a.cos(), "y": c + r * a.sin()})
        })
        .collect();
    let id = NodeId(run(s, "path.create", json!({"anchors": anchors, "closed": true}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"ids": [id.0], "color": "#ff0000"}));
    run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    id
}

fn red_at_centre(s: &Session) -> bool {
    let doc = s.doc().unwrap().doc.clone();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let p = Renderer::new().render(&doc, 100, 100, Affine::IDENTITY, &opts).pixel(50, 52);
    p[0] > 200 && p[1] < 80
}

#[test]
fn an_even_odd_star_has_a_hollow_centre() {
    let mut s = session();
    let id = star(&mut s);
    assert!(red_at_centre(&s), "non-zero fills the centre");
    assert_eq!(run(&mut s, "path.setFillRule", json!({"rule": "evenOdd"}))["changed"], 1);
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Path { rule: FillRule::EvenOdd, .. }));
    assert_eq!(info(&mut s, json!({}))["fillRule"], "evenOdd");
    assert!(!red_at_centre(&s), "even-odd leaves it empty");
    assert_eq!(run(&mut s, "path.setFillRule", json!({"rule": "evenOdd"}))["changed"], 0);
    run(&mut s, "edit.undo", json!({}));
    assert!(red_at_centre(&s));
    assert!(s.execute("path.setFillRule", &json!({"rule": "odd"})).is_err());
}

#[test]
fn fill_rule_reaches_compound_paths_and_the_paths_in_groups() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    let b = rect(&mut s, 50.0);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.compoundPath.make", json!({}));
    let compound = s.doc().unwrap().selection.objects[0];
    let d = rect(&mut s, 0.0);
    run(&mut s, "select.set", json!({"ids": [compound.0, d.0]}));
    run(&mut s, "object.group", json!({}));
    assert_eq!(run(&mut s, "path.setFillRule", json!({"rule": "evenOdd"}))["changed"], 2, "the compound path and the rectangle");
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.node(compound).unwrap().kind, NodeKind::Compound { rule: FillRule::EvenOdd, .. }));
    assert!(matches!(doc.node(d).unwrap().kind, NodeKind::Path { rule: FillRule::EvenOdd, .. }));
}

#[test]
fn reverse_path_direction_on_and_off_set_the_winding() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let ccw = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().subpaths[0].signed_area() < 0.0;
    let start = ccw(&s);
    assert_eq!(info(&mut s, json!({}))["reversed"], start);
    // Off / On set it; asking again changes nothing.
    assert_eq!(run(&mut s, "path.reverse", json!({"reversed": !start}))["changed"], 1);
    assert_eq!(ccw(&s), !start);
    assert_eq!(info(&mut s, json!({}))["reversed"], !start);
    assert_eq!(run(&mut s, "path.reverse", json!({"reversed": !start}))["changed"], 0);
    // Without `reversed` it flips.
    run(&mut s, "path.reverse", json!({}));
    assert_eq!(ccw(&s), start);
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("path.reverse", &json!({})).is_err(), "nothing to reverse");
}

#[test]
fn reverse_path_direction_leaves_a_live_shape_it_does_not_turn_live() {
    let mut s = session();
    let live = rect(&mut s, 10.0);
    let ccw = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].signed_area() < 0.0;
    let start = ccw(&s, live);
    // A plain path running the other way, so that only it turns.
    let d = if start { "M0 60 L40 60 L40 90 Z" } else { "M0 60 L40 90 L40 60 Z" };
    let plain = NodeId(run(&mut s, "path.create", json!({"d": d}))["id"].as_u64().unwrap());
    assert_ne!(ccw(&s, plain), start);
    assert_eq!(run(&mut s, "path.reverse", json!({"ids": [live.0, plain.0], "reversed": start}))["changed"], 1);
    assert_eq!(ccw(&s, plain), start, "the plain path turned");
    assert!(s.doc().unwrap().doc.node(live).unwrap().live_shape().is_some(), "the rectangle, already running that way, stays a live rectangle");
}

/// Points of what is direct-selected on one path, rounded to whole points.
#[derive(Debug, PartialEq)]
struct Picked {
    /// The selected anchors' points, sorted.
    anchors: Vec<(i64, i64)>,
    /// The end points of the selected segments, each pair and the list sorted.
    segments: Vec<[(i64, i64); 2]>,
    /// The key anchor's point, when the key anchor is on the path.
    key: Option<(i64, i64)>,
}

/// What is direct-selected on path `id`, as points.
fn picked_points(s: &Session, id: NodeId) -> Picked {
    let st = s.doc().unwrap();
    let sp = &st.doc.node(id).unwrap().path_data().unwrap().subpaths;
    let at = |(si, ai): (usize, usize)| {
        let p = sp[si].anchors[ai].p;
        (p.x.round() as i64, p.y.round() as i64)
    };
    let mut anchors: Vec<_> = st.selection.anchors.get(&id).into_iter().flatten().map(|r| at(*r)).collect();
    anchors.sort_unstable();
    let mut segments: Vec<_> = st
        .selection
        .segments
        .get(&id)
        .into_iter()
        .flatten()
        .map(|&(si, j)| {
            let mut ends = [at((si, j)), at((si, (j + 1) % sp[si].anchors.len()))];
            ends.sort_unstable();
            ends
        })
        .collect();
    segments.sort_unstable();
    let key = st.selection.key_anchor.filter(|(k, _)| *k == id).map(|(_, r)| at(r));
    Picked { anchors, segments, key }
}

#[test]
fn reverse_path_direction_keeps_the_same_anchors_and_segments_direct_selected() {
    let mut s = session();
    let path = |s: &mut Session, anchors: Value, closed: bool| {
        NodeId(run(s, "path.create", json!({"anchors": anchors, "closed": closed}))["id"].as_u64().unwrap())
    };
    let open = path(&mut s, json!([{"x": 0, "y": 50}, {"x": 40, "y": 50}, {"x": 100, "y": 50}]), false);
    let closed = path(&mut s, json!([{"x": 10, "y": 10}, {"x": 90, "y": 10}, {"x": 90, "y": 90}, {"x": 10, "y": 90}]), true);
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": open.0, "anchors": [[0, 0]]}, {"id": closed.0, "anchors": [[0, 1], [0, 2]]}]}));
    run(&mut s, "select.key", json!({"id": closed.0, "anchor": [0, 1]}));
    let before = [picked_points(&s, open), picked_points(&s, closed)];
    assert_eq!(before[0].anchors, [(0, 50)]);
    assert_eq!((before[1].anchors.clone(), before[1].key), (vec![(90, 10), (90, 90)], Some((90, 10))));
    assert_eq!(run(&mut s, "path.reverse", json!({}))["changed"], 2);
    let first = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    assert_eq!((first(&s, open).x, first(&s, closed).y), (100.0, 90.0), "both paths turned");
    assert_eq!([picked_points(&s, open), picked_points(&s, closed)], before, "the same points stay direct-selected after Reverse Path Direction");
    // Undo turns the paths back with the selection they had.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(first(&s, open).x, 0.0);
    assert_eq!([picked_points(&s, open), picked_points(&s, closed)], before, "undo");

    // Selected segments, the closing segment of a closed path included, stay the same segments.
    run(&mut s, "select.segments", json!({"id": closed.0, "segments": [[0, 0], [0, 3]], "mode": "set"}));
    run(&mut s, "select.segments", json!({"id": open.0, "segments": [[0, 0]], "mode": "add"}));
    let before = [picked_points(&s, open), picked_points(&s, closed)];
    assert_eq!(before[0].segments, [[(0, 50), (40, 50)]]);
    assert_eq!(before[1].segments, [[(10, 10), (10, 90)], [(10, 10), (90, 10)]]);
    assert_eq!(run(&mut s, "path.reverse", json!({}))["changed"], 2);
    assert_eq!([picked_points(&s, open), picked_points(&s, closed)], before, "the same segments stay selected after Reverse Path Direction");
}

#[test]
fn reverse_path_direction_of_one_subpath_leaves_the_others_selection_as_it_is() {
    let mut s = session();
    let id = NodeId(run(&mut s, "path.create", json!({"d": "M0 0 L40 0 L100 0 M0 200 L40 200 L100 200"}))["id"].as_u64().unwrap());
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": id.0, "anchors": [[0, 0], [1, 0]]}]}));
    run(&mut s, "select.key", json!({"id": id.0, "anchor": [0, 0]}));
    let before = picked_points(&s, id);
    assert_eq!((before.anchors.clone(), before.key), (vec![(0, 0), (0, 200)], Some((0, 0))));
    assert_eq!(run(&mut s, "path.reverse", json!({"subpath": 1}))["changed"], 1);
    let first = |s: &Session, si: usize| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[si].anchors[0].p;
    assert_eq!((first(&s, 0).x, first(&s, 1).x), (0.0, 100.0), "only the second subpath turned");
    assert_eq!(picked_points(&s, id), before, "the same points stay direct-selected on both subpaths");
}

#[test]
fn add_anchor_point_keeps_the_key_anchor_on_its_point() {
    let mut s = session();
    let anchors = json!([{"x": 10, "y": 10}, {"x": 90, "y": 10}, {"x": 90, "y": 90}, {"x": 10, "y": 90}]);
    let id = NodeId(run(&mut s, "path.create", json!({"anchors": anchors, "closed": true}))["id"].as_u64().unwrap());
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": id.0, "anchors": [[0, 1], [0, 2]]}]}));
    run(&mut s, "select.key", json!({"id": id.0, "anchor": [0, 2]}));
    let before = picked_points(&s, id);
    assert_eq!((before.anchors.clone(), before.key), (vec![(90, 10), (90, 90)], Some((90, 90))));
    run(&mut s, "path.insertAnchor", json!({"id": id.0, "segment": 0}));
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len(), 5);
    assert_eq!(picked_points(&s, id), before, "the key anchor and the selected anchors stay on their points after Add Anchor Point");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(picked_points(&s, id), before, "undo");
}

#[test]
fn reverse_path_direction_turns_the_width_profile_and_pen_records_with_the_path() {
    use vectorcraft_doc::{AngleProfile, PressureProfile, WidthProfile};
    let mut s = session();
    let open =
        NodeId(run(&mut s, "path.create", json!({"anchors": [{"x": 0, "y": 50}, {"x": 40, "y": 50}, {"x": 100, "y": 50}]}))["id"].as_u64().unwrap());
    let closed = rect(&mut s, 10.0);
    let profile = WidthProfile { points: vec![(0.0, 0.2, 0.6), (0.3, 1.0, 0.4), (1.0, 0.5, 0.9)] };
    let pressure = PressureProfile { points: vec![(0.0, 0.1), (0.25, 0.9), (1.0, 0.4)] };
    let bearing = AngleProfile { points: vec![(0.0, 10.0), (0.6, 80.0), (1.0, 170.0)] };
    s.edit("set", |d, _| {
        for id in [open, closed] {
            let st = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
            st.profile = Some(profile.clone());
            st.pressure = Some(pressure.clone());
            st.tilt = Some(pressure.clone());
            st.bearing = Some(bearing.clone());
            st.rotation = Some(bearing.clone());
        }
        Ok(())
    })
    .unwrap();
    // (anchor point, its fraction of the path's length) for each anchor.
    let along = |s: &Session, id: NodeId| {
        let sp = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].clone();
        let pos = sp.anchor_arc_positions();
        let total = *pos.last().unwrap();
        sp.anchors.iter().zip(pos).map(|(a, at)| (a.p, at / total)).collect::<Vec<_>>()
    };
    let before = [along(&s, open), along(&s, closed)];
    run(&mut s, "select.set", json!({"ids": [open.0, closed.0]}));
    assert_eq!(run(&mut s, "path.reverse", json!({}))["changed"], 2);
    for ((id, before), closed) in [open, closed].into_iter().zip(before).zip([false, true]) {
        let after = along(&s, id);
        let st = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().clone();
        // Each anchor keeps the widths it had (its sides swapped, as the path runs the other way)
        // and what the pen recorded there. (A closed path's start is where its profile steps.) A
        // closed path now starts part way along a span of the width profile, which is resampled
        // there, so its smooth curve moves a little.
        let near = if closed { 0.02 } else { 1e-6 };
        for (p, t) in before.iter().filter(|(_, t)| !closed || *t > 0.0) {
            let u = after.iter().find(|(q, _)| q.distance(*p) < 1e-9).unwrap().1;
            let (l, r) = profile.at(*t);
            let (l2, r2) = st.profile.as_ref().unwrap().at(u);
            assert!((l - r2).abs() < near && (r - l2).abs() < near, "{id:?} at {p:?}: {:?} then {:?}", (l, r), (l2, r2));
            for got in [&st.pressure, &st.tilt] {
                assert!((pressure.at(*t) - got.as_ref().unwrap().at(u)).abs() < 1e-6, "{id:?} pressure at {p:?}");
            }
            for got in [&st.bearing, &st.rotation] {
                assert!((bearing.at(*t) - got.as_ref().unwrap().at(u)).abs() < 1e-6, "{id:?} bearing at {p:?}");
            }
        }
    }
}

#[test]
fn reverse_path_direction_turns_a_compound_paths_own_width_profile_and_pen_records() {
    use vectorcraft_doc::{AngleProfile, PressureProfile, WidthProfile};
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 50.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.compoundPath.make", json!({}));
    let compound = s.doc().unwrap().selection.objects[0];
    // A lone rectangle of the same shape, whose strokes Reverse Path Direction already turns.
    let lone = rect(&mut s, 0.0);
    let profile = WidthProfile { points: vec![(0.0, 0.2, 0.6), (0.3, 1.0, 0.4), (1.0, 0.5, 0.9)] };
    let pressure = PressureProfile { points: vec![(0.0, 0.1), (0.25, 0.9), (1.0, 0.4)] };
    let bearing = AngleProfile { points: vec![(0.0, 10.0), (0.6, 80.0), (1.0, 170.0)] };
    s.edit("set", |d, _| {
        for id in [compound, lone] {
            let st = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
            st.profile = Some(profile.clone());
            st.pressure = Some(pressure.clone());
            st.bearing = Some(bearing.clone());
        }
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": [compound.0, lone.0]}));
    assert_eq!(run(&mut s, "path.reverse", json!({}))["changed"], 3);
    let stroke = |id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().clone();
    let (got, want) = (stroke(compound), stroke(lone));
    assert_ne!(want.profile.as_ref(), Some(&profile), "the lone rectangle's profile turned");
    assert_eq!(got.profile, want.profile, "both members turned alike, so the compound path's profile turns as the rectangle's does");
    assert_eq!(got.pressure, want.pressure);
    assert_eq!(got.bearing, want.bearing);
}

#[test]
fn attributes_survive_a_native_round_trip() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "attributes.set", json!({"showCenter": false, "imageMap": "polygon", "url": "https://example.com/x", "note": "keep"}));
    let doc = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.node(a).unwrap().extras().attrs, doc.node(a).unwrap().extras().attrs);
    assert!(back.node(a).unwrap().extras().attrs.is_some());
}

#[test]
fn svg_export_links_objects_and_import_reads_the_links_back() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    rect(&mut s, 50.0);
    run(&mut s, "attributes.set", json!({"ids": [a.0], "url": "https://example.com/?a=1&b=2"}));
    let svg = vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    assert_eq!(svg.matches("<a ").count(), 1, "{svg}");
    assert!(svg.contains("xlink:href=\"https://example.com/?a=1&amp;b=2\""), "{svg}");
    let back = vectorcraft_svg::import(&svg).unwrap();
    let mut urls = vec![];
    back.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            urls.push(n.url().map(str::to_string));
        }
    });
    assert_eq!(urls, [Some("https://example.com/?a=1&b=2".to_string()), None], "the link wraps the path alone");
}

/// #522: an object's own data (SVG `data-*` attributes) is set with `object.setProps {data}`,
/// undone in one step, written to SVG and kept by the native format.
#[test]
fn object_data_is_set_saved_and_written_to_svg() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let data = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().extras().attrs.as_deref().map(|x| x.data.clone()).unwrap_or_default();
    let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
    run(&mut s, "object.setProps", json!({"data": {"pivot": "60,100", "z": 3}}));
    assert_eq!(data(&s), [pair("pivot", "60,100"), pair("z", "3")], "values are text");
    run(&mut s, "object.setProps", json!({"data": {"data-pivot": "1,2", "z": null}}));
    assert_eq!(data(&s), [pair("pivot", "1,2")], "a data- prefix is optional; null removes a key");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(data(&s).len(), 2, "one step");
    for bad in [json!({"data": {"vc-x": "1"}}), json!({"data": {"name": "x"}}), json!({"data": {"a b": "1"}}), json!({"data": "pivot"})] {
        assert!(s.execute("object.setProps", &bad).is_err(), "{bad}");
    }
    let svg = run(&mut s, "document.serialize", json!({"format": "svg"}))["text"].as_str().unwrap().to_string();
    assert!(svg.contains("data-pivot=\"60,100\" data-z=\"3\""), "{svg}");
    let native = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let back = vectorcraft_format::load(&native).unwrap();
    assert_eq!(back.node(a).unwrap().extras().attrs, s.doc().unwrap().doc.node(a).unwrap().extras().attrs);
}

/// The selected objects after `select.byNote` with `p`, or its error.
fn by_note(s: &mut Session, p: Value) -> std::result::Result<Vec<u64>, String> {
    s.execute("select.byNote", &p).map_err(|e| e.to_string())?;
    Ok(s.doc().unwrap().selection.objects.iter().map(|id| id.0).collect())
}

fn note(s: &mut Session, id: NodeId, note: &str) {
    run(s, "attributes.set", json!({"ids": [id.0], "note": note}));
}

/// Select by Note finds a note anywhere and in any letter case by default, replaces the selection
/// with every object it finds, in paint order, and is not an undo step. Case Sensitive and Whole
/// Word narrow it; Reselect repeats it.
#[test]
fn select_by_note_matches_part_of_a_note_in_any_case_unless_asked() {
    let mut s = session();
    let [a, b, c, d] = [0.0, 20.0, 40.0, 60.0].map(|x| rect(&mut s, x));
    note(&mut s, a, "Logo front");
    note(&mut s, b, "logo");
    note(&mut s, c, "Logotype");
    note(&mut s, d, "back");
    run(&mut s, "select.set", json!({"ids": [d.0]}));
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(by_note(&mut s, json!({"note": "  LOGO "})), Ok(vec![a.0, b.0, c.0]), "outer spaces are left out");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    assert_eq!(by_note(&mut s, json!({"note": "logo", "caseSensitive": true})), Ok(vec![b.0]));
    assert_eq!(by_note(&mut s, json!({"note": "logo", "wholeWord": true})), Ok(vec![a.0, b.0]));
    assert_eq!(by_note(&mut s, json!({"note": "Logo", "caseSensitive": true, "wholeWord": true})), Ok(vec![a.0]));
    assert_eq!(by_note(&mut s, json!({"note": "o f"})), Ok(vec![a.0]), "spaces inside the note count");
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.reselect", json!({}));
    assert_eq!(s.doc().unwrap().selection.objects, [a]);
}

/// Whole Word looks at every place the text occurs, also places that overlap.
#[test]
fn select_by_note_whole_word_matches_overlapping_places_and_other_scripts() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    let matches = |s: &mut Session, text: &str, p: Value| {
        note(s, a, text);
        by_note(s, p).is_ok()
    };
    assert!(matches(&mut s, "a aa a a", json!({"note": "a a", "wholeWord": true})));
    assert!(!matches(&mut s, "aa_a", json!({"note": "a", "wholeWord": true})));
    assert!(matches(&mut s, "x-ray, x", json!({"note": "x", "wholeWord": true})));
    assert!(matches(&mut s, "ÉTIQUETTE", json!({"note": "étiquette"})));
    assert!(!matches(&mut s, "ÉTIQUETTE", json!({"note": "étiquette", "caseSensitive": true})));
    assert!(matches(&mut s, "标签 一", json!({"note": "一", "wholeWord": true})));
    assert!(!matches(&mut s, "", json!({"note": "a"})));
}

/// Letter case is compared one character at a time: a final Σ, whose lowercase is ς, matches Σ
/// and σ. Whole Word looks at the characters of the note itself, so a letter whose lowercase
/// takes two characters (İ) neither ends a word early nor matches half of itself.
#[test]
fn select_by_note_compares_letter_case_per_character() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    let matches = |s: &mut Session, text: &str, p: Value| {
        note(s, a, text);
        by_note(s, p).is_ok()
    };
    assert!(matches(&mut s, "ΟΣ", json!({"note": "Σ"})));
    assert!(matches(&mut s, "ΟΣ", json!({"note": "σ"})));
    assert!(matches(&mut s, "ΟΣ", json!({"note": "ος", "wholeWord": true})));
    assert!(!matches(&mut s, "ΟΣ", json!({"note": "σ", "caseSensitive": true})));
    assert!(!matches(&mut s, "İx", json!({"note": "i", "wholeWord": true})));
    assert!(matches(&mut s, "İ x", json!({"note": "İ", "wholeWord": true})));
    assert!(!matches(&mut s, "İ x", json!({"note": "i", "wholeWord": true})));
}

/// Select by Note leaves out hidden and locked objects, selects a group whose note matches without
/// its members and a member whose note matches on its own, keeps to the isolated group, and leaves
/// the selection as it was when it finds nothing. Bad params are errors that change nothing.
#[test]
fn select_by_note_takes_only_objects_that_can_be_selected() {
    let mut s = session();
    let [a, b, c, d, e] = [0.0, 10.0, 20.0, 30.0, 40.0].map(|x| rect(&mut s, x));
    for id in [a, b, c, d, e] {
        note(&mut s, id, "tag");
    }
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "object.hide", json!({}));
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    run(&mut s, "object.lock", json!({}));
    run(&mut s, "select.set", json!({"ids": [c.0, d.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    note(&mut s, g, "tag group");
    assert_eq!(by_note(&mut s, json!({"note": "tag"})), Ok(vec![g.0, e.0]), "the group, not its members");
    note(&mut s, g, "box");
    assert_eq!(by_note(&mut s, json!({"note": "tag"})), Ok(vec![c.0, d.0, e.0]));
    run(&mut s, "object.isolate", json!({"id": g.0}));
    assert_eq!(by_note(&mut s, json!({"note": "tag"})), Ok(vec![c.0, d.0]), "inside the isolated group only");
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    let missing = by_note(&mut s, json!({"note": "nothing"})).unwrap_err();
    assert!(missing.contains("no object that can be selected has a note matching “nothing”"), "{missing}");
    assert_eq!(s.doc().unwrap().selection.objects, [c], "the selection stays");
    for bad in [
        json!({}),
        json!({"note": "   "}),
        json!({"note": 5}),
        json!({"note": "x".repeat(1025)}),
        json!({"note": "tag", "caseSensitive": "yes"}),
        json!({"note": "tag", "wholeWord": 1}),
    ] {
        assert!(s.execute("select.byNote", &bad).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().selection.objects, [c], "{bad}");
    }
    assert!(by_note(&mut s, json!({"note": "x".repeat(1024)})).is_err_and(|e| e.contains("no object")), "1,024 bytes is allowed");
}

/// Under Lock Guides a guide whose note matches is not a match, and a search that finds only such
/// guides leaves the selection and the Puppet Warp pins on it as they were.
#[test]
fn select_by_note_leaves_locked_guides_out_before_changing_the_selection() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let g = rect(&mut s, 50.0);
    note(&mut s, g, "edge");
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "view.guides.make", json!({}));
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "object.puppetWarp", json!({"id": a.0, "rest": true, "pins": [[25, 25]], "moved": [[25, 25]]}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert!(s.doc().unwrap().doc.puppet.is_some(), "a pin on the rectangle");
    let missing = by_note(&mut s, json!({"note": "edge"})).unwrap_err();
    assert!(missing.contains("no object that can be selected"), "{missing}");
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, [a], "the selection stays");
    assert!(st.doc.puppet.is_some(), "the pins stay");
}

/// An object's attributes in other applications' XML namespaces are its own, as its `data-*`
/// attributes are: a pasted copy and a duplicate keep them, deleting the object takes them with
/// it, and the native file and SVG export keep them.
#[test]
fn other_applications_attributes_go_with_their_object() {
    let mut s = Session::new();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:plotter="https://example.org/plotter" width="100" height="100">
        <rect width="20" height="20" plotter:pen="2"/></svg>"#;
    run(&mut s, "document.open", json!({"name": "pens.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())}));
    // The `plotter:pen` values on the document's objects.
    let pens = |d: &vectorcraft_doc::Document| {
        let mut out = vec![];
        d.walk(|n| out.extend(n.extras().attrs.iter().flat_map(|a| a.foreign.iter().map(|f| f.value.clone()))));
        out
    };
    assert_eq!(pens(&s.doc().unwrap().doc), ["2"]);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "edit.paste", json!({}));
    assert_eq!(pens(&s.doc().unwrap().doc), ["2", "2"], "a pasted copy keeps them");
    run(&mut s, "edit.duplicate", json!({}));
    assert_eq!(pens(&s.doc().unwrap().doc), ["2", "2", "2"], "so does a duplicate");
    run(&mut s, "edit.clear", json!({}));
    assert_eq!(pens(&s.doc().unwrap().doc), ["2", "2"], "a deleted object leaves none behind");
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(pens(&back), ["2", "2"], "the native file keeps them");
    let out = run(&mut s, "document.serialize", json!({"format": "svg"}))["text"].as_str().unwrap().to_string();
    assert_eq!((out.matches("xmlns:plotter=\"https://example.org/plotter\"").count(), out.matches("plotter:pen=\"2\"").count()), (1, 2), "{out}");
}
