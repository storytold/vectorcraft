//! `TextFrame.textPath` and the `TextPath` of the script object model: the points, the box and the
//! paint of the path of area type and type on a path, and the commands that change them.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{AreaFit, Node, TextKind, TextObject};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

const PATH: &str = "var t = app.activeDocument.textFrames[0], p = t.textPath;";

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The numbers of the one array the run logged are `want`.
fn reads(s: &mut Session, source: &str, want: &[f64]) {
    let out = log(s, source);
    assert_eq!(out.len(), 1, "{source}: {out:?}");
    let got: Vec<f64> = out[0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert_eq!(got.len(), want.len(), "{source}: {got:?}");
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 1e-6, "{source}: {got:?} {want:?}");
    }
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn made(r: &Value) -> NodeId {
    NodeId(r["id"].as_u64().unwrap())
}

/// Area type in the rectangle from (10, 10) to (130, 100) of the document.
fn area_type(s: &mut Session) -> NodeId {
    made(&s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Area", "size": 12, "area": {"width": 120, "height": 90}})).unwrap())
}

/// Type on an open path from (50, 50) through (150, 50) to (150, 250).
fn path_type(s: &mut Session) -> NodeId {
    let anchors = json!([{"x": 50, "y": 50}, {"x": 150, "y": 50}, {"x": 150, "y": 250}]);
    let path = made(&s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap());
    made(&s.execute("text.createInPath", &json!({"path": path.0, "mode": "onPath", "text": "Path"})).unwrap())
}

fn point_type(s: &mut Session) -> NodeId {
    made(&s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Point", "size": 12})).unwrap())
}

fn type_of(s: &Session, id: NodeId) -> TextObject {
    match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

fn outline(s: &Session, id: NodeId) -> PathData {
    type_of(s, id).type_path_outline().unwrap()
}

/// The box of the type path is `want`.
fn boxed(s: &Session, id: NodeId, want: Rect) {
    let got = outline(s, id).bounds().unwrap();
    for (g, w) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
        assert!((g - w).abs() < 1e-6, "{got:?} {want:?}");
    }
}

/// Changes the node `id` of the document directly.
fn change(s: &mut Session, id: NodeId, f: impl FnOnce(&mut Node)) {
    f(Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap());
}

/// `source` changes the document in one undo step.
fn one_step(s: &mut Session, source: &str) {
    let before = undo_steps(s);
    run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert_eq!(undo_steps(s), before + 1, "{source}");
}

/// `source` runs and leaves the document and its undo history as they are.
fn no_step(s: &mut Session, source: &str) {
    let (before, doc) = (undo_steps(s), s.active().unwrap().doc.clone());
    run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert_eq!(undo_steps(s), before, "{source}");
    assert_eq!(s.active().unwrap().doc, doc, "{source}");
}

/// `source` throws an error that holds `part` and leaves the document and its undo history as
/// they are.
fn refused(s: &mut Session, source: &str, part: &str) {
    let (before, doc) = (undo_steps(s), s.active().unwrap().doc.clone());
    let e = run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string();
    assert!(e.contains(part), "{source}: {e}");
    assert_eq!(undo_steps(s), before, "{source}");
    assert_eq!(s.active().unwrap().doc, doc, "{source}");
}

#[test]
fn the_text_path_reads_as_an_object_of_the_frame() {
    let mut s = new_doc();
    area_type(&mut s);
    let source = format!(
        "{PATH} vc.log([p.typename, String(p), p.parent.typename, p.pathPoints.typename, p.pathPoints.parent.typename, p.pathPoints[0].parent.typename]);\
         vc.log([p.closed, p.editable, 'textPath' in t, p.pathPoints.length]);"
    );
    assert_eq!(
        log(&mut s, &source),
        [json!(["TextPath", "[TextPath]", "Layer", "PathPoints", "TextPath", "TextPath"]), json!([true, true, true, 4])]
    );
    // Clockwise on the page, as a rectangle path's area reads.
    reads(&mut s, &format!("{PATH} vc.log([p.area]);"), &[120.0 * 90.0]);
    path_type(&mut s);
    let points = "var out = []; for (var i = 0; i < p.pathPoints.length; i++) out = out.concat(p.pathPoints[i].anchor); vc.log(out);";
    reads(&mut s, &format!("{PATH} {points}"), &[50.0, 350.0, 150.0, 350.0, 150.0, 150.0]);
    assert_eq!(log(&mut s, &format!("{PATH} vc.log(p.closed);")), [json!(false)]);
}

#[test]
fn moving_a_point_reshapes_the_type_path_and_keeps_the_type() {
    let mut s = new_doc();
    let id = path_type(&mut s);
    let runs = type_of(&s, id).runs;
    // Two points are written together.
    one_step(&mut s, &format!("{PATH} p.pathPoints[0].anchor = [40, 350]; p.pathPoints[2].anchor = [150, 100]; vc.log(p.pathPoints[0].anchor);"));
    boxed(&s, id, Rect::new(40.0, 50.0, 150.0, 300.0));
    assert_eq!(type_of(&s, id).runs, runs);
    no_step(&mut s, &format!("{PATH} p.pathPoints[0].anchor = p.pathPoints[0].anchor;"));
    let id = area_type(&mut s);
    one_step(
        &mut s,
        &format!("{PATH} var q = p.pathPoints; for (var i = 0; i < q.length; i++) if (q[i].anchor[0] > 100) q[i].anchor = [210, q[i].anchor[1]];"),
    );
    boxed(&s, id, Rect::new(10.0, 10.0, 210.0, 100.0));
}

#[test]
fn points_are_added_removed_and_replaced() {
    let mut s = new_doc();
    let id = path_type(&mut s);
    one_step(&mut s, &format!("{PATH} p.pathPoints.add().anchor = [50, 150]; p.closed = true;"));
    let path = outline(&s, id);
    assert_eq!((path.subpaths.len(), path.subpaths[0].anchors.len(), path.subpaths[0].closed), (1, 4, true));
    let stale = "var first = p.pathPoints[0]; p.pathPoints[3].remove(); first.anchor;";
    refused(&mut s, &format!("{PATH} {stale}"), "Stale path point");
    one_step(&mut s, &format!("{PATH} p.pathPoints[3].remove(); p.closed = false;"));
    one_step(&mut s, &format!("{PATH} p.setEntirePath([[60, 300], [260, 300]]);"));
    let points: Vec<Point> = outline(&s, id).anchors().map(|(_, _, a)| a.p).collect();
    assert_eq!(points.len(), 2, "{points:?}");
    boxed(&s, id, Rect::new(60.0, 100.0, 260.0, 100.0));
    // The points can go and come back before they are written.
    one_step(&mut s, &format!("{PATH} p.pathPoints.removeAll(); p.pathPoints.add(); p.pathPoints.add().anchor = [90, 0];"));
    boxed(&s, id, Rect::new(0.0, 400.0, 90.0, 400.0));
}

#[test]
fn a_type_path_keeps_two_points() {
    let mut s = new_doc();
    path_type(&mut s);
    refused(&mut s, &format!("{PATH} p.setEntirePath([]);"), "setEntirePath needs at least 2 points");
    refused(&mut s, &format!("{PATH} p.setEntirePath([[1, 2]]);"), "setEntirePath needs at least 2 points");
    refused(&mut s, &format!("{PATH} p.pathPoints.removeAll();"), "at least two anchors in each subpath");
    refused(&mut s, &format!("{PATH} p.pathPoints[2].remove(); p.pathPoints[1].remove();"), "at least two anchors in each subpath");
    refused(&mut s, &format!("{PATH} p.pathPoints[0].anchor = [1e9, 0];"), "outside the canvas");
}

#[test]
fn position_and_size_change_the_path_alone() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    change(&mut s, id, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.area.fit = AreaFit::AutoHeight;
        }
    });
    let all = format!("{PATH} vc.log([p.left, p.top, p.width, p.height].concat(p.position));");
    reads(&mut s, &all, &[10.0, 390.0, 120.0, 90.0, 10.0, 390.0]);
    let runs = type_of(&s, id).runs;
    no_step(&mut s, &format!("{PATH} p.height = p.height;"));
    assert_eq!(type_of(&s, id).area.fit, AreaFit::AutoHeight);
    one_step(&mut s, &format!("{PATH} p.height = 45;"));
    assert_eq!(type_of(&s, id).area.fit, AreaFit::None);
    one_step(&mut s, &format!("{PATH} p.width = 240;"));
    one_step(&mut s, &format!("{PATH} p.position = [30, 380];"));
    boxed(&s, id, Rect::new(30.0, 20.0, 270.0, 65.0));
    one_step(&mut s, &format!("{PATH} p.left = 40; p.top = 370;"));
    boxed(&s, id, Rect::new(40.0, 30.0, 280.0, 75.0));
    assert_eq!(type_of(&s, id).runs, runs);
    no_step(&mut s, &format!("{PATH} p.width = p.width; p.height = p.height; p.left = p.left; p.top = p.top; p.position = p.position;"));
    for size in ["0", "-1", "4000000"] {
        refused(&mut s, &format!("{PATH} p.width = {size};"), "width must be more than 0");
        refused(&mut s, &format!("{PATH} p.height = {size};"), "height must be more than 0");
    }
    refused(&mut s, &format!("{PATH} p.width = NaN;"), "width");
    refused(&mut s, &format!("{PATH} p.width = 3999856; p.left = 3999000;"), "left would put the path outside the canvas");
    let id = path_type(&mut s);
    run(&mut s, &format!("{PATH} p.setEntirePath([[0, 100], [100, 100]]);")).unwrap();
    refused(&mut s, &format!("{PATH} p.height = 20;"), "the path has no height to scale");
    boxed(&s, id, Rect::new(0.0, 300.0, 100.0, 300.0));
}

