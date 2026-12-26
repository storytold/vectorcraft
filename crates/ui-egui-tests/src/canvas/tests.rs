use craft_geom::Point;
use craft_geom::Shape as _;
use egui::{Color32, Pos2, vec2};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

use super::*;

include!("../../../ui-egui/src/tests/support/canvas/tests.rs");

/// The canvas describes a key its blend draws a quarter turn round, and the whole blend, at the place and size they
/// are drawn with.
#[test]
fn canvas_accessibility_describes_a_turned_blend_key_as_it_is_drawn() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    let mut add = |x, y, w| app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": 20})).unwrap()["id"].clone();
    let (first, bar) = (add(40, 40, 20), add(220, 240, 60));
    let blend = app.run("object.blend.make", json!({"ids": [first, bar], "steps": 1, "orientation": "path"})).unwrap()["id"].clone();
    app.run("object.blend.spine.addAnchor", json!({"id": blend, "x": 150, "y": 150})).unwrap();
    app.run("object.blend.spine.moveAnchor", json!({"id": blend, "anchor": 1, "x": 250, "y": 50})).unwrap();
    let bar_bounds = ["X 240", "Y 220", "width 20", "height 60"];
    let blend_bounds = ["X 40", "Y 40", "width 220", "height 240"];
    for (ids, time, want) in [
        (json!([bar]), 30.0, bar_bounds.to_vec()),
        (json!([blend]), 60.0, blend_bounds.to_vec()),
        (json!([blend, bar]), 90.0, [blend_bounds, bar_bounds].concat()),
    ] {
        app.run("select.set", json!({"ids": ids})).unwrap();
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), time: Some(time), ..Default::default() };
        let nodes = crate::testing::app_frame(&mut app, &ctx, raw).platform_output.accesskit_update.expect("accessibility nodes").nodes;
        let canvas = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Canvas && n.label() == Some("Document"));
        let text = canvas.and_then(|(_, n)| n.description()).expect("the canvas describes the selection");
        for v in want {
            assert!(text.contains(v), "{text}, not {v}");
        }
    }
}

/// Coverage requires a solid triangle with area, in either winding, and a point inside it.
#[test]
fn band_coverage_rejects_degenerate_and_transparent_triangles() {
    let mut mesh = egui::Mesh::default();
    for pos in [Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(0.0, 10.0)] {
        mesh.colored_vertex(pos, Color32::from_rgb(128, 128, 128));
    }
    let inside = Pos2::new(2.0, 2.0);
    assert!(!band_covers(&mesh, inside), "vertices without triangles cover nothing");
    for indices in [[0, 1, 2], [2, 1, 0]] {
        mesh.indices = indices.to_vec();
        assert!(band_covers(&mesh, inside), "either winding covers the interior");
        assert!(!band_covers(&mesh, Pos2::new(8.0, 8.0)), "inside the bounds but outside the triangle");
    }
    mesh.indices = vec![0, 0, 1];
    assert!(!band_covers(&mesh, Pos2::new(2.0, 0.0)), "a degenerate triangle has no coverage");
    mesh.indices = vec![0, 1, 2];
    mesh.vertices[0].color = Color32::TRANSPARENT;
    assert!(!band_covers(&mesh, inside), "an antialiased edge is not solid band coverage");
}

/// Copy uses the active board as its origin even when selected art lies on a different board.
#[test]
fn copy_and_paste_use_the_active_source_and_destination_artboards() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let origin = Point::new(boards[1].x0 + 10.0, boards[1].y0 + 15.0);
    app.run("shape.rectangle", json!({"x": origin.x, "y": origin.y, "width": 20, "height": 20})).unwrap();
    app.views[0].artboard = 0;
    app.run("edit.copy", json!({})).unwrap();
    app.views[0].artboard = 2;
    let pasted = app.run("edit.pasteInPlace", json!({})).unwrap();
    let id = vectorcraft_doc::NodeId(pasted["ids"][0].as_u64().unwrap());
    let bounds = app.session.active().unwrap().doc.bounds_of(&[id], false).unwrap();
    assert_eq!(bounds.origin(), origin + (boards[2].origin() - boards[0].origin()));
}

