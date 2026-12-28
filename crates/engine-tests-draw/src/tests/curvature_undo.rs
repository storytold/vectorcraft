//! Undo, Redo and other edits outside the Curvature tool while it draws a path or goes on from the
//! end of one: drawing goes on from the path as it then is.

use craft_geom::{Point, SubPath};
use serde_json::json;
use vectorcraft_tools::draw2::curvature_spline;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use super::session;
use crate::*;

/// Points clicked, and whether each is a corner.
const CLICKS: [(f64, f64, bool); 5] =
    [(100.0, 300.0, false), (200.0, 210.0, false), (310.0, 330.0, false), (420.0, 240.0, true), (530.0, 350.0, false)];
/// Where the click after Undo goes.
const NEXT: (f64, f64, bool) = (480.0, 120.0, false);

fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() }
}

fn event(s: &mut Session, kind: PointerKind, (x, y): (f64, f64), mods: Mods) {
    s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), view()).unwrap();
}

/// Clicks with Alt held where the point is a corner.
fn click(s: &mut Session, clicks: &[(f64, f64, bool)]) {
    for &(x, y, alt) in clicks {
        let mods = Mods { alt, ..Mods::default() };
        event(s, PointerKind::Down, (x, y), mods);
        event(s, PointerKind::Up, (x, y), mods);
    }
}

/// A session where the Curvature tool has drawn `clicks`.
fn drawing(clicks: &[(f64, f64, bool)]) -> Session {
    let mut s = session();
    s.select_tool("curvature", view()).unwrap();
    click(&mut s, clicks);
    s
}

fn run(s: &mut Session, cmd: &str) {
    s.execute(cmd, &json!({})).unwrap();
}

/// The first subpath of every path in the document.
fn subpaths(s: &Session) -> Vec<SubPath> {
    let mut found = vec![];
    s.doc().unwrap().doc.walk(|n| found.extend(n.path_data().map(|p| p.subpaths[0].clone())));
    found
}

/// The document holds one path, the curve the tool draws through `clicks`.
#[track_caller]
fn assert_drawn(s: &Session, clicks: &[(f64, f64, bool)], closed: bool) {
    let points: Vec<_> = clicks.iter().map(|&(x, y, corner)| (Point::new(x, y), corner)).collect();
    assert_same(&subpaths(s), &curvature_spline(&points, closed));
}

/// `found` is the one path `want`.
#[track_caller]
fn assert_same(found: &[SubPath], want: &SubPath) {
    let [got] = found else { panic!("one path: {found:?}") };
    assert_eq!((got.closed, got.anchors.len()), (want.closed, want.anchors.len()));
    for (a, b) in got.anchors.iter().zip(&want.anchors) {
        assert!([(a.p, b.p), (a.h_in, b.h_in), (a.h_out, b.h_out)].iter().all(|(a, b)| a.distance(*b) < 1e-6), "{a:?} != {b:?}");
    }
}

/// Undo takes back the last point and the next click adds one to the same path, a corner staying a
/// corner; so do several Undos and a Redo.
#[test]
fn undo_takes_back_a_point_and_drawing_goes_on() {
    let mut s = drawing(&CLICKS);
    run(&mut s, "edit.undo");
    assert_drawn(&s, &CLICKS[..4], false);
    assert!(s.tool_ends_on_escape(view()), "the path is still being drawn");
    click(&mut s, &[NEXT]);
    let on = [&CLICKS[..4], &[NEXT]].concat();
    assert_drawn(&s, &on, false);
    for _ in 0..3 {
        run(&mut s, "edit.undo");
    }
    assert_drawn(&s, &CLICKS[..2], false);
    run(&mut s, "edit.redo");
    run(&mut s, "edit.redo");
    click(&mut s, &[CLICKS[4]]);
    assert_drawn(&s, &CLICKS, false);
}