/// The largest size is the same on an infinite canvas, whose coordinates reach further.
#[test]
fn an_infinite_canvas_keeps_the_largest_size() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    refused(&mut s, &format!("{PATH} p.width = 4000000;"), "width must be more than 0 and at most 3999856 points");
    one_step(&mut s, &format!("{PATH} p.width = 3999856; p.left = 3999000;"));
    boxed(&s, id, Rect::new(3999000.0, 10.0, 7998856.0, 100.0));
}

/// Auto Size follows the height along the frame's own axes: for a frame turned by a quarter, that is
/// the width of the path on the page.
#[test]
fn auto_size_of_a_turned_frame_ends_with_the_height_along_its_own_axes() {
    let mut s = new_doc();
    let area = json!({"x": 200, "y": 100, "text": "Area", "size": 12, "rotation": 90, "area": {"width": 120, "height": 90}});
    let id = made(&s.execute("text.create", &area).unwrap());
    change(&mut s, id, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.area.fit = AreaFit::AutoHeight;
        }
    });
    one_step(&mut s, &format!("{PATH} p.height = 60;"));
    assert_eq!(type_of(&s, id).area.fit, AreaFit::AutoHeight);
    one_step(&mut s, &format!("{PATH} p.width = 200;"));
    assert_eq!(type_of(&s, id).area.fit, AreaFit::None);
}

/// Reading `p.top` between two changes writes the points, so the frame is not a rectangle in
/// between. Its new height still turns Auto Size off, and a new width does not.
#[test]
fn auto_size_ends_with_a_height_set_one_point_at_a_time() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    change(&mut s, id, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.area.fit = AreaFit::AutoHeight;
        }
    });
    let points = "var q = p.pathPoints; p.top;";
    run(&mut s, &format!("{PATH} {points} q[1].anchor = [230, q[1].anchor[1]]; p.top; q[2].anchor = [230, q[2].anchor[1]];")).unwrap();
    assert_eq!(type_of(&s, id).area.fit, AreaFit::AutoHeight);
    run(&mut s, &format!("{PATH} {points} q[2].anchor = [230, p.top - 200]; q[3].anchor = [10, p.top - 200];")).unwrap();
    assert_eq!(type_of(&s, id).area.fit, AreaFit::None);
    boxed(&s, id, Rect::new(10.0, 10.0, 230.0, 210.0));
}

/// A gradient fitted to the frame stays fitted when the frame is flattened to a line and opened again.
#[test]
fn flattening_a_frame_keeps_its_gradient() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "typePaths": true, "gradient": {"kind": "linear"}})).unwrap();
    let paint = type_of(&s, id).type_path_paint;
    run(&mut s, &format!("{PATH} p.closed; p.setEntirePath([[10, 390], [130, 390], [130, 390], [10, 390]]);")).unwrap();
    boxed(&s, id, Rect::new(10.0, 10.0, 130.0, 10.0));
    assert_eq!(type_of(&s, id).type_path_paint, paint);
    run(&mut s, &format!("{PATH} p.width = 240;")).unwrap();
    boxed(&s, id, Rect::new(10.0, 10.0, 250.0, 10.0));
    assert_eq!(type_of(&s, id).type_path_paint, paint);
}

/// How far along the linear gradient from `start` to `end` the point `p` is: 0 at its start and 1 at its end.
fn along(p: Point, start: Point, end: Point) -> f64 {
    let vector = end - start;
    (p - start).dot(vector) / vector.hypot2()
}

/// A gradient placed on the type path moves and scales with the path: it keeps its start, and each
/// corner of the path keeps its color.
#[test]
fn a_placed_gradient_goes_with_the_path() {
    for area in [true, false] {
        let mut s = new_doc();
        let id = if area { area_type(&mut s) } else { path_type(&mut s) };
        let from = outline(&s, id).bounds().unwrap();
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
        s.execute("paint.setGradientGeom", &json!({"stroke": false, "start": [from.x0, from.y0], "end": [from.x1, from.y1]})).unwrap();
        run(&mut s, &format!("{PATH} p.position = [200, 300]; p.width = p.width * 2;")).unwrap();
        let to = Rect::new(200.0, 100.0, 200.0 + 2.0 * from.width(), 100.0 + from.height());
        boxed(&s, id, to);
        let t = type_of(&s, id);
        let Paint::Gradient(g) = t.type_path_paint.as_deref().unwrap().fill_paint() else { panic!("a gradient fill") };
        let g = g.geom.unwrap();
        assert!(g.start.distance(to.origin()) < 1e-6, "{g:?} {to:?}");
        let corners = |r: Rect| [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
        for (was, now) in corners(from).into_iter().zip(corners(to)) {
            let (was, now) = (along(was, from.origin(), Point::new(from.x1, from.y1)), along(now, g.start, g.end));
            assert!((was - now).abs() < 1e-6, "{was} {now} {g:?} {to:?}");
        }
    }
}

/// The frame of turned area type scales along the page's axes, and its placed gradient with it.
#[test]
fn a_placed_gradient_goes_with_a_turned_frame() {
    let mut s = new_doc();
    let area = json!({"x": 200, "y": 100, "text": "Area", "size": 12, "rotation": 30, "area": {"width": 120, "height": 90}});
    let id = made(&s.execute("text.create", &area).unwrap());
    let from = outline(&s, id).bounds().unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"stroke": false, "start": [from.x0, from.y0], "end": [from.x1, from.y0]})).unwrap();
    run(&mut s, &format!("{PATH} p.width = p.width * 2;")).unwrap();
    boxed(&s, id, Rect::new(from.x0, from.y0, from.x0 + 2.0 * from.width(), from.y1));
    let t = type_of(&s, id);
    let Paint::Gradient(g) = t.type_path_paint.as_deref().unwrap().fill_paint() else { panic!("a gradient fill") };
    let g = g.geom.unwrap();
    let end = Point::new(from.x0 + 2.0 * from.width(), from.y0);
    assert!(g.start.distance(from.origin()) < 1e-6 && g.end.distance(end) < 1e-6, "{g:?} {from:?}");
}

