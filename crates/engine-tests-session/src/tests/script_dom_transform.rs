//! The script object model: a page item's `translate`, `rotate`, `resize` and `transform`.

use serde_json::{Value, json};

use crate::*;

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap())
}

/// A 400 × 300 pt document with a 30 × 40 pt rectangle above a 50 × 50 pt one, so that `pageItems`
/// (topmost first) lists the 30 × 40 pt one first.
fn doc() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let b = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    (s, a, b)
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

/// The numbers of a logged array, or a logged number as one.
fn numbers(v: &Value) -> Vec<f64> {
    match v.as_array() {
        Some(a) => a.iter().map(|n| n.as_f64().unwrap()).collect(),
        None => vec![v.as_f64().unwrap()],
    }
}

fn close(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
}

#[test]
fn translate_moves_by_the_offsets_with_y_up_in_one_undo_step() {
    let (mut s, a, _) = doc();
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var i = app.activeDocument.pageItems[0]; var l = i.left, t = i.top;\
         i.translate(10, 0); vc.log([i.left - l, i.top - t]);\
         i.translate(0, 10); vc.log([i.left - l, i.top - t]);\
         app.coordinateSystem = CoordinateSystem.ARTBOARDCOORDINATESYSTEM; var t2 = i.top;\
         i.translate(0, 5); vc.log(i.top - t2);",
    );
    assert!(close(&numbers(&out[0]), &[10.0, 0.0]), "{out:?}");
    assert!(close(&numbers(&out[1]), &[10.0, 10.0]), "{out:?}");
    // With Y down from the artboard's top, a move up reads as a smaller top.
    assert!(close(&numbers(&out[2]), &[-5.0]), "{out:?}");
    assert_eq!(undo_steps(&s), steps + 1, "one undo step for the run");
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.active().unwrap().doc.bounds_of(&[a], false).unwrap();
    assert!(close(&[r.x0, r.y0], &[10.0, 20.0]), "{r:?}");
}

#[test]
fn rotate_turns_counterclockwise_about_the_center_or_the_named_point() {
    let (mut s, a, b) = doc();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let out = log(
        &mut s,
        "var g = app.activeDocument.pageItems[0], r = g.geometricBounds; vc.log(g.typename);\
         vc.log([g.width, g.height, (r[0] + r[2]) / 2, (r[1] + r[3]) / 2]);\
         g.rotate(90); r = g.geometricBounds; vc.log([g.width, g.height, (r[0] + r[2]) / 2, (r[1] + r[3]) / 2]);",
    );
    assert_eq!(out[0], json!("GroupItem"));
    let (before, after) = (numbers(&out[1]), numbers(&out[2]));
    // The width and height trade places, and the center stays.
    assert!(close(&after, &[before[1], before[0], before[2], before[3]]), "{before:?} {after:?}");

    // A positive angle about the bottom-left corner swings a rectangle to the left of that corner.
    let (mut s, _, _) = doc();
    let out = log(
        &mut s,
        "var i = app.activeDocument.pageItems[0]; vc.log(i.geometricBounds);\
         i.rotate(90, true, true, true, true, Transformation.BOTTOMLEFT); vc.log(i.geometricBounds);",
    );
    let (b0, b1) = (numbers(&out[0]), numbers(&out[1]));
    // [left, top, right, bottom], Y up: the 30 pt wide side now stands up, and the 40 pt tall side
    // lies to the left.
    assert!(close(&b1, &[b0[0] - 40.0, b0[3] + 30.0, b0[0], b0[3]]), "{b0:?} {b1:?}");
}

