//! Join to Open Path Ends: `join` in `shape.line` and `shape.arc`, `subpath` in the `extend` and `connect`
//! of `path.freehand`, and the Line Segment, Arc, Pencil and Paintbrush tools' drags and clicks that run them.

use craft_geom::{AnchorKind, PathData, Point};
use serde_json::{Value, json};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    s
}

fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..ViewInfo::default() }
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn open_path(s: &mut Session, d: &str) -> NodeId {
    id_of(&s.execute("path.create", &json!({ "d": d })).unwrap())
}

fn path(s: &Session, id: NodeId) -> PathData {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

/// The anchors of the first subpath of `id`, and whether it is closed.
fn anchors(s: &Session, id: NodeId) -> (Vec<Point>, bool) {
    let sp = &path(s, id).subpaths[0];
    (sp.anchors.iter().map(|a| a.p).collect(), sp.closed)
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn object_count(s: &Session) -> usize {
    let mut n = 0;
    s.doc().unwrap().doc.walk(|_| n += 1);
    n
}

fn drag(s: &mut Session, points: &[(f64, f64)]) {
    let send = |s: &mut Session, k, (x, y)| {
        s.pointer(&PointerEvent::new(k, x, y).with_mods(Mods::default()), view()).unwrap();
    };
    send(s, PointerKind::Down, points[0]);
    for &p in &points[1..] {
        send(s, PointerKind::Drag, p);
    }
    send(s, PointerKind::Up, points[points.len() - 1]);
}

/// The tool `id` selected with its `join` option on, and nothing selected in the document.
fn join_tool(s: &mut Session, id: &str) {
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.select_tool(id, view()).unwrap();
    s.set_tool_option_cmd(&json!({"tool": id, "key": "join", "value": true})).unwrap();
}

/// `shape.line` with `join` adds the line to the path whose end it starts on, joins the path it ends on, and
/// closes a path drawn from one end to the other, each in one undo step. The path keeps its look.
#[test]
fn a_line_continues_joins_and_closes_paths() {
    let mut s = session();
    let a = open_path(&mut s, "M100 100 L200 100");
    let b = open_path(&mut s, "M300 100 L300 200");
    s.execute("stroke.set", &json!({"weight": 7})).unwrap();
    let look = s.doc().unwrap().doc.node(a).unwrap().appearance.clone();
    let line = |s: &mut Session, [x1, y1, x2, y2]: [f64; 4]| {
        s.execute("shape.line", &json!({"x1": x1, "y1": y1, "x2": x2, "y2": y2, "join": true})).unwrap()
    };
    let (undo, count) = (undo_len(&s), object_count(&s));
    let out = line(&mut s, [200.0, 100.0, 200.0, 180.0]);
    assert_eq!(out, json!({"id": a.0, "joined": true}));
    assert_eq!((undo_len(&s), object_count(&s)), (undo + 1, count));
    assert_eq!(anchors(&s, a), (vec![Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 180.0)], false));
    let node = s.doc().unwrap().doc.node(a).unwrap().clone();
    assert_eq!(node.appearance, look, "the path keeps its look");
    assert_eq!(s.doc().unwrap().selection.objects, [a]);

    line(&mut s, [200.0, 180.0, 300.0, 200.0]);
    assert_eq!((undo_len(&s), object_count(&s)), (undo + 2, count - 1));
    assert!(s.doc().unwrap().doc.node(b).is_none());
    assert_eq!(anchors(&s, a).0.len(), 5);

    line(&mut s, [300.0, 100.0, 100.0, 100.0]);
    let (points, closed) = anchors(&s, a);
    assert_eq!((points.len(), closed, undo_len(&s)), (5, true, undo + 3));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!anchors(&s, a).1);
}

/// `shape.arc` with `join` adds the arc; the anchor where they meet is smooth when the arc leaves the way the
/// path arrives, and a corner when it turns there.
#[test]
fn an_arc_meets_the_path_smoothly_only_when_it_carries_it_on() {
    for (d, kind) in [("M100 100 C120 100 180 100 200 100", AnchorKind::Smooth), ("M200 40 C200 60 200 80 200 100", AnchorKind::Corner)] {
        let mut s = session();
        let id = open_path(&mut s, d);
        let undo = undo_len(&s);
        // At slope 100, the arc leaves (200, 100) along x.
        let params = json!({"x1": 200, "y1": 100, "x2": 260, "y2": 160, "slope": 100, "join": true});
        assert_eq!(s.execute("shape.arc", &params).unwrap(), json!({"id": id.0, "joined": true}), "{d}");
        assert_eq!(undo_len(&s), undo + 1);
        let sp = &path(&s, id).subpaths[0];
        assert_eq!((sp.anchors.len(), sp.anchors[1].kind, sp.anchors[2].p), (3, kind, Point::new(260.0, 160.0)), "{d}: {sp:?}");
    }
}

/// The far end of an arc takes its kind from the merged handles when it joins or closes a path.
#[test]
fn an_arcs_second_junction_is_smooth_when_the_handles_align() {
    let from = Point::new(200.0, 100.0);
    let to = Point::new(260.0, 160.0);
    let arc = craft_geom::shapes::arc(from, to, 100.0, false, true);
    for closes in [false, true] {
        let mut s = session();
        let (start, end) = if closes {
            let id = open_path(&mut s, "M260 160 C260 180 180 100 200 100");
            (id, id)
        } else {
            let start = open_path(&mut s, "M100 100 L200 100");
            let end = open_path(&mut s, "M260 160 C260 180 280 200 300 200");
            (start, end)
        };
        let outgoing = path(&s, end).subpaths[0].anchors[0].h_out;
        let params = json!({"x1": from.x, "y1": from.y, "x2": to.x, "y2": to.y, "slope": 100, "join": true});
        assert_eq!(s.execute("shape.arc", &params).unwrap(), json!({"id": start.0, "joined": true}));
        let joined = path(&s, start);
        let sp = &joined.subpaths[0];
        assert_eq!(sp.closed, closes);
        let junction = sp.anchors.iter().find(|a| a.p == to).unwrap();
        assert_eq!(junction.kind, AnchorKind::Smooth, "closes {closes}");
        assert_eq!((junction.h_in, junction.h_out), (arc.subpaths[0].anchors[1].h_in, outgoing));
    }
}

