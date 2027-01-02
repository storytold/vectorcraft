//! The tools plug-ins add: a gesture on the canvas ends as one undo step or as nothing, and what the
//! plug-in returns changes only what its tool may change.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_plugins::permissions::TRANSFORM_API;
use vectorcraft_plugins::wat as module;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

const ALL: &[&str] = &["doc.read", "doc.write", "ui.tool"];

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn session() -> Session {
    let mut s = Session::new();
    s.allow_plugin_grants_from_requests();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    s
}

fn manifest(id: &str, permissions: &[&str]) -> String {
    manifest_at(8, id, permissions)
}

/// The manifest of a tool written for plug-in API level `api`.
fn manifest_at(api: u32, id: &str, permissions: &[&str]) -> String {
    json!({
        "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": api, "kind": "tool", "toolGroup": "rectangle", "permissions": permissions,
    })
    .to_string()
}

fn install(s: &mut Session, wat: &str, permissions: &[&str]) -> Value {
    let data = vectorcraft_format::base64_encode(&wat::parse_str(wat).unwrap());
    run(s, "plugin.install", json!({"dataBase64": data, "grant": permissions, "replace": true}))
}

/// Installs tool plug-in `id` that answers each event in `answers` with its output and chooses it.
fn choose(s: &mut Session, id: &str, answers: &[(&str, &Value)]) {
    choose_at(s, 8, id, answers);
}

/// [`choose`] for a tool written for plug-in API level `api`.
fn choose_at(s: &mut Session, api: u32, id: &str, answers: &[(&str, &Value)]) {
    let texts: Vec<(&str, String)> = answers.iter().map(|(e, v)| (*e, v.to_string())).collect();
    let texts: Vec<(&str, &str)> = texts.iter().map(|(e, v)| (*e, v.as_str())).collect();
    install(s, &module::tool(&manifest_at(api, id, ALL), &texts), ALL);
    s.select_tool(&format!("plugin.{id}"), ViewInfo::default()).unwrap();
}

/// A closed triangle with its corner at `x`, `y`, as a plug-in returns it.
fn triangle(x: f64, y: f64) -> Value {
    json!({"path": {"subpaths": [{"closed": true, "anchors": [{"p": [x, y]}, {"p": [x + 30.0, y]}, {"p": [x, y + 40.0]}]}]}})
}

fn objects(list: &[Value]) -> Value {
    json!({"objects": list})
}

/// Sends a pointer event → the messages it shows.
fn send(s: &mut Session, kind: PointerKind, x: f64, y: f64) -> Vec<String> {
    let ui = s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
    ui.into_iter().filter_map(|r| if let UiRequest::Status(t) = r { Some(t) } else { None }).collect()
}

/// Press at 100, 100, drag to 150, 120 and release there → the messages shown.
fn gesture(s: &mut Session) -> Vec<String> {
    let mut said = send(s, PointerKind::Down, 100.0, 100.0);
    said.extend(send(s, PointerKind::Drag, 150.0, 120.0));
    said.extend(send(s, PointerKind::Up, 150.0, 120.0));
    said
}

/// Fails with the messages in `said`, those of an event or a gesture that has to work. A plug-in's
/// error is only shown, so without this a test fails later, at the path the plug-in did not draw.
#[track_caller]
fn works(said: Vec<String>) {
    assert!(said.is_empty(), "the tool said {said:?}");
}

/// The names of the active document's undo steps, oldest first.
pub(super) fn steps(s: &Session) -> Vec<String> {
    s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect()
}

/// The paths of the document in paint order.
fn paths(s: &Session) -> Vec<Node> {
    fn walk(nodes: &[std::sync::Arc<Node>], out: &mut Vec<Node>) {
        for n in nodes {
            if matches!(n.kind, NodeKind::Path { .. }) {
                out.push((**n).clone());
            }
            if let Some(children) = n.children() {
                walk(children, out);
            }
        }
    }
    let mut out = vec![];
    walk(&s.doc().unwrap().doc.layers, &mut out);
    out
}

fn selected(s: &Session) -> Vec<NodeId> {
    let st = s.doc().unwrap();
    st.selection.in_paint_order(&st.doc)
}

fn bounds(n: &Node) -> Rect {
    n.geometric_bounds().unwrap()
}

/// A 50 pt square at 100, 100.
fn square(s: &mut Session) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50}))["id"].as_u64().unwrap())
}

#[test]
fn a_gesture_is_one_undo_step_named_after_the_plugin() {
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let before = steps(&s);
    let nothing = json!({});
    let (first, last) = (objects(&[triangle(10.0, 10.0)]), objects(&[triangle(20.0, 20.0), triangle(200.0, 200.0)]));
    choose(&mut s, "engine.tool.step", &[("down", &nothing), ("drag", &first), ("up", &last)]);
    works(send(&mut s, PointerKind::Down, 100.0, 100.0));
    assert!(paths(&s).is_empty());
    works(send(&mut s, PointerKind::Drag, 150.0, 120.0));
    assert_eq!(paths(&s).len(), 1, "the drag previews what it returned");
    assert_eq!(steps(&s), before, "a preview is no step");
    works(send(&mut s, PointerKind::Up, 150.0, 120.0));
    let drawn = paths(&s);
    assert_eq!(drawn.iter().map(bounds).collect::<Vec<_>>(), [Rect::new(20.0, 20.0, 50.0, 60.0), Rect::new(200.0, 200.0, 230.0, 240.0)]);
    assert_eq!(steps(&s), [before.as_slice(), &["Ray".to_string()]].concat());
    let red = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}))["id"].as_u64().unwrap();
    let like = s.doc().unwrap().doc.node(NodeId(red)).unwrap().clone();
    assert_eq!(drawn[0].appearance, like.appearance, "in the current fill and stroke");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(paths(&s).is_empty() && steps(&s) == before, "one undo takes it all back");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(paths(&s), drawn, "redo doesn't run the plug-in again");
}

