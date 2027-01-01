//! A blend's spine and keys on the canvas (M8.19): spine points moved, added and deleted (the
//! straight spine becomes a path on the first edit), keys picked and edited live, Release keeping
//! the spine as a path.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::live::BlendSpec;
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn spec(s: &Session, id: NodeId) -> BlendSpec {
    match node(s, id).kind {
        NodeKind::Blend { spec, .. } => *spec,
        _ => panic!("not a blend"),
    }
}

fn center(n: &Node) -> Point {
    n.geometric_bounds().unwrap().center()
}

/// Two 10 pt squares centred on (5, 5) and (105, 5), blended with one step.
fn blend(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
    let b = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 10, "height": 10})).unwrap());
    (a, b, make_blend(s, a, b))
}

fn make_blend(s: &mut Session, a: NodeId, b: NodeId) -> NodeId {
    id_of(&s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "steps": 1})).unwrap())
}

fn steps(s: &Session, g: NodeId) -> Vec<Node> {
    vectorcraft_doc::live::expand_live(&node(s, g))
}

#[test]
fn a_spine_point_added_and_moved_bends_the_blend() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    assert!(spec(&s, g).spine.is_none(), "straight until edited");
    let r = s.execute("object.blend.spine.addAnchor", &json!({"x": 55, "y": 8})).unwrap();
    assert_eq!(r["anchor"], json!(1));
    let sp = spec(&s, g);
    assert_eq!(sp.key_anchors, vec![0, 2], "the keys keep their points");
    assert!(sp.spine.unwrap().subpaths[0].anchors[1].p.distance(Point::new(55.0, 5.0)) < 1e-9, "on the spine, nearest the click");
    s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 1, "x": 55, "y": 105})).unwrap();
    let st = steps(&s, g);
    assert!(center(&st[1]).distance(Point::new(55.0, 105.0)) < 1e-6, "the step follows the spine: {:?}", center(&st[1]));
    assert_eq!(center(&st[0]), Point::new(5.0, 5.0), "the keys stay put");
    // One undo step each.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(center(&steps(&s, g)[1]).distance(Point::new(55.0, 5.0)) < 1e-6);
}

/// #5285: `with` moves other spine points by as much as the one dragged, and the key objects on
/// them along, in one undo step; it can't go with a handle or name a point the spine lacks.
#[test]
fn spine_points_move_together() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"x": 55, "y": 5})).unwrap();
    let before = spec(&s, g);
    assert!(s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 1, "x": 55, "y": 45, "with": [9]})).is_err());
    assert!(s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 1, "x": 55, "y": 45, "with": [2], "handle": "in"})).is_err());
    assert!(s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 1, "x": 55, "y": 45, "with": [], "handle": "in"})).is_err());
    assert!(s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 1, "x": 55, "y": 45, "with": "2"})).is_err());
    assert_eq!(spec(&s, g), before, "refused requests change nothing");
    s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 1, "x": 55, "y": 45, "with": [2, 1]})).unwrap();
    let sp = spec(&s, g).spine.unwrap();
    let pts: Vec<Point> = sp.subpaths[0].anchors.iter().map(|x| x.p).collect();
    let want = [Point::new(5.0, 5.0), Point::new(55.0, 45.0), Point::new(105.0, 45.0)];
    assert!(pts.len() == 3 && pts.iter().zip(want).all(|(p, w)| p.distance(w) < 1e-9), "{pts:?}");
    let keys = match node(&s, g).kind {
        NodeKind::Blend { children, .. } => children,
        _ => panic!("not a blend"),
    };
    let at = |id: NodeId| keys.iter().find(|k| k.id == id).map(|k| center(k)).unwrap();
    assert!(at(b).distance(Point::new(105.0, 45.0)) < 1e-9, "the key on the point went along: {:?}", at(b));
    assert!(at(a).distance(Point::new(5.0, 5.0)) < 1e-9, "the other stayed: {:?}", at(a));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, g), before, "one undo step");
}

/// A Direct Selection drag of a straight segment of a spine from Replace Spine moves the segment as a
/// whole, with the key object spread along it, in one undo step.
#[test]
fn a_dragged_straight_spine_segment_takes_the_key_on_it_along() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut s = session();
    let keys = [0, 100, 200].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
    let line = id_of(&s.execute("path.create", &json!({"d": "M0 0 L150 0 L200 0"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, line.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let before = spec(&s, g);
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    // Between the middle key and the step before it. A drag back to where it began changes nothing.
    let depth = s.doc().unwrap().history.undo.len();
    for (kind, y) in [(PointerKind::Down, 0.0), (PointerKind::Drag, 30.0), (PointerKind::Drag, 0.0), (PointerKind::Up, 0.0)] {
        s.pointer(&PointerEvent::new(kind, 75.0, y), view).unwrap();
    }
    assert_eq!((spec(&s, g), s.doc().unwrap().history.undo.len()), (before.clone(), depth));
    let unknown = json!({"id": g.0, "anchor": 0, "x": 0, "y": 0, "with": [9]});
    assert!(s.execute("object.blend.spine.moveAnchor", &unknown).is_err(), "a point the spine lacks is refused in place too");
    for (kind, y) in [(PointerKind::Down, 0.0), (PointerKind::Drag, 30.0), (PointerKind::Up, 30.0)] {
        s.pointer(&PointerEvent::new(kind, 75.0, y), view).unwrap();
    }
    let after = spec(&s, g);
    assert_eq!(after.key_anchors, vec![0, 1, 3]);
    let points: Vec<Point> = after.spine.unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
    let want = [(0.0, 30.0), (100.0, 30.0), (150.0, 30.0), (200.0, 0.0)].map(Point::from);
    assert!(points.len() == 4 && points.iter().zip(want).all(|(p, w)| p.distance(w) < 0.01), "{points:?}");
    let middle = center(&steps(&s, g)[2]);
    assert!(middle.distance(Point::new(100.0, 30.0)) < 0.01, "the key on the segment went along: {middle:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, g), before, "one undo step");
}

/// Arrow keys move the picked points of a spine from Replace Spine with the key object between them,
/// one undo step per press. The first press gives the key a point of its own, and the next press
/// still moves the same points.
#[test]
fn arrow_keys_nudge_picked_spine_points_and_the_key_between_them() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

    let mut s = session();
    let keys = [0, 100, 200].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
    let line = id_of(&s.execute("path.create", &json!({"d": "M0 0 L150 0 L200 0"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, line.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let before = spec(&s, g);
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    for (x, shift) in [(0.0, false), (150.0, true)] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, x, 0.0).with_mods(Mods { shift, ..Mods::default() }), view).unwrap();
        }
    }
    let depth = s.doc().unwrap().history.undo.len();
    let step = s.prefs.keyboard_increment;
    for presses in 1..=2u8 {
        assert!(s.tool_claims_key(ToolKey::Down, view), "press {presses}");
        s.tool_key(ToolKey::Down, Mods::default(), view).unwrap();
        let y = step * f64::from(presses);
        let after = spec(&s, g);
        assert_eq!(after.key_anchors, vec![0, 1, 3]);
        let points: Vec<Point> = after.spine.unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
        let want = [(0.0, y), (100.0, y), (150.0, y), (200.0, 0.0)].map(Point::from);
        assert!(points.len() == 4 && points.iter().zip(want).all(|(p, w)| p.distance(w) < 0.01), "press {presses}: {points:?}");
        let middle = center(&steps(&s, g)[2]);
        assert!(middle.distance(Point::new(100.0, y)) < 0.01, "the key between them went along: {middle:?}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 2, "one undo step per press");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, g), before);
}

/// A point picked on a blend's spine is let go once a command that adds a spine point commits, and stays let go
/// when another command brings the number of points back. A canceled preview keeps it picked.
#[test]
fn a_picked_spine_point_is_let_go_when_another_edit_adds_one() {
    use vectorcraft_tools::{PointerEvent, PointerKind, ToolKey};

    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 55.0, 5.0), view).unwrap();
    }
    assert!(s.tool_claims_key(ToolKey::Down, view));
    for commit in [false, true] {
        s.begin_interaction("Add Spine Point").unwrap();
        s.preview("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 30, "y": 5})).unwrap();
        if commit { s.commit_interaction() } else { s.cancel_interaction() }.unwrap();
        assert_eq!(s.tool_claims_key(ToolKey::Down, view), !commit);
    }
    s.execute("object.blend.spine.removeAnchor", &json!({"id": g.0, "anchor": 2})).unwrap();
    assert_eq!(spec(&s, g).spine.unwrap().subpaths[0].anchors.len(), 3);
    assert!(!s.tool_claims_key(ToolKey::Down, view), "the picked point is gone, and another has its number");
}

/// The same while a Shift marquee, which keeps the picked points, is drawn.
#[test]
fn a_picked_spine_point_is_let_go_when_an_edit_adds_one_during_a_shift_marquee() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 55.0, 5.0), view).unwrap();
    }
    let shift = Mods { shift: true, ..Mods::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 300.0).with_mods(shift), view).unwrap();
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 30, "y": 5})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 300.0).with_mods(shift), view).unwrap();
    s.execute("object.blend.spine.removeAnchor", &json!({"id": g.0, "anchor": 2})).unwrap();
    assert_eq!(spec(&s, g).spine.unwrap().subpaths[0].anchors.len(), 3);
    assert!(!s.tool_claims_key(ToolKey::Down, view), "the picked point is gone, and another has its number");
}

/// The points of blend `g`'s spine where the canvas draws them.
fn drawn_points(s: &Session, g: NodeId) -> Vec<Point> {
    let NodeKind::Blend { children, spec } = node(s, g).kind else { panic!("not a blend") };
    let (path, _) = vectorcraft_doc::live::blend_spine(&children, &spec).unwrap();
    path.subpaths[0].anchors.iter().map(|a| a.p).collect()
}

/// Click at `at` with the active tool.
fn click(s: &mut Session, at: Point) {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, at.x, at.y), ViewInfo::default()).unwrap();
    }
}

/// The `document.patch` that draws blend `g`'s spine from its other end, with the key objects where they are. It
/// replaces the blend, or `group`, which holds it.
fn reverse_spine_patch(s: &mut Session, g: NodeId, group: Option<NodeId>) -> Value {
    let mut blend = node(s, g);
    let NodeKind::Blend { spec, .. } = &mut blend.kind else { panic!("not a blend") };
    spec.spine.as_mut().unwrap().reverse();
    let last = spec.spine.as_ref().unwrap().subpaths[0].anchors.len() as u32 - 1;
    spec.key_anchors.iter_mut().for_each(|a| *a = last - *a);
    let replacement = if let Some(group) = group {
        let mut group = node(s, group);
        let child = group.children_mut().unwrap().iter_mut().find(|child| child.id == g).unwrap();
        *child = Arc::new(blend);
        group
    } else {
        blend
    };
    let base = s.execute("document.inspect", &json!({})).unwrap();
    json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [replacement]})
}