/// The pixel grid does not snap a type path, so its points wait to be written together there too.
#[test]
fn a_path_in_a_pixel_aligned_object_is_rebuilt_point_by_point() {
    let mut s = new_doc();
    let id = path_type(&mut s);
    change(&mut s, id, |n| n.extras_mut().pixel_aligned = true);
    one_step(&mut s, &format!("{PATH} p.pathPoints.removeAll(); p.pathPoints.add(); p.pathPoints.add().anchor = [90.25, 0];"));
    boxed(&s, id, Rect::new(0.0, 400.0, 90.25, 400.0));
}

/// Text that runs across the start of a closed path keeps its start bracket when the path opens,
/// and loses the end bracket, which would leave it no room. Text that starts at the end of a closed
/// path, which is its start, starts at the start of the open one.
#[test]
fn opening_a_path_drops_an_end_bracket_before_the_start() {
    let mut s = new_doc();
    let id = path_type(&mut s);
    run(&mut s, &format!("{PATH} p.closed = true;")).unwrap();
    for (ends, want) in [
        ((0.75, Some(0.25)), (0.75, None)),
        ((0.25, Some(0.25)), (0.25, None)),
        ((0.25, Some(0.25 + 5e-10)), (0.25, None)),
        ((0.25, Some(0.75)), (0.25, Some(0.75))),
        ((1.0, None), (0.0, None)),
        ((1.0 - 5e-10, None), (0.0, None)),
        ((1.0, Some(0.5)), (0.0, Some(0.5))),
    ] {
        change(&mut s, id, |n| {
            if let NodeKind::Text(t) = &mut n.kind
                && let TextKind::OnPath { start, end, .. } = &mut t.kind
            {
                (*start, *end) = ends;
            }
        });
        run(&mut s, &format!("{PATH} p.closed = false;")).unwrap();
        let TextKind::OnPath { start, end, .. } = type_of(&s, id).kind else { panic!("not type on a path") };
        assert_eq!((start, end), want, "{ends:?}");
        run(&mut s, &format!("{PATH} p.closed = true;")).unwrap();
    }
}

#[test]
fn paint_goes_to_the_type_path_and_not_to_the_characters() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    // Another object is selected, and new art has its own paint.
    let other = point_type(&mut s);
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let runs = type_of(&s, id).runs;
    let (selected, new_fill, new_stroke) = (s.active().unwrap().selection.clone(), s.new_art().fill_paint(), s.new_art().stroke_paint());
    let area = "var t = app.activeDocument.textFrames[1], p = t.textPath;";
    let state = "[p.filled, p.stroked, p.strokeWidth, p.fillOverprint, p.strokeOverprint, p.strokeDashes.length]";
    assert_eq!(log(&mut s, &format!("{area} vc.log({state});")), [json!([false, false, 0, false, false, 0])]);
    one_step(
        &mut s,
        &format!(
            "{area} var c = new RGBColor(); c.red = 255; p.fillColor = c; p.stroked = true; p.strokeColor = c; p.strokeWidth = 4;\
             p.strokeCap = StrokeCap.ROUNDENDCAP; p.strokeJoin = StrokeJoin.BEVELENDJOIN; p.strokeMiterLimit = 7;\
             p.strokeDashes = [6, 3]; p.strokeDashOffset = 2; p.fillOverprint = true; p.strokeOverprint = true;"
        ),
    );
    assert_eq!(log(&mut s, &format!("{area} vc.log({state});")), [json!([true, true, 4, true, true, 2])]);
    let options = "[p.strokeCap, p.strokeJoin, p.strokeMiterLimit, p.strokeDashOffset, p.fillColor.red, p.strokeColor.red]";
    assert_eq!(log(&mut s, &format!("{area} vc.log({options});")), [json!(["StrokeCap.ROUNDENDCAP", "StrokeJoin.BEVELENDJOIN", 7, 2, 255, 255])]);
    let t = type_of(&s, id);
    let paint = t.type_path_paint.as_deref().unwrap();
    assert!(!paint.fill_paint().is_none() && !paint.stroke_paint().is_none());
    assert_eq!(t.runs, runs);
    assert_eq!(s.active().unwrap().selection, selected);
    assert_eq!((s.new_art().fill_paint(), s.new_art().stroke_paint()), (new_fill, new_stroke));
    // The box leaves the stroke out.
    reads(&mut s, &format!("{area} vc.log([p.width, p.height]);"), &[120.0, 90.0]);
    no_step(
        &mut s,
        &format!("{area} p.filled = true; p.strokeWidth = 4; p.strokeDashes = [6, 3]; p.fillColor = p.fillColor; p.fillOverprint = true;"),
    );
    one_step(&mut s, &format!("{area} p.filled = false; p.stroked = false;"));
    assert_eq!(log(&mut s, &format!("{area} vc.log([p.filled, p.stroked]);")), [json!([false, false])]);
    refused(&mut s, &format!("{area} p.fillOverprint = false; p.fillOverprint = true;"), "no fill to overprint");
}

#[test]
fn type_without_a_path_and_gone_frames_throw() {
    let mut s = new_doc();
    let id = point_type(&mut s);
    refused(&mut s, "app.activeDocument.textFrames[0].textPath;", "TextFrame.textPath is for area type and type on a path only");
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let id = area_type(&mut s);
    refused(&mut s, &format!("{PATH} t.convertAreaObjectToPointObject(); p.width;"), "Stale page item");
    refused(&mut s, &format!("{PATH} var q = p.pathPoints; t.remove(); q.length;"), "Stale page item");
    refused(&mut s, &format!("{PATH} t.remove(); p.opacity;"), "Stale page item");
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    refused(&mut s, "app.activeDocument.textFrames[0].textPath;", "The path of type in perspective is not available yet");
}

#[test]
fn locked_and_hidden_frames_refuse_a_change() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    for lock in [true, false] {
        change(&mut s, id, |n| (n.locked, n.visible) = (lock, lock));
        assert_eq!(log(&mut s, &format!("{PATH} vc.log([p.editable, p.pathPoints.length]);")), [json!([false, 4])]);
        no_step(&mut s, &format!("{PATH} p.closed = true; p.filled = false;"));
        for edit in ["p.pathPoints[0].anchor = [0, 0]", "p.left = 0", "p.width = 50", "p.setEntirePath([[0, 0], [9, 9]])", "p.filled = true"] {
            refused(&mut s, &format!("{PATH} {edit};"), &format!("Cannot edit TextPath {}: it, or a layer", id.0));
        }
    }
}