/// A pointer over the canvas with no button held runs a tool with `ui.hover`, which shows guides and
/// leaves the document, its history and the selection as they are.
#[test]
fn a_hover_shows_guides_and_changes_nothing() {
    let mut s = session();
    let id = square(&mut s);
    let permissions = [ALL, &["ui.hover"][..]].concat();
    let mut manifest: Value = serde_json::from_str(&manifest("engine.tool.hovers", &permissions)).unwrap();
    manifest["api"] = json!(vectorcraft_plugins::permissions::HOVER_API);
    let guide = json!({"guides": [{"points": [[0, 0], [9, 9]], "dashed": true}], "state": {"seen": 1}}).to_string();
    install(&mut s, &module::tool(&manifest.to_string(), &[("hover", guide.as_str()), ("hoverEnd", "{}")]), &permissions);
    s.select_tool("plugin.engine.tool.hovers", ViewInfo::default()).unwrap();
    let before = (steps(&s), selected(&s), s.doc().unwrap().revision);
    let guides = |s: &mut Session| {
        s.overlays(ViewInfo::default()).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Path { dashed: true, .. })).count()
    };
    assert!(send(&mut s, PointerKind::Move, 110.0, 110.0).is_empty() && !s.tool_busy());
    assert_eq!(guides(&mut s), 1);
    s.tool_hover_ended(ViewInfo::default());
    assert_eq!(guides(&mut s), 0);
    assert_eq!((steps(&s), selected(&s), s.doc().unwrap().revision), before);
    assert_eq!(selected(&s), [id]);
}

#[test]
fn the_plane_widget_press_clears_a_plugin_hover() {
    use vectorcraft_tools::distort::perspective::widget::WidgetPlace;
    use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.plane.set", json!({"plane": "left"}));
    let permissions = ["ui.tool", "ui.hover"];
    let id = "engine.tool.widget";
    let mut m: Value = serde_json::from_str(&manifest(id, &permissions)).unwrap();
    m["api"] = json!(vectorcraft_plugins::permissions::HOVER_API);
    let guide = r#"{"guides":[{"points":[[0,0],[9,9]],"dashed":true}]}"#;
    install(&mut s, &module::tool(&m.to_string(), &[("hover", guide)]), &permissions);
    let view = ViewInfo::default();
    s.select_tool(&format!("plugin.{id}"), view).unwrap();
    send(&mut s, PointerKind::Move, 110.0, 110.0);
    let shows_guide = |s: &mut Session| s.overlays(view).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Path { dashed: true, .. }));
    assert!(shows_guide(&mut s));

    let d = &s.doc().unwrap().doc;
    let place = WidgetPlace { screen: view.screen.as_ref(), corner: s.prefs.perspective_widget.position };
    let (faces, _) = PerspectiveGrid::current(d).widget_at(d, 1.0 / view.zoom, place);
    let (_, face) = faces.into_iter().find(|(plane, _)| *plane == Plane::Right).unwrap();
    let x = face.iter().map(|p| p.x).sum::<f64>() / 4.0;
    let y = face.iter().map(|p| p.y).sum::<f64>() / 4.0;
    s.pointer(&PointerEvent::new(PointerKind::Down, x, y), view).unwrap();
    assert_eq!(PerspectiveGrid::current(&s.doc().unwrap().doc).plane, Plane::Right);
    assert!(!shows_guide(&mut s));
    s.pointer(&PointerEvent::new(PointerKind::Up, x, y), view).unwrap();
}

#[test]
fn the_new_objects_are_selected_unless_the_preference_says_not() {
    let mut s = session();
    let old = square(&mut s);
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.selects", &[("down", &json!({})), ("drag", &drawn), ("up", &drawn)]);
    works(gesture(&mut s));
    let new = paths(&s).last().unwrap().id;
    assert_eq!(selected(&s), [new]);
    run(&mut s, "select.set", json!({"ids": [old.0]}));
    s.prefs.select_newly_drawn_objects = false;
    works(gesture(&mut s));
    assert_eq!(paths(&s).len(), 3);
    assert_eq!(selected(&s), [old]);
}

/// A gesture longer than the app's 200 ms for each event still draws in a test build, as on a loaded
/// machine. A release whose time runs out takes the preview back, and [`works`] fails with the plug-in's error.
#[test]
fn a_gesture_that_runs_out_of_time_shows_why() {
    use vectorcraft_plugins::TIME_BUDGET;
    use vectorcraft_plugins::steady::{EVENT_WALL_TIME_MS, with_time_passed};
    let mut s = session();
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.slow", &[("down", &json!({})), ("drag", &drawn), ("up", &drawn)]);
    works(with_time_passed(EVENT_WALL_TIME_MS / 2, || gesture(&mut s)));
    let (art, before) = (paths(&s), steps(&s));
    assert_eq!(art.len(), 1);
    works(send(&mut s, PointerKind::Down, 100.0, 100.0));
    works(send(&mut s, PointerKind::Drag, 150.0, 120.0));
    assert_eq!(paths(&s).len(), 2, "the preview");
    let said = with_time_passed(EVENT_WALL_TIME_MS, || send(&mut s, PointerKind::Up, 150.0, 120.0));
    assert!(said.len() == 1 && said[0].contains(TIME_BUDGET), "{said:?}");
    assert!(paths(&s) == art && steps(&s) == before, "the preview is taken back");
    let failed = vectorcraft_testkit::catch_quiet(|| works(said)).unwrap_err();
    assert!(failed.contains(TIME_BUDGET), "{failed}");
}