/// Undo of the first point leaves no path, and Redo brings back one that the next click goes on.
#[test]
fn undo_and_redo_of_the_first_point() {
    let mut s = drawing(&CLICKS[..1]);
    run(&mut s, "edit.undo");
    assert_eq!(subpaths(&s), []);
    run(&mut s, "edit.redo");
    click(&mut s, &CLICKS[1..3]);
    assert_drawn(&s, &CLICKS[..3], false);
    // After Undo of every point, a click starts a new path.
    for _ in 0..3 {
        run(&mut s, "edit.undo");
    }
    click(&mut s, &CLICKS[2..4]);
    assert_drawn(&s, &CLICKS[2..4], false);
}

/// Undo of the click that closed the path opens it, and the next click adds a point. Redo closes it
/// again, and the next click starts another path.
#[test]
fn undo_of_closing_goes_on_drawing() {
    let start = (CLICKS[0].0, CLICKS[0].1, false);
    let mut s = drawing(&CLICKS[..3]);
    click(&mut s, &[start]);
    assert_drawn(&s, &CLICKS[..3], true);
    run(&mut s, "edit.undo");
    assert_drawn(&s, &CLICKS[..3], false);
    run(&mut s, "edit.redo");
    assert_drawn(&s, &CLICKS[..3], true);
    run(&mut s, "edit.undo");
    click(&mut s, &CLICKS[3..4]);
    assert_drawn(&s, &CLICKS[..4], false);
    click(&mut s, &[start]);
    run(&mut s, "edit.undo");
    run(&mut s, "edit.redo");
    click(&mut s, &[NEXT]);
    assert_eq!(subpaths(&s).iter().map(|sp| (sp.closed, sp.anchors.len())).collect::<Vec<_>>(), [(true, 4), (false, 1)]);
}

/// Undo of a point turned to a corner, and of a dragged point, puts it back for the clicks after it.
#[test]
fn undo_of_a_corner_and_of_a_drag_keeps_the_points_as_they_were() {
    let (x, y, _) = CLICKS[1];
    let mut s = drawing(&CLICKS[..3]);
    click(&mut s, &[(x, y, true)]);
    run(&mut s, "edit.undo");
    event(&mut s, PointerKind::Down, (x, y), Mods::default());
    event(&mut s, PointerKind::Drag, (x + 40.0, y - 60.0), Mods::default());
    event(&mut s, PointerKind::Up, (x + 40.0, y - 60.0), Mods::default());
    assert_ne!(subpaths(&s)[0].anchors[1].p, Point::new(x, y), "the drag moved the point");
    run(&mut s, "edit.undo");
    click(&mut s, &CLICKS[3..4]);
    assert_drawn(&s, &CLICKS[..4], false);
}

/// Two points draw a straight line, corners or not: Undo of turning one to a corner still makes it
/// smooth for the next click.
#[test]
fn undo_of_a_corner_on_a_straight_line() {
    let (x, y, _) = CLICKS[1];
    let mut s = drawing(&CLICKS[..2]);
    let steps = s.doc().unwrap().history.undo.len();
    click(&mut s, &[(x, y, true)]);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    run(&mut s, "edit.undo");
    click(&mut s, &CLICKS[2..3]);
    assert_drawn(&s, &CLICKS[..3], false);
}

/// Undo across repeated corner toggles restores the flags of the original straight line.
#[test]
fn undo_of_repeated_corner_toggles_restores_smoothness() {
    let (x, y, _) = CLICKS[1];
    let mut s = drawing(&CLICKS[..2]);
    for _ in 0..3 {
        click(&mut s, &[(x, y, true)]);
    }
    for _ in 0..3 {
        run(&mut s, "edit.undo");
    }
    click(&mut s, &CLICKS[2..3]);
    assert_drawn(&s, &CLICKS[..3], false);
}

/// Backspace after Undo removes the point now last, or the one that was clicked before the point
/// taken back was placed.
#[test]
fn backspace_after_undo_removes_the_current_point() {
    for (picked, left) in [(None, [CLICKS[0], CLICKS[1]]), (Some(CLICKS[1]), [CLICKS[0], CLICKS[2]])] {
        let mut s = drawing(&CLICKS[..3]);
        click(&mut s, picked.as_slice());
        click(&mut s, &CLICKS[3..4]);
        run(&mut s, "edit.undo");
        assert!(s.tool_claims_key(ToolKey::Backspace, view()));
        s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
        assert_drawn(&s, &left, false);
    }
}