/// A selected blend whose spine has a point at (55, 5) and a curved second segment, with `tool` chosen.
fn curved_blend(s: &mut Session, tool: &str) -> NodeId {
    let (_, _, g) = blend(s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 1, "t": 0.5, "dx": 0, "dy": 40})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.select_tool(tool, ViewInfo::default()).unwrap();
    g
}

/// The middle of the second segment of blend `g`'s spine.
fn on_second_segment(s: &Session, g: NodeId) -> Point {
    use craft_geom::ParamCurve;
    spec(s, g).spine.unwrap().subpaths[0].segment(1).eval(0.5)
}

/// Send one pointer event at `y` points below `at`.
fn point_below(s: &mut Session, kind: vectorcraft_tools::PointerKind, at: Point, y: f64) {
    s.pointer(&vectorcraft_tools::PointerEvent::new(kind, at.x, at.y + y), ViewInfo::default()).unwrap();
}

/// A command that adds a spine point before the segment, point or handle held by the pointer ends the press or the
/// drag. The rest of the gesture edits nothing, with Real-time Drawing on or off.
#[test]
fn a_command_that_renumbers_the_spine_ends_the_press_or_drag_on_it() {
    use vectorcraft_tools::{PointerKind, ToolKey};

    // The tool, what it holds and whether the drag has begun when the command runs.
    let cases = [
        ("directSelection", "segment", false),
        ("directSelection", "segment", true),
        ("directSelection", "point", true),
        ("directSelection", "handle", false),
        ("directSelection", "handle", true),
        ("anchorPoint", "segment", true),
        ("anchorPoint", "segment", false),
        ("anchorPoint", "point", false),
        ("anchorPoint", "handle", false),
    ];
    for (tool, held, dragged) in cases {
        for real_time in [true, false] {
            let what = format!("{tool}, {held}, dragged {dragged}, real time {real_time}");
            let mut s = session();
            s.prefs.real_time_drawing = real_time;
            let g = curved_blend(&mut s, tool);
            let before = spec(&s, g);
            let point = before.spine.as_ref().unwrap().subpaths[0].anchors[1];
            let at = match held {
                "segment" => on_second_segment(&s, g),
                "point" => point.p,
                _ => {
                    // Anchor Point shows the handles of a selected blend's spine without a click.
                    if tool == "directSelection" {
                        click(&mut s, point.p);
                    }
                    point.h_out
                }
            };
            let depth = s.doc().unwrap().history.undo.len();
            point_below(&mut s, PointerKind::Down, at, 0.0);
            if dragged {
                point_below(&mut s, PointerKind::Drag, at, 10.0);
                assert!(s.doc().unwrap().interaction.is_some(), "{what}: the drag is under way");
            }
            s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 30, "y": 5})).unwrap();
            assert!(s.doc().unwrap().interaction.is_none(), "{what}: the command ends the drag");
            let after = spec(&s, g);
            assert_eq!(after.spine.as_ref().unwrap().subpaths[0].anchors.len(), 4, "{what}");

            point_below(&mut s, PointerKind::Drag, at, 20.0);
            point_below(&mut s, PointerKind::Up, at, 20.0);
            assert_eq!(spec(&s, g), after, "{what}: the rest of the gesture edits nothing");
            assert!(!s.tool_claims_key(ToolKey::Down, ViewInfo::default()), "{what}: no point stays picked");
            assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1, "{what}: the command is the one step");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(spec(&s, g), before, "{what}: the drag left nothing");
        }
    }
}

/// A `document.patch` applies beneath an open drag. One that draws the spine from its other end ends a drag that has
/// changed nothing yet, and the patch stays: a pressed handle, or a drag with Real-time Drawing off.
#[test]
fn a_patch_that_renumbers_the_spine_beneath_a_drag_ends_it() {
    use vectorcraft_tools::{PointerKind, ToolKey};

    for (tool, handle) in [("directSelection", true), ("directSelection", false), ("anchorPoint", false)] {
        let what = format!("{tool}, a handle: {handle}");
        let mut s = session();
        s.prefs.real_time_drawing = false;
        let g = curved_blend(&mut s, tool);
        let mut at = on_second_segment(&s, g);
        if handle {
            let point = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
            click(&mut s, point.p);
            at = point.h_out;
        }
        point_below(&mut s, PointerKind::Down, at, 0.0);
        if !handle {
            point_below(&mut s, PointerKind::Drag, at, 10.0);
        }
        assert!(s.doc().unwrap().interaction.is_some(), "{what}: the drag is under way");
        let mut reversed = drawn_points(&s, g);
        reversed.reverse();
        let patch = reverse_spine_patch(&mut s, g, None);
        s.execute("document.patch", &patch).unwrap();
        let after = spec(&s, g);
        assert_eq!(drawn_points(&s, g), reversed, "{what}");
        assert!(s.doc().unwrap().interaction.is_none(), "{what}: the patch ends the drag");

        point_below(&mut s, PointerKind::Drag, at, 20.0);
        point_below(&mut s, PointerKind::Up, at, 20.0);
        assert_eq!(spec(&s, g), after, "{what}: the rest of the gesture edits nothing");
        assert!(!s.tool_claims_key(ToolKey::Down, ViewInfo::default()), "{what}: no point stays picked");
    }
}

/// A press on a spine handle joins the interaction of a panel that previews an edit of another object. A patch, or a
/// command under a panel field's preview, that numbers the spine's points anew ends the press alone: the rest of the
/// gesture edits nothing, and the panel's preview stays open until the panel keeps it.
#[test]
fn a_spine_press_ended_in_a_panels_interaction_leaves_the_panels_preview() {
    use vectorcraft_tools::{Mods, PointerKind, ToolKey};

    for (field, end) in
        [(false, "release"), (false, "escape"), (false, "dropped press"), (true, "release"), (true, "escape"), (true, "dropped press")]
    {
        let what = format!("a panel field: {field}, {end}");
        let mut s = session();
        let g = curved_blend(&mut s, "directSelection");
        let other = id_of(&s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap());
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        let point = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
        click(&mut s, point.p);
        s.begin_interaction("Panel").unwrap();
        if field {
            let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
            (it.dialog, it.field_preview) = (true, true);
        }
        s.preview("path.moveAnchor", &json!({"id": other.0, "subpath": 0, "anchor": 0, "x": 280, "y": 280})).unwrap();
        let opened = s.doc().unwrap().interaction.as_ref().unwrap().id;
        let shown = node(&s, other);

        point_below(&mut s, PointerKind::Down, point.h_out, 0.0);
        if field {
            s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 30, "y": 5})).unwrap();
        } else {
            let patch = reverse_spine_patch(&mut s, g, None);
            s.execute("document.patch", &patch).unwrap();
        }
        let after = spec(&s, g);
        match end {
            "escape" => drop(s.tool_key(ToolKey::Escape, Mods::default(), ViewInfo::default()).unwrap()),
            "dropped press" => s.drop_tool_press(ViewInfo::default()).unwrap(),
            _ => point_below(&mut s, PointerKind::Drag, point.h_out, 20.0),
        }
        point_below(&mut s, PointerKind::Up, point.h_out, 20.0);

        let open = s.doc().unwrap().interaction.as_ref().map(|it| it.id);
        assert_eq!(open, Some(opened), "{what}: the panel's interaction stays open");
        assert_eq!(node(&s, other), shown, "{what}: its preview stays on show");
        s.commit_interaction().unwrap();
        assert_eq!(node(&s, other), shown, "{what}: the panel keeps its edit");
        assert_eq!(spec(&s, g), after, "{what}: the gesture edits nothing");
    }
}

/// With Real-time Drawing off, the queued preview of a spine drag has taken the place of the panel's preview in the
/// interaction it joined. A patch that numbers the spine's points anew cancels that interaction, so nothing
/// commits the queued edit under the old number.
#[test]
fn a_patch_cancels_a_joined_interaction_that_holds_the_spine_drags_own_preview() {
    use vectorcraft_tools::PointerKind;

    let mut s = session();
    s.prefs.real_time_drawing = false;
    let g = curved_blend(&mut s, "directSelection");
    let point = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
    click(&mut s, point.p);
    s.begin_interaction("Panel").unwrap();
    point_below(&mut s, PointerKind::Down, point.h_out, 0.0);
    point_below(&mut s, PointerKind::Drag, point.h_out, 20.0);
    assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.preview.is_some()), "the drag's edit is queued");
    let patch = reverse_spine_patch(&mut s, g, None);
    s.execute("document.patch", &patch).unwrap();
    assert!(s.doc().unwrap().interaction.is_none());
    let after = spec(&s, g);
    point_below(&mut s, PointerKind::Up, point.h_out, 20.0);
    s.commit_interaction().unwrap();
    assert_eq!(spec(&s, g), after);
}

/// A patch leaves out a blend that the drag's preview has changed, so the spine keeps its numbers and the drag goes on.
#[test]
fn a_patch_of_a_blend_that_the_drag_has_changed_is_skipped_and_the_drag_goes_on() {
    use vectorcraft_tools::PointerKind;

    let mut s = session();
    let g = curved_blend(&mut s, "directSelection");
    let at = on_second_segment(&s, g);
    let depth = s.doc().unwrap().history.undo.len();
    point_below(&mut s, PointerKind::Down, at, 0.0);
    point_below(&mut s, PointerKind::Drag, at, 10.0);
    let patch = reverse_spine_patch(&mut s, g, None);
    let reply = s.execute("document.patch", &patch).unwrap();
    assert_eq!(reply["skipped"], json!([g.0]));
    assert!(s.doc().unwrap().interaction.is_some());
    point_below(&mut s, PointerKind::Drag, at, 20.0);
    point_below(&mut s, PointerKind::Up, at, 20.0);
    let landed = on_second_segment(&s, g);
    assert!(landed.y > at.y + 10.0, "the drag moved the segment: {landed:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1);
}

/// A second press during an Anchor Point drag holds the spine of another blend while the preview still names the
/// first one. A command that adds a point to the first spine ends the drag, so its preview edits nothing there.
#[test]
fn a_command_that_renumbers_the_previewed_spine_ends_the_drag_after_a_press_on_another_blend() {
    use vectorcraft_tools::PointerKind;

    let mut s = session();
    let g = curved_blend(&mut s, "anchorPoint");
    let keys = [0, 100].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 300, "width": 10, "height": 10})).unwrap()));
    let other = make_blend(&mut s, keys[0], keys[1]);
    s.execute("select.set", &json!({"ids": [g.0, other.0]})).unwrap();
    let at = on_second_segment(&s, g);
    point_below(&mut s, PointerKind::Down, at, 0.0);
    point_below(&mut s, PointerKind::Drag, at, 10.0);
    let second = Point::new(30.0, 305.0);
    point_below(&mut s, PointerKind::Down, second, 0.0);
    assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.preview.is_some()), "the first drag's preview is open");
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 30, "y": 5})).unwrap();
    assert!(s.doc().unwrap().interaction.is_none(), "the command ends the drag");
    let after = spec(&s, g);
    assert_eq!(after.spine.as_ref().unwrap().subpaths[0].anchors.len(), 4);
    point_below(&mut s, PointerKind::Up, second, 0.0);
    assert_eq!(spec(&s, g), after);
}