/// Changing an object keeps what the plug-in left out of it, and a transform it computed shows in
/// the measured geometry.
#[test]
fn a_gesture_changes_the_object_it_was_given() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "color": "#336699"}));
    let was = s.doc().unwrap().doc.node(id).unwrap().clone();
    let turned = json!({"id": id.0, "path": {"subpaths": [{"closed": true, "anchors": [{"p": [125, 75]}, {"p": [175, 125]}, {"p": [125, 175]}, {"p": [75, 125]}]}]}});
    let changed = objects(&[turned]);
    choose(&mut s, "engine.tool.changes", &[("down", &json!({})), ("drag", &changed), ("up", &changed)]);
    let before = steps(&s).len();
    works(gesture(&mut s));
    let now = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert_eq!(bounds(&now), Rect::new(75.0, 75.0, 175.0, 175.0));
    assert_eq!(now.appearance, was.appearance, "its paint stays");
    assert_eq!((paths(&s).len(), steps(&s).len()), (1, before + 1));
    // The same objects again change nothing, so they make no step.
    works(gesture(&mut s));
    assert_eq!(steps(&s).len(), before + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap(), &was);
}

#[test]
fn escape_undo_and_a_tool_switch_keep_nothing() {
    let mut s = session();
    square(&mut s);
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.cancels", &[("down", &drawn), ("drag", &drawn), ("up", &drawn)]);
    let (art, before) = (paths(&s), steps(&s));
    let view = ViewInfo::default();
    type End = fn(&mut Session, ViewInfo);
    let ends: [(&str, End); 2] = [
        ("Escape", |s, view| drop(s.tool_key(ToolKey::Escape, Mods::default(), view).unwrap())),
        ("another tool", |s, view| s.select_tool("selection", view).unwrap()),
    ];
    for (how, end) in ends {
        s.select_tool("plugin.engine.tool.cancels", view).unwrap();
        works(send(&mut s, PointerKind::Down, 100.0, 100.0));
        works(send(&mut s, PointerKind::Drag, 150.0, 120.0));
        assert_eq!(paths(&s).len(), 2, "{how}");
        end(&mut s, view);
        assert_eq!(paths(&s), art, "{how}");
        send(&mut s, PointerKind::Up, 150.0, 120.0);
        assert!(paths(&s) == art && steps(&s) == before, "{how}: the release keeps nothing");
    }
}

/// A command from outside that edits the document or moves its history ends the gesture at once: the
/// preview goes, the command keeps its own effect and the rest of the drag does nothing.
#[test]
fn an_outside_edit_ends_the_gesture_at_once() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "object.move", json!({"ids": [id.0], "dx": 5, "dy": 0}));
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.outside", &[("down", &drawn), ("drag", &drawn), ("up", &drawn)]);
    let press = |s: &mut Session| {
        works(send(s, PointerKind::Down, 100.0, 100.0));
        works(send(s, PointerKind::Drag, 150.0, 120.0));
        assert!(s.tool_busy() && s.in_interaction());
    };
    let release = |s: &mut Session| {
        works(send(s, PointerKind::Drag, 160.0, 120.0));
        works(send(s, PointerKind::Up, 160.0, 120.0));
    };
    let moved = steps(&s);
    press(&mut s);
    run(&mut s, "edit.undo", json!({}));
    assert!(!s.tool_busy() && !s.in_interaction());
    assert_eq!((paths(&s).len(), steps(&s).len()), (1, moved.len() - 1), "Undo takes back the step before the gesture");
    release(&mut s);
    assert_eq!(steps(&s).len(), moved.len() - 1);
    press(&mut s);
    run(&mut s, "edit.redo", json!({}));
    assert!(!s.tool_busy() && !s.in_interaction());
    assert_eq!((paths(&s).len(), steps(&s)), (1, moved.clone()), "the step to redo was kept");
    release(&mut s);
    assert_eq!(steps(&s), moved);

    press(&mut s);
    run(&mut s, "object.move", json!({"ids": [id.0], "dx": 5, "dy": 0}));
    assert!(!s.tool_busy() && !s.in_interaction());
    assert_eq!((paths(&s).len(), steps(&s).len()), (1, moved.len() + 1), "the edit stays and the preview goes");
    release(&mut s);
    assert_eq!((paths(&s).len(), steps(&s).len()), (1, moved.len() + 1));
    // A command that edits nothing leaves it.
    press(&mut s);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert!(s.tool_busy() && s.in_interaction() && paths(&s).len() == 2);
    release(&mut s);
    assert_eq!((paths(&s).len(), steps(&s).len()), (2, moved.len() + 2));
    // The object a command draws stays selected.
    press(&mut s);
    let new = square(&mut s);
    assert!(!s.tool_busy() && !s.in_interaction());
    assert_eq!(selected(&s), [new]);
    release(&mut s);
    assert_eq!((paths(&s).len(), selected(&s)), (3, vec![new]));
}

/// A plug-in that stops, or returns what the document can't take, ends the gesture: the preview is
/// taken back, the reason shows and the document stays as it was.
#[test]
fn a_failure_on_any_event_takes_the_gesture_back_and_shows_why() {
    let mut s = session();
    let locked = square(&mut s);
    let hidden = square(&mut s);
    run(&mut s, "object.lock", json!({"ids": [locked.0]}));
    run(&mut s, "object.hide", json!({"ids": [hidden.0]}));
    let drawn = objects(&[triangle(10.0, 10.0)]);
    let far = objects(&[triangle(9.0e6, 10.0)]);
    // The plug-in's output is well formed, so only `plugin.toolEdit` refuses it.
    let mut unknown_effect = triangle(10.0, 10.0);
    unknown_effect["effects"] = json!([{"id": "no.such.effect"}]);
    let cases = [
        (objects(&[unknown_effect]), "no such effect"),
        (json!({"error": "Drag farther."}), "Ray: Drag farther."),
        (far, "Ray"),
        (objects(&[json!({"id": locked.0, "opacity": 0.5})]), "not given"),
        (objects(&[json!({"id": hidden.0, "opacity": 0.5})]), "not given"),
        (objects(&[json!({"id": 999_999, "opacity": 0.5})]), "not given"),
        (json!({"commands": [{"command": "select.all"}]}), "Ray"),
        (json!({"objects": 3}), "Ray"),
    ];
    for (bad, says) in &cases {
        for on_release in [false, true] {
            let (drag, up) = if on_release { (&drawn, bad) } else { (bad, &drawn) };
            choose(&mut s, "engine.tool.fails", &[("down", &drawn), ("drag", drag), ("up", up)]);
            let before = (s.doc().unwrap().doc.layers.clone(), steps(&s));
            works(send(&mut s, PointerKind::Down, 100.0, 100.0));
            let mut said = send(&mut s, PointerKind::Drag, 150.0, 120.0);
            assert_eq!(said.is_empty(), on_release, "{bad}: {said:?}");
            said.extend(send(&mut s, PointerKind::Up, 150.0, 120.0));
            assert!(said.len() == 1 && said[0].contains(says), "{bad}: {said:?}");
            assert_eq!((s.doc().unwrap().doc.layers.clone(), steps(&s)), before, "{bad}");
        }
    }
}

