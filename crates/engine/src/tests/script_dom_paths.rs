//! The script object model's paths, path points and colors.

use serde_json::{Value, json};
use vectorcraft_color::Paint;

use crate::*;

include!("support/script_dom_paths.rs");

/// Moving every point of a path, one at a time, keeps the index of where its subpaths' points
/// start: the index is built again only when a change adds or removes points.
#[test]
fn moving_each_point_keeps_the_index_of_the_subpaths() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    let subs: Vec<Value> =
        (0..50).map(|i| json!({"anchors": [{"x": i, "y": 0, "in": [i, 0], "out": [i, 0], "smooth": false}], "closed": false})).collect();
    s.execute("path.setAnchors", &json!({"id": a.0, "subpaths": subs})).unwrap();
    let before = crate::script::dom::index_builds();
    let out = log(
        &mut s,
        "var q = app.activeDocument.pathItems[0].pathPoints; for (var i = 0; i < q.length; i++) q[i].anchor = [i, 7]; vc.log(q[49].anchor);",
    );
    assert_eq!(out, vec![json!([49, 7])]);
    let built = crate::script::dom::index_builds() - before;
    assert!(built <= 3, "the index was built {built} times");
}

#[test]
fn locked_guides_refuse_path_edits_and_bulk_removal() {
    let (mut s, a, _) = doc();
    log(&mut s, "app.activeDocument.pathItems[0].guides = true;");
    s.set_guides_locked(true);
    let (before, steps) = (art(&s), undo_steps(&s));
    for edit in [
        "p.pathPoints[0].anchor = [0, 0]",
        "p.pathPoints[0].remove()",
        "p.pathPoints.removeAll()",
        "p.setEntirePath([[0, 0], [1, 1]])",
        "p.closed = false",
        "p.translate(1, 0)",
        "p.filled = false",
        "p.strokeWidth = 12",
        "app.activeDocument.pathItems.removeAll()",
    ] {
        let out =
            log(&mut s, &format!("var p = app.activeDocument.pathItems[0]; try {{ {edit}; }} catch (e) {{ vc.log(e.name); vc.log(e.message); }}"));
        assert_eq!(out.first(), Some(&json!("Error")), "{edit}: {out:?}");
        assert!(out[1].as_str().unwrap().contains("guides are locked"), "{edit}: {out:?}");
        assert_eq!((art(&s), undo_steps(&s)), (before.clone(), steps), "{edit}");
    }
    assert!(is_guide(&s, a));
    s.set_guides_locked(false);
    log(&mut s, "app.activeDocument.pathItems[0].translate(1, 0);");
    assert_ne!(art(&s), before);
}

#[test]
fn editing_one_point_on_each_of_many_paths_looks_at_each_path_a_few_times() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for i in 0..300 {
        rect(&mut s, f64::from(i % 30) * 10.0, f64::from(i / 30) * 10.0, 5.0, 5.0);
    }
    s.execute("select.none", &json!({})).unwrap();
    let start = crate::script::dom::POINT_LOOKS.with(|n| n.get());
    log(
        &mut s,
        "var ps = app.activeDocument.pathItems;\
         for (var i = 0; i < ps.length; i++) { var q = ps[i].pathPoints[0]; var a = q.anchor; q.anchor = [a[0] + 1, a[1]]; }",
    );
    let looks = crate::script::dom::POINT_LOOKS.with(|n| n.get()) - start;
    assert!(looks < 3000, "{looks} looks at paths for 300 one-point edits");
}

/// After a run reads a path's points, each command makes the run look through the document's
/// changed layers for paths whose points it read, and that look is charged by the objects it
/// looks at: a loop of commands on a large layer ends at the limit on data passed to commands.
#[test]
fn looking_for_changed_points_after_each_command_is_charged() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let mut last = NodeId(0);
    for i in 0..2000 {
        last = rect(&mut s, f64::from(i % 40) * 10.0, f64::from(i / 40) * 5.0, 4.0, 4.0);
    }
    s.execute("select.none", &json!({})).unwrap();
    let source = format!(
        "vc.log(app.activeDocument.pathItems[0].pathPoints[0].anchor.length);\
         for (var i = 0; i < 100; i++) vc.run('object.move', {{ids: [{}], dx: 1, dy: 0}});",
        last.0
    );
    let r = run(&mut s, &source).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r["log"], json!([2]));
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
    let e = run(&mut s, &source).map(|r| r.to_string());
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = e.map(|r| panic!("100 commands, each followed by a look at 2,000 objects, ran: {r}")).unwrap_err();
    assert!(e.to_string().ends_with("(limit)"), "{e}");
    // Once the path whose points the run read is gone, later commands look for nothing.
    let source = format!(
        "var p = app.activeDocument.pathItems[1]; vc.log(p.pathPoints[0].anchor.length); p.remove();\
         for (var i = 0; i < 100; i++) vc.run('object.move', {{ids: [{}], dx: 1, dy: 0}});",
        last.0
    );
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
    let r = run(&mut s, &source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    assert_eq!(r.unwrap_or_else(|e| panic!("{e}"))["log"], json!([2]));
}

