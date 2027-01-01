//! Undo, Redo and other edits outside the Curvature tool while it draws a path or goes on from the
//! end of one: drawing goes on from the path as it then is.

use craft_geom::{Point, SubPath};
use serde_json::json;
use vectorcraft_tools::draw2::curvature_spline;
use vectorcraft_tools::{Cursor, Mods, PointerEvent, PointerKind, ToolKey};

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

/// A selected line that reuses the undone path's id stays unchanged when drawing starts again.
#[test]
fn undo_past_creation_leaves_a_selected_path_with_the_reused_id_alone() {
    let mut s = drawing(&CLICKS[..2]);
    let original = s.doc().unwrap().selection.objects[0];
    run(&mut s, "edit.undo");
    run(&mut s, "edit.undo");
    assert!(subpaths(&s).is_empty());

    let anchors = json!([{"x": 100, "y": 300}, {"x": 200, "y": 210}]);
    let id = s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].clone();
    assert_eq!(id.as_u64(), Some(original.0), "the line reused the path's id");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let line = subpaths(&s).remove(0);
    assert_eq!(s.cursor(Point::new(200.0, 210.0), Mods::default(), view()), Cursor::PenContinue);
    click(&mut s, &[NEXT]);

    let st = s.doc().unwrap();
    let kept = &st.doc.node(original).unwrap().path_data().unwrap().subpaths[0];
    assert_same(std::slice::from_ref(kept), &line);
    assert_eq!(subpaths(&s).len(), 2);
    let new = st.selection.objects[0];
    assert_ne!(new, original);
    let start = &st.doc.node(new).unwrap().path_data().unwrap().subpaths[0];
    assert_same(std::slice::from_ref(start), &curvature_spline(&[(Point::new(NEXT.0, NEXT.1), NEXT.2)], false));
}

/// The same after Undo with the button still held, and with the history cleared once the line is
/// there and the pointer has moved.
#[test]
fn undo_before_the_release_and_clear_history_leave_the_new_path_alone() {
    let mut s = drawing(&[]);
    event(&mut s, PointerKind::Down, (CLICKS[0].0, CLICKS[0].1), Mods::default());
    let original = s.doc().unwrap().selection.objects[0];
    run(&mut s, "edit.undo");
    let id = s.execute("path.create", &json!({"anchors": [{"x": 300, "y": 300}]})).unwrap()["id"].clone();
    assert_eq!(id.as_u64(), Some(original.0), "the new path reused the id");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    event(&mut s, PointerKind::Up, (CLICKS[0].0, CLICKS[0].1), Mods::default());
    run(&mut s, "edit.clearHistory");
    click(&mut s, &[NEXT]);
    assert_eq!(subpaths(&s).iter().map(|sp| sp.anchors.len()).collect::<Vec<_>>(), [1, 1]);
}

/// Clear History after several points were taken back keeps only the steps the document still has, so a new
/// path with the reused ID is not the one that was being drawn.
#[test]
fn clear_history_after_undo_of_several_points_leaves_the_new_path_alone() {
    let mut s = drawing(&CLICKS[..3]);
    let original = s.doc().unwrap().selection.objects[0];
    for _ in 0..3 {
        run(&mut s, "edit.undo");
    }
    let id = s.execute("path.create", &json!({"anchors": [{"x": 300, "y": 300}]})).unwrap()["id"].clone();
    assert_eq!(id.as_u64(), Some(original.0), "the new path reused the id");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    run(&mut s, "edit.clearHistory");
    click(&mut s, &[NEXT]);
    assert_eq!(subpaths(&s).iter().map(|sp| sp.anchors.len()).collect::<Vec<_>>(), [1, 1]);
}

/// A point removed by a command leaves the others their flags: the corner stays one when the line left has
/// as many points as the path had before the corner was placed.
#[test]
fn a_point_removed_by_a_command_leaves_the_corner_after_it() {
    let clicks = [CLICKS[0], CLICKS[1], (310.0, 330.0, true)];
    let mut s = drawing(&clicks);
    let id = s.doc().unwrap().selection.objects[0];
    s.execute("path.removeAnchor", &json!({"id": id.0, "subpath": 0, "anchor": 1, "curvature": true})).unwrap();
    click(&mut s, &[NEXT]);
    assert_drawn(&s, &[clicks[0], clicks[2], NEXT], false);
}