/// The anchors picked on an object a gesture changed stay picked, so the next gesture is given them
/// too, also after one that changed nothing.
#[test]
fn a_gesture_keeps_the_picked_anchors() {
    let mut s = session();
    let id = square(&mut s);
    choose(&mut s, "engine.tool.picks", &[("down", &json!({}))]);
    run(&mut s, "select.anchors", json!({"id": id.0, "anchors": [[0, 1]]}));
    for added in [1, 0] {
        let was = steps(&s).len();
        run(&mut s, "plugin.toolEdit", json!({"id": "engine.tool.picks", "objects": [{"id": id.0, "opacity": 0.5}]}));
        assert_eq!(steps(&s).len(), was + added);
        assert_eq!(s.doc().unwrap().selection.anchors.get(&id), Some(&[(0, 1)].into()));
    }
}

/// A 3D effect in a tool's objects takes a graphic of a symbol the document has, and one that names
/// a symbol it lacks refuses the gesture's objects.
#[test]
fn a_tools_3d_graphics_name_symbols_of_the_document() {
    let mut s = session();
    let id = square(&mut s);
    run(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [id.0]}));
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.graphics", &[("down", &drawn), ("up", &drawn)]);
    let solid = |symbol: &str| {
        let mut o = triangle(200.0, 200.0);
        o["effects"] = json!([{"id": "threeD.extrude", "params": {"graphics": [{"symbol": symbol}]}}]);
        json!({"id": "engine.tool.graphics", "objects": [o]})
    };
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("plugin.toolEdit", &solid("Gone")).unwrap_err().to_string();
    assert!(e.contains("objects[0].effects") && e.contains("no symbol named `Gone`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    let made = run(&mut s, "plugin.toolEdit", solid("Mark"));
    let n = s.doc().unwrap().doc.node(NodeId(made["ids"][0].as_u64().unwrap())).unwrap();
    assert_eq!(n.appearance.effects[0].params["graphics"][0]["symbol"], "Mark");
    // With the symbol gone, a tool may still copy that object.
    s.edit("Set up", |d, _| {
        d.symbols.clear();
        Ok(())
    })
    .unwrap();
    let copy = run(&mut s, "plugin.toolEdit", solid("Mark"));
    let n = s.doc().unwrap().doc.node(NodeId(copy["ids"][0].as_u64().unwrap())).unwrap();
    assert_eq!(n.appearance.effects[0].params["graphics"][0]["symbol"], "Mark");
}

/// A tool may give a new object the gradient of an object it was given and left out of its output,
/// with a contour distance no command sets; a distance no object has refuses the output.
#[test]
fn a_tool_copies_the_gradient_of_an_object_it_leaves_as_it_is() {
    use vectorcraft_color::{ContourGradient, Gradient, GradientKind, GradientPaint, Paint};
    let mut s = session();
    let id = square(&mut s);
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.copies", &[("down", &drawn), ("up", &drawn)]);
    let contour = |distance: f64| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Gradient::default() });
        g.contour = Some(ContourGradient { distance, ..ContourGradient::default() });
        Paint::Gradient(Box::new(g))
    };
    s.edit("Set up", |d, _| {
        if let Some(n) = d.node_mut(id) {
            n.appearance.set_fill(contour(0.0));
        }
        Ok(())
    })
    .unwrap();
    let with = |distance: f64| {
        let mut o = triangle(200.0, 200.0);
        o["fills"] = json!([contour(distance)]);
        json!({"id": "engine.tool.copies", "objects": [o]})
    };
    let made = run(&mut s, "plugin.toolEdit", with(0.0));
    let n = s.doc().unwrap().doc.node(NodeId(made["ids"][0].as_u64().unwrap())).unwrap();
    assert_eq!(n.appearance.fill_paint(), contour(0.0));
    let e = s.execute("plugin.toolEdit", &with(-1.0)).unwrap_err().to_string();
    assert!(e.contains("objects[0].fills[0].contour.distance"), "{e}");
}

