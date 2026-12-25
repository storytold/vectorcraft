use super::*;
use crate::tooling::ViewInfo;
use vectorcraft_tools::{Mods, Overlay, PointerEvent, PointerKind};

fn pen_event(s: &mut Session, k: PointerKind, x: f64, y: f64, ctrl: bool) {
    s.pointer(&PointerEvent::new(k, x, y).with_mods(Mods { ctrl, ..Default::default() }), ViewInfo { smart_guides: false, ..Default::default() })
        .unwrap();
}
fn pen_click(s: &mut Session, x: f64, y: f64) {
    for k in [PointerKind::Move, PointerKind::Down, PointerKind::Up] {
        pen_event(s, k, x, y, false)
    }
}
fn pen_start(s: &mut Session) {
    s.execute("prefs.set", &json!({"key":"parametricRelations","value":true})).unwrap();
    s.execute("prefs.set", &json!({"key":"penAutoRelations","value":true})).unwrap();
    s.select_tool("pen", ViewInfo::default()).unwrap();
}
fn kinds(s: &Session) -> Vec<Kind> {
    Sketch::load(&s.active().unwrap().doc).unwrap().rules.iter().map(|r| r.kind).collect()
}

#[test]
fn inferred_pen_path_previews_extends_closes_and_survives_history() {
    for realtime in [true, false] {
        let mut s = session();
        s.prefs.real_time_drawing = realtime;
        pen_start(&mut s);
        pen_click(&mut s, 60., 100.);
        pen_event(&mut s, PointerKind::Move, 220., 103., false);
        assert!(s.overlays(ViewInfo::default()).iter().any(|o| matches!(o,Overlay::Measure{text,..} if text=="Horizontal")));
        assert!(kinds(&s).is_empty());
        s.prefs.pen_rubber_band = true;
        let preview = s.overlays(ViewInfo { smart_guides: false, snap_to_point: false, ..Default::default() });
        pen_click(&mut s, 220., 103.);
        let id = s.active().unwrap().selection.objects[0];
        let end = location(&s.active().unwrap().doc, anchor(Pick::object(id), 1)).unwrap();
        assert!(
            preview.iter().any(|o| matches!(o,Overlay::Path{path,..} if path.elements().last() == Some(&craft_geom::kurbo::PathEl::LineTo(end))))
        );
        assert_eq!(kinds(&s), [Horizontal]);
        pen_click(&mut s, 222., 240.);
        pen_click(&mut s, 60., 241.);
        pen_click(&mut s, 60., 100.);
        assert_eq!(kinds(&s), [Horizontal, Vertical, Horizontal, Vertical]);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(kinds(&s), [Horizontal, Vertical, Horizontal]);
        s.execute("edit.redo", &json!({})).unwrap();
        let mut other = Session::new();
        assert!(!other.prefs.parametric_relations);
        other.add_document(load(&save_file(&s.doc().unwrap().doc)).unwrap(), None);
        other.execute("path.moveAnchor", &json!({"id":id.0,"anchor":1,"x":250,"y":130})).unwrap();
        let doc = &other.doc().unwrap().doc;
        let a = &doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors;
        assert_eq!(a.len(), 4);
        near(a[0].p.y, a[1].p.y);
        near(a[1].p.x, a[2].p.x);
        assert_eq!(kinds(&other), [Horizontal, Vertical, Horizontal, Vertical]);
        let saved = load(&save_file(doc)).unwrap();
        assert_eq!(Sketch::load(&saved).unwrap().rules, Sketch::load(doc).unwrap().rules);
        assert_eq!(saved.node(id).unwrap().path_data(), doc.node(id).unwrap().path_data());
    }
}

#[test]
fn inferred_pen_suppression_curves_and_non_pen_commands() {
    let mut s = session();
    pen_start(&mut s);
    path(&mut s, "M10 20L220 20");
    pen_click(&mut s, 90., 100.);
    for k in [PointerKind::Down, PointerKind::Up] {
        pen_event(&mut s, k, 250., 103., true)
    }
    assert!(kinds(&s).is_empty());
    pen_click(&mut s, 252., 260.);
    assert_eq!(kinds(&s), [Vertical]);
    s.execute("prefs.set", &json!({"key":"penAutoRelations","value":false})).unwrap();
    pen_click(&mut s, 400., 262.);
    assert_eq!(kinds(&s), [Vertical]);
    let id = s.active().unwrap().selection.objects[0];
    let a = &s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors;
    near(a[1].p.y, 103.);
    near(a[3].p.y, 262.);
    pen_start(&mut s);
    pen_click(&mut s, 410., 390.);
    pen_event(&mut s, PointerKind::Down, 550., 392., false);
    pen_event(&mut s, PointerKind::Drag, 570., 430., false);
    pen_event(&mut s, PointerKind::Up, 570., 430., false);
    assert_eq!(kinds(&s), [Vertical]);
    let id = s.active().unwrap().selection.objects[0];
    let sp = &s.active().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0];
    assert!(!sp.segment_is_line(0));
}

