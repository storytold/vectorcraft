use serde_json::{Value, json};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Selection};

use crate::testutil::{cx, paint};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The tools with the option.
const TOOLS: [&str; 4] = ["lineSegment", "arc", "pencil", "paintbrush"];

/// A document with an open path from (100, 100) to (200, 100) and one from (300, 100) to (300, 200).
fn two_paths() -> (Document, [NodeId; 2]) {
    let mut d = Document::new(500.0, 500.0);
    let ids = [[(100.0, 100.0), (200.0, 100.0)], [(300.0, 100.0), (300.0, 200.0)]].map(|[a, b]| {
        let id = d.alloc_id();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::path(id, craft_geom::shapes::line(a.into(), b.into()), Appearance::default_art())).unwrap();
        id
    });
    (d, ids)
}

/// `cx` without Smart Guides and Snap to Point, so that only `join` moves a point.
fn plain<'a>(d: &'a Document, s: &'a Selection, p: &'a crate::PaintDefaults) -> ToolContext<'a> {
    ToolContext { smart_guides: false, snap_to_point: false, ..cx(d, s, p) }
}

/// The tool `id` with its `join` option set.
fn tool(id: &str, join: bool) -> Box<dyn Tool> {
    let mut t = crate::create(id);
    t.set_option(super::OPTION, &json!(join));
    t
}

fn send(t: &mut dyn Tool, cx: &ToolContext, kind: PointerKind, (x, y): (f64, f64), m: Mods) -> Vec<Action> {
    t.pointer(cx, &PointerEvent::new(kind, x, y).with_mods(m))
}

/// The command and params of the last preview or command among `acts`.
fn drawn(acts: &[Action]) -> Option<(String, Value)> {
    acts.iter().rev().find_map(|a| match a {
        Action::Preview(c, v) | Action::Exec(c, v) => Some((c.clone(), v.clone())),
        _ => None,
    })
}

/// A drag through `points` with the modifiers `m`, released at the last: the last thing drawn, and the
/// cursor before the release.
fn drag(t: &mut dyn Tool, cx: &ToolContext, points: &[(f64, f64)], m: Mods) -> (Value, Cursor) {
    let last = points[points.len() - 1];
    let mut acts = send(t, cx, PointerKind::Down, points[0], m);
    for &p in &points[1..] {
        acts.extend(send(t, cx, PointerKind::Drag, p, m));
    }
    let shown = t.cursor(cx, last.into(), m);
    acts.extend(send(t, cx, PointerKind::Up, last, m));
    let Some((_, v)) = drawn(&acts) else { panic!("nothing drawn: {acts:?}") };
    (v, shown)
}

/// The two ends of a `shape.line` or `shape.arc`.
fn ends(v: &Value) -> [f64; 4] {
    ["x1", "y1", "x2", "y2"].map(|k| v[k].as_f64().unwrap())
}

/// `join` is off until it is set, and then a stroke, line or arc started near an end of a path that is not
/// selected is a new one, with the tool's own cursor over the end.
#[test]
fn the_option_is_off_by_default() {
    let (d, _) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    for id in TOOLS {
        let mut t = crate::create(id);
        assert_eq!(t.options()["join"], json!(false), "{id}");
        assert_ne!(t.cursor(&cx, (201.0, 101.0).into(), Mods::default()), Cursor::PenContinue, "{id}");
        let (v, _) = drag(t.as_mut(), &cx, &[(201.0, 101.0), (230.0, 140.0), (298.0, 101.0)], Mods::default());
        assert_eq!((v.get("join"), v.get("extend"), v.get("connect")), (None, None, None), "{id}: {v}");
    }
    assert!(crate::create("pencil").check_option("join", &json!("yes")).is_err());
    assert!(crate::create("lineSegment").check_option("join", &json!(1)).is_err());
    assert!(crate::create("arc").check_option("join", &json!(true)).is_ok());
}

