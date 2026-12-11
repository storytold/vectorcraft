//! `path.create`'s path data reader.

use craft_geom::kurbo::{Arc, ParamCurve, ParamCurveNearest, SvgArc};
use craft_geom::{Anchor, AnchorKind, BezPath, PathData, Point};
use serde_json::json;

use super::{ARC_TOLERANCE, MAX_ARC_CUBICS, read, read_within};
use crate::Session;

/// What `path.create` made of `d` before this reader: kurbo's path, read into anchors.
fn kurbo_read(d: &str) -> PathData {
    PathData::from_bezpath(&BezPath::from_svg(d).unwrap())
}

/// The largest distance from a point of `path`'s curves (sampled) to `reference`'s curves.
fn farthest_from(path: &PathData, reference: &BezPath) -> f64 {
    let segs: Vec<_> = reference.segments().collect();
    let mut far = 0.0f64;
    for seg in path.to_bezpath().segments() {
        for i in 0..=32 {
            let p = seg.eval(f64::from(i) / 32.0);
            let near = segs.iter().map(|s| s.nearest(p, 1e-9).distance_sq).fold(f64::INFINITY, f64::min);
            far = far.max(near.sqrt());
        }
    }
    far
}

/// The larger of the two ways round of [`farthest_from`]: how far apart two paths' curves are.
fn apart(a: &PathData, b: &PathData) -> f64 {
    farthest_from(a, &b.to_bezpath()).max(farthest_from(b, &a.to_bezpath()))
}

/// Whether a smooth anchor's handles lie on one line through it, on opposite sides.
fn handles_in_line(a: &Anchor) -> bool {
    let (i, o) = (a.h_in - a.p, a.h_out - a.p);
    i.cross(o).abs() <= 1e-6 * i.hypot() * o.hypot() && i.dot(o) < 0.0
}

/// Every smooth anchor of `path` has its handles in line.
fn smooth_joins_hold(path: &PathData) -> bool {
    path.subpaths.iter().flat_map(|s| s.anchors.iter()).filter(|a| a.kind == AnchorKind::Smooth).all(handles_in_line)
}

/// Path data without arcs draws what kurbo's path of it drew, subpath for subpath, open or closed:
/// every command, relative forms, implicit repeats, separators, packed numbers, closing (a closing
/// point at the start and one within 1e-7 of it), a command after `Z` without `M`, lone moves and
/// empty data; and its smooth anchors have their handles in line.
#[test]
fn path_data_without_arcs_draws_as_before() {
    let cases = [
        "",
        "M0 0",
        "M0 0 M5 5",
        "M0 0 Z",
        "M10 10 L100 10 L100 100 Z",
        "m10 10 90 0 0 90 -90 0z",
        "M10,10L100,10,100,100\n\tL10,100z",
        "M10 10 H100 V100 h-90 v-90",
        "M-.5.5L1e2-1E-1l.5.5",
        "M0 0 L40 0 L40 40 L0 40 L0 0 Z",
        "M0 0 L40 0 L40 40 L0 40 L0 0.00000001 Z",
        "M0 0 C10 -10 30 -10 40 0 C50 10 70 10 80 0",
        "M0 0 c10 -10 30 -10 40 0 s30 10 40 0 s30 -10 40 0",
        "M0 0 C10 -10 30 -10 40 0 S70 10 80 0 Z",
        "M0 0 Q20 -20 40 0 T80 0 T120 0",
        "M0 0 q20 -20 40 0 t40 0 Z",
        "M0 0 C0 -40 40 -40 0 0 Z",
        "M0 0 L10 0 L10 10 Z L-10 0 L-10 -10 Z",
        "M0 0 L10 0 L10 10 Z m5 5 l1 1",
        "M0 0 L10 0 M20 0 C25 -5 35 -5 40 0 S55 5 60 0",
        "M100 300C100 245 145 200 200 200C255 200 300 245 300 300C300 355 255 400 200 400C145 400 100 355 100 300Z",
    ];
    for d in cases {
        let (ours, before) = (read(d).unwrap(), kurbo_read(d));
        let shape = |p: &PathData| p.subpaths.iter().map(|s| (s.closed, s.anchors.first().map(|a| a.p))).collect::<Vec<_>>();
        assert_eq!(shape(&ours), shape(&before), "{d:?}");
        assert!(apart(&ours, &before) < 1e-9, "{d:?}");
        assert!(smooth_joins_hold(&ours), "{d:?}");
    }
}