/// An Anchor Point drag whose last preview was refused still holds its segment by number, so a command that adds a
/// spine point before it ends the drag.
#[test]
fn a_command_that_renumbers_the_spine_ends_a_drag_whose_preview_failed() {
    use vectorcraft_tools::PointerKind;

    let mut s = session();
    let g = curved_blend(&mut s, "anchorPoint");
    let at = on_second_segment(&s, g);
    point_below(&mut s, PointerKind::Down, at, 0.0);
    // Farther than a segment can be dragged.
    point_below(&mut s, PointerKind::Drag, at, 2e9);
    assert!(s.doc().unwrap().interaction.as_ref().is_some_and(|it| it.preview.is_none()), "the preview is refused");
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 30, "y": 5})).unwrap();
    assert!(s.doc().unwrap().interaction.is_none(), "the command ends the drag");
    let after = spec(&s, g);
    point_below(&mut s, PointerKind::Drag, at, 20.0);
    point_below(&mut s, PointerKind::Up, at, 20.0);
    assert_eq!(spec(&s, g), after);
}

/// Replace Spine while a handle of the old spine is pressed selects the blend alone, and the end of the press keeps
/// that selection.
#[test]
fn replacing_the_spine_during_a_press_on_its_handle_keeps_the_new_selection() {
    use vectorcraft_tools::PointerKind;

    let mut s = session();
    let g = curved_blend(&mut s, "directSelection");
    let line = id_of(&s.execute("path.create", &json!({"d": "M0 200 L150 200"})).unwrap());
    let other = id_of(&s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, line.0, other.0]})).unwrap();
    let point = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
    click(&mut s, point.p);
    point_below(&mut s, PointerKind::Down, point.h_out, 0.0);
    assert!(s.doc().unwrap().interaction.is_some(), "the press begins the drag");
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    assert!(s.doc().unwrap().interaction.is_none(), "the command ends the drag");
    let after = spec(&s, g);
    point_below(&mut s, PointerKind::Drag, point.h_out, 20.0);
    point_below(&mut s, PointerKind::Up, point.h_out, 20.0);
    assert_eq!(s.doc().unwrap().selection.objects, [g]);
    assert_eq!(spec(&s, g), after);
}

/// A command that moves the whole blend during a drag of a spine segment keeps the numbers, so the drag goes on and
/// is a step of its own.
#[test]
fn a_move_of_the_blend_keeps_the_drag_of_its_spine_segment() {
    use vectorcraft_tools::PointerKind;

    let mut s = session();
    let g = curved_blend(&mut s, "directSelection");
    let at = on_second_segment(&s, g);
    let depth = s.doc().unwrap().history.undo.len();
    point_below(&mut s, PointerKind::Down, at, 0.0);
    point_below(&mut s, PointerKind::Drag, at, 10.0);
    s.execute("object.move", &json!({"ids": [g.0], "dx": 0, "dy": 50})).unwrap();
    assert!(s.doc().unwrap().interaction.is_some());
    point_below(&mut s, PointerKind::Drag, at, 20.0);
    point_below(&mut s, PointerKind::Up, at, 20.0);
    let landed = on_second_segment(&s, g);
    assert!(landed.y > at.y + 60.0, "moved by the command and by the drag: {landed:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 2);
}

/// A command that moves the whole blend after the press on a spine point or a straight segment moves the dragged
/// points too, and the drag moves them on from there, also when the button is let go without another movement.
#[test]
fn a_move_of_the_blend_carries_the_spine_points_being_dragged() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

    // The tool, where it presses, and which of the three points it drags. Anchor Point moves a point with Shift.
    for (tool, x, held) in
        [("directSelection", 30.0, [true, true, false]), ("directSelection", 55.0, [false, true, false]), ("anchorPoint", 55.0, [false, true, false])]
    {
        // Whether the pointer moves before the command and after it.
        for (dragged, goes_on) in [(true, true), (true, false), (false, true)] {
            let what = format!("{tool} at {x}, dragged {dragged}, goes on {goes_on}");
            let mut s = session();
            let (_, _, g) = blend(&mut s);
            s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
            s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
            s.select_tool(tool, ViewInfo::default()).unwrap();
            let before = drawn_points(&s, g);
            let mods = Mods { shift: tool == "anchorPoint", ..Mods::default() };
            let send = |s: &mut Session, kind, y: f64| s.pointer(&PointerEvent::new(kind, x, 5.0 + y).with_mods(mods), ViewInfo::default()).unwrap();
            send(&mut s, PointerKind::Down, 0.0);
            if dragged {
                send(&mut s, PointerKind::Drag, 10.0);
                assert!(s.doc().unwrap().interaction.is_some(), "{what}");
            }
            s.execute("object.move", &json!({"ids": [g.0], "dx": 0, "dy": 50})).unwrap();
            let last = if goes_on { 20.0 } else { 10.0 };
            if goes_on {
                send(&mut s, PointerKind::Drag, last);
            }
            send(&mut s, PointerKind::Up, last);
            assert!(s.doc().unwrap().interaction.is_none(), "{what}: the release ends the drag");
            let after = drawn_points(&s, g);
            assert_eq!((before.len(), after.len()), (3, 3), "{what}");
            for ((was, now), held) in before.iter().zip(&after).zip(held) {
                let by = if held { 50.0 + last } else { 50.0 };
                assert!(now.distance(Point::new(was.x, was.y + by)) < 0.01, "{what}: {before:?} -> {after:?}");
            }
        }
    }
}

/// An arrow key that gives a key object a point of its own keeps the picked points picked, also through a later move of
/// the whole blend: the next arrow key moves the same points.
#[test]
fn spine_points_stay_picked_when_the_blend_moves_after_a_nudge_that_added_one() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

    let mut s = session();
    let keys = [0, 100, 200].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
    let line = id_of(&s.execute("path.create", &json!({"d": "M0 0 L150 0 L200 0"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, line.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    for (x, shift) in [(0.0, false), (150.0, true)] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, x, 0.0).with_mods(Mods { shift, ..Mods::default() }), view).unwrap();
        }
    }
    s.tool_key(ToolKey::Down, Mods::default(), view).unwrap();
    assert_eq!(spec(&s, g).key_anchors, vec![0, 1, 3], "the middle key has a point of its own");
    s.execute("object.move", &json!({"ids": [g.0], "dx": 0, "dy": 50})).unwrap();
    assert!(s.tool_claims_key(ToolKey::Down, view), "the points stay picked");
    s.tool_key(ToolKey::Down, Mods::default(), view).unwrap();
    let y = 50.0 + 2.0 * s.prefs.keyboard_increment;
    let points = drawn_points(&s, g);
    let want = [(0.0, y), (100.0, y), (150.0, y), (200.0, 50.0)].map(Point::from);
    assert!(points.len() == 4 && points.iter().zip(want).all(|(p, w)| p.distance(w) < 0.01), "{points:?}");
    // Undo takes the added point back, and the numbers with it.
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert!(!s.tool_claims_key(ToolKey::Down, view), "the points are let go");
}

/// A `document.patch` that moves the whole blend keeps the numbers of its spine too, so the drag beneath which it
/// applies goes on.
#[test]
fn a_patch_that_moves_the_blend_keeps_the_drag_of_its_spine_segment() {
    use vectorcraft_tools::PointerKind;

    let mut s = session();
    s.prefs.real_time_drawing = false;
    let g = curved_blend(&mut s, "directSelection");
    let at = on_second_segment(&s, g);
    s.execute("object.move", &json!({"ids": [g.0], "dx": 0, "dy": 50})).unwrap();
    let lower = node(&s, g);
    s.execute("edit.undo", &json!({})).unwrap();
    let numbering = spec(&s, g).spine_numbering;
    let depth = s.doc().unwrap().history.undo.len();
    point_below(&mut s, PointerKind::Down, at, 0.0);
    point_below(&mut s, PointerKind::Drag, at, 10.0);
    let base = s.execute("document.inspect", &json!({})).unwrap();
    let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [lower]});
    s.execute("document.patch", &patch).unwrap();
    assert!((on_second_segment(&s, g).y - at.y - 50.0).abs() < 1e-6, "the patch moved the spine");
    assert!(spec(&s, g).spine_numbering.is(numbering), "the points keep their numbers");
    assert!(s.doc().unwrap().interaction.is_some(), "the drag goes on");
    point_below(&mut s, PointerKind::Drag, at, 20.0);
    point_below(&mut s, PointerKind::Up, at, 20.0);
    let landed = on_second_segment(&s, g);
    assert!(landed.y > at.y + 60.0, "moved by the patch and by the drag: {landed:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1);
}