/// With `join` on, a line or arc drawn between two paths' ends lands on both, whichever is near the
/// pointer, and shows that it continues the first and joins the second.
#[test]
fn a_line_or_arc_lands_on_the_ends_it_joins() {
    let (d, _) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    for id in ["lineSegment", "arc"] {
        let mut t = tool(id, true);
        assert_eq!(t.cursor(&cx, (202.0, 101.0).into(), Mods::default()), Cursor::PenContinue, "{id}");
        assert_ne!(t.cursor(&cx, (150.0, 100.0).into(), Mods::default()), Cursor::PenContinue, "{id}: on the segment");
        let (v, shown) = drag(t.as_mut(), &cx, &[(202.0, 101.0), (250.0, 140.0), (298.0, 102.0)], Mods::default());
        assert_eq!((ends(&v), v["join"].clone(), shown), ([200.0, 100.0, 300.0, 100.0], json!(true), Cursor::PenJoin), "{id}");
        // Back to the path's own other end: it closes.
        let (v, shown) = drag(t.as_mut(), &cx, &[(202.0, 101.0), (250.0, 140.0), (101.0, 102.0)], Mods::default());
        assert_eq!((ends(&v), v["join"].clone(), shown), ([200.0, 100.0, 100.0, 100.0], json!(true), Cursor::PenClose), "{id}");
        // Away from every end it is a line or arc of its own.
        let (v, _) = drag(t.as_mut(), &cx, &[(20.0, 20.0), (60.0, 80.0)], Mods::default());
        assert_eq!((ends(&v), v.get("join")), ([20.0, 20.0, 60.0, 80.0], None), "{id}");
    }
}

/// A click on a path end holds it: the hovering pointer shows the line or arc from it, and the next press
/// and release draw it. Escape and an edit made outside the tool drop the end. Off an end, a click opens the
/// size dialog.
#[test]
fn a_click_on_an_end_holds_it_for_the_next_press() {
    let (d, _) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let none = Mods::default();
    for id in ["lineSegment", "arc"] {
        let mut t = tool(id, true);
        let click = |t: &mut dyn Tool, at| {
            let mut acts = send(t, &cx, PointerKind::Down, at, none);
            acts.extend(send(t, &cx, PointerKind::Up, at, none));
            acts
        };
        assert_eq!(click(t.as_mut(), (201.0, 101.0)), vec![], "{id}");
        assert!(t.busy() && t.claims_key(&cx, ToolKey::Escape) && t.ends_on_escape(&cx), "{id}");
        send(t.as_mut(), &cx, PointerKind::Move, (240.0, 160.0), none);
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { dashed: true, .. })), "{id}: {:?}", t.overlays(&cx));
        let acts = click(t.as_mut(), (240.0, 160.0));
        let (_, v) = drawn(&acts).unwrap();
        assert_eq!((ends(&v), v["join"].clone(), acts.last()), ([200.0, 100.0, 240.0, 160.0], json!(true), Some(&Action::Commit)), "{id}");
        assert!(!t.busy(), "{id}");

        click(t.as_mut(), (201.0, 101.0));
        assert_eq!(t.key(&cx, ToolKey::Escape, none), vec![], "{id}");
        assert!(!t.busy() && t.overlays(&cx).is_empty(), "{id}: Escape");
        click(t.as_mut(), (201.0, 101.0));
        t.history_moved();
        assert!(!t.busy(), "{id}: an edit");
        let acts = click(t.as_mut(), (40.0, 40.0));
        assert!(matches!(&acts[..], [Action::Dialog(tool, _)] if tool == id), "{id}: {acts:?}");
    }
}

/// A line or arc drawn from its center joins only where the pointer ends it, an arc kept square lands on no
/// end, and a closed arc and a line that leaves copies join nothing.
#[test]
fn only_the_ends_drawn_on_a_path_end_join() {
    let (d, _) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let shift = Mods { shift: true, ..Mods::default() };
    for id in ["lineSegment", "arc"] {
        let (v, _) = drag(tool(id, true).as_mut(), &cx, &[(200.0, 100.0), (240.0, 160.0)], alt);
        assert_eq!(v.get("join"), None, "{id}: its center is on the end: {v}");
        let (v, _) = drag(tool(id, true).as_mut(), &cx, &[(250.0, 150.0), (299.0, 101.0)], alt);
        assert_eq!((ends(&v), v["join"].clone()), ([200.0, 200.0, 300.0, 100.0], json!(true)), "{id}");
    }
    let (v, shown) = drag(tool("arc", true).as_mut(), &cx, &[(60.0, 60.0), (199.0, 101.0)], shift);
    assert_eq!((v.get("join"), shown), (None, Cursor::Arc), "{v}");
    let mut closed = tool("arc", true);
    closed.set_option("closed", &json!(true));
    let (v, _) = drag(closed.as_mut(), &cx, &[(200.0, 100.0), (240.0, 160.0)], Mods::default());
    assert_eq!(v.get("join"), None, "{v}");
    let mut t = tool("lineSegment", true);
    let mut acts = vec![];
    for (kind, x, y) in [(PointerKind::Down, 200.0, 100.0), (PointerKind::Drag, 240.0, 160.0)] {
        acts.extend(t.pointer(&cx, &PointerEvent { backquote: true, ..PointerEvent::new(kind, x, y) }));
    }
    let (_, v) = drawn(&acts).unwrap();
    assert_eq!(v.get("join"), None, "{v}");
}

