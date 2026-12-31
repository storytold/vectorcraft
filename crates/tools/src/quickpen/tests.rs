use super::*;
use crate::testutil::*;
use craft_geom::{ParamCurve, PathData, PathSeg};
use vectorcraft_doc::{MAX_COORD, Selection};

fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn start(p: Point) -> SubPath {
    SubPath::new(vec![Anchor::corner(p)], false)
}

fn piece(x: f64, y: f64, stroke: Stroke) -> Piece {
    Piece { to: pt(x, y), stroke, turn: DEFAULT_TURN, flip: false }
}

#[test]
fn length_handle_hit_uses_the_nearest_handle_and_keeps_the_first_tie() {
    let (mut doc, id) = doc_with_rect();
    let NodeKind::Path { path, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("path fixture") };
    let line = |y| SubPath::new(vec![Anchor::corner(pt(100.0, y)), Anchor::corner(pt(200.0, y))], false);
    *path = PathData { subpaths: vec![line(100.0), line(104.0)] };
    let mut selection = Selection::default();
    selection.set([id]);
    let paint = paint();
    let cx = cx(&doc, &selection, &paint);
    let mut tool = QuickPenTool::default();
    let x = 200.0 + cx.tol(LENGTH_HANDLE_PX);
    let nearest = tool.length_handle_at(&cx, pt(x, 104.0)).unwrap();
    assert_eq!((nearest.si, nearest.at_start), (1, false));
    let tie = tool.length_handle_at(&cx, pt(x, 102.0)).unwrap();
    assert_eq!((tie.si, tie.at_start), (0, false));
    assert!(tool.length_handle_at(&cx, pt(500.0, 500.0)).is_none());
    tool.hover = Some(pt(x, 102.0));
    let mut overlays = Vec::new();
    assert!(tool.length_overlays(&cx, &mut overlays));
    assert_eq!(overlays.len(), 8);
    tool.hover = Some(pt(500.0, 500.0));
    overlays.clear();
    assert!(!tool.length_overlays(&cx, &mut overlays));
    assert_eq!(overlays.len(), 8);
}

/// Every sampled point of the segments from anchor `from` on lies `r` from `center`.
fn on_circle(sp: &SubPath, from: usize, center: Point, r: f64) -> bool {
    (from..sp.segment_count()).all(|i| (0..=16).all(|k| (sp.segment(i).eval(k as f64 / 16.0).distance(center) - r).abs() < r * 1e-3))
}

#[test]
fn a_line_piece_adds_a_corner_point_and_no_handles() {
    let mut sp = start(pt(0.0, 0.0));
    assert!(append(&mut sp, &piece(100.0, 0.0, Stroke::Line)));
    assert_eq!(sp.anchors.len(), 2);
    assert!(sp.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p && a.kind == AnchorKind::Corner));
}

/// A sharp-corner arc turns 180° by default: a half circle on its chord, on the left of the
/// direction drawn (above a chord drawn to the right, since y runs down), in two quarter segments.
#[test]
fn a_sharp_corner_arc_is_a_half_circle_bulging_left() {
    let mut sp = start(pt(0.0, 0.0));
    append(&mut sp, &piece(100.0, 0.0, Stroke::SharpArc));
    assert_eq!(sp.anchors.len(), 3);
    assert!(on_circle(&sp, 0, pt(50.0, 0.0), 50.0));
    assert!(sp.anchors.get(1).unwrap().p.distance(pt(50.0, -50.0)) < 1e-9);
    assert_eq!(sp.anchors.last().unwrap().p, pt(100.0, 0.0));
    // Flipped, it bulges the other way.
    let mut sp = start(pt(0.0, 0.0));
    append(&mut sp, &Piece { flip: true, ..piece(100.0, 0.0, Stroke::SharpArc) });
    assert!(sp.anchors.get(1).unwrap().p.distance(pt(50.0, 50.0)) < 1e-9);
}

/// The turn sets how much of a circle the arc is: 90° is one segment, 270° three.
#[test]
fn the_turn_sets_the_arc_and_its_segments() {
    let mut sp = start(pt(0.0, 0.0));
    append(&mut sp, &Piece { turn: 90.0, ..piece(100.0, 0.0, Stroke::SharpArc) });
    assert_eq!(sp.anchors.len(), 2);
    let r = 100.0 / (2.0 * (45f64).to_radians().sin());
    // Bulging up, so its center is below the chord.
    assert!(on_circle(&sp, 0, pt(50.0, 50.0), r));
    let mut sp = start(pt(0.0, 0.0));
    append(&mut sp, &Piece { turn: 270.0, ..piece(100.0, 0.0, Stroke::SharpArc) });
    assert_eq!(sp.anchors.len(), 4);
    assert!(sp.anchors.iter().skip(1).take(2).all(|a| a.kind == AnchorKind::Smooth));
}

/// A continuous arc leaves the end of the path in the direction the path arrives in: after a
/// line drawn to the right, an arc to a point below and to the right starts heading right.
#[test]
fn a_continuous_arc_goes_on_in_the_paths_direction() {
    let mut sp = start(pt(0.0, 0.0));
    append(&mut sp, &piece(100.0, 0.0, Stroke::Line));
    append(&mut sp, &piece(200.0, 100.0, Stroke::ContinuousArc));
    let corner = sp.anchors.get(1).unwrap();
    let out = corner.h_out - corner.p;
    assert!(out.y.abs() < 1e-9 && out.x > 0.0, "{out:?}");
    // The quarter circle centered at (100, 100).
    assert!(on_circle(&sp, 1, pt(100.0, 100.0), 100.0));
    // Another continuous arc goes on smoothly from its end.
    append(&mut sp, &piece(100.0, 200.0, Stroke::ContinuousArc));
    let joint = sp.anchors.get(2).unwrap();
    assert!((joint.p - joint.h_in).cross(joint.h_out - joint.p).abs() < 1e-6);
    assert_eq!(joint.kind, AnchorKind::Smooth);
}

/// With nothing to follow (the path's first piece) a continuous arc is drawn as a sharp-corner
/// arc; an end straight ahead is a line.
#[test]
fn a_continuous_arc_without_a_direction_or_straight_ahead() {
    let mut a = start(pt(0.0, 0.0));
    let mut b = start(pt(0.0, 0.0));
    append(&mut a, &piece(100.0, 0.0, Stroke::ContinuousArc));
    append(&mut b, &piece(100.0, 0.0, Stroke::SharpArc));
    assert_eq!(a, b);
    let mut sp = start(pt(0.0, 0.0));
    append(&mut sp, &piece(100.0, 0.0, Stroke::Line));
    append(&mut sp, &piece(300.0, 0.0, Stroke::ContinuousArc));
    assert_eq!(sp.anchors.len(), 3);
    assert_eq!(sp.anchors.get(1).unwrap().h_out, pt(100.0, 0.0));
}