/// The first drag of a point on a spine from Replace Spine gives the key object on it a point of its own. Undo during
/// that drag takes the drag back, and the rest of the drag edits nothing and leaves no point picked.
#[test]
fn undo_during_a_drag_that_adds_a_key_point_takes_the_drag_back() {
    use vectorcraft_tools::{PointerKind, ToolKey};

    let mut s = session();
    let keys = [0, 100, 200].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
    let line = id_of(&s.execute("path.create", &json!({"d": "M0 0 L150 0 L200 0"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, line.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    let before = spec(&s, g);
    let at = Point::new(150.0, 0.0);
    point_below(&mut s, PointerKind::Down, at, 0.0);
    point_below(&mut s, PointerKind::Drag, at, 20.0);
    assert_eq!(drawn_points(&s, g).len(), 4, "the preview adds the key's point");
    s.execute("edit.undo", &json!({})).unwrap();
    point_below(&mut s, PointerKind::Up, at, 20.0);
    assert_eq!(spec(&s, g), before);
    assert!(!s.tool_claims_key(ToolKey::Down, ViewInfo::default()), "no point stays picked");
}

/// A point picked on a blend's spine is let go once a command gives its number to another point and the spine has
/// as many points as before: one that reverses the spine or the key objects, restacks a key object, replaces the
/// spine, writes another in the blend's JSON, or adds a point and removes one. Undo lets go of a point picked after
/// that command. A move of the whole blend keeps the point picked.
#[test]
fn a_picked_spine_point_is_let_go_when_its_number_goes_to_another_point() {
    use vectorcraft_tools::ToolKey;

    let view = ViewInfo::default();
    // The command, whether the spine has a point between its ends, and the number of the point picked.
    let cases = [
        ("object.blend.reverseSpine", false, 0),
        ("object.blend.reverseSpine", true, 0),
        ("object.blend.reverseFrontToBack", false, 0),
        ("object.blend.reverseFrontToBack", true, 0),
        ("object.blend.replaceSpine", false, 0),
        ("object.arrange.bringToFront", false, 0),
        ("document.patch", true, 0),
        ("command.batch", false, 0),
        ("command.batch", true, 1),
    ];
    for (cmd, drawn, picked) in cases {
        let what = format!("{cmd}, a drawn spine: {drawn}");
        let mut s = session();
        let (bottom, _, g) = blend(&mut s);
        if drawn {
            s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 40, "y": 5})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        s.select_tool("directSelection", view).unwrap();
        let before = drawn_points(&s, g);
        click(&mut s, before[picked]);
        s.execute("object.move", &json!({"dx": 0, "dy": 50})).unwrap();
        assert!(s.tool_claims_key(ToolKey::Down, view), "{what}: moved with the blend");

        let params = match cmd {
            "object.blend.replaceSpine" => {
                let line = id_of(&s.execute("path.create", &json!({"d": "M0 200 L150 200"})).unwrap());
                s.execute("select.set", &json!({"ids": [g.0, line.0]})).unwrap();
                json!({})
            }
            "object.arrange.bringToFront" => json!({"ids": [bottom.0]}),
            "document.patch" => reverse_spine_patch(&mut s, g, None),
            // The spine gets points of its own while the key objects are the other way round.
            "command.batch" if !drawn => json!({"commands": [
                {"command": "object.arrange.bringToFront", "params": {"ids": [bottom.0]}},
                {"command": "object.blend.spine.moveAnchor", "params": {"id": g.0, "anchor": 0, "x": 105, "y": 90}},
                {"command": "object.arrange.sendToBack", "params": {"ids": [bottom.0]}},
            ]}),
            "command.batch" => json!({"commands": [
                {"command": "object.blend.spine.addAnchor", "params": {"id": g.0, "x": 20, "y": 55}},
                {"command": "object.blend.spine.removeAnchor", "params": {"id": g.0, "anchor": 2}},
            ]}),
            _ => json!({}),
        };
        s.execute(cmd, &params).unwrap();
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        let after = drawn_points(&s, g);
        assert_eq!(after.len(), before.len(), "{what}");
        assert!(!s.tool_claims_key(ToolKey::Down, view), "{what}: picked before it");

        click(&mut s, after[picked]);
        assert!(s.tool_claims_key(ToolKey::Down, view), "{what}: picked after it");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        assert!(!s.tool_claims_key(ToolKey::Down, view), "{what}: picked before Undo");
    }
}

/// Replacing a group with JSON that draws the spine of a blend in it from the other end numbers the spine anew.
#[test]
fn replacing_a_group_renumbers_its_reversed_blend_spine() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 40, "y": 5})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let before = spec(&s, g).spine_numbering;
    let mut points = drawn_points(&s, g);
    points.reverse();
    let patch = reverse_spine_patch(&mut s, g, Some(group));
    s.execute("document.patch", &patch).unwrap();
    assert_eq!(drawn_points(&s, g), points);
    let after = spec(&s, g).spine_numbering;
    assert!(!after.is(before));
    assert!(!after.is(BlendSpec::default().spine_numbering));
}

/// Undo of Make Blend gives the blend's id to the next one made. A point picked on the first one's spine is not
/// picked on the next one's.
#[test]
fn a_picked_spine_point_is_let_go_when_its_blend_is_gone() {
    use vectorcraft_tools::ToolKey;

    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    let start = drawn_points(&s, g)[0];
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    click(&mut s, start);
    assert!(s.tool_claims_key(ToolKey::Down, ViewInfo::default()));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none());
    let next = make_blend(&mut s, a, b);
    s.execute("select.set", &json!({"ids": [next.0]})).unwrap();
    assert_eq!(next, g);
    assert!(!s.tool_claims_key(ToolKey::Down, ViewInfo::default()));
}

/// On a spine from Replace Spine with a key object moved off it, the point the key sits on is where the lengths of
/// the spine's segments put it. Scaling the blend can take that point past a corner, and a picked corner is let go,
/// also when the same batch then edits the spine, which stores the point where it is.
#[test]
fn a_picked_spine_corner_is_let_go_when_scaling_takes_a_key_point_past_it() {
    use vectorcraft_tools::ToolKey;

    for edited in [false, true] {
        let mut s = session();
        let keys = [0, 100, 200].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
        let g = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
        let corner = id_of(&s.execute("path.create", &json!({"d": "M0 0 L80 0 L80 20"})).unwrap());
        s.execute("select.set", &json!({"ids": [g.0, corner.0]})).unwrap();
        s.execute("object.blend.replaceSpine", &json!({})).unwrap();
        s.execute("object.move", &json!({"ids": [keys[1]], "dx": 0, "dy": -10})).unwrap();
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        let view = ViewInfo::default();
        s.select_tool("directSelection", view).unwrap();
        let before = drawn_points(&s, g);
        assert!(before.len() == 4 && before[2].distance(Point::new(80.0, 0.0)) < 0.01, "the key's point is before the corner: {before:?}");
        click(&mut s, before[2]);
        assert!(s.tool_claims_key(ToolKey::Down, view));
        // The second segment is now the longer one, and the middle of the spine is on it.
        let mut commands = vec![json!({"command": "object.transform", "params": {"ids": [g.0], "matrix": [1, 0, 0, 10, 0, 0]}})];
        if edited {
            commands.push(json!({"command": "object.blend.spine.moveAnchor", "params": {"id": g.0, "anchor": 3, "x": 80, "y": 250}}));
        }
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
        let after = drawn_points(&s, g);
        assert!(after.len() == 4 && after[1].distance(Point::new(80.0, 0.0)) < 0.01, "the key's point is after the corner: {after:?}");
        assert!(!s.tool_claims_key(ToolKey::Down, view), "the spine edited too: {edited}");
    }
}

#[test]
fn dragging_a_spine_handle_keeps_only_the_original_picks() {
    use vectorcraft_tools::{Mods, Overlay, PointerEvent, PointerKind};

    let mut s = session();
    let keys = [0, 100, 200].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
    let curve = id_of(&s.execute("path.create", &json!({"d": "M100 200 C175 80 325 80 400 200"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, curve.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let path = spec(&s, g).spine.unwrap();
    let anchors = &path.subpaths[0].anchors;
    let [start, end] = [anchors[0].p, anchors[1].p];
    let handle = anchors[1].h_in;
    assert!(anchors[1].has_in());

    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    for (at, shift) in [(start, false), (end, true)] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(Mods { shift, ..Mods::default() }), view).unwrap();
        }
    }
    let assert_picks = |s: &mut Session| {
        let picks: Vec<_> =
            s.overlays(view).into_iter().filter_map(|o| if let Overlay::Anchor { p, filled: true, .. } = o { Some(p) } else { None }).collect();
        assert_eq!(picks.len(), 2, "only the endpoints should be picked: {picks:?}");
        assert!([start, end].iter().all(|&at| picks.iter().any(|p| p.distance(at) < 0.01)), "{picks:?}");
    };
    assert_picks(&mut s);
    let target = Point::new(handle.x, handle.y + 35.0);
    s.pointer(&PointerEvent::new(PointerKind::Down, handle.x, handle.y), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, target.x, target.y), view).unwrap();
    assert_eq!(spec(&s, g).key_anchors, vec![0, 1, 2], "the preview pins the middle key");
    assert_picks(&mut s);
    s.pointer(&PointerEvent::new(PointerKind::Up, target.x, target.y), view).unwrap();

    let after = spec(&s, g);
    assert_eq!(after.key_anchors, vec![0, 1, 2]);
    assert!(after.spine.unwrap().subpaths[0].anchors[2].h_in.distance(target) < 0.01, "the handle moved");
    assert_picks(&mut s);
}