/// Switch Selection and Drawing Modes from the command: Pencil when no drawing tool was chosen yet,
/// a view tool is left for Selection without becoming the drawing tool, and every selection tool
/// switches to drawing mode.
#[test]
fn switch_selection_and_drawing_modes_command() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    assert!(app.ui.touch_drawing_tool.is_none());
    app.select_tool("selection");
    let r = app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap();
    assert_eq!((r, app.session.tool_id()), (json!({"tool": "pencil"}), "pencil"), "no drawing tool chosen yet: Pencil");
    app.select_tool("hand");
    assert_eq!(app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap(), json!({"tool": "selection"}));
    assert_eq!(app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap(), json!({"tool": "pencil"}), "the Hand tool is no drawing tool");
    app.select_tool("pen");
    for id in ["directSelection", "groupSelection", "magicWand", "lasso"] {
        app.select_tool(id);
        assert_eq!(app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap(), json!({"tool": "pen"}), "{id}");
    }
}

/// Select Last Selection Tool: the Selection tool before any selection tool is chosen, then the
/// one of Selection, Direct Selection and Group Selection chosen last; Magic Wand and Lasso don't
/// count. Running it again keeps that tool, and it changes no art, selection or undo history.
#[test]
fn select_last_selection_tool_command() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let last = |app: &mut VectorcraftApp| app.run("tool.selectLastSelection", json!({})).unwrap();
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        (st.doc.clone(), st.selection.clone(), st.history.undo.len())
    };
    app.select_tool("pen");
    let before = state(&app);
    assert_eq!((last(&mut app), app.session.tool_id()), (json!({"tool": "selection"}), "selection"), "none chosen yet: Selection");
    for id in ["directSelection", "groupSelection", "selection"] {
        app.select_tool(id);
        app.select_tool("pen");
        assert_eq!(last(&mut app), json!({"tool": id}), "{id}");
    }
    app.select_tool("directSelection");
    for other in ["magicWand", "lasso", "rectangle", "hand"] {
        app.select_tool(other);
    }
    assert_eq!(last(&mut app), json!({"tool": "directSelection"}), "Magic Wand and Lasso are not remembered");
    assert_eq!(last(&mut app), json!({"tool": "directSelection"}), "again: the same tool, no cycling");
    assert!(state(&app) == before, "no art, selection or undo step changes");
}

/// A press or release of Space.
fn space_key(pressed: bool) -> egui::Event {
    egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }
}

#[test]
fn space_waits_for_a_drag_by_default() {
    let (mut app, ctx, xf) = rectangle_tool();
    let at = xf.rect.center();
    let delta = vec2(40.0, -20.0);
    let start = at + delta;
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), space_key(true)]);
    let before = app.canvas_view().unwrap();
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    assert_eq!(app.canvas_view().unwrap().center, before.center, "holding Space alone does not pan");
    app_step(&mut app, &ctx, vec![primary(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(start + delta)]);
    app_step(&mut app, &ctx, vec![primary(start + delta, false, egui::Modifiers::NONE)]);
    let moved = app.canvas_view().unwrap();
    assert!((moved.center - (before.center - before.unmap_vec(delta))).length() < 1e-6, "dragging pans the view by the distance dragged");
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), space_key(false)]);
    assert_eq!(app.canvas_view().unwrap().center, moved.center, "pointer motion after release leaves the view still");
    assert!(drawn_paths(&app).is_empty(), "the temporary Hand gesture does not draw with the active tool");
}