/// The commands refuse the type path of a frame that is locked, hidden, in a locked layer or on a
/// locked artboard, as the script members do.
#[test]
fn commands_refuse_the_type_path_of_type_that_cannot_be_edited() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [id.0], "typePaths": true, "color": "#ff0000"})).unwrap();
    let layer = s.active().unwrap().doc.layers[0].id;
    let corners = [[0, 0], [90, 0], [90, 90], [0, 90]].map(|[x, y]| json!({"x": x, "y": y}));
    let edits = [
        ("path.setAnchors", json!({"id": id.0, "subpaths": [{"anchors": corners, "closed": true}]})),
        ("paint.setFill", json!({"ids": [id.0], "typePaths": true, "color": "#00ff00"})),
        ("paint.setStroke", json!({"id": id.0, "typePaths": true, "color": "#00ff00"})),
        ("stroke.set", json!({"ids": [id.0], "typePaths": true, "weight": 5})),
        ("object.setOverprint", json!({"ids": [id.0], "typePaths": true, "stroke": true})),
    ];
    let refuse = |s: &mut Session, state: &str| {
        let (steps, doc) = (undo_steps(s), s.active().unwrap().doc.clone());
        for (cmd, params) in &edits {
            let e = s.execute(cmd, params).map(|r| panic!("{state}, {cmd} ran: {r}")).unwrap_err().to_string();
            assert!(e.contains(&format!("object {} is hidden or locked, or on a locked artboard", id.0)), "{state}, {cmd}: {e}");
        }
        assert_eq!(undo_steps(s), steps, "{state}");
        assert_eq!(s.active().unwrap().doc, doc, "{state}");
    };
    change(&mut s, id, |n| n.locked = true);
    refuse(&mut s, "locked");
    change(&mut s, id, |n| (n.locked, n.visible) = (false, false));
    refuse(&mut s, "hidden");
    change(&mut s, id, |n| n.visible = true);
    change(&mut s, layer, |n| n.locked = true);
    refuse(&mut s, "in a locked layer");
    change(&mut s, layer, |n| n.locked = false);
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    refuse(&mut s, "on a locked artboard");
    s.execute("artboard.setProps", &json!({"index": 0, "locked": false})).unwrap();
    for (cmd, params) in &edits {
        let steps = undo_steps(&s);
        s.execute(cmd, params).unwrap();
        assert_eq!(undo_steps(&s), steps + 1, "{cmd}");
    }
}

/// The coordinate limit applies to the path on the page: the points of a frame scaled down to a
/// thousandth lie 5,000,000 pt out in the type's own space.
#[test]
fn set_anchors_limits_a_scaled_frame_on_the_page() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    change(&mut s, id, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.xf = craft_geom::Affine::scale(0.001);
        }
    });
    let square = |x: f64| {
        let corners = [(x, 0.0), (x + 10.0, 0.0), (x + 10.0, 10.0), (x, 10.0)].map(|(x, y)| json!({"x": x, "y": y}));
        json!({"id": id.0, "subpaths": [{"anchors": corners, "closed": true}]})
    };
    s.execute("path.setAnchors", &square(5000.0)).unwrap();
    boxed(&s, id, Rect::new(5000.0, 0.0, 5010.0, 10.0));
    let e = s.execute("path.setAnchors", &square(5e6)).unwrap_err().to_string();
    assert!(e.contains("would reach past the canvas"), "{e}");
    boxed(&s, id, Rect::new(5000.0, 0.0, 5010.0, 10.0));
}

#[test]
fn members_without_a_model_say_so() {
    let mut s = new_doc();
    area_type(&mut s);
    for name in ["clipping", "guides", "note", "polarity", "resolution"] {
        refused(&mut s, &format!("{PATH} p.{name};"), &format!("TextPath.{name} is not available yet"));
    }
}

/// Logs how many points are in `selectedPathPoints` and `selected` of the first and last point.
const SELECTED: &str = "vc.log([p.selectedPathPoints.length, p.pathPoints[0].selected, p.pathPoints[p.pathPoints.length - 1].selected]);";
const ANCHOR: &str = "PathPointSelection.ANCHORPOINT";
const NONE: &str = "PathPointSelection.NOSELECTION";

/// Names the first text frame of the `TextType` `kind` `t` and its path `p`.
fn path_of(kind: &str) -> String {
    format!("var f = app.activeDocument.textFrames, n = 0; while (f[n].kind != TextType.{kind}) n++; var t = f[n], p = t.textPath;")
}

fn selection(s: &Session) -> &vectorcraft_doc::Selection {
    &s.active().unwrap().selection
}

/// How many times the run ran each selection command.
fn select_calls(report: &Value) -> Vec<(String, u64)> {
    let commands = report["slowestCommands"].as_array().unwrap();
    commands
        .iter()
        .map(|c| (c["id"].as_str().unwrap().to_string(), c["calls"].as_u64().unwrap()))
        .filter(|(id, _)| id.starts_with("select."))
        .collect()
}

#[test]
fn the_points_of_a_type_path_read_as_selected_together() {
    for (make, points) in [(area_type as fn(&mut Session) -> NodeId, 4), (path_type, 3)] {
        let mut s = new_doc();
        let id = make(&mut s);
        let read = format!("{PATH} {SELECTED}");
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(log(&mut s, &read), [json!([0, NONE, NONE])]);
        for command in ["select.typePath", "select.set"] {
            s.execute(command, &json!({"ids": [id.0]})).unwrap();
            assert_eq!(log(&mut s, &read), [json!([points, ANCHOR, ANCHOR])], "{command}");
            no_step(&mut s, &read);
        }
        // Each is the point of `pathPoints` at its place.
        let same = "for (var i = 0; i < p.pathPoints.length; i++) vc.log(p.selectedPathPoints[i].anchor.join() == p.pathPoints[i].anchor.join());";
        assert_eq!(log(&mut s, &format!("{PATH} {same}")), vec![json!(true); points]);
        let group = made(&s.execute("object.group", &json!({"ids": [id.0]})).unwrap());
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        let before = selection(&s).clone();
        assert_eq!(log(&mut s, &read), [json!([points, ANCHOR, ANCHOR])]);
        run(&mut s, &format!("{PATH} p.pathPoints[0].selected = {ANCHOR};")).unwrap();
        assert_eq!(*selection(&s), before);
        let e = "NOSELECTION is not available yet on TextPath";
        refused(&mut s, &format!("{PATH} p.pathPoints[0].selected = {NONE};"), e);
        assert_eq!(*selection(&s), before);
    }
}

#[test]
fn selecting_a_point_selects_the_type_path_as_a_direct_selection_click_does() {
    // A corner of the frame, and the middle anchor of the path.
    for (make, at) in [(area_type as fn(&mut Session) -> NodeId, Point::new(10.0, 10.0)), (path_type, Point::new(150.0, 50.0))] {
        let mut s = new_doc();
        let id = make(&mut s);
        s.execute("select.none", &json!({})).unwrap();
        let steps = undo_steps(&s);
        let all = |to: &str| format!("{PATH} for (var i = 0; i < p.pathPoints.length; i++) p.pathPoints[i].selected = {to};");
        let r = run(&mut s, &all(ANCHOR)).unwrap();
        assert_eq!(select_calls(&r), [("select.typePath".to_string(), 1)], "one command selects every point");
        assert_eq!(selection(&s).objects, [id]);
        assert!(selection(&s).is_type_paths());
        assert_eq!(undo_steps(&s), steps);
        let by_script = selection(&s).clone();
        let r = run(&mut s, &all(NONE)).unwrap();
        assert_eq!(select_calls(&r), [("select.remove".to_string(), 1)]);
        assert!(selection(&s).is_empty() && !selection(&s).is_type_paths());
        assert_eq!(undo_steps(&s), steps);
        let r = run(&mut s, &all(NONE)).unwrap();
        assert!(select_calls(&r).is_empty(), "a value the points have runs no command: {r}");
        // The last value assigned to any point is the value of all.
        let mixed = format!("{PATH} p.pathPoints[1].selected = {ANCHOR}; {SELECTED} p.pathPoints[2].selected = {NONE}; {SELECTED}");
        let points = outline(&s, id).anchors().count();
        assert_eq!(log(&mut s, &mixed), [json!([points, ANCHOR, ANCHOR]), json!([0, NONE, NONE])]);
        let v = ViewInfo::default();
        s.select_tool("directSelection", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, at.x, at.y), v).unwrap();
        }
        assert_eq!(*selection(&s), by_script);
    }
}