/// An object locked or hidden through its layer, or one a command outside locked since the press,
/// can't be changed by the command either.
#[test]
fn the_command_refuses_what_the_tool_may_not_change() {
    let mut s = session();
    let id = square(&mut s);
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.command", &[("down", &drawn), ("up", &drawn)]);
    let change = json!({"id": "engine.tool.command", "objects": [{"id": id.0, "opacity": 0.5}]});
    run(&mut s, "plugin.toolEdit", change.clone());
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "object.lock", json!({"ids": [id.0]}));
    let before = steps(&s);
    let refused = s.execute("plugin.toolEdit", &change).unwrap_err().to_string();
    assert!(refused.contains("locked"), "{refused}");
    for (p, says) in [
        (json!({"objects": []}), "`id`"),
        (json!({"id": "engine.tool.none", "objects": []}), "engine.tool.none"),
        (json!({"id": "engine.tool.command"}), "`objects`"),
        (json!({"id": "engine.tool.command", "objects": {}}), "`objects`"),
        (json!({"id": "engine.tool.command", "objects": [{"id": id.0, "opactiy": 0.5}]}), "no `opactiy`"),
    ] {
        let e = s.execute("plugin.toolEdit", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
    install(&mut s, &module::tool(&manifest("engine.tool.reader", &["doc.read", "ui.tool"]), &[("down", "{}")]), &["doc.read", "ui.tool"]);
    let e = s.execute("plugin.toolEdit", &json!({"id": "engine.tool.reader", "objects": [triangle(0.0, 0.0)]})).unwrap_err().to_string();
    assert!(e.contains("doc.write"), "{e}");
    assert_eq!(steps(&s), before);
    run(&mut s, "plugin.toolEdit", json!({"id": "engine.tool.command", "objects": []}));
    assert_eq!(steps(&s), before, "no objects change nothing");
}

/// Selects a group that holds a square and a group of type, an image and a symbol instance → the
/// outer group, and the four objects inside.
fn nested_group(s: &mut Session) -> (NodeId, Vec<NodeId>) {
    let id = |v: Value| v["id"].as_u64().unwrap();
    let seed = id(run(s, "shape.rectangle", json!({"x": 0, "y": 300, "width": 20, "height": 10})));
    run(s, "symbol.new", json!({"name": "Mark", "ids": [seed]}));
    let symbol = id(run(s, "symbol.place", json!({"name": "Mark", "x": 60, "y": 60})));
    let text = id(run(s, "text.create", json!({"x": 120, "y": 80, "text": "Turn"})));
    let image = s
        .edit("Place", |d, _| {
            let id = d.alloc_id();
            let im = vectorcraft_doc::ImageObject {
                key: "pic".into(),
                width: 4,
                height: 2,
                xf: craft_geom::Affine::translate((160.0, 40.0)) * craft_geom::Affine::scale(10.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
            Ok(id.0)
        })
        .unwrap();
    let square = square(s).0;
    let inner = id(run(s, "object.group", json!({"ids": [symbol, text, image]})));
    let outer = id(run(s, "object.group", json!({"ids": [inner, square]})));
    assert_eq!(selected(s), [NodeId(outer)]);
    (NodeId(outer), [symbol, text, image, square].map(NodeId).to_vec())
}

/// The boxes of the objects `ids`.
fn boxes(s: &Session, ids: &[NodeId]) -> Vec<Rect> {
    let d = &s.doc().unwrap().doc;
    ids.iter().map(|id| d.bounds_of(&[*id], false).unwrap()).collect()
}

/// Are the boxes `a` and `b` the same but for rounding?
fn same_boxes(a: &[Rect], b: &[Rect]) -> bool {
    let near = |a: &Rect, b: &Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6);
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(a, b))
}

/// A tool turns a group inside a group with type, an image and a symbol instance, though it is given
/// none of them as an object: every one turns, the groups stay, and it is one undo step that
/// Transform Again repeats, also when the canvas draws only the release.
#[test]
fn a_transform_turns_the_whole_selection() {
    let turn = json!({"transform": {"matrix": [0, 1, -1, 0, 200, 0]}});
    // A quarter turn about (100, 100).
    let turned = |boxes: &[Rect]| boxes.iter().map(|r| Rect::new(200.0 - r.y1, r.x0, 200.0 - r.y0, r.x1)).collect::<Vec<_>>();
    for real_time in [true, false] {
        let mut s = session();
        run(&mut s, "prefs.set", json!({"key": "realTimeDrawing", "value": real_time}));
        let (outer, inside) = nested_group(&mut s);
        choose_at(&mut s, TRANSFORM_API, "engine.tool.turns", &[("down", &json!({})), ("drag", &turn), ("up", &turn)]);
        let (before, was, layers) = (steps(&s), boxes(&s, &inside), s.doc().unwrap().doc.layers.clone());
        send(&mut s, PointerKind::Down, 390.0, 390.0);
        send(&mut s, PointerKind::Drag, 380.0, 390.0);
        assert!(same_boxes(&boxes(&s, &inside), &if real_time { turned(&was) } else { was.clone() }));
        assert_eq!(steps(&s), before, "a preview is no step");
        assert!(send(&mut s, PointerKind::Up, 380.0, 390.0).is_empty());
        assert!(same_boxes(&boxes(&s, &inside), &turned(&was)), "{:?} from {was:?}", boxes(&s, &inside));
        assert_eq!(steps(&s), [before.as_slice(), &["Ray".to_string()]].concat());
        let doc = s.doc().unwrap().doc.clone();
        let kept = inside.iter().filter(|id| doc.ancestry(**id).is_some_and(|a| a.contains(&outer))).count();
        assert_eq!((kept, selected(&s)), (4, vec![outer]), "still in the group");
        run(&mut s, "object.transformAgain", json!({}));
        assert!(same_boxes(&boxes(&s, &inside), &turned(&turned(&was))));
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((s.doc().unwrap().doc.layers.clone(), steps(&s)), (layers, before));
    }
}

/// With `copy` the selection stays and a transformed copy of it is selected; an answer without a
/// transform takes the copy back.
#[test]
fn a_transform_of_a_copy_leaves_the_selection_where_it_is() {
    let mut s = session();
    let id = square(&mut s);
    let copy = json!({"transform": {"matrix": [1, 0, 0, 1, 80, 0], "copy": true}});
    choose_at(&mut s, TRANSFORM_API, "engine.tool.copies.all", &[("down", &json!({})), ("drag", &copy), ("key", &json!({})), ("up", &copy)]);
    send(&mut s, PointerKind::Down, 390.0, 390.0);
    send(&mut s, PointerKind::Drag, 380.0, 390.0);
    assert_eq!(paths(&s).len(), 2);
    s.tool_key(ToolKey::Up, Mods::default(), ViewInfo::default()).unwrap();
    assert_eq!((paths(&s).len(), selected(&s)), (1, vec![id]));
    send(&mut s, PointerKind::Up, 380.0, 390.0);
    assert_eq!(paths(&s).iter().map(bounds).collect::<Vec<_>>(), [Rect::new(100.0, 100.0, 150.0, 150.0), Rect::new(180.0, 100.0, 230.0, 150.0)]);
    let copies = selected(&s);
    assert!(copies.len() == 1 && copies != [id], "the copy is selected: {copies:?}");
}

#[test]
fn a_plugin_named_move_keeps_its_undo_label_when_it_copies() {
    let mut s = session();
    square(&mut s);
    let before = steps(&s);
    let id = "engine.tool.named.move";
    let mut manifest: Value = serde_json::from_str(&manifest_at(TRANSFORM_API, id, ALL)).unwrap();
    manifest["name"] = json!("Move");
    let copy = r#"{"transform":{"matrix":[1,0,0,1,80,0],"copy":true}}"#;
    install(&mut s, &module::tool(&manifest.to_string(), &[("down", "{}"), ("drag", "{}"), ("up", copy)]), ALL);
    s.select_tool(&format!("plugin.{id}"), ViewInfo::default()).unwrap();

    assert!(gesture(&mut s).is_empty());
    assert_eq!(paths(&s).len(), 2);
    assert_eq!(steps(&s), [before.as_slice(), &["Move".to_string()]].concat());
}

#[test]
fn a_double_click_transforms_the_selection_in_one_step_without_doc_read() {
    let mut s = session();
    let square = square(&mut s);
    let before = steps(&s);
    let was = boxes(&s, &[square]);
    let id = "engine.tool.double.click.transform";
    let permissions = &["ui.tool", "doc.write"];
    let move_right = r#"{"transform":{"matrix":[1,0,0,1,80,0]}}"#;
    let answers = [("down", "{}"), ("up", "{}"), ("doubleClick", move_right)];
    install(&mut s, &module::tool(&manifest_at(TRANSFORM_API, id, permissions), &answers), permissions);
    s.select_tool(&format!("plugin.{id}"), ViewInfo::default()).unwrap();

    for _ in 0..2 {
        assert!(send(&mut s, PointerKind::Down, 390.0, 390.0).is_empty());
        assert!(send(&mut s, PointerKind::Up, 390.0, 390.0).is_empty());
    }
    assert_eq!(steps(&s), before);
    assert!(send(&mut s, PointerKind::DoubleClick, 390.0, 390.0).is_empty());
    assert_eq!(boxes(&s, &[square]), [Rect::new(180.0, 100.0, 230.0, 150.0)]);
    assert_eq!(selected(&s), [square]);
    assert_eq!(steps(&s), [before.as_slice(), &["Ray".to_string()]].concat());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((boxes(&s, &[square]), steps(&s)), (was, before));
}

/// A transform the document can't take ends the gesture with the reason, and after three in a row
/// the tool stops, also when the canvas draws only the release.
#[test]
fn a_transform_past_the_canvas_ends_the_gesture() {
    let far = json!({"transform": {"matrix": [4e6, 0, 0, 4e6, 0, 0]}});
    for real_time in [true, false] {
        let mut s = session();
        // An infinite canvas has no drawing area, and its coordinates end at 1e9: the transform takes the square past 1.2e9.
        run(&mut s, "document.setup", json!({"canvas": "infinite"}));
        run(&mut s, "prefs.set", json!({"key": "realTimeDrawing", "value": real_time}));
        run(&mut s, "shape.rectangle", json!({"x": 300, "y": 100, "width": 50, "height": 50}));
        choose_at(&mut s, TRANSFORM_API, "engine.tool.far", &[("down", &json!({})), ("drag", &far), ("up", &far)]);
        let before = (s.doc().unwrap().doc.layers.clone(), steps(&s));
        for _ in 0..vectorcraft_plugins::tool::MAX_FAILURES {
            let said = gesture(&mut s);
            assert!(said.len() == 1 && !said[0].contains("stopped"), "{said:?}");
            assert!(!s.tool_busy() && !s.in_interaction());
            assert_eq!((s.doc().unwrap().doc.layers.clone(), steps(&s)), before);
        }
        let said = send(&mut s, PointerKind::Down, 100.0, 100.0);
        assert!(said.len() == 1 && said[0].contains("stopped"), "{said:?}");
    }
}

/// A release whose transform takes the art off the drawing area is an error, which the window shows as a message. It
/// ends the gesture and changes nothing.
#[test]
fn a_release_off_the_drawing_area_is_an_error_and_ends_the_gesture() {
    let off = json!({"transform": {"matrix": [1, 0, 0, 1, 30_000, 0]}});
    let mut s = session();
    run(&mut s, "prefs.set", json!({"key": "realTimeDrawing", "value": false}));
    square(&mut s);
    choose_at(&mut s, TRANSFORM_API, "engine.tool.off", &[("down", &json!({})), ("drag", &off), ("up", &off)]);
    let before = (s.doc().unwrap().doc.layers.clone(), steps(&s));
    works(send(&mut s, PointerKind::Down, 100.0, 100.0));
    works(send(&mut s, PointerKind::Drag, 150.0, 120.0));
    let e = s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 120.0), ViewInfo::default()).unwrap_err();
    assert_eq!(e.to_string(), crate::OFF_DRAWING_AREA_ERR);
    assert!(!s.tool_busy() && !s.in_interaction());
    assert_eq!((s.doc().unwrap().doc.layers.clone(), steps(&s)), before);
}