/// A point that a command moves and turns into a corner is a corner, and the next click goes on from the path.
#[test]
fn a_point_moved_and_converted_by_a_command_is_a_corner() {
    let mut s = drawing(&CLICKS[..3]);
    let id = s.doc().unwrap().selection.objects[0];
    s.execute("path.convertAnchor", &json!({"id": id.0, "anchor": 1, "to": "corner", "at": [230, 190]})).unwrap();
    click(&mut s, &[NEXT]);
    assert_drawn(&s, &[CLICKS[0], (230.0, 190.0, true), CLICKS[2], NEXT], false);
}

/// A path reversed and scaled between two events of the tool keeps its corner and its current point where
/// they went, with an even scale and with an uneven one.
#[test]
fn a_reversed_and_scaled_path_keeps_its_corner_and_current_point() {
    let clicks = [CLICKS[0], (200.0, 210.0, true), CLICKS[2], (420.0, 240.0, false)];
    for (sx, sy) in [(50.0, 50.0), (150.0, 50.0)] {
        let mut s = drawing(&clicks);
        run(&mut s, "path.reverse");
        s.execute("object.scale", &json!({"sx": sx, "sy": sy, "origin": [0, 0]})).unwrap();
        s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
        let left = [clicks[2], clicks[1], clicks[0]].map(|(x, y, corner)| (x * sx / 100.0, y * sy / 100.0, corner));
        assert_drawn(&s, &left, false);
    }
}

/// An uneven scale, also one with a quarter turn, can bring the sides of a path to the proportions they have from
/// its other end. The current point stays the last one.
#[test]
fn a_scale_that_looks_like_a_reversal_keeps_the_current_point() {
    let clicks = [(100.0, 100.0, true), (200.0, 100.0, true), (200.0, 300.0, true)];
    for (matrix, left) in [
        ([1.0, 0.0, 0.0, 0.25, 0.0, 0.0], [(100.0, 25.0, true), (200.0, 25.0, true)]),
        ([0.0, 1.0, -0.25, 0.0, 0.0, 0.0], [(-25.0, 100.0, true), (-25.0, 200.0, true)]),
    ] {
        let mut s = drawing(&clicks);
        s.execute("object.transform", &json!({"matrix": matrix})).unwrap();
        s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
        assert_drawn(&s, &left, false);
    }
}

/// A path reversed and moved, evenly scaled or turned between two events of the tool keeps its current point, also
/// where its corners would fit a quarter turn or a mirror with an uneven scale.
#[test]
fn a_reversed_and_moved_or_scaled_corner_keeps_its_current_point() {
    let clicks = [(100.0, 100.0, true), (200.0, 100.0, true), (200.0, 300.0, true)];
    for (command, params, left) in [
        ("object.move", json!({"dx": 40, "dy": 0}), [(240.0, 100.0, true), (140.0, 100.0, true)]),
        ("object.scale", json!({"sx": 50, "sy": 50, "origin": [0, 0]}), [(100.0, 50.0, true), (50.0, 50.0, true)]),
        // Half a turn at half the size.
        ("object.transform", json!({"matrix": [-0.5, 0, 0, -0.5, 500, 500]}), [(400.0, 450.0, true), (450.0, 450.0, true)]),
    ] {
        let mut s = drawing(&clicks);
        run(&mut s, "path.reverse");
        s.execute(command, &params).unwrap();
        s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
        assert_drawn(&s, &left, false);
    }
}