/// Pressing C during a drag updates the landing and the cursor at the current pointer position.
#[test]
fn opening_an_arc_during_a_drag_refreshes_its_landing() {
    let (d, [_, b]) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = tool("arc", true);
    t.set_option("closed", &json!(true));
    let alt = Mods { alt: true, ..Mods::default() };
    let at = (299.0, 101.0);
    send(t.as_mut(), &cx, PointerKind::Down, (250.0, 150.0), alt);
    send(t.as_mut(), &cx, PointerKind::Drag, at, alt);

    for closed in [false, true, false] {
        let actions = t.key(&cx, ToolKey::Letter('c'), Mods::default());
        let (_, v) = drawn(&actions).unwrap();
        assert_eq!(v["closed"], json!(closed));
        let cursor = t.cursor(&cx, at.into(), alt);
        if closed {
            assert_eq!((v.get("joinEnd"), cursor), (None, Cursor::Arc));
        } else {
            assert_eq!(v["joinEnd"], json!({"id": b.0, "end": "start"}));
            assert_eq!((ends(&v), cursor), ([200.0, 200.0, 300.0, 100.0], Cursor::PenJoin));
        }
    }
    assert_eq!(send(t.as_mut(), &cx, PointerKind::Up, at, alt), vec![Action::Commit]);
}

/// Where the end of another path lies on the far end of the path being continued, the line closes the path
/// it continues, as the cursor shows, and names both ends, also when the other path is selected.
#[test]
fn a_line_names_the_ends_it_joins() {
    let (mut d, [a, _]) = two_paths();
    let other = d.alloc_id();
    let layer = d.layers[0].id;
    let line = craft_geom::shapes::line((100.0, 100.0).into(), (100.0, 300.0).into());
    d.insert(Some(layer), 0, Node::path(other, line, Appearance::default_art())).unwrap();
    let p = paint();
    let mut s = Selection::default();
    s.set([other]);
    let cx = plain(&d, &s, &p);
    for id in ["lineSegment", "arc"] {
        let (v, shown) = drag(tool(id, true).as_mut(), &cx, &[(200.0, 100.0), (150.0, 160.0), (100.0, 100.0)], Mods::default());
        let named = |end: &str| json!({"id": a.0, "end": end});
        assert_eq!((v["joinStart"].clone(), v["joinEnd"].clone(), shown), (named("end"), named("start"), Cursor::PenClose), "{id}: {v}");
    }
}

/// The other end of the path being continued closes it only where a clipping mask shows that end.
#[test]
fn a_hidden_end_does_not_close_the_path() {
    let (s, p) = (Selection::default(), paint());
    for (left, closes) in [(50.0, true), (150.0, false)] {
        let mut d = Document::new(500.0, 500.0);
        let id = d.alloc_id();
        let line = craft_geom::shapes::line((100.0, 100.0).into(), (200.0, 100.0).into());
        let art = Node::path(id, line, Appearance::default_art());
        crate::testutil::add_masked_layer(&mut d, craft_geom::Rect::new(left, 50.0, 400.0, 400.0), art);
        let cx = plain(&d, &s, &p);
        let back = [(200.0, 100.0), (180.0, 200.0), (101.0, 101.0)];
        let (v, _) = drag(tool("lineSegment", true).as_mut(), &cx, &back, Mods::default());
        assert_eq!((v["joinStart"]["id"].clone(), v.get("joinEnd").is_some()), (json!(id.0), closes), "a mask from x = {left}: {v}");
        let (v, _) = drag(tool("pencil", true).as_mut(), &cx, &back, Mods::default());
        assert_eq!((v["extend"]["id"].clone(), v["closed"].clone()), (json!(id.0), json!(closes)), "a mask from x = {left}: {v}");
    }
}