/// The most anchors one arc makes, with the point it starts from.
const ARC_ANCHORS: usize = MAX_ARC_CUBICS as usize + 1;

/// The issue's table: an arc whose radii are scaled up to reach a far end point is a bounded
/// number of cubics, ends exactly at its end point and is read at once, where kurbo's 0.1
/// tolerance made 1.4 million elements of `1e38` and never finished `1e60`. `path.create` makes
/// such a path (or refuses it), and returns.
#[test]
fn an_arc_to_a_far_point_is_a_bounded_number_of_cubics() {
    for x in ["1000", "1e30", "1e34", "1e38", "1e60", "1e300"] {
        let d = format!("M0 0A1 1 0 0 1 {x} 0");
        let path = read(&d).unwrap();
        let sp = &path.subpaths[0];
        let end: f64 = x.parse().unwrap();
        assert!(path.anchor_count() <= ARC_ANCHORS, "{d}: {} anchors", path.anchor_count());
        assert_eq!((sp.anchors[0].p, sp.anchors[sp.anchors.len() - 1].p), (Point::ZERO, Point::new(end, 0.0)), "{d}");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        if let Ok(made) = s.execute("path.create", &json!({ "d": d })) {
            let id = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
            let kept = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchor_count();
            assert!(kept <= ARC_ANCHORS, "{d}: path.create made {kept} anchors");
        }
    }
}

/// An arc of an ordinary radius takes more cubics as its span grows, one per quarter turn and so
/// never more than four, and its joins are smooth
/// with their handles in line. It follows the ellipse kurbo drew, for every combination of flags,
/// a turned ellipse and radii too small to reach, and ends exactly at its end point.
#[test]
fn arcs_follow_the_ellipse_one_cubic_per_quarter_turn() {
    // Spans of a quarter, a half, three quarters and nearly a whole turn.
    let spans = ["M0 0 A50 50 0 0 1 50 50", "M0 0 A50 50 0 0 1 100 0", "M0 0 A50 50 0 1 1 50 50", "M0 0 A50 50 0 1 0 1 0"];
    let cubics: Vec<usize> = spans.iter().map(|d| read(d).unwrap().anchor_count() - 1).collect();
    assert!(cubics.windows(2).all(|w| w[0] <= w[1]) && cubics[0] < cubics[3] && cubics[3] <= 4, "{cubics:?}");
    for d in spans {
        let path = read(d).unwrap();
        let joins = path.subpaths[0].anchors.iter().filter(|a| a.kind == AnchorKind::Smooth).count();
        assert_eq!(joins, path.anchor_count() - 2, "{d}: every join inside the arc is smooth");
        assert!(smooth_joins_hold(&path), "{d}");
    }
    for rotation in [0.0, 30.0, 90.0, -135.0] {
        for (large, sweep) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            for (rx, ry) in [(60.0, 30.0), (2.0, 1.0)] {
                let d = format!("M10 20 A{rx} {ry} {rotation} {large} {sweep} 90 60");
                let ours = read(&d).unwrap();
                // kurbo's own cubics are within 0.1 of the ellipse, ours within 0.03% of its radius.
                let far = apart(&ours, &kurbo_read(&d));
                assert!(far < 0.15, "{d}: {far} off");
                let sp = &ours.subpaths[0];
                assert!(sp.anchors.len() <= 5 && smooth_joins_hold(&ours), "{d}");
                assert_eq!(sp.anchors[sp.anchors.len() - 1].p, Point::new(90.0, 60.0), "{d}");
            }
        }
    }
}

/// How far `path` (one arc from `from` to `to`) is from the true ellipse of that arc, its center
/// and radii as kurbo works them out. `path` must hold at least one cubic, starting at `from` and
/// ending exactly at `to`.
fn off_the_ellipse(path: &PathData, from: Point, to: Point, radii: (f64, f64), rotation: f64, large_arc: bool, sweep: bool) -> f64 {
    let sp = &path.subpaths[0];
    assert!(sp.anchors.len() >= 2, "no cubic: {path:?}");
    assert_eq!((sp.anchors[0].p, sp.anchors[sp.anchors.len() - 1].p), (from, to));
    let svg = SvgArc { from, to, radii: craft_geom::Vec2::new(radii.0, radii.1), x_rotation: rotation.to_radians(), large_arc, sweep };
    let truth = Arc::from_svg_arc(&svg).unwrap();
    let (sin, cos) = truth.x_rotation.sin_cos();
    let (a, b) = (truth.radii.x, truth.radii.y);
    // A point's distance from the ellipse is at most |ρ − 1| times the larger radius, ρ its
    // radius once the ellipse is mapped to the unit circle.
    let mut far = 0.0f64;
    for seg in path.to_bezpath().segments() {
        for i in 0..=64 {
            let v = seg.eval(f64::from(i) / 64.0) - truth.center;
            let (u, w) = (cos * v.x + sin * v.y, -sin * v.x + cos * v.y);
            far = far.max(((u / a).hypot(w / b) - 1.0).abs() * a.max(b));
        }
    }
    far
}