/// The two points that Undo leaves go on being drawn after a scale changed the length of their line.
#[test]
fn a_line_left_by_undo_and_scaled_goes_on() {
    for (sx, sy) in [(50.0, 50.0), (150.0, 50.0)] {
        let mut s = drawing(&CLICKS[..3]);
        run(&mut s, "edit.undo");
        s.execute("object.scale", &json!({"sx": sx, "sy": sy, "origin": [0, 0]})).unwrap();
        click(&mut s, &[NEXT]);
        let [a, b] = [CLICKS[0], CLICKS[1]].map(|(x, y, corner)| (x * sx / 100.0, y * sy / 100.0, corner));
        assert_drawn(&s, &[a, b, NEXT], false);
    }
}

/// A corner made by a double-click stays one after Undo, a move of the pointer and Redo.
#[test]
fn redo_of_a_double_click_brings_back_the_corner() {
    let (x, y, _) = CLICKS[1];
    let mut s = drawing(&CLICKS[..2]);
    event(&mut s, PointerKind::DoubleClick, (x, y), Mods::default());
    run(&mut s, "edit.undo");
    event(&mut s, PointerKind::Move, (NEXT.0, NEXT.1), Mods::default());
    run(&mut s, "edit.redo");
    click(&mut s, &CLICKS[2..3]);
    assert_drawn(&s, &[CLICKS[0], (x, y, true), CLICKS[2]], false);
}

/// A path reversed while it is drawn keeps its corners and its current point where they are.
#[test]
fn a_reversed_path_keeps_its_corner_and_current_point() {
    let clicks = [CLICKS[0], (200.0, 210.0, true), CLICKS[2], (420.0, 240.0, false)];
    let mut s = drawing(&clicks);
    run(&mut s, "path.reverse");
    s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
    assert_drawn(&s, &[clicks[2], clicks[1], clicks[0]], false);
}