/// The Pencil can join at either the pointer or the snapped point, and the cursor agrees with the release.
#[test]
fn pencil_join_checks_both_sides_of_a_grid_snap() {
    for y in [100.0, 108.0] {
        let (mut d, [a, b]) = two_paths();
        d.grid.spacing = 50.0;
        d.grid.subdivisions = 1;
        d.node_mut(a).unwrap().path_data_mut().unwrap().subpaths[0].anchors[1].p.y = y;
        d.node_mut(b).unwrap().path_data_mut().unwrap().subpaths[0].anchors[0].p.y = y;
        let (mut s, p) = (Selection::default(), paint());
        s.set([a, b]);
        let cx = ToolContext { snap_to_grid: true, force_snap_to_grid: true, ..plain(&d, &s, &p) };
        let mut pencil = tool("pencil", true);
        pencil.set_option("editWithin", &json!(0));
        let alt = Mods { alt: true, ..Mods::default() };
        let (v, shown) = drag(pencil.as_mut(), &cx, &[(200.0, 108.0), (300.0, 108.0)], alt);
        assert_eq!(v["extend"]["id"], json!(a.0), "y = {y}: {v}");
        assert_eq!(v["connect"]["id"], json!(b.0), "y = {y}: {v}");
        assert_eq!(shown, Cursor::PencilContinue, "y = {y}");
    }
}

/// The center of a line or arc drawn with Alt stays where it is pressed, also near a path end.
#[test]
fn the_center_does_not_move_onto_a_path_end() {
    let (d, _) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    for id in ["lineSegment", "arc"] {
        let (v, _) = drag(tool(id, true).as_mut(), &cx, &[(202.0, 101.0), (240.0, 160.0)], alt);
        assert_eq!((ends(&v), v.get("join")), ([164.0, 42.0, 240.0, 160.0], None), "{id}");
    }
}

/// The arc shown from a held path end is eased toward its chord when the arc drawn is.
#[test]
fn the_arc_from_a_held_end_is_eased_as_it_is_drawn() {
    let (d, _) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let (from, to) = ((200.0, 100.0), (240.0, 160.0));
    for ease in [false, true] {
        let cx = ToolContext { ease_arc_ends: ease, ..plain(&d, &s, &p) };
        let mut t = tool("arc", true);
        t.set_option("slope", &json!(50.0));
        for (kind, at) in [(PointerKind::Down, from), (PointerKind::Up, from), (PointerKind::Move, to)] {
            send(t.as_mut(), &cx, kind, at, Mods::default());
        }
        let mut want = craft_geom::shapes::arc(from.into(), to.into(), 50.0, false, true);
        if ease {
            crate::draw2::ease_arc_ends(&mut want, 50.0);
        }
        let want = want.to_bezpath();
        let shown = t.overlays(&cx);
        assert!(shown.iter().any(|o| matches!(o, Overlay::Path { path, dashed: true, .. } if *path == want)), "ease {ease}: {shown:?}");
    }
}

/// A line that Shift keeps at a step lands on a path end only where that end is in its direction.
#[test]
fn a_line_kept_at_a_step_lands_only_in_its_direction() {
    let (d, [_, b]) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    for (id, end) in [("lineSegment", "joinEnd"), ("pencil", "extend")] {
        // The end of the second path is at (300, 200).
        let (v, _) = drag(tool(id, true).as_mut(), &cx, &[(400.0, 200.0), (350.0, 201.0), (301.0, 201.0)], shift);
        assert_eq!(v[end], json!({"id": b.0, "end": "end"}), "{id}: {v}");
        let (v, _) = drag(tool(id, true).as_mut(), &cx, &[(400.0, 203.0), (350.0, 203.0), (301.0, 203.0)], shift);
        assert_eq!(v.get(end), None, "{id}: {v}");
    }
}