#[test]
fn inferred_pen_uses_nearby_edges_and_real_point_targets() {
    for (p, q, k) in [
        ((80., 200.), (280., 302.), Parallel),
        ((60., 340.), (161., 140.), Perpendicular),
        ((70., 230.), (198., 151.), Midpoint),
        ((200., 151.), (62., 353.), Midpoint),
        ((60., 340.), (152., 124.), Coincident),
    ] {
        let mut s = session();
        path(&mut s, "M100 100L300 200");
        s.execute("select.none", &json!({})).unwrap();
        pen_start(&mut s);
        pen_click(&mut s, p.0, p.1);
        pen_click(&mut s, q.0, q.1);
        assert!(kinds(&s).contains(&k), "{k:?} {:?}", kinds(&s));
    }
    for (height, k) in [(80, PointOnCircle), (50, PointOnEllipse)] {
        let mut s = session();
        make(&mut s, "shape.ellipse", json!({"x":300,"y":200,"width":80,"height":height}));
        s.execute("select.none", &json!({})).unwrap();
        pen_start(&mut s);
        pen_click(&mut s, 120., 105.);
        pen_click(&mut s, 301., 200. + height as f64 / 2.);
        assert_eq!(kinds(&s), [k]);
    }
}

use vectorcraft_format::{load, save_file};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":760,"height":500})).unwrap();
    s
}
fn make(s: &mut Session, cmd: &str, args: Value) -> Pick {
    Pick::object(NodeId(s.execute(cmd, &args).unwrap()["id"].as_u64().unwrap()))
}
fn path(s: &mut Session, d: &str) -> Pick {
    make(s, "path.create", json!({"d":d}))
}
fn anchor(p: Pick, i: usize) -> Pick {
    Pick { part: Part::Anchor(i), ..p }
}
fn rule(s: &mut Session, k: Kind, picks: &[Pick], expression: &str) {
    let result = s.execute("parametric.edit", &json!({"action":"add","kind":k,"picks":picks,"expression":expression}));
    assert!(result.is_ok(), "{k:?} {picks:?} {result:?}")
}
fn num(s: &Session, k: Kind, picks: &[Pick]) -> f64 {
    measure(&s.doc().unwrap().doc, k, picks).unwrap()
}
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-4, "{a} != {b}")
}

#[test]
fn drafting_guides_agree_with_solver_distances() {
    use display::Guide;
    let mut s = session();
    let a = path(&mut s, "M80 200 L320 80");
    let b = path(&mut s, "M160 320 L400 200");
    let pt = anchor(b, 1);
    let rect = make(&mut s, "shape.rectangle", json!({"x":90,"y":80,"width":260,"height":155}));
    let c = make(&mut s, "shape.ellipse", json!({"x":450,"y":290,"width":110,"height":110}));
    let d = make(&mut s, "shape.ellipse", json!({"x":620,"y":350,"width":80,"height":80}));
    let curve = path(&mut s, "M60 160 C170 100 220 200 370 265");
    let doc = &s.doc().unwrap().doc;
    for (kind, picks) in [
        (Distance, vec![a]),
        (DistanceX, vec![a]),
        (DistanceY, vec![a]),
        (DistanceToLine, vec![a, b]),
        (DistanceToLine, vec![a, pt]),
        (DoubledDistance, vec![pt, a]),
        (Clearance, vec![c, pt]),
        (Clearance, vec![a, c]),
        (Clearance, vec![c, d]),
        (ProfileFirst, vec![rect]),
        (ProfileSecond, vec![rect]),
    ] {
        let Some(Guide::Linear { a: from, b: to, axis }) = display::guide(doc, kind, &picks) else { panic!("{kind:?}") };
        near(axis.hypot(), 1.);
        near((to - from).dot(axis).abs(), num(&s, kind, &picks).abs());
        if matches!(kind, DistanceToLine | DoubledDistance) {
            near(axis.dot(craft_geom::Vec2::new(240., -120.)), 0.);
        }
    }
    for kind in [Radius, Diameter] {
        let Some(Guide::Radial { radius, diameter, .. }) = display::guide(doc, kind, &[c]) else { panic!("{kind:?}") };
        near(radius * if diameter { 2. } else { 1. }, num(&s, kind, &[c]));
    }
    assert!(matches!(display::guide(doc, Angle, &[a, b]), Some(Guide::Angular { .. })));
    assert!(matches!(display::guide(doc, ArcLength, &[curve]), Some(Guide::Along { .. })));
    assert!(display::guide(doc, Angle, &[pt]).is_none());
}