/// An arc of a large radius takes as many cubics as keep it within the tolerance of the true
/// ellipse (a quarter turn alone would be 27 units off at a radius of 1e5), circle or turned
/// ellipse, and never more than the cap.
#[test]
fn arcs_of_a_large_radius_stay_within_the_tolerance() {
    for (rx, ry, rotation, to) in
        [(1e5, 1e5, 0.0f64, (1e5, 1e5)), (1e6, 1e6, 0.0, (1e6, 1e6)), (1e5, 4e4, 30.0, (3e4, 2e4)), (1e6, 4e5, 30.0, (3e5, 2e5))]
    {
        for (large, sweep) in [(true, true), (false, false)] {
            let d = format!("M0 0 A{rx} {ry} {rotation} {} {} {} {}", u8::from(large), u8::from(sweep), to.0, to.1);
            let path = read(&d).unwrap();
            assert!(path.anchor_count() <= ARC_ANCHORS, "{d}");
            let far = off_the_ellipse(&path, Point::ZERO, Point::new(to.0, to.1), (rx, ry), rotation, large, sweep);
            assert!(far <= ARC_TOLERANCE, "{d}: {far} off the ellipse");
        }
    }
}

/// An arc whose start lies a hair off a quarter turn of a large circle is drawn from where it
/// starts, not from the quarter turn: every point of it stays on the circle.
#[test]
fn an_arc_starting_near_a_quarter_turn_of_a_large_circle_stays_on_it() {
    let d = "M0 0 A10000000 10000000 0 0 1 10000000.5 9999999.5";
    let far = off_the_ellipse(&read(d).unwrap(), Point::ZERO, Point::new(10000000.5, 9999999.5), (1e7, 1e7), 0.0, false, true);
    assert!(far <= ARC_TOLERANCE, "{far} off the circle");
}

/// An arc whose span is tiny in degrees but whose ellipse is so tall that it bulges well off its
/// chord is drawn as that bulge, not as the chord.
#[test]
fn an_arc_of_a_tiny_span_keeps_its_bulge() {
    let path = read("M0 0 A1000000 1e15 0 0 1 .125 0").unwrap();
    // The bulge is about 1.95: (0.125 / 1e6)² / 8 of the unit circle, times 1e15.
    let bulge = path.to_bezpath().segments().flat_map(|s| (0..=16).map(move |i| s.eval(f64::from(i) / 16.0).y.abs())).fold(0.0f64, f64::max);
    assert!((1.0..3.0).contains(&bulge), "{bulge}");
}

/// An arc of a radius near the largest number takes the cubics its radius calls for, not one.
#[test]
fn an_arc_of_the_largest_radius_is_split_too() {
    let path = read("M0 0 A1e308 1e308 0 0 1 1e308 0").unwrap();
    assert!((3..=ARC_ANCHORS).contains(&path.anchor_count()), "{} anchors", path.anchor_count());
}

/// SVG's out-of-range rules: a zero radius, or one of at most 1e-5 as kurbo has it, is a straight
/// line; an arc to its own start is left out whatever its radii (and so is the subpath it would
/// start after `Z`); radii whose ratio passes the largest number, and coordinates that do, are
/// refused.
#[test]
fn arc_edge_cases() {
    let line = read("M0 0 L50 0").unwrap();
    for d in ["M0 0 A0 10 0 0 1 50 0", "M0 0 A10 0 0 0 1 50 0", "M0 0 A1e-6 10 0 0 1 50 0"] {
        assert_eq!(read(d).unwrap(), line, "{d}");
    }
    let open = read("M0 0 L10 0").unwrap();
    for d in ["M0 0 L10 0 A5 5 0 0 1 10 0", "M0 0 L10 0 A0 5 0 0 1 10 0"] {
        assert_eq!(read(d).unwrap(), open, "{d}");
    }
    let closed = read("M0 0 L10 0 L10 10 Z").unwrap();
    for d in ["M0 0 L10 0 L10 10 Z A5 5 0 0 1 0 0", "M0 0 L10 0 L10 10 Z A0 0 0 0 1 0 0"] {
        assert_eq!(read(d).unwrap(), closed, "{d}");
    }
    // Flags need no separator.
    assert_eq!(read("M0 0a10 10 0 1110 10").unwrap(), read("M0 0 a10 10 0 1 1 10 10").unwrap());
    let refused = |d: &str| read(d).unwrap_err();
    assert!(refused("M0 0 A1e-4 1e306 0 0 1 10 0").contains("radii are out of range"));
    let overflow = refused("M1e308 0 l1e308 0 a1 1 0 0 1 5 5");
    assert!(overflow.contains("`l` at byte 9"), "{overflow}");
    assert!(refused("M0 0 L1e400 0").contains("out of range"));
    assert!(refused("M0 0 A10 10 0 2 0 5 5").contains("flag"));
}