#[test]
fn selecting_a_point_keeps_what_else_is_selected() {
    let mut s = new_doc();
    let area = area_type(&mut s);
    let on_path = path_type(&mut s);
    let one = |id: NodeId, to: &str| format!("{} p.pathPoints[1].selected = {to};", path_of(if id == area { "AREATEXT" } else { "PATHTEXT" }));
    s.execute("select.none", &json!({})).unwrap();
    // Type paths stay type paths next to each other.
    run(&mut s, &one(area, ANCHOR)).unwrap();
    run(&mut s, &one(on_path, ANCHOR)).unwrap();
    assert_eq!(selection(&s).objects, [area, on_path]);
    assert!(selection(&s).is_type_paths());
    run(&mut s, &one(area, NONE)).unwrap();
    assert_eq!(selection(&s).objects, [on_path]);
    assert!(selection(&s).is_type_paths());
    // Next to an anchor of a path, the type is added as an object and the anchor stays picked.
    let line = made(&s.execute("path.create", &json!({"anchors": [{"x": 300, "y": 300}, {"x": 400, "y": 300}], "closed": false})).unwrap());
    s.execute("select.anchorsMany", &json!({"items": [{"id": line.0, "anchors": [[0, 1]]}], "mode": "set"})).unwrap();
    let picked = selection(&s).anchors.clone();
    assert_eq!(picked.get(&line).map(|a| a.iter().copied().collect::<Vec<_>>()), Some(vec![(0, 1)]));
    run(&mut s, &one(area, ANCHOR)).unwrap();
    assert_eq!(selection(&s).objects, [line, area]);
    assert_eq!(selection(&s).anchors, picked);
    assert!(!selection(&s).is_type_paths());
    run(&mut s, &one(area, NONE)).unwrap();
    assert_eq!(selection(&s).objects, [line]);
    assert_eq!(selection(&s).anchors, picked);
}

#[test]
fn selecting_a_point_keeps_the_selected_ruler_guides() {
    let mut s = new_doc();
    let area = area_type(&mut s);
    let on_path = path_type(&mut s);
    s.execute("guide.add", &json!({"vertical": true, "pos": 500})).unwrap();
    let select = |to: &str| format!("{} p.pathPoints[1].selected = {to};", path_of("AREATEXT"));
    // With only a guide selected, the type is added as an object.
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    let guides = selection(&s).guides.clone();
    assert_eq!((guides.len(), selection(&s).len()), (1, 0));
    let r = run(&mut s, &select(ANCHOR)).unwrap();
    assert_eq!(select_calls(&r), [("select.add".to_string(), 1)]);
    assert_eq!(selection(&s).objects, [area]);
    assert_eq!(selection(&s).guides, guides);
    assert!(!selection(&s).is_type_paths());
    run(&mut s, &select(NONE)).unwrap();
    assert!(selection(&s).is_empty());
    assert_eq!(selection(&s).guides, guides);
    // With a guide and a type path, both types are then selected as objects.
    s.execute("select.typePath", &json!({"ids": [on_path.0]})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    assert!(selection(&s).is_type_paths());
    assert_eq!(selection(&s).guides, guides);
    run(&mut s, &select(ANCHOR)).unwrap();
    assert_eq!(selection(&s).objects, [on_path, area]);
    assert_eq!(selection(&s).guides, guides);
    assert!(!selection(&s).is_type_paths());
}

#[test]
fn selecting_a_point_in_a_document_in_the_back_changes_that_document() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let front = made(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap());
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    let source = |to: &str| format!("var p = app.documents[1].textFrames[0].textPath; p.pathPoints[0].selected = {to}; {SELECTED}");
    assert_eq!(log(&mut s, &source(ANCHOR)), [json!([4, ANCHOR, ANCHOR])]);
    assert_eq!(s.active_index(), Some(1));
    assert_eq!(selection(&s).objects, [front]);
    assert_eq!(s.documents()[0].selection.objects, [id]);
    assert!(s.documents()[0].selection.is_type_paths());
    assert_eq!(log(&mut s, &source(NONE)), [json!([0, NONE, NONE])]);
    assert_eq!(selection(&s).objects, [front]);
    assert!(s.documents()[0].selection.is_empty());
}

#[test]
fn each_threaded_frame_selects_its_own_points() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("text.thread.add", &json!({"from": id.0, "rect": [200, 10, 150, 60]})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let source = format!(
        "var f = app.activeDocument.textFrames; f[1].textPath.pathPoints[2].selected = {ANCHOR};\
         vc.log([f.length, f[0].textPath.selectedPathPoints.length, f[1].textPath.selectedPathPoints.length]);"
    );
    assert_eq!(log(&mut s, &source), [json!([2, 0, 4])]);
    assert_eq!(selection(&s).len(), 1);
}

#[test]
fn a_type_path_that_cannot_be_selected_refuses() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let select = format!("{PATH} p.pathPoints[0].selected = {ANCHOR};");
    let e = format!("Cannot select TextPath {}", id.0);
    for lock in [true, false] {
        change(&mut s, id, |n| (n.locked, n.visible) = (lock, lock));
        assert_eq!(log(&mut s, &format!("{PATH} {SELECTED}")), [json!([0, NONE, NONE])]);
        refused(&mut s, &select, &e);
        no_step(&mut s, &format!("{PATH} p.pathPoints[0].selected = {NONE};"));
    }
    change(&mut s, id, |n| (n.locked, n.visible) = (false, true));
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    refused(&mut s, &select, &e);
    s.execute("artboard.setProps", &json!({"index": 0, "locked": false})).unwrap();
    for handle in ["LEFTDIRECTION", "RIGHTDIRECTION", "LEFTRIGHTPOINT"] {
        refused(&mut s, &format!("{PATH} p.pathPoints[0].selected = PathPointSelection.{handle};"), "only anchor points can be selected");
    }
    refused(&mut s, &format!("{PATH} p.pathPoints[0].selected = true;"), "selected must be a PathPointSelection value");
    refused(&mut s, &format!("'use strict'; {PATH} p.selectedPathPoints = [];"), "'selectedPathPoints': it has only a getter");
    assert!(selection(&s).is_empty());
}

#[test]
fn a_type_path_is_selected_inside_the_isolated_group_only() {
    let mut s = new_doc();
    let area = area_type(&mut s);
    let on_path = path_type(&mut s);
    let group = made(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    s.execute("object.isolate", &json!({"id": group.0})).unwrap();
    let select = |kind: &str| format!("{} p.pathPoints[0].selected = {ANCHOR};", path_of(kind));
    refused(&mut s, &select("PATHTEXT"), &format!("Cannot select TextPath {}", on_path.0));
    assert!(selection(&s).is_empty());
    run(&mut s, &select("AREATEXT")).unwrap();
    assert_eq!(selection(&s).objects, [area]);
    assert!(selection(&s).is_type_paths());
    // A locked artboard protects the art in the isolated group too.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    assert_eq!(s.active().unwrap().isolation, Some(group));
    refused(&mut s, &select("AREATEXT"), &format!("Cannot select TextPath {}", area.0));
    assert!(selection(&s).is_empty());
}

#[test]
fn a_point_of_a_changed_or_gone_type_path_is_stale() {
    let mut s = new_doc();
    path_type(&mut s);
    // Before the change, the point and the path read as selected.
    let live = format!(
        "var q = p.pathPoints[2]; q.selected = {ANCHOR};\
         if (q.selected != {ANCHOR} || p.selectedPathPoints.length != 3) throw new Error('not selected');"
    );
    for use_it in ["q.selected".to_string(), format!("q.selected = {ANCHOR}")] {
        for (change, e) in [
            ("p.setEntirePath([[0, 0], [90, 0], [90, 90]]);", "Stale path point"),
            ("p.pathPoints[0].remove();", "Stale path point"),
            ("t.remove();", "Stale page item"),
        ] {
            refused(&mut s, &format!("{PATH} {live} {change} {use_it};"), e);
        }
    }
    refused(&mut s, &format!("{PATH} {live} t.remove(); p.selectedPathPoints;"), "Stale page item");
    assert_eq!(log(&mut s, &format!("{PATH} vc.log(p.pathPoints[3] === undefined);")), [json!(true)]);
}

/// Making a path selects it for a moment and puts the selection from before back.
#[test]
fn a_selected_type_path_stays_one_when_the_selection_is_put_back() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    one_step(&mut s, &format!("{PATH} p.pathPoints[0].selected = {ANCHOR}; app.activeDocument.pathItems.rectangle(300, 200, 20, 30);"));
    assert_eq!(selection(&s).objects, [id]);
    assert!(selection(&s).is_type_paths());
    // The document's `selection` selects the type itself, whose characters then take the paint.
    run(&mut s, &format!("{PATH} app.activeDocument.selection = [t];")).unwrap();
    assert_eq!(selection(&s).objects, [id]);
    assert!(!selection(&s).is_type_paths());
}