#[test]
fn holding_space_pans_with_pointer_motion_alone() {
    let (mut app, ctx, xf) = rectangle_tool();
    app.run("prefs.set", json!({"key": "panWithSpaceWithoutClick", "value": true})).unwrap();
    let at = xf.rect.center();
    let delta = vec2(40.0, -20.0);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    let before = app.canvas_view().unwrap();
    app_step(&mut app, &ctx, vec![space_key(true)]);
    assert_eq!(app.canvas_view().unwrap().center, before.center);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta)]);
    let moved = app.canvas_view().unwrap();
    assert!((moved.center - (before.center - before.unmap_vec(delta))).length() < 1e-6, "the view follows the pointer");
    assert_eq!(moved.zoom, before.zoom);
    assert_eq!(app.session.tool_id(), "rectangle");

    app_step(&mut app, &ctx, vec![space_key(false), egui::Event::PointerMoved(at)]);
    assert_eq!(app.canvas_view().unwrap().center, moved.center);
    assert!(drawn_paths(&app).is_empty());

    app_step(&mut app, &ctx, vec![space_key(true)]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerGone]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta)]);
    assert_eq!(app.canvas_view().unwrap().center, moved.center, "re-entering the canvas starts at the new pointer position");
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta * 2.0)]);
    assert!((app.canvas_view().unwrap().center - (moved.center - moved.unmap_vec(delta))).length() < 1e-6, "panning resumes after re-entry");
    app_step(&mut app, &ctx, vec![space_key(false)]);
}

#[test]
fn space_pointer_pan_resets_its_anchor_outside_the_canvas_and_with_modifiers() {
    for modifiers in [egui::Modifiers::SHIFT, egui::Modifiers::CTRL, egui::Modifiers::ALT, egui::Modifiers::COMMAND] {
        let (mut app, ctx, xf) = rectangle_tool();
        app.run("prefs.set", json!({"key": "panWithSpaceWithoutClick", "value": true})).unwrap();
        let at = xf.rect.center();
        let delta = vec2(20.0, 10.0);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), space_key(true)]);
        let before = app.canvas_view().unwrap();
        app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at + delta)]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "modified Space does not pan: {modifiers:?}");
        app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "clearing modifiers starts a new anchor");
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(Pos2::new(-10.0, -10.0))]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "outside the canvas does not pan");
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "returning starts a new anchor");
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta)]);
        assert!((app.canvas_view().unwrap().center - (before.center - before.unmap_vec(delta))).length() < 1e-6);
        app_step(&mut app, &ctx, vec![space_key(false)]);
        assert!(drawn_paths(&app).is_empty());
    }
}

/// A tool drag ends with the modifiers held when its button went up. Shift let go after the
/// release in the same frame still constrains the Rectangle tool's rectangle to a square, Shift
/// pressed after the release does not constrain it, and Alt held only at the release draws it
/// from its center.
#[test]
fn tool_drag_ends_with_the_modifiers_of_its_button_release() {
    let draw = |held: egui::Modifiers, after: egui::Modifiers| {
        let (mut app, ctx, xf) = rectangle_tool();
        let (from, to) = (xf.to_screen(Point::new(100.0, 100.0)), xf.to_screen(Point::new(160.0, 130.0)));
        let none = egui::Modifiers::NONE;
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
        app_step(&mut app, &ctx, vec![primary(from, true, none)]);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        app_step(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(to), egui::Event::ModifiersChanged(held), primary(to, false, held), egui::Event::ModifiersChanged(after)],
        );
        app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(none)]);
        let paths = drawn_paths(&app);
        assert_eq!(paths.len(), 1, "the drag draws one rectangle");
        paths[0]
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
    let r = draw(egui::Modifiers::SHIFT, egui::Modifiers::NONE);
    assert!(near(r.width(), r.height()), "Shift held at the release draws a square: {r:?}");
    let r = draw(egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    assert!(near(r.width(), 60.0) && near(r.height(), 30.0), "Shift pressed after the release does not constrain: {r:?}");
    let r = draw(egui::Modifiers::ALT, egui::Modifiers::NONE);
    assert!(near(r.width(), 120.0) && near(r.x0, 40.0), "Alt held at the release draws from the center: {r:?}");
}