/// `S` and `T` follow SVG: they reflect only a curve of their own kind, and after any other
/// command the first control point is the current point. Joins they do reflect through are
/// smooth, even in an open subpath that another follows, which kurbo's path left corners; nothing
/// else about the path changes.
#[test]
fn s_and_t_reflect_only_their_own_kind() {
    for d in ["M0 0 Q20 -20 40 0 S70 10 80 0", "M0 0 C10 -10 30 -10 40 0 T80 0", "M0 0 L40 0 S70 10 80 0", "M0 0 L40 0 Z T80 0"] {
        let path = read(d).unwrap();
        let sp = path.subpaths.last().unwrap();
        let join = sp.anchors.iter().rev().nth(1).unwrap();
        assert_eq!((join.h_out, join.kind), (join.p, AnchorKind::Corner), "{d}: the first handle is on the current point");
    }
    for d in ["M0 0 C10 -10 30 -10 40 0 S70 10 80 0 M200 0", "M0 0 Q20 -20 40 0 T80 0 M200 0", "M0 0 A50 50 0 0 1 100 0 M200 0"] {
        let (ours, before) = (read(d).unwrap(), kurbo_read(d));
        let join = &ours.subpaths[0].anchors[1];
        assert!(join.kind == AnchorKind::Smooth && handles_in_line(join), "{d}: {join:?}");
        assert!(apart(&ours, &before) < 0.15, "{d}");
    }
}

/// Path data that makes more anchors than the cap is refused, an arc's cubics counted; at the cap
/// it is read. (`read`'s own cap is `read_within`'s at MAX_PATH_DATA_ANCHORS: one line to read,
/// and a million anchors to test.)
#[test]
fn anchors_past_the_cap_are_refused() {
    let lines = format!("M0 0{}", " L1 1".repeat(9));
    let at_cap = read_within(&lines, 10).unwrap().anchor_count();
    assert!(read_within(&format!("{lines} L2 2"), at_cap).unwrap_err().contains("more than"));
    let arc = "M0 0 A50 50 0 1 0 1 0";
    let arc_anchors = read(arc).unwrap().anchor_count();
    assert!(read_within(arc, arc_anchors - 1).is_err() && read_within(arc, arc_anchors).is_ok());
    // A closing point that `Z` folds into the start is not counted against the cap; one it does
    // not fold, or one that another command follows, is.
    let closing = "M0 0 L1 0 L1 1 L0 0";
    assert_eq!(read_within(&format!("{closing} Z"), 3).unwrap().anchor_count(), 3);
    for d in [closing.to_string(), format!("{closing} L5 5"), format!("{closing} L5 5 Z"), "M0 0 L1 0 L1 1 L0 1 Z".into()] {
        assert!(read_within(&d, 3).is_err(), "{d}");
    }
}

/// Malformed path data is refused, not read in part.
#[test]
fn malformed_path_data_is_refused() {
    for d in ["L10 10", "Z", "M0 0 L10", "M0 0 X5 5", "M0 0 L10 10 ;", "M0 0 Z 5 5"] {
        assert!(read(d).is_err(), "{d:?}");
    }
    // A comma only alone between two numbers.
    for d in [",M0 0", "M0,,0", "M0 0 L,,1 1", "M0 0 L,1 1", "M0 0 Z,,", "M0 0 ,L 5 5", "M0 0 L5 5,", "M0 0 a1 1 0 0,,1 5 5"] {
        assert!(read(d).unwrap_err().contains("comma"), "{d:?}");
    }
    assert_eq!(read("M0,0 L5 , 5,6,7 a1,1,0,0,1,9,9").unwrap(), read("M0 0 L5 5 6 7 a1 1 0 0 1 9 9").unwrap());
}