/// Without `join`, or away from every path end, a line is a path of its own. A `join` on a line without a
/// length or on a closed arc, one that is not true or false, and one on a perspective plane are errors that
/// draw nothing.
#[test]
fn a_join_that_cannot_be_drawn_is_refused() {
    let mut s = session();
    let id = open_path(&mut s, "M100 100 L200 100");
    for params in [json!({"x1": 200, "y1": 100, "x2": 260, "y2": 160}), json!({"x1": 200, "y1": 110, "x2": 260, "y2": 160, "join": true})] {
        let out = s.execute("shape.line", &params).unwrap();
        assert!(out.get("joined").is_none() && id_of(&out) != id, "{params}: {out}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let (undo, count) = (undo_len(&s), object_count(&s));
    let ends = |x2: f64, extra: Value| {
        let mut v = json!({"x1": 200, "y1": 100, "x2": x2, "y2": 100, "join": true});
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        v
    };
    for (command, params, want) in [
        ("shape.line", ends(200.0, json!({})), "`join` needs a line with a length"),
        ("shape.line", ends(260.0, json!({"join": "yes"})), "`join` must be true or false"),
        ("shape.arc", ends(260.0, json!({"y2": 160, "closed": true})), "`join` needs an open arc"),
        (
            "perspective.draw",
            json!({"command": "shape.line", "plane": "left", "params": ends(260.0, json!({}))}),
            "a line or arc that joins a path is not drawn on a perspective plane",
        ),
    ] {
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains(want), "{command} {params}: {e}");
    }
    assert_eq!((undo_len(&s), object_count(&s), anchors(&s, id).0.len()), (undo, count, 2));
}

/// Refusing a join on a perspective plane leaves pending typing and undo history intact.
#[test]
fn a_join_refused_in_perspective_leaves_typing_in_progress() {
    let mut s = session();
    let path = open_path(&mut s, "M100 100 L200 100");
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let text = id_of(&s.execute("text.create", &json!({"x": 100, "y": 300, "text": "Original", "size": 20})).unwrap());
    s.prefs.real_time_drawing = false;
    s.select_tool("type", view()).unwrap();
    s.set_tool_option("textSelection", &json!({"id": text.0, "start": 0, "end": "Original".len()}));
    s.tool_text("Pending", view()).unwrap();
    assert!(s.typing_in_progress());
    let undo = undo_len(&s);
    for (command, params) in [
        ("shape.line", json!({"x1": 200, "y1": 100, "x2": 260, "y2": 160, "join": true})),
        ("shape.arc", json!({"x1": 200, "y1": 100, "x2": 260, "y2": 160, "join": true})),
        ("shape.threePointArc", json!({"start": [200, 100], "end": [260, 160], "through": [220, 150], "join": true})),
    ] {
        let error = s.execute("perspective.draw", &json!({"command": command, "plane": "left", "params": params})).unwrap_err();
        assert!(error.to_string().contains("a line or arc that joins a path is not drawn on a perspective plane"), "{command}: {error}");
        assert!(s.typing_in_progress(), "{command}");
        assert_eq!((undo_len(&s), anchors(&s, path).0.len()), (undo, 2), "{command}");
    }
}

/// Where two path ends lie at one point, `joinStart` and `joinEnd` name the ones a line or arc joins, whichever
/// is selected. A name without `join`, or of no path end at that point, is an error that draws nothing.
#[test]
fn a_line_or_arc_joins_the_ends_it_names() {
    for command in ["shape.line", "shape.arc"] {
        let mut s = session();
        let id = open_path(&mut s, "M100 100 L150 60 L200 100");
        let other = open_path(&mut s, "M100 100 L100 300");
        assert_eq!(s.doc().unwrap().selection.objects, [other]);
        let undo = undo_len(&s);
        let params = |join: bool, end: Value| json!({"x1": 200, "y1": 100, "x2": 100, "y2": 100.5, "join": join, "joinStart": {"id": id.0, "end": "end"}, "joinEnd": end});
        for (params, want) in [
            (params(false, json!({"id": id.0, "end": "start"})), "joinStart needs `join`"),
            (params(true, json!({"id": id.0, "end": "start"})), "joinEnd is not an end of an editable open path at that end"),
        ] {
            let e = s.execute(command, &params).unwrap_err().to_string();
            assert!(e.contains(want), "{command}: {e}");
        }
        assert_eq!(undo_len(&s), undo);
        let mut params = params(true, json!({"id": id.0, "end": "start"}));
        params["y2"] = json!(100);
        s.execute(command, &params).unwrap();
        assert_eq!(
            (anchors(&s, id), anchors(&s, other).0.len()),
            ((vec![(100.0, 100.0), (150.0, 60.0), (200.0, 100.0)].into_iter().map(Point::from).collect(), true), 2),
            "{command}"
        );
    }
}

/// A present join name must be an object with an ID, even when the point already meets a path end.
#[test]
fn null_join_names_are_refused() {
    let mut s = session();
    open_path(&mut s, "M100 100 L200 100");
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    for command in ["shape.line", "shape.arc"] {
        for key in ["joinStart", "joinEnd"] {
            for join in [None, Some(false), Some(true)] {
                let mut params = json!({"x1": 200, "y1": 100, "x2": 280, "y2": 160});
                if let Some(join) = join {
                    params["join"] = json!(join);
                }
                params[key] = Value::Null;
                let error = s.execute(command, &params).unwrap_err().to_string();
                assert!(error.contains(key), "{command} {params}: {error}");
            }
        }
    }
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);
}