#[test]
fn distinct_point_line_and_line_line_choices() {
    let mut s = session();
    let a = path(&mut s, "M100 120 L240 145");
    let b = path(&mut s, "M165 176 L300 220");
    let doc = &s.doc().unwrap().doc;
    let point = anchor(b, 0);
    assert!(!choices(doc, &[a, b]).contains(&Coincident));
    assert!(choices(doc, &[a, point]).contains(&Coincident));
    assert_eq!(hit(doc, Point::new(165., 176.), 5., true, &[a]), Some(point));
    rule(&mut s, Coincident, &[a, point], "");
    near(num(&s, DistanceToLine, &[a, point]), 0.);
    s.execute("object.move", &json!({"ids":[a.node.0],"dx":10,"dy":35})).unwrap();
    near(num(&s, DistanceToLine, &[a, point]), 0.);
}

#[test]
fn driving_and_reference_values_survive_reopen_undo_and_direct_edits() {
    let mut s = session();
    let a = path(&mut s, "M100 120 L260 120");
    let b = path(&mut s, "M165 176 L300 220");
    let param = |s: &mut Session, expr: &str| s.execute("parametric.edit", &json!({"action":"parameter","name":"width","expression":expr}));
    param(&mut s, "2 in").unwrap();
    rule(&mut s, Distance, &[a], "width / 2 + 8 pt");
    rule(&mut s, Parallel, &[a, b], "");
    rule(&mut s, Equal, &[a, b], "");
    s.execute("parametric.edit", &json!({"action":"add","kind":Distance,"picks":[b],"reference":true})).unwrap();
    near(num(&s, Distance, &[b]), 80.);
    let mut other = Session::new();
    other.add_document(load(&save_file(&s.doc().unwrap().doc)).unwrap(), None);
    param(&mut other, "254 mm / 2").unwrap();
    near(num(&other, Distance, &[b]), 188.);
    other.execute("edit.undo", &json!({})).unwrap();
    near(num(&other, Distance, &[b]), 80.);
    other.execute("edit.redo", &json!({})).unwrap();
    near(num(&other, Distance, &[b]), 188.);
    other.execute("path.moveAnchor", &json!({"id":a.node.0,"anchor":1,"x":300,"y":180})).unwrap();
    near(num(&other, Distance, &[a]), 188.);
    near(num(&other, Angle, &[a, b]), 0.);
    let inspect = other.execute("parametric.inspect", &json!({})).unwrap();
    near(inspect["measurements"][3].as_f64().unwrap(), 188.);
    assert!(param(&mut other, "width+1").is_err());
    assert!(param(&mut other, "1/0").is_err());
    assert!(param(&mut other, "missing").is_err());
    near(num(&other, Distance, &[b]), 188.);
}

#[test]
fn fixed_geometry_conflicts_roll_back() {
    let mut s = session();
    let a = path(&mut s, "M100 120 L260 140");
    rule(&mut s, Fix, &[a], "");
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("parametric.edit", &json!({"action":"add","kind":Horizontal,"picks":[a]})).is_err());
    assert_eq!(&before, &s.doc().unwrap().doc);
    s.execute("object.move", &json!({"ids":[a.node.0],"dx":23,"dy":48})).unwrap();
    near(num(&s, DistanceX, &[anchor(a, 0)]), 100.);
    s.execute("parametric.edit", &json!({"action":"remove","index":0})).unwrap();
    rule(&mut s, Horizontal, &[a], "");
    near(num(&s, DistanceY, &[a]), 0.);
}