#[test]
fn selecting_the_frame_or_its_layer_selects_the_type_itself() {
    for assign in ["t.selected = true;", "app.activeDocument.layers[0].hasSelectedArtwork = true;"] {
        let mut s = new_doc();
        let id = area_type(&mut s);
        s.execute("guide.add", &json!({"vertical": true, "pos": 500})).unwrap();
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
        let guides = selection(&s).guides.clone();
        assert_eq!(guides.len(), 1);
        assert!(selection(&s).is_type_paths());
        let r = run(&mut s, &format!("{PATH} {assign}")).unwrap();
        assert_eq!(select_calls(&r), [("select.add".to_string(), 1)], "{assign}");
        assert_eq!(selection(&s).objects, [id], "{assign}");
        assert_eq!(selection(&s).guides, guides, "{assign}");
        assert!(!selection(&s).is_type_paths(), "{assign}");
        let r = run(&mut s, &format!("{PATH} {assign}")).unwrap();
        assert!(select_calls(&r).is_empty(), "the type is selected already: {r}");
    }
    // The other selected type path becomes its type too, and both stay selected in their order.
    let mut s = new_doc();
    let area = area_type(&mut s);
    let on_path = path_type(&mut s);
    s.execute("select.typePath", &json!({"ids": [area.0, on_path.0]})).unwrap();
    run(&mut s, &format!("{} t.selected = true;", path_of("PATHTEXT"))).unwrap();
    assert_eq!(selection(&s).objects, [area, on_path]);
    assert!(selection(&s).type_paths.is_empty());
}

/// Selecting a point of a type path leaves none of the text in it selected, also when the frame was
/// selected already, and deselecting it does too.
#[test]
fn selecting_a_point_ends_the_selection_of_the_text() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    for (to, objects) in [(ANCHOR, vec![id]), (NONE, vec![])] {
        let source = format!(
            "{PATH} var d = app.activeDocument; t.words[0].select(); vc.log(d.selection.typename);\
             p.pathPoints[0].selected = {to}; vc.log([d.selection instanceof Array, t.textSelection.length]);"
        );
        assert_eq!(log(&mut s, &source), [json!("TextRange"), json!([true, 0])], "{to}");
        assert_eq!(selection(&s).objects, objects, "{to}");
    }
}

/// Converting one of two selected type paths to point type leaves it without a type path, so both
/// come back as objects, next to the selected ruler guide.
#[test]
fn selected_type_paths_come_back_as_objects_once_one_has_no_path() {
    let mut s = new_doc();
    let area = area_type(&mut s);
    let on_path = path_type(&mut s);
    s.execute("guide.add", &json!({"vertical": true, "pos": 500})).unwrap();
    s.execute("select.typePath", &json!({"ids": [area.0, on_path.0]})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    let guides = selection(&s).guides.clone();
    assert_eq!(guides.len(), 1);
    assert!(selection(&s).is_type_paths());
    one_step(&mut s, &format!("{} t.convertAreaObjectToPointObject();", path_of("AREATEXT")));
    assert!(matches!(type_of(&s, area).kind, TextKind::Point));
    assert_eq!(selection(&s).objects, [area, on_path]);
    assert_eq!(selection(&s).guides, guides);
    assert!(!selection(&s).is_type_paths());
}

#[test]
fn even_odd_opacity_and_blend_mode_have_one_value() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    let read = "vc.log([t.opacity, t.blendingMode, p.evenodd, p.opacity, p.blendingMode]);";
    // The frame's opacity and blend mode are the frame's.
    let source = format!("{PATH} t.opacity = 40; t.blendingMode = BlendModes.MULTIPLY; {read}");
    assert_eq!(log(&mut s, &source), [json!([40, "BlendModes.MULTIPLY", false, 100, "BlendModes.NORMAL"])]);
    let same = "p.evenodd = false; p.opacity = 100; p.blendingMode = BlendModes.NORMAL;";
    no_step(&mut s, &format!("{PATH} {same}"));
    for (edit, e) in [
        ("p.evenodd = true", "TextPath.evenodd can only be false"),
        ("p.opacity = 50", "TextPath.opacity can only be 100"),
        ("p.blendingMode = BlendModes.MULTIPLY", "TextPath.blendingMode can only be BlendModes.NORMAL"),
        ("p.evenodd = 1", "evenodd must be true or false"),
        ("p.opacity = 101", "opacity must be from 0 to 100"),
        ("p.opacity = -1", "opacity must be from 0 to 100"),
        ("p.opacity = NaN", "TextPath.opacity: argument[0] is not a finite number"),
        ("p.opacity = '100'", "opacity must be a finite number"),
        ("p.blendingMode = 'BlendModes.OTHER'", "blendingMode needs a BlendModes value"),
        ("p.blendingMode = 0", "blendingMode needs a BlendModes value"),
        ("t.remove(); p.evenodd = false", "Stale page item"),
        ("t.remove(); p.blendingMode", "Stale page item"),
    ] {
        refused(&mut s, &format!("{PATH} {edit};"), e);
    }
    change(&mut s, id, |n| n.locked = true);
    assert_eq!(log(&mut s, &format!("{PATH} {read}")), [json!([40, "BlendModes.MULTIPLY", false, 100, "BlendModes.NORMAL"])]);
    no_step(&mut s, &format!("{PATH} {same}"));
}

#[test]
fn set_anchors_takes_the_path_of_type() {
    let mut s = new_doc();
    let point = point_type(&mut s);
    let id = path_type(&mut s);
    let path = |xs: &[f64]| json!([{"anchors": xs.iter().map(|x| json!({"x": x, "y": 80})).collect::<Vec<_>>(), "closed": false}]);
    let steps = undo_steps(&s);
    s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": path(&[10.0, 90.0])})).unwrap();
    boxed(&s, id, Rect::new(10.0, 80.0, 90.0, 80.0));
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": path(&[10.0, 90.0])})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    // A selected anchor the type path does not have leaves the selection, with no undo step.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 99]]})).unwrap();
    s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": path(&[10.0, 90.0])})).unwrap();
    let selected: Vec<_> = s.doc().unwrap().selection.anchors[&id].iter().copied().collect();
    assert_eq!((selected, undo_steps(&s)), (vec![(0, 1)], steps + 1));
    for (id, subpaths, part) in [
        (id, path(&[10.0]), "at least two anchors"),
        (id, json!([]), "at least two anchors"),
        (id, path(&[10.0, 5e6]), "past the canvas"),
        (point, path(&[10.0, 90.0]), "is not a path, area type or type on a path"),
    ] {
        let e = s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": subpaths})).unwrap_err().to_string();
        assert!(e.contains(part), "{subpaths}: {e}");
    }
    assert_eq!(undo_steps(&s), steps + 1);
    boxed(&s, id, Rect::new(10.0, 80.0, 90.0, 80.0));
}