/// Clear History keeps the path, and the next click adds a point to it, after Undo of that click too.
#[test]
fn drawing_goes_on_after_clear_history() {
    let mut s = drawing(&CLICKS[..3]);
    run(&mut s, "edit.clearHistory");
    click(&mut s, &CLICKS[3..4]);
    assert_drawn(&s, &CLICKS[..4], false);
    run(&mut s, "edit.undo");
    click(&mut s, &[NEXT]);
    assert_drawn(&s, &[&CLICKS[..3], &[NEXT]].concat(), false);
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

/// Redo restores the dragged point as the current one even when Undo came before the release.
#[test]
fn redo_of_a_drag_undone_while_held_restores_the_point_backspace_removes() {
    let (x, y, corner) = CLICKS[1];
    let to = (x + 40.0, y - 60.0);
    let mut s = drawing(&CLICKS[..3]);
    event(&mut s, PointerKind::Down, (x, y), Mods::default());
    event(&mut s, PointerKind::Drag, to, Mods::default());
    let dragged = [CLICKS[0], (to.0, to.1, corner), CLICKS[2]];
    assert_drawn(&s, &dragged, false);

    run(&mut s, "edit.undo");
    event(&mut s, PointerKind::Up, to, Mods::default());
    event(&mut s, PointerKind::Move, (NEXT.0, NEXT.1), Mods::default());
    assert_drawn(&s, &CLICKS[..3], false);
    run(&mut s, "edit.redo");
    assert_drawn(&s, &dragged, false);
    s.tool_key(ToolKey::Backspace, Mods::default(), view()).unwrap();
    assert_drawn(&s, &[CLICKS[0], CLICKS[2]], false);
}

/// Two points draw a straight line, corners or not: Undo of turning one to a corner still makes it
/// smooth for the next click.
#[test]
fn undo_of_a_corner_on_a_straight_line() {
    let (x, y, _) = CLICKS[1];
    for double_click in [false, true] {
        let mut s = drawing(&CLICKS[..2]);
        let steps = s.doc().unwrap().history.undo.len();
        click(&mut s, &[(x, y, !double_click)]);
        if double_click {
            event(&mut s, PointerKind::DoubleClick, (x, y), Mods::default());
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
        run(&mut s, "edit.undo");
        click(&mut s, &CLICKS[2..3]);
        assert_drawn(&s, &CLICKS[..3], false);
    }
}

/// `path.curvature` with the points a line has records a step only for a point that was toggled, and that step
/// clears the redo steps.
#[test]
fn the_same_line_records_a_step_only_for_a_toggled_point() {
    let mut s = drawing(&CLICKS[..2]);
    let id = s.doc().unwrap().selection.objects[0].0;
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    run(&mut s, "edit.undo");
    let steps = |s: &Session| (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
    let before = steps(&s);
    assert_eq!(before.1, 1);
    let points = json!([CLICKS[0], CLICKS[1]].map(|(x, y, _)| json!({"x": x, "y": y, "corner": true})));
    s.execute("path.curvature", &json!({"id": id, "points": points})).unwrap();
    assert_eq!(steps(&s), before);
    s.execute("path.curvature", &json!({"id": id, "points": points, "cornerToggled": true})).unwrap();
    assert_eq!(steps(&s), (before.0 + 1, 0));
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

/// A selected open path with its right endpoint picked, ready to extend with Curvature.
fn selected_path() -> Session {
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 500}, {"x": 200, "y": 420}, {"x": 320, "y": 480}]);
    let id = s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("select.anchors", &json!({"id": id, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    s.select_tool("curvature", view()).unwrap();
    s
}

/// Going on from the end of a selected path: after Undo the next click curves through the point then
/// last as if the point taken back had not been placed.
#[test]
fn undo_on_a_selected_path_goes_on_as_if_the_point_had_not_been_placed() {
    let place = |s: &mut Session, corner: bool, dragged: bool| {
        click(s, &[(430.0, 400.0, corner)]);
        if dragged {
            event(s, PointerKind::Down, (430.0, 400.0), Mods::default());
            event(s, PointerKind::Drag, (400.0, 360.0), Mods::default());
            event(s, PointerKind::Up, (400.0, 360.0), Mods::default());
        }
    };
    for (corner, dragged) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut direct = selected_path();
        place(&mut direct, corner, dragged);
        click(&mut direct, &[NEXT]);
        let mut undone = selected_path();
        place(&mut undone, corner, dragged);
        click(&mut undone, &[(560.0, 480.0, !corner)]);
        run(&mut undone, "edit.undo");
        click(&mut undone, &[NEXT]);
        let want = subpaths(&direct);
        assert_eq!(want[0].anchors.len(), 5);
        assert_same(&subpaths(&undone), &want[0]);
    }
}

/// A corner placed at the right end and dragged stays a corner after Undo of an extension at the
/// left end.
#[test]
fn undo_of_a_left_extension_keeps_a_dragged_right_corner() {
    let place = |s: &mut Session| {
        click(s, &[(430.0, 400.0, true)]);
        event(s, PointerKind::Down, (430.0, 400.0), Mods::default());
        event(s, PointerKind::Drag, (400.0, 360.0), Mods::default());
        event(s, PointerKind::Up, (400.0, 360.0), Mods::default());
    };
    let mut direct = selected_path();
    place(&mut direct);
    click(&mut direct, &[NEXT]);
    let mut undone = selected_path();
    place(&mut undone);
    click(&mut undone, &[(100.0, 500.0, true), (60.0, 400.0, false)]);
    run(&mut undone, "edit.undo");
    click(&mut undone, &[(400.0, 360.0, true), NEXT]);
    assert_same(&subpaths(&undone), &subpaths(&direct)[0]);
}

/// Undo at the left end preserves how the right end curves when extended again.
#[test]
fn undo_of_a_left_extension_keeps_the_right_end_smooth_for_the_next_point() {
    let right = (430.0, 400.0, false);
    let mut direct = selected_path();
    click(&mut direct, &[right, NEXT]);

    let mut undone = selected_path();
    click(&mut undone, &[right, (100.0, 500.0, true), (60.0, 400.0, false)]);
    assert_eq!(subpaths(&undone)[0].anchors.len(), 5);
    run(&mut undone, "edit.undo");
    click(&mut undone, &[(right.0, right.1, true), NEXT]);

    let want = subpaths(&direct);
    assert_eq!(want[0].anchors.len(), 5);
    assert_same(&subpaths(&undone), &want[0]);
}