/// With `join` on, a constrained Pencil stroke stays on its angle even near a selected path end.
#[test]
fn a_constrained_pencil_stroke_rejects_off_angle_fallback_ends() {
    let (mut d, [a, b]) = two_paths();
    for id in [a, b] {
        d.node_mut(id).unwrap().path_data_mut().unwrap().subpaths[0].anchors[0].p.y = 103.0;
    }
    let p = paint();
    let mut s = Selection::default();
    s.set([a, b]);
    let cx = plain(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    for (x, closes, joins, cursor) in [(100.0, true, false, Cursor::PencilClose), (300.0, false, true, Cursor::PencilContinue)] {
        for join in [true, false] {
            let mut pencil = tool("pencil", join);
            pencil.set_option("closeWithin", &json!(6));
            pencil.set_option("editWithin", &json!(6));
            let (v, shown) = drag(pencil.as_mut(), &cx, &[(200.0, 100.0), (x, 100.0)], shift);
            assert_eq!(v["extend"]["id"], json!(a.0), "{v}");
            assert_eq!(v["closed"], json!(!join && closes), "{v}");
            assert_eq!(v.get("connect").is_some(), !join && joins, "{v}");
            assert_eq!(shown, if join { Cursor::Pencil } else { cursor }, "{v}");
            if join {
                let points = v["points"].as_array().unwrap();
                assert!(points.len() >= 2, "{v}");
                assert!(points.iter().all(|p| (p[1].as_f64().unwrap() - 100.0).abs() < 1e-6), "{v}");
            }
        }
    }
}

/// The Pencil leaves selected clipping paths and their compound members in place, with `join` on and off.
#[test]
fn a_pencil_stroke_does_not_connect_to_a_selected_mask() {
    for compound in [false, true] {
        let (mut d, [a, b]) = two_paths();
        let layer = d.layers[0].id;
        let member = d.remove(b).unwrap();
        let mut mask = if compound {
            Node::new(d.alloc_id(), NodeKind::Compound { children: vec![member], rule: Default::default() })
        } else {
            member.as_ref().clone()
        };
        mask.set_clipping_path(true);
        let mut group = Node::group(d.alloc_id(), vec![mask.into()]);
        group.set_clips(true);
        d.insert(Some(layer), 0, group).unwrap();
        let (mut s, p) = (Selection::default(), paint());
        s.set([a, b]);
        let cx = plain(&d, &s, &p);

        for join in [true, false] {
            let (v, cursor) = drag(tool("pencil", join).as_mut(), &cx, &[(200.0, 100.0), (250.0, 130.0), (300.0, 100.0)], Mods::default());
            assert_eq!(v["extend"]["id"], json!(a.0));
            assert_eq!(v.get("connect"), None, "compound {compound}, join {join}: {v}");
            assert_eq!(cursor, Cursor::Pencil, "compound {compound}, join {join}");
        }
    }
}

/// With `join` on, a Pencil or Paintbrush stroke continues a path that is not selected, connects it to
/// another, and closes it at its other end, each with its cursor.
#[test]
fn a_stroke_continues_joins_and_closes_paths_that_are_not_selected() {
    let (d, [a, b]) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let from_a = json!({"id": a.0, "end": "end"});
    for (id, [continues, joins, closes]) in [
        ("pencil", [Cursor::PencilContinue, Cursor::PencilContinue, Cursor::PencilClose]),
        ("paintbrush", [Cursor::PenContinue, Cursor::PenJoin, Cursor::PaintbrushClose]),
    ] {
        let mut t = tool(id, true);
        // Neither distance is needed for `join`.
        t.set_option("closeWithin", &json!(0.0));
        t.set_option("editWithin", &json!(0.0));
        assert_eq!(t.cursor(&cx, (201.0, 101.0).into(), Mods::default()), continues, "{id}");
        let (v, _) = drag(t.as_mut(), &cx, &[(201.0, 101.0), (240.0, 150.0), (240.0, 220.0)], Mods::default());
        assert_eq!((v["extend"].clone(), v.get("connect"), v["closed"].clone()), (from_a.clone(), None, json!(false)), "{id}");
        let (v, shown) = drag(t.as_mut(), &cx, &[(201.0, 101.0), (250.0, 150.0), (298.0, 101.0)], Mods::default());
        assert_eq!(
            (v["extend"].clone(), v["connect"].clone(), v["closed"].clone(), shown),
            (from_a.clone(), json!({"id": b.0, "end": "start"}), json!(false), joins),
            "{id}"
        );
        let (v, shown) = drag(t.as_mut(), &cx, &[(201.0, 101.0), (150.0, 200.0), (101.0, 102.0)], Mods::default());
        assert_eq!((v["extend"].clone(), v["closed"].clone(), shown), (from_a.clone(), json!(true), closes), "{id}");
    }
}

/// A stroke that starts away from any path and ends on a path's end is added to that path from there: its
/// points go in reverse, with their pressure in the Paintbrush, which is the one of the two that keeps it.
#[test]
fn a_stroke_that_only_ends_on_a_path_goes_to_it_in_reverse() {
    let (d, [_, b]) = two_paths();
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    for (id, pressures) in [("pencil", (None, None)), ("paintbrush", (Some(800), Some(200)))] {
        let mut t = tool(id, true);
        let mut acts = vec![];
        for (kind, x, y, pressure) in [
            (PointerKind::Down, 400.0, 300.0, 0.2),
            (PointerKind::Drag, 350.0, 250.0, 0.5),
            (PointerKind::Drag, 301.0, 202.0, 0.8),
            (PointerKind::Up, 301.0, 202.0, 0.8),
        ] {
            acts.extend(t.pointer(&cx, &PointerEvent { pressure, ..PointerEvent::new(kind, x, y) }));
        }
        let (c, v) = drawn(&acts).unwrap();
        assert_eq!((c.as_str(), v["extend"].clone()), ("path.freehand", json!({"id": b.0, "end": "end"})), "{id}");
        let points = v["points"].as_array().unwrap();
        let xy = |i: usize| [points[i][0].as_f64().unwrap(), points[i][1].as_f64().unwrap()];
        assert_eq!((xy(0), xy(points.len() - 1)), ([300.0, 200.0], [400.0, 300.0]), "{id}: {v}");
        let thousandths = |i: usize| points[i].get(2).and_then(Value::as_f64).map(|p| (p * 1000.0).round() as i32);
        assert_eq!((thousandths(0), thousandths(points.len() - 1)), pressures, "{id}: the pressure stays with its points: {v}");
    }
}

/// A Paintbrush stroke continues a path with `path.freehand`, which leaves the path's stroke as it is; one
/// away from any path is still painted with the current brush.
#[test]
fn the_paintbrush_does_not_brush_a_path_it_continues() {
    let (mut d, _) = two_paths();
    d.unknown.insert("currentBrush".into(), json!("Charcoal"));
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = tool("paintbrush", true);
    for (from, want) in [((201.0, 101.0), "path.freehand"), ((20.0, 20.0), "brush.freehand")] {
        send(t.as_mut(), &cx, PointerKind::Down, from, Mods::default());
        let mut acts = send(t.as_mut(), &cx, PointerKind::Drag, (240.0, 220.0), Mods::default());
        acts.extend(send(t.as_mut(), &cx, PointerKind::Up, (240.0, 220.0), Mods::default()));
        let sent: Vec<&str> = acts
            .iter()
            .filter_map(|a| match a {
                Action::Preview(c, _) | Action::Exec(c, _) => Some(c.as_str()),
                _ => None,
            })
            .collect();
        assert!(!sent.is_empty() && sent.iter().all(|c| *c == want), "from {from:?}: {sent:?}");
    }
}

/// No tool continues a locked or hidden path or a guide.
#[test]
fn locked_and_hidden_paths_and_guides_are_left_alone() {
    let (s, p) = (Selection::default(), paint());
    type Change = fn(&mut Node);
    let changes: [(&str, Change); _] = [
        ("locked", |n| n.locked = true),
        ("hidden", |n| n.visible = false),
        ("a guide", |n| {
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = true;
            }
        }),
    ];
    for (what, change) in changes {
        let (mut d, [a, _]) = two_paths();
        change(d.node_mut(a).unwrap());
        let cx = plain(&d, &s, &p);
        for id in TOOLS {
            let (v, _) = drag(tool(id, true).as_mut(), &cx, &[(200.0, 100.0), (240.0, 150.0), (240.0, 220.0)], Mods::default());
            assert_eq!((v.get("join"), v.get("extend")), (None, None), "{id}, {what}: {v}");
        }
    }
}