/// A line or a sharp-corner arc leaves a corner behind it, also after a continuous arc and from
/// the smooth end of a path it goes on from; a continuous arc leaves a smooth point.
#[test]
fn only_a_continuous_arc_leaves_a_smooth_point() {
    let mut sp = start(pt(0.0, 0.0));
    append(&mut sp, &piece(100.0, 0.0, Stroke::Line));
    append(&mut sp, &piece(200.0, 100.0, Stroke::ContinuousArc));
    append(&mut sp, &piece(100.0, 200.0, Stroke::ContinuousArc));
    assert_eq!(sp.anchors.get(2).unwrap().kind, AnchorKind::Smooth);
    let smooth_end = sp.anchors.len() - 1;
    let mut a = sp.clone();
    a.anchors.last_mut().unwrap().kind = AnchorKind::Smooth;
    let mut b = a.clone();
    append(&mut a, &piece(300.0, 300.0, Stroke::SharpArc));
    append(&mut b, &piece(300.0, 300.0, Stroke::Line));
    for sp in [a, b] {
        assert_eq!(sp.anchors.get(smooth_end).unwrap().kind, AnchorKind::Corner);
    }
}

#[test]
fn a_piece_to_the_last_point_adds_nothing() {
    let mut sp = start(pt(5.0, 5.0));
    assert!(!append(&mut sp, &piece(5.0, 5.0, Stroke::SharpArc)));
    assert_eq!(sp.anchors.len(), 1);
}

/// Closing on the first point joins the two; elsewhere a straight segment closes the path.
#[test]
fn closing_joins_a_last_point_on_the_first() {
    let pieces = [piece(100.0, 0.0, Stroke::Line), piece(100.0, 100.0, Stroke::Line), piece(0.0, 0.0, Stroke::SharpArc)];
    let sp = build(&start(pt(0.0, 0.0)), &pieces, true);
    assert!(sp.closed);
    assert_eq!(sp.anchors.first().unwrap().p, pt(0.0, 0.0));
    assert!(sp.anchors.iter().filter(|a| a.p == pt(0.0, 0.0)).count() == 1);
    assert_ne!(sp.anchors.first().unwrap().h_in, pt(0.0, 0.0), "the first point takes the arc's handle");
    let sp = build(&start(pt(0.0, 0.0)), &pieces[..2], true);
    assert!(sp.closed && sp.anchors.len() == 3);
}

#[test]
fn actions_cycle_and_name_themselves() {
    assert_eq!(Stroke::Line.next(), Stroke::ContinuousArc);
    assert_eq!(Stroke::ContinuousArc.next(), Stroke::SharpArc);
    assert_eq!(Stroke::SharpArc.next(), Stroke::Line);
    assert_eq!(Stroke::parse("sharpArc"), Some(Stroke::SharpArc));
    assert_eq!(Stroke::parse("arc"), None);
}

#[test]
fn options_are_checked_and_set() {
    let mut t = QuickPenTool::default();
    assert_eq!(t.options(), json!({"action": "line", "turn": 180.0}));
    assert!(t.check_option("action", &json!("sharpArc")).is_ok());
    assert!(t.check_option("action", &json!("arc")).is_err());
    assert!(t.check_option("turn", &json!(0)).is_err());
    assert!(t.check_option("turn", &json!(360)).is_err());
    assert!(t.check_option("size", &json!(1)).is_err());
    t.set_option("action", &json!("continuousArc"));
    t.set_option("turn", &json!(90));
    assert_eq!(t.options(), json!({"action": "continuousArc", "turn": 90.0}));
}

/// Alt tapped alone switches to the next action; [ and ] change the arc size by 15° within 1° to
/// 359°, with no path being drawn.
#[test]
fn alt_tap_cycles_and_brackets_size_the_next_arc() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = QuickPenTool::default();
    assert!(t.claims_key(&cx, ToolKey::AltTap));
    for want in ["continuousArc", "sharpArc", "line"] {
        assert!(t.key(&cx, ToolKey::AltTap, Mods::default()).is_empty());
        assert_eq!(t.options()["action"], want);
    }
    assert!(t.key(&cx, ToolKey::BracketRight, Mods::default()).is_empty());
    assert_eq!(t.options()["turn"], 195.0);
    t.set_option("turn", &json!(10));
    t.key(&cx, ToolKey::BracketLeft, Mods::default());
    assert_eq!(t.options()["turn"], 10.0, "stays at or above 1°");
    // C is the Scissors' shortcut while no arc is being drawn.
    assert!(!t.claims_key(&cx, ToolKey::Letter('c')));
}

/// The first click starts a new path and the tool picks it up once the engine made it.
#[test]
fn the_first_click_starts_a_path() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = QuickPenTool::default();
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 10.0, 10.0));
    assert!(matches!(&a[0], Action::Exec(c, v) if c == COMMAND && v["start"] == json!([10.0, 10.0]) && v["pieces"] == json!([])), "{a:?}");
    assert_eq!(a[1], Action::Notify("created".into()));
    assert_eq!(t.cursor(&cx, pt(400.0, 400.0), Mods::default()), Cursor::QuickPen);
}

/// With no path being drawn, the cursor over a selected path shows what a press there does: an
/// anchor is selected and moved, a selected anchor shows as one, and a segment moves. A press there
/// waits for a drag or a release instead of starting a path.
#[test]
fn a_selected_paths_anchors_and_segments_show_the_edit_cursors() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = QuickPenTool::default();
    assert_eq!(t.cursor(&cx, pt(100.0, 100.0), Mods::default()), Cursor::DirectAnchor);
    assert_eq!(t.cursor(&cx, pt(150.0, 100.0), Mods::default()), Cursor::Move);
    assert_eq!(t.cursor(&cx, pt(400.0, 400.0), Mods::default()), Cursor::QuickPen);
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 100.0)).is_empty());
    assert!(t.busy());
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 130.0));
    assert!(matches!(&a[0], Action::Exec(c, v) if c == "select.segments" && v["mode"] == "set"), "{a:?}");
    assert!(matches!(&a[2], Action::Preview(c, v) if c == "path.moveAnchors" && v["dy"] == 30.0 && v["interpolate"] == true), "{a:?}");
    assert_eq!(t.cursor(&cx, pt(150.0, 130.0), Mods::default()), Cursor::Move);
    let up = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 150.0, 130.0));
    assert_eq!(up.last(), Some(&Action::Commit));
    assert!(!t.busy());
    s.anchors.insert(id, (0..4).map(|ai| (0, ai)).collect());
    let cx = crate::testutil::cx(&d, &s, &p);
    assert_eq!(t.cursor(&cx, pt(100.0, 100.0), Mods::default()), Cursor::DirectAnchorSelected);
}