/// Shift pressed only in the frame of a tool drag's release, with the pointer held still since
/// the drag's last frame, still constrains the Rectangle tool's rectangle to a square.
#[test]
fn shift_pressed_at_a_still_release_constrains_the_tool_drag() {
    let (mut app, ctx, xf) = rectangle_tool();
    let (from, to) = (xf.to_screen(Point::new(100.0, 100.0)), xf.to_screen(Point::new(160.0, 130.0)));
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from), primary(from, true, egui::Modifiers::NONE)]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT), primary(to, false, egui::Modifiers::SHIFT)]);
    app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    let paths = drawn_paths(&app);
    assert_eq!(paths.len(), 1, "the drag draws one rectangle");
    assert!((paths[0].width() - paths[0].height()).abs() < 1e-3, "Shift pressed at a still release draws a square: {:?}", paths[0]);
}

/// The move in the frame of a tool drag's release counts for the drag: the Rectangle tool's last
/// move sizes the rectangle, and with Space held through the release it moves the rectangle
/// instead, at the size the drag had before that move.
#[test]
fn the_move_of_a_releasing_frame_counts_for_the_tool_drag() {
    let draw = |space: bool| {
        let (mut app, ctx, xf) = rectangle_tool();
        let (from, to) = (xf.to_screen(Point::new(100.0, 100.0)), xf.to_screen(Point::new(160.0, 130.0)));
        let none = egui::Modifiers::NONE;
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from), primary(from, true, none)]);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        if space {
            app_step(&mut app, &ctx, vec![space_key(true)]);
        }
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(to), primary(to, false, none)]);
        app_step(&mut app, &ctx, if space { vec![space_key(false)] } else { vec![] });
        let paths = drawn_paths(&app);
        assert_eq!(paths.len(), 1, "the drag draws one rectangle");
        paths[0]
    };
    assert_eq!(draw(false), Rect::new(100.0, 100.0, 160.0, 130.0), "the last move sizes the rectangle");
    assert_eq!(draw(true), Rect::new(130.0, 115.0, 160.0, 130.0), "with Space held through the release the last move moves it");
}

/// #3219: a selected path made into a guide is deselected when guides are hidden, so the
/// selection overlay cannot reveal the hidden path.
#[test]
fn hide_guides_deselects_selected_guide_paths() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id)]);

    app.run("view.guides", json!({})).unwrap();

    assert!(app.session.active().unwrap().selection.objects.is_empty());
}

/// View › Pixel Preview turns Smart Guides off in the tools: a square moved to 3 pt below another
/// square's top lines up with it only while Pixel Preview is off.
#[test]
fn pixel_preview_stops_smart_guides_snapping_a_move() {
    for pixel in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let id = app.session.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        if pixel {
            app.run("view.pixelPreview", json!({})).unwrap();
        }
        assert!(app.ui.view.smart_guides);
        assert_eq!(app.ui.view.pixel_preview, pixel);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.select_tool("selection");
        let view = app.view_info();
        let mut at = |kind: PointerKind, y: f64| crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, 425.0, y), view);
        at(PointerKind::Down, 325.0);
        for y in [300.0, 250.0, 200.0, 150.0, 128.0] {
            at(PointerKind::Drag, y);
        }
        at(PointerKind::Up, 128.0);
        let top = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().y0;
        assert_eq!(top, if pixel { 103.0 } else { 100.0 }, "Pixel Preview {pixel}");
    }
}

/// #3797: a preferences file saved while View › Outline was an interface setting still loads, with
/// its other view settings, and its Outline value does not put a document in Outline.
#[test]
fn old_outline_preference_loads_but_does_not_restore_outline() {
    let mut saved = serde_json::to_value(crate::UiState::default()).unwrap();
    assert!(saved["view"].get("outline").is_none(), "Outline is not saved with the interface");
    saved["view"]["outline"] = json!(true);
    saved["view"]["rulers"] = json!(true);
    let ui = serde_json::from_value::<crate::UiState>(saved).unwrap().sanitized();
    assert!(ui.view.rulers, "the other view settings load");
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui = ui;
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    app.sync_views();
    assert!(!app.outline_view(), "a new document is in Preview");
}