#[test]
fn a_plugin_removed_or_replaced_mid_drag_ends_the_gesture() {
    let mut s = session();
    let drawn = objects(&[triangle(10.0, 10.0)]);
    let answers = [("down", &drawn), ("drag", &drawn), ("up", &drawn)];
    choose(&mut s, "engine.tool.gone", &answers);
    let before = steps(&s);
    let other = objects(&[triangle(70.0, 70.0)]);
    let texts = [("down", other.to_string()), ("drag", other.to_string()), ("up", other.to_string())].map(|(e, v)| (e, v));
    let texts: Vec<(&str, &str)> = texts.iter().map(|(e, v)| (*e, v.as_str())).collect();
    works(send(&mut s, PointerKind::Down, 100.0, 100.0));
    assert_eq!(paths(&s).len(), 1);
    install(&mut s, &module::tool(&manifest("engine.tool.gone", ALL), &texts), ALL);
    assert!(paths(&s).is_empty() && !s.tool_busy(), "the preview goes at once");
    let said = [send(&mut s, PointerKind::Drag, 150.0, 120.0), send(&mut s, PointerKind::Up, 150.0, 120.0)].concat();
    assert!(said.is_empty(), "{said:?}");
    assert!(paths(&s).is_empty() && steps(&s) == before);
    // The new module draws from the next press on.
    works(gesture(&mut s));
    assert_eq!(paths(&s).iter().map(bounds).collect::<Vec<_>>(), [Rect::new(70.0, 70.0, 100.0, 110.0)]);
    run(&mut s, "edit.undo", json!({}));
    works(send(&mut s, PointerKind::Down, 100.0, 100.0));
    run(&mut s, "plugin.remove", json!({"id": "engine.tool.gone"}));
    assert_eq!(s.tool_id(), "selection", "its tool is gone, so another one is active");
    send(&mut s, PointerKind::Up, 150.0, 120.0);
    assert!(paths(&s).is_empty() && steps(&s) == before);
}