/// The corners of `r` as the `subpaths` of `path.setAnchors`.
fn rect_anchors(r: Rect) -> Value {
    let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| json!({"x": x, "y": y}));
    json!([{"anchors": corners, "closed": true}])
}

/// Places the type `id` by `xf` with its frame the rectangle `r` of the document.
fn place_frame(s: &mut Session, id: NodeId, xf: Affine, r: Rect) {
    change(s, id, |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.xf = xf;
            t.kind = TextKind::Area { frame: PathData::from_bezpath(&r.to_path(0.1)).transformed(xf.inverse()) };
        }
    });
}

/// The canvas ends where the document's coordinates do, wherever the type itself is placed.
#[test]
fn a_frame_reaches_as_far_as_the_canvas_wherever_the_type_is_placed() {
    let start = Rect::new(-3_999_000.0, 10.0, -3_998_880.0, 100.0);
    for dx in [0.0, 100.0, -100.0] {
        let mut s = new_doc();
        let id = area_type(&mut s);
        place_frame(&mut s, id, Affine::translate((dx, 0.0)), start);
        s.execute("select.none", &json!({})).unwrap();
        let near = Rect::new(-3_999_950.0, 10.0, -3_999_830.0, 100.0);
        s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": rect_anchors(near)})).unwrap();
        boxed(&s, id, near);
        // 50 pt are left to the edge of the canvas.
        let e = s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "dx": -60, "dy": 0})).unwrap_err().to_string();
        assert!(e.contains("past the canvas"), "{dx}: {e}");
        boxed(&s, id, near);
        s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "dx": -40, "dy": 0})).unwrap();
        boxed(&s, id, Rect::new(-3_999_990.0, 10.0, -3_999_830.0, 100.0));
    }
}

/// Auto Size has the room that is left to the edge of the canvas in the document.
#[test]
fn auto_size_fits_a_frame_near_the_edge_of_the_canvas() {
    let start = Rect::new(10.0, 3_999_900.0, 130.0, 3_999_990.0);
    let mut heights = Vec::new();
    for dy in [0.0, -2000.0] {
        let mut s = new_doc();
        let id = area_type(&mut s);
        place_frame(&mut s, id, Affine::translate((0.0, dy)), start);
        s.execute("text.areaOptions", &json!({"ids": [id.0], "fit": "autoHeight"})).unwrap();
        let b = outline(&s, id).bounds().unwrap();
        assert!((b.y0 - start.y0).abs() < 1e-6 && b.height() < 30.0, "{dy}: one line is lower than the frame was: {b:?}");
        heights.push(b.height());
    }
    assert!((heights[0] - heights[1]).abs() < 1e-6, "{heights:?}");
}

/// A placed gradient follows a type path that gets a million times smaller, and stays where it is
/// when the path becomes a line, or nearly one, which has no scale to follow.
#[test]
fn a_placed_gradient_goes_with_a_path_that_gets_very_small() {
    const LARGE: f64 = 1_048_576.0;
    for area in [true, false] {
        let mut s = new_doc();
        let id = if area { area_type(&mut s) } else { path_type(&mut s) };
        let set = |s: &mut Session, w: f64, h: f64| {
            s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": rect_anchors(Rect::new(0.0, 0.0, w, h))})).unwrap();
        };
        let end = |s: &Session| {
            let t = type_of(s, id);
            let Paint::Gradient(g) = t.type_path_paint.as_deref().unwrap().fill_paint() else { panic!("a gradient fill") };
            g.geom.unwrap().end
        };
        set(&mut s, LARGE, LARGE);
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
        s.execute("paint.setGradientGeom", &json!({"stroke": false, "start": [0, 0], "end": [LARGE, LARGE]})).unwrap();
        // Flat but for 0.0005 pt, and back.
        for h in [5e-4, LARGE] {
            set(&mut s, LARGE, h);
            assert!(end(&s).distance(Point::new(LARGE, LARGE)) < 1e-6, "area {area}, {h} high: {:?}", end(&s));
        }
        set(&mut s, 1.0, 1.0);
        assert!(end(&s).distance(Point::new(1.0, 1.0)) < 1e-6, "area {area}: {:?}", end(&s));
        set(&mut s, 1.0, 0.0);
        assert!(end(&s).distance(Point::new(1.0, 1.0)) < 1e-6, "area {area}, a line: {:?}", end(&s));
    }
}

#[test]
fn type_paths_aims_paint_commands_by_id() {
    let mut s = new_doc();
    let point = point_type(&mut s);
    let id = path_type(&mut s);
    let runs = type_of(&s, id).runs;
    s.execute("paint.setFill", &json!({"ids": [id.0], "typePaths": true, "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"id": id.0, "typePaths": true, "color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [id.0], "typePaths": true, "weight": 3})).unwrap();
    let set = json!({"ids": [id.0], "typePaths": true, "stroke": true});
    assert_eq!(s.execute("object.setOverprint", &set).unwrap()["changed"], json!(1));
    assert_eq!(s.execute("object.setOverprint", &set).unwrap()["changed"], json!(0));
    let t = type_of(&s, id);
    let paint = t.type_path_paint.as_deref().unwrap();
    let stroke = paint.stroke().unwrap();
    assert!(matches!(stroke.paint, Paint::Solid { .. }) && paint.fill_paint().is_none());
    assert_eq!((stroke.width, stroke.overprint), (3.0, true));
    assert_eq!(t.runs, runs);
    for (cmd, mut params) in [
        ("paint.setFill", json!({"none": true})),
        ("paint.setStroke", json!({"none": true})),
        ("stroke.set", json!({"weight": 1})),
        ("object.setOverprint", json!({"stroke": false})),
        ("appearance.setItem", json!({"index": 0, "opacity": 40})),
    ] {
        let doc = crate::cmd::find_command(cmd).unwrap().params;
        assert!(crate::cmd::params::takes_key(doc, "typePaths"), "{cmd} names the key among its params: {doc}");
        params["typePaths"] = json!(true);
        s.execute("select.none", &json!({})).unwrap();
        let e = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(e.contains("needs ids or id"), "{cmd}: {e}");
        params["ids"] = json!([id.0, point.0]);
        let e = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(e.contains(&format!("object {} is not area type or type on a path", point.0)), "{cmd}: {e}");
        params["ids"] = json!([id.0]);
        params["target"] = json!("invalid");
        let e = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(e.contains("`target` must be"), "{cmd}: {e}");
    }
    assert_eq!(type_of(&s, id), t);
}