/// Undo back past a deleted point and the corner placed after it brings back a smooth point.
#[test]
fn undo_past_a_replaced_point_brings_back_the_first_one() {
    let mut s = drawing(&CLICKS[..2]);
    s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
    click(&mut s, &[(250.0, 150.0, true)]);
    run(&mut s, "edit.undo");
    run(&mut s, "edit.undo");
    click(&mut s, &CLICKS[2..3]);
    assert_drawn(&s, &CLICKS[..3], false);
}

/// A point clicked stays the current one after an edit of the path's color: Backspace removes it.
#[test]
fn a_new_color_keeps_the_current_point() {
    let mut s = drawing(&CLICKS[..4]);
    click(&mut s, &CLICKS[1..2]);
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
    assert_drawn(&s, &[CLICKS[0], CLICKS[2], CLICKS[3]], false);
}

/// A path moved with the arrow keys while it is drawn stays where it was moved to, after Undo too.
#[test]
fn a_nudged_path_goes_on_from_where_it_is() {
    let moved = |clicks: &[(f64, f64, bool)]| clicks.iter().map(|&(x, y, corner)| (x + 10.0, y, corner)).collect::<Vec<_>>();
    let mut s = drawing(&CLICKS[..3]);
    s.execute("object.nudge", &json!({"dx": 10, "dy": 0})).unwrap();
    click(&mut s, &[NEXT]);
    assert_drawn(&s, &[moved(&CLICKS[..3]), vec![NEXT]].concat(), false);
    run(&mut s, "edit.undo");
    click(&mut s, &CLICKS[4..]);
    assert_drawn(&s, &[moved(&CLICKS[..3]), CLICKS[4..].to_vec()].concat(), false);
}

/// Undo of a point added after uneven scaling lets the next click continue the scaled path.
#[test]
fn an_unevenly_scaled_path_goes_on_after_undo() {
    let mut s = drawing(&CLICKS[..3]);
    s.execute("object.scale", &json!({"sx": 150, "sy": 50, "origin": [0, 0]})).unwrap();
    click(&mut s, &CLICKS[3..4]);
    run(&mut s, "edit.undo");
    click(&mut s, &[NEXT]);
    let mut expected = CLICKS[..3].iter().map(|&(x, y, corner)| (x * 1.5, y * 0.5, corner)).collect::<Vec<_>>();
    expected.push(NEXT);
    assert_drawn(&s, &expected, false);
}

/// Going on from the end of a selected path: after Undo the next click curves through the point then
/// last as if the point taken back had not been placed.
#[test]
fn undo_on_a_selected_path_goes_on_as_if_the_point_had_not_been_placed() {
    let selected = || {
        let mut s = session();
        let anchors = json!([{"x": 100, "y": 500}, {"x": 200, "y": 420}, {"x": 320, "y": 480}]);
        let id = s.execute("path.create", &json!({ "anchors": anchors })).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("select.anchors", &json!({"id": id, "anchors": [[0, 2]], "mode": "set"})).unwrap();
        s.select_tool("curvature", view()).unwrap();
        s
    };
    let place = |s: &mut Session, corner: bool, dragged: bool| {
        click(s, &[(430.0, 400.0, corner)]);
        if dragged {
            event(s, PointerKind::Down, (430.0, 400.0), Mods::default());
            event(s, PointerKind::Drag, (400.0, 360.0), Mods::default());
            event(s, PointerKind::Up, (400.0, 360.0), Mods::default());
        }
    };
    for (corner, dragged) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut direct = selected();
        place(&mut direct, corner, dragged);
        click(&mut direct, &[NEXT]);
        let mut undone = selected();
        place(&mut undone, corner, dragged);
        click(&mut undone, &[(560.0, 480.0, !corner)]);
        run(&mut undone, "edit.undo");
        click(&mut undone, &[NEXT]);
        let want = subpaths(&direct);
        assert_eq!(want[0].anchors.len(), 5);
        assert_same(&subpaths(&undone), &want[0]);
    }
}