#[test]
fn resize_scales_about_the_center_and_line_widths_follow_their_argument() {
    let (mut s, _, _) = doc();
    let out = log(
        &mut s,
        "var p = app.activeDocument.pageItems, i = p[0], j = p[1];\
         function stroke(o) { return (o.visibleBounds[2] - o.visibleBounds[0]) - o.width; }\
         var r = i.geometricBounds, s0 = stroke(i); i.resize(50, 50); var q = i.geometricBounds;\
         vc.log([i.width, i.height, (q[0] + q[2]) - (r[0] + r[2]), (q[1] + q[3]) - (r[1] + r[3]), stroke(i) - s0]);\
         var s1 = stroke(j); j.resize(50, 50, true, true, true, true, 50); vc.log([s0, stroke(j) / s1]);",
    );
    let first = numbers(&out[0]);
    assert!(close(&first, &[15.0, 20.0, 0.0, 0.0, 0.0]), "{first:?}");
    let second = numbers(&out[1]);
    assert!(second[0] > 0.0, "the rectangles have a stroke: {second:?}");
    assert!(close(&second[1..], &[0.5]), "{second:?}");
    // On a path, any other line width sets the stroke weight to that percent of what it was.
    let out = log(
        &mut s,
        "var i = app.activeDocument.pageItems[0], w = i.strokeWidth; i.resize(50, 50, true, true, true, true, 70); vc.log(i.strokeWidth / w);",
    );
    assert!(close(&numbers(&out[0]), &[0.7]), "{out:?}");
    // On a group, a line width that is neither 100 nor the scale itself is refused.
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let e = failure(&mut s, "app.activeDocument.pageItems[0].resize(50, 50, true, true, true, true, 70);");
    assert!(e.contains("changeLineWidths") && e.contains("not available yet"), "{e}");
}

#[test]
fn a_line_width_of_the_scale_itself_keeps_a_path_stroke_within_1000_points() {
    let (mut s, _, _) = doc();
    log(&mut s, "app.activeDocument.pageItems[0].strokeWidth = 600;");
    let before = s.active().unwrap().doc.clone();
    let steps = undo_steps(&s);
    for call in ["resize(200, 200, true, true, true, true, 200)", "transform(app.getScaleMatrix(200), true, true, true, true, 200)"] {
        let e = failure(&mut s, &format!("app.activeDocument.pageItems[0].{call};"));
        assert!(e.contains("more than 1000 points"), "{call}: {e}");
    }
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(*s.active().unwrap().doc, *before);
    // A scale that keeps the weight within the limit still scales it.
    let out = log(&mut s, "var i = app.activeDocument.pageItems[0]; i.resize(150, 150, true, true, true, true, 150); vc.log(i.strokeWidth);");
    assert!(close(&numbers(&out[0]), &[900.0]), "{out:?}");

    // The lower stroke must stay within the limit too.
    let (mut s, a, _) = doc();
    s.execute("stroke.set", &json!({"id": a.0, "weight": 600})).unwrap();
    s.execute("appearance.addStroke", &json!({"id": a.0})).unwrap();
    log(&mut s, "app.activeDocument.pageItems[0].strokeWidth = 1;");
    let before = s.active().unwrap().doc.clone();
    let steps = undo_steps(&s);
    let e = failure(&mut s, "app.activeDocument.pageItems[0].resize(200, 200, true, true, true, true, 200);");
    assert!(e.contains("more than 1000 points"), "{e}");
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(*s.active().unwrap().doc, *before);

    // A nonfinite scale must not turn a zero-width stroke into NaN.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    log(&mut s, "var n = app.activeDocument.pathItems.add(); n.strokeWidth = 0;");
    let before = s.active().unwrap().doc.clone();
    let steps = undo_steps(&s);
    let e = failure(&mut s, "app.activeDocument.pathItems[0].resize(1e202, 1e202, true, true, true, true, 1e202);");
    assert!(e.contains("more than 1000 points"), "{e}");
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(*s.active().unwrap().doc, *before);
}