#[test]
fn a_document_switched_mid_drag_keeps_both_documents_as_they_were() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.documents", &[("down", &drawn), ("drag", &drawn), ("up", &drawn)]);
    works(send(&mut s, PointerKind::Down, 100.0, 100.0));
    run(&mut s, "document.activate", json!({"index": 0}));
    send(&mut s, PointerKind::Drag, 150.0, 120.0);
    send(&mut s, PointerKind::Up, 150.0, 120.0);
    assert!(paths(&s).is_empty() && steps(&s).is_empty());
    run(&mut s, "document.activate", json!({"index": 1}));
    assert!(paths(&s).is_empty() && steps(&s).is_empty());
    works(gesture(&mut s));
    assert_eq!(paths(&s).len(), 1);
}

/// New art goes where the drawing mode puts it, and beside the object a gesture changed.
#[test]
fn new_objects_go_where_new_art_goes() {
    let mut s = session();
    let first = square(&mut s);
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.places", &[("down", &json!({})), ("drag", &drawn), ("up", &drawn)]);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "view.drawMode", json!({"mode": "behind"}));
    works(gesture(&mut s));
    assert_eq!(paths(&s).iter().position(|n| n.id == first), Some(1), "behind the square");
    run(&mut s, "select.set", json!({"ids": [first.0]}));
    run(&mut s, "view.drawMode", json!({"mode": "inside"}));
    works(gesture(&mut s));
    let d = &s.doc().unwrap().doc;
    let new = paths(&s).into_iter().map(|n| n.id).max_by_key(|id| id.0).unwrap();
    assert!(d.parent_of(new).is_some() && d.parent_of(new) == d.parent_of(first), "in the clip group of the square");
}

/// The tool is given what a filter is given: the objects near the gesture that can be edited, only
/// with `doc.read`, and with it the selection from API level 10 on.
#[test]
fn a_tool_reads_the_objects_near_it_only_with_the_permission() {
    let mut s = session();
    let near = square(&mut s);
    run(&mut s, "shape.rectangle", json!({"x": 300, "y": 300, "width": 50, "height": 50}));
    for (id, api, permissions, reads) in [
        ("engine.tool.reads", 8, ALL, true),
        ("engine.tool.reads.selection", TRANSFORM_API, ALL, true),
        ("engine.tool.blind", TRANSFORM_API, &["ui.tool"][..], false),
    ] {
        install(&mut s, &module::tool_keeping_input(&manifest_at(api, id, permissions)), permissions);
        let plugin = vectorcraft_plugins::registry::get(id).unwrap();
        let gesture = vectorcraft_plugins::tool::Gesture {
            kind: vectorcraft_plugins::tool::EventKind::Down,
            press: Point::new(110.0, 110.0),
            pos: Point::new(110.0, 110.0),
            shift: false,
            alt: false,
            cmd: false,
            pressure: 1.0,
            steps: [0, 0],
            tolerance: 4.0,
            moved: false,
        };
        let d = &s.doc().unwrap().doc;
        let params = serde_json::Map::new();
        let selected = vectorcraft_plugins::tool::SelectedArt::new(d, &[near], |_| false, None);
        let given = vectorcraft_plugins::tool::Given {
            gesture,
            state: &Value::Null,
            params: &params,
            objects: Some((d, &[near])),
            selection: None,
            selected: Some(&selected),
        };
        let kept = vectorcraft_plugins::tool::run(&plugin, &given).unwrap().state.unwrap();
        let listed = |list: Option<&Value>| list.map(|o| o.as_array().unwrap().iter().map(|o| o["id"].clone()).collect::<Vec<_>>());
        assert_eq!(listed(kept.get("objects")), reads.then(|| vec![json!(near.0)]), "{id}");
        assert_eq!(listed(kept.pointer("/selection/objects")), (reads && api >= TRANSFORM_API).then(|| vec![json!(near.0)]), "{id}");
    }
}