/// A path in a blend key that is drawn turned is not continued, joined or redrawn, also where the turn
/// leaves its end in place and while it is selected: what the tool adds would be drawn turned too.
#[test]
fn a_path_in_a_turned_key_is_left_alone() {
    let mut d = Document::new(500.0, 500.0);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 60.0, 140.0, 140.0));
    let square = Node::path(d.alloc_id(), square, Appearance::default_art());
    let line = d.alloc_id();
    let art = Node::path(line, craft_geom::shapes::line((100.0, 100.0).into(), (130.0, 100.0).into()), Appearance::default_art());
    let key = Node::group(d.alloc_id(), vec![square.into(), art.into()]);
    crate::testutil::add_turned_blend_key(&mut d, key);
    let p = paint();
    let mut picked = Selection::default();
    picked.set([line]);
    for s in [Selection::default(), picked.clone()] {
        let cx = plain(&d, &s, &p);
        for id in TOOLS {
            for path in [[(100.0, 100.0), (240.0, 150.0), (240.0, 220.0)], [(240.0, 220.0), (240.0, 150.0), (100.0, 100.0)]] {
                let (v, _) = drag(tool(id, true).as_mut(), &cx, &path, Mods::default());
                assert_eq!((v.get("join"), v.get("extend"), v.get("connect")), (None, None, None), "{id}: {v}");
            }
        }
    }
    let cx = plain(&d, &picked, &p);
    for id in ["pencil", "paintbrush"] {
        let mut t = tool(id, false);
        t.set_option("editWithin", &json!(6));
        let (v, _) = drag(t.as_mut(), &cx, &[(100.0, 100.0), (240.0, 150.0), (240.0, 220.0)], Mods::default());
        assert_eq!(v.get("extend"), None, "{id}: {v}");
        let (v, _) = drag(t.as_mut(), &cx, &[(115.0, 100.0), (120.0, 108.0), (126.0, 101.0)], Mods::default());
        assert_eq!(v.get("redraw"), None, "{id}: {v}");
    }
    // A plain selected path is redrawn from there.
    let (d, [a, _]) = two_paths();
    picked.set([a]);
    let mut t = tool("pencil", false);
    t.set_option("editWithin", &json!(6));
    let (v, _) = drag(t.as_mut(), &plain(&d, &picked, &p), &[(130.0, 100.0), (140.0, 108.0), (160.0, 101.0)], Mods::default());
    assert_eq!(v["redraw"]["id"], json!(a.0), "{v}");
}