/// `object.setOverprint` with `typePaths` and `aligned` changes the row of each type path equal to the
/// first one's `item`, wherever it is in that path's stack. Without `aligned` the row must be at the
/// same place in each.
#[test]
fn an_aligned_overprint_edit_of_type_paths_finds_each_ones_equal_row() {
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, StrokeLayer};
    let mut s = new_doc();
    let (a, b) = (area_type(&mut s), path_type(&mut s));
    let black = || Paint::solid(vectorcraft_color::Color::BLACK);
    let fill = || AppearanceItem::Fill(FillLayer::new(black()));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(black(), 2.0));
    for (id, items) in [(a, vec![stroke, fill()]), (b, vec![fill(), fill()])] {
        change(&mut s, id, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
            t.type_path_paint = Some(Box::new(Appearance { items, ..Default::default() }));
        });
    }
    let overprints =
        |s: &Session, id: NodeId| -> Vec<bool> { type_of(s, id).type_path_paint.unwrap().items.iter().map(|item| item.overprint()).collect() };
    let mut p = json!({"ids": [a.0, b.0], "typePaths": true, "item": 1, "aligned": true, "fill": true});
    assert_eq!(s.execute("object.setOverprint", &p).unwrap()["changed"], json!(2));
    assert_eq!((overprints(&s, a), overprints(&s, b)), (vec![false, true], vec![true, false]), "the only fill and the first of two");
    s.execute("edit.undo", &json!({})).unwrap();
    p["aligned"] = json!(false);
    assert_eq!(s.execute("object.setOverprint", &p).unwrap()["changed"], json!(2));
    assert_eq!((overprints(&s, a), overprints(&s, b)), (vec![false, true], vec![false, true]), "the row at index 1 of each");
    p["aligned"] = json!("yes");
    let e = s.execute("object.setOverprint", &p).unwrap_err().to_string();
    assert!(e.contains("aligned"), "{e}");
}

/// With only type paths selected, the overprint commands change the type paths' own rows and leave the characters as
/// they are, `attributes.info` reads those rows, and the saved step makes the same edit on selected type.
#[test]
fn overprint_of_selected_type_paths_changes_their_own_rows() {
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, StrokeLayer};
    let mut s = new_doc();
    let (a, b) = (area_type(&mut s), path_type(&mut s));
    let black = || Paint::solid(vectorcraft_color::Color::BLACK);
    let fill = || AppearanceItem::Fill(FillLayer::new(black()));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(black(), 2.0));
    for (id, items) in [(a, vec![stroke, fill()]), (b, vec![fill(), fill()])] {
        change(&mut s, id, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
            t.type_path_paint = Some(Box::new(Appearance { items, ..Default::default() }));
        });
    }
    let overprints =
        |s: &Session| [a, b].map(|id| type_of(s, id).type_path_paint.unwrap().items.iter().map(|item| item.overprint()).collect::<Vec<bool>>());
    let characters = |s: &Session| [a, b].map(|id| (type_of(s, id).runs, s.active().unwrap().doc.node(id).unwrap().appearance.clone()));
    let info = |s: &mut Session| {
        let info = s.execute("attributes.info", &json!({})).unwrap();
        (info["overprintFill"].clone(), info["overprintStroke"].clone())
    };
    let plain = characters(&s);
    let both = json!({"overprintFill": true, "overprintStroke": true, "note": "plate"});
    // With the row at index 1 active, a fill of both type paths, only that fill changes, and every stroke.
    for (active, command, params, want, reads) in [
        (Value::Null, "object.setOverprint", json!({"fill": true}), [vec![false, true], vec![true, true]], (json!(true), json!(false))),
        (Value::Null, "attributes.set", both.clone(), [vec![true, true], vec![true, true]], (json!(true), json!(true))),
        (json!(1), "object.setOverprint", json!({"fill": true}), [vec![false, true], vec![false, true]], (json!(true), json!(false))),
        // Without `item`, `aligned` leaves the active row the same index on every type path, and so does the saved step.
        (
            json!(1),
            "object.setOverprint",
            json!({"fill": true, "aligned": true}),
            [vec![false, true], vec![false, true]],
            (json!(true), json!(false)),
        ),
        (json!(1), "attributes.set", both, [vec![true, true], vec![false, true]], (json!(true), json!(true))),
    ] {
        let case = format!("{command}, active row {active}");
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": active})).unwrap();
        assert_eq!(info(&mut s), (json!(false), json!(false)), "{case}");
        let (start, steps) = (s.journal.len(), undo_steps(&s));
        assert_eq!(s.execute(command, &params).unwrap()["changed"], 2, "{case}");
        assert_eq!(undo_steps(&s), steps + 1, "{case}");
        assert_eq!(overprints(&s), want, "{case}");
        assert_eq!(characters(&s), plain, "{case}");
        assert_eq!(info(&mut s), reads, "{case}");
        let action = s.journal_for_action(start).remove(0);
        let edited = s.active().unwrap().doc.clone();
        s.execute(command, &params).unwrap();
        assert_eq!(undo_steps(&s), steps + 1, "{case}: nothing left to change");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(overprints(&s), [vec![false, false], vec![false, false]], "{case}");
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        s.replay(&action.0, &action.1).unwrap();
        assert_eq!(s.active().unwrap().doc, edited, "{case}: the replay");
        s.execute("edit.undo", &json!({})).unwrap();
        if active == json!(1) && command == "attributes.set" {
            // The row at index 1 was a fill: the step does not fit type whose row there is a stroke.
            change(&mut s, a, |n| {
                let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
                t.type_path_paint.as_mut().unwrap().items.reverse();
            });
            let e = s.replay(&action.0, &action.1).unwrap_err().to_string();
            assert!(e.contains("has no fill at item 1"), "{e}");
        }
    }
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    let steps = undo_steps(&s);
    assert!(s.execute("object.setOverprint", &json!({"id": null, "fill": true})).is_err(), "a null id is not the selection");
    let e = s.execute("attributes.set", &json!({"typePaths": true, "note": "proof"})).unwrap_err().to_string();
    assert!(e.contains("typePaths"), "no overprint value and no named type: {e}");
    assert_eq!(undo_steps(&s), steps);
}

/// The saved step of a row edit that names its type path by id edits that path whatever is selected,
/// though the type was selected when the step was recorded.
#[test]
fn a_saved_row_edit_of_a_named_type_path_plays_back() {
    let mut s = new_doc();
    let id = area_type(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "typePaths": true, "color": "#ff0000"})).unwrap();
    let index = type_of(&s, id).type_path_paint.unwrap().items.iter().position(|it| it.is_fill()).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let start = s.journal.len();
    s.execute("appearance.setItem", &json!({"ids": [id.0], "typePaths": true, "index": index, "opacity": 40})).unwrap();
    let action = s.journal_for_action(start).remove(0);
    let edited = s.active().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_ne!(s.active().unwrap().doc, edited);
    s.execute("select.none", &json!({})).unwrap();
    s.replay(&action.0, &action.1).unwrap();
    assert_eq!(s.active().unwrap().doc, edited);
}

/// Without a target, `typePaths` is refused where a command without it paints the selected
/// characters or the defaults.
#[test]
fn type_paths_without_a_target_paints_neither_characters_nor_defaults() {
    let mut s = new_doc();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 50.0, 250.0), v).unwrap();
    }
    s.tool_text("Hello", v).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 2}));
    assert!(s.typing_in_progress());
    let steps = undo_steps(&s);
    let red = json!({"typePaths": true, "color": "#ff0000"});
    let e = s.execute("paint.setFill", &red).unwrap_err().to_string();
    assert!(e.contains("needs ids or id"), "{e}");
    assert!(s.typing_in_progress(), "the typing session goes on");
    assert_eq!(undo_steps(&s), steps);
    // The Live Paint Bucket paints with the defaults.
    s.select_tool("livePaintBucket", v).unwrap();
    let paints = (s.new_art().fill_paint(), s.new_art().stroke_paint());
    for (cmd, params) in [
        ("paint.setFill", red),
        ("paint.setStroke", json!({"typePaths": true, "color": "#ff0000", "defaultsOnly": true})),
        ("stroke.set", json!({"typePaths": true, "weight": 9})),
    ] {
        let e = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(e.contains("needs ids or id"), "{cmd}: {e}");
    }
    assert_eq!((s.new_art().fill_paint(), s.new_art().stroke_paint()), paints);
}