#[test]
fn an_empty_infinite_canvas_pans_farther_than_a_standard_canvas() {
    let pan_distance = |canvas| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 200, "height": 100, "canvas": canvas})).unwrap();
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            app_step(&mut app, &ctx, vec![]);
        }
        let before = app.canvas_view().unwrap();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -8.0 * before.rect.height()),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
            source: egui::MouseWheelSource::Unknown,
        };
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(before.rect.center()), wheel]);
        (app.canvas_view().unwrap().center - before.center).length()
    };
    let standard = pan_distance("standard");
    let infinite = pan_distance("infinite");
    assert!(standard > 0.0 && infinite > 2.0 * standard, "the wheel pans farther on the infinite canvas: {infinite} vs. {standard}");
}

/// A double-click with the Selection tool on the out port of a threaded frame breaks the
/// thread there: no new frame is threaded on, and the story flows back into the first frame.
#[test]
fn a_double_click_on_a_threaded_out_port_breaks_the_thread() {
    use vectorcraft_tools::text::{Port, port_centre};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let a = app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    app.run("text.thread.add", json!({"from": a, "at": [300, 200]})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("selection");
    let doc = |app: &VectorcraftApp| app.session.active().unwrap().doc.clone();
    let before = doc(&app);
    let NodeKind::Text(t) = &before.node(vectorcraft_doc::NodeId(a)).unwrap().kind else { panic!("not text") };
    let view = app.view_info();
    let at = port_centre(t, Port::Out, 1.0 / view.zoom).unwrap();
    let count = doc(&app).layers[0].children().map_or(0, |c| c.len());
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, at.x, at.y), view);
    }
    let d = doc(&app);
    assert!(d.text_threads.is_empty(), "the thread is broken");
    assert_eq!(d.layers[0].children().map_or(0, |c| c.len()), count, "no new frame");
    let NodeKind::Text(t) = &d.node(vectorcraft_doc::NodeId(a)).unwrap().kind else { panic!("not text") };
    assert_eq!(t.plain_text(), text, "the story flows into the first frame");
    assert_eq!(app.session.tool_id(), "selection");
}

/// A Hand drag by parts of a device pixel, at a zoom and center that put the document's origin between device pixels,
/// ends where the pointer let go: the document is within half a device pixel of where the drag puts it, after the
/// release too.
#[test]
fn a_hand_drag_by_parts_of_a_pixel_ends_where_the_pointer_lets_go() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("hand");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    {
        let v = app.view_mut().unwrap();
        v.zoom = 1.37;
        v.center = Point::new(200.3, 150.7);
    }
    app_step(&mut app, &ctx, vec![]);
    let start = app.canvas_view().unwrap();
    let at = start.rect.center();
    let end = at + vec2(17.7, 12.35);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), press(at, true)]);
    for to in [at + vec2(13.7, 9.35), end] {
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    }
    let origin = |v: &CanvasView| v.affine() * Point::ZERO;
    let wanted = origin(&start) + craft_geom::Vec2::new(f64::from(end.x - at.x), f64::from(end.y - at.y));
    let near = |app: &VectorcraftApp, when: &str| {
        let got = origin(&app.canvas_view().unwrap());
        assert!((got.x - wanted.x).abs() <= 0.5 + 1e-6 && (got.y - wanted.y).abs() <= 0.5 + 1e-6, "{when}: {got:?}, the drag puts it at {wanted:?}");
    };
    near(&app, "dragging");
    app_step(&mut app, &ctx, vec![press(end, false)]);
    app_step(&mut app, &ctx, vec![]);
    near(&app, "released");
}