/// The end of a path in a turned key does not hide the end of another path at the same place, below it.
#[test]
fn an_end_below_one_in_a_turned_key_is_taken() {
    let (mut d, [a, _]) = two_paths();
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 60.0, 140.0, 140.0));
    let square = Node::path(d.alloc_id(), square, Appearance::default());
    let line = d.alloc_id();
    let art = Node::path(line, craft_geom::shapes::line((100.0, 100.0).into(), (130.0, 100.0).into()), Appearance::default_art());
    let key = Node::group(d.alloc_id(), vec![square.into(), art.into()]);
    crate::testutil::add_turned_blend_key(&mut d, key);
    let p = paint();
    let mut picked = Selection::default();
    picked.set([line]);
    let end = json!({"id": a.0, "end": "start"});
    for s in [Selection::default(), picked] {
        let cx = plain(&d, &s, &p);
        let (v, _) = drag(tool("lineSegment", true).as_mut(), &cx, &[(100.0, 100.0), (60.0, 300.0), (50.0, 400.0)], Mods::default());
        assert_eq!(v["joinStart"], end, "{v}");
        let (v, _) = drag(tool("pencil", true).as_mut(), &cx, &[(100.0, 100.0), (60.0, 300.0), (50.0, 400.0)], Mods::default());
        assert_eq!(v["extend"], end, "{v}");
        // From the other path's lower end.
        let (v, _) = drag(tool("lineSegment", true).as_mut(), &cx, &[(300.0, 200.0), (200.0, 180.0), (100.0, 100.0)], Mods::default());
        assert_eq!(v["joinEnd"], end, "{v}");
        // Object Highlighting names the path that the press continues.
        let cx = crate::testutil::cx(&d, &s, &p);
        for id in ["lineSegment", "arc"] {
            let mut t = tool(id, true);
            send(t.as_mut(), &cx, PointerKind::Move, (100.0, 100.0), Mods::default());
            assert_eq!(t.hover_object(&cx, (100.0, 100.0).into(), Mods::default()).map(|h| h.id), Some(a), "{id}");
        }
    }
}

/// The path a press continues is outlined also where the pointer snaps to nothing, and by an end within
/// reach of an artboard's center that the press snaps to. With Alt or the option off, and during a press,
/// nothing is.
#[test]
fn an_open_end_in_reach_is_outlined_without_a_snapped_object() {
    let (mut d, [a, _]) = two_paths();
    let (layer, by_center) = (d.layers[0].id, d.alloc_id());
    let line = craft_geom::shapes::line((254.0, 250.0).into(), (354.0, 250.0).into());
    d.insert(Some(layer), 0, Node::path(by_center, line, Appearance::default_art())).unwrap();
    let p = paint();
    let mut s = Selection::default();
    s.set([a, by_center]);
    let near = crate::testutil::cx(&d, &s, &p);
    let near = ToolContext { snapping_tolerance: 1.0, ..near };
    let far = ToolContext { snapping_tolerance: 4.0, ..near };
    let alt = Mods { alt: true, ..Mods::default() };
    for id in ["lineSegment", "arc"] {
        for (cx, at, join, m, want) in [
            (&near, (96.0, 98.0), true, Mods::default(), Some(a)),
            (&near, (96.0, 98.0), false, Mods::default(), None),
            (&near, (96.0, 98.0), true, alt, None),
            (&far, (247.0, 250.0), true, Mods::default(), Some(by_center)),
            (&near, (247.0, 250.0), true, Mods::default(), None),
        ] {
            let mut t = tool(id, join);
            send(t.as_mut(), cx, PointerKind::Move, at, m);
            assert_eq!(t.hover_object(cx, at.into(), m).map(|h| h.id), want, "{id} at {at:?}, join {join}, {m:?}");
            send(t.as_mut(), cx, PointerKind::Down, at, m);
            assert!(t.hover_object(cx, at.into(), m).is_none(), "{id} pressed at {at:?}");
        }
    }
}