#[test]
fn paint_and_point_edits_keep_the_list_of_paths() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for i in 0..50 {
        rect(&mut s, f64::from(i % 10) * 10.0, f64::from(i / 10) * 10.0, 5.0, 5.0);
    }
    s.execute("select.none", &json!({})).unwrap();
    let start = crate::script::dom::PATH_LIST_BUILDS.with(|n| n.get());
    log(
        &mut s,
        "var ps = app.activeDocument.pathItems;\
         for (var i = 0; i < ps.length; i++) { var c = new RGBColor(); c.red = i; ps[i].fillColor = c; ps[i].strokeWidth = 2;\
         ps[i].fillOverprint = true; ps[i].polarity = PolarityValues.NEGATIVE; var q = ps[i].pathPoints[0]; q.anchor = [q.anchor[0] + 1, q.anchor[1]]; }",
    );
    let built = crate::script::dom::PATH_LIST_BUILDS.with(|n| n.get()) - start;
    assert_eq!(built, 1, "the paths are listed once for 50 paint, direction and point edits");
    let out = log(&mut s, "var ps = app.activeDocument.pathItems; var n = ps.length; ps.rectangle(0, 0, 1, 1); vc.log([n, ps.length]);");
    assert_eq!(out, vec![json!([50, 51])], "a new path is listed");
}

#[test]
fn filled_and_stroked_true_give_the_new_art_paint() {
    let kinds = [
        json!({"color": "#00ff00"}),
        json!({"swatch": "Ink", "tint": 40}),
        json!({"gradient": {"kind": "radial", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
        json!({"swatch": "Dots"}),
    ];
    for fill in [true, false] {
        for params in &kinds {
            let (mut s, a) = doc_with_paints();
            s.execute(if fill { "paint.setFill" } else { "paint.setStroke" }, params).unwrap();
            let new_art = s.new_art();
            let want = if fill { new_art.fill_paint() } else { new_art.stroke_paint() };
            assert!(!matches!(want, Paint::None), "{params}: new art takes the paint");
            log(&mut s, if fill { "app.activeDocument.pathItems[0].filled = true;" } else { "app.activeDocument.pathItems[0].stroked = true;" });
            let n = node(&s, a);
            let got = if fill { n.appearance.fill_paint() } else { n.appearance.stroke_paint() };
            assert_eq!(crate::cmd::gradient::unplaced(&got), want, "fill {fill}, {params}");
        }
    }
}

#[test]
fn polarity_of_a_guide_reads_and_refuses_a_change() {
    let (mut s, _, _) = doc();
    log(&mut s, "app.activeDocument.pathItems[0].guides = true;");
    let before = art(&s);
    let out = log(&mut s, "var p = app.activeDocument.pathItems[0]; vc.log(p.polarity); p.polarity = PolarityValues.POSITIVE;");
    assert_eq!(out, vec![json!("PolarityValues.POSITIVE")]);
    let e = failure(&mut s, "app.activeDocument.pathItems[0].polarity = PolarityValues.NEGATIVE;");
    assert!(e.contains("Changing polarity on a guide is not available yet"), "{e}");
    // While guides are locked the error says so, and the value the guide has still changes nothing.
    s.set_guides_locked(true);
    log(&mut s, "app.activeDocument.pathItems[0].polarity = PolarityValues.POSITIVE;");
    let e = failure(&mut s, "app.activeDocument.pathItems[0].polarity = PolarityValues.NEGATIVE;");
    assert!(e.contains("guides are locked"), "{e}");
    assert_eq!(art(&s), before);
}

#[test]
fn selecting_a_point_of_a_guide_throws_while_guides_are_locked() {
    let (mut s, a, _) = doc();
    log(&mut s, "app.activeDocument.pathItems[0].guides = true;");
    s.set_guides_locked(true);
    let e = failure(&mut s, "app.activeDocument.pathItems[0].pathPoints[0].selected = PathPointSelection.ANCHORPOINT;");
    assert!(e.contains("guides are locked"), "{e}");
    assert!(!s.active().unwrap().selection.contains(a));
}

#[test]
fn assigning_guides_throws_in_both_directions_while_guides_are_locked() {
    let (mut s, a, b) = doc();
    log(&mut s, "app.activeDocument.pathItems[0].guides = true;");
    assert!(is_guide(&s, a));
    s.set_guides_locked(true);
    let steps = undo_steps(&s);
    let e = failure(&mut s, "app.activeDocument.pathItems[0].guides = false;");
    assert!(e.contains("guides are locked"), "{e}");
    let e = failure(&mut s, "app.activeDocument.pathItems[1].guides = true;");
    assert!(e.contains("guides are locked"), "{e}");
    assert_eq!((is_guide(&s, a), is_guide(&s, b), undo_steps(&s)), (true, false, steps));
    log(&mut s, "var ps = app.activeDocument.pathItems; ps[0].guides = true; ps[1].guides = false;");
    assert_eq!((is_guide(&s, a), is_guide(&s, b), undo_steps(&s)), (true, false, steps), "a value the path has runs no command");
}

/// Reading and moving each point of a path with many subpaths works out where the subpaths' points
/// start a few times for the whole loop, not once or more for each point.
#[test]
fn reading_and_moving_points_counts_the_subpaths_a_few_times() {
    let (mut s, _, _) = doc();
    let d: String = (0..500).map(|i| format!("M{x} 10 L{x} 20 ", x = i % 300)).collect();
    let id = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    crate::script::LAYOUTS_BUILT.with(|n| n.set(0));
    let out = log(
        &mut s,
        "var pp = app.activeDocument.pathItems[0].pathPoints;\
         for (var i = 0; i < pp.length; i++) { var q = pp[i]; q.anchor = [q.anchor[0], q.anchor[1] + 1]; }\
         vc.log(pp.length);",
    );
    assert_eq!(out, vec![json!(1000)]);
    let built = crate::script::LAYOUTS_BUILT.with(std::cell::Cell::get);
    assert!(built < 10, "{built} layouts for 1000 points");
    let n = node(&s, id);
    let ys: Vec<f64> = n.path_data().unwrap().subpaths.iter().flat_map(|sp| &sp.anchors).map(|an| an.p.y).collect();
    assert_eq!(ys.len(), 1000);
    assert!(ys.iter().all(|&y| y == 9.0 || y == 19.0), "every point moved up");
}