/// The first edit of a closed spine opens it at its first point. The closing segment still moves as a
/// whole when both of its ends move, and stays when only the first point does.
#[test]
fn the_closing_spine_segment_moves_with_both_of_its_ends() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let square = id_of(&s.execute("path.create", &json!({"d": "M100 100 L300 100 L300 300 L100 300 Z"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, square.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let moved = |s: &mut Session, params: Value| {
        s.execute("object.blend.spine.moveAnchor", &params).unwrap();
        let points: Vec<Point> = spec(s, g).spine.unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
        s.execute("edit.undo", &json!({})).unwrap();
        points
    };
    let near = |points: &[Point], want: [(f64, f64); 5]| points.len() == 5 && points.iter().zip(want).all(|(p, w)| p.distance(Point::from(w)) < 0.01);
    let both = moved(&mut s, json!({"id": g.0, "anchor": 3, "x": 80, "y": 300, "with": [0]}));
    assert!(near(&both, [(80.0, 100.0), (300.0, 100.0), (300.0, 300.0), (80.0, 300.0), (80.0, 100.0)]), "{both:?}");
    let first = moved(&mut s, json!({"id": g.0, "anchor": 0, "x": 80, "y": 100}));
    assert!(near(&first, [(80.0, 100.0), (300.0, 100.0), (300.0, 300.0), (100.0, 300.0), (100.0, 100.0)]), "{first:?}");
}

/// The points a first drag of a spine segment adds to it stay picked with its ends, so a second drag
/// moves the same segment again.
#[test]
fn a_closing_spine_segment_dragged_twice_stays_whole() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let square = id_of(&s.execute("path.create", &json!({"d": "M100 100 L300 100 L300 300 L100 300 Z"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, square.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    for (from, to) in [(100.0, 80.0), (80.0, 60.0)] {
        for (kind, x) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, x, 200.0), view).unwrap();
        }
        let points: Vec<Point> = spec(&s, g).spine.unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
        let want = [(to, 100.0), (300.0, 100.0), (300.0, 300.0), (to, 300.0), (to, 100.0)].map(Point::from);
        assert!(points.len() == 5 && points.iter().zip(want).all(|(p, w)| p.distance(w) < 0.01), "to {to}: {points:?}");
        let picked = s.overlays(view).iter().filter(|o| matches!(o, Overlay::Anchor { filled: true, .. })).count();
        assert_eq!(picked, 3, "both ends and the point added at the end");
    }
}

/// #2544: an Anchor Point drag on a blend spine must create two symmetric
/// handles, not bend the adjacent segment and leave one handle behind.
#[test]
fn spine_anchor_conversion_preserves_keys_and_undo() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    let keys_before = spec(&s, g).key_anchors;
    let point_before = spec(&s, g).spine.unwrap().subpaths[0].anchors[1].p;
    assert!(point_before.distance(Point::new(55.0, 5.0)) < 1e-9);
    s.execute("object.blend.spine.convertAnchor", &json!({"id": g.0, "anchor": 1, "to": "smooth", "x": 55, "y": 35})).unwrap();
    let sp = spec(&s, g);
    assert_eq!(sp.key_anchors, keys_before);
    let middle = sp.spine.as_ref().unwrap().subpaths[0].anchors[1];
    assert_eq!(middle.kind, craft_geom::AnchorKind::Smooth);
    assert_eq!(middle.p, point_before);
    assert_eq!(middle.h_in, point_before - (Point::new(55.0, 35.0) - point_before));
    assert_eq!(middle.h_out, Point::new(55.0, 35.0));
    assert_eq!(center(&node(&s, a)), Point::new(5.0, 5.0));
    assert_eq!(center(&node(&s, b)), Point::new(105.0, 5.0));

    s.execute("edit.undo", &json!({})).unwrap();
    let before = spec(&s, g);
    assert_eq!(before.spine.unwrap().subpaths[0].anchors[1].h_out, point_before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(spec(&s, g).spine.unwrap().subpaths[0].anchors[1], middle);

    s.execute("object.blend.spine.convertAnchor", &json!({"id": g.0, "anchor": 1, "to": "corner"})).unwrap();
    let corner = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
    assert!(!corner.has_in() && !corner.has_out());
    assert_eq!(corner.kind, craft_geom::AnchorKind::Corner);
}

#[test]
fn spine_conversion_rejects_invalid_arguments_without_mutation() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let before = spec(&s, g);
    for params in [
        json!({"id": g.0, "anchor": 5, "to": "smooth", "x": 20, "y": 20}),
        json!({"id": g.0, "anchor": 0, "to": "unknown"}),
        json!({"id": g.0, "anchor": 0, "to": "smooth", "x": 10}),
        json!({"id": g.0, "anchor": 0, "to": "smooth", "x": f64::MAX, "y": 1}),
    ] {
        assert!(s.execute("object.blend.spine.convertAnchor", &params).is_err(), "{params}");
        assert_eq!(spec(&s, g), before);
    }
}

/// #4819: Convert Selected Anchor Points to Smooth or Corner (the Control bar's and the Contextual
/// Task Bar's buttons) converts the points of a selected blend's spine, as it converts every
/// anchor of a path selected whole, in one undo step, the keys staying put.
#[test]
fn converting_anchors_of_a_selected_blend_converts_its_spine() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 1, "x": 55, "y": 105})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let keys = spec(&s, g).key_anchors;
    s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
    let sp = spec(&s, g);
    assert_eq!(sp.key_anchors, keys);
    let middle = sp.spine.as_ref().unwrap().subpaths[0].anchors[1];
    assert_eq!(middle.p, Point::new(55.0, 105.0));
    assert!(middle.has_in() && middle.has_out(), "{middle:?}");
    assert!((middle.h_in.y - 105.0).abs() < 1e-9 && (middle.h_out.y - 105.0).abs() < 1e-9, "tangent to the chord between its neighbors: {middle:?}");
    assert!(middle.h_in.x < 55.0 && middle.h_out.x > 55.0, "{middle:?}");
    assert_eq!(center(&node(&s, a)), Point::new(5.0, 5.0));
    assert_eq!(center(&node(&s, b)), Point::new(105.0, 5.0));

    s.execute("path.convertAnchors", &json!({"to": "corner"})).unwrap();
    let corner = spec(&s, g).spine.unwrap().subpaths[0].anchors.clone();
    assert!(corner.iter().all(|a| !a.has_in() && !a.has_out()), "{corner:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, g).spine.unwrap().subpaths[0].anchors[1], middle, "one undo step");
}

/// Converting the points of a blend whose spine came from Replace Spine changes only the spine's
/// handles: its points stay where they are, the keys are not pinned to points, and the steps stay
/// spread along the spine instead of the spine's ends moving onto the keys.
#[test]
fn converting_anchors_of_a_replaced_spine_changes_only_its_handles() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let spine = id_of(&s.execute("path.create", &json!({"d": "M100 300 L200 200 L300 300"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let points = |s: &Session| spec(s, g).spine.unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>();
    let before = points(&s);
    let ends = |s: &Session| {
        let st = steps(s, g);
        (center(&st[0]), center(&st[st.len() - 1]))
    };
    let ends_before = ends(&s);
    s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
    let sp = spec(&s, g);
    assert!(sp.key_anchors.is_empty(), "{:?}", sp.key_anchors);
    assert_eq!(points(&s), before, "the spine's points stay put");
    let middle = sp.spine.as_ref().unwrap().subpaths[0].anchors[1];
    assert!(middle.has_in() && middle.has_out(), "{middle:?}");
    assert_eq!(ends(&s), ends_before, "the end steps stay at the spine's ends");
    assert!(center(&steps(&s, g)[1]).distance(Point::new(200.0, 200.0)) < 1e-6, "the step stays on the spine");

    s.execute("path.convertAnchors", &json!({"to": "corner"})).unwrap();
    let sp = spec(&s, g);
    assert!(sp.key_anchors.is_empty(), "{:?}", sp.key_anchors);
    assert!(sp.spine.unwrap().subpaths[0].anchors.iter().all(|a| !a.has_in() && !a.has_out()));
    assert_eq!(points(&s), before);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, g).spine.unwrap().subpaths[0].anchors[1], middle, "one undo step");
}

/// Both neighbors of each point of a closed spine of two points are the other point, so smooth
/// takes the directions of the spine's curves as they were before the first point was converted.
#[test]
fn converting_a_replaced_spine_of_two_points_follows_its_curves() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 C0 90 90 0 90 0 Z"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("path.convertAnchors", &json!({"to": "smooth"})).unwrap();
    let sp = spec(&s, g);
    assert!(sp.key_anchors.is_empty(), "{:?}", sp.key_anchors);
    let anchors = sp.spine.unwrap().subpaths[0].anchors.to_vec();
    let half = std::f64::consts::FRAC_1_SQRT_2;
    // The curve leaves the first point downward and reaches the second from (0, 90); the closing
    // line runs back along the x axis.
    for (a, (x, y)) in anchors.iter().zip([(-1.0, 1.0), (half - 1.0, -half)]) {
        let along = craft_geom::Vec2::new(x, y).normalize() * 30.0;
        assert!(a.h_out.distance(a.p + along) < 1e-6 && a.h_in.distance(a.p - along) < 1e-6, "{a:?}");
    }
    assert_eq!(anchors.len(), 2);
}

/// The drag gives a replaced spine a point at each key object, which moves the converted point on in
/// the count. Its handles still are the ones that show, also when the preference is turned off during
/// the drag.
#[test]
fn converting_a_point_of_a_replacement_spine_shows_its_handles() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

    for on_at_first in [false, true] {
        let mut s = session();
        s.prefs.show_handles_multiple_anchors = on_at_first;
        let keys = [0, 100, 200].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
        let blend = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
        let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L150 0 L200 0"})).unwrap());
        s.execute("select.set", &json!({"ids": [blend.0, spine.0]})).unwrap();
        s.execute("object.blend.replaceSpine", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [blend.0]})).unwrap();
        let view = ViewInfo::default();
        s.select_tool("anchorPoint", view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 0.0), view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 30.0), view).unwrap();
        assert_eq!(spec(&s, blend).key_anchors, vec![0, 1, 3], "the point is now the third");
        s.prefs.show_handles_multiple_anchors = false;
        let handles: Vec<Point> =
            s.overlays(view).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect();
        assert_eq!(handles, [Point::new(150.0, -30.0), Point::new(150.0, 30.0)], "on at first: {on_at_first}");
    }
}

#[test]
fn editing_a_replacement_spine_uses_the_displayed_anchor_index() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

    let mut s = session();
    let mut keys = Vec::new();
    for x in [0, 100, 200] {
        keys.push(id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()).0);
    }
    let blend = id_of(&s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
    let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L150 0 L200 0"})).unwrap());
    s.execute("select.set", &json!({"ids": [blend.0, spine.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let before = spec(&s, blend);
    assert!(before.key_anchors.is_empty());
    let edited = Point::new(150.0, 20.0);
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 0.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, edited.x, edited.y), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, edited.x, edited.y), view).unwrap();
    assert!(s.overlays(view).iter().any(|overlay| matches!(overlay, Overlay::Anchor { p, filled: true, .. } if p.distance(edited) < 0.01)));
    let after = spec(&s, blend);
    let path = after.spine.unwrap();
    assert_eq!(path.subpaths[0].anchors[2].p, edited);
    assert!(path.subpaths[0].anchors[1].p.distance(Point::new(100.0, 0.0)) < 0.01);
    assert_eq!(after.key_anchors, vec![0, 1, 3]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, blend), before);
    assert!(!s.overlays(view).iter().any(|overlay| matches!(overlay, Overlay::Anchor { filled: true, .. })));

    // Grab just to one side of where the middle key will split the first straight segment.
    use craft_geom::ParamCurve;
    let path = before.spine.unwrap();
    let t = 0.60;
    let grabbed = path.subpaths[0].segment(0).eval(t);
    let target = Point::new(grabbed.x, grabbed.y + 3.0);
    s.execute("object.blend.spine.reshapeSegment", &json!({"id": blend.0, "segment": 0, "t": t, "dx": 0, "dy": 3})).unwrap();
    let reshaped = spec(&s, blend).spine.unwrap();
    assert!(reshaped.nearest(target).is_some_and(|(_, _, _, point, _)| point.distance(target) < 0.01));
    s.execute("edit.undo", &json!({})).unwrap();
    // This grab maps almost exactly onto the inserted key. The blend's key stays put and
    // a small drag must not send the neighboring handles thousands of points away.
    let at_pin = 0.613_036_856_9;
    s.execute("object.blend.spine.reshapeSegment", &json!({"id": blend.0, "segment": 0, "t": at_pin, "dx": 0, "dy": 3})).unwrap();
    let path = spec(&s, blend).spine.unwrap();
    assert!(path.subpaths[0].anchors[1].p.distance(Point::new(100.0, 0.0)) < 0.01);
    assert!(path.bounds().unwrap().height() < 150.0);
}