/// The circle `arc_circle` gives is the one `append` draws the arc on, for sharp-corner arcs of
/// less and more than a half circle, flipped, and continuous arcs; a line has none.
#[test]
fn the_arc_circle_is_the_circle_the_arc_is_drawn_on() {
    let line = build(&start(pt(0.0, 0.0)), &[piece(100.0, 0.0, Stroke::Line)], false);
    let cases = [
        (start(pt(0.0, 0.0)), Piece { turn: 90.0, ..piece(100.0, 0.0, Stroke::SharpArc) }),
        (start(pt(0.0, 0.0)), Piece { turn: 270.0, flip: true, ..piece(100.0, 30.0, Stroke::SharpArc) }),
        (line.clone(), piece(200.0, 100.0, Stroke::ContinuousArc)),
        (line.clone(), piece(40.0, 60.0, Stroke::ContinuousArc)),
    ];
    for (sp, pc) in cases {
        let arc = arc_circle(&sp, &pc).unwrap();
        let from = sp.anchors.len() - 1;
        let mut drawn = sp.clone();
        append(&mut drawn, &pc);
        assert!(on_circle(&drawn, from, arc.center, arc.radius), "{pc:?} {arc:?}");
        assert_eq!(arc.start, sp.anchors.last().unwrap().p);
    }
    assert!(arc_circle(&line, &piece(200.0, 100.0, Stroke::Line)).is_none());
}

/// A continuous arc's end goes to the protractor tick nearest it: on the same circle, where the
/// sweep is a whole number of 15° steps, so an end that sweeps 61° goes to the drawn 60° tick. A
/// sharp-corner arc and a sweep that rounds to a whole circle have no tick to go to.
#[test]
fn a_continuous_arc_end_goes_to_the_nearest_tick() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let sp = build(&start(pt(0.0, 0.0)), &[piece(100.0, 0.0, Stroke::Line)], false);
    let half = 30.5f64.to_radians();
    let to = pt(100.0 + 80.0 * half.cos(), 80.0 * half.sin());
    let pc = Piece { to, ..piece(0.0, 0.0, Stroke::ContinuousArc) };
    let arc = arc_circle(&sp, &pc).unwrap();
    assert!((arc.sweep.to_degrees() - 61.0).abs() < 1e-9, "{arc:?}");
    let b = tick_end(&sp, &pc).unwrap();
    let after = arc_circle(&sp, &Piece { to: b, ..pc }).unwrap();
    assert!((after.sweep.to_degrees() - 60.0).abs() < 1e-9, "{after:?}");
    assert!(after.center.distance(arc.center) < 1e-9 && (after.radius - arc.radius).abs() < 1e-9, "the same circle");
    let ticks = protractor(&cx, &arc);
    let on_a_tick = ticks.segments().any(|seg| (seg.eval(1.0) - seg.eval(0.0)).cross(b - seg.eval(0.0)).abs() < 1e-6);
    assert!(on_a_tick, "{b:?} lies across a drawn tick");
    assert!(tick_end(&sp, &Piece { stroke: Stroke::SharpArc, ..pc }).is_none());
    // Nearly straight behind: the sweep rounds to 360°.
    assert!(tick_end(&sp, &Piece { to: pt(20.0, 0.5), ..pc }).is_none());
}

/// An end inside the document's coordinate limit whose tick lies past it has no tick to go to: a
/// 59° sweep whose 60° tick is 0.4 pt past the limit.
#[test]
fn a_tick_past_the_coordinate_limit_is_not_used() {
    let x = vectorcraft_doc::MAX_COORD - 87.5;
    let sp = build(&start(pt(x - 100.0, 0.0)), &[piece(x, 0.0, Stroke::Line)], false);
    let half = 29.5f64.to_radians();
    let pc = Piece { to: pt(x + 100.0 * half.cos(), 100.0 * half.sin()), ..piece(0.0, 0.0, Stroke::ContinuousArc) };
    assert!(pc.to.x < vectorcraft_doc::MAX_COORD);
    assert!(tick_end(&sp, &pc).is_none());
    let inside = Piece { to: pt(pc.to.x - 10.0, pc.to.y), ..pc };
    assert!(tick_end(&sp, &inside).is_some(), "a tick inside the limit is used");
}

/// A continuous arc that starts a path has no direction to follow and sweeps the arc size, so its
/// end has no tick to go to: with a 100° arc size, a tick at 105° would move the end off the arc
/// the click draws.
#[test]
fn a_continuous_arc_without_a_direction_has_no_tick() {
    let sp = start(pt(0.0, 0.0));
    let pc = Piece { turn: 100.0, ..piece(100.0, 10.0, Stroke::ContinuousArc) };
    let arc = arc_circle(&sp, &pc).unwrap();
    assert!((arc.sweep.to_degrees() - 100.0).abs() < 1e-9, "{arc:?}");
    assert!(tick_end(&sp, &pc).is_none());
    // After a line, the same end has a tick.
    let sp = build(&start(pt(-100.0, 0.0)), &[piece(0.0, 0.0, Stroke::Line)], false);
    assert!(tick_end(&sp, &pc).is_some());
}

/// The protractor has a tick every 15° of the sweep, each across the arc's circle, the first
/// through the arc's start; a sweep that is not a whole number of steps adds a tick at its end.
#[test]
fn the_protractor_ticks_lie_across_the_arc() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let sp = start(pt(0.0, 0.0));
    for (turn, ticks) in [(90.0, 7), (100.0, 8)] {
        let pc = Piece { turn, ..piece(100.0, 0.0, Stroke::SharpArc) };
        let arc = arc_circle(&sp, &pc).unwrap();
        let segs: Vec<_> = protractor(&cx, &arc).segments().collect();
        assert_eq!(segs.len(), ticks, "{turn}");
        for seg in &segs {
            let (a, b) = (seg.eval(0.0), seg.eval(1.0));
            assert!((a.midpoint(b).distance(arc.center) - arc.radius).abs() < 1e-9);
            assert!((b - a).cross(arc.center - a).abs() < 1e-6, "points at the center");
        }
        let through = |seg: &PathSeg, q: Point| (seg.eval(1.0) - seg.eval(0.0)).cross(q - seg.eval(0.0)).abs() < 1e-6;
        assert!(through(segs.first().unwrap(), arc.start));
        assert!(through(segs.last().unwrap(), pc.to));
    }
}

/// The rubber band previews exactly the piece a click adds.
#[test]
fn the_rubber_band_is_the_next_piece() {
    let t = QuickPenTool { action: Stroke::SharpArc, ..Default::default() };
    let sp = build(&start(pt(0.0, 0.0)), &[piece(100.0, 0.0, Stroke::Line)], false);
    let band = t.rubber_band(&sp, pt(200.0, 0.0)).unwrap();
    let mut added = sp.clone();
    append(&mut added, &t.piece_to(pt(200.0, 0.0)));
    let whole = PathData::single(added);
    for seg in band.segments() {
        for k in 0..=8 {
            let q = seg.eval(k as f64 / 8.0);
            assert!(whole.nearest(q).is_some_and(|n| n.4 < 1e-6), "{q:?}");
        }
    }
}