/// A short shape can reach one path end twice. Automatic lookup uses it once, and naming it twice fails.
#[test]
fn a_line_or_arc_uses_each_path_end_once() {
    for command in ["shape.line", "shape.arc"] {
        let mut s = session();
        let id = open_path(&mut s, "M100 100 L200 100");
        let old = path(&s, id);
        let undo = undo_len(&s);
        let mut ends = json!({"x1": 199.99999925, "y1": 100, "x2": 200.00000075, "y2": 100, "join": true});
        if command == "shape.arc" {
            ends["slope"] = json!(0);
        }
        let name = json!({"id": id.0, "end": "end"});
        let mut named = ends.clone();
        named["joinStart"] = name.clone();
        named["joinEnd"] = name;
        let error = s.execute(command, &named).unwrap_err().to_string();
        assert!(error.contains("must name different path ends"), "{command}: {error}");
        assert_eq!((path(&s, id), undo_len(&s)), (old, undo), "{command}");
        assert_eq!(s.execute(command, &ends).unwrap(), json!({"id": id.0, "joined": true}));
        let (points, closed) = anchors(&s, id);
        assert!(!closed && points.len() > 2, "{command}: {points:?}");
        assert_eq!(undo_len(&s), undo + 1);
    }
}

/// The start and the end of a subpath of one anchor are one end, which cannot be named for both ends of a
/// line or arc.
#[test]
fn the_one_anchor_of_a_path_is_not_two_ends() {
    for command in ["shape.line", "shape.arc"] {
        let mut s = session();
        let id = id_of(&s.execute("path.create", &json!({"anchors": [{"x": 200, "y": 100}]})).unwrap());
        let (old, undo) = (path(&s, id), undo_len(&s));
        let mut ends = json!({"x1": 199.99999925, "y1": 100, "x2": 200.00000075, "y2": 100, "join": true});
        if command == "shape.arc" {
            ends["slope"] = json!(0);
        }
        ends["joinStart"] = json!({"id": id.0, "end": "start"});
        ends["joinEnd"] = json!({"id": id.0, "end": "end"});
        let error = s.execute(command, &ends).unwrap_err().to_string();
        assert!(error.contains("must name different path ends"), "{command}: {error}");
        assert_eq!((path(&s, id), undo_len(&s)), (old, undo), "{command}");
    }
}