/// A plug-in removed while Cmd lends the press to a selection tool doesn't get its tool back.
#[test]
fn a_plugin_removed_while_its_tool_lends_a_press_stays_away() {
    let mut s = session();
    square(&mut s);
    choose(&mut s, "engine.tool.lends", &[("down", &json!({})), ("up", &json!({}))]);
    let cmd = Mods { cmd: true, ..Mods::default() };
    let send = |s: &mut Session, kind, x| s.pointer(&PointerEvent::new(kind, x, 120.0).with_mods(cmd), ViewInfo::default()).unwrap();
    send(&mut s, PointerKind::Down, 120.0);
    send(&mut s, PointerKind::Drag, 130.0);
    assert_eq!(s.tool_id(), "selection", "lent");
    run(&mut s, "plugin.remove", json!({"id": "engine.tool.lends"}));
    send(&mut s, PointerKind::Up, 130.0);
    assert_eq!(s.tool_id(), "selection");
}

/// A plug-in of another kind installed over the active tool's leaves the Selection tool active.
#[test]
fn a_filter_installed_over_the_active_tool_ends_it() {
    let mut s = session();
    let drawn = objects(&[triangle(10.0, 10.0)]);
    choose(&mut s, "engine.tool.filter", &[("down", &drawn), ("up", &drawn)]);
    install(&mut s, &module::tool(&manifest("engine.tool.filter", ALL), &[("down", "{}")]), ALL);
    assert_eq!(s.tool_id(), "plugin.engine.tool.filter", "a new version of the tool stays active");
    install(&mut s, &module::returning(&module::manifest("engine.tool.filter", "filter", "{}"), "{}"), &[]);
    assert_eq!(s.tool_id(), "selection");
    assert!(vectorcraft_tools::tool_info("plugin.engine.tool.filter").is_none());
}

/// `plugin.list` tells an icon the plug-in draws from a named one, and `plugin.install` refuses a
/// drawing the host doesn't draw and names what is wrong with it.
#[test]
fn a_tools_own_icon_is_listed_and_a_bad_one_is_not_installed() {
    let mut s = session();
    let module = |svg: Option<&str>| {
        let mut m: Value = serde_json::from_str(&manifest("engine.tool.icon", ALL)).unwrap();
        m["icon"] = json!("star");
        if let Some(svg) = svg {
            m["iconSvg"] = json!(svg);
        }
        vectorcraft_format::base64_encode(&wat::parse_str(module::tool(&m.to_string(), &[("down", "{}")])).unwrap())
    };
    let named = run(&mut s, "plugin.install", json!({"dataBase64": module(None), "grant": ALL}));
    assert_eq!((&named["icon"], &named["ownIcon"]), (&json!("star"), &json!(false)));
    let script = module(Some("<svg viewBox='0 0 24 24'><script>1</script></svg>"));
    let refused = s.execute("plugin.install", &json!({"dataBase64": script, "grant": ALL, "replace": true})).unwrap_err().to_string();
    assert!(refused.contains("`iconSvg`: `<script>` is not allowed"), "{refused}");
    assert_eq!(vectorcraft_tools::tool_info("plugin.engine.tool.icon").unwrap().icon, "star", "the installed one stays");
    let drawn = module(Some("<svg viewBox='0 0 24 24'><circle cx='12' cy='12' r='9' fill='teal'/></svg>"));
    let own = run(&mut s, "plugin.install", json!({"dataBase64": drawn, "grant": ALL, "replace": true}));
    assert_eq!((&own["icon"], &own["ownIcon"]), (&json!("plugin.engine.tool.icon"), &json!(true)));
}

/// `plugin.install` refuses a tool until its permissions are granted, and `plugin.run` doesn't run it.
#[test]
fn a_script_chooses_a_plugins_tool_by_its_name_and_a_built_in_one_first() {
    let mut s = session();
    // By plug-in id, "names.a" and "names.b" come before "names.c".
    for (id, name) in
        [("names.a", "Adobe Pen Tool"), ("names.b", "Trail (Plug-in)"), ("names.c", "Trail"), ("names.d", "plugin.names.c"), ("names.e", "Star")]
    {
        let mut m: Value = serde_json::from_str(&manifest(id, ALL)).unwrap();
        m["name"] = json!(name);
        install(&mut s, &module::tool(&m.to_string(), &[("down", "{}")]), ALL);
    }
    for (name, tool) in [
        ("Trail", "plugin.names.c"),
        ("Trail (Plug-in)", "plugin.names.c"),
        ("Trail (Plug-in) (Plug-in)", "plugin.names.b"),
        ("plugin.names.c", "plugin.names.c"),
        ("plugin.names.c (Plug-in)", "plugin.names.d"),
        ("Adobe Pen Tool", "pen"),
        ("Adobe Pen Tool (Plug-in)", "plugin.names.a"),
        ("Star Tool", "star"),
        ("Star (Plug-in)", "plugin.names.e"),
    ] {
        s.select_tool("selection", ViewInfo::default()).unwrap();
        run(&mut s, "script.run", json!({"source": format!("app.selectTool({});", json!(name)), "name": "t.js"}));
        assert_eq!(s.tool_id(), tool, "{name}");
    }
}

#[test]
fn a_tool_is_installed_with_its_permissions_and_is_no_filter() {
    let mut s = session();
    let data = vectorcraft_format::base64_encode(&wat::parse_str(module::tool(&manifest("engine.tool.asks", ALL), &[("down", "{}")])).unwrap());
    let refused = s.execute("plugin.install", &json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap_err().to_string();
    assert!(refused.contains("ui.tool"), "{refused}");
    assert!(vectorcraft_tools::tool_info("plugin.engine.tool.asks").is_none());
    let info = run(&mut s, "plugin.install", json!({"dataBase64": data, "grant": ALL}));
    assert_eq!((&info["tool"], &info["toolGroup"]), (&json!("plugin.engine.tool.asks"), &json!("rectangle")));
    let listed = run(&mut s, "plugin.list", json!({}));
    assert!(listed["plugins"].as_array().unwrap().iter().any(|p| p["id"] == "engine.tool.asks" && p["kind"] == "tool"));
    let e = s.execute("plugin.run", &json!({"id": "engine.tool.asks"})).unwrap_err().to_string();
    assert!(e.contains("tool.select"), "{e}");
}