#[test]
fn an_empty_path_takes_any_transformation_about_any_point() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    log(&mut s, "app.activeDocument.pathItems.add();");
    let out = log(
        &mut s,
        "var n = app.activeDocument.pathItems[0]; n.rotate(30); n.rotate(30, true, true, true, true, Transformation.TOPLEFT);\
         n.resize(50, 200); n.resize(50, 50, true, true, true, true, 100, Transformation.BOTTOM);\
         n.transform(app.getRotationMatrix(45)); n.rotate(30, true, true, true, true, Transformation.DOCUMENTORIGIN);\
         vc.log(n.pathPoints.length);",
    );
    assert_eq!(out, vec![json!(0)]);
    // Its stroke weight still scales with the transformation.
    let out = log(
        &mut s,
        "var n = app.activeDocument.pathItems[0]; n.strokeWidth = 10; n.resize(200, 200, true, true, true, true, 200); vc.log(n.strokeWidth);",
    );
    assert!(close(&numbers(&out[0]), &[20.0]), "{out:?}");
    let e = failure(&mut s, "app.activeDocument.pathItems[0].rotate(30, true, true, true, true, 'x');");
    assert!(e.contains("Transformation value"), "{e}");
}

#[test]
fn transform_applies_a_matrix_record_about_the_center() {
    let (mut s, _, _) = doc();
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var i = app.activeDocument.pageItems[0], r = i.geometricBounds;\
         i.transform(app.getRotationMatrix(45)); var q = i.geometricBounds;\
         vc.log([i.width, i.height, (q[0] + q[2]) - (r[0] + r[2]), (q[1] + q[3]) - (r[1] + r[3])]);\
         var l = i.left; i.transform(app.getTranslationMatrix(5, 0)); vc.log(i.left - l);",
    );
    let side = 70.0 / 2f64.sqrt();
    assert!(close(&numbers(&out[0]), &[side, side, 0.0, 0.0]), "{out:?}");
    assert!(close(&numbers(&out[1]), &[5.0]), "{out:?}");
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn transforms_that_change_nothing_add_no_undo_step() {
    let (mut s, _, _) = doc();
    let steps = undo_steps(&s);
    log(
        &mut s,
        "var i = app.activeDocument.pageItems[0]; i.translate(); i.translate(0, 0); i.rotate(0); i.rotate(360);\
         i.resize(100, 100); i.transform(app.getIdentityMatrix()); i.translate(10, 0, false, false, false, false);\
         i.translate(7000000, 0, false, false, false, false);\
         i.transform(app.getScaleMatrix(Math.pow(2, 600) * 100), false, false, false, false, 100);",
    );
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn a_scale_whose_square_is_too_large_for_a_number_keeps_its_own_line_width() {
    let (mut s, _, _) = doc();
    let call = "app.activeDocument.pageItems[0].transform(app.getScaleMatrix(Math.pow(2, 600) * 100), false, false, false, false, 70);";
    let e = failure(&mut s, call);
    assert!(e.contains("other than 100 or the scale itself"), "{e}");
}

#[test]
fn a_line_width_of_zero_is_not_the_scale_itself_however_small_the_scale() {
    let (mut s, _, _) = doc();
    let call = "app.activeDocument.pageItems[0].transform(app.getScaleMatrix(1e-10), true, false, true, false, 0);";
    let e = failure(&mut s, call);
    assert!(e.contains("other than 100 or the scale itself"), "{e}");
    // A positive request still matches a tiny scale of its own.
    log(&mut s, "app.activeDocument.pageItems[0].transform(app.getScaleMatrix(1e-10), true, false, true, false, 1e-10);");
}

#[test]
fn an_offset_past_the_canvas_is_taken_when_the_call_moves_nothing() {
    let (mut s, _, _) = doc();
    let before = s.active().unwrap().doc.clone();
    log(&mut s, "app.activeDocument.pageItems[0].translate(1e20, 0, false, false, false, false);");
    // The object uses no pattern, so moving patterns moves nothing either.
    log(&mut s, "app.activeDocument.pageItems[0].translate(1e20, 0, false, true, false, true);");
    assert_eq!(*s.active().unwrap().doc, *before);
    let e = failure(&mut s, "app.activeDocument.pageItems[0].translate(Infinity, 0, false, false, false, false);");
    assert!(e.contains("finite number"), "{e}");
    let e = failure(&mut s, "app.activeDocument.pageItems[0].translate(1e20, 0);");
    assert!(e.contains("outside the canvas"), "{e}");
}

#[test]
fn a_move_too_small_to_round_away_moves_the_object() {
    let (mut s, _, _) = doc();
    let steps = undo_steps(&s);
    let out = log(&mut s, "var i = app.activeDocument.pageItems[0], l = i.left; i.translate(5e-13, 0); vc.log(i.left > l);");
    assert_eq!(out, vec![json!(true)]);
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn a_tiny_move_about_a_distant_center_moves_the_object() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // The center is at x = 100, where 1e-15 rounds away; the left edge at 0 keeps it.
    rect(&mut s, 0.0, 0.0, 200.0, 10.0);
    let out = log(
        &mut s,
        "var i = app.activeDocument.pageItems[0], l = i.left;\
         i.transform({mValueA: 1, mValueB: 0, mValueC: 0, mValueD: 1, mValueTX: 1e-15, mValueTY: 0}); vc.log(i.left > l);",
    );
    assert_eq!(out, vec![json!(true)]);
}

#[test]
fn a_scale_and_translation_about_the_center_straddle_the_origin() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let line = NodeId(s.execute("shape.line", &json!({"x1": 127, "y1": 0, "x2": 129, "y2": 0})).unwrap()["id"].as_u64().unwrap());
    log(
        &mut s,
        "app.activeDocument.pageItems[0].transform({mValueA: Math.pow(2, -55), mValueB: 0, mValueC: 0, mValueD: 1, mValueTX: -128, mValueTY: 0});",
    );
    let r = s.active().unwrap().doc.bounds_of(&[line], false).unwrap();
    assert!(r.x0 < 0.0 && r.x1 > 0.0, "{r:?}");
}