/// A straight end is a line: at the end it keeps its other point and direction, at the start it
/// keeps the end; the points between stay.
#[test]
fn a_line_end_takes_a_new_length_along_its_direction() {
    let sp = build(&start(pt(0.0, 0.0)), &[piece(100.0, 0.0, Stroke::Line), piece(100.0, 50.0, Stroke::Line)], false);
    let end = length::end_piece(&sp, false).unwrap();
    assert_eq!(end.shape, length::EndShape::Line);
    assert_eq!((end.fixed, end.end, end.length), (pt(100.0, 0.0), pt(100.0, 50.0), 50.0));
    assert!((end.out - Vec2::new(0.0, 1.0)).hypot() < 1e-12);
    let longer = length::with_length(&sp, false, 80.0).unwrap();
    let pts: Vec<Point> = longer.anchors.iter().map(|a| a.p).collect();
    assert_eq!(pts, [pt(0.0, 0.0), pt(100.0, 0.0), pt(100.0, 80.0)]);
    let shorter = length::with_length(&sp, true, 40.0).unwrap();
    let pts: Vec<Point> = shorter.anchors.iter().map(|a| a.p).collect();
    assert_eq!(pts, [pt(60.0, 0.0), pt(100.0, 0.0), pt(100.0, 50.0)]);
    assert_eq!(length::with_length(&sp, false, 0.0), None, "too short");
    assert_eq!(length::with_length(&sp, false, length::MAX_LINE_LENGTH * 2.0), None, "too long");
    // Dragged, the length is how far along the line the pointer is, at least the shortest.
    assert_eq!(end.length_toward(pt(130.0, 70.0), 50.0), 70.0);
    assert_eq!(end.length_toward(pt(100.0, -30.0), 50.0), length::MIN_LENGTH);
}

/// A half circle drawn as two quarter segments is one arc: a longer one goes around the same circle
/// from the same start, in three segments for 270°, and a shorter one is one segment.
#[test]
fn an_arc_end_keeps_its_circle() {
    let sp = build(&start(pt(0.0, 0.0)), &[piece(100.0, 0.0, Stroke::Line), piece(200.0, 0.0, Stroke::SharpArc)], false);
    let end = length::end_piece(&sp, false).unwrap();
    let length::EndShape::Arc { center, radius, sweep } = end.shape else { panic!("an arc: {end:?}") };
    assert!(center.distance(pt(150.0, 0.0)) < 1e-9 && (radius - 50.0).abs() < 1e-9);
    assert!((sweep.abs() - PI).abs() < 1e-9);
    assert_eq!(end.fixed, pt(100.0, 0.0), "the arc starts where the line ends");
    let three_quarters = length::with_length(&sp, false, 1.5 * PI * 50.0).unwrap();
    assert_eq!(three_quarters.anchors.len(), 5);
    assert!(on_circle(&three_quarters, 1, pt(150.0, 0.0), 50.0));
    assert!(three_quarters.anchors.last().unwrap().p.distance(pt(150.0, 50.0)) < 1e-9, "a quarter more, below the center");
    assert_eq!(three_quarters.anchors.get(1).unwrap().p, pt(100.0, 0.0));
    let quarter = length::with_length(&sp, false, 0.5 * PI * 50.0).unwrap();
    assert_eq!(quarter.anchors.len(), 3);
    assert!(quarter.anchors.last().unwrap().p.distance(pt(150.0, -50.0)) < 1e-9);
    // Set back to its own length, the arc is the same.
    let same = length::with_length(&sp, false, end.length).unwrap();
    assert!(same.anchors.iter().zip(sp.anchors.iter()).all(|(a, b)| a.p.distance(b.p) < 1e-9 && a.h_in.distance(b.h_in) < 1e-9));
    assert_eq!(length::with_length(&sp, false, 360.0_f64.to_radians() * 50.0), None, "past 359°");
    // 359° is the longest: set to it, the arc ends 1° short of where it starts.
    let max = end.max_length();
    assert!((max - 359f64.to_radians() * 50.0).abs() < 1e-9);
    let longest = length::with_length(&sp, false, max).unwrap();
    assert!(on_circle(&longest, 1, pt(150.0, 0.0), 50.0));
    let short_of_start = pt(150.0, 0.0) + rot(pt(100.0, 0.0) - pt(150.0, 0.0), 359f64.to_radians() * sweep.signum());
    assert!(longest.anchors.last().unwrap().p.distance(short_of_start) < 1e-6, "{:?}", longest.anchors.last());
    // Dragged around past the start of the half circle, the arc grows on instead of starting again.
    let near = 1.5 * PI * 50.0;
    let l = end.length_toward(pt(150.0, 80.0), near);
    assert!((l - near).abs() < 1e-9, "{l}");
    // Dragged on past 359°, just past its start (above it, since the half circle bulges up), the arc
    // stops there.
    assert_eq!(end.length_toward(pt(100.0, -1.0), max - 0.01), max);
}

/// On a small arc, a handle dragged a quarter turn around the circle takes the end a quarter turn
/// around too: the offset of the handle from the end turns with the pointer.
#[test]
fn a_small_arc_end_follows_its_handle_around_the_circle() {
    let sp = build(&start(pt(0.0, 0.0)), &[piece(10.0, 0.0, Stroke::SharpArc)], false);
    let end = length::end_piece(&sp, false).unwrap();
    let length::EndShape::Arc { center, radius, sweep } = end.shape else { panic!("an arc: {end:?}") };
    assert!((radius - 5.0).abs() < 1e-9);
    let press = end.end + end.out * 20.0;
    let quarter = end.length + FRAC_PI_2 * radius;
    let turned = |p: Point, a: f64| center + rot(p - center, a);
    let l = end.length_dragged(press, turned(press, FRAC_PI_2 * sweep.signum()), end.length);
    assert!((l - quarter).abs() < 1e-9, "{l} against {quarter}");
    // A handle pressed where it stands and not moved leaves the length as it is.
    assert!((end.length_dragged(press, press, end.length) - end.length).abs() < 1e-9);
}

/// An end that is neither straight nor circular has no length to set, and neither does a closed path.
#[test]
fn other_ends_have_no_piece() {
    let mut sp = start(pt(0.0, 0.0));
    sp.anchors.push(Anchor::with_handles(pt(100.0, 0.0), pt(90.0, 40.0), pt(100.0, 0.0)));
    if let Some(a) = sp.anchors.first_mut() {
        a.h_out = pt(10.0, 5.0);
    }
    assert_eq!(length::end_piece(&sp, false), None);
    assert_eq!(length::with_length(&sp, false, 10.0), None);
    // A cubic with a quarter circle's handles whose end is on that circle, but not a quarter turn
    // around it, is not an arc.
    let k = 4.0 / 3.0 * (FRAC_PI_2 / 4.0).tan() * 100.0;
    let mut off = start(pt(0.0, 0.0));
    off.anchors.push(Anchor::with_handles(pt(-100.0, 100.0), pt(-100.0, 100.0 - k), pt(-100.0, 100.0)));
    if let Some(a) = off.anchors.first_mut() {
        a.h_out = pt(k, 0.0);
    }
    assert_eq!(length::end_piece(&off, false), None);
    // An arc too small to be 0.001 pt long even at 359° has no length to set either.
    let tiny = build(&start(pt(0.0, 0.0)), &[piece(0.0001, 0.0, Stroke::SharpArc)], false);
    assert_eq!(tiny.anchors.len(), 3);
    assert_eq!(length::end_piece(&tiny, false), None);
    let mut closed = build(&start(pt(0.0, 0.0)), &[piece(100.0, 0.0, Stroke::Line), piece(100.0, 100.0, Stroke::Line)], false);
    closed.closed = true;
    assert_eq!(length::end_piece(&closed, false), None);
}

