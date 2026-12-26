//! Gradient mesh points picked with one of the tools that pick them (the Mesh tool, Direct
//! Selection, the Lasso, the Polygonal Lasso) stay picked when another of them is chosen, or lent
//! for a Cmd-click, so a fill color then recolors just them.

use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

include!("support/mesh_picks.rs");

/// A drag that starts over when a modifier changes (an artboard's move becomes a copy, a handle's
/// scale a distortion, a ruler guide leaves the canvas and comes back) does not join a preview a
/// panel opened after the drag's own interaction ended. The next press opens an interaction of its own, and
/// so does the same press once the panel's preview is closed.
#[test]
fn an_ended_drag_that_starts_over_leaves_a_later_preview_alone() {
    let v = ViewInfo::default();
    let (alt, cmd) = (Mods { alt: true, ..Mods::default() }, Mods { cmd: true, ..Mods::default() });
    for gesture in ["artboard", "freeTransform", "ruler guide"] {
        for (real_time, closed_first) in [(true, false), (false, false), (true, true), (false, true)] {
            let at = format!("{gesture}, real time {real_time}, panel closed first {closed_first}");
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            s.prefs.real_time_drawing = real_time;
            let mut rect =
                |x: i32, w: i32| s.execute("shape.rectangle", &json!({"x": x, "y": x, "width": w, "height": w})).unwrap()["id"].as_u64().unwrap();
            let (other, dragged) = (rect(300, 20), rect(100, 50));
            let guide = gesture == "ruler guide";
            let (start, mods) = match gesture {
                "artboard" => (50.0, alt),
                _ => (150.0, cmd),
            };
            s.execute("select.set", &json!({"ids": [dragged]})).unwrap();
            if !guide {
                s.select_tool(gesture, v).unwrap();
            }
            let send = |s: &mut Session, kind: PointerKind, d: f64, mods: Mods, on_canvas: bool| {
                let ev = PointerEvent::new(kind, start + d, start + d).with_mods(mods);
                if guide { s.ruler_guide(true, &ev, on_canvas, v).unwrap() } else { drop(s.pointer(&ev, v).unwrap()) }
            };
            if !guide {
                send(&mut s, PointerKind::Down, 0.0, Mods::default(), true);
            }
            send(&mut s, PointerKind::Drag, 10.0, Mods::default(), true);
            send(&mut s, PointerKind::Drag, 20.0, Mods::default(), true);
            assert!(s.interaction_joined_by_tool(), "{at}: the drag is under way");
            s.commit_interaction().unwrap();

            let opened = panel_move(&mut s, other);
            let (shown, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
            let joined = |s: &Session| s.doc().unwrap().interaction.as_ref().map(|it| (it.id, it.tool_joined));
            // The modifier changes, or the guide leaves the canvas and comes back.
            let restart = |s: &mut Session| {
                if guide {
                    send(s, PointerKind::Drag, 25.0, Mods::default(), false);
                }
                send(s, PointerKind::Drag, 30.0, if guide { Mods::default() } else { mods }, true);
            };
            restart(&mut s);
            if closed_first {
                s.commit_interaction().unwrap();
                assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{at}: the panel's move is one step");
                if !guide {
                    send(&mut s, PointerKind::Drag, 35.0, Mods::default(), true);
                }
                restart(&mut s);
                assert!(s.interaction_joined_by_tool(), "{at}: the drag has its own interaction again");
                send(&mut s, PointerKind::Up, 30.0, if guide { Mods::default() } else { mods }, true);
                assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "{at}: the drag is a step of its own");
                continue;
            }
            assert_eq!(joined(&s), Some((opened, false)), "{at}: the restarted drag does not join the panel's preview");
            send(&mut s, PointerKind::Drag, 40.0, if guide { Mods::default() } else { mods }, true);
            send(&mut s, PointerKind::Up, 40.0, if guide { Mods::default() } else { mods }, true);
            assert_eq!(joined(&s), Some((opened, false)), "{at}: the release does not close the panel's preview");
            let d = s.doc().unwrap();
            assert_eq!((&d.doc.layers, &d.doc.artboards), (&shown.layers, &shown.artboards), "{at}: the panel's preview stays as it was");
            assert_eq!(d.history.undo.len(), undo, "{at}: nothing is committed");
            s.commit_interaction().unwrap();

            // The next drag starts on the center of the object the panel moved.
            let center = 340.0 - start;
            if !guide {
                send(&mut s, PointerKind::Down, center, Mods::default(), true);
            }
            send(&mut s, PointerKind::Drag, center + 20.0, Mods::default(), true);
            send(&mut s, PointerKind::Up, center + 20.0, Mods::default(), true);
            assert!(s.doc().unwrap().interaction.is_none(), "{at}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "{at}: the next drag is one step");
        }
    }
}

/// A new ruler guide that leaves the canvas closes its drag. A preview a panel opens before the guide
/// comes back is not joined, whether the guide's interaction was still open when it left or had
/// already ended. The next guide is one undo step.
#[test]
fn a_guide_that_comes_back_to_the_canvas_leaves_a_preview_opened_meanwhile_alone() {
    let v = ViewInfo::default();
    for (real_time, ended) in [(true, true), (true, false), (false, true), (false, false)] {
        let at = format!("real time {real_time}, ended before it left {ended}");
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.prefs.real_time_drawing = real_time;
        let other = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let send = |s: &mut Session, kind: PointerKind, x: f64, on_canvas: bool| {
            s.ruler_guide(true, &PointerEvent::new(kind, x, 50.0), on_canvas, v).unwrap();
        };
        send(&mut s, PointerKind::Drag, 100.0, true);
        assert!(s.interaction_joined_by_tool(), "{at}: the guide shows");
        if ended {
            s.commit_interaction().unwrap();
        }
        send(&mut s, PointerKind::Drag, 110.0, false);
        assert!(s.doc().unwrap().interaction.is_none(), "{at}: the guide left the canvas");

        let opened = panel_move(&mut s, other);
        let (shown, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        for (kind, x) in [(PointerKind::Drag, 120.0), (PointerKind::Drag, 130.0), (PointerKind::Up, 130.0)] {
            send(&mut s, kind, x, true);
            let d = s.doc().unwrap();
            let open = d.interaction.as_ref().map(|it| (it.id, it.tool_joined));
            assert_eq!(open, Some((opened, false)), "{at}, {kind:?}: the guide does not join the panel's preview");
            assert_eq!(d.doc.layers, shown.layers, "{at}, {kind:?}: the panel's preview stays as it was");
        }
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{at}: the panel's move is one step");

        send(&mut s, PointerKind::Drag, 140.0, true);
        send(&mut s, PointerKind::Up, 140.0, true);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2, "{at}: the next guide is one step");
    }
}

/// Delete with a point of a gradient mesh picked removes the mesh lines through it and keeps the
/// mesh selected, in one undo step that the journal repeats. A picked corner has no line to remove:
/// alone it is an error that changes nothing. With every point picked, or none after Select All,
/// the mesh is deleted.
#[test]
fn delete_removes_the_mesh_lines_through_the_picked_points() {
    let (mut s, m) = mesh_session();
    let plain = sliding_mesh(&s, m);
    s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 35, "y": 35})).unwrap();
    let lined = sliding_mesh(&s, m);
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let n = undo(&s);
    let legacy = json!({"points": [{"id": m.0, "index": 4}]});
    assert!(matches!(s.execute("edit.clear", &legacy), Err(EngineError::BadParams { .. })));
    assert!(matches!(s.execute("edit.clear", &json!({"points": [], "meshPoints": []})), Err(EngineError::BadParams { .. })));
    assert_eq!((sliding_mesh(&s, m), undo(&s)), (lined.clone(), n));
    for tool in ["directSelection", "mesh", "eyedropper"] {
        let picking_tool = if tool == "eyedropper" { "mesh" } else { tool };
        s.select_tool(picking_tool, ViewInfo::default()).unwrap();
        press(&mut s, m, 4, Mods::default());
        if tool != picking_tool {
            s.select_tool(tool, ViewInfo::default()).unwrap();
        }
        s.execute("edit.clear", &json!({})).unwrap();
        assert_eq!((sliding_mesh(&s, m).rows, sliding_mesh(&s, m).cols), (1, 1), "{tool}");
        assert_eq!(colors(&s, m), plain.points.iter().map(|q| q.color).collect::<Vec<_>>());
        assert_eq!((undo(&s), &s.doc().unwrap().selection.objects), (n + 1, &vec![m]));
        assert!(s.tool_held_mesh_points().is_none());
        let after = sliding_mesh(&s, m);
        let (cmd, params) = s.journal.last().unwrap().clone();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(sliding_mesh(&s, m), lined);
        s.execute(&cmd, &params).unwrap();
        assert_eq!(sliding_mesh(&s, m), after, "the journal repeats it with nothing picked");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    // A point on the top edge has only its column, and a corner picked with it has nothing to add.
    press(&mut s, m, 1, Mods::default());
    press(&mut s, m, 8, Mods { shift: true, ..Default::default() });
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!((sliding_mesh(&s, m).rows, sliding_mesh(&s, m).cols), (2, 1));
    s.execute("edit.undo", &json!({})).unwrap();

    press(&mut s, m, 0, Mods::default());
    let n = undo(&s);
    assert!(matches!(s.execute("edit.clear", &json!({})), Err(EngineError::BadParams { .. })));
    assert_eq!((sliding_mesh(&s, m), undo(&s)), (lined, n));
    s.set_tool_option("meshPoints", &(0..9).map(|i| json!({"id": m.0, "index": i})).collect());
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(m).is_none(), "every point picked");
    s.execute("edit.undo", &json!({})).unwrap();

    let whole: [&[&str]; 4] = [&["select.all"], &["select.allOnArtboard"], &["select.inverse", "select.inverse"], &["select.object.allOnSameLayers"]];
    for commands in whole {
        press(&mut s, m, 4, Mods::default());
        assert!(s.tool_mesh_points().is_some());
        for command in commands {
            s.execute(command, &json!({})).unwrap();
        }
        s.execute("edit.clear", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(m).is_none(), "{commands:?} selects the mesh whole");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}