/// A join needs two distinct arc ends, and a named path end must match the arc after rotation.
#[test]
fn invalid_arc_join_geometry_leaves_the_document_and_history_unchanged() {
    let mut s = session();
    let id = open_path(&mut s, "M200 100 L300 160");
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    let same = json!({"x1": 300, "y1": 160, "x2": 300, "y2": 160, "join": true});
    let turned = json!({"x1": 240, "y1": 120, "x2": 300, "y2": 160, "rotation": 90, "join": true, "joinEnd": {"id": id.0, "end": "end"}});
    for (params, want) in [(same, "needs an arc with two ends"), (turned, "joinEnd is not an end of an editable open path at that end")] {
        let error = s.execute("shape.arc", &params).unwrap_err().to_string();
        assert!(error.contains(want), "{params}: {error}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), undo);
    }
}

/// A line that ends on a clipping path does not join it on to the path it starts on: the group keeps its
/// clipping path.
#[test]
fn a_clipping_path_is_not_joined_on_to_another_path() {
    let mut s = session();
    let id = open_path(&mut s, "M100 100 L200 100");
    let art = open_path(&mut s, "M320 120 L380 180");
    let clip = open_path(&mut s, "M300 100 L400 100 L400 200");
    s.execute("select.set", &json!({"ids": [art.0, clip.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(clip).unwrap().is_clipping_path());
    let ends = json!({"x1": 200, "y1": 100, "x2": 300, "y2": 100, "join": true});
    let mut named = ends.clone();
    named["joinStart"] = json!({"id": id.0, "end": "end"});
    named["joinEnd"] = json!({"id": clip.0, "end": "start"});
    let e = s.execute("shape.line", &named).unwrap_err().to_string();
    assert!(e.contains("joinEnd is an end of a clipping path"), "{e}");
    assert_eq!(s.execute("shape.line", &ends).unwrap(), json!({"id": id.0, "joined": true}));
    assert_eq!((anchors(&s, id).0.len(), anchors(&s, clip).0.len()), (3, 3));
}

/// Joining a line from outside a clipping compound path leaves the compound and its member in the mask.
#[test]
fn a_member_is_kept_in_its_clipping_compound_path() {
    let mut s = session();
    let start = open_path(&mut s, "M100 100 L200 100");
    let art = open_path(&mut s, "M350 120 L380 130");
    let member = open_path(&mut s, "M300 100 L400 100 L400 200");
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    s.execute("select.set", &json!({"ids": [art.0, compound.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(compound).unwrap().is_clipping_path());
    assert_eq!(doc.parent_of(member), Some(compound));
    assert!(!doc.node(member).unwrap().is_clipping_path());

    let ends = json!({"x1": 200, "y1": 100, "x2": 300, "y2": 100, "join": true});
    let mut named = ends.clone();
    named["joinStart"] = json!({"id": start.0, "end": "end"});
    named["joinEnd"] = json!({"id": member.0, "end": "start"});
    let error = s.execute("shape.line", &named).unwrap_err();
    assert!(error.to_string().contains("joinEnd is an end of a clipping path"), "{error}");
    assert_eq!(s.execute("shape.line", &ends).unwrap(), json!({"id": start.0, "joined": true}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(compound).unwrap().is_clipping_path());
    assert_eq!(doc.parent_of(member), Some(compound));
    assert_eq!((anchors(&s, start).0.len(), anchors(&s, member).0.len()), (3, 3));
}

/// What holds the paths of a clipping path: nothing, or what this command makes of them.
const HOLDERS: [Option<&str>; 3] = [None, Some("object.compoundPath.make"), Some("object.group")];

/// Draws the open paths `members` and makes them, in their `holder`, the clipping path of a group, with
/// nothing selected after. Returns the members and what is marked as the clipping path.
fn clipping(s: &mut Session, members: &[&str], holder: Option<&str>) -> (Vec<NodeId>, NodeId) {
    let art = open_path(s, "M350 420 L380 430");
    let ids: Vec<NodeId> = members.iter().map(|d| open_path(s, d)).collect();
    let mut mask = ids[0];
    if let Some(make) = holder {
        let raw: Vec<u64> = ids.iter().map(|id| id.0).collect();
        s.execute("select.set", &json!({ "ids": raw })).unwrap();
        mask = id_of(&s.execute(make, &json!({})).unwrap());
    }
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert!(clips(s, mask));
    (ids, mask)
}

/// Whether `id` is in the document as the clipping path of its group.
fn clips(s: &Session, id: NodeId) -> bool {
    let doc = &s.doc().unwrap().doc;
    let group = doc.parent_of(id).and_then(|up| doc.node(up));
    group.and_then(|g| g.clipping_path()).is_some_and(|n| n.id == id && n.is_clipping_path())
}

/// `connect` of `path.freehand` refuses a clipping path and a path in a compound path or group that is one,
/// for a stroke of one point too, and changes nothing.
#[test]
fn a_stroke_does_not_connect_a_path_to_a_clipping_path() {
    for holder in HOLDERS {
        let mut s = session();
        let id = open_path(&mut s, "M100 100 L200 100");
        let (members, _) = clipping(&mut s, &["M300 100 L400 100 L400 200"], holder);
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        for points in [json!([[200, 100], [250, 130], [300, 100]]), json!([[200, 100]])] {
            let p = json!({"points": points, "extend": {"id": id.0, "end": "end"}, "connect": {"id": members[0].0, "end": "start"}});
            let e = s.execute("path.freehand", &p).unwrap_err().to_string();
            assert!(e.contains("connect names a clipping path"), "{holder:?}: {e}");
        }
        assert_eq!(s.doc().unwrap().doc, before, "{holder:?}");
        assert_eq!(undo_len(&s), undo, "{holder:?}");
    }
}

/// A stroke connects two paths in one clipping compound path or group, which goes on clipping.
#[test]
fn a_stroke_connects_two_paths_in_one_clipping_path() {
    for holder in ["object.compoundPath.make", "object.group"] {
        let mut s = session();
        let (members, mask) = clipping(&mut s, &["M100 100 L200 100", "M300 100 L400 100"], Some(holder));
        let p = json!({
            "points": [[200, 100], [250, 130], [300, 100]],
            "extend": {"id": members[0].0, "end": "end"},
            "connect": {"id": members[1].0, "end": "start"},
        });
        s.execute("path.freehand", &p).unwrap();
        assert!(clips(&s, mask), "{holder}");
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.parent_of(members[0]), doc.node(members[1]).is_none()), (Some(mask), true), "{holder}");
        assert_eq!(anchors(&s, members[0]).0.last(), Some(&Point::new(400.0, 100.0)), "{holder}");
    }
}

/// A Join tool scrub passes over the end of a clipping path: it joins the path to the next end, or nothing
/// when there is none. One that starts on the clipping path adds the other path to it.
#[test]
fn a_join_scrub_leaves_a_clipping_path_in_its_group() {
    for holder in HOLDERS {
        let mut s = session();
        let id = open_path(&mut s, "M100 100 L200 100");
        let (members, mask) = clipping(&mut s, &["M205 100 L300 150 L300 250"], holder);
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let scrub = json!({"points": [[198, 92], [212, 92]]});
        assert_eq!(s.execute("path.joinScrub", &scrub).unwrap(), json!({ "id": null }), "{holder:?}");
        assert_eq!(s.doc().unwrap().doc, before, "{holder:?}");
        assert_eq!(undo_len(&s), undo, "{holder:?}");

        let next = open_path(&mut s, "M210 100 L210 20");
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(s.execute("path.joinScrub", &scrub).unwrap(), json!({"id": id.0}), "{holder:?}");
        assert!(s.doc().unwrap().doc.node(next).is_none(), "{holder:?}");
        assert!(clips(&s, mask), "{holder:?}");
        assert_eq!(anchors(&s, members[0]).0.len(), 3, "{holder:?}");

        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [next.0]})).unwrap();
        s.execute("object.hide", &json!({})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        let back = json!({"points": [[212, 92], [198, 92]]});
        assert_eq!(s.execute("path.joinScrub", &back).unwrap(), json!({"id": members[0].0}), "{holder:?}");
        assert!(clips(&s, mask), "{holder:?}");
        assert_eq!(anchors(&s, members[0]).0.len(), 4, "{holder:?}");
    }
}

/// A Join tool scrub trims and joins two crossing paths that are in one clipping compound path or group,
/// which goes on clipping.
#[test]
fn a_join_scrub_trims_two_paths_in_one_clipping_path() {
    for holder in ["object.compoundPath.make", "object.group"] {
        let mut s = session();
        let (members, mask) = clipping(&mut s, &["M100 300 L400 300", "M250 100 L300 100 L300 380"], Some(holder));
        s.execute("path.joinScrub", &json!({"points": [[380, 285], [285, 365]]})).unwrap();
        assert!(clips(&s, mask), "{holder}");
        let doc = &s.doc().unwrap().doc;
        let left: Vec<NodeId> = members.into_iter().filter(|id| doc.node(*id).is_some()).collect();
        assert_eq!((left.len(), doc.parent_of(left[0])), (1, Some(mask)), "{holder}");
        assert_eq!(anchors(&s, left[0]).0.len(), 4, "{holder}: both paths up to the crossing, in one");
    }
}

/// A Join tool scrub over the overhanging ends of a path and a clipping path that cross trims neither,
/// whichever of the two is on top.
#[test]
fn a_join_scrub_does_not_trim_a_clipping_path() {
    for (holder, on_top) in HOLDERS.into_iter().flat_map(|holder| [(holder, true), (holder, false)]) {
        let mut s = session();
        if on_top {
            open_path(&mut s, "M100 300 L400 300");
        }
        clipping(&mut s, &["M250 100 L300 100 L300 380"], holder);
        if !on_top {
            open_path(&mut s, "M100 300 L400 300");
            s.execute("select.none", &json!({})).unwrap();
        }
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let scrub = json!({"points": [[380, 285], [285, 365]]});
        assert_eq!(s.execute("path.joinScrub", &scrub).unwrap(), json!({ "id": null }), "{holder:?}, on top: {on_top}");
        assert_eq!(s.doc().unwrap().doc, before, "{holder:?}, on top: {on_top}");
        assert_eq!(undo_len(&s), undo, "{holder:?}, on top: {on_top}");
    }
}

/// Join and Average & Join of a path with a clipping path, or a path in a compound path or group that is one,
/// add the path to it, also when the path comes first, and join the ends that `ends` names. One undo step
/// brings the path back.
#[test]
fn a_join_adds_the_other_path_to_a_clipping_path() {
    let nearest = [(400.0, 200.0), (400.0, 100.0), (300.0, 100.0), (200.0, 100.0), (100.0, 100.0)];
    let averaged = [(400.0, 200.0), (400.0, 100.0), (250.0, 100.0), (100.0, 100.0)];
    let named = [(300.0, 100.0), (400.0, 100.0), (400.0, 200.0), (100.0, 100.0), (200.0, 100.0)];
    for holder in HOLDERS {
        let mut s = session();
        let id = open_path(&mut s, "M100 100 L200 100");
        let (members, mask) = clipping(&mut s, &["M300 100 L400 100 L400 200"], holder);
        let clip = members[0];
        let ids = json!([id.0, clip.0]);
        let before = s.doc().unwrap().doc.clone();
        for (cmd, p, want) in [
            ("path.join", json!({ "ids": ids }), &nearest[..]),
            ("path.join", json!({"ids": ids, "subpaths": [0, 0]}), &nearest[..]),
            ("path.join", json!({"ids": ids, "ends": ["first", "last"]}), &named[..]),
            ("path.join", json!({"ids": ids, "subpaths": [0, 0], "ends": ["first", "last"]}), &named[..]),
            ("path.averageJoin", json!({"ids": ids, "to": "corner"}), &averaged[..]),
        ] {
            let undo = undo_len(&s);
            s.execute(cmd, &p).unwrap();
            let want: Vec<Point> = want.iter().map(|&at| at.into()).collect();
            assert_eq!(anchors(&s, clip), (want, false), "{holder:?}: {cmd} {p}");
            assert!(clips(&s, mask), "{holder:?}: {cmd} {p}");
            assert!(s.doc().unwrap().doc.node(id).is_none(), "{holder:?}: {cmd} {p}");
            assert_eq!(undo_len(&s), undo + 1, "{holder:?}: {cmd} {p}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.layers, before.layers, "{holder:?}: {cmd} {p}");
        }
    }
}

/// Selects the anchor `one` of the first subpath of a path and the anchor `other` of another's.
fn select_two_anchors(s: &mut Session, one: (NodeId, usize), other: (NodeId, usize)) {
    for ((id, at), mode) in [(one, "set"), (other, "add")] {
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, at]], "mode": mode})).unwrap();
    }
}