#[test]
fn every_registered_relation_and_dimension_solves_on_real_artwork() {
    let mut base = session();
    let a = path(&mut base, "M100 100 L270 140");
    let b = path(&mut base, "M150 240 L340 190");
    let c = path(&mut base, "M110 90 L140 235");
    let d = path(&mut base, "M265 135 L345 185");
    let p = anchor(a, 0);
    let q = anchor(b, 0);
    let ell = |s: &mut Session, x, h| make(s, "shape.ellipse", json!({"x":x,"y":175,"width":80,"height":h}));
    let e = ell(&mut base, 350, 80);
    let f = ell(&mut base, 510, 80);
    let oval = ell(&mut base, 420, 50);
    let rect = make(&mut base, "shape.rectangle", json!({"x":222,"y":110,"width":90,"height":130}));
    let spline = path(&mut base, "M100 300 C155 250 205 346 260 300");
    let tail = path(&mut base, "M267 302 C301 265 357 360 421 285");
    let saved = save_file(&base.doc().unwrap().doc);
    let mut failures = vec![];
    for &kind in Kind::ALL {
        let (picks, value) = match kind {
            Horizontal | Vertical | Fix => (vec![a], ""),
            Perpendicular | Parallel | Collinear | Equal => (vec![a, b], ""),
            Coincident => (vec![p, q], ""),
            Midpoint => (vec![a, q], ""),
            Concentric | Coradial => (vec![e, f], ""),
            Tangent => (vec![a, e], ""),
            PointOnCircle => (vec![e, q], ""),
            PointOnEllipse => (vec![oval, q], ""),
            PointOnSpline => (vec![spline, q], ""),
            Symmetric => (vec![c, p, q], ""),
            Parallelogram => (vec![a, c, b, d], ""),
            SplineContact | Curvature => (vec![spline, tail], ""),
            Distance | DistanceX | DistanceY => (vec![a], "73"),
            Angle => (vec![a, b], "55"),
            Radius | Diameter => (vec![e], "62"),
            ArcLength => (vec![spline], "201"),
            DistanceToLine | DoubledDistance => (vec![a, q], "84"),
            Clearance => (vec![e, f], "17"),
            ProfileFirst | ProfileSecond => (vec![rect], "115"),
        };
        let mut s = Session::new();
        s.add_document(load(&saved).unwrap(), None);
        let result = s.execute("parametric.edit", &json!({"action":"add","kind":kind,"picks":picks,"expression":value}));
        if let Err(e) = result {
            failures.push(format!("{kind:?} {e}"));
            continue;
        }
        if kind.dimension() {
            near(num(&s, kind, &picks), value.parse().unwrap())
        }
        let doc = &s.doc().unwrap().doc;
        let rules = Sketch::load(doc).unwrap();
        assert_eq!(rules.rules[0].kind, kind);
        let g = features(doc, &picks).unwrap();
        let mut errors = vec![];
        solve::residual(&rules.rules[0], &g, value.parse().unwrap_or_default(), &mut errors).unwrap();
        assert!(!errors.is_empty(), "{kind:?} produced no residuals");
        assert!(errors.iter().all(|e| e.abs() < 1e-5), "{kind:?}: {errors:?}")
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn symmetric_lines_and_coincident_point_on_circle() {
    let mut s = session();
    let a = path(&mut s, "M80 80 L130 160");
    let b = path(&mut s, "M265 90 L240 155");
    let axis = path(&mut s, "M180 40 L180 300");
    rule(&mut s, Symmetric, &[a, b, axis], "");
    for i in 0..2 {
        near(num(&s, DistanceY, &[anchor(a, i), anchor(b, i)]), 0.);
        near(num(&s, DistanceX, &[anchor(a, i)]) + num(&s, DistanceX, &[anchor(b, i)]), 360.);
    }
    let circle = make(&mut s, "shape.ellipse", json!({"x":345,"y":175,"width":80,"height":80}));
    let end = anchor(path(&mut s, "M410 175 L495 105"), 0);
    rule(&mut s, Coincident, &[circle, end], "");
    near(num(&s, Clearance, &[circle, end]), 0.);
}
#[test]
fn placed_reference_conversion_and_rule_deletion() {
    let mut s = session();
    let a = path(&mut s, "M100 80 L170 90");
    s.execute("parametric.edit", &json!({"action":"add","kind":Distance,"picks":[a],"expression":"100","offset":[38,18]})).unwrap();
    assert_eq!(Sketch::load(&s.doc().unwrap().doc).unwrap().rules[0].offset, [38., 18.]);
    s.execute("parametric.edit", &json!({"action":"update","index":0,"reference":true,"expression":""})).unwrap();
    s.execute("path.moveAnchor", &json!({"id":a.node.0,"anchor":1,"x":255,"y":80})).unwrap();
    assert!(num(&s, Distance, &[a]) > 150.);
    s.execute("parametric.edit", &json!({"action":"update","index":0,"expression":"3 cm"})).unwrap();
    near(num(&s, Distance, &[a]), 3. * 72. / 2.54);
    s.execute("select.set", &json!({"ids":[a.node.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(!Sketch::present(&s.doc().unwrap().doc));
    s.execute("edit.undo", &json!({})).unwrap();
    near(num(&s, Distance, &[a]), 3. * 72. / 2.54);
}

#[test]
fn turning_an_edge_by_a_quarter_turn_keeps_its_length() {
    for k in [Horizontal, Vertical, Parallel, Perpendicular, Collinear, Angle] {
        let mut s = session();
        let a = path(&mut s, "M60 60 L160 60");
        let b = path(&mut s, if matches!(k, Vertical | Perpendicular | Angle) { "M180 60 L280 60" } else { "M180 60 L180 160" });
        let picks = if matches!(k, Horizontal | Vertical) { vec![b] } else { vec![a, b] };
        rule(&mut s, k, &picks, if k == Angle { "90" } else { "" });
        near(num(&s, Distance, &[a]), 100.);
        near(num(&s, Distance, &[b]), 100.);
        near(num(&s, Angle, &[a, b]), if matches!(k, Vertical | Perpendicular | Angle) { 90. } else { 0. });
    }
}

#[test]
fn hostile_segment_picks_on_one_anchor_never_enter_the_solver() {
    let mut s = session();
    let node = make(&mut s, "path.create", json!({"anchors":[{"x":10,"y":20}]}));
    for i in [0, 999, usize::MAX] {
        let edge = Pick { part: Part::Segment(i), ..node };
        assert!(s.execute("parametric.edit", &json!({"action":"add","kind":Fix,"picks":[edge]})).is_err());
    }
    assert!(kinds(&s).is_empty());
    s.execute("object.move", &json!({"ids":[node.node],"dx":5,"dy":10})).unwrap();
    rule(&mut s, Fix, &[node], "");
}

#[test]
fn reversing_two_fixed_paths_preserves_both_ends() {
    let mut s = session();
    let a = path(&mut s, "M0 0L100 0");
    let b = path(&mut s, "M0 100L100 100");
    for line in [a, b] {
        rule(&mut s, Fix, &[anchor(line, 0)], "");
    }
    let before = s.doc().unwrap().doc.clone();
    s.execute("path.reverse", &json!({"ids":[a.node,b.node]})).unwrap();
    for line in [a, b] {
        for i in 0..2 {
            assert_eq!(location(&before, anchor(line, i)), location(&s.doc().unwrap().doc, anchor(line, 1 - i)));
        }
    }
}

#[test]
fn a_reroute_that_breaks_a_rule_rolls_back_the_shape_and_connector() {
    let mut s = session();
    let rect = make(&mut s, "shape.rectangle", json!({"x":10,"y":20,"width":40,"height":60}));
    let wire = make(&mut s, "connector.create", json!({"start":{"object":rect.node,"port":"right"},"end":[180,50],"route":"straight"}));
    rule(&mut s, Horizontal, &[wire], "");
    let before = s.doc().unwrap().doc.clone();
    let move_shape = json!({"ids":[rect.node],"dx":0,"dy":30});
    assert!(s.execute("object.move", &move_shape).is_err());
    assert_eq!(before, s.doc().unwrap().doc);
    s.execute("parametric.edit", &json!({"action":"remove","index":0})).unwrap();
    s.execute("object.move", &move_shape).unwrap();
    assert!(num(&s, DistanceY, &[wire]).abs() > 0.);
}

#[test]
fn opaque_sketch_survives_ordinary_edits_and_reopen() {
    for raw in [json!({"rules":"unknown"}), json!({"parameters":(0..129).map(|i| (format!("p{i}"),"1")).collect::<BTreeMap<_,_>>()})] {
        let mut s = session();
        let mut doc = (*s.doc().unwrap().doc).clone();
        doc.unknown.insert(KEY.into(), raw.clone());
        s.add_document(doc, None);
        assert!(s.execute("parametric.inspect", &json!({})).is_err());
        let a = path(&mut s, "M0 0L25 0");
        s.execute("path.appendAnchor", &json!({"id":a.node,"x":40,"y":0,"penRelation":{"kind":"horizontal","target":null}})).unwrap();
        s.execute("path.reverse", &json!({"ids":[a.node]})).unwrap();
        let copy = load(&save_file(&s.doc().unwrap().doc)).unwrap();
        assert_eq!(copy.unknown.get(KEY), Some(&raw));
        assert_eq!(location(&copy, anchor(a, 0)), Some(Point::new(40., 0.)));
    }
}

#[test]
fn stale_rules_can_be_removed_individually_after_an_older_editor_extends_a_path() {
    let mut s = session();
    let a = path(&mut s, "M10 10L50 10");
    rule(&mut s, Horizontal, &[a], "");
    rule(&mut s, Fix, &[anchor(a, 0)], "");
    let old = s.doc().unwrap().doc.unknown[KEY].clone();
    s.execute("path.appendAnchor", &json!({"id":a.node,"x":80,"y":35})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.unknown.insert(KEY.into(), old);
    let mut reopened = Session::new();
    reopened.add_document(load(&save_file(&doc)).unwrap(), None);
    let move_path = json!({"ids":[a.node],"dx":0,"dy":10});
    assert!(reopened.execute("object.move", &move_path).is_err());
    for _ in 0..2 {
        let doc = &reopened.doc().unwrap().doc;
        assert!(!Sketch::load(doc).unwrap().rules[0].matches_topology(doc));
        reopened.execute("parametric.edit", &json!({"action":"remove","index":0})).unwrap();
    }
    reopened.execute("object.move", &move_path).unwrap();
    assert!(kinds(&reopened).is_empty());
}

fn positions(s: &Session, p: Pick) -> Vec<Point> {
    s.doc().unwrap().doc.node(p.node).unwrap().path_data().unwrap().subpaths[p.sub].anchors.iter().map(|a| a.p).collect()
}

#[test]
fn reversing_and_joining_keep_the_fixed_endpoints_and_directed_dimensions() {
    for join in [false, true] {
        for (kind, part, value) in [
            (Fix, Part::Object, ""),
            (Fix, Part::Segment(0), ""),
            (DistanceX, Part::Object, "60"),
            (DistanceY, Part::Segment(0), "-35"),
            (Angle, Part::Object, "55"),
        ] {
            let mut s = session();
            let a = path(&mut s, "M30 90 L90 55");
            let b = path(&mut s, "M130 140 L230 140");
            let edge = Pick { part, ..a };
            if kind == Angle {
                rule(&mut s, kind, &[b, edge], value);
            } else {
                rule(&mut s, kind, &[edge], value);
            }
            let mut expected = positions(&s, a);
            expected.reverse();
            let second = positions(&s, b);
            if join {
                s.execute("path.join", &json!({"ids":[a.node,b.node],"subpaths":[0,0],"ends":["first","first"]})).unwrap();
                expected.extend(second);
            } else {
                s.execute("path.reverse", &json!({"ids":[a.node]})).unwrap();
                assert_eq!(positions(&s, b), second);
            }
            assert_eq!(positions(&s, a), expected, "{kind:?} {part:?}, join {join}");
            let state = s.execute("parametric.inspect", &json!({})).unwrap();
            assert_eq!(state["sketch"]["rules"][0]["expression"], value);
            if kind == Fix {
                s.execute("object.move", &json!({"ids":[a.node],"dx":5,"dy":10})).unwrap();
                for (p, q) in positions(&s, a).iter().zip(&expected).take(2) {
                    near(p.distance(*q), 0.);
                }
            } else {
                near(state["measurements"][0].as_f64().unwrap(), value.parse().unwrap());
            }
        }
    }
}

#[test]
fn a_reversed_dimension_still_uses_its_formula_after_reopening() {
    let mut s = session();
    let a = path(&mut s, "M10 20 L70 20");
    let b = path(&mut s, "M120 50 L160 90");
    let size = |s: &mut Session, x: &str| s.execute("parametric.edit", &json!({"action":"parameter","name":"width","expression":x})).unwrap();
    size(&mut s, "30");
    rule(&mut s, DistanceX, &[a], "width * 2");
    rule(&mut s, Angle, &[a, b], "45");
    s.execute("path.reverse", &json!({"ids":[a.node,b.node]})).unwrap();
    let mut reopened = Session::new();
    reopened.add_document(load(&save_file(&s.doc().unwrap().doc)).unwrap(), None);
    size(&mut reopened, "45");
    near(num(&reopened, DistanceX, &[a]), -90.);
    reopened.execute("path.reverse", &json!({"ids":[a.node]})).unwrap();
    reopened.execute("parametric.edit", &json!({"action":"update","index":1,"expression":"55","reference":false})).unwrap();
    near(num(&reopened, Angle, &[a, b]), 125.);
    let doc = &reopened.doc().unwrap().doc;
    let angle = &Sketch::load(doc).unwrap().rules[1];
    near(angle.measure(doc).unwrap(), 55.);
    let Some(display::Guide::Angular { a: start, b: end, c, d }) = angle.guide(doc) else { panic!("missing angle guide") };
    near((end - start).cross(d - c).atan2((end - start).dot(d - c)).to_degrees().abs(), 55.);
}

#[test]
fn join_within_one_node_keeps_both_segments_when_the_lower_subpath_is_removed() {
    let mut s = session();
    let a = path(&mut s, "M30 80 L90 50 M150 20 L210 45");
    let first = Pick { part: Part::Segment(0), ..a };
    let second = Pick { sub: 1, ..first };
    rule(&mut s, DistanceX, &[first], "60");
    rule(&mut s, Fix, &[second], "");
    let mut expected = positions(&s, second);
    expected.reverse();
    expected.extend(positions(&s, first).into_iter().rev());
    s.execute("path.join", &json!({"ids":[a.node,a.node],"subpaths":[1,0],"ends":["first","last"]})).unwrap();
    assert_eq!(positions(&s, a), expected);
    near(s.execute("parametric.inspect", &json!({})).unwrap()["measurements"][0].as_f64().unwrap(), 60.);
}

#[test]
fn making_a_compound_path_keeps_the_fixed_contour_and_anchor_on_the_hole() {
    let mut s = session();
    let outer = path(&mut s, "M0 0 H200 V200 H0 Z");
    let inner = path(&mut s, "M20 20 H90 V90 H20 Z");
    rule(&mut s, Fix, &[inner], "");
    rule(&mut s, Fix, &[anchor(inner, 0)], "");
    let mut expected = positions(&s, inner);
    expected.reverse();
    s.execute("select.set", &json!({"ids":[outer.node,inner.node]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    assert_eq!(positions(&s, inner), expected);
    let doc = &s.doc().unwrap().doc;
    let rules = Sketch::load(doc).unwrap().rules;
    assert_eq!(location(doc, rules[1].picks[0]), expected.last().copied());
}

#[test]
fn two_unsatisfied_rules_with_valid_topology_can_be_removed_one_at_a_time() {
    let mut s = session();
    let a = path(&mut s, "M20 0 L80 40");
    let mut old = (*s.doc().unwrap().doc).clone();
    rule(&mut s, Horizontal, &[a], "");
    rule(&mut s, DistanceX, &[a], "100");
    old.unknown.insert(KEY.into(), s.doc().unwrap().doc.unknown[KEY].clone());
    let mut reopened = Session::new();
    reopened.add_document(load(&save_file(&old)).unwrap(), None);
    let before = positions(&reopened, a);
    for remaining in [1, 0] {
        let doc = &reopened.doc().unwrap().doc;
        let sketch = Sketch::load(doc).unwrap();
        assert!(sketch.rules.iter().all(|r| r.matches_topology(doc)));
        assert!(solve::validate(doc, &sketch).is_err());
        reopened.execute("parametric.edit", &json!({"action":"remove","index":0})).unwrap();
        assert_eq!(kinds(&reopened).len(), remaining);
        assert_eq!(positions(&reopened, a), before);
    }
}

#[test]
fn a_fixed_polyline_keeps_its_original_spans_through_a_join_and_reversal() {
    let mut s = session();
    let a = path(&mut s, "M10 20 L50 30 L100 80");
    let b = path(&mut s, "M150 50 L200 60");
    rule(&mut s, Fix, &[a], "");
    let fixed = positions(&s, a);
    let mut expected = positions(&s, b);
    expected.reverse();
    expected.extend_from_slice(&fixed);
    s.execute("path.join", &json!({"ids":[a.node,b.node],"subpaths":[0,0],"ends":["first","first"]})).unwrap();
    s.execute("path.reverse", &json!({"ids":[a.node]})).unwrap();
    assert_eq!(positions(&s, a), expected);
    s.execute("object.move", &json!({"ids":[a.node],"dx":20,"dy":10})).unwrap();
    let after = positions(&s, a);
    assert_ne!(after[0], expected[0]);
    for (a, b) in after[2..].iter().zip(fixed) {
        near(a.distance(b), 0.);
    }
}

#[test]
fn pen_saves_a_relation_on_both_circular_arcs_and_ordinary_curves() {
    for (d, x, y, kind) in [
        ("M100 0 C100 55.228474983 55.228474983 100 0 100", 70.71, 70.71, PointOnCircle),
        ("M100 0 C100 55.228474983 55.228474983 100 0 100", 92.1, 38.9, PointOnCircle),
        ("M100 0 C100 100 0 100 0 0", 50., 75., PointOnSpline),
    ] {
        let mut s = session();
        let edge = path(&mut s, d);
        s.execute("select.none", &json!({})).unwrap();
        pen_start(&mut s);
        pen_click(&mut s, 200., 200.);
        pen_click(&mut s, x, y);
        assert_eq!(kinds(&s), [kind], "{d} at {x}, {y}");
        let doc = &s.doc().unwrap().doc;
        let sketch = Sketch::load(doc).unwrap();
        assert_eq!(sketch.rules[0].picks[1].node, edge.node);
        solve::validate(doc, &sketch).unwrap();
    }
}

#[test]
fn appending_to_a_constrained_point_keeps_the_rule_on_the_first_anchor() {
    for (kind, expression) in [(Fix, ""), (DistanceX, "10"), (DistanceY, "20")] {
        let mut s = session();
        let a = make(&mut s, "path.create", json!({"anchors":[{"x":10,"y":20}]}));
        rule(&mut s, kind, &[a], expression);
        s.execute("path.appendAnchor", &json!({"id":a.node,"x":120,"y":85})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let sketch = Sketch::load(doc).unwrap();
        assert_eq!(sketch.rules[0].picks, [anchor(a, 0)]);
        assert!(sketch.rules[0].matches_topology(doc));
        assert_eq!(positions(&s, a), [Point::new(10., 20.), Point::new(120., 85.)]);
    }
}

#[test]
fn pie_length_drives_only_the_arc_without_the_two_radii() {
    for n in [4, 7] {
        let mut s = session();
        let a = make(&mut s, "shape.ellipse", json!({"x":100,"y":100,"width":200,"height":200,"anchors":n,"live":true}));
        s.execute("object.setLiveShape", &json!({"ids":[a.node],"pieStart":0,"pieEnd":90})).unwrap();
        let length = num(&s, ArcLength, &[a]);
        assert!((length - 50. * std::f64::consts::PI).abs() < 0.05, "{n} anchors: {length}");
        s.execute("parametric.edit", &json!({"action":"add","kind":ArcLength,"picks":[a],"reference":true})).unwrap();
        near(s.execute("parametric.inspect", &json!({})).unwrap()["measurements"][0].as_f64().unwrap(), length);
        s.execute("parametric.edit", &json!({"action":"update","index":0,"reference":false,"expression":"100"})).unwrap();
        near(num(&s, ArcLength, &[a]), 100.);
        assert!((num(&s, Radius, &[a]) - 200. / std::f64::consts::PI).abs() < 0.05);
    }
}

#[test]
fn joining_the_ends_keeps_anchors_and_segments_on_the_closed_contour() {
    for merge in [true, false] {
        let mut s = session();
        let a = path(&mut s, if merge { "M20 10 L120 10 L60 90 L20 10" } else { "M20 10 L120 10 L60 90" });
        let mut expected = positions(&s, a);
        let last = expected.len() - 1;
        rule(&mut s, Fix, &[anchor(a, last)], "");
        rule(&mut s, Fix, &[Pick { part: Part::Segment(last - 1), ..a }], "");
        if merge {
            expected.pop();
        }
        s.execute("path.join", &json!({"ids":[a.node]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!(positions(&s, a), expected);
        assert!(doc.node(a.node).unwrap().path_data().unwrap().subpaths[0].closed);
        let sketch = Sketch::load(doc).unwrap();
        assert_eq!(sketch.rules[0].picks, [anchor(a, if merge { 0 } else { last })]);
        solve::validate(doc, &sketch).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(positions(&s, a).len(), last + 1);
    }
}

#[test]
fn parametric_switch_stops_pen_inference_without_erasing_the_pen_preference() {
    let mut s = session();
    pen_start(&mut s);
    pen_click(&mut s, 60., 100.);
    pen_event(&mut s, PointerKind::Move, 220., 103., false);
    s.execute("prefs.set", &json!({"key":"parametricRelations","value":false})).unwrap();
    assert!(s.prefs.pen_auto_relations);
    pen_click(&mut s, 220., 103.);
    assert!(kinds(&s).is_empty());
    s.execute("prefs.set", &json!({"key":"parametricRelations","value":true})).unwrap();
    pen_click(&mut s, 222., 240.);
    assert_eq!(kinds(&s), [Vertical]);
}
