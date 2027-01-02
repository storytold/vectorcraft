//! Drawing / path-editing tools driven through the session (tools → actions → `path.*` commands).

use craft_geom::{FillRule, PathData, Point};
use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_tools::{Mods, PenPose, PointerEvent, PointerKind, ToolKey};

use crate::tooling::{UiRequest, ViewInfo};
use crate::*;

include!("../../../engine/src/tests/support/draw2.rs");

fn paths(s: &Session) -> Vec<(NodeId, PathData)> {
    let mut v = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            v.push((n.id, path.clone()));
        }
    });
    v
}

#[test]
fn blob_tip_angle_changes_horizontal_extent_and_stays_page_oriented() {
    let bounds = |points: serde_json::Value, angle: i32, roundness: i32| {
        let mut s = session();
        s.execute("path.blob", &json!({"points": points, "size": 40, "angle": angle, "roundness": roundness, "merge": false})).unwrap();
        paths(&s)[0].1.control_bounds().unwrap()
    };
    let flat = bounds(json!([[100, 200], [300, 200]]), 0, 25);
    let tilted = bounds(json!([[100, 200], [300, 200]]), 45, 25);
    assert!(flat.height() < 15.0, "flat tip height: {}", flat.height());
    assert!(tilted.height() > 25.0, "tilted tip height: {}", tilted.height());
    let vertical = bounds(json!([[200, 100], [200, 300]]), 45, 25);
    assert!((vertical.width() - tilted.height()).abs() < 2.0);
    let round = bounds(json!([[100, 200], [300, 200]]), 45, 100);
    assert!((round.height() - 40.0).abs() < 2.0);
}

#[test]
fn blob_pressure_peak_stays_at_the_sample_with_a_flat_tip() {
    use craft_geom::Point;
    use kurbo::ParamCurveNearest;

    let mut s = session();
    s.execute(
        "path.blob",
        &json!({"points": [[100, 100, 0.0], [200, 100, 1.0], [200, 200, 0.0]],
            "size": 10, "sizeMode": "pressure", "sizeVariation": 8,
            "roundness": 25, "merge": false}),
    )
    .unwrap();
    let outline = &paths(&s)[0].1;
    let near_peak = Point::new(200.0, 110.0);
    let past_peak = Point::new(200.0, 140.0);
    let distance = |p: Point| outline.to_bezpath().segments().map(|seg| seg.nearest(p, 0.01).distance_sq.sqrt()).fold(f64::INFINITY, f64::min);
    assert!(distance(near_peak) > distance(past_peak), "pressure must narrow after the corner sample");
}

#[test]
fn blob_tip_zero_and_invalid_values_are_safe() {
    let mut s = session();
    s.execute("path.blob", &json!({"points": [[100, 100], [300, 100]], "size": 40, "roundness": 0})).unwrap();
    let b = paths(&s)[0].1.control_bounds().unwrap();
    assert!(b.height().is_finite() && b.height() > 0.0);
    for (key, value) in [("angle", json!("NaN")), ("roundness", json!("oops"))] {
        let mut p = json!({"points": [[100, 100], [300, 100]]});
        p[key] = value;
        assert!(s.execute("path.blob", &p).is_err(), "{key}: {p}");
    }
    let stroke = json!({"points": [[100, 200], [300, 200]], "merge": false});
    refuses_with(&mut s, "path.blob", &with(&stroke, json!({"angle": 1e300})), "`angle` must be from -180 to 180 degrees");
    refuses_with(&mut s, "path.blob", &with(&stroke, json!({"roundness": -1e300})), "`roundness` must be from 0 to 100%");
    assert_eq!(paths(&s).len(), 1);
}

/// `path.blob` refuses an `angle`, `roundness` or `fidelity` outside its range and changes nothing;
/// each end of a range paints, and a key left out takes its default (0°, 100% and no fitting).
#[test]
fn blob_brush_rejects_out_of_range_tip_and_fidelity_without_edit() {
    let mut s = session();
    let stroke = json!({"points": [[100, 100], [300, 100]], "size": 20, "merge": false});
    let angle = "`angle` must be from -180 to 180 degrees";
    let roundness = "`roundness` must be from 0 to 100%";
    let fidelity = "`fidelity` must be from 0.01 to 100 pt";
    for (extra, want) in [
        (json!({"angle": -180.5}), angle),
        (json!({"angle": 181}), angle),
        (json!({"angle": 1e300}), angle),
        (json!({"roundness": -0.5}), roundness),
        (json!({"roundness": 101}), roundness),
        (json!({"fidelity": 0.005}), fidelity),
        (json!({"fidelity": 0}), fidelity),
        (json!({"fidelity": -1}), fidelity),
        (json!({"fidelity": 101}), fidelity),
        (json!({"fidelity": 1e300}), fidelity),
        (json!({"angle": 45, "roundness": 50, "fidelity": 100.5}), fidelity),
    ] {
        refuses_with(&mut s, "path.blob", &with(&stroke, extra), want);
    }
    assert!(paths(&s).is_empty());
    let painted = |s: &mut Session, extra: serde_json::Value| {
        let id = NodeId(s.execute("path.blob", &with(&stroke, extra)).unwrap()["id"].as_u64().unwrap());
        path(s, id)
    };
    for extra in [
        json!({"angle": -180}),
        json!({"angle": 180}),
        json!({"roundness": 0}),
        json!({"roundness": 100}),
        json!({"fidelity": 0.01}),
        json!({"fidelity": 100}),
    ] {
        let pd = painted(&mut s, extra.clone());
        assert!(pd.control_bounds().is_some_and(|b| b.height().is_finite() && b.height() > 0.0), "{extra}: {pd:?}");
    }
    let defaults = painted(&mut s, json!({}));
    let given = painted(&mut s, json!({"angle": 0, "roundness": 100}));
    assert_eq!(given, defaults);
}

#[test]
fn blob_pressure_size_works_with_flat_tip() {
    let mut s = session();
    s.execute(
        "path.blob",
        &json!({"points": [[100, 100, 0], [200, 100, 1]], "size": 40, "sizeMode": "pressure", "sizeVariation": 15, "roundness": 25, "merge": false}),
    )
    .unwrap();
    let variable = paths(&s)[0].1.control_bounds().unwrap();
    let mut fixed = session();
    fixed.execute("path.blob", &json!({"points": [[100, 100], [200, 100]], "size": 40, "roundness": 25, "merge": false})).unwrap();
    let baseline = paths(&fixed)[0].1.control_bounds().unwrap();
    assert!(variable.height() > baseline.height(), "{} <= {}", variable.height(), baseline.height());
    assert!(variable.height() < 20.0, "flat tip height: {}", variable.height());
}

fn path(s: &Session, id: NodeId) -> PathData {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

fn drag(s: &mut Session, tool: &str, pts: &[(f64, f64)], up_mods: Mods) -> Vec<UiRequest> {
    let v = view();
    s.select_tool(tool, v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1), v).unwrap();
    for &(x, y) in &pts[1..] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
    }
    let l = pts[pts.len() - 1];
    s.pointer(&PointerEvent::new(PointerKind::Up, l.0, l.1).with_mods(up_mods), v).unwrap()
}

fn click(s: &mut Session, tool: &str, x: f64, y: f64) -> Vec<UiRequest> {
    drag(s, tool, &[(x, y)], Mods::default())
}

/// A gesture of the active tool, `m` held throughout: press at the first point, drag through the
/// others, release at the last. The undo steps it made.
fn gesture(s: &mut Session, pts: &[(f64, f64)], m: Mods) -> usize {
    let v = view();
    let undo = undo_steps(s);
    s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1).with_mods(m), v).unwrap();
    for &(x, y) in &pts[1..] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y).with_mods(m), v).unwrap();
    }
    let l = pts[pts.len() - 1];
    s.pointer(&PointerEvent::new(PointerKind::Up, l.0, l.1).with_mods(m), v).unwrap();
    undo_steps(s) - undo
}

fn near(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-6
}

/// Whether open subpath `sp`'s two ends are at `a` and `b`, in either order (within `tol`).
fn ends_at(sp: &craft_geom::SubPath, a: Point, b: Point, tol: f64) -> bool {
    let (Some(f), Some(l)) = (sp.anchors.first(), sp.anchors.last()) else { return false };
    (f.p.distance(a) < tol && l.p.distance(b) < tol) || (f.p.distance(b) < tol && l.p.distance(a) < tol)
}

fn area(pd: &PathData) -> f64 {
    craft_pathops::area(pd, FillRule::NonZero)
}

#[test]
fn pencil_fits_freehand_stroke_as_one_undo_step() {
    let mut s = session();
    let pts = wave(100.0, 400.0, 200.0);
    let undo_before = s.doc().unwrap().history.undo.len();
    drag(&mut s, "pencil", &pts, Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 1);
    let p = &ps[0].1;
    assert!(!p.is_closed());
    assert!(p.anchor_count() >= 2 && p.anchor_count() < pts.len() / 4, "{} anchors", p.anchor_count());
    let first = p.subpaths[0].anchors[0].p;
    assert!(first.distance(Point::new(100.0, 200.0)) < 1e-6);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
    // Unfilled, stroked.
    let n = s.doc().unwrap().doc.node(ps[0].0).unwrap().clone();
    assert!(n.appearance.fill_paint().is_none());
    assert!(!n.appearance.stroke_paint().is_none());
}

/// The directions the only path's curve leaves its first anchor and arrives at its last along, in
/// degrees, and its number of anchors.
fn end_directions(s: &Session) -> (f64, f64, usize) {
    let p = &paths(s)[0].1;
    let sp = &p.subpaths[0];
    let angle = |from: Point, to: Point| (to - from).atan2().to_degrees();
    let (a, b) = (sp.segment(0), sp.segment(sp.segment_count() - 1));
    let start = angle(a.p0, if a.p1 == a.p0 { a.p3 } else { a.p1 });
    let end = angle(if b.p2 == b.p3 { b.p0 } else { b.p2 }, b.p3);
    (start, end, p.anchor_count())
}

/// A pointer that stops and wobbles 2 px round the stop, at the end of a stroke or right after the
/// press, leaves the line pointing the way it was drawn: on every frame, fitted or not, with the
/// Pencil and the Paintbrush. The line ends at the pointer and takes no anchor for the wobble.
#[test]
fn a_wobble_at_either_end_of_a_freehand_stroke_does_not_turn_it() {
    let line: Vec<(f64, f64)> = (0..=30).map(|i| (100.0 + 3.0 * f64::from(i), 200.0)).collect();
    let wobble = [(192.0, 200.0), (190.0, 202.0), (188.0, 200.0), (190.0, 198.0), (191.0, 201.0), (189.0, 199.0), (190.0, 202.0)];
    let v = view();
    for (tool, live_fit) in [("pencil", true), ("pencil", false), ("paintbrush", true)] {
        let mut s = session();
        if !live_fit {
            s.set_tool_option_cmd(&json!({"tool": tool, "values": {"liveFit": false}})).unwrap();
        }
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, line[0].0, line[0].1), v).unwrap();
        for &(x, y) in line[1..].iter().chain(&wobble) {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
            let (start, end, _) = end_directions(&s);
            assert!(start.abs() < 1e-6 && end.abs() < 8.0, "{tool} at ({x}, {y}): the line ends along {end}°");
            let sp = paths(&s)[0].1.subpaths[0].clone();
            assert!(sp.anchors.last().unwrap().p.distance(Point::new(x, y)) < 1e-6, "{tool}: it ends at the pointer");
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 190.0, 202.0), v).unwrap();
        let (_, end, anchors) = end_directions(&s);
        assert!(end.abs() < 8.0 && anchors == 2, "{tool} kept: {end}°, {anchors} anchors");

        // The same stroke drawn from its wobbling end, once the pointer has left the wobble.
        let mut s = session();
        if !live_fit {
            s.set_tool_option_cmd(&json!({"tool": tool, "values": {"liveFit": false}})).unwrap();
        }
        s.select_tool(tool, v).unwrap();
        let back: Vec<(f64, f64)> = line.iter().chain(&wobble).rev().copied().collect();
        s.pointer(&PointerEvent::new(PointerKind::Down, back[0].0, back[0].1), v).unwrap();
        for &(x, y) in &back[1..] {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
            let (start, ..) = end_directions(&s);
            assert!(x > 155.0 || 180.0 - start.abs() < 8.0, "{tool} at ({x}, {y}): the line starts along {start}°");
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 100.0, 200.0), v).unwrap();
        let (start, _, anchors) = end_directions(&s);
        assert!(180.0 - start.abs() < 8.0 && anchors == 2, "{tool} from the wobble: {start}°, {anchors} anchors");
    }
}

/// A sharp turn drawn on purpose, 120° here, keeps its corner where it was drawn, and a wobble at the
/// end of the line after it neither rounds nor moves it.
#[test]
fn a_wobble_after_a_sharp_turn_keeps_the_corner() {
    let (sin, cos) = 120f64.to_radians().sin_cos();
    let mut pts: Vec<(f64, f64)> = (0..=20).map(|i| (100.0 + 5.0 * f64::from(i), 100.0)).collect();
    pts.extend((1..=15).map(|i| 2.0 * f64::from(i)).map(|d| (200.0 + d * cos, 100.0 + d * sin)));
    let end = pts[pts.len() - 1];
    pts.extend([(end.0 + 2.0, end.1 - 1.0), (end.0 - 1.0, end.1 - 2.0), (end.0, end.1)]);
    let mut s = session();
    drag(&mut s, "pencil", &pts, Mods::default());
    let sp = paths(&s)[0].1.subpaths[0].clone();
    assert_eq!(sp.anchors.len(), 3, "{sp:?}");
    let corner = sp.anchors[1];
    assert!(corner.p.distance(Point::new(200.0, 100.0)) < 1e-6, "{corner:?}");
    let (_, last, _) = end_directions(&s);
    assert!((last - 120.0).abs() < 8.0, "the line after the corner ends along {last}°");
}

/// A pointer that overshoots a corner by 5 px, comes back to it and goes on up leaves no spike at
/// the corner: not while it waits there, and not once it has moved on past the end's stretch, with
/// the Pencil fitted live or not and the Paintbrush. The kept line turns within a pixel of the corner.
#[test]
fn a_wobble_at_a_pause_leaves_no_spike_once_the_pointer_moves_on() {
    let mut pts: Vec<(f64, f64)> = (0..=30).map(|i| (100.0 + 3.0 * f64::from(i), 200.0)).collect();
    pts.extend([(192.0, 200.0), (194.0, 200.5), (191.0, 200.0), (189.0, 200.0)]);
    let corner = pts.len() - 1;
    pts.extend((1..=10).map(|i| (189.0, 200.0 - 3.0 * f64::from(i))));
    let v = view();
    for (tool, live_fit) in [("pencil", true), ("pencil", false), ("paintbrush", true)] {
        let mut s = session();
        if !live_fit {
            s.set_tool_option_cmd(&json!({"tool": tool, "values": {"liveFit": false}})).unwrap();
        }
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1), v).unwrap();
        for (i, &(x, y)) in pts.iter().enumerate().skip(1) {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
            let right = paths(&s)[0].1.bounds().unwrap().x1;
            assert!(i < corner || right < 190.5, "{tool} at ({x}, {y}): the line reaches {right}");
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 189.0, 170.0), v).unwrap();
        let p = &paths(&s)[0].1;
        let right = p.bounds().unwrap().x1;
        let turn = p.nearest(Point::new(189.0, 200.0)).is_some_and(|n| n.3.distance(Point::new(189.0, 200.0)) < 1.0);
        assert!(right < 190.5 && turn, "{tool} kept: reaches {right}, {p:?}");
    }
}

#[test]
fn pencil_alt_closes_path() {
    let mut s = session();
    let mut pts: Vec<(f64, f64)> =
        (0..=36).map(|i| (i as f64 * 10.0f64).to_radians()).map(|a| (300.0 + 80.0 * a.cos(), 300.0 + 80.0 * a.sin())).collect();
    pts.pop();
    drag(&mut s, "pencil", &pts, Mods { alt: true, ..Default::default() });
    let ps = paths(&s);
    assert!(ps[0].1.is_closed());
}

/// A Pencil stroke drawn as a dome and closed with Alt at the release closes with a straight segment
/// across the bottom, from where the stroke ends to where it starts: the path stays within where the
/// pen went, rather than curving on past both ends and back like a hat's brim.
#[test]
fn pencil_alt_closes_a_stroke_straight_back_to_its_start() {
    let mut s = session();
    let pts: Vec<(f64, f64)> =
        (0..=60).map(|i| f64::from(i) * std::f64::consts::PI / 60.0).map(|a| (300.0 - 150.0 * a.cos(), 400.0 - 200.0 * a.sin())).collect();
    drag(&mut s, "pencil", &pts, Mods { alt: true, ..Default::default() });
    let ps = paths(&s);
    let sp = &ps[0].1.subpaths[0];
    assert!(sp.closed);
    let b = ps[0].1.bounds().unwrap();
    assert!(b.x0 > 149.5 && b.x1 < 450.5 && b.y1 < 400.5, "within the stroke: {b:?}");
    let (first, last) = (sp.anchors.first().unwrap(), sp.anchors.last().unwrap());
    assert!(first.p.distance(Point::new(150.0, 400.0)) < 1e-6 && last.p.distance(Point::new(450.0, 400.0)) < 1e-6, "{first:?} {last:?}");
    assert_eq!((last.h_out, first.h_in), (last.p, first.p), "a straight closing segment");
}

/// #3799: with Shift held, a wavy Pencil drag draws one straight segment at 45° steps from the
/// Constrain Angle (here 30°: a drag at about 60° comes out at 75°).
#[test]
fn pencil_with_shift_draws_a_straight_line() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "constrainAngle", "value": 30})).unwrap();
    let v = view();
    let shift = Mods { shift: true, ..Default::default() };
    s.select_tool("pencil", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 400.0).with_mods(shift), v).unwrap();
    for (x, y) in [(120.0, 380.0), (125.0, 330.0), (160.0, 320.0), (150.0, 313.4)] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y).with_mods(shift), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 313.4).with_mods(shift), v).unwrap();
    let ps = paths(&s);
    assert_eq!(ps.len(), 1);
    let sp = &ps[0].1.subpaths[0];
    assert_eq!(sp.anchors.len(), 2, "{sp:?}");
    assert!(sp.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p), "no handles: {sp:?}");
    let (a, b) = (sp.anchors[0].p, sp.anchors[1].p);
    assert!(a.distance(Point::new(100.0, 400.0)) < 1e-6, "{a:?}");
    let angle = (-(b.y - a.y)).atan2(b.x - a.x).to_degrees();
    assert!((angle - 75.0).abs() < 1e-6, "{angle}");
}

/// #3799: with Alt held from the press to the release, a wavy Pencil drag draws one open straight
/// segment from the press point to the release point, at the angle the pointer took.
#[test]
fn pencil_with_alt_draws_an_open_straight_line() {
    let mut s = session();
    let v = view();
    let alt = Mods { alt: true, ..Default::default() };
    s.select_tool("pencil", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 400.0).with_mods(alt), v).unwrap();
    for (x, y) in [(120.0, 380.0), (125.0, 330.0), (160.0, 320.0), (170.0, 333.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y).with_mods(alt), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 333.0).with_mods(alt), v).unwrap();
    let ps = paths(&s);
    assert_eq!(ps.len(), 1);
    assert!(!ps[0].1.is_closed());
    let sp = &ps[0].1.subpaths[0];
    assert_eq!(sp.anchors.len(), 2, "{sp:?}");
    assert!(sp.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p), "no handles: {sp:?}");
    assert!(sp.anchors[0].p.distance(Point::new(100.0, 400.0)) < 1e-6, "{sp:?}");
    assert!(sp.anchors[1].p.distance(Point::new(170.0, 333.0)) < 1e-6, "{sp:?}");
}

#[test]
fn pencil_continues_selected_open_path() {
    let mut s = session();
    let id = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    drag(&mut s, "pencil", &[(202.0, 101.0), (230.0, 120.0), (260.0, 150.0), (300.0, 160.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 1, "no new object");
    let p = path(&s, id);
    assert!(p.anchor_count() >= 3);
    let last = p.subpaths[0].anchors.last().unwrap().p;
    assert!(last.distance(Point::new(300.0, 160.0)) < 1e-6);
    assert_eq!(p.subpaths[0].anchors[0].p, Point::new(100.0, 100.0));
}

/// Connect two paths: with two open paths selected, a Pencil stroke from an end of one to an end
/// of the other joins them into one path, the first one's, in one undo step. A path that is not
/// selected is not joined.
#[test]
fn pencil_connects_two_selected_paths_from_an_end_of_one_to_an_end_of_the_other() {
    let stroke = [(201.0, 101.0), (230.0, 130.0), (270.0, 180.0), (299.0, 199.0)];
    // The stroke ends on the second path's start, then on its end.
    for (b_from, b_to) in [((300.0, 200.0), (400.0, 200.0)), ((400.0, 200.0), (300.0, 200.0))] {
        let mut s = session();
        let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
        let b = line(&mut s, b_from.0, b_from.1, b_to.0, b_to.1);
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        s.select_tool("pencil", view()).unwrap();
        assert_eq!(gesture(&mut s, &stroke, Mods::default()), 1, "{b_from:?}: one undo step");
        let ps = paths(&s);
        assert_eq!(ps.len(), 1, "{b_from:?}: the second path is joined on");
        assert_eq!(ps[0].0, a);
        let sp = &ps[0].1.subpaths[0];
        assert!(!sp.closed);
        assert_eq!(sp.anchors[0].p, Point::new(100.0, 100.0));
        assert_eq!(sp.anchors[sp.anchors.len() - 1].p, Point::new(400.0, 200.0), "{b_from:?}");
        assert_eq!(sp.anchors.iter().filter(|x| x.p == Point::new(300.0, 200.0)).count(), 1, "{b_from:?}: one anchor where they meet");
        assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    }
    // The second path is not selected: the first is continued and the second left as it was.
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let b = line(&mut s, 300.0, 200.0, 400.0, 200.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    drag(&mut s, "pencil", &stroke, Mods::default());
    assert_eq!(paths(&s).len(), 2);
    assert_eq!(path(&s, b).anchor_count(), 2);
    assert!(path(&s, a).anchor_count() >= 3, "continued");
    assert!(path(&s, a).subpaths[0].anchors.iter().all(|x| x.p != Point::new(400.0, 200.0)));
}

/// `path.freehand`'s connect takes the other path's last open subpath and leaves the rest of it,
/// whose direct-selected anchors follow their subpaths; it refuses the path it extends and an end
/// other than "start" or "end".
#[test]
fn pencil_connect_keeps_the_rest_of_a_compound_path_and_refuses_the_extended_path() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let d = "M300 200 L400 200 M300 400 L400 400 M0 500 L50 500 L50 550 Z";
    let bc = NodeId(s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap());
    let points = json!([[200, 100], [250, 250], [400, 400]]);
    for end in [json!("middle"), json!(1), json!(null)] {
        let bad = json!({"points": points, "extend": {"id": a.0, "end": "end"}, "connect": {"id": bc.0, "end": end}});
        assert!(s.execute("path.freehand", &bad).is_err(), "{bad}");
    }
    assert_eq!((path(&s, a).anchor_count(), path(&s, bc).subpaths.len()), (2, 3), "refused: nothing changed");
    s.execute("select.anchors", &json!({"id": bc.0, "anchors": [[0, 1], [1, 0], [2, 2]], "mode": "set"})).unwrap();
    let connect = json!({"points": points, "extend": {"id": a.0, "end": "end"}, "connect": {"id": bc.0, "end": "end"}, "keepSelected": false});
    s.execute("path.freehand", &connect).unwrap();
    let left = path(&s, bc);
    assert_eq!(left.subpaths.len(), 2, "the other subpaths stay");
    assert_eq!(left.subpaths[0].anchors[0].p, Point::new(300.0, 200.0));
    let anchors: Vec<_> = s.doc().unwrap().selection.anchors.get(&bc).into_iter().flatten().copied().collect();
    assert_eq!(anchors, vec![(0, 1), (1, 2)], "the joined subpath's anchor goes, the closed one's moves down");
    let sp = &path(&s, a).subpaths[0];
    assert_eq!(sp.anchors[sp.anchors.len() - 1].p, Point::new(300.0, 400.0));
    assert!(sp.anchors.iter().any(|x| x.p == Point::new(400.0, 400.0)));
    assert!(s.execute("path.freehand", &json!({"points": points, "extend": {"id": a.0}, "connect": {"id": a.0}})).is_err());
}

/// `path.freehand` refuses a `style` other than "pencil" or "brush" and an `extend` end other than
/// "start" or "end" and changes nothing; left out or null, the style is "pencil" and the stroke
/// continues the path from its end.
#[test]
fn pencil_refuses_an_unknown_style_or_extend_end() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let stroke = json!({"points": [[100, 300], [200, 320], [300, 300]]});
    for style in [json!("calligraphic"), json!("Brush"), json!(""), json!(1), json!(true)] {
        refuses_with(&mut s, "path.freehand", &with(&stroke, json!({ "style": style })), "style must be \"pencil\" or \"brush\"");
    }
    let from_end = json!({"points": [[200, 100], [250, 150], [300, 100]]});
    for end in [json!("middle"), json!("START"), json!(""), json!(0), json!(false)] {
        let p = with(&from_end, json!({"extend": {"id": a.0, "end": end}}));
        refuses_with(&mut s, "path.freehand", &p, "extend end must be \"start\" or \"end\"");
    }
    assert_eq!((paths(&s).len(), path(&s, a).anchor_count()), (1, 2), "refused: nothing changed");
    for style in [json!("pencil"), json!("brush"), json!(null)] {
        s.execute("path.freehand", &with(&stroke, json!({ "style": style }))).unwrap();
    }
    assert_eq!(paths(&s).len(), 4);
    for end in [json!(null), json!("end")] {
        let mut s = session();
        let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
        s.execute("path.freehand", &with(&from_end, json!({"extend": {"id": a.0, "end": end}}))).unwrap();
        let sp = &path(&s, a).subpaths[0];
        assert_eq!((sp.anchors[0].p, sp.anchors[sp.anchors.len() - 1].p), (Point::new(100.0, 100.0), Point::new(300.0, 100.0)), "{end}");
    }
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("path.freehand", &json!({"points": [[100, 100], [50, 150], [0, 100]], "extend": {"id": a.0, "end": "start"}})).unwrap();
    let ends: Vec<Point> = path(&s, a).subpaths[0].anchors.iter().map(|x| x.p).collect();
    assert!(ends.contains(&Point::new(0.0, 100.0)) && ends.contains(&Point::new(200.0, 100.0)), "continued from its start: {ends:?}");
}

/// `path.freehand` refuses a `connect` without `extend`, and checks a `connect` given with `extend`
/// before a stroke of one point returns, so a bad one is refused there too; a refused call changes
/// neither the document nor the undo history. A `connect` of null is a key left out.
#[test]
fn pencil_refuses_connect_without_extend_and_a_bad_connect_for_one_point() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let b = line(&mut s, 300.0, 200.0, 400.0, 200.0);
    let closed = NodeId(s.execute("path.create", &json!({"d": "M0 500 L50 500 L50 550 Z"})).unwrap()["id"].as_u64().unwrap());
    let inner = NodeId(s.execute("path.create", &json!({"d": "M600 500 L650 500"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [inner.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let stroke = json!({"points": [[200, 100], [250, 150], [300, 200]]});
    for connect in [json!({"id": b.0, "end": "start"}), json!({"id": b.0, "end": "middle"}), json!({"id": b.0}), json!({})] {
        refuses_with(&mut s, "path.freehand", &with(&stroke, json!({ "connect": connect })), "connect needs extend");
        refuses_with(&mut s, "path.freehand", &with(&stroke, json!({"extend": null, "connect": connect})), "connect needs extend");
    }
    let refused = |s: &mut Session, p: &serde_json::Value| {
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_steps(s);
        assert!(s.execute("path.freehand", p).is_err(), "{p}");
        assert!(s.doc().unwrap().doc == before, "{p} changed the document");
        assert_eq!(undo_steps(s), undo, "{p} left an undo step");
    };
    refused(&mut s, &with(&stroke, json!({"connect": "b"})));
    let one = json!({"points": [[200, 100]], "extend": {"id": a.0, "end": "end"}});
    let end = "connect end must be \"start\" or \"end\"";
    for e in [json!("middle"), json!(1), json!(null)] {
        refuses_with(&mut s, "path.freehand", &with(&one, json!({"connect": {"id": b.0, "end": e}})), end);
    }
    refuses_with(&mut s, "path.freehand", &with(&one, json!({"connect": {"id": b.0}})), end);
    refuses_with(&mut s, "path.freehand", &with(&one, json!({"connect": {"end": "end"}})), "connect needs id");
    refuses_with(&mut s, "path.freehand", &with(&one, json!({"connect": {"id": "b", "end": "end"}})), "`id` must be a whole number");
    let other = "connect needs a path other than the one extended";
    refuses_with(&mut s, "path.freehand", &with(&one, json!({"connect": {"id": a.0, "end": "end"}})), other);
    refuses_with(&mut s, "path.freehand", &with(&one, json!({"connect": {"id": closed.0, "end": "end"}})), "connect path has no open end");
    for p in [
        with(&one, json!({"connect": "b"})),
        with(&one, json!({"connect": {"id": 999_999, "end": "end"}})),
        with(&one, json!({"connect": {"id": group.0, "end": "end"}})),
    ] {
        refused(&mut s, &p);
    }
    assert_eq!((paths(&s).len(), path(&s, a).anchor_count(), path(&s, b).anchor_count()), (4, 2, 2), "refused: nothing changed");
    // A good `connect`, or a null one, on a stroke of one point leaves the path as it was.
    let undo = undo_steps(&s);
    for connect in [json!({"id": b.0, "end": "start"}), json!(null)] {
        assert_eq!(s.execute("path.freehand", &with(&one, json!({ "connect": connect }))).unwrap()["id"], json!(a.0));
    }
    assert_eq!((path(&s, a).anchor_count(), undo_steps(&s)), (2, undo));
    // Null without `extend`, `connect` is left out, and the stroke draws a new path.
    s.execute("path.freehand", &with(&stroke, json!({"connect": null}))).unwrap();
    assert_eq!(paths(&s).len(), 5);
}

/// With Keep selected off, a compound path whose direct-selected anchors all lie on the subpath
/// that connect joins on is no longer selected, and Delete then has nothing to delete.
#[test]
fn pencil_connect_deselects_a_path_whose_selected_anchors_were_all_joined_on() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let d = "M300 200 L400 200 M300 400 L400 400 M0 500 L50 500 L50 550 Z";
    let bc = NodeId(s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": bc.0, "anchors": [[1, 0], [1, 1]], "mode": "set"})).unwrap();
    let points = json!([[200, 100], [250, 250], [400, 400]]);
    let connect = json!({"points": points, "extend": {"id": a.0, "end": "end"}, "connect": {"id": bc.0, "end": "end"}, "keepSelected": false});
    s.execute("path.freehand", &connect).unwrap();
    let sel = s.doc().unwrap().selection.clone();
    assert!(!sel.contains(bc) && !sel.anchors.contains_key(&bc) && !sel.segments.contains_key(&bc), "{sel:?}");
    assert!(s.execute("edit.clear", &json!({})).is_err(), "nothing selected");
    let left = path(&s, bc);
    assert_eq!((left.subpaths.len(), left.anchor_count()), (2, 5), "{left:?}");
}

/// Edit Selected Paths in the middle of a path (#2850): a Pencil stroke that starts and ends on a
/// selected path replaces the section between, drawn either way; the path stays one path with
/// its ends, and is one undo step.
#[test]
fn pencil_redraws_the_section_of_a_selected_path_between_its_ends() {
    let bump = [(100.0, 101.0), (125.0, 70.0), (150.0, 60.0), (175.0, 70.0), (200.0, 101.0)];
    for reversed in [false, true] {
        let mut s = session();
        let id = line(&mut s, 0.0, 100.0, 300.0, 100.0);
        let mut pts = bump.to_vec();
        if reversed {
            pts.reverse();
        }
        let undo = undo_steps(&s);
        drag(&mut s, "pencil", &pts, Mods::default());
        assert_eq!(paths(&s).len(), 1, "no new object");
        assert_eq!(undo_steps(&s), undo + 1);
        let sp = &path(&s, id).subpaths[0];
        assert!(!sp.closed);
        let ps: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
        assert!(near(ps[0], Point::new(0.0, 100.0)) && near(*ps.last().unwrap(), Point::new(300.0, 100.0)), "{ps:?}");
        // The section starts and ends on the line, where the stroke met it, and rises between.
        let on = |x: f64| ps.iter().any(|p| (p.x - x).abs() < 1.5 && (p.y - 100.0).abs() < 1e-6);
        assert!(on(100.0) && on(200.0), "{reversed}: {ps:?}");
        let top = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath()).y0;
        assert!(top < 75.0, "the bump: top {top}");
        assert!(ps.windows(2).all(|w| w[0].x <= w[1].x + 1.0), "in order along the line: {ps:?}");
    }
}

/// On a closed path the stroke replaces the shorter way between where it starts and ends, and the
/// path stays closed; a stroke that doesn't end on the path opens it where the stroke starts and
/// ends where the stroke does (no new path).
#[test]
fn pencil_redraws_the_shorter_way_round_a_closed_path() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 200.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("path.freehand", &json!({"points": [[50, 1], [80, -25], [100, -30], [120, -25], [150, 1]], "redraw": {"id": id.0, "within": 4}}))
        .unwrap();
    assert_eq!(paths(&s).len(), 1);
    let sp = &path(&s, id).subpaths[0];
    assert!(sp.closed);
    let ps: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    for corner in [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (0.0, 100.0)] {
        assert!(ps.iter().any(|p| near(*p, Point::new(corner.0, corner.1))), "{corner:?} kept: {ps:?}");
    }
    let top = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath()).y0;
    assert!(top < -20.0, "the dip: top {top}");
    // Not ending on the path: the rectangle opens at (50, 100) and follows the stroke out.
    s.execute("path.freehand", &json!({"points": [[50, 100], [80, 150], [120, 160]], "redraw": {"id": id.0, "within": 4}})).unwrap();
    assert_eq!(paths(&s).len(), 1, "no new path");
    let sp = &path(&s, id).subpaths[0];
    assert!(!sp.closed, "the rectangle opened");
    assert!(ends_at(sp, Point::new(50.0, 100.0), Point::new(120.0, 160.0), 1e-6), "from the opening to the stroke's end: {sp:?}");
    assert!(s.execute("path.freehand", &json!({"points": [[0, 0], [1, 1]], "redraw": {"id": id.0, "within": -1}})).is_err());
}

/// `preview` draws the stroke as a new path on top, beside the selected path, and leaves the
/// selection as it was, in Draw Behind and Draw Inside too, as the Pencil previews a stroke that
/// redraws a selected path.
#[test]
fn pencil_preview_draws_on_top_and_leaves_the_selection_as_it_was() {
    for mode in ["normal", "behind", "inside"] {
        let mut s = session();
        let r = rect(&mut s, 400.0, 400.0, 50.0, 50.0);
        s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
        s.execute("view.drawMode", &json!({ "mode": mode })).unwrap();
        let (parent, _, _) = s.doc().unwrap().doc.position(r).unwrap();
        let out =
            s.execute("path.freehand", &json!({"points": [[100, 200], [150, 220], [200, 200]], "keepSelected": false, "preview": true})).unwrap();
        let id = NodeId(out["id"].as_u64().unwrap());
        let d = &s.doc().unwrap().doc;
        let ((rp, ri, _), (np, ni, _)) = (d.position(r).unwrap(), d.position(id).unwrap());
        assert!(rp == parent && np == parent, "{mode}: beside the path, in no clip group");
        assert!(ni > ri, "{mode}: on top of the path");
        assert_eq!(s.doc().unwrap().selection.objects, vec![r], "{mode}: the selection as it was");
    }
}

/// With Keep selected off, a new stroke leaves nothing selected (the earlier selection goes too,
/// as Illustrator starts the stroke by dropping it, #5752); a continued or redrawn path is
/// deselected and the rest of the selection stays. The stroke is one undo step.
#[test]
fn pencil_with_keep_selected_off_leaves_nothing_selected() {
    let mut s = session();
    let r = rect(&mut s, 400.0, 400.0, 50.0, 50.0);
    let selected = |s: &Session| s.doc().unwrap().selection.objects.clone();
    // On (the default): the new path replaces the selection.
    let on = s.execute("path.freehand", &json!({"points": [[100, 100], [150, 120], [200, 100]]})).unwrap();
    assert_eq!(selected(&s), vec![NodeId(on["id"].as_u64().unwrap())]);
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let undo = undo_steps(&s);
    let off = s.execute("path.freehand", &json!({"points": [[100, 200], [150, 220], [200, 200]], "keepSelected": false})).unwrap();
    let off = NodeId(off["id"].as_u64().unwrap());
    assert!(s.doc().unwrap().doc.node(off).is_some());
    assert!(selected(&s).is_empty(), "a new stroke with Keep selected off leaves nothing selected, the rectangle included");
    assert_eq!(undo_steps(&s), undo + 1);
    // Continuing a selected open path deselects it and keeps the rest.
    let l = line(&mut s, 100.0, 300.0, 200.0, 300.0);
    s.execute("select.set", &json!({"ids": [r.0, l.0]})).unwrap();
    s.execute("path.freehand", &json!({"points": [[200, 300], [250, 320], [300, 300]], "extend": {"id": l.0}, "keepSelected": false})).unwrap();
    assert!(path(&s, l).anchor_count() >= 3, "continued");
    assert_eq!(selected(&s), vec![r]);
    // The tools pass the option.
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("paintbrush", view()).unwrap();
    s.set_tool_option("keepSelected", &json!(false));
    let before = paths(&s).len();
    drag(&mut s, "paintbrush", &wave(100.0, 300.0, 500.0), Mods::default());
    assert_eq!(paths(&s).len(), before + 1, "a new brush path");
    assert!(selected(&s).is_empty());
}

/// `fit: false` (the Pencil's preview with Live curve fitting off) joins the stroke's points with
/// straight segments: a new path, a continued one and a redrawn section; by default the stroke is
/// fitted.
#[test]
fn freehand_with_fit_off_joins_the_points_with_straight_segments() {
    let corners = |sp: &craft_geom::SubPath| sp.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p);
    let at = |sp: &craft_geom::SubPath| sp.anchors.iter().map(|a| (a.p.x, a.p.y)).collect::<Vec<_>>();
    let pts = wave(100.0, 400.0, 100.0);
    let mut s = session();
    let fitted = s.execute("path.freehand", &json!({"points": pts.iter().map(|p| [p.0, p.1]).collect::<Vec<_>>()})).unwrap();
    let fitted = path(&s, NodeId(fitted["id"].as_u64().unwrap()));
    assert!(!corners(&fitted.subpaths[0]) && fitted.subpaths[0].anchors.len() < pts.len(), "fitted by default");
    let unfitted = s.execute("path.freehand", &json!({"points": pts.iter().map(|p| [p.0, p.1]).collect::<Vec<_>>(), "fit": false})).unwrap();
    let sp = path(&s, NodeId(unfitted["id"].as_u64().unwrap())).subpaths[0].clone();
    assert!(corners(&sp) && at(&sp) == pts, "{:?}", at(&sp));
    // Continued from the end of a selected open path: the line's anchors, then the stroke's points.
    let l = line(&mut s, 0.0, 300.0, 100.0, 300.0);
    s.execute("select.set", &json!({"ids": [l.0]})).unwrap();
    s.execute("path.freehand", &json!({"points": [[100, 300], [150, 330], [200, 290], [250, 320]], "extend": {"id": l.0}, "fit": false})).unwrap();
    let sp = path(&s, l).subpaths[0].clone();
    assert!(corners(&sp) && at(&sp) == [(0.0, 300.0), (100.0, 300.0), (150.0, 330.0), (200.0, 290.0), (250.0, 320.0)], "{:?}", at(&sp));
    // A redrawn section: the stroke's inner points between where it meets the line.
    let r = line(&mut s, 0.0, 500.0, 300.0, 500.0);
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    s.execute(
        "path.freehand",
        &json!({"points": [[100, 501], [125, 470], [150, 460], [175, 470], [200, 501]], "redraw": {"id": r.0, "within": 4}, "fit": false}),
    )
    .unwrap();
    let sp = path(&s, r).subpaths[0].clone();
    assert!(corners(&sp), "{:?}", sp.anchors);
    // Each end's bend stops `within` (4) along the stroke, at a point added on its first and last
    // piece; the drawn points beyond stay as drawn.
    let inner: Vec<_> = at(&sp).into_iter().filter(|p| p.1 < 499.0).collect();
    let t = 4.0 / 25f64.hypot(31.0);
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
    assert_eq!(inner.len(), 5, "{inner:?}");
    assert!(near(inner[0], (100.0 + 25.0 * t, 501.0 - 31.0 * t)) && near(inner[4], (200.0 - 25.0 * t, 501.0 - 31.0 * t)), "{inner:?}");
    assert_eq!(inner[1..4], [(125.0, 470.0), (150.0, 460.0), (175.0, 470.0)]);
    assert!(s.execute("path.freehand", &json!({"points": [[0, 0], [1, 1]], "fit": "no"})).is_err());
}

#[test]
fn paintbrush_uses_stroke_blob_brush_fills() {
    let mut s = session();
    drag(&mut s, "paintbrush", &wave(50.0, 200.0, 100.0), Mods::default());
    let n = s.doc().unwrap().doc.node(paths(&s)[0].0).unwrap().clone();
    assert!(n.appearance.fill_paint().is_none());
    s.execute("select.none", &json!({})).unwrap();
    drag(&mut s, "blobBrush", &[(100.0, 400.0), (200.0, 400.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    let blob = &ps[1].1;
    assert!(blob.is_closed());
    // 100 × 10 capsule ≈ 1000 + π·25.
    assert!((area(blob) - (1000.0 + std::f64::consts::PI * 25.0)).abs() < 10.0, "{}", area(blob));
    let bn = s.doc().unwrap().doc.node(ps[1].0).unwrap().clone();
    assert!(bn.appearance.stroke_paint().is_none() && !bn.appearance.fill_paint().is_none());
    // A second overlapping stroke of the same colour merges.
    drag(&mut s, "blobBrush", &[(150.0, 380.0), (150.0, 450.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 2, "merged into the first blob");
    assert!(area(&ps[1].1) > 1500.0);
}

/// Merge only with selection: a Blob Brush stroke merges with the selected blobs it touches and
/// leaves the others. Keep selected, off by default: the blob a stroke draws or merges into is not
/// selected afterwards, and the rest of the selection stays; on, it is selected.
#[test]
fn blob_brush_merges_only_with_the_selection_and_keep_selected_off_deselects() {
    let mut s = session();
    let r = rect(&mut s, 600.0, 400.0, 50.0, 50.0);
    let selected = |s: &Session| s.doc().unwrap().selection.objects.clone();
    let blob = |s: &mut Session, p: serde_json::Value| NodeId(s.execute("path.blob", &p).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let a = blob(&mut s, json!({"points": [[100, 60], [100, 140]], "size": 20}));
    assert_eq!(selected(&s), vec![r], "Keep selected is off by default: the new blob is not selected");
    let b = blob(&mut s, json!({"points": [[200, 60], [200, 140]], "size": 20, "keepSelected": true}));
    assert_eq!(selected(&s), vec![b], "Keep selected on: the new blob is selected");
    let n = paths(&s).len();
    let (area_a, area_b) = (area(&path(&s, a)), area(&path(&s, b)));
    // Only `b` is selected: the stroke across both merges into `b` alone.
    let undo = undo_steps(&s);
    let across = json!({"points": [[50, 100], [250, 100]], "size": 10, "mergeOnlySelection": true, "keepSelected": false});
    assert_eq!(blob(&mut s, across.clone()), b);
    assert_eq!(paths(&s).len(), n);
    assert_eq!(area(&path(&s, a)), area_a, "a is left as it was");
    assert!(area(&path(&s, b)) > area_b + 500.0, "the stroke joined b");
    assert!(selected(&s).is_empty());
    assert_eq!(undo_steps(&s), undo + 1);
    // With nothing selected, the stroke merges with nothing, and Keep selected off leaves the new
    // blob unselected.
    let new = blob(&mut s, across);
    assert!(new != a && new != b && paths(&s).len() == n + 1, "a new blob");
    assert!(selected(&s).is_empty());
    // A selection that holds no blob: a new blob, and the selection stays.
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let other = blob(&mut s, json!({"points": [[50, 300], [250, 300]], "size": 10, "mergeOnlySelection": true, "keepSelected": false}));
    assert_eq!(paths(&s).len(), n + 2);
    assert_eq!(selected(&s), vec![r]);
    // Without the options, a stroke merges with every touching blob, selected or not, and the
    // blob it merges into is not selected.
    let all = blob(&mut s, json!({"points": [[50, 100], [250, 100]], "size": 10}));
    assert!([a, b, new].contains(&all) && paths(&s).len() == n, "one blob of a, b and the new one");
    assert_eq!(selected(&s), vec![r]);
    // Keep selected on: the blob a stroke merges into is selected.
    assert_eq!(blob(&mut s, json!({"points": [[150, 80], [150, 120]], "size": 10, "keepSelected": true})), all);
    assert_eq!(paths(&s).len(), n);
    assert_eq!(selected(&s), vec![all]);
    // The tool passes both options; Keep selected is off by default.
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.select_tool("blobBrush", view()).unwrap();
    assert_eq!(s.tool_options()["keepSelected"], json!(false));
    s.set_tool_option("mergeOnlySelection", &json!(true));
    drag(&mut s, "blobBrush", &[(150.0, 50.0), (150.0, 320.0)], Mods::default());
    assert_eq!(paths(&s).len(), n, "merged into the selected blob only");
    assert!(selected(&s).is_empty());
    assert!(s.doc().unwrap().doc.node(all).is_some() && s.doc().unwrap().doc.node(other).is_some());
}

/// Blob Brush Tool Options' Size set to Pressure (#4590): the brush is Size − Variation wide where
/// the pen pressed lightest and Size + Variation where it pressed hardest. A stroke without
/// pressure keeps the Size, and Fixed leaves the pressure out.
#[test]
fn blob_brush_size_follows_the_pen_pressure() {
    let mut s = session();
    let inside =
        |s: &Session, id: NodeId, x: f64, y: f64| craft_geom::hit::fill_contains(&path(s, id).to_bezpath(), FillRule::NonZero, Point::new(x, y));
    let blob = |s: &mut Session, p: serde_json::Value| NodeId(s.execute("path.blob", &p).unwrap()["id"].as_u64().unwrap());
    // Lightest at the left end, hardest at the right: about 2 pt wide to 18 pt wide.
    let pressed = |y: f64| (0..=20).map(|i| json!([100.0 + f64::from(i) * 10.0, y, f64::from(i) / 20.0])).collect::<Vec<_>>();
    let a = blob(&mut s, json!({"points": pressed(100.0), "size": 10, "sizeMode": "pressure", "sizeVariation": 8}));
    assert!(inside(&s, a, 290.0, 107.0) && !inside(&s, a, 110.0, 103.0), "wide where pressed hard, thin where light");
    // Fixed, and Pressure on a stroke without pressure: 10 pt wide all along.
    let fixed = blob(&mut s, json!({"points": pressed(300.0), "size": 10, "sizeMode": "fixed", "sizeVariation": 8}));
    let mouse = blob(&mut s, json!({"points": [[100, 500], [300, 500]], "size": 10, "sizeMode": "pressure", "sizeVariation": 8}));
    for (id, y) in [(fixed, 300.0), (mouse, 500.0)] {
        assert!(inside(&s, id, 110.0, y + 3.0) && !inside(&s, id, 290.0, y + 7.0), "10 pt at y {y}");
    }
    let err = s.execute("path.blob", &json!({"points": [[0, 0], [10, 0]], "sizeMode": "wheel"})).unwrap_err();
    assert!(err.to_string().contains("sizeMode"), "{err}");
    // The tool records the pen while its Size varies with Pressure.
    let v = view();
    s.select_tool("blobBrush", v).unwrap();
    s.set_tool_option("sizeMode", &json!("pressure"));
    s.set_tool_option("sizeVariation", &json!(8));
    assert_eq!((s.tool_options()["sizeMode"].clone(), s.tool_options()["sizeVariation"].clone()), (json!("pressure"), json!(8.0)));
    let ev = |kind, i: i32| PointerEvent { pressure: i as f32 / 20.0, ..PointerEvent::new(kind, 100.0 + f64::from(i) * 10.0, 700.0) };
    s.pointer(&ev(PointerKind::Down, 0), v).unwrap();
    for i in 1..20 {
        s.pointer(&ev(PointerKind::Drag, i), v).unwrap();
    }
    s.pointer(&ev(PointerKind::Up, 20), v).unwrap();
    let (drawn, _) = paths(&s).into_iter().find(|(_, p)| p.control_bounds().is_some_and(|b| b.y0 > 650.0)).unwrap();
    assert!(inside(&s, drawn, 290.0, 707.0) && !inside(&s, drawn, 110.0, 703.0), "the tool's stroke follows the pen");
}

/// Gives path `id` 1,100 bars across and 1,100 down, half a point apart from the origin on, and a small
/// square to the right of them. The 4,840,000 pairs of edges of the bars that can cross are more than a
/// boolean takes.
fn make_too_complex(s: &mut Session, id: NodeId) {
    use craft_geom::{Rect, shapes::rectangle};

    let bar = |i: u32| {
        let at = f64::from(i) * 0.5;
        let across = rectangle(Rect::new(0.0, at, 550.0, at + 0.25));
        across.subpaths.into_iter().chain(rectangle(Rect::new(at, 0.0, at + 0.25, 550.0)).subpaths)
    };
    let mut bars = PathData::new((0..1100).flat_map(bar).collect());
    bars.subpaths.extend(rectangle(Rect::new(740.0, 300.0, 750.0, 310.0)).subpaths);
    s.edit("bars", |d, _| {
        let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("expected a path") };
        *path = bars;
        Ok(())
    })
    .unwrap();
}

/// `cmd` with `p` fails because the art is too complex to combine, and leaves the document and its
/// history as they were.
fn refuses_too_complex(s: &mut Session, cmd: &str, p: serde_json::Value) {
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let error = s.execute(cmd, &p).unwrap_err().to_string();
    assert_eq!(error, "the shapes cross themselves and each other too often to combine", "{p}");
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before), "{p}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{p}");
}

/// Divide Objects Below with a closed path keeps a path that is too complex to cut. The reply says so when
/// the closed path cuts another object, and it is the error when it does not.
#[test]
fn divide_objects_below_with_a_closed_path_keeps_a_path_too_complex_to_cut() {
    const CMD: &str = "object.path.divideObjectsBelow";
    let mut s = session();
    let bars = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    make_too_complex(&mut s, bars);
    let square = rect(&mut s, 640.0, 100.0, 20.0, 20.0);
    let whole = path(&s, bars);
    let cutter = rect(&mut s, 100.0, 90.0, 550.0, 20.0);
    s.execute("select.set", &json!({"ids": [cutter.0]})).unwrap();
    let r = s.execute(CMD, &json!({})).unwrap();
    assert_eq!(r["ids"].as_array().map(Vec::len), Some(2), "the square is cut: {r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("an object was not cut")), "{r}");
    assert!(s.doc().unwrap().doc.node(square).is_none() && path(&s, bars) == whole);

    let cutter = rect(&mut s, 100.0, 200.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [cutter.0]})).unwrap();
    let error = s.execute(CMD, &json!({})).unwrap_err().to_string();
    assert!(!error.contains("cuts no object below it"), "{error}");
    assert!(s.doc().unwrap().doc.node(cutter).is_some() && path(&s, bars) == whole);
}

/// The Eraser over a path too complex to cut is an error that changes nothing: with a plain tip, one
/// that varies, and the marquee. Between that path's contours it still erases other art.
#[test]
fn eraser_reports_a_path_too_complex_to_cut() {
    let mut s = session();
    let bars = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    make_too_complex(&mut s, bars);
    let square = rect(&mut s, 640.0, 100.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [bars.0, square.0]})).unwrap();
    let stroke = json!([[100, 100], [140, 100]]);
    for p in [
        json!({"points": stroke, "size": 10}),
        json!({"points": stroke, "size": 10, "angleMode": "pressure", "angleVariation": 30}),
        json!({"rect": [100, 100, 40, 40]}),
    ] {
        refuses_too_complex(&mut s, "path.eraseRegion", p);
    }
    let whole = path(&s, bars);
    s.execute("path.eraseRegion", &json!({"rect": [630, 90, 40, 20]})).unwrap();
    assert_eq!(path(&s, bars), whole);
    let left: Vec<_> = paths(&s).into_iter().filter(|(id, _)| *id != bars).filter_map(|(_, p)| p.bounds()).collect();
    let [left] = left[..] else { panic!("one piece of the square is left: {left:?}") };
    assert!((left.y0 - 110.0).abs() < 1e-6 && (left.y1 - 120.0).abs() < 1e-6, "{left:?}");
}

/// An L-shaped stroke goes around the bars of a complex path. The Eraser leaves the path intact, and
/// the Blob Brush creates a separate path.
#[test]
fn eraser_and_blob_brush_leave_complex_bars_inside_the_strokes_bounds_alone() {
    let mut s = session();
    let blob = |s: &mut Session, p: &serde_json::Value| NodeId(s.execute("path.blob", p).unwrap()["id"].as_u64().unwrap());
    let bars = blob(&mut s, &json!({"points": [[10, 10], [20, 10]], "size": 10}));
    make_too_complex(&mut s, bars);
    s.execute("select.set", &json!({"ids": [bars.0]})).unwrap();
    let before = paths(&s);
    let stroke = json!({"points": [[-50, -50], [-50, 600], [600, 600]], "size": 10});
    assert_eq!(s.execute("path.eraseRegion", &stroke).unwrap(), json!({"ids": []}));
    assert_eq!(paths(&s), before);

    let new = blob(&mut s, &stroke);
    assert_ne!(new, bars);
    assert_eq!(paths(&s).len(), before.len() + 1);
    assert_eq!(path(&s, bars), before[0].1);
}

/// The Eraser over a compound path too complex to cut is an error that changes nothing, also where it
/// meets only a simple member. When that member is isolated it is cut, also by a marquee that covers
/// the complex member, and the complex member stays as it is.
#[test]
fn eraser_cuts_a_simple_member_of_a_too_complex_compound_path_when_isolated() {
    let cases = [
        (json!({"points": [[650, 80], [650, 220]], "size": 20}), vec![(600.0, 640.0), (660.0, 700.0)]),
        (json!({"rect": [640, 90, 20, 120]}), vec![(600.0, 640.0), (660.0, 700.0)]),
        (json!({"rect": [-1, -1, 651, 551]}), vec![(650.0, 700.0)]),
    ];
    for (p, expected) in cases {
        let mut s = session();
        let bars = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        let square = rect(&mut s, 600.0, 100.0, 100.0, 100.0);
        s.execute("select.set", &json!({"ids": [bars.0, square.0]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        make_too_complex(&mut s, bars);
        refuses_too_complex(&mut s, "path.eraseRegion", p.clone());
        let whole = path(&s, bars);
        s.execute("object.isolate", &json!({"id": square.0})).unwrap();
        s.execute("path.eraseRegion", &p).unwrap();
        assert_eq!(path(&s, bars), whole, "{p}");
        let mut left: Vec<_> = paths(&s).into_iter().filter(|(id, _)| *id != bars).filter_map(|(_, piece)| piece.bounds()).collect();
        left.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        assert_eq!(left.len(), expected.len(), "{p}: {left:?}");
        for (piece, (x0, x1)) in left.iter().zip(expected) {
            assert!((piece.x0 - x0).abs() < 0.1 && (piece.x1 - x1).abs() < 0.1, "{p}: {left:?}");
            assert!((piece.y0 - 100.0).abs() < 0.1 && (piece.y1 - 200.0).abs() < 0.1, "{p}: {left:?}");
        }
    }
}

/// The Eraser over an open path with a fill and a painted stroke, too complex to cut, is an error that
/// changes nothing, also where contours that run both ways cancel the fill under the Eraser and only the
/// stroke shows. Between that path's contours it erases nothing.
#[test]
fn eraser_reports_an_open_stroked_path_too_complex_to_cut() {
    let refuses = |s: &mut Session| {
        for p in [json!({"points": [[100, 100], [140, 100]], "size": 10}), json!({"rect": [100, 100, 40, 40]})] {
            refuses_too_complex(s, "path.eraseRegion", p);
        }
    };
    let mut s = session();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let bars = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    make_too_complex(&mut s, bars);
    s.edit("open", |d, _| {
        let NodeKind::Path { path, .. } = &mut d.node_mut(bars).unwrap().kind else { panic!("expected a path") };
        path.subpaths.iter_mut().for_each(|sp| sp.closed = false);
        Ok(())
    })
    .unwrap();
    let appearance = &s.doc().unwrap().doc.node(bars).unwrap().appearance;
    assert!(!appearance.fill_paint().is_none() && !appearance.stroke_paint().is_none());
    s.execute("select.set", &json!({"ids": [bars.0]})).unwrap();
    refuses(&mut s);
    let whole = path(&s, bars);
    assert_eq!(s.execute("path.eraseRegion", &json!({"rect": [600, 90, 100, 20]})).unwrap(), json!({"ids": []}));
    assert_eq!(path(&s, bars), whole);
    s.edit("cancel", |d, _| {
        let NodeKind::Path { path, .. } = &mut d.node_mut(bars).unwrap().kind else { panic!("expected a path") };
        let mut back = path.clone();
        back.reverse();
        path.subpaths.extend(back.subpaths);
        Ok(())
    })
    .unwrap();
    refuses(&mut s);
}

/// The Blob Brush stroke meets all the bars of a path of its color, and its bounds miss the square.
/// The merge retries with the bars alone, but those contours are still too complex to combine, so
/// the command returns an error and changes nothing. The same stroke merges with a path on the layer
/// above when it also crosses that path, and the path below stays as it is.
#[test]
fn blob_brush_across_all_bars_still_too_complex_to_merge() {
    let mut s = session();
    let blob = |s: &mut Session, p: serde_json::Value| NodeId(s.execute("path.blob", &p).unwrap()["id"].as_u64().unwrap());
    let bars = blob(&mut s, json!({"points": [[10, 10], [20, 10]], "size": 10}));
    make_too_complex(&mut s, bars);
    let whole = path(&s, bars);
    let across = json!({"points": [[0, 0], [550, 550]], "size": 10});
    refuses_too_complex(&mut s, "path.blob", across.clone());
    s.execute("layer.new", &json!({})).unwrap();
    let above = blob(&mut s, json!({"points": [[80, 100], [120, 100]], "size": 10, "merge": false}));
    assert_eq!(blob(&mut s, across), above);
    assert_eq!(paths(&s).iter().map(|(id, _)| *id).collect::<Vec<_>>(), [bars, above]);
    assert!(path(&s, above).bounds().unwrap().width() > 540.0);
    assert_eq!(path(&s, bars), whole);
}

/// A Blob Brush stroke over a path of its color too complex to combine is an error that changes nothing.
/// Between that path's contours, or without merging, the stroke is an object of its own. A path on the
/// layer above that the stroke also crosses takes the stroke, and the one below plays no part.
#[test]
fn blob_brush_reports_a_path_too_complex_to_merge_with() {
    let mut s = session();
    let blob = |s: &mut Session, p: serde_json::Value| NodeId(s.execute("path.blob", &p).unwrap()["id"].as_u64().unwrap());
    let bars = blob(&mut s, json!({"points": [[10, 10], [20, 10]], "size": 10}));
    make_too_complex(&mut s, bars);
    refuses_too_complex(&mut s, "path.blob", json!({"points": [[100, 100], [140, 100]], "size": 10}));
    let whole = path(&s, bars);
    let between = blob(&mut s, json!({"points": [[640, 100], [660, 100]], "size": 10}));
    let over = blob(&mut s, json!({"points": [[100, 100], [140, 100]], "size": 10, "merge": false}));
    s.execute("layer.new", &json!({})).unwrap();
    let above = blob(&mut s, json!({"points": [[300, 100], [340, 100]], "size": 10, "merge": false}));
    let merged = blob(&mut s, json!({"points": [[320, 80], [320, 120]], "size": 10}));
    assert_eq!(paths(&s).iter().map(|(id, _)| *id).collect::<Vec<_>>(), [bars, between, over, merged]);
    let merged = path(&s, merged).bounds().unwrap();
    assert!(merged.width() > 40.0 && merged.height() > 40.0, "the stroke and the path {above:?} above: {merged:?}");
    assert_eq!(path(&s, bars), whole);
}

/// The pressure-sized Blob Brush keeps the swept tip of a tight gesture regardless of stroke trimming.
#[test]
fn blob_brush_pressure_fill_ignores_stroke_trimming() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let points: Vec<_> = (0..=36)
        .map(|i| {
            let angle = f64::from(i) * std::f64::consts::PI / 24.0;
            let pressure = 1.0 - ((f64::from(i) - 18.0) / 18.0).abs();
            json!([200.0 + 30.0 * angle.cos(), 200.0 + 30.0 * angle.sin(), pressure])
        })
        .collect();
    let params = json!({"points": points, "size": 75, "sizeMode": "pressure", "sizeVariation": 70, "fidelity": 0.05, "merge": false});
    let mut s = session();
    let mut draw = |trim| {
        let result = with_trim_inner_lobes(trim, || s.execute("path.blob", &params)).unwrap();
        path(&s, NodeId(result["id"].as_u64().unwrap()))
    };
    let swept = draw(false);
    let lobe = Point::new(214.0, 186.0);
    assert!(craft_geom::hit::fill_contains(&swept.to_bezpath(), FillRule::NonZero, lobe), "the swept tip paints past the center of the turn");
    assert_eq!(draw(true), swept);
}

/// Rapid pressure changes along a Blob Brush stroke keep the full swept disk at each sample
/// (including around the sides where a perpendicular width offset would pinch or kink) and
/// duplicate positions produced by rounding stay smooth without dropping the peak disk.
#[test]
fn blob_brush_pressure_transitions_contain_full_swept_disks() {
    let mut s = session();
    let samples = [(100.0, 200.0, 0.0), (125.0, 200.0, 1.0), (150.0, 200.0, 0.0), (180.0, 200.0, 0.0), (205.0, 200.0, 1.0), (230.0, 200.0, 0.2)];
    let points: Vec<_> = samples.iter().map(|&(x, y, p)| json!([x, y, p])).collect();
    let (size, variation) = (20.0, 18.0);
    let id = NodeId(
        s.execute(
            "path.blob",
            &json!({"points": points, "size": size, "sizeMode": "pressure", "sizeVariation": variation, "fidelity": 0.05, "merge": false}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let bp = path(&s, id).to_bezpath();
    assert!(!bp.elements().is_empty());
    // Every sample's disk must be contained inside the swept region.
    for &(x, y, p) in &samples {
        let r = vectorcraft_tools::draw2::pressure_size(size, variation, p) * 0.5;
        let check_r = (r - 0.5).max(0.0);
        for k in 0..16 {
            let ang = f64::from(k) * std::f64::consts::TAU / 16.0;
            let q = Point::new(x + check_r * ang.cos(), y + check_r * ang.sin());
            assert!(
                craft_geom::hit::fill_contains(&bp, FillRule::NonZero, q),
                "sample ({x}, {y}) p={p} r={r} should contain ({:.2}, {:.2})",
                q.x,
                q.y
            );
        }
    }
    // Check that near-coincident samples whose normalized positions round to the same `1e-4`
    // bucket keep the larger disk and do not collapse or produce empty output.
    let close_points = json!([[100.0, 400.0, 0.1], [200.0, 400.0, 0.1], [200.001, 400.0, 1.0], [300.0, 400.0, 0.1],]);
    let close_id = NodeId(
        s.execute("path.blob", &json!({"points": close_points, "size": size, "sizeMode": "pressure", "sizeVariation": variation, "merge": false}))
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let close_bp = path(&s, close_id).to_bezpath();
    assert!(
        craft_geom::hit::fill_contains(&close_bp, FillRule::NonZero, Point::new(200.0, 418.0)),
        "near-coincident peak pressure disk must remain inside the blob"
    );
    assert!(
        !craft_geom::hit::fill_contains(&close_bp, FillRule::NonZero, Point::new(150.0, 410.0)),
        "low-pressure span before a step must not widen into the peak disk"
    );
    assert!(!craft_geom::hit::fill_contains(&close_bp, FillRule::NonZero, Point::new(100.0, 410.0)), "light-pressure end should stay thin");
    // A tiny pressure-sized eraser drag whose endpoints merge into one sampled disk still erases.
    rect(&mut s, 90.0, 90.0, 20.0, 20.0);
    s.execute(
        "path.eraseRegion",
        &json!({"points": [[100.0, 100.0, 0.5], [100.0000005, 100.0, 0.5]], "size": 20, "sizeMode": "pressure", "sizeVariation": 18}),
    )
    .unwrap();
    let still_filled = paths(&s).iter().any(|(_, pd)| craft_geom::hit::fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(100.0, 100.0)));
    assert!(!still_filled, "tiny single-disk pressure eraser drag must still erase");
    // Repeated identical pressure-sized eraser samples collapse to one point and still erase.
    rect(&mut s, 290.0, 90.0, 20.0, 20.0);
    s.execute(
        "path.eraseRegion",
        &json!({"points": [[300.0, 100.0, 0.5], [300.0, 100.0, 0.5]], "size": 20, "sizeMode": "pressure", "sizeVariation": 18}),
    )
    .unwrap();
    let repeated_filled =
        paths(&s).iter().any(|(_, pd)| craft_geom::hit::fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(300.0, 100.0)));
    assert!(!repeated_filled, "repeated identical pressure eraser samples must still erase");
    // Pressure crossing MIN_BRUSH_SIZE between profile knots places a station at the crossing.
    let floor_id = NodeId(
        s.execute(
            "path.blob",
            &json!({"points": [[100.0, 300.0, 0.0], [200.0, 300.0, 1.0]], "size": 2, "sizeMode": "pressure", "sizeVariation": 8, "merge": false}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let floor_bp = path(&s, floor_id).to_bezpath();
    assert!(craft_geom::hit::fill_contains(&floor_bp, FillRule::NonZero, Point::new(150.0, 300.8)), "midpoint should contain radius 0.8");
    assert!(!craft_geom::hit::fill_contains(&floor_bp, FillRule::NonZero, Point::new(150.0, 301.2)), "midpoint radius is 1.0, not ~2.5");
    // Full disks emitted by containment obey SWEEP_TOL (fixed 4-cubic reaches ~1000.27 near 19.44°).
    let big_id = NodeId(
        s.execute(
            "path.blob",
            &json!({"points": [[100.0, 100.0, 0.9], [110.0, 100.0, 1.0]], "size": 1000, "sizeMode": "pressure", "sizeVariation": 1000, "merge": false}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let big_bp = path(&s, big_id).to_bezpath();
    let ang = 19.44_f64.to_radians();
    assert!(
        !craft_geom::hit::fill_contains(&big_bp, FillRule::NonZero, Point::new(110.0 + 1000.1 * ang.cos(), 100.0 + 1000.1 * ang.sin())),
        "large full disk must stay within SWEEP_TOL of radius 1000"
    );
    // Combined center displacement and radius excess exceeding SWEEP_TOL must keep the station.
    let combined_id = NodeId(
        s.execute(
            "path.blob",
            &json!({"points": [[100.0, 100.0, 0.5], [150.0, 100.049, 0.549], [200.0, 100.0, 0.5]], "size": 10, "sizeMode": "pressure", "sizeVariation": 1, "merge": false}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    assert!(
        craft_geom::hit::fill_contains(&path(&s, combined_id).to_bezpath(), FillRule::NonZero, Point::new(150.0, 105.09)),
        "middle station with combined center+radius error 0.098 > 0.05 must be kept"
    );
    // A light-pressure valley between two heavy ends must not be simplified away.
    let valley_id = NodeId(
        s.execute(
            "path.blob",
            &json!({"points": [[100.0, 200.0, 1.0], [200.0, 200.0, 0.0], [300.0, 200.0, 1.0]], "size": size, "sizeMode": "pressure", "sizeVariation": variation, "merge": false}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let valley_bp = path(&s, valley_id).to_bezpath();
    assert!(!craft_geom::hit::fill_contains(&valley_bp, FillRule::NonZero, Point::new(165.0, 209.0)), "light-pressure valley must stay narrow");
    assert!(craft_geom::hit::fill_contains(&valley_bp, FillRule::NonZero, Point::new(100.0, 218.0)), "heavy-pressure end must stay wide");
    // Coordinates outside the input bound are rejected before pressure_region flattens the spine.
    let before = paths(&s).len();
    assert!(s.execute("path.blob", &json!({"points": [[1e10, 0.0], [1e10 + 10.0, 0.0]]})).is_err());
    assert_eq!(paths(&s).len(), before);
}

/// Blob Brush Tool Options' Size set to Stylus Wheel: the brush is Size − Variation wide where an
/// airbrush pen's finger wheel was at 0 and Size + Variation where it was at 1, in a drag, a click
/// and with a tip that is not round. A stroke without a wheel keeps the Size, pressure does not
/// change it, and an unknown mode or a wheel out of its range is refused with nothing painted.
#[test]
fn blob_brush_size_follows_the_stylus_wheel() {
    let mut s = session();
    let inside =
        |s: &Session, id: NodeId, x: f64, y: f64| craft_geom::hit::fill_contains(&path(s, id).to_bezpath(), FillRule::NonZero, Point::new(x, y));
    let blob = |s: &mut Session, p: serde_json::Value| NodeId(s.execute("path.blob", &p).unwrap()["id"].as_u64().unwrap());
    // The wheel at 0 at the left end and at 1 at the right: about 2 pt wide to 18 pt wide.
    let wheeled = |y: f64, wheel: &dyn Fn(f64) -> serde_json::Value| {
        (0..=20).map(|i| json!([100.0 + f64::from(i) * 10.0, y, null, null, null, null, wheel(f64::from(i) / 20.0)])).collect::<Vec<_>>()
    };
    let tip = json!({"size": 10, "sizeMode": "stylusWheel", "sizeVariation": 8, "merge": false});
    let a = blob(&mut s, with(&tip, json!({"points": wheeled(100.0, &|w| json!(w))})));
    assert!(inside(&s, a, 290.0, 107.0) && !inside(&s, a, 110.0, 103.0), "wide where the wheel was at 1, thin where at 0");
    let b = blob(&mut s, with(&tip, json!({"points": wheeled(200.0, &|w| json!(1.0 - w))})));
    assert!(inside(&s, b, 110.0, 207.0) && !inside(&s, b, 290.0, 203.0), "the other way round");
    // No wheel at any point, and pressure without a wheel: 10 pt wide all along.
    let none = blob(&mut s, with(&tip, json!({"points": wheeled(300.0, &|_| json!(null))})));
    let pressed = (0..=20).map(|i| json!([100.0 + f64::from(i) * 10.0, 400.0, f64::from(i) / 20.0])).collect::<Vec<_>>();
    let pressure = blob(&mut s, with(&tip, json!({"points": pressed})));
    for (id, y) in [(none, 300.0), (pressure, 400.0)] {
        assert!(inside(&s, id, 110.0, y + 3.0) && inside(&s, id, 290.0, y + 3.0) && !inside(&s, id, 290.0, y + 7.0), "10 pt at y {y}");
    }
    // A click paints one dab as wide as the wheel gives.
    let wide = blob(&mut s, with(&tip, json!({"points": [[100, 500, null, null, null, null, 1]]})));
    let thin = blob(&mut s, with(&tip, json!({"points": [[300, 500, null, null, null, null, 0]]})));
    assert!(inside(&s, wide, 100.0, 508.0) && !inside(&s, thin, 300.0, 503.0), "a dab follows the wheel");
    // A stroke whose samples all lie at one point paints a dab sized from its first reading, with
    // the wheel and with pressure.
    let still = blob(&mut s, with(&tip, json!({"points": [[500, 500, null, null, null, null, 1], [500, 500, null, null, null, null, 0]]})));
    let pressed_still = blob(&mut s, with(&tip, json!({"sizeMode": "pressure", "points": [[700, 500, 1], [700, 500, 0]]})));
    for (id, x) in [(still, 500.0), (pressed_still, 700.0)] {
        assert!(inside(&s, id, x, 508.0) && !inside(&s, id, x, 510.0), "a dab from the first reading at x {x}");
    }
    // A 25% round tip lying level: about 0.5 pt tall at the left end to 4.5 pt at the right.
    let flat = blob(&mut s, with(&tip, json!({"roundness": 25, "points": wheeled(600.0, &|w| json!(w))})));
    assert!(inside(&s, flat, 290.0, 601.9) && !inside(&s, flat, 110.0, 601.0), "a flat tip follows the wheel");
    // Refused, with the document and its undo steps as they were.
    let (before, undo) = (paths(&s).len(), s.doc().unwrap().history.undo.len());
    for (bad, key) in [
        (json!({"points": wheeled(700.0, &|w| json!(w)), "sizeMode": "wheel", "sizeVariation": 8}), "sizeMode"),
        (json!({"points": [[0, 700, null, null, null, null, 1.5], [10, 700]], "sizeMode": "stylusWheel", "sizeVariation": 8}), "wheel"),
    ] {
        let err = s.execute("path.blob", &bad).unwrap_err();
        assert!(err.to_string().contains(key), "{err}");
    }
    assert_eq!((paths(&s).len(), s.doc().unwrap().history.undo.len()), (before, undo), "nothing changed");
    // The tool records the wheel while its Size varies with it.
    let v = view();
    s.select_tool("blobBrush", v).unwrap();
    s.set_tool_option("sizeMode", &json!("stylusWheel"));
    s.set_tool_option("sizeVariation", &json!(8));
    assert_eq!(s.tool_options()["sizeMode"], json!("stylusWheel"));
    let ev = |kind, i: i32| PointerEvent {
        pen: Some(PenPose { wheel: Some(i as f32 / 20.0), ..PenPose::default() }),
        ..PointerEvent::new(kind, 100.0 + f64::from(i) * 10.0, 800.0)
    };
    s.pointer(&ev(PointerKind::Down, 0), v).unwrap();
    for i in 1..20 {
        s.pointer(&ev(PointerKind::Drag, i), v).unwrap();
    }
    s.pointer(&ev(PointerKind::Up, 20), v).unwrap();
    let (drawn, _) = paths(&s).into_iter().find(|(_, p)| p.control_bounds().is_some_and(|b| b.y0 > 750.0)).unwrap();
    assert!(inside(&s, drawn, 290.0, 807.0) && !inside(&s, drawn, 110.0, 803.0), "the tool's stroke follows the wheel");
}

/// Blob Brush Tool Options' Angle, Roundness and Size variation menus: a value on Rotation, Stylus
/// Wheel, Bearing, Tilt or Pressure takes what the pen read along the stroke, Random stays within its
/// Variation and gives the same stroke the same shape, a stroke without the reading paints what
/// Fixed paints, and an unknown mode or a variation out of its range is refused with nothing painted.
#[test]
fn the_blob_brush_tip_varies_with_its_modes() {
    let mut s = session();
    let none = json!(null);
    // Level strokes from x 100 to x 300 at `y`, each of their points `[x, y]` followed by `pen(t)`
    // ([pressure, tiltX, tiltY, rotation, wheel]) for t from 0 at the left end to 1 at the right.
    let stroke = |y: f64, pen: &dyn Fn(f64) -> serde_json::Value| {
        let points: Vec<_> = (0..=20)
            .map(|i| {
                let mut p = vec![json!(100.0 + f64::from(i) * 10.0), json!(y)];
                p.extend(pen(f64::from(i) / 20.0).as_array().cloned().unwrap_or_default());
                serde_json::Value::Array(p)
            })
            .collect();
        json!({"points": points, "size": 20, "merge": false})
    };
    fn blob(s: &mut Session, p: &serde_json::Value) -> PathData {
        let id = NodeId(s.execute("path.blob", p).unwrap()["id"].as_u64().unwrap());
        path(s, id)
    }
    let inside = |pd: &PathData, x: f64, y: f64| craft_geom::hit::fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(x, y));
    let painted = |s: &mut Session, tip: &serde_json::Value, pen: serde_json::Value, probes: [(f64, f64); 2]| -> [bool; 2] {
        let pd = blob(s, &with(&stroke(100.0, &|_| pen.clone()), tip.clone()));
        probes.map(|(x, y)| inside(&pd, x, y))
    };
    // A 20 by 2 pt tip lying level paints a band 2 pt tall; standing upright it paints one 20 pt tall.
    let level = json!({"roundness": 10});
    let probes = [(200.0, 100.5), (200.0, 108.0)];
    assert_eq!(painted(&mut s, &level, json!([]), probes), [true, false], "Fixed");
    // The barrel turned half way round reads the most, which turns the tip upright; so do the finger
    // wheel at the far end of its travel, a pen that leans to the left (a bearing of 180°) and one that
    // presses fully.
    for (mode, reading) in [
        ("rotation", json!([none, none, none, 180])),
        ("stylusWheel", json!([none, none, none, none, 1.0])),
        ("bearing", json!([none, -45, 0, none])),
        ("pressure", json!([1.0])),
    ] {
        let tip = with(&level, json!({"angleMode": mode, "angleVariation": 90}));
        assert_eq!(painted(&mut s, &tip, reading, probes), [true, true], "{mode}");
        assert_eq!(painted(&mut s, &tip, json!([]), probes), [true, false], "{mode} without a reading");
    }
    // A round tip: upright the pen gives 28 pt, nearly flat about 12 pt.
    let on_tilt = json!({"sizeMode": "tilt", "sizeVariation": 8});
    let wide = [(200.0, 105.0), (200.0, 113.0)];
    assert_eq!(painted(&mut s, &on_tilt, json!([none, 0, 0, none]), wide), [true, true], "Tilt upright");
    assert_eq!(painted(&mut s, &on_tilt, json!([none, 89, 0, none]), wide), [true, false], "Tilt flat");
    // Random: one size for the stroke, from 16 to 24 pt.
    let random = json!({"sizeMode": "random", "sizeVariation": 4});
    assert_eq!(painted(&mut s, &random, json!([]), [(200.0, 107.5), (200.0, 112.5)]), [true, false], "Random");
    let on_random = with(&stroke(100.0, &|_| json!([])), json!({"roundness": 50, "angleMode": "random", "angleVariation": 90}));
    let (first, again) = (blob(&mut s, &on_random), blob(&mut s, &on_random));
    assert_eq!(first, again, "the same stroke paints the same shape");
    assert_ne!(first, blob(&mut s, &with(&on_random, json!({"angleMode": "fixed"}))), "at another angle than the set one");

    // The barrel turns half way round from the left end to the right: the tip lies level at the
    // left and stands upright at the right, with every sample followed and with the stroke fitted.
    let turning = stroke(200.0, &|t| json!([none, none, none, 180.0 * t]));
    let on_rotation = with(&level, json!({"angleMode": "rotation", "angleVariation": 90}));
    for fidelity in [none.clone(), json!(1.5)] {
        let pd = blob(&mut s, &with(&with(&turning, on_rotation.clone()), json!({"fidelity": fidelity})));
        assert!(inside(&pd, 299.0, 208.0) && inside(&pd, 299.0, 192.0), "upright at the right end, fidelity {fidelity}");
        assert!(!inside(&pd, 110.0, 205.0) && !inside(&pd, 110.0, 195.0), "level at the left end, fidelity {fidelity}");
        assert!(inside(&pd, 92.0, 200.0) && !inside(&pd, 303.0, 200.0), "as long as the tip at each end, fidelity {fidelity}");
    }
    // Roundness from 10 % less 90 (kept to 0 %) at the lightest pressure to 100 % at the heaviest.
    let on_pressure = with(&level, json!({"roundnessMode": "pressure", "roundnessVariation": 90}));
    let pd = blob(&mut s, &with(&stroke(300.0, &|t| json!([t])), on_pressure));
    assert!(inside(&pd, 299.0, 308.0) && !inside(&pd, 110.0, 302.0), "round where pressed hard, flat where light");

    // A stroke without a reading paints exactly what Fixed paints.
    let mouse = with(&stroke(400.0, &|_| json!([])), json!({"roundness": 30, "angle": 20, "fidelity": 1.5}));
    let every = json!({
        "angleMode": "bearing", "angleVariation": 90, "roundnessMode": "tilt", "roundnessVariation": 60, "sizeMode": "pressure", "sizeVariation": 9
    });
    assert_eq!(blob(&mut s, &with(&mouse, every)), blob(&mut s, &mouse));

    // So does a round tip that only turns.
    let round = with(&stroke(400.0, &|t| json!([none, none, none, 180.0 * t])), json!({"fidelity": 1.5}));
    assert_eq!(blob(&mut s, &with(&round, json!({"angleMode": "rotation", "angleVariation": 90}))), blob(&mut s, &round));

    // A click, and a stroke whose samples all lie at one point, paint one dab with the first reading.
    let dab = with(&on_rotation, json!({"size": 20, "merge": false}));
    let turned = json!([400, 500, null, null, null, 180]);
    for points in [json!([turned]), json!([turned, [400, 500, null, null, null, 0]])] {
        let pd = blob(&mut s, &with(&dab, json!({"points": points})));
        assert!(inside(&pd, 400.0, 508.0) && !inside(&pd, 405.0, 500.0), "an upright dab: {points}");
    }

    // The widest tip the pen gives reaches a blob of the same color, which the stroke merges with.
    let mut s = session();
    blob(&mut s, &stroke(123.0, &|_| json!([])));
    let near = with(&stroke(100.0, &|_| json!([none, 0, 0, none])), with(&on_tilt, json!({"merge": true})));
    blob(&mut s, &near);
    assert_eq!(paths(&s).len(), 1, "a 28 pt tip touches the blob 13 pt away");

    // Refused, with nothing changed.
    let plain = json!({"points": [[10, 500], [90, 500]]});
    let modes = "\"fixed\", \"random\", \"pressure\", \"tilt\", \"bearing\", \"rotation\" or \"stylusWheel\"";
    for (extra, want) in [
        (json!({"angleMode": "wheel"}), format!("angleMode is one of {modes}, not `wheel`")),
        (json!({"roundnessMode": 3}), format!("roundnessMode is one of {modes}, not 3")),
        (json!({"sizeMode": "Pressure"}), format!("sizeMode is one of {modes}, not `Pressure`")),
        (json!({"angleVariation": 181}), "angleVariation must be at most 180".to_string()),
        (json!({"roundnessVariation": 101}), "roundnessVariation must be at most 100".to_string()),
        (json!({"roundnessVariation": -1}), "roundnessVariation must be 0 or more".to_string()),
    ] {
        refuses_with(&mut s, "path.blob", &with(&plain, extra), &want);
    }
    refuses_a_number_given_as_text(&mut s, "path.blob", &plain, "angleVariation");

    // The tool records the pen and paints with it.
    let v = view();
    s.select_tool("blobBrush", v).unwrap();
    for (key, value) in [("size", json!(20)), ("roundness", json!(10)), ("angleMode", json!("rotation")), ("angleVariation", json!(90))] {
        s.set_tool_option(key, &value);
    }
    let pen = Some(PenPose { rotation: Some(180.0), ..PenPose::default() });
    for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Drag, 200.0), (PointerKind::Drag, 300.0), (PointerKind::Up, 300.0)] {
        s.pointer(&PointerEvent { pen, ..PointerEvent::new(kind, x, 400.0) }, v).unwrap();
    }
    let (_, drawn) = paths(&s).into_iter().find(|(_, p)| p.control_bounds().is_some_and(|b| b.y0 > 350.0)).unwrap();
    assert!(inside(&drawn, 200.0, 408.0) && !inside(&drawn, 303.0, 400.0), "the tool's stroke stands upright");
}

/// The outline a Blob Brush drag shows reaches as far in each of eight directions as the stroke its
/// release paints: where the barrel or the bearing turns half way round, or comes to 180°, and where
/// the pen never leans under a tip on Bearing.
#[test]
fn the_blob_brush_drag_shows_the_area_its_release_paints() {
    let barrel = |degrees: f32| PenPose { rotation: Some(degrees), ..PenPose::default() };
    let leaning = |x: f32| PenPose { tilt: Some([x, 0.0]), ..PenPose::default() };
    let v = view();
    for (what, size, roundness, mode_key, variation_key, mode, [from, to], near) in [
        ("a barrel turned half way round", 20, 10, "angleMode", "angleVariation", "rotation", [barrel(359.98), barrel(179.98)], 0.2),
        ("a barrel turned half way round, back", 20, 10, "angleMode", "angleVariation", "rotation", [barrel(179.98), barrel(359.98)], 0.2),
        ("a barrel turned to 180°", 20, 10, "angleMode", "angleVariation", "rotation", [barrel(90.01), barrel(180.0)], 0.2),
        ("a pen leaned from right to left", 20, 10, "angleMode", "angleVariation", "bearing", [leaning(30.0), leaning(-30.0)], 0.2),
        ("a pen held upright, Angle", 1, 0, "angleMode", "angleVariation", "bearing", [leaning(0.0); 2], 0.002),
        ("a pen held upright, Size", 1, 0, "sizeMode", "sizeVariation", "bearing", [leaning(0.0); 2], 0.002),
    ] {
        let mut s = session();
        s.select_tool("blobBrush", v).unwrap();
        for (key, value) in [("size", json!(size)), ("roundness", json!(roundness)), (mode_key, json!(mode)), (variation_key, json!(45))] {
            s.set_tool_option(key, &value);
        }
        let event = |kind, x, pen| PointerEvent { pen: Some(pen), ..PointerEvent::new(kind, x, 300.0) };
        s.pointer(&event(PointerKind::Down, 100.0, from), v).unwrap();
        s.pointer(&event(PointerKind::Drag, 300.0, to), v).unwrap();
        let shown: Vec<craft_geom::BezPath> = s
            .overlays(v)
            .into_iter()
            .filter_map(|o| match o {
                vectorcraft_tools::Overlay::Path { path, .. } => Some(path),
                vectorcraft_tools::Overlay::SharedPath { path, .. } => Some((*path).clone()),
                _ => None,
            })
            .collect();
        s.pointer(&event(PointerKind::Up, 300.0, to), v).unwrap();
        let [(_, painted)] = &paths(&s)[..] else { panic!("{what}: {:?}", paths(&s)) };
        // How far `paths` reach left, up, right and down, and between those.
        let reach = |paths: &[craft_geom::BezPath]| -> Vec<f64> {
            [0.0, 45.0f64]
                .into_iter()
                .flat_map(|turned| {
                    let level = craft_geom::Affine::rotate(-turned.to_radians());
                    let all = paths.iter().map(|p| craft_geom::Shape::bounding_box(&(level * p.clone())));
                    let all = all.reduce(|a, b| a.union(b)).unwrap();
                    [all.x0, all.y0, all.x1, all.y1]
                })
                .collect()
        };
        let (shown, painted) = (reach(&shown), reach(&[painted.to_bezpath()]));
        let apart = shown.iter().zip(&painted).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(apart < near, "{what}: the drag shows {shown:?} and the release paints {painted:?}");
    }
}

/// A Blob Brush stroke along the long axis of the flattest tip is painted from one end to the other,
/// whichever of the tip's values varies and whatever its mode.
#[test]
fn a_flat_blob_brush_tip_paints_the_whole_stroke_in_every_mode() {
    for mode in ["fixed", "random", "pressure", "tilt", "bearing", "rotation", "stylusWheel"] {
        for (mode_key, variation_key, variation) in
            [("angleMode", "angleVariation", 0.01), ("roundnessMode", "roundnessVariation", 0.5), ("sizeMode", "sizeVariation", 0.5)]
        {
            let what = format!("{mode_key} {mode}");
            let tip = |size: f64| json!({"size": size, mode_key: mode, variation_key: variation});
            for (size, length) in [(1.0, 200.0), (10.0, 200.0), (1.0, 0.5), (1.0, 5000.0)] {
                let mut s = session();
                // Pressed half way, leaning 45° to the right, the barrel unturned and the wheel half
                // way: every mode reads ½, which gives the value itself.
                let at = |x: f64| json!([x, 300, 0.5, 45, 0, 0, 0.5]);
                let stroke = json!({"points": [at(100.0), at(100.0 + length)], "roundness": 0});
                s.execute("path.blob", &with(&stroke, tip(size))).unwrap();
                let [(_, painted)] = &paths(&s)[..] else { panic!("{what}: {:?}", paths(&s)) };
                let b = craft_geom::Shape::bounding_box(&painted.to_bezpath());
                // Random takes a size within its variation, and an angle or roundness near the set one.
                let half = [size / 2.0 - 0.26, size / 2.0 + 0.26];
                let ends = [100.0 - b.x0, b.x1 - 100.0 - length];
                assert!(ends.iter().all(|e| (half[0]..=half[1]).contains(e)), "{what}, {size} pt along {length}: {b:?}");
            }
        }
    }
}

/// Eraser Tool Options' Size set to Pressure (#3961): the tip is Size − Variation across where the
/// pen pressed lightest and Size + Variation where it pressed hardest; Fixed erases at the Size.
#[test]
fn eraser_size_follows_the_pen_pressure() {
    let pressed = |y: f64| (0..=20).map(|i| json!([100.0 + f64::from(i) * 10.0, y, f64::from(i) / 20.0])).collect::<Vec<_>>();
    // (mode, erased 3 pt off the stroke at the light end, erased 7 pt off it at the hard end).
    for (mode, light, hard) in [("pressure", false, true), ("fixed", true, false)] {
        let mut s = session();
        rect(&mut s, 0.0, 0.0, 400.0, 200.0);
        s.execute("path.eraseRegion", &json!({"points": pressed(100.0), "size": 10, "sizeMode": mode, "sizeVariation": 8})).unwrap();
        let filled =
            |x: f64, y: f64| paths(&s).iter().any(|(_, pd)| craft_geom::hit::fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(x, y)));
        assert_eq!((!filled(110.0, 103.0), !filled(290.0, 107.0)), (light, hard), "{mode}");
        assert!(!filled(200.0, 100.0) && filled(110.0, 150.0), "{mode}: the stroke is erased, the rest stays");
    }
    let mut s = session();
    let err = s.execute("path.eraseRegion", &json!({"points": [[0, 0], [10, 0]], "sizeMode": 5})).unwrap_err();
    assert!(err.to_string().contains("sizeMode"), "{err}");
}

/// Eraser Tool Options' Angle, Roundness and Size variation menus: a value on Stylus Wheel, Rotation,
/// Bearing, Tilt or Pressure takes what the pen read along the drag, Random stays within its Variation, a
/// drag without the reading erases at the value itself, an open path is cut where the varied tip
/// covers it, and an unknown mode or a variation out of its range is refused with nothing erased.
#[test]
fn the_eraser_tip_varies_with_its_modes() {
    // Which of `probes` a level drag through the middle of a 400 by 200 rectangle erases, each of
    // its points `[x, 100]` followed by `pen` ([pressure, tiltX, tiltY, rotation, wheel]).
    let erased = |tip: serde_json::Value, pen: serde_json::Value, probes: &[(f64, f64)]| -> Vec<bool> {
        let mut s = session();
        rect(&mut s, 0.0, 0.0, 400.0, 200.0);
        let points: Vec<_> = (0..=20)
            .map(|i| {
                let mut p = vec![json!(100.0 + f64::from(i) * 10.0), json!(100.0)];
                p.extend(pen.as_array().cloned().unwrap_or_default());
                serde_json::Value::Array(p)
            })
            .collect();
        s.execute("path.eraseRegion", &with(&json!({"points": points, "size": 20}), tip.clone())).unwrap();
        let filled =
            |x: f64, y: f64| paths(&s).iter().any(|(_, pd)| craft_geom::hit::fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(x, y)));
        assert!(filled(200.0, 150.0), "{tip} {pen}: the rest of the rectangle stays");
        probes.iter().map(|&(x, y)| !filled(x, y)).collect()
    };
    let none = json!(null);
    // A 20 by 2 pt tip lying level erases a band 2 pt tall; standing upright it erases one 20 pt tall.
    let level = json!({"roundness": 10});
    let probes = [(200.0, 100.5), (200.0, 108.0)];
    assert_eq!(erased(level.clone(), json!([]), &probes), [true, false], "Fixed");
    let on_rotation = with(&level, json!({"angleMode": "rotation", "angleVariation": 90}));
    // The barrel turned half way round reads the most, which turns the tip upright.
    assert_eq!(erased(on_rotation.clone(), json!([none, none, none, 180]), &probes), [true, true], "Rotation");
    assert_eq!(erased(on_rotation.clone(), json!([]), &probes), [true, false], "Rotation without a reading");
    // The finger wheel at the far end of its travel reads the most; without a wheel the tip lies level.
    let on_wheel = with(&level, json!({"angleMode": "stylusWheel", "angleVariation": 90}));
    assert_eq!(erased(on_wheel.clone(), json!([none, none, none, none, 1.0]), &probes), [true, true], "Stylus Wheel");
    assert_eq!(erased(on_wheel, json!([none, none, none, none, none]), &probes), [true, false], "Stylus Wheel without a reading");
    // Leaning to the left (a bearing of 180°) reads the most too.
    let on_bearing = with(&level, json!({"angleMode": "bearing", "angleVariation": 90}));
    assert_eq!(erased(on_bearing.clone(), json!([none, -45, 0, none]), &probes), [true, true], "Bearing");
    assert_eq!(erased(on_bearing, json!([none, 45, 0, none]), &probes), [true, false], "Bearing at 0°");
    // A round tip: upright the pen gives 28 pt, nearly flat about 12 pt.
    let on_tilt = json!({"sizeMode": "tilt", "sizeVariation": 8});
    let wide = [(200.0, 105.0), (200.0, 113.0)];
    assert_eq!(erased(on_tilt.clone(), json!([none, 0, 0, none]), &wide), [true, true], "Tilt upright");
    assert_eq!(erased(on_tilt, json!([none, 89, 0, none]), &wide), [true, false], "Tilt flat");
    // Roundness from 10 % less 90 (kept to 1 %) at the lightest pressure to 100 % at the heaviest.
    let on_pressure = with(&level, json!({"roundnessMode": "pressure", "roundnessVariation": 90}));
    assert_eq!(erased(on_pressure.clone(), json!([1.0]), &probes), [true, true], "Pressure at the heaviest");
    // At the lightest the tip is 0.2 pt across, narrower than the 2 pt band Fixed erases.
    assert_eq!(erased(on_pressure, json!([0.0]), &[(200.0, 100.0), (200.0, 100.5)]), [true, false], "Pressure at the lightest");
    // Random: one size for the drag, from 16 to 24 pt.
    let random = json!({"sizeMode": "random", "sizeVariation": 4});
    assert_eq!(erased(random, json!([]), &[(200.0, 107.5), (200.0, 112.5)]), [true, false], "Random");
    // A press on a line with the tip turned upright by its rotation cuts 5 pt of it, not 20.
    let left_of_line = |pen: serde_json::Value| {
        let mut s = session();
        line(&mut s, 300.0, 150.0, 500.0, 150.0);
        let mut point = vec![json!(400), json!(150)];
        point.extend(pen.as_array().cloned().unwrap_or_default());
        let tip = json!({"points": [point], "size": 20, "roundness": 25, "angleMode": "rotation", "angleVariation": 90});
        s.execute("path.eraseRegion", &tip).unwrap();
        paths(&s).iter().map(|p| p.1.length()).sum::<f64>()
    };
    let upright = left_of_line(json!([none, none, none, 180]));
    assert!((upright - 195.0).abs() < 0.3, "the upright tip left {upright} pt of the line");
    let level_tip = left_of_line(json!([]));
    assert!((level_tip - 180.0).abs() < 0.3, "the level tip left {level_tip} pt of the line");
    // A 1000 pt tip on Tilt erases 1000 pt across with a mouse, as it does on Fixed.
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 4000.0, 4000.0);
    let big = json!({"points": [[1000, 2000], [3000, 2000]], "size": 1000, "sizeMode": "tilt", "sizeVariation": 10});
    s.execute("path.eraseRegion", &big).unwrap();
    let filled =
        |x: f64, y: f64| paths(&s).iter().any(|(_, pd)| craft_geom::hit::fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(x, y)));
    assert_eq!((filled(2000.0, 2490.0), filled(2000.0, 2510.0)), (false, true), "a 1000 pt tip");
    // A Size Variation kept while Size is Fixed leaves the size alone.
    let kept = with(&on_rotation, json!({"sizeMode": "fixed", "sizeVariation": 1000}));
    assert_eq!(erased(kept, json!([]), &probes), [true, false], "Size on Fixed with a Variation");
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let stroke = json!({"points": [[-10, 50], [110, 50]]});
    let modes = "\"fixed\", \"random\", \"pressure\", \"tilt\", \"bearing\", \"rotation\" or \"stylusWheel\"";
    for (extra, want) in [
        (json!({"angleMode": "wheel"}), format!("angleMode is one of {modes}, not `wheel`")),
        (json!({"roundnessMode": 3}), format!("roundnessMode is one of {modes}, not 3")),
        (json!({"sizeMode": "Pressure"}), format!("sizeMode is one of {modes}, not `Pressure`")),
        (json!({"angleVariation": 181}), "angleVariation must be at most 180".to_string()),
        (json!({"roundnessVariation": 101}), "roundnessVariation must be at most 100".to_string()),
        (json!({"roundnessVariation": -1}), "roundnessVariation must be 0 or more".to_string()),
    ] {
        refuses_with(&mut s, "path.eraseRegion", &with(&stroke, extra), &want);
    }
    refuses_a_number_given_as_text(&mut s, "path.eraseRegion", &stroke, "angleVariation");
}

/// A Blob Brush stroke merges with the topmost matching path it touches and with the touched
/// matching paths next to it in stacking order in the same group or layer; matching paths in other
/// layers or groups, or below an object of another kind, are left alone.
#[test]
fn blob_brush_merges_with_the_topmost_match_and_its_neighbors() {
    let blob = |s: &mut Session, x: f64| {
        NodeId(s.execute("path.blob", &json!({"points": [[x, 60], [x, 140]], "size": 20})).unwrap()["id"].as_u64().unwrap())
    };
    let across = json!({"points": [[50, 100], [450, 100]], "size": 10});
    let parent = |s: &Session, id: NodeId| s.doc().unwrap().doc.parent_of(id);

    // Two layers: only the path on the upper layer merges.
    let mut s = session();
    let low = blob(&mut s, 100.0);
    let upper = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    let high = blob(&mut s, 200.0);
    let area_low = area(&path(&s, low));
    let id = NodeId(s.execute("path.blob", &across).unwrap()["id"].as_u64().unwrap());
    assert_eq!(id, high);
    assert_eq!(parent(&s, high), Some(upper));
    assert_eq!(paths(&s).len(), 2);
    assert_eq!(area(&path(&s, low)), area_low, "the path on the lower layer is left as it was");

    // A path of another color between two matches: only the upper one merges.
    let mut s = session();
    let below = blob(&mut s, 100.0);
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    let red = NodeId(s.execute("path.blob", &json!({"points": [[100, 400], [200, 400]], "size": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let above = blob(&mut s, 200.0);
    let (area_below, area_red) = (area(&path(&s, below)), area(&path(&s, red)));
    let id = NodeId(s.execute("path.blob", &across).unwrap()["id"].as_u64().unwrap());
    assert_eq!(id, above);
    assert_eq!(paths(&s).len(), 3);
    assert_eq!(area(&path(&s, below)), area_below, "the path below the red one is left as it was");
    assert_eq!(area(&path(&s, red)), area_red);

    // A matching path the stroke does not touch, between two it touches: both touched ones merge,
    // and the untouched one is left as it was.
    let mut s = session();
    let lower = blob(&mut s, 100.0);
    let untouched = NodeId(s.execute("path.blob", &json!({"points": [[200, 300], [200, 380]], "size": 20})).unwrap()["id"].as_u64().unwrap());
    let upper = blob(&mut s, 300.0);
    let area_untouched = area(&path(&s, untouched));
    let id = NodeId(s.execute("path.blob", &across).unwrap()["id"].as_u64().unwrap());
    assert_eq!(id, upper);
    assert!(s.doc().unwrap().doc.node(lower).is_none(), "the lower path joined the upper one");
    assert_eq!(area(&path(&s, untouched)), area_untouched);
    assert_eq!(paths(&s).len(), 2);

    // Two adjacent matches in a group both merge; a match outside the group is left alone.
    let mut s = session();
    let outside = blob(&mut s, 100.0);
    let a = blob(&mut s, 200.0);
    let b = blob(&mut s, 300.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let area_outside = area(&path(&s, outside));
    let id = NodeId(s.execute("path.blob", &across).unwrap()["id"].as_u64().unwrap());
    assert_eq!(id, b, "the topmost match keeps its id");
    assert!(s.doc().unwrap().doc.node(a).is_none(), "a joined b");
    assert_eq!(parent(&s, b), Some(g));
    assert_eq!(paths(&s).len(), 2);
    assert_eq!(area(&path(&s, outside)), area_outside, "the path outside the group is left as it was");
}

/// Blob Brush Fidelity: the brush of `path.blob` follows the stroke fitted at `fidelity` points, as
/// `path.freehand` fits a Pencil stroke; without `fidelity` it follows every point. On a jittery
/// stroke, 0.01 pt keeps the jitter and 1.5 pt and 10 pt smooth it away, with fewer anchors and a
/// shape of about the same area. The tool's Fidelity is 1.5 pt by default.
#[test]
fn blob_brush_fidelity_fits_the_stroke_the_brush_follows() {
    let mut s = session();
    // A wave drawn with a hand's jitter: every other point 1 pt off.
    let wave: Vec<[f64; 2]> =
        (0..=80).map(|i| [20.0 + f64::from(i) * 4.0, 200.0 + 30.0 * (f64::from(i) * 0.125).sin() + if i % 2 == 0 { 1.0 } else { -1.0 }]).collect();
    // The anchors and area of the blob the wave paints at height `dy` with `fidelity` (None: left out).
    let mut blob = |dy: f64, fidelity: Option<f64>| {
        let pts: Vec<[f64; 2]> = wave.iter().map(|q| [q[0], q[1] + dy]).collect();
        let mut p = json!({"points": pts, "size": 20, "merge": false});
        if let Some(f) = fidelity {
            p["fidelity"] = json!(f);
        }
        let id = NodeId(s.execute("path.blob", &p).unwrap()["id"].as_u64().unwrap());
        let pd = path(&s, id);
        (pd.subpaths.iter().map(|sp| sp.anchors.len()).sum::<usize>(), area(&pd))
    };
    let (unfitted, unfitted_area) = blob(0.0, None);
    let (default, default_area) = blob(100.0, Some(1.5));
    let (smooth, smooth_area) = blob(200.0, Some(10.0));
    let (accurate, _) = blob(300.0, Some(0.01));
    assert!(default < unfitted, "{default} anchors at 1.5 pt, {unfitted} unfitted");
    assert!(smooth < default, "{smooth} anchors at 10 pt, {default} at 1.5 pt, {unfitted} unfitted");
    assert!(default < accurate, "{default} anchors at 1.5 pt, {accurate} at 0.01 pt");
    for (a, f) in [(default_area, 1.5), (smooth_area, 10.0)] {
        assert!((a - unfitted_area).abs() < unfitted_area * 0.05, "{a} pt² at {f} pt, {unfitted_area} pt² unfitted");
    }
    // A short stroke back to its start that the fit leaves with no length still paints.
    let back = json!({"points": [[100, 600], [110, 600], [100, 600]], "size": 10, "fidelity": 100, "merge": false});
    let dab = NodeId(s.execute("path.blob", &back).unwrap()["id"].as_u64().unwrap());
    assert!(area(&path(&s, dab)) > 70.0, "{}", area(&path(&s, dab)));
    s.select_tool("blobBrush", view()).unwrap();
    assert_eq!(s.tool_options()["fidelity"], json!(1.5));
}

/// A stroke fitted at its Fidelity can curve outside its points, and it still merges with a blob
/// of its color that the curve covers there.
#[test]
fn blob_brush_merges_with_a_blob_its_fitted_stroke_curves_over() {
    let stroke = json!({"points": [[100, 100], [600, 100], [600, 600]], "size": 10, "fidelity": 1.5});
    // Where the fitted shape reaches farthest outside the points' bounds padded by the size.
    let mut first = session();
    let id = NodeId(first.execute("path.blob", &with(&stroke, json!({"merge": false}))).unwrap()["id"].as_u64().unwrap());
    let outside = |p: Point| (90.0 - p.x).max(p.x - 610.0).max(90.0 - p.y).max(p.y - 610.0);
    let far =
        path(&first, id).subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).max_by(|a, b| outside(*a).total_cmp(&outside(*b))).unwrap();
    assert!(outside(far) > 5.0, "the fitted stroke curves {} pt past the padded bounds", outside(far));
    // A small blob there merges with the stroke.
    let mut s = session();
    let small = NodeId(s.execute("path.blob", &json!({"points": [[far.x, far.y]], "size": 6, "merge": false})).unwrap()["id"].as_u64().unwrap());
    let merged = NodeId(s.execute("path.blob", &stroke).unwrap()["id"].as_u64().unwrap());
    assert_eq!(merged, small);
    assert_eq!(paths(&s).len(), 1);
}

/// Three points already curve in the saved path: both ends carry a handle into the curve.
#[test]
fn path_curvature_with_three_points_saves_end_handles() {
    let mut s = session();
    let pts = json!([{"x": 0, "y": 0}, {"x": 100, "y": -100}, {"x": 200, "y": 0}]);
    let id = NodeId(s.execute("path.curvature", &json!({ "points": pts })).unwrap()["id"].as_u64().unwrap());
    let sp = path(&s, id).subpaths[0].clone();
    assert_eq!(sp.anchors.len(), 3);
    let (first, mid, last) = (sp.anchors[0], sp.anchors[1], sp.anchors[2]);
    assert!(first.has_out() && !first.has_in(), "{first:?}");
    assert!(last.has_in() && !last.has_out(), "{last:?}");
    assert_eq!(mid.kind, craft_geom::AnchorKind::Smooth);
    assert!(!sp.segment_is_line(0) && !sp.segment_is_line(1));
    // Two points stay a straight line.
    let two = json!([{"x": 0, "y": 0}, {"x": 100, "y": -100}]);
    let id = NodeId(s.execute("path.curvature", &json!({ "points": two })).unwrap()["id"].as_u64().unwrap());
    assert!(path(&s, id).subpaths[0].segment_is_line(0));
}

/// The rubber band while drawing, and while going on from a selected path's end, is the path the
/// click then makes.
#[test]
fn curvature_rubber_band_is_the_path_the_click_makes() {
    let band = |s: &mut Session| {
        s.overlays(view()).into_iter().find_map(|o| if let vectorcraft_tools::Overlay::Path { path, .. } = o { Some(path) } else { None }).unwrap()
    };
    let bez = |sp: &craft_geom::SubPath| {
        let mut bp = kurbo::BezPath::new();
        sp.to_bezpath_into(&mut bp);
        bp
    };
    let mut s = session();
    let v = view();
    s.select_tool("curvature", v).unwrap();
    for (x, y) in [(100.0, 300.0), (130.0, 280.0), (300.0, 360.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Move, 420.0, 200.0), v).unwrap();
    let preview = band(&mut s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 420.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 420.0, 200.0), v).unwrap();
    let id = paths(&s)[0].0;
    let made = path(&s, id).subpaths[0].clone();
    assert_eq!(made.anchors.len(), 4);
    assert_eq!(preview, bez(&made));
    // Going on from the end of a selected pen path: the band is its last segment and the new one.
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    let anchors = json!([{"x": 100, "y": 500}, {"x": 200, "y": 420, "in": [160, 430], "out": [240, 410]}, {"x": 320, "y": 480, "in": [290, 440]}]);
    let id = NodeId(s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Move, 450.0, 400.0), v).unwrap();
    let preview = band(&mut s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 450.0, 400.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 450.0, 400.0), v).unwrap();
    let made = path(&s, id).subpaths[0].clone();
    assert_eq!(made.anchors.len(), 4);
    let tail = craft_geom::SubPath::new(made.anchors.to_vec()[1..].to_vec(), false);
    assert_eq!(preview, bez(&tail));
}

/// Without a handle position, `path.convertAnchor` to smooth curves the point as the Curvature
/// tool does: along the circle through it and its neighbours.
#[test]
fn convert_anchor_to_smooth_uses_the_curvature_rule() {
    let mut s = session();
    let anchors = json!([{"x": 0, "y": 0}, {"x": 10, "y": 0}, {"x": 200, "y": 100}]);
    let id = NodeId(s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap());
    s.execute("path.convertAnchor", &json!({"id": id.0, "subpath": 0, "anchor": 1, "to": "smooth"})).unwrap();
    let a = path(&s, id).subpaths[0].anchors[1];
    assert_eq!(a.kind, craft_geom::AnchorKind::Smooth);
    // Along the circle through it and its neighbours, each between a third and two thirds of
    // its own chord; the shorter side's handle is the shorter.
    let (prev, next) = (Point::new(0.0, 0.0), Point::new(200.0, 100.0));
    for (h, to) in [(a.h_in, prev), (a.h_out, next)] {
        let r = a.p.distance(h) / a.p.distance(to);
        assert!((1.0 / 3.0 - 1e-9..=2.0 / 3.0 + 1e-9).contains(&r), "{r}");
    }
    assert!(a.p.distance(a.h_in) < a.p.distance(a.h_out));
    let (u_in, u_out) = ((a.p - a.h_in).normalize(), (a.h_out - a.p).normalize());
    assert!((u_in - u_out).hypot() < 1e-9, "the handles are in line");
    // Converting back takes the handles off.
    s.execute("path.convertAnchor", &json!({"id": id.0, "subpath": 0, "anchor": 1, "to": "corner"})).unwrap();
    assert!(!path(&s, id).subpaths[0].anchors[1].has_out());
    assert!(s.execute("path.convertAnchor", &json!({"id": id.0, "subpath": 0, "anchor": 9, "to": "smooth"})).is_err());
}

#[test]
fn curvature_clicks_build_smooth_path() {
    let mut s = session();
    let v = view();
    s.select_tool("curvature", v).unwrap();
    for (x, y) in [(100.0, 300.0), (200.0, 200.0), (300.0, 300.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
    }
    let ps = paths(&s);
    assert_eq!(ps.len(), 1);
    let sp = &ps[0].1.subpaths[0];
    assert_eq!(sp.anchors.len(), 3);
    assert_eq!(sp.anchors[1].kind, craft_geom::AnchorKind::Smooth);
    // Alt-click the middle point → corner.
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(Mods { alt: true, ..Default::default() }), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0), v).unwrap();
    assert!(!path(&s, ps[0].0).subpaths[0].anchors[1].has_out());
    // Drag the middle point.
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 150.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 150.0), v).unwrap();
    assert_eq!(path(&s, ps[0].0).subpaths[0].anchors[1].p, Point::new(200.0, 150.0));
    // Esc ends; the next click starts a new path.
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 500.0, 500.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 500.0, 500.0), v).unwrap();
    assert_eq!(paths(&s).len(), 2);
}

#[test]
fn curvature_click_first_point_closes() {
    let mut s = session();
    let v = view();
    s.select_tool("curvature", v).unwrap();
    for (x, y) in [(100.0, 100.0), (200.0, 100.0), (150.0, 200.0), (100.0, 100.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
    }
    let p = &paths(&s)[0].1;
    assert!(p.is_closed());
    assert_eq!(p.anchor_count(), 3);
}

/// Delete on a point of a finished Curvature path re-curves the rest through the remaining points,
/// as if they had been drawn without it, in one undo step.
#[test]
fn curvature_delete_curves_through_the_remaining_points() {
    let mut s = session();
    let v = view();
    s.select_tool("curvature", v).unwrap();
    let pts = [(100.0, 300.0), (200.0, 200.0), (300.0, 320.0), (400.0, 220.0), (500.0, 300.0)];
    for (x, y) in pts {
        gesture(&mut s, &[(x, y)], Mods::default());
    }
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    let id = paths(&s)[0].0;
    let before = path(&s, id).subpaths[0].clone();
    let remaining = |gone: usize| -> Vec<(Point, bool)> {
        pts.iter().enumerate().filter(|&(i, _)| i != gone).map(|(_, &(x, y))| (Point::new(x, y), false)).collect()
    };
    for (gone, &(x, y)) in pts.iter().enumerate() {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let steps = undo_steps(&s);
        gesture(&mut s, &[(x, y)], Mods::default());
        s.tool_key(ToolKey::Delete, Mods::default(), v).unwrap();
        assert_eq!(undo_steps(&s), steps + 1, "one step");
        let want = vectorcraft_tools::draw2::curvature_spline(&remaining(gone), false);
        let got = path(&s, id).subpaths[0].clone();
        assert_eq!(got.anchors.len(), want.anchors.len());
        for (a, b) in got.anchors.iter().zip(&want.anchors) {
            assert!(a.p.distance(b.p) < 1e-9 && a.h_in.distance(b.h_in) < 1e-6 && a.h_out.distance(b.h_out) < 1e-6, "point {gone}: {a:?} != {b:?}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&s, id).subpaths[0], before);
    }
}

/// The Curvature tool edits a path another tool drew (#798), one undo step per edit, keeping its
/// shape except where edited.
#[test]
fn curvature_edits_any_selected_path() {
    let mut s = session();
    let v = view();
    let anchors = json!([
        {"x": 100, "y": 300},
        {"x": 200, "y": 200, "in": [160, 210], "out": [260, 185]},
        {"x": 350, "y": 280, "in": [320, 230], "out": [380, 330]},
        {"x": 450, "y": 350, "in": [420, 360], "out": [480, 300]},
        {"x": 550, "y": 260, "in": [520, 290]}
    ]);
    let id = NodeId(s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool("curvature", v).unwrap();
    let before = path(&s, id).subpaths[0].clone();
    // Drag a point: the nearby non-smooth anchors keep their outer handles.
    assert_eq!(gesture(&mut s, &[(350.0, 280.0), (360.0, 320.0), (370.0, 340.0)], Mods::default()), 1);
    let sp = path(&s, id).subpaths[0].clone();
    assert_eq!(sp.anchors[2].p, Point::new(370.0, 340.0));
    for (neighbor, segment) in [(1, 0), (3, 3)] {
        assert_eq!(sp.segment(segment) == before.segment(segment), before.anchors[neighbor].kind != craft_geom::AnchorKind::Smooth);
    }
    assert_eq!(s.doc().unwrap().selection.anchors.get(&id).map(|a| a.len()), Some(1), "the point is current");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0], before);
    // Alt-click toggles it, Delete removes the current point: one step each.
    let (alt, steps) = (Mods { alt: true, ..Default::default() }, undo_steps(&s));
    assert_eq!(gesture(&mut s, &[(200.0, 200.0)], alt), 1);
    assert!(!path(&s, id).subpaths[0].anchors[1].has_out());
    s.tool_key(ToolKey::Delete, Mods::default(), v).unwrap();
    assert_eq!(path(&s, id).anchor_count(), 4);
    assert_eq!(undo_steps(&s), steps + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0], before);
    // A press on a segment adds a point, the drag moving it: one step.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let on = kurbo::ParamCurve::eval(&before.segment(3), 0.5);
    assert_eq!(gesture(&mut s, &[(on.x, on.y), (on.x, on.y + 20.0), (on.x, on.y + 30.0)], Mods::default()), 1);
    let sp = path(&s, id).subpaths[0].clone();
    assert_eq!(sp.anchors.len(), 6);
    assert_eq!(sp.anchors[4].p, Point::new(on.x, on.y + 30.0));
    assert_eq!((sp.segment(0), sp.segment(1), sp.segment(2)), (before.segment(0), before.segment(1), before.segment(2)));
    s.execute("edit.undo", &json!({})).unwrap();
    // A click on an end, then two more: the path goes on, its old segments unchanged.
    let steps = undo_steps(&s);
    for (x, y) in [(550.0, 260.0), (650.0, 300.0), (720.0, 220.0)] {
        gesture(&mut s, &[(x, y)], Mods::default());
    }
    assert_eq!(undo_steps(&s), steps + 2, "selecting the end is no step");
    let sp = path(&s, id).subpaths[0].clone();
    assert_eq!(sp.anchors.len(), 7);
    assert!((0..4).all(|i| sp.segment(i) == before.segment(i)));
    assert_eq!(sp.anchors[6].p, Point::new(720.0, 220.0));
    // The other end closes it; Esc and a click away start a new path.
    gesture(&mut s, &[(100.0, 300.0)], Mods::default());
    assert!(path(&s, id).is_closed());
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    gesture(&mut s, &[(700.0, 550.0)], Mods::default());
    assert_eq!(paths(&s).len(), 2);
}

#[test]
fn dragging_an_existing_curvature_point_reflows_the_bend_in_one_undo_step() {
    let mut s = session();
    let points = [(100, 240), (190, 170), (280, 250), (390, 170), (480, 240)];
    let points: Vec<_> = points.iter().map(|&(x, y)| json!({"x": x, "y": y})).collect();
    let id = NodeId(s.execute("path.curvature", &json!({"points": points})).unwrap()["id"].as_u64().unwrap());
    let before = path(&s, id).subpaths[0].clone();
    s.select_tool("curvature", view()).unwrap();
    assert_eq!(gesture(&mut s, &[(280.0, 250.0), (295.0, 325.0), (302.0, 360.0)], Mods::default()), 1);
    let after = path(&s, id).subpaths[0].clone();
    assert_eq!(after.anchors[2].p, Point::new(302.0, 360.0));
    for i in [0, 1, 3, 4] {
        assert_eq!(after.anchors[i].p, before.anchors[i].p);
    }
    for segment in [0, 3] {
        assert_ne!(after.segment(segment), before.segment(segment));
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0], before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0], after);
}

#[test]
fn add_and_delete_anchor_tools() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    click(&mut s, "addAnchor", 150.0, 100.0);
    let p = path(&s, id);
    assert_eq!(p.anchor_count(), 5);
    assert!(near(p.subpaths[0].anchors[1].p, Point::new(150.0, 100.0)));
    click(&mut s, "deleteAnchor", 150.0, 100.0);
    click(&mut s, "deleteAnchor", 200.0, 200.0);
    let p = path(&s, id);
    assert_eq!(p.anchor_count(), 3);
    assert!(p.is_closed());
}

#[test]
fn delete_anchor_on_circle_keeps_curve() {
    let mut s = session();
    let r = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let before = path(&s, id);
    let a = before.subpaths[0].anchors[1].p;
    click(&mut s, "deleteAnchor", a.x, a.y);
    let p = path(&s, id);
    assert_eq!(p.anchor_count(), before.anchor_count() - 1);
    // The remaining curve still bulges out towards the removed anchor.
    let b = p.bounds().unwrap();
    assert!(b.width() > 150.0 && b.height() > 150.0, "{b:?}");
}

/// A command that moves the path after a Shift-press on one of its anchors with the Anchor Point tool moves the dragged
/// anchor too, and the drag moves it on from there, also when the button is let go without another movement.
#[test]
fn a_move_of_the_path_carries_the_anchor_the_anchor_point_tool_drags() {
    let v = view();
    let shift = Mods { shift: true, ..Mods::default() };
    // Whether the pointer moves before the command, and where it is let go: with 110 it does not move after it.
    for (dragged, to) in [(true, 120.0), (true, 110.0), (false, 120.0)] {
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        s.select_tool("anchorPoint", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(shift), v).unwrap();
        if dragged {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 100.0, 110.0).with_mods(shift), v).unwrap();
            assert!(s.doc().unwrap().interaction.is_some(), "the drag is under way");
        }
        s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 50})).unwrap();
        if to > 110.0 {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 100.0, to).with_mods(shift), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 100.0, to).with_mods(shift), v).unwrap();
        let after = path(&s, id);
        let anchors = &after.subpaths[0].anchors;
        assert!(anchors[0].p.distance(Point::new(100.0, to + 50.0)) < 0.01, "dragged {dragged} to {to}: {:?}", anchors[0].p);
        assert!(anchors[1].p.distance(Point::new(200.0, 150.0)) < 0.01, "dragged {dragged} to {to}: {:?}", anchors[1].p);
    }
}

#[test]
fn anchor_point_tool_converts() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    drag(&mut s, "anchorPoint", &[(100.0, 100.0), (130.0, 80.0)], Mods::default());
    let a = path(&s, id).subpaths[0].anchors[0];
    assert_eq!(a.kind, craft_geom::AnchorKind::Smooth);
    assert_eq!(a.h_out, Point::new(130.0, 80.0));
    assert_eq!(a.h_in, Point::new(70.0, 120.0));
    // Click the smooth anchor → corner again.
    click(&mut s, "anchorPoint", 100.0, 100.0);
    let a = path(&s, id).subpaths[0].anchors[0];
    assert!(!a.has_in() && !a.has_out());
    // Drag a segment → it bends so the grabbed point follows.
    drag(&mut s, "anchorPoint", &[(150.0, 200.0), (150.0, 240.0)], Mods::default());
    let p = path(&s, id);
    let (_, _, _, q, d) = p.nearest(Point::new(150.0, 240.0)).unwrap();
    assert!(d < 0.5, "{q:?}");
}

/// #2267: clicking one handle end with the Anchor Point tool retracts that handle alone, as one
/// undo step.
#[test]
fn anchor_point_tool_click_on_a_handle_retracts_it() {
    let mut s = session();
    s.prefs.show_handles_multiple_anchors = true;
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    drag(&mut s, "anchorPoint", &[(100.0, 100.0), (130.0, 80.0)], Mods::default());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let smooth = path(&s, id).subpaths[0].anchors[0];
    let undo = undo_steps(&s);
    click(&mut s, "anchorPoint", 130.0, 80.0);
    let a = path(&s, id).subpaths[0].anchors[0];
    assert!(!a.has_out());
    assert_eq!((a.p, a.h_in, a.kind), (smooth.p, smooth.h_in, craft_geom::AnchorKind::Corner));
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors[0], smooth);
}

/// An edit that takes a path past the canvas is refused, on a path that is not selected too.
#[test]
fn edits_of_an_unselected_path_keep_the_path_within_the_canvas() {
    let mut s = session();
    let anchors = json!([{"x": 3_999_900, "y": 0}, {"x": 3_999_900, "y": 100}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let (before, undo) = (path(&s, id), undo_steps(&s));
    for (command, params) in [
        ("path.convertAnchor", json!({"id": id.0, "anchor": 0, "to": "smooth", "x": 4_001_000, "y": 0})),
        ("path.setHandle", json!({"id": id.0, "anchor": 0, "which": "out", "x": 4_001_000, "y": 0})),
        ("path.setHandle", json!({"id": id.0, "anchor": 0, "which": "out", "x": 4_001_000, "y": 0, "link": true})),
        ("path.moveHandles", json!({"handles": [{"id": id.0, "anchor": 0, "which": "out"}], "dx": 1000, "dy": 0})),
        ("path.moveAnchor", json!({"id": id.0, "anchor": 0, "x": 4_000_100, "y": 0})),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "dx": 200, "dy": 0})),
        ("path.reshape", json!({"id": id.0, "x": 3_999_900, "y": 0, "dx": 200, "dy": 0})),
    ] {
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert!(error.contains("coordinates out of range"), "{command} {params}: {error}");
        assert_eq!((path(&s, id), undo_steps(&s)), (before.clone(), undo), "{command} {params}");
    }
}

/// If a handle move takes either unselected path past the canvas, both paths stay as they were.
#[test]
fn moving_handles_on_two_unselected_paths_is_refused_if_either_would_exceed_the_canvas() {
    let mut s = session();
    let [a, b] = [100, 3_999_900].map(|x| {
        let anchors = json!([{"x": x, "y": 0, "out": [x + 20, 0]}, {"x": x, "y": 100}]);
        NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap())
    });
    s.execute("select.none", &json!({})).unwrap();
    let before = (path(&s, a), path(&s, b), undo_steps(&s));
    let params = json!({
        "handles": [{"id": a.0, "anchor": 0, "which": "out"}, {"id": b.0, "anchor": 0, "which": "out"}],
        "dx": 1000,
        "dy": 0
    });
    let error = s.execute("path.moveHandles", &params).unwrap_err().to_string();
    assert!(error.contains("coordinates out of range"), "{error}");
    assert_eq!((path(&s, a), path(&s, b), undo_steps(&s)), before);
}

/// Removing a point as the Curvature tool does scales the handle of the corner before it, which can
/// bend an unselected path past the canvas. The edit is refused.
#[test]
fn removing_a_curvature_point_of_an_unselected_path_keeps_the_path_within_the_canvas() {
    let mut s = session();
    let anchors = json!([
        {"x": 3_999_900, "y": 0, "out": [3_999_910, 0]}, {"x": 3_999_900, "y": 1}, {"x": 3_999_900, "y": 100}, {"x": 3_999_800, "y": 100}
    ]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors, "closed": true})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let (before, undo) = (path(&s, id), undo_steps(&s));
    let error = s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 1, "curvature": true})).unwrap_err().to_string();
    assert!(error.contains("coordinates out of range"), "{error}");
    assert_eq!((path(&s, id), undo_steps(&s)), (before, undo));
}

/// A selected clipping group measures as its mask. A Smooth drag checks the paths it smooths in one
/// against the canvas, as it does a selected path.
#[test]
fn smoothing_an_unselected_path_that_reaches_past_the_canvas_is_refused() {
    let drag = json!({"points": [[90, 200], [250, 200], [410, 200]], "radius": 12, "fidelity": 2.5});
    for past_canvas in [false, true] {
        let mut s = session();
        let id = smooth_test_path(&mut s, &jagged_line_anchors(), false);
        let mask = s.execute("shape.rectangle", &json!({"x": 80, "y": 150, "width": 340, "height": 100})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [id.0, mask]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        assert!(!s.doc().unwrap().selection.objects.contains(&id), "the group is selected, not the path in it");
        let end = if past_canvas { 4_000_100.0 } else { 3_999_950.0 };
        s.edit("Add Subpath", |d, _| {
            if let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind {
                path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(3_999_900.0, 0.0), Point::new(end, 0.0)], false));
            }
            Ok(())
        })
        .unwrap();
        let (before, undo) = (path(&s, id), undo_steps(&s));
        let smoothed = s.execute("path.smoothRegion", &drag);
        if past_canvas {
            let error = smoothed.unwrap_err().to_string();
            assert!(error.contains("coordinates out of range"), "{error}");
            assert_eq!((path(&s, id), undo_steps(&s)), (before, undo));
        } else {
            assert_eq!(smoothed.unwrap()["ids"], json!([id.0]));
            assert_eq!(undo_steps(&s), undo + 1);
        }
    }
}

/// Held Space moves an anchor together with the handles the Anchor Point tool has shaped so far, and
/// the drag shapes them from the moved anchor once it is let go. Released with Space held or after
/// it, the drag is one undo step.
#[test]
fn anchor_point_tool_space_moves_the_anchor_with_its_shaped_handles() {
    let v = ViewInfo { snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..view() };
    let space = Mods { space: true, ..Mods::default() };
    let at = Point::new(220.0, 330.0);
    // (the press, the last pointer position, the handles after a release with Space held, after it)
    let cases = [
        // An anchor: mirrored handles are pulled out.
        ((200.0, 300.0), (260.0, 350.0), [(190.0, 290.0), (250.0, 370.0)], [(180.0, 310.0), (260.0, 350.0)]),
        // The outgoing handle: the incoming one only moves with the anchor.
        ((240.0, 320.0), (280.0, 340.0), [(180.0, 310.0), (250.0, 370.0)], [(180.0, 310.0), (280.0, 340.0)]),
    ];
    for (press, last, held, after) in cases {
        for (let_go, [h_in, h_out]) in [(false, held), (true, after)] {
            let mut s = session();
            s.prefs.show_handles_multiple_anchors = true;
            let anchors = json!([{"x": 100, "y": 300}, {"x": 200, "y": 300, "in": [160, 280], "out": [240, 320]}, {"x": 300, "y": 300}]);
            let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            let (before, undo) = (path(&s, id), undo_steps(&s));
            s.select_tool("anchorPoint", v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Down, press.0, press.1), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 230.0, 340.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 240.0, 350.0).with_mods(space), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 370.0).with_mods(space), v).unwrap();
            if let_go {
                s.pointer(&PointerEvent::new(PointerKind::Drag, last.0, last.1), v).unwrap();
                s.pointer(&PointerEvent::new(PointerKind::Up, last.0, last.1), v).unwrap();
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 370.0).with_mods(space), v).unwrap();
            }
            let what = format!("pressed at {press:?}, Space let go: {let_go}");
            let after = path(&s, id);
            let a = after.subpaths[0].anchors[1];
            assert_eq!((a.p, a.h_in, a.h_out), (at, Point::from(h_in), Point::from(h_out)), "{what}");
            for i in [0, 2] {
                assert_eq!(after.subpaths[0].anchors[i], before.subpaths[0].anchors[i], "{what}: the other anchors stay");
            }
            assert_eq!(undo_steps(&s), undo + 1, "{what}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(path(&s, id), before, "{what}: one undo step");
        }
    }
}

#[test]
fn scissors_opens_closed_path() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    click(&mut s, "scissors", 200.0, 150.0);
    let p = path(&s, id);
    assert!(!p.is_closed());
    assert_eq!(p.anchor_count(), 6);
    assert!(near(p.subpaths[0].anchors[0].p, Point::new(200.0, 150.0)));
    assert!(near(p.subpaths[0].anchors[5].p, Point::new(200.0, 150.0)));
}

/// Alt held with the Scissors tool switches it to the Add Anchor Point tool: a click adds an anchor
/// in one undo step and the path stays closed. Once Alt is let go, a click cuts again.
#[test]
fn scissors_with_alt_adds_an_anchor_point() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.select_tool("scissors", view()).unwrap();
    assert_eq!(gesture(&mut s, &[(200.0, 150.0)], Mods { alt: true, ..Mods::default() }), 1);
    let p = path(&s, id);
    assert_eq!(paths(&s).len(), 1);
    assert!(p.is_closed());
    assert_eq!(p.anchor_count(), 5);
    assert!(near(p.subpaths[0].anchors[2].p, Point::new(200.0, 150.0)));
    assert_eq!(s.tool_id(), "scissors");
    gesture(&mut s, &[(150.0, 200.0)], Mods::default());
    let p = path(&s, id);
    assert!(!p.is_closed());
    assert_eq!(p.anchor_count(), 7);
}

/// Shift+Alt with the Scissors tool cuts an open path and divides its width profile between the pieces in one undo
/// step, whatever the stored `scissorsCutWidthProfile` holds.
#[test]
fn scissors_shift_alt_cuts_the_width_profile() {
    let mut s = session();
    let id = line(&mut s, 100.0, 100.0, 300.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let lens = [(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)];
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": lens.iter().map(|&(t, l, r)| json!([t, l, r])).collect::<Vec<_>>()}))
        .unwrap();
    let v = view();
    s.select_tool("scissors", v).unwrap();
    let alt_shift = Mods { alt: true, shift: true, ..Mods::default() };
    assert_eq!(s.cursor(Point::new(200.0, 100.0), alt_shift, v), vectorcraft_tools::Cursor::Scissors);
    assert_eq!(gesture(&mut s, &[(200.0, 100.0)], alt_shift), 1);
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    let left_prof = s.doc().unwrap().doc.node(ps[0].0).unwrap().appearance.stroke().unwrap().profile.clone().unwrap();
    let right_prof = s.doc().unwrap().doc.node(ps[1].0).unwrap().appearance.stroke().unwrap().profile.clone().unwrap();
    let orig = vectorcraft_doc::WidthProfile { points: lens.to_vec() };
    assert_eq!(left_prof.points.first(), Some(&(0.0, 0.0, 0.0)));
    assert_eq!(left_prof.points.last(), Some(&(1.0, 1.0, 1.0)));
    assert_eq!(right_prof.points.first(), Some(&(0.0, 1.0, 1.0)));
    assert_eq!(right_prof.points.last(), Some(&(1.0, 0.0, 0.0)));
    assert!((left_prof.at(0.5).0 - orig.at(0.25).0).abs() <= 0.005);
    assert!((right_prof.at(0.5).0 - orig.at(0.75).0).abs() <= 0.005);
    // Undo restores the single path and original profile.
    s.execute("edit.undo", &json!({})).unwrap();
    let ps = paths(&s);
    assert_eq!(ps.len(), 1);
    assert_eq!(s.doc().unwrap().doc.node(ps[0].0).unwrap().appearance.stroke().unwrap().profile.as_ref().unwrap().points, lens);
    // A stored `false` no longer turns the cut off.
    s.execute("prefs.set", &json!({"key": "scissorsCutWidthProfile", "value": false})).unwrap();
    gesture(&mut s, &[(200.0, 100.0)], alt_shift);
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    assert_eq!(s.doc().unwrap().doc.node(ps[0].0).unwrap().appearance.stroke().unwrap().profile.as_ref().unwrap().points, left_prof.points);
}

#[test]
fn scissors_alt_shift_rotates_closed_path_width_profile() {
    let mut s = session();
    // Square perimeter 400: anchors (100,100) [0.0], (200,100) [0.25], (200,200) [0.5], (100,200) [0.75].
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let bulge = [(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (1.0, 1.0, 1.0)];
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": bulge.iter().map(|&(t, l, r)| json!([t, l, r])).collect::<Vec<_>>()}))
        .unwrap();
    s.execute("stroke.widthProfile.setStart", &json!({"id": id.0, "start": 0.25})).unwrap();
    let v = view();
    s.select_tool("scissors", v).unwrap();
    let alt_shift = Mods { alt: true, shift: true, ..Mods::default() };
    // Cut at anchor 2 (200, 200), path_t = 0.5 -> profile u = 0.25.
    gesture(&mut s, &[(200.0, 200.0)], alt_shift);
    let p = path(&s, id);
    assert!(!p.is_closed());
    let st = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().clone();
    assert_eq!(st.profile_start, 0.0);
    let orig = vectorcraft_doc::WidthProfile { points: bulge.to_vec() };
    let w25 = orig.at(0.25);
    let prof = st.profile.unwrap();
    assert_eq!(prof.points.first(), Some(&(0.0, w25.0, w25.1)));
    assert_eq!(prof.points.last(), Some(&(1.0, w25.0, w25.1)));
    assert!((prof.at(0.125).0 - orig.at(0.375).0).abs() <= 0.005);
    assert!((prof.at(0.25).0 - orig.at(0.5).0).abs() <= 0.005);
    assert!((prof.at(0.75).0 - orig.at(0.0).0).abs() <= 0.005);
}

#[test]
fn scissors_without_alt_shift_and_multi_subpath_keep_vsw_unchanged() {
    let mut s = session();
    let id = line(&mut s, 100.0, 100.0, 300.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let lens = [(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)];
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": lens.iter().map(|&(t, l, r)| json!([t, l, r])).collect::<Vec<_>>()}))
        .unwrap();
    click(&mut s, "scissors", 200.0, 100.0);
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    for (nid, _) in ps {
        assert_eq!(s.doc().unwrap().doc.node(nid).unwrap().appearance.stroke().unwrap().profile.as_ref().unwrap().points, lens);
    }

    // Multi-subpath path with Alt+Shift leaves shared VSW unchanged.
    let multi = two_subpaths(&mut s);
    s.execute("select.set", &json!({"ids": [multi.0]})).unwrap();
    s.execute("stroke.widthProfile.set", &json!({"ids": [multi.0], "points": lens.iter().map(|&(t, l, r)| json!([t, l, r])).collect::<Vec<_>>()}))
        .unwrap();
    s.execute("path.split", &json!({"id": multi.0, "subpath": 0, "anchor": 1, "cutWidthProfile": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(multi).unwrap().appearance.stroke().unwrap().profile.as_ref().unwrap().points, lens);
}

#[test]
fn scissors_cut_width_profile_preserves_global_edit_peer_profile() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 300.0, 100.0);
    let b = line(&mut s, 100.0, 200.0, 300.0, 200.0);
    let lens = [(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)];
    let taper = [(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)];
    s.execute("stroke.widthProfile.set", &json!({"ids": [a.0], "points": lens.iter().map(|&(t, l, r)| json!([t, l, r])).collect::<Vec<_>>()}))
        .unwrap();
    s.execute("stroke.widthProfile.set", &json!({"ids": [b.0], "points": taper.iter().map(|&(t, l, r)| json!([t, l, r])).collect::<Vec<_>>()}))
        .unwrap();
    // The cut path keeps its brush's own size, and its peer follows its points.
    let art = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 5})).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "art", "name": "Band", "ids": [art]})).unwrap();
    s.execute("brush.apply", &json!({"ids": [a.0, b.0], "name": "Band"})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "useWidthProfile": false})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [b.0], "useWidthProfile": true})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.globalEdit", &json!({})).unwrap();
    s.execute("path.split", &json!({"id": a.0, "segment": 0, "t": 0.5, "cutWidthProfile": true})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let peer = doc.node(b).unwrap().appearance.stroke().unwrap();
    assert_eq!(peer.profile.as_ref().unwrap().points, taper);
    assert!(peer.brush_uses_width_profile, "the peer keeps following its own points");
}

#[test]
fn scissors_splits_open_path_in_two() {
    let mut s = session();
    let id = line(&mut s, 100.0, 100.0, 300.0, 100.0);
    click(&mut s, "scissors", 150.0, 100.0);
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    assert!(near(path(&s, id).subpaths[0].anchors[1].p, Point::new(150.0, 100.0)));
    assert!(near(ps[1].1.subpaths[0].anchors[0].p, Point::new(150.0, 100.0)));
    assert_eq!(ps[1].1.subpaths[0].anchors[1].p, Point::new(300.0, 100.0));
    // One of the two new end points is selected: a Direct Selection drag from the cut pulls the
    // second piece's end away and leaves the first piece as it was.
    assert_eq!(s.doc().unwrap().selection.objects, [ps[1].0]);
    assert_eq!(selected_anchors(&s, ps[1].0), [(0, 0)]);
    drag(&mut s, "directSelection", &[(150.0, 100.0), (150.0, 115.0), (150.0, 130.0)], Mods::default());
    assert_eq!(path(&s, id), ps[0].1);
    let moved = anchor_points(&s, ps[1].0);
    assert!(near(moved[0], Point::new(150.0, 130.0)) && moved[1] == Point::new(300.0, 100.0), "{moved:?}");
    // Clicking an end point is refused without panicking.
    assert!(s.execute("path.split", &json!({"id": id.0, "subpath": 0, "anchor": 0})).is_err());
}

/// An ellipse cut once with the Scissors tool, at an anchor or along a segment, opens with its two
/// ends on top of each other and one of them selected. A short Direct Selection drag from there,
/// plain or with Shift, moves that end alone with its handles, in one undo step, so the open path
/// becomes one turn that spirals out; every other anchor stays where it was.
#[test]
fn scissors_cut_ellipse_end_drags_alone() {
    let mods = [Mods::default(), Mods { shift: true, ..Mods::default() }];
    for at_anchor in [true, false] {
        for m in mods {
            let mut s = session();
            drag(&mut s, "ellipse", &[(100.0, 100.0), (200.0, 200.0), (300.0, 200.0)], Mods::default());
            let id = paths(&s)[0].0;
            let ellipse = path(&s, id);
            let cut = if at_anchor {
                ellipse.subpaths[0].anchors[0].p
            } else {
                use kurbo::ParamCurve;
                ellipse.subpaths[0].segment(1).eval(0.5)
            };
            click(&mut s, "scissors", cut.x, cut.y);
            let opened = path(&s, id);
            let sp = &opened.subpaths[0];
            assert!(!sp.closed && near(sp.anchors[0].p, cut) && near(sp.anchors[sp.anchors.len() - 1].p, cut), "{sp:?}");
            assert_eq!(s.doc().unwrap().selection.objects, [id]);
            assert_eq!(selected_anchors(&s, id), [(0, 0)]);
            // Shift is pressed once the drag is under way: held at the press it toggles the anchor.
            let v = view();
            s.select_tool("directSelection", v).unwrap();
            let undo = undo_steps(&s);
            s.pointer(&PointerEvent::new(PointerKind::Down, cut.x, cut.y), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, cut.x + 4.0, cut.y + 4.0).with_mods(m), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, cut.x + 8.0, cut.y + 8.0).with_mods(m), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Up, cut.x + 8.0, cut.y + 8.0).with_mods(m), v).unwrap();
            assert_eq!(undo_steps(&s), undo + 1);
            let after = path(&s, id);
            let (old, new) = (&sp.anchors.to_vec(), &after.subpaths[0].anchors.to_vec());
            assert_eq!(new.len(), old.len());
            assert_eq!(new[1..], old[1..], "only the dragged end moves (at anchor: {at_anchor}, {m:?})");
            let d = Point::new(cut.x + 8.0, cut.y + 8.0) - cut;
            assert!(near(new[0].p, old[0].p + d) && near(new[0].h_out, old[0].h_out + d) && near(new[0].h_in, new[0].p), "{:?}", new[0]);
        }
    }
}

/// The Scissors tool on a path of several subpaths: the cut end stays selected in the subpath it
/// opened, and a second cut of that subpath selects the end of the new piece.
#[test]
fn scissors_cut_in_a_compound_path_selects_the_cut_end() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let square =
        |x: f64| json!({"closed": true, "anchors": [{"x": x, "y": 100}, {"x": x + 100.0, "y": 100}, {"x": x + 100.0, "y": 200}, {"x": x, "y": 200}]});
    s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": [square(100.0), square(300.0)]})).unwrap();
    click(&mut s, "scissors", 400.0, 100.0);
    let pd = path(&s, id);
    assert!(pd.subpaths[0].closed && !pd.subpaths[1].closed && pd.subpaths[1].anchors[0].p == Point::new(400.0, 100.0), "{pd:?}");
    assert_eq!(selected_anchors(&s, id), [(1, 0)]);
    // Cut again at the opened subpath's corner (400, 200): its second piece follows it.
    click(&mut s, "scissors", 400.0, 200.0);
    let pd = path(&s, id);
    assert_eq!(pd.subpaths.len(), 3);
    assert_eq!(pd.subpaths[2].anchors[0].p, Point::new(400.0, 200.0));
    assert_eq!(selected_anchors(&s, id), [(2, 0)]);
    drag(&mut s, "directSelection", &[(400.0, 200.0), (410.0, 210.0), (420.0, 220.0)], Mods::default());
    let after = path(&s, id);
    assert_eq!(after.subpaths[2].anchors[0].p, Point::new(420.0, 220.0));
    assert_eq!(after.subpaths[1], pd.subpaths[1]);
    assert_eq!(after.subpaths[0], pd.subpaths[0]);
}

#[test]
fn knife_cuts_rect_into_two_pieces() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    drag(&mut s, "knife", &[(200.0, 50.0), (210.0, 150.0), (200.0, 250.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    let total: f64 = ps.iter().map(|(_, p)| area(p)).sum();
    assert!((total - 20000.0).abs() < 50.0, "{total}");
    assert!(ps.iter().all(|(_, p)| p.is_closed() && area(p) > 9000.0));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paths(&s).len(), 1);
}

#[test]
fn freehand_knife_uses_fewer_anchors_without_changing_the_split() {
    let mut s = session();
    let shape = rect(&mut s, 120.0, 80.0, 230.0, 240.0);
    let original = path(&s, shape);
    let points: Vec<_> = (0..=160)
        .map(|i| {
            let t = f64::from(i) / 160.0;
            [80.0 + 330.0 * t, 200.0 + 20.0 * (t * std::f64::consts::TAU).sin()]
        })
        .collect();
    let count = |s: &Session| paths(s).iter().map(|(_, path)| path.anchor_count()).sum::<usize>();
    let full_area = |s: &Session| paths(s).iter().map(|(_, path)| area(path)).sum::<f64>();
    s.execute("path.knife", &json!({"points": points})).unwrap();
    assert_eq!(paths(&s).len(), 2);
    let sampled_anchors = count(&s);
    let sampled_area = full_area(&s);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, shape), original);

    let undo = s.doc().unwrap().history.undo.len();
    s.execute("path.knife", &json!({"points": points, "fidelity": 1.0})).unwrap();
    let cut = paths(&s);
    assert_eq!(cut.len(), 2);
    assert!(cut.iter().all(|(_, path)| path.is_closed() && path.subpaths.len() == 1));
    let fitted_anchors = count(&s);
    assert!(fitted_anchors * 2 < sampled_anchors, "the fitted cut has {fitted_anchors} anchors versus {sampled_anchors} sampled anchors");
    assert!((full_area(&s) - sampled_area).abs() < 5.0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, shape), original);
    assert!(s.execute("path.knife", &json!({"points": points, "fidelity": "unknown"})).is_err());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// An Alt-drag with the Knife cuts along the straight line from the press point to the release,
/// wherever the drag went between, and Shift+Alt along the nearest 45° step, in one undo step.
#[test]
fn knife_alt_drag_cuts_along_a_straight_line() {
    let alt = Mods { alt: true, ..Default::default() };
    let shift_alt = Mods { shift: true, alt: true, ..Default::default() };
    // From (150, 50) to (250, 250) the line crosses the rectangle's top at x 175 and its bottom at
    // x 225, so the left piece holds 10000 pt²; a vertical cut at x 150 leaves 5000 pt².
    for (m, to, left, top, bottom) in [
        (alt, (250.0, 250.0), 10000.0, Point::new(175.0, 100.0), Point::new(225.0, 200.0)),
        (shift_alt, (160.0, 240.0), 5000.0, Point::new(150.0, 100.0), Point::new(150.0, 200.0)),
    ] {
        let mut s = session();
        rect(&mut s, 100.0, 100.0, 200.0, 100.0);
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("knife", view()).unwrap();
        assert_eq!(gesture(&mut s, &[(150.0, 50.0), (290.0, 150.0), to], m), 1, "{m:?}: one undo step");
        let ps = paths(&s);
        assert_eq!(ps.len(), 2, "{m:?}");
        let small = ps.iter().map(|(_, p)| area(p)).fold(f64::INFINITY, f64::min);
        assert!((small - left).abs() < 1e-3, "{m:?}: {small}");
        // Both pieces end on the line itself, so no gap is left between them.
        for (_, piece) in &ps {
            let anchors = &piece.subpaths[0].anchors;
            assert!(anchors.iter().any(|a| a.p.distance(top) < 1e-3), "{m:?}: missing top cut boundary at {top:?}: {anchors:?}");
            assert!(anchors.iter().any(|a| a.p.distance(bottom) < 1e-3), "{m:?}: missing bottom cut boundary at {bottom:?}: {anchors:?}");
        }
    }
}

/// A Knife cut removes nothing: the pieces of a circle cut by a curved drag have the circle's area
/// together, along the drag's points and along the path fitted to them.
#[test]
fn knife_pieces_keep_the_whole_area() {
    let points: Vec<_> = (0..=60).map(|i| f64::from(i) / 60.0).map(|t| [80.0 + 240.0 * t, 200.0 + 30.0 * (t * 5.0).sin()]).collect();
    for params in [json!({"points": points}), json!({"points": points, "fidelity": 1.0})] {
        let mut s = session();
        let r = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
        let whole = area(&path(&s, NodeId(r["id"].as_u64().unwrap())));
        s.execute("path.knife", &params).unwrap();
        let ps = paths(&s);
        assert_eq!(ps.len(), 2, "{params}");
        let total: f64 = ps.iter().map(|(_, p)| area(p)).sum();
        // A gap 0.05 pt wide along the cut takes more than 10 pt².
        assert!((total - whole).abs() < 0.5, "{params}: {total}, not {whole}");
    }
}

/// The drag comes in from the left, crosses itself around a rectangle 20 by 30 pt and ends inside
/// the shape. The Knife cuts that rectangle out, and the ends of the drag leave no edge in the rest.
#[test]
fn knife_cuts_out_the_loop_of_a_drag() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("path.knife", &json!({"points": [[90, 150], [160, 150], [160, 180], [140, 180], [140, 120]]})).unwrap();
    let mut ps: Vec<PathData> = paths(&s).into_iter().map(|(_, p)| p).collect();
    ps.sort_by(|a, b| area(a).total_cmp(&area(b)));
    let [cut_out, rest] = &ps[..] else { panic!("two pieces, not {ps:?}") };
    assert!((area(cut_out) - 600.0).abs() < 1e-3, "{cut_out:?}");
    assert!((area(rest) - 9400.0).abs() < 1e-3, "{rest:?}");
    assert_eq!((cut_out.subpaths.len(), rest.subpaths.len()), (1, 2), "the rest is the square with a hole: {rest:?}");
}

/// A cut through the hole of a path gives two pieces without a hole, and a cut that stops in the
/// hole changes nothing.
#[test]
fn knife_cuts_a_path_through_its_hole() {
    let mut s = session();
    let r = s.execute("path.create", &json!({"d": "M100 100H200V200H100Z M130 130V170H170V130Z"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let (before, undo) = (path(&s, id), s.doc().unwrap().history.undo.len());
    let stopped = s.execute("path.knife", &json!({"points": [[150, 90], [150, 150]]})).unwrap();
    assert_eq!(stopped["ids"], json!([]));
    assert_eq!((path(&s, id), s.doc().unwrap().history.undo.len()), (before, undo));
    s.execute("path.knife", &json!({"points": [[150, 90], [150, 210]]})).unwrap();
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    for (_, piece) in &ps {
        assert_eq!(piece.subpaths.len(), 1, "{piece:?}");
        assert!((area(piece) - 4200.0).abs() < 1e-3, "{piece:?}");
    }
}

/// A path that crosses itself is cut along the drag alone, not also where it crosses itself.
#[test]
fn knife_does_not_cut_a_path_where_it_crosses_itself() {
    let mut s = session();
    // Two squares that overlap, 17500 pt² together under the non-zero rule.
    s.execute("path.create", &json!({"d": "M100 100H200V200H100Z M150 150H250V250H150Z"})).unwrap();
    s.execute("path.knife", &json!({"points": [[90, 175], [260, 175]]})).unwrap();
    let ps = paths(&s);
    assert_eq!(ps.len(), 2, "{ps:?}");
    let total: f64 = ps.iter().map(|(_, p)| area(p)).sum();
    assert!((total - 17500.0).abs() < 1e-3, "{total}");
}

/// A cut that ends inside one island of a compound path changes nothing: the islands stay one object.
#[test]
fn knife_partial_cut_keeps_the_islands_of_a_compound_path_together() {
    let mut s = session();
    let ids = [100.0, 300.0].map(|x| rect(&mut s, x, 100.0, 100.0, 100.0).0);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let (before, undo) = (paths(&s), s.doc().unwrap().history.undo.len());
    let r = s.execute("path.knife", &json!({"points": [[150, 50], [150, 150]]})).unwrap();
    assert_eq!(r["ids"], json!([]));
    assert_eq!((paths(&s), s.doc().unwrap().history.undo.len()), (before, undo));
}

/// The pieces of a cut clipping path stay in one path. A second Knife cut or the Eraser keeps the
/// first cut between them, also when that cut a piece out of the middle.
#[test]
fn a_clipping_path_keeps_an_earlier_knife_cut() {
    let line = |x: i32| ("path.knife", json!({"points": [[x, 90], [x, 210]]}));
    // Cuts out the rectangle from (140, 150) to (160, 180).
    let loop_cut = ("path.knife", json!({"points": [[90, 150], [160, 150], [160, 180], [140, 180], [140, 120]]}));
    let erase = ("path.eraseRegion", json!({"rect": [180, 180, 30, 30]}));
    let square = "M100 100H200V200H100Z";
    // With a larger square beside it that runs the other way.
    let two = "M100 100H200V200H100Z M300 100V300H500V100Z";
    for (d, first, second, want) in [
        (square, line(130), line(170), vec![3000.0, 3000.0, 4000.0]),
        // The square without the piece (its outline and the hole), split at x 120, and the piece.
        (square, loop_cut.clone(), line(120), vec![600.0, 600.0, 2000.0, 8000.0]),
        (two, loop_cut, line(120), vec![600.0, 600.0, 2000.0, 8000.0, 40000.0]),
        (square, line(130), erase, vec![3000.0, 6600.0]),
    ] {
        let mut s = session();
        let art = rect(&mut s, 0.0, 0.0, 600.0, 400.0);
        let mask = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
        for (command, params) in [&first, &second] {
            s.execute(command, params).unwrap();
        }
        let mut areas: Vec<f64> = path(&s, mask).subpaths.iter().map(|sp| sp.area().abs()).collect();
        areas.sort_by(f64::total_cmp);
        assert_eq!(areas.len(), want.len(), "{first:?} {second:?}: {areas:?}");
        for (got, want) in areas.iter().zip(&want) {
            assert!((got - want).abs() < 1e-3, "{first:?} {second:?}: {areas:?}");
        }
    }
}

/// A freehand Knife cut across the edge that two pieces of a clipping path share passes it at one
/// point, though the path fitted to the drag saves anchors in the right piece only.
#[test]
fn a_fitted_knife_cut_has_no_step_where_two_pieces_meet() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 400.0, 300.0);
    let mask = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    s.execute("path.knife", &json!({"points": [[200, 90], [200, 210]]})).unwrap();
    // One straight step through the left piece and past the shared edge, then an unsteady line.
    let mut points = vec![[90.0, 150.0], [205.0, 153.0]];
    points.extend((1..=100).map(f64::from).map(|i| [205.0 + 1.05 * i, 153.0 + 12.0 * (i * 0.06).sin() + 0.3 * (i * 2.1).sin()]));
    s.execute("path.knife", &json!({"points": points, "fidelity": 2.0})).unwrap();
    let cut = path(&s, mask);
    assert_eq!(cut.subpaths.len(), 4, "{cut:?}");
    let on_edge = |p: &Point| (p.x - 200.0).abs() < 1e-6 && p.y > 100.5 && p.y < 199.5;
    let crossings: Vec<f64> = cut.subpaths.iter().flat_map(|sp| &sp.anchors).map(|a| a.p).filter(on_edge).map(|p| p.y).collect();
    assert_eq!(crossings.len(), 4, "one corner of each piece: {crossings:?}");
    assert!(crossings.iter().all(|y| (y - crossings[0]).abs() < 1e-6), "{crossings:?}");
}

/// Two small squares of a clipping path run opposite ways, so the place where they overlap is
/// empty. It stays empty when the Knife cuts the large square beside them.
#[test]
fn a_clipping_path_keeps_a_small_empty_overlap_away_from_a_knife_cut() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 6000.0, 5000.0);
    let d = "M100 100H4100V4100H100Z M5000 100H5010V110H5000Z M5009.5 109V119H5019.5V109Z";
    let mask = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    let fills = |s: &Session| {
        let outline = path(s, mask).to_bezpath();
        [(5005.0, 105.0), (5015.0, 115.0), (5009.75, 109.5)]
            .map(|(x, y)| craft_geom::hit::fill_contains(&outline, FillRule::NonZero, Point::new(x, y)))
    };
    let before = path(&s, mask);
    assert_eq!(fills(&s), [true, true, false], "before");
    s.execute("path.knife", &json!({"points": [[2000, 90], [2000, 4110]]})).unwrap();
    assert_ne!(path(&s, mask), before, "the large square is cut");
    assert_eq!(fills(&s), [true, true, false], "after");
}

/// The Eraser takes a corner off one square of a clipping path. A piece cut out of the other square
/// before that stays separate at the next Knife cut, whichever way the squares run.
#[test]
fn a_clipping_path_keeps_a_knife_cut_after_the_eraser() {
    for d in ["M100 100H200V200H100Z M300 100H500V300H300Z", "M100 100V200H200V100Z M300 100V300H500V100Z"] {
        let mut s = session();
        let art = rect(&mut s, 0.0, 0.0, 600.0, 400.0);
        let mask = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
        // Cuts out the rectangle from (140, 150) to (160, 180).
        s.execute("path.knife", &json!({"points": [[90, 150], [160, 150], [160, 180], [140, 180], [140, 120]]})).unwrap();
        s.execute("path.eraseRegion", &json!({"rect": [480, 280, 30, 30]})).unwrap();
        s.execute("path.knife", &json!({"points": [[120, 90], [120, 210]]})).unwrap();
        let mut areas: Vec<f64> = path(&s, mask).subpaths.iter().map(|sp| sp.area().abs()).collect();
        areas.sort_by(f64::total_cmp);
        // The piece and the hole it leaves, the two parts of its square, and the other square.
        let want = [600.0, 600.0, 2000.0, 8000.0, 39600.0];
        assert_eq!(areas.len(), want.len(), "{d}: {areas:?}");
        assert!(areas.iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-3), "{d}: {areas:?}");
    }
}

/// Squares of a compound path that share an edge are split along the drag only, not also where they meet.
#[test]
fn knife_does_not_split_a_compound_path_where_its_squares_meet() {
    let mut s = session();
    let ids = [100.0, 200.0].map(|x| rect(&mut s, x, 100.0, 100.0, 100.0).0);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let r = s.execute("path.knife", &json!({"points": [[150, 90], [150, 210]]})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 2, "{r}");
}

/// Art with too many segments to cut stays as it is with a warning, and the drag still cuts the rest.
#[test]
fn knife_cuts_the_rest_when_some_art_cannot_be_cut() {
    let mut s = session();
    let n = craft_pathops::SHAPE_BUILDER_MAX_SEGMENTS;
    // A comb: a rectangle with a zigzag left edge.
    let teeth = (0..=n).map(|i| json!({"x": if i % 2 == 0 { 100.0 } else { 101.0 }, "y": 100.0 + 0.01 * i as f64}));
    let ends = [json!({"x": 200.0, "y": 100.0 + 0.01 * n as f64}), json!({"x": 200.0, "y": 100.0})];
    let r = s.execute("path.create", &json!({"anchors": teeth.chain(ends).collect::<Vec<_>>(), "closed": true})).unwrap();
    let comb = NodeId(r["id"].as_u64().unwrap());
    let before = path(&s, comb);
    rect(&mut s, 120.0, 120.0, 40.0, 40.0);
    s.execute("select.none", &json!({})).unwrap();
    let out = s.execute("path.knife", &json!({"points": [[140, 90], [140, 210]]})).unwrap();
    assert_eq!(out["ids"].as_array().unwrap().len(), 2, "the rectangle is in two pieces");
    assert!(out["warning"].as_str().is_some_and(|w| w.starts_with("Some art was left uncut")), "{}", out["warning"]);
    assert!(path(&s, comb) == before, "the comb changed");
}

/// A drag with more segments than the cut can be worked out for is refused and changes nothing.
#[test]
fn knife_refuses_a_drag_with_too_many_segments() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let (before, undo) = (path(&s, id), s.doc().unwrap().history.undo.len());
    let points: Vec<_> = (0..=craft_pathops::SHAPE_BUILDER_MAX_SEGMENTS).map(|i| [90.0 + 0.001 * i as f64, 150.0]).collect();
    let err = s.execute("path.knife", &json!({"points": points})).unwrap_err().to_string();
    assert!(err.contains("the cut cannot be made on this art"), "{err}");
    assert_eq!((path(&s, id), s.doc().unwrap().history.undo.len()), (before, undo));
}

#[test]
fn knife_partial_cut_does_nothing() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    let r = s.execute("path.knife", &json!({"points": [[200, 50], [200, 150]]})).unwrap();
    assert_eq!(r["ids"], json!([]));
    assert_eq!(path(&s, id).anchor_count(), 4);
}

/// A Knife cut across a clip group's clipping path keeps both pieces in the clipping path, so the
/// art clipped by either piece stays visible and the clipped art never becomes the mask.
#[test]
fn knife_keeps_both_pieces_of_a_clipping_path_in_the_mask() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 300.0, 300.0);
    s.execute("paint.setFill", &json!({"ids": [art.0], "color": "#0000ff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [art.0], "none": true})).unwrap();
    let mask = rect(&mut s, 50.0, 50.0, 200.0, 200.0);
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    let group = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
    let children = |s: &Session| s.doc().unwrap().doc.node(group).unwrap().children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>();
    let check = |s: &Session, contours: usize| {
        assert_eq!(children(s), [art, mask], "the mask stays on top and the art stays the art");
        assert_eq!(s.doc().unwrap().doc.node(group).unwrap().clipping_path().map(|n| n.id), Some(mask));
        assert_eq!(path(s, mask).subpaths.len(), contours);
        let image = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 300, 300, craft_geom::Affine::IDENTITY, &Default::default());
        for (x, y) in [(100, 150), (200, 150), (60, 60), (240, 240)] {
            assert_eq!(image.pixel(x, y), [0, 0, 255, 255], "clipped art shows at ({x}, {y})");
        }
        for (x, y) in [(20, 150), (280, 150), (150, 20)] {
            assert_eq!(image.pixel(x, y)[3], 0, "nothing shows outside the mask at ({x}, {y})");
        }
    };
    check(&s, 1);
    let undo = s.doc().unwrap().history.undo.len();
    let out = s.execute("path.knife", &json!({"points": [[150, 0], [150, 300]]})).unwrap();
    assert_eq!(out["ids"], json!([mask.0]));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    check(&s, 2);
    s.execute("edit.undo", &json!({})).unwrap();
    check(&s, 1);
    s.execute("edit.redo", &json!({})).unwrap();
    check(&s, 2);
}

#[test]
fn eraser_splits_shapes_and_lines() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    line(&mut s, 100.0, 300.0, 300.0, 300.0);
    s.execute("select.none", &json!({})).unwrap();
    drag(&mut s, "eraser", &[(200.0, 50.0), (200.0, 350.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 4, "two rect halves + two line pieces");
    let closed: Vec<&PathData> = ps.iter().map(|p| &p.1).filter(|p| p.is_closed()).collect();
    assert_eq!(closed.len(), 2);
    let total: f64 = closed.iter().map(|p| area(p)).sum();
    assert!((total - (20000.0 - 1000.0)).abs() < 50.0, "{total}");
    let open: Vec<&PathData> = ps.iter().map(|p| &p.1).filter(|p| !p.is_closed()).collect();
    let len: f64 = open.iter().map(|p| p.length()).sum();
    assert!((len - 190.0).abs() < 0.1, "{len}");
}

#[test]
fn a_fixed_eraser_drag_keeps_its_cut_shape_with_fewer_anchors() {
    use craft_pathops::{BoolOp, boolean};

    let points: Vec<_> = (0..=210)
        .map(|i| {
            let y = f64::from(i);
            (140.0 + 24.0 * (y / 33.0).sin(), 35.0 + y)
        })
        .collect();
    let mut sampled = session();
    rect(&mut sampled, 45.0, 55.0, 195.0, 165.0);
    // The long line needs outline crossings after the even samples reach their limit.
    line(&mut sampled, -50000.0, 235.0, 50000.0, 235.0);
    sampled.execute("select.none", &json!({})).unwrap();
    sampled.execute("path.eraseRegion", &json!({"points": points, "size": 10})).unwrap();
    let mut fitted = session();
    let source = rect(&mut fitted, 45.0, 55.0, 195.0, 165.0);
    let source_line = line(&mut fitted, -50000.0, 235.0, 50000.0, 235.0);
    let original = path(&fitted, source);
    let original_line = path(&fitted, source_line);
    fitted.execute("select.none", &json!({})).unwrap();
    drag(&mut fitted, "eraser", &points, Mods::default());

    let cut = |s: &Session| -> PathData {
        let pieces: Vec<_> = paths(s).into_iter().filter(|(_, p)| p.is_closed()).collect();
        assert_eq!(pieces.len(), 2, "the eraser splits the rectangle in two");
        assert!(pieces.iter().all(|(_, p)| p.subpaths.len() == 1), "neither piece gains holes");
        PathData::new(pieces.into_iter().flat_map(|(_, p)| p.subpaths).collect())
    };
    let open_cut = |s: &Session| -> Vec<PathData> { paths(s).into_iter().map(|(_, p)| p).filter(|p| !p.is_closed()).collect() };
    assert_eq!(open_cut(&sampled).len(), 2, "the sampled eraser splits the line in two");
    let cut_ends = |s: &Session| -> Vec<Point> { open_cut(s).iter().flat_map(|p| p.anchors().map(|(_, _, a)| a.p).collect::<Vec<_>>()).collect() };
    let (from_samples, from_fit) = (cut_ends(&sampled), cut_ends(&fitted));
    assert_eq!(from_samples.len(), from_fit.len(), "the fitted region splits the line in two as well");
    assert!(from_samples.iter().zip(&from_fit).all(|(a, b)| a.distance(*b) < 1.0), "within a pixel: {from_samples:?} {from_fit:?}");
    let sampled = cut(&sampled);
    let result = cut(&fitted);
    assert!(sampled.anchor_count() > 100, "the original journal command keeps the sampled cutter");
    assert!(result.anchor_count() < sampled.anchor_count() / 4, "the fixed-tip gesture fits the curve");
    assert_eq!(result.bounds(), sampled.bounds(), "the source's outer edges keep their positions");
    let changed = boolean(&sampled, FillRule::NonZero, &result, FillRule::NonZero, BoolOp::Xor);
    // The cut's two edges are over 110 pt long each.
    assert!(area(&changed) < 110.0 * 2.0 / 4.0, "the cut's edges moved by a quarter of a pixel or more: {} square points", area(&changed));
    fitted.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paths(&fitted), vec![(source, original), (source_line, original_line)], "undo restores the drawing");
}

#[test]
fn eraser_fidelity_fits_zero_variation_modes_as_fixed() {
    // The pressure outline also fits curves. Oscillating pressure keeps its boundary more
    // detailed than the fixed tip's, so the active Size case can distinguish the two cutters.
    let points: Vec<_> = (0..=210)
        .map(|i| {
            let y = f64::from(i);
            json!([140.0 + 24.0 * (y / 33.0).sin(), 35.0 + y, 0.5 + 0.45 * (y / 3.0).sin(), 30, 20, y, y / 210.0])
        })
        .collect();
    let cut = |request: &serde_json::Value| {
        let mut s = session();
        rect(&mut s, 45.0, 55.0, 195.0, 165.0);
        s.execute("path.eraseRegion", request).unwrap();
        paths(&s).into_iter().map(|(_, p)| p).collect::<Vec<_>>()
    };
    let mut request = json!({"points": points, "size": 10, "angle": 25, "roundness": 65});
    let sampled = cut(&request);
    request["fidelity"] = json!(0.03125);
    let fixed = cut(&request);
    assert_eq!(fixed.len(), 2, "the fixed tip splits the filled rectangle");
    let anchors = |pieces: &[PathData]| pieces.iter().map(PathData::anchor_count).sum::<usize>();
    assert!(anchors(&fixed) < anchors(&sampled) / 4, "the baseline fixed tip uses a fitted cutter");
    for (mode_key, variation_key) in [("angleMode", "angleVariation"), ("roundnessMode", "roundnessVariation"), ("sizeMode", "sizeVariation")] {
        let mut inactive = request.clone();
        inactive[mode_key] = json!("fixed");
        inactive[variation_key] = json!(1);
        assert_eq!(cut(&inactive), fixed, "{mode_key}: Fixed ignores a stored variation amount");
        for mode in ["random", "pressure", "tilt", "bearing", "rotation", "stylusWheel"] {
            let mut varied = request.clone();
            varied[mode_key] = json!(mode);
            varied[variation_key] = json!(0);
            assert_eq!(cut(&varied), fixed, "{mode_key}: {mode} with zero variation keeps the fitted fixed-tip cut");
            varied[variation_key] = json!(1);
            let active = cut(&varied);
            assert!(anchors(&active) > anchors(&fixed), "{mode_key}: active {mode} variation keeps its sampled sweep");
        }
        let mut invalid = request.clone();
        invalid[mode_key] = json!("pressure");
        invalid[variation_key] = json!(-1);
        let mut s = session();
        let id = rect(&mut s, 45.0, 55.0, 195.0, 165.0);
        let original = path(&s, id);
        let error = s.execute("path.eraseRegion", &invalid).unwrap_err();
        assert!(error.to_string().contains(variation_key), "{error}");
        assert_eq!(paths(&s), vec![(id, original)], "invalid {variation_key} leaves the drawing unchanged");
    }
}

#[test]
fn eraser_fidelity_fits_loops_and_keeps_corners_and_pressure_tips_sampled() {
    let corner = (0..90).map(|i| json!([140, 25 + i])).chain((0..90).map(|i| json!([140 + i, 115]))).collect::<Vec<_>>();
    let pressure = (0..90)
        .map(|i| {
            let x = f64::from(i);
            json!([140.0 + 20.0 * (x / 20.0).sin(), 50.0 + 2.0 * x, x / 89.0])
        })
        .collect::<Vec<_>>();
    let looping = (0..=180)
        .map(|i| {
            let angle = f64::from(i) * (std::f64::consts::TAU - 0.12) / 180.0;
            json!([140.0 + 32.0 * angle.cos(), 140.0 + 32.0 * angle.sin()])
        })
        .collect::<Vec<_>>();
    for (points, mode, variation, keeps_island) in [(corner, "fixed", 0, false), (looping, "fixed", 0, true), (pressure, "pressure", 8, false)] {
        let cut = |p: &serde_json::Value| {
            let mut s = session();
            rect(&mut s, 45.0, 55.0, 195.0, 165.0);
            s.execute("path.eraseRegion", p).unwrap();
            paths(&s)
        };
        let mut request = json!({"points": points, "size": 16, "sizeMode": mode, "sizeVariation": variation});
        let sampled = cut(&request);
        request["fidelity"] = json!(0.03125);
        let fitted = cut(&request);
        if !keeps_island {
            assert_eq!(fitted, sampled, "{mode}: fidelity leaves the sampled cut unchanged");
            continue;
        }
        let anchors = |pieces: &[(NodeId, PathData)]| pieces.iter().map(|(_, p)| p.anchor_count()).sum::<usize>();
        assert!(anchors(&fitted) < anchors(&sampled) / 4, "a drag that loops back is fitted too");
        for pieces in [&sampled, &fitted] {
            assert_eq!(pieces.len(), 2, "the nearly closed sweep leaves an island");
            assert!(pieces.iter().any(|(_, p)| p.subpaths.len() == 2), "the outer piece keeps its hole");
        }
    }
}

#[test]
fn eraser_fidelity_bounds_fitting_and_keeps_short_sweeps_sampled() {
    for count in [1, 2, 1024, 1025] {
        let points: Vec<_> = (0..count)
            .map(|i| {
                let t = f64::from(i) / f64::from((count - 1).max(1));
                json!([140.0 + 24.0 * (210.0 * t / 33.0).sin(), 35.0 + 210.0 * t])
            })
            .collect();
        let cut = |request: &serde_json::Value| {
            let mut s = session();
            rect(&mut s, 45.0, 55.0, 195.0, 165.0);
            s.execute("path.eraseRegion", request).unwrap();
            paths(&s)
        };
        let mut request = json!({"points": points, "size": 10});
        let sampled = cut(&request);
        request["fidelity"] = json!(0.03125);
        let fitted = cut(&request);
        if count == 1024 {
            let anchors = |pieces: &[(NodeId, PathData)]| pieces.iter().map(|(_, p)| p.anchor_count()).sum::<usize>();
            assert!(anchors(&fitted) < anchors(&sampled) / 4, "the last eligible sweep fits");
        } else {
            assert_eq!(fitted, sampled, "{count} samples keep the original cutter");
        }
        request["fidelity"] = serde_json::Value::Null;
        assert_eq!(cut(&request), sampled, "null fidelity keeps the original cutter");
    }
}

#[test]
fn eraser_fidelity_refuses_marquees_without_changing_the_drawing() {
    let mut s = session();
    let id = rect(&mut s, 45.0, 55.0, 195.0, 165.0);
    let original = path(&s, id);
    let undo = undo_steps(&s);
    let mut request = json!({"rect": [100, 50, 20, 180], "fidelity": 0.03125});
    let error = s.execute("path.eraseRegion", &request).unwrap_err();
    assert!(error.to_string().contains("fidelity"), "{error}");
    assert_eq!(paths(&s), vec![(id, original)]);
    assert_eq!(undo_steps(&s), undo);
    request["fidelity"] = serde_json::Value::Null;
    s.execute("path.eraseRegion", &request).unwrap();
    assert_eq!(paths(&s).len(), 2, "null fidelity still allows the marquee cut");
    assert_eq!(undo_steps(&s), undo + 1);
}

#[test]
fn eraser_refuses_out_of_range_fidelity_before_cutting() {
    let mut s = session();
    let id = rect(&mut s, 45.0, 55.0, 195.0, 165.0);
    let original = path(&s, id);
    for fidelity in [json!(0), json!(-0.01), json!(4000), json!("bad")] {
        let error = s.execute("path.eraseRegion", &json!({"points": [[140, 35], [140, 245]], "fidelity": fidelity})).unwrap_err();
        assert!(error.to_string().contains("fidelity"), "{error}");
        assert_eq!(paths(&s), vec![(id, original.clone())], "a refused fidelity leaves the source untouched");
    }
}

/// How far `p` is from the drag through `points`.
fn from_drag(points: &[(f64, f64)], p: Point) -> f64 {
    let to_step = |w: &[(f64, f64)]| {
        let (a, b) = (Point::from(w[0]), Point::from(w[1]));
        let t = ((p - a).dot(b - a) / (b - a).hypot2()).clamp(0.0, 1.0);
        p.distance(a.lerp(b, t))
    };
    points.windows(2).map(to_step).fold(f64::INFINITY, f64::min)
}

/// A pointer reports whole pixels, so a drag by hand zigzags about the line drawn. Its cut through filled and stroked
/// art is smooth all the same, within about a pixel of the drag, and the cut strokes end on the edge of the cut fills.
#[test]
fn an_eraser_drag_in_whole_pixels_leaves_a_smooth_cut() {
    const ZOOM: f64 = 3.5;
    // Steps of 1 to 5 pixels along a slightly bent line.
    let mut points: Vec<(f64, f64)> = vec![];
    let mut x = 0.0_f64;
    #[allow(clippy::while_float, reason = "each step is 1 to 5 of the 360 pixels")]
    while x < 360.0 {
        let y = 90.0 * x / 360.0 + 7.0 * (x / 40.0).sin();
        points.push((415.0 + x.round() / ZOOM, 160.0 + y.round() / ZOOM));
        x += 3.0 + 2.0 * (x / 11.0).sin();
    }
    let grid = || {
        let mut s = session();
        s.execute("shape.polarGrid", &json!({"x": 440, "y": 140, "width": 60, "height": 60, "concentric": 2, "radial": 10, "fill": true})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        s
    };
    let (mut sampled, mut by_hand) = (grid(), grid());
    let drawing = paths(&by_hand);
    sampled.execute("path.eraseRegion", &json!({"points": points, "size": 10})).unwrap();
    let v = ViewInfo { zoom: ZOOM, ..view() };
    by_hand.select_tool("eraser", v).unwrap();
    for (i, &(x, y)) in points.iter().enumerate() {
        by_hand.pointer(&PointerEvent::new(if i == 0 { PointerKind::Down } else { PointerKind::Drag }, x, y), v).unwrap();
    }
    let &(x, y) = points.last().unwrap();
    by_hand.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();

    let anchors = |s: &Session| paths(s).iter().map(|(_, p)| p.anchor_count()).sum::<usize>();
    assert_eq!(paths(&by_hand).len(), paths(&sampled).len(), "both cuts leave the same pieces");
    assert!(anchors(&by_hand) < anchors(&sampled) / 3, "{} anchors, {} from the samples", anchors(&by_hand), anchors(&sampled));
    let pieces = paths(&by_hand);
    let nearest = pieces.iter().flat_map(|(_, p)| p.anchors()).map(|(_, _, a)| from_drag(&points, a.p)).fold(f64::INFINITY, f64::min);
    assert!((nearest - 5.0).abs() < 1.5 / ZOOM, "the 10 pt tip's edge is {nearest} pt from the drag");
    // Each stroke that was cut ends where the disc's edge runs.
    let rim: Vec<_> = pieces.iter().filter(|(_, p)| p.is_closed()).map(|(_, p)| p.clone()).collect();
    let mut ends = 0;
    for (_, p) in pieces.iter().filter(|(_, p)| !p.is_closed()) {
        for end in [p.subpaths[0].anchors.first().unwrap().p, p.subpaths[0].anchors.last().unwrap().p] {
            if (from_drag(&points, end) - 5.0).abs() < 1.5 / ZOOM {
                let gap = rim.iter().filter_map(|r| r.nearest(end)).map(|n| n.3.distance(end)).fold(f64::INFINITY, f64::min);
                assert!(gap < 0.05, "a stroke ends {gap} pt from the cut edge, at {end:?}");
                ends += 1;
            }
        }
    }
    assert!(ends > 2, "the drag cuts the grid's dividers");
    by_hand.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paths(&by_hand), drawing, "one undo step restores the drawing");
}

/// The smooth cut keeps to the drag where a quick step meets short ones round a bend, where a curve through the points
/// would bow out past it.
#[test]
fn a_smooth_eraser_cut_does_not_bow_out_at_an_uneven_bend() {
    // Steps of 1.5 pt that zigzag by a pixel, one of 60 pt, then steps of 3 pt at a right angle to it.
    let level = (0..60).map(|i| (60.0 + 1.5 * f64::from(i), 100.0 + f64::from(i % 2)));
    let down = (0..30).map(|i| (210.0, 100.0 + 3.0 * f64::from(i)));
    let points: Vec<(f64, f64)> = level.chain(down).collect();
    let cut = |fidelity: serde_json::Value| {
        let mut s = session();
        rect(&mut s, 20.0, 40.0, 300.0, 250.0);
        s.execute("path.eraseRegion", &json!({"points": points, "size": 10, "fidelity": fidelity})).unwrap();
        paths(&s).remove(0).1
    };
    let (sampled, fitted) = (cut(serde_json::Value::Null), cut(json!(1)));
    assert!(fitted.anchor_count() < sampled.anchor_count() / 2, "the cut is fitted: {} anchors", fitted.anchor_count());
    let hole = fitted.subpaths.iter().min_by(|a, b| a.area().abs().total_cmp(&b.area().abs())).unwrap();
    let edge = (0..hole.segment_count()).flat_map(|i| (0..8).map(move |k| kurbo::ParamCurve::eval(&hole.segment(i), f64::from(k) / 8.0)));
    let off = edge.map(|p| (from_drag(&points, p) - 5.0).abs()).fold(0.0, f64::max);
    assert!(off < 1.1, "the cut's edge is {off} pt from the 10 pt tip's");
}

#[test]
fn a_smooth_eraser_cut_keeps_the_holes_of_the_sampled_one() {
    let level = (0..=80).map(|i| (60.0 + 2.0 * f64::from(i), 100.0));
    let turn = (1..=16).map(|i| {
        let angle = -std::f64::consts::FRAC_PI_2 + std::f64::consts::PI * f64::from(i) / 16.0;
        (220.0 + 4.8 * angle.cos(), 104.8 + 4.8 * angle.sin())
    });
    let back = (1..=80).map(|i| {
        let x = 220.0 - 2.0 * f64::from(i);
        (x, if (110.0..=160.0).contains(&x) { 110.3 } else { 109.6 })
    });
    let points: Vec<_> = level.chain(turn).chain(back).collect();
    let cut = |request: &serde_json::Value| {
        let mut s = session();
        rect(&mut s, 20.0, 40.0, 260.0, 200.0);
        line(&mut s, 135.0, 80.0, 135.0, 135.0);
        s.execute("select.none", &json!({})).unwrap();
        s.execute("path.eraseRegion", request).unwrap();
        paths(&s)
    };
    let mut request = json!({"points": points, "size": 10});
    let sampled = cut(&request);
    let closed: Vec<_> = sampled.iter().filter(|(_, p)| p.is_closed()).collect();
    assert!(closed.iter().map(|(_, p)| p.subpaths.len()).sum::<usize>() > 2, "the sampled cut leaves a sliver inside its hole");
    assert!(sampled.iter().filter(|(_, p)| !p.is_closed()).count() > 1, "the sampled cut splits the crossing line");
    request["fidelity"] = json!(1);
    assert_eq!(cut(&request), sampled, "fitting must preserve the sliver and the crossing line's cut");
}

/// A small loop leaves a pinhole inside the sampled sweep, under the tip's path. Pinholes do not count as outlines,
/// so the loop is fitted and erases a disc without a speck left in the middle.
#[test]
fn a_smooth_eraser_loop_leaves_no_speck_in_its_pinhole() {
    let points: Vec<_> = (0..=96)
        .map(|i| {
            let angle = std::f64::consts::TAU * f64::from(i) / 96.0;
            (120.0 + 5.3 * angle.cos(), 120.0 + 5.3 * angle.sin())
        })
        .collect();
    let cut = |request: &serde_json::Value| {
        let mut s = session();
        rect(&mut s, 60.0, 60.0, 120.0, 120.0);
        s.execute("path.eraseRegion", request).unwrap();
        paths(&s)
    };
    let mut request = json!({"points": points, "size": 10});
    let sampled = cut(&request);
    assert!(sampled.len() > 1, "the sampled loop leaves a speck in its pinhole: {} pieces", sampled.len());
    request["fidelity"] = json!(1);
    let fitted = cut(&request);
    assert_eq!(fitted.len(), 1, "the fitted loop leaves the rectangle alone");
    assert_eq!(fitted[0].1.subpaths.len(), 2, "the rectangle keeps its edge and one round hole");
    let anchors = |pieces: &[(NodeId, PathData)]| pieces.iter().map(|(_, p)| p.anchor_count()).sum::<usize>();
    assert!(anchors(&fitted) < anchors(&sampled), "the fitted hole has fewer anchors");
}

#[test]
fn an_eraser_fit_that_takes_too_many_checks_keeps_the_samples() {
    let points: Vec<_> = (0..300)
        .map(|i| {
            let y = 210.0 * f64::from(i) / 299.0;
            (140.0 + 24.0 * (y / 33.0).sin(), 35.0 + y)
        })
        .collect();
    let cut = |request: &serde_json::Value| {
        let mut s = session();
        rect(&mut s, 45.0, 55.0, 195.0, 165.0);
        s.execute("path.eraseRegion", request).unwrap();
        paths(&s)
    };
    let mut request = json!({"points": points, "size": 10});
    let sampled = cut(&request);
    request["fidelity"] = json!(0.03125);
    let fitted = cut(&request);
    let anchors = |pieces: &[(NodeId, PathData)]| pieces.iter().map(|(_, p)| p.anchor_count()).sum::<usize>();
    assert!(anchors(&fitted) < anchors(&sampled) / 4, "the sweep fits within the check budget at ordinary fidelity");
    request["fidelity"] = json!(0.002);
    assert_eq!(cut(&request), sampled, "more than 65,536 checks keeps the sampled cut");
}

#[test]
fn a_coarse_eraser_fidelity_stays_within_a_narrow_tip() {
    let points: Vec<_> = (0..=240)
        .map(|i| {
            let x = 0.5 * f64::from(i);
            (60.0 + x, 100.0 + 2.5 * (std::f64::consts::TAU * x / 20.0).sin())
        })
        .collect();
    let cut = |request: &serde_json::Value| {
        let mut s = session();
        rect(&mut s, 20.0, 40.0, 220.0, 120.0);
        s.execute("path.eraseRegion", request).unwrap();
        paths(&s).remove(0).1
    };
    let mut request = json!({"points": points, "size": 2});
    let sampled = cut(&request);
    request["fidelity"] = json!(5);
    let fitted = cut(&request);
    assert!(fitted.anchor_count() < sampled.anchor_count() / 2, "the narrow tip's cut is fitted");
    let hole = fitted.subpaths.iter().min_by(|a, b| a.area().abs().total_cmp(&b.area().abs())).unwrap();
    let edge = (0..hole.segment_count()).flat_map(|i| (0..8).map(move |k| kurbo::ParamCurve::eval(&hole.segment(i), f64::from(k) / 8.0)));
    let off = edge.map(|p| (from_drag(&points, p) - 1.0).abs()).fold(0.0, f64::max);
    assert!(off < 0.8, "the cut's edge is {off} pt from the 2 pt tip's");
}

#[test]
fn eraser_removes_small_shape_entirely() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 4.0, 4.0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("path.eraseRegion", &json!({"points": [[102, 102]], "size": 20})).unwrap();
    assert!(paths(&s).is_empty());
}

/// `path.eraseRegion {rect}` (the Eraser's Alt-drag marquee) erases everything inside the
/// rectangle: a closed shape loses its area, an open path is cut where it crosses the edges, a
/// shape wholly inside goes, and only the selected paths take part when something is selected. One
/// undo step puts everything back, and a rectangle that touches nothing adds no undo step.
#[test]
fn erase_region_rect_erases_everything_inside_it() {
    let filled = |s: &Session, x: f64, y: f64| {
        paths(s).iter().any(|(_, pd)| pd.is_closed() && craft_geom::hit::fill_contains(&pd.to_bezpath(), FillRule::NonZero, Point::new(x, y)))
    };
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    rect(&mut s, 180.0, 140.0, 10.0, 10.0);
    line(&mut s, 50.0, 150.0, 350.0, 150.0);
    s.execute("select.none", &json!({})).unwrap();
    let undo = undo_steps(&s);
    let r = s.execute("path.eraseRegion", &json!({"rect": [150, 120, 100, 60]})).unwrap();
    assert!(!r["ids"].as_array().unwrap().is_empty(), "{r}");
    assert_eq!(undo_steps(&s), undo + 1);
    assert!(!filled(&s, 200.0, 150.0) && !filled(&s, 185.0, 145.0), "the area inside is erased, the small square with it");
    assert!(filled(&s, 120.0, 150.0) && filled(&s, 200.0, 250.0) && filled(&s, 200.0, 110.0), "the rest stays filled");
    let ps = paths(&s);
    assert_eq!(ps.iter().filter(|(_, pd)| pd.is_closed()).count(), 1, "the square keeps the rectangle as a hole: {ps:?}");
    let open: Vec<f64> = ps.iter().filter(|(_, pd)| !pd.is_closed()).map(|(_, pd)| pd.length()).collect();
    assert_eq!(open.len(), 2, "the line is cut in two: {open:?}");
    assert!(open.iter().all(|l| (l - 100.0).abs() < 0.01), "{open:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paths(&s).len(), 3);
    assert!(filled(&s, 200.0, 160.0) && filled(&s, 185.0, 145.0));
    // A rectangle away from the art erases nothing and adds no undo step.
    let undo = undo_steps(&s);
    assert_eq!(s.execute("path.eraseRegion", &json!({"rect": [500, 500, 10, 10]})).unwrap(), json!({"ids": []}));
    assert_eq!(undo_steps(&s), undo);
    // With the line selected, only the line is erased.
    let ln = paths(&s).into_iter().find(|(_, pd)| !pd.is_closed()).unwrap().0;
    s.execute("select.set", &json!({"ids": [ln.0]})).unwrap();
    let closed: Vec<PathData> = paths(&s).into_iter().filter(|(_, pd)| pd.is_closed()).map(|(_, pd)| pd).collect();
    s.execute("path.eraseRegion", &json!({"rect": [90, 100, 30, 100]})).unwrap();
    let after: Vec<PathData> = paths(&s).into_iter().filter(|(_, pd)| pd.is_closed()).map(|(_, pd)| pd).collect();
    assert_eq!(after, closed, "the unselected squares are unchanged");
    let open: Vec<f64> = paths(&s).iter().filter(|(_, pd)| !pd.is_closed()).map(|(_, pd)| pd.length()).collect();
    assert_eq!(open.len(), 2);
    assert!((open.iter().sum::<f64>() - 270.0).abs() < 0.01, "{open:?}");
}

/// A narrow `path.eraseRegion {rect}` across a long open path cuts it, wherever the rectangle
/// falls between the samples the path's length would give.
#[test]
fn erase_region_rect_cuts_a_long_line_with_a_narrow_rectangle() {
    let mut s = session();
    line(&mut s, 0.0, 100.0, 10000.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("path.eraseRegion", &json!({"rect": [5000.3, 90, 1, 20]})).unwrap();
    let mut open: Vec<f64> = paths(&s).iter().map(|(_, pd)| pd.length()).collect();
    open.sort_by(f64::total_cmp);
    assert_eq!(open.len(), 2, "{open:?}");
    assert!((open[0] - 4998.7).abs() < 0.01 && (open[1] - 5000.3).abs() < 0.01, "{open:?}");
}

/// `path.eraseRegion` refuses a `rect` that is not four finite numbers with a width and a height
/// above 0, and `rect` given with `points`, and changes nothing.
#[test]
fn erase_region_rect_refuses_bad_values() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let shape = "rect is [x, y, width, height] in points, with a width and a height above 0";
    for p in [
        json!({"rect": [10, 10, 0, 20]}),
        json!({"rect": [10, 10, 20, -5]}),
        json!({"rect": [10, 10, 20]}),
        json!({"rect": [10, "10", 20, 20]}),
        json!({"rect": [1e308, 0, 1e308, 20]}),
        json!({"rect": {"x": 10, "y": 10, "width": 20, "height": 20}}),
    ] {
        refuses_with(&mut s, "path.eraseRegion", &p, shape);
    }
    refuses_with(&mut s, "path.eraseRegion", &json!({"rect": [10, 10, 20, 20], "points": [[0, 0]]}), "give `points` or `rect`, not both");
}

/// #4495: the Eraser cuts a compound path as one shape: its hole stays empty, the erased area is
/// empty, and the rest stays filled, with either fill rule. A notch inside the ring keeps one
/// compound path; a drag through the whole ring leaves compound paths whose holes stay holes.
#[test]
fn eraser_keeps_the_holes_of_a_compound_path() {
    for rule in ["nonZero", "evenOdd"] {
        for (drag, erased) in [([[200, 110], [200, 120]], (200.0, 115.0)), ([[200, 80], [200, 320]], (200.0, 120.0))] {
            let mut s = session();
            let outer = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
            let inner = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
            s.execute("select.set", &json!({"ids": [outer.0, inner.0]})).unwrap();
            s.execute("object.compoundPath.make", &json!({})).unwrap();
            s.execute("path.setFillRule", &json!({"rule": rule})).unwrap();
            s.execute("select.none", &json!({})).unwrap();
            s.execute("path.eraseRegion", &json!({"points": drag, "size": 10})).unwrap();
            // Whether any top-level shape fills `p`, a compound path with all its members at once.
            let filled = |x: f64, y: f64| {
                let doc = &s.doc().unwrap().doc;
                let mut hit = false;
                for layer in &doc.layers {
                    for n in layer.children().unwrap() {
                        let (subs, rule) = match &n.kind {
                            NodeKind::Path { path, rule, .. } => (path.subpaths.clone(), *rule),
                            NodeKind::Compound { children, rule } => {
                                (children.iter().flat_map(|c| c.path_data().unwrap().subpaths.clone()).collect(), *rule)
                            }
                            _ => continue,
                        };
                        hit |= craft_geom::hit::fill_contains(&PathData::new(subs).to_bezpath(), rule, Point::new(x, y));
                    }
                }
                hit
            };
            assert!(!filled(170.0, 200.0), "{rule} {drag:?}: the hole stays empty");
            assert!(!filled(erased.0, erased.1), "{rule} {drag:?}: the erased area is empty");
            assert!(filled(120.0, 200.0) && filled(280.0, 200.0), "{rule} {drag:?}: the ring stays filled");
            if drag[1][1] == 120 {
                let doc = &s.doc().unwrap().doc;
                let tops: Vec<_> = doc.layers.iter().flat_map(|l| l.children().unwrap().iter().cloned()).collect();
                assert_eq!(tops.len(), 1, "{rule}: one object");
                assert!(matches!(tops[0].kind, NodeKind::Compound { .. }), "{rule}: still a compound path");
            }
        }
    }
}

/// The Eraser's tip is an ellipse `size` across its long axis, at `angle` counter-clockwise from
/// horizontal, with a short axis `roundness` percent as long: a vertical drag across a square
/// removes a band as wide as the tip is across, and a press on a horizontal line removes the
/// tip's horizontal chord through its center.
#[test]
fn the_eraser_tip_takes_its_angle_and_roundness() {
    // The area of a 100 pt square left after a vertical drag through its middle, and the length
    // of a 200 pt line left after a press on its middle, with a 20 pt tip.
    let erase = |tip: serde_json::Value| {
        let mut s = session();
        rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        line(&mut s, 300.0, 150.0, 500.0, 150.0);
        let mut stroke = json!({"points": [[150, 50], [150, 250]], "size": 20});
        let mut press = json!({"points": [[400, 150]], "size": 20});
        for p in [&mut stroke, &mut press] {
            if let (Some(p), Some(tip)) = (p.as_object_mut(), tip.as_object()) {
                p.extend(tip.clone());
            }
        }
        // With nothing selected each time, so the Eraser erases every path it touches.
        s.execute("select.none", &json!({})).unwrap();
        s.execute("path.eraseRegion", &stroke).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        s.execute("path.eraseRegion", &press).unwrap();
        let ps = paths(&s);
        let left: f64 = ps.iter().map(|p| &p.1).filter(|p| p.is_closed()).map(area).sum();
        let len: f64 = ps.iter().map(|p| &p.1).filter(|p| !p.is_closed()).map(|p| p.length()).sum();
        (left, len)
    };
    // `band`: how wide the drag cuts; `chord`: how much of the line the press removes.
    let close = |(left, len): (f64, f64), band: f64, chord: f64| {
        assert!((left - (10000.0 - 100.0 * band)).abs() < 2.0 * band + 2.0, "{band} pt band: {left} left of the square");
        assert!((len - (200.0 - chord)).abs() < 0.03 * chord + 0.02, "{chord} pt chord: {len} left of the line");
    };
    // Round by default: 20 pt either way.
    close(erase(json!({})), 20.0, 20.0);
    // The long axis horizontal: 20 pt either way.
    close(erase(json!({"angle": 0, "roundness": 25})), 20.0, 20.0);
    // The long axis upright: 5 pt either way.
    close(erase(json!({"angle": 90, "roundness": 25})), 5.0, 5.0);
    // At 45°, half axes 10 and 2.5: the band is 2·√((10² + 2.5²) / 2), about 14.58 pt, and the
    // chord 2 / √(0.5 / 10² + 0.5 / 2.5²), about 6.86 pt.
    close(erase(json!({"angle": 45, "roundness": 25})), 2.0 * ((100.0f64 + 6.25) / 2.0).sqrt(), 2.0 / (0.5f64 / 100.0 + 0.5 / 6.25).sqrt());
    // The ends of the Roundness range: 100% is round, and 1% leaves a tip 0.2 pt across.
    close(erase(json!({"angle": 90, "roundness": 100})), 20.0, 20.0);
    close(erase(json!({"angle": 90, "roundness": 1})), 0.2, 0.2);
}

/// The Eraser refuses an `angle` outside -180 to 180 degrees and a `roundness` outside 1 to 100%,
/// naming the key and the range, and erases nothing; so does a null. The ends of each range erase,
/// and a key left out takes its default: 0 degrees and 100%.
#[test]
fn the_eraser_refuses_an_angle_or_roundness_outside_its_range() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    let stroke = json!({"points": [[90, 150], [210, 150]], "size": 10});
    for angle in [json!(-181), json!(-180.001), json!(180.001), json!(200), json!(1e300), json!(-1e300)] {
        refuses_with(&mut s, "path.eraseRegion", &with(&stroke, json!({"angle": angle})), "`angle` must be from -180 to 180 degrees");
    }
    for roundness in [json!(0), json!(0.999), json!(-25), json!(100.001), json!(400), json!(1e300)] {
        refuses_with(&mut s, "path.eraseRegion", &with(&stroke, json!({"roundness": roundness})), "`roundness` must be from 1 to 100%");
    }
    // A key out of its range is refused when the other key is in range.
    refuses_with(&mut s, "path.eraseRegion", &with(&stroke, json!({"angle": 90, "roundness": 400})), "`roundness` must be from 1 to 100%");
    refuses_with(&mut s, "path.eraseRegion", &with(&stroke, json!({"angle": 540, "roundness": 25})), "`angle` must be from -180 to 180 degrees");
    refuses_with(&mut s, "path.eraseRegion", &with(&stroke, json!({"angle": null})), "`angle` must be a number, not null");
    // The pieces a stroke leaves, undone again.
    let mut erased = |tip: serde_json::Value| {
        let r = s.execute("path.eraseRegion", &with(&stroke, tip.clone())).unwrap();
        assert_eq!(r["ids"].as_array().map(Vec::len), Some(2), "{tip}: the stroke cuts the square in two: {r}");
        let pieces: Vec<PathData> = paths(&s).into_iter().map(|p| p.1).collect();
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        pieces
    };
    // Both ends of each range are inside it.
    for tip in [json!({"angle": -180}), json!({"angle": 180}), json!({"angle": 90, "roundness": 1}), json!({"roundness": 100})] {
        erased(tip);
    }
    let default = erased(json!({}));
    assert_eq!(erased(json!({"angle": 0, "roundness": 100})), default, "left out, the tip is round at 0 degrees");
    assert!(erased(json!({"angle": 0, "roundness": 25})) != default, "a quarter-round level tip erases a narrower band");
}

/// The Scissors command refuses a `t` outside 0 to 1 instead of cutting at the nearer end of the
/// segment, with or without an `anchor` beside it; 0 and 1 cut at the segment's two anchors.
#[test]
fn scissors_refuse_a_t_outside_the_segment() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let before = path(&s, id);
    for t in [json!(-0.1), json!(-1e-9), json!(1.000001), json!(1.1), json!(1e300), json!(-1e300)] {
        refuses_with(&mut s, "path.split", &json!({"id": id.0, "segment": 0, "t": t}), "`t` must be from 0 to 1");
        refuses_with(&mut s, "path.split", &json!({"id": id.0, "anchor": 1, "t": t}), "`t` must be from 0 to 1");
    }
    // 0 opens the square at the segment's first anchor, 1 at its second, and 0.5 at a new anchor
    // between them.
    for (t, anchors, start) in [
        (json!(0), 5, before.subpaths[0].anchors[0].p),
        (json!(1), 5, before.subpaths[0].anchors[1].p),
        (json!(0.5), 6, before.subpaths[0].anchors[0].p.midpoint(before.subpaths[0].anchors[1].p)),
    ] {
        s.execute("path.split", &json!({"id": id.0, "segment": 0, "t": t})).unwrap();
        let cut = path(&s, id);
        assert!(!cut.subpaths[0].closed && cut.subpaths[0].anchors.len() == anchors, "t {t}: {cut:?}");
        assert!((cut.subpaths[0].anchors[0].p - start).hypot() < 1e-9, "t {t}: the cut starts at {:?}", cut.subpaths[0].anchors[0].p);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&s, id), before, "t {t}: undo");
    }
    // Left out, `t` is 0.5.
    s.execute("path.split", &json!({"id": id.0, "segment": 0})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 6);
}

#[test]
fn a_narrow_eraser_finds_a_long_line_between_its_samples() {
    // With 24 even t samples, this straight cubic was sampled at x = 400 and about 412.47,
    // so a narrow tip or Path Eraser band between those points missed it.
    let left_after = |command: &str, p: serde_json::Value| {
        let mut s = session();
        line(&mut s, 300.0, 150.0, 500.0, 150.0);
        s.execute(command, &p).unwrap();
        paths(&s).iter().map(|p| p.1.length()).sum::<f64>()
    };
    // A 20 pt tip upright at 25%: 5 pt across the line, from 401.5 to 406.5.
    let len = left_after("path.eraseRegion", json!({"points": [[404, 150]], "size": 20, "angle": 90, "roundness": 25}));
    assert!((len - 195.0).abs() < 0.2, "the narrow tip left {len} pt of the line");
    // An 8 pt Path Eraser band across the line, from 400.2 to 408.2.
    let len = left_after("path.eraseSegments", json!({"points": [[404.2, 100], [404.2, 200]], "width": 8}));
    assert!((len - 192.0).abs() < 0.2, "the Path Eraser left {len} pt of the line");
    // The same line drawn as a curve whose handles both sit on its start moves slowly there and
    // fast near its end, three times as fast as its length suggests, so 80 even steps in t put
    // samples at 492.59 and 500 and a 5 pt tip at 496.3 sits between them.
    let mut s = session();
    let anchors = json!([{"x": 300, "y": 150}, {"x": 500, "y": 150, "in": [300, 150]}]);
    s.execute("path.create", &json!({ "anchors": anchors })).unwrap();
    s.execute("path.eraseRegion", &json!({"points": [[496.3, 150]], "size": 5})).unwrap();
    let len = paths(&s).iter().map(|p| p.1.length()).sum::<f64>();
    assert!((len - 195.0).abs() < 0.2, "the tip left {len} pt of the curve");
}

#[test]
fn a_narrow_eraser_finds_a_very_long_line_between_its_most_samples() {
    // The straight cubic has handles on its endpoints, so its 4096 even t samples are about
    // 3.66 pt apart near the midpoint. A 1 pt tip at 5001.5 fits between those samples.
    let erased = |command: &str, p: serde_json::Value| {
        let mut s = session();
        line(&mut s, 0.0, 100.0, 10000.0, 100.0);
        let original = paths(&s);
        let undo = undo_steps(&s);
        s.execute(command, &p).unwrap();
        let ps = paths(&s);
        assert_eq!(ps.len(), 2, "{command} {p}: the line is cut in two");
        assert_eq!(undo_steps(&s), undo + 1);
        let gone = 10000.0 - ps.iter().map(|p| p.1.length()).sum::<f64>();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(paths(&s), original, "undo restores the long line");
        let mut miss = p.clone();
        miss["points"] = json!([[5001.5, 400], [5001.5, 500]]);
        assert_eq!(s.execute(command, &miss).unwrap(), json!({"ids": []}));
        assert_eq!(paths(&s), original, "a missed sweep keeps the path");
        assert_eq!(undo_steps(&s), undo, "a missed sweep adds no undo step");
        let mut invalid = p.clone();
        invalid[if command == "path.eraseSegments" { "width" } else { "size" }] = json!(0);
        assert!(s.execute(command, &invalid).is_err());
        assert_eq!(paths(&s), original, "a rejected width keeps the path");
        assert_eq!(undo_steps(&s), undo);
        gone
    };
    for across in [json!([[5001.5, 0], [5001.5, 200]]), json!([[5001.5, 100]])] {
        let gone = erased("path.eraseRegion", json!({"points": across, "size": 1}));
        assert!((gone - 1.0).abs() < 0.01, "the fixed tip erased {gone} pt");
        let gone = erased("path.eraseSegments", json!({"points": across, "width": 1}));
        assert!((gone - 1.0).abs() < 0.01, "the Path Eraser erased {gone} pt");
        // A tip whose angle varies is swept as a brush nib; it is round, so it is still 1 pt across.
        let gone = erased("path.eraseRegion", json!({"points": across, "size": 1, "angleMode": "random", "angleVariation": 30}));
        assert!((gone - 1.0).abs() < 0.1, "the varied tip erased {gone} pt");
    }
}

#[test]
fn path_eraser_splits_selected_path() {
    let mut s = session();
    let id = line(&mut s, 100.0, 100.0, 300.0, 100.0);
    drag(&mut s, "pathEraser", &[(180.0, 100.0), (220.0, 100.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 2);
    assert!(path(&s, id).subpaths[0].anchors[1].p.x < 180.0);
}

#[test]
fn smooth_tool_reduces_jagged_path() {
    let mut s = session();
    let anchors: Vec<_> = (0..=40).map(|i| json!({"x": 100.0 + i as f64 * 5.0, "y": 200.0 + if i % 2 == 0 { 0.0 } else { 1.5 }})).collect();
    let r = s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    drag(&mut s, "smooth", &[(90.0, 200.0), (200.0, 200.0), (310.0, 200.0)], Mods::default());
    let p = path(&s, id);
    assert!(p.anchor_count() < 20, "{}", p.anchor_count());
    assert_eq!(p.subpaths[0].anchors[0].p, Point::new(100.0, 200.0));
}

/// The Smooth tool smooths the path while it drags: the stretch under the drag so far is smooth
/// before the release, the release keeps the whole drag as one undo step named Smooth, and one undo
/// puts the path back. Escape mid-drag puts the path back and records no step.
#[test]
fn smooth_tool_updates_the_path_while_dragging_and_undoes_in_one_step() {
    let mut s = session();
    let anchors: Vec<_> = (0..=40).map(|i| json!({"x": 100.0 + i as f64 * 5.0, "y": 200.0 + if i % 2 == 0 { 0.0 } else { 1.5 }})).collect();
    let r = s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let before = path(&s, id);
    let undo = undo_steps(&s);
    let v = view();
    s.select_tool("smooth", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 90.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    let mid = path(&s, id).anchor_count();
    assert!(mid < before.anchor_count(), "{mid} anchors while dragging, {} before", before.anchor_count());
    s.pointer(&PointerEvent::new(PointerKind::Drag, 310.0, 200.0), v).unwrap();
    let late = path(&s, id).anchor_count();
    assert!(late < mid, "{late} anchors after the drag went on, {mid} before");
    s.pointer(&PointerEvent::new(PointerKind::Up, 310.0, 200.0), v).unwrap();
    assert_eq!(path(&s, id).anchor_count(), late);
    assert_eq!(undo_steps(&s), undo + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Smooth");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id), before);
    assert_eq!(undo_steps(&s), undo);
    // Escape mid-drag puts the path back.
    s.pointer(&PointerEvent::new(PointerKind::Down, 90.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
    assert!(path(&s, id).anchor_count() < before.anchor_count());
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 310.0, 200.0), v).unwrap();
    assert_eq!(path(&s, id), before);
    assert_eq!(undo_steps(&s), undo);
}

/// The anchors a zigzag `amplitude` points high keeps after one `path.smoothRegion` drag along it
/// at `fidelity`, with the path, the drag, its radius and the Fidelity all scaled by `scale`: the
/// same drag on screen zoomed in 1 / `scale` times.
fn smoothed_zigzag_anchors(amplitude: f64, fidelity: f64, scale: f64) -> usize {
    let mut s = session();
    let anchors: Vec<_> =
        (0..=40).map(|i| json!({"x": (100.0 + i as f64 * 5.0) * scale, "y": (200.0 + if i % 2 == 0 { 0.0 } else { amplitude }) * scale})).collect();
    let r = s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let drag: Vec<_> = [(90.0, 200.0), (200.0, 200.0), (310.0, 200.0)].iter().map(|&(x, y)| json!([x * scale, y * scale])).collect();
    s.execute("path.smoothRegion", &json!({"points": drag, "radius": 12.0 * scale, "fidelity": fidelity * scale})).unwrap();
    path(&s, id).anchor_count()
}

/// The Smooth tool sends its Fidelity (screen pixels) in points at Fidelity / zoom, so
/// `path.smoothRegion` refits at the tolerance it is sent from the lowest Fidelity at the highest
/// zoom (0.05 px at 64000 %) to the highest at the lowest zoom (100 px at 3.13 %): a drag smooths
/// as much on screen at any zoom.
#[test]
fn smooth_region_refits_at_the_tolerance_sent_at_any_zoom() {
    for (amplitude, fidelity, scale) in [(1.5, 0.05, 1.0 / 640.0), (1.5, 0.05, 1.0 / 8.0), (5.0, 20.0, 1.0 / 0.0313), (5.0, 20.0, 4.0)] {
        let want = smoothed_zigzag_anchors(amplitude, fidelity, 1.0);
        assert_eq!(smoothed_zigzag_anchors(amplitude, fidelity, scale), want, "{amplitude} pt zigzag at {fidelity} px, zoom {}", 1.0 / scale);
    }
}

/// A line from (100, 200) to (400, 200) jagged by up to 6 pt either way, the same every time.
fn jagged_line_anchors() -> Vec<serde_json::Value> {
    let mut seed = 7u64;
    (0..=60)
        .map(|i| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let noise = ((seed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0;
            json!({"x": 100.0 + f64::from(i) * 5.0, "y": 200.0 + 6.0 * noise})
        })
        .collect()
}

/// The path a `path.smoothRegion` drag along [`jagged_line_anchors`] leaves with `smoothness` (left
/// out for null), and the mean distance of its points from the line y = 200.
fn smoothed_jagged_line(smoothness: serde_json::Value) -> (PathData, f64) {
    let mut s = session();
    let id = smooth_test_path(&mut s, &jagged_line_anchors(), false);
    let drag: Vec<_> = (0..=64).map(|i| json!([90.0 + f64::from(i) * 5.0, 200.0])).collect();
    let mut p = json!({"points": drag, "radius": 12, "fidelity": 2.5});
    if !smoothness.is_null() {
        p["smoothness"] = smoothness;
    }
    s.execute("path.smoothRegion", &p).unwrap();
    let p = path(&s, id);
    let samples = smooth_test_samples(&p);
    let off = samples.iter().map(|q| (q.y - 200.0).abs()).sum::<f64>() / samples.len() as f64;
    (p, off)
}

/// Smooth Tool Options' Smoothness: the higher it is, the smoother the path a drag leaves, from
/// 0% to 100%. Left out, a drag smooths at 50%.
#[test]
fn a_higher_smoothness_leaves_a_smoother_path() {
    let original = {
        let mut s = session();
        let id = smooth_test_path(&mut s, &jagged_line_anchors(), false);
        let samples = smooth_test_samples(&path(&s, id));
        samples.iter().map(|q| (q.y - 200.0).abs()).sum::<f64>() / samples.len() as f64
    };
    let offs: Vec<f64> = [0.0, 25.0, 50.0, 75.0, 100.0].iter().map(|&x| smoothed_jagged_line(json!(x)).1).collect();
    assert!(offs[0] < original, "even 0% refits within Fidelity: {offs:?}, {original} before");
    assert_eq!(offs.len(), 5);
    assert!(offs.windows(2).all(|w| w[1] < w[0]), "each step up smooths more: {offs:?}");
    assert_eq!(smoothed_jagged_line(json!(null)).0, smoothed_jagged_line(json!(50)).0, "left out is 50%");
}

/// `path.smoothRegion` refuses a Smoothness outside 0% to 100% and changes nothing.
#[test]
fn smooth_region_refuses_a_smoothness_outside_0_to_100() {
    let mut s = session();
    let id = smooth_test_path(&mut s, &jagged_line_anchors(), false);
    let drag = json!({"points": [[90, 200], [250, 200], [410, 200]], "radius": 12, "fidelity": 2.5});
    for x in [json!(-1), json!(-0.001), json!(100.5), json!(101), json!(1e300)] {
        refuses_with(&mut s, "path.smoothRegion", &with(&drag, json!({"smoothness": x})), "`smoothness` must be from 0 to 100");
    }
    for x in [json!(0), json!(100)] {
        let before = path(&s, id);
        s.execute("path.smoothRegion", &with(&drag, json!({"smoothness": x}))).unwrap_or_else(|e| panic!("smoothness {x}: {e}"));
        assert_ne!(path(&s, id), before, "smoothness {x} smoothed nothing");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A drag of the Smooth tool along a line jagged by up to 6 pt leaves no corner between a curve and
/// a line: every anchor between the path's ends turns by at most 1°.
#[test]
fn smooth_tool_leaves_no_corner_where_a_curve_meets_a_line() {
    let mut s = session();
    let mut seed = 7u64;
    let anchors: Vec<_> = (0..=60)
        .map(|i| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let noise = ((seed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0;
            json!({"x": 100.0 + f64::from(i) * 5.0, "y": 200.0 + 6.0 * noise})
        })
        .collect();
    let r = s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let drag_points: Vec<(f64, f64)> = (0..=64).map(|i| (90.0 + f64::from(i) * 5.0, 200.0)).collect();
    drag(&mut s, "smooth", &drag_points, Mods::default());
    let p = path(&s, id);
    let sp = &p.subpaths[0];
    assert!(sp.anchors.len() < 61, "the path is smoothed: {}", sp.anchors.len());
    let dir = |v: kurbo::Vec2, w: kurbo::Vec2, chord: kurbo::Vec2| [v, w, chord].into_iter().find(|d| d.hypot() > 1e-9).unwrap_or(chord);
    for i in 1..sp.segment_count() {
        let (prev, next) = (sp.segment(i - 1), sp.segment(i));
        let arrive = dir(prev.p3 - prev.p2, prev.p3 - prev.p1, prev.p3 - prev.p0);
        let leave = dir(next.p1 - next.p0, next.p2 - next.p0, next.p3 - next.p0);
        let turn = arrive.cross(leave).atan2(arrive.dot(leave)).abs().to_degrees();
        let kinds = (sp.segment_is_line(i - 1), sp.segment_is_line(i));
        assert!(turn <= 1.0, "anchor {i} turns {turn}° (lines before and after: {kinds:?}): {:?}", sp.anchors[i]);
    }
}

/// Smoothing a path with direct-selected anchors leaves the path selected whole: the selection no
/// longer names anchors by indices into the anchors the smooth replaced. A selected path the drag
/// does not reach keeps its anchors selected, and undo brings the old selection back.
#[test]
fn smoothing_a_path_drops_its_direct_selected_anchors() {
    let mut s = session();
    let anchors: Vec<_> = (0..=40).map(|i| json!({"x": 100.0 + i as f64 * 5.0, "y": 200.0 + if i % 2 == 0 { 0.0 } else { 1.5 }})).collect();
    let r = s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let other = line(&mut s, 100.0, 500.0, 300.0, 500.0);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 38]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    drag(&mut s, "smooth", &[(90.0, 200.0), (200.0, 200.0), (310.0, 200.0)], Mods::default());
    assert!(path(&s, id).anchor_count() < 20, "the path is smoothed");
    let sel = s.doc().unwrap().selection.clone();
    assert!(sel.contains(id) && sel.contains(other), "{sel:?}");
    assert!(!sel.anchors.contains_key(&id) && !sel.segments.contains_key(&id), "{sel:?}");
    assert_eq!(sel.anchors.get(&other), Some(&[(0, 1)].into()), "the path out of reach keeps its anchor");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.anchors.get(&id), Some(&[(0, 38)].into()));
}

/// #1512: a short drag over a small bump smooths the stretch of path under it. The long straight
/// sides next to the bump stay straight lines from their far ends, which keep their place.
#[test]
fn a_short_smooth_drag_leaves_the_rest_of_long_segments_alone() {
    let mut s = session();
    let anchors: Vec<_> =
        [(50.0, 200.0), (190.0, 200.0), (200.0, 192.0), (210.0, 200.0), (350.0, 200.0)].map(|(x, y)| json!({"x": x, "y": y})).to_vec();
    let r = s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let before = path(&s, id);
    drag(&mut s, "smooth", &[(195.0, 194.0), (205.0, 194.0)], Mods::default());
    let p = path(&s, id);
    assert_ne!(p, before, "the bump is smoothed");
    let a = &p.subpaths[0].anchors.to_vec();
    let (first, second, last) = (a[0], a[1], a[a.len() - 1]);
    assert!(first.p == Point::new(50.0, 200.0) && !first.has_out() && !second.has_in(), "the left side is a line still: {first:?} {second:?}");
    assert!(last.p == Point::new(350.0, 200.0) && !last.has_in() && !a[a.len() - 2].has_out(), "and the right one: {last:?}");
    // Every other anchor is within the tool's reach of the drag (12 px either way).
    for x in &a[1..a.len() - 1] {
        assert!((182.0..=218.0).contains(&x.p.x) && (190.0..=201.0).contains(&x.p.y), "{x:?}");
    }
}

/// A selected path through `anchors` (x, y, and the in and out handles when given).
fn smooth_test_path(s: &mut Session, anchors: &[serde_json::Value], closed: bool) -> NodeId {
    let r = s.execute("path.create", &json!({"anchors": anchors, "closed": closed})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    id
}

/// `path.smoothRegion` along `drag` with the Smooth tool's reach (12 pt at 100%) and default Fidelity.
fn smooth_pass(s: &mut Session, drag: &[Point]) {
    let pts: Vec<_> = drag.iter().map(|p| json!([p.x, p.y])).collect();
    s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12, "fidelity": 2.5})).unwrap();
}

/// Points 1/32 of a segment apart along every segment of `p`.
fn smooth_test_samples(p: &PathData) -> Vec<Point> {
    use kurbo::ParamCurve;
    let mut v = vec![];
    for sp in &p.subpaths {
        for i in 0..sp.segment_count() {
            let c = sp.segment(i);
            v.extend((0..32).map(|k| c.eval(f64::from(k) / 32.0)));
        }
    }
    v
}

/// How much `p` turns along its length, in radians: a wobbly path turns much more than a smooth one.
fn total_turning(p: &PathData) -> f64 {
    let pts = smooth_test_samples(p);
    pts.windows(3)
        .map(|w| (w[1] - w[0], w[2] - w[1]))
        .filter(|(u, v)| u.hypot() > 1e-9 && v.hypot() > 1e-9)
        .map(|(u, v)| u.cross(v).atan2(u.dot(v)).abs())
        .sum()
}

/// Deterministic noise in -1..1.
fn smooth_noise(seed: &mut u64) -> f64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

/// A drag along y = `y` from x = `x0` to `x1`, one point every 5 pt.
fn smooth_drag_along(y: f64, x0: f64, x1: f64) -> Vec<Point> {
    let n = ((x1 - x0) / 5.0).ceil() as usize;
    (0..=n).map(|i| Point::new(x0 + (x1 - x0) * i as f64 / n as f64, y)).collect()
}

/// An arch of six straight segments that turns by 15° to 36° at each of its five inner anchors.
const SMOOTH_ARCH: [(f64, f64); 7] = [(48.0, 527.0), (114.0, 274.0), (214.0, 173.0), (510.0, 104.0), (676.0, 155.0), (801.0, 313.0), (829.0, 492.0)];

/// The selected [`SMOOTH_ARCH`], scaled by `scale`.
fn smooth_arch(s: &mut Session, scale: f64) -> NodeId {
    let anchors: Vec<_> = SMOOTH_ARCH.iter().map(|&(x, y)| json!({"x": x * scale, "y": y * scale})).collect();
    smooth_test_path(s, &anchors, false)
}

/// A drag along the straight lines through `pts`, points 4 pt apart.
fn smooth_drag_through(pts: &[(f64, f64)]) -> Vec<Point> {
    let mut drag: Vec<Point> = vec![];
    for w in pts.windows(2) {
        let (a, b) = (Point::from(w[0]), Point::from(w[1]));
        let n = (a.distance(b) / 4.0).ceil();
        drag.extend((0..=n as usize).map(|k| a.lerp(b, k as f64 / n)));
    }
    drag
}

/// A drag over the arch's first two corners, from 100 pt before the first to 100 pt after the second.
fn smooth_drag_over_two_corners() -> Vec<Point> {
    let [a, b, c, d] = [SMOOTH_ARCH[0], SMOOTH_ARCH[1], SMOOTH_ARCH[2], SMOOTH_ARCH[3]].map(Point::from);
    let (from, to) = (b + (a - b) * (100.0 / a.distance(b)), c + (d - c) * (100.0 / c.distance(d)));
    smooth_drag_through(&[from.into(), b.into(), c.into(), to.into()])
}

/// `path.smoothRegion` along `drag` with a reach of 12 px and a Fidelity of `fidelity` px, with the drag
/// and both scaled by `scale`: the same drag on screen zoomed in 1 / `scale` times.
fn smooth_pass_at(s: &mut Session, drag: &[Point], fidelity: f64, scale: f64) -> serde_json::Value {
    let pts: Vec<_> = drag.iter().map(|p| json!([p.x * scale, p.y * scale])).collect();
    s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12.0 * scale, "fidelity": fidelity * scale})).unwrap()
}

/// The farthest any point of `a` is from the path `b`.
fn smooth_farthest(a: &PathData, b: &PathData) -> f64 {
    use kurbo::ParamCurveNearest;
    let segs: Vec<_> = b.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(|i| sp.segment(i))).collect();
    let off = |q: &Point| segs.iter().map(|c| c.nearest(*q, 1e-6).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
    smooth_test_samples(a).iter().map(off).fold(0.0, f64::max)
}

/// One Smooth drag over two wide corners turns the whole stretch under it into one flowing curve: at
/// the default Fidelity and at the smooth end alike no straight part and no corner is left in it, it has
/// no more anchors than before, and the rest of the path stays as it was. The next drag adds no anchors,
/// and at the smooth end it moves the curve on from there.
#[test]
fn one_smooth_drag_over_two_corners_leaves_one_flowing_curve() {
    for fidelity in [2.5, 20.0] {
        let mut s = session();
        let id = smooth_arch(&mut s, 1.0);
        let before = path(&s, id);
        let drag = smooth_drag_over_two_corners();
        smooth_pass_at(&mut s, &drag, fidelity, 1.0);
        let after = path(&s, id);
        let sp = &after.subpaths[0];
        let (old, new) = (&before.subpaths[0].anchors, &sp.anchors);
        assert!(new.len() <= old.len(), "Fidelity {fidelity}: {} anchors", new.len());
        assert_eq!(new[0], old[0], "Fidelity {fidelity}: the start stays");
        let kept = old.len() - 3;
        let stretch = new.len() - 1 - kept;
        assert!(stretch <= 3, "Fidelity {fidelity}: {stretch} anchors in the stretch");
        let after_stretch: Vec<Point> = new.iter().skip(1 + stretch).map(|a| a.p).collect();
        assert_eq!(after_stretch, old.iter().skip(3).map(|a| a.p).collect::<Vec<_>>(), "Fidelity {fidelity}: the rest stays");
        for i in 1..stretch {
            let c = sp.segment(i);
            let sag = (c.p1 - c.p0).cross(c.p3 - c.p0).abs().min((c.p2 - c.p0).cross(c.p3 - c.p0).abs()) / c.p0.distance(c.p3);
            assert!(sag > 12.0, "Fidelity {fidelity}: segment {i} is nearly straight: {c:?}");
        }
        let turns = smooth_anchor_turns(sp);
        assert!(stretch >= 1 && turns.len() > stretch, "Fidelity {fidelity}: {stretch} anchors in the stretch, {turns:?}");
        assert!(turns[1..=stretch].iter().all(|t| *t < 0.5), "Fidelity {fidelity}: the curve joins the rest smoothly: {turns:?}");
        let out_of_reach = |q: &Point| drag.iter().all(|d| d.distance(*q) > 14.0);
        let moved = smooth_farthest(&after, &before);
        assert!(moved > 5.0 && moved <= 20.0, "Fidelity {fidelity}: the outline moves by {moved} pt");
        let rest = smooth_test_samples(&before);
        for q in rest.iter().filter(|q| out_of_reach(q)) {
            let gap = smooth_test_samples(&after).iter().map(|r| r.distance(*q)).fold(f64::INFINITY, f64::min);
            assert!(gap < 6.0, "Fidelity {fidelity}: {q:?} is out of reach and {gap} pt off the path");
        }
        smooth_pass_at(&mut s, &drag, fidelity, 1.0);
        let again = path(&s, id);
        assert!(again.anchor_count() <= after.anchor_count(), "Fidelity {fidelity}: {} anchors", again.anchor_count());
        if fidelity >= 20.0 {
            assert!(smooth_farthest(&again, &before) > moved, "Fidelity {fidelity}: the next drag goes on from there");
        }
    }
}

/// A Smooth drag along the whole arch leaves fewer anchors the higher the Fidelity is, and follows the
/// path less closely. Drags repeated along the arch never add anchors.
#[test]
fn a_higher_fidelity_leaves_fewer_anchors_on_an_arch() {
    let smoothed = |fidelity: f64| {
        let mut s = session();
        let id = smooth_arch(&mut s, 1.0);
        let before = path(&s, id);
        let drag = smooth_drag_through(&SMOOTH_ARCH);
        smooth_pass_at(&mut s, &drag, fidelity, 1.0);
        let after = path(&s, id);
        let mut count = after.anchor_count();
        for pass in 2..=4 {
            smooth_pass_at(&mut s, &drag, fidelity, 1.0);
            let now = path(&s, id).anchor_count();
            assert!(now <= count, "Fidelity {fidelity}, pass {pass}: {count} -> {now} anchors");
            count = now;
        }
        (after.anchor_count(), smooth_farthest(&after, &before))
    };
    let (default, middle, smooth) = (smoothed(2.5), smoothed(10.0), smoothed(20.0));
    assert!(default.0 < SMOOTH_ARCH.len() && middle.0 < default.0 && smooth.0 < middle.0, "{default:?} {middle:?} {smooth:?}");
    assert!(default.1 < middle.1 && middle.1 < smooth.1, "{default:?} {middle:?} {smooth:?}");
}

/// At the lowest Fidelity a Smooth drag over the arch moves it by less than 1 px. A drag that would need
/// more anchors than the stretch has leaves the path as it was and adds no undo step.
#[test]
fn a_smooth_drag_at_the_lowest_fidelity_hardly_moves_an_arch() {
    let mut s = session();
    let id = smooth_arch(&mut s, 1.0);
    let before = path(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    for drag in [smooth_drag_over_two_corners(), smooth_drag_through(&SMOOTH_ARCH)] {
        let r = smooth_pass_at(&mut s, &drag, 0.05, 1.0);
        let after = path(&s, id);
        assert!(after.anchor_count() <= before.anchor_count() && smooth_farthest(&after, &before) < 1.0, "{after:?}");
        assert_eq!((r, after), (json!({"ids": [], "before": 0, "after": 0}), before.clone()));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    }
}

/// A drag over the arch smooths it as much on screen at 800% and at 25% as at 100%.
#[test]
fn a_smooth_drag_over_an_arch_is_the_same_at_any_zoom() {
    let smoothed = |fidelity: f64, scale: f64| {
        let mut s = session();
        let id = smooth_arch(&mut s, scale);
        smooth_pass_at(&mut s, &smooth_drag_over_two_corners(), fidelity, scale);
        path(&s, id).subpaths[0].anchors.iter().map(|a| Point::new(a.p.x / scale, a.p.y / scale)).collect::<Vec<_>>()
    };
    for fidelity in [2.5, 20.0] {
        let want = smoothed(fidelity, 1.0);
        for scale in [0.125, 4.0] {
            let got = smoothed(fidelity, scale);
            assert_eq!(got.len(), want.len(), "Fidelity {fidelity}, scale {scale}");
            assert!(got.iter().zip(&want).all(|(a, b)| a.distance(*b) < 0.1), "Fidelity {fidelity}, scale {scale}: {got:?} {want:?}");
        }
    }
}

/// A drag over one wide corner rounds it: one curve between two new anchors takes the corner's place,
/// and drags repeated there add no more.
#[test]
fn a_smooth_drag_over_one_corner_rounds_it_between_two_anchors() {
    let mut s = session();
    let id = smooth_arch(&mut s, 1.0);
    let corner = Point::from(SMOOTH_ARCH[1]);
    let drag: Vec<Point> = smooth_drag_over_two_corners().into_iter().filter(|q| q.distance(corner) < 60.0).collect();
    for pass in 1..=3 {
        smooth_pass(&mut s, &drag);
        let p = path(&s, id);
        assert_eq!(p.anchor_count(), SMOOTH_ARCH.len() + 1, "pass {pass}");
        assert_eq!(smooth_turn_at(&p.subpaths[0], corner), None, "pass {pass}: the corner is rounded");
        let turns = smooth_anchor_turns(&p.subpaths[0]);
        assert!(turns[1] < 0.5 && turns[2] < 0.5, "pass {pass}: {turns:?}");
    }
}

/// A drag round the whole of a regular octagon, whose corners are all wide, rounds it without adding
/// anchors at the default Fidelity, and leaves it closed.
#[test]
fn a_smooth_drag_round_an_octagon_rounds_it() {
    let mut s = session();
    let at = |k: usize| Point::new(430.0, 310.0) + 100.0 * kurbo::Vec2::from_angle(k as f64 * std::f64::consts::FRAC_PI_4);
    let ring: Vec<(f64, f64)> = (0..=8).map(|k| at(k).into()).collect();
    let anchors: Vec<_> = ring.iter().take(8).map(|p| json!({"x": p.0, "y": p.1})).collect();
    let id = smooth_test_path(&mut s, &anchors, true);
    smooth_pass(&mut s, &smooth_drag_through(&ring));
    let p = path(&s, id);
    let sp = &p.subpaths[0];
    assert!(sp.closed && sp.anchors.len() <= 8, "{} anchors", sp.anchors.len());
    let turns = smooth_anchor_turns(sp);
    assert!(turns.iter().all(|t| *t < 1.0), "no corner is left: {turns:?}");
}

/// A drag along the middle of a gentle curve, at the smooth end of the Fidelity, adds no anchors to it:
/// nothing there bends tightly enough to round between two new anchors.
#[test]
fn a_smooth_drag_along_a_gentle_curve_adds_no_anchors() {
    use kurbo::ParamCurve;
    let mut s = session();
    let anchors = [json!({"x": 100.0, "y": 300.0, "out": [250.0, 180.0]}), json!({"x": 600.0, "y": 300.0, "in": [450.0, 180.0]})];
    let id = smooth_test_path(&mut s, &anchors, false);
    let seg = path(&s, id).subpaths[0].segment(0);
    let drag: Vec<Point> = (0..=20).map(|k| seg.eval(0.35 + 0.3 * f64::from(k) / 20.0)).collect();
    for pass in 1..=3 {
        smooth_pass_at(&mut s, &drag, 20.0, 1.0);
        assert_eq!(path(&s, id).anchor_count(), 2, "pass {pass}");
    }
}

/// Drags repeated round a large regular octagon at the smooth end of the Fidelity never add anchors to
/// it, once it is a few flowing curves too.
#[test]
fn smooth_drags_repeated_round_an_octagon_add_no_anchors() {
    let mut s = session();
    let at = |k: usize| Point::new(430.0, 310.0) + 220.0 * kurbo::Vec2::from_angle(k as f64 * std::f64::consts::FRAC_PI_4);
    let ring: Vec<(f64, f64)> = (0..=8).map(|k| at(k).into()).collect();
    let anchors: Vec<_> = ring.iter().take(8).map(|p| json!({"x": p.0, "y": p.1})).collect();
    let id = smooth_test_path(&mut s, &anchors, true);
    let drag = smooth_drag_through(&ring);
    let mut count = 8;
    for pass in 1..=3 {
        smooth_pass_at(&mut s, &drag, 20.0, 1.0);
        let p = path(&s, id);
        assert!(p.subpaths[0].closed && p.anchor_count() <= count, "pass {pass}: {count} -> {} anchors", p.anchor_count());
        count = p.anchor_count();
    }
    assert!(count < 8, "{count} anchors");
}

/// With a Smoothness of 0 a Smooth drag over the arch's corners refits it within the Fidelity alone: no
/// part of the result runs farther from the arch than the Fidelity.
#[test]
fn a_smooth_drag_at_no_smoothness_stays_within_the_fidelity() {
    for fidelity in [2.5, 10.0, 20.0] {
        let mut s = session();
        let id = smooth_arch(&mut s, 1.0);
        let before = path(&s, id);
        let pts: Vec<_> = smooth_drag_through(&SMOOTH_ARCH).iter().map(|p| json!([p.x, p.y])).collect();
        s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12.0, "fidelity": fidelity, "smoothness": 0})).unwrap();
        let after = path(&s, id);
        let moved = smooth_farthest(&after, &before);
        assert!(moved <= fidelity + 1e-6, "Fidelity {fidelity}: the outline moves by {moved} pt");
    }
}

/// A drag over two wide corners of a regular octagon, the one it starts at among them, leaves no more
/// anchors than it had, and the path starts at an anchor of the result nearest where it started.
#[test]
fn a_smooth_drag_over_a_closed_paths_start_adds_no_anchor_for_it() {
    for fidelity in [2.5, 20.0] {
        let mut s = session();
        let at = |k: f64| Point::new(430.0, 310.0) + 220.0 * kurbo::Vec2::from_angle(k * std::f64::consts::FRAC_PI_4);
        let anchors: Vec<_> = (0..8).map(|k| at(f64::from(k))).map(|p| json!({"x": p.x, "y": p.y})).collect();
        let id = smooth_test_path(&mut s, &anchors, true);
        let start = at(0.0);
        let from = at(7.0).lerp(start, 0.6);
        let to = at(1.0).lerp(at(2.0), 0.4);
        smooth_pass_at(&mut s, &smooth_drag_through(&[from.into(), start.into(), at(1.0).into(), to.into()]), fidelity, 1.0);
        let p = path(&s, id);
        let sp = &p.subpaths[0];
        assert!(sp.closed && sp.anchors.len() <= 8, "Fidelity {fidelity}: {} anchors", sp.anchors.len());
        let first = sp.anchors[0].p.distance(start);
        assert!(sp.anchors.iter().all(|a| a.p.distance(start) >= first - 1e-9), "Fidelity {fidelity}: {sp:?}");
    }
}

/// Each drag of the Smooth tool smooths the path under it, and a second drag over the same place
/// smooths it further, as the help page describes
/// (https://helpx.adobe.com/illustrator/using/tool-techniques/smooth-tool.html): a curve that wobbles
/// 4 pt either side of its line every 12 pt, with an anchor at each crest, wobbles less after each drag.
#[test]
fn each_smooth_drag_smooths_a_wobble_larger_than_fidelity_further() {
    let mut s = session();
    let anchors: Vec<_> = (0..=20)
        .map(|k| {
            let (x, y) = (100.0 + 12.0 * f64::from(k), if k % 2 == 0 { 196.0 } else { 204.0 });
            json!({"x": x, "y": y, "in": [x - 4.4, y], "out": [x + 4.4, y]})
        })
        .collect();
    let id = smooth_test_path(&mut s, &anchors, false);
    let drag = smooth_drag_along(200.0, 90.0, 350.0);
    let wobble =
        |p: &PathData| smooth_test_samples(p).iter().filter(|q| (130.0..=310.0).contains(&q.x)).map(|q| (q.y - 200.0).abs()).fold(0.0, f64::max);
    let mut before = path(&s, id);
    for pass in 1..=2 {
        smooth_pass(&mut s, &drag);
        let after = path(&s, id);
        assert_ne!(after, before, "pass {pass} changes the path");
        let (t0, t1) = (total_turning(&before), total_turning(&after));
        assert!(t1 < 0.9 * t0, "pass {pass}: turning {t0} -> {t1}");
        let (w0, w1) = (wobble(&before), wobble(&after));
        assert!(w1 < 0.8 * w0, "pass {pass}: wobble {w0} -> {w1}");
        let (a, b) = (before.subpaths[0].anchors[0].p, after.subpaths[0].anchors[0].p);
        assert_eq!(a, b, "pass {pass}: the path keeps its start");
        before = after;
    }
}

/// Smoothing a line with up to 1 pt of noise again and again, over all of it or over its middle,
/// keeps it close to the line under the noise: each refit stays near the path it smooths.
#[test]
fn repeated_smooth_drags_stay_close_to_the_line_under_the_noise() {
    let off = |p: &PathData| {
        let d: Vec<f64> = smooth_test_samples(p).iter().map(|q| (q.y - 200.0).abs()).collect();
        (d.iter().sum::<f64>() / d.len() as f64, d.iter().copied().fold(0.0, f64::max))
    };
    for (x0, x1) in [(90.0, 410.0), (150.0, 350.0)] {
        let mut s = session();
        let mut seed = 7u64;
        let anchors: Vec<_> = (0..=60).map(|i| json!({"x": 100.0 + 5.0 * f64::from(i), "y": 200.0 + smooth_noise(&mut seed)})).collect();
        let id = smooth_test_path(&mut s, &anchors, false);
        let drag = smooth_drag_along(200.0, x0, x1);
        let (mean0, _) = off(&path(&s, id));
        for pass in 1..=5 {
            smooth_pass(&mut s, &drag);
            let (mean, max) = off(&path(&s, id));
            assert!(
                mean <= 1.1 * mean0 && max <= 1.5,
                "drag {x0}-{x1}, pass {pass}: {mean} on average and {max} at most from the line, {mean0} before"
            );
        }
    }
}

/// A drag over the whole of a noisy closed path leaves no corner where the path starts.
#[test]
fn smoothing_a_whole_closed_path_leaves_no_kink_at_its_start() {
    let mut s = session();
    let mut seed = 5u64;
    let (c, r) = (Point::new(300.0, 300.0), 80.0);
    let anchors: Vec<_> = (0..64)
        .map(|i| {
            let a = f64::from(i) / 64.0 * std::f64::consts::TAU;
            let rr = r + 2.5 * smooth_noise(&mut seed);
            json!({"x": c.x + rr * a.cos(), "y": c.y + rr * a.sin()})
        })
        .collect();
    let id = smooth_test_path(&mut s, &anchors, true);
    let ring: Vec<Point> = (0..=128).map(|i| f64::from(i) / 128.0 * std::f64::consts::TAU).map(|a| c + r * kurbo::Vec2::from_angle(a)).collect();
    smooth_pass(&mut s, &ring);
    let p = path(&s, id);
    let sp = &p.subpaths[0];
    assert!(sp.closed && sp.anchors.len() < 64, "{} anchors", sp.anchors.len());
    let (last, first) = (sp.segment(sp.segment_count() - 1), sp.segment(0));
    let tin = if last.p3.distance(last.p2) > 1e-9 { last.p3 - last.p2 } else { last.p3 - last.p1 };
    let tout = if first.p1.distance(first.p0) > 1e-9 { first.p1 - first.p0 } else { first.p2 - first.p0 };
    let kink = tin.cross(tout).atan2(tin.dot(tout)).abs().to_degrees();
    assert!(kink <= 1.0, "a {kink}° corner at the start");
}

/// A drag over the whole of a closed path smooths a bump at its first anchor as much as the same
/// bump on the far side of it.
#[test]
fn smoothing_a_whole_closed_path_smooths_a_bump_at_its_start() {
    let mut s = session();
    let (c, r) = (Point::new(300.0, 300.0), 80.0);
    let anchors: Vec<_> = (0..64)
        .map(|i| {
            let a = f64::from(i) / 64.0 * std::f64::consts::TAU;
            let rr = if i % 32 == 0 { r + 6.0 } else { r };
            json!({"x": c.x + rr * a.cos(), "y": c.y + rr * a.sin()})
        })
        .collect();
    let id = smooth_test_path(&mut s, &anchors, true);
    let ring: Vec<Point> = (0..=128).map(|i| f64::from(i) / 128.0 * std::f64::consts::TAU).map(|a| c + r * kurbo::Vec2::from_angle(a)).collect();
    // A Fidelity of 0.5 pt, so the refit follows the smoothed path closely on both sides.
    let pts: Vec<_> = ring.iter().map(|p| json!([p.x, p.y])).collect();
    s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12, "fidelity": 0.5})).unwrap();
    let p = path(&s, id);
    use std::f64::consts::{PI, TAU};
    // How far the path rises above the circle within 0.3 radians of the angle `near`.
    let bump = |near: f64| {
        let off = |q: &Point| (((q.y - c.y).atan2(q.x - c.x) - near + PI).rem_euclid(TAU) - PI).abs();
        smooth_test_samples(&p).iter().filter(|q| off(q) < 0.3).map(|q| q.distance(c) - r).fold(0.0, f64::max)
    };
    let (start, far) = (bump(0.0), bump(PI));
    assert!(far < 5.0, "the far bump stays {far} pt high");
    assert!(start <= far + 0.5, "the bump at the start stays {start} pt high, the far one {far} pt");
}

/// Checks that the closed path `p` starts at its point nearest `old`, within `reach` of it: its first
/// anchor is no farther from `old` than any other point along the path, and its outline starts there.
fn assert_starts_nearest(p: &PathData, old: Point, reach: f64) {
    let sp = &p.subpaths[0];
    assert!(sp.closed, "the path stays closed");
    let first = sp.anchors[0].p;
    let nearest = smooth_test_samples(p).iter().map(|q| q.distance(old)).fold(f64::INFINITY, f64::min);
    let d = first.distance(old);
    assert!(d <= nearest + 1e-6 && d <= reach, "the path starts {d} pt from its old start, its nearest point is {nearest} pt away: {sp:?}");
    let mut bp = kurbo::BezPath::new();
    sp.to_bezpath_into(&mut bp);
    assert_eq!(bp.elements().first(), Some(&kurbo::PathEl::MoveTo(first)));
}

/// A drag over a closed path's first anchor and the anchors either side of it smooths the bump there,
/// and the path starts at the point of the smoothed path nearest the old first anchor. The anchors out
/// of reach keep their places, and undo brings the path back.
#[test]
fn smoothing_over_a_closed_paths_first_anchor_keeps_its_start() {
    let mut s = session();
    let (c, r) = (Point::new(300.0, 300.0), 100.0);
    let at = |deg: f64, rr: f64| c + rr * kurbo::Vec2::from_angle(deg.to_radians());
    let anchors: Vec<_> = (0..12)
        .map(|i| {
            let q = at(30.0 * f64::from(i), if i == 0 { r + 8.0 } else { r });
            json!({"x": q.x, "y": q.y})
        })
        .collect();
    let id = smooth_test_path(&mut s, &anchors, true);
    let before = path(&s, id);
    let old = before.subpaths[0].anchors[0].p;
    // Along the circle from -40° to 40°, over anchors 11, 0 and 1.
    let drag: Vec<Point> = (-20..=20).map(|k| at(2.0 * f64::from(k), r)).collect();
    smooth_pass(&mut s, &drag);
    let after = path(&s, id);
    assert_ne!(after, before, "the bump is smoothed");
    assert_starts_nearest(&after, old, 12.0);
    let kept = &after.subpaths[0].anchors;
    for a in &before.subpaths[0].anchors.to_vec()[2..=10] {
        assert!(kept.iter().any(|k| k.p == a.p), "{:?} is out of reach and stays: {kept:?}", a.p);
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id), before);
}

/// A drag over the whole of a closed path with a spike that turns back on itself, which the refit
/// keeps as a corner, leaves the path starting at its point nearest the old first anchor.
#[test]
fn smoothing_a_whole_closed_path_with_a_spike_keeps_its_start() {
    let mut s = session();
    let mut seed = 5u64;
    let (c, r) = (Point::new(300.0, 300.0), 80.0);
    let at = |a: f64, rr: f64| c + rr * kurbo::Vec2::from_angle(a);
    use std::f64::consts::{PI, TAU};
    let mut pts: Vec<Point> = (0..64).map(|i| at(f64::from(i) / 64.0 * TAU, r + 2.5 * smooth_noise(&mut seed))).collect();
    // Out from the anchor at 180° to a tip 40 pt beyond the circle and back.
    pts.splice(33..33, [at(PI, r + 40.0), at(PI + 0.002, r)]);
    let anchors: Vec<_> = pts.iter().map(|q| json!({"x": q.x, "y": q.y})).collect();
    let id = smooth_test_path(&mut s, &anchors, true);
    let before = path(&s, id);
    let mut drag: Vec<Point> = (0..=128).map(|i| at(f64::from(i) / 128.0 * TAU, r)).collect();
    drag.splice(65..65, (0..=16).chain((0..=16).rev()).map(|k| at(PI, r + 2.5 * f64::from(k))));
    smooth_pass(&mut s, &drag);
    let after = path(&s, id);
    assert_ne!(after, before, "the path is smoothed");
    assert_starts_nearest(&after, pts[0], 12.0);
}

/// A drag that reaches a closed path but not its first anchor leaves that anchor first, where it was.
#[test]
fn smoothing_a_closed_path_away_from_its_first_anchor_keeps_it_first() {
    let mut s = session();
    let (c, r) = (Point::new(300.0, 300.0), 100.0);
    let at = |deg: f64, rr: f64| c + rr * kurbo::Vec2::from_angle(deg.to_radians());
    let anchors: Vec<_> = (0..12)
        .map(|i| {
            let q = at(30.0 * f64::from(i), if i == 6 { r + 8.0 } else { r });
            json!({"x": q.x, "y": q.y})
        })
        .collect();
    let id = smooth_test_path(&mut s, &anchors, true);
    let before = path(&s, id);
    // Along the circle from 140° to 220°, over anchors 5, 6 and 7.
    let drag: Vec<Point> = (70..=110).map(|k| at(2.0 * f64::from(k), r)).collect();
    smooth_pass(&mut s, &drag);
    let after = path(&s, id);
    assert_ne!(after, before, "the bump is smoothed");
    assert!(after.subpaths[0].closed);
    assert_eq!(after.subpaths[0].anchors[0], before.subpaths[0].anchors[0]);
}

/// A straight line along y = 200 from x = 100 to 400, one anchor every 5 pt, whose second and
/// second-to-last anchors are 1.5 pt off the line: its first and last segments leave and arrive at
/// 16.7° to it.
fn smooth_jagged_ends(s: &mut Session) -> NodeId {
    let anchors: Vec<_> = (0..=60).map(|i| json!({"x": 100.0 + 5.0 * f64::from(i), "y": if i == 1 || i == 59 { 201.5 } else { 200.0 }})).collect();
    smooth_test_path(s, &anchors, false)
}

/// The degrees between the direction `sp` leaves its first anchor along (`at_end` false), or arrives
/// at its last anchor along, and the x axis.
fn smooth_end_angle(sp: &craft_geom::SubPath, at_end: bool) -> f64 {
    let c = sp.segment(if at_end { sp.segment_count() - 1 } else { 0 });
    let d = if at_end {
        [c.p3 - c.p2, c.p3 - c.p1, c.p3 - c.p0].into_iter().find(|d| d.hypot() > 1e-9)
    } else {
        [c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0].into_iter().find(|d| d.hypot() > 1e-9)
    };
    d.map_or(f64::NAN, |d| d.y.atan2(d.x).to_degrees().abs())
}

/// The largest turn, in degrees, at any anchor of `sp` (other than its ends) whose x is in `xs`.
fn smooth_largest_turn(sp: &craft_geom::SubPath, xs: std::ops::Range<f64>) -> f64 {
    let dir = |v: kurbo::Vec2, w: kurbo::Vec2, chord: kurbo::Vec2| [v, w, chord].into_iter().find(|d| d.hypot() > 1e-9).unwrap_or(chord);
    (1..sp.segment_count())
        .filter(|&i| xs.contains(&sp.anchors[i].p.x))
        .map(|i| {
            let (prev, next) = (sp.segment(i - 1), sp.segment(i));
            let arrive = dir(prev.p3 - prev.p2, prev.p3 - prev.p1, prev.p3 - prev.p0);
            let leave = dir(next.p1 - next.p0, next.p2 - next.p0, next.p3 - next.p0);
            arrive.cross(leave).atan2(arrive.dot(leave)).abs().to_degrees()
        })
        .fold(0.0, f64::max)
}

/// A Smooth drag over the whole of an open path turns the curve at each end to follow the smoothed
/// path rather than the jag of its first or last segment, and leaves both end points where they were.
#[test]
fn smoothing_an_open_path_turns_its_jagged_ends_with_the_path() {
    let mut s = session();
    let id = smooth_jagged_ends(&mut s);
    let before = path(&s, id);
    assert!(smooth_end_angle(&before.subpaths[0], false) > 16.0 && smooth_end_angle(&before.subpaths[0], true) > 16.0);
    smooth_pass(&mut s, &smooth_drag_along(200.0, 90.0, 410.0));
    let p = path(&s, id);
    assert_ne!(p, before, "the path is smoothed");
    let sp = &p.subpaths[0];
    let (first, last) = (sp.anchors[0].p, sp.anchors[sp.anchors.len() - 1].p);
    assert!(first == Point::new(100.0, 200.0) && last == Point::new(400.0, 200.0), "the ends stay: {first:?} {last:?}");
    let (start, end) = (smooth_end_angle(sp, false), smooth_end_angle(sp, true));
    assert!(start <= 5.0, "the path leaves its start at {start}° to the line");
    assert!(end <= 5.0, "and arrives at its end at {end}°");
    let off = smooth_test_samples(&p).iter().map(|q| (q.y - 200.0).abs()).fold(0.0, f64::max);
    assert!(off <= 1.5, "the path stays within {off} pt of the line");
}

/// A Smooth drag that reaches only the start of an open path turns the curve there, and the rest of
/// the path, its far end with its jag included, stays as it was, joining the refitted part without a
/// corner.
#[test]
fn a_smooth_drag_turns_only_the_end_it_reaches() {
    let mut s = session();
    let id = smooth_jagged_ends(&mut s);
    let before = path(&s, id);
    smooth_pass(&mut s, &smooth_drag_along(200.0, 90.0, 200.0));
    let p = path(&s, id);
    assert_ne!(p, before, "the start is smoothed");
    let sp = &p.subpaths[0];
    assert_eq!(sp.anchors[0].p, Point::new(100.0, 200.0), "the start stays");
    let start = smooth_end_angle(sp, false);
    assert!(start <= 5.0, "the path leaves its start at {start}° to the line");
    let kept = |sp: &craft_geom::SubPath| sp.anchors.iter().filter(|a| a.p.x >= 215.0).copied().collect::<Vec<_>>();
    assert_eq!(kept(sp), kept(&before.subpaths[0]), "the anchors out of reach stay as they were");
    assert!(smooth_end_angle(sp, true) > 16.0, "the far end keeps its jag");
    let turn = smooth_largest_turn(sp, 101.0..300.0);
    assert!(turn <= 1.0, "the refitted part joins the rest with a {turn}° turn");
}

/// `path.smoothRegion` along `drag` with the Smooth tool's reach and default Fidelity → the ids changed.
fn smooth_pass_ids(s: &mut Session, drag: &[Point]) -> serde_json::Value {
    let pts: Vec<_> = drag.iter().map(|p| json!([p.x, p.y])).collect();
    s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12, "fidelity": 2.5})).unwrap()["ids"].clone()
}

/// The corner, in degrees, at each anchor between two segments of `p`'s first open subpath.
fn smooth_test_kinks(p: &PathData) -> Vec<f64> {
    let sp = &p.subpaths[0];
    (1..sp.segment_count())
        .map(|i| {
            let (a, b) = (sp.segment(i - 1), sp.segment(i));
            let tin = if a.p3.distance(a.p2) > 1e-9 { a.p3 - a.p2 } else { a.p3 - a.p1 };
            let tout = if b.p1.distance(b.p0) > 1e-9 { b.p1 - b.p0 } else { b.p2 - b.p0 };
            tin.cross(tout).atan2(tin.dot(tout)).abs().to_degrees()
        })
        .collect()
}

/// A 200 pt segment rising to a sharp peak at (200, 125) in its middle, then a 100 pt line:
/// (100, 200) to (300, 200) to (400, 200).
fn long_peak_segment(s: &mut Session) -> NodeId {
    let anchors = [
        json!({"x": 100.0, "y": 200.0, "out": [200.0, 100.0]}),
        json!({"x": 300.0, "y": 200.0, "in": [200.0, 100.0]}),
        json!({"x": 400.0, "y": 200.0}),
    ];
    smooth_test_path(s, &anchors, false)
}

/// The sharpest bend of `p` between x = 180 and 220: the most it turns, in radians per point, over
/// points about half a point apart.
fn sharpest_bend_near_200(p: &PathData) -> f64 {
    use kurbo::ParamCurve;
    let sp = &p.subpaths[0];
    let pts: Vec<Point> = (0..sp.segment_count()).flat_map(|i| (0..=800).map(move |k| sp.segment(i).eval(f64::from(k) / 800.0))).collect();
    pts.windows(3)
        .filter(|w| (180.0..=220.0).contains(&w[1].x))
        .map(|w| (w[1] - w[0], w[2] - w[1]))
        .filter(|(u, v)| u.hypot() > 1e-6 && v.hypot() > 1e-6)
        .map(|(u, v)| u.cross(v).atan2(u.dot(v)).abs() / (0.5 * (u.hypot() + v.hypot())))
        .fold(0.0, f64::max)
}

/// A drag along the middle of a long segment smooths the stretch under it although both of the
/// segment's anchors are out of reach; the rest of the segment and the line after it keep their shape.
#[test]
fn a_smooth_drag_along_a_segment_smooths_it_with_its_anchors_out_of_reach() {
    use kurbo::ParamCurve;
    let mut s = session();
    let id = long_peak_segment(&mut s);
    let before = path(&s, id);
    let drag = smooth_drag_along(126.0, 185.0, 215.0);
    assert_eq!(smooth_pass_ids(&mut s, &drag), json!([id.0]));
    let after = path(&s, id);
    let (b0, b1) = (sharpest_bend_near_200(&before), sharpest_bend_near_200(&after));
    assert!(b1 < 0.97 * b0, "the peak's sharpest bend {b0} -> {b1}");
    let kinks = smooth_test_kinks(&after);
    // The anchors where the reach was cut join smoothly; the corner before the line stays.
    assert!(kinks[..kinks.len() - 1].iter().all(|k| *k < 0.5), "{kinks:?}");
    let a = &after.subpaths[0].anchors;
    assert_eq!((a[0].p, a[0].h_out.y < 200.0), (Point::new(100.0, 200.0), true), "the first anchor keeps its place: {:?}", a[0]);
    let (end, last) = (a[a.len() - 2], a[a.len() - 1]);
    assert!(end.p == Point::new(300.0, 200.0) && !end.has_out(), "the segment's end keeps its place: {end:?}");
    assert_eq!(last, before.subpaths[0].anchors[2], "and the line after it stays");
    // Every point of the segment farther than the reach from the drag is still on the path.
    let seg = before.subpaths[0].segment(0);
    let sp = &after.subpaths[0];
    let on_after: Vec<Point> = (0..sp.segment_count()).flat_map(|i| (0..=400).map(move |k| sp.segment(i).eval(f64::from(k) / 400.0))).collect();
    let off_drag = |q: Point| {
        drag.windows(2)
            .map(|w| {
                let ab = w[1] - w[0];
                (w[0] + ab * ((q - w[0]).dot(ab) / ab.hypot2()).clamp(0.0, 1.0)).distance(q)
            })
            .fold(f64::INFINITY, f64::min)
    };
    for q in (0..=200).map(|k| seg.eval(f64::from(k) / 200.0)).filter(|q| off_drag(*q) > 14.0) {
        let gap = on_after.iter().map(|r| r.distance(q)).fold(f64::INFINITY, f64::min);
        assert!(gap < 1.0, "{q:?} is {gap} pt off the smoothed path");
    }
}

/// A drag that reaches a segment at its first anchor, leaves it and comes back to its middle smooths
/// the middle too, and the stretch between stays as it was.
#[test]
fn a_smooth_drag_that_comes_back_to_a_segment_smooths_where_it_comes_back() {
    use kurbo::ParamCurve;
    let mut s = session();
    let id = long_peak_segment(&mut s);
    let before = path(&s, id);
    let drag = [Point::new(100.0, 200.0), Point::new(100.0, 320.0), Point::new(185.0, 320.0), Point::new(185.0, 126.0), Point::new(215.0, 126.0)];
    assert_eq!(smooth_pass_ids(&mut s, &drag), json!([id.0]));
    let after = path(&s, id);
    let (b0, b1) = (sharpest_bend_near_200(&before), sharpest_bend_near_200(&after));
    assert!(b1 < 0.97 * b0, "the peak's sharpest bend {b0} -> {b1}");
    let between = before.subpaths[0].segment(0).eval(0.3);
    let sp = &after.subpaths[0];
    let gap = (0..sp.segment_count())
        .flat_map(|i| (0..=400).map(move |k| sp.segment(i).eval(f64::from(k) / 400.0)))
        .map(|r| r.distance(between))
        .fold(f64::INFINITY, f64::min);
    assert!(gap < 0.5, "{between:?} is {gap} pt off the smoothed path");
}

/// A click on the sharp crest of a curve 100,000 pt wide finds the curve under it, although the crest
/// lies halfway between two of 65 evenly spaced places along the curve and more than the click's 12 pt
/// reach from each of them, so a search that looked only at those places would miss it.
#[test]
fn a_smooth_drag_finds_a_very_long_curve_under_it() {
    use kurbo::ParamCurve;
    let mut s = session();
    // The crest is a cusp at t0: the control points are chosen so that the curve's velocity is 0 there.
    let (t0, wide): (f64, f64) = (32.5 / 64.0, 1.0e5);
    let (d0, d2) = ((wide, -wide), (wide, wide));
    let d1 = ((1.0 - t0).powi(2) * d0.0 + t0 * t0 * d2.0, (1.0 - t0).powi(2) * d0.1 + t0 * t0 * d2.1);
    let d1 = (-d1.0 / (2.0 * t0 * (1.0 - t0)), -d1.1 / (2.0 * t0 * (1.0 - t0)));
    let (p1, p2) = (d0, (d0.0 + d1.0, d0.1 + d1.1));
    let anchors = [json!({"x": 0.0, "y": 0.0, "out": [p1.0, p1.1]}), json!({"x": p2.0 + d2.0, "y": p2.1 + d2.1, "in": [p2.0, p2.1]})];
    let id = smooth_test_path(&mut s, &anchors, false);
    let curve = path(&s, id).subpaths[0].segment(0);
    let at = curve.eval(t0);
    let nearest_place = (0..=64).map(|k| curve.eval(f64::from(k) / 64.0).distance(at)).fold(f64::INFINITY, f64::min);
    assert!(nearest_place > 12.0, "the nearest of 65 places is {nearest_place} pt from the click");
    assert_eq!(smooth_pass_ids(&mut s, &[at]), json!([id.0]));
}

/// A click just within the reach of a segment's peak, with both of the segment's anchors out of
/// reach, smooths the segment although only a few points of it are within the reach.
#[test]
fn a_smooth_click_that_only_just_reaches_a_segment_smooths_it() {
    let mut s = session();
    let id = long_peak_segment(&mut s);
    let before = path(&s, id);
    assert_eq!(smooth_pass_ids(&mut s, &[Point::new(200.0, 113.1)]), json!([id.0]));
    assert_ne!(path(&s, id), before);
}

/// A drag that runs along a very long curve first and then crosses a second curve at the peak in
/// its middle, with both of its anchors out of reach, smooths the second curve too: each curve in
/// reach gets the same share of the search, so the long one does not use it all.
#[test]
fn a_long_curve_searched_first_leaves_the_next_curve_its_share() {
    let mut s = session();
    let long = smooth_test_path(
        &mut s,
        &[json!({"x": 0.0, "y": 0.0, "out": [30000.0, 1.0]}), json!({"x": 100000.0, "y": 0.0, "in": [70000.0, 1.0]})],
        false,
    );
    let next = smooth_test_path(
        &mut s,
        &[json!({"x": 100050.0, "y": 75.0, "out": [100150.0, -25.0]}), json!({"x": 100250.0, "y": 75.0, "in": [100150.0, -25.0]})],
        false,
    );
    s.execute("select.set", &json!({"ids": [long.0, next.0]})).unwrap();
    let before = path(&s, next);
    let mut drag: Vec<Point> = (0..=1000).map(|i| Point::new(f64::from(i) * 100.0, 0.0)).collect();
    drag.push(Point::new(100200.0, 0.0));
    let ids = smooth_pass_ids(&mut s, &drag);
    assert!(ids.as_array().is_some_and(|v| v.contains(&json!(next.0))), "{ids}");
    assert_ne!(path(&s, next), before);
}

/// An open path of two anchors is smoothed: an S-curve smoothed along its whole length.
#[test]
fn smoothing_smooths_an_open_two_anchor_path() {
    use kurbo::ParamCurve;
    let mut s = session();
    let anchors = [json!({"x": 100.0, "y": 200.0, "out": [170.0, 130.0]}), json!({"x": 200.0, "y": 200.0, "in": [130.0, 270.0]})];
    let id = smooth_test_path(&mut s, &anchors, false);
    let before = path(&s, id);
    let seg = before.subpaths[0].segment(0);
    let drag: Vec<Point> = (0..=20).map(|k| seg.eval(f64::from(k) / 20.0)).collect();
    assert_eq!(smooth_pass_ids(&mut s, &drag), json!([id.0]));
    let after = path(&s, id);
    let (t0, t1) = (total_turning(&before), total_turning(&after));
    assert!(t1 < t0, "open: turning {t0} -> {t1}");
    let a = &after.subpaths[0].anchors;
    assert_eq!((a[0].p, a[a.len() - 1].p), (Point::new(100.0, 200.0), Point::new(200.0, 200.0)), "the ends stay");
}

/// A closed path of two anchors is smoothed at the peak in the middle of one side and stays closed.
#[test]
fn smoothing_smooths_a_closed_two_anchor_path() {
    use kurbo::ParamCurve;
    let mut s = session();
    let anchors = [
        json!({"x": 100.0, "y": 300.0, "in": [100.0, 400.0], "out": [200.0, 150.0]}),
        json!({"x": 300.0, "y": 300.0, "in": [200.0, 150.0], "out": [300.0, 440.0]}),
    ];
    let id = smooth_test_path(&mut s, &anchors, true);
    let before = path(&s, id);
    let top = before.subpaths[0].segment(0);
    let mid = top.eval(0.5);
    assert_eq!(smooth_pass_ids(&mut s, &[mid - kurbo::Vec2::new(10.0, 0.0), mid + kurbo::Vec2::new(10.0, 0.0)]), json!([id.0]));
    let after = path(&s, id);
    assert!(after.subpaths[0].closed && after != before, "{after:?}");
}

/// A drag that passes nowhere near a path's segments, or only over the middle of a straight
/// segment, leaves the path as it was.
#[test]
fn smoothing_leaves_paths_out_of_reach_and_straight_segments_alone() {
    let mut s = session();
    let id = long_peak_segment(&mut s);
    let before = path(&s, id);
    assert_eq!(smooth_pass_ids(&mut s, &smooth_drag_along(260.0, 100.0, 400.0)), json!([]), "60 pt off the path");
    assert_eq!(path(&s, id), before);
    let line = smooth_test_path(&mut s, &[json!({"x": 100.0, "y": 400.0}), json!({"x": 300.0, "y": 400.0}), json!({"x": 300.0, "y": 450.0})], false);
    let before = path(&s, line);
    assert_eq!(smooth_pass_ids(&mut s, &smooth_drag_along(400.0, 190.0, 210.0)), json!([]), "a straight segment");
    assert_eq!(path(&s, line), before);
}

/// Whether `id` is still a Live Shape.
fn smooth_test_live(s: &Session, id: NodeId) -> bool {
    matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Path { live: Some(_), .. })
}

/// Smooth drags over a clean ellipse, again and again and at any Fidelity, change nothing: the
/// ellipse has nothing to smooth, so no pass adds anchors to it, leaves it rougher, adds an undo step
/// or takes its Live Shape away. Each returns no ids and counts of 0, as a drag that reaches no path
/// does.
#[test]
fn smooth_drags_over_a_clean_ellipse_change_nothing() {
    for fidelity in [0.05, 0.5, 2.5, 10.0] {
        let mut s = session();
        let id = NodeId(s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 120})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let before = path(&s, id);
        let undo = s.doc().unwrap().history.undo.len();
        let pts: Vec<_> = smooth_drag_along(100.0, 160.0, 240.0).iter().map(|p| json!([p.x, p.y])).collect();
        for pass in 1..=4 {
            let r = s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12, "fidelity": fidelity})).unwrap();
            assert_eq!(r, json!({"ids": [], "before": 0, "after": 0}), "Fidelity {fidelity}, pass {pass}");
            assert_eq!(path(&s, id), before, "Fidelity {fidelity}, pass {pass}: {} anchors", path(&s, id).anchor_count());
            assert!(smooth_test_live(&s, id), "Fidelity {fidelity}, pass {pass}: still a Live Shape");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "Fidelity {fidelity}, pass {pass}: no undo step");
        }
    }
}

/// A Smooth drag over a clean ellipse and a jagged line selected together smooths the line only: the
/// result names the line and counts its anchors alone, the ellipse stays as it was and a Live Shape,
/// and one undo brings the line back.
#[test]
fn a_smooth_drag_over_an_ellipse_and_a_jagged_line_changes_only_the_line() {
    let mut s = session();
    let ellipse = NodeId(s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 120})).unwrap()["id"].as_u64().unwrap());
    let mut seed = 11u64;
    let anchors: Vec<_> = (0..=50).map(|i| json!({"x": 320.0 + 5.0 * f64::from(i), "y": 100.0 + smooth_noise(&mut seed)})).collect();
    let line = smooth_test_path(&mut s, &anchors, false);
    s.execute("select.set", &json!({"ids": [ellipse.0, line.0]})).unwrap();
    let (oval, jagged) = (path(&s, ellipse), path(&s, line));
    let pts: Vec<_> = smooth_drag_along(100.0, 160.0, 580.0).iter().map(|p| json!([p.x, p.y])).collect();
    let r = s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12, "fidelity": 2.5})).unwrap();
    let smoothed = path(&s, line);
    assert!(smoothed.anchor_count() < jagged.anchor_count(), "the line is smoothed: {} anchors", smoothed.anchor_count());
    assert_eq!(r, json!({"ids": [line.0], "before": jagged.anchor_count(), "after": smoothed.anchor_count()}));
    assert_eq!(path(&s, ellipse), oval);
    assert!(smooth_test_live(&s, ellipse), "the ellipse is still a Live Shape");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((path(&s, line), path(&s, ellipse)), (jagged, oval));
}

/// A Smooth drag at the lowest Fidelity still smooths a jagged line: it turns less and has fewer
/// anchors after each of three drags.
#[test]
fn a_smooth_drag_at_the_lowest_fidelity_still_smooths_a_jagged_line() {
    let mut s = session();
    let mut seed = 11u64;
    let anchors: Vec<_> = (0..=60).map(|i| json!({"x": 100.0 + 5.0 * f64::from(i), "y": 200.0 + smooth_noise(&mut seed)})).collect();
    let id = smooth_test_path(&mut s, &anchors, false);
    let pts: Vec<_> = smooth_drag_along(200.0, 90.0, 410.0).iter().map(|p| json!([p.x, p.y])).collect();
    let mut before = path(&s, id);
    for pass in 1..=3 {
        s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12, "fidelity": 0.05})).unwrap();
        let after = path(&s, id);
        assert!(after.anchor_count() < before.anchor_count(), "pass {pass}: {} -> {} anchors", before.anchor_count(), after.anchor_count());
        assert!(total_turning(&after) < total_turning(&before), "pass {pass}: turning {} -> {}", total_turning(&before), total_turning(&after));
        before = after;
    }
}

/// The turn, in degrees, of `sp` at each of its anchors: round a closed path, and 0 at an open
/// path's first and last anchors.
fn smooth_anchor_turns(sp: &craft_geom::SubPath) -> Vec<f64> {
    let (n, segs) = (sp.anchors.len(), sp.segment_count());
    (0..n)
        .map(|i| {
            if segs == 0 || !sp.closed && (i == 0 || i == n - 1) {
                return 0.0;
            }
            let (a, b) = (sp.segment((i + segs - 1) % segs), sp.segment(i % segs));
            let tin = [a.p3 - a.p2, a.p3 - a.p1, a.p3 - a.p0].into_iter().find(|d| d.hypot() > 1e-9).unwrap_or_default();
            let tout = [b.p1 - b.p0, b.p2 - b.p0, b.p3 - b.p0].into_iter().find(|d| d.hypot() > 1e-9).unwrap_or_default();
            tin.cross(tout).atan2(tin.dot(tout)).abs().to_degrees()
        })
        .collect()
}

/// The turn of `sp` at its anchor on `at`, `None` when no anchor is there.
fn smooth_turn_at(sp: &craft_geom::SubPath, at: Point) -> Option<f64> {
    let i = sp.anchors.iter().position(|a| a.p.distance(at) < 1e-9)?;
    smooth_anchor_turns(sp).get(i).copied()
}

/// An open polyline with a corner at (300, 300) whose angle inside is `inside` degrees: a 100 pt
/// leg along y = 300 from the left, then a 100 pt leg turning by 180 - `inside` degrees, each leg cut
/// into `per_leg` segments. Returns the path, the corner, and a drag along the path from 40 pt
/// before the corner to 40 pt after it.
fn smooth_corner_path(s: &mut Session, inside: f64, per_leg: usize) -> (NodeId, Point, Vec<Point>) {
    let v = Point::new(300.0, 300.0);
    let d = kurbo::Vec2::from_angle(-(180.0 - inside).to_radians());
    let back = kurbo::Vec2::new(-100.0, 0.0);
    let legs = per_leg as f64;
    let mut pts: Vec<Point> = (0..per_leg).map(|k| v + back * (1.0 - k as f64 / legs)).collect();
    pts.extend((0..=per_leg).map(|k| v + d * (100.0 * k as f64 / legs)));
    let anchors: Vec<_> = pts.iter().map(|p| json!({"x": p.x, "y": p.y})).collect();
    let id = smooth_test_path(s, &anchors, false);
    let mut drag: Vec<Point> = (0..8).map(|k| v - kurbo::Vec2::new(40.0 - 5.0 * f64::from(k), 0.0)).collect();
    drag.extend((0..=8).map(|k| v + d * (5.0 * f64::from(k))));
    (id, v, drag)
}

/// A Smooth drag over a corner keeps it where the path turns there by more than 57.5° (an angle
/// inside the corner under 122.5°), whether each leg is one segment or ten and at any Fidelity. A
/// wider corner is not kept: when the drag changes the path, no anchor is left turning as sharply
/// there, and a leg of ten segments at the default Fidelity always rounds it.
#[test]
fn the_smooth_tool_keeps_corners_sharper_than_its_threshold() {
    let mut wrong = vec![];
    for inside in [30.0f64, 60.0, 90.0, 120.0, 122.4, 122.6, 125.0, 135.0, 150.0, 170.0] {
        let kept = inside < 122.5;
        for per_leg in [1, 10] {
            for fidelity in [0.5, 2.5, 10.0] {
                let mut s = session();
                let (id, v, drag) = smooth_corner_path(&mut s, inside, per_leg);
                let before = path(&s, id);
                let pts: Vec<_> = drag.iter().map(|p| json!([p.x, p.y])).collect();
                s.execute("path.smoothRegion", &json!({"points": pts, "radius": 12, "fidelity": fidelity})).unwrap();
                let p = path(&s, id);
                let turn = 180.0 - inside;
                let at = smooth_turn_at(&p.subpaths[0], v);
                let changed = p != before;
                let rounded = changed && at.is_none_or(|t| t < turn - 1.0);
                let right = if kept { at.is_some_and(|t| (t - turn).abs() < 0.01) } else { rounded || !changed && per_leg == 1 };
                let most = smooth_anchor_turns(&p.subpaths[0]).into_iter().fold(0.0, f64::max);
                if !right || !kept && most > 57.5 || !kept && per_leg == 10 && fidelity == 2.5 && !rounded {
                    wrong.push(format!(
                        "{inside}° inside, {per_leg} segments a leg, Fidelity {fidelity}: turn {at:?}, changed {changed}, sharpest {most}°"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Three Smooth drags over a 90° and a 120° corner leave the corner where it was and as sharp, while
/// the first one smooths a wobble on the same leg.
#[test]
fn smooth_drags_again_and_again_keep_a_corner_in_place() {
    for inside in [90.0f64, 120.0] {
        let mut s = session();
        let v = Point::new(300.0, 300.0);
        let d = kurbo::Vec2::from_angle(-(180.0 - inside).to_radians());
        let mut anchors: Vec<_> = (0..=18).map(|k| json!({"x": 180.0 + 5.0 * f64::from(k), "y": if k % 2 == 1 { 301.5 } else { 300.0 }})).collect();
        anchors.push(json!({"x": v.x, "y": v.y}));
        let c = v + d * 100.0;
        anchors.push(json!({"x": c.x, "y": c.y}));
        let id = smooth_test_path(&mut s, &anchors, false);
        let mut drag = smooth_drag_along(300.0, 175.0, 300.0);
        drag.extend((1..=8).map(|k| v + d * (5.0 * f64::from(k))));
        let mut before = path(&s, id);
        for pass in 1..=3 {
            smooth_pass(&mut s, &drag);
            let p = path(&s, id);
            let at = smooth_turn_at(&p.subpaths[0], v);
            assert!(at.is_some_and(|t| (t - (180.0 - inside)).abs() < 0.01), "{inside}°, pass {pass}: {at:?}");
            if pass == 1 {
                assert!(p.anchor_count() < before.anchor_count(), "{inside}°: the wobble is smoothed: {} anchors", p.anchor_count());
                assert!(total_turning(&p) < total_turning(&before), "{inside}°: the path turns less");
            }
            before = p;
        }
    }
}

/// A Smooth drag along a line with 1 pt jags, each turning by 90°, smooths them all: none is kept
/// as a corner, since the line hardly turns over the tool's reach.
#[test]
fn smoothing_keeps_no_small_jag_as_a_corner() {
    let mut s = session();
    let anchors: Vec<_> = (0..=200).map(|i| json!({"x": 100.0 + f64::from(i), "y": if i % 2 == 1 { 201.0 } else { 200.0 }})).collect();
    let id = smooth_test_path(&mut s, &anchors, false);
    assert!(smooth_anchor_turns(&path(&s, id).subpaths[0]).iter().skip(1).take(199).all(|t| (t - 90.0).abs() < 1e-6));
    smooth_pass(&mut s, &smooth_drag_along(200.5, 90.0, 310.0));
    let p = path(&s, id);
    let sp = &p.subpaths[0];
    assert!((2..50).contains(&sp.anchors.len()), "the jags are smoothed: {} anchors", sp.anchors.len());
    let most = smooth_anchor_turns(sp).into_iter().fold(0.0, f64::max);
    assert!(most <= 57.5, "a jag is kept, turning {most}°");
}

/// A closed path with 90° corners at (200, 200), where it starts, and at (400, 200), 75° ones at
/// (400, 400) and (200, 400), a 30° bend at (300, 426.79), and a top side jagged by 1 pt. With
/// `from_bend` the path starts at the bend instead.
fn smooth_house(s: &mut Session, from_bend: bool) -> (NodeId, [Point; 4], Point) {
    let corners = [Point::new(200.0, 200.0), Point::new(400.0, 200.0), Point::new(400.0, 400.0), Point::new(200.0, 400.0)];
    let bend = Point::new(300.0, 400.0 + 100.0 / 75f64.to_radians().tan());
    let mut anchors = vec![json!({"x": 200.0, "y": 200.0})];
    anchors.extend((1..40).map(|k| json!({"x": 200.0 + 5.0 * f64::from(k), "y": if k % 2 == 1 { 201.0 } else { 200.0 }})));
    for p in [corners[1], corners[2], bend, corners[3]] {
        anchors.push(json!({"x": p.x, "y": p.y}));
    }
    if from_bend {
        let at_bend = anchors.len() - 2;
        anchors.rotate_left(at_bend);
    }
    (smooth_test_path(s, &anchors, true), corners, bend)
}

/// A Smooth drag round the whole of a closed path, and one along its top side only, keep its corners,
/// the one where the path starts included, and smooth the jags; the first drag rounds the bend too. The
/// path still starts where it did at a corner, or at its point nearest the bend, and the bend out of the
/// second drag's reach stays as it was.
#[test]
fn smoothing_a_closed_path_keeps_its_corners() {
    let turns: Vec<f64> = {
        let mut s = session();
        let (id, corners, _) = smooth_house(&mut s, false);
        corners.iter().map(|c| smooth_turn_at(&path(&s, id).subpaths[0], *c).unwrap()).collect()
    };
    for from_bend in [false, true] {
        let mut s = session();
        let (id, corners, bend) = smooth_house(&mut s, from_bend);
        let before = path(&s, id);
        let mut ring: Vec<Point> = vec![];
        for (a, b) in [(corners[0], corners[1]), (corners[1], corners[2]), (corners[2], bend), (bend, corners[3]), (corners[3], corners[0])] {
            let n = (a.distance(b) / 5.0).ceil();
            ring.extend((0..n as usize).map(|k| a.lerp(b, k as f64 / n)));
        }
        ring.push(corners[0]);
        smooth_pass(&mut s, &ring);
        let p = path(&s, id);
        let sp = &p.subpaths[0];
        assert!(sp.closed && sp.anchors.len() < before.subpaths[0].anchors.len(), "{} anchors", sp.anchors.len());
        assert_starts_nearest(&p, before.subpaths[0].anchors[0].p, if from_bend { 12.0 } else { 1e-9 });
        assert_eq!(smooth_turn_at(sp, bend), None, "the bend is rounded");
        for (c, t) in corners.iter().zip(&turns) {
            let at = smooth_turn_at(sp, *c);
            assert!(at.is_some_and(|a| (a - t).abs() < 0.01), "the corner at {c:?} turning {t}° is kept: {at:?}");
        }
    }

    let mut s = session();
    let (id, corners, bend) = smooth_house(&mut s, false);
    let before = path(&s, id);
    smooth_pass(&mut s, &smooth_drag_along(200.0, 190.0, 410.0));
    let p = path(&s, id);
    let sp = &p.subpaths[0];
    assert!(sp.closed && sp.anchors.len() < before.subpaths[0].anchors.len(), "the top is smoothed: {} anchors", sp.anchors.len());
    for (c, t) in corners.iter().zip(&turns) {
        let at = smooth_turn_at(sp, *c);
        assert!(at.is_some_and(|a| (a - t).abs() < 0.01), "part of the path: the corner at {c:?} turning {t}° is kept: {at:?}");
    }
    assert!(smooth_turn_at(sp, bend).is_some_and(|t| (t - 30.0).abs() < 0.01), "the bend out of reach stays");
}

/// A Smooth drag over an anchor whose curved legs meet at a corner keeps the corner, taking the turn
/// from the directions the curves arrive and leave along, a handle of no length included.
#[test]
fn smoothing_keeps_a_corner_between_curves() {
    use kurbo::ParamCurve;
    let v = Point::new(200.0, 300.0);
    let with_in = json!({"x": 200.0, "y": 300.0, "in": [170.0, 270.0], "out": [230.0, 270.0]});
    let no_in = json!({"x": 200.0, "y": 300.0, "out": [230.0, 270.0]});
    for (corner, first_out) in [(with_in, [130.0, 260.0]), (no_in, [170.0, 230.0])] {
        let mut s = session();
        let anchors = [json!({"x": 100.0, "y": 300.0, "out": first_out}), corner, json!({"x": 300.0, "y": 300.0, "in": [270.0, 260.0]})];
        let id = smooth_test_path(&mut s, &anchors, false);
        let before = path(&s, id);
        let turn = smooth_turn_at(&before.subpaths[0], v).unwrap();
        assert!(turn > 80.0, "{turn}");
        let (a, b) = (before.subpaths[0].segment(0), before.subpaths[0].segment(1));
        let mut drag: Vec<Point> = (0..=10).map(|k| a.eval(0.6 + 0.04 * f64::from(k))).collect();
        drag.extend((1..=10).map(|k| b.eval(0.04 * f64::from(k))));
        smooth_pass(&mut s, &drag);
        let at = smooth_turn_at(&path(&s, id).subpaths[0], v);
        assert!(at.is_some_and(|t| (t - turn).abs() < 0.01), "the corner turning {turn}° is kept: {at:?}");
    }
}

/// A Smooth drag over a corner of a path cut into very many short segments keeps it, however many
/// segments twice the reach spans: an open path's 90° corner with legs of 2,000 segments 0.05 pt
/// long at the default reach, and a corner of a 200 pt square cut into 0.25 pt segments with a 40 pt
/// reach.
#[test]
fn smoothing_keeps_corners_on_a_path_of_many_short_segments() {
    let mut s = session();
    let (id, v, drag) = smooth_corner_path(&mut s, 90.0, 2000);
    smooth_pass(&mut s, &drag);
    let at = smooth_turn_at(&path(&s, id).subpaths[0], v);
    assert!(at.is_some_and(|t| (t - 90.0).abs() < 0.01), "the open path's corner is kept: {at:?}");

    let mut s = session();
    let ends = [Point::new(200.0, 200.0), Point::new(400.0, 200.0), Point::new(400.0, 400.0), Point::new(200.0, 400.0)];
    let mut anchors = vec![];
    for k in 0..4 {
        let (a, b) = (ends[k], ends[(k + 1) % 4]);
        anchors.extend((0..800).map(|j| {
            let p = a.lerp(b, f64::from(j) / 800.0);
            json!({"x": p.x, "y": p.y})
        }));
    }
    let id = smooth_test_path(&mut s, &anchors, true);
    let v = ends[1];
    let mut drag: Vec<Point> = (0..8).map(|k| v - kurbo::Vec2::new(40.0 - 5.0 * f64::from(k), 0.0)).collect();
    drag.extend((0..=8).map(|k| v + kurbo::Vec2::new(0.0, 5.0 * f64::from(k))));
    let pts: Vec<_> = drag.iter().map(|p| json!([p.x, p.y])).collect();
    s.execute("path.smoothRegion", &json!({"points": pts, "radius": 40, "fidelity": 2.5})).unwrap();
    let sp = &path(&s, id).subpaths[0];
    let at = smooth_turn_at(sp, v);
    assert!(sp.closed && at.is_some_and(|t| (t - 90.0).abs() < 0.01), "the square's corner is kept: {at:?}");
}

/// A corner at the first anchor of the stretch a drag smooths, just out of its reach, keeps its
/// place and its turn.
#[test]
fn a_corner_at_the_end_of_the_smoothed_stretch_stays() {
    let mut s = session();
    let mut anchors = vec![json!({"x": 100.0, "y": 300.0}), json!({"x": 200.0, "y": 300.0})];
    anchors.extend((1..=20).map(|k| json!({"x": if k % 2 == 1 { 201.0 } else { 200.0 }, "y": 300.0 - 5.0 * f64::from(k)})));
    let id = smooth_test_path(&mut s, &anchors, false);
    let before = path(&s, id);
    let turn = smooth_turn_at(&before.subpaths[0], Point::new(200.0, 300.0)).unwrap();
    let drag: Vec<Point> = (0..=19).map(|k| Point::new(200.0, 287.0 - 5.0 * f64::from(k))).collect();
    smooth_pass(&mut s, &drag);
    let p = path(&s, id);
    let sp = &p.subpaths[0];
    assert_ne!(p, before, "the jagged leg is smoothed");
    assert_eq!(sp.anchors[0], before.subpaths[0].anchors[0]);
    let at = smooth_turn_at(sp, Point::new(200.0, 300.0));
    assert!(at.is_some_and(|t| (t - turn).abs() < 0.01), "the corner turning {turn}° stays: {at:?}");
}

/// A Smooth drag over corners it keeps, with nothing else to smooth, changes nothing and adds no
/// undo step: an open path's corner and a square's four corners.
#[test]
fn a_smooth_drag_that_only_meets_corners_adds_no_undo_step() {
    let mut s = session();
    let (id, v, drag) = smooth_corner_path(&mut s, 90.0, 1);
    let before = path(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(smooth_pass_ids(&mut s, &drag), json!([]), "a corner at {v:?}");
    assert_eq!(path(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    let square = [(100.0, 100.0), (200.0, 100.0), (200.0, 200.0), (100.0, 200.0)].map(|(x, y)| json!({"x": x, "y": y}));
    let id = smooth_test_path(&mut s, &square, true);
    let before = path(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    let mut ring = smooth_drag_along(100.0, 100.0, 200.0);
    ring.extend((1..=20).map(|k| Point::new(200.0, 100.0 + 5.0 * f64::from(k))));
    ring.extend(smooth_drag_along(200.0, 100.0, 200.0).into_iter().rev().skip(1));
    ring.extend((1..=20).map(|k| Point::new(100.0, 200.0 - 5.0 * f64::from(k))));
    assert_eq!(smooth_pass_ids(&mut s, &ring), json!([]), "a square");
    assert_eq!(path(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// Drags of the Smooth tool again and again along the lower half of an ellipse add no anchors after
/// the first, which splits the two segments the drag's reach ends on, and leave no corner. The
/// anchors at those splits lie on the edge of the next drag's reach, where the segment beyond each
/// one is in reach at that anchor only, so the next drag leaves that segment as it is.
#[test]
fn smooth_drags_again_and_again_along_part_of_an_ellipse_add_no_anchors_or_corners() {
    let mut s = session();
    let r = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 120})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let drag: Vec<Point> =
        (0..=32).map(|i| f64::from(i) / 32.0 * std::f64::consts::PI).map(|a| Point::new(200.0 + 100.0 * a.cos(), 160.0 + 60.0 * a.sin())).collect();
    let mut first = None;
    for pass in 1..=6 {
        smooth_pass(&mut s, &drag);
        let p = path(&s, id);
        let turns = smooth_anchor_turns(&p.subpaths[0]);
        assert_eq!(turns.len(), p.anchor_count(), "pass {pass}");
        assert!(turns.iter().all(|t| *t < 1.0), "pass {pass} leaves a corner: {turns:?}");
        assert_eq!(p.anchor_count(), *first.get_or_insert(p.anchor_count()), "pass {pass}");
    }
}

#[test]
fn join_tool_joins_two_lines() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    line(&mut s, 205.0, 100.0, 300.0, 150.0);
    s.execute("select.none", &json!({})).unwrap();
    drag(&mut s, "join", &[(202.0, 90.0), (202.0, 110.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 1);
    let p = path(&s, a);
    assert_eq!(p.anchor_count(), 3);
    assert_eq!(p.subpaths[0].anchors[1].p, Point::new(202.5, 100.0));
    assert_eq!(p.subpaths[0].anchors[2].p, Point::new(300.0, 150.0));
}

/// #2899: a scrub from one open end toward the other joins them when the line passes near the
/// endpoints, not only when it crosses them.
#[test]
fn join_tool_joins_endpoints_near_the_scrub_ends() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    line(&mut s, 205.0, 100.0, 300.0, 150.0);
    s.execute("select.none", &json!({})).unwrap();
    drag(&mut s, "join", &[(198.0, 92.0), (207.0, 92.0)], Mods::default());
    assert_eq!(paths(&s).len(), 1);
    let p = path(&s, a);
    assert_eq!(p.anchor_count(), 3);
    assert_eq!(p.subpaths[0].anchors[1].p, Point::new(202.5, 100.0));
}

/// #5844: scrubbing over the ends of two crossing open paths that run past the crossing trims
/// those ends and joins the paths there with a corner, rather than drawing a segment between the
/// ends.
#[test]
fn join_tool_trims_crossing_paths_and_joins_them_at_the_crossing() {
    let mut s = session();
    let a = line(&mut s, 100.0, 300.0, 400.0, 300.0);
    let b = line(&mut s, 300.0, 100.0, 300.0, 380.0);
    s.execute("select.all", &json!({})).unwrap();
    drag(&mut s, "join", &[(380.0, 285.0), (285.0, 365.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 1, "one path is left: {ps:?}");
    let (id, p) = &ps[0];
    assert!(*id == a || *id == b);
    assert_eq!(p.subpaths.len(), 1);
    let mut got: Vec<Point> = p.subpaths[0].anchors.iter().map(|x| x.p).collect();
    if got.first() != Some(&Point::new(100.0, 300.0)) {
        got.reverse();
    }
    let near = |q: Point, r: Point| q.distance(r) < 1e-6;
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(near(got[0], Point::new(100.0, 300.0)) && near(got[1], Point::new(300.0, 300.0)) && near(got[2], Point::new(300.0, 100.0)), "{got:?}");
    assert!(!p.subpaths[0].closed);
    assert_eq!(s.doc().unwrap().selection.objects.len(), 1);
}

/// #5844: a curve with a hook past a straight line (the report's case) is trimmed at the crossing
/// and joined to the line's kept part; nothing of either overhang is left.
#[test]
fn join_tool_trims_a_curve_hooking_past_a_line() {
    let mut s = session();
    line(&mut s, 0.0, 300.0, 480.0, 300.0);
    s.execute("path.create", &json!({"anchors": [{"x": 260, "y": 0, "out": [290, 150]}, {"x": 378, "y": 368, "in": [310, 380]}]})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    drag(&mut s, "join", &[(470.0, 280.0), (420.0, 330.0), (370.0, 380.0)], Mods::default());
    let ps = paths(&s);
    assert_eq!(ps.len(), 1, "{ps:?}");
    let sp = &ps[0].1.subpaths[0];
    assert!(!sp.closed);
    // Every anchor is on the kept sides: the line left of the crossing, the curve above it.
    let joint = sp.anchors.iter().find(|x| (x.p.y - 300.0).abs() < 1e-6 && x.p.x > 100.0).expect("an anchor at the crossing");
    for x in &sp.anchors {
        assert!(x.p.y <= 300.0 + 1e-6 && x.p.x <= joint.p.x + 1e-6, "{x:?} is past the crossing at {joint:?}");
    }
    let bounds = ps[0].1.bounds().unwrap();
    assert!(bounds.y1 <= 300.0 + 1e-6 && bounds.x1 <= joint.p.x + 1e-6, "{bounds:?}");
}

#[test]
fn line_family_tools_draw_and_click_asks_dialog() {
    let mut s = session();
    drag(&mut s, "arc", &[(100.0, 100.0), (200.0, 150.0)], Mods::default());
    drag(&mut s, "spiral", &[(400.0, 300.0), (450.0, 300.0)], Mods::default());
    drag(&mut s, "rectangularGrid", &[(100.0, 300.0), (200.0, 400.0)], Mods::default());
    drag(&mut s, "polarGrid", &[(500.0, 100.0), (600.0, 200.0)], Mods::default());
    let top = s.doc().unwrap().doc.layers[0].children().unwrap().len();
    assert_eq!(top, 4);
    let b = paths(&s)[0].1.bounds().unwrap();
    assert!((b.width() - 100.0).abs() < 1e-6 && (b.height() - 50.0).abs() < 1e-6, "{b:?}");
    let ui = click(&mut s, "polarGrid", 10.0, 10.0);
    assert_eq!(ui, vec![UiRequest::Dialog("polarGrid".into(), json!({"x": 10.0, "y": 10.0}))]);
}

/// A closed `shape.arc` with Base Along Y runs from the box's bottom-left corner to its top-right
/// one and closes through the top-left corner, the X-base arc's sector mirrored top to bottom.
#[test]
fn shape_arc_closed_along_y_closes_through_the_top_left_corner() {
    let mut s = session();
    let p = json!({"x": 100, "y": 50, "lengthX": 80, "lengthY": 40, "baseAlong": "y", "slope": 100, "closed": true});
    let id = NodeId(s.execute("shape.arc", &p).unwrap()["id"].as_u64().unwrap());
    let path = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    let sp = &path.subpaths[0];
    assert!(sp.closed);
    let ends: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    assert_eq!(ends, [Point::new(100.0, 90.0), Point::new(180.0, 50.0), Point::new(100.0, 50.0)]);
    let area = sp.signed_area().abs() / (80.0 * 40.0);
    assert!((area - std::f64::consts::FRAC_PI_4).abs() < 0.01, "{area}");
}

/// A `reference` that is not a whole number from 0 to 8, a `baseAlong` other than x or y, and a
/// `slope` outside -100 to 100 are errors naming the key in both forms of `shape.arc`, null
/// included, and nothing is drawn and no undo step is added.
#[test]
fn shape_arc_rejects_an_invalid_reference_base_along_or_slope() {
    let mut s = session();
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let (before, steps) = (objects(&s), undo(&s));
    let sized = json!({"x": 100, "y": 50, "lengthX": 80, "lengthY": 40});
    let ends = json!({"x1": 0, "y1": 0, "x2": 50, "y2": 50});
    let mut cases = vec![];
    for v in [json!("4"), json!(-1), json!(4.5), json!(9), json!(9.0), json!(true), json!(null), json!([0])] {
        cases.push(("reference", "`reference` must be a whole number from 0 to 8".to_string(), v));
    }
    for v in [json!("z"), json!("yes"), json!(""), json!(1), json!(false), json!(null), json!({"axis": "y"})] {
        cases.push(("baseAlong", "`baseAlong` must be one of x, y".to_string(), v));
    }
    for (v, shown) in [(json!(150), "150"), (json!(-100.5), "-100.5")] {
        cases.push(("slope", format!("`slope` must be from -100 to 100, not {shown}"), v));
    }
    for form in [&sized, &ends] {
        for (key, want, v) in &cases {
            let mut p = form.clone();
            p[*key] = v.clone();
            let r = s.execute("shape.arc", &p);
            assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{p}: {r:?}");
            assert_eq!((objects(&s), undo(&s)), (before, steps), "{p}");
        }
    }
}

/// `shape.arc` takes each of the nine reference points (`4.0` as 4) and x or y in either case for
/// `baseAlong`; a left-out `reference` is 0 and a left-out `baseAlong` is x.
#[test]
fn shape_arc_takes_every_reference_point_and_either_base_axis() {
    let mut s = session();
    let arc = |s: &mut Session, extra: serde_json::Value| {
        let mut p = json!({"x": 100, "y": 50, "lengthX": 80, "lengthY": 40});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        let id = NodeId(s.execute("shape.arc", &p).unwrap()["id"].as_u64().unwrap());
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
    };
    let start = |path: &PathData| path.subpaths[0].anchors[0].p;
    for r in 0..=8u64 {
        let p = start(&arc(&mut s, json!({ "reference": r })));
        let (col, row) = ((r % 3) as f64, (r / 3) as f64);
        assert_eq!(p, Point::new(100.0 - 40.0 * col, 50.0 - 20.0 * row), "reference {r}");
    }
    assert_eq!(arc(&mut s, json!({"reference": 4.0})), arc(&mut s, json!({"reference": 4})));
    assert_eq!(arc(&mut s, json!({})), arc(&mut s, json!({"reference": 0, "baseAlong": "x"})));
    assert_eq!(arc(&mut s, json!({"baseAlong": "X"})), arc(&mut s, json!({"baseAlong": "x"})));
    assert_eq!(arc(&mut s, json!({"baseAlong": "Y"})), arc(&mut s, json!({"baseAlong": "y"})));
    assert_ne!(arc(&mut s, json!({"baseAlong": "y"})), arc(&mut s, json!({"baseAlong": "x"})));
    let ends = json!({"x1": 0, "y1": 0, "x2": 50, "y2": 50, "slope": -100});
    assert!(s.execute("shape.arc", &ends).is_ok());
}

/// A spiral dragged out with Alt pressed part way gets four more segments per wind as its outer end
/// moves out. Ctrl/Cmd pressed part way fits the decay so the inner end keeps its distance from the
/// center. The Spiral tool keeps both values for the next spiral.
#[test]
fn spiral_drags_with_alt_and_ctrl_change_its_segments_and_decay() {
    let mut s = session();
    let v = view();
    let spiral = |s: &mut Session, m: Mods, to: (f64, f64)| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 100.0).with_mods(m), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(m), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(m), v).unwrap();
        let sp = paths(s).last().unwrap().1.subpaths[0].clone();
        (sp.anchors.len(), sp.anchors.last().unwrap().p)
    };
    s.select_tool("spiral", v).unwrap();
    let undo = undo_steps(&s);
    // Alt from a radius of 100 to 200: preserving the inner end adds three full winds.
    let (anchors, outer) = spiral(&mut s, Mods { alt: true, ..Mods::default() }, (300.0, 100.0));
    assert_eq!(anchors, 23);
    assert!(near(outer, Point::new(300.0, 100.0)), "{outer:?}");
    assert_eq!(s.tool_options()["segments"], json!(22));
    // Ctrl/Cmd from 100 to 50: the decay rises from 80 % to 80 × 2^(4/22) %.
    let (anchors, outer) = spiral(&mut s, Mods { cmd: true, ..Mods::default() }, (150.0, 100.0));
    assert_eq!(anchors, 23);
    assert!(near(outer, Point::new(150.0, 100.0)), "{outer:?}");
    let decay = s.tool_options()["decay"].as_f64().unwrap();
    assert!((decay - 80.0 * 2f64.powf(4.0 / 22.0)).abs() < 1e-9, "{decay}");
    assert_eq!(undo_steps(&s) - undo, 2, "one undo step a spiral");
}

/// The children of the grid a `shape.rectangularGrid` / `shape.polarGrid` call made, bottom first.
fn grid(s: &mut Session, cmd: &str, p: serde_json::Value) -> Vec<std::sync::Arc<vectorcraft_doc::Node>> {
    let id = NodeId(s.execute(cmd, &p).unwrap()["id"].as_u64().unwrap());
    s.doc().unwrap().doc.node(id).unwrap().children().unwrap().to_vec()
}

/// `base` with the keys of `extra` added.
fn with(base: &serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    let mut p = base.clone();
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    p
}

fn is_filled(n: &vectorcraft_doc::Node) -> bool {
    n.appearance.fill().is_some_and(|f| f.paint != vectorcraft_color::Paint::None)
}

/// #1377: the Rectangular Grid options. By default the frame is one rectangle under evenly spaced
/// dividers and nothing is filled; `frame: false` draws its four sides instead, `fill` paints the
/// current fill and the skews crowd the dividers to the top / right (positive) or bottom / left.
#[test]
fn rectangular_grid_options_frame_fill_and_skew() {
    const CMD: &str = "shape.rectangularGrid";
    let mut s = session();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let base = json!({"x": 0, "y": 0, "width": 100, "height": 100, "rows": 3, "columns": 3});
    // The y of the three horizontal dividers and the x of the three vertical ones (the last six children).
    let dividers = |g: &[std::sync::Arc<vectorcraft_doc::Node>]| {
        let starts: Vec<Point> = g[g.len() - 6..].iter().map(|n| n.path_data().unwrap().subpaths[0].anchors[0].p).collect();
        starts[..3].iter().map(|p| p.y).chain(starts[3..].iter().map(|p| p.x)).collect::<Vec<_>>()
    };
    let plain = grid(&mut s, CMD, base.clone());
    assert_eq!(plain.len(), 7);
    assert!(plain[0].path_data().unwrap().is_closed(), "the frame lies under the dividers");
    assert!(plain.iter().all(|n| !is_filled(n) && n.appearance.stroke().is_some()));
    assert_eq!(dividers(&plain), [25.0, 50.0, 75.0, 25.0, 50.0, 75.0]);
    // No frame: its four sides are lines of their own.
    let sides = grid(&mut s, CMD, with(&base, json!({"frame": false})));
    assert_eq!(sides.len(), 10);
    assert!(sides.iter().all(|n| !n.path_data().unwrap().is_closed() && n.path_data().unwrap().anchor_count() == 2));
    assert_eq!(dividers(&sides), dividers(&plain));
    let filled = grid(&mut s, CMD, with(&base, json!({"fill": true})));
    assert!(filled.iter().all(|n| is_filled(n)), "Fill Grid paints the current fill");
    assert_eq!(filled[0].appearance.fill().unwrap().paint, s.paint.fill);
    // Positive skew crowds dividers toward the top and right. Negative skew crowds them toward the bottom and left.
    let top_right = dividers(&grid(&mut s, CMD, with(&base, json!({"rowSkew": 100, "columnSkew": 100}))));
    for (got, want) in top_right.iter().zip([6.25, 25.0, 56.25, 43.75, 75.0, 93.75]) {
        assert!((got - want).abs() < 1e-9, "{top_right:?}");
    }
    let bottom_left = dividers(&grid(&mut s, CMD, with(&base, json!({"rowSkew": -100, "columnSkew": -100}))));
    assert!(bottom_left[1] > 50.0 && bottom_left[4] < 50.0, "{bottom_left:?}");
    let most = dividers(&grid(&mut s, CMD, with(&base, json!({"rowSkew": 500, "columnSkew": -500}))));
    let past = with(&base, json!({"rowSkew": 1e300, "columnSkew": -1e300}));
    let error = s.execute(CMD, &past).unwrap_err().to_string();
    assert!(error.contains("`rowSkew` must be"), "{error}");
    let id = NodeId(s.replay(CMD, &past).unwrap()["id"].as_u64().unwrap());
    let replayed = s.doc().unwrap().doc.node(id).unwrap().children().unwrap();
    assert_eq!(most, dividers(replayed));
    assert_eq!(most.len(), 6, "{most:?}");
    assert!(most.iter().all(|v| *v > 0.0 && *v < 100.0), "{most:?}");
}

/// F, V, X and C pressed while a grid is dragged out change its divider skews by 10 each: the
/// grid drawn on release is the one `shape.rectangularGrid` / `shape.polarGrid` draws with those
/// skews, and they stay as the tool's options.
#[test]
fn grid_drag_keys_skew_the_grid_drawn() {
    let v = view();
    for (tool, keys, skews) in [
        ("rectangularGrid", "vvvfcc", json!({"rows": 5, "columns": 5, "rowSkew": 20.0, "columnSkew": 20.0})),
        ("polarGrid", "fffxvc", json!({"concentric": 5, "radial": 5, "radialSkew": -20.0, "concentricSkew": 0.0})),
    ] {
        let mut s = session();
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0), v).unwrap();
        for c in keys.chars() {
            assert!(s.tool_claims_key(ToolKey::Letter(c), v), "{tool}: {c}");
            s.tool_key(ToolKey::Letter(c), Mods::default(), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0), v).unwrap();
        let drawn = s.doc().unwrap().doc.layers[0].children().unwrap().last().unwrap().children().unwrap().to_vec();
        let want = grid(&mut s, &format!("shape.{tool}"), with(&json!({"x": 100, "y": 100, "width": 100, "height": 100}), skews.clone()));
        let geometry = |g: &[std::sync::Arc<vectorcraft_doc::Node>]| g.iter().map(|n| format!("{:?}", n.geometric_bounds())).collect::<Vec<_>>();
        assert_eq!(geometry(&drawn), geometry(&want), "{tool}");
        let o = s.tool_options();
        for (k, value) in skews.as_object().unwrap() {
            assert_eq!(&o[k], value, "{tool}: {k}");
        }
    }
}

/// #1377: the Polar Grid options. The ellipses lie under the radial dividers, largest first;
/// `compound` pairs them into compound-path rings, `fill` paints the current fill and the skews
/// crowd the ellipses outward and the radial dividers clockwise of the top one (positive).
#[test]
fn polar_grid_options_compound_fill_and_skew() {
    const CMD: &str = "shape.polarGrid";
    let mut s = session();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let base = json!({"x": 0, "y": 0, "width": 100, "height": 100, "concentric": 3, "radial": 4});
    let width = |n: &vectorcraft_doc::Node| n.geometric_bounds().unwrap().width();
    let tips =
        |g: &[std::sync::Arc<vectorcraft_doc::Node>]| g[4..].iter().map(|n| n.path_data().unwrap().subpaths[0].anchors[1].p).collect::<Vec<_>>();
    let plain = grid(&mut s, CMD, base.clone());
    assert_eq!(plain.len(), 8);
    assert_eq!(plain[..4].iter().map(|n| width(n).round()).collect::<Vec<_>>(), [100.0, 75.0, 50.0, 25.0], "largest at the bottom");
    assert!(plain[..4].iter().all(|n| n.path_data().unwrap().is_closed()) && plain[4..].iter().all(|n| !n.path_data().unwrap().is_closed()));
    assert!(plain.iter().all(|n| !is_filled(n)));
    assert!(grid(&mut s, CMD, with(&base, json!({"fill": true}))).iter().all(|n| is_filled(n)));
    // Compound: 4 ellipses make 2 rings, each a compound path of an outside and a hole running
    // against it that carries the grid's paint itself; with 5, the innermost ellipse stays a path.
    let rings = grid(&mut s, CMD, with(&base, json!({"compound": true, "fill": true})));
    assert_eq!(rings.len(), 6);
    for (ring, sizes) in rings[..2].iter().zip([[100.0, 75.0], [50.0, 25.0]]) {
        let NodeKind::Compound { children, rule } = &ring.kind else { panic!("{:?}", ring.kind) };
        assert_eq!(*rule, FillRule::NonZero);
        assert_eq!(children.iter().map(|n| width(n).round()).collect::<Vec<_>>(), sizes);
        let areas: Vec<f64> = children.iter().map(|n| n.path_data().unwrap().subpaths[0].signed_area()).collect();
        assert!(areas[0] * areas[1] < 0.0, "the hole runs against the outside: {areas:?}");
        assert!(is_filled(ring) && ring.appearance.stroke().is_some());
    }
    let five = grid(&mut s, CMD, with(&base, json!({"compound": true, "concentric": 4, "radial": 0})));
    assert_eq!(five.iter().map(|n| matches!(n.kind, NodeKind::Compound { .. })).collect::<Vec<_>>(), [true, true, false]);
    // Skew.
    let out = grid(&mut s, CMD, with(&base, json!({"concentricSkew": 100, "radialSkew": 500})));
    for (n, want) in out[..4].iter().zip([100.0, 93.75, 75.0, 43.75]) {
        assert!((width(n) - want).abs() < 1e-6, "{}", width(n));
    }
    assert!(tips(&out)[0].distance(Point::new(50.0, 0.0)) < 1e-9, "the top divider stays");
    assert!(tips(&out)[1..].iter().all(|t| t.x > 50.0), "clockwise of the top: {:?}", tips(&out));
    let inward = grid(&mut s, CMD, with(&base, json!({"concentricSkew": -100, "radialSkew": -500})));
    assert!((width(&inward[1]) - 56.25).abs() < 1e-6);
    assert!(tips(&inward)[1..].iter().all(|t| t.x < 50.0), "counterclockwise of the top: {:?}", tips(&inward));
}

/// A divider count written as a whole float (`3.0`) is the same as `3`.
#[test]
fn grid_divider_counts_accept_whole_floats() {
    let mut s = session();
    let size = json!({"x": 0, "y": 0, "width": 100, "height": 100});
    let float = grid(&mut s, "shape.rectangularGrid", with(&size, json!({"rows": 3.0, "columns": 3.0})));
    let int = grid(&mut s, "shape.rectangularGrid", with(&size, json!({"rows": 3, "columns": 3})));
    assert_eq!(float.len(), int.len());
    assert_eq!(float.len(), 7);
    let float = grid(&mut s, "shape.polarGrid", with(&size, json!({"concentric": 2.0, "radial": 3.0})));
    let int = grid(&mut s, "shape.polarGrid", with(&size, json!({"concentric": 2, "radial": 3})));
    assert_eq!(float.len(), int.len());
}

/// A divider count that is not a whole number of 0 or more (a fraction, a negative) is an error
/// naming the key, and no grid is made; so is a null. A left-out count is 5.
#[test]
fn grid_divider_counts_reject_fractions_and_negatives() {
    let mut s = session();
    let size = json!({"x": 0, "y": 0, "width": 100, "height": 100});
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    for (cmd, key, value, shown) in [
        ("shape.rectangularGrid", "rows", json!(2.5), "2.5"),
        ("shape.rectangularGrid", "columns", json!(-1), "-1"),
        ("shape.polarGrid", "concentric", json!(0.5), "0.5"),
        ("shape.polarGrid", "radial", json!(-3.0), "-3"),
    ] {
        let r = s.execute(cmd, &with(&size, json!({ key: value })));
        let want = format!("`{key}` must be a whole number of at least 0, not {shown}");
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {key}={value}: {r:?}");
        assert_eq!(undo(&s), before, "{cmd} {key}={value}");
    }
    assert!(s.execute("shape.rectangularGrid", &with(&size, json!({"rows": null}))).is_err());
    assert_eq!(undo(&s), before, "a null count makes no grid");
    let omitted = grid(&mut s, "shape.rectangularGrid", size.clone());
    assert_eq!(omitted.len(), 11);
}

/// The grid options are checked: a divider count or a skew is a number and a switch true or false,
/// or the command fails without an undo step.
#[test]
fn grid_commands_reject_options_of_the_wrong_type() {
    let mut s = session();
    let size = json!({"x": 0, "y": 0, "width": 10, "height": 10});
    for (cmd, key, value) in [
        ("shape.rectangularGrid", "rows", json!("3")),
        ("shape.rectangularGrid", "columns", json!([4])),
        ("shape.polarGrid", "concentric", json!(true)),
        ("shape.polarGrid", "radial", json!("6")),
        ("shape.rectangularGrid", "rowSkew", json!("50")),
        ("shape.rectangularGrid", "columnSkew", json!(true)),
        ("shape.rectangularGrid", "frame", json!(1)),
        ("shape.rectangularGrid", "fill", json!("yes")),
        ("shape.polarGrid", "concentricSkew", json!([1])),
        ("shape.polarGrid", "radialSkew", json!({})),
        ("shape.polarGrid", "compound", json!(0)),
        ("shape.polarGrid", "fill", json!("true")),
    ] {
        let before = s.doc().unwrap().history.undo.len();
        let p = with(&size, json!({key: value}));
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
        assert_eq!(s.doc().unwrap().history.undo.len(), before, "{cmd} left an undo step");
        assert!(s.execute(cmd, &with(&size, json!({key: null}))).is_err(), "{cmd}: a null {key} is refused");
        assert!(s.execute(cmd, &size).is_ok(), "{cmd}: left out, {key} takes its default");
    }
}

#[test]
fn draw2_commands_reject_bad_params() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    for (cmd, p) in [
        ("path.freehand", json!({})),
        ("path.freehand", json!({"points": [[1, 2]]})),
        ("path.curvature", json!({"points": []})),
        ("path.removeAnchor", json!({"id": id.0, "anchor": 99})),
        ("path.removeAnchors", json!({})),
        ("path.convertAnchor", json!({"id": 9999, "anchor": 0, "to": "corner"})),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 42})),
        ("path.split", json!({"id": id.0})),
        ("path.split", json!({"id": id.0, "segment": 0, "t": "x"})),
        ("path.knife", json!({"points": [[0, 0]]})),
        ("path.eraseRegion", json!({"points": [[0, 0]], "size": -1})),
        ("path.blob", json!({"points": "nope"})),
        ("path.joinScrub", json!({"points": []})),
    ] {
        let before = s.doc().unwrap().history.undo.len();
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
        assert_eq!(s.doc().unwrap().history.undo.len(), before, "{cmd} left an undo step");
    }
}

/// The Pencil refuses a `fidelity` or a redraw `within` given as text or as another value that is
/// not a number, null included, and draws or redraws nothing.
#[test]
fn pencil_refuses_a_fidelity_or_within_given_as_text() {
    let mut s = session();
    let id = line(&mut s, 100.0, 100.0, 300.0, 100.0);
    let stroke = json!({"points": [[100, 100], [150, 140], [200, 140], [250, 100]]});
    refuses_a_number_given_as_text(&mut s, "path.freehand", &stroke, "fidelity");
    refuses_with(&mut s, "path.freehand", &with(&stroke, json!({"fidelity": null})), "`fidelity` must be a number, not null");
    for v in [json!("12"), json!([12]), json!(false)] {
        let p = with(&stroke, json!({"redraw": {"id": id.0, "within": v}}));
        refuses_with(&mut s, "path.freehand", &p, &format!("`within` must be a number, not {v}"));
    }
    let before = path(&s, id);
    s.execute("path.freehand", &with(&stroke, json!({"redraw": {"id": id.0}}))).unwrap();
    assert!(path(&s, id) != before, "the stroke redraws the line within 12 pt");
}

/// The drawing tools' commands refuse a point whose x or y is not a number, such as "10" or a point
/// written as text, and a pen pressure, tilt or rotation given as text or another value that is not
/// a number, instead of leaving the point out or drawing it at full pressure; the document stays as
/// it was.
#[test]
fn drawing_commands_refuse_a_point_or_pressure_given_as_text() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let good = [json!([90, 150]), json!([150, 150]), json!([210, 150])];
    let cmds = ["path.freehand", "path.knife", "path.eraseRegion", "path.eraseSegments", "path.smoothRegion", "path.joinScrub", "path.blob"];
    for cmd in cmds.into_iter().chain(["path.curvature"]) {
        for bad in [json!(["150", 150]), json!({"x": 150, "y": "150"}), json!("150, 150"), json!([150]), json!(null)] {
            let points: Vec<_> = good.iter().cloned().chain([bad]).collect();
            refuses_with(&mut s, cmd, &json!({"points": points}), "x and y must both be numbers");
        }
    }
    for cmd in cmds {
        for bad in [json!([150, 150, "0.5"]), json!({"x": 150, "y": 150, "pressure": "0.5"})] {
            let points: Vec<_> = good.iter().cloned().chain([bad]).collect();
            refuses_with(&mut s, cmd, &json!({"points": points}), "`pressure` must be a number, not \"0.5\"");
        }
        // The pen's tilt and rotation the same way.
        for (bad, want) in [
            (json!([150, 150, 0.5, "30", 0]), "`tiltX` must be a number, not \"30\""),
            (json!([150, 150, null, 0, true]), "`tiltY` must be a number, not true"),
            (json!({"x": 150, "y": 150, "rotation": [90]}), "`rotation` must be a number, not [90]"),
        ] {
            let points: Vec<_> = good.iter().cloned().chain([bad]).collect();
            refuses_with(&mut s, cmd, &json!({"points": points}), want);
        }
    }
    let pressed = json!({"points": [[100, 400], [150, 420, null], {"x": 200, "y": 400, "pressure": 0.5}], "keepSelected": false});
    s.execute("path.freehand", &pressed).unwrap();
    let posed = json!({"points": [[100, 500, 0.5, 30, null, null], [150, 520, null, null, -20], {"x": 200, "y": 500, "rotation": 45}], "keepSelected": false});
    s.execute("path.freehand", &posed).unwrap();
    let sized = json!({"points": [[100, 700, 0.25, 30, 0, null], [150, 700, 0.75, null, null, 45], [200, 700, 1.0, 0, 0, 90]], "size": 10, "sizeMode": "pressure", "sizeVariation": 8});
    s.execute("path.blob", &sized).unwrap();
    s.execute("path.eraseRegion", &sized).unwrap();
}

/// The drawing tools' commands refuse a pen pressure outside 0 to 1, a tiltX or tiltY outside -90
/// to 90, a rotation outside 0 to 360 and a stylus wheel outside 0 to 1, naming the key, and a
/// point array of more than seven numbers, naming the point; the document, the selection and the
/// undo history stay as they were.
/// The ends of each range, null, one tilt axis alone and a mouse point `[x, y]` still draw.
#[test]
fn pen_values_outside_their_ranges_are_refused() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let good = [json!([90, 150]), json!([150, 150]), json!([210, 150])];
    let cmds = [
        "path.freehand",
        "brush.freehand",
        "path.knife",
        "path.eraseRegion",
        "path.eraseSegments",
        "path.smoothRegion",
        "path.joinScrub",
        "path.blob",
    ];
    let pressure = "`pressure` must be from 0 to 1";
    let tilt_x = "`tiltX` must be from -90 to 90";
    let tilt_y = "`tiltY` must be from -90 to 90";
    let rotation = "`rotation` must be from 0 to 360";
    let wheel = "`wheel` must be from 0 to 1";
    let entries = "`points[3]` must be an array of at most 7 entries";
    for cmd in cmds {
        for (bad, want) in [
            (json!([150, 150, -0.01]), pressure),
            (json!([150, 150, 1.5]), pressure),
            (json!({"x": 150, "y": 150, "pressure": 1e300}), pressure),
            (json!([150, 150, 0.5, -90.5]), tilt_x),
            (json!([150, 150, 0.5, 91, 0]), tilt_x),
            (json!({"x": 150, "y": 150, "tiltX": -1e300}), tilt_x),
            (json!([150, 150, null, 0, -1e300]), tilt_y),
            (json!({"x": 150, "y": 150, "tiltY": 90.01}), tilt_y),
            (json!([150, 150, null, null, null, -1]), rotation),
            (json!({"x": 150, "y": 150, "rotation": 360.5}), rotation),
            (json!([150, 150, null, null, null, 720]), rotation),
            (json!([150, 150, null, null, null, null, -0.01]), wheel),
            (json!([150, 150, 0.5, 0, 0, 0, 1.5]), wheel),
            (json!({"x": 150, "y": 150, "wheel": 1e300}), wheel),
            (json!([150, 150, 0.5, 0, 0, 0, 1, 0]), entries),
            (json!([150, 150, null, null, null, null, null, null]), entries),
        ] {
            let points: Vec<_> = good.iter().cloned().chain([bad]).collect();
            let sel = s.doc().unwrap().selection.clone();
            refuses_with(&mut s, cmd, &json!({"points": points}), want);
            assert_eq!(s.doc().unwrap().selection, sel, "{cmd} {points:?} changed the selection");
        }
    }
    for (row, cmd) in ["path.freehand", "brush.freehand", "path.blob", "path.eraseRegion"].into_iter().enumerate() {
        let y = 300.0 + 50.0 * row as f64;
        let points = json!([
            [100, y, 0, -90, 90, 0, 0],
            [150, y, 1, 90, -90, 360, 1],
            [200, y, 0.5, null, 30],
            {"x": 250, "y": y, "tiltX": -45, "pressure": null},
            [300, y],
            {"x": 350, "y": y, "rotation": 359.99},
        ]);
        s.execute(cmd, &json!({"points": points})).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        let mouse = json!([[100, y + 20.0], [200, y + 20.0], [300, y + 25.0]]);
        s.execute(cmd, &json!({"points": mouse})).unwrap_or_else(|e| panic!("{cmd} with mouse points: {e}"));
    }
}

/// `path.blob` and `path.eraseRegion` refuse a `size` outside 0.1 to 1000 pt and a `sizeVariation`
/// outside 0 to 1000 pt, in every `sizeMode` each takes and with it left out, and a `sizeVariation`
/// that is not a number with Fixed too; nothing changes. The ends of each range and a size left out
/// still draw.
#[test]
fn blob_and_eraser_size_and_variation_outside_their_ranges_are_refused() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let stroke = json!({"points": [[90, 150, 0.2, 30, 0, 45], [150, 150, 0.6, 0, 30, 90], [210, 150, 1, -30, 0, 180]]});
    let size = "`size` must be from 0.1 to 1000";
    let variation = "`sizeVariation` must be from 0 to 1000";
    let mode_params = |mode: &serde_json::Value, variation: serde_json::Value| {
        let mut params = json!({"sizeVariation": variation});
        if !mode.is_null() {
            params["sizeMode"] = mode.clone();
        }
        params
    };
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let named = "\"fixed\", \"random\", \"pressure\", \"tilt\", \"bearing\", \"rotation\" or \"stylusWheel\"";
    for cmd in ["path.blob", "path.eraseRegion"] {
        for key in ["angleMode", "roundnessMode", "sizeMode"] {
            refuses_with(&mut s, cmd, &with(&stroke, json!({key: null})), &format!("{key} is one of {named}, not null"));
        }
    }
    assert!(s.doc().unwrap().doc == before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // Null stands for a mode left out.
    let modes = [None, Some("fixed"), Some("random"), Some("pressure"), Some("tilt"), Some("bearing"), Some("rotation"), Some("stylusWheel")]
        .map(|mode| json!(mode));
    for cmd in ["path.blob", "path.eraseRegion"] {
        for x in [json!(0.09), json!(0), json!(-1), json!(1000.5), json!(1e300)] {
            let sel = s.doc().unwrap().selection.clone();
            refuses_with(&mut s, cmd, &with(&stroke, json!({"size": x})), size);
            assert_eq!(s.doc().unwrap().selection, sel, "{cmd} size {x} changed the selection");
        }
        for mode in &modes {
            for x in [json!(-0.5), json!(1000.01), json!(1e300)] {
                let sel = s.doc().unwrap().selection.clone();
                refuses_with(&mut s, cmd, &with(&stroke, mode_params(mode, json!(x))), variation);
                assert_eq!(s.doc().unwrap().selection, sel, "{cmd} {mode} sizeVariation {x} changed the selection");
            }
            let text = mode_params(mode, json!("8"));
            refuses_with(&mut s, cmd, &with(&stroke, text), "`sizeVariation` must be a number, not \"8\"");
        }
    }
    for (row, cmd) in ["path.blob", "path.eraseRegion"].into_iter().enumerate() {
        let y = 300.0 + 100.0 * row as f64;
        let at = |p: serde_json::Value| with(&json!({"points": [[100, y, 0.2, 30, 0, 0], [200, y, 0.6, 0, 30, 90], [300, y, 1, -30, 0, 360]]}), p);
        for extra in [json!({"size": 0.1}), json!({"size": 1000}), json!({})] {
            s.execute(cmd, &at(extra.clone())).unwrap_or_else(|e| panic!("{cmd} {extra}: {e}"));
        }
        for mode in &modes {
            for x in [0, 1000] {
                let extra = mode_params(mode, json!(x));
                s.execute(cmd, &at(extra.clone())).unwrap_or_else(|e| panic!("{cmd} {extra}: {e}"));
            }
        }
    }
}

/// `path.eraseSegments` refuses a `width` outside 0.001 to 1000 pt, and nothing changes. The ends of
/// the range and a width left out still erase.
#[test]
fn path_eraser_width_outside_its_range_is_refused() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let drag = json!({"points": [[150, 90], [150, 110]]});
    for x in [json!(0), json!(-1), json!(0.0009), json!(1e-300), json!(1000.01), json!(1e300)] {
        let sel = s.doc().unwrap().selection.clone();
        refuses_with(&mut s, "path.eraseSegments", &with(&drag, json!({"width": x})), "`width` must be from 0.001 to 1000");
        assert_eq!(s.doc().unwrap().selection, sel, "width {x} changed the selection");
    }
    for x in [json!(0.001), json!(1000), json!(null)] {
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_steps(&s);
        // `null` here stands for the width left out.
        let p = if x.is_null() { drag.clone() } else { with(&drag, json!({"width": x})) };
        s.execute("path.eraseSegments", &p).unwrap_or_else(|e| panic!("width {x}: {e}"));
        assert!(s.doc().unwrap().doc != before, "width {x} erased nothing");
        assert_eq!(undo_steps(&s), undo + 1, "width {x}");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    }
}

/// `path.smoothRegion` refuses a `radius` outside 0.001 to 1000 pt and a `fidelity` outside the
/// Smooth tool's tolerance range, and `path.joinScrub` a `tolerance` outside 0.001 to 1000 pt: the
/// document, the selection and the undo history do not change. The ends of each range are taken,
/// and a key left out takes its default, which smooths or joins in one undo step.
#[test]
fn smooth_and_join_refuse_a_reach_or_fidelity_outside_its_range() {
    let mut s = session();
    let anchors: Vec<_> = (0..=40).map(|i| json!({"x": 100.0 + i as f64 * 5.0, "y": if i % 2 == 0 { 200.0 } else { 203.0 }})).collect();
    let r = s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let drag = json!({"points": [[90, 200], [200, 200], [310, 200]]});
    let (lo, hi) = (vectorcraft_tools::draw2::SMOOTH_MIN_TOLERANCE, vectorcraft_tools::draw2::SMOOTH_MAX_TOLERANCE);
    let reaches = [json!(0), json!(-1), json!(0.0009), json!(1e-300), json!(1000.01), json!(1e300)];
    let fidelities = [json!(0), json!(-1), json!(lo / 2.0), json!(hi * 1.01), json!(1e300)];
    let refused = reaches
        .iter()
        .map(|x| ("radius", x, "`radius` must be from 0.001 to 1000".to_string()))
        .chain(fidelities.iter().map(|x| ("fidelity", x, format!("`fidelity` must be from {lo} to {hi} pt"))));
    for (key, x, want) in refused {
        let sel = s.doc().unwrap().selection.clone();
        refuses_with(&mut s, "path.smoothRegion", &with(&drag, json!({ key: x })), &want);
        assert_eq!(s.doc().unwrap().selection, sel, "{key} {x} changed the selection");
    }
    for extra in [json!({"radius": 0.001}), json!({"radius": 1000}), json!({"fidelity": lo}), json!({"fidelity": hi})] {
        let undo = undo_steps(&s);
        s.execute("path.smoothRegion", &with(&drag, extra.clone())).unwrap_or_else(|e| panic!("{extra}: {e}"));
        while undo_steps(&s) > undo {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    }
    let before = path(&s, id);
    let undo = undo_steps(&s);
    s.execute("path.smoothRegion", &drag).unwrap();
    assert!(path(&s, id) != before, "the default radius and fidelity smoothed nothing");
    assert_eq!(undo_steps(&s), undo + 1);

    let mut s = session();
    line(&mut s, 100.0, 100.0, 200.0, 100.0);
    line(&mut s, 205.0, 100.0, 300.0, 150.0);
    s.execute("select.none", &json!({})).unwrap();
    let scrub = json!({"points": [[202, 90], [202, 110]]});
    for x in &reaches {
        refuses_with(&mut s, "path.joinScrub", &with(&scrub, json!({"tolerance": x})), "`tolerance` must be from 0.001 to 1000");
        assert_eq!(paths(&s).len(), 2, "tolerance {x}");
    }
    s.execute("path.joinScrub", &with(&scrub, json!({"tolerance": 0.001}))).unwrap();
    assert_eq!(paths(&s).len(), 2, "0.001 pt reaches neither end");
    let undo = undo_steps(&s);
    s.execute("path.joinScrub", &with(&scrub, json!({"tolerance": 1000}))).unwrap();
    while undo_steps(&s) > undo {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("select.none", &json!({})).unwrap();
    s.execute("path.joinScrub", &scrub).unwrap();
    assert_eq!(paths(&s).len(), 1, "the default tolerance joined nothing");
    assert_eq!(undo_steps(&s), undo + 1);
}

/// The Eraser, Path Eraser, Smooth, Join and Blob Brush commands refuse a size, angle, roundness,
/// width, radius, fidelity, smoothness or tolerance given as text or as another value that is not a number, and change
/// nothing; so does a null. A key left out takes its default.
#[test]
fn drawing_commands_refuse_a_size_given_as_text() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let stroke = json!({"points": [[90, 150], [150, 150], [210, 150]]});
    for (cmd, key) in [
        ("path.eraseRegion", "size"),
        ("path.eraseRegion", "angle"),
        ("path.eraseRegion", "roundness"),
        ("path.eraseSegments", "width"),
        ("path.smoothRegion", "radius"),
        ("path.smoothRegion", "fidelity"),
        ("path.smoothRegion", "smoothness"),
        ("path.joinScrub", "tolerance"),
        ("path.blob", "size"),
        ("path.blob", "fidelity"),
    ] {
        refuses_a_number_given_as_text(&mut s, cmd, &stroke, key);
    }
    refuses_with(&mut s, "path.eraseRegion", &with(&stroke, json!({"size": null})), "`size` must be a number, not null");
    let erased = s.execute("path.eraseRegion", &stroke).unwrap();
    assert_eq!(erased["ids"].as_array().map(Vec::len), Some(2), "the default 10 pt Eraser cuts the square in two: {erased}");
}

/// A path of two open subpaths, each of three anchors from x 100 to x 300 with a middle anchor that
/// has two handles: subpath 0 at y 100, subpath 1 at y 300.
fn two_subpaths(s: &mut Session) -> NodeId {
    let id = curve(s);
    let sub = |y: f64| {
        let anchors = json!([
            {"x": 100, "y": y, "out": [130, y - 30.0]},
            {"x": 200, "y": y, "in": [170, y - 30.0], "out": [230, y - 30.0]},
            {"x": 300, "y": y, "in": [270, y - 30.0]},
        ]);
        json!({"anchors": anchors, "closed": false})
    };
    s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": [sub(100.0), sub(300.0)]})).unwrap();
    id
}

/// Runs `cmd` with `p` and `key` set to each of 1.5, -1 and "1": each call fails with an error that
/// names `key`, and the document and the undo history stay as they were.
fn refuses_an_index_that_is_not_whole(s: &mut Session, cmd: &str, p: &serde_json::Value, key: &str) {
    for v in [json!(1.5), json!(-1), json!("1")] {
        let mut p = p.clone();
        p[key] = v;
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_steps(s);
        let Err(e) = s.execute(cmd, &p) else { panic!("{cmd} {p} succeeded") };
        assert!(e.to_string().contains(&format!("`{key}`")), "{cmd} {p}: {e}");
        assert!(s.doc().unwrap().doc == before, "{cmd} {p} changed the document");
        assert_eq!(undo_steps(s), undo, "{cmd} {p} left an undo step");
    }
}

/// Runs `cmd` with `p` and `key` set to each of "10", [10] and true: each call fails with
/// "`key` must be a number, not <value>", and the document and the undo history stay as they were.
fn refuses_a_number_given_as_text(s: &mut Session, cmd: &str, p: &serde_json::Value, key: &str) {
    for v in [json!("10"), json!([10]), json!(true)] {
        let mut p = p.clone();
        p[key] = v.clone();
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_steps(s);
        let r = s.execute(cmd, &p);
        let want = format!("`{key}` must be a number, not {v}");
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
        assert!(s.doc().unwrap().doc == before, "{cmd} {p} changed the document");
        assert_eq!(undo_steps(s), undo, "{cmd} {p} left an undo step");
    }
}

/// Runs `cmd` with `p`: the call fails with `want`, and the document and the undo history stay as
/// they were.
fn refuses_with(s: &mut Session, cmd: &str, p: &serde_json::Value, want: &str) {
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_steps(s);
    let r = s.execute(cmd, p);
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{cmd} {p}: {r:?}");
    assert!(s.doc().unwrap().doc == before, "{cmd} {p} changed the document");
    assert_eq!(undo_steps(s), undo, "{cmd} {p} left an undo step");
}

/// Runs `cmd` with `p` on path `id` (made by [`two_subpaths`]) with `subpath: 1` and without
/// `subpath`, undoing each: the first changes subpath 1 alone, and the other changes subpath 0
/// alone. `subpath: null` is refused and changes nothing.
fn edits_the_subpath_given(s: &mut Session, cmd: &str, p: &serde_json::Value, id: NodeId) {
    let before = path(s, id).subpaths;
    assert!(s.execute(cmd, &with(p, json!({"subpath": null}))).is_err(), "{cmd}: a null subpath");
    assert_eq!(path(s, id).subpaths, before, "{cmd}: a null subpath changes nothing");
    for (si, p) in [(1, with(p, json!({"subpath": 1}))), (0, p.clone())] {
        s.execute(cmd, &p).unwrap();
        let after = path(s, id).subpaths;
        assert_eq!(after.len(), 2, "{cmd} {p}");
        assert!(after[si] != before[si] && after[1 - si] == before[1 - si], "{cmd} {p}: {after:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(s, id).subpaths, before, "{cmd} {p}: undo");
    }
}

#[test]
fn curvature_edit_refuses_a_subpath_that_is_not_a_whole_number() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "op": "move", "anchor": 1, "x": 200, "y": 150});
    refuses_an_index_that_is_not_whole(&mut s, "path.curvatureEdit", &p, "subpath");
    edits_the_subpath_given(&mut s, "path.curvatureEdit", &p, id);
}

#[test]
fn remove_anchor_refuses_a_subpath_that_is_not_a_whole_number() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "anchor": 1});
    refuses_an_index_that_is_not_whole(&mut s, "path.removeAnchor", &p, "subpath");
    edits_the_subpath_given(&mut s, "path.removeAnchor", &p, id);
}

#[test]
fn convert_anchor_refuses_a_subpath_that_is_not_a_whole_number() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "anchor": 1, "to": "corner"});
    refuses_an_index_that_is_not_whole(&mut s, "path.convertAnchor", &p, "subpath");
    edits_the_subpath_given(&mut s, "path.convertAnchor", &p, id);
}

#[test]
fn reshape_segment_refuses_a_subpath_that_is_not_a_whole_number() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "segment": 0, "t": 0.5, "dx": 0, "dy": 20});
    refuses_an_index_that_is_not_whole(&mut s, "path.reshapeSegment", &p, "subpath");
    edits_the_subpath_given(&mut s, "path.reshapeSegment", &p, id);
}

#[test]
fn split_refuses_a_subpath_anchor_or_segment_that_is_not_a_whole_number() {
    // A bad `anchor` beside a good `segment` is refused, and so is a bad `segment` beside a good
    // `anchor`.
    let mut s = session();
    let id = two_subpaths(&mut s);
    let at_anchor = json!({"id": id.0, "anchor": 1});
    let at_segment = json!({"id": id.0, "segment": 0, "t": 0.5});
    refuses_an_index_that_is_not_whole(&mut s, "path.split", &at_anchor, "subpath");
    refuses_an_index_that_is_not_whole(&mut s, "path.split", &at_segment, "subpath");
    refuses_an_index_that_is_not_whole(&mut s, "path.split", &at_segment, "anchor");
    refuses_an_index_that_is_not_whole(&mut s, "path.split", &at_anchor, "segment");
    let before = path(&s, id).subpaths;
    for (si, p) in [(1, with(&at_anchor, json!({"subpath": 1}))), (0, at_anchor.clone())] {
        s.execute("path.split", &p).unwrap();
        let after = path(&s, id).subpaths;
        // The subpath split becomes two of two anchors each, in its place.
        let kept = if si == 1 { &after[0] } else { &after[2] };
        assert!(after.len() == 3 && after[si].anchors.len() == 2 && after[si + 1].anchors.len() == 2, "{p}: {after:?}");
        assert_eq!(kept, &before[1 - si], "{p}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&s, id).subpaths, before, "{p}: undo");
    }
}

/// Give `id` a 4 pt round-capped Inside stroke and, above it, a hidden red copy aligned Outside.
/// Returns the appearance it now has.
fn side_strokes(s: &mut Session, id: NodeId) -> vectorcraft_doc::Appearance {
    use vectorcraft_doc::{AppearanceItem, LineCap, StrokeAlign};
    s.edit("Side Strokes", |d, _| {
        let ap = &mut d.node_mut(id).unwrap().appearance;
        let st = ap.stroke_mut().unwrap();
        (st.width, st.cap, st.align) = (4.0, LineCap::Round, StrokeAlign::Inside);
        let mut top = st.clone();
        (top.align, top.visible, top.paint) =
            (StrokeAlign::Outside, false, vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
        ap.items.push(AppearanceItem::Stroke(top));
        Ok(())
    })
    .unwrap();
    appearance(s, id)
}

fn appearance(s: &Session, id: NodeId) -> vectorcraft_doc::Appearance {
    (*s.doc().unwrap().doc.node(id).unwrap().appearance).clone()
}

/// `ap` with every stroke aligned Center and nothing else changed.
fn centered(ap: &vectorcraft_doc::Appearance) -> vectorcraft_doc::Appearance {
    let mut ap = ap.clone();
    for it in &mut ap.items {
        if let vectorcraft_doc::AppearanceItem::Stroke(st) = it {
            st.align = vectorcraft_doc::StrokeAlign::Center;
        }
    }
    ap
}

#[test]
fn scissors_cut_paths_have_their_strokes_centered() {
    // The paths a Scissors cut makes keep the source's fill and strokes, every stroke centered,
    // in the cut's one undo step; redo centers them again.
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let before = side_strokes(&mut s, r);
    assert_ne!(before, centered(&before));
    let undo = undo_steps(&s);
    s.execute("path.split", &json!({"id": r.0, "anchor": 2})).unwrap();
    assert_eq!(undo_steps(&s), undo + 1);
    assert!(!path(&s, r).subpaths[0].closed);
    assert_eq!(appearance(&s, r), centered(&before), "closed path");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(path(&s, r).subpaths[0].closed);
    assert_eq!(appearance(&s, r), before, "undo");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(appearance(&s, r), centered(&before), "redo");
    // An open path becomes two, at an anchor or inside a segment, both centered.
    let anchors = json!([{"x": 100, "y": 300}, {"x": 200, "y": 300}, {"x": 300, "y": 300}]);
    for at in [json!({"anchor": 1}), json!({"segment": 0, "t": 0.5})] {
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        let before = side_strokes(&mut s, id);
        let made = s.execute("path.split", &with(&at, json!({"id": id.0}))).unwrap();
        let ids: Vec<NodeId> = made["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
        assert_eq!(ids.len(), 2, "{at}");
        for i in ids {
            assert_eq!(appearance(&s, i), centered(&before), "{at}: {i:?}");
        }
    }
    // A path of several subpaths keeps one node: its other subpath's strokes are centered too.
    let id = two_subpaths(&mut s);
    let before = side_strokes(&mut s, id);
    s.execute("path.split", &json!({"id": id.0, "anchor": 1})).unwrap();
    assert_eq!(path(&s, id).subpaths.len(), 3);
    assert_eq!(appearance(&s, id), centered(&before), "several subpaths");
    // A cut that fails, at an open path's end point, changes neither the strokes nor the history.
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    let before = side_strokes(&mut s, id);
    let undo = undo_steps(&s);
    assert!(s.execute("path.split", &json!({"id": id.0, "anchor": 0})).is_err());
    assert_eq!((undo_steps(&s), appearance(&s, id)), (undo, before));
    // Strokes already centered stay shared with the undo history's copy.
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    let shared = s.doc().unwrap().doc.node(id).unwrap().appearance.clone();
    s.execute("path.split", &json!({"id": id.0, "anchor": 1})).unwrap();
    assert!(vectorcraft_doc::Shared::ptr_eq(&s.doc().unwrap().doc.node(id).unwrap().appearance, &shared));
}

/// A subpath, anchor or segment of 2^32 + k fails, where k names one that exists, and the document
/// and the undo history stay as they were. A 32-bit build read the number as k.
#[test]
fn path_commands_refuse_a_subpath_anchor_or_segment_past_u32() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let at_anchor = json!({"id": id.0, "anchor": 1});
    let at_segment = json!({"id": id.0, "segment": 0, "t": 0.5});
    let curvature_move = json!({"id": id.0, "op": "move", "anchor": 1, "x": 200, "y": 150});
    let curvature_insert = json!({"id": id.0, "op": "insert", "segment": 0, "t": 0.5});
    let convert = json!({"id": id.0, "anchor": 1, "to": "corner"});
    let reshape = json!({"id": id.0, "segment": 0, "t": 0.5, "dx": 0, "dy": 20});
    let handle = json!({"id": id.0, "anchor": 0, "which": "out", "x": 140, "y": 250});
    let moved = json!({"id": id.0, "anchor": 0, "x": 140, "y": 250});
    for (cmd, p, key) in [
        ("path.curvatureEdit", &curvature_move, "subpath"),
        ("path.curvatureEdit", &curvature_move, "anchor"),
        ("path.curvatureEdit", &curvature_insert, "segment"),
        ("path.removeAnchor", &at_anchor, "subpath"),
        ("path.removeAnchor", &at_anchor, "anchor"),
        ("path.convertAnchor", &convert, "subpath"),
        ("path.convertAnchor", &convert, "anchor"),
        ("path.reshapeSegment", &reshape, "subpath"),
        ("path.reshapeSegment", &reshape, "segment"),
        ("path.split", &at_anchor, "anchor"),
        ("path.split", &at_segment, "segment"),
        ("path.setHandle", &handle, "subpath"),
        ("path.setHandle", &handle, "anchor"),
        ("path.moveAnchor", &moved, "subpath"),
        ("path.moveAnchor", &moved, "anchor"),
        ("path.insertAnchor", &at_segment, "subpath"),
        ("path.insertAnchor", &at_segment, "segment"),
    ] {
        let mut p = p.clone();
        let k = if key == "subpath" { 1 } else { p[key].as_u64().unwrap() };
        p[key] = json!((1u64 << 32) + k);
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_steps(&s);
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p} succeeded");
        assert!(s.doc().unwrap().doc == before, "{cmd} {p} changed the document");
        assert_eq!(undo_steps(&s), undo, "{cmd} {p} left an undo step");
    }
}

#[test]
fn set_handle_refuses_a_subpath_that_is_not_a_whole_number() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "anchor": 0, "which": "out", "x": 140, "y": 250});
    refuses_an_index_that_is_not_whole(&mut s, "path.setHandle", &p, "subpath");
    edits_the_subpath_given(&mut s, "path.setHandle", &p, id);
}

#[test]
fn a_saved_handle_edit_with_an_unknown_which_moves_the_outgoing_handle() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "anchor": 0, "which": "outer", "x": 140, "y": 250});
    let want = "`which` must be one of in, out";
    refuses_with(&mut s, "path.setHandle", &p, want);
    let proportional = with(&p, json!({"proportional": true}));
    assert!(matches!(s.replay("path.setHandle", &proportional), Err(EngineError::BadParams { msg, .. }) if msg == want));
    let before = path(&s, id).subpaths[0].anchors[0];
    s.replay("path.setHandle", &p).unwrap();
    let after = path(&s, id).subpaths[0].anchors[0];
    assert_eq!(after.h_out, Point::new(140.0, 250.0));
    assert_eq!(after.h_in, before.h_in);
}

#[test]
fn move_anchor_takes_its_handles_along_and_refuses_a_subpath_that_is_not_a_whole_number() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "anchor": 0, "x": 140, "y": 250});
    refuses_an_index_that_is_not_whole(&mut s, "path.moveAnchor", &p, "subpath");
    edits_the_subpath_given(&mut s, "path.moveAnchor", &p, id);
    // The anchor lands on (x, y) and its handles keep their offsets from it.
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 0, "which": "out", "x": 30, "y": 40})).unwrap();
    let a = path(&s, id).subpaths[0].anchors[0];
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": a.p.x + 15.0, "y": a.p.y - 5.0})).unwrap();
    let b = path(&s, id).subpaths[0].anchors[0];
    assert_eq!(b.p, a.p + craft_geom::Vec2::new(15.0, -5.0));
    assert_eq!(b.h_out - b.p, a.h_out - a.p);
    assert_eq!(b.h_in - b.p, a.h_in - a.p);
    assert!(s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 99, "x": 0, "y": 0})).is_err());
}

#[test]
fn insert_anchor_refuses_a_subpath_that_is_not_a_whole_number() {
    let mut s = session();
    let id = two_subpaths(&mut s);
    let p = json!({"id": id.0, "segment": 0, "t": 0.5});
    refuses_an_index_that_is_not_whole(&mut s, "path.insertAnchor", &p, "subpath");
    edits_the_subpath_given(&mut s, "path.insertAnchor", &p, id);
}

/// `path.reshapeSegment` refuses a `t`, `dx` or `dy` given as text or as another value that is not
/// a number, null included, instead of bending the segment by 0 or at its middle; `dy: 20` bends
/// it, with `t` left out read as the middle.
#[test]
fn reshape_segment_refuses_a_number_given_as_text() {
    let mut s = session();
    let id = curve(&mut s);
    let p = json!({"id": id.0, "segment": 0, "t": 0.5, "dx": 0, "dy": 20});
    for key in ["t", "dx", "dy"] {
        refuses_a_number_given_as_text(&mut s, "path.reshapeSegment", &p, key);
    }
    refuses_with(&mut s, "path.reshapeSegment", &with(&p, json!({"t": null})), "`t` must be a number, not null");
    let before = path(&s, id);
    s.execute("path.reshapeSegment", &json!({"id": id.0, "segment": 0, "dx": 0, "dy": 20})).unwrap();
    assert!(path(&s, id) != before, "the segment bends");
}

/// `path.convertAnchor` refuses an `x` or `y` given as text, and an `x` without a `y` or a `y`
/// without an `x`, instead of converting the anchor without a handle position; both as numbers
/// place the out handle there.
#[test]
fn convert_anchor_refuses_a_handle_position_given_as_text_or_alone() {
    let mut s = session();
    let id = curve(&mut s);
    let p = json!({"id": id.0, "anchor": 1, "to": "smooth", "x": 330, "y": 150});
    for key in ["x", "y"] {
        refuses_a_number_given_as_text(&mut s, "path.convertAnchor", &p, key);
    }
    for lone in [
        json!({"id": id.0, "anchor": 1, "to": "smooth", "x": 330}),
        json!({"id": id.0, "anchor": 1, "to": "smooth", "y": 150}),
        json!({"id": id.0, "anchor": 1, "to": "corner", "x": 330}),
    ] {
        refuses_with(&mut s, "path.convertAnchor", &lone, "x and y must be given together");
    }
    s.execute("path.convertAnchor", &p).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors[1].h_out, Point::new(330.0, 150.0));
}

/// `path.convertAnchor` refuses a missing, misspelled or non-string `to` instead of retracting the
/// anchor's handles. A saved step with such a `to` still retracts them, as it did when it was recorded.
#[test]
fn convert_anchor_refuses_a_missing_or_unknown_to() {
    let mut s = session();
    let id = curve(&mut s);
    let p = json!({"id": id.0, "anchor": 1});
    refuses_with(&mut s, "path.convertAnchor", &p, "missing `to`");
    for to in [json!("smoth"), json!("Corner"), json!(5), json!(null)] {
        let p = with(&p, json!({"to": to}));
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_steps(&s);
        let error = s.execute("path.convertAnchor", &p).unwrap_err().to_string();
        assert!(error.contains("`to`"), "{p}: {error}");
        assert!(s.doc().unwrap().doc == before, "{p}");
        assert_eq!(undo_steps(&s), undo, "{p}");
    }
    let end = |s: &Session| path(s, id).subpaths[0].anchors[1];
    assert_ne!(end(&s).h_in, end(&s).p, "the refused calls left the handle");
    let curved = end(&s);
    for p in [p.clone(), with(&p, json!({"to": "round"}))] {
        s.replay("path.convertAnchor", &p).unwrap();
        assert_eq!(end(&s).h_in, end(&s).p, "{p}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(end(&s), curved, "{p}: undo");
    }
}

/// The Curvature tool's edits and Add Anchor Point refuse a `t`, `x` or `y` given as text or as
/// another value that is not a number, instead of inserting at the middle of the segment or leaving
/// the new anchor where it was inserted.
#[test]
fn curvature_edit_and_insert_anchor_refuse_a_number_given_as_text() {
    let mut s = session();
    let id = curve(&mut s);
    let insert = json!({"id": id.0, "op": "insert", "segment": 0, "t": 0.25});
    let moved = json!({"id": id.0, "op": "insert", "segment": 0, "t": 0.25, "x": 150, "y": 160});
    refuses_a_number_given_as_text(&mut s, "path.curvatureEdit", &insert, "t");
    for key in ["x", "y"] {
        refuses_a_number_given_as_text(&mut s, "path.curvatureEdit", &moved, key);
        refuses_a_number_given_as_text(&mut s, "path.curvatureEdit", &json!({"id": id.0, "op": "move", "anchor": 1, "x": 300, "y": 150}), key);
    }
    refuses_a_number_given_as_text(&mut s, "path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.25}), "t");
    s.execute("path.curvatureEdit", &moved).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors[1].p, Point::new(150.0, 160.0));
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 4, "`t` left out inserts at the middle");
}

/// Move Anchors, the Reshape tool's command and Close Path refuse a number or handle given as text
/// or as another value that is not a number, and change nothing; a key left out takes its default.
#[test]
fn move_anchors_reshape_and_close_refuse_a_number_given_as_text() {
    let mut s = session();
    let id = curve(&mut s);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]]})).unwrap();
    let nudge = json!({"dx": 10, "dy": 0});
    for key in ["dx", "dy"] {
        refuses_a_number_given_as_text(&mut s, "path.moveAnchors", &nudge, key);
    }
    let reshape = json!({"id": id.0, "x": 200, "y": 100, "dx": 0, "dy": 30, "tol": 3, "radius": 50});
    for key in ["dx", "dy", "tol", "radius"] {
        refuses_a_number_given_as_text(&mut s, "path.reshape", &reshape, key);
    }
    for h in [json!("200, 150"), json!([200]), json!([200, "150"]), json!({"x": 200, "y": 150})] {
        refuses_with(&mut s, "path.close", &json!({"id": id.0, "in": h}), "`in` must be [x, y]");
    }
    let before = path(&s, id);
    refuses_with(&mut s, "path.moveAnchors", &json!({"dx": 10, "dy": null}), "`dy` must be a number, not null");
    s.execute("path.moveAnchors", &json!({"dx": 10})).unwrap();
    let mut grab = reshape.clone();
    grab.as_object_mut().unwrap().remove("radius");
    s.execute("path.reshape", &grab).unwrap();
    s.execute("path.close", &json!({"id": id.0, "in": null})).unwrap();
    // The Reshape tool's grab adds an anchor between the two, so the moved anchor is the last.
    let after = path(&s, id);
    let moved = after.subpaths[0].anchors.last().map(|a| a.p.x);
    assert!(after.subpaths[0].closed && moved == Some(before.subpaths[0].anchors[1].p.x + 10.0), "{after:?}");
}

/// Move Anchors by 0, with anchors or whole paths selected, changes nothing and records no undo
/// step; a move by 10 records one.
#[test]
fn move_anchors_by_zero_records_no_undo_step() {
    let mut s = session();
    let id = curve(&mut s);
    for select in [json!({"id": id.0, "anchors": [[0, 1]]}), json!({"id": id.0, "anchors": [[0, 0], [0, 1]]})] {
        s.execute("select.anchors", &select).unwrap();
        let (before, undo) = (path(&s, id), s.doc().unwrap().history.undo.len());
        for p in [json!({}), json!({"dx": 0, "dy": 0}), json!({"dy": -0.0})] {
            s.execute("path.moveAnchors", &p).unwrap();
            assert_eq!((path(&s, id), s.doc().unwrap().history.undo.len()), (before.clone(), undo), "{select} {p}");
        }
        s.execute("path.moveAnchors", &json!({"dx": 10})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{select}");
    }
}

/// Close Path, Set Handle, Move Anchors and the Pencil, Curvature, Reshape Segment and Blob Brush
/// commands refuse an on/off option given as text or as another value that is not true or false,
/// naming the key, and change nothing; so does a null. True and false still work.
#[test]
fn path_commands_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let id = curve(&mut s);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]]})).unwrap();
    let stroke = json!([[100, 300], [150, 340], [200, 300]]);
    let calls = [
        ("path.close", json!({"id": id.0, "independent": "true"}), "independent"),
        ("path.setHandle", json!({"id": id.0, "anchor": 0, "x": 160, "y": 90, "independent": 1}), "independent"),
        ("path.moveAnchors", json!({"dx": 10, "patterns": "true"}), "patterns"),
        ("path.freehand", json!({"points": stroke, "closed": "true"}), "closed"),
        ("path.freehand", json!({"points": stroke, "keepSelected": "false"}), "keepSelected"),
        ("path.freehand", json!({"points": stroke, "fill": [true]}), "fill"),
        ("path.curvature", json!({"points": stroke, "closed": "true"}), "closed"),
        ("path.curvature", json!({"points": stroke, "id": id.0, "cornerToggled": "true"}), "cornerToggled"),
        ("path.curvature", json!({"points": [{"x": 100, "y": 300, "corner": "true"}, [150, 340], [200, 300]]}), "corner"),
        ("path.curvatureEdit", json!({"id": id.0, "op": "move", "anchor": 1, "x": 300, "y": 150, "corner": "true"}), "corner"),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "dy": 20, "perpendicular": "true"}), "perpendicular"),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "dy": 20, "keepAngles": "true"}), "keepAngles"),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "dy": 20, "keepAngles": null}), "keepAngles"),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "dy": 20, "nearPointer": "true"}), "nearPointer"),
        ("path.blob", json!({"points": stroke, "keepSelected": "true"}), "keepSelected"),
        ("path.blob", json!({"points": stroke, "mergeOnlySelection": 1}), "mergeOnlySelection"),
        ("path.blob", json!({"points": stroke, "merge": "false"}), "merge"),
        ("path.close", json!({"id": id.0, "independent": null}), "independent"),
    ]
    .map(|(cmd, p, key)| crate::tests::not_a_switch(cmd, p, key));
    let wrong = crate::tests::not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 0, "x": 160, "y": 90, "independent": true})).unwrap();
    s.execute("path.close", &json!({"id": id.0})).unwrap();
    s.execute("path.freehand", &json!({"points": stroke, "closed": false, "fill": true})).unwrap();
    s.execute("path.blob", &json!({"points": stroke, "merge": false, "mergeOnlySelection": false})).unwrap();
    assert!(path(&s, id).subpaths[0].closed);
}

#[test]
fn path_commands_refuse_a_delta_or_point_of_1e9_pt_or_more() {
    // `path.reshapeSegment` refuses a delta of 1e9 pt or longer, and `path.convertAnchor` and
    // `path.freehand` refuse a point whose x or y is 1e9 pt or more in size, also for a path that is
    // not selected: the document stays as it was, with no undo step. A delta just under that bound
    // takes the path past the canvas and is refused too; one that keeps the path on the canvas, at
    // t 0.05 or 0.95, leaves every handle and the path's bounds finite.
    let mut s = session();
    let id = curve(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let finite = |s: &Session| {
        paths(s).iter().all(|(_, pd)| {
            let mut points = pd.subpaths.iter().flat_map(|sp| &sp.anchors).flat_map(|a| [a.p, a.h_in, a.h_out]);
            points.all(|q| q.x.is_finite() && q.y.is_finite()) && pd.control_bounds().is_none_or(|b| b.width().is_finite() && b.height().is_finite())
        })
    };
    let h = 1e308;
    for (cmd, p) in [
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "t": 0.95, "dx": h, "dy": 0})),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "t": 0.05, "dx": 0, "dy": -h})),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "t": 0.95, "dx": 0, "dy": h, "perpendicular": true})),
        ("path.reshapeSegment", json!({"id": id.0, "segment": 0, "t": 0.5, "dx": 1e9, "dy": 0})),
        ("path.convertAnchor", json!({"id": id.0, "anchor": 0, "to": "smooth", "x": h, "y": -h})),
        ("path.freehand", json!({"points": [[0, 0], [h, 0], [-h, h], [h, h]], "keepSelected": false})),
        ("path.freehand", json!({"points": [[0, 0], [h, 0], [-h, h]], "keepSelected": false, "extend": {"id": id.0, "end": "end"}})),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
        assert!(s.doc().unwrap().doc == before && finite(&s), "{cmd} {p} changed the document");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cmd} left an undo step");
    }
    for (t, perpendicular) in [(0.05, false), (0.95, false), (0.05, true), (0.95, true)] {
        let reshape = |dy: f64| json!({"id": id.0, "segment": 0, "t": t, "dx": 0, "dy": dy, "perpendicular": perpendicular});
        let (before, undo) = (path(&s, id), undo_steps(&s));
        let e = s.execute("path.reshapeSegment", &reshape(9.9e8)).unwrap_err().to_string();
        assert!(e.contains("exceed the canvas"), "t {t}, perpendicular {perpendicular}: {e}");
        assert_eq!((path(&s, id), undo_steps(&s)), (before, undo), "t {t}, perpendicular {perpendicular}");
        let p = reshape(1e4);
        s.execute("path.reshapeSegment", &p).unwrap();
        assert!(finite(&s), "{p}: {:?}", path(&s, id));
    }
}

#[test]
fn a_selected_curve_whose_handles_are_near_1e308_is_refused() {
    // The canvas check measures a selected curve whose handles are near ±1e308 by its control
    // points, so `path.create` refuses such a curve, given as anchors or as path data: the document
    // stays as it was, with no undo step.
    let mut s = session();
    curve(&mut s);
    let h = 1e308;
    for p in [
        json!({"anchors": [{"x": 100, "y": 100, "out": [150, h]}, {"x": 300, "y": 100, "in": [250, h]}]}),
        json!({"anchors": [{"x": 100, "y": 100, "out": [150, -h]}, {"x": 300, "y": 100, "in": [250, h]}]}),
        json!({"anchors": [{"x": 100, "y": 100, "out": [1.7e308, 100]}, {"x": 300, "y": 100}]}),
        json!({"d": "M100 100 C150 1e308 250 1e308 300 100"}),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let e = s.execute("path.create", &p).unwrap_err().to_string();
        assert!(e.contains("exceed the canvas"), "{p}: {e}");
        assert!(s.doc().unwrap().doc == before, "{p} changed the document");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{p} left an undo step");
    }
    // A curve whose handles stay on the canvas is kept.
    let p = json!({"anchors": [{"x": 100, "y": 100, "out": [150, 3e6]}, {"x": 300, "y": 100, "in": [250, 3e6]}]});
    let id = NodeId(s.execute("path.create", &p).unwrap()["id"].as_u64().unwrap());
    assert!(path(&s, id).bounds().is_some_and(|b| b.y1 > 2e6));
}

/// A curve from (100, 100) to (300, 100) whose first anchor has an out handle at (150, 100).
fn curve(s: &mut Session) -> NodeId {
    let anchors = json!([{"x": 100, "y": 100, "out": [150, 100]}, {"x": 300, "y": 100, "in": [250, 100]}]);
    NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap())
}

/// Drag the out handle of path `id`'s first anchor with `tool` to `to`, holding `mods`. Direct
/// Selection clicks the anchor first; another tool has the whole path selected, whose handles show
/// with Show Handles When Multiple Anchors Are Selected on.
fn drag_handle(s: &mut Session, tool: &str, id: NodeId, to: (f64, f64), mods: Mods, v: ViewInfo) {
    s.prefs.show_handles_multiple_anchors = true;
    let from = path(s, id).subpaths[0].anchors[0].h_out;
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool(tool, v).unwrap();
    if tool == "directSelection" {
        s.execute("select.none", &json!({})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 100.0, 100.0), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Down, from.x, from.y).with_mods(mods), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(mods), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(mods), v).unwrap();
    assert!(!s.in_interaction());
}

/// The out handle of path `id`'s first anchor.
fn out_handle(s: &Session, id: NodeId) -> Point {
    path(s, id).subpaths[0].anchors[0].h_out
}

#[test]
fn shift_keeps_a_dragged_handle_at_45_degree_steps() {
    // #322.
    let shift = Mods { shift: true, ..Mods::default() };
    for tool in ["directSelection", "anchorPoint"] {
        let mut s = session();
        let id = curve(&mut s);
        drag_handle(&mut s, tool, id, (190.0, 130.0), shift, view());
        let h = out_handle(&s, id);
        assert!(near(h, Point::new(100.0 + 90.0f64.hypot(30.0), 100.0)), "{tool}: {h:?}");
        drag_handle(&mut s, tool, id, (160.0, 155.0), shift, view());
        let h = out_handle(&s, id);
        assert!((h.x - h.y).abs() < 1e-6 && h.x > 100.0, "{tool}: 45°: {h:?}");
        // Without Shift the handle goes where it is dragged.
        drag_handle(&mut s, tool, id, (190.0, 130.0), Mods::default(), view());
        assert_eq!(out_handle(&s, id), Point::new(190.0, 130.0), "{tool}");
    }
}

#[test]
fn a_dragged_handle_snaps_to_smart_guides() {
    // #322: in line with the other anchor, with smart guides on.
    for tool in ["directSelection", "anchorPoint"] {
        let mut s = session();
        let id = curve(&mut s);
        drag_handle(&mut s, tool, id, (298.0, 160.0), Mods::default(), ViewInfo::default());
        assert_eq!(out_handle(&s, id), Point::new(300.0, 160.0), "{tool}");
        drag_handle(&mut s, tool, id, (298.0, 170.0), Mods::default(), view());
        assert_eq!(out_handle(&s, id), Point::new(298.0, 170.0), "{tool}: smart guides off");
    }
}

#[test]
fn shift_drag_keeps_a_smooth_anchor_smooth_and_alt_breaks_it() {
    // #322: the opposite handle of a smooth anchor turns with the constrained one; Alt still
    // moves the dragged handle alone.
    let shift = Mods { shift: true, ..Mods::default() };
    let shift_alt = Mods { shift: true, alt: true, ..Mods::default() };
    for (mods, opposite_follows) in [(shift, true), (shift_alt, false)] {
        let mut s = session();
        let anchors = json!([{"x": 100, "y": 200}, {"x": 200, "y": 100, "in": [150, 100], "out": [250, 100]}, {"x": 300, "y": 200}]);
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        s.select_tool("directSelection", view()).unwrap();
        for (kind, x, y, m) in [
            (PointerKind::Down, 200.0, 100.0, Mods::default()),
            (PointerKind::Up, 200.0, 100.0, Mods::default()),
            (PointerKind::Down, 250.0, 100.0, mods),
            (PointerKind::Drag, 275.0, 165.0, mods),
            (PointerKind::Up, 275.0, 165.0, mods),
        ] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(m), view()).unwrap();
        }
        let a = path(&s, id).subpaths[0].anchors[1];
        let (o, i) = (a.h_out - a.p, a.h_in - a.p);
        assert!((o.x - o.y).abs() < 1e-6 && o.x > 0.0, "{mods:?}: 45°: {o:?}");
        if opposite_follows {
            assert!(near(a.h_in, a.p - o.normalize() * 50.0), "{mods:?}: {i:?}");
        } else {
            assert_eq!(a.h_in, Point::new(150.0, 100.0), "{mods:?}");
        }
    }
}

#[test]
fn removing_an_anchor_refits_a_split_curve_and_undo_restores_it() {
    let mut s = session();
    let made = s
        .execute(
            "path.create",
            &json!({"anchors": [
                {"x": 0, "y": 0, "out": [30, 80]},
                {"x": 100, "y": 0, "in": [70, 80]}
            ]}),
        )
        .unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    let before = path(&s, id);
    let inserted = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.4})).unwrap();
    let ai = inserted["anchor"].as_u64().unwrap();
    s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": ai})).unwrap();
    let after = path(&s, id);
    assert_eq!(after.subpaths[0].anchors.len(), 2);
    let (got, orig) = (&after.subpaths[0].anchors, &before.subpaths[0].anchors);
    assert!(got[0].h_out.distance(orig[0].h_out) < 0.5, "{:?}", got[0].h_out);
    assert!(got[1].h_in.distance(orig[1].h_in) < 0.5, "{:?}", got[1].h_in);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 3);
}

#[test]
fn remove_anchor_points_keeps_the_paths_closed() {
    // Object › Path › Remove Anchor Points, unlike the Delete key: a rectangle loses a corner and
    // stays closed, a straight-sided triangle; a curve keeps its shape round a removed point.
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 100.0, 80.0);
    let made = s.execute("path.create", &json!({"anchors": [{"x": 300, "y": 0, "out": [330, 80]}, {"x": 400, "y": 0, "in": [370, 80]}]})).unwrap();
    let c = NodeId(made["id"].as_u64().unwrap());
    let before = path(&s, c).subpaths[0].segment(0);
    s.execute("path.insertAnchor", &json!({"id": c.0, "segment": 0, "t": 0.5})).unwrap();
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 0]]})).unwrap();
    s.execute("select.anchors", &json!({"id": c.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    assert_eq!(s.execute("path.removeAnchors", &json!({})).unwrap()["removedObjects"], 0);
    let sp = &path(&s, r).subpaths[0];
    assert!(sp.closed && sp.anchors.len() == 3, "{sp:?}");
    assert!(!sp.anchors.iter().any(|a| a.has_in() || a.has_out()), "straight sides stay straight: {sp:?}");
    let after = path(&s, c).subpaths[0].segment(0);
    assert_eq!(path(&s, c).subpaths[0].anchors.len(), 2);
    assert!(after.p1.distance(before.p1) < 0.5 && after.p2.distance(before.p2) < 0.5, "{after:?}");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Remove Anchor Points");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, r).subpaths[0].anchors.len(), 4);
    assert_eq!(path(&s, c).subpaths[0].anchors.len(), 3);
    let spec = find_command("path.removeAnchors").unwrap();
    assert_eq!(spec.menu, &["Object", "Path"][..]);
}

#[test]
fn add_anchor_point_selects_the_path_it_was_added_to() {
    // #4237: an anchor added to a path that wasn't selected selects that path, the new anchor
    // direct-selected, so it shows at once; undo puts the old selection back. A path already
    // selected (the Pen's Auto Add) keeps its selection.
    let mut s = session();
    let other = rect(&mut s, 300.0, 0.0, 50.0, 50.0);
    let line = |s: &mut Session| {
        NodeId(s.execute("path.create", &json!({"anchors": [{"x": 0, "y": 0}, {"x": 100, "y": 0}]})).unwrap()["id"].as_u64().unwrap())
    };
    let id = line(&mut s);
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [id]);
    assert_eq!(selected_anchors(&s, id), [(0, 1)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [other]);
    let kept = line(&mut s);
    s.execute("select.set", &json!({"ids": [kept.0]})).unwrap();
    s.execute("path.insertAnchor", &json!({"id": kept.0, "segment": 0, "t": 0.5})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [kept]);
    assert!(selected_anchors(&s, kept).is_empty(), "a path selected as a whole stays so");
}

fn path_from(s: &mut Session, d: &str) -> NodeId {
    NodeId(s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap())
}

fn selected_segments(s: &Session, id: NodeId) -> Vec<(usize, usize)> {
    s.doc().unwrap().selection.segments.get(&id).map(|set| set.iter().copied().collect()).unwrap_or_default()
}

fn selected_points(s: &Session, id: NodeId) -> Vec<Point> {
    let pd = path(s, id);
    selected_anchors(s, id).iter().filter_map(|&(si, ai)| pd.subpaths.get(si)?.anchors.get(ai)).map(|a| a.p).collect()
}

#[test]
fn add_anchor_point_keeps_the_same_anchors_selected() {
    // The direct-selected anchors after the one added are numbered one higher, so the selection
    // stays on the same points; one undo step restores the path and the selection.
    let mut s = session();
    let id = path_from(&mut s, "M0 0 L70 0 L140 0 L210 0 L280 0 L350 0 L420 0");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 5]], "mode": "set"})).unwrap();
    let before = selected_points(&s, id);
    let r = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 2, "t": 0.5})).unwrap();
    assert_eq!(r["anchor"], 3);
    assert_eq!(selected_anchors(&s, id), [(0, 1), (0, 6)], "the anchor at 350 is now number 6");
    assert_eq!(selected_points(&s, id), before);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 7);
    assert_eq!(selected_anchors(&s, id), [(0, 1), (0, 5)]);
}

#[test]
fn add_anchor_point_on_a_selected_segment_keeps_both_halves_and_the_new_anchor_selected() {
    let mut s = session();
    let id = path_from(&mut s, "M0 0 L70 0 L140 0 L210 0 L280 0 L350 0 L420 0");
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 2], [0, 4]], "mode": "set"})).unwrap();
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 2, "t": 0.5})).unwrap();
    assert_eq!(selected_segments(&s, id), [(0, 2), (0, 3), (0, 5)]);
    assert_eq!(selected_anchors(&s, id), [(0, 2), (0, 3), (0, 4), (0, 5), (0, 6)], "the new anchor is selected with the segment's ends");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 7);
    assert_eq!(selected_segments(&s, id), [(0, 2), (0, 4)]);
}

#[test]
fn add_anchor_point_on_the_closing_segment_keeps_it_selected_as_two_halves() {
    let mut s = session();
    let id = path_from(&mut s, "M0 0 L100 0 L100 100 L0 100 Z");
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 3]], "mode": "set"})).unwrap();
    let r = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 3, "t": 0.5})).unwrap();
    assert_eq!(r["anchor"], 4);
    assert_eq!(selected_segments(&s, id), [(0, 3), (0, 4)]);
    assert_eq!(selected_anchors(&s, id), [(0, 0), (0, 3), (0, 4)]);
    assert_eq!(selected_points(&s, id), [Point::new(0.0, 0.0), Point::new(0.0, 100.0), Point::new(0.0, 50.0)]);
}

#[test]
fn add_anchor_point_renumbers_only_the_subpath_it_was_added_to() {
    let mut s = session();
    let id = path_from(&mut s, "M0 0 L100 0 L200 0 M0 100 L100 100 L200 100");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2], [1, 1], [1, 2]], "mode": "set"})).unwrap();
    let before = selected_points(&s, id);
    s.execute("path.insertAnchor", &json!({"id": id.0, "subpath": 1, "segment": 0, "t": 0.5})).unwrap();
    assert_eq!(selected_anchors(&s, id), [(0, 2), (1, 2), (1, 3)]);
    assert_eq!(selected_points(&s, id), before);
}

#[test]
fn add_anchor_point_with_a_selected_anchor_index_past_the_end_does_not_panic() {
    // `select.anchors` takes any index, so a selected one can name no anchor.
    let mut s = session();
    let id = path_from(&mut s, "M0 0 L70 0 L140 0 L210 0");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, usize::MAX]], "mode": "set"})).unwrap();
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0, "t": 0.5})).unwrap();
    assert_eq!(selected_anchors(&s, id), [(0, 2), (0, usize::MAX)]);
}

fn selected_anchors(s: &Session, id: NodeId) -> Vec<(usize, usize)> {
    s.doc().unwrap().selection.anchors.get(&id).map(|set| set.iter().copied().collect()).unwrap_or_default()
}

fn anchor_points(s: &Session, id: NodeId) -> Vec<Point> {
    path(s, id).subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).collect()
}

#[test]
fn remove_anchor_points_selects_the_next_anchor_so_it_can_go_on_along_the_path() {
    // #2241: after Remove Anchor Points the next anchor along is selected, so running it again
    // removes that one without picking it first. The path stays selected the whole way.
    let mut s = session();
    let anchors: Vec<_> = (0..5).map(|i| json!({"x": 100 * i, "y": 100 * (i % 2)})).collect();
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    let original = anchor_points(&s, id);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]]})).unwrap();
    for (remaining, next) in [(4, 2), (3, 3), (2, 4)] {
        assert_eq!(s.execute("path.removeAnchors", &json!({})).unwrap()["removedObjects"], 0);
        assert_eq!(path(&s, id).subpaths[0].anchors.len(), remaining);
        assert_eq!(selected_anchors(&s, id), [(0, 1)], "anchor {next} of the original is selected");
        assert_eq!(path(&s, id).subpaths[0].anchors[1].p, original[next]);
        assert_eq!(s.doc().unwrap().selection.objects, [id]);
    }
    // One anchor can't make a path: the last run removes it, and nothing is left selected.
    assert_eq!(s.execute("path.removeAnchors", &json!({})).unwrap()["removedObjects"], 1);
    assert!(s.doc().unwrap().doc.node(id).is_none());
    assert!(s.doc().unwrap().selection.is_empty());
}

#[test]
fn remove_anchor_points_selects_the_anchor_before_an_open_end_and_wraps_a_closed_path() {
    // An open path's last anchor has nothing after it: the one before is selected.
    let mut s = session();
    let anchors: Vec<_> = (0..4).map(|i| json!({"x": 100 * i, "y": 0})).collect();
    let open = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    let original = anchor_points(&s, open);
    s.execute("select.anchors", &json!({"id": open.0, "anchors": [[0, 3]]})).unwrap();
    s.execute("path.removeAnchors", &json!({})).unwrap();
    assert_eq!(selected_anchors(&s, open), [(0, 2)]);
    assert_eq!(anchor_points(&s, open)[2], original[2]);

    // A closed path goes round: removing its last anchor selects its first.
    let r = rect(&mut s, 0.0, 200.0, 100.0, 80.0);
    let corners = anchor_points(&s, r);
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 3]]})).unwrap();
    s.execute("path.removeAnchors", &json!({})).unwrap();
    assert_eq!(selected_anchors(&s, r), [(0, 0)]);
    assert_eq!(anchor_points(&s, r)[0], corners[0]);
}

#[test]
fn remove_anchor_points_selects_one_next_anchor_per_subpath_and_per_path() {
    // Several anchors of one subpath: the anchor after the last of them. Each path and each
    // subpath gets its own, at its index once a subpath left too short to keep is gone.
    let mut s = session();
    let made = s.execute("path.create", &json!({"d": "M0 0 L50 0 M0 100 L50 100 L100 100 L150 100 L200 100 L250 100"})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    let original = anchor_points(&s, id);
    let anchors: Vec<_> = (0..4).map(|i| json!({"x": 100 * i, "y": 400})).collect();
    let other = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [1, 1], [1, 2]]})).unwrap();
    s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    assert_eq!(s.execute("path.removeAnchors", &json!({})).unwrap()["removedObjects"], 0);
    let sp = &path(&s, id).subpaths;
    assert_eq!(sp.len(), 1, "the first subpath, down to one anchor, is gone");
    assert_eq!(selected_anchors(&s, id), [(0, 1)]);
    assert_eq!(sp[0].anchors[1].p, original[5], "the anchor after the two removed ones");
    assert_eq!(selected_anchors(&s, other), [(0, 0)]);

    // One undo step brings back the anchors and the selection they were removed from.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(anchor_points(&s, id), original);
    assert_eq!(selected_anchors(&s, id), [(0, 0), (1, 1), (1, 2)]);
    assert_eq!(selected_anchors(&s, other), [(0, 0)]);
}

#[test]
fn remove_anchor_points_on_many_paths_and_subpaths_matches_removing_one_at_a_time() {
    // Many anchors over many subpaths and paths, curved and straight, open and closed: each
    // subpath ends as removing its anchors one at a time, the last first, leaves it. Paths left
    // with nothing go, the rest stay selected in order, and one undo step brings all back.
    let mut s = session();
    let curvy = "M0 0 C10 20 30 20 40 0 C50 -20 70 -20 80 0 C90 20 110 20 120 0 C130 -20 150 -20 160 0 Z \
                 M0 100 L40 120 C60 140 80 80 100 100 L140 90 L180 110 L220 100";
    let ids: Vec<NodeId> = (0..4).map(|i| path_from(&mut s, if i == 2 { "M0 0 L10 0 L20 5" } else { curvy })).collect();
    let picks: [&[(usize, usize)]; 4] =
        [&[(0, 0), (0, 2), (0, 3), (1, 1), (1, 2), (1, 5)], &[(0, 1), (1, 0), (1, 6)], &[(0, 0), (0, 1)], &[(0, 3), (1, 3), (1, 4)]];
    for (k, (&id, &anchors)) in ids.iter().zip(&picks).enumerate() {
        let mode = if k == 0 { "set" } else { "add" };
        s.execute("select.anchors", &json!({"id": id.0, "anchors": anchors, "mode": mode})).unwrap();
    }
    let before: Vec<PathData> = ids.iter().map(|&id| path(&s, id)).collect();
    assert_eq!(s.execute("path.removeAnchors", &json!({})).unwrap()["removedObjects"], 1);
    for (k, &id) in ids.iter().enumerate() {
        let mut want = before[k].clone();
        let mut order = picks[k].to_vec();
        order.sort_unstable_by(|a, b| b.cmp(a));
        for (si, ai) in order {
            craft_pathops::remove_anchor(&mut want.subpaths[si], ai);
        }
        want.subpaths.retain(|sp| sp.anchors.len() >= 2);
        if want.subpaths.is_empty() {
            assert!(s.doc().unwrap().doc.node(id).is_none(), "path {k} goes");
        } else {
            assert_eq!(path(&s, id).subpaths, want.subpaths, "path {k}");
        }
    }
    let kept = [ids[0], ids[1], ids[3]];
    assert_eq!(s.doc().unwrap().selection.objects, kept);
    s.execute("edit.undo", &json!({})).unwrap();
    for (k, &id) in ids.iter().enumerate() {
        assert_eq!(path(&s, id), before[k]);
        assert_eq!(selected_anchors(&s, id), picks[k]);
    }
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(ids[2]).is_none());
    assert_eq!(s.doc().unwrap().selection.objects, kept);
}

#[test]
fn remove_anchor_point_tool_and_delete_still_select_the_remainder_whole() {
    // Only Remove Anchor Points moves the selection on. The Delete Anchor Point tool leaves the
    // path selected whole, and so does the Delete key, so that a second Delete removes the rest.
    for command in ["path.removeAnchor", "path.deleteAnchors"] {
        let mut s = session();
        let anchors: Vec<_> = (0..4).map(|i| json!({"x": 100 * i, "y": 0})).collect();
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]]})).unwrap();
        let params = if command == "path.removeAnchor" { json!({"id": id.0, "subpath": 0, "anchor": 1}) } else { json!({}) };
        s.execute(command, &params).unwrap();
        assert!(selected_anchors(&s, id).is_empty(), "{command}");
        assert_eq!(s.doc().unwrap().selection.objects, [id], "{command}");
    }
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn convert_anchors_turns_the_selected_anchors_corner_or_smooth() {
    // The Control bar's convert buttons: one undo step each, other anchors left alone.
    let mut s = session();
    let made = s.execute("path.create", &json!({"anchors": [{"x": 100, "y": 200}, {"x": 200, "y": 100}, {"x": 300, "y": 200}]})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]]})).unwrap();
    let undo = undo_steps(&s);
    s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
    let a = path(&s, id).subpaths[0].anchors.clone();
    assert_eq!(undo_steps(&s), undo + 1);
    assert_eq!(a[1].kind, craft_geom::AnchorKind::Smooth);
    let r = 100.0 * 2f64.sqrt() / 3.0;
    assert!(near(a[1].h_in, Point::new(200.0 - r, 100.0)) && near(a[1].h_out, Point::new(200.0 + r, 100.0)), "{:?}", a[1]);
    assert!(!a[0].has_out() && !a[2].has_in(), "the neighbours keep theirs");
    // Smooth again keeps the handles; corner retracts them.
    s.execute("path.setHandle", &json!({"id": id.0, "anchor": 1, "which": "out", "x": 260, "y": 100})).unwrap();
    let h = path(&s, id).subpaths[0].anchors[1];
    s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors[1], h);
    s.execute("path.convertAnchors", &json!({"to": "corner"})).unwrap();
    let a = path(&s, id).subpaths[0].anchors[1];
    assert!(!a.has_in() && !a.has_out(), "{a:?}");
    // Anchors that are gone (a stale selection) are skipped; a bad `to` is refused.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 99], [7, 0]]})).unwrap();
    s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
    let undo = undo_steps(&s);
    assert!(s.execute("path.convertAnchors", &json!({"to": "round"})).is_err());
    assert_eq!(undo_steps(&s), undo);
}

#[test]
fn cut_at_anchors_splits_paths_and_leaves_one_end_selected() {
    // Cut Path at Selected Anchor Points: an open path becomes one path per piece, and one anchor
    // of each cut stays selected, so dragging it pulls the path apart there.
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 100}, {"x": 200, "y": 100, "in": [170, 80], "out": [230, 120]}, {"x": 300, "y": 100}, {"x": 400, "y": 100}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 2]]})).unwrap();
    let undo = undo_steps(&s);
    let made = s.execute("path.cutAtAnchors", &json!({})).unwrap();
    let ids: Vec<NodeId> = made["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(undo_steps(&s), undo + 1);
    assert_eq!((ids.len(), ids[0]), (3, id));
    let pieces: Vec<Vec<Point>> = ids.iter().map(|i| path(&s, *i).subpaths[0].anchors.iter().map(|a| a.p).collect()).collect();
    let p = |x: f64| Point::new(x, 100.0);
    assert_eq!(pieces, vec![vec![p(100.0), p(200.0)], vec![p(200.0), p(300.0)], vec![p(300.0), p(400.0)]]);
    // The curve keeps its shape: each end keeps the handle on its own side only.
    let (l, r) = (path(&s, ids[0]).subpaths[0].anchors[1], path(&s, ids[1]).subpaths[0].anchors[0]);
    assert!(l.h_in == Point::new(170.0, 80.0) && !l.has_out() && r.h_out == Point::new(230.0, 120.0) && !r.has_in(), "{l:?} {r:?}");
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!(sel.objects, vec![ids[1], ids[2]]);
    assert!(sel.anchors.values().all(|a| a.iter().eq([&(0, 0)])), "{sel:?}");
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 50})).unwrap();
    assert_eq!(path(&s, ids[0]).subpaths[0].anchors[1].p, p(200.0));
    assert_eq!(path(&s, ids[1]).subpaths[0].anchors[0].p, Point::new(200.0, 150.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paths(&s).len(), 1);
    // A closed path opens at the cut, its ends on top of each other.
    let r = rect(&mut s, 500.0, 100.0, 100.0, 100.0);
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 2]]})).unwrap();
    s.execute("path.cutAtAnchors", &json!({})).unwrap();
    let sp = &path(&s, r).subpaths[0];
    assert!(!sp.closed && sp.anchors.len() == 5 && sp.anchors[0].p == sp.anchors[4].p, "{sp:?}");
    assert_eq!(s.doc().unwrap().selection.anchors[&r].iter().collect::<Vec<_>>(), [&(0, 0)]);
    // Only the end points of an open path selected: nothing to cut.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]]})).unwrap();
    let undo = undo_steps(&s);
    assert!(s.execute("path.cutAtAnchors", &json!({})).is_err());
    assert_eq!(undo_steps(&s), undo);
}

#[test]
fn cut_at_anchors_paths_have_their_strokes_centered() {
    // Every path the cut makes keeps the source's fill and strokes, every stroke centered, in one
    // undo step; a path whose anchors were not selected keeps its strokes.
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 400, "y": 100}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    let open = side_strokes(&mut s, id);
    let r = rect(&mut s, 500.0, 100.0, 100.0, 100.0);
    let closed = side_strokes(&mut s, r);
    let other = rect(&mut s, 100.0, 300.0, 100.0, 100.0);
    let untouched = side_strokes(&mut s, other);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 2]]})).unwrap();
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 2]], "mode": "add"})).unwrap();
    assert_eq!(s.doc().unwrap().selection.anchors.len(), 2);
    let undo = undo_steps(&s);
    let made = s.execute("path.cutAtAnchors", &json!({})).unwrap();
    let ids: Vec<NodeId> = made["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(undo_steps(&s), undo + 1);
    assert_eq!(ids.len(), 4, "three pieces and the opened rectangle");
    for i in &ids {
        let want = if *i == r { centered(&closed) } else { centered(&open) };
        assert_eq!(appearance(&s, *i), want, "{i:?}");
    }
    assert_eq!(appearance(&s, other), untouched);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((appearance(&s, id), appearance(&s, r)), (open.clone(), closed.clone()), "undo");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((appearance(&s, id), appearance(&s, r)), (centered(&open), centered(&closed)), "redo");
    // A cut member of a compound path: the compound path's strokes, which it shows, are centered.
    let a = rect(&mut s, 100.0, 450.0, 100.0, 100.0);
    let b = rect(&mut s, 125.0, 475.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = s.doc().unwrap().selection.objects[0];
    let before = side_strokes(&mut s, compound);
    let members: Vec<NodeId> = match &s.doc().unwrap().doc.node(compound).unwrap().kind {
        NodeKind::Compound { children, .. } => children.iter().map(|c| c.id).collect(),
        k => panic!("not a compound path: {k:?}"),
    };
    let held = path(&s, members[1]);
    s.execute("select.anchors", &json!({"id": members[0].0, "anchors": [[0, 2]]})).unwrap();
    s.execute("path.cutAtAnchors", &json!({})).unwrap();
    assert!(!path(&s, members[0]).subpaths[0].closed);
    assert_eq!(path(&s, members[1]), held, "the other member keeps its shape");
    assert_eq!(appearance(&s, compound), centered(&before), "compound path");
}

#[test]
fn modified_segment_clicks_edit_only_the_target_and_undo_once() {
    let mut s = session();
    let v = view();
    let other = rect(&mut s, 420.0, 210.0, 50.0, 60.0);
    let id = NodeId(
        s.execute(
            "path.create",
            &json!({"anchors": [
                {"x": 60, "y": 100, "out": [95, 80]},
                {"x": 180, "y": 100, "in": [145, 50], "out": [215, 150], "smooth": true},
                {"x": 300, "y": 100, "in": [265, 150], "out": [335, 50], "smooth": true},
                {"x": 420, "y": 100, "in": [385, 80]}
            ]}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("paint.setStroke", &json!({"color": "#143f7d"})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.select_tool("directSelection", v).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let geometry = path(&s, id).subpaths[0].clone();
    let undo = undo_steps(&s);
    let pos = (240.0, 137.5);
    let event = |kind, mods| PointerEvent::new(kind, pos.0, pos.1).with_mods(mods);
    let straighten = Mods { alt: true, shift: true, ..Mods::default() };
    let delete = Mods { alt: true, cmd: true, ..Mods::default() };

    s.pointer(&event(PointerKind::Move, straighten), v).unwrap();
    assert!(s.overlays(v).iter().any(|overlay| match overlay {
        vectorcraft_tools::Overlay::Path { path, .. } => path.segments().eq([craft_geom::PathSeg::Cubic(geometry.segment(1))]),
        _ => false,
    }));
    s.pointer(&event(PointerKind::Down, straighten), v).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    s.pointer(&PointerEvent::new(PointerKind::Drag, pos.0 + 1.0, pos.1).with_mods(straighten), v).unwrap();
    assert_eq!(s.doc().unwrap().doc, before, "movement below the drag threshold still waits for release");
    s.pointer(&event(PointerKind::Up, straighten), v).unwrap();
    let straightened = &path(&s, id).subpaths[0];
    assert!(straightened.segment_is_line(1));
    for neighbor in [0, 2] {
        assert_eq!(straightened.segment(neighbor), geometry.segment(neighbor));
    }
    assert_eq!(straightened.anchors[1].kind, geometry.anchors[1].kind);
    assert_eq!(straightened.anchors[2].kind, geometry.anchors[2].kind);
    assert_eq!(s.doc().unwrap().selection.objects, [other]);
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);

    s.pointer(&event(PointerKind::Down, delete), v).unwrap();
    s.pointer(&event(PointerKind::Up, delete), v).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.node(other).is_some());
    assert_eq!(st.selection.objects.len(), 2);
    let surviving: Vec<_> = st.selection.objects.iter().map(|id| path(&s, *id).subpaths[0].segment(0)).collect();
    assert_eq!(surviving, [geometry.segment(0), geometry.segment(2)]);
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection.objects, [other]);

    for (mods, copy_count) in [(delete, 1), (straighten, 2)] {
        let drag = |kind| PointerEvent::new(kind, pos.0 + 32.0, pos.1).with_mods(mods);
        s.pointer(&event(PointerKind::Down, mods), v).unwrap();
        s.pointer(&drag(PointerKind::Drag), v).unwrap();
        let copies: Vec<_> = paths(&s).into_iter().filter(|(id, _)| before.node(*id).is_none()).collect();
        assert_eq!(copies.len(), copy_count, "the normal selection gesture determines which objects are copied");
        let (copy, copied_path) = copies.iter().find(|(_, path)| path.subpaths[0].anchors.iter().any(|a| a.has_in() || a.has_out())).unwrap();
        let mut expected = PathData::single(geometry.clone());
        for anchor in &mut expected.subpaths[0].anchors {
            *anchor = anchor.transform(craft_geom::Affine::translate((32.0, 0.0)));
        }
        assert_eq!(*copied_path, expected, "the first drag must apply the full requested displacement");
        assert_eq!(path(&s, id).subpaths[0], geometry, "the original stays intact during the drag");
        s.pointer(&drag(PointerKind::Up), v).unwrap();
        assert_eq!(path(&s, *copy), expected, "release must keep the copy at the requested displacement");
        assert_eq!(path(&s, id).subpaths[0], geometry, "a drag must not edit the pressed segment");
        assert_eq!(undo_steps(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    }
}

#[test]
fn segment_edits_reject_ineligible_targets_without_history() {
    let mut s = session();
    let data = "M60 100 C90 20 150 20 180 100 L300 100 C300 200 60 200 60 100 Z";
    let id = NodeId(s.execute("path.create", &json!({"d": data})).unwrap()["id"].as_u64().unwrap());
    let original = path(&s, id);
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let undo = undo_steps(&s);
    for params in [
        json!({"id": id.0, "segment": 0, "operation": "unknown"}),
        json!({"id": id.0, "segment": -1, "operation": "delete"}),
        json!({"id": id.0, "operation": "delete"}),
        json!({"id": id.0, "subpath": 99, "segment": 0, "operation": "straighten"}),
    ] {
        assert!(s.execute("path.editSegment", &params).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_steps(&s), undo);
    }
    s.execute("path.editSegment", &json!({"id": id.0, "segment": 1, "operation": "straighten"})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before, "straightening a line leaves the whole document intact");
    assert_eq!(undo_steps(&s), undo, "straightening a line records no edit");
    for segment in [0, 2] {
        s.execute("path.editSegment", &json!({"id": id.0, "segment": segment, "operation": "straighten"})).unwrap();
        let result = path(&s, id);
        assert!(result.subpaths[0].segment_is_line(segment));
        let neighbor = 2 - segment;
        assert_eq!(result.subpaths[0].segment(neighbor), original.subpaths[0].segment(neighbor), "the neighboring curve survives");
        assert_eq!(undo_steps(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
    for command in ["object.lock", "object.hide"] {
        s.execute(command, &json!({"ids": [id.0]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let undo = undo_steps(&s);
        for operation in ["delete", "straighten"] {
            assert!(s.execute("path.editSegment", &json!({"id": id.0, "segment": 0, "operation": operation})).is_err());
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(s.doc().unwrap().selection, selection);
            assert_eq!(undo_steps(&s), undo);
        }
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A command between press and release must not retarget a stored segment index.
#[test]
fn modified_segment_press_cancels_after_external_anchor_insertion() {
    for mods in [Mods { alt: true, cmd: true, ..Mods::default() }, Mods { alt: true, shift: true, ..Mods::default() }] {
        let mut s = session();
        let id = NodeId(
            s.execute("path.create", &json!({"d": "M60 100 C90 20 150 20 180 100 C210 180 270 180 300 100"})).unwrap()["id"].as_u64().unwrap(),
        );
        s.execute("paint.setStroke", &json!({"color": "#143f7d"})).unwrap();
        let v = view();
        s.select_tool("directSelection", v).unwrap();
        let event = |kind| PointerEvent::new(kind, 240.0, 160.0).with_mods(mods);
        s.pointer(&event(PointerKind::Down), v).unwrap();
        s.execute("path.insertAnchor", &json!({"id": id.0, "segment": 0})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let undo = undo_steps(&s);
        s.pointer(&event(PointerKind::Up), v).unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "release must not edit a renumbered segment");
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_steps(&s), undo);
        // A fresh press resolves segment 2 from the current geometry.
        s.pointer(&event(PointerKind::Down), v).unwrap();
        s.pointer(&event(PointerKind::Up), v).unwrap();
        assert_ne!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn modified_segment_press_cancellation_never_edits_geometry() {
    let mut s = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M60 100 C90 20 150 20 180 100"})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setStroke", &json!({"color": "#143f7d"})).unwrap();
    let v = view();
    s.select_tool("directSelection", v).unwrap();
    for mods in [Mods { alt: true, cmd: true, ..Mods::default() }, Mods { alt: true, shift: true, ..Mods::default() }] {
        let before = s.doc().unwrap().doc.clone();
        let undo = undo_steps(&s);
        let down = PointerEvent::new(PointerKind::Down, 120.0, 40.0).with_mods(mods);
        // Letting go of a modifier before release cancels the edit.
        s.pointer(&down, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 120.0, 40.0), v).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        // A distant release without a Drag event must not cut the pressed segment.
        s.pointer(&down, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 152.0, 40.0).with_mods(mods), v).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        s.pointer(&down, v).unwrap();
        s.tool_key(ToolKey::Escape, mods, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 120.0, 40.0).with_mods(mods), v).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_steps(&s), undo);
        assert!(s.doc().unwrap().doc.node(id).is_some());
    }
}

/// Cutting a contour must discard only the short fragments that the cut creates.
#[test]
fn path_deletion_preserves_untouched_lone_anchor_subpaths() {
    for mode in ["target", "segments", "anchors"] {
        for contour in ["M60 100 L180 100 L300 100", "M60 100 L180 100"] {
            let mut s = session();
            let data = format!("M20 40 {contour} M500 100");
            let id = NodeId(s.execute("path.create", &json!({"d": data})).unwrap()["id"].as_u64().unwrap());
            if mode != "target" {
                let command = if mode == "segments" { "select.segments" } else { "select.anchors" };
                let params = if mode == "segments" { json!({"id": id.0, "segments": [[1, 0]]}) } else { json!({"id": id.0, "anchors": [[1, 0]]}) };
                s.execute(command, &params).unwrap();
            }
            let before = s.doc().unwrap().doc.clone();
            let original = path(&s, id);
            let undo = undo_steps(&s);
            if mode == "target" {
                let selection = s.doc().unwrap().selection.clone();
                for params in [
                    json!({"id": id.0, "subpath": 0, "segment": 0, "operation": "delete"}),
                    json!({"id": id.0, "subpath": 1, "segment": 99, "operation": "delete"}),
                ] {
                    assert!(s.execute("path.editSegment", &params).is_err());
                    assert_eq!(s.doc().unwrap().doc, before, "a refused cut changes no geometry");
                    assert_eq!(s.doc().unwrap().selection, selection);
                    assert_eq!(undo_steps(&s), undo);
                }
                s.execute("path.editSegment", &json!({"id": id.0, "subpath": 1, "segment": 0, "operation": "delete"})).unwrap();
            } else {
                s.execute("edit.clear", &json!({})).unwrap();
            }
            let result = path(&s, id);
            assert_eq!(result.subpaths.first(), original.subpaths.first(), "the preceding lone anchor survives: {mode}");
            assert_eq!(result.subpaths.last(), original.subpaths.last(), "the following lone anchor survives: {mode}");
            let surviving_segments: Vec<_> = result.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(|i| sp.segment(i))).collect();
            let expected: Vec<_> = (1..original.subpaths[1].segment_count()).map(|i| original.subpaths[1].segment(i)).collect();
            assert_eq!(
                result.subpaths.len(),
                original.subpaths.len() - 1 + usize::from(!expected.is_empty()),
                "cut-created lone anchors are discarded"
            );
            assert_eq!(surviving_segments, expected, "only the requested segment and cut-created lone anchors disappear");
            assert_eq!(undo_steps(&s), undo + 1);
            let after = s.doc().unwrap().doc.clone();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, after);
        }
    }
}

#[test]
fn direct_segment_delete_keeps_the_other_rectangle_edges_and_one_undo() {
    for initially_selected in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 200.0, 150.0);
        if !initially_selected {
            s.execute("select.none", &json!({})).unwrap();
        }
        let before = s.doc().unwrap().doc.clone();
        let original = path(&s, id).subpaths[0].clone();
        let undo = undo_steps(&s);
        drag(&mut s, "directSelection", &[(200.0, 100.0)], Mods::default());
        assert_eq!(s.doc().unwrap().doc, before, "a click never edits the document");
        assert_eq!(undo_steps(&s), undo);
        assert_eq!(s.doc().unwrap().selection.segments[&id], [(0, 0)].into());
        s.execute("edit.clear", &json!({})).unwrap();
        let after = s.doc().unwrap().doc.clone();
        let remainder = path(&s, id).subpaths[0].clone();
        assert!(!remainder.closed);
        assert_eq!(remainder.anchors.len(), 4, "the endpoints and neighboring edges survive");
        for i in 0..3 {
            assert_eq!(remainder.segment(i), original.segment(i + 1));
        }
        assert_eq!(undo_steps(&s), undo + 1);
        assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
        assert!(s.doc().unwrap().selection.anchors.is_empty() && s.doc().unwrap().selection.segments.is_empty());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection.segments[&id], [(0, 0)].into());
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, after);
        s.execute("edit.clear", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(id).is_none(), "a second Delete removes the rest");
    }
}

#[test]
fn segment_delete_preserves_curves_appearance_and_unrelated_contours() {
    let data = "M100 100C110 70 150 130 170 100C180 75 230 125 250 100C270 140 280 80 310 100C320 120 140 140 100 100Z M400 100L500 100L500 200Z";
    for closed in [false, true] {
        for cuts in [vec![0], vec![1], vec![3], vec![0, 2], vec![0, 3], vec![0, 1, 2, 3]] {
            let mut s = session();
            let id = NodeId(s.execute("path.create", &json!({"d": data})).unwrap()["id"].as_u64().unwrap());
            s.edit("Fixture", |d, _| {
                if let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind {
                    path.subpaths[0].closed = closed;
                }
                Ok(())
            })
            .unwrap();
            s.execute("paint.setStroke", &json!({"color":"#123456"})).unwrap();
            let original = path(&s, id);
            let cuts: Vec<_> = cuts.into_iter().filter(|&i| i < original.subpaths[0].segment_count()).collect();
            if cuts.is_empty() {
                continue;
            }
            let refs: Vec<_> = cuts.iter().map(|i| json!([0, i])).collect();
            s.execute("select.segments", &json!({"id":id.0,"segments":refs})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            s.execute("edit.clear", &json!({})).unwrap();
            let result = path(&s, id);
            assert_eq!(result.subpaths.last().unwrap(), original.subpaths.last().unwrap(), "the other contour stays exact");
            let expected: Vec<_> =
                (0..original.subpaths[0].segment_count()).filter(|i| !cuts.contains(i)).map(|i| original.subpaths[0].segment(i)).collect();
            let actual: Vec<_> =
                result.subpaths.iter().take(result.subpaths.len() - 1).flat_map(|sp| (0..sp.segment_count()).map(|i| sp.segment(i))).collect();
            assert_eq!(actual.len(), expected.len());
            assert!(expected.iter().all(|curve| actual.contains(curve)), "{closed} {cuts:?}");
            for sp in result.subpaths.iter().take(result.subpaths.len() - 1) {
                assert!(
                    !sp.anchors.first().unwrap().has_in() && !sp.anchors.last().unwrap().has_out(),
                    "deleted-edge handles do not remain at open endpoints"
                );
            }
            let mut restored = s.doc().unwrap().doc.clone();
            std::sync::Arc::make_mut(&mut restored).node_mut(id).unwrap().kind = before.node(id).unwrap().kind.clone();
            assert_eq!(restored, before, "only the edited path kind changes");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn segment_picks_and_deliberate_anchor_picks_delete_different_components() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 150.0);
    s.execute("select.segments", &json!({"id":id.0,"segments":[[0,0]]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    for refs in [json!([[0, 99]]), json!([[99, 0]]), json!([[-1, 0]]), json!([[0, 0.5]])] {
        assert!(s.execute("select.segments", &json!({"id":id.0,"segments":refs})).is_err());
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(s.doc().unwrap().doc, before);
    }
    s.execute("select.anchors", &json!({"id":id.0,"anchors":[[0,0],[0,1]]})).unwrap();
    assert!(s.doc().unwrap().selection.segments.is_empty());
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(path(&s, id).anchor_count(), 2, "deliberate anchor Delete keeps its existing behavior");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.segments", &json!({"id":id.0,"segments":[[0,0]]})).unwrap();
    drag(&mut s, "directSelection", &[(100.0, 100.0)], Mods::default());
    assert!(s.doc().unwrap().selection.segments.is_empty());
    assert_eq!(s.doc().unwrap().selection.anchors[&id], [(0, 0)].into(), "clicking an endpoint picks the anchor itself");
}

#[test]
fn pen_with_alt_moves_one_handle_and_converts_anchors() {
    // Discord feedback: Alt held with the Pen moves a direction handle on its own (and works as
    // the Anchor Point tool on a selected path's anchors), while a path is being drawn too.
    let alt = Mods { alt: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 200}, {"x": 200, "y": 100, "in": [150, 100], "out": [250, 100]}, {"x": 300, "y": 200}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    s.select_tool("pen", v).unwrap();
    // The handles of a path selected whole show and drag only with Show Handles When Multiple Anchors Are Selected on.
    s.prefs.show_handles_multiple_anchors = true;
    // Alt-drag the out handle: it moves alone, the in handle stays.
    assert_eq!(gesture(&mut s, &[(250.0, 100.0), (260.0, 130.0), (275.0, 165.0)], alt), 1);
    s.prefs.show_handles_multiple_anchors = false;
    assert!(!s.in_interaction());
    let a = path(&s, id).subpaths[0].anchors[1];
    assert_eq!((a.h_in, a.h_out), (Point::new(150.0, 100.0), Point::new(275.0, 165.0)));
    assert_eq!(paths(&s).len(), 1, "no new path or anchor");
    // Alt-click the anchor: a corner. Alt-drag it: new symmetric handles.
    assert_eq!(gesture(&mut s, &[(200.0, 100.0)], alt), 1);
    let a = path(&s, id).subpaths[0].anchors[1];
    assert!(!a.has_in() && !a.has_out(), "{a:?}");
    gesture(&mut s, &[(200.0, 100.0), (220.0, 100.0), (240.0, 110.0)], alt);
    let a = path(&s, id).subpaths[0].anchors[1];
    assert_eq!((a.h_in, a.h_out), (Point::new(160.0, 90.0), Point::new(240.0, 110.0)));
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 3);
    // Drawing: place a smooth point, then Alt-drag its outgoing handle; the next click goes on
    // drawing the same path.
    s.execute("select.none", &json!({})).unwrap();
    gesture(&mut s, &[(100.0, 400.0)], Mods::default());
    gesture(&mut s, &[(200.0, 400.0), (250.0, 400.0)], Mods::default());
    let new = *s.doc().unwrap().selection.objects.first().unwrap();
    gesture(&mut s, &[(250.0, 400.0), (230.0, 350.0)], alt);
    let a = path(&s, new).subpaths[0].anchors[1];
    assert_eq!((a.h_in, a.h_out), (Point::new(150.0, 400.0), Point::new(230.0, 350.0)));
    gesture(&mut s, &[(300.0, 450.0)], Mods::default());
    assert_eq!(path(&s, new).subpaths[0].anchors.len(), 3);
    assert_eq!(paths(&s).len(), 2);
}

/// The anchor's handles point opposite ways.
fn smooth(a: craft_geom::Anchor) -> bool {
    let (i, o) = (a.h_in - a.p, a.h_out - a.p);
    (i.x * o.y - i.y * o.x).abs() < 1e-6 && i.x * o.x + i.y * o.y < 0.0
}

#[test]
fn pen_with_cmd_borrows_direct_selection_and_goes_on_drawing() {
    // #494: Cmd (Ctrl) held with the Pen drags with the selection tool used last (Direct Selection
    // until one is chosen): handles, segments and anchors of the path being drawn; released, the
    // Pen goes on drawing that path. Through pointer events, so agents reach it too.
    let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
    let v = view();
    let mut s = session();
    s.select_tool("pen", v).unwrap();
    gesture(&mut s, &[(100.0, 300.0)], none);
    gesture(&mut s, &[(200.0, 300.0), (250.0, 300.0)], none);
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(s.cursor(Point::new(250.0, 300.0), none, v), vectorcraft_tools::Cursor::PenDrawing);
    assert_eq!(s.cursor(Point::new(250.0, 300.0), cmd, v), vectorcraft_tools::Cursor::ArrowHollow, "Direct Selection's");
    // The new anchor's outgoing handle: it moves, its incoming one turning with it.
    s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 300.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 260.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 260.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "pen");
    let a = path(&s, id).subpaths[0].anchors[1];
    assert!(a.h_out == Point::new(250.0, 260.0) && smooth(a), "{a:?}");
    // The segment between the two anchors bends, the smooth anchor staying smooth.
    let before = path(&s, id).subpaths[0].anchors[1].h_in;
    gesture(&mut s, &[(120.0, 300.0), (120.0, 270.0)], cmd);
    let a = path(&s, id).subpaths[0].anchors[1];
    assert!(a.h_in != before && smooth(a), "{a:?}");
    assert_eq!(s.tool_id(), "pen");
    // A plain click goes on drawing the same path.
    gesture(&mut s, &[(300.0, 350.0)], none);
    assert_eq!((paths(&s).len(), path(&s, id).subpaths[0].anchors.len()), (1, 3));
    // A Cmd-click away from the art deselects: the path is done, the next click starts another.
    gesture(&mut s, &[(600.0, 100.0)], cmd);
    gesture(&mut s, &[(400.0, 500.0)], none);
    assert_eq!(paths(&s).len(), 2);
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 3);
    // With the Selection tool chosen last, Cmd lends it.
    s.select_tool("selection", v).unwrap();
    s.select_tool("pen", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 600.0, 100.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 600.0, 100.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "pen");
    // Choosing a tool mid-gesture keeps it: the Pen doesn't come back over it.
    s.pointer(&PointerEvent::new(PointerKind::Down, 600.0, 100.0).with_mods(cmd), v).unwrap();
    s.select_tool("rectangle", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 600.0, 100.0), v).unwrap();
    assert_eq!(s.tool_id(), "rectangle");
}

#[test]
fn borrowed_direct_selection_labels_a_pen_direction_handle_on_hover() {
    let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
    let mut s = session();
    let v = view();
    s.select_tool("pen", v).unwrap();
    gesture(&mut s, &[(100.0, 300.0)], none);
    gesture(&mut s, &[(200.0, 300.0), (250.0, 300.0)], none);
    let v = ViewInfo { smart_guides: true, ..v };
    s.prefs.anchor_path_labels = true;
    s.prefs.keep_drawing_tool_during_selection_hold = true;
    let move_at = PointerEvent::new(PointerKind::Move, 250.0, 300.0);
    let label = |s: &mut Session| {
        s.overlays(v).iter().any(|o| {
            matches!(o,
                vectorcraft_tools::Overlay::Label { p, text, .. } if *p == Point::new(250.0, 300.0) && text == "handle"
            )
        })
    };
    s.pointer(&move_at, v).unwrap();
    assert!(!label(&mut s));
    s.pointer(&move_at.with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "pen", "hover does not lend the press");
    assert!(label(&mut s));
    assert_eq!(s.switch_lent_selection_tool(&cmd, true), Some("pen"));
    assert!(!label(&mut s), "switching to Selection clears the cached handle");
    s.pointer(&move_at.with_mods(cmd), v).unwrap();
    assert!(!label(&mut s));
    assert_eq!(s.switch_lent_selection_tool(&cmd, true), Some("pen"));
    s.pointer(&move_at.with_mods(cmd), v).unwrap();
    assert!(label(&mut s), "switching back and hovering picks the handle again");
    s.prefs.perspective_widget.show = !s.prefs.perspective_widget.show;
    assert!(!label(&mut s), "the old label expires when the widget changes");
    s.pointer(&move_at.with_mods(cmd), v).unwrap();
    assert!(label(&mut s));
    s.pointer(&move_at, v).unwrap();
    assert!(!label(&mut s));
    s.pointer(&move_at.with_mods(cmd), v).unwrap();
    s.tool_hover_ended(v);
    assert!(!label(&mut s));
}

/// #6123: anchors that Cmd (Ctrl) held with the Pen selects with the Direct Selection it lends are
/// what Copy and Cut take, as with Direct Selection chosen; the last anchor the Pen leaves selected
/// while drawing is not, Copy taking the whole path (#2122), nor after a Cmd gesture that picks
/// nothing.
#[test]
fn pen_cmd_selected_anchors_are_what_copy_and_cut_take() {
    let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
    let v = view();
    let mut s = session();
    s.select_tool("pen", v).unwrap();
    for x in [100.0, 200.0, 300.0, 400.0] {
        gesture(&mut s, &[(x, 300.0)], none);
    }
    let id = s.doc().unwrap().selection.objects[0];
    let pasted = |s: &mut Session| {
        let ids = s.execute("edit.paste", &json!({})).unwrap()["ids"].clone();
        let ids: Vec<NodeId> = ids.as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect();
        ids.iter().map(|i| path(s, *i).subpaths[0].anchors.len()).collect::<Vec<_>>()
    };
    // A Cmd marquee around the middle two anchors: Copy takes them and the segment between.
    gesture(&mut s, &[(150.0, 250.0), (350.0, 350.0)], cmd);
    assert_eq!(s.tool_id(), "pen");
    assert_eq!(s.doc().unwrap().selection.anchors[&id], [(0, 1), (0, 2)].into());
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(pasted(&mut s), [2]);
    // Cut takes the two anchors out of the path, as Clear does (#6361): each side keeps one
    // anchor, which makes no path, so nothing is left.
    s.execute("edit.undo", &json!({})).unwrap();
    let original = path(&s, id);
    let picked = s.doc().unwrap().selection.clone();
    s.execute("edit.cut", &json!({})).unwrap();
    let left = paths(&s);
    assert!(left.is_empty());
    assert!(s.doc().unwrap().selection.objects.is_empty());
    assert_eq!(s.clipboard.nodes.len(), 1);
    assert_eq!(s.clipboard.nodes[0].path_data().unwrap().subpaths[0].anchors, original.subpaths[0].anchors.to_vec()[1..3]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paths(&s), vec![(id, original.clone())]);
    assert_eq!(s.doc().unwrap().selection, picked);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(paths(&s), left);
    // Drawing on: the last anchor the Pen leaves selected doesn't make Copy take that anchor.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    gesture(&mut s, &[(500.0, 300.0)], none);
    assert_eq!(s.doc().unwrap().selection.anchors[&id], [(0, 4)].into());
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(pasted(&mut s), [5]);
    // A Cmd+Shift marquee over nothing picks nothing: the Pen's last anchor stays its own.
    s.execute("edit.undo", &json!({})).unwrap();
    let shift_cmd = Mods { shift: true, ..cmd };
    gesture(&mut s, &[(600.0, 500.0), (700.0, 600.0)], shift_cmd);
    assert_eq!(s.doc().unwrap().selection.anchors[&id], [(0, 4)].into());
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(pasted(&mut s), [5]);
    // The tool started afresh in the same document (another view of it) keeps a pick picked.
    s.execute("edit.undo", &json!({})).unwrap();
    gesture(&mut s, &[(150.0, 250.0), (350.0, 350.0)], cmd);
    s.reset_tool();
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(pasted(&mut s), [2]);
}

/// #6123: with the other tools, Cmd (Ctrl) lends the selection tool chosen last. Direct Selection
/// lent picks anchors, which Copy takes, as with the Curvature tool, which Cmd lends Direct
/// Selection until a selection tool is chosen; the Selection tool lent selects the path whole.
#[test]
fn cmd_selected_anchors_with_other_tools_are_what_copy_takes() {
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let copied = |tool: &str, last_selection: Option<&str>| {
        let mut s = session();
        let anchors = json!([{"x": 100, "y": 300}, {"x": 200, "y": 300}, {"x": 300, "y": 300}, {"x": 400, "y": 300}]);
        s.execute("path.create", &json!({"anchors": anchors})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        if let Some(t) = last_selection {
            s.select_tool(t, v).unwrap();
        }
        s.select_tool(tool, v).unwrap();
        gesture(&mut s, &[(150.0, 250.0), (350.0, 350.0)], cmd);
        assert_eq!(s.tool_id(), tool);
        s.execute("edit.copy", &json!({})).unwrap();
        let ids = s.execute("edit.paste", &json!({})).unwrap()["ids"].clone();
        let id = NodeId(ids[0].as_u64().unwrap());
        path(&s, id).subpaths[0].anchors.len()
    };
    assert_eq!(copied("rectangle", Some("directSelection")), 2);
    assert_eq!(copied("ellipse", Some("directSelection")), 2);
    assert_eq!(copied("curvature", None), 2);
    assert_eq!(copied("rectangle", None), 4, "the Selection tool lent selects the path whole");
}

/// #4980: Cmd/Ctrl held with the Pen drags as Direct Selection: an anchor of the path being drawn
/// moves on its own and the Pen goes on drawing that path from it; another path's straight segment
/// moves both its ends and a curved one bends; each drag is one undo step and the pointer is the
/// Pen's again once Cmd is let go. With the Selection tool used last, a Cmd drag on the path being
/// drawn moves it: the bounding box isn't shown, so its handles don't scale it to nothing.
#[test]
fn pen_cmd_drag_edits_anchors_and_segments_and_goes_on_drawing() {
    let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
    let v = view();
    let mut s = session();
    let straight = line(&mut s, 100.0, 500.0, 300.0, 500.0);
    let anchors = json!([{"x": 400, "y": 500, "out": [450, 400]}, {"x": 600, "y": 500, "in": [550, 400]}]);
    let curve = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("pen", v).unwrap();
    for x in [100.0, 200.0, 300.0] {
        gesture(&mut s, &[(x, 100.0)], none);
    }
    let id = s.doc().unwrap().selection.objects[0];
    let points = |s: &Session, id| path(s, id).subpaths[0].anchors.iter().map(|a| (a.p.x, a.p.y)).collect::<Vec<_>>();
    assert_eq!(gesture(&mut s, &[(200.0, 100.0), (205.0, 120.0), (210.0, 140.0)], cmd), 1);
    assert_eq!(points(&s, id), [(100.0, 100.0), (210.0, 140.0), (300.0, 100.0)]);
    assert_eq!(s.tool_id(), "pen");
    let pen = s.cursor(Point::new(700.0, 300.0), none, v);
    assert!(matches!(pen, vectorcraft_tools::Cursor::Pen | vectorcraft_tools::Cursor::PenDrawing), "{pen:?}");
    // The next click goes on drawing the same path from its end.
    gesture(&mut s, &[(400.0, 200.0)], none);
    assert_eq!(paths(&s).len(), 3, "no new path");
    assert_eq!(path(&s, id).subpaths[0].anchors.len(), 4);
    assert_eq!(gesture(&mut s, &[(200.0, 500.0), (200.0, 510.0), (200.0, 530.0)], cmd), 1);
    assert_eq!(points(&s, straight), [(100.0, 530.0), (300.0, 530.0)]);
    let before = path(&s, curve).subpaths[0].anchors.clone();
    assert_eq!(gesture(&mut s, &[(500.0, 425.0), (500.0, 410.0), (500.0, 380.0)], cmd), 1);
    let after = &path(&s, curve).subpaths[0].anchors;
    assert_eq!((after[0].p, after[1].p), (before[0].p, before[1].p), "the ends stay");
    assert!(after[0].h_out.y < before[0].h_out.y && after[1].h_in.y < before[1].h_in.y, "{after:?}");
    // A Cmd-click away from the art deselects: the path is done, the next click starts another.
    gesture(&mut s, &[(700.0, 300.0)], cmd);
    assert!(s.doc().unwrap().selection.is_empty());
    gesture(&mut s, &[(700.0, 50.0)], none);
    assert_eq!(paths(&s).len(), 4);
    // Selection used last, a flat path being drawn: a Cmd drag where its box's top handle would be moves it.
    s.select_tool("selection", v).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("pen", v).unwrap();
    gesture(&mut s, &[(100.0, 300.0)], none);
    gesture(&mut s, &[(300.0, 300.0)], none);
    let flat = s.doc().unwrap().selection.objects[0];
    assert_ne!(s.cursor(Point::new(200.0, 300.0), cmd, v), vectorcraft_tools::Cursor::ResizeV);
    assert_eq!(gesture(&mut s, &[(200.0, 300.0), (200.0, 320.0), (200.0, 340.0)], cmd), 1);
    assert_eq!(points(&s, flat), [(100.0, 340.0), (300.0, 340.0)]);
    assert_eq!(s.tool_id(), "pen");
}

#[test]
fn cmd_alt_lends_group_selection_while_direct_selection_is_active() {
    let (cmd, cmd_alt) = (Mods { cmd: true, ..Mods::default() }, Mods { cmd: true, alt: true, ..Mods::default() });
    let v = view();
    let mut s = session();
    // Cmd+Alt while the Pen borrows Direct Selection keeps Direct Selection (Alt is copy/subtract).
    s.select_tool("directSelection", v).unwrap();
    s.select_tool("pen", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0).with_mods(cmd_alt), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 50.0, 50.0).with_mods(cmd_alt), v).unwrap();
    assert_eq!(s.tool_id(), "pen");
    // Cmd alone still lends Direct Selection.
    s.pointer(&PointerEvent::new(PointerKind::Down, 60.0, 60.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 60.0, 60.0).with_mods(cmd), v).unwrap();
    // While Direct Selection is active, Cmd+Alt lends Group Selection for the gesture.
    s.select_tool("directSelection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 70.0, 70.0).with_mods(cmd_alt), v).unwrap();
    assert_eq!(s.tool_id(), "groupSelection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 70.0, 70.0).with_mods(cmd_alt), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    // Selection last: Cmd+Alt still lends Selection, not Group Selection.
    s.select_tool("selection", v).unwrap();
    s.select_tool("pen", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 80.0, 80.0).with_mods(cmd_alt), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 80.0, 80.0).with_mods(cmd_alt), v).unwrap();
}

#[test]
fn cmd_lends_the_selection_tool_direct_selection_or_group_selection_chosen_last() {
    // Cmd held with the Selection tool: Direct Selection takes the press until the release, so a
    // Cmd-click picks one path inside a group where a plain click picks the group.
    let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
    let v = view();
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    let group = NodeId(s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.lent_tool_id(&none), None);
    assert_eq!(s.lent_tool_id(&cmd), Some("directSelection"));
    assert_eq!(s.shown_tool_id(&cmd), "directSelection");
    assert_eq!(s.shown_tool_id(&none), "selection");
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 150.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(a) && !picked.contains(group), "the Cmd-click picks the path, not its group");
    s.execute("select.none", &json!({})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 150.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 150.0), v).unwrap();
    assert!(s.active().unwrap().selection.contains(group), "a plain click picks the group");
    // Cmd pressed once a drag is under way lends nothing: the pointer and the named tool stay.
    s.pointer(&PointerEvent::new(PointerKind::Down, 600.0, 500.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 650.0, 550.0), v).unwrap();
    assert_eq!(s.cursor(Point::new(650.0, 550.0), cmd, v), s.cursor(Point::new(650.0, 550.0), none, v));
    assert_eq!(s.shown_tool_id(&cmd), "selection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 650.0, 550.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    // Group Selection lends the Selection tool, and once chosen, is what the Selection tool borrows.
    s.select_tool("groupSelection", v).unwrap();
    assert_eq!(s.lent_tool_id(&cmd), Some("selection"));
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.lent_tool_id(&cmd), Some("groupSelection"));
    s.select_tool("directSelection", v).unwrap();
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.lent_tool_id(&cmd), Some("directSelection"));
}

#[test]
fn cmd_alt_borrows_group_selection_from_the_selection_tool() {
    let mut s = session();
    let v = view();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    let group = NodeId(s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    let cmd = Mods { cmd: true, ..Mods::default() };
    let group_keys = Mods { alt: true, ..cmd };

    assert_eq!(s.lent_tool_id(&cmd), Some("directSelection"));
    assert_eq!(s.shown_tool_id(&group_keys), "groupSelection");
    for expected in [a, group] {
        s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(group_keys), v).unwrap();
        assert_eq!(s.tool_id(), "groupSelection");
        s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 150.0).with_mods(group_keys), v).unwrap();
        assert_eq!(s.tool_id(), "selection");
        assert!(s.active().unwrap().selection.contains(expected));
        assert!(!s.behind_armed());
    }
    assert_eq!(s.lent_tool_id(&cmd), Some("directSelection"));
}

#[test]
fn a_cmd_double_click_goes_to_the_tool_the_clicks_went_to() {
    // With the Selection tool, Cmd-clicks go to Direct Selection, and so does the double-click
    // after them: it does not isolate the group as the Selection tool's double-click would.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        s.pointer(&PointerEvent::new(kind, 150.0, 150.0).with_mods(cmd), v).unwrap();
    }
    assert_eq!(s.tool_id(), "selection");
    assert_eq!(s.doc().unwrap().isolation, None, "Direct Selection's double-click does not isolate the group");
    // With Group Selection chosen last, the second click selects the group, and the double-click
    // still goes to Group Selection, as both clicks did.
    s.select_tool("groupSelection", v).unwrap();
    s.select_tool("selection", v).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        s.pointer(&PointerEvent::new(kind, 150.0, 150.0).with_mods(cmd), v).unwrap();
    }
    assert_eq!(s.doc().unwrap().isolation, None, "Group Selection's double-click does not isolate the group");
    s.execute("select.none", &json!({})).unwrap();
    // A plain double-click is the Selection tool's: it isolates the group.
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        s.pointer(&PointerEvent::new(kind, 150.0, 150.0), v).unwrap();
    }
    assert!(s.doc().unwrap().isolation.is_some());
}

#[test]
fn a_cmd_double_click_after_a_tool_switch_goes_to_the_new_tool() {
    // With the Selection tool, a Cmd-click on type goes to Direct Selection, and so does the
    // Cmd double-click after it, which edits the type. Once another tool is chosen, the
    // double-click is that tool's: Group Selection's does not edit the type.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 200, "size": 48, "text": "Type"})).unwrap()["id"].as_u64().unwrap());
    let c = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().center();
    let clicks = |s: &mut Session, then: Option<&str>| {
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("selection", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, c.x, c.y).with_mods(cmd), v).unwrap();
        }
        if let Some(tool) = then {
            s.select_tool(tool, v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::DoubleClick, c.x, c.y).with_mods(cmd), v).unwrap()
    };
    assert_eq!(clicks(&mut s, None), [UiRequest::SwitchTool("type".into())], "Direct Selection's double-click edits the type");
    assert_eq!(clicks(&mut s, Some("groupSelection")), [], "Group Selection's double-click does not");
    assert_eq!(s.tool_id(), "groupSelection");
}

#[test]
fn a_cmd_double_click_after_switching_away_and_back_goes_to_the_active_tool() {
    // A Cmd-click with the Selection tool goes to Direct Selection. After a switch to another tool
    // and back to the Selection tool, or a fresh start of the tool (another view of the document),
    // the Cmd double-click is the Selection tool's: it isolates the group.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap();
    for reset in [false, true] {
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("selection", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 150.0, 150.0).with_mods(cmd), v).unwrap();
        }
        if reset {
            s.reset_tool();
        } else {
            s.select_tool("rectangle", v).unwrap();
            s.select_tool("selection", v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 150.0, 150.0).with_mods(cmd), v).unwrap();
        assert_eq!(s.tool_id(), "selection");
        assert!(s.doc().unwrap().isolation.is_some(), "the Selection tool's double-click isolates the group (reset: {reset})");
        s.execute("object.exitIsolation", &json!({})).unwrap();
    }
}

#[test]
fn a_cmd_press_on_a_selected_object_keeps_select_behind() {
    // Over a selected object, a Cmd-click with the Selection tool after an earlier Cmd press
    // selects the object behind it; with Select Behind off, Direct Selection takes the press there
    // too.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let back = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    // The canvas shows the marks of the tool a press at the pointer takes, and the status bar and
    // the help bar name it.
    s.cursor(Point::new(200.0, 200.0), cmd, v);
    assert_eq!(s.hover_tool_id(&cmd), "selection");
    assert_eq!(s.shown_tool_id(&cmd), "selection", "the press selects behind: nothing is lent");
    s.cursor(Point::new(500.0, 500.0), cmd, v);
    assert_eq!(s.hover_tool_id(&cmd), "directSelection");
    assert_eq!(s.shown_tool_id(&cmd), "directSelection");
    // The bounding box's top middle handle, on the middle of the top segment: the press is lent.
    assert_eq!(s.hover_tool_at(Some(Point::new(200.0, 150.0)), &cmd, v), "directSelection", "on a box handle");
    // Turning Select Behind off changes what the bars name over the selection.
    s.cursor(Point::new(200.0, 200.0), cmd, v);
    s.prefs.ctrl_click_selects_behind = false;
    assert_eq!(s.shown_tool_id(&cmd), "directSelection");
    s.prefs.ctrl_click_selects_behind = true;
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(cmd), v).unwrap();
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(back) && !picked.contains(front), "the Cmd-click selects the object behind");
    // On a selected object's anchor, Direct Selection takes the press.
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 250.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 250.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    s.prefs.ctrl_click_selects_behind = false;
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
}

#[test]
fn a_cmd_press_on_a_wide_strokes_outer_half_selects_behind() {
    // Without Use Preview Bounds the bounding box leaves out the outer half of a wide stroke, which
    // the Selection tool still hits: once armed, a Cmd press there selects the object behind.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    assert!(!s.prefs.use_preview_bounds);
    let back = rect(&mut s, 50.0, 50.0, 300.0, 300.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    s.execute("stroke.set", &json!({"ids": [front.0], "weight": 40})).unwrap();
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    // 15 pt outside the path, on its stroke.
    let at = Point::new(200.0, 135.0);
    assert_eq!(s.hover_tool_at(Some(at), &cmd, v), "selection", "the press selects behind");
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(cmd), v).unwrap();
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(back) && !picked.contains(front), "the Cmd-click selects the object behind");
}

#[test]
fn a_cmd_press_on_a_lone_selected_object_is_lent() {
    // With nothing behind the selected object, there is nothing to select behind: Direct Selection
    // takes the press, also once a Cmd press has armed Select Behind.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let lone = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [lone.0]})).unwrap();
    assert_eq!(s.hover_tool_at(Some(Point::new(200.0, 200.0)), &cmd, v), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
}

#[test]
fn a_layer_effect_that_moves_art_moves_where_a_cmd_press_selects_behind() {
    // A layer effect draws the selected object 250 pt to the right of its path, over the object
    // behind it: a Cmd press where it is drawn selects behind. A drop shadow there is not hit, so
    // the press is lent. Outline view hits the path where it is, and Preview afterwards still finds
    // the moved art.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let outline = ViewInfo { outline: true, ..view() };
    let drawn = Point::new(450.0, 200.0);
    // On both rectangles' top edges, which Outline view hits, away from the box's handles.
    let path = Point::new(170.0, 150.0);
    for effect in ["distort.transform", "stylize.dropShadow"] {
        let mut s = session();
        let back = rect(&mut s, 50.0, 150.0, 700.0, 300.0);
        let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
        let layer = s.doc().unwrap().doc.layers[0].id;
        let params = if effect == "distort.transform" { json!({"moveH": 250}) } else { json!({"x": 250, "y": 0, "blur": 0}) };
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [layer.0], "item": null})).unwrap();
        arm_select_behind(&mut s, v);
        s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
        // The back rectangle is drawn moved too, so it is under both points.
        if effect == "distort.transform" {
            assert_eq!(s.hover_tool_at(Some(path), &cmd, outline), "selection", "Outline view: on the path");
            assert_eq!(s.hover_tool_at(Some(drawn), &cmd, v), "selection", "Preview: where the effect draws it");
            s.pointer(&PointerEvent::new(PointerKind::Down, drawn.x, drawn.y).with_mods(cmd), v).unwrap();
            assert_eq!(s.tool_id(), "selection");
            s.pointer(&PointerEvent::new(PointerKind::Up, drawn.x, drawn.y).with_mods(cmd), v).unwrap();
            let picked = &s.active().unwrap().selection;
            assert!(picked.contains(back) && !picked.contains(front), "the Cmd-click selects the object behind");
        } else {
            assert_eq!(s.hover_tool_at(Some(drawn), &cmd, v), "directSelection", "on the shadow");
        }
    }
}

#[test]
fn repeated_cmd_clicks_select_behind_a_group_whose_member_is_selected() {
    // The first Cmd-click on an unselected group lends Direct Selection, which selects the path
    // under the pointer. The group holds that selected path, so the next Cmd-click there selects
    // the object behind the group.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let back = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let a = rect(&mut s, 150.0, 150.0, 40.0, 40.0);
    let b = rect(&mut s, 210.0, 150.0, 40.0, 40.0);
    let group = NodeId(s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    let click = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 170.0, 170.0).with_mods(cmd), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 170.0).with_mods(cmd), v).unwrap();
    };
    click(&mut s);
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(a) && !picked.contains(group), "the first Cmd-click picks the path");
    assert_eq!(s.hover_tool_at(Some(Point::new(170.0, 170.0)), &cmd, v), "selection", "the next press selects behind");
    click(&mut s);
    // Made quickly, the two clicks are also a double-click, which neither isolates the group nor
    // changes what the second click selected, also with Cmd let go before it.
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 170.0, 170.0), v).unwrap();
    assert_eq!(s.doc().unwrap().isolation, None);
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(back) && !picked.contains(a), "the second Cmd-click selects the object behind the group");
}

/// A back rectangle under a group whose small top member lies over a large one, all three under
/// (200, 200): (back, group, large, small).
fn stacked_group(s: &mut Session) -> (NodeId, NodeId, NodeId, NodeId) {
    let back = rect(s, 100.0, 100.0, 200.0, 200.0);
    let large = rect(s, 120.0, 120.0, 160.0, 160.0);
    let small = rect(s, 170.0, 170.0, 60.0, 60.0);
    let group = NodeId(s.execute("object.group", &json!({"ids": [large.0, small.0]})).unwrap()["id"].as_u64().unwrap());
    (back, group, large, small)
}

/// A Cmd-click at (200, 200), Cmd held before and after it.
fn cmd_click(s: &mut Session, v: ViewInfo) {
    let cmd = Mods { cmd: true, ..Mods::default() };
    for kind in [PointerKind::Move, PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 200.0, 200.0).with_mods(cmd), v).unwrap();
    }
}

/// Arms Select Behind with a Cmd-click with the Selection tool on empty canvas, away from the art
/// of the tests, Cmd still held: the next Cmd-click over the selection selects behind.
fn arm_select_behind(s: &mut Session, v: ViewInfo) {
    let cmd = Mods { cmd: true, ..Mods::default() };
    s.select_tool("selection", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 900.0, 900.0).with_mods(cmd), v).unwrap();
    }
    assert!(s.behind_armed());
}

#[test]
fn cmd_clicks_step_through_the_members_of_a_group_then_behind_it() {
    // With Cmd held, the first click picks the group's top member, and each further one the object
    // under it, the group's other member included, then back to the top member.
    let v = view();
    let mut s = session();
    let (back, group, large, small) = stacked_group(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    for (i, want) in [small, large, back, small].into_iter().enumerate() {
        cmd_click(&mut s, v);
        let picked = &s.active().unwrap().selection.objects;
        assert_eq!(picked, &vec![want], "Cmd-click {}", i + 1);
        assert!(!picked.contains(&group), "Cmd-click {} picks one object", i + 1);
    }
}

#[test]
fn the_first_cmd_click_on_a_selected_group_does_not_select_behind() {
    // The first Cmd-click over the selected group is Direct Selection's: it does not select the
    // object behind the group. Clicking on with Cmd held reaches the object behind.
    let v = view();
    let mut s = session();
    let (back, group, ..) = stacked_group(&mut s);
    s.select_tool("selection", v).unwrap();
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    let cmd = Mods { cmd: true, ..Mods::default() };
    assert_eq!(s.hover_tool_at(Some(Point::new(200.0, 200.0)), &cmd, v), "directSelection", "not armed yet: the press is lent");
    cmd_click(&mut s, v);
    assert!(!s.active().unwrap().selection.contains(back), "the first Cmd-click does not select behind");
    assert_eq!(s.hover_tool_at(Some(Point::new(200.0, 200.0)), &cmd, v), "selection", "armed: the next press selects behind");
    let reached = (0..3).any(|_| {
        cmd_click(&mut s, v);
        s.active().unwrap().selection.contains(back)
    });
    assert!(reached, "further Cmd-clicks reach the object behind the group");
}

#[test]
fn letting_go_of_cmd_ends_select_behind() {
    // After a Cmd-click, Cmd let go and pressed again: the next Cmd-click is Direct Selection's
    // again, which keeps the picked member, and does not step to the one under it.
    let v = view();
    let mut s = session();
    let (_, _, large, small) = stacked_group(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    cmd_click(&mut s, v);
    assert!(s.behind_armed());
    s.pointer(&PointerEvent::new(PointerKind::Move, 200.0, 200.0), v).unwrap();
    assert!(!s.behind_armed(), "Cmd let go");
    cmd_click(&mut s, v);
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(small) && !picked.contains(large), "the Cmd-click after letting go keeps the top member");
    // Cmd let go between frames, with no pointer event, also ends it.
    cmd_click(&mut s, v);
    assert!(s.active().unwrap().selection.contains(large), "armed again: the Cmd-click steps under");
    s.hover_tool_at(Some(Point::new(200.0, 200.0)), &Mods::default(), v);
    assert!(!s.behind_armed(), "the frame found Cmd up");
    // So does a key pressed without Cmd, as the automation interface sends it.
    cmd_click(&mut s, v);
    s.tool_key(ToolKey::Tab, Mods::default(), v).unwrap();
    assert!(!s.behind_armed(), "the key came without Cmd");
    // Choosing a tool ends it too.
    cmd_click(&mut s, v);
    s.select_tool("rectangle", v).unwrap();
    s.select_tool("selection", v).unwrap();
    assert!(!s.behind_armed(), "the tool changed");
}

#[test]
fn a_double_click_after_a_selection_change_is_not_kept_for_select_behind() {
    // A double-click that follows a Cmd-click selecting behind keeps what it selected, but only
    // while the document stays as that click left it.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert!(!s.active().unwrap().selection.contains(front), "the Cmd-click selects behind");
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 200.0, 200.0), v).unwrap();
    assert!(s.doc().unwrap().isolation.is_some(), "the double-click isolates as any other");
}

#[test]
fn a_double_click_after_the_pointer_moved_away_is_not_kept_for_select_behind() {
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert!(!s.active().unwrap().selection.contains(front), "the Cmd-click selects behind");
    s.pointer(&PointerEvent::new(PointerKind::Move, 400.0, 400.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Move, 200.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 200.0, 200.0), v).unwrap();
    assert!(s.doc().unwrap().isolation.is_some(), "the double-click isolates as any other");
}

#[test]
fn a_double_click_after_a_select_behind_drag_is_not_kept_for_select_behind() {
    // A Cmd press that selects behind and then drags is not a click, also when the drag ends where
    // it began and moves nothing, so a double-click there is a double-click of its own.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let back = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 260.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert!(s.active().unwrap().selection.contains(back), "the Cmd press selects behind");
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 200.0, 200.0), v).unwrap();
    assert!(s.doc().unwrap().isolation.is_some(), "the double-click isolates as any other");
}

#[test]
fn a_double_click_after_a_select_behind_press_released_away_is_not_kept_for_select_behind() {
    // The automation interface can send the release far from the press with no drag between.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let back = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 270.0, 270.0).with_mods(cmd), v).unwrap();
    assert!(s.active().unwrap().selection.contains(back), "the Cmd press selects behind");
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 270.0, 270.0), v).unwrap();
    assert!(s.doc().unwrap().isolation.is_some(), "the double-click isolates as any other");
}

#[test]
fn a_double_click_in_the_frame_of_a_select_behind_press_keeps_what_it_selected() {
    // The second press and the double-click can come in one frame, before the release.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let back = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [back.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.doc().unwrap().isolation, None, "the double-click neither isolates nor edits");
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(front) && !picked.contains(back), "the press selects behind, back to the topmost");
}

#[test]
fn a_cmd_click_on_an_unselected_member_of_a_group_holding_the_selection_selects_that_member() {
    // Select Behind counts the members of a group one by one: with one member selected, a Cmd-click
    // on another member picks that member, not the object behind the group, also when armed. The
    // Cmd-click after it selects the object behind.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let back = rect(&mut s, 100.0, 100.0, 300.0, 200.0);
    let a = rect(&mut s, 150.0, 150.0, 40.0, 40.0);
    let b = rect(&mut s, 300.0, 150.0, 40.0, 40.0);
    s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap();
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(s.hover_tool_at(Some(Point::new(320.0, 170.0)), &cmd, v), "directSelection", "on the unselected member");
    let click = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 320.0, 170.0).with_mods(cmd), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 320.0, 170.0).with_mods(cmd), v).unwrap();
    };
    click(&mut s);
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(b) && !picked.contains(back) && !picked.contains(a), "the Cmd-click picks the member");
    click(&mut s);
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(back) && !picked.contains(b), "the next Cmd-click selects the object behind");
}

#[test]
fn a_cmd_click_on_a_selected_lines_segment_selects_behind() {
    // An open, unfilled path is only hit near its segments: a Cmd press there selects the object
    // behind it, and a Cmd press on its anchor is Direct Selection's.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    let back = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = line(&mut s, 150.0, 150.0, 250.0, 250.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    assert_eq!(s.hover_tool_at(Some(Point::new(150.0, 150.0)), &cmd, v), "directSelection", "on its anchor");
    // On the segment, away from the anchors and the bounding box's handles.
    s.pointer(&PointerEvent::new(PointerKind::Down, 180.0, 180.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    s.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 180.0).with_mods(cmd), v).unwrap();
    let picked = &s.active().unwrap().selection;
    assert!(picked.contains(back) && !picked.contains(front), "the Cmd-click selects the object behind");
}

#[test]
fn a_hovers_lend_decision_holds_only_for_the_tool_and_selection_it_was_found_for() {
    // While the view moves, the canvas reads the last hover's decision: it does not carry over to
    // another tool or another selection.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    assert_eq!(s.hover_tool_at(Some(Point::new(200.0, 200.0)), &cmd, v), "selection");
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.hover_tool_id(&cmd), "directSelection", "nothing is selected now");
    assert_eq!(s.hover_tool_at(Some(Point::new(500.0, 500.0)), &cmd, v), "directSelection");
    s.select_tool("rectangle", v).unwrap();
    assert_eq!(s.hover_tool_id(&cmd), s.lent_tool_id(&cmd).unwrap(), "the new tool's lend");
}

#[test]
fn the_marks_follow_this_frames_pointer_with_cmd_held() {
    // The canvas asks which tool's marks to draw before it asks for the cursor: the answer is for
    // the pointer where it is now, and with the pointer off the canvas, the tool Cmd lends.
    let cmd = Mods { cmd: true, ..Mods::default() };
    let v = view();
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let front = rect(&mut s, 150.0, 150.0, 100.0, 100.0);
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
    s.cursor(Point::new(200.0, 200.0), cmd, v);
    assert_eq!(s.hover_tool_id(&cmd), "selection");
    assert_eq!(s.hover_tool_at(Some(Point::new(500.0, 500.0)), &cmd, v), "directSelection", "away from the selection");
    assert_eq!(s.hover_tool_at(Some(Point::new(200.0, 200.0)), &cmd, v), "selection", "over the selection");
    assert_eq!(s.hover_tool_at(None, &cmd, v), "directSelection", "off the canvas");
    assert_eq!(s.hover_tool_id(&cmd), "directSelection", "kept while the view moves");
    assert_eq!(s.hover_tool_at(None, &Mods::default(), v), "selection", "without Cmd");
}

/// A saved hover lend decision expires when stroke trimming removes its selected hit.
#[test]
fn a_hovers_lend_decision_expires_when_stroke_trimming_changes() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let mut s = session();
    let v = ViewInfo { show_bbox: false, ..view() };
    rect(&mut s, 175.0, 125.0, 70.0, 55.0);
    let k = 30.0 * 0.552_284_749_8;
    let arc = s
        .execute(
            "path.create",
            &json!({"anchors": [
                {"x": 230, "y": 150, "out": [230, 150.0 + k]},
                {"x": 200, "y": 180, "in": [200.0 + k, 180], "out": [200.0 - k, 180]},
                {"x": 170, "y": 150, "in": [170, 150.0 + k], "out": [170, 150.0 - k]},
                {"x": 200, "y": 120, "in": [200.0 - k, 120]}
            ]}),
        )
        .unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("stroke.set", &json!({"weight": 150, "cap": "butt"})).unwrap();
    arm_select_behind(&mut s, v);
    s.execute("select.set", &json!({"ids": [arc["id"]]})).unwrap();
    let cmd = Mods { cmd: true, ..Mods::default() };
    let lobe = Point::new(214.0, 136.0);
    with_trim_inner_lobes(false, || {
        assert_eq!(s.hover_tool_at(Some(lobe), &cmd, v), "selection");
        assert_eq!(s.hover_tool_id(&cmd), "selection");
    });
    with_trim_inner_lobes(true, || {
        assert_eq!(s.hover_tool_id(&cmd), "directSelection");
        assert_eq!(s.hover_tool_at(Some(lobe), &cmd, v), "directSelection");
    });
}

#[test]
fn cmd_lends_the_selection_tool_and_its_bounding_box_to_direct_selection() {
    // #3901: with Direct Selection, Cmd held gives the Selection tool for the press: its cursor,
    // and its bounding box's handles scale the object; Direct Selection is back on the release.
    let (none, cmd) = (Mods::default(), Mods { cmd: true, ..Mods::default() });
    let v = view();
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors, "closed": true})).unwrap()["id"].as_u64().unwrap());
    s.select_tool("directSelection", v).unwrap();
    assert_eq!(s.lent_tool_id(&none), None);
    assert_eq!(s.lent_tool_id(&cmd), Some("selection"));
    // The path selected whole: the bottom-right handle scales it.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.cursor(Point::new(200.0, 200.0), cmd, v), vectorcraft_tools::Cursor::ResizeNwSe);
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    for at in [250.0, 300.0] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, at, at).with_mods(cmd), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 300.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!((b.x0 - 100.0).abs() < 1e-6 && (b.x1 - 300.0).abs() < 1e-6 && (b.y1 - 300.0).abs() < 1e-6, "{b:?}");
    // An anchor selected: a Cmd drag inside moves the whole path and the anchor stays selected.
    gesture(&mut s, &[(300.0, 300.0)], none);
    let picked = s.doc().unwrap().selection.anchors.clone();
    assert!(!picked.is_empty(), "Direct Selection picked the anchor");
    let before: Vec<_> = path(&s, id).subpaths[0].anchors.iter().map(|a| a.p).collect();
    gesture(&mut s, &[(150.0, 150.0), (160.0, 160.0), (170.0, 150.0)], cmd);
    let after: Vec<_> = path(&s, id).subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(after, before.iter().map(|p| *p + kurbo::Vec2::new(20.0, 0.0)).collect::<Vec<_>>());
    assert_eq!(s.doc().unwrap().selection.anchors, picked, "the anchor is still selected");
    assert_eq!(s.tool_id(), "directSelection");
}

#[test]
fn the_pen_drops_the_new_path_asterisk_once_a_path_is_started() {
    // The Pen's asterisk means a click starts a new path: it shows until the first anchor is
    // placed, the pen has no badge while the path is drawn, and the asterisk comes back once the
    // path is finished (Enter, or a click on the first anchor that closes it).
    use vectorcraft_tools::Cursor;
    let (none, v) = (Mods::default(), view());
    let empty = Point::new(500.0, 500.0);
    let mut s = session();
    s.select_tool("pen", v).unwrap();
    assert_eq!(s.cursor(empty, none, v), Cursor::Pen);
    gesture(&mut s, &[(100.0, 300.0)], none);
    assert_eq!(s.cursor(empty, none, v), Cursor::PenDrawing, "after the first anchor");
    gesture(&mut s, &[(200.0, 300.0)], none);
    assert_eq!(s.cursor(empty, none, v), Cursor::PenDrawing);
    s.tool_key(ToolKey::Enter, none, v).unwrap();
    assert_eq!(s.cursor(empty, none, v), Cursor::Pen, "Enter finished the path");
    gesture(&mut s, &[(100.0, 400.0)], none);
    gesture(&mut s, &[(200.0, 400.0)], none);
    gesture(&mut s, &[(150.0, 450.0)], none);
    assert_eq!(s.cursor(Point::new(100.0, 400.0), none, v), Cursor::PenClose);
    gesture(&mut s, &[(100.0, 400.0)], none);
    assert_eq!(s.cursor(empty, none, v), Cursor::Pen, "closing finished the path");
}

#[test]
fn reshaping_a_segment_keeps_smooth_anchors_smooth() {
    // #494: the anchors at the ends of a dragged segment keep their kind: a smooth one's other
    // handle turns with the moved one (at its length), a corner's stays.
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 300}, {"x": 200, "y": 300, "in": [160, 300], "out": [240, 300]}, {"x": 300, "y": 300}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    s.execute("path.reshapeSegment", &json!({"id": id.0, "segment": 0, "t": 0.5, "dx": 0, "dy": -30})).unwrap();
    let sp = &path(&s, id).subpaths[0];
    let a = sp.anchors[1];
    assert!(near(a.h_in, Point::new(160.0, 260.0)) && smooth(a), "{a:?}");
    assert!((a.h_out.distance(a.p) - 40.0).abs() < 1e-9, "its length kept");
    assert!(near(sp.anchors[0].h_out, Point::new(100.0, 260.0)) && !sp.anchors[0].has_in(), "the corner end: {:?}", sp.anchors[0]);
}

/// Both handles of segment `seg` stand at right angles to the line between its anchors, at one
/// length: that length, positive on the right of the line as it runs from the first anchor (y
/// down).
fn perpendicular_handles(sp: &craft_geom::SubPath, seg: usize) -> f64 {
    let n = sp.anchors.len();
    let (a, b) = (sp.anchors[seg], sp.anchors[(seg + 1) % n]);
    let chord = b.p - a.p;
    let normal = kurbo::Vec2::new(-chord.y, chord.x) / chord.hypot();
    let (ha, hb) = (a.h_out - a.p, b.h_in - b.p);
    assert!(ha.dot(chord).abs() < 1e-6 && hb.dot(chord).abs() < 1e-6, "at right angles: {a:?} {b:?}");
    assert!((ha.dot(normal) - hb.dot(normal)).abs() < 1e-6, "one length: {a:?} {b:?}");
    ha.dot(normal)
}

#[test]
fn shift_reshapes_a_segment_with_perpendicular_handles_of_one_length() {
    // `perpendicular` (Shift): both handles of the segment stand at right angles to the line
    // between its anchors at one length, on the side the point at t goes to, and that point lies
    // as far from the line as the moved point does.
    use kurbo::ParamCurve;
    let mut s = session();
    let reshape = |s: &mut Session, id: NodeId, seg: usize, t: f64, dx: f64, dy: f64| {
        s.execute("path.reshapeSegment", &json!({"id": id.0, "segment": seg, "t": t, "dx": dx, "dy": dy, "perpendicular": true})).unwrap();
    };
    // A straight segment: the point at 0.5 goes 30 pt up and does not follow dx sideways.
    let straight = json!([{"x": 100, "y": 300}, {"x": 200, "y": 300}, {"x": 300, "y": 300}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": straight})).unwrap()["id"].as_u64().unwrap());
    reshape(&mut s, id, 0, 0.5, 15.0, -30.0);
    let sp = &path(&s, id).subpaths[0];
    assert!((perpendicular_handles(sp, 0) + 40.0).abs() < 1e-6, "{sp:?}");
    assert!(near(sp.segment(0).eval(0.5), Point::new(150.0, 270.0)), "{:?}", sp.segment(0));
    assert!(!sp.anchors[1].has_out() && sp.segment_is_line(1), "the next segment stays straight");
    // A curved segment: its handles turn upright, and its point at 0.25 goes 10 pt further up.
    let curved = json!([{"x": 100, "y": 300, "out": [130, 280]}, {"x": 200, "y": 300, "in": [190, 250]}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": curved})).unwrap()["id"].as_u64().unwrap());
    let before = path(&s, id).subpaths[0].segment(0).eval(0.25);
    reshape(&mut s, id, 0, 0.25, 0.0, -10.0);
    let sp = &path(&s, id).subpaths[0];
    assert!(perpendicular_handles(sp, 0) < 0.0, "above the line: {sp:?}");
    assert!((sp.segment(0).eval(0.25).y - (before.y - 10.0)).abs() < 1e-6, "{:?}", sp.segment(0));
    // Pulled past the line, the handles go to its other side.
    reshape(&mut s, id, 0, 0.5, 0.0, 80.0);
    assert!(perpendicular_handles(&path(&s, id).subpaths[0], 0) > 0.0, "below the line");
}

#[test]
fn shift_reshapes_the_closing_segment_of_a_rotated_square_and_undoes() {
    // A square turned 45°: the Pen with Alt and Shift held drags its last segment, the one that
    // closes it, outward and to one side; one undo step puts it back.
    let mut s = session();
    let diamond = json!([{"x": 200, "y": 100}, {"x": 300, "y": 200}, {"x": 200, "y": 300}, {"x": 100, "y": 200}]);
    let id = NodeId(s.execute("path.create", &json!({"anchors": diamond, "closed": true})).unwrap()["id"].as_u64().unwrap());
    let original = path(&s, id);
    s.select_tool("pen", view()).unwrap();
    let alt_shift = Mods { alt: true, shift: true, ..Mods::default() };
    assert_eq!(gesture(&mut s, &[(150.0, 150.0), (140.0, 145.0), (130.0, 140.0)], alt_shift), 1);
    let sp = &path(&s, id).subpaths[0];
    let l = perpendicular_handles(sp, 3);
    assert!(l < 0.0 && sp.anchors[3].h_out.x < 100.0 && sp.anchors[0].h_in.y < 100.0, "outward: {sp:?}");
    assert!(!sp.anchors[3].has_in() && !sp.anchors[0].has_out(), "the corners' other handles stay put: {sp:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id), original);
}

#[test]
fn pen_drag_from_the_first_anchor_closes_the_path() {
    // #501: closing a path by dragging out of its first anchor flickered between a close and a new
    // path, and released at the wrong moment left the shape open. The press decides: the drag
    // shapes the closing curve, and the release closes the path wherever it ends.
    let none = Mods::default();
    let v = view();
    let mut s = session();
    s.select_tool("pen", v).unwrap();
    for (x, y) in [(100.0, 300.0), (200.0, 300.0), (200.0, 400.0)] {
        gesture(&mut s, &[(x, y)], none);
    }
    let id = s.doc().unwrap().selection.objects[0];
    let pts: Vec<(f64, f64)> = (0..=12).map(|i| (100.0 + 5.0 * f64::from(i), 300.0 - 4.0 * f64::from(i))).collect();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 300.0), v).unwrap();
    for &(x, y) in &pts[1..] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
        let p = path(&s, id);
        assert!(p.subpaths[0].closed && paths(&s).len() == 1, "closed throughout the drag, at ({x}, {y})");
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 160.0, 252.0), v).unwrap();
    assert!(!s.in_interaction());
    let sp = &path(&s, id).subpaths[0];
    assert!(sp.closed && sp.anchors.len() == 3, "{sp:?}");
    let a = sp.anchors[0];
    assert_eq!((a.h_in, a.h_out), (Point::new(40.0, 348.0), Point::new(100.0, 300.0)), "only the closing segment curves");
    assert_eq!(paths(&s).len(), 1);
    // The next click starts a new path.
    gesture(&mut s, &[(500.0, 500.0)], none);
    assert_eq!(paths(&s).len(), 2);
}

/// #6634: closing a path by dragging on its first anchor does not give that anchor symmetric
/// handles. Its incoming handle mirrors the pointer; its outgoing handle stays where it is on a
/// corner, so the first segment keeps its shape, and on a smooth anchor turns to stay in line at
/// its own length. Alt keeps the outgoing handle where it was when Alt went down, Shift keeps the
/// drag to 45° steps, and a click leaves the anchor a corner with the closing segment straight
/// into it. Each close is one undo step.
#[test]
fn pen_closing_drag_does_not_make_the_first_anchor_symmetric() {
    use craft_geom::AnchorKind;
    let (none, alt, shift) = (Mods::default(), Mods { alt: true, ..Mods::default() }, Mods { shift: true, ..Mods::default() });
    let v = view();
    // Draws a path from (100, 300), dragged out to `start` when given (a smooth anchor), through
    // (200, 200) and (300, 300), and returns it with its first anchor as drawn.
    let draw = |s: &mut Session, start: Option<(f64, f64)>| {
        s.select_tool("pen", v).unwrap();
        let first = match start {
            Some(out) => vec![(100.0, 300.0), out],
            None => vec![(100.0, 300.0)],
        };
        gesture(s, &first, none);
        gesture(s, &[(200.0, 200.0)], none);
        gesture(s, &[(300.0, 300.0)], none);
        let id = s.doc().unwrap().selection.objects[0];
        let anchor = path(s, id).subpaths[0].anchors[0];
        (id, anchor)
    };
    let first = |s: &Session, id: NodeId| {
        let sp = &path(s, id).subpaths[0];
        assert!(sp.closed, "{sp:?}");
        sp.anchors[0]
    };

    // A corner: the first segment stays straight however the drag turns.
    let mut s = session();
    let (id, before) = draw(&mut s, None);
    assert_eq!(gesture(&mut s, &[(100.0, 300.0), (80.0, 250.0), (60.0, 200.0)], none), 1, "one undo step");
    let a = first(&s, id);
    assert_eq!((a.h_in, a.h_out, a.kind), (Point::new(140.0, 400.0), before.h_out, AnchorKind::Corner), "{a:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!path(&s, id).subpaths[0].closed, "the undo opens the path again");

    // A smooth anchor: the outgoing handle turns opposite the incoming one, keeping its length 50.
    let mut s = session();
    let (id, before) = draw(&mut s, Some((150.0, 300.0)));
    assert_eq!((before.h_out, before.kind), (Point::new(150.0, 300.0), AnchorKind::Smooth));
    gesture(&mut s, &[(100.0, 300.0), (100.0, 250.0), (100.0, 200.0)], none);
    let a = first(&s, id);
    assert_eq!((a.h_in, a.kind), (Point::new(100.0, 400.0), AnchorKind::Smooth), "{a:?}");
    assert!(near(a.h_out, Point::new(100.0, 250.0)), "in line, at its own length: {a:?}");

    // Alt held from the press: a corner, its outgoing handle where it was.
    let mut s = session();
    let (id, before) = draw(&mut s, Some((150.0, 300.0)));
    gesture(&mut s, &[(100.0, 300.0), (100.0, 250.0), (100.0, 200.0)], alt);
    let a = first(&s, id);
    assert_eq!((a.h_in, a.h_out, a.kind), (Point::new(100.0, 400.0), before.h_out, AnchorKind::Corner), "{a:?}");

    // Alt pressed mid-drag: the outgoing handle stays where the drag had turned it.
    let mut s = session();
    let (id, _) = draw(&mut s, Some((150.0, 300.0)));
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 300.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 100.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 130.0, 200.0).with_mods(alt), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 130.0, 200.0).with_mods(alt), v).unwrap();
    let a = first(&s, id);
    assert_eq!((a.h_in, a.kind), (Point::new(70.0, 400.0), AnchorKind::Corner), "{a:?}");
    assert!(near(a.h_out, Point::new(100.0, 250.0)), "{a:?}");

    // Shift: the drag keeps to 45° steps (straight up here), at the pointer's distance from the
    // anchor, mirrored into the incoming handle.
    let mut s = session();
    let (id, before) = draw(&mut s, None);
    gesture(&mut s, &[(100.0, 300.0), (95.0, 250.0), (90.0, 200.0)], shift);
    let a = first(&s, id);
    assert!(near(a.h_in, Point::new(100.0, 300.0 + 10f64.hypot(100.0))) && a.h_out == before.h_out, "{a:?}");

    // A click: the closing segment comes straight in, and a smooth anchor keeps its outgoing
    // handle and becomes a corner.
    let mut s = session();
    let (id, before) = draw(&mut s, Some((150.0, 300.0)));
    assert_eq!(gesture(&mut s, &[(100.0, 300.0)], none), 1);
    let a = first(&s, id);
    assert_eq!((a.h_in, a.h_out, a.kind), (Point::new(100.0, 300.0), before.h_out, AnchorKind::Corner), "{a:?}");
}

/// Close Path's `in` moves the first anchor's incoming handle as Move Direction Handle does, and
/// `out` places its outgoing handle, making it a corner; `out` that is not [x, y] is refused.
#[test]
fn close_path_places_the_first_anchors_handles() {
    use craft_geom::AnchorKind;
    let mut s = session();
    let id = curve(&mut s);
    let a = path(&s, id).subpaths[0].anchors[0];
    assert!(a.has_out() && a.kind == AnchorKind::Corner, "{a:?}");
    for h in [json!("1, 2"), json!([1]), json!([1, "2"])] {
        refuses_with(&mut s, "path.close", &json!({"id": id.0, "out": h}), "`out` must be [x, y]");
    }
    s.execute("path.close", &json!({"id": id.0, "in": [60.0, 140.0]})).unwrap();
    let b = path(&s, id).subpaths[0].anchors[0];
    assert_eq!((b.h_in, b.h_out, b.kind), (Point::new(60.0, 140.0), a.h_out, AnchorKind::Corner), "a corner keeps its outgoing handle");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("path.close", &json!({"id": id.0, "in": [60.0, 140.0], "out": [120.0, 60.0]})).unwrap();
    let b = path(&s, id).subpaths[0].anchors[0];
    assert_eq!((b.h_in, b.h_out, b.kind), (Point::new(60.0, 140.0), Point::new(120.0, 60.0), AnchorKind::Corner));
    // `at` moves the anchor, its handles with it, before `in` is placed.
    s.execute("edit.undo", &json!({})).unwrap();
    refuses_with(&mut s, "path.close", &json!({"id": id.0, "at": "120, 90"}), "`at` must be [x, y]");
    s.execute("path.close", &json!({"id": id.0, "at": [120.0, 90.0], "in": [60.0, 140.0]})).unwrap();
    let b = path(&s, id).subpaths[0].anchors[0];
    assert_eq!((b.p, b.h_in, b.h_out), (Point::new(120.0, 90.0), Point::new(60.0, 140.0), Point::new(170.0, 90.0)), "{b:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).subpaths[0].anchors[0], a, "one undo step");
}

#[test]
fn pen_with_alt_converts_the_anchors_of_the_path_being_drawn() {
    // #504: while drawing, Alt-click on a smooth anchor of the path makes it a corner and Alt-drag
    // on a corner one pulls out smooth handles; the next click goes on drawing the path.
    let (none, alt) = (Mods::default(), Mods { alt: true, ..Mods::default() });
    let v = view();
    let mut s = session();
    s.select_tool("pen", v).unwrap();
    gesture(&mut s, &[(100.0, 300.0)], none);
    gesture(&mut s, &[(200.0, 300.0), (240.0, 300.0)], none);
    gesture(&mut s, &[(300.0, 400.0)], none);
    gesture(&mut s, &[(400.0, 300.0)], none);
    let id = s.doc().unwrap().selection.objects[0];
    assert!(smooth(path(&s, id).subpaths[0].anchors[1]));
    assert_eq!(gesture(&mut s, &[(200.0, 300.0)], alt), 1);
    let a = path(&s, id).subpaths[0].anchors[1];
    assert!(!a.has_in() && !a.has_out(), "a corner: {a:?}");
    assert_eq!(gesture(&mut s, &[(300.0, 400.0), (320.0, 400.0), (340.0, 400.0)], alt), 1);
    let a = path(&s, id).subpaths[0].anchors[2];
    assert!(smooth(a) && a.h_out == Point::new(340.0, 400.0), "smooth: {a:?}");
    gesture(&mut s, &[(500.0, 400.0)], none);
    assert_eq!((paths(&s).len(), path(&s, id).subpaths[0].anchors.len()), (1, 5));
}

/// #776: the Pen continues any open path from the end clicked, selected or not, and while drawing a
/// click on an end of another open path joins the two into one path, in one undo step, which
/// finishes it.
#[test]
fn the_pen_continues_any_open_path_and_joins_another() {
    use vectorcraft_tools::Cursor;
    let (v, none) = (view(), Mods::default());
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let b = line(&mut s, 300.0, 200.0, 400.0, 200.0);
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("pen", v).unwrap();
    assert_eq!(s.cursor(Point::new(200.0, 100.0), none, v), Cursor::PenContinue, "an end of a path that isn't selected");
    gesture(&mut s, &[(200.0, 100.0)], none);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(s.cursor(Point::new(300.0, 200.0), none, v), Cursor::PenJoin);
    assert_eq!(s.cursor(Point::new(350.0, 200.0), none, v), Cursor::PenDrawing, "the middle of the other path");
    // #1009: Use Precise Cursors makes the join pointer a crosshair too (the canvas applies `Cursor::precise`).
    assert_eq!(s.cursor(Point::new(300.0, 200.0), none, v).precise(), Cursor::Crosshair);
    assert_eq!(gesture(&mut s, &[(300.0, 200.0)], none), 1);
    let pts = |s: &Session, id| path(s, id).subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|x| (x.p.x, x.p.y))).collect::<Vec<_>>();
    assert_eq!(pts(&s, a), [(100.0, 100.0), (200.0, 100.0), (300.0, 200.0), (400.0, 200.0)]);
    assert!(s.doc().unwrap().doc.node(b).is_none() && paths(&s).len() == 1, "one path");
    // The join finished it: the next click starts a new path.
    gesture(&mut s, &[(500.0, 500.0)], none);
    assert_eq!(paths(&s).len(), 2);
    // From a path's first end, drawing goes on from there: the path is reversed.
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    s.select_tool("pen", v).unwrap();
    gesture(&mut s, &[(100.0, 100.0)], none);
    gesture(&mut s, &[(50.0, 50.0)], none);
    assert_eq!(pts(&s, a), [(400.0, 200.0), (300.0, 200.0), (200.0, 100.0), (100.0, 100.0), (50.0, 50.0)]);
}

/// #1533: two corners of a rectangle brought together by Average become one anchor on Join, in
/// one undo step; anchors that aren't on one another leave Join as it was.
#[test]
fn join_merges_the_selected_anchors_average_brought_together() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 100.0, 80.0);
    let pts = |s: &Session| path(s, r).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect::<Vec<_>>();
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    assert!(s.execute("path.join", &json!({})).is_err(), "apart: nothing to merge, and the path is closed");
    s.execute("path.average", &json!({"axis": "both"})).unwrap();
    s.execute("path.join", &json!({})).unwrap();
    assert_eq!(pts(&s), [(150.0, 100.0), (200.0, 180.0), (100.0, 180.0)]);
    assert!(path(&s, r).subpaths[0].closed);
    let sel = &s.doc().unwrap().selection;
    assert!(sel.objects == [r] && sel.anchors.is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pts(&s).len(), 4);
    // The closing pair: the first and last anchors of a closed path.
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("path.average", &json!({"axis": "both"})).unwrap();
    let before = pts(&s);
    s.execute("path.join", &json!({})).unwrap();
    assert_eq!(pts(&s), before[..3]);
}

/// `path.join {ids, ends}` joins the ends asked for, not the nearest pair; bad requests are errors.
#[test]
fn join_takes_the_paths_and_the_ends_to_join() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
    // The far ends: a's first to b's last (the nearest pair would be a's last and b's first).
    s.execute("path.join", &json!({"ids": [a.0, b.0], "ends": ["first", "last"]})).unwrap();
    let pts: Vec<(f64, f64)> = path(&s, a).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect();
    assert_eq!(pts, [(100.0, 0.0), (0.0, 0.0), (200.0, 0.0), (110.0, 0.0)]);
    let r = rect(&mut s, 0.0, 50.0, 10.0, 10.0);
    for bad in [
        json!({"ids": [a.0, a.0]}),
        json!({"ids": [a.0, 999]}),
        json!({"ids": [a.0, r.0], "ends": ["first"]}),
        json!({"ids": [a.0, b.0], "ends": ["first", "middle"]}),
        json!({"to": "round"}),
    ] {
        assert!(s.execute("path.join", &bad).is_err(), "{bad}");
    }
}

/// Average & Join (Cmd+Alt+Shift+J): the two ends meet at their midpoint and become one anchor of
/// one path, a corner or a smooth point as asked, in one undo step; from two selected paths (their
/// nearest ends) or from two direct-selected ends (the ends picked, not the nearest).
#[test]
fn average_join_meets_at_the_midpoint_as_a_corner_or_smooth_point() {
    let pts = |s: &Session, id: NodeId| path(s, id).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect::<Vec<_>>();
    for (to, picks) in [("corner", false), ("smooth", false), ("corner", true), ("smooth", true)] {
        let mut s = session();
        let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
        let b = line(&mut s, 110.0, 40.0, 200.0, 40.0);
        let want = if picks {
            // a's first and b's last, the far ends.
            s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
            s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
            [(100.0, 0.0), (100.0, 20.0), (110.0, 40.0)]
        } else {
            s.select(|_, sel| sel.set([a, b])).unwrap();
            [(0.0, 0.0), (105.0, 20.0), (200.0, 40.0)]
        };
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("path.averageJoin", &json!({ "to": to })).unwrap();
        assert_eq!(pts(&s, a), want, "{to} picks:{picks}");
        assert!(s.doc().unwrap().doc.node(b).is_none(), "b was joined into a");
        assert_eq!(s.doc().unwrap().selection.objects, [a]);
        let joined = path(&s, a).subpaths[0].anchors[1];
        let (din, dout) = (joined.h_in - joined.p, joined.h_out - joined.p);
        if to == "corner" {
            assert!(din.hypot() < 1e-9 && dout.hypot() < 1e-9, "a corner has no handles: {joined:?}");
        } else {
            assert!(din.hypot() > 1.0 && dout.hypot() > 1.0 && din.cross(dout).abs() < 1e-6 && din.dot(dout) < 0.0, "smooth: {joined:?}");
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(pts(&s, a), [(0.0, 0.0), (100.0, 0.0)]);
        assert_eq!(pts(&s, b), [(110.0, 40.0), (200.0, 40.0)]);
    }
}

/// Average & Join closes one open path at the midpoint of its ends, and refuses a bad `to` and a
/// selection without two open ends to join (a closed path, three paths, one picked end, a line's
/// two ends), leaving the document as it was; `ids` names the paths over the selection.
#[test]
fn average_join_closes_one_path_and_refuses_what_it_cannot_join() {
    let mut s = session();
    let v = NodeId(s.execute("path.create", &json!({"d": "M0 0 L50 100 L100 10"})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.set([v])).unwrap();
    s.execute("path.averageJoin", &json!({"to": "corner"})).unwrap();
    let pd = path(&s, v);
    assert!(pd.subpaths[0].closed);
    assert_eq!(pd.subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect::<Vec<_>>(), [(50.0, 5.0), (50.0, 100.0)]);

    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
    let c = line(&mut s, 210.0, 0.0, 300.0, 0.0);
    let r = rect(&mut s, 0.0, 50.0, 10.0, 10.0);
    let before = s.doc().unwrap().doc.clone();
    let corner = json!({"to": "corner"});
    let cases = [
        (vec![a, b], None, json!({})),
        (vec![a, b], None, json!({"to": "round"})),
        (vec![r], None, corner.clone()),
        (vec![a, b, c], None, corner.clone()),
        (vec![a], None, corner.clone()),
        (vec![r], None, json!({"to": "corner", "ids": [a.0, 999]})),
        (vec![r], None, json!({"to": "corner", "ids": [r.0, a.0]})),
        (vec![a, b], Some(json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})), corner.clone()),
        (vec![a, b], Some(json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})), corner.clone()),
    ];
    for (picked, anchors, p) in cases {
        s.select(|_, sel| sel.set(picked.clone())).unwrap();
        if let Some(anchors) = anchors {
            s.execute("select.anchors", &anchors).unwrap();
        }
        assert!(s.execute("path.averageJoin", &p).is_err(), "{picked:?} {p}");
        assert_eq!(s.doc().unwrap().doc, before, "{picked:?} {p}: nothing changed");
    }
    s.select(|_, sel| sel.set([r])).unwrap();
    s.execute("path.averageJoin", &json!({"to": "corner", "ids": [b.0, c.0]})).unwrap();
    assert_eq!(path(&s, b).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect::<Vec<_>>(), [(110.0, 0.0), (205.0, 0.0), (300.0, 0.0)]);
}

/// `path.join {ends}` on selected paths honors the requested ends, not the nearest pair.
#[test]
fn join_selected_paths_honors_ends_parameter() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
    s.select(|_, sel| sel.set([a, b])).unwrap();
    // The far ends: a's first to b's last (nearest pair would be a's last and b's first).
    s.execute("path.join", &json!({"ends": ["first", "last"]})).unwrap();
    let pts: Vec<(f64, f64)> = path(&s, a).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect();
    assert_eq!(pts, [(100.0, 0.0), (0.0, 0.0), (200.0, 0.0), (110.0, 0.0)]);
}

/// An explicit `ends` wins over a direct-selected end pair when `ids` is omitted, as on `main`.
#[test]
fn join_explicit_ends_win_over_direct_selected_end_points() {
    let pts = |s: &Session, id: NodeId| path(s, id).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect::<Vec<_>>();
    // (picked anchor of a, picked anchor of b, the ends asked for, the result they ask for)
    let cases = [
        // Picks say a's last to b's first (also the nearest pair); the ends ask for the far ends.
        (1, 0, ["first", "last"], [(100.0, 0.0), (0.0, 0.0), (200.0, 0.0), (110.0, 0.0)]),
        // Picks say a's first to b's first; the ends ask for a's last to b's first.
        (0, 0, ["last", "first"], [(0.0, 0.0), (100.0, 0.0), (110.0, 0.0), (200.0, 0.0)]),
    ];
    for (pick_a, pick_b, ends, want) in cases {
        let mut s = session();
        let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
        let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, pick_a]], "mode": "set"})).unwrap();
        s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, pick_b]], "mode": "add"})).unwrap();
        let sel_before = s.doc().unwrap().selection.anchors.clone();
        s.execute("path.join", &json!({"ends": ends})).unwrap();
        assert_eq!(pts(&s, a), want, "ends {ends:?} with a:{pick_a} b:{pick_b} picked");
        assert!(s.doc().unwrap().doc.node(b).is_none(), "b was joined into a");
        // One undo step puts both lines, and the selection they had, back.
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(pts(&s, a), [(0.0, 0.0), (100.0, 0.0)]);
        assert_eq!(pts(&s, b), [(110.0, 0.0), (200.0, 0.0)]);
        assert_eq!(s.doc().unwrap().selection.objects, vec![a, b], "the selection came back");
        assert_eq!(s.doc().unwrap().selection.anchors, sel_before, "with its direct-selected anchors");
    }
}

/// The ends asked for apply to the selection order: with b selected first, both lines reverse and b keeps its id.
#[test]
fn join_explicit_ends_follow_the_selection_order() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
    // In selection order the picks (b's first, a's last) match the ends asked for; the head reads the
    // pick map in id order (a before b), so it joins the other pair, which this pins.
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    s.execute("path.join", &json!({"ends": ["first", "last"]})).unwrap();
    let pts: Vec<(f64, f64)> = path(&s, b).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect();
    assert_eq!(pts, [(200.0, 0.0), (110.0, 0.0), (100.0, 0.0), (0.0, 0.0)], "b keeps its id and runs 200 to 0");
    assert!(s.doc().unwrap().doc.node(a).is_none(), "a was joined into b");
}

/// Two open subpaths of one path take the ends asked for, not the picked pair.
#[test]
fn join_explicit_ends_on_two_subpaths_of_one_path() {
    let mut s = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M0 0 L100 0 M200 0 L110 0"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [1, 0]], "mode": "set"})).unwrap();
    // The picks say subpath 0's last to subpath 1's first; the ends ask for subpath 1's last.
    s.execute("path.join", &json!({"ends": ["last", "last"]})).unwrap();
    let pd = path(&s, id);
    assert_eq!(pd.subpaths.len(), 1, "the two subpaths became one");
    let pts: Vec<(f64, f64)> = pd.subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect();
    assert_eq!(pts, [(0.0, 0.0), (100.0, 0.0), (110.0, 0.0), (200.0, 0.0)]);
}

/// `ends` names two paths: three open subpaths are refused, with and without a picked pair, and nothing changes.
#[test]
fn join_explicit_ends_refuses_more_than_two_open_subpaths() {
    for picks in [false, true] {
        let mut s = session();
        let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
        let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
        let c = line(&mut s, 210.0, 0.0, 300.0, 0.0);
        s.select(|_, sel| sel.set([a, b, c])).unwrap();
        if picks {
            // A picked pair cannot narrow a three-path request: two paths is what `ends` names.
            s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
            s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
        }
        let before = s.doc().unwrap().doc.clone();
        let sel_before = s.doc().unwrap().selection.objects.clone();
        let err = s.execute("path.join", &json!({"ends": ["first", "last"]})).unwrap_err();
        assert!(err.to_string().contains("exactly two paths"), "{err}");
        assert_eq!(s.doc().unwrap().doc, before, "nothing was joined");
        assert_eq!(s.doc().unwrap().selection.objects, sel_before, "the selection is unchanged");
    }
}

/// Controls: explicit `ids` take `ends` over the picks, and without `ends` the picks still decide.
#[test]
fn join_direct_selected_end_points_controls() {
    let pts = |s: &Session, id: NodeId| path(s, id).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect::<Vec<_>>();
    let pick = |s: &mut Session, a: NodeId, b: NodeId, pa: usize, pb: usize| {
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, pa]], "mode": "set"})).unwrap();
        s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, pb]], "mode": "add"})).unwrap();
    };
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
    pick(&mut s, a, b, 1, 0);
    s.execute("path.join", &json!({"ids": [a.0, b.0], "ends": ["first", "last"]})).unwrap();
    assert_eq!(pts(&s, a), [(100.0, 0.0), (0.0, 0.0), (200.0, 0.0), (110.0, 0.0)], "ids: the ends win");
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
    pick(&mut s, a, b, 0, 0);
    s.execute("path.join", &json!({})).unwrap();
    assert_eq!(pts(&s, a), [(100.0, 0.0), (0.0, 0.0), (110.0, 0.0), (200.0, 0.0)], "no ends: the picks decide");
}

/// Without `ends`, the end points picked with the direct selection are the ones joined.
#[test]
fn join_uses_the_selected_end_points() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 110.0, 0.0, 200.0, 0.0);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    s.execute("path.join", &json!({})).unwrap();
    let pts: Vec<(f64, f64)> = path(&s, a).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect();
    assert_eq!(pts, [(100.0, 0.0), (0.0, 0.0), (200.0, 0.0), (110.0, 0.0)]);
}

/// `path.join {ids, subpaths}` without `ends` computes the nearest pair within those subpaths.
#[test]
fn join_subpaths_without_ends_computes_nearest_pair() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 200.0, 0.0, 110.0, 0.0);
    // Nearest ends between a (0..100) and b (200..110) are 100 and 110.
    s.execute("path.join", &json!({"ids": [a.0, b.0], "subpaths": [0, 0]})).unwrap();
    let pts: Vec<(f64, f64)> = path(&s, a).subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect();
    assert_eq!(pts, [(0.0, 0.0), (100.0, 0.0), (110.0, 0.0), (200.0, 0.0)]);
}

/// `path.join {to}` makes the joined anchor a corner or smooth point.
#[test]
fn join_to_corner_or_smooth_sets_the_merged_anchor() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 100.0, 80.0);
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("path.average", &json!({"axis": "both"})).unwrap();
    s.execute("path.join", &json!({"to": "corner"})).unwrap();
    let a = &path(&s, r).subpaths[0].anchors[0];
    assert_eq!(a.kind, craft_geom::AnchorKind::Corner);
    assert_eq!((a.h_in, a.h_out), (a.p, a.p));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("path.average", &json!({"axis": "both"})).unwrap();
    s.execute("path.join", &json!({"to": "smooth"})).unwrap();
    let a = &path(&s, r).subpaths[0].anchors[0];
    assert_eq!(a.kind, craft_geom::AnchorKind::Smooth);
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 100.0, 0.0, 200.0, 0.0);
    s.execute("path.join", &json!({"ids": [a.0, b.0], "to": "smooth"})).unwrap();
    let j = &path(&s, a).subpaths[0].anchors[1];
    assert_eq!(j.kind, craft_geom::AnchorKind::Smooth);
}

#[test]
fn pen_with_alt_converts_the_anchors_of_a_path_in_a_selected_group() {
    // #1273: a selected group (or compound path) shows its paths' anchors, so Alt with the Pen
    // converts them as it does a selected path's, rather than starting a new path there.
    let alt = Mods { alt: true, ..Mods::default() };
    let v = view();
    for wrap in ["object.group", "object.compoundPath.make"] {
        let mut s = session();
        let anchors = json!([{"x": 100, "y": 200}, {"x": 200, "y": 100, "in": [150, 100], "out": [250, 100]}, {"x": 300, "y": 200}]);
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        s.execute(wrap, &json!({})).unwrap();
        assert!(!s.doc().unwrap().selection.objects.contains(&id), "{wrap}: the wrapper is selected, not the path");
        s.select_tool("pen", v).unwrap();
        // Alt-click the smooth anchor: a corner, in one step, and no new path.
        assert_eq!(gesture(&mut s, &[(200.0, 100.0)], alt), 1, "{wrap}");
        let a = path(&s, id).subpaths[0].anchors[1];
        assert!(!a.has_in() && !a.has_out(), "{wrap}: a corner: {a:?}");
        assert_eq!(paths(&s).len(), 1, "{wrap}: no new path");
        // Alt-drag it: smooth again.
        assert_eq!(gesture(&mut s, &[(200.0, 100.0), (220.0, 100.0), (240.0, 110.0)], alt), 1, "{wrap}");
        let a = path(&s, id).subpaths[0].anchors[1];
        assert_eq!((a.h_in, a.h_out), (Point::new(160.0, 90.0), Point::new(240.0, 110.0)), "{wrap}");
        assert_eq!(paths(&s).len(), 1, "{wrap}: no new path");
    }
}

/// #1679: a filled pencil path keeps a stroke of None; an unfilled one with no stroke gets black,
/// or it would show nothing.
#[test]
fn a_filled_pencil_path_keeps_no_stroke() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let pts = json!([[10, 10], [60, 20], [90, 80], [20, 90]]);
    let id = NodeId(s.execute("path.freehand", &json!({"points": pts, "fill": true})).unwrap()["id"].as_u64().unwrap());
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(n.appearance.stroke_paint().is_none(), "{:?}", n.appearance);
    assert!(!n.appearance.fill_paint().is_none());
    let id = NodeId(s.execute("path.freehand", &json!({"points": pts})).unwrap()["id"].as_u64().unwrap());
    assert!(!s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_paint().is_none());
}

/// Interior and endpoint deletions preserve each surviving run without adding connecting segments.
#[test]
fn open_anchor_delete_splits_runs_without_new_connections() {
    let cases = [
        (vec![3], vec![vec![0, 1, 2], vec![4, 5, 6]]),
        (vec![2, 4], vec![vec![0, 1], vec![5, 6]]),
        (vec![2, 3], vec![vec![0, 1], vec![4, 5, 6]]),
        (vec![0], vec![vec![1, 2, 3, 4, 5, 6]]),
        (vec![6], vec![vec![0, 1, 2, 3, 4, 5]]),
        (vec![0, 6], vec![vec![1, 2, 3, 4, 5]]),
        (vec![1, 3, 5], vec![]),
        (vec![0, 1, 2, 3, 4, 5, 6], vec![]),
    ];
    for (removed, expected) in cases {
        let mut s = session();
        let anchors: Vec<_> = (0..7).map(|i| json!({"x": 100 + 50 * i, "y": 100})).collect();
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        let original = path(&s, id).subpaths[0].clone();
        let refs: Vec<_> = removed.iter().map(|i| [0, *i]).collect();
        s.execute("select.anchors", &json!({"id": id.0, "anchors": refs})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let undo = undo_steps(&s);
        s.execute("edit.clear", &json!({})).unwrap();
        if expected.is_empty() {
            assert!(s.doc().unwrap().doc.node(id).is_none(), "only isolated points remain: {removed:?}");
            assert!(s.doc().unwrap().selection.objects.is_empty());
        } else {
            let pieces = &s.doc().unwrap().selection.objects;
            assert_eq!(pieces.len(), expected.len(), "deleted anchors: {removed:?}");
            assert_eq!(pieces[0], id);
            for (piece, indices) in pieces.iter().zip(&expected) {
                let result = path(&s, *piece);
                assert_eq!(result.subpaths.len(), 1);
                let sp = &result.subpaths[0];
                assert!(!sp.closed);
                assert_eq!(sp.anchors.iter().map(|a| a.p).collect::<Vec<_>>(), indices.iter().map(|&i| original.anchors[i].p).collect::<Vec<_>>());
                for (segment, pair) in indices.windows(2).enumerate() {
                    assert_eq!(sp.segment(segment), original.segment(pair[0]));
                }
            }
        }
        assert_eq!(undo_steps(&s), undo + 1);
        assert!(s.doc().unwrap().selection.anchors.is_empty() && s.doc().unwrap().selection.segments.is_empty());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
    }
}

#[test]
fn open_anchor_delete_preserves_curves_appearance_and_history() {
    let mut s = session();
    rect(&mut s, 600.0, 300.0, 30.0, 40.0);
    let data = "M100 100C120 60 180 140 200 100C220 60 280 140 300 100C320 60 380 140 400 100C420 60 480 140 500 100 M100 300L200 300L200 400Z";
    let id = NodeId(s.execute("path.create", &json!({"d": data})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setStroke", &json!({"color": "#123456"})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2]]})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let original = path(&s, id);
    let undo = undo_steps(&s);
    s.execute("path.deleteAnchors", &json!({})).unwrap();
    let result = path(&s, id);
    assert_eq!(result.subpaths.len(), 3, "two surviving runs plus the untouched contour");
    for (sp, segment) in result.subpaths[..2].iter().zip([0, 3]) {
        assert!(!sp.closed);
        assert_eq!(sp.segment_count(), 1);
        assert_eq!(sp.segment(0), original.subpaths[0].segment(segment));
        assert!(!sp.anchors.first().unwrap().has_in() && !sp.anchors.last().unwrap().has_out());
    }
    assert_eq!(result.subpaths[2], original.subpaths[1]);
    let after = s.doc().unwrap().doc.clone();
    let mut restored = after.clone();
    std::sync::Arc::make_mut(&mut restored).node_mut(id).unwrap().kind = before.node(id).unwrap().kind.clone();
    assert_eq!(restored, before, "only the edited path geometry changes");
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    assert!(s.doc().unwrap().selection.anchors.is_empty() && s.doc().unwrap().selection.segments.is_empty());
    assert_eq!(undo_steps(&s), undo + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Clear");
    assert!(s.doc().unwrap().is_dirty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert!(!s.doc().unwrap().is_dirty());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, after);
    assert!(s.doc().unwrap().is_dirty());
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_none(), "the second Delete removes the remainder");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, after);
}

#[test]
fn closed_anchor_delete_then_join_closes_with_a_line() {
    let mut s = session();
    let data = "M100 100C120 60 180 60 200 100C220 140 280 140 300 100C320 60 380 60 400 100C420 140 480 140 500 100C500 200 100 200 100 100Z";
    let id = NodeId(s.execute("path.create", &json!({"d": data})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2]]})).unwrap();
    s.execute("path.deleteAnchors", &json!({})).unwrap();
    let result = path(&s, id);
    assert_eq!(result.subpaths.len(), 1);
    let sp = &result.subpaths[0];
    assert!(!sp.closed);
    assert!(!sp.anchors.first().unwrap().has_in() && !sp.anchors.last().unwrap().has_out(), "dangling handles are cleared");
    s.execute("path.join", &json!({"ids": [id.0]})).unwrap();
    let joined = path(&s, id);
    let sp = &joined.subpaths[0];
    assert!(sp.closed);
    let closing = sp.segment(sp.segment_count() - 1);
    assert!(closing.p1 == closing.p0 && closing.p2 == closing.p3, "closing segment is a line: {closing:?}");
}

#[test]
fn open_anchor_delete_does_not_change_explicit_remove_anchors() {
    for command in ["path.removeAnchors", "path.removeAnchor"] {
        let mut s = session();
        let anchors: Vec<_> = (0..5).map(|i| json!({"x": 100 + 50 * i, "y": 100})).collect();
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2]]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let original = path(&s, id);
        let undo = undo_steps(&s);
        let params = if command == "path.removeAnchor" { json!({"id": id.0, "subpath": 0, "anchor": 2}) } else { json!({}) };
        s.execute(command, &params).unwrap();
        let result = path(&s, id);
        assert_eq!(result.subpaths.len(), 1, "{command} keeps the path connected");
        let sp = &result.subpaths[0];
        assert!(!sp.closed);
        assert_eq!(sp.segment_count(), 3);
        assert_eq!(sp.anchors.iter().map(|a| a.p).collect::<Vec<_>>(), [0, 1, 3, 4].map(|i| original.subpaths[0].anchors[i].p));
        assert_eq!(undo_steps(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

/// Baked transforms and mixed whole/partial selection survive splitting and atomic Undo/Redo.
#[test]
fn open_anchor_delete_after_transform_keeps_mixed_selection_atomic() {
    use craft_geom::Affine;
    for xf in [
        Affine::IDENTITY,
        Affine::translate((23.0, -17.0)),
        Affine::rotate(0.7),
        Affine::translate((30.0, 40.0)) * Affine::scale_non_uniform(-2.0, 0.5),
    ] {
        let mut s = session();
        let whole = rect(&mut s, 600.0, 100.0, 40.0, 30.0);
        let untouched = rect(&mut s, 600.0, 300.0, 40.0, 30.0);
        let id = NodeId(
            s.execute(
                "path.create",
                &json!({"d": "M100 100C120 60 180 140 200 100C220 60 280 140 300 100C320 60 380 140 400 100C420 60 480 140 500 100"}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        // Node::transform bakes coordinates. Deletion must not apply the transform a second time.
        s.edit("Fixture transform", |d, _| {
            d.node_mut(id).unwrap().transform(xf, false);
            Ok(())
        })
        .unwrap();
        let original = path(&s, id);
        s.execute("select.set", &json!({"ids": [whole.0]})).unwrap();
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2]], "mode": "add"})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let undo = undo_steps(&s);
        s.execute("edit.clear", &json!({})).unwrap();
        let st = s.doc().unwrap();
        assert!(st.doc.node(whole).is_none());
        assert_eq!(st.doc.node(untouched), before.node(untouched));
        let pieces = st.selection.objects.clone();
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0], id);
        for (piece, segment) in pieces.iter().zip([0, 3]) {
            let result = path(&s, *piece);
            assert_eq!(result.subpaths.len(), 1);
            let sp = &result.subpaths[0];
            assert_eq!(sp.segment_count(), 1);
            assert_eq!(sp.segment(0), original.subpaths[0].segment(segment));
        }
        assert_eq!(st.selection.objects, pieces);
        assert!(st.selection.anchors.is_empty() && st.selection.segments.is_empty());
        assert_eq!(undo_steps(&s), undo + 1);
        let after = st.doc.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, after);
        assert_eq!(s.doc().unwrap().selection.objects, pieces);
    }
}

/// Pen tool can continue drawing an open path inside a compound path and close it.
#[test]
fn compound_path_pen_continue_and_close() {
    use vectorcraft_tools::Cursor;
    let (v, none) = (view(), Mods::default());
    let mut s = session();
    let r = rect(&mut s, 50.0, 50.0, 200.0, 200.0);
    let p = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("select.set", &json!({"ids": [r.0, p.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    s.select_tool("pen", v).unwrap();
    // Hovering over the last anchor of the open member path shows PenContinue.
    assert_eq!(s.cursor(Point::new(200.0, 100.0), none, v), Cursor::PenContinue);
    // Click on the last anchor to continue drawing.
    gesture(&mut s, &[(200.0, 100.0)], none);
    // Rubber band is active, cursor over the start of the path shows PenClose.
    assert_eq!(s.cursor(Point::new(100.0, 100.0), none, v), Cursor::PenClose);
    // Add an intermediate anchor.
    gesture(&mut s, &[(200.0, 200.0)], none);
    assert_eq!(s.cursor(Point::new(100.0, 100.0), none, v), Cursor::PenClose);
    // Click on the first anchor to close the path.
    gesture(&mut s, &[(100.0, 100.0)], none);

    // Verify member path is now closed inside the compound path.
    let d = &s.doc().unwrap().doc;
    let cnode = d.node(cid).unwrap();
    let ch = cnode.children().unwrap();
    assert_eq!(ch.len(), 2);
    for child in ch {
        let pd = child.path_data().unwrap();
        assert!(pd.is_closed(), "all member paths should be closed");
    }
    // Selection should be on the compound path.
    assert_eq!(s.doc().unwrap().selection.objects, vec![cid]);
}

/// Pen tool can continue an open path inside a compound path and join another open path inside it.
#[test]
fn compound_path_pen_continue_and_join() {
    use vectorcraft_tools::Cursor;
    let (v, none) = (view(), Mods::default());
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let b = line(&mut s, 300.0, 100.0, 400.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    s.select_tool("pen", v).unwrap();
    assert_eq!(s.cursor(Point::new(200.0, 100.0), none, v), Cursor::PenContinue);
    // Continue from a's end.
    gesture(&mut s, &[(200.0, 100.0)], none);
    // Hover over b's start shows PenJoin.
    assert_eq!(s.cursor(Point::new(300.0, 100.0), none, v), Cursor::PenJoin);
    // Click on b's start to join them.
    assert_eq!(gesture(&mut s, &[(300.0, 100.0)], none), 1);

    // The two open paths are now joined into one path inside the compound path.
    let d = &s.doc().unwrap().doc;
    let cnode = d.node(cid).unwrap();
    let ch = cnode.children().unwrap();
    assert_eq!(ch.len(), 1, "joined into one path");
    let pd = ch[0].path_data().unwrap();
    assert_eq!(pd.subpaths[0].anchors.len(), 4);
    assert_eq!(s.doc().unwrap().selection.objects, vec![cid]);
}

/// Path join (Cmd+J) works on compound paths with open paths.
#[test]
fn compound_path_join_command() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let b = line(&mut s, 300.0, 100.0, 400.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    // Join with compound path selected joins its 2 open paths.
    s.execute("path.join", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let cnode = d.node(cid).unwrap();
    let ch = cnode.children().unwrap();
    assert_eq!(ch.len(), 1);
    let pd = ch[0].path_data().unwrap();
    assert!(!pd.is_closed());
    assert_eq!(pd.subpaths[0].anchors.len(), 4);
    assert_eq!(s.doc().unwrap().selection.objects, vec![cid]);

    // Joining again closes the single open path.
    s.execute("path.join", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let cnode = d.node(cid).unwrap();
    let ch = cnode.children().unwrap();
    assert_eq!(ch.len(), 1);
    assert!(ch[0].path_data().unwrap().is_closed());
}

/// Path join with direct-selected endpoints of a compound path connects those endpoints.
#[test]
fn compound_path_join_direct_selected_endpoints() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let b = line(&mut s, 300.0, 100.0, 400.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    let ch = s.doc().unwrap().doc.node(cid).unwrap().children().unwrap().clone();
    let ca = ch[0].id;
    let cb = ch[1].id;

    // Direct select endpoints: ca's first (100, 100) and cb's start (300, 100).
    s.execute("select.anchors", &json!({"id": ca.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": cb.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();

    s.execute("path.join", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    let cnode = d.node(cid).unwrap();
    let ch = cnode.children().unwrap();
    assert_eq!(ch.len(), 1);
    let pd = ch[0].path_data().unwrap();
    let pts: Vec<(f64, f64)> = pd.subpaths[0].anchors.iter().map(|x| (x.p.x, x.p.y)).collect();
    // ca's first was connected to cb's last.
    assert_eq!(pts, [(200.0, 100.0), (100.0, 100.0), (300.0, 100.0), (400.0, 100.0)]);
}

/// Explicit ids in path.join validate compound expansion and allow joining three or more paths.
#[test]
fn compound_path_join_explicit_ids_validation() {
    let mut s = session();
    let a = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    let b = line(&mut s, 300.0, 100.0, 400.0, 100.0);
    let c = line(&mut s, 500.0, 100.0, 600.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    // Multi-id join with compound containing != 1 open path (has 2) errors.
    let err = s.execute("path.join", &json!({"ids": [cid.0, c.0]})).unwrap_err();
    assert!(err.to_string().contains("must contain exactly one open path to join"));

    // Single compound id with 2 open paths resolves to 2 paths and succeeds.
    assert!(s.execute("path.join", &json!({"ids": [cid.0]})).is_ok());

    // Multi-id join with compound now containing 1 open path + another path succeeds.
    assert!(s.execute("path.join", &json!({"ids": [cid.0, c.0]})).is_ok());

    // Joining with explicit ends and > 2 paths errors.
    let x = line(&mut s, 0.0, 0.0, 10.0, 10.0);
    let y = line(&mut s, 20.0, 0.0, 30.0, 10.0);
    let z = line(&mut s, 40.0, 0.0, 50.0, 10.0);
    let err = s.execute("path.join", &json!({"ids": [x.0, y.0, z.0], "ends": ["first", "last"]})).unwrap_err();
    assert!(err.to_string().contains("`ends` applies to joining exactly two paths"));

    // Joining three or more paths joins them all.
    s.execute("path.join", &json!({"ids": [x.0, y.0, z.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let xnode = d.node(x).unwrap();
    let pd = xnode.path_data().unwrap();
    assert_eq!(pd.subpaths[0].anchors.len(), 6);
    assert!(d.node(y).is_none());
    assert!(d.node(z).is_none());
}

/// Joining the only member of a compound path into another path removes the empty compound parent.
#[test]
fn join_removes_empty_compound_parent() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 10.0, 0.0);
    let b = line(&mut s, 12.0, 0.0, 20.0, 0.0);
    // Make b into a compound path (single open path child)
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    // Join a and the compound path
    s.execute("select.set", &json!({"ids": [a.0, cid.0]})).unwrap();
    s.execute("path.join", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    // Compound path container should be removed since its only member was joined into a.
    assert!(d.node(cid).is_none());
    assert!(d.node(a).is_some());
    let pd = d.node(a).unwrap().path_data().unwrap();
    assert_eq!(pd.subpaths[0].anchors.len(), 4);
}

/// Join with three or more open paths selected joins them all into a single path (Illustrator parity).
#[test]
fn join_three_or_more_paths() {
    let mut s = session();
    // Path 1: (0, 0) -> (10, 0)
    let p1 = line(&mut s, 0.0, 0.0, 10.0, 0.0);
    // Path 2: (12, 0) -> (20, 0)
    let p2 = line(&mut s, 12.0, 0.0, 20.0, 0.0);
    // Path 3: (22, 0) -> (30, 0)
    let p3 = line(&mut s, 22.0, 0.0, 30.0, 0.0);
    // Path 4: (32, 0) -> (40, 0)
    let p4 = line(&mut s, 32.0, 0.0, 40.0, 0.0);

    s.execute("select.set", &json!({"ids": [p1.0, p2.0, p3.0, p4.0]})).unwrap();
    s.execute("path.join", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    let remaining_id = s.doc().unwrap().selection.objects[0];
    let pd = d.node(remaining_id).unwrap().path_data().unwrap();
    assert_eq!(pd.subpaths.len(), 1);
    assert!(!pd.is_closed());
    assert_eq!(pd.subpaths[0].anchors.len(), 8);
    let xs: Vec<f64> = pd.subpaths[0].anchors.iter().map(|a| a.p.x).collect();
    assert_eq!(xs, vec![0.0, 10.0, 12.0, 20.0, 22.0, 30.0, 32.0, 40.0]);
}

/// Join with compound path containing three open member paths joins them all into one.
#[test]
fn compound_path_join_three_open_members() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 10.0, 0.0);
    let b = line(&mut s, 15.0, 0.0, 25.0, 0.0);
    let c = line(&mut s, 30.0, 0.0, 40.0, 0.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    s.execute("path.join", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    let cnode = d.node(cid).unwrap();
    let ch = cnode.children().unwrap();
    assert_eq!(ch.len(), 1);
    let pd = ch[0].path_data().unwrap();
    assert!(!pd.is_closed());
    assert_eq!(pd.subpaths[0].anchors.len(), 6);
    assert_eq!(s.doc().unwrap().selection.objects, vec![cid]);
}

/// Joining one subpath of a multi-subpath node retains its other subpaths.
#[test]
fn join_multi_subpath_retains_unjoined_subpaths() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 200.0, 0.0, 300.0, 0.0);
    // Add a second open subpath to b.
    let second_sub = craft_geom::SubPath::polyline(&[Point::new(400.0, 50.0), Point::new(500.0, 50.0)], false);
    s.edit("Add Subpath", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(b).unwrap().kind {
            path.subpaths.push(second_sub);
        }
        Ok(())
    })
    .unwrap();

    // Direct-select an endpoint on a and an endpoint on b's second subpath.
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[1, 0]], "mode": "add"})).unwrap();

    s.execute("path.join", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    // Node b still exists because its first subpath was not consumed.
    assert!(d.node(b).is_some());
    let pb = d.node(b).unwrap().path_data().unwrap();
    assert_eq!(pb.subpaths.len(), 1);
    assert_eq!(pb.subpaths[0].anchors[0].p, Point::new(200.0, 0.0));

    // Node a now has the joined subpath.
    let pa = d.node(a).unwrap().path_data().unwrap();
    assert_eq!(pa.subpaths.len(), 1);
    assert_eq!(pa.subpaths[0].anchors.len(), 4);
}

/// The Pen tool does not continue or join guide paths.
#[test]
fn pen_does_not_continue_or_join_guide_paths() {
    use vectorcraft_tools::Cursor;
    let (v, none) = (view(), Mods::default());
    let mut s = session();
    let g = line(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();

    s.select_tool("pen", v).unwrap();
    // Hovering over the guide endpoint does not offer PenContinue.
    assert_ne!(s.cursor(Point::new(200.0, 100.0), none, v), Cursor::PenContinue);
}

/// Joining two open subpaths within the same path node merges them into one subpath.
#[test]
fn join_two_subpaths_of_same_path_node() {
    let mut s = session();
    let p = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let sub2 = craft_geom::SubPath::polyline(&[Point::new(150.0, 0.0), Point::new(250.0, 0.0)], false);
    s.edit("Add Subpath", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(p).unwrap().kind {
            path.subpaths.push(sub2);
        }
        Ok(())
    })
    .unwrap();

    // Direct-select anchor (0, 1) and anchor (1, 0) of the same node.
    s.execute("select.anchors", &json!({"id": p.0, "anchors": [[0, 1], [1, 0]], "mode": "set"})).unwrap();
    s.execute("path.join", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    let pd = d.node(p).unwrap().path_data().unwrap();
    assert_eq!(pd.subpaths.len(), 1);
    assert!(!pd.subpaths[0].closed);
    assert_eq!(pd.subpaths[0].anchors.len(), 4);
    assert_eq!(pd.subpaths[0].anchors[0].p, Point::new(0.0, 0.0));
    assert_eq!(pd.subpaths[0].anchors[1].p, Point::new(100.0, 0.0));
    assert_eq!(pd.subpaths[0].anchors[2].p, Point::new(150.0, 0.0));
    assert_eq!(pd.subpaths[0].anchors[3].p, Point::new(250.0, 0.0));
}

/// A path with one open two-anchor subpath per pair of points.
fn path_of_lines(s: &mut Session, lines: &[[Point; 2]]) -> NodeId {
    let p = line(s, lines[0][0].x, lines[0][0].y, lines[0][1].x, lines[0][1].y);
    let rest: Vec<_> = lines[1..].iter().map(|l| craft_geom::SubPath::polyline(l, false)).collect();
    s.edit("Add Subpaths", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(p).unwrap().kind {
            path.subpaths.extend(rest);
        }
        Ok(())
    })
    .unwrap();
    p
}

fn subpath_points(s: &Session, id: NodeId) -> Vec<Vec<Point>> {
    path(s, id).subpaths.iter().map(|sp| sp.anchors.iter().map(|a| a.p).collect()).collect()
}

/// `path.join` with the same id twice and `subpaths` joins two subpaths of one path. Here the later
/// subpath comes first, so the earlier one is removed and the joined subpath takes the later one's
/// place, the coincident junction anchors become one, and the subpath between them stays as it was.
/// One undo step brings back all three subpaths.
#[test]
fn join_of_one_path_by_ids_and_subpaths_merges_the_junction_and_keeps_the_other_subpath() {
    let mut s = session();
    let pt = Point::new;
    let p = path_of_lines(&mut s, &[[pt(100.0, 0.0), pt(110.0, 0.0)], [pt(500.0, 0.0), pt(510.0, 0.0)], [pt(0.0, 0.0), pt(100.0, 0.0)]]);
    let before = subpath_points(&s, p);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("path.join", &json!({"ids": [p.0, p.0], "subpaths": [2, 0], "ends": ["last", "first"]})).unwrap();

    assert_eq!(subpath_points(&s, p), vec![vec![pt(500.0, 0.0), pt(510.0, 0.0)], vec![pt(0.0, 0.0), pt(100.0, 0.0), pt(110.0, 0.0)]]);
    assert!(path(&s, p).subpaths.iter().all(|sp| !sp.closed));
    assert_eq!(s.doc().unwrap().selection.objects, vec![p]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(subpath_points(&s, p), before);
}

/// `path.join {ids}` takes every open subpath of the paths, as Join of the same paths selected
/// does: one path's subpaths become one, nearest ends first, and so do those of two paths.
#[test]
fn join_by_ids_joins_every_open_subpath_as_the_selection_does() {
    let pt = Point::new;
    let three = [[pt(0.0, 0.0), pt(10.0, 0.0)], [pt(50.0, 0.0), pt(60.0, 0.0)], [pt(12.0, 0.0), pt(45.0, 0.0)]];
    let along = |xs: &[f64]| vec![xs.iter().map(|&x| pt(x, 0.0)).collect::<Vec<_>>()];
    for (with_other, joined) in
        [(false, along(&[0.0, 10.0, 12.0, 45.0, 50.0, 60.0])), (true, along(&[0.0, 10.0, 12.0, 45.0, 50.0, 60.0, 70.0, 80.0, 85.0, 95.0]))]
    {
        for by_ids in [true, false] {
            let mut s = session();
            let p = path_of_lines(&mut s, &three);
            let mut ids = vec![p.0];
            if with_other {
                ids.push(path_of_lines(&mut s, &[[pt(70.0, 0.0), pt(80.0, 0.0)], [pt(85.0, 0.0), pt(95.0, 0.0)]]).0);
            }
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            let undo = s.doc().unwrap().history.undo.len();
            s.execute("path.join", &if by_ids { json!({"ids": ids}) } else { json!({}) }).unwrap();

            assert_eq!(subpath_points(&s, p), joined, "by ids: {by_ids}");
            assert!(!path(&s, p).subpaths[0].closed, "by ids: {by_ids}");
            assert_eq!(s.doc().unwrap().selection.objects, vec![p]);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

/// Join finds the nearest ends again after every merge: lines along the x axis, stored out of order
/// and every other one drawn backward, with gaps of different widths that are all shorter than a
/// line, become one path that runs along the axis.
#[test]
fn join_by_ids_joins_lines_stored_out_of_order_along_their_axis() {
    let mut x = 0.0;
    let in_place: Vec<[Point; 2]> = (0..12)
        .map(|k| {
            let start = x + 1.0 + f64::from(k * 7 % 11);
            x = start + 20.0;
            [Point::new(start, 0.0), Point::new(x, 0.0)]
        })
        .collect();
    let stored: Vec<[Point; 2]> = (0..12)
        .map(|k| {
            let [a, b] = in_place[k * 5 % 12];
            if k % 2 == 0 { [a, b] } else { [b, a] }
        })
        .collect();
    let mut s = session();
    let p = path_of_lines(&mut s, &stored);
    s.execute("path.join", &json!({"ids": [p.0]})).unwrap();
    let mut joined = subpath_points(&s, p);
    // The first stored line keeps its direction or is reversed to bring its nearest end last.
    if joined[0][0].x > joined[0][1].x {
        joined[0].reverse();
    }
    assert_eq!(joined, [in_place.concat()]);
}

/// When a merge ties the previous nearest line, Join picks the earlier line.
#[test]
fn join_by_ids_prefers_the_earlier_line_when_a_merge_ties() {
    let mut s = session();
    let pt = |x| Point::new(x, 0.0);
    let p = path_of_lines(&mut s, &[[pt(0.0), pt(10.0)], [pt(31.0), pt(50.0)], [pt(14.0), pt(20.0)], [pt(6.0), pt(30.0)]]);

    // Line 0 initially picks line 2 over line 3 at a gap of 4. Lines 1 and 3 join at a gap of 1,
    // then the merged line 1 ties line 2 at 4. Line 0 joins line 1, then reverses to join line 2.
    s.execute("path.join", &json!({"ids": [p.0]})).unwrap();
    assert_eq!(subpath_points(&s, p), [vec![pt(50.0), pt(31.0), pt(30.0), pt(6.0), pt(10.0), pt(0.0), pt(14.0), pt(20.0)]]);
}

/// Join of a path with a closed subpath between two open ones and of the two members of a compound path. The first path
/// gets the joined line and keeps its closed subpath. The joined paths and the compound path, which is empty then, are
/// removed, and one undo step brings everything back.
#[test]
fn join_by_ids_removes_the_joined_paths_and_their_empty_compound_path() {
    let mut s = session();
    let pt = |x| Point::new(x, 0.0);
    let p = path_of_lines(&mut s, &[[pt(20.0), pt(30.0)], [pt(20.0), pt(30.0)], [pt(60.0), pt(70.0)]]);
    let ring = craft_geom::SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(10.0, 50.0), Point::new(5.0, 60.0)], true);
    s.edit("Set Subpath", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(p).unwrap().kind {
            path.subpaths[1] = ring.clone();
        }
        Ok(())
    })
    .unwrap();
    let q = line(&mut s, 40.0, 0.0, 50.0, 0.0);
    let r = line(&mut s, 0.0, 0.0, 10.0, 0.0);
    s.select(|_, sel| sel.set([q, r])).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let compound = before.parent_of(q).unwrap();
    assert!(matches!(before.node(compound).unwrap().kind, NodeKind::Compound { .. }));
    assert_eq!(before.parent_of(r), Some(compound));

    s.execute("path.join", &json!({"ids": [p.0, q.0, r.0]})).unwrap();
    let joined = [70.0, 60.0, 50.0, 40.0, 30.0, 20.0, 10.0, 0.0].map(pt).to_vec();
    assert_eq!(subpath_points(&s, p), [joined, ring.anchors.iter().map(|a| a.p).collect()]);
    assert_eq!(path(&s, p).subpaths.iter().map(|sp| sp.closed).collect::<Vec<_>>(), [false, true]);
    for gone in [q, r, compound] {
        assert!(s.doc().unwrap().doc.node(gone).is_none(), "{gone:?}");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A join that takes the last paths of a compound path inside another compound path removes the inner one, and the
/// outer one too when it has no other member. The same goes for a stroke that connects two paths.
#[test]
fn a_join_removes_each_compound_path_that_it_leaves_empty() {
    for (join, single) in [("three paths", false), ("nearest ends", true), ("given ends", true), ("stroke", true)] {
        for kept in [false, true] {
            let mut s = session();
            let compound = |s: &mut Session, members: [NodeId; 2]| {
                s.select(|_, sel| sel.set(members)).unwrap();
                s.execute("object.compoundPath.make", &json!({})).unwrap();
                s.doc().unwrap().doc.parent_of(members[0]).unwrap()
            };
            let p = line(&mut s, 20.0, 0.0, 30.0, 0.0);
            let others = [line(&mut s, 0.0, 100.0, 10.0, 100.0), line(&mut s, 20.0, 100.0, 30.0, 100.0)];
            let outer = compound(&mut s, others);
            let (q, r) = (line(&mut s, 40.0, 0.0, 50.0, 0.0), line(&mut s, 0.0, 0.0, 10.0, 0.0));
            let inner = compound(&mut s, [q, r]);
            s.edit("Nest", |d, _| {
                let taken = d.remove_many(&[inner])?;
                d.insert(Some(outer), 1, (*taken[0]).clone())?;
                if single {
                    d.remove(r)?;
                }
                if !kept {
                    d.remove_many(&others)?;
                }
                Ok(())
            })
            .unwrap();
            let before = s.doc().unwrap().doc.clone();
            assert_eq!([before.parent_of(q), before.parent_of(inner)], [Some(inner), Some(outer)]);

            let (command, params) = match join {
                "three paths" => ("path.join", json!({"ids": [p.0, q.0, r.0]})),
                "nearest ends" => ("path.join", json!({"ids": [p.0, q.0]})),
                "given ends" => ("path.join", json!({"ids": [p.0, q.0], "ends": ["last", "first"]})),
                _ => (
                    "path.freehand",
                    json!({"points": [[30, 0], [35, 3], [40, 0]], "extend": {"id": p.0, "end": "end"}, "connect": {"id": q.0, "end": "start"}}),
                ),
            };
            s.execute(command, &params).unwrap();
            let case = format!("{join}, the outer compound path has other members: {kept}");
            let d = &s.doc().unwrap().doc;
            assert_eq!([q, r, inner, outer].map(|id| d.node(id).is_some()), [false, false, false, kept], "{case}");
            let left: Vec<NodeId> = d.node(outer).and_then(|n| n.children()).into_iter().flatten().map(|n| n.id).collect();
            assert_eq!(left, if kept { others.to_vec() } else { vec![] }, "{case}");
            assert_eq!(path(&s, p).bounds().unwrap().x1, 50.0, "{case}: the path of the compound path is joined on");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before, "{case}");
        }
    }
}

/// With one id, `subpaths` names the two subpaths to join, or one twice to close it; `ends` joins
/// the ends asked for when the path has exactly two open subpaths.
#[test]
fn join_of_one_id_takes_the_subpaths_and_ends_asked_for() {
    let pt = Point::new;
    let lines = [[pt(0.0, 0.0), pt(10.0, 0.0)], [pt(20.0, 0.0), pt(30.0, 0.0)], [pt(100.0, 0.0), pt(110.0, 0.0)]];
    let points = |xs: &[f64]| xs.iter().map(|&x| pt(x, 0.0)).collect::<Vec<_>>();

    let mut s = session();
    let p = path_of_lines(&mut s, &lines);
    s.execute("path.join", &json!({"ids": [p.0], "subpaths": [1, 2]})).unwrap();
    assert_eq!(subpath_points(&s, p), [points(&[0.0, 10.0]), points(&[20.0, 30.0, 100.0, 110.0])]);
    s.execute("path.join", &json!({"ids": [p.0], "ends": ["first", "last"]})).unwrap();
    assert_eq!(subpath_points(&s, p), [points(&[10.0, 0.0, 110.0, 100.0, 30.0, 20.0])]);

    let mut s = session();
    let p = path_of_lines(&mut s, &lines);
    s.execute("path.join", &json!({"ids": [p.0], "subpaths": [1, 1]})).unwrap();
    let closed: Vec<bool> = path(&s, p).subpaths.iter().map(|sp| sp.closed).collect();
    assert_eq!(closed, [false, true, false]);

    let mut s = session();
    let p = NodeId(s.execute("path.create", &json!({"d": "M10 0 L5 8 L0 0 M20 0 L30 0 M0 0 L10 0"})).unwrap()["id"].as_u64().unwrap());
    let middle = path(&s, p).subpaths[1].clone();
    s.execute("path.join", &json!({"ids": [p.0], "subpaths": [2, 0]})).unwrap();
    assert_eq!(subpath_points(&s, p), [points(&[20.0, 30.0]), vec![pt(0.0, 0.0), pt(10.0, 0.0), pt(5.0, 8.0)]]);
    let joined = path(&s, p);
    assert_eq!(joined.subpaths[0], middle);
    assert!(joined.subpaths[1].closed);
}

/// `path.join {ids}` refuses what it cannot join and leaves the document and the undo history as
/// they were. It rejects `ends` without two open subpaths, malformed `subpaths`, `subpaths` for
/// three paths, and closed or missing subpaths. It also rejects an empty ID list even with an
/// open path selected, and a compound path named together with its only open member.
#[test]
fn join_by_ids_refuses_subpaths_and_ends_that_name_no_pair() {
    let mut s = session();
    let pt = Point::new;
    let p = path_of_lines(&mut s, &[[pt(0.0, 0.0), pt(10.0, 0.0)], [pt(20.0, 0.0), pt(30.0, 0.0)]]);
    let a = line(&mut s, 0.0, 50.0, 10.0, 50.0);
    let b = line(&mut s, 0.0, 80.0, 10.0, 80.0);
    let closed = rect(&mut s, 200.0, 200.0, 20.0, 20.0);
    let closed_member = rect(&mut s, 250.0, 200.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [b.0, closed_member.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for (bad, named_subpath) in [
        (json!({"ids": [p.0, a.0], "ends": ["last", "first"]}), None),
        (json!({"ids": [a.0], "ends": ["first", "first"]}), None),
        (json!({"ids": [p.0], "subpaths": [0, 0], "ends": ["last", "first"]}), None),
        (json!({"ids": [p.0, p.0], "subpaths": [0, 0], "ends": ["last", "first"]}), None),
        (json!({"ids": [p.0, a.0, b.0], "subpaths": [0, 0]}), None),
        (json!({"ids": [p.0], "subpaths": [0]}), None),
        (json!({"ids": [p.0], "subpaths": [0, -1]}), None),
        (json!({"ids": [p.0], "subpaths": [0, 0.5]}), None),
        (json!({"ids": [p.0], "subpaths": [4_294_967_296_u64, 0]}), None),
        (json!({"ids": [p.0], "subpaths": [0, 5]}), Some((p.0, 5))),
        (json!({"ids": [closed.0], "subpaths": [0, 0]}), Some((closed.0, 0))),
        (json!({"ids": [closed.0]}), None),
        (json!({"ids": [p.0, a.0, closed.0]}), None),
        (json!({"ids": []}), None),
        (json!({"ids": [compound.0, b.0]}), None),
    ] {
        let Err(error) = s.execute("path.join", &bad) else { panic!("Join accepted {bad}") };
        if let Some((id, index)) = named_subpath {
            assert_eq!(error.to_string(), format!("subpath {index} is not an open subpath of path {id}"));
        }
        assert_eq!(s.doc().unwrap().doc, before, "{bad}");
        assert_eq!(s.doc().unwrap().selection.objects, [a], "{bad}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{bad}");
    }
}

/// Join refuses a path with more open subpaths than it joins at once, by id and selected, and the
/// menus do not offer it.
#[test]
fn join_refuses_too_many_open_subpaths_by_ids_and_selection() {
    let mut s = session();
    let lines = vec![[Point::new(0.0, 0.0), Point::new(10.0, 0.0)]; 20_001];
    let p = path_of_lines(&mut s, &lines);
    s.execute("select.set", &json!({"ids": [p.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    assert!(crate::cmd::can_join_selection(&s).is_err(), "the menus do not offer Join");

    for params in [json!({"ids": [p.0]}), json!({})] {
        assert!(s.execute("path.join", &params).is_err(), "{params}");
        let state = s.doc().unwrap();
        assert_eq!(state.doc, before, "{params}");
        assert_eq!(state.selection.objects, vec![p], "{params}");
        assert_eq!(state.history.undo.len(), undo, "{params}");
    }
}

/// With both ends of one open subpath direct-selected, Join closes that subpath and leaves the
/// other open subpath of the same path as it is, instead of joining the two.
#[test]
fn join_with_both_ends_of_one_subpath_selected_closes_that_subpath() {
    let mut s = session();
    let pt = Point::new;
    let p = path_of_lines(&mut s, &[[pt(0.0, 0.0), pt(100.0, 0.0)], [pt(0.0, 50.0), pt(100.0, 50.0)]]);
    s.execute("select.anchors", &json!({"id": p.0, "anchors": [[1, 0], [1, 1]], "mode": "set"})).unwrap();
    s.execute("path.join", &json!({})).unwrap();

    assert_eq!(subpath_points(&s, p), vec![vec![pt(0.0, 0.0), pt(100.0, 0.0)], vec![pt(0.0, 50.0), pt(100.0, 50.0)]]);
    let pd = path(&s, p);
    assert!(!pd.subpaths[0].closed, "the other subpath stays open");
    assert!(pd.subpaths[1].closed, "the subpath with both ends selected is closed");
}

/// With both ends of one line selected and only the first end of another, Join takes the nearest
/// pair of selected ends: the second line's unselected end is nearer but is not joined.
#[test]
fn join_with_both_ends_of_one_line_selected_takes_the_nearest_selected_pair() {
    let mut s = session();
    let pt = Point::new;
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 300.0, 0.0, 105.0, 0.0);
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("path.join", &json!({})).unwrap();

    let joined = paths(&s);
    assert_eq!(joined.len(), 1, "{joined:?}");
    let pts: Vec<Point> = joined[0].1.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(pts, vec![pt(0.0, 0.0), pt(100.0, 0.0), pt(300.0, 0.0), pt(105.0, 0.0)]);
}

/// Direct-selecting 2 open endpoints in a complex compound path with multiple open segments joins only those 2.
#[test]
fn join_complex_compound_path_direct_endpoints() {
    let mut s = session();
    let c1 = line(&mut s, 0.0, 0.0, 50.0, 0.0);
    let c2 = line(&mut s, 100.0, 0.0, 150.0, 0.0);
    let c3 = line(&mut s, 200.0, 0.0, 250.0, 0.0);

    s.execute("select.set", &json!({"ids": [c1.0, c2.0, c3.0]})).unwrap();
    let comp = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    // Direct-select the end of c1 and the start of c3.
    s.execute("select.anchors", &json!({"id": c1.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": c3.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();

    s.execute("path.join", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    let comp_node = d.node(comp).unwrap();
    let children = comp_node.children().unwrap();
    // c3 was joined into c1, c2 remains untouched. Total 2 children in compound.
    assert_eq!(children.len(), 2);
    let joined = children.iter().find(|c| c.id == c1).unwrap().path_data().unwrap();
    assert_eq!(joined.subpaths.len(), 1);
    assert_eq!(joined.subpaths[0].anchors.len(), 4);
    assert_eq!(joined.subpaths[0].anchors[0].p, Point::new(0.0, 0.0));
    assert_eq!(joined.subpaths[0].anchors[1].p, Point::new(50.0, 0.0));
    assert_eq!(joined.subpaths[0].anchors[2].p, Point::new(200.0, 0.0));
    assert_eq!(joined.subpaths[0].anchors[3].p, Point::new(250.0, 0.0));

    let intact = children.iter().find(|c| c.id == c2).unwrap().path_data().unwrap();
    assert_eq!(intact.subpaths.len(), 1);
    assert_eq!(intact.subpaths[0].anchors.len(), 2);
}

/// Continuing a complex compound path with the Pen tool begins at the exact clicked anchor and joins to another open segment.
#[test]
fn pen_continue_and_join_specific_open_subpath_in_compound() {
    let v = view();
    let mut s = session();
    let c1 = line(&mut s, 10.0, 100.0, 60.0, 100.0);
    let c2 = line(&mut s, 10.0, 200.0, 60.0, 200.0);
    s.execute("select.set", &json!({"ids": [c1.0, c2.0]})).unwrap();
    let comp = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());

    s.select_tool("pen", v).unwrap();
    // Click at the end of c1 (60, 100) to continue drawing c1.
    s.pointer(&PointerEvent::new(PointerKind::Down, 60.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 60.0, 100.0), v).unwrap();

    // Now click at the start of c2 (10, 200) to join c1 and c2.
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 10.0, 200.0), v).unwrap();

    let d = &s.doc().unwrap().doc;
    let comp_node = d.node(comp).unwrap();
    let children = comp_node.children().unwrap();
    assert_eq!(children.len(), 1);
    let pd = children[0].path_data().unwrap();
    assert_eq!(pd.subpaths[0].anchors.len(), 4);
    assert_eq!(pd.subpaths[0].anchors[0].p, Point::new(10.0, 100.0));
    assert_eq!(pd.subpaths[0].anchors[1].p, Point::new(60.0, 100.0));
    assert_eq!(pd.subpaths[0].anchors[2].p, Point::new(10.0, 200.0));
    assert_eq!(pd.subpaths[0].anchors[3].p, Point::new(60.0, 200.0));
}

#[test]
fn join_rejects_ends_with_more_than_two_paths() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    let c = rect(&mut s, 70.0, 10.0, 20.0, 20.0);
    let err = s.execute("path.join", &json!({"ids": [a.0, b.0, c.0], "ends": ["first", "last"]})).unwrap_err();
    assert!(err.to_string().contains("`ends` applies to joining exactly two paths"));
}

#[test]
fn join_removes_empty_compound_when_last_member_joined() {
    let mut s = session();
    let p1 = NodeId(s.execute("path.create", &json!({"d": "M10 10 L50 10"})).unwrap()["id"].as_u64().unwrap());
    let p2 = NodeId(s.execute("path.create", &json!({"d": "M60 10 L100 10"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [p2.0]})).unwrap();
    let comp = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert!(matches!(s.doc().unwrap().doc.node(comp).unwrap().kind, NodeKind::Compound { .. }));
    // Join p1 and compound containing p2
    s.execute("path.join", &json!({"ids": [p1.0, comp.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(comp).is_none(), "empty compound container was removed");
}

#[test]
fn test_join_direct_selected_two_anchors() {
    for (pick_a, pick_b, exp_junction) in [(0, 0, (0.0, 105.0)), (0, 1, (0.0, 200.0)), (1, 0, (100.0, 105.0)), (1, 1, (100.0, 200.0))] {
        let mut s = session();
        let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
        let b = line(&mut s, 105.0, 0.0, 200.0, 0.0);
        s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, pick_a]], "mode": "set"})).unwrap();
        s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, pick_b]], "mode": "toggle"})).unwrap();
        s.execute("path.join", &json!({})).unwrap();

        let pd = path(&s, a);
        let pts: Vec<f64> = pd.subpaths[0].anchors.iter().map(|x| x.p.x).collect();
        // Check junction: there must be consecutive points matching exp_junction
        let connected =
            pts.windows(2).any(|w| (w[0] == exp_junction.0 && w[1] == exp_junction.1) || (w[0] == exp_junction.1 && w[1] == exp_junction.0));
        assert!(connected, "pick_a={pick_a}, pick_b={pick_b}, exp={exp_junction:?}, got pts={pts:?}");
    }
}

#[test]
fn test_join_direct_selected_after_whole_selection() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 100.0, 0.0);
    let b = line(&mut s, 105.0, 0.0, 200.0, 0.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    // User wants to join (0, 0) and (200, 0): pick a's anchor 0 and b's anchor 1
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "toggle"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 1]], "mode": "toggle"})).unwrap();
    s.execute("path.join", &json!({})).unwrap();

    let pd = path(&s, a);
    let pts: Vec<f64> = pd.subpaths[0].anchors.iter().map(|x| x.p.x).collect();
    let connected = pts.windows(2).any(|w| (w[0] == 0.0 && w[1] == 200.0) || (w[0] == 200.0 && w[1] == 0.0));
    assert!(connected, "expected 0.0 and 200.0 to be connected, got pts={pts:?}");
}

/// Review #2: the Pen sends the subpath it continues even when that is subpath 0, so the engine
/// never falls back to the last open subpath (append, close) or to every subpath (reverse).
#[test]
fn pen_continues_and_reverses_subpath_zero_of_a_path_with_two_open_subpaths() {
    let v = view();
    let mut s = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M0 0 L100 0 M0 50 L100 50"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool("pen", v).unwrap();

    // Continue from the end of subpath 0: the new anchor must land on subpath 0, not on subpath 1.
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 0.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 100.0, 0.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 0.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 0.0), v).unwrap();
    let pd = path(&s, id);
    assert_eq!(pd.subpaths[0].anchors.len(), 3, "the new anchor extends subpath 0");
    assert_eq!(pd.subpaths[1].anchors.len(), 2, "subpath 1 is left alone");
    assert_eq!(pd.subpaths[0].anchors[2].p, Point::new(200.0, 0.0));

    // Continue from the start of subpath 0: only subpath 0 reverses, the other keeps its direction.
    let mut s = session();
    let id = NodeId(s.execute("path.create", &json!({"d": "M0 0 L100 0 M0 50 L100 50"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool("pen", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 0.0, 0.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 0.0, 0.0), v).unwrap();
    let pd = path(&s, id);
    assert_eq!(pd.subpaths[0].anchors[0].p, Point::new(100.0, 0.0), "subpath 0 was reversed");
    assert_eq!(pd.subpaths[1].anchors[0].p, Point::new(0.0, 50.0), "subpath 1 keeps its direction");
}

/// Review #5: Join closes the first open subpath, not subpath 0, so a closed subpath 0 doesn't
/// make it fail with "path is already closed".
#[test]
fn join_closes_the_open_subpath_when_subpath_zero_is_closed() {
    for explicit in [false, true] {
        let mut s = session();
        let id = NodeId(s.execute("path.create", &json!({"d": "M0 0 L10 0 L10 10 Z M50 0 L90 0 L90 40"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let params = if explicit { json!({"ids": [id.0]}) } else { json!({}) };
        s.execute("path.join", &params).unwrap();
        let pd = path(&s, id);
        assert!(pd.subpaths[0].closed && pd.subpaths[1].closed, "both subpaths are closed now: {params}");
        assert_eq!(pd.subpaths[0].anchors.len(), 3, "the closed subpath is untouched");
    }
}

/// Review #7: more than two selected path ends can't name one join, so it is refused rather than
/// silently joining every selected path.
#[test]
fn join_refuses_more_than_two_selected_ends() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 10.0, 0.0);
    let b = line(&mut s, 20.0, 0.0, 30.0, 0.0);
    let c = line(&mut s, 40.0, 0.0, 50.0, 0.0);
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("select.anchors", &json!({"id": c.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("path.join", &json!({})).unwrap_err();
    assert!(err.to_string().contains("exactly two"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing was joined");
}

/// Joining the open subpath of a node that has other subpaths leaves that node and its remaining
/// subpaths in place, also when more paths follow: a closed subpath, and an open one that
/// `subpaths` does not name.
#[test]
fn join_keeps_the_other_subpaths_of_a_joined_node() {
    for (other, by_subpaths) in [("M100 100 L110 100 L110 110 Z", false), ("M100 100 L110 100", true)] {
        let mut s = session();
        let a = line(&mut s, 0.0, 0.0, 10.0, 0.0);
        let d = format!("M10 0 L20 0 {other}");
        let b = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
        let c = line(&mut s, 20.0, 0.0, 30.0, 0.0);
        if by_subpaths {
            s.execute("path.join", &json!({"ids": [a.0, b.0], "subpaths": [0, 0]})).unwrap();
            s.execute("path.join", &json!({"ids": [a.0, c.0]})).unwrap();
        } else {
            s.execute("path.join", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
        }
        assert_eq!(path(&s, a).subpaths[0].anchors.len(), 4, "a, b's first subpath and c became one: {other}");
        let rest = path(&s, b);
        assert_eq!(rest.subpaths.len(), 1, "b keeps its other subpath: {other}");
        assert_eq!(rest.subpaths[0].anchors[0].p, Point::new(100.0, 100.0));
        assert!(s.doc().unwrap().doc.node(c).is_none(), "c was consumed: {other}");
    }
}

/// An arch and the open base below it: the ends of the one lie on the ends of the other.
fn arch_and_base(s: &mut Session, base: &str) -> [NodeId; 2] {
    ["M0 100 C0 0 100 0 100 100", base].map(|d| NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap()))
}

/// #16022: one Join of two paths that meet at both ends gives one closed path, whichever way they
/// run and however they are chosen, with one anchor at each meeting place, the curves kept and one
/// undo step. Average & Join to a corner gives the same anchors, without handles where they met.
#[test]
fn join_closes_two_paths_that_meet_at_both_ends() {
    let pt = Point::new;
    for base in ["M0 100 C-40 130 0 200 0 200 L100 200 L100 100", "M100 100 L100 200 L0 200 C0 200 -40 130 0 100"] {
        for way in ["selected", "ids", "subpaths", "all ends picked", "average"] {
            let mut s = session();
            let [a, b] = arch_and_base(&mut s, base);
            s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
            let before = s.doc().unwrap().doc.clone();
            if way == "all ends picked" {
                s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
                s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0], [0, 3]], "mode": "add"})).unwrap();
            }
            let (command, params) = match way {
                "ids" => ("path.join", json!({"ids": [a.0, b.0]})),
                "subpaths" => ("path.join", json!({"ids": [a.0, b.0], "subpaths": [0, 0]})),
                "average" => ("path.averageJoin", json!({"to": "corner"})),
                _ => ("path.join", json!({})),
            };
            let undo = s.doc().unwrap().history.undo.len();
            s.execute(command, &params).unwrap();

            assert_eq!(paths(&s).len(), 1, "{base} {way}");
            let ring = &path(&s, a).subpaths[0];
            assert!(ring.closed, "{base} {way}");
            assert_eq!(
                ring.anchors.iter().map(|x| x.p).collect::<Vec<_>>(),
                [pt(0.0, 100.0), pt(100.0, 100.0), pt(100.0, 200.0), pt(0.0, 200.0)],
                "{base} {way}"
            );
            let [first, second] = [ring.anchors[0], ring.anchors[1]];
            let handles =
                if way == "average" { [first.p, first.p, second.p, second.p] } else { [pt(-40.0, 130.0), pt(0.0, 0.0), pt(100.0, 0.0), second.p] };
            assert_eq!([first.h_in, first.h_out, second.h_in, second.h_out], handles, "{base} {way}");
            assert_eq!(s.doc().unwrap().selection.objects, [a]);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc, before, "{base} {way}");
        }
    }
}

/// `to` sets both anchors where the two paths met.
#[test]
fn join_to_smooth_smooths_both_meeting_places() {
    let mut s = session();
    let [a, b] = arch_and_base(&mut s, "M0 100 L0 200 L100 200 L100 100");
    s.execute("path.join", &json!({"ids": [a.0, b.0], "to": "smooth"})).unwrap();
    let ring = &path(&s, a).subpaths[0];
    assert!(ring.closed);
    let (angled, round) = (craft_geom::AnchorKind::Corner, craft_geom::AnchorKind::Smooth);
    assert_eq!(ring.anchors.iter().map(|x| x.kind).collect::<Vec<_>>(), [round, round, angled, angled]);
    assert!(smooth(ring.anchors[0]) && smooth(ring.anchors[1]), "their handles are in line: {:?}", ring.anchors);
}

/// `subpaths` counts the subpaths of the paths in `ids`. Without `ids` it is an error, also with one path
/// selected, and joins nothing.
#[test]
fn join_refuses_subpaths_without_ids() {
    let mut s = session();
    let lines = [100.0, 200.0, 300.0].map(|y| [Point::new(100.0, y), Point::new(200.0, y)]);
    let id = path_of_lines(&mut s, &lines);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let (before, steps) = (path(&s, id).clone(), undo_steps(&s));
    let error = s.execute("path.join", &json!({"subpaths": [0, 1]})).unwrap_err().to_string();
    assert!(error.contains("`subpaths` needs `ids`"), "{error}");
    assert_eq!((path(&s, id).clone(), undo_steps(&s)), (before, steps));
    s.execute("path.join", &json!({"ids": [id.0], "subpaths": [0, 1]})).unwrap();
    assert_eq!(path(&s, id).subpaths.len(), 2, "with `ids` those two are joined");
}

/// Two paths of one segment that share both ends: both neighbors of each joined anchor are at the
/// other one. Smooth takes the direction from the two curves, a third of the way to the other
/// anchor long, whether the join or Convert Anchor Points asks for it.
#[test]
fn smooth_anchors_of_a_ring_of_two_curves_follow_the_curves() {
    let pt = Point::new;
    for way in ["join", "average", "convert"] {
        let mut s = session();
        let [a, b] = ["M0 0 C0 -50 90 -50 90 0", "M0 0 C0 50 90 50 90 0"].map(|d| s.execute("path.create", &json!({"d": d})).unwrap()["id"].clone());
        if way == "join" {
            s.execute("path.join", &json!({"ids": [a, b], "to": "smooth"})).unwrap();
        } else if way == "average" {
            s.execute("path.averageJoin", &json!({"ids": [a, b], "to": "smooth"})).unwrap();
        } else {
            s.execute("path.join", &json!({"ids": [a, b]})).unwrap();
            s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
        }
        let ring = &path(&s, NodeId(a.as_u64().unwrap())).subpaths[0];
        assert!(ring.closed, "{way}");
        assert_eq!(ring.anchors.len(), 2, "{way}");
        // The ring leaves the first anchor along the upper curve and comes back along the lower one, so
        // the incoming handle is below the first anchor and above the second.
        for (x, (at, side)) in ring.anchors.iter().zip([(pt(0.0, 0.0), 30.0), (pt(90.0, 0.0), -30.0)]) {
            assert_eq!(x.kind, craft_geom::AnchorKind::Smooth, "{way}: {x:?}");
            assert!(near(x.p, at), "{way}: {x:?}");
            assert!(near(x.h_in, pt(at.x, side)) && near(x.h_out, pt(at.x, -side)), "{way}: {x:?}");
        }
    }
}

/// A curve and a line that share both ends: each joined anchor halves the directions of the two as
/// they were drawn, so the anchor made smooth first does not turn the line for the second one.
#[test]
fn smooth_joins_at_both_ends_follow_the_curve_and_line_as_drawn() {
    let (curve, straight) = ("M0 0 C0 90 90 0 90 0", "M0 0 L90 0");
    for way in ["join", "average", "one path"] {
        let mut s = session();
        let mut create = |d: &str| s.execute("path.create", &json!({"d": d})).unwrap()["id"].clone();
        let ids = if way == "one path" { vec![create(&format!("{curve} {straight}"))] } else { vec![create(curve), create(straight)] };
        let command = if way == "average" { "path.averageJoin" } else { "path.join" };
        s.execute(command, &json!({"ids": ids, "to": "smooth"})).unwrap();
        let pd = path(&s, NodeId(ids[0].as_u64().unwrap()));
        assert_eq!(pd.subpaths.len(), 1, "{way}");
        let ring = &pd.subpaths[0];
        assert!(ring.closed, "{way}");
        assert_eq!(ring.anchors.len(), 2, "{way}");
        let half = std::f64::consts::FRAC_1_SQRT_2;
        // The curve leaves the first anchor downward and reaches the second from (0, 90); the line
        // runs back along the x axis.
        for (a, (x, y)) in ring.anchors.iter().zip([(-1.0, 1.0), (half - 1.0, -half)]) {
            let along = craft_geom::Vec2::new(x, y).normalize() * 30.0;
            assert_eq!(a.kind, craft_geom::AnchorKind::Smooth, "{way}: {a:?}");
            assert!(near(a.h_out, a.p + along) && near(a.h_in, a.p - along), "{way}: {a:?}");
        }
    }
}

/// Paths that are turned around while others are joined to them keep their joined anchors: those
/// become smooth, and the anchors between them stay corners.
#[test]
fn smooth_join_of_several_paths_smooths_only_the_joined_anchors() {
    let mut s = session();
    let ids = ["M-60 -100 L-200 -100", "M0 0 L100 0", "M100 0 L100 100 L200 100", "M0 0 L-50 -100"]
        .map(|d| s.execute("path.create", &json!({"d": d})).unwrap()["id"].clone());
    s.execute("path.join", &json!({"ids": ids, "to": "smooth"})).unwrap();
    let joined = &path(&s, NodeId(ids[0].as_u64().unwrap())).subpaths[0];
    assert!(!joined.closed);
    let (corner, smooth) = (craft_geom::AnchorKind::Corner, craft_geom::AnchorKind::Smooth);
    let anchors: Vec<_> = joined.anchors.iter().map(|a| (a.p.x, a.p.y, a.kind)).collect();
    assert_eq!(
        anchors,
        [
            (-200.0, -100.0, corner),
            (-60.0, -100.0, smooth),
            (-50.0, -100.0, corner),
            (0.0, 0.0, smooth),
            (100.0, 0.0, smooth),
            (100.0, 100.0, corner),
            (200.0, 100.0, corner),
        ]
    );
}

/// Two lines on one another have opposite directions at each end, so smooth handles run across
/// them: the closed path goes out on one side and comes back on the other. A single point has no
/// direction and stays a corner.
#[test]
fn smooth_anchors_of_a_line_and_back_open_it_into_a_loop() {
    for way in ["join", "convert"] {
        let mut s = session();
        let (a, b) = (line(&mut s, 0.0, 0.0, 90.0, 0.0), line(&mut s, 0.0, 0.0, 90.0, 0.0));
        if way == "join" {
            s.execute("path.join", &json!({"ids": [a.0, b.0], "to": "smooth"})).unwrap();
        } else {
            s.execute("path.join", &json!({"ids": [a.0, b.0]})).unwrap();
            s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
        }
        let ring = &path(&s, a).subpaths[0];
        assert!(ring.closed, "{way}");
        assert_eq!(ring.anchors.len(), 2, "{way}");
        let side = ring.anchors[0].h_out.y;
        assert!((side.abs() - 30.0).abs() < 1e-6, "{way}: {ring:?}");
        for (x, out) in ring.anchors.iter().zip([side, -side]) {
            assert_eq!(x.kind, craft_geom::AnchorKind::Smooth, "{way}: {x:?}");
            assert!(near(x.h_out, Point::new(x.p.x, out)) && near(x.h_in, Point::new(x.p.x, -out)), "{way}: {x:?}");
        }
    }
}

/// A closed path's only anchor has no segment on either side, so Convert Anchor Points leaves it
/// and its handle as they are.
#[test]
fn a_single_closed_anchor_has_no_direction_to_smooth() {
    let mut s = session();
    let dot = line(&mut s, 5.0, 5.0, 60.0, 5.0);
    let only = craft_geom::Anchor { h_out: Point::new(5.0, 25.0), ..craft_geom::Anchor::corner(Point::new(5.0, 5.0)) };
    s.edit("Keep One Point", |d, _| {
        d.node_mut(dot).unwrap().path_data_mut().unwrap().subpaths[0] = craft_geom::SubPath::new(vec![only], true);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [dot.0]})).unwrap();
    s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
    assert_eq!(path(&s, dot).subpaths[0].anchors.to_vec(), [only]);
}

/// Converting both anchors of a closed path of two anchors gives each the handles it gets when it
/// is converted alone: the first one's new handles do not turn the second one's.
#[test]
fn converting_two_anchors_together_matches_converting_each_alone() {
    let convert = |picked: serde_json::Value| {
        let mut s = session();
        let id = NodeId(s.execute("path.create", &json!({"d": "M0 0 C0 90 90 0 90 0 Z"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": picked, "mode": "set"})).unwrap();
        s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
        path(&s, id).subpaths[0].anchors.to_vec()
    };
    let (first, second, both) = (convert(json!([[0, 0]])), convert(json!([[0, 1]])), convert(json!([[0, 0], [0, 1]])));
    assert_eq!(both, [first[0], second[1]]);
    assert_eq!(both[1].kind, craft_geom::AnchorKind::Smooth);
}

/// The joined path stays open when its ends are apart, and when the ends to join were named: only
/// those are joined then. A second Join closes it.
#[test]
fn join_leaves_ends_that_are_apart_or_not_named_open() {
    let meeting = "M0 100 L0 200 L100 200 L100 100";
    for (base, way) in [
        ("M0 100 L0 200 L100 200 L100.5 100", "selected"),
        (meeting, "ends"),
        (meeting, "ids and ends"),
        (meeting, "subpaths and ends"),
        (meeting, "picked"),
        (meeting, "three picked"),
        (meeting, "average picked"),
    ] {
        let mut s = session();
        let [a, b] = arch_and_base(&mut s, base);
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        if way.ends_with("picked") {
            let of_arch = if way == "three picked" { json!([[0, 0], [0, 1]]) } else { json!([[0, 1]]) };
            s.execute("select.anchors", &json!({"id": a.0, "anchors": of_arch, "mode": "set"})).unwrap();
            s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 3]], "mode": "add"})).unwrap();
        }
        let (command, params) = match way {
            "ends" => ("path.join", json!({"ends": ["last", "last"]})),
            "ids and ends" => ("path.join", json!({"ids": [a.0, b.0], "ends": ["last", "last"]})),
            "subpaths and ends" => ("path.join", json!({"ids": [a.0, b.0], "subpaths": [0, 0], "ends": ["last", "last"]})),
            "average picked" => ("path.averageJoin", json!({"to": "corner"})),
            _ => ("path.join", json!({})),
        };
        s.execute(command, &params).unwrap();
        let joined = &path(&s, a).subpaths[0];
        assert_eq!((joined.closed, joined.anchors.len()), (false, 5), "{way}");

        s.execute("path.join", &json!({})).unwrap();
        assert!(path(&s, a).subpaths[0].closed, "{way}: the second Join");
    }
}

/// Three paths, or three subpaths of one path, that meet end to end all around close in one Join.
#[test]
fn join_closes_a_ring_of_three_pieces() {
    for pieces in [&["M0 0 L100 0", "M100 0 L50 80", "M50 80 L0 0"][..], &["M0 0 L100 0 M100 0 L50 80 M50 80 L0 0"][..]] {
        let mut s = session();
        let ids: Vec<u64> = pieces.iter().map(|d| s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap()).collect();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("path.join", &json!({})).unwrap();
        let joined = paths(&s);
        assert_eq!(joined.len(), 1);
        let rings: Vec<(bool, usize)> = joined[0].1.subpaths.iter().map(|sp| (sp.closed, sp.anchors.len())).collect();
        assert_eq!(rings, [(true, 3)], "{pieces:?}");
    }
}

/// Joining a later subpath of a path to an earlier one closes the joined subpath, which moved down
/// by one, and not the subpath that was between them. With `ends` given it stays open.
#[test]
fn join_closes_the_joined_subpath_when_an_earlier_one_is_joined_into_it() {
    let d = "M0 0 L100 0 L100 50 M300 0 L310 0 L310 10 M0 0 L0 50 L100 50";
    for (ends, want) in [(None, (true, 4)), (Some(["last", "last"]), (false, 5))] {
        let mut s = session();
        let p = NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
        let mut params = json!({"ids": [p.0, p.0], "subpaths": [2, 0]});
        if let Some(ends) = ends {
            params["ends"] = json!(ends);
        }
        s.execute("path.join", &params).unwrap();
        let subpaths: Vec<(bool, usize)> = path(&s, p).subpaths.iter().map(|sp| (sp.closed, sp.anchors.len())).collect();
        assert_eq!(subpaths, [(false, 3), want], "{params}");
    }
}

/// Two single points on one another become one point, which has no outline to close.
#[test]
fn join_of_two_points_leaves_one_open_point() {
    let mut s = session();
    let p = path_of_lines(&mut s, &[[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], [Point::new(0.0, 0.0), Point::new(20.0, 0.0)]]);
    s.edit("Keep the First Points", |d, _| {
        for sp in &mut d.node_mut(p).unwrap().path_data_mut().unwrap().subpaths {
            sp.anchors.truncate(1);
        }
        Ok(())
    })
    .unwrap();
    s.execute("path.join", &json!({"ids": [p.0, p.0], "subpaths": [0, 1]})).unwrap();
    let subpaths: Vec<(bool, usize)> = path(&s, p).subpaths.iter().map(|sp| (sp.closed, sp.anchors.len())).collect();
    assert_eq!(subpaths, [(false, 1)]);
}

/// A `to` that is not one of the two names is an error and leaves the paths as they were.
#[test]
fn join_refuses_a_to_that_is_not_corner_or_smooth() {
    let mut s = session();
    let [a, b] = arch_and_base(&mut s, "M0 100 L0 200 L100 200 L100 100");
    let before = s.doc().unwrap().doc.clone();
    for to in [json!("round"), json!(false), json!(1), json!(null)] {
        assert!(s.execute("path.join", &json!({"ids": [a.0, b.0], "to": to})).is_err(), "{to}");
        assert_eq!(s.doc().unwrap().doc, before, "{to}");
    }
}

/// Review #7: an empty subpath is refused with an error, not an underflow.
#[test]
fn join_two_refuses_an_empty_subpath() {
    let mut s = session();
    let a = line(&mut s, 0.0, 0.0, 10.0, 0.0);
    let b = line(&mut s, 20.0, 0.0, 30.0, 0.0);
    s.edit("Empty subpath", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(a).unwrap().kind {
            path.subpaths[0] = craft_geom::SubPath::new(vec![], false);
        }
        Ok(())
    })
    .unwrap();
    assert!(s.execute("path.join", &json!({"ids": [a.0, b.0], "ends": ["last", "first"], "subpaths": [0, 0]})).is_err());
    assert!(s.execute("path.join", &json!({"ids": [a.0, a.0], "subpaths": [0, 0]})).is_err());
    assert!(!path(&s, a).subpaths[0].closed);
}

/// Explicit `ends` name the ends to join, so direct-selected anchors that lie on one another do not
/// merge: with one open subpath there is no pair to join, and the path stays as it was.
#[test]
fn join_with_ends_does_not_merge_picked_anchors_that_meet() {
    let mut s = session();
    let p = NodeId(s.execute("path.create", &json!({"d": "M0 0 L10 0 L10 0 L20 0"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": p.0, "anchors": [[0, 1], [0, 2]], "mode": "set"})).unwrap();
    let before = subpath_points(&s, p);
    assert_eq!(before[0].len(), 4);
    assert!(s.execute("path.join", &json!({"ends": ["last", "first"]})).is_err());
    assert_eq!(subpath_points(&s, p), before);
    s.execute("path.join", &json!({})).unwrap();
    assert_eq!(subpath_points(&s, p)[0].len(), 3, "without `ends` the two anchors merge");
}

/// Continuing a compound member at its first anchor reverses that subpath only. The Pen puts the
/// compound back in the selection before it reverses, so the reverse has to name the member path:
/// addressed through the selection it would walk the compound and flip every member's subpath.
#[test]
fn pen_continue_at_a_first_anchor_in_a_compound_reverses_only_that_subpath() {
    let (v, none) = (view(), Mods::default());
    let mut s = session();
    let a = NodeId(s.execute("path.create", &json!({"d": "M100 100 L200 100 M100 150 L200 150"})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(s.execute("path.create", &json!({"d": "M300 100 L400 100 M300 150 L400 150"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let cid = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    // The member path itself is the whole selection, as a direct selection inside the compound
    // leaves it: continuing it selects the compound again, which must not widen the reverse.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let (before_a, before_b) = (path(&s, a), path(&s, b));

    s.select_tool("pen", v).unwrap();
    gesture(&mut s, &[(100.0, 100.0)], none);

    let after_a = path(&s, a);
    assert_eq!(after_a.subpaths[0].anchors.iter().map(|x| x.p).collect::<Vec<_>>(), vec![Point::new(200.0, 100.0), Point::new(100.0, 100.0)]);
    assert_eq!(after_a.subpaths[1], before_a.subpaths[1], "the member's other subpath keeps its anchors and handles");
    assert_eq!(path(&s, b), before_b, "the compound's other member keeps its anchors, handles and closed flags");
    assert_eq!(s.doc().unwrap().selection.objects, vec![cid], "the compound is selected again");
}

/// The anchors of a closed, slightly wobbly blob drawn at `fidelity`: samples half a point apart,
/// with a small tremor on top of the outline.
fn blob_anchors(s: &mut Session, fidelity: f64) -> usize {
    scaled_blob_anchors(s, fidelity, 1.0)
}

/// [`blob_anchors`] with the blob scaled by `scale`: drawn the same on screen zoomed in 1 / `scale`
/// times.
fn scaled_blob_anchors(s: &mut Session, fidelity: f64, scale: f64) -> usize {
    blob_anchors_through(s, "path.freehand", &json!({}), Some(fidelity), scale)
}

/// [`scaled_blob_anchors`] drawn with `command` and the params in `extra`, at `fidelity` (with none,
/// the command's default).
fn blob_anchors_through(s: &mut Session, command: &str, extra: &serde_json::Value, fidelity: Option<f64>, scale: f64) -> usize {
    let pts: Vec<_> = (0..1200)
        .map(|i| {
            let a = i as f64 / 1200.0 * std::f64::consts::TAU;
            let r = 90.0 + 12.0 * (3.0 * a).sin() + 0.15 * (97.0 * a).sin();
            json!([(400.0 + r * a.cos()) * scale, (300.0 + r * a.sin()) * scale])
        })
        .collect();
    let mut p = json!({"points": pts, "closed": true, "keepSelected": false});
    if let Some(f) = fidelity {
        p["fidelity"] = json!(f);
    }
    if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(extra.clone());
    }
    let r = s.execute(command, &p).unwrap();
    path(s, NodeId(r["id"].as_u64().unwrap())).subpaths.iter().map(|sp| sp.anchors.len()).sum()
}

/// Fidelity goes down to 0.01 pt (#3328), and a lower one never keeps fewer anchors.
#[test]
fn pencil_fidelity_goes_down_to_a_hundredth_and_lower_keeps_more() {
    let mut s = session();
    let counts: Vec<_> = [0.5, 0.1, 0.05, 0.02, 0.01].into_iter().map(|f| blob_anchors(&mut s, f)).collect();
    assert!(counts.windows(2).all(|w| w[0] <= w[1]), "{counts:?}");
    // Below the old floor of 0.05 the stroke keeps more of itself.
    assert!(counts[4] > counts[2], "{counts:?}");
    // The floor is the lowest Fidelity (0.01 px) at the highest zoom (64000 %) (#5729); below it,
    // `pencil_takes_fidelity_within_its_range_and_rejects_the_rest`.
    let floor = vectorcraft_tools::draw2::MIN_FIDELITY / 640.0;
    let at_floor = blob_anchors(&mut s, floor);
    assert!(at_floor >= counts[4], "{counts:?}");
}

/// #5729: the tools send Fidelity / zoom, so a stroke drawn the same on screen zoomed in keeps as
/// many anchors, down to the lowest Fidelity at the highest zoom.
#[test]
fn pencil_fit_keeps_its_anchors_on_a_stroke_drawn_zoomed_in() {
    let mut s = session();
    for fidelity in [1.5, 0.1, 0.01] {
        let want = blob_anchors(&mut s, fidelity);
        for zoom in [4.0, 64.0, 640.0] {
            assert_eq!(scaled_blob_anchors(&mut s, fidelity / zoom, 1.0 / zoom), want, "{fidelity} at {zoom}x");
        }
    }
}

/// The tools send Fidelity / zoom up to the highest Fidelity (100 px) at the lowest zoom (3.13 %):
/// a stroke drawn the same on screen zoomed out keeps as many anchors as at 100 %, as a Pencil or a
/// Paintbrush stroke and through `brush.freehand` with a brush. A tolerance above
/// `MAX_FIT_TOLERANCE` is an error, and a stroke given no Fidelity is fitted at 1.5 pt.
#[test]
fn pencil_fit_keeps_its_anchors_on_a_stroke_drawn_zoomed_out() {
    let mut s = session();
    let max = vectorcraft_tools::draw2::MAX_FIT_TOLERANCE;
    // The blob six times the size, so that 100 px still keeps some of its waves.
    let big = 6.0;
    for (command, extra) in [
        ("path.freehand", json!({})),
        ("path.freehand", json!({"style": "brush"})),
        ("brush.freehand", json!({"style": "brush", "brush": "3 pt. Round"})),
    ] {
        for fidelity in [20.0, 100.0] {
            let want = blob_anchors_through(&mut s, command, &extra, Some(fidelity), big);
            for zoom in [0.2, 0.0313] {
                let got = blob_anchors_through(&mut s, command, &extra, Some(fidelity / zoom), big / zoom);
                assert_eq!(got, want, "{command} {extra}: {fidelity} px at {zoom}x");
                // Fitted at 100 pt, the stroke on screen would keep the detail of a finer Fidelity.
                if fidelity / zoom > 100.0 {
                    let at_100 = blob_anchors_through(&mut s, command, &extra, Some(100.0), big / zoom);
                    assert!(at_100 > want, "{command} {extra}: {fidelity} px at {zoom}x, 100 pt keeps {at_100} of {want}");
                }
            }
        }
        let mut p = json!({"points": [[0, 0], [100, 50], [200, 0]], "fidelity": max * 10.0});
        if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
            p.extend(extra.clone());
        }
        let err = s.execute(command, &p).unwrap_err().to_string();
        assert!(err.contains("`fidelity` must be from"), "{command} {extra}: {err}");
        let default = blob_anchors_through(&mut s, command, &extra, None, 1.0);
        assert_eq!(default, blob_anchors_through(&mut s, command, &extra, Some(1.5), 1.0), "{command} {extra}");
    }
}

/// `path.freehand` and `brush.freehand` take a `fidelity` from `MIN_FIT_TOLERANCE` (the lowest
/// Fidelity at the highest zoom) to `MAX_FIT_TOLERANCE` (the highest at the lowest zoom), both ends
/// included, and reject a value just outside either end, a tenth of the lowest, 0, a negative one or
/// a huge one, leaving the document as it was.
#[test]
fn pencil_takes_fidelity_within_its_range_and_rejects_the_rest() {
    let (lo, hi) = (vectorcraft_tools::draw2::MIN_FIT_TOLERANCE, vectorcraft_tools::draw2::MAX_FIT_TOLERANCE);
    let points = json!([[0, 0], [100, 50], [200, 0], [300, 50]]);
    for (command, extra) in [("path.freehand", json!({})), ("brush.freehand", json!({"style": "brush", "brush": "3 pt. Round"}))] {
        let run = |s: &mut Session, fidelity: f64| {
            let mut p = json!({"points": points, "fidelity": fidelity});
            if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
                p.extend(extra.clone());
            }
            s.execute(command, &p)
        };
        let mut s = session();
        for fidelity in [100.0 / 0.0313, hi, lo, 0.01 / 640.0] {
            let r = run(&mut s, fidelity);
            assert!(r.as_ref().is_ok_and(|r| r["id"].is_u64()), "{command}: {fidelity} pt: {r:?}");
        }
        let before = s.doc().unwrap().doc.clone();
        for fidelity in [f64::from_bits(hi.to_bits() + 1), f64::from_bits(lo.to_bits() - 1), lo / 10.0, 0.0, -1.5, 1e300] {
            let err = run(&mut s, fidelity).unwrap_err().to_string();
            assert!(err.contains("`fidelity` must be from"), "{command}: {fidelity} pt: {err}");
        }
        assert_eq!(s.doc().unwrap().doc, before, "{command}");
    }
}

/// A stroke that continues an open path closes it when it ends within four Fidelities of the path's
/// other end, at most 400 pt away: at the coarsest Fidelity one ending 1000 pt away leaves it open,
/// and one ending 300 pt away closes it.
#[test]
fn pencil_extend_closes_within_400_pt_at_any_fidelity() {
    let mut s = session();
    let max = vectorcraft_tools::draw2::MAX_FIT_TOLERANCE;
    for (end, closed) in [([0, 1000], false), ([0, 300], true)] {
        let l = line(&mut s, 0.0, 0.0, 2000.0, 0.0);
        let points = json!([[2000, 0], [2000, 1000], [1000, 1500], end]);
        s.execute("path.freehand", &json!({"points": points, "fidelity": max, "extend": {"id": l.0}, "keepSelected": false})).unwrap();
        assert_eq!(path(&s, l).subpaths[0].closed, closed, "ending at {end:?}");
    }
}

/// `closed`, when given, decides whether a stroke continuing an open path closes it (the tools
/// send it by Close Paths When Ends Are Within): false leaves it open even ending on the other end;
/// true closes one ending 50 pt away with a straight segment back, the stroke's end kept, and one
/// ending 2 pt away on the other end itself.
#[test]
fn pencil_extend_closes_as_closed_says() {
    let mut s = session();
    for (end, closed, ends_on_start) in [([0i32, 0], false, false), ([0, 50], true, false), ([0, 2], true, true)] {
        let l = line(&mut s, 0.0, 0.0, 200.0, 0.0);
        let points = json!([[200, 0], [200, 100], [100, 150], end]);
        let p = json!({"points": points, "fidelity": 1.5, "closed": closed, "extend": {"id": l.0}, "keepSelected": false});
        s.execute("path.freehand", &p).unwrap();
        let pd = path(&s, l);
        let sp = &pd.subpaths[0];
        assert_eq!(sp.closed, closed, "ending at {end:?}");
        if closed {
            let stroke_end = Point::new(f64::from(end[0]), f64::from(end[1]));
            let kept = sp.anchors.iter().any(|a| a.p.distance(stroke_end) < 1e-6);
            assert_eq!(kept, !ends_on_start, "ending at {end:?}: {:?}", sp.anchors);
            let on_start = sp.anchors.iter().filter(|a| a.p.distance(Point::new(0.0, 0.0)) < 1e-6).count();
            assert_eq!((sp.anchors[0].p, on_start), (Point::new(0.0, 0.0), 1), "ending at {end:?}");
        }
    }
}

/// A continued path closed from away from its other end closes with a straight segment, even when
/// that end carries a handle the open path didn't use.
#[test]
fn pencil_extend_closes_far_away_with_a_straight_segment() {
    let mut s = session();
    let anchors = json!([{"x": 0, "y": 0, "in": [-40, 30]}, {"x": 200, "y": 0}]);
    let l = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
    let points = json!([[200, 0], [200, 100], [100, 150], [0, 50]]);
    let p = json!({"points": points, "fidelity": 1.5, "closed": true, "extend": {"id": l.0}, "keepSelected": false});
    s.execute("path.freehand", &p).unwrap();
    let sp = path(&s, l).subpaths[0].clone();
    assert!(sp.closed);
    let (first, last) = (sp.anchors[0], sp.anchors[sp.anchors.len() - 1]);
    assert_eq!((first.h_in, last.h_out), (first.p, last.p), "the closing segment has no handles: {:?}", sp.anchors);
}

/// At Fidelity 0.01 short, one-point and repeated-point strokes still draw or are refused, never
/// crash, and what they draw has finite anchors.
#[test]
fn pencil_at_the_lowest_fidelity_takes_degenerate_strokes() {
    let mut s = session();
    for points in [
        json!([[10, 10]]),
        json!([[10, 10], [10, 10]]),
        json!([[10, 10], [10, 10], [10, 10], [10, 10]]),
        json!([[10, 10], [10.001, 10]]),
        json!([[10, 10], [10.004, 10.003], [10.002, 10.001], [10.006, 10]]),
        json!([[10, 10], [20, 10], [10, 10]]),
        json!([[10, 10], [20, 10], [20, 10], [20, 10], [30, 10]]),
    ] {
        for closed in [false, true] {
            let p = json!({"points": points, "closed": closed, "fidelity": 0.01, "keepSelected": false});
            let Ok(r) = s.execute("path.freehand", &p) else { continue };
            let Some(id) = r["id"].as_u64() else { continue };
            let Some(pd) = s.doc().unwrap().doc.node(NodeId(id)).and_then(|n| n.path_data().cloned()) else { continue };
            for a in pd.subpaths.iter().flat_map(|sp| &sp.anchors) {
                assert!([a.p, a.h_in, a.h_out].iter().all(|q| q.x.is_finite() && q.y.is_finite()), "{points} closed {closed}");
            }
        }
    }
}

/// The Pencil's Fidelity option takes 0.01, and the Smooth tool's 0.05 or more: a lower Fidelity is
/// an error that leaves the option as it was.
#[test]
fn pencil_option_takes_a_hundredth_and_smooth_keeps_its_floor() {
    let mut s = session();
    for (tool, floor) in [("pencil", 0.01), ("paintbrush", 0.01), ("smooth", 0.05)] {
        let before = s.tool_options_of(tool)["fidelity"].clone();
        let e = s.set_tool_option_cmd(&json!({"tool": tool, "values": {"fidelity": 0.001}})).unwrap_err();
        assert_eq!(e, format!("tool `{tool}`: `fidelity` must be a number from {floor} to 100"));
        assert_eq!(s.tool_options_of(tool)["fidelity"], before, "{tool}");
        s.set_tool_option_cmd(&json!({"tool": tool, "values": {"fidelity": floor}})).unwrap();
        assert_eq!(s.tool_options_of(tool)["fidelity"].as_f64(), Some(floor), "{tool}");
        let hundredth = s.set_tool_option_cmd(&json!({"tool": tool, "values": {"fidelity": 0.02}}));
        assert_eq!(hundredth.is_ok(), tool != "smooth", "{tool}");
        assert_eq!(s.tool_options_of(tool)["fidelity"].as_f64(), Some(if tool == "smooth" { 0.05 } else { 0.02 }), "{tool}");
    }
}

/// A selected compound path (a shape with a hole) is overdrawn as its paths are: a Pencil stroke
/// starting and ending on its outer path, or on its hole, redraws that member path, draws no new
/// path, and leaves the compound path selected, so the next stroke redraws it too.
#[test]
fn pencil_redraws_a_selected_compound_path() {
    let mut s = session();
    s.execute("select.none", &json!({})).unwrap();
    let ring = |cx: f64, rx: f64, ry: f64| -> Vec<serde_json::Value> {
        (0..72)
            .map(|i| {
                let a = f64::from(i * 5).to_radians();
                json!([cx + rx * a.cos(), 300.0 + ry * a.sin()])
            })
            .collect()
    };
    let outer = s.execute("path.freehand", &json!({"points": ring(400.0, 150.0, 90.0), "closed": true})).unwrap()["id"].as_u64().unwrap();
    let hole = s.execute("path.freehand", &json!({"points": ring(380.0, 60.0, 30.0), "closed": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [outer, hole]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = s.doc().unwrap().selection.objects.clone();
    assert_eq!(compound.len(), 1);
    let members = |s: &Session| -> Vec<PathData> {
        s.doc().unwrap().doc.node(compound[0]).unwrap().children().unwrap().iter().map(|c| c.path_data().unwrap().clone()).collect()
    };
    let before = members(&s);
    let v = view();
    s.select_tool("pencil", v).unwrap();
    let count = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let stroke = |s: &mut Session, pts: &[(f64, f64)]| {
        s.pointer(&PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1), v).unwrap();
        for &(x, y) in &pts[1..] {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
        }
        let l = pts[pts.len() - 1];
        s.pointer(&PointerEvent::new(PointerKind::Up, l.0, l.1), v).unwrap();
    };
    // Over the outer path's right side, bowing outward: from (550, 300) round to (520, 360).
    stroke(&mut s, &[(550.0, 300.0), (575.0, 315.0), (580.0, 335.0), (560.0, 355.0), (520.0, 360.0)]);
    assert_eq!(count(&s), 1, "no new path");
    assert_eq!(s.doc().unwrap().selection.objects, compound, "the compound path stays selected");
    let after = members(&s);
    assert!(after[0] != before[0] && after[1] == before[1], "the outer path is redrawn, the hole left alone");
    // Then over the hole's left side: the compound path is still the one redrawn.
    stroke(&mut s, &[(320.0, 300.0), (310.0, 290.0), (312.0, 280.0), (330.0, 274.0)]);
    assert_eq!(count(&s), 1, "no new path");
    assert_eq!(s.doc().unwrap().selection.objects, compound);
    assert!(members(&s)[1] != before[1], "the hole is redrawn");
}

/// A Pencil stroke that starts on a selected closed shape and is lifted away from it takes the
/// shape with it: the shape opens where the stroke started, keeps its whole outline, fill and
/// selection, and ends where the pen was lifted. While the stroke is drawn the shape stays as it
/// was and the selection with it (the preview shows the stroke on its own); the release leaves no
/// new path.
#[test]
fn a_stroke_lifted_away_from_a_closed_shape_opens_it_and_follows_the_stroke() {
    let mut s = session();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    let fill = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().clone();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.set_tool_option_cmd(&json!({"tool": "pencil", "values": {"editWithin": 12}})).unwrap();
    let v = view();
    s.select_tool("pencil", v).unwrap();
    let count = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let shape = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
    let before = shape(&s);
    // From the right edge, a little hook up and out to the right.
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 150.0), v).unwrap();
    for (x, y) in [(303.0, 140.0), (308.0, 128.0), (316.0, 118.0), (326.0, 112.0), (338.0, 110.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
        assert!(shape(&s) == before, "the shape stays as it was while the stroke is drawn");
        assert_eq!(s.doc().unwrap().selection.objects, vec![id], "and stays selected");
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 338.0, 110.0), v).unwrap();
    assert_eq!(count(&s), 1, "no new path");
    assert_eq!(s.doc().unwrap().selection.objects, vec![id], "the shape stays selected");
    let n = s.doc().unwrap().doc.node(id).unwrap();
    assert_eq!(n.appearance.fill_paint(), fill, "the fill stays");
    let sp = &n.path_data().unwrap().subpaths[0];
    assert!(!sp.closed, "the shape opened");
    let ps: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    for corner in [(100.0, 100.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)] {
        assert!(ps.iter().any(|p| near(*p, Point::new(corner.0, corner.1))), "{corner:?} kept: {ps:?}");
    }
    assert!(ends_at(sp, Point::new(300.0, 150.0), Point::new(338.0, 110.0), 0.5), "from the opening to where the pen was lifted: {ps:?}");
    // The outline joins the stroke heading up, the stroke's way: next to the anchor where the
    // stroke leaves the opening is the bottom right corner.
    let last = ps.len() - 1;
    let k = (1..last).find(|&i| ps[i].distance(Point::new(300.0, 150.0)) < 0.5).unwrap();
    assert!(near(ps[k - 1], Point::new(300.0, 200.0)) || near(ps[k + 1], Point::new(300.0, 200.0)), "joins from below: {ps:?}");
}

/// On an open path, a stroke from its middle lifted away from it cuts the path there and drops the
/// part the stroke heads along; the part behind stays and ends where the pen was lifted.
#[test]
fn a_stroke_lifted_away_from_an_open_path_drops_the_part_it_heads_along() {
    for (towards_end, kept) in [(true, Point::new(100.0, 100.0)), (false, Point::new(300.0, 100.0))] {
        let mut s = session();
        let id = line(&mut s, 100.0, 100.0, 300.0, 100.0);
        let dx = if towards_end { 1.0 } else { -1.0 };
        let pts: Vec<_> = (0..8).map(|i| json!([200.0 + dx * 4.0 * f64::from(i), 100.0 - 5.0 * f64::from(i)])).collect();
        s.execute("path.freehand", &json!({"points": pts, "redraw": {"id": id.0, "within": 4}})).unwrap();
        assert_eq!(paths(&s).len(), 1, "no new path");
        let sp = &path(&s, id).subpaths[0];
        let ps: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
        assert!(
            ends_at(sp, kept, Point::new(200.0 + dx * 28.0, 65.0), 0.5),
            "towards the end {towards_end}: the part behind stays and ends where the pen was lifted: {ps:?}"
        );
        let dropped = Point::new(if towards_end { 300.0 } else { 100.0 }, 100.0);
        assert!(!ps.iter().any(|p| p.distance(dropped) < 1.0), "the part ahead is dropped: {ps:?}");
    }
}

/// A stroke that leaves a selected path and comes back to the same point adds a loop there; the
/// path stays closed and keeps its corners.
#[test]
fn a_stroke_back_to_where_it_started_adds_a_loop() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 200.0, 100.0);
    let before = path(&s, id).subpaths[0].anchors.len();
    let loop_pts = json!([[100, 0], [90, -15], [95, -35], [110, -38], [120, -20], [108, -8], [100, 0]]);
    s.execute("path.freehand", &json!({"points": loop_pts, "redraw": {"id": id.0, "within": 4}})).unwrap();
    assert_eq!(paths(&s).len(), 1, "no new path");
    let sp = &path(&s, id).subpaths[0];
    assert!(sp.closed && sp.anchors.len() > before, "{sp:?}");
    let top = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath()).y0;
    assert!(top < -30.0, "the loop: top {top}");
    for corner in [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (0.0, 100.0)] {
        assert!(sp.anchors.iter().any(|a| near(a.p, Point::new(corner.0, corner.1))), "{corner:?} kept");
    }
}

/// On a closed path the stroke replaces the way round it heads from its start, even when that is
/// the longer way: the shape doesn't flip to the other side as the stroke goes on.
#[test]
fn a_redraw_of_a_closed_path_goes_the_way_the_stroke_heads() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 200.0, 100.0);
    // From (20, 0) out to the left, round below the rectangle and up its right side to (180, 0).
    let pts = json!([[20, 0], [10, -15], [-20, -10], [-25, 50], [-20, 120], [100, 125], [220, 120], [225, 50], [210, -10], [190, -12], [180, 0]]);
    s.execute("path.freehand", &json!({"points": pts, "redraw": {"id": id.0, "within": 4}})).unwrap();
    assert_eq!(paths(&s).len(), 1);
    let sp = &path(&s, id).subpaths[0];
    assert!(sp.closed);
    let ps: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    // The rectangle's left, bottom and right sides went with the stroke; its top between 20 and
    // 180 stays.
    for corner in [(0.0, 0.0), (0.0, 100.0), (200.0, 100.0), (200.0, 0.0)] {
        assert!(!ps.iter().any(|p| p.distance(Point::new(corner.0, corner.1)) < 1.0), "{corner:?} replaced: {ps:?}");
    }
    let b = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath());
    assert!(b.y1 > 115.0 && b.x0 < -15.0, "the stroke's way round: {b:?}");
}

/// A stroke lifted farther from the path than Edit selected paths within takes the path with it;
/// one lifted within that distance joins it again, its end bent smoothly onto it.
#[test]
fn a_stroke_lifted_beyond_the_edit_distance_takes_the_path_along() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 200.0, 100.0);
    // A hook out of the right side that ends 8 pt from it.
    let hook = json!([[200, 50], [210, 40], [222, 38], [226, 46], [222, 56], [208, 58]]);
    s.execute("path.freehand", &json!({"points": hook, "redraw": {"id": id.0, "within": 4}})).unwrap();
    let sp = &path(&s, id).subpaths[0];
    assert!(!sp.closed, "8 pt away with 4 pt to edit within: the shape opened");
    let ends = [sp.anchors.first().unwrap().p, sp.anchors.last().unwrap().p];
    assert!(ends.iter().any(|p| p.distance(Point::new(208.0, 58.0)) < 0.5), "it ends where the pen was lifted: {ends:?}");
}

/// A shape with a hole that opens keeps its outline running its own way, so the hole stays a hole.
#[test]
fn opening_a_shape_with_a_hole_keeps_the_hole() {
    for heads_back in [false, true] {
        let mut s = session();
        let outer = rect(&mut s, 0.0, 0.0, 200.0, 200.0);
        let hole = rect(&mut s, 50.0, 50.0, 100.0, 100.0);
        s.execute("select.set", &json!({"ids": [outer.0, hole.0]})).unwrap();
        s.execute("object.compoundPath.make", &json!({})).unwrap();
        let compound = s.doc().unwrap().selection.objects[0];
        let member = |s: &Session, i: usize| s.doc().unwrap().doc.node(compound).unwrap().children().unwrap()[i].clone();
        let (outer_id, sign) = {
            let m = member(&s, 0);
            (m.id, m.path_data().unwrap().subpaths[0].signed_area().signum())
        };
        // A hook out of the top edge, heading one way or the other along it.
        let dx = if heads_back { -1.0 } else { 1.0 };
        let hook: Vec<_> = (0..6).map(|i| json!([100.0 + dx * 6.0 * f64::from(i), -5.0 * f64::from(i)])).collect();
        s.execute("path.freehand", &json!({"points": hook, "redraw": {"id": outer_id.0, "within": 4}})).unwrap();
        let sp = member(&s, 0).path_data().unwrap().subpaths[0].clone();
        assert!(!sp.closed, "heads back {heads_back}: opened");
        assert_eq!(sp.signed_area().signum(), sign, "heads back {heads_back}: the outline runs its own way, the hole stays a hole");
    }
}

/// A stroke across a shape from one point of its outline to another carves off the part it cuts
/// across, the lobe on that side, and keeps the rest, whichever way it is drawn.
#[test]
fn a_stroke_across_a_shape_carves_off_the_part_it_cuts() {
    for reversed in [false, true] {
        let mut s = session();
        // A wide shape with a lobe on top between x = 80 and x = 120.
        let shape = json!([[0, 0], [80, 0], [80, -60], [120, -60], [120, 0], [300, 0], [300, 100], [0, 100]]);
        let id = NodeId(s.execute("path.freehand", &json!({"points": shape, "closed": true, "fidelity": 0.01})).unwrap()["id"].as_u64().unwrap());
        // Across the lobe's base, a little inside the shape.
        let mut cut = vec![json!([70, 0]), json!([85, 8]), json!([100, 10]), json!([115, 8]), json!([130, 0])];
        if reversed {
            cut.reverse();
        }
        s.execute("path.freehand", &json!({"points": cut, "redraw": {"id": id.0, "within": 4}})).unwrap();
        let sp = &path(&s, id).subpaths[0];
        assert!(sp.closed, "reversed {reversed}");
        let b = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath());
        assert!(b.y0 > -20.0, "reversed {reversed}: the lobe (up to y = -60) is carved off: {b:?}");
        assert!(b.x1 > 295.0 && b.y1 > 95.0, "reversed {reversed}: the rest stays: {b:?}");
    }
}

/// A stroke leaving an open path across it (no direction along it) drops the nearer, short side,
/// not most of the path.
#[test]
fn a_stroke_leaving_an_open_path_across_it_drops_the_side_it_is_near() {
    let mut s = session();
    let id = line(&mut s, 100.0, 100.0, 300.0, 100.0);
    // Straight up from x = 280, then bending towards the near end.
    let up = json!([[280, 100], [280, 90], [281, 75], [284, 60], [290, 50]]);
    s.execute("path.freehand", &json!({"points": up, "redraw": {"id": id.0, "within": 4}})).unwrap();
    let sp = &path(&s, id).subpaths[0];
    assert!(ends_at(sp, Point::new(100.0, 100.0), Point::new(290.0, 50.0), 0.5), "the long side stays: {sp:?}");
}

/// A stroke drawn over an open shape's open ends, from near one end to near the other, redraws
/// those ends along the stroke and closes the shape, whichever way it is drawn; the shape's body
/// between stays.
#[test]
fn a_stroke_over_an_open_shapes_ends_closes_it_along_the_stroke() {
    for reversed in [false, true] {
        let mut s = session();
        // A C open on the right: from the top right round the left to the bottom right.
        let c: Vec<_> = (0..=30)
            .map(|i| {
                let a = (40.0 + 280.0 * f64::from(i) / 30.0).to_radians();
                json!([200.0 + 100.0 * a.cos(), 200.0 - 100.0 * a.sin()])
            })
            .collect();
        let id = NodeId(s.execute("path.freehand", &json!({"points": c, "fidelity": 0.5})).unwrap()["id"].as_u64().unwrap());
        let on = |deg: f64| {
            let a = deg.to_radians();
            (200.0 + 100.0 * a.cos(), 200.0 - 100.0 * a.sin())
        };
        // From the C near its top end, out round the open side, back onto it near the bottom end.
        let (a, b) = (on(60.0), on(300.0));
        let mut stroke = vec![json!([a.0, a.1]), json!([290.0, 150.0]), json!([315.0, 200.0]), json!([290.0, 250.0]), json!([b.0, b.1])];
        if reversed {
            stroke.reverse();
        }
        s.execute("path.freehand", &json!({"points": stroke, "redraw": {"id": id.0, "within": 4}})).unwrap();
        assert_eq!(paths(&s).len(), 1, "reversed {reversed}: no new path");
        let sp = &path(&s, id).subpaths[0];
        assert!(sp.closed, "reversed {reversed}: the shape closed");
        let bb = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath());
        assert!(bb.x1 > 310.0 && bb.x0 < 105.0, "reversed {reversed}: closed along the stroke, the body kept: {bb:?}");
        // The old ends (at 40° and 320°) are gone.
        for deg in [40.0, 320.0] {
            let e = on(deg);
            assert!(!sp.anchors.iter().any(|q| q.p.distance(Point::new(e.0, e.1)) < 1.0), "reversed {reversed}: the end at {deg}° is redrawn");
        }
    }
}

/// A stroke that starts and ends on an open path decides by the way it runs along the path at its
/// ends: where it starts it replaces the part it runs along, where it lands it joins the part it runs
/// into, an end that goes straight off or onto the path follows the other end, and when both do it
/// closes only round both pieces beyond. A stroke lifted away from the path ends there. The path is
/// an L whose bottom arm turns up and back over to a hook near the upright arm.
#[test]
fn a_redraw_on_an_open_path_follows_the_way_its_ends_run() {
    // From the upright arm's top (100, 0) down, along the bottom, up the right side, back along the
    // top to the hook, which ends at (160, 60).
    let shape = [[100.0, 0.0], [100.0, 300.0], [400.0, 300.0], [400.0, 100.0], [160.0, 100.0], [160.0, 60.0]];
    // A stroke through `pts`, a point every 2 pt, as a hand draws it.
    let dense = |pts: &[[f64; 2]]| {
        let mut out = vec![json!(pts[0])];
        for w in pts.windows(2) {
            let (a, b) = (Point::new(w[0][0], w[0][1]), Point::new(w[1][0], w[1][1]));
            let n = (a.distance(b) / 2.0).ceil().max(1.0) as usize;
            out.extend((1..=n).map(|i| {
                let q = a.lerp(b, i as f64 / n as f64);
                json!([q.x, q.y])
            }));
        }
        out
    };
    let has = |sp: &craft_geom::SubPath, x: f64, y: f64| sp.anchors.iter().any(|a| a.p.distance(Point::new(x, y)) < 1.0);
    // Over the loop above the path, from the top edge round to the left of the upright arm.
    let over = [[250.0, 40.0], [200.0, -30.0], [100.0, -40.0], [40.0, 0.0]];
    // Each: its name, the stroke, and whether the path is closed and keeps the bottom right corner,
    // the upright arm's top and the hook's end.
    let cases = [
        // Runs along the top towards the hook, then up the upright arm: the hook goes, the end is
        // left where the pen is lifted, on the arm, and the rest of the path stays.
        (
            "towards the hook, landing up the arm",
            vec![[250.0, 100.0], [165.0, 100.0], [130.0, 95.0], [100.0, 90.0], [100.0, 40.0]],
            [false, true, true, false],
        ),
        // Runs along the top away from the hook, then lands running up the arm: the part between
        // is replaced, both ends stay.
        (
            "away from the hook, landing up the arm",
            vec![[250.0, 100.0], [300.0, 100.0], [320.0, 60.0], [250.0, 30.0], [140.0, 40.0], [100.0, 90.0], [100.0, 60.0]],
            [false, false, true, true],
        ),
        // Straight up off the top, over the arm's top, landing running down the arm: the arm's top and
        // the hook go and the path closes round the rest.
        (
            "straight off, landing down the arm",
            [&[[250.0, 100.0]][..], &over, &[[40.0, 120.0], [85.0, 140.0], [100.0, 150.0], [100.0, 180.0]]].concat(),
            [true, true, false, false],
        ),
        // Straight off and straight onto the arm, round both the arm's top and the hook: it closes.
        ("straight off and on, round both", [&[[250.0, 100.0]][..], &over, &[[40.0, 150.0], [100.0, 150.0]]].concat(), [true, true, false, false]),
        // The same loop carried on across the arm and lifted inside: the path ends there; the hook,
        // the shorter side, goes.
        (
            "across the arm, lifted away",
            [&[[250.0, 100.0]][..], &over, &[[40.0, 150.0], [100.0, 150.0], [200.0, 160.0]]].concat(),
            [false, true, true, false],
        ),
    ];
    for (name, stroke, [closed, body, top, hook]) in cases {
        let mut s = session();
        let id = NodeId(s.execute("path.freehand", &json!({"points": shape, "fit": false})).unwrap()["id"].as_u64().unwrap());
        s.execute("path.freehand", &json!({"points": dense(&stroke), "redraw": {"id": id.0, "within": 12}})).unwrap();
        assert_eq!(paths(&s).len(), 1, "{name}: no new path");
        let sp = &path(&s, id).subpaths[0];
        assert_eq!(sp.closed, closed, "{name}: closed: {sp:?}");
        assert_eq!(has(sp, 400.0, 300.0), body, "{name}: the bottom right corner: {sp:?}");
        assert_eq!(has(sp, 100.0, 0.0), top, "{name}: the upright arm's top: {sp:?}");
        assert_eq!(has(sp, 160.0, 60.0), hook, "{name}: the hook's end: {sp:?}");
    }
}

/// A stroke that starts on an open C's upper arm running towards its end, goes round the opening
/// and lands on the lower arm running back into the C closes it into a ring.
#[test]
fn a_stroke_run_over_both_arms_of_a_c_closes_it() {
    let mut s = session();
    let on = |deg: f64| {
        let a = deg.to_radians();
        json!([200.0 + 100.0 * a.cos(), 200.0 - 100.0 * a.sin()])
    };
    let c: Vec<_> = (0..=28).map(|i| on(40.0 + 10.0 * f64::from(i))).collect();
    let id = NodeId(s.execute("path.freehand", &json!({"points": c, "fidelity": 0.5})).unwrap()["id"].as_u64().unwrap());
    let mut stroke: Vec<_> = (0..=8).map(|i| on(56.0 - 2.0 * f64::from(i))).collect();
    stroke.extend([json!([300.0, 160.0]), json!([310.0, 200.0]), json!([300.0, 240.0])]);
    stroke.extend((0..=8).map(|i| on(324.0 - 2.0 * f64::from(i))));
    s.execute("path.freehand", &json!({"points": stroke, "redraw": {"id": id.0, "within": 4}})).unwrap();
    let sp = &path(&s, id).subpaths[0];
    assert!(sp.closed, "a ring: {sp:?}");
    let bb = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath());
    assert!(bb.x0 < 105.0 && bb.x1 > 300.0, "the C's body and the stroke: {bb:?}");
}

/// A tall bump redrawn over most of an open line replaces that part: the ends beyond it stay and
/// the line stays open.
#[test]
fn a_tall_redraw_over_most_of_an_open_line_keeps_its_ends() {
    for reversed in [false, true] {
        let mut s = session();
        let id = line(&mut s, 100.0, 300.0, 700.0, 300.0);
        let mut bump =
            vec![json!([200, 300]), json!([250, 226]), json!([325, 148]), json!([400, 120]), json!([475, 148]), json!([550, 226]), json!([600, 300])];
        if reversed {
            bump.reverse();
        }
        s.execute("path.freehand", &json!({"points": bump, "redraw": {"id": id.0, "within": 12}})).unwrap();
        let sp = &path(&s, id).subpaths[0];
        assert!(!sp.closed, "reversed {reversed}: still open");
        assert!(ends_at(sp, Point::new(100.0, 300.0), Point::new(700.0, 300.0), 1e-6), "reversed {reversed}: both ends stay: {sp:?}");
        assert!(kurbo::Shape::bounding_box(&path(&s, id).to_bezpath()).y0 < 135.0, "reversed {reversed}: the bump");
    }
}

/// A tall arch over one long side of a thin closed shape replaces that side: the result is the
/// bigger of the two shapes the stroke could make, not the arch alone.
#[test]
fn a_tall_arch_over_a_thin_shapes_side_keeps_the_shape() {
    for reversed in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 100.0, 300.0, 600.0, 60.0);
        let mut arch =
            vec![json!([130, 300]), json!([197, 216]), json!([265, 144]), json!([400, 80]), json!([535, 144]), json!([603, 216]), json!([670, 300])];
        if reversed {
            arch.reverse();
        }
        s.execute("path.freehand", &json!({"points": arch, "redraw": {"id": id.0, "within": 12}})).unwrap();
        let sp = &path(&s, id).subpaths[0];
        assert!(sp.closed, "reversed {reversed}");
        for corner in [(100.0, 300.0), (700.0, 300.0), (700.0, 360.0), (100.0, 360.0)] {
            assert!(sp.anchors.iter().any(|a| near(a.p, Point::new(corner.0, corner.1))), "reversed {reversed}: {corner:?} kept: {sp:?}");
        }
        assert!(kurbo::Shape::bounding_box(&path(&s, id).to_bezpath()).y0 < 95.0, "reversed {reversed}: the arch");
    }
}

/// A stroke that comes back near the path, within Edit selected paths within but not on it, joins
/// it again: the shape stays one closed path, and the stroke's end bends onto it, so no anchor
/// lies off the stroke's way back.
#[test]
fn a_stroke_back_near_the_path_joins_it_smoothly() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 200.0, 100.0);
    // A bump out of the top edge that comes back down to 10 pt above it.
    let bump = json!([[40, 0], [45, -20], [60, -40], [80, -45], [100, -40], [115, -25], [120, -10]]);
    s.execute("path.freehand", &json!({"points": bump, "redraw": {"id": id.0, "within": 20}})).unwrap();
    assert_eq!(paths(&s).len(), 1);
    let sp = &path(&s, id).subpaths[0];
    assert!(sp.closed, "joined again: still closed");
    let top = kurbo::Shape::bounding_box(&path(&s, id).to_bezpath()).y0;
    assert!(top < -35.0, "the bump: top {top}");
}

/// With the Pencil's Live preview off, nothing is added to the document while a filled stroke is
/// drawn; the release draws the path with its fill, as one undo step.
#[test]
fn pencil_with_live_preview_off_draws_the_filled_path_on_release() {
    let mut s = session();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.set_tool_option_cmd(&json!({"tool": "pencil", "values": {"livePreview": false, "fill": true}})).unwrap();
    assert_eq!(s.tool_options_of("pencil")["livePreview"], json!(false));
    let v = view();
    s.select_tool("pencil", v).unwrap();
    let count = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let (before, undo) = (count(&s), s.doc().unwrap().history.undo.len());
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    for (x, y) in [(160.0, 110.0), (190.0, 170.0), (120.0, 190.0), (105.0, 120.0)] {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), v).unwrap();
        assert_eq!(count(&s), before, "nothing drawn while the stroke is drawn");
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, 105.0, 120.0), v).unwrap();
    assert_eq!(count(&s), before + 1, "the release draws the path");
    let doc = &s.doc().unwrap().doc;
    let n = doc.layers[0].children().unwrap().last().unwrap();
    assert!(n.path_data().is_some() && !n.appearance.fill_paint().is_none(), "{:?}", n.appearance);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
}

fn shape_anchors(cmd: &str, params: &serde_json::Value) -> usize {
    let mut s = session();
    let r = s.execute(cmd, params).unwrap();
    let doc = &s.doc().unwrap().doc;
    doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().path_data().unwrap().anchors().count()
}

#[test]
fn shape_counts_written_as_whole_floats_are_honoured() {
    let poly = |v: serde_json::Value| shape_anchors("shape.polygon", &json!({"cx": 100, "cy": 100, "radius": 50, "sides": v}));
    assert_eq!(poly(json!(5.0)), 5);
    assert_eq!(poly(json!(5)), 5);
    let star = |v: serde_json::Value| shape_anchors("shape.star", &json!({"cx": 100, "cy": 100, "radius1": 50, "points": v}));
    assert_eq!(star(json!(7.0)), star(json!(7)));
    assert_ne!(star(json!(7.0)), star(json!(5)));
    let spiral = |v: serde_json::Value| shape_anchors("shape.spiral", &json!({"cx": 100, "cy": 100, "radius": 50, "segments": v}));
    assert_eq!(spiral(json!(4.0)), spiral(json!(4)));
    assert_ne!(spiral(json!(4.0)), spiral(json!(10)));
}

#[test]
fn shape_counts_that_are_not_whole_numbers_are_errors() {
    for bad in [json!(5.5), json!(-3), json!(-3.0), json!("5")] {
        let mut s = session();
        assert!(s.execute("shape.polygon", &json!({"cx": 1, "cy": 1, "radius": 5, "sides": bad})).is_err(), "{bad}");
        assert!(s.execute("shape.star", &json!({"cx": 1, "cy": 1, "radius1": 5, "points": bad})).is_err(), "{bad}");
        assert!(s.execute("shape.spiral", &json!({"cx": 1, "cy": 1, "radius": 5, "segments": bad})).is_err(), "{bad}");
    }
}

fn all_at(pts: &[Point], c: Point) -> bool {
    !pts.is_empty() && pts.iter().all(|p| (p.x - c.x).abs() < 1e-6 && (p.y - c.y).abs() < 1e-6)
}

#[test]
fn a_saved_average_with_an_unknown_axis_averages_both_axes() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 200.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let p = json!({"axis": "diagonal"});
    refuses_with(&mut s, "path.average", &p, "`axis` must be one of horizontal, vertical, both");
    s.replay("path.average", &p).unwrap();
    assert!(all_at(&anchor_points(&s, id), Point::new(50.0, 100.0)));
}

#[test]
fn average_averages_anchors_in_selected_groups() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 200.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("path.average", &json!({"axis": "both"})).unwrap();
    let c = Point::new(150.0, 150.0);
    assert!(all_at(&anchor_points(&s, a), c), "{:?}", anchor_points(&s, a));
    assert!(all_at(&anchor_points(&s, b), c), "{:?}", anchor_points(&s, b));
}

#[test]
fn average_averages_anchors_in_a_selected_compound_path() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 200.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let cp = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [cp.0]})).unwrap();
    s.execute("path.average", &json!({"axis": "both"})).unwrap();
    let st = s.doc().unwrap();
    let node = st.doc.node(cp).unwrap();
    assert!(matches!(node.kind, NodeKind::Compound { .. }), "{}", node.kind_label());
    let pts: Vec<Point> =
        node.children().unwrap().iter().flat_map(|c| c.path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect::<Vec<_>>()).collect();
    assert_eq!(pts.len(), 8, "{pts:?}");
    assert!(all_at(&pts, Point::new(150.0, 150.0)), "{pts:?}");
}

#[test]
fn average_with_nothing_selected_is_an_error() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    assert!(s.execute("path.average", &json!({"axis": "both"})).is_err());
}

#[test]
fn average_leaves_sibling_geometry_unchanged_on_partial_selection() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 200.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let orig_b = path(&s, b).clone();

    // Select group, but add-select one anchor on descendant a
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();

    // Average should not move b's anchors
    s.execute("path.average", &json!({"axis": "both"})).unwrap();
    assert_eq!(path(&s, b), orig_b);
}

#[test]
fn average_skips_locked_descendants_in_group() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 200.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let orig_b = path(&s, b).clone();

    // Lock descendant b
    s.execute("object.lock", &json!({"ids": [b.0]})).unwrap();

    // Select group and run average
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("path.average", &json!({"axis": "both"})).unwrap();

    // b was locked so it remains unchanged; a is averaged on its own corners.
    assert_eq!(path(&s, b), orig_b);
    assert!(all_at(&anchor_points(&s, a), Point::new(50.0, 50.0)), "{:?}", anchor_points(&s, a));
}

#[test]
fn selection_edge_drag_shears_and_keeps_the_opposite_edge_fixed() {
    use vectorcraft_tools::Cursor;

    let mut s = session();
    let v = view();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
    s.select_tool("selection", v).unwrap();
    let original = path(&s, id);
    let undo = undo_steps(&s);
    let tests = [
        ((160.0, 92.0), (200.0, 92.0), Cursor::ShearH, true, 100.0),
        ((160.0, 268.0), (200.0, 268.0), Cursor::ShearH, true, 260.0),
        ((92.0, 155.0), (92.0, 195.0), Cursor::ShearV, false, 100.0),
        ((308.0, 155.0), (308.0, 195.0), Cursor::ShearV, false, 300.0),
    ];
    let none = Mods::default();
    assert_eq!(s.cursor(Point::new(200.0, 100.0), none, v), Cursor::ResizeV, "the top size handle still resizes");
    assert!(matches!(s.cursor(Point::new(93.0, 93.0), none, v), Cursor::RotateToward(_)));
    for (start, end, cursor, horizontal, moving_edge) in tests {
        assert_eq!(s.cursor(Point::new(start.0, start.1), none, v), cursor);
        drag(&mut s, "selection", &[start, end], none);
        let sheared = path(&s, id);
        for (before, after) in original.subpaths[0].anchors.iter().zip(&sheared.subpaths[0].anchors) {
            let expected = if horizontal && before.p.y == moving_edge {
                Point::new(before.p.x + 40.0, before.p.y)
            } else if !horizontal && before.p.x == moving_edge {
                Point::new(before.p.x, before.p.y + 40.0)
            } else {
                before.p
            };
            assert!(after.p.distance(expected) < 1e-6, "expected {expected:?}, got {:?}", after.p);
        }
        assert_eq!(undo_steps(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&s, id), original);
    }
}

#[test]
fn selection_edge_drag_uses_the_center_when_alt_is_pressed_at_release() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
    let original = path(&s, id);
    let undo = undo_steps(&s);

    drag(&mut s, "selection", &[(160.0, 92.0), (200.0, 92.0)], Mods { alt: true, ..Mods::default() });
    let sheared = path(&s, id);
    for (before, after) in original.subpaths[0].anchors.iter().zip(&sheared.subpaths[0].anchors) {
        let offset = if before.p.y == 100.0 { 40.0 } else { -40.0 };
        assert!(near(after.p, Point::new(before.p.x + offset, before.p.y)), "anchor moved to {:?}", after.p);
    }
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id), original);
}

#[test]
fn selection_edge_release_applies_its_position_and_modifiers() {
    let releases = [
        (Some(180.0), 200.0, false, false),
        (Some(180.0), 200.0, false, true),
        (None, 200.0, false, false),
        (None, 160.0, false, true),
        (Some(200.0), 200.0, true, false),
        (Some(200.0), 200.0, false, true),
        (Some(180.0), 160.0, false, false),
        (Some(180.0), 161.0, false, false),
        (None, 163.0, false, false),
        (None, 157.0, false, true),
    ];
    for (intermediate, release_x, held_alt, alt) in releases {
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
        s.select_tool("selection", view()).unwrap();
        let original = path(&s, id);
        let undo = undo_steps(&s);
        s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 92.0), view()).unwrap();
        if let Some(x) = intermediate {
            s.pointer(&PointerEvent::new(PointerKind::Drag, x, 92.0).with_mods(Mods { alt: held_alt, ..Mods::default() }), view()).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, release_x, 92.0).with_mods(Mods { alt, ..Mods::default() }), view()).unwrap();
        let result = path(&s, id);
        for (before, after) in original.subpaths[0].anchors.iter().zip(&result.subpaths[0].anchors) {
            let dx = if before.p.y == 100.0 {
                release_x - 160.0
            } else if alt {
                160.0 - release_x
            } else {
                0.0
            };
            assert!(near(after.p, Point::new(before.p.x + dx, before.p.y)), "release {release_x}, alt {alt}: {:?}", after.p);
        }
        assert_eq!(undo_steps(&s), undo + usize::from(release_x != 160.0));
        if intermediate.is_some_and(|x| x != 160.0) || release_x != 160.0 {
            assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
        }
        if release_x != 160.0 {
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(path(&s, id), original);
        }
    }
}

#[test]
fn selection_edge_click_selects_art_or_empty_canvas_without_an_edit() {
    for (under, stationary_drag) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = session();
        let behind = under.then(|| rect(&mut s, 140.0, 80.0, 40.0, 15.0));
        let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
        let original = path(&s, id);
        let undo = undo_steps(&s);
        s.select_tool("selection", view()).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 92.0), view()).unwrap();
        if stationary_drag {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 160.0, 92.0), view()).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 160.0, 92.0), view()).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, behind.into_iter().collect::<Vec<_>>());
        assert_eq!(path(&s, id), original);
        assert_eq!(undo_steps(&s), undo);
    }
}

#[test]
fn selection_edge_escape_cancels_the_preview_and_allows_another_drag() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
    s.select_tool("selection", view()).unwrap();
    let original = path(&s, id);
    let undo = undo_steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 92.0), view()).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 180.0, 92.0), view()).unwrap();
    assert_ne!(path(&s, id), original);
    s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
    assert_eq!(path(&s, id), original);
    assert_eq!(undo_steps(&s), undo);
    drag(&mut s, "selection", &[(160.0, 92.0), (200.0, 92.0)], Mods::default());
    assert_ne!(path(&s, id), original);
    assert_eq!(undo_steps(&s), undo + 1);
}

#[test]
fn selection_edge_targets_respect_modifiers_reach_and_degenerate_bounds() {
    use vectorcraft_tools::Cursor;

    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 160.0);
    s.select_tool("selection", view()).unwrap();
    let edge = Point::new(160.0, 92.0);
    assert_eq!(s.cursor(edge, Mods::default(), view()), Cursor::ShearH);
    assert_eq!(s.cursor(edge, Mods { alt: true, ..Mods::default() }, view()), Cursor::ShearH);
    for mods in [
        Mods { cmd: true, ..Mods::default() },
        Mods { ctrl: true, ..Mods::default() },
        Mods { shift: true, ..Mods::default() },
        Mods { space: true, ..Mods::default() },
    ] {
        assert!(!matches!(s.cursor(edge, mods, view()), Cursor::ShearH | Cursor::ShearV));
    }
    for y in [88.0 - 0.1, 95.0, 101.0] {
        assert!(!matches!(s.cursor(Point::new(160.0, y), Mods::default(), view()), Cursor::ShearH | Cursor::ShearV));
    }
    line(&mut s, 100.0, 100.0, 300.0, 100.0);
    assert!(!matches!(s.cursor(edge, Mods::default(), view()), Cursor::ShearH | Cursor::ShearV));
}

#[test]
fn selection_edge_jitter_stays_a_click_until_the_screen_threshold() {
    for zoom in [1.0, 2.0] {
        for drag_x in [None, Some(1.0), Some(-1.0)] {
            for under in [false, true] {
                let mut s = session();
                let behind = under.then(|| rect(&mut s, 140.0, 80.0, 40.0, 19.0));
                let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
                let v = ViewInfo { zoom, ..view() };
                let edge_y = 100.0 - 8.0 / zoom;
                s.select_tool("selection", v).unwrap();
                let original = path(&s, id);
                let undo = undo_steps(&s);
                s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, edge_y), v).unwrap();
                if let Some(dx) = drag_x {
                    s.pointer(&PointerEvent::new(PointerKind::Drag, 160.0 + dx, edge_y), v).unwrap();
                }
                s.pointer(&PointerEvent::new(PointerKind::Up, 161.0, edge_y), v).unwrap();
                assert_eq!(s.doc().unwrap().selection.objects, behind.into_iter().collect::<Vec<_>>(), "zoom {zoom}, drag {drag_x:?}");
                assert_eq!(path(&s, id), original);
                assert_eq!(undo_steps(&s), undo);
            }
        }
    }
}

#[test]
fn selection_edge_click_keeps_the_press_modifiers() {
    for press_alt in [false, true] {
        for release_mods in
            [Mods { shift: true, ..Mods::default() }, Mods { alt: true, ..Mods::default() }, Mods { cmd: true, ..Mods::default() }, Mods::default()]
        {
            let mut s = session();
            let behind = rect(&mut s, 140.0, 80.0, 40.0, 15.0);
            let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
            s.select_tool("selection", view()).unwrap();
            let original = path(&s, id);
            let undo = undo_steps(&s);
            s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 92.0).with_mods(Mods { alt: press_alt, ..Mods::default() }), view()).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Up, 160.0, 92.0).with_mods(release_mods), view()).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, vec![behind], "press Alt {press_alt}, release {release_mods:?}");
            assert_eq!(path(&s, id), original);
            assert_eq!(undo_steps(&s), undo);
        }
    }
}

#[test]
fn selection_edge_click_and_escape_preserve_an_existing_preview() {
    for cancel in [false, true] {
        for jitter in [false, true] {
            let mut s = session();
            let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
            s.select_tool("selection", view()).unwrap();
            let original = path(&s, id);
            let undo = undo_steps(&s);
            s.begin_interaction("External move").unwrap();
            s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 20]})).unwrap();
            let preview = path(&s, id);
            assert_ne!(preview, original);
            s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 112.0), view()).unwrap();
            if jitter {
                s.pointer(&PointerEvent::new(PointerKind::Drag, 161.0, 112.0), view()).unwrap();
            }
            if cancel {
                s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, 161.0, 112.0), view()).unwrap();
            }
            assert_eq!(path(&s, id), preview, "cancel {cancel}, jitter {jitter}");
            assert!(s.in_interaction());
            assert_eq!(undo_steps(&s), undo);
            s.cancel_interaction().unwrap();
            assert_eq!(path(&s, id), original);
        }
    }
}

#[test]
fn selection_edge_drag_preserves_an_external_preview() {
    for cancel in [false, true] {
        for send_drag in [false, true] {
            let mut s = session();
            let id = rect(&mut s, 100.0, 100.0, 200.0, 160.0);
            s.select_tool("selection", view()).unwrap();
            let original = path(&s, id);
            let undo = undo_steps(&s);
            s.begin_interaction("External move").unwrap();
            s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 20]})).unwrap();
            let preview = path(&s, id);
            s.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 112.0), view()).unwrap();
            if send_drag {
                s.pointer(&PointerEvent::new(PointerKind::Drag, 180.0, 112.0), view()).unwrap();
            }
            assert_eq!(path(&s, id), preview);
            if cancel {
                s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 112.0), view()).unwrap();
            }
            assert_eq!(path(&s, id), preview);
            assert!(s.in_interaction());
            assert_eq!(undo_steps(&s), undo);
            s.cancel_interaction().unwrap();
            assert_eq!(path(&s, id), original);
        }
    }
}