/// A join that keeps the clipping path, named second, takes the subpath and the end named for each path and
/// leaves their other subpaths as they are.
#[test]
fn a_join_to_a_clipping_path_takes_the_named_subpaths_and_ends() {
    let mut s = session();
    let id = open_path(&mut s, "M0 0 L10 0 M100 100 L200 100");
    let (_, mask) = clipping(&mut s, &["M300 100 L400 100 L400 200 M300 300 L350 300"], None);
    let (rest, other) = (path(&s, id).subpaths[0].clone(), path(&s, mask).subpaths[1].clone());
    s.execute("path.join", &json!({"ids": [id.0, mask.0], "subpaths": [1, 0], "ends": ["last", "last"]})).unwrap();
    let joined = [(300.0, 100.0), (400.0, 100.0), (400.0, 200.0), (200.0, 100.0), (100.0, 100.0)].map(Point::from);
    assert_eq!(anchors(&s, mask), (joined.to_vec(), false));
    assert_eq!(path(&s, id).subpaths, [rest]);
    assert_eq!(path(&s, mask).subpaths.get(1..), Some(&[other][..]));
    assert!(clips(&s, mask));
}

/// A path joined to the clipping path of a layer is added to it, and the layer goes on clipping.
#[test]
fn a_join_keeps_the_clipping_path_of_a_layer() {
    let mut s = session();
    let id = open_path(&mut s, "M100 100 L200 100");
    let clip = open_path(&mut s, "M300 100 L400 100 L400 200");
    let layer = s.doc().unwrap().doc.parent_of(clip).unwrap();
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    assert!(clips(&s, clip));
    s.execute("path.join", &json!({"ids": [id.0, clip.0]})).unwrap();
    assert!(clips(&s, clip));
    assert_eq!((anchors(&s, clip).0.len(), s.doc().unwrap().doc.node(id).is_none()), (5, true));
}