/// A middle-button drag at 1.25 device pixels a point moves the view by whole device pixels and keeps the parts of a
/// pixel each move leaves: after moves of one point each the document is within half a device pixel of the pointer.
#[test]
fn a_middle_button_drag_keeps_the_parts_of_a_pixel_it_moves() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let ctx = crate::testing::ui_context();
    let step = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0));
        let mut raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(1.25);
        crate::testing::app_frame(app, &ctx, raw);
    };
    for _ in 0..3 {
        step(&mut app, vec![]);
    }
    {
        let v = app.view_mut().unwrap();
        v.zoom = 1.37;
        v.center = Point::new(200.3, 150.7);
    }
    step(&mut app, vec![]);
    assert_eq!(ctx.pixels_per_point(), 1.25);
    let start = app.canvas_view().unwrap();
    let at = start.rect.center();
    let middle =
        |at: Pos2, pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Middle, pressed, modifiers: Default::default() };
    step(&mut app, vec![egui::Event::PointerMoved(at), middle(at, true)]);
    let mut to = at;
    for _ in 0..8 {
        to += vec2(1.0, 0.0);
        step(&mut app, vec![egui::Event::PointerMoved(to)]);
    }
    let origin = |v: &CanvasView| v.affine() * Point::ZERO;
    let (got, from) = (origin(&app.canvas_view().unwrap()), origin(&start));
    let moved = (got.x - from.x) * 1.25;
    assert!((moved - f64::from(to.x - at.x) * 1.25).abs() <= 0.5 + 1e-6, "moved {moved} device pixels for {} points", to.x - at.x);
    assert!(((got.y - from.y) * 1.25).abs() <= 0.5 + 1e-6, "no move down");
    step(&mut app, vec![middle(to, false)]);
}

/// #8363: a selected guide path is deselected when Trim View hides it, as Hide Guides does (#3219).
#[test]
fn trim_view_deselects_selected_guide_paths() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id)]);

    app.run("view.trimView", json!({})).unwrap();

    assert!(app.session.active().unwrap().selection.objects.is_empty());
}

/// The scroll range is that of the whole drawing after symbol, effect, clipping and envelope edits, undone and redone,
/// and after a font that an envelope's type is set in is installed.
#[test]
fn the_kept_drawing_span_follows_every_kind_of_edit() {
    use vectorcraft_text::test_fonts::{FULL_WIDTH_CHARS, FULL_WIDTH_FAMILY, full_width_font};
    let fonts = vectorcraft_text::FontDb::global();
    let _steady_fonts = vectorcraft_text::test_fonts::steady_fonts(fonts);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let check = |app: &mut VectorcraftApp, what: &str| {
        let span = app.content_bounds();
        assert_eq!(span, whole_span(app), "{what}");
        span.unwrap()
    };
    let mut ids = vec![];
    for i in 0..40 {
        let made = app.run("shape.rectangle", json!({"x": 300 + i * 20, "y": 20, "width": 15, "height": 10})).unwrap();
        ids.push(made["id"].as_u64().unwrap());
    }
    check(&mut app, "rectangles");
    let step = |app: &mut VectorcraftApp, command: &str, p: serde_json::Value| {
        let made = app.run(command, p).unwrap_or_else(|e| panic!("{command}: {e}"));
        check(app, command);
        made
    };
    step(&mut app, "select.set", json!({"ids": ids[..3]}));
    step(&mut app, "symbol.new", json!({"name": "Mark"}));
    step(&mut app, "symbol.place", json!({"name": "Mark", "x": 1500, "y": 900}));
    step(&mut app, "object.scale", json!({"sx": 300, "sy": 120}));
    step(&mut app, "object.rotate", json!({"angle": 30}));
    step(&mut app, "symbol.options", json!({"name": "Mark", "nineSlice": true}));
    step(&mut app, "symbol.edit", json!({"name": "Mark"}));
    step(&mut app, "select.all", json!({}));
    step(&mut app, "object.scale", json!({"sx": 250, "sy": 250}));
    step(&mut app, "symbol.exitEditing", json!({}));
    step(&mut app, "select.set", json!({"ids": ids[10..20]}));
    step(&mut app, "object.group", json!({}));
    step(&mut app, "effect.apply", json!({"effect": "stylize.dropShadow"}));
    step(&mut app, "object.hide", json!({}));
    step(&mut app, "select.set", json!({"ids": ids[20..30]}));
    step(&mut app, "object.clippingMask.make", json!({}));
    step(&mut app, "object.clippingMask.release", json!({}));
    step(&mut app, "select.set", json!({"ids": [ids[35]]}));
    step(&mut app, "object.arrange.sendToBack", json!({}));
    step(&mut app, "edit.clear", json!({}));
    step(&mut app, "text.create", json!({"x": -400, "y": 50, "text": FULL_WIDTH_CHARS, "font": FULL_WIDTH_FAMILY, "size": 60}));
    step(&mut app, "object.envelope.makeWithWarp", json!({"style": "flag"}));

    let steps = app.session.active().unwrap().history.undo.len();
    for _ in 0..steps {
        app.run("edit.undo", json!({})).unwrap();
        check(&mut app, "undo");
    }
    for _ in 0..steps {
        app.run("edit.redo", json!({})).unwrap();
        check(&mut app, "redo");
    }
    let before = check(&mut app, "the last edit");
    assert!(fonts.add_font(full_width_font().expect("the test font builds")) > 0, "the font is new");
    assert_ne!(check(&mut app, "a font installed"), before, "the envelope draws its type in the new font");
}