/// A control point may lie past the canvas while the curve stays on it; a curve that reaches past
/// the canvas is refused.
#[test]
fn the_canvas_check_measures_the_curve_not_its_control_points() {
    let m = MAX_COORD;
    let cubic = |out_x: f64| {
        let mut a = Anchor::corner(pt(m - 100.0, 0.0));
        a.h_out = pt(out_x, 0.0);
        let mut b = Anchor::corner(pt(m - 100.0, 100.0));
        b.h_in = b.p;
        SubPath::new(vec![a, b], false)
    };
    assert!(on_canvas(&cubic(m - 100.0)));
    assert!(on_canvas(&cubic(m + 100.0)));
    assert!(!on_canvas(&cubic(m + 1000.0)));
    let mut far = start(pt(m + 1.0, 0.0));
    far.anchors.push(Anchor::corner(pt(0.0, 0.0)));
    assert!(!on_canvas(&far));
}

/// A pressed piece, with the document holding its current geometry.
fn pressed_piece(y: f64, stroke: Stroke, turn: f64) -> (Document, NodeId, QuickPenTool) {
    let (mut d, id) = doc_with_rect();
    let base = start(pt(100.0, y));
    let pc = Piece { turn, ..piece(500.0, y, stroke) };
    let node = d.node_mut(id).unwrap();
    let NodeKind::Path { path, .. } = &mut node.kind else { panic!("path fixture") };
    *path = PathData::single(build(&base, &[pc], false));
    let seen = shared_node(&d, id).unwrap().clone();
    let mut before = seen.as_ref().clone();
    let NodeKind::Path { path, .. } = &mut before.kind else { panic!("path fixture") };
    *path = PathData::single(base);
    let t = QuickPenTool {
        action: stroke,
        turn,
        drawing: Some(Drawing {
            id: Some(id),
            pieces: vec![pc],
            kept: vec![1],
            seen: Some(Seen { node: seen, place: Affine::IDENTITY }),
            before_press: Some(Seen { node: Arc::new(before), place: Affine::IDENTITY }),
            ..Default::default()
        }),
        press: Some(Press { at: pc.to, dragged: false, begun: true, end: None, join: None }),
        ..Default::default()
    };
    (d, id, t)
}

/// The tool drawing the line from `a` to `b`, its document and the line's id.
fn drawing_line(a: Point, b: Point) -> (Document, NodeId, QuickPenTool) {
    let (mut d, id) = doc_with_rect();
    let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("path fixture") };
    *path = PathData::single(SubPath::polyline(&[a, b], false));
    let seen = Seen::of(&d, id);
    let t = QuickPenTool { drawing: Some(Drawing { id: Some(id), seen, ..Default::default() }), ..Default::default() };
    (d, id, t)
}