/// Join and Average & Join with the selected ends of a path and a clipping path, and Join of more than two
/// paths with a clipping path among them, add the others to the clipping path.
#[test]
fn a_join_of_the_selection_keeps_the_clipping_path() {
    let mut s = session();
    let far = open_path(&mut s, "M10 100 L90 100");
    let id = open_path(&mut s, "M100 100 L200 100");
    let (members, mask) = clipping(&mut s, &["M300 100 L400 100 L400 200"], None);

    let joined = [(300.0, 100.0), (400.0, 100.0), (400.0, 200.0), (100.0, 100.0), (200.0, 100.0)].map(Point::from);
    let averaged = [(300.0, 100.0), (400.0, 100.0), (250.0, 150.0), (200.0, 100.0)].map(Point::from);
    for (cmd, p, want) in [("path.join", json!({}), &joined[..]), ("path.averageJoin", json!({"to": "corner"}), &averaged[..])] {
        select_two_anchors(&mut s, (id, 0), (mask, 2));
        s.execute(cmd, &p).unwrap();
        assert_eq!(anchors(&s, mask), (want.to_vec(), false), "{cmd}");
        assert!(clips(&s, mask), "{cmd}");
        s.execute("edit.undo", &json!({})).unwrap();
    }

    s.execute("path.join", &json!({"ids": [far.0, id.0, members[0].0]})).unwrap();
    assert_eq!(anchors(&s, mask).0.len(), 7, "every anchor of the three paths");
    assert!(clips(&s, mask));
    let doc = &s.doc().unwrap().doc;
    assert_eq!((doc.node(far).is_none(), doc.node(id).is_none()), (true, true));
}

/// Join and Average & Join refuse paths of two different clipping paths and change nothing.
#[test]
fn a_join_of_two_clipping_paths_is_refused() {
    for holder in HOLDERS {
        let mut s = session();
        let (one, _) = clipping(&mut s, &["M100 100 L200 100"], holder);
        let (other, _) = clipping(&mut s, &["M300 100 L400 100"], holder);
        let ids = json!([one[0].0, other[0].0]);
        select_two_anchors(&mut s, (one[0], 1), (other[0], 0));
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        for (cmd, p) in [
            ("path.join", json!({ "ids": ids })),
            ("path.join", json!({"ids": ids, "subpaths": [0, 0]})),
            ("path.join", json!({})),
            ("path.averageJoin", json!({"ids": ids, "to": "corner"})),
            ("path.averageJoin", json!({"to": "corner"})),
        ] {
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains("different clipping paths"), "{holder:?}: {cmd} {p}: {e}");
            assert_eq!(s.doc().unwrap().doc, before, "{holder:?}: {cmd} {p}");
            assert_eq!(undo_len(&s), undo, "{holder:?}: {cmd} {p}");
        }
    }
}

/// The Join tool removes a compound path whose only member it joined to another path, where it joins two ends
/// and where it trims two paths that cross.
#[test]
fn a_join_scrub_leaves_no_empty_compound_path() {
    for (paths, scrub) in [
        (["M100 100 L200 100", "M205 100 L300 150 L300 250"], json!([[198, 92], [212, 92]])),
        (["M100 300 L400 300", "M250 100 L300 100 L300 380"], json!([[380, 285], [285, 365]])),
    ] {
        let mut s = session();
        let compounds = paths.map(|d| {
            let id = open_path(&mut s, d);
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap())
        });
        s.execute("select.none", &json!({})).unwrap();
        let count = object_count(&s);
        s.execute("path.joinScrub", &json!({ "points": scrub })).unwrap();
        assert_eq!(object_count(&s), count - 2, "{paths:?}: the joined path and its compound path are gone");
        let doc = &s.doc().unwrap().doc;
        let left: Vec<usize> = compounds.iter().filter_map(|id| doc.node(*id)?.children().map(|c| c.len())).collect();
        assert_eq!(left, [1], "{paths:?}");
    }
}