#[test]
fn moving_a_key_point_moves_the_key_and_the_other_way_round() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 0, "x": 5, "y": 105})).unwrap();
    assert_eq!(center(&node(&s, a)), Point::new(5.0, 105.0));
    // A handle drag curves the spine without moving the key.
    s.execute("object.blend.spine.moveAnchor", &json!({"anchor": 0, "handle": "out", "x": 5, "y": 300})).unwrap();
    assert_eq!(center(&node(&s, a)), Point::new(5.0, 105.0));
    assert!(center(&steps(&s, g)[1]).y > 100.0, "the step bows out");
    // Editing a key on the canvas (it is selectable inside the blend) drags its point along.
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 50})).unwrap();
    let n = node(&s, g);
    let NodeKind::Blend { children, spec } = &n.kind else { panic!() };
    let (path, _) = vectorcraft_doc::live::blend_spine(children, spec).unwrap();
    assert_eq!(path.subpaths[0].anchors[1].p, Point::new(105.0, 55.0));
    assert!(s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 9, "x": 0, "y": 0})).is_err());
    assert!(s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 0, "x": f64::MAX, "y": 0})).is_err());
}

/// Moving a spine point refuses an `independent`, and reshaping a spine segment a `perpendicular`,
/// given as text or as another value that is not true or false, null included, and the blend stays
/// as it was.
#[test]
fn spine_edits_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("object.blend.spine.convertAnchor", &json!({"id": g.0, "anchor": 1, "to": "smooth", "x": 75, "y": 5})).unwrap();
    let before = node(&s, g);
    for (cmd, key, p) in [
        ("object.blend.spine.moveAnchor", "independent", json!({"id": g.0, "anchor": 1, "handle": "out", "x": 75, "y": 40, "independent": "true"})),
        ("object.blend.spine.moveAnchor", "independent", json!({"id": g.0, "anchor": 1, "x": 55, "y": 60, "independent": 1})),
        ("object.blend.spine.reshapeSegment", "perpendicular", json!({"id": g.0, "segment": 0, "dx": 10, "dy": 40, "perpendicular": "true"})),
        ("object.blend.spine.reshapeSegment", "perpendicular", json!({"id": g.0, "segment": 0, "dy": 40, "perpendicular": [false]})),
        ("object.blend.spine.moveAnchor", "independent", json!({"id": g.0, "anchor": 1, "handle": "out", "x": 75, "y": 40, "independent": null})),
        ("object.blend.spine.reshapeSegment", "perpendicular", json!({"id": g.0, "segment": 0, "dy": 40, "perpendicular": null})),
    ] {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be true or false")), "{cmd} {p}: {r:?}");
        assert_eq!(node(&s, g), before, "{cmd} {p}");
    }
    s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 1, "handle": "out", "x": 75, "y": 40})).unwrap();
    let a = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
    assert_eq!((a.h_out, a.kind), (Point::new(75.0, 40.0), craft_geom::AnchorKind::Smooth), "the point stays smooth");
    s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "dy": 40})).unwrap();
}

#[test]
fn only_points_without_a_key_can_be_deleted() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    assert!(s.execute("object.blend.spine.removeAnchor", &json!({"id": g.0, "anchor": 0})).is_err());
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 30, "y": 5})).unwrap();
    s.execute("object.blend.spine.removeAnchor", &json!({"id": g.0, "anchor": 1})).unwrap();
    let sp = spec(&s, g);
    assert_eq!((sp.spine.unwrap().subpaths[0].anchors.len(), sp.key_anchors), (2, vec![0, 1]));
}

/// An `anchor` or `segment` that is not a whole number is an error that leaves the blend as it
/// was; a whole number written as 1.0 still names its point.
#[test]
fn spine_commands_refuse_an_index_that_is_not_a_whole_number() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    let before = node(&s, g);
    for (cmd, key, p) in [
        ("object.blend.spine.moveAnchor", "anchor", json!({"id": g.0, "anchor": 1.5, "x": 55, "y": 60})),
        ("object.blend.spine.moveAnchor", "anchor", json!({"id": g.0, "anchor": 0.5, "handle": "out", "x": 5, "y": 300})),
        ("object.blend.spine.reshapeSegment", "segment", json!({"id": g.0, "segment": 0.5, "dy": 40})),
        ("object.blend.spine.removeAnchor", "anchor", json!({"id": g.0, "anchor": 1.5})),
    ] {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be a whole number")), "{cmd} {p}: {r:?}");
        assert_eq!(node(&s, g), before, "{cmd} {p}");
    }
    s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 1.0, "x": 55, "y": 60})).unwrap();
    assert_eq!(spec(&s, g).spine.unwrap().subpaths[0].anchors[1].p, Point::new(55.0, 60.0));
}

/// Reshape Spine Segment refuses a `t`, `dx` or `dy` given as text or as another value that is not
/// a number, instead of bending the spine by 0 or at the segment's middle, and the blend stays as
/// it was; so is a null.
#[test]
fn spine_reshape_segment_refuses_a_number_given_as_text() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let before = node(&s, g);
    for key in ["t", "dx", "dy"] {
        for v in [json!("10"), json!([10]), json!(true), json!(null)] {
            let mut p = json!({"id": g.0, "segment": 0, "t": 0.5, "dx": 0, "dy": 40});
            p[key] = v.clone();
            let r = s.execute("object.blend.spine.reshapeSegment", &p);
            assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be a number, not {v}")), "{p}: {r:?}");
            assert_eq!(node(&s, g), before, "{p}");
        }
    }
    s.execute("object.blend.spine.reshapeSegment", &json!({"id": g.0, "segment": 0, "dy": 40})).unwrap();
    assert!(center(&steps(&s, g)[1]).y > 20.0, "the step follows the bent spine");
}

#[test]
fn info_lists_the_spine() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let info = s.execute("object.blend.info", &json!({})).unwrap();
    assert_eq!(info["spine"]["explicit"], json!(false));
    assert_eq!(info["spine"]["keyAnchors"], json!([0, 1]));
    assert_eq!(info["spine"]["anchors"][1]["x"], json!(105.0));
    let _ = g;
}

#[test]
fn release_keeps_the_spine_as_a_path() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 1, "x": 55, "y": 60})).unwrap();
    let r = s.execute("object.blend.release", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([a.0, b.0]));
    let spine = NodeId(r["spines"][0].as_u64().unwrap());
    let n = node(&s, spine);
    assert!(n.appearance.fill_paint().is_none() && n.appearance.stroke_paint() == Paint::None, "paints nothing");
    let pts: Vec<Point> = n.path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect();
    assert_eq!(pts, vec![Point::new(5.0, 5.0), Point::new(55.0, 60.0), Point::new(105.0, 5.0)]);
    let d = &s.doc().unwrap().doc;
    let layer = d.layers[0].children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(layer, vec![spine, a, b], "the spine below the keys");
}

#[test]
fn reverse_spine_and_front_to_back_keep_an_edited_spine() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 1, "x": 55, "y": 60})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("object.blend.reverseSpine", &json!({})).unwrap();
    assert_eq!((center(&node(&s, a)), center(&node(&s, b))), (Point::new(105.0, 5.0), Point::new(5.0, 5.0)), "the keys swap ends");
    assert!(center(&steps(&s, g)[1]).distance(Point::new(55.0, 60.0)) < 1e-6, "the spine keeps its shape");
    s.execute("object.blend.reverseFrontToBack", &json!({})).unwrap();
    assert_eq!(center(&node(&s, a)), Point::new(105.0, 5.0), "stacking changes, places don't");
    assert!(center(&steps(&s, g)[1]).distance(Point::new(55.0, 60.0)) < 1e-6);
}

#[test]
fn a_blend_with_an_edited_spine_takes_more_keys_along_it() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": 1, "x": 55, "y": 60})).unwrap();
    let c = id_of(&s.execute("shape.rectangle", &json!({"x": 200, "y": 0, "width": 10, "height": 10})).unwrap());
    let g2 = id_of(&s.execute("object.blend.make", &json!({"ids": [g.0, c.0]})).unwrap());
    let sp = spec(&s, g2);
    assert_eq!(sp.key_anchors, vec![0, 2, 3]);
    let pts: Vec<Point> = sp.spine.unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(pts[1], Point::new(55.0, 60.0), "the bend is kept");
    assert_eq!(pts[3], Point::new(205.0, 5.0));
    let _ = (a, b);
}

#[test]
fn direct_selection_picks_keys_and_edits_update_the_blend_live() {
    let mut s = session();
    let (a, _, g) = blend(&mut s);
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#000000"})).ok();
    let opt = vectorcraft_doc::hit::HitOptions::default();
    let h = vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, Point::new(3.0, 3.0), opt).unwrap();
    assert_eq!((h.leaf, h.top_object(None)), (a, g), "the key is hit; the Selection tool still takes the blend");
    let h = vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, Point::new(55.0, 5.0), opt).unwrap();
    assert_eq!(h.leaf, g, "a step hits as the blend");
    let mut r = vectorcraft_render::Renderer::new();
    let before = r.render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 120.0, 20.0), 1.0, true).pixel(55, 5);
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
    let after = r.render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 120.0, 20.0), 1.0, true).pixel(55, 5);
    assert_ne!(before, after, "the step redraws with the key's new colour");
}