/// `join` turned off while a stroke is drawn leaves the stroke on the subpath it continues.
#[test]
fn turning_the_option_off_during_a_stroke_keeps_its_subpath() {
    let (mut d, [a, b]) = two_paths();
    let second = d.node(b).unwrap().path_data().unwrap().subpaths[0].clone();
    d.remove(b).unwrap();
    d.node_mut(a).unwrap().path_data_mut().unwrap().subpaths.push(second);
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    for id in ["pencil", "paintbrush"] {
        let mut t = tool(id, true);
        send(t.as_mut(), &cx, PointerKind::Down, (200.0, 100.0), Mods::default());
        send(t.as_mut(), &cx, PointerKind::Drag, (240.0, 250.0), Mods::default());
        t.set_option(super::OPTION, &json!(false));
        let mut acts = send(t.as_mut(), &cx, PointerKind::Drag, (200.0, 300.0), Mods::default());
        acts.extend(send(t.as_mut(), &cx, PointerKind::Up, (200.0, 300.0), Mods::default()));
        let (_, v) = drawn(&acts).expect("a stroke");
        assert_eq!(v["extend"], json!({"id": a.0, "end": "end", "subpath": 0}), "{id}: {v}");
    }
}

/// An end at the pointer that the tool cannot take, here one off the line's direction and one of the path
/// already drawn on, does not hide the end at the place the grid gives.
#[test]
fn an_end_at_the_snapped_place_is_taken_when_the_one_at_the_pointer_is_not() {
    let p = paint();
    let set_ends = |d: &mut Document, id: NodeId, ends: [(f64, f64); 2]| {
        let line = craft_geom::shapes::line(ends[0].into(), ends[1].into());
        *d.node_mut(id).unwrap().path_data_mut().unwrap() = line;
    };
    let (mut d, [a, b]) = two_paths();
    (d.grid.spacing, d.grid.subdivisions) = (100.0, 1);
    set_ends(&mut d, a, [(100.0, 0.0), (40.0, 50.0)]);
    set_ends(&mut d, b, [(100.0, 4.0), (100.0, 200.0)]);
    let s = Selection::default();
    let cx = ToolContext { snap_to_grid: true, force_snap_to_grid: true, ..plain(&d, &s, &p) };
    let shift = Mods { shift: true, ..Mods::default() };
    let (v, _) = drag(tool("lineSegment", true).as_mut(), &cx, &[(400.0, 0.0), (200.0, 2.0), (100.0, 4.0)], shift);
    assert_eq!((ends(&v), v["joinEnd"].clone()), ([400.0, 0.0, 100.0, 0.0], json!({"id": a.0, "end": "start"})), "{v}");

    let (mut d, [a, b]) = two_paths();
    (d.grid.spacing, d.grid.subdivisions) = (50.0, 1);
    let other = craft_geom::shapes::line((300.0, 108.0).into(), (420.0, 230.0).into()).subpaths[0].clone();
    d.node_mut(a).unwrap().path_data_mut().unwrap().subpaths.push(other);
    let cx = ToolContext { snap_to_grid: true, force_snap_to_grid: true, ..plain(&d, &s, &p) };
    let alt = Mods { alt: true, ..Mods::default() };
    let (v, _) = drag(tool("pencil", true).as_mut(), &cx, &[(200.0, 108.0), (300.0, 108.0)], alt);
    assert_eq!((v["extend"]["id"].clone(), v["connect"]["id"].clone()), (json!(a.0), json!(b.0)), "{v}");
}

/// An end of a subpath that is not the path's last open one is named with its index.
#[test]
fn an_end_of_an_earlier_subpath_is_named_with_its_index() {
    let (mut d, [a, b]) = two_paths();
    let second = d.node(b).unwrap().path_data().unwrap().subpaths[0].clone();
    d.remove(b).unwrap();
    d.node_mut(a).unwrap().path_data_mut().unwrap().subpaths.push(second);
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    for (from, want) in [((200.0, 100.0), json!({"id": a.0, "end": "end", "subpath": 0})), ((300.0, 200.0), json!({"id": a.0, "end": "end"}))] {
        let (v, _) = drag(tool("pencil", true).as_mut(), &cx, &[from, (240.0, 250.0), (200.0, 300.0)], Mods::default());
        assert_eq!(v["extend"], want, "{v}");
    }
}