#[test]
fn a_clipped_object_moved_past_the_canvas_is_refused() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let far = rect(&mut s, 0.9 * crate::MAX_COORD, 0.0, 10.0, 10.0);
    let mask = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("select.set", &json!({"ids": [far.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let before = s.active().unwrap().doc.clone();
    let e = failure(&mut s, &format!("app.activeDocument.pageItems[0].translate({}, 0);", 0.2 * crate::MAX_COORD));
    assert!(e.contains("past the canvas"), "{e}");
    assert_eq!(s.active().unwrap().doc.node(far), before.node(far));
}

/// A Shaper group's bounds leave out its original shapes, so a move that keeps the shown face
/// inside the canvas while an original shape would go past it is refused, with nothing changed.
#[test]
fn a_shaper_group_whose_original_shapes_would_go_past_the_canvas_is_refused() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": []})).unwrap();
    for x in [0.0, 50.0] {
        s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": []})).unwrap();
        rect(&mut s, x, 50.0, 100.0, 100.0);
    }
    // The scribble inside the overlap removes the front rectangle's face; the face left runs from
    // 0 to 50, and the original shapes reach 150.
    let g = NodeId(s.execute("shaper.scribble", &json!({"points": [[65, 70], [85, 90], [65, 110], [85, 130]]})).unwrap()["id"].as_u64().unwrap());
    let r = s.active().unwrap().doc.bounds_of(&[g], false).unwrap();
    assert!(r.x1 < 100.0, "the bounds leave out the original shapes: {r:?}");
    let before = s.active().unwrap().doc.clone();
    let e = failure(&mut s, &format!("app.activeDocument.pageItems[0].translate({}, 0);", crate::MAX_COORD - r.x1 - 1.0));
    assert!(e.contains("past the canvas"), "{e}");
    assert_eq!(s.active().unwrap().doc.node(g), before.node(g));
}

#[test]
fn a_transformation_whose_bounds_reach_past_the_canvas_is_kept_when_the_art_does_not() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // A diagonal line through the origin, 0.6 of the canvas limit out each way.
    let a = 0.6 * crate::MAX_COORD;
    let line = NodeId(s.execute("shape.line", &json!({"x1": -a, "y1": a, "x2": a, "y2": -a})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    // On the page (Y down), x' = x + y about the center: the line becomes upright at x = 0, while
    // a corner of its bounds would go to 1.2 times the limit.
    log(
        &mut s,
        "var m = {mValueA: 1, mValueB: 0, mValueC: -1, mValueD: 1, mValueTX: 0, mValueTY: 0};\
         app.activeDocument.pageItems[0].transform(m);",
    );
    let r = s.active().unwrap().doc.bounds_of(&[line], false).unwrap();
    assert!(r.width() < 1e-6 && (r.height() - 2.0 * a).abs() < 1e-3, "{r:?}");
    // The same shear twice takes the line itself past the canvas.
    let e = failure(
        &mut s,
        "var m = {mValueA: 1, mValueB: 0, mValueC: -2, mValueD: 1, mValueTX: 0, mValueTY: 0};\
         app.activeDocument.pageItems[0].transform(m);",
    );
    assert!(e.contains("past the canvas"), "{e}");
}

#[test]
fn locked_art_and_art_on_a_locked_artboard_are_refused() {
    let (mut s, a, b) = doc();
    let before = s.active().unwrap().doc.clone();
    let steps = undo_steps(&s);
    for call in ["translate(5, 0)", "rotate(30)", "resize(50, 50)", "transform(app.getScaleMatrix(200))"] {
        let e = failure(&mut s, &format!("var i = app.activeDocument.pageItems[0]; i.locked = true; i.{call};"));
        assert!(e.contains(&format!("cannot transform locked objects: {}", a.0)), "{call}: {e}");
    }
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(*s.active().unwrap().doc, *before);
    // A group that holds a locked object is refused too.
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.setProps", &json!({"ids": [b.0], "locked": true})).unwrap();
    let (before, steps) = (s.active().unwrap().doc.clone(), undo_steps(&s));
    let e = failure(&mut s, "app.activeDocument.pageItems[0].translate(5, 0);");
    assert!(e.contains("cannot transform locked objects"), "{e}");
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(*s.active().unwrap().doc, *before);
    s.execute("object.setProps", &json!({"ids": [b.0], "locked": false})).unwrap();
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let e = failure(&mut s, "app.activeDocument.pageItems[1].rotate(45);");
    assert!(e.contains("cannot transform objects on a locked artboard"), "{e}");
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn bad_arguments_throw_and_change_nothing() {
    let (mut s, _, _) = doc();
    let before = s.active().unwrap().doc.clone();
    let steps = undo_steps(&s);
    for (call, says) in [
        ("rotate('x')", "angle must be a finite number"),
        ("rotate()", "angle must be a finite number"),
        ("resize(50)", "scaleY must be a finite number"),
        ("resize(0, 50)", "must not be 0"),
        ("resize(50, 50, true, true, true, true, -1)", "changeLineWidths must not be negative"),
        ("transform({})", "transformationMatrix must be a Matrix"),
        ("transform(app.getScaleMatrix(0))", "singular"),
        ("translate(1, 0, 'yes')", "transformObjects must be true or false"),
        ("translate(7000000, 0)", "past the canvas"),
        ("translate('x')", "deltaX must be a finite number"),
        ("translate(NaN)", "is not a finite number"),
        ("rotate(5, true, false, false)", "changeFillGradients different from changePositions"),
        ("rotate(5, true, true, true, false)", "changeFillPatterns and changeStrokePattern"),
        // Left out, the stroke pattern follows the Transform Pattern Tiles preference (off), and
        // gradients default to true.
        ("rotate(5, true, true)", "changeFillPatterns and changeStrokePattern"),
        ("translate(10, 0, false)", "transformFillGradients different from transformObjects"),
        ("rotate(5, true, true, true, true, 'Transformation.NOPE')", "Transformation value"),
        ("rotate(5, true, true, true, true, 3)", "Transformation value"),
        ("resize(1e9, 1e9)", "past the canvas"),
        // Stroke weights cannot scale while the object stays where it is.
        ("resize(50, 50, false, false, false, false, 50)", "with changePositions false is not available yet"),
    ] {
        let e = failure(&mut s, &format!("app.activeDocument.pageItems[0].{call};"));
        assert!(e.contains(says), "{call}: {e}");
    }
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(*s.active().unwrap().doc, *before);
    // A deleted object is stale before its arguments are used.
    let e = failure(&mut s, "var i = app.activeDocument.pageItems[0]; i.remove(); i.rotate(10);");
    assert!(e.contains("Stale page item"), "{e}");
}