/// With Select Blends and Envelopes by Artwork on, a text key of an isolated blend hits on the art
/// of its inline graphics, nested ones included, and not in the spaces between its characters.
#[test]
fn a_text_key_hits_on_its_inline_graphics_by_artwork() {
    use vectorcraft_doc::hit::{HitOptions, hit_test};
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, CharStyle, Symbol, TextObject};

    let inline_text = |symbol: &str| {
        let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
        text.runs = vec![TextRun::inline(InlineArt::new(symbol), CharStyle::default())];
        Node::new(NodeId(1), NodeKind::Text(Box::new(text)))
    };
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let square = Node::path(NodeId(1), square, Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0));
    let symbols = [("Painted", square), ("Nested", inline_text("Painted")), ("Cycle", inline_text("Cycle"))];
    for (symbol, draws) in [("Painted", true), ("Nested", true), ("Cycle", false)] {
        let mut s = session();
        let [key, other] =
            [10, 300].map(|x| id_of(&s.execute("text.create", &json!({"x": x, "y": 100, "text": "          I", "size": 12})).unwrap()));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.symbols.extend(symbols.iter().map(|(name, art)| Symbol { name: (*name).into(), art: Arc::new(art.clone()), dynamic: false }));
        for id in [key, other] {
            let NodeKind::Text(text) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
            text.runs.insert(0, TextRun::inline(InlineArt::new(symbol), CharStyle::default()));
        }
        let blend = id_of(&s.execute("object.blend.make", &json!({"ids": [key.0, other.0], "steps": 1})).unwrap());
        let by_art = HitOptions { tol: 0.25, scope: Some(blend), painted_live_art_only: true, ..Default::default() };
        // A graphic is as tall as the font size and centered on the capitals. Nested type is measured
        // by its line, which is taller than the graphic in it, so the nested square is drawn about
        // 9 pt wide from x = 10, and the square itself 12 pt wide.
        let at = |x, opt| hit_test(&s.doc().unwrap().doc, Point::new(x, 96.0), opt).map(|hit| hit.leaf);
        assert_eq!(at(14.0, by_art), draws.then_some(key), "{symbol}: on the inline graphic");
        if draws {
            let bounds = HitOptions { painted_live_art_only: false, ..by_art };
            assert_eq!(at(30.0, bounds), Some(key), "{symbol}: the space is in the text's bounds");
            assert_eq!(at(30.0, by_art), None, "{symbol}: in the space");
        }
    }
}

#[test]
fn key_anchors_round_trip() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(&back.layers, &d.layers);
    let old: BlendSpec = serde_json::from_value(json!({"spine": {"subpaths": []}})).unwrap();
    assert!(old.key_anchors.is_empty());
}

/// #1111: a straight spine's segment bends into a curve, its middle moving where it's dragged, and
/// the steps follow it; junk segments and deltas are refused.
#[test]
fn a_straight_spine_segment_bends_into_a_curve() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.reshapeSegment", &json!({"segment": 0, "t": 0.5, "dx": 0, "dy": 40})).unwrap();
    let spine = spec(&s, g).spine.unwrap();
    let seg = spine.subpaths[0].segment(0);
    use craft_geom::kurbo::ParamCurve;
    assert!(seg.eval(0.5).distance(Point::new(55.0, 45.0)) < 1e-9, "{seg:?}");
    assert!(center(&steps(&s, g)[1]).y > 20.0, "the step follows the curve");
    for bad in [json!({"segment": 1, "dy": 10}), json!({"segment": 0, "dx": f64::MAX, "dy": f64::MAX}), json!({"segment": -1})] {
        assert!(s.execute("object.blend.spine.reshapeSegment", &bad).is_err(), "{bad}");
    }
}

/// With `perpendicular` (Shift) the spine segment's handles stand at right angles to it, at one
/// length: its middle goes straight down, wherever the drag goes sideways.
#[test]
fn a_spine_segment_bends_with_perpendicular_handles() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.reshapeSegment", &json!({"segment": 0, "t": 0.5, "dx": 10, "dy": 40, "perpendicular": true})).unwrap();
    let sp = spec(&s, g).spine.unwrap().subpaths[0].clone();
    let (a, b) = (sp.anchors[0], sp.anchors[1]);
    let (ha, hb) = (a.h_out - a.p, b.h_in - b.p);
    assert!(ha.x.abs() < 1e-9 && hb.x.abs() < 1e-9 && (ha.y - hb.y).abs() < 1e-9, "{sp:?}");
    use craft_geom::kurbo::ParamCurve;
    assert!(sp.segment(0).eval(0.5).distance(Point::new(55.0, 45.0)) < 1e-9, "{sp:?}");
}

/// `link` with `handle` makes a spine point smooth, the other handle in line opposite the moved
/// one, without moving the keys; the same request again records no undo step, and `link` that is
/// not a boolean, goes with `independent` or comes without `handle` is refused.
#[test]
fn a_linked_spine_handle_makes_the_point_smooth() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    s.execute("object.blend.spine.addAnchor", &json!({"x": 55, "y": 5})).unwrap();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let link = json!({"anchor": 1, "handle": "out", "x": 75, "y": 25, "link": true});
    s.execute("object.blend.spine.moveAnchor", &link).unwrap();
    let a = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
    assert_eq!((a.kind, a.h_out), (craft_geom::AnchorKind::Smooth, Point::new(75.0, 25.0)));
    let (din, dout) = (a.h_in - a.p, a.h_out - a.p);
    assert!(din.hypot() > 1e-6 && (din.normalize() + dout.normalize()).hypot() < 1e-9, "{a:?}");
    let st = steps(&s, g);
    assert_eq!((center(&st[0]), center(&st[2])), (Point::new(5.0, 5.0), Point::new(105.0, 5.0)), "the keys stay put");
    let done = undo(&s);
    s.execute("object.blend.spine.moveAnchor", &link).unwrap();
    assert_eq!(undo(&s), done, "an unchanged spine recorded an undo step");
    let before = spec(&s, g);
    for bad in [
        json!({"anchor": 1, "handle": "out", "x": 75, "y": 25, "link": "yes"}),
        json!({"anchor": 1, "handle": "out", "x": 75, "y": 25, "link": true, "independent": true}),
        json!({"anchor": 1, "handle": "out", "x": 60, "y": 40, "link": true, "symmetric": true}),
        json!({"anchor": 1, "x": 75, "y": 25, "link": true}),
    ] {
        assert!(s.execute("object.blend.spine.moveAnchor", &bad).is_err(), "{bad}");
    }
    assert_eq!(spec(&s, g), before);
    assert_eq!(undo(&s), done);
}

/// Held Space moves a spine point together with the handles the Anchor Point tool has shaped so
/// far, and the drag shapes them from the moved point once it is let go, as one undo step.
#[test]
fn anchor_point_tool_space_moves_a_spine_point_with_its_shaped_handles() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..ViewInfo::default() };
    let space = Mods { space: true, ..Mods::default() };
    let at = Point::new(65.0, 35.0);
    // (the press, the handles after a release with Space held, the handles after a later one)
    let cases = [
        // The point: mirrored handles are pulled out.
        ((55.0, 5.0), [(45.0, 15.0), (85.0, 55.0)], [(35.0, 35.0), (95.0, 35.0)]),
        // Its outgoing handle: the incoming one only moves with the point.
        ((55.0, 35.0), [(65.0, 5.0), (85.0, 55.0)], [(65.0, 5.0), (95.0, 35.0)]),
    ];
    for (press, held, after) in cases {
        for (let_go, handles) in [(false, held), (true, after)] {
            let mut s = session();
            s.prefs.show_handles_multiple_anchors = true;
            let (_, _, g) = blend(&mut s);
            s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": 55, "y": 5})).unwrap();
            s.execute("object.blend.spine.convertAnchor", &json!({"id": g.0, "anchor": 1, "to": "smooth", "x": 55, "y": 35})).unwrap();
            s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
            let before = spec(&s, g);
            s.select_tool("anchorPoint", view).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Down, press.0, press.1), view).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 75.0, 25.0), view).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 80.0, 45.0).with_mods(space), view).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 85.0, 55.0).with_mods(space), view).unwrap();
            if let_go {
                s.pointer(&PointerEvent::new(PointerKind::Drag, 95.0, 35.0), view).unwrap();
                s.pointer(&PointerEvent::new(PointerKind::Up, 95.0, 35.0), view).unwrap();
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, 85.0, 55.0).with_mods(space), view).unwrap();
            }
            let a = spec(&s, g).spine.unwrap().subpaths[0].anchors[1];
            let near = [(a.p, at), (a.h_in, Point::from(handles[0])), (a.h_out, Point::from(handles[1]))];
            assert!(near.iter().all(|(p, q)| p.distance(*q) < 1e-9), "pressed at {press:?}, Space let go: {let_go}: {a:?}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(spec(&s, g), before, "one undo step");
        }
    }
}

/// `at` moves a spine point, its handles and the key on it before the point is converted or its
/// handle placed. It needs a point, and `handle` in `moveAnchor`.
#[test]
fn a_spine_point_and_its_key_move_to_at_before_its_handles_are_shaped() {
    let mut s = session();
    let (a, b, g) = blend(&mut s);
    let near = |p: Point, x: f64, y: f64| p.distance(Point::new(x, y)) < 1e-9;
    s.execute("object.blend.spine.convertAnchor", &json!({"id": g.0, "anchor": 0, "to": "smooth", "x": 15, "y": 45, "at": [5, 25]})).unwrap();
    let start = spec(&s, g).spine.unwrap().subpaths[0].anchors[0];
    assert!(near(start.p, 5.0, 25.0) && near(start.h_out, 15.0, 45.0) && near(start.h_in, -5.0, 5.0), "{start:?}");
    assert!(near(center(&node(&s, a)), 5.0, 25.0), "the key goes along");
    // Linked, the other handle keeps its length and turns opposite the placed one.
    let link = json!({"id": g.0, "anchor": 0, "handle": "out", "x": 45, "y": 65, "link": true, "at": [15, 25]});
    s.execute("object.blend.spine.moveAnchor", &link).unwrap();
    let start = spec(&s, g).spine.unwrap().subpaths[0].anchors[0];
    let len = 500.0_f64.sqrt();
    assert!(near(start.p, 15.0, 25.0) && near(start.h_out, 45.0, 65.0), "{start:?}");
    assert!(near(start.h_in, 15.0 - 0.6 * len, 25.0 - 0.8 * len), "{start:?}");
    // Scale both translated handles by half.
    let half = json!({"id": g.0, "anchor": 0, "handle": "out", "x": 40, "y": 45, "proportional": true, "at": [25, 25]});
    s.execute("object.blend.spine.moveAnchor", &half).unwrap();
    let start = spec(&s, g).spine.unwrap().subpaths[0].anchors[0];
    assert!(near(start.p, 25.0, 25.0) && near(start.h_out, 40.0, 45.0), "{start:?}");
    assert!(near(start.h_in, 25.0 - 0.3 * len, 25.0 - 0.4 * len), "{start:?}");
    assert!(near(center(&node(&s, a)), 25.0, 25.0) && near(center(&node(&s, b)), 105.0, 5.0));

    let before = spec(&s, g);
    // The blend is not selected, so only the commands can refuse points past the canvas.
    s.execute("select.none", &json!({})).unwrap();
    for (command, params) in [
        ("object.blend.spine.moveAnchor", json!({"id": g.0, "anchor": 0, "x": 5, "y": 5, "at": [5, 5]})),
        // The curve to the handle, and the key around the point.
        ("object.blend.spine.convertAnchor", json!({"id": g.0, "anchor": 0, "to": "smooth", "x": 2e7, "y": 5, "at": [5, 5]})),
        ("object.blend.spine.convertAnchor", json!({"id": g.0, "anchor": 0, "to": "corner", "at": [4e6 - 1.0, 5]})),
        ("object.blend.spine.moveAnchor", json!({"id": g.0, "anchor": 0, "handle": "out", "x": 5, "y": 5, "at": [5]})),
        ("object.blend.spine.moveAnchor", json!({"id": g.0, "anchor": 0, "handle": "out", "x": 5, "y": 5, "at": [5, 5e8]})),
        ("object.blend.spine.convertAnchor", json!({"id": g.0, "anchor": 0, "to": "corner", "at": "5, 5"})),
        ("object.blend.spine.convertAnchor", json!({"id": g.0, "anchor": 0, "to": "corner", "at": [5, 5e8]})),
    ] {
        assert!(s.execute(command, &params).is_err(), "{command} {params}");
    }
    assert_eq!(spec(&s, g), before);
}