#[test]
fn quick_pen_names_no_snap_target_while_drawing() {
    let (mut d, id, mut t) = drawing_line(pt(300.0, 300.0), pt(400.0, 350.0));
    let target = d.alloc_id();
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 100.0, 200.0, 200.0));
    d.insert(Some(d.layers[0].id), 0, vectorcraft_doc::Node::path(target, rect, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (s, p) = (Selection { objects: vec![id], ..Selection::default() }, paint());
    let cx = cx(&d, &s, &p);
    assert!(t.active(&cx).is_some());
    let at = pt(130.0, 100.0);
    let ev = PointerEvent::new(PointerKind::Move, at.x, at.y);
    t.pointer(&cx, &ev);
    assert_eq!(t.snap.hover_object(&cx, at).map(|h| h.id), Some(target));
    assert!(t.hover_object(&cx, at, Mods::default()).is_none());
}

/// The object that the hover outline names with the pointer at `at` and `m` held.
fn named(t: &mut QuickPenTool, cx: &ToolContext, at: Point, m: Mods) -> Option<NodeId> {
    t.pointer(cx, &PointerEvent::new(PointerKind::Move, at.x, at.y).with_mods(m));
    t.hover_object(cx, at, m).map(|h| h.id)
}

/// While a path is drawn, the path a click joins is outlined and the path a click closes is not. Once the
/// drawing is no longer active, the object a new path's first point snaps to is outlined again.
#[test]
fn quick_pen_names_the_path_a_click_joins_and_not_the_one_it_closes() {
    let (first, last) = (pt(300.0, 300.0), pt(400.0, 350.0));
    let (mut d, id, mut t) = drawing_line(first, last);
    let (other, end) = (d.alloc_id(), pt(150.0, 100.0));
    let line = craft_geom::shapes::line(pt(60.0, 60.0), end);
    d.insert(Some(d.layers[0].id), 0, vectorcraft_doc::Node::path(other, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (none, s, p) = (Selection::default(), Selection { objects: vec![id], ..Selection::default() }, paint());
    let on = cx(&d, &s, &p);
    assert!(t.active(&on).is_some());
    let no = Mods::default();
    for (at, want) in [(end, Some(other)), (first, None), (last, None), (pt(105.0, 80.0), None)] {
        assert_eq!(named(&mut t, &on, at, no), want, "at {at:?}");
    }
    t.pointer(&on, &PointerEvent::new(PointerKind::Down, end.x, end.y));
    assert_eq!(t.waiting_end().and_then(|e| e.other), Some((other, 0, false)));
    assert!(t.hover_object(&on, end, no).is_none(), "during the press");

    let (_, _, mut t) = drawing_line(first, last);
    let off = cx(&d, &none, &p);
    assert!(t.drawing.is_some() && t.active(&off).is_none());
    assert_eq!(named(&mut t, &off, pt(105.0, 80.0), no), Some(other));
}

/// A click on a length handle that lies on another path's end joins that path, so the path is outlined.
#[test]
fn quick_pen_names_the_path_a_click_on_a_length_handle_joins() {
    let (mut d, id, mut t) = drawing_line(pt(300.0, 300.0), pt(400.0, 350.0));
    let (s, p) = (Selection { objects: vec![id], ..Selection::default() }, paint());
    let mut handles = vec![];
    t.visit_length_handles(&cx(&d, &s, &p), |h| handles.push((h.at_start, h.at)));
    let [(false, at), (true, _)] = handles[..] else { panic!("a handle at each end: {} found", handles.len()) };
    let other = d.alloc_id();
    let line = craft_geom::shapes::line(at, at + Vec2::new(40.0, -90.0));
    d.insert(Some(d.layers[0].id), 0, vectorcraft_doc::Node::path(other, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let cx = cx(&d, &s, &p);
    assert_eq!(named(&mut t, &cx, at, Mods::default()), Some(other));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(t.length.is_some() && t.hover_object(&cx, at, Mods::default()).is_none(), "during the press");
    let acts = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y));
    let joined = acts.iter().find_map(|a| if let Action::Exec(_, v) = a { v.get("connect") } else { None });
    assert_eq!(joined, Some(&json!({"id": other.0, "subpath": 0, "end": "start"})));
}

/// A click on an end of a selected path continues it, and a Shift-click there only selects the point. A
/// path that is not selected goes on from its end with Shift too, also where the pointer snaps to nothing.
#[test]
fn quick_pen_names_the_path_a_click_continues() {
    let (d, id, _) = drawing_line(pt(300.0, 300.0), pt(400.0, 300.0));
    let (none, s, p) = (Selection::default(), Selection { objects: vec![id], ..Selection::default() }, paint());
    let shift = Mods { shift: true, ..Mods::default() };
    for (selection, m, want) in [(&s, Mods::default(), Some(id)), (&s, shift, None), (&none, Mods::default(), Some(id)), (&none, shift, Some(id))] {
        let c = cx(&d, selection, &p);
        let narrow = ToolContext { snapping_tolerance: 1.0, ..c };
        for (c, at) in [(&c, pt(400.0, 300.0)), (&narrow, pt(401.5, 301.5))] {
            let mut t = QuickPenTool::default();
            assert_eq!(named(&mut t, c, at, m), want, "at {at:?} with {m:?}, selected: {}", !selection.objects.is_empty());
        }
    }
}

/// The next piece's label stays right of and below the pointer in a view turned with Rotate View.
#[test]
fn the_measurement_label_stays_beside_the_pointer_in_a_turned_view() {
    let (d, id, _) = drawing_line(pt(300.0, 300.0), pt(400.0, 350.0));
    let (s, p) = (Selection { objects: vec![id], ..Selection::default() }, paint());
    let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    let to = pt(450.0, 250.0);
    check_label_beside_point("quickPen", &c, |c| {
        let drawing = Drawing { id: Some(id), seen: Seen::of(&d, id), ..Default::default() };
        let mut t = QuickPenTool { drawing: Some(drawing), ..Default::default() };
        t.pointer(c, &PointerEvent::new(PointerKind::Move, to.x, to.y));
        (Box::new(t), to)
    });
}

/// With Snap to Pixel on, Smart Guides label the anchor that a press takes, of the path being drawn or
/// of a selected one, not what the whole pixel beside it lines up with.
#[test]
fn a_hover_on_an_anchor_labels_it_with_snap_to_pixel() {
    let ends = [pt(300.0, 300.0), pt(400.0, 350.0)];
    let (d, id, drawing) = drawing_line(ends[0], ends[1]);
    let (s, p) = (Selection { objects: vec![id], ..Selection::default() }, paint());
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    for (mut t, active) in [(drawing, true), (QuickPenTool::default(), false)] {
        assert_eq!(t.active(&c).is_some(), active);
        for end in ends {
            t.pointer(&c, &PointerEvent::new(PointerKind::Move, end.x + 1.6, end.y + 0.1));
            let guides = drawn_smart_guides(&t, &c);
            assert!(matches!(&guides[..], [Overlay::Label { p, text, .. }] if *p == end && text == "anchor"), "active {active}, {end:?}: {guides:?}");
        }
    }
}

/// The actions of a click at `at`. Its press must do nothing yet, and leave the tool waiting.
fn click_on_end(t: &mut QuickPenTool, cx: &ToolContext, at: Point) -> Vec<Action> {
    assert!(t.pointer(cx, &PointerEvent::new(PointerKind::Down, at.x, at.y)).is_empty(), "the press waits");
    assert!(t.busy());
    t.pointer(cx, &PointerEvent::new(PointerKind::Up, at.x, at.y))
}

/// A click too far from an open path to pick it, but which Smart Guides put on its end, joins the
/// two there, and the cursor and the preview show it. With Smart Guides and Snap to Point off, the
/// press adds a point where it is.
#[test]
fn a_press_smart_guides_land_on_another_paths_end_joins_it() {
    let (from, end) = (pt(60.0, 340.0), pt(300.0, 400.0));
    let (mut d, id, mut t) = drawing_line(pt(10.0, 300.0), from);
    let other = d.alloc_id();
    let line = PathData::single(SubPath::polyline(&[end, pt(380.0, 340.0)], false));
    d.insert(Some(d.layers[0].id), 1, Node::path(other, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut sel = Selection::default();
    sel.set([id]);
    let paint = paint();
    let on = cx(&d, &sel, &paint);
    // 1 pt along the path from its end and 3.75 pt to the side of it.
    let raw = end + Vec2::new(0.8, -0.6) + Vec2::new(-0.6, -0.8) * 3.75;
    assert!(open_end_at(&on, raw, point_tol(&on), Some((id, 0))).is_none(), "the press itself picks no path");

    t.pointer(&on, &PointerEvent::new(PointerKind::Move, raw.x, raw.y));
    assert_eq!(t.cursor(&on, raw, Mods::default()), Cursor::PenJoin);
    let sp = t.active(&on).unwrap().1;
    assert_eq!(t.hover_end(&on, &sp), Some(end));
    let want = json!({
        "id": id.0, "subpath": 0, "keep": 2,
        "pieces": [{"x": end.x, "y": end.y, "action": "line"}],
        "connect": {"id": other.0, "subpath": 0, "end": "start"},
    });
    assert_eq!(click_on_end(&mut t, &on, raw), vec![Action::Exec(COMMAND.into(), want)]);
    assert!(t.drawing.is_none() && !t.busy());

    let off = ToolContext { smart_guides: false, snap_to_point: false, ..on };
    let (_, _, mut t) = drawing_line(pt(10.0, 300.0), from);
    t.drawing.as_mut().unwrap().seen = Seen::of(&d, id);
    let pressed = t.pointer(&off, &PointerEvent::new(PointerKind::Down, raw.x, raw.y));
    assert!(matches!(pressed.as_slice(), [Action::Begin(_), Action::Preview(..), Action::Notify(_)]), "{pressed:?}");
    assert_eq!(t.drawing.unwrap().pieces.last().unwrap().to, raw);
}

/// A joining or closing arc that reaches past the canvas is refused, and the drawing goes on.
#[test]
fn a_join_past_the_canvas_keeps_the_drawing() {
    let (first, last) = (pt(100_100.0, 0.0), pt(0.0, 0.0));
    let (d, id, mut t) = drawing_line(first, last);
    (t.action, t.turn) = (Stroke::SharpArc, MAX_TURN);
    assert!(!on_canvas(&build(&start(last), &[t.piece_to(first)], false)), "the arc leaves the canvas");
    let mut sel = Selection::default();
    sel.set([id]);
    let paint = paint();
    let cx = cx(&d, &sel, &paint);
    let before = t.drawing.clone();
    assert!(click_on_end(&mut t, &cx, first).is_empty());
    assert_eq!(t.drawing, before);
    t.turn = DEFAULT_TURN;
    assert!(matches!(click_on_end(&mut t, &cx, first).as_slice(), [Action::Exec(..)]), "an arc on the canvas closes the path");
}

/// A click whose path end moved or was locked while the button was down adds nothing, and the
/// drawing goes on.
#[test]
fn a_click_whose_end_changed_during_the_press_joins_nothing() {
    let end = pt(300.0, 400.0);
    let (mut d, id, t) = drawing_line(pt(10.0, 300.0), pt(60.0, 340.0));
    let other = d.alloc_id();
    let line = |a: Point| PathData::single(SubPath::polyline(&[a, pt(380.0, 340.0)], false));
    d.insert(Some(d.layers[0].id), 1, Node::path(other, line(end), vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut sel = Selection::default();
    sel.set([id]);
    let paint = paint();
    let mut locked = d.clone();
    locked.node_mut(other).unwrap().locked = true;
    let mut moved = d.clone();
    let NodeKind::Path { path, .. } = &mut moved.node_mut(other).unwrap().kind else { panic!("path fixture") };
    *path = line(end + Vec2::new(0.5, 0.0));
    for (after, joins) in [(&d, true), (&locked, false), (&moved, false)] {
        let mut t = QuickPenTool { drawing: t.drawing.clone(), ..Default::default() };
        assert!(t.pointer(&cx(&d, &sel, &paint), &PointerEvent::new(PointerKind::Down, end.x, end.y)).is_empty());
        let out = t.pointer(&cx(after, &sel, &paint), &PointerEvent::new(PointerKind::Up, end.x, end.y));
        assert_eq!(matches!(out.as_slice(), [Action::Exec(..)]), joins, "{out:?}");
        assert_eq!((out.is_empty(), t.drawing.is_some()), (!joins, !joins));
    }
}

/// A click that the snap puts on the first point of the path being drawn closes the path, as a
/// click on that point does.
#[test]
fn a_press_the_grid_puts_on_the_first_point_closes_the_path() {
    let first = pt(100.0, 300.0);
    let (mut d, id, mut t) = drawing_line(first, pt(200.0, 400.0));
    d.grid.spacing = 100.0;
    d.grid.subdivisions = 1;
    let mut sel = Selection::default();
    sel.set([id]);
    let paint = paint();
    let cx = ToolContext { smart_guides: false, snap_to_point: false, snap_to_grid: true, ..cx(&d, &sel, &paint) };
    // The press still waits after a move past the drag distance that the grid keeps on the point.
    let drawing = t.drawing.clone();
    for (kind, x) in [(PointerKind::Down, 63.0), (PointerKind::Drag, 73.0)] {
        assert!(t.pointer(&cx, &PointerEvent::new(kind, x, 303.0)).is_empty(), "{kind:?}");
        assert!(t.waiting_end().is_some_and(|end| end.at == first), "{kind:?}");
    }
    assert_eq!(t.drawing, drawing);
    let clicked = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 73.0, 303.0));
    let want = json!({"id": id.0, "subpath": 0, "keep": 2, "closed": true, "pieces": [{"x": first.x, "y": first.y, "action": "line"}]});
    assert_eq!(clicked, vec![Action::Exec(COMMAND.into(), want)]);
    assert!(t.drawing.is_none());

    // The grid point beside a first point that is off the grid is a new point, not the first one.
    let (mut d, id, mut t) = drawing_line(pt(97.0, 300.0), pt(200.0, 400.0));
    d.grid.spacing = 100.0;
    d.grid.subdivisions = 1;
    let mut sel = Selection::default();
    sel.set([id]);
    let cx = ToolContext { doc: &d, selection: &sel, ..cx };
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 63.0, 303.0));
    assert_eq!(t.drawing.unwrap().pieces.last().unwrap().to, pt(100.0, 300.0));
}

/// Where an end of another path and an end of the path being drawn both lie within reach of the
/// pointer, a press takes the nearest: it joins the other path, closes the path, or adds nothing on
/// its last point.
#[test]
fn a_press_takes_the_nearest_of_the_ends_within_reach() {
    let (first, last) = (pt(100.0, 300.0), pt(200.0, 400.0));
    for (own, near) in [(first, pt(97.0, 300.0)), (last, pt(203.0, 400.0))] {
        let (mut d, id, mut t) = drawing_line(first, last);
        let other = d.alloc_id();
        let line = PathData::single(SubPath::polyline(&[near, near + Vec2::new(0.0, 80.0)], false));
        d.insert(Some(d.layers[0].id), 0, Node::path(other, line, vectorcraft_doc::Appearance::default_art())).unwrap();
        let mut sel = Selection::default();
        sel.set([id]);
        let paint = paint();
        let cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &paint) };
        let sp = t.active(&cx).unwrap().1.into_owned();
        let tol = point_tol(&cx);
        let joins = Some(JoinEnd { at: near, other: Some((other, 0, true)) });
        assert_eq!(t.join_end_at(&cx, &sp, near, tol), joins);
        let closes = (own == first).then_some(JoinEnd { at: first, other: None });
        assert_eq!(t.join_end_at(&cx, &sp, own, tol), closes);
        let clicked = click_on_end(&mut t, &cx, near);
        assert!(matches!(clicked.as_slice(), [Action::Exec(_, p)] if p["connect"]["id"] == json!(other.0)), "{clicked:?}");
    }
}

/// Size and action changes reject geometry before changing the piece or options.
#[test]
fn rejected_arc_size_and_action_changes_preserve_state() {
    for (resize, held) in [(false, true), (true, true), (true, false)] {
        let (d, id, mut t) =
            if resize { pressed_piece(-3_999_750.0, Stroke::SharpArc, 195.0) } else { pressed_piece(-3_999_900.0, Stroke::Line, 180.0) };
        if !held {
            t.press = None;
            t.drawing.as_mut().unwrap().before_press = None;
        }
        let mut sel = Selection::default();
        sel.set([id]);
        let paint = paint();
        let cx = cx(&d, &sel, &paint);
        let before = t.options();
        let piece = *t.drawing.as_ref().unwrap().pieces.last().unwrap();
        let k = if resize { ToolKey::BracketRight } else { ToolKey::AltTap };
        assert!(t.key(&cx, k, Mods::default()).is_empty(), "an out-of-range candidate is not submitted");
        assert_eq!(t.options(), before);
        assert_eq!(*t.drawing.as_ref().unwrap().pieces.last().unwrap(), piece);
        if resize {
            assert!(!t.key(&cx, ToolKey::BracketLeft, Mods::default()).is_empty(), "a size that fits is accepted");
        } else {
            assert!(!t.drag_to(&cx, pt(500.0, -3_999_500.0)).is_empty());
            assert!(!t.key(&cx, ToolKey::AltTap, Mods::default()).is_empty(), "an action whose arc fits is accepted");
        }
    }
}

/// A rejected endpoint drag leaves the accepted piece available for subsequent edits.
#[test]
fn rejected_arc_endpoint_drag_keeps_the_last_valid_piece() {
    for (y, invalid) in [(300.0, pt(4_000_100.0, 300.0)), (-3_999_750.0, pt(700.0, -3_999_750.0))] {
        let (d, id, mut t) = pressed_piece(y, Stroke::SharpArc, 180.0);
        let mut sel = Selection::default();
        sel.set([id]);
        let paint = paint();
        let cx = cx(&d, &sel, &paint);
        let piece = *t.drawing.as_ref().unwrap().pieces.last().unwrap();
        let end = t.press.unwrap().end;
        assert!(t.drag_to(&cx, invalid).is_empty(), "invalid geometry is not submitted");
        assert_eq!(*t.drawing.as_ref().unwrap().pieces.last().unwrap(), piece);
        assert_eq!(t.press.unwrap().end, end, "a later action must not reuse a rejected endpoint");
        let flip = t.key(&cx, ToolKey::Letter('c'), Mods::default());
        assert!(
            matches!(&flip[0], Action::Preview(_, p) if p["pieces"][0]["x"] == piece.to.x && p["pieces"][0]["y"] == piece.to.y),
            "C still edits the accepted endpoint"
        );
        assert!(!t.key(&cx, ToolKey::AltTap, Mods::default()).is_empty(), "an action change retains the accepted endpoint");
        assert_eq!(t.drawing.as_ref().unwrap().pieces.last().unwrap().to, piece.to);
        assert!(!t.drag_to(&cx, pt(540.0, y)).is_empty(), "a valid drag recovers");
    }
}

/// Held side changes persist through action cycling and release; placed edits stay local.
#[test]
fn held_arc_side_changes_persist_without_changing_placed_defaults() {
    for stroke in [Stroke::SharpArc, Stroke::ContinuousArc] {
        for key in [ToolKey::Down, ToolKey::Letter('c')] {
            for held in [false, true] {
                let (d, id, mut t) = pressed_piece(300.0, stroke, DEFAULT_TURN);
                if !held {
                    t.press = None;
                    t.drawing.as_mut().unwrap().before_press = None;
                }
                let mut sel = Selection::default();
                sel.set([id]);
                let paint = paint();
                let cx = cx(&d, &sel, &paint);
                // Up and Down target only an aimed or held arc, so use C after placement.
                let key = if held { key } else { ToolKey::Letter('c') };
                assert!(!t.key(&cx, key, Mods::default()).is_empty());
                assert!(t.drawing.as_ref().unwrap().pieces.last().unwrap().flip);
                assert_eq!(t.piece_to(pt(700.0, 300.0)).flip, held, "only held edits set upcoming arcs");
                if held {
                    assert!(t.key(&cx, ToolKey::Down, Mods::default()).is_empty(), "the chosen side is idempotent");
                    for _ in 0..3 {
                        assert!(!t.key(&cx, ToolKey::AltTap, Mods::default()).is_empty());
                    }
                    assert!(t.drawing.as_ref().unwrap().pieces.last().unwrap().flip, "action cycling keeps the chosen side");
                    assert!(!t.key(&cx, ToolKey::Up, Mods::default()).is_empty());
                    assert!(!t.piece_to(pt(700.0, 300.0)).flip, "Up replaces the upcoming side too");
                    assert!(!t.key(&cx, ToolKey::Down, Mods::default()).is_empty());
                    t.press = None;
                    assert!(t.piece_to(pt(700.0, 300.0)).flip, "release keeps upcoming arcs on that side");
                }
            }
        }
    }
}

/// Rejected held side changes must not change the side used by a later piece.
#[test]
fn rejected_held_side_changes_preserve_upcoming_arcs() {
    let (d, id, mut t) = pressed_piece(3_999_900.0, Stroke::SharpArc, DEFAULT_TURN);
    let mut sel = Selection::default();
    sel.set([id]);
    let paint = paint();
    let cx = cx(&d, &sel, &paint);
    let before = t.drawing.clone();
    for key in [ToolKey::Down, ToolKey::Letter('c')] {
        assert!(t.key(&cx, key, Mods::default()).is_empty());
        assert_eq!(t.drawing, before);
        assert!(!t.piece_to(pt(700.0, 300.0)).flip);
    }
}

#[test]
fn an_anchor_drag_snaps_to_a_stationary_stroke_even_if_both_objects_were_selected() {
    use vectorcraft_doc::{Appearance, StrokeAlign};

    let (mut doc, stationary) = doc_with_rect();
    let stroke = doc.node_mut(stationary).unwrap().appearance.stroke_mut().unwrap();
    stroke.width = 10.0;
    stroke.align = StrokeAlign::Center;
    let moving = doc.alloc_id();
    let layer = doc.layers[0].id;
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 300.0, 400.0, 400.0));
    doc.insert(Some(layer), 1, Node::path(moving, path, Appearance::default_art())).unwrap();
    let paint = paint();

    // At x=95.5 the painted edge is within four points, but the geometric edge at x=100
    // is outside that tolerance. With stroke-edge snapping disabled, x=98 still snaps to x=100.
    for (both_selected, snap_to_stroke_edges, x, expected_x) in
        [(false, true, 95.5, 95.0), (true, true, 95.5, 95.0), (true, false, 95.5, 95.5), (true, false, 98.0, 100.0)]
    {
        let mut selection = Selection::default();
        selection.set([moving]);
        if both_selected {
            selection.set([moving, stationary]);
        }
        let cx = ToolContext { snapping_tolerance: 4.0, snap_to_stroke_edges, ..cx(&doc, &selection, &paint) };
        let mut tool = QuickPenTool::default();
        assert!(tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, 300.0, 300.0)).is_empty());
        let actions = tool.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, 137.0));
        assert!(matches!(&actions[0], Action::Exec(c, v) if c == "select.anchors" && v["id"] == moving.0 && v["mode"] == "set"), "{actions:?}");
        let Action::Preview(command, args) = &actions[2] else { panic!("{actions:?}") };
        assert_eq!(command, "path.moveAnchors");
        let actual = pt(300.0 + args["dx"].as_f64().unwrap(), 300.0 + args["dy"].as_f64().unwrap());
        assert!(actual.distance(pt(expected_x, 137.0)) < 1e-6, "both_selected={both_selected}, stroke edges={snap_to_stroke_edges}: {actual:?}");
        let up = tool.pointer(&cx, &PointerEvent::new(PointerKind::Up, x, 137.0));
        assert_eq!(up.last(), Some(&Action::Commit));
    }
}