/// Each tool's drag from an end of a path that is not selected to an end of another makes one path of the two,
/// in one undo step, and with the option off draws a new path.
#[test]
fn each_tool_joins_the_two_paths_it_is_drawn_between() {
    let stroke = [(201.0, 101.0), (230.0, 130.0), (270.0, 130.0), (299.0, 101.0)];
    for tool in ["lineSegment", "arc", "pencil", "paintbrush"] {
        let mut s = session();
        let a = open_path(&mut s, "M100 100 L200 100");
        let b = open_path(&mut s, "M300 100 L300 200");
        let (undo, count) = (undo_len(&s), object_count(&s));
        join_tool(&mut s, tool);
        drag(&mut s, &stroke);
        assert_eq!((undo_len(&s), object_count(&s)), (undo + 1, count - 1), "{tool}");
        assert!(s.doc().unwrap().doc.node(b).is_none(), "{tool}");
        let (points, closed) = anchors(&s, a);
        assert!(!closed, "{tool}");
        let ends = [points[0], points[points.len() - 1]];
        assert!(ends.contains(&Point::new(100.0, 100.0)) && ends.contains(&Point::new(300.0, 200.0)), "{tool}: {points:?}");
        for p in [Point::new(200.0, 100.0), Point::new(300.0, 100.0)] {
            assert_eq!(points.iter().filter(|q| **q == p).count(), 1, "{tool}: {points:?}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((object_count(&s), anchors(&s, a).0.len(), anchors(&s, b).0.len()), (count, 2, 2), "{tool}");
        s.execute("select.set", &json!({"ids": []})).unwrap();
        s.set_tool_option_cmd(&json!({"tool": tool, "key": "join", "value": false})).unwrap();
        drag(&mut s, &stroke);
        assert_eq!((object_count(&s), anchors(&s, a).0.len()), (count + 1, 2), "{tool}: off");
    }
}

/// With an active perspective plane, the Line Segment and Arc tools draw a new shape.
#[test]
fn a_line_or_arc_drawn_in_perspective_leaves_the_path_at_its_start_alone() {
    for tool in ["lineSegment", "arc"] {
        let mut s = session();
        let id = open_path(&mut s, "M150 350 L250 350");
        s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
        s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
        s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
        join_tool(&mut s, tool);
        let before = s.doc().unwrap().doc.node(id).unwrap().clone();
        let count = object_count(&s);
        drag(&mut s, &[(250.0, 350.0), (280.0, 380.0), (300.0, 410.0)]);
        assert_eq!(s.doc().unwrap().doc.node(id), Some(&before), "{tool}");
        assert!(object_count(&s) > count, "{tool}");
        assert_eq!(s.journal.last().unwrap().0, "perspective.draw", "{tool}");
    }
}

/// With the Line Segment tool, a click on a path's end and a click elsewhere add one segment, and more clicks
/// on the new end carry the path on.
#[test]
fn clicks_with_the_line_tool_add_segments() {
    let mut s = session();
    let id = open_path(&mut s, "M100 100 L200 100");
    let (undo, count) = (undo_len(&s), object_count(&s));
    join_tool(&mut s, "lineSegment");
    for p in [(201.0, 101.0), (240.0, 160.0), (240.0, 160.0), (300.0, 160.0)] {
        drag(&mut s, &[p]);
    }
    let want = [(100.0, 100.0), (200.0, 100.0), (240.0, 160.0), (300.0, 160.0)].map(Point::from);
    assert_eq!((anchors(&s, id).0, undo_len(&s), object_count(&s)), (want.to_vec(), undo + 2, count));
}

/// A Pencil stroke that only ends on a path's first anchor is added before it, and the path keeps its
/// direction.
#[test]
fn a_stroke_onto_a_path_start_keeps_the_path_direction() {
    let mut s = session();
    let id = open_path(&mut s, "M300 100 L400 100");
    let count = object_count(&s);
    join_tool(&mut s, "pencil");
    drag(&mut s, &[(100.0, 200.0), (180.0, 190.0), (250.0, 140.0), (299.0, 101.0)]);
    let (points, _) = anchors(&s, id);
    assert_eq!((points[0], points[points.len() - 1], object_count(&s)), (Point::new(100.0, 200.0), Point::new(400.0, 100.0), count), "{points:?}");
}

/// A drag that continues a path of a compound path keeps the compound path, and joining a compound path's
/// only path to another leaves no empty compound path.
#[test]
fn members_of_compound_paths_are_continued_and_joined() {
    let mut s = session();
    let a = open_path(&mut s, "M100 100 L200 100");
    let b = open_path(&mut s, "M300 100 L300 200");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    join_tool(&mut s, "pencil");
    drag(&mut s, &[(100.0, 100.0), (80.0, 150.0), (90.0, 220.0)]);
    let members = |s: &Session| s.doc().unwrap().doc.node(compound).map(|n| n.children().unwrap().len());
    assert_eq!((members(&s), s.doc().unwrap().selection.objects.clone()), (Some(2), vec![compound]));
    let total = |s: &Session| {
        let mut n = 0;
        s.doc().unwrap().doc.walk(|node| n += node.path_data().map_or(0, |p| p.anchor_count()));
        n
    };
    assert!(total(&s) > 4, "the member was continued");
    // With Keep Selected off, the selected compound path is deselected with its member.
    s.set_tool_option_cmd(&json!({"tool": "pencil", "key": "keepSelected", "value": false})).unwrap();
    drag(&mut s, &[(300.0, 200.0), (320.0, 250.0), (310.0, 320.0)]);
    assert_eq!((members(&s), s.doc().unwrap().selection.objects.len()), (Some(2), 0));

    let mut s = session();
    let c = open_path(&mut s, "M100 100 L200 100");
    let d = open_path(&mut s, "M300 100 L300 200");
    s.execute("select.set", &json!({"ids": [d.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    join_tool(&mut s, "pencil");
    drag(&mut s, &[(200.0, 100.0), (250.0, 130.0), (300.0, 100.0)]);
    let layer = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(layer, [c]);
}

/// Applying a brush with one point follows the same compound path selection rule as a longer stroke.
#[test]
fn one_point_brush_continuations_update_compound_path_selection() {
    for (keep, member_selected) in [(true, false), (true, true), (false, false)] {
        let mut s = session();
        let member = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 200, "y2": 100})).unwrap());
        let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        if member_selected {
            s.execute("select.set", &json!({"ids": [member.0]})).unwrap();
        }
        let before = path(&s, member);
        s.execute(
            "brush.freehand",
            &json!({"brush": "Charcoal", "style": "brush", "points": [[200, 100]], "extend": {"id": member.0}, "keepSelected": keep}),
        )
        .unwrap();
        let st = s.doc().unwrap();
        let selected = keep.then_some(if member_selected { member } else { compound }).into_iter().collect::<Vec<_>>();
        assert_eq!(st.selection.objects, selected);
        assert_eq!(st.doc.node(compound).unwrap().appearance.stroke().unwrap().brush.as_deref(), Some("Charcoal"));
        assert_eq!(path(&s, member), before);
    }
}

/// Average & Join refuses `ids` that list an open path with a closed one, with a compound path that has no
/// open member, with a group, or with itself, and a closed path or an empty compound path alone while an
/// open path is selected. Nothing changes. It closes the open path when that is listed alone or selected
/// with the closed one.
#[test]
fn average_join_refuses_ids_with_a_closed_or_repeated_path() {
    let mut s = session();
    let a = open_path(&mut s, "M300 300 L340 300 L340 340 Z");
    let b = open_path(&mut s, "M400 300 L440 300 L440 340 Z");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let closed_compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let empty_compound = id_of(&s.execute("object.newGroup", &json!({"compound": true})).unwrap());
    let group = id_of(&s.execute("object.newGroup", &json!({})).unwrap());
    let closed = open_path(&mut s, "M200 200 L240 200 L240 240 Z");
    let open = open_path(&mut s, "M0 0 L50 100 L100 10");
    let average_join = |s: &mut Session, ids: &[NodeId]| {
        let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
        s.execute("path.averageJoin", &json!({"to": "corner", "ids": ids}))
    };
    s.execute("select.set", &json!({"ids": [open.0]})).unwrap();
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let refused: [&[NodeId]; _] = [
        &[closed, open],
        &[open, closed],
        &[closed_compound, open],
        &[empty_compound, open],
        &[group, open],
        &[open, open],
        &[closed],
        &[empty_compound],
    ];
    for ids in refused {
        assert!(average_join(&mut s, ids).is_err(), "{ids:?}");
        assert_eq!(s.doc().unwrap().doc, before, "{ids:?}: nothing changed");
        assert_eq!(undo_len(&s), undo, "{ids:?}: no undo step");
    }

    let joined = (vec![Point::new(50.0, 5.0), Point::new(50.0, 100.0)], true);
    average_join(&mut s, &[open]).unwrap();
    assert_eq!(anchors(&s, open), joined);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [closed.0, open.0]})).unwrap();
    s.execute("path.averageJoin", &json!({"to": "corner"})).unwrap();
    assert_eq!(anchors(&s, open), joined);
}