/// The first edit of a closed spine opens it at its first point. Converting that point shapes both
/// segments that meet there. `at` moves only the start, as a move of the point does, and the handle of
/// the end is shaped from its own place.
#[test]
fn converting_the_first_point_of_a_closed_spine_shapes_both_ends() {
    for at in [None, Some([20.0, 30.0])] {
        let mut s = session();
        let (_, _, g) = blend(&mut s);
        let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L200 0 L100 100 Z"})).unwrap());
        s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
        s.execute("object.blend.replaceSpine", &json!({})).unwrap();
        let first = spec(&s, g).spine.unwrap().subpaths[0].anchors[0].p;
        let mut params = json!({"id": g.0, "anchor": 0, "to": "smooth", "x": 40, "y": -20});
        if let Some(at) = at {
            params["at"] = json!(at);
        }
        s.execute("object.blend.spine.convertAnchor", &params).unwrap();
        let path = spec(&s, g).spine.unwrap();
        let sp = &path.subpaths[0];
        let start = at.map_or(first, |[x, y]| Point::new(x, y));
        let out = Point::new(40.0, -20.0);
        let want = (craft_geom::Anchor::smooth(start, out), craft_geom::Anchor::smooth(first, first + (out - start)));
        assert!(!sp.closed);
        assert_eq!((sp.anchors[0], sp.anchors[sp.anchors.len() - 1]), want, "at {at:?}");
    }
}

/// Without a point to drag to, the first point of a closed spine curves between its neighbors on both
/// sides, and the end takes the same handle offsets from its own place.
#[test]
fn smoothing_the_first_point_of_a_closed_spine_curves_both_ends() {
    for at in [None, Some([20.0, 30.0])] {
        let mut s = session();
        let (_, _, g) = blend(&mut s);
        let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L200 0 L100 100 Z"})).unwrap());
        s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
        s.execute("object.blend.replaceSpine", &json!({})).unwrap();
        let first = spec(&s, g).spine.unwrap().subpaths[0].anchors[0].p;
        let mut params = json!({"id": g.0, "anchor": 0, "to": "smooth"});
        if let Some(at) = at {
            params["at"] = json!(at);
        }
        s.execute("object.blend.spine.convertAnchor", &params).unwrap();
        let path = spec(&s, g).spine.unwrap();
        let sp = &path.subpaths[0];
        let (start, end) = (sp.anchors[0], sp.anchors[sp.anchors.len() - 1]);
        assert!(!sp.closed && start.has_in() && start.has_out(), "at {at:?}: {start:?}");
        assert_eq!((start.p, end.p), (at.map_or(first, |[x, y]| Point::new(x, y)), first));
        for (of_start, of_end) in [(start.h_in - start.p, end.h_in - end.p), (start.h_out - start.p, end.h_out - end.p)] {
            assert!((of_start - of_end).hypot() < 1e-9, "at {at:?}: {start:?} {end:?}");
        }
        // The handles lie on one line through the point.
        let (h_in, h_out) = (start.h_in - start.p, start.h_out - start.p);
        assert!(h_in.cross(h_out).abs() < 1e-6 && h_in.dot(h_out) < 0.0, "at {at:?}: {start:?}");
    }

    // Both neighbors are the same point here, so each end curves into its own segment.
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 C0 0 150 -50 200 0 C150 50 0 0 0 0 Z"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    s.execute("object.blend.spine.convertAnchor", &json!({"id": g.0, "anchor": 0, "to": "smooth"})).unwrap();
    let path = spec(&s, g).spine.unwrap();
    let ends = &path.subpaths[0].anchors;
    assert!(ends[0].has_out() && ends[ends.len() - 1].has_in(), "{ends:?}");
}

/// Held Space moves the first point of a closed spine away from the end that shapes the closing
/// segment. With the handles of several anchors hidden, both show the handles the drag shapes.
#[test]
fn space_dragging_the_first_point_of_a_closed_spine_shows_the_handles_of_both_ends() {
    use vectorcraft_tools::{Mods, Overlay, PointerEvent, PointerKind};

    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..ViewInfo::default() };
    let space = Mods { space: true, ..Mods::default() };
    let mut s = session();
    s.prefs.show_handles_multiple_anchors = false;
    let (_, _, g) = blend(&mut s);
    let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L200 0 L100 100 Z"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let first = spec(&s, g).spine.unwrap().subpaths[0].anchors[0].p;
    s.select_tool("anchorPoint", view).unwrap();
    let handles = |s: &mut Session| -> Vec<Point> {
        s.overlays(view).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect()
    };
    let near = |got: Vec<Point>, want: &[(f64, f64)]| {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (p, (x, y)) in got.iter().zip(want) {
            assert!(p.distance(Point::new(first.x + x, first.y + y)) < 1e-6, "{got:?}");
        }
    };
    s.pointer(&PointerEvent::new(PointerKind::Down, first.x, first.y), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, first.x + 40.0, first.y - 20.0), view).unwrap();
    near(handles(&mut s), &[(-40.0, 20.0), (40.0, -20.0)]);
    s.pointer(&PointerEvent::new(PointerKind::Drag, first.x + 60.0, first.y + 10.0).with_mods(space), view).unwrap();
    near(handles(&mut s), &[(-20.0, 50.0), (60.0, 10.0), (-40.0, 20.0), (40.0, -20.0)]);
}

/// Space held from the start of the drag moves the first point of a closed spine alone. The end it
/// leaves keeps its handles, which the drag has not shaped, and they stay hidden.
#[test]
fn moving_the_first_point_of_a_closed_spine_with_space_hides_the_handles_of_the_end_it_leaves() {
    use vectorcraft_tools::{Mods, Overlay, PointerEvent, PointerKind};

    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..ViewInfo::default() };
    let space = Mods { space: true, ..Mods::default() };
    let mut s = session();
    s.prefs.show_handles_multiple_anchors = false;
    let (_, _, g) = blend(&mut s);
    let anchors = json!([{"x": 0, "y": 0, "in": [-50, 20], "out": [50, -20]}, {"x": 200, "y": 0}, {"x": 100, "y": 100}]);
    let spine = id_of(&s.execute("path.create", &json!({"anchors": anchors, "closed": true})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let first = spec(&s, g).spine.unwrap().subpaths[0].anchors[0];
    s.select_tool("anchorPoint", view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, first.p.x, first.p.y).with_mods(space), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, first.p.x + 20.0, first.p.y + 30.0).with_mods(space), view).unwrap();
    let moved = spec(&s, g).spine.unwrap().subpaths[0].clone();
    assert!(!moved.closed);
    assert!(moved.anchors[0].p.distance(Point::new(first.p.x + 20.0, first.p.y + 30.0)) < 1e-9, "{moved:?}");
    let end = *moved.anchors.last().unwrap();
    for (got, want) in [(end.p, first.p), (end.h_in, first.h_in), (end.h_out, first.h_out)] {
        assert!(got.distance(want) < 1e-6, "{end:?}");
    }
    let shown: Vec<Point> = s.overlays(view).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect();
    assert!(shown.iter().all(|p| p.distance(end.h_in) > 1.0 && p.distance(end.h_out) > 1.0), "{shown:?}");
}

/// The closing segment of a closed spine takes the incoming handle of the first point, which can
/// bend it past the canvas. The edit is refused, on a blend that is not selected too.
#[test]
fn shaping_the_first_point_of_a_closed_spine_keeps_the_closing_segment_within_the_canvas() {
    let mut s = session();
    let (_, _, g) = blend(&mut s);
    let spine = id_of(&s.execute("path.create", &json!({"d": "M-3999900 0 L-3999800 0 L-3999900 100 Z"})).unwrap());
    s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let before = spec(&s, g);
    for selected in [vec![g.0], vec![]] {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        for (command, params) in [
            ("object.blend.spine.convertAnchor", json!({"id": g.0, "anchor": 0, "to": "smooth", "x": -3_998_900, "y": 0})),
            ("object.blend.spine.moveAnchor", json!({"id": g.0, "anchor": 0, "handle": "in", "x": -4_000_900, "y": 0})),
        ] {
            let error = s.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains("coordinates out of range"), "{command}, selected {selected:?}: {error}");
            assert_eq!(spec(&s, g), before, "{command}, selected {selected:?}");
        }
    }
}

#[test]
fn moving_the_first_spine_points_incoming_handle_with_at_shapes_the_closing_segment() {
    let at = Point::new(20.0, 30.0);
    for handle in [Point::new(40.0, -20.0), at] {
        let mut s = session();
        let (a, b, g) = blend(&mut s);
        let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L200 0 L100 100 Z"})).unwrap());
        s.execute("select.set", &json!({"ids": [g.0, spine.0]})).unwrap();
        s.execute("object.blend.replaceSpine", &json!({})).unwrap();
        let first = spec(&s, g).spine.unwrap().subpaths[0].anchors[0].p;
        let last_key = center(&node(&s, b));
        let params = json!({"id": g.0, "anchor": 0, "handle": "in", "x": handle.x, "y": handle.y, "at": [at.x, at.y]});
        s.execute("object.blend.spine.moveAnchor", &params).unwrap();
        let path = spec(&s, g).spine.unwrap();
        let sp = &path.subpaths[0];
        let end = sp.anchors.last().unwrap();
        assert!(!sp.closed);
        assert_eq!(sp.anchors[0].p, at);
        assert_eq!(sp.anchors[0].h_in, handle);
        assert_eq!(end.p, first);
        assert_eq!(end.h_in, if handle == at { first } else { handle });
        assert!(center(&node(&s, a)).distance(at) < 1e-9);
        assert_eq!(center(&node(&s, b)), last_key);
    }
}