#[test]
fn the_canvas_measures_a_linked_image_again_when_the_file_grows() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("canvas-content-bounds-linked-image");
    let path = dir.join("image.png");
    let write = |width| image::RgbaImage::from_pixel(width, 10, image::Rgba([200, 120, 40, 255])).save(&path).unwrap();
    write(20);
    let placed = app.session.execute("file.place", &json!({"path": path, "link": true, "at": [180, 75]})).unwrap();
    let id = &placed["ids"][0];
    app.session.execute("links.placementOptions", &json!({"ids": [id], "preserve": "fileDimensions", "align": "topLeft"})).unwrap();
    let original = app.content_bounds().unwrap();
    write(60);
    let updated = app.session.execute("links.update", &json!({"ids": [id]})).unwrap();
    assert_eq!(updated["updated"], json!([id]));
    let expanded = app.content_bounds().unwrap();
    assert!(expanded.x1 > original.x1, "the bigger image extends the bounds from {original:?} to {expanded:?}");
    assert_eq!(expanded.x0, original.x0, "the update keeps the image at its old left edge");
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(app.content_bounds(), Some(original));
    app.session.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(app.content_bounds(), Some(expanded));
}

#[test]
fn direct_selection_refreshes_the_anchor_highlight_after_a_pan_under_a_resting_pointer() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.session.prefs.highlight_anchors_on_hover = true;
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let anchor = Point::new(100.0, 100.0);
    let canvas = app.canvas_view().unwrap();
    let at = canvas.to_screen(anchor);
    let marked = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().any(|o| matches!(o, Overlay::Path { path, .. } if path.bounding_box().center().distance(anchor) < 1e-6))
    };
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(marked(&mut app), "hovering the anchor shows its ring");

    app.view_mut().unwrap().center = canvas.center + craft_geom::Vec2::new(50.0, 25.0);
    // Empty frames advance the clock past HOVER_STILL_SECS while the pointer stays still.
    for _ in 0..20 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert!(app.hover_doc.is_some() && !marked(&mut app), "the pan moves the anchor away from the resting pointer");

    app.view_mut().unwrap().center = canvas.center;
    app_step(&mut app, &ctx, vec![]);
    assert!(!marked(&mut app), "returning to the same view does not revive the old ring during the pan");
    for _ in 0..20 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert!(marked(&mut app), "the anchor under the resting pointer is marked once the view settles");
}

/// The ring on an anchor that a press takes in both views comes back under a resting pointer after Outline
/// view or isolation changes.
#[test]
fn direct_selection_marks_the_anchor_again_when_outline_view_or_isolation_changes() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    app.run("select.none", json!({})).unwrap();
    app.session.prefs.highlight_anchors_on_hover = true;
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let anchor = Point::new(100.0, 100.0);
    let at = app.canvas_view().unwrap().to_screen(anchor);
    let marked = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().any(|o| matches!(o, Overlay::Path { path, .. } if path.bounding_box().center().distance(anchor) < 1e-6))
    };
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(marked(&mut app), "hovering the anchor shows its ring");
    for (command, params) in [("view.outline", json!({})), ("view.outline", json!({})), ("object.isolate", json!({"id": id}))] {
        app.run(command, params).unwrap();
        assert!(!marked(&mut app), "the ring found before {command} goes");
        // Empty frames advance the clock past HOVER_STILL_SECS while the pointer stays still.
        for _ in 0..20 {
            app_step(&mut app, &ctx, vec![]);
        }
        assert!(marked(&mut app), "after {command}");
    }
}