/// Average & Join takes the open member of a compound path, not its closed member or one without anchors.
/// The compound path listed together with that member is refused, and both selected count as the one path.
#[test]
fn average_join_takes_the_open_member_of_a_compound_path_once() {
    let mut s = session();
    let closed = open_path(&mut s, "M300 300 L340 300 L340 340 Z");
    let bare = open_path(&mut s, "M400 300 L440 300");
    let member = open_path(&mut s, "M0 0 L50 100 L100 10");
    s.execute("select.set", &json!({"ids": [closed.0, bare.0, member.0]})).unwrap();
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    s.execute("path.setAnchors", &json!({"id": bare.0, "subpaths": [{"anchors": [], "closed": false}]})).unwrap();
    let other = open_path(&mut s, "M110 30 L200 30");
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));

    assert!(s.execute("path.averageJoin", &json!({"to": "corner", "ids": [compound.0, member.0]})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);

    s.execute("path.averageJoin", &json!({"to": "corner", "ids": [compound.0, other.0]})).unwrap();
    let joined = vec![Point::new(0.0, 0.0), Point::new(50.0, 100.0), Point::new(105.0, 20.0), Point::new(200.0, 30.0)];
    assert_eq!(anchors(&s, member), (joined, false));
    s.execute("edit.undo", &json!({})).unwrap();

    s.select(|_, sel| sel.set([compound, member])).unwrap();
    s.execute("path.averageJoin", &json!({"to": "corner"})).unwrap();
    assert_eq!(anchors(&s, member), (vec![Point::new(50.0, 5.0), Point::new(50.0, 100.0)], true));
}

/// Join takes the open member of a compound path as Average & Join does: not the member without anchors,
/// and once when the member is selected with its compound path.
#[test]
fn join_takes_the_open_member_of_a_compound_path_once() {
    let mut s = session();
    let bare = open_path(&mut s, "M400 300 L440 300");
    let member = open_path(&mut s, "M0 0 L50 100 L100 10");
    s.execute("select.set", &json!({"ids": [bare.0, member.0]})).unwrap();
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    s.execute("path.setAnchors", &json!({"id": bare.0, "subpaths": [{"anchors": [], "closed": false}]})).unwrap();
    let other = open_path(&mut s, "M110 30 L200 30");

    s.execute("path.join", &json!({"ids": [compound.0, other.0]})).unwrap();
    assert_eq!((anchors(&s, member).0.len(), anchors(&s, member).1), (5, false));
    s.execute("edit.undo", &json!({})).unwrap();

    s.select(|_, sel| sel.set([compound, member])).unwrap();
    s.execute("path.join", &json!({})).unwrap();
    assert_eq!((anchors(&s, member).0.len(), anchors(&s, member).1), (3, true));
}

/// `extend` and `connect` of `path.freehand` take the open subpath that `subpath` names; an index that names
/// none is an error, and nothing changes.
#[test]
fn freehand_takes_the_named_subpath() {
    let mut s = session();
    let two = open_path(&mut s, "M100 100 L200 100 M100 300 L200 300 M0 400 L50 400 L50 450 Z");
    let other = open_path(&mut s, "M300 100 L400 100 M300 300 L400 300");
    let points = json!([[200, 100], [250, 120], [300, 100]]);
    let undo = undo_len(&s);
    let run = |s: &mut Session, extend: Value, connect: Value| {
        s.execute(
            "path.freehand",
            &json!({"points": points, "extend": {"id": two.0, "subpath": extend}, "connect": {"id": other.0, "end": "start", "subpath": connect}}),
        )
    };
    for (extend, connect, want) in [
        (json!(2), json!(0), "extend subpath 2 is not an open subpath of the path"),
        (json!(0), json!(7), "connect subpath 7 is not an open subpath of the path"),
    ] {
        let e = run(&mut s, extend, connect).unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
    assert!(run(&mut s, json!(-1), json!(0)).is_err());
    assert_eq!(undo_len(&s), undo);
    run(&mut s, json!(0), json!(0)).unwrap();
    let joined = path(&s, two);
    let first = &joined.subpaths[0].anchors;
    assert_eq!((first[0].p, first[first.len() - 1].p), (Point::new(100.0, 100.0), Point::new(400.0, 100.0)));
    assert_eq!(joined.subpaths[1].anchors.len(), 2, "the other open subpath stays");
    assert_eq!(path(&s, other).subpaths.len(), 1);
}