/// With the Selection tool, Object Highlighting, the tool's hover and its cursor hit-test the document once for each
/// point the pointer moves to, and once after an edit under a resting pointer, whether or not an object is selected.
#[test]
fn a_hover_hit_tests_the_document_once_for_each_point() {
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let mut counts = Vec::new();
    for selected in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let shape = |app: &mut VectorcraftApp, x: i32| {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"ids": [id], "color": "#ff0000"})).unwrap();
            id
        };
        let under = shape(&mut app, 50);
        let other = shape(&mut app, 280);
        app.run("select.set", json!({"ids": if selected { vec![other] } else { vec![] }})).unwrap();
        app.ui.task_bar = false;
        app.select_tool("selection");
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            app_step(&mut app, &ctx, vec![]);
        }
        let canvas = app.canvas_view().unwrap();
        let at = |i: i32| egui::Event::PointerMoved(canvas.to_screen(Point::new(70.0 + f64::from(i), 130.0)));
        // Empty frames advance the clock past HOVER_STILL_SECS, so the view is still.
        app_step(&mut app, &ctx, vec![at(0)]);
        for _ in 0..20 {
            app_step(&mut app, &ctx, vec![]);
        }
        let tested = |app: &mut VectorcraftApp, events: &dyn Fn(i32) -> Vec<egui::Event>| {
            let before = app.session.selection_hit_tests();
            for i in 1..=10 {
                app_step(app, &ctx, events(i));
            }
            app.session.selection_hit_tests() - before
        };
        let mut blue = 0xa0;
        let (moving, still) = crate::testing::without_placed_reads(|| {
            let moving = tested(&mut app, &|i| vec![at(i)]);
            // Another color in each run, so that every run edits the document.
            blue += 1;
            app.run("paint.setFill", json!({"ids": [under], "color": format!("#0000{blue:02x}")})).unwrap();
            (moving, tested(&mut app, &|_| vec![]))
        });
        counts.push((selected, moving, still));
    }
    assert_eq!(counts, [(false, 10, 1), (true, 10, 1)], "(an object is selected, tests over ten moves, tests over ten still passes after an edit)");
}

/// Alt+wheel notches keep the document point under the pointer still when the pointer is over art above the first
/// artboard and over the empty pasteboard beside it, as they do over the artboard.
#[test]
fn alt_wheel_zoom_off_the_artboard_keeps_the_point_under_the_pointer() {
    let alt_wheel = || egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::ALT,
        source: egui::MouseWheelSource::Wheel,
    };
    let cases = [("art above the artboard", -400.0, Point::new(150.0, -350.0)), ("pasteboard", 40.0, Point::new(-200.0, 50.0))];
    for (case, art_y, pointer_doc) in cases {
        let (mut app, ctx, _) = rectangle_tool();
        for i in 0..10 {
            app.session.execute("shape.rectangle", &json!({"x": f64::from(i) * 30.0, "y": art_y, "width": 20, "height": 20})).unwrap();
        }
        app.session.prefs.animated_zoom = false;
        app.select_tool("selection");
        let view = app.view_mut().unwrap();
        view.center = Point::new(pointer_doc.x + 60.0, pointer_doc.y + 40.0);
        view.zoom = 1.0;
        view.fitted = true;
        app_step(&mut app, &ctx, vec![]);
        let at = app.canvas_view().unwrap().to_screen(pointer_doc);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        let before = app.canvas_view().unwrap();
        let anchor = before.to_doc(at);
        assert!(anchor.distance(pointer_doc) < 0.01, "{case}: the pointer starts over {pointer_doc:?}");
        let mut zoom = before.zoom;
        for notch in 0..3 {
            app_step(&mut app, &ctx, vec![alt_wheel()]);
            let now = app.canvas_view().unwrap();
            assert!(now.zoom > zoom, "{case}: notch {notch} zooms in");
            zoom = now.zoom;
            let drift = now.to_doc(at).distance(anchor);
            assert!(drift < 0.01, "{case}: notch {notch} moves the point under the pointer by {drift} pt");
        }
    }
}
