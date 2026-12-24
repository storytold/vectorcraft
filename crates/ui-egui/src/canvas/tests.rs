use craft::pages::ui::marks::{HiddenMark, MarkAnchor, PlacedMark};
use craft::ui::dialog::StackDialog;
use craft_geom::Shape as _;
use craft_geom::{Affine, Point};
use egui::{Color32, Pos2, Shape, pos2, vec2};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_tools::{Cursor, Mods, Overlay, PointerEvent, PointerKind};

use super::artboards::names_an_artboard;
use super::cursor::still_wait;
use super::fill::{fill_view, polygon_area};
use super::marks::{HiddenMarks, thread_overlays};
use super::outline::{ViewHides, node_outline, walk_drawn};
use super::raster::{follow_key, frame_view, pixel_region, placed_changes, placed_key_at, placed_since, poll_worker};
use super::*;
use crate::CacheKey;
use crate::panels::actions::tests_support::{cancel_dialog, is_open};
use crate::tests::taskbar::{BAR, click, offer, on_canvas};

#[test]
fn held_canvas_modifiers_follow_the_window_platform() {
    use craft::keymap::{Mods as ShortcutMods, Platform};

    for (os, raw, expected) in [
        (Platform::Mac, ShortcutMods::CTRL.to_egui(Platform::Mac), (false, true)),
        (Platform::Mac, egui::Modifiers::MAC_CMD, (true, false)),
        (Platform::Windows, ShortcutMods::CMD.to_egui(Platform::Windows), (true, true)),
        (Platform::Windows, egui::Modifiers::CTRL, (true, true)),
    ] {
        let ctx = crate::testing::ui_context();
        craft::ui::testing::windows::set_os(&ctx, os);
        let input = egui::RawInput { events: vec![egui::Event::ModifiersChanged(raw)], ..Default::default() };
        let mut held = Mods::default();
        let mut output = ctx.run_ui(input, |ui| {
            held = held_mods(ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!((held.cmd, held.ctrl), expected, "{os:?} {raw:?}");
    }
}

#[test]
fn canvas_accessibility_exposes_an_angled_ruler_guide() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.ui.view.guides = true;
    let st = app.session.active_mut().unwrap();
    let guide = vectorcraft_doc::Guide { angle: 45.0, ..vectorcraft_doc::Guide::new(false, 300.0) };
    let id = std::sync::Arc::make_mut(&mut st.doc).add_ruler_guide(&guide);
    let frame = |app: &mut VectorcraftApp| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw)
            .platform_output
            .accesskit_update
            .expect("the canvas publishes accessibility nodes")
            .nodes
            .into_iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::GraphicsObject && node.label() == Some("Angled Guide"))
            .expect("the angled guide is in the accessibility tree")
    };
    let (node_id, node) = frame(&mut app);
    assert_eq!(node.is_selected(), Some(false));
    assert!(!node.is_read_only());

    app.session.active_mut().unwrap().selection.set_guides([id]);
    let (selected_id, node) = frame(&mut app);
    assert_eq!(selected_id, node_id);
    assert_eq!(node.is_selected(), Some(true));

    app.run("view.guides.lock", json!({"locked": true})).unwrap();
    let (locked_id, node) = frame(&mut app);
    assert_eq!(locked_id, node_id);
    assert!(node.is_read_only());

    app.run("view.guides.lock", json!({"locked": false})).unwrap();
    let (unlocked_id, node) = frame(&mut app);
    assert_eq!(unlocked_id, node_id);
    assert!(!node.is_read_only());

    let st = app.session.active_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap().locked = true;
    let (locked_id, node) = frame(&mut app);
    assert_eq!(locked_id, node_id);
    assert!(node.is_read_only());
}

#[test]
fn the_perspective_hide_grid_button_is_a_named_button_that_keys_and_screen_readers_press() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    let visible =
        |app: &VectorcraftApp| vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&app.session.active().unwrap().doc).visible;
    let frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), events, ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.expect("the canvas publishes accessibility nodes").nodes
    };
    let button = |nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>| {
        nodes.into_iter().find(|(_, node)| node.role() == egui::accesskit::Role::Button && node.label() == Some("Hide Grid"))
    };
    let request = |action, target_node| {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action,
            target_node,
            target_tree: egui::accesskit::TreeId::ROOT,
            data: None,
        })
    };
    let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(&mut app, vec![]);
    let (id, node) = button(frame(&mut app, vec![])).expect("the Hide Grid button is in the accessibility tree");
    assert!(node.supports_action(egui::accesskit::Action::Click) && node.supports_action(egui::accesskit::Action::Focus));
    // A screen reader's click hides the grid, and the hidden grid has no button.
    frame(&mut app, vec![request(egui::accesskit::Action::Click, id)]);
    assert!(!visible(&app));
    assert!(button(frame(&mut app, vec![])).is_none());
    // With the keyboard: the button takes the focus and Enter hides the grid.
    app.run("perspective.grid.show", json!({"visible": true})).unwrap();
    let (id, _) = button(frame(&mut app, vec![])).expect("the button is back with the grid");
    frame(&mut app, vec![request(egui::accesskit::Action::Focus, id)]);
    assert!(ctx.memory(|m| m.has_focus(super::hide_grid::button_id(crate::doc_windows::current(&app).unwrap()))));
    assert!(visible(&app), "focusing the button does not press it");
    let nodes = frame(&mut app, vec![enter(true)]);
    assert!(nodes.iter().any(|(_, node)| node.role() == egui::accesskit::Role::Status
        && node.live() == Some(egui::accesskit::Live::Polite)
        && node.label().is_some_and(|label| label.contains("Perspective grid hidden."))));
    frame(&mut app, vec![enter(false)]);
    assert!(!visible(&app));
    // The button goes with the grid, and the canvas has the focus again.
    assert!(ctx.memory(|m| m.has_focus(super::canvas_id(crate::doc_windows::current(&app).unwrap()))));
    // Without the widget there is no button.
    app.run("perspective.grid.show", json!({"visible": true})).unwrap();
    app.run("perspective.widget.options", json!({"show": false})).unwrap();
    frame(&mut app, vec![]);
    assert!(button(frame(&mut app, vec![])).is_none());
}

#[test]
fn the_perspective_hide_grid_button_takes_no_press_under_a_modal_window() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    let visible =
        |app: &VectorcraftApp| vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&app.session.active().unwrap().doc).visible;
    let frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), events, ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default()
    };
    let button = |nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>| {
        nodes.into_iter().find(|(_, node)| node.role() == egui::accesskit::Role::Button && node.label() == Some("Hide Grid"))
    };
    frame(&mut app, vec![]);
    let (id, _) = button(frame(&mut app, vec![])).expect("the Hide Grid button is in the accessibility tree");
    let click = || {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_node: id,
            target_tree: egui::accesskit::TreeId::ROOT,
            data: None,
        })
    };
    // Under the Command Palette.
    app.ui.palette_open = true;
    let (_, node) = button(frame(&mut app, vec![])).expect("the button stays in the tree under the palette");
    assert!(node.is_disabled() && !node.supports_action(egui::accesskit::Action::Click));
    frame(&mut app, vec![click()]);
    assert!(visible(&app), "a screen reader's click under the Command Palette leaves the grid shown");
    app.ui.palette_open = false;
    // Under Preferences.
    crate::prefs_dialog::open(&mut app, None);
    frame(&mut app, vec![]);
    assert!(crate::panel_docking::modal_window_up(&app));
    frame(&mut app, vec![click()]);
    assert!(visible(&app), "a screen reader's click under Preferences leaves the grid shown");
}

#[test]
fn hide_gradient_annotator_keeps_the_perspective_widget_and_its_hide_grid_button() {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    app.select_tool("gradient");
    app.ui.view.gradient_annotator = false;
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), ..Default::default() };
    crate::testing::app_frame(&mut app, &ctx, raw);
    let view = app.view_info();
    assert!(view.screen.is_some());
    // The canvas draws the widget and the button whose presses the session still takes with the Gradient tool.
    let shown = super::tool_adapter::session_overlays(&mut app, view);
    let is_button = |o: &vectorcraft_tools::Overlay| matches!(o, vectorcraft_tools::Overlay::Highlight { color: [0xff, 0xff, 0xff, 200], .. });
    assert!(shown.iter().any(is_button), "{shown:?}");
    assert_eq!(shown, app.session.grid_overlays(view));
}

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

#[test]
fn canvas_accessibility_describes_selection_and_announces_committed_changes() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 45, "y": 70, "width": 80, "height": 35})).unwrap()["id"].clone();
    app.run("object.setProps", json!({"id": id, "name": "Cut profile"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let frame = |app: &mut VectorcraftApp, time| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), time: Some(time), ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.expect("the frame publishes accessibility nodes").nodes
    };
    let description = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)]| {
        nodes
            .iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::Canvas && node.label() == Some("Document"))
            .and_then(|(_, node)| node.description().map(str::to_owned))
    };
    let announced = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)], text: &str| {
        nodes.iter().any(|(_, node)| {
            node.role() == egui::accesskit::Role::Status
                && node.live() == Some(egui::accesskit::Live::Polite)
                && node.label().is_some_and(|label| label.contains(text))
        })
    };
    app.run("select.none", json!({})).unwrap();
    // Synthetic frame times stay beyond the status hold between actions.
    frame(&mut app, 10.0);
    frame(&mut app, 20.0);

    app.run("select.set", json!({"ids": [id]})).unwrap();
    let nodes = frame(&mut app, 30.0);
    let selected = description(&nodes).expect("the canvas describes the selection");
    assert!(announced(&nodes, "1 object selected."), "selection changed outside the canvas");
    assert!(selected.contains("1 object selected."), "{selected}");
    assert!(selected.contains("Rectangle, Cut profile"), "{selected}");
    for value in ["X 45", "Y 70", "width 80", "height 35"] {
        assert!(selected.contains(value), "{selected}");
    }
    app.run("object.move", json!({"dx": 4, "dy": -3})).unwrap();
    let nodes = frame(&mut app, 60.0);
    let moved = description(&nodes).expect("the canvas reports the moved object");
    assert!(moved.contains("X 49") && moved.contains("Y 67"), "{moved}");
    assert!(!announced(&nodes, "object selected."), "geometry alone does not announce a selection");

    app.run("artboard.setProps", json!({"index": 0, "videoRulerPixelAspectRatio": 2.0})).unwrap();
    app.ui.view.video_rulers = true;
    let video = description(&frame(&mut app, 70.0)).expect("the canvas uses the video rulers");
    assert!(video.contains("X 24.5") && video.contains("Y 67") && video.contains("width 40") && video.contains("height 35"), "{video}");

    app.run("select.none", json!({})).unwrap();
    let nodes = frame(&mut app, 80.0);
    assert_eq!(description(&nodes).as_deref(), Some("No artwork selected."));
    assert!(announced(&nodes, "No artwork selected."));

    let canvas = canvas_id(doc_windows::current(&app).unwrap());
    ctx.memory_mut(|memory| memory.request_focus(canvas));
    frame(&mut app, 90.0);
    assert!(ctx.memory(|memory| memory.has_focus(canvas)));
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let nodes = frame(&mut app, 100.0);
    assert!(announced(&nodes, "1 object selected."), "an existing canvas focus also needs a live update");
    assert!(ctx.memory(|memory| memory.has_focus(canvas)));

    let whole = description(&nodes).expect("the canvas describes the whole artwork");
    assert!(!whole.contains("Partially selected."), "{whole}");
    let objects = app.session.active().unwrap().selection.objects.clone();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]]})).unwrap();
    let nodes = frame(&mut app, 110.0);
    let partial = description(&nodes).expect("the canvas describes the partial artwork selection");
    assert_eq!(app.session.active().unwrap().selection.objects, objects, "the enclosing artwork stays selected");
    assert_eq!(partial, format!("{whole} Partially selected. Anchors selected."));
    assert!(announced(&nodes, &partial), "the polite announcement includes the partial scope");

    app.run("select.segments", json!({"id": id, "segments": [[0, 1]]})).unwrap();
    let nodes = frame(&mut app, 120.0);
    assert_eq!(app.session.active().unwrap().selection.objects, objects, "a segment keeps the same enclosing artwork");
    let segment = description(&nodes).expect("the canvas describes the selected segment category");
    assert_eq!(segment, format!("{whole} Partially selected. Segments selected."));
    assert_ne!(segment, partial, "segment movement endpoints are not described as selected anchors");
    assert!(announced(&nodes, &segment), "switching directly from anchors to segments has a polite announcement");

    app.run("select.set", json!({"ids": [id]})).unwrap();
    let nodes = frame(&mut app, 130.0);
    assert_eq!(description(&nodes).as_deref(), Some(whole.as_str()));
    assert!(announced(&nodes, &whole), "returning to whole artwork selection is announced");

    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    frame(&mut app, 140.0);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    frame(&mut app, 150.0);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let nodes = frame(&mut app, 160.0);
    assert_eq!(description(&nodes).as_deref(), Some("No artwork selected."));
    assert!(announced(&nodes, "No artwork selected."), "returning to the document reports its new selection");
}

#[test]
fn canvas_accessibility_refreshes_preview_bounds_and_keeps_literal_text_labels() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 45, "y": 70, "width": 80, "height": 35})).unwrap()["id"].clone();
    app.run("object.setProps", json!({"id": id, "name": "Cut profile"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("paint.setStroke", json!({"color": "#000000"})).unwrap();
    app.run("stroke.set", json!({"weight": 4})).unwrap();
    let win = doc_windows::current(&app).unwrap();
    let (selected, _) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 30.0);
    let objects = app.session.active().unwrap().selection.objects.clone();
    let geometric = app.session.transform_bounds(&objects).unwrap();
    app.session.prefs.use_preview_bounds = true;
    let (preview, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 40.0);
    let bounds = app.session.transform_bounds(&objects).unwrap();
    assert!(bounds.width() > geometric.width() && bounds.height() > geometric.height());
    assert_ne!(preview, selected, "the stroke changes the described measurement");
    let units = app.session.general_unit();
    assert!(preview.contains(&format!("width {}", units.format(bounds.width()))), "{preview}");
    assert!(preview.contains(&format!("height {}", units.format(bounds.height()))), "{preview}");
    assert_eq!(app.session.active().unwrap().selection.objects, objects);
    assert!(!announced.is_some_and(|label| label.contains("object selected.")), "measurement preferences do not announce a selection");
    app.session.prefs.use_preview_bounds = false;
    let (restored, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 50.0);
    assert_eq!(restored, selected);
    assert_eq!(app.session.active().unwrap().selection.objects, objects);
    assert!(!announced.is_some_and(|label| label.contains("object selected.")));

    let text = app.run("text.create", json!({"x": 10, "y": 40, "text": "<Type>"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    let (text, _) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 170.0);
    assert!(text.contains("Type, <Type>"), "the actual text keeps its Layers label: {text}");
}

#[test]
fn canvas_accessibility_reports_partial_scope_with_bounded_detail() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    let ids: Vec<_> = (0..7)
        .map(|i| {
            let id = app.run("shape.rectangle", json!({"x": i * 30, "y": 70, "width": 20, "height": 35})).unwrap()["id"].clone();
            app.run("object.setProps", json!({"id": id, "name": format!("Artwork {i}")})).unwrap();
            id
        })
        .collect();
    let (last, detailed) = ids.split_last().expect("the selection exceeds the detailed list");
    app.run("select.set", json!({"ids": ids})).unwrap();
    for id in detailed {
        app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    }
    let win = doc_windows::current(&app).unwrap();
    let (before, _) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 0.1);
    assert!(before.contains("7 objects selected.") && before.contains("1 more selected object."), "{before}");
    assert_eq!(before.matches("Partially selected.").count(), 6, "{before}");
    assert!(!before.contains("Artwork 6"), "the seventh object has no detailed entry: {before}");

    app.run("select.anchors", json!({"id": last, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    let (after, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 0.5);
    assert_eq!(after, format!("{before} Additional artwork is partially selected."));
    assert!(announced.is_some_and(|label| label.contains(&after)), "the change beyond the detailed list is announced");

    app.run("select.set", json!({"ids": ids})).unwrap();
    let instance = app.run("symbol.new", json!({"name": "Sample", "type": "dynamic"})).unwrap()["id"].clone();
    let (whole, _) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 0.9);
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    let (part, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 1.3);
    assert_eq!(part, format!("{whole} Partially selected."));
    assert!(announced.is_some_and(|label| label.contains(&part)), "a symbol part changes the enclosing artwork's announced scope");
}

fn canvas_selection_frame(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    win: doc_windows::Win,
    kind: BodyKind,
    time: f64,
) -> (String, Option<String>) {
    app.sync_views();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(time), ..Default::default() };
    let out = crate::testing::part_frame(app, ctx, raw, |app, ui| {
        show_document(app, ui, win, kind);
    });
    let nodes = out.platform_output.accesskit_update.expect("the canvas publishes accessibility nodes").nodes;
    let text = nodes
        .iter()
        .find(|(_, node)| node.role() == egui::accesskit::Role::Canvas && node.label() == Some("Document"))
        .and_then(|(_, node)| node.description())
        .expect("the canvas describes its own document's selection")
        .to_owned();
    let announced = nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Status && node.live() == Some(egui::accesskit::Live::Polite))
        .find_map(|(_, node)| node.label().map(str::to_owned));
    (text, announced)
}

#[test]
fn canvas_accessibility_describes_an_inactive_document_without_consuming_its_announcement() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 45, "y": 70, "width": 80, "height": 35})).unwrap()["id"].clone();
    app.run("object.setProps", json!({"id": id, "name": "Background artwork"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("document.setUnits", json!({"units": "Inches"})).unwrap();
    app.run("document.setRulerOrigin", json!({"x": 9, "y": 12, "artboard": 0})).unwrap();
    let win = doc_windows::current(&app).unwrap();
    let (whole, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 0.1);
    assert!(!announced.is_some_and(|label| label.contains(&whole)), "the first view initializes without an unsolicited announcement");
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    app.run("document.setRulerOrigin", json!({"x": 100, "y": 120, "artboard": 0})).unwrap();
    let other = doc_windows::current(&app).unwrap();
    let (empty, announced) = canvas_selection_frame(&mut app, &ctx, other, BodyKind::Live, 0.5);
    assert!(!announced.is_some_and(|label| label.contains(&empty)), "a new destination still initializes normally");
    let (inactive, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Pane, 0.9);
    assert_eq!(inactive, whole, "the inactive pane describes its document, not the active empty document");
    assert!(inactive.contains("Background artwork"), "{inactive}");
    assert!(!announced.is_some_and(|label| label.contains(&inactive)), "an inactive canvas only publishes its description");
    let (x, y, origin) = super::rulers::texts(&app, win);
    assert_ne!(origin, super::rulers::texts(&app, other).2, "each window uses its document's ruler origin");
    let unit = app.session.documents().get(win.0).expect("the original document is still open").doc.units;
    for (label, distance) in [("X", x.units.distance(45.0, origin.x)), ("Y", y.units.distance(70.0, origin.y))] {
        let ruler_value = unit.format(distance * unit.points());
        assert!(inactive.contains(&format!("{label} {ruler_value}")), "the description matches its own rulers: {inactive}");
    }

    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]]})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    let (partial, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Pane, 1.3);
    assert_eq!(partial, format!("{whole} Partially selected. Anchors selected."));
    assert!(!announced.is_some_and(|label| label.contains(&partial)), "the inactive pane leaves its committed selection intact");

    app.run("document.activate", json!({"index": 0})).unwrap();
    let (activated, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 1.7);
    assert_eq!(activated, partial);
    assert!(
        announced.is_some_and(|label| label.contains(&activated)),
        "activation still announces the change already described by the inactive canvas"
    );

    app.run("document.activate", json!({"index": 1})).unwrap();
    canvas_selection_frame(&mut app, &ctx, other, BodyKind::Live, 2.1);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let (returned, announced) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 2.5);
    assert!(!ctx.memory(|memory| memory.has_focus(canvas_id(win))), "focus stays outside the canvas");
    assert_eq!(returned, partial, "the destination's selection has not changed since its last visit");
    assert!(
        announced.is_some_and(|label| label.contains(&returned)),
        "returning from another live document announces the existing destination selection"
    );
}

#[test]
fn canvas_accessibility_measures_inactive_text_in_its_own_composite_font() {
    const FAMILY: &str = "Canvas Accessibility Inactive Composite Font";
    let font = |size| json!({"name": FAMILY, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Source Sans 3", "size": size}}});
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.run("type.compositeFonts.set", json!({"fonts": [font(50)]})).unwrap();
    let own_fonts = app.session.active().unwrap().doc.composite_fonts.clone();
    let db = vectorcraft_text::FontDb::global();
    let win = doc_windows::current(&app).unwrap();
    let uid = app.session.active().unwrap().uid;
    let foreground = {
        // Keep the foreground deterministic while other tests register document fonts.
        let _fonts = db.lend_document_composite_fonts(&own_fonts);
        let id =
            app.run("text.create", json!({"x": 100, "y": 215, "text": "Hg", "font": FAMILY, "size": 100, "rotation": 30})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("prefs.set", json!({"key": "typeGlyphBounds", "value": true})).unwrap();
        canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 0.1).0
    };
    assert!(foreground.contains("width ") && foreground.contains("height "), "{foreground}");

    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.run("type.compositeFonts.set", json!({"fonts": [font(150)]})).unwrap();
    let foreign_fonts = app.session.active().unwrap().doc.composite_fonts.clone();
    let _fonts = db.lend_document_composite_fonts(&foreign_fonts);
    // Entering the inactive pane must measure afresh, overriding the conflicting outer loan.
    app.canvas.selection_descriptions.remove(&uid);
    let (inactive, _) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Pane, 0.5);
    assert_eq!(inactive, foreground, "the inactive pane uses its document's Roman size");
}

#[test]
fn shaper_selection_highlights_only_the_visible_result() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.ellipse", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap();
    let line = vectorcraft_doc::NodeId(s.execute("shape.line", &json!({"x1":50,"y1":150,"x2":250,"y2":150})).unwrap()["id"].as_u64().unwrap());
    for x in [0.0, 150.0] {
        s.execute("shaper.scribble", &json!({"points":[[60.0+x,140],[70.0+x,160],[80.0+x,140],[90.0+x,160]]})).unwrap();
    }
    let st = s.active().unwrap();
    let g = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(g.extras().shaper.is_some());
    let symbols = st.doc.symbol_boxes();
    let bounds = node_outline(g, &symbols, ViewHides::default()).bounding_box();
    assert!((bounds.x0 - 100.0).abs() < 0.01 && (bounds.x1 - 200.0).abs() < 0.01, "{bounds:?}");
    assert_eq!(
        node_outline(st.doc.node(line).unwrap(), &symbols, ViewHides::default()).bounding_box().x0,
        50.0,
        "an isolated original still shows its full outline"
    );
}

#[test]
fn a_symbol_instance_is_outlined_around_its_art() {
    // A symbol holding the square of the SVG import tests' `Star` symbol, 20 × 20 from (0, 0),
    // and an instance of it at (20, 30).
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><defs><symbol id="Star"><path d="M0 0H20V20H0Z" fill="#e0a000"/></symbol></defs><use href="#Star" x="20" y="30"/></svg>"##;
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "star.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    let st = s.active().unwrap();
    let mut inst = None;
    st.doc.walk(|n| {
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            inst = Some(n);
        }
    });
    assert_eq!(node_outline(inst.unwrap(), &st.doc.symbol_boxes(), ViewHides::default()).bounding_box(), Rect::new(20.0, 30.0, 40.0, 50.0));
}

/// The points of `bp`'s move and line elements, in order.
fn outline_points(bp: &craft_geom::BezPath) -> Vec<Point> {
    use craft_geom::kurbo::PathEl;
    bp.elements()
        .iter()
        .filter_map(|el| match el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => Some(*p),
            _ => None,
        })
        .collect()
}

/// Whether `got` are the points `want`, each within 1e-9, a last point of `got` that repeats its
/// first left out.
fn same_points(got: &[Point], want: &[Point]) -> bool {
    let near = |a: &Point, b: &Point| a.distance(*b) < 1e-9;
    let got = match got {
        [first, rest @ .., last] if !rest.is_empty() && near(first, last) => &got[..got.len() - 1],
        _ => got,
    };
    got.len() == want.len() && got.iter().zip(want).all(|(a, b)| near(a, b))
}

/// Puts `n` in perspective, drawn through `h`.
fn in_perspective(n: &mut Node, h: craft_geom::Homography) {
    let at = vectorcraft_doc::PerspectiveAttachment { projection: Some(h.to_array()), ..vectorcraft_doc::PerspectiveAttachment::new("left", 0.0) };
    n.extras_mut().perspective = Some(Box::new(at));
}

#[test]
fn a_turned_or_skewed_symbol_instance_is_outlined_along_its_frame() {
    // The 20 × 20 square symbol of the test above, its instance at (20, 30).
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><defs><symbol id="Star"><path d="M0 0H20V20H0Z" fill="#e0a000"/></symbol></defs><use href="#Star" x="20" y="30"/></svg>"##;
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "star.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    let st = s.active().unwrap();
    let mut inst = None;
    st.doc.walk(|n| {
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            inst = Some(n.clone());
        }
    });
    let inst = inst.unwrap();
    let symbols = st.doc.symbol_boxes();
    let square = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)].map(|(x, y)| Point::new(x, y));
    let placed = |a: Affine| {
        let mut n = inst.clone();
        let NodeKind::SymbolInstance { xf, .. } = &mut n.kind else { panic!("an instance") };
        *xf = a * *xf;
        let xf = *xf;
        (n, square.map(|p| xf * p))
    };
    for (case, a) in [
        ("unturned", Affine::IDENTITY),
        ("turned 30 degrees", Affine::rotate_about(30f64.to_radians(), Point::new(30.0, 40.0))),
        ("skewed", Affine::skew(0.5, 0.0)),
    ] {
        let (n, frame) = placed(a);
        let got = outline_points(&node_outline(&n, &symbols, ViewHides::default()));
        assert!(same_points(&got, &frame), "{case}: {got:?} is not the frame {frame:?}");
    }
    // In perspective, the frame's corners go through the projection.
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.1, 1.0, 0.0], [0.004, 0.0, 1.0]]);
    let mut n = inst.clone();
    in_perspective(&mut n, h);
    let (_, flat) = placed(Affine::IDENTITY);
    let drawn = flat.map(|p| h.apply(p).unwrap());
    let got = outline_points(&node_outline(&n, &symbols, ViewHides::default()));
    assert!(same_points(&got, &drawn), "in perspective: {got:?} is not the projected frame {drawn:?}");
}

#[test]
fn type_in_perspective_is_outlined_by_its_projected_box() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let r = s.execute("text.create", &json!({"x": 100, "y": 150, "text": "Hello world", "size": 24})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    let st = s.active().unwrap();
    let mut n = st.doc.node(id).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("type") };
    let b = t.bounds().unwrap();
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.1, 1.0, 0.0], [0.002, 0.0, 1.0]]);
    in_perspective(&mut n, h);
    let drawn = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(|(x, y)| h.apply(Point::new(x, y)).unwrap());
    let got = outline_points(&node_outline(&n, &st.doc.symbol_boxes(), ViewHides::default()));
    assert!(same_points(&got, &drawn), "{got:?} is not the projected box {drawn:?}");
}

/// One headless canvas frame on an 800 × 600 window.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| show(app, ui));
    out.textures_delta.clear();
}

/// A Selection hover goes through the canvas tool host and paints the Smart Guides label itself.
#[test]
fn selection_canvas_labels_an_anchor_when_hovered_within_reach() {
    let mut missing = Vec::new();
    for (zoom, scale) in [(0.75, 1.0), (2.0, 2.0)] {
        for (filled, stroked, selected) in [(true, true, false), (false, true, false), (true, true, true), (false, true, true), (true, false, false)]
        {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
            let path = app.run("path.create", json!({"d": "M100 100 L180 100 L180 160 Z"})).unwrap()["id"].clone();
            let fill = if filled { json!({"color": "#305080", "ids": [path]}) } else { json!({"none": true, "ids": [path]}) };
            app.run("paint.setFill", fill).unwrap();
            let stroke = if stroked { json!({"color": "#000000", "ids": [path]}) } else { json!({"none": true, "ids": [path]}) };
            app.run("paint.setStroke", stroke).unwrap();
            if !selected {
                app.run("select.none", json!({})).unwrap();
            }
            let labels = selection_canvas_anchor_labels(&mut app, zoom, scale);
            if labels != [true, true, false] {
                missing.push((zoom, scale, filled, stroked, selected, labels));
            }
        }
    }
    assert!(missing.is_empty(), "zoom, density, filled, stroked, selected, at anchor / near / outside: {missing:?}");
}

#[test]
fn selection_canvas_labels_an_unselected_one_point_path() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), [true, true, false]);
}

#[test]
fn selection_canvas_labels_anchors_on_a_clip_boundary() {
    let lone = json!({"anchors": [{"x": 100, "y": 100}]});
    let closest_is_clipped = json!({"d": "M98 97 L100 100 L130 120 L130 80 Z"});
    for (path, edge) in [(lone, 50), (closest_is_clipped, 100)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let path = app.run("path.create", path).unwrap()["id"].clone();
        let mask = app.run("shape.rectangle", json!({"x": edge, "y": 70, "width": 50, "height": 60})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [path, mask]})).unwrap();
        app.run("object.clippingMask.make", json!({})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), [true, true, false], "clip begins at {edge}");
    }
}

#[test]
fn selection_canvas_labels_a_source_anchor_retained_by_a_live_effect() {
    for (copies, expected) in [(0, [false, false, false]), (1, [true, true, false])] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let path = app.run("path.create", json!({"d": "M100 100 L180 100 L180 160 Z"})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#305080", "ids": [path]})).unwrap();
        app.run("effect.apply", json!({"ids": [path], "effect": "distort.transform", "item": null, "params": {"moveH": 100, "copies": copies}}))
            .unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), expected, "effect copies: {copies}");
    }
}

#[test]
fn selection_canvas_labels_only_retained_compound_shape_anchors() {
    for (mode, expected) in [("add", true), ("intersect", false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let back = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap()["id"].clone();
        let front = app.run("shape.rectangle", json!({"x": 130, "y": 70, "width": 90, "height": 110})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#305080", "ids": [back, front]})).unwrap();
        app.run("select.set", json!({"ids": [back, front]})).unwrap();
        app.run("object.compoundShape.make", json!({"mode": mode})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1], expected, "{mode} near the back operand's corner");
    }
}

#[test]
fn selection_canvas_checks_effects_inside_a_shared_clip_group() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    let path = app.run("path.create", json!({"d": "M100 100 L180 100 L180 160 Z"})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#305080", "ids": [path]})).unwrap();
    let mask = app.run("shape.rectangle", json!({"x": 50, "y": 70, "width": 280, "height": 120})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [path, mask]})).unwrap();
    app.run("object.clippingMask.make", json!({})).unwrap();
    let sibling = app.run("shape.rectangle", json!({"x": 280, "y": 220, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#305080", "ids": [sibling]})).unwrap();
    app.run("effect.apply", json!({"ids": [sibling], "effect": "distort.transform", "item": null, "params": {"moveH": 50}})).unwrap();
    // The layer can return drawn art thanks to the sibling, while sharing the clip group.
    app.run("effect.apply", json!({"ids": [layer.0], "effect": "stylize.dropShadow", "item": null})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1]);
    app.run("effect.apply", json!({"ids": [path], "effect": "distort.transform", "item": null, "params": {"moveH": 100}})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(!selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1]);
}

#[test]
fn selection_canvas_labels_nearby_anchors_according_to_paint_order() {
    let paint_rectangle = |app: &mut VectorcraftApp, left| {
        let rect = app.run("shape.rectangle", json!({"x": left, "y": 30, "width": 190, "height": 210})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#676767", "ids": [rect]})).unwrap();
    };
    let regular = json!({"d": "M100 100 L180 100 L180 160 Z"});
    let lone = json!({"anchors": [{"x": 100, "y": 100}]});
    for (covered, path, expected) in
        [(false, regular.clone(), [true, true, false]), (true, regular, [false, false, false]), (true, lone, [false, false, false])]
    {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        if !covered {
            paint_rectangle(&mut app, 20);
        }
        let path = app.run("path.create", path).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#305080", "ids": [path]})).unwrap();
        if covered {
            paint_rectangle(&mut app, 98);
        }
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), expected, "anchor covered: {covered}");
    }
}

#[test]
fn selection_canvas_suppresses_nearby_anchor_label_under_locked_art() {
    let mut app = selection_canvas_with_locked_anchor_cover();
    assert!(!selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1]);
}

#[test]
fn selection_canvas_suppresses_nearby_anchor_label_under_locked_art_in_path_only_mode() {
    let mut app = selection_canvas_with_locked_anchor_cover();
    app.session.prefs.object_selection_by_path_only = true;
    assert!(!selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1], "the locked rectangle covers the anchor even in path-only mode");
}

fn selection_canvas_with_locked_anchor_cover() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 90, "y": 70, "width": 90, "height": 80})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#676767", "ids": [rect]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app
}

#[test]
fn selection_canvas_anchor_label_respects_template_visibility() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
    let layer = app.run("layer.new", json!({})).unwrap()["id"].clone();
    let rect = app.run("shape.rectangle", json!({"x": 90, "y": 70, "width": 90, "height": 80})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#676767", "ids": [rect]})).unwrap();
    app.run("layer.template", json!({"ids": [layer], "on": true})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut draw = selection_canvas_anchor_frames(&mut app, 1.0, 1.0);
    let anchor = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    draw(&mut app, vec![egui::Event::PointerMoved(anchor + vec2(-4.0, -4.0))]);
    assert!(!draw(&mut app, vec![]), "the visible template covers the anchor");
    app.run("view.template", json!({})).unwrap();
    assert!(draw(&mut app, vec![]), "Hide Template exposes the anchor under the stationary pointer");
    assert!(draw(&mut app, vec![]), "the anchor remains visible");
    app.run("view.template", json!({})).unwrap();
    assert!(!draw(&mut app, vec![]), "Show Template covers the anchor under the stationary pointer");
    app.session.prefs.anchor_path_labels = false;
    app.run("view.template", json!({})).unwrap();
    assert!(!draw(&mut app, vec![]), "labels are off with the anchor exposed");
    app.session.prefs.anchor_path_labels = true;
    assert!(draw(&mut app, vec![]), "enabling labels refreshes the stationary hover");
}

#[test]
fn selection_canvas_suppresses_nearby_anchor_label_only_under_image_frame() {
    let img = image::RgbaImage::from_pixel(40, 40, image::Rgba([200, 120, 40, 255]));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    for (left, expected) in [(130, true), (99, false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
        app.run("file.place", json!({"name": "cover.png", "dataBase64": data, "link": false, "rect": [left, 80, 40, 40]})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1], expected, "image frame starts at {left}");
    }
}

fn selection_canvas_anchor_labels(app: &mut VectorcraftApp, zoom: f64, scale: f32) -> [bool; 3] {
    let mut draw = selection_canvas_anchor_frames(app, zoom, scale);
    let anchor = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    [vec2(0.0, 0.0), vec2(-4.0, -4.0), vec2(-12.0, -12.0)].map(|offset| {
        draw(app, vec![egui::Event::PointerMoved(anchor + offset)]);
        draw(app, vec![])
    })
}

fn selection_canvas_anchor_frames(
    app: &mut VectorcraftApp,
    zoom: f64,
    scale: f32,
) -> impl FnMut(&mut VectorcraftApp, Vec<egui::Event>) -> bool + use<> {
    app.select_tool("selection");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.ui.view.smart_guides = true;
    app.ui.view.snap_to_grid = false;
    app.ui.view.pixel_preview = false;
    app.session.prefs.anchor_path_labels = true;
    let view = app.view_mut().unwrap();
    view.center = Point::new(200.0, 150.0);
    view.zoom = zoom;
    view.fitted = true;
    let ctx = crate::testing::ui_context();
    let mut time = 0.0;
    let mut draw = move |app: &mut VectorcraftApp, events| {
        time += 1.0;
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(scale);
        let mut output = ctx.run_ui(raw, |ui| show(app, ui));
        output.textures_delta.clear();
        flat_shapes(output.shapes).iter().any(|shape| matches!(shape, Shape::Text(t) if t.galley.text() == "anchor"))
    };
    draw(app, vec![]);
    draw
}

/// A press between a Live Paint Bucket triple-click's clicks that the view tools take (a
/// middle-button pan, a pan with Space held) counts as a press that paints nothing: the
/// triple-click matches the fill the face had before the first click.
#[test]
fn bucket_triple_click_with_a_view_tool_press_between_matches_the_fill_before() {
    use egui::{Event, Modifiers, PointerButton};
    use vectorcraft_color::{Color, Paint};
    let green = Paint::solid(Color::from_hex("#00ff00").unwrap());
    for case in ["middle", "space"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids: Vec<u64> = [0.0, 50.0, 100.0]
            .iter()
            .map(|x| app.session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap())
            .collect();
        app.session.execute("select.set", &json!({"ids": ids})).unwrap();
        let g = app.session.execute("livePaint.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        for (x, hex) in [(25, "#ff0000"), (75, "#ff0000"), (125, "#0000ff")] {
            app.session.execute("livePaint.fill", &json!({"group": g, "point": [x, 125], "color": hex})).unwrap();
        }
        app.session.execute("select.none", &json!({})).unwrap();
        app.select_tool("livePaintBucket");
        app.session.paint.fill = green.clone();
        if let Some(v) = app.view_mut() {
            v.center = Point::new(200.0, 150.0);
            v.zoom = 1.0;
            v.fitted = true;
        }
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let xf = app.canvas_view().unwrap();
        let at = xf.to_screen(Point::new(25.0, 125.0));
        let click = |app: &mut VectorcraftApp, button, pos, modifiers| {
            let b = |pressed| Event::PointerButton { pos, button, pressed, modifiers };
            frame(app, &ctx, vec![Event::PointerMoved(pos), b(true)]);
            frame(app, &ctx, vec![b(false)]);
        };
        click(&mut app, PointerButton::Primary, at, Modifiers::NONE);
        if case == "middle" {
            click(&mut app, PointerButton::Middle, at, Modifiers::NONE);
        } else {
            let space = |pressed| Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            frame(&mut app, &ctx, vec![space(true)]);
            click(&mut app, PointerButton::Primary, at, Modifiers::NONE);
            frame(&mut app, &ctx, vec![space(false)]);
        }
        click(&mut app, PointerButton::Primary, at, Modifiers::NONE);
        frame(&mut app, &ctx, vec![]);
        let group = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(g)).unwrap().clone();
        let fill = |x: f64| vectorcraft_tools::builder::face_at(&group, Point::new(x, 125.0)).unwrap().appearance.fill_paint();
        assert_eq!([fill(25.0), fill(75.0)], [green.clone(), green.clone()], "{case}: the faces that were red");
        assert_eq!(fill(125.0), Paint::solid(Color::from_hex("#0000ff").unwrap()), "{case}: the blue face");
    }
}

/// The Image Trace panel's eye-button hold ends when the pointer is released, even when the
/// panel stopped drawing while the button was held, so a later press on the canvas does not
/// show the source image.
#[test]
fn a_release_ends_the_image_trace_hold_without_the_panel() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let made = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let id = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
    let ctx = crate::testing::ui_context();
    let at = pos2(400.0, 300.0);
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), press(true)]);
    app.ui.trace_hold_source = Some(std::sync::Arc::new(vec![id]));
    frame(&mut app, &ctx, vec![]);
    assert!(app.ui.trace_hold_source.is_some(), "held while the button is down");
    frame(&mut app, &ctx, vec![press(false)]);
    assert_eq!(app.ui.trace_hold_source, None, "the release ends the hold");
    frame(&mut app, &ctx, vec![press(true)]);
    assert_eq!(app.ui.trace_hold_source, None, "a later press does not show the source image");
    frame(&mut app, &ctx, vec![press(false)]);
}

/// A secondary button still down does not keep the eye-button hold past the primary button's
/// release. The passes run only the hold's release check: a secondary press on the canvas opens
/// its menu, which takes the pointer.
#[test]
fn a_secondary_button_down_does_not_keep_the_image_trace_hold() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = egui::Context::default();
    let at = pos2(400.0, 300.0);
    let button = |button, pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() };
    let pass = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
        ctx.run_ui(raw, |ui| end_released_trace_hold(app, ui.ctx())).drop_without_applying_deltas();
    };
    pass(&mut app, vec![egui::Event::PointerMoved(at), button(egui::PointerButton::Primary, true), button(egui::PointerButton::Secondary, true)]);
    app.ui.trace_hold_source = Some(std::sync::Arc::new(vec![vectorcraft_doc::NodeId(1)]));
    pass(&mut app, vec![]);
    assert!(app.ui.trace_hold_source.is_some(), "held while the primary button is down");
    pass(&mut app, vec![button(egui::PointerButton::Primary, false)]);
    assert_eq!(app.ui.trace_hold_source, None, "the primary release ends the hold while the secondary button is down");
}

/// The canvas decides which tool's marks and widgets to show for the pointer where it is in the same frame: once a
/// Cmd-click has armed Select Behind, over the selected blend a Cmd press selects behind, so the Selection tool's
/// stay; moved away in the next frame, where Cmd lends Direct Selection, they are Direct Selection's in that frame.
#[test]
fn the_shown_tool_follows_the_pointer_in_the_frame_it_moves() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    // Behind the blend, an object to select behind.
    app.session.execute("shape.rectangle", &json!({"x": 20, "y": 120, "width": 360, "height": 160})).unwrap();
    let a = id(app.session.execute("shape.rectangle", &json!({"x": 60, "y": 160, "width": 80, "height": 80})).unwrap());
    let b = id(app.session.execute("shape.rectangle", &json!({"x": 260, "y": 160, "width": 80, "height": 80})).unwrap());
    app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let blend = id(app.session.execute("object.blend.make", &json!({})).unwrap());
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let held = |events: Vec<egui::Event>| std::iter::once(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)).chain(events).collect();
    let cmd_frame = |app: &mut VectorcraftApp, at: Point| {
        frame(app, &ctx, held(vec![egui::Event::PointerMoved(xf.to_screen(at))]));
        app.session.hover_tool_id(&Mods { cmd: true, ..Default::default() })
    };
    // A Cmd-click on empty canvas arms Select Behind; Cmd stays held.
    let empty = xf.to_screen(Point::new(200.0, 380.0));
    let button =
        |pressed| egui::Event::PointerButton { pos: empty, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::COMMAND };
    frame(&mut app, &ctx, held(vec![egui::Event::PointerMoved(empty), button(true)]));
    frame(&mut app, &ctx, held(vec![button(false)]));
    assert!(app.session.behind_armed());
    app.session.execute("select.set", &json!({"ids": [blend]})).unwrap();
    // Inside the first key object, away from its anchors and the spine.
    assert_eq!(cmd_frame(&mut app, Point::new(80.0, 175.0)), "selection", "over the selected blend, the press selects behind");
    assert_eq!(cmd_frame(&mut app, Point::new(200.0, 380.0)), "directSelection", "away from it, in the same frame");
}

/// One headless canvas frame with `events` → the points it paints: the centres of circles and rectangles and the
/// points of lines and paths. The selection's anchor marks paint as the shapes their mesh is made of.
pub(super) fn painted_points(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Pos2> {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
    super::selection::tests::RAW_MARKS.with(|on| on.set(true));
    let mut out = ctx.run_ui(raw, |ui| show(app, ui));
    super::selection::tests::RAW_MARKS.with(|on| on.set(false));
    out.textures_delta.clear();
    let mut points = vec![];
    for shape in flat_shapes(out.shapes) {
        match shape {
            Shape::Circle(c) => points.push(c.center),
            Shape::Rect(r) => points.push(r.rect.center()),
            Shape::LineSegment { points: ends, .. } => points.extend_from_slice(&ends),
            Shape::Path(p) => points.extend_from_slice(&p.points),
            _ => {}
        }
    }
    points
}

/// A document with smart guides and the task bar off, every frame drawn on this thread.
fn drag_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.task_bar = false;
    app.canvas.worker_started = true;
    app
}

fn press(at: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// Whether an opaque gray mesh triangle covers `point`, excluding degenerate triangles.
pub(super) fn band_covers(mesh: &egui::Mesh, point: Pos2) -> bool {
    mesh.indices.as_chunks::<3>().0.iter().any(|indices| {
        let vertices = [indices[0], indices[1], indices[2]].map(|index| mesh.vertices[index as usize]);
        if vertices.iter().any(|v| v.color != Color32::from_rgb(128, 128, 128)) {
            return false;
        }
        let [a, b, c] = vertices.map(|v| v.pos);
        let cross = |u: egui::Vec2, v: egui::Vec2| u.x * v.y - u.y * v.x;
        let area = cross(b - a, c - a);
        if area == 0.0 {
            return false;
        }
        [cross(b - a, point - a), cross(c - b, point - b), cross(a - c, point - c)].iter().all(|side| side * area >= 0.0)
    })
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

/// The gray band's bounds in the next canvas frame, checking that its triangles cover the drag's interior.
fn eraser_band(app: &mut VectorcraftApp, ctx: &egui::Context, samples: &[Pos2]) -> egui::Rect {
    let mut covered = egui::Rect::NOTHING;
    let meshes: Vec<_> = shapes(app, ctx).into_iter().filter_map(|shape| if let Shape::Mesh(m) = shape { Some(m) } else { None }).collect();
    for mesh in &meshes {
        mesh.vertices.iter().filter(|v| v.color == Color32::from_rgb(128, 128, 128)).for_each(|v| covered.extend_with(v.pos));
    }
    for point in samples {
        assert!(meshes.iter().any(|mesh| band_covers(mesh, *point)), "the band leaves a gap at {point:?}");
    }
    covered
}

/// A long round Eraser drag shows a band as wide as a short one does, from the tip's edge before the press to its edge
/// at the pointer, also when Size follows the pen. A step of the drag tessellates the piece it adds to, with the piece
/// it fills when it starts another, and a frame in which the pointer stays tessellates none.
#[test]
fn a_long_eraser_drag_shows_a_band_as_wide_as_a_short_one() {
    let built = || super::selection::tests::MESHES_BUILT.with(std::cell::Cell::get);
    for size_mode in ["fixed", "pressure"] {
        let (mut app, stylus, ctx) = pen_app();
        app.canvas.worker_started = true; // every frame on this thread
        app.ui.view.smart_guides = false;
        app.select_tool("eraser");
        // Half pressure is the middle of the range Size varies in: 20 pt, as the fixed size.
        stylus.set(tip(0.5));
        for (key, value) in [("size", json!(20)), ("sizeMode", json!(size_mode)), ("sizeVariation", json!(8))] {
            app.session.set_tool_option(key, &value);
        }
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let start = view.to_screen(Point::new(100.0, 150.0));
        let half = (10.0 * view.zoom) as f32;
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), press(start, true)]);
        for step in 1..=140_u8 {
            let at = start + vec2(1.5 * f32::from(step), 0.0);
            let before = built();
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
            assert!((1..=2).contains(&(built() - before)), "{size_mode}, {step} steps: {} meshes", built() - before);
            // A drag of 64 points shows its line in one piece, one of 67 points or more in several.
            if ![63, 66, 140].contains(&step) {
                continue;
            }
            let before = built();
            // Check between pointer samples, including where the long preview changes pieces.
            let samples: Vec<_> = (0..step).map(|i| start + vec2(1.5 * (f32::from(i) + 0.5), half * 0.5)).collect();
            let covered = eraser_band(&mut app, &ctx, &samples);
            let want = egui::Rect::from_min_max(start - vec2(half, half), at + vec2(half, half));
            assert!(
                (covered.min - want.min).length() < 1.5 && (covered.max - want.max).length() < 1.5,
                "{size_mode}, {step} steps: {covered:?}, not {want:?}"
            );
            assert_eq!(built(), before, "{size_mode}, {step} steps: the meshes are kept");
        }
    }
}

/// A drag with the Selection tool draws the moved object's marks in the frame the pointer moves: at the corner the
/// object has after that frame's event, and none at the corner it had before it.
#[test]
fn a_selection_drag_draws_its_marks_in_the_frame_the_pointer_moves() {
    selection_drag_marks_follow(drag_app());
}

/// With Show Bounding Box While Moving and Drawing on, a Selection tool drag draws the bounding box and its handles in
/// the frame the pointer moves: at the corner the object has after that frame's event, and none at the corner it had
/// before it.
#[test]
fn a_selection_drag_draws_its_bounding_box_in_the_frame_the_pointer_moves() {
    let mut app = drag_app();
    app.session.prefs.bounding_box_while_moving_and_drawing = true;
    selection_drag_marks_follow(app);
}

/// Selection & Anchor Display › Size sets the side of the bounding box's handles, as it sets the anchors': the handle
/// at the middle of the box's top edge, where a rectangle has no anchor, is drawn smaller at Size 1 and bigger at
/// Size 7 than at the default Size 3.
#[test]
fn the_bounding_box_handles_follow_the_anchor_display_size() {
    let mut app = drag_app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let top = app.canvas_view().unwrap().to_screen(Point::new(180.0, 100.0));
    let mut side_at = |size: u32| {
        app.session.execute("prefs.set", &json!({"key": "anchorSize", "value": size})).unwrap();
        let (shapes, mut delta) = frame_output(&mut app, &ctx);
        delta.clear();
        // The squares centered on the top edge's middle; the edge's own line there is not square.
        let squares: Vec<f32> = shapes
            .iter()
            .map(Shape::visual_bounding_rect)
            .filter(|r| r.is_finite() && r.center().distance(top) < 1.0 && (r.width() - r.height()).abs() < 0.5)
            .map(|r| r.width())
            .collect();
        assert!(!squares.is_empty(), "Size {size}: a handle is drawn at the top edge's middle, {top:?}");
        squares.into_iter().fold(0.0_f32, f32::max)
    };
    let (small, default, large) = (side_at(1), side_at(3), side_at(7));
    assert!(small < default, "Size 1 draws a smaller handle than Size 3: {small} against {default}");
    assert!(default < large, "Size 7 draws a bigger handle than Size 3: {large} against {default}");
}

/// A press just inside the outer corner of the drawn bottom-right handle at Selection & Anchor Display › Size 7, where
/// the handle is drawn bigger than at the default Size, takes the handle: the drag scales the rectangle instead of
/// turning it.
#[test]
fn a_press_on_the_rim_of_a_large_bounding_box_handle_scales() {
    let mut app = drag_app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "anchorSize", "value": 7})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let corner = app.canvas_view().unwrap().to_screen(Point::new(210.0, 140.0));
    let (shapes, mut delta) = frame_output(&mut app, &ctx);
    delta.clear();
    let handle = shapes
        .iter()
        .map(Shape::visual_bounding_rect)
        .filter(|r| r.is_finite() && r.center().distance(corner) < 1.0 && (r.width() - r.height()).abs() < 0.5)
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .unwrap_or_else(|| panic!("a handle is drawn at the box's bottom-right corner, {corner:?}"));
    let rim = handle.max - vec2(0.5, 0.5);
    assert!(rim.distance(corner) > 5.0 * std::f32::consts::SQRT_2, "the rim is past the default reach: {rim:?} from {corner:?}");
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
    let before = bounds(&app);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(rim)]);
    frame(&mut app, &ctx, vec![press(rim, true)]);
    for i in 1..=4 {
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(rim + vec2(10.0, 0.0) * i as f32)]);
    }
    frame(&mut app, &ctx, vec![press(rim + vec2(40.0, 0.0), false)]);
    let after = bounds(&app);
    assert!(after.width() > before.width() + 20.0, "the drag widens the rectangle: {before:?} to {after:?}");
    // A scale from the bottom-right handle keeps the opposite corner in place; a turn about the centre moves it.
    assert!((after.x0 - before.x0).abs() < 1e-6 && (after.y0 - before.y0).abs() < 1e-6, "the top-left corner stays: {before:?} to {after:?}");
}

/// The tools take the bounding box's handles at the side the canvas draws them: from the theme's handle size the last
/// canvas pass read, grown by Selection & Anchor Display › Size.
#[test]
fn the_tools_take_the_box_handles_at_the_side_the_canvas_draws() {
    let mut app = drag_app();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    assert!(app.canvas.theme_handle_side.is_some(), "the canvas pass reads the theme's handle size");
    app.canvas.theme_handle_side = Some(10.0);
    app.session.execute("prefs.set", &json!({"key": "anchorSize", "value": 6})).unwrap();
    let drawn = super::selection::box_handle_side(&app.session.prefs, 10.0);
    let info = app.view_info();
    let taken = app.session.with_tool_context(info, |cx| cx.box_handle_side());
    assert!((taken - f64::from(drawn)).abs() < 1e-6, "the tools take {taken}, the canvas draws {drawn}");
    assert!(drawn > super::selection::box_handle_side(&app.session.prefs, 8.0), "a bigger theme handle draws bigger: {drawn}");
}

/// Drags a selected rectangle with the Selection tool in six frames and checks each frame that moved it: a mark at
/// its corner after the frame's event, none at its corner before.
fn selection_drag_marks_follow(mut app: VectorcraftApp) {
    let id = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let corner = |app: &VectorcraftApp| {
        let b = app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
        xf.to_screen(Point::new(b.x0, b.y0))
    };
    let start = xf.to_screen(Point::new(180.0, 120.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    frame(&mut app, &ctx, vec![press(start, true)]);
    let mut moved = 0;
    for i in 1..=6 {
        let before = corner(&app);
        let points = painted_points(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(12.0, 7.0) * i as f32)]);
        let after = corner(&app);
        if after.distance(before) < 4.0 {
            continue;
        }
        moved += 1;
        let near = |q: Pos2| points.iter().any(|p| p.distance(q) < 1.0);
        assert!(near(after), "move {i}: a mark at the corner after the move, {after:?}");
        assert!(!near(before), "move {i}: no mark at the corner before it, {before:?}");
    }
    assert!(moved >= 4, "the drag moves the object: {moved} frames");
}

/// With one rectangle selected, the canvas outlines its copies, which Start Global Edit would take, at their corners.
#[test]
fn the_canvas_outlines_the_objects_global_edit_would_take() {
    let mut app = drag_app();
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap()
    };
    let key = rect(&mut app, 20.0);
    let copies = [rect(&mut app, 120.0), rect(&mut app, 220.0)];
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [key]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let points = painted_points(&mut app, &ctx, vec![]);
    for id in copies {
        let b = app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
        for corner in [Point::new(b.x0, b.y0), Point::new(b.x1, b.y1)] {
            let at = xf.to_screen(corner);
            assert!(points.iter().any(|p| p.distance(at) < 1.0), "copy {id} is outlined at {at:?}");
        }
    }
}

/// A Pen drag draws the handle it pulls out in the frame the pointer moves: its end at that frame's pointer, and
/// none at the pointer of the frame before.
#[test]
fn a_pen_drag_draws_its_handle_in_the_frame_the_pointer_moves() {
    let mut app = drag_app();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("pen");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let start = xf.to_screen(Point::new(105.0, 155.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    frame(&mut app, &ctx, vec![press(start, true)]);
    let mut before = start;
    for i in 1..=6 {
        let at = start + vec2(9.0, 5.0) * i as f32;
        let points = painted_points(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        let near = |q: Pos2| points.iter().any(|p| p.distance(q) < 1.0);
        assert!(near(at), "move {i}: the handle's end at this frame's pointer, {at:?}");
        if i > 1 {
            assert!(!near(before), "move {i}: no handle end at the pointer of the frame before, {before:?}");
        }
        before = at;
    }
}

/// A click with the Selection tool inside an artboard makes it the active one, and Paste in
/// Place then pastes onto it, where the objects were on their own artboard (#693).
#[test]
fn a_click_activates_its_artboard_and_paste_in_place_goes_onto_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 10.0, "y": boards[0].y0 + 15.0, "width": 20, "height": 20})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let at = boards[2].center();
    for kind in [PointerKind::Down, PointerKind::Up] {
        dispatch(&mut app, &PointerEvent { kind, pos: at, mods: Default::default(), backquote: false, pressure: 1.0, pen: None }, view);
    }
    assert_eq!(app.view().unwrap().artboard, 2, "the clicked artboard is the active one");
    let ids: Vec<vectorcraft_doc::NodeId> = app.run("edit.pasteInPlace", json!({})).unwrap()["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| vectorcraft_doc::NodeId(v.as_u64().unwrap()))
        .collect();
    let b = app.session.active().unwrap().doc.bounds_of(&ids, false).unwrap();
    assert_eq!((b.x0, b.y0), (boards[2].x0 + 10.0, boards[2].y0 + 15.0));
}

/// A marquee with the Selection tool from off the artboards makes the artboard of the art it
/// selects the active one, as a click on the art does, so Copy measures Paste in Place from that
/// artboard and not from the one that was active before (#10842).
#[test]
fn a_marquee_activates_the_artboard_of_the_art_it_selects() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 10.0, "y": boards[0].y0 + 15.0, "width": 20, "height": 20})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let event = |kind, pos| PointerEvent { kind, pos, mods: Default::default(), backquote: false, pressure: 1.0, pen: None };
    let click = |app: &mut VectorcraftApp, at: Point| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            dispatch(app, &event(kind, at), view);
        }
    };
    click(&mut app, boards[2].center());
    assert_eq!(app.view().unwrap().artboard, 2);
    let (from, to) = (Point::new(boards[0].x0 - 5.0, boards[0].y0 - 5.0), Point::new(boards[0].x0 + 40.0, boards[0].y0 + 50.0));
    dispatch(&mut app, &event(PointerKind::Down, from), view);
    dispatch(&mut app, &event(PointerKind::Drag, to), view);
    dispatch(&mut app, &event(PointerKind::Up, to), view);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 1, "the marquee selects the rectangle");
    assert_eq!(app.view().unwrap().artboard, 0, "the selected art's artboard is the active one");
    app.run("edit.copy", json!({})).unwrap();
    // A marquee over the empty pasteboard clears the selection and leaves the active artboard.
    let below = Point::new(boards[2].x0, boards[2].y1 + 30.0);
    dispatch(&mut app, &event(PointerKind::Down, below), view);
    let past = Point::new(below.x + 20.0, below.y + 10.0);
    dispatch(&mut app, &event(PointerKind::Drag, past), view);
    dispatch(&mut app, &event(PointerKind::Up, past), view);
    assert!(app.session.active().unwrap().selection.objects.is_empty());
    assert_eq!(app.view().unwrap().artboard, 0, "clearing the selection keeps the active artboard");
    click(&mut app, boards[1].center());
    let pasted = app.run("edit.pasteInPlace", json!({})).unwrap();
    let id = vectorcraft_doc::NodeId(pasted["ids"][0].as_u64().unwrap());
    let b = app.session.active().unwrap().doc.bounds_of(&[id], false).unwrap();
    assert_eq!((b.x0, b.y0), (boards[1].x0 + 10.0, boards[1].y0 + 15.0), "pasted in place on the artboard clicked");
}

/// Selecting pasteboard-only art whose combined center happens to fall on an empty artboard, or
/// releasing a selection press after switching to another document, leaves the active artboard
/// unchanged; a selection of art on an artboard and on the pasteboard activates an artboard that
/// holds selected art, not the one its center falls on (#10842).
#[test]
fn marquee_preserves_artboard_for_pasteboard_art_and_document_switch() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    // Two pasteboard rectangles straddling board 0 vertically: combined center lies inside board 0.
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 20.0, "y": boards[0].y0 - 40.0, "width": 20, "height": 20})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 20.0, "y": boards[0].y1 + 20.0, "width": 20, "height": 20})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let event = |kind, pos| PointerEvent { kind, pos, mods: Default::default(), backquote: false, pressure: 1.0, pen: None };
    app.views[0].artboard = 1;
    let (from, to) = (Point::new(boards[0].x0 + 10.0, boards[0].y0 - 50.0), Point::new(boards[0].x0 + 50.0, boards[0].y1 + 50.0));
    dispatch(&mut app, &event(PointerKind::Down, from), view);
    dispatch(&mut app, &event(PointerKind::Drag, to), view);
    dispatch(&mut app, &event(PointerKind::Up, to), view);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2);
    assert_eq!(app.view().unwrap().artboard, 1, "pasteboard-only selection must not activate an empty board");

    // Art on board 0 and art on the pasteboard past board 1, their combined center on board 1: a Shift-click
    // adding the pasteboard art activates board 0, the only one holding selected art.
    let (a, c1) = (boards[0].center(), boards[1].center());
    let b = Point::new(2.0 * c1.x - a.x, 2.0 * c1.y - a.y);
    let square = |c: Point| json!({"x": c.x - 5.0, "y": c.y - 5.0, "width": 10, "height": 10});
    let on_board = app.session.execute("shape.rectangle", &square(a)).unwrap()["id"].clone();
    app.session.execute("shape.rectangle", &square(b)).unwrap();
    app.session.execute("select.set", &json!({"ids": [on_board]})).unwrap();
    app.views[0].artboard = 1;
    let shift = |kind| PointerEvent { mods: Mods { shift: true, ..Default::default() }, ..event(kind, b) };
    dispatch(&mut app, &shift(PointerKind::Down), view);
    dispatch(&mut app, &shift(PointerKind::Up), view);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2);
    assert_eq!(app.view().unwrap().artboard, 0, "a mixed selection activates a board that holds selected art");

    // Second document has selected art on board 0 while board 1 is active.
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 10.0, "y": 15.0, "width": 20, "height": 20})).unwrap();
    frame(&mut app, &ctx, vec![]);
    app.views[1].artboard = 1;
    // Press on doc 0 with empty selection, switch to doc 1, then release: doc 1's active board stays 1.
    assert!(app.session.set_active(0));
    app.session.execute("select.none", &json!({})).unwrap();
    let empty_pasteboard = Point::new(boards[0].x0 - 200.0, boards[0].y0 - 50.0);
    dispatch(&mut app, &event(PointerKind::Down, empty_pasteboard), view);
    assert!(app.session.set_active(1));
    dispatch(&mut app, &event(PointerKind::Up, empty_pasteboard), view);
    assert_eq!(app.view().unwrap().artboard, 1, "press snapshot from another document must be ignored");
}

/// After a selection gesture the active artboard stays when any selected object lies on it, else the
/// artboard of the topmost selected object becomes active, not the one under the selection's center
/// (#10842 review). A Shift-click that keeps the selection and a draw with a tool that isn't a
/// selection tool leave the active artboard.
#[test]
fn a_selection_gesture_activates_an_artboard_that_holds_selected_art() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let b: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let rect = |app: &mut VectorcraftApp, x: f64, y: f64, w: f64| {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": 10})).unwrap()["id"].clone()
    };
    // Top strip: art on boards 0 and 2. Bottom strip: art on boards 0 and 1. Middle strip: one rectangle
    // spanning all three boards.
    let on_0 = rect(&mut app, b[0].x0 + 10.0, b[0].y0 + 10.0, 20.0);
    rect(&mut app, b[2].x1 - 30.0, b[2].y0 + 10.0, 20.0);
    rect(&mut app, b[0].x0 + 10.0, b[0].y0 + 70.0, 20.0);
    rect(&mut app, b[1].x1 - 30.0, b[1].y0 + 70.0, 20.0);
    rect(&mut app, b[0].x0 + 50.0, b[0].y0 + 40.0, b[2].x1 - b[0].x0 - 100.0);
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let event = |kind, pos| PointerEvent { kind, pos, mods: Default::default(), backquote: false, pressure: 1.0, pen: None };
    let drag = |app: &mut VectorcraftApp, from: Point, to: Point| {
        dispatch(app, &event(PointerKind::Down, from), view);
        dispatch(app, &event(PointerKind::Drag, to), view);
        dispatch(app, &event(PointerKind::Up, to), view);
    };
    let selected = |app: &VectorcraftApp| app.session.active().unwrap().selection.objects.len();
    let top = (Point::new(b[0].x0 - 5.0, b[0].y0 - 5.0), Point::new(b[2].x1 + 5.0, b[0].y0 + 30.0));
    let bottom = (Point::new(b[0].x0 - 5.0, b[0].y0 + 60.0), Point::new(b[1].x1 + 1.0, b[0].y1 + 5.0));

    // Art on boards 0 and 2, whose center falls on board 1: the topmost object's board 2.
    app.views[0].artboard = 1;
    drag(&mut app, top.0, top.1);
    assert_eq!(selected(&app), 2);
    assert_eq!(app.view().unwrap().artboard, 2, "not the empty board under the selection's center");

    // Art on boards 0 and 1, whose center falls between them: the topmost object's board 1.
    app.session.execute("select.none", &json!({})).unwrap();
    app.views[0].artboard = 2;
    drag(&mut app, bottom.0, bottom.1);
    assert_eq!(selected(&app), 2);
    assert_eq!(app.view().unwrap().artboard, 1, "the topmost selected object's board");

    // The same selection while board 0, which holds some of it, is active: board 0 stays.
    app.session.execute("select.none", &json!({})).unwrap();
    app.views[0].artboard = 0;
    drag(&mut app, bottom.0, bottom.1);
    assert_eq!(app.view().unwrap().artboard, 0, "the active board holds selected art");

    // A click inside board 2 on art that spans boards 0 to 2 keeps board 2, which the press made active.
    app.session.execute("select.none", &json!({})).unwrap();
    app.views[0].artboard = 0;
    let on_wide = Point::new(b[2].center().x, b[2].y0 + 45.0);
    dispatch(&mut app, &event(PointerKind::Down, on_wide), view);
    dispatch(&mut app, &event(PointerKind::Up, on_wide), view);
    assert_eq!(selected(&app), 1);
    assert_eq!(app.view().unwrap().artboard, 2, "the clicked board");

    // A Shift-click on empty space inside board 2 keeps the selection on board 0 and the board it pressed.
    app.session.execute("select.set", &json!({"ids": [on_0]})).unwrap();
    app.views[0].artboard = 0;
    let empty = Point::new(b[2].x0 + 10.0, b[2].y0 + 75.0);
    let shift = |kind| PointerEvent { mods: Mods { shift: true, ..Default::default() }, ..event(kind, empty) };
    dispatch(&mut app, &shift(PointerKind::Down), view);
    dispatch(&mut app, &shift(PointerKind::Up), view);
    assert_eq!(selected(&app), 1, "the Shift-click keeps the selection");
    assert_eq!(app.view().unwrap().artboard, 2, "an unchanged selection leaves the pressed board");

    // The Rectangle tool draws and selects art on board 1; the active board 0 stays.
    app.views[0].artboard = 0;
    app.select_tool("rectangle");
    let (from, to) = (Point::new(b[1].x0 + 10.0, b[1].y0 + 60.0), Point::new(b[1].x0 + 30.0, b[1].y0 + 80.0));
    let before = app.session.active().unwrap().doc.node_count();
    drag(&mut app, from, to);
    assert!(app.session.active().unwrap().doc.node_count() > before, "the Rectangle tool drew");
    assert_eq!(app.view().unwrap().artboard, 0, "only selection tools move the active board");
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

/// A Shift-click with the Selection tool on an empty spot inside an artboard makes it the active
/// one and keeps the selection, and Align to Artboard then aligns the objects to it unless the
/// call names another artboard.
#[test]
fn a_shift_click_activates_its_artboard_and_align_to_artboard_aligns_to_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let mut rect = |x: f64, y: f64| {
        let r = app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + x, "y": boards[0].y0 + y, "width": 20, "height": 20}));
        vectorcraft_doc::NodeId(r.unwrap()["id"].as_u64().unwrap())
    };
    let ids = [rect(10.0, 15.0), rect(50.0, 40.0)];
    app.session.execute("select.set", &json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let shift = Mods { shift: true, ..Default::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        dispatch(&mut app, &PointerEvent { kind, pos: boards[2].center(), mods: shift, backquote: false, pressure: 1.0, pen: None }, view);
    }
    assert_eq!(app.view().unwrap().artboard, 2, "the clicked artboard is the active one");
    assert_eq!(app.session.active().unwrap().selection.objects, ids, "the selection stays");
    let lefts = |app: &VectorcraftApp| ids.map(|id| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0);
    app.run("object.align", json!({"horizontal": "left", "to": "artboard"})).unwrap();
    assert_eq!(lefts(&app), [boards[2].x0; 2], "the left edges are on the active artboard's");
    app.run("object.align", json!({"horizontal": "left", "to": "artboard", "artboard": 1})).unwrap();
    assert_eq!(lefts(&app), [boards[1].x0; 2], "an artboard the caller names is kept");
}

/// In the Touch workspace a two-finger tap switches between the Selection tool and the drawing tool
/// chosen last, and undoes nothing; three fingers still redo. Outside it, two fingers undo again.
#[test]
fn two_finger_tap_in_touch_switches_selection_and_drawing_modes() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap();
    crate::workspaces::switch(&mut app, crate::workspaces::TOUCH).unwrap();
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    let c = app.canvas_view().unwrap().rect.center();
    let touch = |n: u64, phase, pos| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(n), phase, pos, force: None };
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let tap = |app: &mut VectorcraftApp, fingers: u64| {
        let at = |n: u64| c + vec2(n as f32 * 50.0, 0.0);
        frame(app, &ctx, vec![touch(0, egui::TouchPhase::Start, at(0)), egui::Event::PointerMoved(at(0)), button(at(0), true)]);
        frame(app, &ctx, vec![touch(0, egui::TouchPhase::Move, at(0) + vec2(6.0, 6.0)), egui::Event::PointerMoved(at(0) + vec2(6.0, 6.0))]);
        frame(app, &ctx, (1..fingers).map(|n| touch(n, egui::TouchPhase::Start, at(n))).collect());
        frame(app, &ctx, vec![touch(0, egui::TouchPhase::End, at(0)), button(at(0) + vec2(6.0, 6.0), false), egui::Event::PointerGone]);
        frame(app, &ctx, (1..fingers).map(|n| touch(n, egui::TouchPhase::End, at(n))).collect());
        frame(app, &ctx, vec![]);
    };
    tap(&mut app, 2);
    assert_eq!((app.session.tool_id(), count(&app)), ("selection", 1), "selection mode, nothing undone or drawn");
    tap(&mut app, 2);
    assert_eq!((app.session.tool_id(), count(&app)), ("rectangle", 1), "back to the drawing tool");
    // A tool chosen by hand becomes the drawing tool a switch returns to.
    app.select_tool("ellipse");
    tap(&mut app, 2);
    tap(&mut app, 2);
    assert_eq!((app.session.tool_id(), count(&app)), ("ellipse", 1));
    // The switches added no undo step: undo still takes the rectangle away, and three fingers redo it.
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(count(&app), 0);
    tap(&mut app, 3);
    assert_eq!(count(&app), 1, "three fingers redo in Touch too");
    // Presentation Mode runs neither.
    app.ui.screen_mode = 3;
    frame(&mut app, &ctx, vec![]);
    tap(&mut app, 2);
    assert_eq!(app.session.tool_id(), "ellipse", "Presentation Mode: no switch");
    app.ui.screen_mode = 0;
    // Enable Touch Gestures off: no switch.
    app.session.prefs.touch_gestures = false;
    app.select_tool("selection");
    frame(&mut app, &ctx, vec![]);
    tap(&mut app, 2);
    assert_eq!(app.session.tool_id(), "selection", "off: no switch");
    app.session.prefs.touch_gestures = true;
    // Another workspace: two fingers undo again and switch no tool.
    crate::workspaces::switch(&mut app, crate::workspaces::ESSENTIALS).unwrap();
    app.select_tool("rectangle");
    frame(&mut app, &ctx, vec![]);
    let before = count(&app);
    tap(&mut app, 2);
    assert_eq!(app.session.tool_id(), "rectangle");
    assert_eq!(count(&app), before - 1, "Essentials: undone");
}

/// Palm rejection: once a pen has been seen, a finger's drag on the canvas pans the view with any tool and draws
/// nothing; the pen still draws.
#[test]
fn a_finger_after_a_pen_pans_and_draws_nothing() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let drag = |app: &mut VectorcraftApp, a: Pos2, b: Pos2| {
        for ev in
            [egui::Event::PointerMoved(a), button(a, true), egui::Event::PointerMoved(a.lerp(b, 0.5)), egui::Event::PointerMoved(b), button(b, false)]
        {
            frame(app, &ctx, vec![ev]);
        }
        frame(app, &ctx, vec![]);
    };
    let c = app.canvas_view().unwrap().rect.center();
    let origin = |app: &VectorcraftApp| app.canvas_view().unwrap().to_screen(Point::ZERO);
    crate::touch::set_source(crate::touch::Source::Pen);
    crate::touch::set_source(crate::touch::Source::Finger);
    let before = origin(&app);
    drag(&mut app, c, c + vec2(60.0, 40.0));
    assert_eq!(count(&app), 0, "the finger drew nothing");
    assert!(origin(&app) != before, "the finger panned the view");
    crate::touch::set_source(crate::touch::Source::Pen);
    drag(&mut app, c, c + vec2(60.0, 40.0));
    assert_eq!(count(&app), 1, "the pen draws");
    crate::touch::set_pen_seen(false);
    crate::touch::set_source(crate::touch::Source::Mouse);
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

/// A Switch Selection and Drawing Modes whose tool choice fails returns the error, in both
/// directions: the tool stays, the drawing tool to return to stays, and no undo step is added.
#[test]
fn a_failed_mode_switch_returns_its_error() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 30, "height": 20})).unwrap();
    let undo = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let steps = undo(&app);
    app.select_tool("rectangle");
    app.ui.touch_drawing_tool = Some("pen".into());
    app.fail_next_tool_choice = Some("no switch".into());
    let r = app.run(crate::touch::TOGGLE_MODE, json!({}));
    assert!(r.as_ref().is_err_and(|e| e.contains("no switch")), "{r:?}");
    assert_eq!((app.session.tool_id(), app.ui.touch_drawing_tool.as_deref(), undo(&app)), ("rectangle", Some("pen"), steps), "drawing mode");
    app.select_tool("selection");
    app.fail_next_tool_choice = Some("no switch".into());
    let r = app.run(crate::touch::TOGGLE_MODE, json!({}));
    assert!(r.as_ref().is_err_and(|e| e.contains("no switch")), "{r:?}");
    assert_eq!((app.session.tool_id(), app.ui.touch_drawing_tool.as_deref(), undo(&app)), ("selection", Some("pen"), steps), "selection mode");
    // The next switch works again.
    assert_eq!(app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap(), json!({"tool": "pen"}));
    assert_eq!(undo(&app), steps);
}

/// The commands that choose a tool (Select Tool, Crop Image, and the Path Precision Tools' Corner
/// Tool and Shared Edge Merge Tool) return the error when the choice fails, and the tool and the
/// toolbar group's tool stay as they were.
#[test]
fn tool_commands_return_a_failed_choice() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let img = image::RgbaImage::from_pixel(20, 10, image::Rgba([200, 120, 40, 255]));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "texture.png", "dataBase64": data, "link": false, "at": [150, 150]})).unwrap();
    app.select_tool("selection");
    let group = vectorcraft_tools::catalog::group_of("ellipse").unwrap();
    let commands = [
        ("tool.select", json!({"tool": "ellipse"})),
        ("ui.cropImage", json!({})),
        (crate::addons::pathtools::corner::COMMAND, json!({})),
        (crate::addons::pathtools::shared_edge::COMMAND, json!({})),
    ];
    for (command, params) in commands {
        let slot = app.ui.group_tool[group].clone();
        app.fail_next_tool_choice = Some("no switch".into());
        let r = app.run(command, params.clone());
        assert!(r.as_ref().is_err_and(|e| e.contains("no switch")), "{command}: {r:?}");
        assert_eq!(app.session.tool_id(), "selection", "{command}");
        assert_eq!(app.ui.group_tool[group], slot, "{command}");
        app.run(command, params).unwrap();
        assert_ne!(app.session.tool_id(), "selection", "{command} works again");
        app.select_tool("selection");
    }
}

/// The Artboard tool's label holds the artboard's name (never translated); the tools' own
/// labels are interface text.
#[test]
fn artboard_labels_name_the_artboard() {
    assert!(names_an_artboard("01 - Layers") && names_an_artboard("12 - Artboard 12 - copy"));
    assert!(!names_an_artboard("anchor") && !names_an_artboard("1 - x") && !names_an_artboard("Off the mesh - move closer"));
}

/// The box-drawing shape tools show the bounding box of the shape just drawn (#5477). A drag of
/// its bottom-right handle with the tool still active scales that shape, as with the Selection
/// tool, rather than drawing a second shape from the handle.
#[test]
fn a_shape_tool_scales_the_shape_just_drawn_by_its_bounding_box_handle() {
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    for tool in ["rectangle", "roundedRectangle", "ellipse", "polygon", "star"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        app.select_tool(tool);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let drag = |app: &mut VectorcraftApp, a: Pos2, b: Pos2| {
            for ev in [
                egui::Event::PointerMoved(a),
                button(a, true),
                egui::Event::PointerMoved(a.lerp(b, 0.5)),
                egui::Event::PointerMoved(b),
                button(b, false),
            ] {
                frame(app, &ctx, vec![ev]);
            }
            frame(app, &ctx, vec![]);
        };
        let xf = app.canvas_view().unwrap();
        drag(&mut app, xf.to_screen(Point::new(150.0, 120.0)), xf.to_screen(Point::new(210.0, 170.0)));
        let objects = |app: &VectorcraftApp| {
            let mut n = 0;
            app.session.active().unwrap().doc.walk(|node| n += usize::from(node.path_data().is_some()));
            n
        };
        assert_eq!(objects(&app), 1, "{tool}: the drag draws one shape");
        let before = app.selection_box().unwrap_or_else(|| panic!("{tool}: the shape just drawn shows its box"));
        // The bottom-right handle, dragged 40 pt along the box's width and 30 pt along its height
        // (a polygon's or star's box turns with the shape).
        let (corner, to) = (Point::new(before.rect.x1, before.rect.y1), Point::new(before.rect.x1 + 40.0, before.rect.y1 + 30.0));
        drag(&mut app, xf.to_screen(before.to_doc() * corner), xf.to_screen(before.to_doc() * to));
        let after = app.selection_box().unwrap_or_else(|| panic!("{tool}: the shape stays selected"));
        let label = app.session.active().and_then(|st| st.history.undo.last().map(|e| e.label.clone()));
        assert_eq!(objects(&app), 1, "{tool}: no second shape, last step {label:?}");
        assert!(
            (after.rect.width() - before.rect.width() - 40.0).abs() < 0.5 && (after.rect.height() - before.rect.height() - 30.0).abs() < 0.5,
            "{tool}: {:?} -> {:?}, last step {label:?}",
            before.rect,
            after.rect
        );
        assert_eq!(label.as_deref(), Some("Scale"), "{tool}");
    }
}

#[test]
fn cmd_with_another_tool_drags_with_the_selection_tool_used_last() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let cmd_frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let events = std::iter::once(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)).chain(events).collect();
        let raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    let button =
        |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::COMMAND };
    // A Cmd drag from `a` to `b` with the Pen tool; → the tool that did it.
    let cmd_drag = |app: &mut VectorcraftApp, a: Pos2, b: Pos2| {
        app.select_tool("pen");
        cmd_frame(app, vec![egui::Event::PointerMoved(a), button(a, true)]);
        let used = app.session.tool_id().to_string();
        cmd_frame(app, vec![egui::Event::PointerMoved(b)]);
        cmd_frame(app, vec![button(b, false)]);
        assert_eq!(app.session.tool_id(), "pen", "back to the Pen tool");
        used
    };
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    // Direct Selection used last: the drag moves the rectangle's bottom-right corner only (once
    // the rectangle isn't selected whole, which would move all its anchors).
    app.select_tool("directSelection");
    app.session.execute("select.none", &json!({})).unwrap();
    let corner = xf.to_screen(Point::new(200.0, 150.0));
    assert_eq!(cmd_drag(&mut app, corner, corner + vec2(20.0, 20.0)), "directSelection");
    let b = bounds(&app);
    assert_eq!((b.x0, b.y0), (100.0, 100.0));
    assert!((b.x1 - xf.to_doc(corner + vec2(20.0, 20.0)).x).abs() < 1e-6, "{b:?}");
    // Group Selection, then Selection: each is the one used.
    app.select_tool("groupSelection");
    let inside = xf.to_screen(Point::new(130.0, 120.0));
    assert_eq!(cmd_drag(&mut app, inside, inside), "groupSelection");
    app.select_tool("selection");
    assert_eq!(cmd_drag(&mut app, inside, inside), "selection");
}

/// One frame of the whole app on `ctx` with `events`, in a 1600 × 850 window, as the hosts run it.
fn app_step(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0));
    crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
}

/// A Rectangle tool on a new 400 × 300 document in the whole app, after three frames, with Smart
/// Guides and Snap to Point off → (the app, its context, the canvas view).
fn rectangle_tool() -> (VectorcraftApp, egui::Context, craft::behavior::CanvasView) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let xf = app.canvas_view().unwrap();
    (app, ctx, xf)
}

/// The bounds of the paths in the active document. Each of them has to have a fill or a stroke that draws.
fn drawn_paths(app: &VectorcraftApp) -> Vec<Rect> {
    let mut found = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if n.path_data().is_some() {
            assert!(n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke(), "a path draws nothing: {:?}", n.geometric_bounds());
            found.extend(n.geometric_bounds());
        }
    });
    found
}

/// A primary button event at `pos` with `modifiers` held.
fn primary(pos: Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers }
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

/// How many times each frame of `steps` builds the menus' states again, with the Selection tool and a 60 × 30
/// rectangle at (100, 100) selected and the pointer resting over its middle (`steps` gets that point). The menus are
/// also built again when a process-wide catalog changes, so the fonts and plug-ins are held steady against tests
/// running alongside for the whole run, and the steps run again on a new app, at most 20 times, until the other
/// catalogs held still through them.
fn selection_tool_rebuilds(steps: impl Fn(Pos2, &craft::behavior::CanvasView) -> Vec<Vec<egui::Event>>) -> (VectorcraftApp, Vec<u64>) {
    let fonts = vectorcraft_text::FontDb::global();
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
    let catalogs = || {
        (
            crate::menus::plugin_revision(),
            fonts.generation(),
            fonts.installed_fonts_ready(),
            crate::scripts_menu::revision(),
            crate::dialogs::proof_setup::saved_revision(),
        )
    };
    let run = || {
        let (mut app, ctx, xf) = rectangle_tool();
        let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 60, "height": 30})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("selection");
        app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
        let from = xf.to_screen(Point::new(130.0, 115.0));
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
        for _ in 0..2 {
            app_step(&mut app, &ctx, vec![]);
        }
        let mut rebuilt = vec![];
        for events in steps(from, &xf) {
            let before = app.menus.rebuilds;
            app_step(&mut app, &ctx, events);
            rebuilt.push(app.menus.rebuilds - before);
        }
        (app, rebuilt)
    };
    (0..20)
        .find_map(|_| {
            let before = catalogs();
            let out = run();
            (catalogs() == before).then_some(out)
        })
        .unwrap_or_else(|| panic!("tests running alongside kept changing the font and plug-in catalogs"))
}

/// A Selection tool move builds the menus' states again once, for the release that commits it. Its press lands on the
/// canvas, and the frame the move begins in and the frames of its previews, which change the document's revision, keep
/// them.
#[test]
fn a_selection_move_rebuilds_the_menus_for_its_release_only() {
    let none = egui::Modifiers::NONE;
    let (app, rebuilt) = selection_tool_rebuilds(|from, xf| {
        let to = xf.to_screen(Point::new(170.0, 135.0));
        let mut steps = vec![vec![primary(from, true, none)]];
        steps.extend((1..=8).map(|i| vec![egui::Event::PointerMoved(from.lerp(to, i as f32 / 8.0))]));
        steps.push(vec![primary(to, false, none)]);
        steps.extend([vec![], vec![], vec![]]);
        steps
    });
    assert_eq!(drawn_paths(&app), vec![Rect::new(140.0, 120.0, 200.0, 150.0)], "the drag moves the rectangle");
    assert_eq!(rebuilt[..9].iter().sum::<u64>(), 0, "the press and the 8 moves keep the menus: {rebuilt:?}");
    assert_eq!(rebuilt.iter().sum::<u64>(), 1, "the release that commits the move rebuilds them once: {rebuilt:?}");
}

/// A click on the selected rectangle that leaves it where it was, and F20 pressed and released with no field or dialog
/// taking it and no command on it, change nothing the menus show: no frame builds the menus' states again.
#[test]
fn a_canvas_click_that_changes_nothing_keeps_the_menus() {
    let none = egui::Modifiers::NONE;
    let f20 = |pressed| egui::Event::Key { key: egui::Key::F20, physical_key: None, pressed, repeat: false, modifiers: none };
    let (app, rebuilt) = selection_tool_rebuilds(|from, _| {
        vec![vec![primary(from, true, none)], vec![primary(from, false, none)], vec![f20(true)], vec![f20(false)], vec![], vec![]]
    });
    assert_eq!(drawn_paths(&app), vec![Rect::new(100.0, 100.0, 160.0, 130.0)], "the click leaves the rectangle where it was");
    assert_eq!(app.session.active().map(|d| d.selection.objects.len()), Some(1), "the rectangle stays selected");
    assert_eq!(rebuilt, [0; 6], "rebuilds in each frame: press, release, a key press and release, 2 idle");
}

/// The whole app with the Selection tool, nothing selected and the pointer resting over the middle of a 60 × 30
/// rectangle at (100, 100), run frame by frame as the hosts run it: the commands a frame fired run as the next one
/// begins, when the app knows the next one's input. The fonts and plug-ins the menus list are the whole process's, so
/// each test that uses it runs in a process of its own.
struct Unselected {
    app: VectorcraftApp,
    ctx: egui::Context,
    /// The rectangle's middle on the screen.
    at: Pos2,
}

impl Unselected {
    fn new() -> Self {
        // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends: wait for it.
        vectorcraft_text::FontDb::global().family_list();
        let (mut app, ctx, xf) = rectangle_tool();
        app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 60, "height": 30})).unwrap();
        app.select_tool("selection");
        app.session.execute("select.none", &json!({})).unwrap();
        let mut unselected = Self { app, ctx, at: xf.to_screen(Point::new(130.0, 115.0)) };
        unselected.frame(vec![egui::Event::PointerMoved(unselected.at)]);
        for _ in 0..6 {
            unselected.frame(vec![]);
        }
        assert!(!unselected.group_on(), "nothing is selected");
        unselected
    }

    /// Runs a frame with `events` and returns how many times it built the menus' states again.
    fn frame(&mut self, events: Vec<egui::Event>) -> u64 {
        self.host_frame(egui::RawInput { events, ..Default::default() })
    }

    /// [`Unselected::frame`] with all of the frame's input.
    fn host_frame(&mut self, mut raw: egui::RawInput) -> u64 {
        let Self { app, ctx, .. } = self;
        let before = app.menus.rebuilds;
        raw.screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0)));
        app.raw_input(ctx, &mut raw);
        craft::ui::shell::embed::before_input(ctx, |out| app.frame_input(out));
        let mut out = ctx.run_ui(raw, |ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
        app.menus.rebuilds - before
    }

    fn button(&self, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: self.at, button, pressed, modifiers: egui::Modifiers::NONE }
    }

    /// The press and the release of a click on the rectangle, each in a frame of its own: how many times each built the
    /// menus' states again.
    fn click(&mut self) -> [u64; 2] {
        [true, false].map(|pressed| self.frame(vec![self.button(egui::PointerButton::Primary, pressed)]))
    }

    /// A move of the pointer by `by` points.
    fn moved(&self, by: f32) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(self.at + vec2(by, 0.0))]
    }

    fn selected(&self) -> usize {
        self.app.session.active().map_or(0, |d| d.selection.objects.len())
    }

    /// Whether the menus' states have Object › Group on.
    fn group_on(&self) -> bool {
        self.app.menus.states.get(&craft::keymap::CommandRef::new("object.group")).is_some_and(|state| state.is_enabled())
    }
}

/// A click on the canvas that selects an object builds the menus' states again in the first frame with no input after
/// it: the frames of its press and its release keep them.
#[test]
fn a_click_that_selects_rebuilds_the_menus_in_the_first_frame_without_input() {
    if !crate::testing::in_own_process("canvas::tests::a_click_that_selects_rebuilds_the_menus_in_the_first_frame_without_input") {
        return;
    }
    let mut w = Unselected::new();
    assert_eq!(w.click(), [0, 0], "rebuilds in the frames of the press and the release");
    assert_eq!(w.selected(), 1, "the click selects the rectangle");
    assert!(!w.group_on(), "the states are from before the click");
    assert_eq!(w.frame(vec![]), 1, "the frame with no input after the click rebuilds them once");
    assert!(w.group_on(), "the states follow the selection");
    assert_eq!(w.frame(vec![]), 0, "the next one keeps them");
}

/// A shortcut pressed in the frame right after a click that selects runs on the new selection: that frame builds the
/// menus' states again before it reads the key.
#[test]
fn a_shortcut_right_after_a_click_sees_the_new_selection() {
    if !crate::testing::in_own_process("canvas::tests::a_shortcut_right_after_a_click_sees_the_new_selection") {
        return;
    }
    let mut w = Unselected::new();
    assert_eq!(w.click(), [0, 0], "rebuilds in the frames of the press and the release");
    let modifiers = craft::keymap::Mods::CMD.to_egui(crate::keymap::platform());
    let key = egui::Event::Key { key: egui::Key::G, physical_key: Some(egui::Key::G), pressed: true, repeat: false, modifiers };
    assert_eq!(w.frame(vec![key]), 1, "the frame of the key press rebuilds them");
    w.frame(vec![]);
    let st = w.app.session.active().unwrap();
    let kind = st.selection.objects.first().and_then(|&id| st.doc.node(id)).map(|n| &n.kind);
    assert!(matches!(kind, Some(NodeKind::Group { .. })), "the shortcut grouped the rectangle the click selected");
}

/// A pointer that keeps moving after a click that selects holds the menus' states back for two frames, the release's
/// and the first move's. The next frame builds them again, whatever its input.
#[test]
fn a_moving_pointer_holds_the_menus_back_for_two_frames() {
    if !crate::testing::in_own_process("canvas::tests::a_moving_pointer_holds_the_menus_back_for_two_frames") {
        return;
    }
    let mut w = Unselected::new();
    assert_eq!(w.click(), [0, 0], "rebuilds in the frames of the press and the release");
    let moves = [1.0, 2.0, 3.0, 4.0].map(|by| w.frame(w.moved(by)));
    assert_eq!(moves, [0, 1, 0, 0], "rebuilds in the frames of the moves");
    assert!(w.group_on(), "the states follow the selection");
}

/// A press and a secondary button's release read the menus' states in their own frame: either can open a menu or run a
/// button's command.
#[test]
fn a_press_and_a_secondary_release_rebuild_the_menus_at_once() {
    if !crate::testing::in_own_process("canvas::tests::a_press_and_a_secondary_release_rebuild_the_menus_at_once") {
        return;
    }
    use egui::PointerButton::{Primary, Secondary};
    let mut w = Unselected::new();
    w.click();
    assert_eq!(w.frame(vec![w.button(Primary, true)]), 1, "the next press rebuilds them");
    assert!(w.group_on(), "the press finds the states of the selection");

    let mut w = Unselected::new();
    w.frame(vec![w.button(Secondary, true)]);
    w.app.session.execute("select.all", &json!({})).unwrap();
    assert_eq!(w.frame(vec![w.button(Secondary, false)]), 1, "the secondary release rebuilds them");
    assert!(w.group_on());
    assert!(w.app.ui.context_menu_at.is_some(), "the canvas's context menu is open");
    w.app.session.execute("select.none", &json!({})).unwrap();
    assert_eq!(w.frame(w.moved(1.0)), 1, "the frames of an open menu rebuild them, its moves included");
}

/// A frame that only moves the pointer rebuilds the menus' states at once while a key is held, which a hold shortcut
/// runs from on time alone, while another window has the keyboard and while the command palette is open.
#[test]
fn a_held_key_and_an_open_palette_rebuild_the_menus_at_once() {
    if !crate::testing::in_own_process("canvas::tests::a_held_key_and_an_open_palette_rebuild_the_menus_at_once") {
        return;
    }
    let key = |pressed| egui::Event::Key { key: egui::Key::F20, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let mut w = Unselected::new();
    w.frame(vec![key(true)]);
    w.app.session.execute("select.all", &json!({})).unwrap();
    assert_eq!(w.frame(w.moved(1.0)), 1, "a move while F20 is held");
    w.frame(vec![key(false)]);
    w.app.session.execute("select.none", &json!({})).unwrap();
    assert_eq!(w.frame(w.moved(2.0)), 0, "a move with no key held waits");

    // Another window of the app has the keyboard, and its keys are not in the main window's input.
    let mut w = Unselected::new();
    w.app.session.execute("select.all", &json!({})).unwrap();
    assert_eq!(w.host_frame(egui::RawInput { events: w.moved(1.0), focused: false, ..Default::default() }), 1, "a move without the keyboard");

    let mut w = Unselected::new();
    w.app.ui.palette_open = true;
    assert_eq!(w.frame(w.moved(1.0)), 1, "a move as the palette opens");
}

/// A control request that comes while the menus' states are held back waits until a frame has drawn the new ones.
#[test]
fn a_control_request_waits_for_the_menus_states() {
    if !crate::testing::in_own_process("canvas::tests::a_control_request_waits_for_the_menus_states") {
        return;
    }
    let mut w = Unselected::new();
    let (requests, rx) = std::sync::mpsc::channel();
    w.app.channel = Some(craft::automation::ControlChannel::new(rx));
    w.click();
    let (request, reply) = craft::automation::ControlRequest::new("ui.menu.list", json!({}));
    requests.send(request).unwrap();
    assert_eq!(w.frame(w.moved(1.0)), 0, "the first move holds the states back");
    assert!(reply.try_recv().is_err(), "the request waits");
    assert_eq!(w.frame(w.moved(2.0)), 1, "the next frame rebuilds them");
    assert!(reply.try_recv().is_err(), "no frame with the new states has been drawn");
    w.frame(w.moved(3.0));
    assert_eq!(reply.try_recv().expect("the request is answered")["ok"], true);

    // The system menu bar reads the states after a frame drew the older ones.
    w.app.session.execute("select.none", &json!({})).unwrap();
    assert_eq!(w.frame(w.moved(4.0)), 0, "the move holds the states back");
    crate::menus::model::refresh(&mut w.app, &w.ctx);
    let (request, reply) = craft::automation::ControlRequest::new("ui.menu.list", json!({}));
    requests.send(request).unwrap();
    w.frame(w.moved(5.0));
    assert!(reply.try_recv().is_err(), "the last frame drew the older states");
    w.frame(w.moved(6.0));
    assert_eq!(reply.try_recv().expect("the request is answered")["ok"], true);
}

/// #6369: only the selection box remains over the temporary halftone, and the original
/// selection's outlines come back when Preview is turned off or the dialog is cancelled.
#[test]
fn halftone_preview_hides_dot_outlines_and_keeps_selection_bounds() {
    use crate::dialogs::{halftone, host};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.bounding_box = true;
    let original = app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 120, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let original = vectorcraft_doc::NodeId(original);
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    // Whether the selection shows its objects' outlines; the box around it shows throughout.
    let outlined = |app: &mut VectorcraftApp| {
        let tool = app.session.tool_id();
        assert!(super::widgets::bounding_box(app, tool).is_some(), "the selection box is still drawn");
        let app = &*app;
        let st = app.session.active().unwrap();
        !super::selection::outlines(app, st).is_empty()
    };
    let set_preview = |app: &mut VectorcraftApp, on: bool| {
        let id = app.effect_dialogs.halftone.as_ref().map(|o| o.id).expect("Vector Halftone is open");
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "preview", json!(on))).unwrap();
        host::pump(app, &ctx);
    };
    let top = |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| h.open_dialogs().last().map(|d| d.id)).expect("a dialog is open");
    assert!(outlined(&mut app), "the selected ellipse shows its outline");

    app.run("ui.menuDialog", json!({"command": halftone::CMD})).unwrap();
    host::pump(&mut app, &ctx);
    assert!(halftone::previewing(&app));
    assert_ne!(app.session.active().unwrap().selection.objects, vec![original], "the halftone is previewed and selected");
    assert!(!outlined(&mut app), "no outlines over the halftone dots");

    set_preview(&mut app, false);
    assert_eq!(app.session.active().unwrap().selection.objects, vec![original]);
    assert!(outlined(&mut app), "turning Preview off brings the outline back");

    set_preview(&mut app, true);
    assert!(!outlined(&mut app), "turning Preview back on hides the dot outlines again");
    let id = top(&app);
    assert!(app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id)));
    host::pump(&mut app, &ctx);
    assert_eq!(app.session.active().unwrap().selection.objects, vec![original]);
    assert!(outlined(&mut app), "Cancel brings the outline back");

    app.run("ui.menuDialog", json!({"command": "object.move"})).unwrap();
    let id = top(&app);
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "preview", json!(true))).unwrap();
    host::pump(&mut app, &ctx);
    assert!(app.session.in_interaction());
    assert!(outlined(&mut app), "another dialog's preview keeps the outlines");
    assert!(app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id)));
    host::pump(&mut app, &ctx);

    app.run("ui.menuDialog", json!({"command": halftone::CMD})).unwrap();
    host::pump(&mut app, &ctx);
    assert!(!outlined(&mut app));
    // Vector Halftone holds its OK: the pump answers it.
    let id = top(&app);
    crate::tests::picks::answer_dialog(&mut app, id, &[], true);
    assert!(!app.any_dialog_open() && !app.session.in_interaction());
    assert!(outlined(&mut app), "OK brings ordinary outlines back on the applied dots");
}

#[test]
fn halftone_waits_for_the_drawing_that_opened_the_preview() {
    use crate::dialogs::{halftone, host};

    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    let draw = |app: &mut VectorcraftApp, x| {
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.ellipse", json!({"x": x, "y": 40, "width": 60, "height": 40})).unwrap();
        app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    };
    draw(&mut app, 40);
    let first = app.session.doc().unwrap().doc.clone();
    draw(&mut app, 200);
    let second = app.session.doc().unwrap().doc.clone();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("ui.menuDialog", json!({"command": halftone::CMD})).unwrap();
    host::pump(&mut app, &ctx);
    assert!(halftone::previewing(&app));
    let id = app.effect_dialogs.halftone.as_ref().unwrap().id;

    app.run("document.activate", json!({"index": 1})).unwrap();
    app.session.begin_interaction("Other drawing's edit").unwrap();
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|h| h.set_json_field(&ctx, id, "frequency", json!(25))).unwrap();
    host::pump(&mut app, &ctx);
    assert_eq!(app.session.doc().unwrap().doc, second);
    assert_eq!(app.session.doc().unwrap().interaction.as_ref().unwrap().label, "Other drawing's edit");
    dialogs.with(|h| h.confirm_by_id(&ctx, id));
    host::pump(&mut app, &ctx);
    assert!(app.any_dialog_open());
    assert_eq!(app.session.doc().unwrap().doc, second);

    app.run("document.activate", json!({"index": 0})).unwrap();
    host::pump(&mut app, &ctx);
    assert!(halftone::previewing(&app));
    crate::tests::picks::answer_dialog(&mut app, id, &[], true);
    assert!(!app.any_dialog_open());
    assert_ne!(app.session.doc().unwrap().doc, first);
    assert_eq!(app.session.documents()[1].doc, second);
}

// One headless canvas frame → the shapes drawn, `Shape::Vec`s flattened.
fn shapes(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<Shape> {
    let (shapes, mut delta) = frame_output(app, ctx);
    delta.clear();
    shapes
}

/// The shapes of a frame's output, `Shape::Vec`s and retained paint chunks flattened: the canvas's
/// picture slot holds the art's.
fn flat_shapes(clipped: Vec<egui::epaint::ClippedShape>) -> Vec<Shape> {
    crate::tests_labels::flat_painted_shapes(&clipped)
}

/// One headless canvas frame → the shapes drawn ([`flat_shapes`]) and the textures uploaded by it
/// (the art's raster among them, when it was re-rendered).
fn frame_output(app: &mut VectorcraftApp, ctx: &egui::Context) -> (Vec<Shape>, egui::TexturesDelta) {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    let out = ctx.run_ui(raw, |ui| show(app, ui));
    (flat_shapes(out.shapes), out.textures_delta)
}

/// An edit of one object renders the canvas again only where it changed, into its texture; a
/// change of the view renders all of it.
#[test]
fn an_edit_renders_only_its_part_of_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let id = app.run("shape.rectangle", json!({"x":50,"y":50,"width":40,"height":30})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x":250,"y":200,"width":40,"height":30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    // Where the canvas texture changed in a frame, and how much of it.
    let canvas = |app: &VectorcraftApp, mut delta: egui::TexturesDelta| {
        let tex = app.canvas.texture.as_ref().map(|t| t.id());
        let set = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| (d.pos, d.image.size()));
        delta.clear();
        set
    };
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "the first frame renders all of it");
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id]})).unwrap();
    let (_, delta) = frame_output(&mut app, &ctx);
    let (pos, size) = canvas(&app, delta).expect("the edit shows");
    let whole = app.canvas.key.as_ref().map(|k| (k.w as usize, k.h as usize)).unwrap();
    assert!(pos.is_some() && size[0] * size[1] * 10 < whole.0 * whole.1, "a small part of it: {pos:?} {size:?} of {whole:?}");
    // An edit with other render options than the frame shown's renders all of it.
    app.session.prefs.pattern_tile_edge_color = "#ff00ff".into();
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [id]})).unwrap();
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "other options render all of it");
    app.run("view.setZoom", json!({"zoom": 2})).unwrap();
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "a new view renders all of it");
}

/// An edit over art that a part of the canvas would draw with other pixels than the whole canvas
/// does ([`vectorcraft_render::FrameStats::view_sized`]) renders all of it, on this thread too,
/// and shows what a fresh renderer draws: a blur cropped to the view, which the frame shown drew,
/// and an inner glow that fits the view but not the part the edit changed.
#[test]
fn an_edit_over_art_drawn_for_the_frames_size_renders_all_of_it() {
    keeping_color_settings(an_edit_over_art_drawn_for_the_frames_size);
}

fn an_edit_over_art_drawn_for_the_frames_size() {
    for cropped in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.ui.task_bar = false;
        app.ui.view.rulers = false;
        app.canvas.worker_started = true; // every frame on this thread, however long it takes
        app.canvas.renderer.threads = 2;
        let (rect, effect) = if cropped {
            (json!({"x": 0, "y": 0, "width": 400, "height": 300}), json!({"effect": "blur.gaussian", "params": {"radius": 8}}))
        } else {
            (json!({"x": 150, "y": 110, "width": 100, "height": 80}), json!({"effect": "stylize.innerGlow", "params": {"blur": 8}}))
        };
        let art = app.run("shape.rectangle", rect).unwrap()["id"].clone();
        let mut effect = effect;
        effect["ids"] = json!([art]);
        app.run("effect.apply", effect).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 145, "y": 105, "width": 10, "height": 10})).unwrap()["id"].clone();
        let outside = app.run("shape.rectangle", json!({"x": 5000, "y": 5000, "width": 10, "height": 10})).unwrap()["id"].clone();
        app.run("select.none", json!({})).unwrap();
        let ctx = crate::testing::ui_context();
        shapes(&mut app, &ctx);
        // A new view: the next frame renders whole.
        if let Some(vm) = app.view_mut() {
            (vm.zoom, vm.center) = if cropped { (16.0, Point::new(150.0, 110.0)) } else { (1.5, Point::new(200.0, 150.0)) };
        }
        // Where the canvas texture changed in a frame, and its pixels there.
        let canvas = |app: &VectorcraftApp, mut delta: egui::TexturesDelta| {
            let tex = app.canvas.texture.as_ref().map(|t| t.id());
            let set = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| {
                let egui::ImageData::Color(img) = &d.image;
                (d.pos, img.pixels.clone())
            });
            delta.clear();
            set
        };
        let (_, delta) = frame_output(&mut app, &ctx);
        assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "the first frame renders all of it");
        assert_eq!(app.canvas.renderer.stats.view_sized > 0, cropped, "the frame shown drew art for its size: {cropped}");
        assert_eq!(app.canvas.whole_frames, cropped, "the frame records whether its art depends on its size");
        app.run("paint.setFill", json!({"color": "#00ff00", "ids": [outside]})).unwrap();
        let (_, delta) = frame_output(&mut app, &ctx);
        assert!(canvas(&app, delta).is_none(), "an edit outside the view does not upload a new canvas");
        app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id]})).unwrap();
        let (_, delta) = frame_output(&mut app, &ctx);
        let (pos, edited) = canvas(&app, delta).expect("the edit shows");
        assert!(pos.is_none(), "the edit renders all of it, cropped: {cropped}");
        assert_eq!(app.canvas.whole_frames, cropped, "the replacement records its own render stats");
        app.canvas.renderer = vectorcraft_render::Renderer::new();
        app.canvas.renderer.threads = 2;
        app.canvas.key = None;
        let (_, delta) = frame_output(&mut app, &ctx);
        let fresh = canvas(&app, delta).map(|(_, px)| px);
        assert!(fresh.as_ref() == Some(&edited), "what a fresh renderer draws, cropped {cropped}: {}", differing(&edited, fresh.as_deref()));
    }
}

#[test]
fn web_partial_redraws_skip_unchanged_view_sensitive_art() {
    keeping_color_settings(|| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300, "colorMode": "rgb"})).unwrap();
        app.ui.task_bar = false;
        app.ui.view.rulers = false;
        app.canvas.worker_started = true;
        app.canvas.waits_for_still = true;
        app.canvas.renderer.threads = 0;
        let glow = app.run("shape.rectangle", json!({"x": 55, "y": 70, "width": 55, "height": 55})).unwrap()["id"].clone();
        app.run("effect.apply", json!({"ids": [glow], "effect": "stylize.innerGlow", "params": {"blur": 8}})).unwrap();
        let large = app.run("shape.rectangle", json!({"x": -980, "y": -700, "width": 965, "height": 1010})).unwrap()["id"].clone();
        app.run("effect.apply", json!({"ids": [large], "effect": "texture.texturizer", "params": {}})).unwrap();
        let far = app.run("shape.rectangle", json!({"x": 300, "y": 200, "width": 12, "height": 12})).unwrap()["id"].clone();
        let near = app.run("shape.rectangle", json!({"x": 60, "y": 80, "width": 12, "height": 12})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [near], "color": "#ffffff"})).unwrap();
        app.run("select.none", json!({})).unwrap();
        let ctx = crate::testing::ui_context();
        shapes(&mut app, &ctx);
        if let Some(vm) = app.view_mut() {
            (vm.zoom, vm.center) = (1.2, Point::new(200.0, 150.0));
        }
        // Start from a full raster at the chosen view rather than waiting for the reprojected view to settle.
        app.canvas.key = None;
        let read = |app: &mut VectorcraftApp| {
            let (_, mut delta) = frame_output(app, &ctx);
            let tex = app.canvas.texture.as_ref().unwrap().id();
            delta.set.remove(&tex).and_then(|mut uploads| uploads.pop()).expect("the edit uploads canvas pixels")
        };
        let first = read(&mut app);
        assert!(first.pos.is_none());
        assert!(app.canvas.renderer.stats.view_sized > 0, "single-threaded filter layers depend on the frame size");
        let egui::ImageData::Color(first) = first.image;
        let mut composed = (*first).clone();
        for color in ["#ff0000", "#00ff00"] {
            app.run("paint.setFill", json!({"ids": [far], "color": color})).unwrap();
            let delta = read(&mut app);
            let [x, y] = delta.pos.expect("an edit away from the glow uploads only a patch");
            let egui::ImageData::Color(patch) = delta.image;
            for row in 0..patch.height() {
                let start = (y + row) * composed.width() + x;
                composed.pixels[start..start + patch.width()].copy_from_slice(&patch.pixels[row * patch.width()..(row + 1) * patch.width()]);
            }
        }
        let key = app.canvas.key.as_ref().unwrap();
        let view = app.canvas_view().unwrap();
        let (w, h, view) = frame_view(key.pixel, (key.w, key.h), &view, key.ppp);
        let (doc, still) = app.canvas.shown.as_ref().unwrap();
        let drag = vectorcraft_render::RenderOptions { interacting: true, dragging: true, ..still.clone() };
        let mut cold = vectorcraft_render::Renderer::new();
        cold.threads = 0;
        cold.render(doc, w, h, view, &drag);
        assert!(cold.stats.previewed > 0, "a cold renderer draws the large effect at drag resolution");
        app.canvas.renderer.render(doc, w, h, view, &drag);
        assert_eq!(app.canvas.renderer.stats.previewed, 0, "distant canvas patches left the full-resolution effect available for the drag");

        // The old glow's bounds survive successive partial renders, even though neither draws it.
        app.run("paint.setFill", json!({"ids": [near], "color": "#0202ee"})).unwrap();
        let overlap = read(&mut app);
        assert!(overlap.pos.is_none(), "editing inside the old glow's bounds renders the whole frame");
        app.run("paint.setFill", json!({"ids": [near], "color": "#ffffff"})).unwrap();
        let restored = read(&mut app);
        assert!(restored.pos.is_none());
        let egui::ImageData::Color(restored) = restored.image;
        assert_eq!(restored.size, composed.size);
        assert!(restored.pixels == composed.pixels, "partial updates equal a full redraw: {}", differing(&composed.pixels, Some(&restored.pixels)));
        app.run("effect.apply", json!({"ids": [far], "effect": "stylize.innerGlow", "params": {"blur": 8}})).unwrap();
        assert!(read(&mut app).pos.is_none(), "the new glow in the part also requires a whole frame");
    });
}

/// A canvas more device pixels across than the largest texture side the display supports renders
/// its art at fewer pixels a point, within that size, and draws it over the whole canvas. Pixel
/// Preview's region of document pixels stays within it too.
#[test]
fn the_art_renders_within_the_largest_texture_side() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let ctx = crate::testing::ui_context();
    ctx.set_pixels_per_point(2.0);
    // The first frame sets the pixels a point, the second draws at them.
    for _ in 0..2 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            max_texture_side: Some(1024),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| show(&mut app, ui));
        out.textures_delta.clear();
    }
    let rect = app.canvas_view().unwrap().rect;
    assert!(rect.width() * ctx.pixels_per_point() > 1024.0, "the canvas is {rect:?} at {} pixels a point", ctx.pixels_per_point());
    let size = app.canvas.texture.as_ref().map(|t| t.size()).unwrap();
    assert_eq!(size[0].max(size[1]), 1024, "the frame is {size:?} pixels");
    let k = app.canvas.key.clone().unwrap();
    assert!(
        (k.w as f32 / k.ppp - rect.width()).abs() < 1.0 && (k.h as f32 / k.ppp - rect.height()).abs() < 1.0,
        "the frame covers the canvas {rect:?}: {} × {} pixels at {} a point",
        k.w,
        k.h,
        k.ppp
    );

    let view = CanvasView::new(egui::Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 500.0)), Point::new(0.0, 0.0), 0.5);
    let [x0, _, x1, _] = pixel_region(&view, 4096).expect("a region 2,000 document pixels wide");
    assert_eq!(x1 - x0, 2000);
    assert_eq!(pixel_region(&view, 1024), None, "more than the display's largest texture");
}

/// On a display of 2 pixels a point, a canvas whose corner falls between device pixels still draws
/// its art's frame on whole device pixels at its own size, so each frame pixel covers one device
/// pixel and a stroke's edges stay sharp instead of spreading over two device pixels.
#[test]
fn the_art_lands_on_whole_device_pixels() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.canvas.worker_started = true; // every frame on this thread
    let ctx = crate::testing::ui_context();
    ctx.set_pixels_per_point(2.0);
    let mut shapes = vec![];
    // The first frame sets the pixels a point, the second draws at them.
    for _ in 0..2 {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(pos2(31.3, 19.7), vec2(800.3, 600.35))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(&mut app, ui));
        out.textures_delta.clear();
        shapes = flat_shapes(out.shapes);
    }
    let ppp = ctx.pixels_per_point();
    assert_eq!(ppp, 2.0);
    let rect = app.canvas_view().unwrap().rect;
    let off_grid = |c: f32| ((c * ppp) - (c * ppp).round()).abs() > 0.01;
    assert!(off_grid(rect.min.x) || off_grid(rect.min.y), "the canvas {rect:?} starts between device pixels");
    let tex = app.canvas.texture.as_ref().expect("a rendered frame");
    let (tid, size) = (tex.id(), tex.size());
    let drawn = shapes
        .iter()
        .find_map(|s| match s {
            Shape::Mesh(m) if m.texture_id == tid => Some(m.calc_bounds()),
            _ => None,
        })
        .expect("the frame is drawn");
    for (c, what) in [(drawn.min.x, "left"), (drawn.min.y, "top")] {
        assert!(!off_grid(c), "the frame's {what} edge {c} is not on a device pixel");
    }
    assert!((drawn.width() * ppp - size[0] as f32).abs() < 0.01, "{} device pixels across for {} frame pixels", drawn.width() * ppp, size[0]);
    assert!((drawn.height() * ppp - size[1] as f32).abs() < 0.01, "{} device pixels down for {} frame pixels", drawn.height() * ppp, size[1]);
}

/// `rgb` as the display transform `t` shows it.
fn convert8(t: &craft::color_ui::display::DisplayTransform, rgb: [u8; 3]) -> [u8; 3] {
    let mut px = [rgb[0], rgb[1], rgb[2], 255];
    t.apply_rgba8(&mut px);
    [px[0], px[1], px[2]]
}

/// Run a test that compares two renders with the color settings that are active when it starts,
/// and the default proof view. A test on another thread can change the process's active and working
/// settings; this thread keeps its own. The proof view is the whole process's, so it is held still.
fn keeping_color_settings(test: fn()) {
    let _view = crate::testing::DefaultProofView::new();
    vectorcraft_color::cms::with_active(vectorcraft_color::cms::active(), test);
}

/// A placed document's bitmap made in the background renders the canvas again only where the
/// objects showing its file are: both copies of the file are in the part rendered again. A change
/// of the fonts renders all of the canvas of a document that shows a placed document, so the fonts
/// are held steady from before the first frame: the app's background scan of the installed fonts
/// has finished, and no test running alongside changes them.
#[test]
fn a_ready_placed_document_bitmap_renders_only_its_part_of_the_canvas() {
    keeping_color_settings(a_ready_placed_bitmap);
}

fn a_ready_placed_bitmap() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    // A document of one 60 × 30 artboard with a rectangle, placed linked twice.
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 60, "height": 30})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 30})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-redraw-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    let path = path.to_string_lossy().into_owned();
    let ids: Vec<u64> = [[60, 50], [140, 50]]
        .iter()
        .map(|at| {
            let r = app.session.execute("file.place", &json!({"path": path, "at": at})).unwrap();
            assert_eq!(r["linked"], true, "{r}");
            r["ids"][0].as_u64().unwrap()
        })
        .collect();
    app.run("shape.rectangle", json!({"x":250,"y":200,"width":40,"height":30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    // Where the canvas texture changed in a frame, and how much of it.
    let canvas = |app: &VectorcraftApp, mut delta: egui::TexturesDelta| {
        let tex = app.canvas.texture.as_ref().map(|t| t.id());
        let set = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| (d.pos, d.image.size()));
        delta.clear();
        set
    };
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "the first frame renders all of it");
    vectorcraft_testkit::wait_until("the placed document's bitmaps", || !vectorcraft_render::placed_document::busy());
    let (_, delta) = frame_output(&mut app, &ctx);
    let (pos, size) = canvas(&app, delta).expect("the bitmap shows");
    let [px, py] = pos.expect("a part of the canvas");
    let key = app.canvas.key.clone().unwrap();
    let view = Affine::translate((f64::from(key.w) / 2.0, f64::from(key.h) / 2.0))
        * Affine::rotate(key.rot.to_radians())
        * Affine::scale(key.zoom * f64::from(key.ppp))
        * Affine::translate((-key.cx, -key.cy));
    let doc = &app.session.active().unwrap().doc;
    for id in ids {
        let b = doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
        let [x0, y0, x1, y1] = vectorcraft_render::view_pixels(b, view, key.w, key.h).unwrap();
        let inside = x0 as usize >= px && y0 as usize >= py && x1 as usize <= px + size[0] && y1 as usize <= py + size[1];
        assert!(inside, "object {id} at {:?} in the part at {:?} of size {size:?}", [x0, y0, x1, y1], [px, py]);
    }
    assert!(size[0] * size[1] * 2 <= key.w as usize * key.h as usize, "a part of it: {size:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// While an opacity mask is viewed, an edit renders all of the canvas: the mask view shows the
/// mask's coverage wherever its art reaches, past its object's bounds.
#[test]
fn an_edit_while_a_mask_is_viewed_renders_all_of_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let rect =
        |app: &mut VectorcraftApp, x: f64| app.run("shape.rectangle", json!({"x": x, "y": 50, "width": 60, "height": 40})).unwrap()["id"].clone();
    let (obj, mask) = (rect(&mut app, 50.0), rect(&mut app, 70.0));
    app.run("select.set", json!({"ids": [obj, mask]})).unwrap();
    app.run("transparency.makeOpacityMask", json!({})).unwrap();
    app.run("transparency.viewOpacityMask", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    let (_, mut delta) = frame_output(&mut app, &ctx);
    delta.clear();
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [obj]})).unwrap();
    let (_, mut delta) = frame_output(&mut app, &ctx);
    let tex = app.canvas.texture.as_ref().map(|t| t.id());
    let pos = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| d.pos);
    delta.clear();
    assert_eq!(pos, Some(None), "all of it");
}

#[test]
fn preview_picker_samples_one_raster_pixel_for_paper() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 40, "height": 40})).unwrap();
    app.run(
        "prefs.set",
        json!({"values": {
            "canvasColor": "darkGray", "transparencyGridOverride": true, "transparencyGridSize": "medium",
            "transparencyGridColor1": "#cceeff", "transparencyGridColor2": "#884422"
        }}),
    )
    .unwrap();
    app.run("view.transparencyGrid", json!({"on": true})).unwrap();
    let origin = app.session.active().unwrap().doc.artboards[0].rect.origin();
    let rect = egui::Rect::from_min_size(Pos2::ZERO, vec2(64.0, 64.0));
    // The artboard and checker edges land a quarter of the way across their raster pixels.
    let view = CanvasView::new(rect, origin + craft_geom::Vec2::new(11.75, 12.0), 1.0);
    let ctx = crate::testing::ui_context();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let sample = |app: &mut VectorcraftApp, x| {
            let color = raster::sample_color(app, ui, &view, origin + craft_geom::Vec2::new(x, 2.0)).unwrap();
            let [r, g, b, _] = color.to_rgba().0;
            Color32::from_rgb(r, g, b)
        };
        for (edge, color) in [(0.0, Color32::from_rgb(204, 238, 255)), (8.0, Color32::from_rgb(136, 68, 34))] {
            assert_eq!(sample(&mut app, edge - 0.125), color, "paper on the near side of edge {edge}");
            assert_eq!(sample(&mut app, edge + 0.125), color, "paper on the far side of edge {edge}");
        }
        assert_eq!(sample(&mut app, -1.0), Color32::from_gray(90), "the neighboring pasteboard pixel");
    });
    output.textures_delta.clear();
}

/// View › Pixel Preview: magnified, the art shows as the document pixels it rasterizes to (one
/// per point, hard-edged), not as smooth vectors; zoomed out or out of Pixel Preview the canvas
/// renders for the screen again.
#[test]
fn pixel_preview_shows_the_document_pixels() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // Its 1 pt stroke covers a quarter of document pixel 99 and most of pixel 100.
    app.session.execute("shape.rectangle", &json!({"x": 100.25, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    // The art's raster uploaded by one frame: (width, height, hard-edged, pixels).
    let upload = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let up = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            (img.width(), img.height(), d.options.magnification == egui::TextureFilter::Nearest, img.pixels.clone())
        });
        delta.clear();
        up.expect("the art re-rendered")
    };
    let screen = upload(&mut app); // the first frame fits the view to the artboard
    assert!(screen.0 > 600 && !screen.2, "out of Pixel Preview: the screen's pixels, smoothed");
    app.ui.view.pixel_preview = true;
    let view = app.view_mut().unwrap();
    (view.zoom, view.center) = (8.0, Point::new(100.0, 150.0));
    let (w, h, hard, px) = upload(&mut app);
    assert!(hard, "hard-edged pixels");
    assert!(w <= screen.0 / 8 + 2 && h <= screen.1 / 8 + 2, "one pixel per point: {w} × {h}");
    let [x0, y0, x1, y1] = app.canvas.key.as_ref().and_then(|k| k.pixel).expect("the pixels rendered");
    assert_eq!(((x1 - x0) as usize, (y1 - y0) as usize), (w, h));
    // Each document pixel is one texel, anti-aliased by how much of it the art covers.
    let alpha = |x: i64| px[((150 - y0) * w as i64 + x - x0) as usize].a();
    assert!((40..=90).contains(&alpha(99)), "a quarter of pixel 99: {}", alpha(99));
    assert!(alpha(100) > 200, "most of pixel 100: {}", alpha(100));
    assert_eq!((alpha(98), alpha(101)), (0, 255));
    // The pixels are placed over the document rect they cover.
    let s = shapes(&mut app, &ctx);
    let art = app.canvas.texture.as_ref().unwrap().id();
    let Some(Shape::Mesh(mesh)) = s.iter().find(|s| matches!(s, Shape::Mesh(m) if m.texture_id == art)) else { panic!("the art") };
    let xf = app.canvas_view().unwrap();
    let at = xf.to_screen(Point::new(x0 as f64, y0 as f64));
    assert!((mesh.vertices[0].pos - at).length() < 0.01, "{:?} at {at:?}", mesh.vertices[0].pos);
    // Zoomed out, a document pixel is no bigger than a screen pixel: rendered for the screen.
    app.view_mut().unwrap().zoom = 0.5;
    let (w, _, hard, _) = upload(&mut app);
    assert!(w > 600 && !hard, "zoomed out: the screen's pixels");
}

/// Preferences › Performance › Use Monitor Profile for Canvas: with a display profile read, the
/// art is drawn converted into it, and drawn again when the profile or the preference changes.
#[test]
fn the_canvas_is_drawn_through_the_display_profile_while_the_preference_is_on() {
    use crate::display_profile::{Found, Reading};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.session.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    assert!(app.session.prefs.monitor_profile_display, "on by default");
    let ctx = crate::testing::ui_context();
    // How many pixels of the art's raster one frame uploads are `c`, None when it was not re-rendered.
    let count = |app: &mut VectorcraftApp, c: egui::Color32| -> Option<usize> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let n = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().filter(|p| **p == c).count()
        });
        delta.clear();
        n
    };
    let red = egui::Color32::RED;
    let srgb = count(&mut app, red).expect("the first frame");
    assert!(srgb > 1000, "the rectangle in sRGB: {srgb}");
    let p3 = crate::display_profile::tests::p3();
    let t = crate::display_profile::tests::transform();
    let [r, g, b] = convert8(&t, [255, 0, 0]);
    let shown = egui::Color32::from_rgb(r, g, b);
    assert_ne!(shown, red, "sRGB red is less saturated on a wide-gamut display");
    let reading = |found| Reading { display: Some("DP-1".into()), found };
    assert!(app.display_profile.report(reading(Found::Profile { icc: p3.clone(), from: "test".into() })));
    assert_eq!(count(&mut app, shown), Some(srgb), "drawn again, converted");
    // The same profile again: nothing is drawn again.
    assert!(!app.display_profile.report(reading(Found::Profile { icc: p3, from: "test".into() })));
    assert_eq!(count(&mut app, shown), None);
    // Off: drawn again in sRGB.
    app.session.prefs.monitor_profile_display = false;
    assert_eq!(count(&mut app, red), Some(srgb));
    // On again, then the system takes over: sRGB.
    app.session.prefs.monitor_profile_display = true;
    assert_eq!(count(&mut app, shown), Some(srgb));
    app.display_profile.report(reading(Found::System("test".into())));
    assert_eq!(count(&mut app, red), Some(srgb));
}

/// With a display profile, in Overprint Preview translucent art around the artboards is blended
/// with the white canvas before the conversion, as art over the paper is. With the preview off it
/// converts alone, over the pasteboard.
#[test]
fn translucent_art_around_the_artboards_is_blended_with_overprint_previews_white_canvas() {
    keeping_color_settings(translucent_art_around_the_artboards);
}

fn translucent_art_around_the_artboards() {
    use crate::display_profile::{Found, Reading};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread
    // Left of the artboard.
    let outside = app.run("shape.rectangle", json!({"x": -60, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [outside], "color": "#00ff00"})).unwrap();
    app.run("transparency.set", json!({"ids": [outside], "opacity": 50})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    // The whole art raster one frame uploads: its width and its pixels.
    let upload = |app: &mut VectorcraftApp| -> Option<(usize, Vec<egui::Color32>)> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref()?.id();
        let up = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).filter(|d| d.pos.is_none()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            (img.width(), img.pixels.clone())
        });
        delta.clear();
        up
    };
    upload(&mut app).expect("the first frame");
    let v = app.view_mut().unwrap();
    (v.zoom, v.center) = (1.0, Point::new(120.0, 150.0));
    upload(&mut app).expect("the view at 100%");
    let p3 = crate::display_profile::tests::p3();
    let t = crate::display_profile::tests::transform();
    app.display_profile.report(Reading { display: Some("DP-1".into()), found: Found::Profile { icc: p3, from: "test".into() } });
    upload(&mut app).expect("drawn again, converted");
    let white = convert8(&t, [255; 3]);
    // What the canvas shows of pixel `c` over the converted paper `under`, as egui blends it.
    let over = |c: egui::Color32, under: [u8; 3]| {
        let k = 255 - u32::from(c.a());
        [0, 1, 2].map(|i| u32::from(c.to_array()[i]) + (u32::from(under[i]) * k + 127) / 255)
    };
    let plain = |s: egui::Color32| {
        let mut px = s.to_array();
        t.apply_premultiplied_rgba8(&mut px);
        egui::Color32::from_rgba_premultiplied(px[0], px[1], px[2], px[3])
    };
    // The pixel at the translucent rectangle's center, in sRGB (the display profile's preference
    // off) and as the canvas shows it (on).
    let pixel = |app: &mut VectorcraftApp| {
        app.session.prefs.monitor_profile_display = false;
        let (width, srgb) = upload(app).expect("drawn in sRGB");
        let key = app.canvas.key.clone().unwrap();
        let (_, _, view) =
            frame_view(None, (key.w, key.h), &CanvasView::new(egui::Rect::NOTHING, Point::new(key.cx, key.cy), key.zoom).rotation(key.rot), key.ppp);
        let at = view * Point::new(-40.0, 120.0);
        let at = at.y as usize * width + at.x as usize;
        app.session.prefs.monitor_profile_display = true;
        let (_, shown) = upload(app).expect("drawn again, converted");
        (srgb[at], shown[at], app.canvas.key.clone().unwrap())
    };
    let (s, c, key) = pixel(&mut app);
    assert!((50..=205).contains(&s.a()), "the 50% fill: {s:?}");
    assert!(key.backdrop.as_ref().is_some_and(|b| b.everywhere.is_none()), "Preview: the pasteboard is no paper");
    assert_eq!(c, plain(s), "over the pasteboard the art converts alone");
    app.run("view.overprintPreview", json!({"on": true})).unwrap();
    let (s, c, key) = pixel(&mut app);
    assert!((50..=205).contains(&s.a()), "the 50% fill: {s:?}");
    assert_eq!(key.backdrop.as_ref().and_then(|b| b.everywhere), Some([255; 3]), "the white canvas is paper");
    let k = 255 - u32::from(s.a());
    let mix = [0, 1, 2].map(|j| (u32::from(s.to_array()[j]) + (255 * k + 127) / 255).min(255) as u8);
    let (want, got) = (convert8(&t, mix), over(c, white));
    assert!((0..3).all(|j| got[j].abs_diff(u32::from(want[j])) <= 1), "{got:?} shown, {want:?} wanted");
    // The test tells the two apart: the fill converted alone shows another color over the white canvas.
    let alone = over(plain(s), white);
    assert!((0..3).any(|j| alone[j].abs_diff(got[j]) > 2), "{alone:?} and {got:?}");
}

/// With a display profile, translucent art and the anti-aliased edges of art over the paper are
/// blended with the paper in sRGB before the conversion: drawn over the converted paper, each such
/// pixel shows the converted blend. Opaque art, and art over the pasteboard, convert as before. The
/// part an edit renders again and the render worker's frame do the same, a change of the
/// transparency grid renders the art again, and Outline converts the art alone.
#[test]
fn translucent_art_over_the_paper_is_blended_before_the_display_profile() {
    keeping_color_settings(translucent_art_over_the_paper);
}

fn translucent_art_over_the_paper() {
    use crate::display_profile::{Found, Reading};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread
    let half = app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [half], "color": "#ff0000"})).unwrap();
    app.run("transparency.set", json!({"ids": [half], "opacity": 50})).unwrap();
    let disc = app.run("shape.ellipse", json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [disc], "color": "#2040c0"})).unwrap();
    // Left of the artboard, over the pasteboard.
    let outside = app.run("shape.rectangle", json!({"x": -60, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [outside], "color": "#00ff00"})).unwrap();
    app.run("transparency.set", json!({"ids": [outside], "opacity": 50})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    // The art's raster one frame uploads: where it goes ([x, y] for a part), its width and its pixels.
    let upload = |app: &mut VectorcraftApp| -> Option<(Option<[usize; 2]>, usize, Vec<egui::Color32>)> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref()?.id();
        let up = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            (d.pos, img.width(), img.pixels.clone())
        });
        delta.clear();
        up
    };
    upload(&mut app).expect("the first frame");
    let v = app.view_mut().unwrap();
    (v.zoom, v.center) = (1.0, Point::new(120.0, 150.0));
    let (_, width, srgb) = upload(&mut app).expect("the view at 100%");
    let key = app.canvas.key.clone().unwrap();
    assert!(key.backdrop.is_none(), "no display profile: nothing to blend");
    let p3 = crate::display_profile::tests::p3();
    let t = crate::display_profile::tests::transform();
    app.display_profile.report(Reading { display: Some("DP-1".into()), found: Found::Profile { icc: p3, from: "test".into() } });
    let (_, _, shown) = upload(&mut app).expect("drawn again, converted");
    let key = app.canvas.key.clone().unwrap();
    assert!(key.backdrop.is_some());
    let white = convert8(&t, [255; 3]);
    // What the canvas shows of pixel `c` over the converted paper `under`, as egui blends it.
    let over = |c: egui::Color32, under: [u8; 3]| {
        let k = 255 - u32::from(c.a());
        [0, 1, 2].map(|i| u32::from(c.to_array()[i]) + (u32::from(under[i]) * k + 127) / 255)
    };
    let plain = |s: egui::Color32| {
        let mut px = s.to_array();
        t.apply_premultiplied_rgba8(&mut px);
        egui::Color32::from_rgba_premultiplied(px[0], px[1], px[2], px[3])
    };
    let (view_w, view_h) = (key.w, key.h);
    let (_, _, view) =
        frame_view(None, (view_w, view_h), &CanvasView::new(egui::Rect::NOTHING, Point::new(key.cx, key.cy), key.zoom).rotation(key.rot), key.ppp);
    let to_doc = view.inverse();
    let (mut blended, mut beside) = (0, 0);
    for (i, (s, c)) in srgb.iter().zip(&shown).enumerate() {
        let p = to_doc * Point::new((i % width) as f64 + 0.5, (i / width) as f64 + 0.5);
        if s.a() == 0 || s.a() == 255 {
            assert_eq!(*c, plain(*s), "opaque and empty pixels convert as before, at {p:?}");
        } else if (1.0..399.0).contains(&p.x) && (1.0..299.0).contains(&p.y) {
            let k = 255 - u32::from(s.a());
            let mix = [0, 1, 2].map(|j| (u32::from(s.to_array()[j]) + (255 * k + 127) / 255).min(255) as u8);
            let want = convert8(&t, mix);
            let got = over(*c, white);
            assert!((0..3).all(|j| got[j].abs_diff(u32::from(want[j])) <= 1), "at {p:?}: {got:?} shown, {want:?} wanted");
            blended += 1;
        } else if p.x < -1.0 {
            assert_eq!(*c, plain(*s), "over the pasteboard the art converts alone, at {p:?}");
            beside += 1;
        }
    }
    assert!(blended > 1000 && beside > 500, "{blended} pixels over the paper, {beside} over the pasteboard");
    // The test tells the two apart: the fill converted alone, over the converted paper, shows another color.
    let at = view * Point::new(200.0, 150.0);
    let at = at.y as usize * width + at.x as usize;
    let (s, c) = (srgb[at], shown[at]);
    assert!((50..=205).contains(&s.a()), "the 50% fill at the center: {s:?}");
    let alone = over(plain(s), white);
    assert!((0..3).any(|j| alone[j].abs_diff(over(c, white)[j]) > 2), "{alone:?} and {:?}", over(c, white));
    // The render worker's frame of the same key is the same.
    let opts = app.canvas.shown.as_ref().unwrap().1.clone();
    let doc = app.session.active().unwrap().doc.clone();
    let display = app.display_profile.transform(true);
    let job = |key: &CacheKey, doc: &std::sync::Arc<vectorcraft_doc::Document>| crate::render_worker::Job {
        key: key.clone(),
        doc: doc.clone(),
        w: view_w,
        h: view_h,
        view,
        opts: opts.clone(),
        scope: vectorcraft_engine::file_access::ScopeHandle::capture(),
        effects: Default::default(),
        may_copy: false,
        may_keep: false,
        display: display.clone(),
    };
    let worker = crate::canvas::render_job(&mut vectorcraft_render::Renderer::new(), &mut None, &job(&key, &doc)).img;
    let near = |a: &[u8], b: egui::Color32| a.iter().zip(b.to_array()).all(|(x, y)| x.abs_diff(y) <= 1);
    let worker: &[u8] = bytemuck::cast_slice(&worker.pixels);
    assert!(worker.as_chunks::<4>().0.iter().zip(&shown).all(|(a, b)| near(a, *b)), "the worker's frame matches");
    // An edit renders its part again, blended too.
    app.run("paint.setFill", json!({"ids": [half], "color": "#0000ff"})).unwrap();
    let (pos, part_w, part) = upload(&mut app).expect("the edit shows");
    let [x0, y0] = pos.expect("only its part");
    let key = app.canvas.key.clone().unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let whole = crate::canvas::render_job(&mut vectorcraft_render::Renderer::new(), &mut None, &job(&key, &doc)).img;
    let whole = bytemuck::cast_slice::<u32, u8>(&whole.pixels).as_chunks::<4>().0;
    for (i, c) in part.iter().enumerate() {
        let at = (y0 + i / part_w) * view_w as usize + x0 + i % part_w;
        assert!(near(&whole[at], *c), "the part matches the whole frame at {at}: {c:?}, {:?}", whole[at]);
    }
    assert!(part.iter().filter(|c| c.a() != 0 && c.a() != 255).count() > 1000, "the blue fill is in the part");
    // The transparency grid replaces the paper under the art: drawn again.
    app.run("view.transparencyGrid", json!({"on": true})).unwrap();
    assert!(upload(&mut app).is_some_and(|(pos, ..)| pos.is_none()), "the grid renders the art again");
    assert!(app.canvas.key.as_ref().and_then(|k| k.backdrop.as_ref()).is_some_and(|b| b.grid.is_some()));
    // Outline: the white canvas is the interface's, so the art converts alone.
    app.run("view.outline", json!({})).unwrap();
    upload(&mut app).expect("Outline renders again");
    assert!(app.canvas.key.as_ref().is_some_and(|k| k.outline && k.backdrop.is_none()));
}

/// View › Hide Template (#2000): a template layer's art leaves the canvas, and Show Template
/// draws it again, dimmed as before; each re-renders at once.
#[test]
fn hide_template_leaves_template_layers_off_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id.0;
    app.session.execute("layer.template", &json!({"ids": [layer], "on": true})).unwrap();
    let ctx = crate::testing::ui_context();
    // How many pixels of the art's raster one frame uploads are painted, None when it was not
    // re-rendered.
    let painted = |app: &mut VectorcraftApp| -> Option<usize> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let n = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().filter(|c| c.a() != 0).count()
        });
        delta.clear();
        n
    };
    let shown = painted(&mut app).expect("the first frame renders the art");
    assert!(shown > 1000, "the template layer's art is drawn: {shown} pixels");
    assert_eq!(app.run("view.template", json!({})).unwrap(), json!(false));
    assert_eq!(painted(&mut app), Some(0), "Hide Template re-renders without the template layer");
    assert_eq!(painted(&mut app), None, "nothing changed: no re-render");
    assert_eq!(app.run("view.template", json!({})).unwrap(), json!(true));
    assert_eq!(painted(&mut app), Some(shown), "Show Template draws it again as before");
}

/// General › Anti-aliased Artwork (#394): on (the default), the art's edges are smoothed on
/// screen; off, every pixel is either painted or not, and turning it either way re-renders.
#[test]
fn anti_aliased_artwork_preference_smooths_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // Render on this thread: the worker's frame would land later than the test looks.
    app.canvas.worker_started = true;
    // A disc: its edge crosses pixels at every angle.
    app.session.execute("shape.ellipse", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    let ctx = crate::testing::ui_context();
    // The alphas of the art's raster uploaded by one frame, None when it was not re-rendered.
    let alphas = |app: &mut VectorcraftApp| -> Option<Vec<u8>> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let alphas = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().map(|c| c.a()).collect()
        });
        delta.clear();
        alphas
    };
    let partial = |a: &[u8]| a.iter().filter(|&&a| a != 0 && a != 255).count();
    let on = alphas(&mut app).expect("the first frame renders the art");
    assert!(partial(&on) > 50, "anti-aliased: edge pixels partly covered ({} of them)", partial(&on));
    assert!(alphas(&mut app).is_none(), "nothing changed: no re-render");
    app.session.execute("prefs.set", &json!({"key": "antiAliasedArtwork", "value": false})).unwrap();
    let off = alphas(&mut app).expect("the preference change re-renders");
    assert_eq!(partial(&off), 0, "hard edges: every pixel painted or not");
    assert!(off.iter().filter(|&&a| a == 255).count() > 1000, "the disc is still painted");
    app.session.execute("prefs.set", &json!({"key": "antiAliasedArtwork", "value": true})).unwrap();
    assert!(partial(&alphas(&mut app).expect("re-rendered")) > 50, "smooth again");
}

/// Type › Highlight Substituted Fonts: on (the default), type in a missing font has pink
/// behind it on the canvas; off, it does not, and turning it either way re-renders.
#[test]
fn highlight_substituted_fonts_preference_reaches_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    app.session.execute("text.create", &json!({"x": 20, "y": 120, "text": "Hamburg", "size": 60, "font": "Missing Family"})).unwrap();
    let ctx = crate::testing::ui_context();
    // How many pink pixels the art's raster uploaded by one frame has, None when it was not
    // re-rendered.
    let pink = |app: &mut VectorcraftApp| -> Option<usize> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let n = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().filter(|c| c.a() != 0 && c.r() > c.g().saturating_add(30) && c.b() > c.g()).count()
        });
        delta.clear();
        n
    };
    let on = pink(&mut app).expect("the first frame renders the art");
    assert!(on > 100, "on by default: the text has pink behind it ({on} pixels)");
    assert!(app.canvas.shown.as_ref().is_some_and(|(_, o)| o.highlight_substituted_fonts));
    app.session.execute("prefs.set", &json!({"key": "highlightSubstitutedFonts", "value": false})).unwrap();
    assert_eq!(pink(&mut app), Some(0), "the preference off re-renders without the highlight");
    assert!(app.canvas.key.as_ref().is_some_and(|k| !k.highlight_substituted_fonts));
    app.session.execute("prefs.set", &json!({"key": "highlightSubstitutedFonts", "value": true})).unwrap();
    assert_eq!(pink(&mut app), Some(on), "on again, as before");
}

/// Images whose pixels can't be decoded draw as crossed boxes on the canvas, and the status
/// bar reports each of them once: two such images give one message, and later frames that
/// draw them again give none.
#[test]
fn undecodable_images_are_marked_and_reported_once() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    // PNGs of noisy pixels cut off halfway: their headers read, their pixels don't decode.
    let cut = |w: u32| {
        let img = image::RgbaImage::from_fn(w, 41, |x, y| image::Rgba([(x * 37 + y * 101) as u8, (x * y) as u8, (x ^ y) as u8, 255]));
        let mut png = vec![];
        {
            let __dyn: image::DynamicImage = img.into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| png.extend_from_slice(&__b))
        }
        .unwrap();
        png.truncate(png.len() / 2);
        png
    };
    {
        let st = app.session.doc_mut().unwrap();
        let d = std::sync::Arc::make_mut(&mut st.doc);
        for (i, w) in [53u32, 59].into_iter().enumerate() {
            let key = format!("cut{i}");
            d.images.insert(key.clone(), ImageBlob::new("image/png", cut(w)));
            let im = ImageObject {
                key,
                width: w,
                height: 41,
                xf: Affine::translate((40.0 + 150.0 * i as f64, 100.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let (id, layer) = (d.alloc_id(), d.layers[0].id);
            d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        }
        st.revision += 1;
    }
    let ctx = crate::testing::ui_context();
    app.status("");
    frame(&mut app, &ctx, vec![]);
    assert!(app.canvas.shown.as_ref().is_some_and(|(_, o)| o.mark_undecoded_images), "the canvas marks them");
    assert_eq!(app.ui.status, "2 images couldn't be decoded and show as crossed boxes");
    app.status("");
    app.session.doc_mut().unwrap().revision += 1;
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.ui.status, "", "said once");
}

/// The plug-in effects a document's first view leaves out past its budget are reported in the
/// status bar once, in the singular or the plural, and Effect › Refresh Deferred Effects is
/// enabled until it has run them.
#[test]
fn the_first_view_reports_the_plug_in_effects_it_deferred() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use vectorcraft_plugins::wat as tpl;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.canvas.worker_started = true; // render on this thread
    let module = tpl::module(&tpl::manifest("test.ui.deferred", "effect", "{}"), tpl::ECHO, "", 1);
    app.session.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(module).unwrap())})).unwrap();
    // Each reading of the clock is 3 s later: the first run's result comes back after the budget,
    // and no later run starts.
    let step = std::sync::Arc::new(AtomicU64::new(3_000));
    let ctx = crate::testing::ui_context();
    for (count, said) in [
        (2, "Opened with 2 plug-in effects deferred. Effect › Refresh Deferred Effects runs them."),
        (1, "Opened with 1 plug-in effect deferred. Effect › Refresh Deferred Effects runs it."),
    ] {
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        // Art the plug-in has not been given before: a result it gave is kept and drawn at once.
        for i in 0..count {
            let x = 31.0 + 97.0 * f64::from(i) + 13.0 * f64::from(count);
            let id = app.session.execute("shape.rectangle", &json!({"x": x, "y": 47, "width": 23, "height": 29})).unwrap()["id"].clone();
            app.session.execute("effect.apply", &json!({"ids": [id], "effect": "plugin.test.ui.deferred"})).unwrap();
        }
        app.session.execute("select.none", &json!({})).unwrap();
        let (now, by) = (std::sync::Arc::new(AtomicU64::new(0)), step.clone());
        let clock: vectorcraft_plugins::deferred::Clock =
            std::sync::Arc::new(move || Some(now.fetch_add(by.load(Ordering::Relaxed), Ordering::Relaxed)));
        app.session.doc_mut().unwrap().plugin_effects = vectorcraft_plugins::deferred::Deferrals::with_clock(clock);
        step.store(3_000, Ordering::Relaxed);
        app.status("");
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.ui.status, said);
        assert!(crate::menus::enabled(&app, "effect.refreshDeferred"));
        app.status("");
        app.session.doc_mut().unwrap().revision += 1;
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.ui.status, "", "said once");
        step.store(0, Ordering::Relaxed);
        app.session.execute("effect.refreshDeferred", &json!({})).unwrap();
        assert!(!crate::menus::enabled(&app, "effect.refreshDeferred"), "nothing is left deferred");
    }
}

/// The render worker's side of a controlled worker: the test thread renders the jobs the canvas
/// queues, with [`crate::render_worker::render`] and the worker's own renderer and last frame.
struct WorkerSide {
    jobs: crate::render_worker::Jobs,
    done: crate::render_worker::TestDoneSender,
    renderer: vectorcraft_render::Renderer,
    kept: Option<crate::canvas::KeptFrame>,
}

impl WorkerSide {
    /// A controlled worker for the canvas, and its side.
    fn start() -> (crate::render_worker::Worker, Self) {
        let (worker, jobs, done) = crate::render_worker::Worker::test_channel();
        (worker, Self { jobs, done, renderer: vectorcraft_render::Renderer::new(), kept: None })
    }

    /// Render the newest job queued, as the worker thread does, and send its frame with a time of
    /// 50 ms: the canvas then keeps sending the document's frames to the worker. False when no job
    /// is queued.
    fn render(&mut self) -> bool {
        let Ok(job) = self.jobs.try_recv() else { return false };
        let done = crate::render_worker::render(&mut self.renderer, &mut self.kept, job);
        self.done.send(crate::render_worker::Done { ms: 50.0, ..done }).is_ok()
    }
}

/// A drag of an object with raster effects (#1257): the drag's frames render while
/// interacting and draw the object's drop shadow and filtered content from the rasters of the
/// frame before; the frame after the drag renders without `interacting`, on the render worker,
/// and draws what a fresh renderer draws. The worker is a controlled one ([`WorkerSide`]).
#[test]
fn dragging_an_object_with_raster_effects_draws_its_rasters_moved() {
    keeping_color_settings(dragging_with_raster_effects);
}

fn dragging_with_raster_effects() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 80, "width": 120, "height": 90})).unwrap()["id"].clone();
    for effect in ["stylize.dropShadow", "texture.craquelure"] {
        app.run("effect.apply", json!({"effect": effect, "ids": [id]})).unwrap();
    }
    let ctx = crate::testing::ui_context();
    // The art's raster uploaded by one frame, None when it was not re-rendered.
    let upload = |app: &mut VectorcraftApp| -> Option<Vec<Color32>> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let px = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.clone()
        });
        delta.clear();
        px
    };
    upload(&mut app).expect("the first frame renders the art");
    app.select_tool("selection");
    let view = app.view_info();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 125.0), view).unwrap();
    for step in [1.0, 2.0, 3.0] {
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 160.0 + 7.3 * step, 125.0 + 2.1 * step), view).unwrap();
        upload(&mut app).expect("each frame of the drag renders");
        assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting), "step {step}");
        assert_eq!(app.canvas.renderer.stats.moved, 2, "the shadow and the filtered content, step {step}");
        assert!(app.canvas.moved);
    }
    // The frame after the drag runs the effects again: on the worker, while the canvas shows
    // the drag's last frame.
    let (worker, mut side) = WorkerSide::start();
    app.canvas.worker = Some(worker);
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 181.9, 131.3), view).unwrap();
    assert!(upload(&mut app).is_none(), "not rendered on this thread");
    assert!(app.canvas.worker.as_ref().and_then(|w| w.pending.as_ref()).is_some_and(|k| !k.interacting), "sent to the worker");
    assert!(side.render(), "the worker renders the frame");
    let after = upload(&mut app).expect("the worker's frame arrives");
    assert!(app.canvas.key.as_ref().is_some_and(|k| !k.interacting));
    assert!(!app.canvas.moved);
    app.canvas.worker = None;
    app.canvas.renderer = vectorcraft_render::Renderer::new();
    app.canvas.key = None;
    assert!(upload(&mut app) == Some(after), "the frame after the drag is what a fresh renderer draws");
}

/// A tool's drag on the canvas renders with `dragging` (#2558). At 3200% a rectangle with
/// Texturizer covers more than the raster budget, so its raster is cropped to the view: the first
/// frame of a Selection tool drag filters its content at the drag's lower resolution, and the
/// next moves that raster with the rectangle. The
/// frame after the drag draws what a fresh renderer draws. A dialog's preview, an interaction
/// without a drag, renders without `dragging` and draws the same.
#[test]
fn a_drag_on_the_canvas_draws_raster_effects_at_a_lower_resolution() {
    keeping_color_settings(|| a_drag_at_a_lower_resolution(false));
}

#[test]
fn a_whole_drag_preview_keeps_the_next_canvas_render_whole() {
    keeping_color_settings(|| a_drag_at_a_lower_resolution(true));
}

fn a_drag_at_a_lower_resolution(fits_frame: bool) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 80, "width": 200, "height": 150})).unwrap()["id"].clone();
    app.run("effect.apply", json!({"effect": "texture.texturizer", "ids": [id]})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    // One headless frame on a 1920 × 1200 window (a view larger than the drag's budget) with
    // `events` → the art's raster it uploaded, None when it was not re-rendered.
    let run = |app: &mut VectorcraftApp, events: Vec<egui::Event>| -> Option<Vec<Color32>> {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1200.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        let art = app.canvas.texture.as_ref().map(|t| t.id());
        let px = out.textures_delta.set.iter().find(|e| Some(*e.0) == art).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.clone()
        });
        out.textures_delta.clear();
        px
    };
    run(&mut app, vec![]);
    if let Some(vm) = app.view_mut() {
        (vm.zoom, vm.center) = (if fits_frame { 6.4 } else { 32.0 }, Point::new(200.0, 155.0));
    }
    let still = run(&mut app, vec![]).expect("the zoomed view renders");
    assert_eq!(app.canvas.renderer.stats.previewed, 0, "a still frame");
    let at = app.canvas_view().unwrap().rect.center();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    run(&mut app, vec![egui::Event::PointerMoved(at)]);
    run(&mut app, vec![button(at, true)]);
    if fits_frame {
        // Force the first move to draw a whole frame without a previous effect raster.
        app.canvas.renderer = vectorcraft_render::Renderer::new();
        app.canvas.key = None;
    }
    for step in [1.0, 2.0] {
        let drawn = run(&mut app, vec![egui::Event::PointerMoved(at + vec2(13.0, 7.0) * step)]).expect("each frame of the drag renders");
        assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting && k.dragging), "step {step}");
        // Cropped to the view, the first frame's raster moves with the rectangle on the second.
        let filtered = usize::from(fits_frame || step == 1.0);
        assert_eq!(app.canvas.renderer.stats.previewed, filtered, "the filtered content, step {step}");
        if fits_frame {
            assert_eq!(app.canvas.renderer.stats.view_sized, 0, "only the drag budget reduced the raster");
            assert!(app.canvas.whole_frames, "a whole drag preview cannot accept a full-resolution patch");
        }
        assert!(app.canvas.moved);
        assert!(drawn != still, "the rectangle moved, step {step}");
    }
    let after = run(&mut app, vec![button(at + vec2(26.0, 14.0), false)]).expect("the frame after the drag renders");
    assert!(app.canvas.key.as_ref().is_some_and(|k| !k.interacting && !k.dragging));
    assert_eq!(app.canvas.renderer.stats.previewed, 0, "the frame after the drag");
    assert!(!app.canvas.moved);
    app.canvas.renderer = vectorcraft_render::Renderer::new();
    app.canvas.key = None;
    let fresh = run(&mut app, vec![]);
    assert!(fresh.as_ref() == Some(&after), "the frame after the drag is what a fresh renderer draws: {}", differing(&after, fresh.as_deref()));
    // A dialog's preview: an interaction, and no drag.
    app.session.begin_interaction("Texturizer").unwrap();
    app.session.preview("effect.setParams", &json!({"index": 0, "item": null, "ids": [id], "params": {"relief": 20}})).unwrap();
    let preview = run(&mut app, vec![]).expect("the preview renders");
    assert!(preview != after, "the preview changes the art");
    assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting && !k.dragging));
    assert_eq!(app.canvas.renderer.stats.previewed, 0);
    app.canvas.renderer = vectorcraft_render::Renderer::new();
    app.canvas.key = None;
    let fresh = run(&mut app, vec![]);
    assert!(fresh.as_ref() == Some(&preview), "a dialog's preview draws the effect at full resolution: {}", differing(&preview, fresh.as_deref()));
}

/// Where frame `b` differs from `a`: how many pixels, the first, and the largest channel difference.
fn differing(a: &[Color32], b: Option<&[Color32]>) -> String {
    let Some(b) = b else { return "not rendered".into() };
    if a.len() != b.len() {
        return format!("{} pixels against {}", b.len(), a.len());
    }
    let diff: Vec<(usize, u8)> = a
        .iter()
        .zip(b)
        .enumerate()
        .filter(|(_, (p, q))| p != q)
        .map(|(i, (p, q))| (i, p.to_array().iter().zip(q.to_array()).map(|(x, y)| x.abs_diff(y)).max().unwrap_or(0)))
        .collect();
    let first = diff.first().map(|&(i, _)| (i, a[i], b[i]));
    let most = diff.iter().map(|d| d.1).max().unwrap_or(0);
    format!("{} of {} pixels, first {first:?}, at most {most} apart", diff.len(), a.len())
}

/// Dragging a small square over an A4 page filled by a rectangle blurred by 500 pt, at 200%:
/// the blur reaches far past the raster budget, so the still frame keeps the backdrop's raster
/// cropped to the view, and each frame of a Selection tool drag draws it from there instead of
/// previewing it at the drag's lower resolution: on this thread, and on the worker, where the
/// frames of a heavy document render. The worker is a controlled one ([`WorkerSide`]).
#[test]
fn a_drag_over_a_wide_blur_draws_the_blur_from_the_still_frame() {
    keeping_color_settings(a_drag_over_a_wide_blur);
}

fn a_drag_over_a_wide_blur() {
    for on_worker in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 595, "height": 842})).unwrap();
        app.canvas.worker_started = true; // no worker unless `on_worker`
        let back = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 595, "height": 842})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [back], "color": "#1a4ce6"})).unwrap();
        app.run("effect.apply", json!({"effect": "blur.gaussian", "params": {"radius": 500}, "ids": [back]})).unwrap();
        let square = app.run("shape.rectangle", json!({"x": 260, "y": 380, "width": 60, "height": 60})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [square]})).unwrap();
        app.select_tool("selection");
        let ctx = crate::testing::ui_context();
        // One headless frame with `events`, then, with a worker, its frames rendered and shown
        // until none is pending.
        let run = |app: &mut VectorcraftApp, side: &mut Option<WorkerSide>, events: Vec<egui::Event>| {
            let frame = |app: &mut VectorcraftApp, events| {
                let raw =
                    egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 870.0))), events, ..Default::default() };
                let mut out = ctx.run_ui(raw, |ui| show(app, ui));
                out.textures_delta.clear();
            };
            frame(app, events);
            for _ in 0..8 {
                if !side.as_mut().is_some_and(WorkerSide::render) {
                    break;
                }
                frame(app, vec![]);
            }
            assert!(app.canvas.worker.as_ref().is_none_or(|w| w.pending.is_none()), "the worker's frame is shown");
        };
        let moved = |app: &VectorcraftApp| if on_worker { app.canvas.moved } else { app.canvas.renderer.stats.moved > 0 };
        let mut side = None;
        run(&mut app, &mut side, vec![]);
        if let Some(vm) = app.view_mut() {
            (vm.zoom, vm.center) = (2.0, Point::new(290.0, 410.0));
        }
        if on_worker {
            let (worker, worker_side) = WorkerSide::start();
            app.canvas.worker = Some(worker);
            app.canvas.last_ms = 50.0;
            side = Some(worker_side);
        }
        run(&mut app, &mut side, vec![]);
        assert_eq!(app.canvas.from_worker, on_worker);
        assert!(!moved(&app), "a still frame, on the worker: {on_worker}");
        let at = app.canvas_view().unwrap().rect.center();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        run(&mut app, &mut side, vec![egui::Event::PointerMoved(at)]);
        run(&mut app, &mut side, vec![button(at, true)]);
        for step in [1.0, 2.0, 3.0] {
            run(&mut app, &mut side, vec![egui::Event::PointerMoved(at + vec2(13.0, 7.0) * step)]);
            assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting && k.dragging), "step {step}, on the worker: {on_worker}");
            assert_eq!(app.canvas.from_worker, on_worker, "step {step}");
            assert!(!moved(&app), "the blur drawn from the still frame's raster, step {step}, on the worker: {on_worker}");
        }
        run(&mut app, &mut side, vec![button(at + vec2(39.0, 21.0), false)]);
        let info = app.run("document.inspect", json!({})).unwrap();
        let children = info["layers"][0]["children"].as_array().unwrap().clone();
        let x0 = |id: &serde_json::Value| children.iter().find(|c| c["id"] == *id).unwrap()["bounds"]["x"].as_f64().unwrap();
        assert!(x0(&square) > 270.0 && x0(&back) == 0.0, "the square moved, the backdrop did not");
        app.canvas.worker = None;
    }
}

/// A Selection tool drag of a group of flat rectangles at 300%, with its frames on the render
/// worker, renders the canvas once, at the first frame of the drag: the frame without the group and
/// the group on its own. The later frames of the drag draw the group over that frame without
/// rendering. The frame after the drag renders whole and is what a fresh renderer draws. The worker
/// is a controlled one ([`WorkerSide`]).
#[test]
fn a_drag_of_flat_art_renders_the_canvas_once_on_the_worker() {
    keeping_fonts_and_color_settings(a_drag_of_flat_art_on_the_worker);
}

fn a_drag_of_flat_art_on_the_worker() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // no worker until the test's own
    app.ui.view.smart_guides = false;
    let back = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 400, "height": 300})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [back], "color": "#d0d4d8"})).unwrap();
    let mut ids = vec![];
    for (x, color) in [(60, "#c02040"), (130, "#2040c0"), (200, "#20a040"), (270, "#e0a020")] {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 80, "width": 60, "height": 140})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
        ids.push(id);
    }
    app.run("select.set", json!({"ids": ids})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    // One headless frame with `events` → the art's raster it uploaded, None when it uploaded none.
    let frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| -> Option<Vec<Color32>> {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 870.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        let art = app.canvas.texture.as_ref().map(|t| t.id());
        let px = out.textures_delta.set.iter().find(|e| Some(*e.0) == art).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.clone()
        });
        out.textures_delta.clear();
        px
    };
    frame(&mut app, vec![]);
    if let Some(vm) = app.view_mut() {
        (vm.zoom, vm.center) = (3.0, Point::new(230.0, 150.0));
    }
    let (worker, mut side) = WorkerSide::start();
    app.canvas.worker = Some(worker);
    app.canvas.last_ms = 50.0;
    // One frame with `events`, then each frame it queued on the worker rendered and shown → for each
    // of those, whether it is a frame of a drag, and the whole frames and layers it rendered; and the
    // art's raster the last frame uploaded.
    let mut run = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let mut shown = frame(app, events);
        let mut renders: Vec<(bool, usize, usize)> = vec![];
        for _ in 0..8 {
            let Ok(job) = side.jobs.try_recv() else { break };
            let dragging = job.key.dragging;
            let counts = || (super::raster::WHOLE_RENDERS.get(), super::raster::LAYER_RENDERS.get());
            let before = counts();
            let done = crate::render_worker::render(&mut side.renderer, &mut side.kept, job);
            let after = counts();
            side.done.send(crate::render_worker::Done { ms: 50.0, ..done }).unwrap();
            renders.push((dragging, after.0 - before.0, after.1 - before.1));
            shown = frame(app, vec![]);
        }
        (renders, shown)
    };
    run(&mut app, vec![]);
    assert!(app.canvas.from_worker, "the worker drew the frame shown");
    let at = app.canvas_view().unwrap().rect.center();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    run(&mut app, vec![egui::Event::PointerMoved(at)]);
    run(&mut app, vec![button(at, true)]);
    for step in [1.0, 2.0, 3.0, 4.0] {
        let (renders, _) = run(&mut app, vec![egui::Event::PointerMoved(at - vec2(13.0, 7.0) * step)]);
        let rendered: (bool, usize, usize) = if step == 1.0 { (true, 1, 1) } else { (true, 0, 0) };
        assert_eq!(renders, [rendered], "step {step}: the drag's frame on the worker, and the whole frames and layers it rendered");
    }
    let (renders, after) = run(&mut app, vec![button(at - vec2(52.0, 28.0), false)]);
    assert_eq!(renders, [(false, 1, 0)], "the frame after the drag renders whole");
    let after = after.expect("the frame after the drag is shown");
    app.canvas.worker = None;
    app.canvas.renderer = vectorcraft_render::Renderer::new();
    app.canvas.key = None;
    let fresh = frame(&mut app, vec![]);
    assert!(fresh.as_ref() == Some(&after), "the frame after the drag is what a fresh renderer draws: {}", differing(&after, fresh.as_deref()));
}

/// An interaction's whole frames (here after a new zoom) stay on the worker once it drew the frame
/// shown, however fast that frame was: the worker's renderer keeps the effect rasters that made it
/// fast, and this thread's renderer, without them, would draw the next frame slowly. Without a
/// frame from the worker, a fast frame renders on this thread as before.
#[test]
fn an_interaction_stays_on_the_worker_that_drew_the_frame_shown() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // the first frame renders on this thread
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    for from_worker in [true, false] {
        app.canvas.worker = crate::render_worker::Worker::spawn(ctx.clone());
        (app.canvas.from_worker, app.canvas.last_ms) = (from_worker, 1.0);
        app.session.begin_interaction("Preview").unwrap();
        if let Some(vm) = app.view_mut() {
            vm.zoom *= 1.25;
        }
        shapes(&mut app, &ctx);
        let pending = app.canvas.worker.as_ref().and_then(|w| w.pending.as_ref()).is_some_and(|k| k.interacting);
        assert_eq!(pending, from_worker, "sent to the worker: {from_worker}");
        if !from_worker {
            assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting), "rendered on this thread");
        }
        app.session.cancel_interaction().unwrap();
        app.canvas.worker = None;
        shapes(&mut app, &ctx);
    }
}

/// A Pen drag over a frame the worker drew draws the press's anchor and each move's curve into
/// that frame, here, in the frame of the press or the move: each shows the document's revision and
/// queues nothing on the worker. When the frame shown drew effect rasters
/// from before their objects moved, or when a part drawn here would have differed from it, the
/// next move renders on the worker, and the moves after the worker's frame are drawn here again.
/// A frame of an older revision on its way does not hold a move back. After a move whose patch
/// took over 8 ms, the moves render on the worker.
#[test]
fn a_pen_drag_over_a_worker_frame_draws_each_move_in_its_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for i in 0..60 {
        let (x, y) = (f64::from(i % 10) * 40.0, f64::from(i / 10) * 50.0);
        app.session.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 30, "height": 30})).unwrap();
    }
    app.session.execute("select.none", &json!({})).unwrap();
    app.ui.view.smart_guides = false;
    app.canvas.worker_started = true; // the first frame renders on this thread
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let (worker, mut side) = WorkerSide::start();
    app.canvas.worker = Some(worker);
    app.canvas.last_ms = 50.0;
    // A new zoom: the frame shown is the worker's.
    if let Some(vm) = app.view_mut() {
        vm.zoom *= 1.25;
    }
    frame(&mut app, &ctx, vec![]);
    assert!(side.render());
    frame(&mut app, &ctx, vec![]);
    assert!(app.canvas.from_worker, "the worker drew the frame shown");
    app.select_tool("pen");
    let revision = |app: &VectorcraftApp| Some(app.session.active().unwrap().revision);
    let shown = |app: &VectorcraftApp| app.canvas.key.as_ref().map(|k| k.revision);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let mut at = app.canvas_view().unwrap().to_screen(Point::new(105.0, 155.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    frame(&mut app, &ctx, vec![button(at, true)]);
    assert_eq!(shown(&app), revision(&app), "the press's anchor, the first frame of the drag, is drawn in its own frame");
    assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting), "the press's frame is the interaction's");
    assert!(side.jobs.try_recv().is_err(), "the press queues nothing on the worker");
    let mut drag = |app: &mut VectorcraftApp| {
        at += vec2(9.0, 5.0);
        frame(app, &ctx, vec![egui::Event::PointerMoved(at)]);
    };
    for step in 0..6 {
        drag(&mut app);
        assert_eq!(shown(&app), revision(&app), "move {step}: the curve is drawn in its own frame");
        assert!(side.jobs.try_recv().is_err(), "move {step}: nothing is queued on the worker");
    }
    for case in ["moved", "differs"] {
        match case {
            "moved" => app.canvas.moved = true,
            _ => app.canvas.whole_frames = true,
        }
        drag(&mut app);
        assert!(shown(&app) < revision(&app), "{case}: the move is not drawn here");
        assert!(side.render(), "{case}: the move renders on the worker");
        drag(&mut app);
        assert_eq!(shown(&app), revision(&app), "{case}: after the worker's frame, the next move is drawn here");
        assert!(!app.canvas.whole_frames, "{case}");
    }
    // A worker's frame that drew art in a way that depends on its size: the move after it renders
    // on the worker too.
    app.canvas.whole_frames = true;
    drag(&mut app);
    let job = side.jobs.try_recv().expect("the move is on the worker");
    let done = crate::render_worker::render(&mut side.renderer, &mut side.kept, job);
    side.done.send(crate::render_worker::Done { ms: 50.0, view_sized: true, ..done }).unwrap();
    drag(&mut app);
    assert!(app.canvas.whole_frames, "the frame shown drew art that depends on its size");
    assert!(shown(&app) < revision(&app) && side.render(), "the move after it renders on the worker");
    drag(&mut app);
    assert_eq!(shown(&app), revision(&app), "after the next worker frame, the move is drawn here");
    // A frame on its way of an older revision: the next move is drawn here, and that frame is not
    // shown when it arrives.
    app.canvas.whole_frames = true;
    drag(&mut app);
    assert!(app.canvas.worker.as_ref().is_some_and(|w| w.pending.is_some()), "a frame is on its way");
    app.canvas.whole_frames = false;
    for late in [false, true] {
        if late {
            assert!(side.render());
        }
        drag(&mut app);
        assert_eq!(shown(&app), revision(&app), "drawn here, the frame on its way arrived: {late}");
    }
    let previous = super::raster::TEST_RENDER_MS.replace(20.0);
    drag(&mut app);
    super::raster::TEST_RENDER_MS.set(previous);
    assert_eq!(shown(&app), revision(&app), "the costly patch still draws its own move");
    assert!(side.jobs.try_recv().is_err(), "the costly patch queues nothing on the worker");
    for step in 0..3 {
        drag(&mut app);
        assert!(shown(&app) < revision(&app), "move {step} after the costly patch is not drawn here");
        assert!(side.render(), "move {step} after the costly patch renders on the worker");
    }
    frame(&mut app, &ctx, vec![button(at, false)]);
    app.canvas.worker = None;
}

/// The frame after an interaction renders without `interacting` also when the interaction
/// leaves the document as it was (#1257): here a drag back to where it started.
#[test]
fn a_drag_back_to_its_start_renders_again_after_it() {
    keeping_color_settings(a_drag_back_to_its_start);
}

fn a_drag_back_to_its_start() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 80, "width": 120, "height": 90})).unwrap()["id"].clone();
    app.run("effect.apply", json!({"effect": "texture.craquelure", "ids": [id]})).unwrap();
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    app.select_tool("selection");
    let view = app.view_info();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 125.0), view).unwrap();
    for (x, y) in [(173.3, 129.1), (160.0, 125.0)] {
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, x, y), view).unwrap();
        shapes(&mut app, &ctx);
        assert_eq!(app.canvas.renderer.stats.moved, 1, "the filtered content at ({x}, {y})");
    }
    let revision = app.session.active().unwrap().revision;
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 160.0, 125.0), view).unwrap();
    assert_eq!(app.session.active().unwrap().revision, revision, "the drag left the document as it was");
    shapes(&mut app, &ctx);
    assert!(app.canvas.key.as_ref().is_some_and(|k| !k.interacting), "rendered again");
    assert_eq!(app.canvas.renderer.stats.moved, 0);
    assert!(!app.canvas.moved);
}

/// Cache metadata, worker requests and view transforms use the renderer's bounded raster size,
/// on a display that reports a larger texture side than that.
/// Keep the worker controlled so huge virtual viewports never allocate huge test images.
#[test]
fn canvas_render_jobs_use_renderer_limited_dimensions() {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    app.ui.view.rulers = false;
    let frame = |app: &mut VectorcraftApp, size, ppp| {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), size)),
            max_texture_side: Some(1 << 20),
            ..Default::default()
        };
        input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(ppp);
        let mut output = ctx.run_ui(input, |ui| show(app, ui));
        output.textures_delta.clear();
    };
    frame(&mut app, vec2(400.0, 300.0), 1.0);
    let (worker, jobs, _completed) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    app.canvas.last_ms = 50.0;
    // A component past the framework's size guard (`MAX_EXTENT` points) shows nothing, so the windows stay inside it
    // and their pixel density takes them past the renderer's side.
    let side = craft::ui::contract::MAX_EXTENT - 0.75;
    for (size, ppp, wide) in [(vec2(side, 32.0), 2.5, true), (vec2(32.0, side), 2.5, false), (vec2(side, 32.0), 3.0, true)] {
        frame(&mut app, size, ppp);
        let job = jobs.try_recv().expect("oversized viewport queued on controlled worker");
        assert_eq!((job.key.w, job.key.h), (job.w, job.h));
        assert_eq!(if wide { job.w } else { job.h }, u32::from(u16::MAX));
        assert!((1..=u32::from(u16::MAX)).contains(&job.w));
        assert!((1..=u32::from(u16::MAX)).contains(&job.h));
        let center = job.view * Point::new(job.key.cx, job.key.cy);
        assert!((center.x - f64::from(job.w) / 2.0).abs() < 0.001);
        assert!((center.y - f64::from(job.h) / 2.0).abs() < 0.001);
    }
}

/// A cached texture keeps the renderer's document mapping when the viewport changes. The
/// controlled worker cannot finish early, even if egui repeats a layout pass.
#[test]
fn cached_frames_keep_their_scale_during_resize_rotation_and_dpi_changes() {
    keeping_color_settings(cached_frames_keep_their_scale);
}

fn cached_frames_keep_their_scale() {
    for (old_rot, new_rot, old_ppp, new_ppp, pixel, resize_only) in [
        // Isolate the original panel/window resize: zoom, pan, rotation and DPI stay fixed.
        (0.0, 0.0, 1.0, 1.0, false, true),
        (30.0, 30.0, 1.25, 1.25, false, true),
        (0.0, 0.0, 1.0, 1.0, false, false),
        (30.0, 30.0, 1.25, 1.25, false, false),
        (30.0, 75.0, 1.25, 1.25, false, false),
        (30.0, 75.0, 1.25, 2.0, false, false),
        (30.0, 30.0, 2.0, 1.25, false, false),
        (30.0, 75.0, 1.25, 2.0, true, false),
    ] {
        let ctx = crate::testing::ui_context();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        app.canvas.worker_started = true;
        app.ui.view.pixel_preview = pixel;
        let frame = |app: &mut VectorcraftApp, size: egui::Vec2, ppp: f32| {
            let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(pos2(31.25, 19.5), size)), ..Default::default() };
            // Monitor DPI is viewport input, not egui's UI zoom (which rescales the last
            // screen rect and would override the simultaneous resize under test).
            input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(ppp);
            let mut out = ctx.run_ui(input, |ui| show(app, ui));
            assert!((out.pixels_per_point - ppp).abs() < 0.001);
            out.textures_delta.clear();
            let tex = app.canvas.texture.as_ref().expect("rendered canvas texture").id();
            flat_shapes(out.shapes)
                .into_iter()
                .find_map(|s| match s {
                    Shape::Mesh(m) if m.texture_id == tex => Some(m),
                    _ => None,
                })
                .expect("the canvas texture is drawn")
        };
        frame(&mut app, vec2(800.25, 600.35), old_ppp);
        {
            let v = app.view_mut().unwrap();
            v.rotation = old_rot;
            v.zoom = 2.5;
            v.center = Point::new(210.0, 160.0);
        }
        frame(&mut app, vec2(800.25, 600.35), old_ppp);
        let old = app.canvas.key.clone().unwrap();
        let (worker, jobs, completed) = crate::render_worker::Worker::test_channel();
        app.canvas.worker = Some(worker);
        app.canvas.last_ms = 50.0;
        {
            let v = app.view_mut().unwrap();
            v.rotation = new_rot;
            if !resize_only {
                v.zoom = 3.25;
                v.center = Point::new(225.0, 170.0);
            }
        }
        let size = vec2(602.5, 720.1);
        let mesh = frame(&mut app, size, new_ppp);
        assert_eq!(app.canvas.key.as_ref(), Some(&old), "the cached frame is still displayed");
        let job = jobs.try_recv().expect("the replacement frame was submitted");
        assert_eq!(job.key.ppp, new_ppp);
        assert_eq!(job.key.rot, new_rot);
        if resize_only {
            assert_eq!((job.key.zoom, job.key.cx, job.key.cy, job.key.rot, job.key.ppp), (old.zoom, old.cx, old.cy, old.rot, old.ppp));
        }
        assert_ne!((job.key.w, job.key.h), (old.w, old.h));
        let xf = app.canvas_view().unwrap();
        let render_view = Affine::translate((old.w as f64 / 2.0, old.h as f64 / 2.0))
            * Affine::rotate(old.rot.to_radians())
            * Affine::scale(old.zoom * old.ppp as f64)
            * Affine::translate((-old.cx, -old.cy));
        assert_eq!(mesh.vertices.len(), 4);
        for vertex in &mesh.vertices {
            assert!([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)].contains(&vertex.uv));
            let doc = if let Some([x0, y0, x1, y1]) = old.pixel {
                Point::new(x0 as f64 + vertex.uv.x as f64 * (x1 - x0) as f64, y0 as f64 + vertex.uv.y as f64 * (y1 - y0) as f64)
            } else {
                render_view.inverse() * Point::new(vertex.uv.x as f64 * old.w as f64, vertex.uv.y as f64 * old.h as f64)
            };
            assert!(
                (vertex.pos - xf.to_screen(doc)).length() < 0.002,
                "{old_rot}° -> {new_rot}°, DPI {old_ppp} -> {new_ppp}, pixel={pixel}: {vertex:?}"
            );
        }
        // Deliver the actual replacement and verify that it replaces the cached key.
        let img = app.canvas.renderer.render_words(&job.doc, job.w, job.h, job.view, &job.opts);
        let expected = job.key.clone();
        completed
            .send(crate::render_worker::Done {
                key: job.key,
                doc: job.doc,
                opts: job.opts,
                img,
                ms: 1.0,
                moved: 0,
                reused: false,
                view_sized: false,
                deferred: false,
                contour_fallback: false,
            })
            .unwrap();
        frame(&mut app, size, new_ppp);
        assert_eq!(app.canvas.key.as_ref(), Some(&expected), "the worker's frame arrived");
    }
}

/// When the view turns while the worker renders the frame at the new angle (Reset Rotate View on
/// a heavy document), the canvas draws the last frame turned until that frame arrives: each
/// corner goes where the new view puts the document point that the corner showed. The new frame
/// is then drawn unturned. In Pixel Preview the last frame's pixels stay over the document rect
/// they cover. The worker is a controlled one ([`WorkerSide`]).
#[test]
fn a_turned_view_draws_the_last_frame_turned_until_its_own_arrives() {
    keeping_color_settings(a_turned_view);
}

fn a_turned_view() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx); // the first frame fits the view to the artboard
    app.view_mut().unwrap().rotation = 30.0;
    shapes(&mut app, &ctx);
    let rect = app.canvas_view().unwrap().rect;
    let old = app.canvas_view().unwrap();
    // `art` runs one frame and finds the mesh that draws the art's texture.
    let art = |app: &mut VectorcraftApp| {
        let s = shapes(app, &ctx);
        let tex = app.canvas.texture.as_ref().unwrap().id();
        s.into_iter().find_map(|s| match s {
            Shape::Mesh(m) if m.texture_id == tex => Some(m),
            _ => None,
        })
    };
    // With a worker and a last frame that took 50 ms, the next frame renders on the worker.
    let (worker, mut side) = WorkerSide::start();
    app.canvas.worker = Some(worker);
    app.canvas.last_ms = 50.0;
    app.run("view.rotateReset", json!({})).unwrap();
    let mesh = art(&mut app).expect("the last frame, turned");
    assert!(app.canvas.worker.as_ref().and_then(|w| w.pending.as_ref()).is_some_and(|k| k.rot == 0.0), "sent to the worker");
    let new = app.canvas_view().unwrap();
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    assert_eq!(mesh.vertices.len(), 4);
    for ((v, corner), uv) in mesh.vertices.iter().zip(corners).zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
        let at = new.to_screen(old.to_doc(corner));
        assert!((v.pos - at).length() < 0.01 && v.uv == uv, "{v:?}: texture corner {uv:?} at {at:?}");
    }
    // The point where the last frame drew the rectangle's top-left corner lands where the new view puts that corner.
    let p = Point::new(100.0, 50.0);
    let uv = (old.to_screen(p) - rect.min) / rect.size();
    let [a, b, _, d] = [0, 1, 2, 3].map(|i| mesh.vertices[i].pos);
    assert!((a + (b - a) * uv.x + (d - a) * uv.y - new.to_screen(p)).length() < 0.01, "the rectangle's corner");
    // The worker's frame at 0° then covers the canvas unturned.
    assert!(side.render(), "the worker renders the frame at 0°");
    shapes(&mut app, &ctx);
    assert!(app.canvas.key.as_ref().is_some_and(|k| k.rot == 0.0), "the worker's frame arrives");
    let b = art(&mut app).expect("the worker's frame").calc_bounds();
    assert!((b.min - rect.min).length() < 0.01 && (b.max - rect.max).length() < 0.01, "{b:?} over {rect:?}");
    // In Pixel Preview the last frame's pixels are drawn over the document rect they cover.
    app.canvas.worker = None;
    app.ui.view.pixel_preview = true;
    app.view_mut().unwrap().zoom = 8.0;
    shapes(&mut app, &ctx);
    let [x0, y0, ..] = app.canvas.key.as_ref().and_then(|k| k.pixel).expect("the pixels rendered");
    let (worker, _side) = WorkerSide::start();
    app.canvas.worker = Some(worker);
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().rotation = 30.0;
    let mesh = art(&mut app).expect("the last frame's pixels");
    let at = app.canvas_view().unwrap().to_screen(Point::new(x0 as f64, y0 as f64));
    assert!((mesh.vertices[0].pos - at).length() < 0.01, "{:?} at {at:?}", mesh.vertices[0].pos);
    app.canvas.worker = None;
}

/// While the worker renders the frame for a panned view, the fill worker renders a
/// low-resolution frame, and the part of the canvas the last frame no longer covers shows the
/// art from it, drawn only there. When the worker's frame arrives, it covers the canvas and the
/// fill is dropped.
#[test]
fn a_pan_fills_the_area_the_last_frame_leaves_until_the_worker_frame_arrives() {
    keeping_color_settings(a_pan_fills_the_area);
}

fn a_pan_fills_the_area() {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 300, "y": 100, "width": 80, "height": 100})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    app.ui.view.rulers = false;
    app.ui.screen_mode = 2; // no scroll bars: the canvas is the window
    // One frame → the meshes drawn and the fill's pixels, when this frame uploaded them.
    let frame = |app: &mut VectorcraftApp| {
        let (shapes, mut delta) = frame_output(app, &ctx);
        let fill = app.canvas.fill.as_ref().map(|f| f.tex.id());
        let pixels = delta.set.iter().find(|(id, _)| Some(**id) == fill).and_then(|(_, d)| d.last()).map(|d| match &d.image {
            egui::ImageData::Color(img) => img.clone(),
        });
        delta.clear();
        let meshes: Vec<egui::Mesh> = shapes
            .into_iter()
            .filter_map(|s| match s {
                Shape::Mesh(m) => Some(std::sync::Arc::unwrap_or_clone(m)),
                _ => None,
            })
            .collect();
        (meshes, pixels)
    };
    frame(&mut app);
    {
        let v = app.view_mut().unwrap();
        v.zoom = 4.0;
        v.center = Point::new(100.0, 150.0);
    }
    frame(&mut app); // the art from about x 0 to 200, without the rectangle
    let old = app.canvas.key.clone().unwrap();
    let before = app.canvas_view().unwrap();
    assert!(app.canvas.fill.is_none());
    let (worker, jobs, completed) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let (fill_worker, fill_jobs, fill_completed) = crate::render_worker::Worker::test_channel();
    app.canvas.fill_worker = Some(fill_worker);
    app.canvas.last_ms = 50.0;
    // Pan right by 150 pt: the last frame covers the canvas's left quarter, and the rectangle
    // comes into its right quarter.
    app.view_mut().unwrap().center = Point::new(250.0, 150.0);
    frame(&mut app);
    assert_eq!(app.canvas.key.as_ref(), Some(&old), "the last frame is still shown");
    let job = jobs.try_recv().expect("the frame for the new view is on the worker");
    let fill_job = fill_jobs.try_recv().expect("the fill is on the fill worker");
    let (fw, fh, _) = fill_view(&job.key);
    assert!(fill_job.opts.kept_images_only && (fill_job.w, fill_job.h) == (fw, fh), "{:?}", (fill_job.w, fill_job.h));
    assert!(!fill_job.may_copy && !fill_job.may_keep, "the fill worker copies nothing and holds no frame");
    assert!(app.canvas.fill.is_none(), "nothing to draw until the fill arrives");
    // The fill arrives; the next frame draws it, and asks for no other fill.
    let img = app.canvas.renderer.render_words(&fill_job.doc, fill_job.w, fill_job.h, fill_job.view, &fill_job.opts);
    let (doc, opts) = (fill_job.doc, fill_job.opts);
    fill_completed
        .send(crate::render_worker::Done {
            key: fill_job.key,
            doc,
            opts,
            img,
            ms: 5.0,
            moved: 0,
            reused: false,
            view_sized: false,
            deferred: false,
            contour_fallback: false,
        })
        .unwrap();
    let (meshes, pixels) = frame(&mut app);
    assert!(fill_jobs.try_recv().is_err(), "the fill covers the canvas");
    assert_eq!(app.canvas.key.as_ref(), Some(&old), "the last frame is still shown");
    let fill = app.canvas.fill.as_ref().expect("the fill is kept");
    let mesh = meshes.iter().find(|m| m.texture_id == fill.tex.id()).expect("the fill is drawn");
    let rect = app.canvas_view().unwrap().rect;
    let xf = app.canvas_view().unwrap();
    let edge = xf.to_screen(before.to_doc(rect.right_top())).x; // the last frame's right edge
    assert!(edge > rect.left() + 100.0 && edge < xf.to_screen(Point::new(300.0, 0.0)).x, "{edge} in {rect:?}");
    assert!(
        mesh.vertices.iter().all(|v| v.pos.x >= edge - 1e-3 && rect.expand(1e-3).contains(v.pos)),
        "only right of the last frame: {:?}",
        mesh.vertices
    );
    let area: f32 = mesh.indices.as_chunks::<3>().0.iter().map(|t| polygon_area(&t.map(|i| mesh.vertices[i as usize].pos))).sum();
    let uncovered = (rect.right() - edge) * rect.height();
    assert!((area - uncovered).abs() < 1.0, "the whole uncovered area, {uncovered} square points: {area}");
    // The fill's pixel under a point of the canvas, from the uv the mesh gives that point.
    let img = pixels.expect("the fill's pixels were uploaded");
    let to_uv = Affine::scale_non_uniform(1.0 / fill.size.0 as f64, 1.0 / fill.size.1 as f64) * fill.view * xf.affine().inverse();
    let alpha = |p: Pos2| {
        let uv = to_uv * Point::new(p.x as f64, p.y as f64);
        img.pixels[(uv.y * img.size[1] as f64) as usize * img.size[0] + (uv.x * img.size[0] as f64) as usize].a()
    };
    assert!(alpha(xf.to_screen(Point::new(340.0, 150.0))) > 0, "the rectangle, in the uncovered area");
    assert_eq!(alpha(xf.to_screen(Point::new(250.0, 150.0))), 0, "no art there");
    for v in &mesh.vertices {
        assert!((to_uv * Point::new(v.pos.x as f64, v.pos.y as f64) - Point::new(v.uv.x as f64, v.uv.y as f64)).hypot() < 1e-4);
    }
    // Panned until the fill reaches only the canvas's left half: it is drawn only there, and the
    // fill for the new view is asked for.
    let fill_tex = fill.tex.id();
    let reach = fill.view.inverse() * Point::new(fill.size.0 as f64, 0.0); // the fill's right edge
    app.view_mut().unwrap().center = Point::new(reach.x, 150.0);
    let (meshes, _) = frame(&mut app);
    let right = app.canvas_view().unwrap().to_screen(reach).x;
    assert!((right - rect.center().x).abs() < 1.0, "{right} in {rect:?}");
    let mesh = meshes.iter().find(|m| m.texture_id == fill_tex).expect("the fill is drawn where it reaches");
    assert!(mesh.vertices.iter().all(|v| v.pos.x <= right + 1e-3), "only where the fill reaches: {:?}", mesh.vertices);
    let next = fill_jobs.try_recv().expect("the next fill");
    assert_eq!(Some(&next.key), app.canvas.worker.as_ref().unwrap().pending.as_ref());
    app.view_mut().unwrap().center = Point::new(250.0, 150.0);
    // That fill finishes after the worker's frame: it is taken and not kept.
    let img = app.canvas.renderer.render_words(&next.doc, next.w, next.h, next.view, &next.opts);
    fill_completed
        .send(crate::render_worker::Done {
            key: next.key,
            doc: next.doc,
            opts: next.opts,
            img,
            ms: 5.0,
            moved: 0,
            reused: false,
            view_sized: false,
            deferred: false,
            contour_fallback: false,
        })
        .unwrap();
    // The worker's frame arrives: it covers the canvas, and the fill is no longer drawn or kept.
    let img = app.canvas.renderer.render_words(&job.doc, job.w, job.h, job.view, &job.opts);
    let expected = job.key.clone();
    completed
        .send(crate::render_worker::Done {
            key: job.key,
            doc: job.doc,
            opts: job.opts,
            img,
            ms: 50.0,
            moved: 0,
            reused: false,
            view_sized: false,
            deferred: false,
            contour_fallback: false,
        })
        .unwrap();
    let (meshes, _) = frame(&mut app);
    assert_eq!(app.canvas.key.as_ref(), Some(&expected), "the worker's frame is shown");
    assert!(app.canvas.fill.is_none() && meshes.iter().all(|m| m.texture_id != fill_tex), "the fill is dropped");
    assert!(app.canvas.fill_worker.as_ref().unwrap().pending.is_none(), "the late fill was taken");
    // A pan with Outline turned on: the frame shown's options are not the ones asked for, and
    // no fill is asked for.
    app.view_mut().unwrap().outline = true;
    app.view_mut().unwrap().center = Point::new(400.0, 150.0);
    frame(&mut app);
    assert!(jobs.try_recv().is_ok_and(|j| j.key.outline), "the outline frame is on the worker");
    assert!(fill_jobs.try_recv().is_err() && app.canvas.fill.is_none(), "no fill");
    app.canvas.worker = None;
    app.canvas.fill_worker = None;
}

/// With the web build's setting (`waits_for_still`, no render worker), a heavy document's canvas
/// is not rendered while the view moves: each frame draws the frame shown moved and scaled with
/// the view and asks for a frame within STILL_SECS. The canvas renders once the view has been
/// still for STILL_SECS. An edit while the view moves draws the part it changed into the frame
/// shown, and one that changes most of the frame renders it whole at once. With a worker's build settings the same frames render at once, as
/// before.
#[test]
fn without_a_worker_a_heavy_canvas_is_reprojected_until_the_view_is_still() {
    keeping_color_settings(without_a_worker_a_heavy_canvas);
}

fn without_a_worker_a_heavy_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    assert!(!app.canvas.waits_for_still, "off the web build");
    app.canvas.worker_started = true; // no worker, as in the web build
    app.canvas.waits_for_still = true;
    let ctx = crate::testing::ui_context();
    // Frames at 60 fps: a frame's passes share its time.
    let clock = std::cell::Cell::new(0.0);
    // One frame → (the bounds of the mesh that draws the art's texture, the repaint delay asked for).
    let frame = |app: &mut VectorcraftApp| {
        clock.set(clock.get() + 1.0 / 60.0);
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let raw = egui::RawInput { screen_rect, time: Some(clock.get()), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
        let tex = app.canvas.texture.as_ref().unwrap().id();
        let art = flat_shapes(std::mem::take(&mut out.shapes)).into_iter().find_map(|s| match s {
            Shape::Mesh(m) if m.texture_id == tex => Some(m.calc_bounds()),
            _ => None,
        });
        (art.expect("the art's texture is drawn"), out.viewport_output[&egui::ViewportId::ROOT].repaint_delay)
    };
    frame(&mut app); // the first frame fits the view to the artboard
    frame(&mut app);
    let rect = app.canvas_view().unwrap().rect;
    // A light document renders every change of view at once.
    app.canvas.last_ms = 1.0;
    app.view_mut().unwrap().center.x += 10.0;
    frame(&mut app);
    let shown = app.canvas.key.clone().unwrap();
    assert_eq!(shown.cx, app.view().unwrap().center.x, "rendered at once");
    // A heavy one draws the frame shown moved and scaled with the view.
    app.canvas.last_ms = 50.0;
    let old = app.canvas_view().unwrap();
    for (dx, zoom) in [(10.0, 1.0), (10.0, 1.5), (-25.0, 1.5)] {
        let v = app.view_mut().unwrap();
        v.center.x += dx;
        v.zoom *= zoom;
        let (b, delay) = frame(&mut app);
        assert_eq!(app.canvas.key.as_ref(), Some(&shown), "not rendered while the view moves");
        let new = app.canvas_view().unwrap();
        let (a, z) = (new.to_screen(old.to_doc(rect.min)), new.to_screen(old.to_doc(rect.max)));
        assert!((b.min - a).length() < 0.01 && (b.max - z).length() < 0.01, "{b:?}: the frame shown at {a:?} to {z:?}");
        assert!(delay <= std::time::Duration::from_secs_f64(STILL_SECS), "a frame within STILL_SECS: {delay:?}");
    }
    // The view stays still: frames at 60 fps wait until STILL_SECS has passed, and the next one
    // renders.
    let mut frames = 0;
    let b = loop {
        frames += 1;
        let (b, _) = frame(&mut app);
        if app.canvas.key.as_ref() != Some(&shown) || frames == 60 {
            break b;
        }
    };
    assert!((12..=13).contains(&frames), "rendered after about 12 frames: {frames}");
    let now = app.canvas.key.clone().unwrap();
    assert_eq!((now.cx, now.zoom), (app.view().unwrap().center.x, app.view().unwrap().zoom), "rendered for the view");
    assert!((b.min - rect.min).length() < 0.01 && (b.max - rect.max).length() < 0.01, "{b:?} over {rect:?}");
    // An edit while the view moves shows at once: the part it changed is drawn into the frame
    // shown, at the view that frame was rendered for, and the frame stays drawn reprojected until
    // the view is still (#8688).
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().center.y += 10.0;
    frame(&mut app);
    assert_eq!(app.canvas.key.as_ref(), Some(&now), "waiting");
    app.session.execute("shape.rectangle", &json!({"x": 110, "y": 60, "width": 20, "height": 20})).unwrap();
    let render_ms = app.canvas.last_ms;
    let (b, delay) = frame(&mut app);
    let k = app.canvas.key.clone().unwrap();
    assert_eq!(k.revision, app.session.active().unwrap().revision, "the edit is drawn");
    assert_eq!((k.cx, k.cy, k.zoom), (now.cx, now.cy, now.zoom), "at the view of the frame shown");
    assert_eq!(app.canvas.last_ms, render_ms, "the frame was not rendered whole");
    let new = app.canvas_view().unwrap();
    let mut old = new;
    old.center = Point::new(now.cx, now.cy);
    let (a, z) = (new.to_screen(old.to_doc(rect.min)), new.to_screen(old.to_doc(rect.max)));
    assert!((b.min - a).length() < 0.01 && (b.max - z).length() < 0.01, "{b:?}: the frame shown at {a:?} to {z:?}");
    assert!(delay <= std::time::Duration::from_secs_f64(STILL_SECS), "a frame within STILL_SECS: {delay:?}");
    let mut frames = 0;
    while app.canvas.key.as_ref() == Some(&k) && frames < 60 {
        frames += 1;
        frame(&mut app);
    }
    let k = app.canvas.key.clone().unwrap();
    assert_eq!((k.revision, k.cy), (app.session.active().unwrap().revision, app.view().unwrap().center.y), "rendered once still");
    // An edit that changes more than half of the frame renders whole at once, view and all.
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().center.y += 10.0;
    frame(&mut app);
    app.session.execute("shape.rectangle", &json!({"x": -1000, "y": -1000, "width": 3000, "height": 3000})).unwrap();
    frame(&mut app);
    let k = app.canvas.key.clone().unwrap();
    assert_eq!((k.revision, k.cy), (app.session.active().unwrap().revision, app.view().unwrap().center.y), "rendered whole after the edit");
    // With a worker's build settings and no worker (VECTORCRAFT_SYNC_RENDER), a heavy document
    // renders every change of view at once.
    app.canvas.waits_for_still = false;
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().center.x += 10.0;
    frame(&mut app);
    assert_eq!(app.canvas.key.as_ref().map(|k| k.cx), Some(app.view().unwrap().center.x), "rendered at once");
}

/// With the web build's setting (`waits_for_still`, no render worker), a heavy document's view
/// that stops moving while a drag goes on editing the document renders whole once the view has
/// been still for STILL_SECS: each edit is drawn into the frame shown and does not start the wait
/// again.
#[test]
fn without_a_worker_edits_while_the_view_is_still_do_not_hold_off_the_render() {
    keeping_color_settings(edits_while_the_view_is_still);
}

fn edits_while_the_view_is_still() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // no worker, as in the web build
    app.canvas.waits_for_still = true;
    let ctx = crate::testing::ui_context();
    // Frames at 60 fps: a frame's passes share its time.
    let clock = std::cell::Cell::new(0.0);
    let frame = |app: &mut VectorcraftApp| {
        clock.set(clock.get() + 1.0 / 60.0);
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let raw = egui::RawInput { screen_rect, time: Some(clock.get()), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    frame(&mut app); // the first frame fits the view to the artboard
    frame(&mut app);
    app.canvas.last_ms = 50.0;
    // The view moves once (a drag at an edge of the canvas scrolls it) and then stays still.
    app.view_mut().unwrap().center.y += 10.0;
    frame(&mut app);
    let shown = app.canvas.key.clone().unwrap();
    assert_ne!(shown.cy, app.view().unwrap().center.y, "waiting");
    // The drag edits the document on every frame.
    let mut frames = 0;
    while app.canvas.key.as_ref().is_none_or(|k| k.cy != app.view().unwrap().center.y) && frames < 60 {
        frames += 1;
        let x = 110 + (frames % 10) * 5;
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 60, "width": 4, "height": 4})).unwrap();
        frame(&mut app);
        let k = app.canvas.key.as_ref().unwrap();
        assert_eq!(k.revision, app.session.active().unwrap().revision, "each edit is drawn");
    }
    assert!((11..=13).contains(&frames), "rendered whole about STILL_SECS after the view stopped: {frames} frames");
}

/// [`still_wait`] waits while only the view changes on a slow canvas: each change starts
/// STILL_SECS again. It does not wait for a light document, a still view, a clock that went
/// back, an edit, a switch into Pixel Preview or a canvas with no frame shown.
#[test]
fn the_canvas_waits_only_while_the_view_of_a_slow_frame_changes() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    shapes(&mut app, &crate::testing::ui_context());
    let shown = app.canvas.key.clone().unwrap();
    let mut still = Some((shown.clone(), 0.0));
    let moved = CacheKey { cx: shown.cx + 5.0, zoom: shown.zoom * 2.0, ..shown.clone() };
    assert_eq!(still_wait(&mut still, Some(&shown), &moved, true, 10.0), Some(STILL_SECS), "the view moved");
    assert_eq!(still_wait(&mut still, Some(&shown), &moved, true, 10.0625), Some(STILL_SECS - 0.0625), "still for 62.5 ms");
    let turned = CacheKey { rot: 15.0, w: shown.w + 40, ppp: 2.0, ..moved.clone() };
    assert_eq!(still_wait(&mut still, Some(&shown), &turned, true, 11.0), Some(STILL_SECS), "turned and resized: again");
    assert_eq!(still_wait(&mut still, Some(&shown), &turned, true, 11.25), None, "still for longer than STILL_SECS");
    assert_eq!(still_wait(&mut still, Some(&shown), &turned, false, 11.0), None, "a light document");
    assert_eq!(still_wait(&mut still, Some(&shown), &turned, true, 10.5), None, "the clock went back");
    let edited = CacheKey { revision: shown.revision + 1, ..turned.clone() };
    assert_eq!(still_wait(&mut still, Some(&shown), &edited, true, 12.0), None, "an edit");
    let pixels = CacheKey { pixel: Some([0, 0, 10, 10]), ..moved.clone() };
    assert_eq!(still_wait(&mut still, Some(&shown), &pixels, true, 13.0), None, "into Pixel Preview");
    let shown_pixels = CacheKey { pixel: Some([5, 5, 20, 20]), ..shown.clone() };
    assert_eq!(still_wait(&mut still, Some(&shown_pixels), &pixels, true, 13.0), Some(STILL_SECS), "Pixel Preview, moved");
    assert_eq!(still_wait(&mut still, None, &moved, true, 14.0), None, "no frame shown");
    assert_eq!(still_wait(&mut still, Some(&shown), &shown, true, 15.0), None, "the frame shown");
}

/// A bitmap made in the background for a file that only another document holds leaves this
/// document's canvas key as it is. Without a render worker (the web build's setting), a pan of a
/// heavy canvas keeps drawing the frame shown until the view is still. A light canvas renders the
/// pan at once, and its key differs from the frame shown only in the view: the pan fill and the
/// worker's pixel copy ask for that.
#[test]
fn a_bitmap_made_for_another_documents_file_leaves_a_pan_waiting() {
    keeping_color_settings(a_bitmap_for_another_documents_file);
}

fn a_bitmap_for_another_documents_file() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // no worker, as in the web build
    app.canvas.waits_for_still = true;
    // Another window's document places a file, which its canvas asks a bitmap of.
    let mut other = VectorcraftApp::new(Session::new(), Default::default());
    other.canvas.worker_started = true; // render on this thread
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 70, "height": 40})).unwrap();
    src.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 70, "height": 40})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-pan-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("badge.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    other.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    other.session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [100, 100]})).unwrap();
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    frame(&mut app); // the first frame fits the view to the artboard
    frame(&mut app);
    app.canvas.last_ms = 1.0;
    app.view_mut().unwrap().center.x += 10.0;
    frame(&mut app);
    let shown = app.canvas.key.clone().unwrap();
    // The other canvas asks for the bitmap, and it is made: the generation changes before the
    // bitmap stops being pending.
    let generation = vectorcraft_render::placed_document::generation();
    shapes(&mut other, &crate::testing::ui_context());
    vectorcraft_testkit::wait_until("the placed document's bitmap", || !vectorcraft_render::placed_document::busy());
    assert_ne!(vectorcraft_render::placed_document::generation(), generation, "a bitmap was made");
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().center.x += 10.0;
    frame(&mut app);
    assert_eq!(app.canvas.key.as_ref(), Some(&shown), "a heavy canvas is not rendered while the view moves");
    app.canvas.last_ms = 1.0;
    app.view_mut().unwrap().center.x += 10.0;
    frame(&mut app);
    let next = app.canvas.key.clone().unwrap();
    assert_eq!(next.cx, app.view().unwrap().center.x, "a light canvas renders at once");
    assert!(super::cursor::only_view_differs(&shown, &next), "only the view differs: {shown:?} {next:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A document's [`CacheKey::placed`] moves to the current placed-document bitmap generation only
/// when a bitmap of a file it shows in a placed document was made, or when the files made are no
/// longer known and it shows a placed document. A bitmap of another document's file, or of a file
/// it keeps only for Undo, leaves it, so a pan of a heavy
/// document keeps waiting for the view to stop. Each change keeps the value before it and the
/// last generation that value was checked at. A closed document's value is dropped.
#[test]
fn a_documents_placed_key_moves_only_for_bitmaps_of_its_own_files() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let plain = session.active().unwrap().uid;
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 60, "height": 30})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 30})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let r = session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [60, 50]})).unwrap();
    let st = session.active().unwrap();
    let placing = st.uid;
    let file = match &st.doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap().kind {
        vectorcraft_doc::NodeKind::PlacedDocument(p) => p.key.clone(),
        other => panic!("a placed document: {other:?}"),
    };
    type Made<'a> = &'a dyn Fn(u64, u64) -> Option<std::collections::HashSet<String>>;
    fn key(keys: &mut std::collections::HashMap<u64, crate::PlacedKey>, session: &Session, uid: u64, now: u64, made: Made<'_>) -> u64 {
        let st = session.documents().iter().find(|d| d.uid == uid).unwrap();
        placed_key_at(keys, session, st, now, made)
    }
    let files = |names: &[&str]| Some(names.iter().map(|n| n.to_string()).collect::<std::collections::HashSet<_>>());
    let unasked = |_: u64, _: u64| -> Option<std::collections::HashSet<String>> { panic!("no bitmaps to look up") };
    let mut keys = std::collections::HashMap::new();
    assert_eq!(key(&mut keys, &session, placing, 5, &unasked), 5, "checked for the first time");
    assert_eq!(key(&mut keys, &session, placing, 5, &unasked), 5, "no bitmap made since");
    let other = |from: u64, to: u64| {
        assert_eq!((from, to), (5, 6), "the bitmaps made since the last check");
        files(&["another document's file"])
    };
    assert_eq!(key(&mut keys, &session, placing, 6, &other), 5, "another document's file");
    assert_eq!(key(&mut keys, &session, placing, 7, &|_, _| files(&["another document's file", file.as_str()])), 7, "its own file");
    assert_eq!(keys[&placing], crate::PlacedKey { checked: 7, key: 7, before: (5, 6) });
    assert_eq!(key(&mut keys, &session, placing, 8, &|_, _| None), 8, "files no longer known");
    assert_eq!(keys[&placing].before, (7, 7));
    assert_eq!(key(&mut keys, &session, plain, 8, &unasked), 8, "the other document, checked for the first time");
    assert_eq!(key(&mut keys, &session, plain, 9, &|_, _| None), 8, "no images: files no longer known");
    assert_eq!(key(&mut keys, &session, plain, 10, &|_, _| files(&[file.as_str()])), 8, "no images: a file another document holds");
    // The same document holding an image and showing no placed document.
    let mut raster = session.documents().iter().find(|d| d.uid == plain).unwrap().clone();
    let blob = vectorcraft_doc::ImageBlob { mime: "image/png".into(), bytes: Default::default(), proxy: None, file_font: Default::default() };
    std::sync::Arc::make_mut(&mut raster.doc).images.insert("an image".into(), blob);
    assert_eq!(placed_key_at(&mut keys, &session, &raster, 11, |_, _| None), 8, "an image and no placed document: files no longer known");
    assert_eq!(keys.len(), 2);
    let index = session.documents().iter().position(|d| d.uid == plain).unwrap();
    session.execute("file.close", &json!({"index": index})).unwrap();
    assert_eq!(key(&mut keys, &session, placing, 12, &|_, _| files(&[])), 8, "no bitmaps of its files");
    assert_eq!(keys.keys().copied().collect::<Vec<_>>(), [placing], "the closed document's value is dropped");
    // The placed document deleted: its file stays in the images for Undo, and no longer shows.
    assert_eq!(session.active().unwrap().uid, placing);
    session.execute("edit.clear", &json!({"ids": [r["ids"][0]]})).unwrap();
    assert!(session.active().unwrap().doc.images.contains_key(&file), "kept for Undo");
    assert_eq!(key(&mut keys, &session, placing, 13, &|_, _| files(&[file.as_str()])), 8, "a file kept only for Undo");
    std::fs::remove_dir_all(&dir).ok();
}

/// The canvas key takes the document's value from [`placed_key`], which a bitmap made for a test
/// running beside this one does not move: this document holds no images.
#[test]
fn the_canvas_key_takes_the_documents_placed_value() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let uid = app.session.active().unwrap().uid;
    let generation = vectorcraft_render::placed_document::generation();
    let marked = generation.wrapping_add(1000);
    app.canvas.placed_keys.insert(uid, crate::PlacedKey { checked: generation, key: marked, before: (marked, generation) });
    shapes(&mut app, &crate::testing::ui_context());
    assert_eq!(app.canvas.key.as_ref().map(|k| k.placed), Some(marked));
}

/// A document's [`CacheKey::fonts`] moves to the layout inputs when they change while it shows a
/// placed document (in its layers, or in the art of a symbol), whose file's type its frame draws;
/// a document without one keeps its value, and a closed document's value is dropped.
#[test]
fn a_documents_font_key_follows_the_fonts_while_it_shows_a_placed_document() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let plain = session.active().unwrap().uid;
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 60, "height": 30})).unwrap();
    src.execute("text.create", &json!({"x": 5, "y": 20, "text": "Card", "font": "Inter"})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-font-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let r = session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [60, 50]})).unwrap();
    let placing = session.active().unwrap().uid;
    let key = |keys: &mut std::collections::HashMap<u64, (u64, u64)>, session: &Session, uid: u64, now: u64| {
        let st = session.documents().iter().find(|d| d.uid == uid).unwrap();
        follow_key(keys, session, st, now, vectorcraft_render::draws_placed_documents)
    };
    let mut keys = std::collections::HashMap::new();
    assert_eq!(key(&mut keys, &session, placing, 5), 5, "checked for the first time, showing a placed document");
    assert_eq!(key(&mut keys, &session, placing, 6), 6, "the fonts changed");
    assert_eq!(key(&mut keys, &session, plain, 6), 0, "no placed document");
    assert_eq!(key(&mut keys, &session, plain, 7), 0, "no placed document after a change either");
    // The placed document made into a symbol's art, and left out of the layers.
    let id = r["ids"][0].as_u64().unwrap();
    session.execute("symbol.new", &json!({"name": "Card", "ids": [id]})).unwrap();
    if session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).is_some() {
        session.execute("edit.clear", &json!({"ids": [id]})).unwrap();
    }
    let st = session.active().unwrap();
    let mut in_layers = false;
    st.doc.walk(|n| in_layers |= matches!(n.kind, vectorcraft_doc::NodeKind::PlacedDocument(_)));
    assert!(!in_layers && !st.doc.symbols.is_empty(), "the placed document is only in symbol art");
    assert_eq!(key(&mut keys, &session, placing, 8), 8, "a placed document in symbol art");
    let index = session.documents().iter().position(|d| d.uid == plain).unwrap();
    session.execute("file.close", &json!({"index": index})).unwrap();
    assert_eq!(key(&mut keys, &session, placing, 9), 9);
    assert_eq!(keys.keys().copied().collect::<Vec<_>>(), [placing], "the closed document's value is dropped");
    std::fs::remove_dir_all(&dir).ok();
}

/// The canvas key takes the document's value from [`super::raster::font_key`].
#[test]
fn the_canvas_key_takes_the_documents_font_value() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let uid = app.session.active().unwrap().uid;
    let marked = 0x5eed_u64;
    app.canvas.font_keys.insert(uid, (vectorcraft_text::shared_layout_inputs(), marked));
    let ctx = crate::testing::ui_context();
    // Fonts loaded meanwhile check the document again, and it shows no placed document: it keeps
    // the value.
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.key.as_ref().map(|k| k.fonts), Some(marked));
}

/// A frame shown at one [`CacheKey::placed`] value and drawn again at the next looks at the
/// bitmaps made since the last check before the change: those made earlier were of other
/// documents' files, and past 256 bitmaps they are no longer known ([`placed_since`]).
#[test]
fn a_frame_drawn_again_after_one_change_of_its_placed_value_looks_at_the_bitmaps_since_the_last_check() {
    let entry = crate::PlacedKey { checked: 400, key: 400, before: (5, 399) };
    assert_eq!(placed_since(Some(&entry), 5, 400), 399, "the value changed once since the frame shown");
    assert_eq!(placed_since(Some(&entry), 3, 400), 3, "it changed more than once");
    assert_eq!(placed_since(Some(&entry), 5, 401), 5, "a value the document no longer has");
    assert_eq!(placed_since(None, 5, 400), 5, "a document not checked");
}

/// A frame drawn again at a new [`CacheKey::placed`] value draws again where the document shows
/// the files whose bitmaps were made after [`placed_since`]. After one change of the value, the
/// bitmaps made before the last check of the old value are not looked up: past 256 bitmaps they
/// are no longer known, and the whole frame would render. At the same value nothing is looked up.
#[test]
fn a_frame_drawn_again_at_a_new_placed_value_draws_where_the_bitmaps_since_the_last_check_show() {
    let mut session = Session::new();
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 60, "height": 30})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 30})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-changes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let r = session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [60, 50]})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 250, "y": 200, "width": 40, "height": 30})).unwrap();
    let doc = &session.active().unwrap().doc;
    let placed = doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    let file = match &placed.kind {
        vectorcraft_doc::NodeKind::PlacedDocument(p) => p.key.clone(),
        other => panic!("a placed document: {other:?}"),
    };
    let bounds = placed.geometric_bounds().unwrap();
    let entry = crate::PlacedKey { checked: 400, key: 400, before: (5, 399) };
    // Only the bitmaps made after generation 399 are known: one of the placed file.
    let made = |from: u64, to: u64| (from >= 399 && to == 400).then(|| std::collections::HashSet::from([file.clone()]));
    let unasked = |_: u64, _: u64| -> Option<std::collections::HashSet<String>> { panic!("no bitmaps to look up") };
    assert_eq!(placed_changes(Some(&entry), 400, 400, doc, unasked), Some(vectorcraft_render::Changed::Nothing), "the same value");
    match placed_changes(Some(&entry), 5, 400, doc, made) {
        Some(vectorcraft_render::Changed::Area(a)) => {
            assert!(a.x0 <= bounds.x0 && a.y0 <= bounds.y0 && a.x1 >= bounds.x1 && a.y1 >= bounds.y1, "{a:?} holds {bounds:?}");
            assert!(a.x1 < 250.0, "{a:?}: not the rectangle");
        }
        other => panic!("the placed document's part: {other:?}"),
    }
    assert_eq!(placed_changes(Some(&entry), 3, 400, doc, made), None, "the value changed more than once: no longer known");
    let none = |_: u64, _: u64| Some(std::collections::HashSet::new());
    assert_eq!(placed_changes(Some(&entry), 5, 400, doc, none), Some(vectorcraft_render::Changed::Nothing), "no bitmaps since");
    std::fs::remove_dir_all(&dir).ok();
}

/// File Handling › Display Bitmaps as Anti-aliased Images in Pixel Preview (#394): off, Pixel
/// Preview draws images with each pixel taking its nearest image pixel; on, smoothly, as the
/// canvas always does out of Pixel Preview.
#[test]
fn pixel_preview_smooths_bitmaps_only_when_asked() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    let smooth = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        delta.clear();
        app.canvas.key.as_ref().map(|k| k.smooth_images).unwrap()
    };
    assert!(smooth(&mut app), "out of Pixel Preview");
    app.ui.view.pixel_preview = true;
    app.view_mut().unwrap().zoom = 8.0;
    assert!(!smooth(&mut app), "Pixel Preview, off by default");
    app.run("prefs.set", json!({"key": "antiAliasedBitmaps", "value": true})).unwrap();
    assert!(smooth(&mut app), "Pixel Preview, on");
}

/// File Handling › Display Bitmaps as Anti-aliased Images (#10712): on by default, the canvas
/// smooths images out of Pixel Preview as it always has; off, it draws them with each pixel taking
/// its nearest image pixel. Pixel Preview keeps following its own preference.
#[test]
fn every_view_smooths_bitmaps_unless_turned_off() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    let smooth = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        delta.clear();
        app.canvas.key.as_ref().map(|k| k.smooth_images).unwrap()
    };
    assert!(smooth(&mut app), "on by default");
    app.run("prefs.set", json!({"key": "smoothBitmaps", "value": false})).unwrap();
    assert!(!smooth(&mut app), "off: nearest sampling in Preview");
    app.run("prefs.set", json!({"key": "antiAliasedBitmaps", "value": true})).unwrap();
    app.ui.view.pixel_preview = true;
    app.view_mut().unwrap().zoom = 8.0;
    assert!(smooth(&mut app), "Pixel Preview follows its own preference");
    app.ui.view.pixel_preview = false;
    app.run("prefs.set", json!({"key": "smoothBitmaps", "value": true})).unwrap();
    assert!(smooth(&mut app), "on again");
}

/// File Handling › Display Bitmaps as Anti-aliased Images (#10712), in the canvas's pixels: a 2×2
/// black and white checker zoomed far in shows only black and white with the setting off, and a
/// ramp of greys between its squares with it on.
#[test]
fn a_zoomed_in_bitmap_shows_hard_pixels_with_smoothing_off() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    let img = image::RgbaImage::from_fn(2, 2, |x, y| image::Rgba(if (x + y) % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "checker.png", "dataBase64": data, "link": false, "at": [200, 150]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    // How many pixels of the canvas's middle row, across the checker's top row, are neither its
    // black nor its white.
    let greys = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let (w, h, px) = delta
            .set
            .iter()
            .find(|e| e.0.eq(&art))
            .and_then(|e| e.1.last())
            .map(|d| {
                let egui::ImageData::Color(img) = &d.image;
                (img.width(), img.height(), img.pixels.clone())
            })
            .expect("the art rendered");
        delta.clear();
        // The checker is centered in the view, 2 pt square at a zoom of 32: 64 pixels a side.
        let (cx, y) = (w / 2, h / 2 - 16);
        (cx - 28..cx + 28).filter(|x| (16..240).contains(&px[y * w + x].r())).count()
    };
    frame_output(&mut app, &ctx).1.clear(); // the first frame fits the view to the artboard
    let view = app.view_mut().unwrap();
    (view.zoom, view.center) = (32.0, Point::new(200.0, 150.0));
    assert!(greys(&mut app) >= 8, "on by default: a ramp from black to white");
    app.run("prefs.set", json!({"key": "smoothBitmaps", "value": false})).unwrap();
    assert_eq!(greys(&mut app), 0, "off: each pixel is black or white");
}

/// Appearance of Black › On Screen (#394): Display All Blacks Accurately (the default) shows
/// pure CMYK black through the CMYK profile, a dark grey; Display All Blacks as Rich Black
/// shows it as RGB black. A rich black shows the same either way.
#[test]
fn appearance_of_black_on_screen_shows_pure_black_as_rgb_black() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    // Larger than the view: the middle of the art's raster is its fill.
    let id = app.run("shape.rectangle", json!({"x": -5000, "y": -5000, "width": 10000, "height": 10000})).unwrap()["id"].clone();
    let fill = |app: &mut VectorcraftApp, cmyk: [u8; 4]| {
        let [c, m, y, k] = cmyk;
        app.run("paint.setFill", json!({"ids": [id], "color": {"c": c, "m": m, "y": y, "k": k}})).unwrap();
    };
    let ctx = crate::testing::ui_context();
    // The middle pixel of the art's raster uploaded by one frame, None when it was not re-rendered.
    let middle = |app: &mut VectorcraftApp| -> Option<[u8; 4]> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let px = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            let [w, h] = img.size;
            img.pixels[h / 2 * w + w / 2].to_array()
        });
        delta.clear();
        px
    };
    let shown = |cmyk: [f32; 4]| vectorcraft_color::Color::cmyk(cmyk[0], cmyk[1], cmyk[2], cmyk[3]).to_rgba8(1.0);
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);

    fill(&mut app, [0, 0, 0, 100]);
    let accurate = middle(&mut app).expect("the first frame renders the art");
    assert!(near(accurate, shown([0.0, 0.0, 0.0, 1.0])), "accurate: through the CMYK profile, {accurate:?}");
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(accurate[..3].iter().all(|v| *v > 10), "accurate: a dark grey, {accurate:?}");
    app.run("prefs.set", json!({"key": "blackOnScreen", "value": "rich"})).unwrap();
    assert_eq!(middle(&mut app).expect("the preference change re-renders"), [0, 0, 0, 255], "rich: RGB black");

    fill(&mut app, [60, 40, 40, 100]);
    let rich = middle(&mut app).expect("re-rendered");
    assert!(near(rich, shown([0.6, 0.4, 0.4, 1.0])), "a rich black is not pure black: {rich:?}");

    fill(&mut app, [0, 0, 0, 100]);
    app.run("prefs.set", json!({"key": "blackOnScreen", "value": "accurate"})).unwrap();
    assert!(near(middle(&mut app).expect("re-rendered"), accurate), "accurate again");
}

/// A change of the color settings, and a profile in use loaded again under its name, re-render the
/// canvas through the new conversion. They raise the documents' revisions but leave the art as it
/// is, so [`super::raster::changed_pixels`] finds no part of the frame shown that changed: the
/// frame's key holds the color settings and the loaded profiles' generation. A frame with nothing
/// changed renders nothing.
#[test]
fn color_settings_and_a_reloaded_profile_render_the_canvas_again() {
    const CHILD: &str = "VECTORCRAFT_TEST_CANVAS_COLOR_SETTINGS";
    if std::env::var_os(CHILD).is_none() {
        // Color settings and loaded profiles are process-wide: change them in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "canvas::tests::color_settings_and_a_reloaded_profile_render_the_canvas_again", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated canvas color test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    use vectorcraft_color::cms;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    // Larger than the view: the middle of the art's raster is its fill.
    let id = app.run("shape.rectangle", json!({"x": -5000, "y": -5000, "width": 10000, "height": 10000})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "color": {"c": 60, "m": 10, "y": 80, "k": 0}})).unwrap();
    let ctx = crate::testing::ui_context();
    // The middle pixel of the art's raster uploaded by one frame, None when it was not re-rendered.
    let middle = |app: &mut VectorcraftApp| -> Option<[u8; 4]> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let px = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            let [w, h] = img.size;
            img.pixels[h / 2 * w + w / 2].to_array()
        });
        delta.clear();
        px
    };
    let ink = vectorcraft_color::Color::cmyk(0.6, 0.1, 0.8, 0.0);
    let through = |cmyk: &str| {
        let c = cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..cms::working_settings() }).unwrap().display_rgb(&ink);
        c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    let near = |a: [u8; 4], b: [u8; 3]| a[..3].iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 3);
    let (generic, device) = (through(cms::GENERIC_CMYK), through(cms::DEVICE_CMYK));
    assert!(!near([generic[0], generic[1], generic[2], 255], device), "the two CMYK spaces draw the ink differently: {generic:?}, {device:?}");

    let first = middle(&mut app).expect("the first frame renders the art");
    assert!(near(first, generic), "through the working CMYK space: {first:?}, not {generic:?}");
    assert_eq!(middle(&mut app), None, "nothing changed: no re-render");
    app.run("edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let shown = middle(&mut app).expect("Color Settings re-render the canvas");
    assert!(near(shown, device), "through the new working CMYK space: {shown:?}, not {device:?}");
    assert_eq!(middle(&mut app), None, "nothing changed since: no re-render");
    app.run("edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    assert!(near(middle(&mut app).expect("re-rendered"), generic), "back to the first working space");

    // A built-in CMYK profile's file renamed `name`: padded with spaces, which names drop.
    let renamed = |builtin: &str, name: &str| {
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let mut bytes = cms::icc_bytes(builtin).unwrap().to_vec();
        let (from, to) = (utf16(builtin), utf16(&format!("{name:<width$}", width = builtin.len())));
        let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
        bytes[at..at + to.len()].copy_from_slice(&to);
        bytes
    };
    let name = "Canvas Reload CMYK";
    let dir = vectorcraft_testkit::temp_dir("canvas-reload-cmyk");
    let load = |app: &mut VectorcraftApp, builtin: &str| {
        let path = dir.join(format!("{}.icc", builtin.len()));
        std::fs::write(&path, renamed(builtin, name)).unwrap();
        let r = app.run("color.loadProfile", json!({"path": path.to_str().unwrap()})).unwrap();
        assert_eq!(r["name"], name);
    };
    load(&mut app, cms::GENERIC_CMYK);
    app.run("edit.assignProfile", json!({"cmyk": name})).unwrap();
    let assigned = middle(&mut app).expect("assigning a profile re-renders the canvas");
    assert!(near(assigned, generic), "through the assigned copy of the working space: {assigned:?}, not {generic:?}");
    assert_eq!(middle(&mut app), None, "nothing changed: no re-render");
    // The same name, the settings as they were: only the profile's file is new.
    load(&mut app, cms::DEVICE_CMYK);
    let reloaded = middle(&mut app).expect("the profile loaded again re-renders the canvas");
    assert!(near(reloaded, device), "through the profile's new file: {reloaded:?}, not {device:?}");
    assert_eq!(middle(&mut app), None, "nothing changed since: no re-render");

    // A proof of the working CMYK space converts through the working settings. With the document's
    // assigned profile in place of the working CMYK space, a new working CMYK space leaves the
    // active settings as they were and changes only the proof.
    app.run("view.proofSetup", json!({"target": "workingCmyk"})).unwrap();
    app.run("view.proofColors", json!({"on": true})).unwrap();
    let proofed = middle(&mut app).expect("Proof Colors re-renders the canvas");
    assert_eq!(middle(&mut app), None, "nothing changed: no re-render");
    let active = cms::active_settings();
    app.run("edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let reproofed = middle(&mut app).expect("a new working CMYK space re-renders the proof");
    assert_eq!(cms::active_settings(), active, "the assigned profile keeps the active settings");
    assert!(!near(reproofed, [proofed[0], proofed[1], proofed[2]]), "the proof through the new working CMYK space: {reproofed:?}, not {proofed:?}");
    assert_eq!(middle(&mut app), None, "nothing changed since: no re-render");
}

/// A frame from the render worker whose color key is not the current one is not shown, and the
/// canvas asks for the frame again. The worker converts colors with the settings in force while it
/// renders, so a frame asked for before a change of the color settings may hold colors of the new
/// settings under the old key, and a return to the old settings would keep it.
#[test]
fn a_worker_frame_of_other_color_settings_is_not_shown() {
    keeping_color_settings(a_worker_frame_of_other_color_settings);
}

fn a_worker_frame_of_other_color_settings() {
    use vectorcraft_color::cms;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(1.0), ..Default::default() };
        ctx.run_ui(raw, |ui| show(app, ui)).textures_delta.clear();
    };
    frame(&mut app);
    done_tx.send(finished(&jobs.try_recv().expect("the first frame"))).unwrap();
    frame(&mut app);
    let first = app.canvas.key.clone().expect("the first frame is shown");

    // A pan's frame goes to the worker, and the color settings change before it is finished.
    app.view_mut().unwrap().center.x += 5.0;
    frame(&mut app);
    let pan = jobs.try_recv().expect("the pan's frame goes to the worker");
    let settings = cms::ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..cms::active_settings() };
    assert_ne!(settings, cms::active_settings(), "other color settings");
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        done_tx.send(finished(&pan)).unwrap();
        frame(&mut app);
        assert_eq!(app.canvas.key.as_ref(), Some(&first), "the pan's frame, of other color settings, is not shown");
        let again = jobs.try_recv().expect("the pan's frame is asked for with the current color settings");
        assert_ne!(again.key.color, pan.key.color);
    });
    // Back to the settings in the pan's key: the pan's frame is asked for again.
    frame(&mut app);
    let back = jobs.try_recv().expect("the pan's frame is asked for again");
    assert_eq!(back.key, pan.key);
}

#[test]
fn a_worker_frame_of_the_other_stroke_trimming_setting_is_not_shown() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    keeping_color_settings(|| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        app.canvas.worker_started = true;
        let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
        app.canvas.worker = Some(worker);
        let ctx = crate::testing::ui_context();
        let done = with_trim_inner_lobes(true, || {
            shapes(&mut app, &ctx);
            let job = jobs.try_recv().expect("the first frame goes to the worker");
            assert!(job.key.trim_inner_stroke_lobes);
            crate::render_worker::render(&mut vectorcraft_render::Renderer::new(), &mut None, job)
        });
        let key_doc = done.key.doc;
        with_trim_inner_lobes(false, || {
            done_tx.send(done).unwrap();
            ctx.run_ui(egui::RawInput::default(), |ui| poll_worker(&mut app, ui, key_doc)).textures_delta.clear();
            assert!(app.canvas.key.is_none(), "the frame drawn with trimming enabled is not shown");
        });
    });
}

#[test]
fn top_bounding_box_handle_scales_a_default_mirror_repeat() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("object.repeat.mirror", json!({})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);

    let initial = app.selection_bounds().unwrap();
    let bx = app.selection_box().unwrap();
    let top = bx.to_doc() * vectorcraft_tools::bbox::Handle::Top.pos(bx.rect);
    let xf = app.canvas_view().unwrap();
    let from = xf.to_screen(top);
    let to = from + vec2(0.0, -30.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };

    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from), button(from, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    frame(&mut app, &ctx, vec![button(to, false)]);

    let scaled = app.selection_bounds().unwrap();
    assert!(scaled.height() > initial.height() + 10.0, "Top handle should scale the repeat: {initial:?} -> {scaled:?}");
    assert!((scaled.width() - initial.width()).abs() < 0.01, "Top handle should not scale width: {initial:?} -> {scaled:?}");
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

/// View › Hide Edges hides a live rectangle's corner widgets, and the Selection tool then
/// neither shows the corner cursor over one's place nor rounds the corners from it. With
/// edges shown, a drag from the same widget rounds them.
#[test]
fn hidden_corner_widgets_do_not_answer_the_pointer() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let widget = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        vectorcraft_tools::corners::CornerWidgets::of(&st.doc, &st.selection, app.view_info().zoom, false).unwrap().visible().next().unwrap()
    };
    let radius = |app: &VectorcraftApp| {
        let c = vectorcraft_doc::LiveCorners::of(app.session.active().unwrap().doc.node(id).unwrap()).unwrap();
        c.style(&c.all()).0
    };
    let drag = |app: &mut VectorcraftApp, from: Point| {
        let (view, to) = (app.view_info(), from + craft_geom::Vec2::new(10.0, 10.0));
        for (kind, at) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            app.session.pointer(&PointerEvent::new(kind, at.x, at.y), view).unwrap();
        }
    };
    app.ui.view.edges = false;
    let at = widget(&app);
    let view = app.view_info();
    assert_ne!(app.session.cursor(at, Mods::default(), view), Cursor::CornerRadius);
    drag(&mut app, at);
    assert_eq!(radius(&app), Some(0.0), "a press on a hidden widget does not round the corners");
    app.ui.view.edges = true;
    let at = widget(&app);
    let view = app.view_info();
    assert_eq!(app.session.cursor(at, Mods::default(), view), Cursor::CornerRadius);
    drag(&mut app, at);
    assert!(radius(&app).is_some_and(|r| r > 0.0), "{:?}", radius(&app));
}

/// View › Hide Edges hides the bounding box and the type widget beside it, and the Selection
/// tool then answers neither: a double-click on the widget's place leaves point type as it is,
/// and a drag from a corner handle's place does not scale. With edges shown, both answer.
#[test]
fn a_hidden_bounding_box_and_type_widget_do_not_answer_the_pointer() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 100, "y": 100, "text": "Type"})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let bx = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        st.doc.oriented_bounds(&st.selection.objects, app.session.prefs.use_preview_bounds).unwrap()
    };
    let widget = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        vectorcraft_tools::typewidget::TypeWidget::of(&st.doc, &st.selection, &bx(app), app.view_info().zoom).unwrap()
    };
    let area = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }),
        k => panic!("not type: {k:?}"),
    };
    let double_click = |app: &mut VectorcraftApp, at: Point| {
        let view = app.view_info();
        for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
            app.session.pointer(&PointerEvent::new(kind, at.x, at.y), view).unwrap();
        }
    };
    let width = |app: &VectorcraftApp| bx(app).rect.width();
    let scale = |app: &mut VectorcraftApp| {
        let b = bx(app);
        let corner = b.to_doc() * Point::new(b.rect.x1, b.rect.y1);
        let (view, to) = (app.view_info(), corner + craft_geom::Vec2::new(30.0, 0.0));
        for (kind, at) in [(PointerKind::Down, corner), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            app.session.pointer(&PointerEvent::new(kind, at.x, at.y), view).unwrap();
        }
        app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    };
    let w = widget(&app);
    app.ui.view.edges = false;
    let view = app.view_info();
    assert_ne!(app.session.cursor(w.at, Mods::default(), view), Cursor::TypeWidget);
    double_click(&mut app, w.at);
    assert!(!area(&app), "a double-click on the hidden widget leaves point type");
    app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let before = width(&app);
    scale(&mut app);
    assert!((width(&app) - before).abs() < 1e-6, "a drag from a hidden handle does not scale: {before} -> {}", width(&app));
    app.ui.view.edges = true;
    let w = widget(&app);
    let view = app.view_info();
    assert_eq!(app.session.cursor(w.at, Mods::default(), view), Cursor::TypeWidget);
    scale(&mut app);
    assert!(width(&app) > before + 1.0, "a drag from the handle scales: {before} -> {}", width(&app));
    let w = widget(&app);
    double_click(&mut app, w.at);
    assert!(area(&app), "a double-click on the widget converts to area type");
}

/// #3797: View › Outline is a setting of each document's view. A document opened or made after
/// another was put in Outline opens in Preview, where a click inside its fill picks it, and each
/// document keeps its own setting.
#[test]
fn outline_is_per_document_and_new_documents_start_in_preview() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 100})).unwrap();
    app.sync_views();
    let inside = Point::new(70.0, 70.0);
    let picks_fill = |app: &VectorcraftApp| super::outline::hit_at(app, inside, 1.0).is_some();
    assert!(picks_fill(&app), "Preview picks the fill");
    app.run("view.outline", json!({})).unwrap();
    assert!(app.outline_view() && app.view_info().outline);
    assert!(!picks_fill(&app), "Outline picks only the path");
    // An SVG opened now opens in Preview, its fill drawn and picked.
    let svg =
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><rect x="20" y="20" width="100" height="100" fill="#ff0000"/></svg>"##;
    crate::io::open_bytes(&mut app, "b.svg", svg, None).unwrap();
    assert_eq!(app.session.active_index(), Some(1));
    assert!(!app.outline_view() && !app.view_info().outline, "the opened document is in Preview");
    assert!(picks_fill(&app));
    assert_eq!(crate::menus::dynamic_label(&app, "view.outline", "Outline"), "Outline");
    // A new document opens in Preview too.
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    assert!(!app.outline_view());
    // The first document is still in Outline.
    app.session.execute("document.activate", &json!({"index": 0})).unwrap();
    assert!(app.outline_view() && !picks_fill(&app));
    assert_eq!(crate::menus::dynamic_label(&app, "view.outline", "Outline"), "Preview");
    // Without a document there is nothing to put in Outline.
    while !app.session.documents().is_empty() {
        app.session.execute("file.close", &json!({})).unwrap();
    }
    app.sync_views();
    assert!(!app.outline_view() && !crate::menus::enabled(&app, "view.outline"));
    assert!(app.run("view.outline", json!({})).is_err());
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

/// The kinds of `marks` other than spaces and line ends, in order.
fn char_marks(marks: &[PlacedMark]) -> Vec<HiddenMark> {
    use HiddenMark::{LineBreak, ParagraphEnd, Space, StoryEnd};
    marks.iter().map(|m| m.mark).filter(|k| !matches!(k, Space | LineBreak | ParagraphEnd | StoryEnd)).collect()
}

/// The marks of `marks` of kind `kind`.
fn marks_of_kind(marks: &[PlacedMark], kind: HiddenMark) -> Vec<PlacedMark> {
    marks.iter().filter(|m| m.mark == kind).copied().collect()
}

/// The paragraph and story ends of `marks`, in order.
fn line_ends(marks: &[PlacedMark]) -> Vec<PlacedMark> {
    marks.iter().filter(|m| matches!(m.mark, HiddenMark::ParagraphEnd | HiddenMark::StoryEnd)).copied().collect()
}

/// Show Hidden Characters marks each tab, nonbreaking space, narrow nonbreaking space, space of
/// a set width and discretionary hyphen with a mark of its kind, a plain space with a dot, and
/// a tab's mark starts where the tab does.
#[test]
fn hidden_characters_mark_tabs_nonbreaking_spaces_and_discretionary_hyphens() {
    use HiddenMark::*;
    let text = "a b\tc\u{00A0}d\u{202F}e\u{2003}f\u{2009}g\u{200A}h\u{00AD}i";
    let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 50.0), text, vectorcraft_doc::CharStyle::default());
    let marks = HiddenMarks::of(&t);
    assert_eq!(char_marks(&marks), [Tab, NoBreakSpace, NarrowNoBreakSpace, FixedSpace, FixedSpace, FixedSpace, DiscretionaryHyphen]);
    assert_eq!(marks_of_kind(&marks, Space).len(), 1, "only the plain space has a dot");
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let tab = lay.glyphs.iter().find(|g| text[g.byte..].starts_with('\t')).unwrap();
    let [mark] = marks_of_kind(&marks, Tab)[..] else { panic!("one tab mark: {marks:?}") };
    assert!((mark.at - t.xf * tab.origin).hypot() < 1e-9 && mark.anchor == MarkAnchor::Start, "{mark:?} at {:?}", tab.origin);
}

/// Show Hidden Characters marks a line that a forced line break (U+2028) ends with its own mark
/// and no ¶; the line a paragraph return ends gets ¶, and the story's end #.
#[test]
fn hidden_characters_mark_forced_line_breaks() {
    use HiddenMark::*;
    let t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "ab\u{2028}cd\nef", vectorcraft_doc::CharStyle::default());
    let marks = HiddenMarks::of(&t);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert_eq!(lay.lines.len(), 3);
    let [brk] = marks_of_kind(&marks, LineBreak)[..] else { panic!("one line break mark: {marks:?}") };
    let first = &lay.lines[0];
    assert_eq!(brk.at, t.xf * craft_geom::Point::new(first.x1 + 1.0, first.baseline));
    let ends: Vec<_> = line_ends(&marks).iter().map(|e| (e.mark, e.at.y)).collect();
    assert_eq!(ends, [(ParagraphEnd, lay.lines[1].baseline), (StoryEnd, lay.lines[2].baseline)]);
    // A story that ends with a forced line break: its mark, and # on the empty line after it.
    let t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "ab\u{2028}", vectorcraft_doc::CharStyle::default());
    let marks = HiddenMarks::of(&t);
    let ends: Vec<_> = line_ends(&marks).iter().map(|e| e.mark).collect();
    assert_eq!((marks_of_kind(&marks, LineBreak).len(), ends), (1, vec![StoryEnd]));
}

/// A discretionary hyphen gets one mark also where the line breaks at it and the layout draws a
/// hyphen there, which stands for no character of the text.
#[test]
fn hidden_characters_mark_a_discretionary_hyphen_at_a_break_once() {
    let style = vectorcraft_doc::CharStyle::default();
    let db = vectorcraft_text::FontDb::global();
    let word = vectorcraft_text::layout(db, &vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "coco-", style.clone()));
    let width = word.lines[0].x1 - word.lines[0].x0 + 2.0;
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "coco\u{00AD}co", style);
    t.kind = vectorcraft_doc::text::TextKind::Area {
        frame: craft_geom::PathData::from_bezpath(&craft_geom::Rect::new(0.0, 0.0, width, 400.0).to_path(0.1)),
    };
    let lay = vectorcraft_text::layout(db, &t);
    assert_eq!(lay.lines.len(), 2, "the line breaks at the discretionary hyphen");
    assert!(lay.glyphs.iter().any(|g| g.len == 0), "the layout draws a hyphen at the break");
    assert_eq!(char_marks(&HiddenMarks::of(&t)), [HiddenMark::DiscretionaryHyphen]);
}

/// In vertical type the marks follow the column: a space's dot sits halfway down the space, and ¶
/// hangs below the column's last character.
#[test]
fn hidden_characters_follow_vertical_type() {
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "a b\nc", vectorcraft_doc::CharStyle::default());
    t.vertical = true;
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let space = lay.glyphs.iter().find(|g| g.byte == 1).unwrap();
    let marks = HiddenMarks::of(&t);
    let [dot] = marks_of_kind(&marks, HiddenMark::Space)[..] else { panic!("one dot: {marks:?}") };
    let middle = t.xf * craft_geom::Point::new(space.origin.x, space.origin.y + space.advance / 2.0);
    assert!((dot.at.y - middle.y).abs() < 1e-9, "{dot:?} {space:?}");
    let end = line_ends(&marks)[0];
    assert_eq!((end.mark, end.anchor), (HiddenMark::ParagraphEnd, MarkAnchor::Top));
    let b = lay.glyphs.iter().find(|g| g.byte == 2).unwrap();
    assert!(end.at.y > (t.xf * b.origin).y, "{end:?} below {:?}", b.origin);
}

/// In a right-to-left paragraph ¶ goes at the line's left end, where the paragraph ends.
#[test]
fn hidden_characters_end_a_right_to_left_line_at_its_left() {
    let t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "אב גד\nהו", vectorcraft_doc::CharStyle::default());
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert!(lay.lines[0].rtl);
    let end = line_ends(&HiddenMarks::of(&t))[0];
    assert_eq!((end.mark, end.anchor), (HiddenMark::ParagraphEnd, MarkAnchor::End));
    assert_eq!(end.at.x, (t.xf * craft_geom::Point::new(lay.lines[0].x0 - 1.0, lay.lines[0].baseline)).x);
}

/// Type on a path has the marks over its characters and # after its last one.
#[test]
fn hidden_characters_mark_type_on_a_path() {
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "a b\tc", vectorcraft_doc::CharStyle::default());
    let path = craft_geom::Line::new((0.0, 100.0), (600.0, 100.0)).to_path(0.1);
    t.kind = vectorcraft_doc::text::TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&path), start: 0.0, end: None };
    let marks = HiddenMarks::of(&t);
    assert_eq!(marks_of_kind(&marks, HiddenMark::Space).len(), 1);
    assert_eq!(char_marks(&marks), [HiddenMark::Tab]);
    assert_eq!(line_ends(&marks).iter().map(|e| e.mark).collect::<Vec<_>>(), [HiddenMark::StoryEnd]);
}

/// Show Hidden Characters puts a dot over each space of a list paragraph and none over its
/// bullet, which stands for no character.
#[test]
fn hidden_characters_mark_no_space_at_a_bullet() {
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, " Item two", vectorcraft_doc::CharStyle::default());
    let dots = |t: &vectorcraft_doc::TextObject| marks_of_kind(&HiddenMarks::of(t), HiddenMark::Space).len();
    let plain = dots(&t);
    t.para.list = Some(vectorcraft_doc::text::ParaList::bulleted(vectorcraft_doc::text::Bullet::Dot));
    assert_eq!((plain, dots(&t)), (2, 2));
}

/// General › Display Print Size at 100% Zoom (#394, #9051): Actual Size shows the document larger
/// with it on (an inch at 96 screen points where no display was measured) than off (a point at a
/// point), and reads 100% either way.
#[test]
fn view_actual_size_follows_display_print_size() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    let ctx = crate::testing::ui_context();
    // Frames as the hosts run them: the zoom stops come from the preferences through the app's frame input.
    let frame = |app: &mut VectorcraftApp, ctx: &egui::Context, _: Vec<egui::Event>| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        crate::testing::part_frame(app, ctx, raw, show);
    };
    frame(&mut app, &ctx, vec![]);
    // The view's zoom after Actual Size from 250%, and the percent the app's zoom scheme reads it as.
    let actual = |app: &mut VectorcraftApp| {
        app.run("view.setZoom", json!({"zoom": 250})).unwrap();
        frame(app, &ctx, vec![]);
        app.run("view.actualSize", json!({})).unwrap();
        frame(app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let canvas = app.canvas_of(None);
        let is_large = !canvas.is_infinite() && app.session.active().is_some_and(|d| d.doc.is_large_canvas());
        let scheme = crate::app::view::zoom_scheme(app.print_ppi(), ctx.pixels_per_point() / ctx.zoom_factor(), canvas, is_large);
        (view.zoom, scheme.percent(craft::behavior::canvas::zoom::device(&view, ctx.pixels_per_point())))
    };
    let (off, off_percent) = actual(&mut app);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    let (on, on_percent) = actual(&mut app);
    assert!(on > off, "an inch at 96 screen points shows the document larger: {off} → {on}");
    assert!((off_percent - 100.0).abs() < 1e-9 && (on_percent - 100.0).abs() < 1e-9, "both read 100%: {off_percent}, {on_percent}");
}

#[test]
fn canvas_keeps_print_size_zoom_within_the_window_range() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);

    let win = crate::doc_windows::current(&app).unwrap();
    let canvas = app.canvas_of(Some(win));
    let native_ppp = ctx.pixels_per_point() / ctx.zoom_factor();
    let standard_max = canvas.zoom_range().1;
    // 64,000% with 100% at 96 screen points for a document inch (72 pt).
    let print_max = 640.0 * 96.0 / 72.0;
    let zoom = (standard_max + print_max) / 2.0;
    assert!(zoom > standard_max && zoom < print_max);
    app.view_mut().unwrap().zoom = zoom;
    frame(&mut app, &ctx, vec![]);
    assert!((app.view().unwrap().zoom - zoom).abs() < 1e-9, "the frame keeps a valid print-size zoom");

    app.session.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    app.view_mut().unwrap().zoom = 5000.0;
    frame(&mut app, &ctx, vec![]);
    assert!(app.view().unwrap().zoom > print_max, "the infinite canvas can zoom past the standard range");

    app.session.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let shown = app.view().unwrap().zoom;
    assert!((shown - print_max).abs() < 1e-9, "switching to standard brings the zoom to the window's largest: {shown}");

    assert!(app.set_screen_ppi(Some(40.0)));
    let scheme = crate::app::view::zoom_scheme(app.print_ppi_of(Some(win)), native_ppp, canvas, false);
    app.run("view.setZoom", json!({"zoom": 100_000})).unwrap();
    let zoom = app.view().unwrap().zoom;
    assert!(zoom < standard_max && zoom * f64::from(native_ppp) > scheme.max_device());
    frame(&mut app, &ctx, vec![]);
    assert!((app.view().unwrap().zoom - zoom).abs() < 1e-9, "the frame keeps the zoom set for a low-density display");
}

/// A document's saved view counts as shown on the canvas it was saved for: a canvas made standard
/// before the first frame still brings the zoom into the window's range.
#[test]
fn a_saved_infinite_view_is_clamped_when_the_canvas_turns_standard_before_its_first_frame() {
    for zoom in [5000.0, 12.0] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
        app.set_screen_ppi(Some(144.0));
        app.session.execute("file.new", &json!({"width": 200, "height": 100, "canvas": "infinite"})).unwrap();
        let saved = vectorcraft_engine::doc::SavedView { name: "View".into(), center: craft_geom::Point::new(50.0, 50.0), zoom, rotation: 0.0 };
        app.session.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
        *app.view_mut().unwrap() = crate::state::View::saved(&saved, vectorcraft_doc::CanvasKind::Infinite).unwrap();
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let shown = app.view().unwrap().zoom;
        // 64,000% with 100% at 144 screen points for a document inch (72 pt).
        let max = 640.0 * 144.0 / 72.0;
        assert!((shown - zoom.min(max)).abs() < 1e-9, "saved at {zoom}, shown at {shown}");
    }
}

/// A zoom set on a new infinite document before its first frame comes into a standard canvas's range
/// when the canvas is made standard, also before that frame; one already in the range stays.
#[test]
fn a_zoom_set_before_the_first_frame_is_clamped_when_the_canvas_turns_standard() {
    for (percent, shown) in [(500_000, 640.0), (1_200, 12.0)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
        app.session.execute("file.new", &json!({"width": 200, "height": 100, "canvas": "infinite"})).unwrap();
        app.run("view.setZoom", json!({"zoom": percent})).unwrap();
        assert_eq!(app.view().unwrap().zoom, f64::from(percent) / 100.0);
        app.session.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let zoom = app.view().unwrap().zoom;
        assert!((zoom - shown).abs() < 1e-9, "set to {percent}%, shown at {zoom}");
    }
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

/// #9051: with Display Print Size on, Actual Size shows a document inch in an inch of the display
/// the window is on, from the density the host measured for it. When the window moves to a display
/// of another density, the view keeps its zoom percentage, so the art keeps its physical size there.
#[test]
fn view_actual_size_fills_an_inch_of_the_measured_display() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp, ctx: &egui::Context| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        crate::testing::part_frame(app, ctx, raw, show);
    };
    let run = |app: &mut VectorcraftApp, id: &str| {
        app.run(id, json!({})).unwrap();
        frame(app, &ctx);
    };
    frame(&mut app, &ctx);
    run(&mut app, "view.fitArtboard");
    let fitted = app.view().unwrap().zoom;
    assert!(app.set_screen_ppi(Some(127.0)));
    assert_eq!(app.view().unwrap().zoom, fitted, "the first measurement leaves a fitted view alone");
    run(&mut app, "view.actualSize");
    assert!((app.view().unwrap().zoom * 72.0 - 127.0).abs() < 1e-6, "72 pt take the display's 127 points to an inch");
    assert!(app.set_screen_ppi(Some(91.0)), "the window moved to a sparser display");
    assert!(!app.set_screen_ppi(Some(91.0)), "the same reading changes nothing");
    assert!((app.view().unwrap().zoom * 72.0 - 91.0).abs() < 1e-6, "100% still fills an inch");
    assert_eq!(crate::state::zoom_label(app.view().unwrap().zoom, app.print_ppi()), "100%");
    assert!(app.set_screen_ppi(None), "the window moved to a display that reports no size");
    assert!((app.view().unwrap().zoom * 72.0 - 96.0).abs() < 1e-6, "100% there is 96 points to an inch");
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    let zoom = app.view().unwrap().zoom;
    assert!(app.set_screen_ppi(Some(110.0)));
    assert_eq!(app.view().unwrap().zoom, zoom, "off, a move leaves the zoom alone");
}

/// Fit Artboard in Window fits the active artboard as a turned view shows it: with the second of
/// two artboards active, at 45° all of it is on the canvas, and the two together are not.
#[test]
fn fit_artboard_fits_the_artboard_turned_with_the_view() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 612, "height": 792, "artboards": 2})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.view_mut().unwrap().artboard = 1;
    app.run("view.rotate", json!({"angle": 45})).unwrap();
    app.run("view.fitArtboard", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let on_canvas = |r: craft_geom::Rect| view.quad(r).iter().all(|c| view.rect.contains(*c));
    assert!(on_canvas(boards[1]), "the turned active artboard is on the canvas: {:?} in {:?}", view.quad(boards[1]), view.rect);
    assert!(!on_canvas(boards[0].union(boards[1])), "fitted to the active artboard, not to both");
}

// While the Type tool edits text, Space types a space: held, it shows no hand and a drag with it
/// does not pan the view. Cmd+Space still zooms.
#[test]
fn space_types_a_space_while_editing_text_and_does_not_pan() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let space = |pressed, modifiers| Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers };
    let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    // The cursor the canvas asked for in its last pass.
    let shown = |app: &mut VectorcraftApp| {
        typing_frame(app, &ctx, vec![]);
        craft::ui::runtime::cursor::current(&ctx)
    };
    typing_frame(&mut app, &ctx, vec![Event::Text("a".into()), Event::PointerMoved(at)]);
    let editing = shown(&mut app);
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Text(" ".into())]);
    assert_eq!(plain(&app, id), "a ", "Space types a space");
    assert_eq!(shown(&mut app), editing, "held while editing, Space lends no hand");
    let before = *app.view().unwrap();
    typing_frame(&mut app, &ctx, vec![button(at, true, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(30.0, 0.0))]);
    typing_frame(&mut app, &ctx, vec![button(at + vec2(30.0, 0.0), false, Modifiers::NONE)]);
    let after = *app.view().unwrap();
    assert_eq!((after.center, after.zoom, after.rotation), (before.center, before.zoom, before.rotation), "a drag with Space held does not pan");
    assert!(app.session.tool_wants_text(), "editing goes on");
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    // Cmd+Space still lends the Zoom tool.
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), space(true, Modifiers::COMMAND), Event::PointerMoved(at)]);
    assert_ne!(shown(&mut app), editing, "Cmd+Space shows the magnifier");
    typing_frame(&mut app, &ctx, vec![button(at, true, Modifiers::COMMAND)]);
    typing_frame(&mut app, &ctx, vec![button(at, false, Modifiers::COMMAND)]);
    let canvas = app.canvas_of(None);
    let is_large = !canvas.is_infinite() && app.session.active().is_some_and(|d| d.doc.is_large_canvas());
    assert_eq!(app.view().unwrap().zoom, crate::state::next_zoom(before.zoom, true, app.print_ppi(), canvas, is_large), "Cmd+Space click zooms in");
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::COMMAND), Event::ModifiersChanged(Modifiers::NONE)]);
    assert_eq!(plain(&app, id), "a ", "the text is as typed");
}

/// While the Type tool edits text, a zoom marquee that Cmd+Space started keeps its Space rules once
/// Cmd is let go: Space held since the press sizes it, and Space pressed again moves it on every
/// frame it stays held, without typing a space. With no marquee, Space types a space again, and
/// during an animated zoom drag it types none.
#[test]
fn space_moves_a_text_edit_zoom_marquee_after_cmd_is_let_go() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.run("prefs.set", json!({"key": "animatedZoom", "value": false})).unwrap();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let id = start_typing(&mut app, &ctx);
    let rect = app.canvas_view().unwrap().rect;
    let space = |pressed, modifiers| Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers };
    let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let out = typing_frame(&mut app, &ctx, vec![Event::Text("a".into())]);
    // The press starts on the canvas under the task bar: a press on the bar drags the bar.
    let at = under_task_bar(&out, rect);
    let z0 = app.view().unwrap().zoom;
    // Space held since the Cmd+Space press sizes the marquee, also once Cmd is let go.
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), space(true, Modifiers::COMMAND), Event::PointerMoved(at)]);
    typing_frame(&mut app, &ctx, vec![button(at, true, Modifiers::COMMAND)]);
    typing_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(50.0, 25.0))]);
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::NONE), Event::PointerMoved(at + vec2(80.0, 40.0))]);
    typing_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(100.0, 50.0))]);
    // Let go and pressed again, Space moves the marquee on this frame and the frames after it.
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Text(" ".into()), Event::PointerMoved(at + vec2(120.0, 60.0))]);
    typing_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(140.0, 70.0))]);
    assert_eq!(plain(&app, id), "a", "the Space that moves the marquee types nothing");
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Ime(egui::ImeEvent::Commit(" ".into()))]);
    assert_eq!(plain(&app, id), "a", "nor does a space an input method commits for it");
    // Let go, the drag sizes it again, and the release zooms to the moved marquee.
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE), Event::PointerMoved(at + vec2(180.0, 95.0))]);
    typing_frame(&mut app, &ctx, vec![button(at + vec2(180.0, 95.0), false, Modifiers::NONE)]);
    // Moved by Space, the marquee spans 140 × 75 points; never moved, it would span 180 × 95.
    let to = |w: f32, h: f32| z0 * f64::from((rect.width() / w).min(rect.height() / h));
    let (moved, unmoved, zoom) = (to(140.0, 75.0), to(180.0, 95.0), app.view().unwrap().zoom);
    assert!((zoom - moved).abs() < (zoom - unmoved).abs(), "{z0} → {zoom}: zoomed to the moved marquee ({moved}), not {unmoved}");
    assert!(app.session.tool_wants_text(), "editing goes on");
    // With no marquee, Space types a space.
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Text(" ".into())]);
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    assert_eq!(plain(&app, id), "a ", "Space types a space");
    // With Animated Zoom, Space during the Cmd+Space drag does not type a space either.
    app.run("prefs.set", json!({"key": "animatedZoom", "value": true})).unwrap();
    // The zoom moved the text and its task bar.
    let at = under_task_bar(&typing_frame(&mut app, &ctx, vec![]), app.canvas_view().unwrap().rect);
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), space(true, Modifiers::COMMAND), Event::PointerMoved(at)]);
    typing_frame(&mut app, &ctx, vec![button(at, true, Modifiers::COMMAND)]);
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::NONE), space(false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Text(" ".into())]);
    typing_frame(&mut app, &ctx, vec![button(at, false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    assert_eq!(plain(&app, id), "a ", "the text is as typed");
}

#[test]
fn space_pressed_mid_drag_moves_what_the_tool_draws() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let space = |pressed| Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    // Press at `a`, drag to `b`, then hold Space while moving on by `by` and let go of both.
    let draw = |app: &mut VectorcraftApp, a: Pos2, b: Pos2, by: egui::Vec2| {
        frame(app, &ctx, vec![Event::PointerMoved(a)]);
        frame(app, &ctx, vec![button(a, true)]);
        frame(app, &ctx, vec![Event::PointerMoved(b)]);
        frame(app, &ctx, vec![space(true)]);
        frame(app, &ctx, vec![Event::PointerMoved(b + by)]);
        frame(app, &ctx, vec![space(false)]);
        frame(app, &ctx, vec![button(b + by, false)]);
    };
    let near = |p: Point, q: Point| p.distance(q) < 1e-3;
    let at = app.canvas_view().unwrap().rect.center() - vec2(100.0, 60.0);
    let center = app.view().unwrap().center;
    // The rectangle moves at its size instead of growing, and the view doesn't pan.
    app.select_tool("rectangle");
    draw(&mut app, at, at + vec2(80.0, 40.0), vec2(30.0, 20.0));
    assert_eq!(app.view().unwrap().center, center, "Space during a drag doesn't pan");
    let st = app.session.active().unwrap();
    let r = st.doc.node(st.selection.objects[0]).unwrap().path_data().unwrap().bounds().unwrap();
    assert!(
        near(Point::new(r.x0, r.y0), xf.to_doc(at + vec2(30.0, 20.0))) && near(Point::new(r.x1, r.y1), xf.to_doc(at + vec2(110.0, 60.0))),
        "{r:?}"
    );
    // The Pen's anchor being dragged out moves, handles and all.
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("pen");
    let a = at + vec2(0.0, 120.0);
    draw(&mut app, a, a + vec2(40.0, 0.0), vec2(20.0, 10.0));
    let st = app.session.active().unwrap();
    let anchor = st.doc.node(st.selection.objects[0]).unwrap().path_data().unwrap().subpaths[0].anchors[0];
    assert!(near(anchor.p, xf.to_doc(a + vec2(20.0, 10.0))) && near(anchor.h_out, xf.to_doc(a + vec2(60.0, 10.0))), "{anchor:?}");
}

#[test]
fn double_clicking_type_with_the_selection_tool_puts_the_caret_there() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 100, "y": 150, "text": "Hello world", "size": 24})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let text = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    // Double-click the middle of the text.
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let at = xf.to_screen(b.center());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    // The framework holds a frame's second press for the next frame; the double-click it completes hands the text
    // to the Type tool two frames after that.
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    // The Type tool edits the text, with the caret inside it, where it was clicked: typing goes
    // into the text, not to tool shortcuts (X would swap fill and stroke).
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text());
    let o = app.session.tool_options();
    assert_eq!(o["editing"], json!(id));
    let caret = o["caret"].as_u64().unwrap();
    assert!((1..11).contains(&caret), "caret {caret}");
    app.session.tool_text("X", app.view_info()).unwrap();
    let t = text(&app);
    assert_eq!((t.len(), t.find('X')), (12, Some(caret as usize)), "{t}");
}

/// #2119: type copied with an Alt-drag, double-clicked, all of its text selected and typed over
/// keeps its font, size and colour: through an IME (the marked text cleared, then committed by
/// Return, as Windows sends them) and with Backspace then typing. Whole app frames, one input
/// event per frame.
fn retype_all_of_a_copied_type(ime: bool) {
    use egui::{Event, Key, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let original = app
        .session
        .execute("text.create", &json!({"x": 60, "y": 100, "text": "Chair 123", "size": 36, "font": "Georgia", "color": "#808080"}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let time = std::cell::Cell::new(0.0);
    let frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
        time.set(time.get() + 0.03);
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0));
        crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect: Some(screen), time: Some(time.get()), events, ..Default::default() });
    };
    for _ in 0..3 {
        frame(&mut app, vec![]);
    }
    let xf = app.canvas_view().unwrap();
    let node = |app: &VectorcraftApp, id: u64| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let styles = |app: &VectorcraftApp, id: u64| match &node(app, id).kind {
        NodeKind::Text(t) => {
            t.runs.iter().map(|r| (r.text.clone(), r.style.font_family.clone(), r.style.size, r.style.fill.clone())).collect::<Vec<_>>()
        }
        _ => panic!("not text"),
    };
    let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let key = |key, pressed, modifiers| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    // 1. Alt-drag the type: a copy, selected.
    let from = xf.to_screen(node(&app, original).geometric_bounds().unwrap().center());
    let to = from + vec2(0.0, 120.0 * xf.zoom as f32);
    frame(&mut app, vec![Event::PointerMoved(from), Event::ModifiersChanged(Modifiers::ALT)]);
    frame(&mut app, vec![button(from, true, Modifiers::ALT)]);
    for k in 1..=6 {
        frame(&mut app, vec![Event::PointerMoved(from + (to - from) * (k as f32 / 6.0))]);
    }
    frame(&mut app, vec![button(to, false, Modifiers::ALT)]);
    frame(&mut app, vec![Event::ModifiersChanged(Modifiers::NONE)]);
    let copy = app.session.active().unwrap().selection.objects[0].0;
    assert_ne!(copy, original);
    let style = styles(&app, original)[0].clone();
    // 2. Double-click it at once: the Type tool edits it.
    let at = xf.to_screen(node(&app, copy).geometric_bounds().unwrap().center());
    frame(&mut app, vec![Event::PointerMoved(at)]);
    for pressed in [true, false, true, false] {
        frame(&mut app, vec![button(at, pressed, Modifiers::NONE)]);
    }
    frame(&mut app, vec![]);
    // Without Georgia on this computer, the Type tool asks first; OK starts the edit.
    if app.dialogs().unwrap().with(|h| h.confirm::<crate::dialogs::confirm::MissingFontQuestion>(&ctx)) {
        frame(&mut app, vec![]);
    }
    assert_eq!(app.session.tool_options()["editing"], json!(copy));
    // 3. Select all of its text and type over it.
    frame(&mut app, vec![key(Key::A, true, Modifiers::COMMAND)]);
    frame(&mut app, vec![key(Key::A, false, Modifiers::COMMAND)]);
    if ime {
        frame(&mut app, vec![preedit("t", 1)]);
        frame(&mut app, vec![preedit("table", 5)]);
        let marked = styles(&app, copy);
        assert_eq!(marked.iter().map(|r| (&r.1, r.2, &r.3)).collect::<Vec<_>>(), vec![(&style.1, style.2, &style.3)], "composing: {marked:?}");
        // Return commits the composition.
        frame(&mut app, vec![preedit("", 0), Event::Ime(egui::ImeEvent::Commit("table".into()))]);
    } else {
        frame(&mut app, vec![key(Key::Backspace, true, Modifiers::NONE)]);
        frame(&mut app, vec![key(Key::Backspace, false, Modifiers::NONE)]);
        frame(&mut app, vec![Event::Text("table".into())]);
        frame(&mut app, vec![key(Key::Enter, true, Modifiers::NONE)]);
        frame(&mut app, vec![key(Key::Enter, false, Modifiers::NONE)]);
    }
    frame(&mut app, vec![]);
    let after = styles(&app, copy);
    assert!(after.iter().any(|r| r.0.starts_with("table")), "ime={ime}: typed over: {after:?}");
    assert!(
        after.iter().all(|r| (&r.1, r.2, &r.3) == (&style.1, style.2, &style.3)),
        "ime={ime}: the copy keeps {:?} {} {:?}, got {after:?}",
        style.1,
        style.2,
        style.3
    );
}

#[test]
fn retyping_all_of_a_copied_type_through_an_ime_keeps_its_style() {
    retype_all_of_a_copied_type(true);
}

#[test]
fn retyping_all_of_a_copied_type_after_backspace_keeps_its_style() {
    retype_all_of_a_copied_type(false);
}

#[test]
fn double_clicking_type_with_the_direct_selection_tool_puts_the_caret_there() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 100, "y": 150, "text": "Hello world", "size": 24})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
            show(app, ui);
            crate::shortcuts::escape(app, ui.ctx());
        });
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let text = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    // Double-click the middle of the text with Direct Selection.
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let at = xf.to_screen(b.center());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    // The framework holds a frame's second press for the next frame; the double-click it completes hands the text
    // to the Type tool two frames after that.
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    // The Type tool edits the text, with the caret inside it, where it was clicked: typing goes
    // into the text, not to tool shortcuts.
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text());
    let o = app.session.tool_options();
    assert_eq!(o["editing"], json!(id));
    let caret = o["caret"].as_u64().unwrap();
    assert!((1..11).contains(&caret), "caret {caret}");
    app.session.tool_text("X", app.view_info()).unwrap();
    let t = text(&app);
    assert_eq!((t.len(), t.find('X')), (12, Some(caret as usize)), "{t}");

    // Pressing Escape exits text editing and returns to Direct Selection tool.
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    timed(&mut app, 1.2, vec![esc(true), esc(false)]);
    assert_eq!(app.session.tool_id(), "directSelection");
    assert!(!app.session.tool_wants_text());
}

/// A double-click with Direct Selection on area type's frame where a port is edits the text: the
/// click handed to the Type tool puts the caret in it and loads no text from the port.
#[test]
fn double_clicking_type_on_a_port_with_the_direct_selection_tool_puts_the_caret_there() {
    use vectorcraft_tools::text::{Port, port_centre};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let params = json!({"x": 100, "y": 100, "text": "HHHHHHHH", "size": 48, "area": {"width": 300, "height": 100}});
    let id = app.session.execute("text.create", &params).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let NodeKind::Text(t) = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("not text") };
    let at = xf.to_screen(port_centre(t, Port::In, 1.0 / app.view_info().zoom).unwrap());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text() && !app.session.tool_busy());
    let o = app.session.tool_options();
    // The in port is at the start of the first line.
    assert_eq!((&o["editing"], &o["caret"]), (&json!(id), &json!(0)));
}

/// Double-clicking type set in a family that isn't available asks before the Type tool edits it:
/// Cancel leaves the document, its undo history and the selection as they were, with nothing
/// edited; OK puts the caret where the type was clicked, and typing edits the type, which keeps
/// the family it names.
#[test]
fn double_clicking_type_in_a_missing_font_asks_before_editing() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let params = json!({"x": 100, "y": 150, "text": "Hello world", "size": 24, "font": "Missing Test Family 7258"});
    let id = app.session.execute("text.create", &params).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let node = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    // Answers the open question as OK or Cancel would, and runs what the answer does.
    let answer = |app: &mut VectorcraftApp, ok: bool| {
        use crate::dialogs::confirm::MissingFontQuestion;
        let host = app.dialogs().unwrap();
        assert!(
            host.with(|h| if ok { h.confirm::<MissingFontQuestion>(&ctx) } else { h.cancel::<MissingFontQuestion>(&ctx) }),
            "the question is open"
        );
        crate::dialogs::host::pump(app, &ctx);
    };
    let b = node(&app).geometric_bounds().unwrap();
    // A quarter of the way in, away from the middle of the text.
    let at = xf.to_screen(Point::new(b.x0 + b.width() * 0.25, b.center().y));
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let double_click = |app: &mut VectorcraftApp, time: f64| {
        timed(app, time, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
        // The framework holds a frame's second press for the next frame; the double-click it completes asks two
        // frames after that.
        timed(app, time + 0.05, vec![]);
        timed(app, time + 0.1, vec![]);
        timed(app, time + 0.15, vec![]);
    };
    let asking = |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| h.is_open::<crate::dialogs::confirm::MissingFontQuestion>());
    double_click(&mut app, 1.0);
    assert!(asking(&app), "the question about the missing font");
    assert_eq!(app.session.tool_options()["editing"], json!(null));
    // Cancel: nothing is edited, and the document, its undo history and the selection stay.
    let (before, undo, selected) =
        (node(&app), app.session.doc().unwrap().history.undo.len(), app.session.active().unwrap().selection.objects.clone());
    let cancelled_token = app.missing_font_edit_token.expect("the question's edit token");
    answer(&mut app, false);
    // A delayed approval for the cancelled question can no longer start an edit.
    app.session.set_tool_option("missingFontEdit", &json!({"token": cancelled_token, "ok": true}));
    timed(&mut app, 1.5, vec![]);
    assert_eq!(app.session.tool_options()["editing"], json!(null));
    assert!(!app.session.tool_wants_text());
    assert_eq!(node(&app), before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(app.session.active().unwrap().selection.objects, selected);
    // A new double-click asks again; OK edits with the caret where the type was clicked.
    double_click(&mut app, 3.0);
    assert!(asking(&app), "asked again");
    let replaced_token = app.missing_font_edit_token;
    // A Type press sent through automation can replace the prompt before the user answers.
    let view = app.view_info();
    let point = Point::new(b.x0 + b.width() * 0.25, b.center().y);
    for kind in [PointerKind::Down, PointerKind::Up] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, point.x, point.y), view);
    }
    assert_ne!(app.missing_font_edit_token, replaced_token);
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(asking(&app), "the replacement question is open");
    answer(&mut app, true);
    timed(&mut app, 3.5, vec![]);
    assert!(!asking(&app));
    let o = app.session.tool_options();
    assert_eq!(o["editing"], json!(id));
    let caret = o["caret"].as_u64().unwrap();
    assert!((1..11).contains(&caret), "caret {caret}");
    // The caret is the one a click at that point puts in the type being edited.
    timed(&mut app, 5.0, vec![button(true), button(false)]);
    timed(&mut app, 5.1, vec![]);
    assert_eq!(app.session.tool_options()["caret"], json!(caret), "the caret where the type was double-clicked");
    app.session.tool_text("X", app.view_info()).unwrap();
    let NodeKind::Text(t) = &node(&app).kind else { panic!("not text") };
    assert_eq!(t.plain_text().find('X'), Some(caret as usize), "{}", t.plain_text());
    assert!(t.runs.iter().all(|r| r.style.font_family == "Missing Test Family 7258"));
}

/// A Type tool press that reaches type in a missing font while another dialog is open (as one sent
/// with `ui.pointer` does) leaves that dialog open and starts no edit.
#[test]
fn a_press_on_type_in_a_missing_font_keeps_an_open_dialog() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let params = json!({"x": 100, "y": 150, "text": "Hello world", "size": 24, "font": "Missing Test Family 8408"});
    let id = app.session.execute("text.create", &params).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("type");
    let ctx = crate::testing::ui_context();
    // A frame of the whole window opens the question the app queued.
    let window = |app: &mut VectorcraftApp| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))), ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw);
    };
    window(&mut app);
    let doc = app.session.active().unwrap().uid;
    crate::dialogs::confirm::ask_replace_files(&mut app, doc, &["/tmp/a.svg".to_string()], &[], "file.export", json!({}));
    window(&mut app);
    let replacing = |app: &VectorcraftApp| crate::dialogs::confirm::open_replace_files(app).is_some();
    assert!(replacing(&app), "the question about replacing files is open");
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let view = app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, b.center().x, b.center().y), view);
    }
    assert!(replacing(&app), "that question stays");
    assert!(!app.dialogs().unwrap().with(|h| h.is_open::<crate::dialogs::confirm::MissingFontQuestion>()), "no question about the font");
    assert!(app.dialogs().unwrap().with(|h| h.cancel::<crate::dialogs::confirm::ReplaceFilesPrompt>(&ctx)));
    window(&mut app);
    let r = app.session.tool_poll(view, false);
    crate::canvas::apply_requests(&mut app, r);
    assert!(!replacing(&app));
    assert_eq!(app.session.tool_options()["editing"], json!(null));
}

/// A Type tool press on type in a missing font while a panel shows in its icon column's flyout asks before editing:
/// the flyout is not a dialog, and the question opens over it.
#[test]
fn a_press_on_type_in_a_missing_font_asks_while_a_panel_shows_in_its_flyout() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let params = json!({"x": 100, "y": 150, "text": "Hello world", "size": 24, "font": "Missing Test Family 11311"});
    let id = app.session.execute("text.create", &params).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("type");
    let (mut app, mut frame) = crate::opening::tests::panel_in_flyout(app);
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let view = app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, b.center().x, b.center().y), view);
    }
    frame(&mut app);
    frame(&mut app);
    assert!(app.dialogs().unwrap().with(|h| h.is_open::<crate::dialogs::confirm::MissingFontQuestion>()), "the question about the font");
    assert_eq!(app.session.tool_options()["editing"], json!(null), "nothing is edited before the answer");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}

/// Double-clicks still reach the text inside an isolated group when the task bar disappears.
/// Escape then ends editing before a second Escape leaves isolation.
#[test]
fn escape_while_editing_in_isolation_returns_to_selection_tool_and_keeps_isolation_until_second_escape() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let tid = app.session.execute("text.create", &json!({"x": 100, "y": 150, "text": "Nested hello", "size": 24})).unwrap()["id"].as_u64().unwrap();
    // Group the text inside a group.
    app.session.execute("select.all", &json!({})).unwrap();
    app.session.execute("object.group", &json!({})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
            show(app, ui);
            crate::shortcuts::escape(app, ui.ctx());
        });
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(tid)).unwrap().geometric_bounds().unwrap();
    let at = xf.to_screen(b.center());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };

    // 1st double-click on group enters isolation mode.
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    // The framework holds a frame's second press for the next frame; the double-click it completes isolates the group
    // two frames after that.
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    assert!(app.session.active().unwrap().isolation.is_some(), "should be in isolation mode");
    assert_eq!(app.session.tool_id(), "selection");

    // 2nd double-click on the text inside the isolated group enters text editing.
    timed(&mut app, 2.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    timed(&mut app, 2.05, vec![]);
    timed(&mut app, 2.1, vec![]);
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text());
    assert!(app.session.active().unwrap().isolation.is_some(), "isolation mode still active while editing text");

    // 1st Escape exits text edit mode, returns to Selection tool, but keeps isolation mode.
    timed(&mut app, 3.0, vec![esc(true), esc(false)]);
    timed(&mut app, 3.1, vec![]);
    assert_eq!(app.session.tool_id(), "selection");
    assert!(!app.session.tool_wants_text());
    assert!(app.session.active().unwrap().isolation.is_some(), "1st Escape must NOT end isolation mode");

    // 2nd Escape exits isolation mode.
    timed(&mut app, 4.0, vec![esc(true), esc(false)]);
    timed(&mut app, 4.1, vec![]);
    assert_eq!(app.session.tool_id(), "selection");
    assert!(app.session.active().unwrap().isolation.is_none(), "2nd Escape must exit isolation mode");
}

/// One Escape leaves isolation mode from a sublayer two levels down, where Exit Isolation Mode goes
/// up one layer at a time.
#[test]
fn escape_leaves_an_isolated_sublayer_in_one_step() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let top = app.session.active().unwrap().doc.layers[0].id;
    let mid = app.session.execute("layer.newSublayer", &json!({"parent": top.0})).unwrap()["id"].as_u64().unwrap();
    let deep = app.session.execute("layer.newSublayer", &json!({"parent": mid})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("layer.setCurrent", &json!({"id": deep})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    app.session.execute("object.isolate", &json!({"id": deep})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
            show(app, ui);
            crate::shortcuts::escape(app, ui.ctx());
        });
        out.textures_delta.clear();
    };
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    timed(&mut app, 0.0, vec![]);
    assert_eq!(app.session.active().unwrap().isolation, Some(vectorcraft_doc::NodeId(deep)));
    timed(&mut app, 1.0, vec![esc(true), esc(false)]);
    timed(&mut app, 1.1, vec![]);
    assert_eq!(app.session.active().unwrap().isolation, None, "one Escape leaves every level");
}

/// The art the canvas hands the panels while a move is carried off it.
fn carried(ctx: &egui::Context) -> Option<Vec<vectorcraft_doc::NodeId>> {
    match craft::ui::runtime::drag::active::<crate::panel_drag::PanelDrag>(ctx).as_deref() {
        Some(crate::panel_drag::PanelDrag::Art { ids, .. }) => Some(ids.clone()),
        _ => None,
    }
}

/// A move with the Selection tool, or one the Direct or Group Selection tool makes of art it moves whole (#4233),
/// waits where it left the canvas while the panels get the art; released over a panel, the move goes back and
/// nothing is recorded.
#[test]
fn art_moved_off_the_canvas_waits_and_drops_on_the_panel() {
    for tool in ["selection", "directSelection", "groupSelection"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        let id = vectorcraft_doc::NodeId(id);
        app.session.execute("select.none", &json!({})).unwrap();
        app.select_tool(tool);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let start = view.to_screen(Point::new(100.0, 100.0));
        let left = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
        let off = pos2(view.rect.right() + 50.0, view.rect.center().y);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
        assert_eq!(app.session.active().unwrap().selection.whole(), [id], "{tool}: selected whole");
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(40.0, 0.0))]);
        assert!(app.session.active().unwrap().interaction.is_some(), "{tool}: the move is live");
        let moved = left(&app);
        assert!(moved > 50.0, "{tool}: the art moved with the pointer");
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(off)]);
        frame(&mut app, &ctx, vec![]);
        assert!(app.session.active().unwrap().interaction.is_some(), "{tool}: the move waits, not cancels");
        assert_eq!(left(&app), moved, "{tool}: the art stays where it last moved");
        assert_eq!(carried(&ctx), Some(vec![id]), "{tool}");
        frame(&mut app, &ctx, vec![button(off, false)]);
        frame(&mut app, &ctx, vec![]);
        let st = app.session.active().unwrap();
        assert!(st.interaction.is_none(), "{tool}");
        assert_eq!(*st.doc, *before, "{tool}: the move goes back");
        assert_eq!(st.history.undo.len(), undo, "{tool}: nothing recorded");
    }
}

/// Art Alt-dragged off the canvas (a copy while it moves there) reaches the panels as the art the
/// drag started with, which is what stays when the release over a panel takes the copy back.
#[test]
fn art_alt_dragged_off_the_canvas_reaches_the_panels_as_the_original() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let button = |pos: Pos2, pressed: bool| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::ALT };
    let start = view.to_screen(Point::new(100.0, 100.0));
    let off = pos2(view.rect.right() + 50.0, view.rect.center().y);
    frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::ALT), Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(start + vec2(40.0, 0.0))]);
    let st = app.session.active().unwrap();
    assert_eq!(st.interaction.as_ref().map(|i| i.label.as_str()), Some("Copy"));
    assert!(!st.selection.objects.contains(&id), "the copy is selected while it moves");
    frame(&mut app, &ctx, vec![Event::PointerMoved(off)]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(carried(&ctx), Some(vec![id]), "the panels get the original");
    frame(&mut app, &ctx, vec![button(off, false)]);
    frame(&mut app, &ctx, vec![]);
    let st = app.session.active().unwrap();
    assert!(st.interaction.is_none());
    assert_eq!(*st.doc, *before, "the copy goes, the original stays");
    assert!(st.doc.node(id).is_some());
}

/// #2826: a move taken off the canvas waits where it left it, and goes on with the pointer when it
/// comes back: it isn't dropped or put back.
#[test]
fn art_moved_off_the_canvas_resumes_when_the_pointer_returns() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let start = view.to_screen(Point::new(100.0, 100.0));
    let off = pos2(view.rect.right() + 50.0, view.rect.center().y);
    let left = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(40.0, 0.0))]);
    let at_40 = left(&app);
    assert!(at_40 > 50.0, "the move is live");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(off)]);
    assert!(app.session.active().unwrap().interaction.is_some(), "the move waits, not cancels");
    assert_eq!(left(&app), at_40, "the art stays where it last moved");
    // Back on the canvas it goes on with the pointer, further right.
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(60.0, 0.0))]);
    assert!(app.session.active().unwrap().interaction.is_some(), "the move is live again");
    let at_60 = left(&app);
    assert!(at_60 > at_40, "the move resumes with the pointer: {at_40} → {at_60}");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(70.0, 0.0))]);
    frame(&mut app, &ctx, vec![button(start + vec2(70.0, 0.0), false)]);
    assert!(left(&app) > at_60, "released where the pointer was");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "one move, one undo step");
}

#[test]
fn cmd_released_while_carrying_art_suspends_snapping_when_pressed_again() {
    use egui::{Event, Modifiers};

    for outside_frames in [
        vec![],
        vec![vec![Event::ModifiersChanged(Modifiers::NONE)], vec![Event::ModifiersChanged(Modifiers::COMMAND)]],
        vec![vec![Event::ModifiersChanged(Modifiers::NONE), Event::ModifiersChanged(Modifiers::COMMAND)]],
    ] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let guide_x = 173.4;
        app.run("guide.add", json!({"pos": guide_x, "vertical": true})).unwrap();
        app.select_tool("directSelection");
        app.ui.task_bar = false;
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);

        let view = app.canvas_view().unwrap();
        let from = view.to_screen(Point::new(150.0, 150.0));
        let near_guide = view.to_screen(Point::new(172.0, 150.0));
        let outside = pos2(view.rect.right() + 50.0, view.rect.center().y);
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::COMMAND };
        let left = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;

        frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerMoved(from), button(from, true)]);
        assert_eq!(app.session.tool_id(), "selection", "Cmd/Ctrl lends Selection");
        frame(&mut app, &ctx, vec![Event::PointerMoved(near_guide)]);
        let snapped = left(&app);
        assert!((snapped + 50.0 - guide_x).abs() < 0.001, "the drag starts with snapping");
        frame(&mut app, &ctx, vec![Event::PointerMoved(outside)]);
        assert_eq!(carried(&ctx), Some(vec![vectorcraft_doc::NodeId(id)]));

        let release_cmd = !outside_frames.is_empty();
        for events in outside_frames {
            frame(&mut app, &ctx, events);
        }
        assert_eq!(left(&app), snapped, "modifier changes while carrying preserve the preview");

        frame(&mut app, &ctx, vec![Event::PointerMoved(near_guide)]);
        let returned = left(&app);
        if release_cmd {
            assert!(returned < snapped - 1.0, "Cmd/Ctrl pressed again suspends snapping: {returned}");
        } else {
            assert_eq!(returned, snapped, "continuously held Cmd/Ctrl keeps snapping");
        }
        frame(&mut app, &ctx, vec![button(near_guide, false)]);
    }
}

// One frame of the canvas as the app runs it, with Escape taken last in the pass; the commands the
/// frame's keys fired then run, as the next frame's input takes them first.
fn typing_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    typing_frame_at(app, ctx, None, events)
}

/// [`typing_frame`] at `time` seconds, or one frame after the last one.
fn typing_frame_at(app: &mut VectorcraftApp, ctx: &egui::Context, time: Option<f64>, events: Vec<egui::Event>) -> egui::FullOutput {
    app.ui_ctx = Some(ctx.clone());
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time, events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        show(app, ui);
        crate::shortcuts::escape(app, ui.ctx());
    });
    out.textures_delta.clear();
    craft::ui::shell::embed::before_input(ctx, |output| app.frame_input(output));
    out
}

/// A point on the canvas of `rect` just under the Contextual Task Bar of the frame `out`, or `rect`'s centre with no bar.
fn under_task_bar(out: &egui::FullOutput, rect: egui::Rect) -> Pos2 {
    let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
    let bar = nodes.iter().find(|(_, n)| n.label() == Some(BAR)).and_then(|(_, n)| n.bounds());
    bar.map_or(rect.center(), |b| pos2(rect.center().x - 100.0, b.y1 as f32 + 20.0))
}

fn preedit(t: &str, chars: usize) -> egui::Event {
    egui::Event::Ime(egui::ImeEvent::Preedit { text: t.into(), active_range_chars: Some(chars..chars) })
}

fn plain(app: &VectorcraftApp, id: u64) -> String {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

/// While the Type tool edits text, keys typed at a caret, Backspace and caret moves inside text of one style leave the
/// menus as they are: what the rows read from the text stays the same. A caret move into text of another style, a
/// selected range and a press that moves the caret there build the menus' states again, and the rows show the new state.
#[test]
fn keys_in_edited_text_rebuild_the_menus_only_when_the_rows_read_a_change() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::CommandState;
    use egui::Event;
    // The menus' key holds the process's plug-in revision and font generation: another test's plug-in or font, or the
    // end of the installed-font scan, would build them again.
    if !crate::testing::in_own_process("canvas::tests::keys_in_edited_text_rebuild_the_menus_only_when_the_rows_read_a_change") {
        return;
    }
    vectorcraft_text::FontDb::global().family_list();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    // "bc" underlined, the caret after it: typed characters take the underline.
    app.session.set_tool_option("select", &json!({"start": 1, "end": 3}));
    app.run("ui.character.toggle", json!({"key": "underline"})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let underline = CommandRef::with_params("ui.character.toggle", json!({"key": "underline"}));
    let underlined = |app: &VectorcraftApp| app.menus.states.get(&underline).and_then(CommandState::is_checked);
    assert_eq!(underlined(&app), Some(true), "the caret takes the underline");
    let key = |key, pressed, modifiers| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    let tapped = |k| vec![vec![key(k, true, egui::Modifiers::NONE)], vec![key(k, false, egui::Modifiers::NONE)]];
    let rebuilds = |app: &mut VectorcraftApp, steps: Vec<Vec<Event>>| {
        let before = app.menus.rebuilds;
        for events in steps {
            typing_frame(app, &ctx, events);
        }
        app.menus.rebuilds - before
    };
    // A real key sends its press with the character, then its release.
    let typed: Vec<Vec<Event>> = (0..20)
        .flat_map(|_| {
            [vec![key(egui::Key::X, true, egui::Modifiers::NONE), Event::Text("x".into())], vec![key(egui::Key::X, false, egui::Modifiers::NONE)]]
        })
        .collect();
    assert_eq!(rebuilds(&mut app, typed), 0, "20 characters typed at a caret");
    let backspaces: Vec<Vec<Event>> = (0..10).flat_map(|_| tapped(egui::Key::Backspace)).collect();
    assert_eq!(rebuilds(&mut app, backspaces), 0, "10 Backspaces at a caret");
    assert_eq!(plain(&app, id), format!("abc{}", "x".repeat(10)));
    // The first caret move ends the typing session, an undo step of its own; the next ones move the caret alone.
    let undo = |app: &VectorcraftApp| app.session.active().map(|d| d.history.undo.len());
    let steps = undo(&app);
    assert_eq!(rebuilds(&mut app, tapped(egui::Key::ArrowLeft)), 1, "the typing session ends");
    assert_eq!(undo(&app), steps.map(|n| n + 1), "the typing is one undo step");
    let lefts: Vec<Vec<Event>> = (0..5).flat_map(|_| tapped(egui::Key::ArrowLeft)).collect();
    assert_eq!(rebuilds(&mut app, lefts), 0, "5 caret moves inside underlined text");
    assert_eq!(app.session.tool_options()["caret"], json!(7));
    assert_eq!(underlined(&app), Some(true));
    // Home moves the caret before "a", which has no underline.
    assert_eq!(rebuilds(&mut app, tapped(egui::Key::Home)), 1, "a caret move into text of another style");
    assert_eq!(underlined(&app), Some(false), "the row follows the caret's style");
    // A click at the caret leaves what the rows read as it is.
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let revision = app.session.active().map(|d| d.revision);
    assert_eq!(rebuilds(&mut app, vec![vec![Event::PointerMoved(at), button(true)], vec![button(false)]]), 0, "a click at the caret");
    assert_eq!(app.session.active().map(|d| d.revision), revision, "the click changes no revision");
    // Shift+Right selects "a": the range comes, and each Shift+Right that grows it reads the new range.
    let shift_right =
        vec![vec![key(egui::Key::ArrowRight, true, egui::Modifiers::SHIFT)], vec![key(egui::Key::ArrowRight, false, egui::Modifiers::SHIFT)]];
    assert_eq!(rebuilds(&mut app, shift_right.clone()), 1, "a selected range");
    assert_eq!(rebuilds(&mut app, shift_right), 1, "a grown range");
    assert_eq!(app.session.tool_options()["end"], json!(2));
    // A press inside the underlined text moves the caret there before the release comes.
    let inside = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let press = |pressed| Event::PointerButton { pos: inside, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    assert_eq!(rebuilds(&mut app, vec![vec![Event::PointerMoved(inside), press(true)]]), 1, "a press in underlined text");
    rebuilds(&mut app, vec![vec![press(false)]]);
    assert_eq!(underlined(&app), Some(true));
    assert!(app.session.tool_wants_text(), "editing goes on");
}

/// With Show East Asian Options on, the Glyphs panel menu's glyph form rows read all the text of the edited object at a
/// caret: a Delete that leaves the caret's style as it was but changes the forms the text has builds the menus again.
#[test]
fn a_delete_that_changes_the_glyph_forms_of_edited_text_rebuilds_the_menus() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::CommandState;
    use egui::Event;
    // The end of the installed-font scan would build the menus again without the Delete.
    vectorcraft_text::FontDb::global().family_list();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.session.prefs.show_east_asian_options = true;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    // "a" in Traditional Forms, the caret after it: "bc" keep the default forms.
    app.session.set_tool_option("select", &json!({"start": 0, "end": 1}));
    app.run("ui.glyphs.glyphForm", json!({"form": "traditional"})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let traditional = CommandRef::with_params("ui.glyphs.glyphForm", json!({"form": "traditional"}));
    let checked = |app: &VectorcraftApp| app.menus.states.get(&traditional).and_then(CommandState::is_checked);
    assert_eq!(checked(&app), Some(false), "not all of the text is in Traditional Forms");
    let delete = |pressed| Event::Key { key: egui::Key::Delete, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let before = app.menus.rebuilds;
    for _ in 0..2 {
        typing_frame(&mut app, &ctx, vec![delete(true)]);
        typing_frame(&mut app, &ctx, vec![delete(false)]);
    }
    assert_eq!(plain(&app, id), "a");
    assert!(app.menus.rebuilds > before, "the forms of the text changed");
    assert_eq!(checked(&app), Some(true), "all of the text is in Traditional Forms");
}

/// At a caret, the Character panel menu's Superscript row checks all the text of the edited object: a Delete that
/// leaves the caret's style as it was but takes away the last character in another position builds the menus again.
#[test]
fn a_delete_that_changes_the_styles_of_edited_text_rebuilds_the_menus() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::CommandState;
    use egui::Event;
    // The end of the installed-font scan would build the menus again without the Delete.
    vectorcraft_text::FontDb::global().family_list();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    // "a" in superscript, the caret after it: "bc" keep the normal position.
    app.session.set_tool_option("select", &json!({"start": 0, "end": 1}));
    app.run("type.superscript", json!({})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let superscript = CommandRef::with_params("type.superscript", serde_json::Value::Null);
    let checked = |app: &VectorcraftApp| app.menus.states.get(&superscript).and_then(CommandState::is_checked);
    assert_eq!(checked(&app), Some(false), "not all of the text is superscript");
    let delete = |pressed| Event::Key { key: egui::Key::Delete, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let before = app.menus.rebuilds;
    for _ in 0..2 {
        typing_frame(&mut app, &ctx, vec![delete(true)]);
        typing_frame(&mut app, &ctx, vec![delete(false)]);
    }
    assert_eq!(plain(&app, id), "a");
    assert!(app.menus.rebuilds > before, "the styles of the text changed");
    assert_eq!(checked(&app), Some(true), "all of the text is superscript");
}

/// The first Backspace in the edited text of a saved document gives it unsaved changes: File › Save turns on at that
/// key, though the caret's style and the menus' revision stay as they were.
#[test]
fn a_key_that_leaves_unsaved_changes_in_edited_text_turns_save_on() {
    use craft::keymap::CommandRef;
    use egui::Event;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    let st = app.session.active_mut().unwrap();
    st.path = Some("saved.vectorcraft".into());
    st.mark_saved();
    // A caret move ends the typing session; the document is saved as it stands.
    let key = |key, pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    typing_frame(&mut app, &ctx, vec![key(egui::Key::End, true)]);
    typing_frame(&mut app, &ctx, vec![key(egui::Key::End, false)]);
    app.session.active_mut().unwrap().mark_saved();
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let save = CommandRef::new("file.save");
    let enabled = |app: &VectorcraftApp| app.menus.states.get(&save).map(|s| s.is_enabled());
    assert_eq!(enabled(&app), Some(false), "a saved document");
    typing_frame(&mut app, &ctx, vec![key(egui::Key::Backspace, true)]);
    typing_frame(&mut app, &ctx, vec![key(egui::Key::Backspace, false)]);
    assert_eq!(plain(&app, id), "ab");
    assert!(app.session.active().is_some_and(|d| d.is_dirty()), "the deleted character is an unsaved change");
    assert_eq!(enabled(&app), Some(true), "Save turns on");
}

/// Starts editing new point type with the Type tool; returns its id.
fn start_typing(app: &mut VectorcraftApp, ctx: &egui::Context) -> u64 {
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    typing_frame(app, ctx, vec![]);
    app.select_tool("type");
    let xf = app.canvas_view().unwrap();
    let at = xf.to_screen(Point::new(100.0, 100.0));
    let click =
        |p: Pos2, pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    typing_frame(app, ctx, vec![egui::Event::PointerMoved(at), click(at, true)]);
    typing_frame(app, ctx, vec![click(at, false)]);
    assert!(app.session.tool_wants_text());
    app.session.active().unwrap().selection.objects[0].0
}

/// Selected text is tinted. With Preferences › Type › Invert Colors Under Selected Text on, a window that can invert
/// colors inverts them under the text and outlines the selection before painting the scroll bars.
/// Every halo segment paints before the thin outline segments. Other windows keep the tint.
/// A caret inverts nothing.
#[test]
fn selected_text_is_inverted_with_the_preference_on_where_the_window_can() {
    const TINT: Color32 = Color32::from_rgba_unmultiplied_const(60, 120, 255, 90);
    const INVERTED: Color32 = Color32::from_rgb(1, 254, 3);
    let painted = |out: &egui::FullOutput| crate::tests_labels::flat_painted_shapes(&out.shapes);
    let position = |shapes: &[Shape], color: Color32| {
        shapes.iter().position(|shape| match shape {
            Shape::Mesh(mesh) => mesh.vertices.iter().any(|v| v.color == color),
            Shape::Rect(rect) => rect.fill == color,
            _ => false,
        })
    };
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.ui.screen_mode = 0;
    let ctx = crate::testing::ui_context();
    let mut outline_colors = None;
    ctx.run_ui(Default::default(), |ui| {
        let env = craft::ui::runtime::env::Env::of(ui);
        let overlay = &env.tokens.tokens().color.overlay;
        outline_colors = Some([overlay.halo, overlay.marquee].map(craft::ui::style::rgba_color));
    })
    .textures_delta
    .clear();
    let [halo_color, line_color] = outline_colors.unwrap();
    start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("abc".into())]);
    // Stands in for the GPU's drawing: the triangles' bounds in a color nothing else has.
    let invert: InvertTriangles = std::sync::Arc::new(|rect, triangles| {
        let bounds = egui::Rect::from_points(triangles.as_flattened());
        assert!(!triangles.is_empty() && rect.intersects(bounds));
        Shape::rect_filled(bounds, 0.0, INVERTED)
    });
    for (preference, can_invert) in [(false, false), (false, true), (true, false), (true, true)] {
        app.session.execute("prefs.set", &json!({"key": "invertTextSelection", "value": preference})).unwrap();
        app.services.invert_triangles = can_invert.then(|| invert.clone());
        app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
        let shapes = painted(&typing_frame(&mut app, &ctx, vec![]));
        let inverted = preference && can_invert;
        let inversion = position(&shapes, INVERTED);
        assert_eq!(
            (position(&shapes, TINT).is_some(), inversion.is_some()),
            (!inverted, inverted),
            "preference {preference}, can invert {can_invert}"
        );
        if let Some(inversion) = inversion {
            let canvas = app.canvas_view().unwrap().rect;
            // The vertical track is a narrow rectangle that runs along the right edge of the canvas.
            let scrollbar = shapes.iter().position(|shape| {
                let Shape::Rect(track) = shape else { return false };
                let track = track.rect;
                canvas.contains_rect(track)
                    && track.height() > canvas.height() / 2.0
                    && track.width() < track.height()
                    && canvas.right() - track.right() < track.width()
            });
            let scrollbar = scrollbar.expect("the canvas paints its vertical scroll bar");
            assert!(inversion < scrollbar, "inversion paints below the scroll bar");

            let near = shapes[inversion].visual_bounding_rect().expand(1.0);
            let strokes: Vec<_> = shapes[inversion + 1..scrollbar]
                .iter()
                .filter_map(|shape| {
                    let Shape::Path(path) = shape else { return None };
                    (path.points.len() == 2 && path.points.iter().all(|&point| near.contains(point))).then_some(path)
                })
                .collect();
            let (halos, lines) = strokes.split_at(strokes.len() / 2);
            assert!(halos.len() > 1, "the outline spans multiple segments");
            assert_eq!(halos.len(), lines.len(), "each segment has two strokes");
            for (halo, line) in halos.iter().zip(lines) {
                assert_eq!(halo.stroke.color, egui::epaint::ColorMode::Solid(halo_color));
                assert_eq!(line.stroke.color, egui::epaint::ColorMode::Solid(line_color));
                assert_eq!(halo.points, line.points, "both strokes follow the same segment");
                assert!(halo.stroke.width > line.stroke.width, "the halo extends beyond the light stroke");
            }
        }
        app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
        let shapes = painted(&typing_frame(&mut app, &ctx, vec![]));
        assert!(position(&shapes, TINT).is_none() && position(&shapes, INVERTED).is_none(), "a caret");
        assert_eq!(app.session.can_invert_text_selection, can_invert, "automation hears whether the window can");
    }
}

/// With every pass taking 0.3 s, T tapped once chooses the Type tool for good: its release reaches the app in
/// the pass after its press. A click on the canvas then starts point type and the keys type into it, also when
/// T's release and the click's press come in one pass.
#[test]
fn a_tapped_type_tool_key_keeps_the_type_tool_when_each_pass_is_slow() {
    use egui::Event;
    for release_with_press in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 640, "height": 480})).unwrap();
        let ctx = crate::testing::ui_context();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
            time += 0.3;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            crate::testing::app_frame(app, &ctx, raw)
        };
        frame(&mut app, vec![]);
        let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 200.0));
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let [down, up] = tap(egui::Key::T);
        frame(&mut app, vec![Event::PointerMoved(at), down, Event::Text("t".into())]);
        if release_with_press {
            frame(&mut app, vec![up, button(true)]);
        } else {
            frame(&mut app, vec![up]);
            frame(&mut app, vec![button(true)]);
        }
        frame(&mut app, vec![button(false)]);
        frame(&mut app, vec![]);
        assert_eq!(app.session.tool_id(), "type", "release with the press: {release_with_press}");
        let id = app.session.tool_options()["editing"].as_u64().expect("the click starts point type");
        frame(&mut app, vec![Event::Text("X".into())]);
        assert_eq!(plain(&app, id), "X", "release with the press: {release_with_press}");
    }
}

#[test]
fn the_canvas_type_editor_uses_the_interface_language() {
    use crate::i18n::LangExt as _;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let former = crate::i18n::current();
    start_typing(&mut app, &ctx);
    crate::i18n::set_current(crate::i18n::Lang::from_code("fr").unwrap());
    let out = typing_frame(&mut app, &ctx, vec![egui::Event::Text("Bonjour".into())]);
    crate::i18n::set_current(former);

    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    assert!(nodes.iter().any(|(_, node)| node.role() == egui::accesskit::Role::MultilineTextInput && node.label() == Some("Texte")));
}

/// Returns a key press and its release.
fn tap(key: egui::Key) -> [egui::Event; 2] {
    [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() })
}

/// Arrows, Home, End, Tab, Enter and clipboard events go to the Type tool in order with the text
/// of the same frame, and each Enter types a line break.
#[test]
fn the_type_tool_takes_text_and_editing_keys_in_the_order_they_came() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let text = |t: &str| egui::Event::Text(t.into());
    typing_frame(&mut app, &ctx, vec![text("ax")]);
    // ← moves the caret before the text that follows it goes in.
    typing_frame(&mut app, &ctx, [tap(egui::Key::ArrowLeft).to_vec(), vec![text("b")]].concat());
    assert_eq!(plain(&app, id), "abx");
    // Home and End move the caret before the text that follows each goes in.
    typing_frame(&mut app, &ctx, [tap(egui::Key::Home).to_vec(), vec![text("0")], tap(egui::Key::End).to_vec(), vec![text("9")]].concat());
    assert_eq!(plain(&app, id), "0abx9");
    // Tab and a paste go in between the texts around them.
    let paste = egui::Event::Paste("p".into());
    typing_frame(&mut app, &ctx, [vec![text("t")], tap(egui::Key::Tab).to_vec(), vec![text("u"), paste, text("q")]].concat());
    assert_eq!(plain(&app, id), "0abx9t\tupq");
    // Enter types its line break between the texts around it, once for each press.
    typing_frame(&mut app, &ctx, [vec![text("1")], tap(egui::Key::Enter).to_vec(), tap(egui::Key::Enter).to_vec(), vec![text("2")]].concat());
    assert_eq!(plain(&app, id), "0abx9t\tupq1\n\n2");
    // A key that comes before a composition starts in the same frame still moves the caret.
    typing_frame(&mut app, &ctx, [tap(egui::Key::Home).to_vec(), vec![preedit("k", 1)]].concat());
    typing_frame(&mut app, &ctx, vec![preedit("", 0), egui::Event::Ime(egui::ImeEvent::Commit("k".into()))]);
    assert_eq!(plain(&app, id), "0abx9t\tupq1\n\nk2");
}

/// The caret of edited type blinks on the canvas, and a forward Delete, which leaves the caret where it is, shows it at
/// once.
#[test]
fn a_forward_delete_starts_the_text_carets_blink_over() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, tap(egui::Key::Home).to_vec());
    let caret = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session
            .overlays(view)
            .into_iter()
            .find_map(|o| match o {
                Overlay::TextCaret { a, b, at, .. } => Some((a, b, at)),
                _ => None,
            })
            .expect("the Type tool has a caret")
    };
    // Whether the frame `after` seconds after the last one paints the caret.
    let caret_painted = |app: &mut VectorcraftApp, after: f64, events: Vec<egui::Event>| {
        let time = ctx.input(|i| i.time) + after;
        let out = typing_frame_at(app, &ctx, Some(time), events);
        let xf = app.canvas_view().unwrap();
        let (a, b, _) = caret(app);
        let (a, b) = (xf.to_screen(a), xf.to_screen(b));
        let along = |points: &[Pos2]| matches!(points, [p, q] if p.distance(a) < 1.5 && q.distance(b) < 1.5);
        flat_shapes(out.shapes).iter().any(|shape| match shape {
            Shape::LineSegment { points, .. } => along(points),
            Shape::Path(path) => along(&path.points),
            _ => false,
        })
    };
    assert!(caret_painted(&mut app, 0.01, vec![]), "on after a move");
    assert!((0..100).any(|_| !caret_painted(&mut app, 0.05, vec![])), "it turns off");
    let before = caret(&mut app);
    caret_painted(&mut app, 0.01, tap(egui::Key::Delete).to_vec());
    assert_eq!(plain(&app, id), "bc");
    assert_eq!(caret(&mut app), before, "Delete leaves the caret endpoints and text offset unchanged");
    assert!(caret_painted(&mut app, 0.01, vec![]), "on after the Delete");
}

/// A caret rotated onto its side still hosts a focused editor rather than leaving keys to the canvas.
#[test]
fn rotated_point_and_area_text_keep_the_editor_keys() {
    // Vertical type turns every glyph a quarter turn, so its caret is horizontal at 0°.
    for (area, vertical, angle) in [(false, false, 0.0_f64), (false, false, 90.0), (true, false, -90.0), (true, false, 89.0), (false, true, 0.0)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 640, "height": 480})).unwrap();
        let y = if area { 195.0 } else { 248.0 };
        let mut params = json!({"x": 210, "y": y, "text": "Seed word", "size": 36, "vertical": vertical});
        if area {
            params["area"] = json!({"width": 210, "height": 120});
        }
        let made = app.session.execute("text.create", &params).unwrap();
        let id = made["id"].as_u64().unwrap();
        app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
        let origin = Point::new(255.0, 232.0);
        if angle != 0.0 {
            app.session.execute("object.rotate", &json!({"angle": angle, "origin": [origin.x, origin.y]})).unwrap();
        }
        app.select_tool("type");
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
            time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            crate::testing::app_frame(app, &ctx, raw)
        };
        frame(&mut app, vec![]);
        let local = if vertical {
            let b = &made["bounds"];
            let at = |k: &str| b[k].as_f64().unwrap();
            Point::new(at("x") + at("width") / 2.0, at("y") + at("height") / 2.0)
        } else {
            Point::new(226.0, if area { 219.0 } else { 237.0 })
        };
        let at = app.canvas_view().unwrap().to_screen(origin + (Affine::rotate(-angle.to_radians()) * (local - origin).to_point()).to_vec2());
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(&mut app, vec![egui::Event::PointerMoved(at), press(true)]);
        frame(&mut app, vec![press(false)]);
        frame(&mut app, vec![]);
        let out = frame(&mut app, tap(egui::Key::End).to_vec());
        assert_eq!(app.session.tool_options()["editing"], json!(id), "{area} {vertical} {angle}");
        assert_eq!(app.session.tool_options()["caret"], json!(9), "End goes to the editor at {angle}");
        let tree = out.platform_output.accesskit_update.expect("the canvas accessibility tree");
        assert!(tree.nodes.iter().any(|(id, node)| *id == tree.focus && node.role() == egui::accesskit::Role::MultilineTextInput));

        frame(&mut app, vec![egui::Event::Text("X".into())]);
        assert_eq!(plain(&app, id), "Seed wordX");
        frame(&mut app, tap(egui::Key::Backspace).to_vec());
        assert_eq!(plain(&app, id), "Seed word");
        // In a vertical column the caret steps back a character with Up Arrow.
        frame(&mut app, tap(if vertical { egui::Key::ArrowUp } else { egui::Key::ArrowLeft }).to_vec());
        assert_eq!(app.session.tool_options()["caret"], json!(8));
        frame(&mut app, vec![egui::Event::Paste("!".into())]);
        assert_eq!(plain(&app, id), "Seed wor!d");
        let screen_mode = app.ui.screen_mode;
        frame(&mut app, tap(egui::Key::F).to_vec());
        assert_eq!(app.ui.screen_mode, screen_mode);
    }
}

/// Enter keeps each key event's modifiers while sharing a frame with typed text.
#[test]
fn shift_enter_types_a_soft_return_in_order_with_plain_enter() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let text = |t: &str| egui::Event::Text(t.into());
    let enter =
        |modifiers| [true, false].map(|pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers });
    typing_frame(
        &mut app,
        &ctx,
        [vec![text("a")], enter(egui::Modifiers::SHIFT).to_vec(), vec![text("b")], enter(egui::Modifiers::NONE).to_vec(), vec![text("c")]].concat(),
    );
    assert_eq!(plain(&app, id), "a\u{2028}b\nc");
}

/// Within one frame, Home between two texts, Tab inside a line, and Backspace after a paste each
/// act on the text as the events before them left it.
#[test]
fn home_tab_and_backspace_act_on_the_text_before_them_in_the_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let text = |t: &str| egui::Event::Text(t.into());
    typing_frame(&mut app, &ctx, vec![text("abc")]);
    typing_frame(&mut app, &ctx, [vec![text("d")], tap(egui::Key::Home).to_vec(), vec![text("0")]].concat());
    assert_eq!(plain(&app, id), "0abcd");
    typing_frame(&mut app, &ctx, [tap(egui::Key::ArrowRight).to_vec(), tap(egui::Key::Tab).to_vec(), vec![text("t")]].concat());
    assert_eq!(plain(&app, id), "0a\ttbcd");
    typing_frame(&mut app, &ctx, [tap(egui::Key::End).to_vec(), vec![egui::Event::Paste("pq".into())], tap(egui::Key::Backspace).to_vec()].concat());
    assert_eq!(plain(&app, id), "0a\ttbcdp");
}

/// Cmd/Ctrl+Enter bound to a command runs the command and types no line break, also when a plain
/// Enter comes in the same frame. Unbound, it ends editing and keeps the text.
#[test]
fn a_command_on_cmd_enter_runs_without_typing_a_line_break() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let cmd_enter = [true, false].map(|pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    app.run("shortcuts.set", json!({"id": "view.grid", "shortcut": "Cmd+Enter"})).unwrap();
    typing_frame(&mut app, &ctx, vec![]);
    let grid = app.ui.view.grid;
    typing_frame(&mut app, &ctx, cmd_enter.to_vec());
    let ran = (plain(&app, id), app.ui.view.grid, app.session.tool_wants_text());
    typing_frame(&mut app, &ctx, [tap(egui::Key::Enter).to_vec(), cmd_enter.to_vec()].concat());
    app.run("shortcuts.reset", json!({})).unwrap();
    typing_frame(&mut app, &ctx, vec![]);
    assert_eq!((ran.0.as_str(), ran.1, ran.2), ("a", !grid, true), "Cmd+Enter runs Show Grid only");
    assert_eq!((plain(&app, id).as_str(), app.ui.view.grid), ("a\n", grid), "Enter types a line break and Cmd+Enter runs Show Grid");
    assert!(app.session.tool_wants_text(), "a bound Cmd+Enter does not end editing");
    typing_frame(&mut app, &ctx, cmd_enter.to_vec());
    assert_eq!(plain(&app, id), "a\n", "nothing is bound to Cmd+Enter: no line break");
    assert!(!app.session.tool_wants_text(), "unbound, Cmd+Enter ends editing");
    assert_eq!(app.session.tool_id(), "selection");
}

/// Cmd+Enter (Ctrl+Enter on Windows and Linux) ends editing like Escape: a repeat of it, and text,
/// keys and a paste after it in the same frame, leave the type as it was. Enter, Shift+Enter and
/// Ctrl+Enter on macOS still type line breaks.
#[test]
fn cmd_enter_ends_text_editing_and_keeps_the_text() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let key = |pressed, repeat, modifiers| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat, modifiers };
    let mac_ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    typing_frame(&mut app, &ctx, vec![key(true, false, egui::Modifiers::NONE), key(false, false, egui::Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![key(true, false, egui::Modifiers::SHIFT), key(false, false, egui::Modifiers::SHIFT)]);
    // Off macOS Ctrl is the command key, so a Ctrl-only Enter is Cmd+Enter there.
    let mac = cfg!(target_os = "macos");
    if mac {
        typing_frame(&mut app, &ctx, vec![key(true, false, mac_ctrl), key(false, false, mac_ctrl)]);
    }
    let typed = if mac { "a\n\u{2028}\n" } else { "a\n\u{2028}" };
    assert_eq!(plain(&app, id), typed);
    assert!(app.session.tool_wants_text());
    let held = vec![
        key(true, false, egui::Modifiers::COMMAND),
        key(true, true, egui::Modifiers::COMMAND),
        egui::Event::Text("b".into()),
        egui::Event::Key { key: egui::Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
        egui::Event::Paste("c".into()),
        egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
    ];
    typing_frame(&mut app, &ctx, held);
    assert!(!app.session.tool_wants_text(), "editing ended");
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(plain(&app, id), typed, "the text is kept, and nothing after the chord changes it");
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id)], "the type stays selected");
    typing_frame(&mut app, &ctx, vec![key(true, true, egui::Modifiers::COMMAND)]);
    typing_frame(&mut app, &ctx, vec![key(false, false, egui::Modifiers::COMMAND)]);
    assert!(!app.any_dialog_open(), "the repeats of the chord open no dialog");
    assert_eq!(plain(&app, id), typed);
}

/// While the IME composes, Cmd+Enter is the IME's: it does not end editing, drop the marked text or
/// type a line break, in the frame that starts the composition or in a later one.
#[test]
fn cmd_enter_while_composing_keeps_the_composition_and_editing() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let cmd_enter = [true, false].map(|pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    typing_frame(&mut app, &ctx, [vec![preedit("か", 1)], cmd_enter.to_vec()].concat());
    assert!(app.session.tool_composing(), "the same frame keeps the composition");
    assert!(app.session.tool_wants_text(), "the same frame keeps editing");
    assert_eq!(plain(&app, id), "aか", "the same frame keeps the marked text and types no line break");
    typing_frame(&mut app, &ctx, cmd_enter.to_vec());
    assert!(app.session.tool_composing(), "a later frame keeps the composition");
    assert!(app.session.tool_wants_text(), "a later frame keeps editing");
    assert_eq!(plain(&app, id), "aか", "a later frame keeps the marked text and types no line break");
}

#[test]
fn compare_fonts_refuses_active_composition() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    typing_frame(&mut app, &ctx, vec![preedit("か", 1)]);
    assert!(app.session.tool_composing());
    let params = json!({"id": id, "fonts": [{"font": "Inter"}, {"font": "JetBrains Mono"}]});
    let error = app.run("type.compareFonts", params).unwrap_err();
    assert_eq!(error, "Finish typing the text before you compare fonts");
    assert!(app.session.tool_composing());
    assert_eq!(plain(&app, id), "aか");
    assert!(!font_comparison::active(&app));
}

/// #4711: Shift pressed and released while a corner handle is held still scales proportionally and
/// then freely again at once, without waiting for the pointer to move.
#[test]
fn a_modifier_changed_mid_scale_applies_with_the_pointer_held_still() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let with = |app: &mut VectorcraftApp, mut events: Vec<Event>, modifiers: Modifiers| {
        events.insert(0, Event::ModifiersChanged(modifiers));
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let height =
        |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().height();
    // The pointer's screen points are f32: the scaled height is within their precision of the exact one.
    let near = |h: f64, want: f64| (h - want).abs() < 1e-4;
    let corner = xf.to_screen(Point::new(200.0, 150.0));
    let to = xf.to_screen(Point::new(300.0, 150.0));
    with(&mut app, vec![Event::PointerMoved(corner)], Modifiers::NONE);
    with(&mut app, vec![button(corner, true)], Modifiers::NONE);
    with(&mut app, vec![Event::PointerMoved(to)], Modifiers::NONE);
    assert!(near(height(&app), 50.0), "a free scale keeps the height: {}", height(&app));
    with(&mut app, vec![], Modifiers::SHIFT);
    assert!(near(height(&app), 90.0), "Shift scales proportionally at once: {}", height(&app));
    with(&mut app, vec![], Modifiers::NONE);
    assert!(near(height(&app), 50.0), "releasing Shift frees it at once: {}", height(&app));
    with(&mut app, vec![button(to, false)], Modifiers::NONE);
    assert!(app.session.active().unwrap().interaction.is_none(), "committed");
}

#[test]
fn shift_changed_mid_repeater_spacing_drag_applies_with_the_pointer_held_still() {
    use egui::{Event, Modifiers};
    use vectorcraft_tools::repeater::RepeaterHandles;

    for live in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 75, "y": 60, "width": 200, "height": 160})).unwrap();
        app.run("shape.rectangle", json!({"x": 300, "y": 60, "width": 10, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({"extentW": 20, "extentH": 20, "spaceX": 40, "spaceY": 30})).unwrap();
        app.select_tool("selection");
        app.ui.task_bar = false;
        app.ui.view.rulers = false;
        app.ui.view.smart_guides = false;
        app.ui.view.snap_to_point = false;
        app.ui.view.snap_to_grid = false;
        app.ui.view.snap_to_pixel = false;
        app.ui.view.snap_to_glyph = false;
        app.session.prefs.real_time_drawing = live;
        let steps = app.session.active().unwrap().history.undo.len();
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let xf = app.canvas_view().unwrap();
        let view = app.view_info();
        let at = app.session.with_tool_context(view, |cx| RepeaterHandles::of(cx.doc, cx.selection).unwrap().spacing_at);
        let from = xf.to_screen(at);
        let to = xf.to_screen(at + craft_geom::Vec2::new(10.0, 0.0));
        let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
        let check = |app: &mut VectorcraftApp, expected: [f64; 2]| {
            let info = app.session.execute("object.repeater.info", &json!({})).unwrap();
            for (key, want) in ["spaceX", "spaceY"].into_iter().zip(expected) {
                let got = info["repeaters"][0][key].as_f64().unwrap();
                // Allow for the pointer's f32 precision and rounding to 0.01 pt.
                assert!((got - want).abs() < 0.02, "{key}: expected {want}, got {got} with Real-time Drawing {live}");
            }
        };
        let start = [40.0, 30.0];
        let across = [60.0, 30.0];
        let even = [60.0, 50.0];
        frame(&mut app, &ctx, vec![Event::PointerMoved(from)]);
        frame(&mut app, &ctx, vec![button(from, true, Modifiers::NONE)]);
        check(&mut app, start);
        frame(&mut app, &ctx, vec![Event::PointerMoved(to)]);
        check(&mut app, if live { across } else { start });
        frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::SHIFT)]);
        check(&mut app, if live { even } else { start });
        frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::NONE)]);
        check(&mut app, if live { across } else { start });
        let released = if live {
            Modifiers::NONE
        } else {
            frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::SHIFT)]);
            check(&mut app, start);
            Modifiers::SHIFT
        };
        frame(&mut app, &ctx, vec![button(to, false, released)]);
        check(&mut app, if live { across } else { even });
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
        app.run("edit.undo", json!({})).unwrap();
        check(&mut app, start);
    }
}

/// Backtick switches a moved Selection drag's live preview while the pointer stays still.
#[test]
fn backtick_changed_mid_selection_drag_applies_with_the_pointer_held_still() {
    use egui::Event;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Dots"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("selection");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let from = xf.to_screen(Point::new(125.0, 125.0));
    let to = xf.to_screen(Point::new(145.0, 125.0));
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let key = |pressed| Event::Key { key: egui::Key::Backtick, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    let node = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let pattern_x = |node: &vectorcraft_doc::Node| {
        let vectorcraft_color::Paint::Pattern { xf, .. } = node.appearance.fill_paint() else { panic!("pattern fill expected") };
        xf.as_coeffs()[4]
    };
    let before = node(&app);
    frame(&mut app, &ctx, vec![Event::PointerMoved(from), button(from, true)]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(to)]);
    let moved = node(&app);
    assert!((moved.geometric_bounds().unwrap().x0 - before.geometric_bounds().unwrap().x0 - 20.0).abs() < 0.001);
    frame(&mut app, &ctx, vec![key(true)]);
    let pattern_only = node(&app);
    assert_eq!(pattern_only.geometric_bounds(), before.geometric_bounds(), "Backtick restores geometry in the live preview");
    assert!((pattern_x(&pattern_only) - pattern_x(&before) - 20.0).abs() < 0.001, "Backtick moves the pattern in the live preview");
    frame(&mut app, &ctx, vec![key(false)]);
    let ordinary = node(&app);
    assert_eq!(ordinary.geometric_bounds(), moved.geometric_bounds(), "releasing Backtick restores the ordinary move in the live preview");
    assert!((pattern_x(&ordinary) - pattern_x(&before)).abs() < 0.001, "the ordinary move restores the pattern matrix");
    frame(&mut app, &ctx, vec![button(to, false)]);
}

/// Backtick pressed while a flare's rings' end point is placed places the rings anew, with the
/// pointer held still.
#[test]
fn backtick_places_a_flares_rings_anew_with_the_pointer_held_still() {
    use egui::Event;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("flare");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.ui.view.smart_guides = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let from = xf.to_screen(Point::new(100.0, 100.0));
    let to = xf.to_screen(Point::new(130.0, 100.0));
    let end = xf.to_screen(Point::new(180.0, 160.0));
    assert!(app.canvas_view().unwrap().rect.contains(end));
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let key = |pressed| Event::Key { key: egui::Key::Backtick, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    let rings = |app: &VectorcraftApp| {
        let st = app.session.doc().unwrap();
        let g = st.doc.node(st.selection.objects[0]).unwrap();
        let vectorcraft_doc::NodeKind::Group { children, .. } = &g.kind else { panic!("flare is a group") };
        children.iter().filter(|c| c.name.as_deref() == Some("Ring")).map(|c| c.geometric_bounds().unwrap()).collect::<Vec<_>>()
    };
    // Frames a sixtieth of a second apart while the pointer moves, and a second apart with it
    // still, so it counts as still once it stops.
    let mut time = 0.0;
    let mut step = |app: &mut VectorcraftApp, events: Vec<Event>| {
        time += if events.iter().any(|e| matches!(e, Event::PointerMoved(_))) { 1.0 / 60.0 } else { 1.0 };
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    step(&mut app, vec![Event::PointerMoved(from), button(from, true)]);
    step(&mut app, vec![Event::PointerMoved(to)]);
    step(&mut app, vec![button(to, false)]);
    step(&mut app, vec![Event::PointerMoved(end - vec2(5.0, 5.0))]);
    step(&mut app, vec![Event::PointerMoved(end)]);
    step(&mut app, vec![]);
    step(&mut app, vec![]);
    let before = rings(&app);
    assert_eq!(before.len(), 10);
    assert!(before.iter().all(|r| r.center().y > 90.0 && r.center().x > 90.0), "the rings run towards the pointer: {before:?}");
    step(&mut app, vec![key(true)]);
    let after = rings(&app);
    assert_eq!(after.len(), 10);
    assert_ne!(after, before, "~ places the rings anew");
    step(&mut app, vec![key(false)]);
    assert_eq!(rings(&app), after, "letting ~ go keeps the placement");
}

/// The events eframe's winit integration sends for a pen (Windows Ink) or a finger: a touch
/// with its pressure, and the mouse it stands in for (#491).
fn pen(phase: egui::TouchPhase, pos: Pos2, force: f32) -> Vec<egui::Event> {
    let touch = egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: Some(force) };
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    match phase {
        egui::TouchPhase::Start => vec![touch, egui::Event::PointerMoved(pos), button(true)],
        egui::TouchPhase::Move => vec![touch, egui::Event::PointerMoved(pos)],
        egui::TouchPhase::End | egui::TouchPhase::Cancel => vec![touch, button(false), egui::Event::PointerGone],
    }
}

/// An app with an 800 × 600 document whose host reads the pen itself, after its first frame, with the
/// pointer in the window. The app (`Services::pen`) and the runtime's pointer feed, which pairs each
/// reading with a move, share the pen as in the hosts, so its pressure reaches the tools.
fn pen_app() -> (VectorcraftApp, craft::ui::runtime::pen::PenSource, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let stylus = craft::ui::runtime::pen::PenSource::default();
    let spec = crate::stylus::share_pen(craft::ui::testing::install_spec(), &mut app.services, Some(stylus.clone()));
    let ctx = egui::Context::default();
    craft::ui::shell::embed::install(&ctx, spec, &crate::ui_fonts()).expect("the runtime installs");
    crate::testing::install(&ctx);
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(Pos2::new(400.0, 300.0))]);
    (app, stylus, ctx)
}

/// The pen's tip, with `pressure`.
fn tip(pressure: f32) -> Option<craft::behavior::PointerSample> {
    Some(craft::behavior::PointerSample::new(pressure))
}

/// The pen turned to its eraser end, with `pressure`.
fn eraser_end(pressure: f32) -> Option<craft::behavior::PointerSample> {
    let mut sample = craft::behavior::PointerSample::new(pressure);
    sample.eraser = true;
    Some(sample)
}

/// #764: turning the pen to its eraser end selects the Eraser, and turning it back to the tip
/// selects the tool before it, as the reference app's help describes ("Erase parts of a path
/// using a stylus pen"). Each turn acts once.
#[test]
fn the_eraser_end_selects_the_eraser_and_the_tip_brings_back_the_tool() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the tip hovers");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the eraser end hovers");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the tip brings back the tool before");
    assert_eq!(app.ui.group_tool.get(vectorcraft_tools::catalog::group_of("paintbrush").unwrap()).map(String::as_str), Some("paintbrush"));

    // A turn acts once: a tool that becomes active while the eraser end stays in stays, and
    // the tip doesn't replace a tool other than the Eraser.
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    app.session.select_tool("pencil", app.view_info()).unwrap();
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "pencil");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "pencil");
}

/// #764: the eraser end erases what it crosses, also when it comes in and presses in one
/// frame; the tool before it does not paint a stroke.
#[test]
fn the_eraser_end_erases() {
    let (mut app, stylus, ctx) = pen_app();
    app.session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 100, "height": 100})).unwrap();
    app.select_tool("paintbrush");
    let steps = app.session.journal.len();
    let xf = app.canvas_view().unwrap();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let [a, b, c] = [280.0, 350.0, 420.0].map(|x| xf.to_screen(Point::new(x, 250.0)));
    stylus.set(eraser_end(0.6));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a), button(a, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(b)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(c)]);
    frame(&mut app, &ctx, vec![button(c, false)]);
    let cmds: Vec<&str> = app.session.journal.since(steps).iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(cmds, ["path.eraseRegion"], "one Eraser step, no Paintbrush stroke");
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 2, "the rectangle cut in two");
}

/// #764: a turn of the pen while a press is held takes effect after the release.
#[test]
fn a_flip_during_a_press_waits_for_the_release() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    let xf = app.canvas_view().unwrap();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let [a, b, c] = [100.0, 150.0, 200.0].map(|x| xf.to_screen(Point::new(x, 100.0)));
    stylus.set(tip(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a), button(a, true)]);
    stylus.set(eraser_end(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(b)]);
    assert_eq!(app.session.tool_id(), "paintbrush");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(c), button(c, false)]);
    assert_eq!(app.session.tool_id(), "paintbrush");
    assert_eq!(app.session.journal.last().unwrap().0, "path.freehand", "the stroke ends with the Paintbrush");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the frame after the release");
}

/// With Use Pressure Pen on, a pen that lands lightly and then presses harder without moving has Bloat work at the
/// harder pressure while it is held.
#[test]
fn a_still_pen_pressed_harder_works_harder() {
    let (mut app, stylus, ctx) = pen_app();
    app.session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 100, "height": 100})).unwrap();
    app.select_tool("bloat");
    app.session.set_tool_option("usePressure", &json!(true));
    let at = app.canvas_view().unwrap().to_screen(Point::new(400.0, 250.0));
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    stylus.set(tip(0.25));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), button(true)]);
    stylus.set(tip(0.75));
    // Half a second of the frames egui counts as a sixtieth of a second each.
    for _ in 0..30 {
        frame(&mut app, &ctx, vec![]);
    }
    frame(&mut app, &ctx, vec![button(false)]);
    let (command, params) = app.session.journal.last().unwrap().clone();
    assert_eq!(command, "object.liquify");
    let pressures: Vec<f64> = params["points"].as_array().unwrap().iter().map(|p| p[2].as_f64().unwrap()).collect();
    assert!(pressures.len() > 1, "the hold adds to the stroke: {pressures:?}");
    assert!(pressures[1..].iter().all(|p| *p > pressures[0]), "at the harder pressure: {pressures:?}");
}

/// A selected Hand tracks its drag in the framework, outside the document tool's grab.
#[test]
fn turning_the_pen_during_a_hand_drag_waits_for_release() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("hand");
    let at = app.canvas_view().unwrap().rect.center();
    let to = at + egui::vec2(30.0, 20.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    stylus.set(tip(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), button(at, true)]);
    stylus.set(eraser_end(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    assert_eq!(app.session.tool_id(), "hand");
    frame(&mut app, &ctx, vec![button(to, false)]);
    assert_eq!(app.session.tool_id(), "hand");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
}

/// #764: a tool chosen while the eraser end stands in (the toolbar and shortcuts call
/// `select_tool`; menus and MCP run `tool.select`) stays when the tip comes back.
#[test]
fn a_tool_chosen_while_the_eraser_end_stands_in_stays() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    app.select_tool("rectangle");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "rectangle");

    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    app.run("tool.select", json!({"tool": "eraser"})).unwrap();
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the Eraser chosen again stays too");
}

/// A sample of the framework's tablet reader (the native Wayland one), with `pressure` and the end `eraser`.
fn tablet_sample(pressure: f32, eraser: bool) -> Option<craft::tablet::Sample> {
    Some(craft::tablet::Sample { pressure, eraser, ..Default::default() })
}

/// Native Wayland: the eraser end the framework's tablet reader reports, written through `stylus::pen_feed`, selects
/// the Eraser, and the tip brings back the tool before.
#[test]
fn a_tablet_readers_eraser_end_selects_the_eraser_and_the_tip_brings_back_the_tool() {
    let (mut app, stylus, ctx) = pen_app();
    let feed = crate::stylus::pen_feed(stylus);
    app.select_tool("paintbrush");
    feed(tablet_sample(0.0, true));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the eraser end hovers");
    feed(tablet_sample(0.0, false));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the tip brings back the tool before");
    feed(None);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the pen leaving changes no tool");
}

/// Native Wayland: the pressure of the framework's tablet reader, written through `stylus::pen_feed` before each move
/// as the reader does, reaches the Paintbrush, so a Calligraphic brush with Size on Pressure paints a wider stroke at
/// full pressure than at 0.2.
#[test]
fn a_tablet_readers_pressure_sets_a_calligraphic_strokes_width() {
    let (mut app, stylus, ctx) = pen_app();
    let feed = crate::stylus::pen_feed(stylus);
    let params = json!({"size": 10, "roundness": 100, "angle": 0, "variation": [0, 0, 8], "modes": ["fixed", "fixed", "pressure"]});
    let name = app.run("brush.new", json!({"type": "calligraphic", "name": "Pen", "params": params})).unwrap()["name"].clone();
    app.run("brush.setCurrent", json!({"name": name})).unwrap();
    app.select_tool("paintbrush");
    let xf = app.canvas_view().unwrap();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let mut width = |y: f64, pressure: f32| {
        let [a, b, c] = [100.0, 200.0, 300.0].map(|x| xf.to_screen(Point::new(x, y)));
        feed(tablet_sample(pressure, false));
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a), button(a, true)]);
        for at in [b, c] {
            feed(tablet_sample(pressure, false));
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        }
        // The reader reports the lift as the release's frame begins.
        feed(tablet_sample(0.0, false));
        frame(&mut app, &ctx, vec![button(c, false)]);
        assert_eq!(app.session.journal.last().unwrap().0, "brush.freehand", "a brushed Paintbrush stroke");
        let stroke = app.session.active().unwrap().doc.layers[0].children().unwrap().last().map(|n| n.id.0);
        app.run("object.expandBrush", json!({"ids": [stroke]})).unwrap();
        let st = app.session.active().unwrap();
        let painted = st.doc.layers[0].children().unwrap().last().and_then(|n| n.geometric_bounds());
        painted.map_or(0.0, |b| b.height())
    };
    let light = width(100.0, 0.2);
    let heavy = width(300.0, 1.0);
    assert!(light > 0.0, "the light stroke paints");
    assert!(heavy > light * 1.5, "full pressure paints wider than 0.2: {heavy} against {light}");
}

/// #764: a mouse moving while the eraser end stands in does not change the tool, and an Eraser
/// chosen before the eraser end comes in stays when the tip comes back.
#[test]
fn a_mouse_and_an_explicit_eraser_change_nothing() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(None);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "a mouse");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(None);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "a mouse between the turns");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush");

    app.select_tool("eraser");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "chosen before the eraser end came in");
}

/// #764: the host reads the pen over every window. A turn made while the pointer is outside
/// this window takes effect when the pointer comes in, and a turn there and back does not
/// change the tool.
#[test]
fn a_turn_over_another_window_waits_for_the_pointer() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    let inside = egui::Event::PointerMoved(Pos2::new(400.0, 300.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the pointer is in another window");
    frame(&mut app, &ctx, vec![inside.clone()]);
    assert_eq!(app.session.tool_id(), "eraser", "the pointer came in");

    frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    frame(&mut app, &ctx, vec![inside.clone()]);
    assert_eq!(app.session.tool_id(), "paintbrush");

    frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![inside]);
    assert_eq!(app.session.tool_id(), "paintbrush", "turned there and back outside");
}

/// #764: the tip brings back the Perspective Grid tool as it was, with a grid hidden by Hide
/// Grid still hidden (choosing the tool afresh shows the grid).
#[test]
fn the_tip_brings_back_the_perspective_grid_tool_without_showing_the_grid() {
    let (mut app, stylus, ctx) = pen_app();
    let visible =
        |app: &VectorcraftApp| vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&app.session.active().unwrap().doc).visible;
    app.select_tool("perspectiveGrid");
    assert!(visible(&app));
    app.session.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "perspectiveGrid");
    assert!(!visible(&app), "the grid stays hidden");
}

/// #491: a pen tap whose press and lift come in one frame selects what it tapped, and the
/// lift (the pointer gone with it) doesn't drag the selection to the canvas's centre.
#[test]
fn a_pen_tap_within_one_frame_clicks_where_it_tapped() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let before = app.session.active().unwrap().doc.art_bounds();
    let at = app.canvas_view().unwrap().to_screen(Point::new(150.0, 150.0));
    let mut tap = pen(egui::TouchPhase::Start, at, 0.5);
    tap.extend(pen(egui::TouchPhase::End, at, 0.5));
    frame(&mut app, &ctx, tap);
    frame(&mut app, &ctx, vec![]);
    let doc = app.session.active().unwrap();
    assert_eq!(doc.selection.objects, vec![vectorcraft_doc::NodeId(id)]);
    assert_eq!(doc.doc.art_bounds(), before, "the tap moved nothing");
}

/// The Contextual Task Bar shows Recolor Artwork (a palette) when the selection has colours,
/// and it opens the Recolor Artwork dialog; art painted with None has no button.
#[test]
fn the_task_bar_recolors_coloured_art() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 180, "y": 130, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.session.execute("paint.setFill", &json!({"ids": [id], "color": "#cc3322"})).unwrap();
    app.select_tool("selection");
    let st = app.session.active().unwrap();
    assert!(has_colors(&st.doc, &st.selection.objects));
    click(&mut app, RECOLOR);
    assert!(is_open::<crate::dialogs::recolor::RecolorDialog>(&app));

    app.session.execute("paint.setFill", &json!({"ids": [id], "none": true})).unwrap();
    app.session.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    let st = app.session.active().unwrap();
    assert!(!has_colors(&st.doc, &st.selection.objects), "None paints have no colours");
    assert!(on_canvas(&mut app, |rig| rig.target(RECOLOR).is_none()), "no Recolor button without colours");
}

/// The Contextual Task Bar's Recolor Artwork button, by its name.
const RECOLOR: &str = "Recolor Artwork";

/// Recolor Artwork shows in the bars when any selected object has a color, whichever of them it is,
/// and not for an empty selection or ids that are gone.
#[test]
fn has_colors_looks_at_every_selected_object() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let mut rect = |x: i32| {
        vectorcraft_doc::NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap())
    };
    let (blank, colored) = (rect(10), rect(80));
    s.execute("paint.setFill", &json!({"ids": [blank.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [blank.0], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [colored.0], "color": "#cc3322"})).unwrap();
    let doc = &s.active().unwrap().doc;
    let gone = vectorcraft_doc::NodeId(u64::MAX);
    assert!(!has_colors(doc, &[]), "nothing selected");
    assert!(!has_colors(doc, &[gone]), "an id that is gone");
    assert!(!has_colors(doc, &[blank, gone]));
    assert!(has_colors(doc, &[blank, colored]), "the color is on the second object");
    assert!(has_colors(doc, &[colored, blank, gone]), "the color is on the first object");
}

/// The Contextual Task Bar's Lock button locks the selected member in isolation mode and the
/// selected group outside isolation mode.
#[test]
fn the_task_bar_lock_button_locks_selected_art_in_isolation_mode() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // Plain paths: a basic shape shows its properties in Lock's place.
    let square =
        |x: f64| json!({"anchors": [{"x": x, "y": 130}, {"x": x + 40.0, "y": 130}, {"x": x + 40.0, "y": 170}, {"x": x, "y": 170}], "closed": true});
    let a = app.session.execute("path.create", &square(150.0)).unwrap()["id"].clone();
    let b = app.session.execute("path.create", &square(210.0)).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [a.clone(), b.clone()]})).unwrap();
    let g = app.session.execute("object.group", &json!({})).unwrap()["id"].clone();
    app.select_tool("selection");
    let click_lock = |app: &mut VectorcraftApp| {
        let name = lock_name(app);
        click(app, &name);
    };
    let locked = |app: &VectorcraftApp, id: &serde_json::Value| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().locked
    };
    app.session.execute("object.isolate", &json!({"id": g.clone()})).unwrap();
    app.session.execute("select.set", &json!({"ids": [a.clone()]})).unwrap();
    click_lock(&mut app);
    assert!(locked(&app, &a), "the selected member is locked in isolation mode");
    assert!(!locked(&app, &b), "the other member stays unlocked");
    assert_eq!(app.ui.status, "", "no error");
    app.session.execute("object.exitIsolation", &json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": [g.clone()]})).unwrap();
    click_lock(&mut app);
    assert!(locked(&app, &g), "the group is locked outside isolation mode");
}

/// #6333: the Contextual Task Bar's Unite is the Pathfinder panel's Shape Mode. A click unites
/// the selection into one path; Alt-click makes a live compound shape and keeps the originals;
/// selected members of a compound shape take Add instead of being united; the Compound Shapes
/// setting swaps click and Alt-click.
#[test]
fn the_task_bar_unite_makes_a_compound_shape_on_alt_click() {
    let two_squares = || {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
        let b = app.session.execute("shape.rectangle", &json!({"x": 180, "y": 130, "width": 60, "height": 60})).unwrap()["id"].clone();
        app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        app.select_tool("selection");
        app
    };
    let click_unite = |app: &mut VectorcraftApp, mods: egui::Modifiers| on_canvas(app, |rig| rig.click_with("Unite", mods));
    let top = |app: &VectorcraftApp| {
        let top = app.session.active().unwrap().doc.layers[0].children().unwrap();
        (top.len(), top.iter().filter(|n| n.is_compound_shape()).count())
    };
    let mut app = two_squares();
    click_unite(&mut app, egui::Modifiers::NONE);
    assert_eq!(top(&app), (1, 0), "a click unites into one path");

    let mut app = two_squares();
    click_unite(&mut app, egui::Modifiers::ALT);
    assert_eq!(top(&app), (1, 1), "Alt-click makes a compound shape");

    // Both members selected and set to Minus Front: Unite gives them Add, keeping the shape.
    let shape = app.session.active().unwrap().selection.objects[0];
    let members: Vec<_> = app.session.active().unwrap().doc.node(shape).unwrap().children().unwrap().iter().map(|n| n.id.0).collect();
    app.session.execute("select.set", &json!({"ids": members})).unwrap();
    app.session.execute("object.compoundShape.setMode", &json!({"mode": vectorcraft_doc::ShapeMode::Subtract.name()})).unwrap();
    assert_eq!(
        vectorcraft_engine::cmd::selected_member_modes(&app.session),
        [vectorcraft_doc::ShapeMode::Subtract, vectorcraft_doc::ShapeMode::Subtract]
    );
    click_unite(&mut app, egui::Modifiers::NONE);
    assert_eq!(top(&app), (1, 1), "the compound shape is kept");
    assert_eq!(
        vectorcraft_engine::cmd::selected_member_modes(&app.session),
        [vectorcraft_doc::ShapeMode::Add, vectorcraft_doc::ShapeMode::Add],
        "the members take Add"
    );

    // With the Compound Shapes setting on, click and Alt-click swap.
    let mut app = two_squares();
    app.run("window.pathfinder.compoundShapes", json!({})).unwrap();
    click_unite(&mut app, egui::Modifiers::NONE);
    assert_eq!(top(&app), (1, 1), "with the setting on, a click makes a compound shape");
    let mut app = two_squares();
    app.run("window.pathfinder.compoundShapes", json!({})).unwrap();
    click_unite(&mut app, egui::Modifiers::ALT);
    assert_eq!(top(&app), (1, 0), "with the setting on, Alt-click is permanent");
}

/// The name of the Contextual Task Bar's Lock button: Lock with the key Object › Lock › Selection has, as
/// the menus write it on this platform.
fn lock_name(app: &mut VectorcraftApp) -> String {
    on_canvas(app, |rig| {
        rig.fx.settle();
        match crate::menus::shortcut_of(&rig.app(), "object.lock") {
            Some(chord) => format!("Lock ({})", chord.display(crate::keymap::platform())),
            None => "Lock".to_string(),
        }
    })
}

/// The Contextual Task Bar's Lock button names Lock's key as the menus write it on this platform
/// (Ctrl+2 on Windows and Linux, ⌘2 on macOS), follows a key set in Keyboard Shortcuts, and names no
/// key when Lock has none.
#[test]
fn the_task_bar_lock_button_names_the_key_of_this_platform() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
    let b = app.session.execute("shape.rectangle", &json!({"x": 80, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    app.session.execute("object.group", &json!({})).unwrap();
    app.select_tool("selection");
    let shown = |app: &mut VectorcraftApp, name: &str| on_canvas(app, |rig| rig.target(name).is_some());
    let mac = crate::keymap::platform() == craft::keymap::Platform::Mac;
    let default = if mac { "Lock (⌘2)" } else { "Lock (Ctrl+2)" };
    assert_eq!(lock_name(&mut app), default, "Lock's default key on this platform");
    assert!(shown(&mut app, default), "the button is named {default:?}");
    if !mac {
        assert!(!shown(&mut app, "Lock (⌘2)"), "no macOS key name on this platform");
    }
    app.run("shortcuts.set", json!({"id": "object.lock", "shortcut": "Cmd+Shift+9", "force": true})).unwrap();
    let rebound = if mac { "Lock (⇧⌘9)" } else { "Lock (Ctrl+Shift+9)" };
    assert_eq!(lock_name(&mut app), rebound, "the key set in Keyboard Shortcuts");
    assert!(shown(&mut app, rebound), "the button follows the key set in Keyboard Shortcuts");
    app.run("shortcuts.set", json!({"id": "object.lock", "shortcut": ""})).unwrap();
    assert!(shown(&mut app, "Lock"), "no key: the button is named Lock alone");
}

/// The Contextual Task Bar shows Image Trace first for a selected image: it traces the image
/// with the Default preset and leaves the Image Trace panel as it was. For the Image Trace
/// object it made, the first button is Expand, which keeps only the traced paths.
#[test]
fn the_task_bar_traces_an_image_then_expands_the_trace() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let img = image::RgbaImage::from_fn(20, 20, |x, _| image::Rgba(if x < 10 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "half.png", "dataBase64": data, "link": false, "at": [200, 150]})).unwrap();
    app.select_tool("selection");
    let first = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        st.selection.objects.first().and_then(|id| st.doc.node(*id)).cloned().unwrap()
    };
    let first_action = |app: &mut VectorcraftApp| offer(app).and_then(|o| o.actions.first().map(|a| a.0));
    assert!(matches!(first(&app).kind, NodeKind::Image(_)));
    assert_eq!(first_action(&mut app), Some("Image Trace"));
    click(&mut app, "Image Trace");
    assert_eq!(first(&app).name.as_deref(), Some("Image Trace"), "the image was traced");
    assert_eq!(app.ui.open_panel, None, "the Image Trace panel is left as it was");

    assert_eq!(first_action(&mut app), Some("Expand"));
    click(&mut app, "Expand");
    let expanded = first(&app);
    assert_ne!(expanded.name.as_deref(), Some("Image Trace"), "the trace was expanded");
    let mut images = 0;
    expanded.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(images, 0, "only the traced paths are kept");
}

/// For a selected image the Contextual Task Bar offers Remove Background, which clears the
/// background in the image's pixels at once (no dialog) with the command's defaults.
#[test]
fn the_task_bar_removes_a_selected_images_background() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let img =
        image::RgbaImage::from_fn(20, 20, |x, y| image::Rgba(if (6..14).contains(&x) && (6..14).contains(&y) { [200, 0, 0, 255] } else { [255; 4] }));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "dot.png", "dataBase64": data, "link": false, "at": [200, 150]})).unwrap();
    app.select_tool("selection");
    click(&mut app, "Remove Background");
    assert!(!app.any_dialog_open(), "it runs at once");
    let st = app.session.active().unwrap();
    let Some(NodeKind::Image(im)) = st.selection.objects.first().and_then(|id| st.doc.node(*id)).map(|n| &n.kind) else { panic!("an image") };
    let px = craft_image_codecs::decode(&st.doc.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!((px.get_pixel(0, 0).0[3], px.get_pixel(10, 10).0[3]), (0, 255), "the white background is cleared, the red dot kept");
}

/// For one selected image the Contextual Task Bar offers Concept to Vector, which opens its panel;
/// a rectangle gets no such item.
#[test]
fn the_task_bar_opens_concept_to_vector_for_a_selected_image() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let raw = (0..20 * 20).flat_map(|i| if i % 20 < 10 { [0, 0, 0, 255] } else { [255; 4] }).collect();
    let img = craft_image_codecs::Image::from_raw(20, 20, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "half.png", "dataBase64": data, "link": false, "at": [200, 150]})).unwrap();
    app.select_tool("selection");
    let actions = task_bar_actions(&mut app);
    assert!(actions.contains(&"Concept to Vector"), "{actions:?}");
    click(&mut app, "Concept to Vector");
    assert!(crate::panel_docking::showing(&app.ui, crate::panels::concept_vector::ID), "{}", app.ui.status);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let actions = task_bar_actions(&mut app);
    assert!(!actions.is_empty() && !actions.contains(&"Concept to Vector"), "{actions:?}");
}

/// A selected group's Contextual Task Bar offers Ungroup and Isolate. While an opacity mask is
/// edited, when Enter Isolation Mode is off, a group in the mask art gets Ungroup without Isolate.
#[test]
fn the_task_bar_leaves_isolate_out_while_an_opacity_mask_is_edited() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone()
    };
    let group = |app: &mut VectorcraftApp, x: f64| {
        let (a, b) = (rect(app, x), rect(app, x + 50.0));
        app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        app.session.execute("object.group", &json!({})).unwrap();
    };
    group(&mut app, 20.0);
    assert_eq!(task_bar_actions(&mut app), ["Ungroup", "Isolate", "Duplicate"]);
    let (obj, m) = (rect(&mut app, 200.0), rect(&mut app, 200.0));
    app.session.execute("transparency.makeOpacityMask", &json!({"ids": [obj, m]})).unwrap();
    app.session.execute("transparency.editOpacityMask", &json!({"id": obj})).unwrap();
    group(&mut app, 200.0);
    assert_eq!(task_bar_actions(&mut app), ["Ungroup", "Duplicate"]);
}

/// The names of the actions the Contextual Task Bar shows, in order; none while it isn't shown.
fn task_bar_actions(app: &mut VectorcraftApp) -> Vec<&'static str> {
    offer(app).map(|o| o.actions.iter().map(|a| a.0).collect()).unwrap_or_default()
}

/// The Artboard tool's Contextual Task Bar buttons act on its selected artboards: Resize opens
/// Artboard Options for the active one, Rearrange opens Rearrange for the selected artboards,
/// Export opens Export for Screens with the selected artboards checked, and Duplicate copies each
/// selected artboard in one undo step and selects the copies.
#[test]
fn the_artboard_tools_task_bar_buttons_act_on_the_selected_artboards() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 2);
    app.session.set_tool_option("selected", &json!([2, 0]));
    // The fields of the open dialog `D`, which the test then closes so the canvas takes the next click.
    fn fields_then_cancel<D: StackDialog>(app: &mut VectorcraftApp) -> serde_json::Value {
        let fields = app.dialogs().and_then(|d| d.with(|h| h.get::<D>().and_then(|d| d.json_fields()))).unwrap_or_default();
        cancel_dialog::<D>(app);
        fields
    }
    click(&mut app, "Resize");
    assert_eq!(fields_then_cancel::<crate::dialogs::artboard_options::ArtboardOptionsDialog>(&mut app)["index"], json!(2), "Artboard Options");
    click(&mut app, "Rearrange");
    assert_eq!(fields_then_cancel::<crate::dialogs::rearrange_artboards::RearrangeArtboardsDialog>(&mut app)["indices"], json!([0, 2]), "Rearrange");
    click(&mut app, "Export");
    assert_eq!(fields_then_cancel::<crate::dialogs::ExportForScreensDialog>(&mut app)["boards"], json!([true, false, true]), "Export for Screens");

    let boards =
        |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| (a.name.clone(), a.rect.size())).collect::<Vec<_>>();
    let before = boards(&app);
    click(&mut app, "Duplicate");
    assert!(!app.any_dialog_open());
    let after = boards(&app);
    assert_eq!(after[..3], before[..]);
    assert_eq!(after[3..], [("Artboard 1 copy".to_string(), before[0].1), ("Artboard 3 copy".to_string(), before[2].1)]);
    assert_eq!(app.session.tool_options()["selected"], json!([4, 3]), "the copies are selected, artboard 3's copy active");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(boards(&app), before, "one undo step");
}

/// With anchors direct-selected, the Contextual Task Bar offers Remove Anchor Points, Connect,
/// Cut Path and the two convert buttons. Converting to smooth and to
/// corner changes the selected anchor, Cut Path opens the path there and Connect closes it again,
/// as the Control bar's anchor buttons do.
#[test]
fn the_task_bar_connects_cuts_and_converts_direct_selected_anchors() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 80})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]]})).unwrap();
    let buttons = task_bar_actions(&mut app);
    let expected = [
        "Remove Anchor Points",
        "Connect",
        "Cut Path",
        "Convert Selected Anchor Points to Corner",
        "Convert Selected Anchor Points to Smooth",
        "Duplicate",
    ];
    assert_eq!(buttons[..expected.len()], expected, "{buttons:?}");
    let subpath =
        |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().path_data().unwrap().subpaths[0].clone();
    let last_undo = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.last().unwrap().label.clone();
    click(&mut app, "Convert Selected Anchor Points to Smooth");
    let a = subpath(&app).anchors[1];
    assert!(a.has_in() && a.has_out(), "smooth: {a:?}");
    assert_eq!(last_undo(&app), "Convert Anchor Points");
    click(&mut app, "Convert Selected Anchor Points to Corner");
    let a = subpath(&app).anchors[1];
    assert!(!a.has_in() && !a.has_out(), "corner: {a:?}");
    click(&mut app, "Cut Path");
    assert_eq!(last_undo(&app), "Cut Path");
    let sp = subpath(&app);
    assert!(!sp.closed && sp.anchors.len() == 5, "the rectangle opens at the anchor: {sp:?}");
    click(&mut app, "Connect");
    assert_eq!(last_undo(&app), "Join");
    let sp = subpath(&app);
    assert!(sp.closed && sp.anchors.len() == 4, "the ends join again: {sp:?}");
}

#[test]
fn ruler_guide_origin_display_fallback_accepts_only_bounded_finite_pairs() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    // The global zero point as stored (artboard rulers check their own, see `ruler_origin_for`).
    app.run("view.globalRulers", json!({"global": true})).unwrap();
    let max = vectorcraft_engine::MAX_COORD;
    for (origin, expected) in [
        (Point::ZERO, Point::ZERO),
        (Point::new(17.0, -23.0), Point::new(17.0, -23.0)),
        (Point::new(max, -max), Point::new(max, -max)),
        (Point::new(f64::NAN, 23.0), Point::ZERO),
        (Point::new(17.0, f64::INFINITY), Point::ZERO),
        (Point::new(max + 1.0, 23.0), Point::ZERO),
        (Point::new(17.0, -max - 1.0), Point::ZERO),
    ] {
        std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).ruler_origin = origin;
        assert_eq!(app.ruler_origin(), expected);
    }
}

#[test]
fn live_trace_selection_highlight_excludes_the_retained_source_rectangle() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, ImageObject, NodeId, TraceView};
    let mut source = Node::new(
        NodeId(2),
        NodeKind::Image(Box::new(ImageObject {
            key: "synthetic".into(),
            width: 200,
            height: 200,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    source.visible = false;
    let art = Node::path(NodeId(3), craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0)), Appearance::default());
    let mut group = Node::group(NodeId(1), vec![Arc::new(source), Arc::new(art)]);
    let doc = vectorcraft_doc::Document::new(300.0, 300.0);
    let symbols = doc.symbol_boxes();
    for view in TraceView::ALL {
        group.extras_mut().trace = Some(Box::new(json!({"view":view.id()})));
        let mut visited = vec![];
        walk_drawn(&group, ViewHides::default(), &mut |n| visited.push(n.id));
        assert_eq!(visited.contains(&NodeId(2)), view.shows_source());
        let want = if view.shows_source() { craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0) } else { craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0) };
        assert_eq!(node_outline(&group, &symbols, ViewHides::default()).bounding_box(), want);
    }
    // Without a trace the image is an ordinary hidden member, which the canvas does not draw.
    group.extras_mut().trace = None;
    assert_eq!(node_outline(&group, &symbols, ViewHides::default()).bounding_box(), craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0));
    // A hidden path sent to the back of a trace is not its source image, in any view.
    let mut path = Node::path(NodeId(4), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default());
    path.visible = false;
    let art = Node::path(NodeId(3), craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0)), Appearance::default());
    let mut group = Node::group(NodeId(1), vec![Arc::new(path), Arc::new(art)]);
    for view in TraceView::ALL {
        group.extras_mut().trace = Some(Box::new(json!({"view":view.id()})));
        assert_eq!(node_outline(&group, &symbols, ViewHides::default()).bounding_box(), craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0), "{view:?}");
    }
}

/// A compound path draws every path it holds, hidden ones included, so its highlight outlines them
/// all; a group, a blend, a repeat, an intertwine and a layer leave out a hidden member, and a
/// layer the art of a hidden sublayer. A clip group shows its clipping path whether or not it is
/// hidden, and a hidden object on its own keeps its outline.
#[test]
fn a_compound_path_outlines_its_hidden_paths_and_a_group_does_not() {
    use craft_geom::{FillRule, PathEl};
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, LayerColor, NodeId};
    let rect = |id: u64, r: craft_geom::Rect, visible: bool| {
        let mut n = Node::path(NodeId(id), craft_geom::shapes::rectangle(r), Appearance::default());
        n.visible = visible;
        Arc::new(n)
    };
    let children =
        || vec![rect(2, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), true), rect(3, craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0), false)];
    let doc = vectorcraft_doc::Document::new(300.0, 300.0);
    let symbols = doc.symbol_boxes();
    let contours = |n: &Node| node_outline(n, &symbols, ViewHides::default()).elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
    assert_eq!(contours(&Node::new(NodeId(1), NodeKind::Compound { children: children(), rule: FillRule::EvenOdd })), 2, "a compound path");
    assert_eq!(contours(&Node::new(NodeId(1), NodeKind::Blend { children: children(), spec: Default::default() })), 1, "a blend");
    assert_eq!(contours(&Node::group(NodeId(1), children())), 1, "a group");
    assert_eq!(contours(&Node::new(NodeId(1), NodeKind::Intertwine { children: children() })), 1, "an intertwine");
    assert_eq!(contours(&Node::new(NodeId(1), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(children(), 0.0, 0.0)))), 1, "a repeat");
    // A clip group shows its clipping path, hidden or not, and none of the art it clips.
    let clip = |visible: bool| {
        let mut members = children();
        members.insert(0, rect(6, craft_geom::Rect::new(10.0, 10.0, 90.0, 90.0), visible));
        let mut n = Node::group(NodeId(1), members);
        if let NodeKind::Group { clip, .. } = &mut n.kind {
            *clip = true;
        }
        contours(&n)
    };
    assert_eq!((clip(true), clip(false)), (1, 1), "a clip group");
    // A hidden object that is itself selected keeps its outline.
    assert_eq!(contours(&rect(7, craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0), false)), 1, "a hidden object");
    let mut layer = Node::layer(NodeId(1), "Layer", LayerColor::Preset(0));
    let mut sublayer = Node::layer(NodeId(4), "Sublayer", LayerColor::Preset(1));
    sublayer.visible = false;
    if let Some(c) = sublayer.children_mut() {
        c.push(rect(5, craft_geom::Rect::new(150.0, 150.0, 200.0, 200.0), true));
    }
    if let Some(c) = layer.children_mut() {
        c.extend(children());
        c.push(Arc::new(sublayer));
    }
    assert_eq!(contours(&layer), 1, "a layer");
}

/// #2572: Show Text Threads links a thread's frames from the out port of one to the in port of
/// the next, where the tools draw those ports, each with the arrow of a threaded port; nothing
/// is drawn while no frame of the thread is selected.
#[test]
fn text_threads_run_from_each_out_port_to_the_next_in_port() {
    use vectorcraft_tools::text::{Port, port_centre};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let a = app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 150, "height": 60}})).unwrap()["id"].clone();
    let b = app.run("text.thread.add", json!({"from": a, "at": [300, 200]})).unwrap()["id"].clone();
    let frame = |app: &VectorcraftApp, id: &serde_json::Value| match &app
        .session
        .active()
        .unwrap()
        .doc
        .node(vectorcraft_doc::NodeId(id.as_u64().unwrap()))
        .unwrap()
        .kind
    {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    };
    let zoom = 2.0;
    let (out, input) = (port_centre(&frame(&app, &a), Port::Out, 0.5).unwrap(), port_centre(&frame(&app, &b), Port::In, 0.5).unwrap());
    let o = thread_overlays(&app, zoom);
    assert!(o.iter().any(|x| matches!(x, Overlay::Line { a, b, .. } if *a == out && *b == input)), "the thread line: {o:?}");
    let boxes: Vec<Point> =
        o.iter().filter_map(|x| if let Overlay::Highlight { quad, .. } = x { Some(quad[0].midpoint(quad[2])) } else { None }).collect();
    assert_eq!(boxes.len(), 2);
    assert!(boxes[0].distance(out) < 1e-9 && boxes[1].distance(input) < 1e-9, "{boxes:?}");
    // Two arrows: three strokes each, beside the thread line.
    assert_eq!(o.iter().filter(|x| matches!(x, Overlay::Line { .. })).count(), 7);
    app.run("select.none", json!({})).unwrap();
    assert!(thread_overlays(&app, zoom).is_empty());
}

#[test]
fn text_thread_overlays_keep_document_order_with_mixed_selection() {
    use vectorcraft_doc::NodeId;
    use vectorcraft_tools::text::{Port, port_centre};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let id = |value: serde_json::Value| NodeId(value["id"].as_u64().unwrap());
    let first = id(app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 150, "height": 60}})).unwrap());
    let first_next = id(app.run("text.thread.add", json!({"from": first.0, "at": [300, 20]})).unwrap());
    let second = id(app
        .run(
            "text.create",
            json!({"x": 20, "y": 200, "text": "Words that fill more than the frame holds. ".repeat(10), "area": {"width": 150, "height": 60}}),
        )
        .unwrap());
    let second_next = id(app.run("text.thread.add", json!({"from": second.0, "at": [300, 200]})).unwrap());
    let unselected = id(app
        .run("text.create", json!({"x": 20, "y": 100, "text": "An unselected story. ".repeat(20), "area": {"width": 150, "height": 60}}))
        .unwrap());
    let unselected_next = id(app.run("text.thread.add", json!({"from": unselected.0, "at": [300, 100]})).unwrap());
    let unrelated_a = id(app.run("shape.rectangle", json!({"x": 450, "y": 300, "width": 20, "height": 20})).unwrap());
    let unrelated_b = id(app.run("shape.rectangle", json!({"x": 480, "y": 300, "width": 20, "height": 20})).unwrap());
    app.run("select.set", json!({"ids": [unrelated_a.0, unrelated_b.0, second_next.0, first.0]})).unwrap();

    let state = app.session.active().unwrap();
    assert_eq!(state.selection.objects, [unrelated_a, unrelated_b, second_next, first]);
    assert_eq!(state.doc.text_threads, [vec![first, first_next], vec![second, second_next], vec![unselected, unselected_next]]);
    let frame = |id| match &state.doc.node(id).unwrap().kind {
        NodeKind::Text(text) => (**text).clone(),
        _ => panic!("thread member is text"),
    };
    let px = 1.0;
    let expected = [
        (port_centre(&frame(first), Port::Out, px).unwrap(), port_centre(&frame(first_next), Port::In, px).unwrap()),
        (port_centre(&frame(second), Port::Out, px).unwrap(), port_centre(&frame(second_next), Port::In, px).unwrap()),
    ];
    let overlays = thread_overlays(&app, 1.0);
    let lines: Vec<_> = overlays
        .iter()
        .filter_map(|overlay| match overlay {
            Overlay::Line { a, b, .. } if expected.iter().any(|(from, to)| *a == *from && *b == *to) => Some((*a, *b)),
            _ => None,
        })
        .collect();
    assert_eq!(lines, expected, "thread lines follow document order, not selection order");
    assert_eq!(overlays.iter().filter(|overlay| matches!(overlay, Overlay::Line { .. })).count(), 14, "two thread links and their port arrows only");
    let ports: Vec<_> = overlays
        .iter()
        .filter_map(|overlay| match overlay {
            Overlay::Highlight { quad, .. } => Some(quad[0].midpoint(quad[2])),
            _ => None,
        })
        .collect();
    assert_eq!(ports, expected.into_iter().flat_map(|(from, to)| [from, to]).collect::<Vec<_>>());
}

/// Two document-order threads hit the first two selected IDs among 512 unrelated paths.
/// Their real port geometry and document-order output remain unchanged.
#[test]
fn text_thread_overlays_keep_two_early_hits_with_many_unrelated_paths() {
    use std::sync::Arc;
    use vectorcraft_doc::NodeId;
    use vectorcraft_tools::text::{Port, port_centre, ports_shown};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let id = |value: serde_json::Value| NodeId(value["id"].as_u64().unwrap());
    let mut threads = vec![];
    for y in [20, 200] {
        let first = id(app.run("text.create", json!({"x": 20, "y": y, "text": text, "area": {"width": 150, "height": 60}})).unwrap());
        let next = id(app.run("text.thread.add", json!({"from": first.0, "at": [300, y]})).unwrap());
        threads.push([first, next]);
    }
    let path = id(app.run("shape.rectangle", json!({"x": 450, "y": 300, "width": 20, "height": 20})).unwrap());
    let mut selected = vec![threads[0][0], threads[1][0], path];
    {
        let st = app.session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let template = doc.node(path).unwrap().clone();
        let mut additions = Vec::with_capacity(511);
        for _ in 1..512 {
            let mut p = template.clone();
            p.id = doc.alloc_id();
            selected.push(p.id);
            additions.push(Arc::new(p));
        }
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().extend(additions);
        doc.drop_lookup_cache();
    }
    app.run("select.set", json!({"ids": selected.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.text_threads, threads.iter().map(|t| t.to_vec()).collect::<Vec<_>>());
    assert_eq!(st.selection.objects, selected);
    assert_eq!(st.selection.objects.len(), 514);
    assert!(ports_shown(&st.doc, &st.selection.objects));
    let frame = |id| match &st.doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("thread member is text"),
    };
    let expected: Vec<_> =
        threads.iter().map(|[a, b]| (port_centre(&frame(*a), Port::Out, 1.0).unwrap(), port_centre(&frame(*b), Port::In, 1.0).unwrap())).collect();
    let overlays = thread_overlays(&app, 1.0);
    let links: Vec<_> = overlays
        .iter()
        .filter_map(|o| match o {
            Overlay::Line { a, b, .. } if expected.contains(&(*a, *b)) => Some((*a, *b)),
            _ => None,
        })
        .collect();
    assert_eq!(links, expected, "the two thread links stay in document order");
    assert_eq!(overlays.iter().filter(|o| matches!(o, Overlay::Line { .. })).count(), 14, "two links and their port arrows only");
    let ports: Vec<_> = overlays
        .iter()
        .filter_map(|o| match o {
            Overlay::Highlight { quad, .. } => Some(quad[0].midpoint(quad[2])),
            _ => None,
        })
        .collect();
    assert_eq!(ports, expected.into_iter().flat_map(|(a, b)| [a, b]).collect::<Vec<_>>());
}

/// One two-frame thread misses a selection of 512 unrelated paths.
/// This checks ordinary empty output, not elapsed time or allocation.
#[test]
fn text_thread_overlays_skip_one_unselected_thread_with_many_unrelated_paths() {
    use std::sync::Arc;
    use vectorcraft_doc::NodeId;
    use vectorcraft_tools::text::{ported, ports_shown};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let id = |value: serde_json::Value| NodeId(value["id"].as_u64().unwrap());
    let first = id(app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 150, "height": 60}})).unwrap());
    let next = id(app.run("text.thread.add", json!({"from": first.0, "at": [300, 20]})).unwrap());
    let path = id(app.run("shape.rectangle", json!({"x": 450, "y": 300, "width": 20, "height": 20})).unwrap());
    let mut selected = vec![path];
    {
        let st = app.session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut st.doc);
        let template = doc.node(path).unwrap().clone();
        let mut additions = Vec::with_capacity(511);
        for _ in 1..512 {
            let mut p = template.clone();
            p.id = doc.alloc_id();
            selected.push(p.id);
            additions.push(Arc::new(p));
        }
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().extend(additions);
        doc.drop_lookup_cache();
    }
    app.run("select.set", json!({"ids": selected.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.text_threads, [vec![first, next]]);
    assert_eq!(st.selection.objects, selected);
    assert_eq!(st.selection.objects.len(), 512);
    assert!(selected.iter().all(|id| *id != first && *id != next));
    assert!([first, next].into_iter().all(|id| ported(&st.doc, id).is_some()), "both thread frames have ports");
    assert!(ports_shown(&st.doc, &st.selection.objects));
    assert!(thread_overlays(&app, 1.0).is_empty());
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

/// With more than `PORTS_MAX` type objects selected the tools draw no ports, and Show Text
/// Threads draws only its lines, no port boxes.
#[test]
fn text_threads_of_a_huge_selection_have_lines_but_no_ports() {
    use vectorcraft_tools::text::PORTS_MAX;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let a = app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 150, "height": 60}})).unwrap()["id"].clone();
    app.run("text.thread.add", json!({"from": a, "at": [300, 200]})).unwrap();
    app.run("text.create", json!({"x": 20, "y": 300, "text": "x", "area": {"width": 50, "height": 20}})).unwrap();
    while app.session.active().unwrap().doc.layers[0].children().map_or(0, |c| c.len()) <= PORTS_MAX {
        app.run("select.all", json!({})).unwrap();
        app.run("edit.duplicate", json!({})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    let o = thread_overlays(&app, 1.0);
    assert!(o.iter().any(|x| matches!(x, Overlay::Line { .. })), "the thread lines");
    assert!(!o.iter().any(|x| matches!(x, Overlay::Highlight { .. } | Overlay::Path { .. })), "no port boxes");
}

/// A frame of a thread in perspective has no ports: Show Text Threads draws no port box on it
/// and no line to or from it; the links between frames with ports keep theirs.
#[test]
fn text_threads_skip_the_links_of_a_frame_in_perspective() {
    use vectorcraft_tools::text::{Port, port_centre};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(20);
    let id = |v: serde_json::Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let a = id(app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 150, "height": 60}})).unwrap());
    let b = id(app.run("text.thread.add", json!({"from": a.0, "at": [200, 20]})).unwrap());
    let c = id(app.run("text.thread.add", json!({"from": b.0, "at": [20, 200]})).unwrap());
    let d = id(app.run("text.thread.add", json!({"from": c.0, "at": [200, 200]})).unwrap());
    app.session
        .edit("Perspective", |doc, _| {
            if let Some(n) = doc.node_mut(b) {
                n.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
            }
            Ok(())
        })
        .unwrap();
    app.run("select.set", json!({"ids": [a.0, b.0, c.0, d.0]})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.text_threads, [vec![a, b, c, d]], "b is still threaded");
    let frame = |id| match &st.doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    };
    let (out, input) = (port_centre(&frame(c), Port::Out, 1.0).unwrap(), port_centre(&frame(d), Port::In, 1.0).unwrap());
    let o = thread_overlays(&app, 1.0);
    let boxes: Vec<Point> =
        o.iter().filter_map(|x| if let Overlay::Highlight { quad, .. } = x { Some(quad[0].midpoint(quad[2])) } else { None }).collect();
    assert_eq!(boxes.len(), 2, "only c's out port and d's in port: {boxes:?}");
    assert!(boxes[0].distance(out) < 1e-9 && boxes[1].distance(input) < 1e-9, "{boxes:?}");
    // One thread line (c to d) and its two arrows of three strokes each.
    assert_eq!(o.iter().filter(|x| matches!(x, Overlay::Line { .. })).count(), 7);
}

/// #4681: a click on another object moves the Contextual Task Bar to it without hiding it for the
/// press (it flashed); a drag hides it until the drag ends.
#[test]
fn the_task_bar_stays_up_through_a_click_and_gives_way_to_a_drag() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 40, "y": 60, "width": 60, "height": 60})).unwrap();
    app.run("shape.rectangle", json!({"x": 260, "y": 60, "width": 60, "height": 60})).unwrap();
    app.select_tool("selection");
    on_canvas(&mut app, |rig| {
        let first = rig.target(BAR).expect("the task bar shows under the second rectangle").rect;
        let at = rig.app().canvas_view().unwrap().to_screen(Point::new(70.0, 90.0));
        let press = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
        rig.fx.frame(vec![egui::Event::PointerMoved(at), press]);
        rig.fx.frame(vec![]);
        assert!(rig.app().session.tool_busy(), "the press is under way");
        let pressed = rig.fx.by_label(BAR).expect("the task bar stays up through the press").rect;
        assert!(pressed.center().x < first.center().x - 50.0, "it moved under the rectangle pressed: {pressed:?} from {first:?}");
        // Dragged, it gives way until the drag ends.
        let to = at + vec2(40.0, 30.0);
        rig.fx.frame(vec![egui::Event::PointerMoved(at + vec2(20.0, 15.0))]);
        rig.fx.frame(vec![egui::Event::PointerMoved(to)]);
        rig.fx.frame(vec![]);
        assert!(rig.fx.by_label(BAR).is_none(), "hidden while the object is dragged");
        rig.fx.release_at(to);
        assert!(rig.fx.by_label(BAR).is_some(), "back once the drag ends");
    });
}

/// The fade is drawn only on the canvas: exports with the Artboard tool active and the fade on are
/// the same as with the Selection tool and the fade off.
#[test]
fn the_pasteboard_fade_leaves_exports_unchanged() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": -40, "y": 20, "width": 120, "height": 40})).unwrap();
    let exports = |app: &mut VectorcraftApp| -> Vec<serde_json::Value> {
        ["svg", "png"].iter().map(|f| app.run("document.export", json!({"format": f})).unwrap()).collect()
    };
    app.run("prefs.set", json!({"key": "fadeRegionOutsideArtboard", "value": false})).unwrap();
    let plain = exports(&mut app);
    app.run("prefs.set", json!({"key": "fadeRegionOutsideArtboard", "value": true})).unwrap();
    app.select_tool("artboard");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    assert!(super::artboards::fades_outside_artboards(&app));
    assert_eq!(exports(&mut app), plain);
}

/// The fade's pieces around the artboard are painted as one mesh with no feathered edges. Each
/// piece used to be filled on its own and faded out along the edges it shares with the next, so a
/// lighter line ran from each artboard corner to the edges of the canvas (#10221).
#[test]
fn the_pasteboard_fade_is_one_mesh_with_no_seam_between_its_pieces() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("prefs.set", json!({"key": "fadeRegionOutsideArtboard", "value": true})).unwrap();
    app.select_tool("artboard");
    let ctx = crate::testing::ui_context();
    let fade = Color32::from_black_alpha(102);
    let drawn = shapes(&mut app, &ctx);
    assert!(super::artboards::fades_outside_artboards(&app));
    let meshes: Vec<_> = drawn
        .iter()
        .filter_map(|s| match s {
            Shape::Mesh(m) if m.vertices.iter().any(|v| v.color == fade) => Some(m),
            _ => None,
        })
        .collect();
    assert_eq!(meshes.len(), 1, "the fade is one mesh");
    assert!(meshes[0].vertices.iter().all(|v| v.color == fade), "no vertex of the fade fades out (a feathered edge)");
    // The pieces surround the artboard: more than one quad's two triangles.
    assert!(meshes[0].indices.len() > 6, "{} indices", meshes[0].indices.len());
}

/// Finished worker renders are uploaded whenever they are not older than what is currently
/// displayed on screen. During continuous edit streams (drag previews, held arrow nudges, or
/// command bursts) where the document revision advances every frame, intermediate worker frames
/// are uploaded progressively to prevent the canvas from freezing. Obsolete frames older than what
/// is already displayed are discarded.
#[test]
fn poll_worker_accepts_frames_not_older_than_displayed_and_discards_obsolete_frames() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw.clone(), |ui| show(&mut app, ui));
    out.textures_delta.clear();

    let doc = app.session.active().unwrap().doc.clone();
    let initial_key = app.canvas.key.clone().expect("first frame initializes key");
    let key_doc = initial_key.doc;

    // Displayed canvas texture is initially at revision 2.
    let mut displayed_key = initial_key.clone();
    displayed_key.revision = 2;
    app.canvas.key = Some(displayed_key);

    let (worker, _jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);

    // Worker completes revision 5 (intermediate frame from an edit stream).
    // It is newer than displayed revision 2: it MUST be accepted and uploaded.
    let mut rev5_key = initial_key.clone();
    rev5_key.revision = 5;
    let img5 = vectorcraft_render::Rendered { width: 10, height: 10, pixels: vec![u32::from_ne_bytes([200; 4]); 100] };
    done_tx
        .send(crate::render_worker::Done {
            key: rev5_key,
            doc: doc.clone(),
            opts: vectorcraft_render::RenderOptions::default(),
            img: img5,
            ms: 2.5,
            moved: 0,
            reused: false,
            view_sized: false,
            deferred: false,
            contour_fallback: false,
        })
        .unwrap();

    let mut out = ctx.run_ui(raw.clone(), |ui| poll_worker(&mut app, ui, key_doc));
    let set_count = out.textures_delta.set.len();
    out.textures_delta.clear();
    assert_eq!(set_count, 1, "intermediate frame 5 is uploaded to texture");
    assert_eq!(app.canvas.key.as_ref().unwrap().revision, 5, "intermediate frame 5 is uploaded");
    assert!(app.canvas.from_worker);

    // Worker completes an older revision 3 (out of order). It is older than displayed 5, so discarded.
    let mut rev3_key = initial_key.clone();
    rev3_key.revision = 3;
    let img3 = vectorcraft_render::Rendered { width: 10, height: 10, pixels: vec![u32::from_ne_bytes([150; 4]); 100] };
    done_tx
        .send(crate::render_worker::Done {
            key: rev3_key,
            doc: doc.clone(),
            opts: vectorcraft_render::RenderOptions::default(),
            img: img3,
            ms: 2.5,
            moved: 0,
            reused: false,
            view_sized: false,
            deferred: false,
            contour_fallback: false,
        })
        .unwrap();

    let mut out = ctx.run_ui(raw.clone(), |ui| poll_worker(&mut app, ui, key_doc));
    let set_count = out.textures_delta.set.len();
    out.textures_delta.clear();
    assert_eq!(set_count, 0, "older out-of-order frame 3 emits NO texture upload delta, leaving displayed texture intact");
    assert_eq!(app.canvas.key.as_ref().unwrap().revision, 5, "older out-of-order frame 3 is discarded");

    // Worker completes another intermediate revision 8. Newer than displayed 5, so uploaded.
    let mut rev8_key = initial_key.clone();
    rev8_key.revision = 8;
    let img8 = vectorcraft_render::Rendered { width: 10, height: 10, pixels: vec![u32::from_ne_bytes([180; 4]); 100] };
    done_tx
        .send(crate::render_worker::Done {
            key: rev8_key,
            doc: doc.clone(),
            opts: vectorcraft_render::RenderOptions::default(),
            img: img8,
            ms: 2.5,
            moved: 0,
            reused: false,
            view_sized: false,
            deferred: false,
            contour_fallback: false,
        })
        .unwrap();

    let mut out = ctx.run_ui(raw.clone(), |ui| poll_worker(&mut app, ui, key_doc));
    let set_count = out.textures_delta.set.len();
    out.textures_delta.clear();
    assert_eq!(set_count, 1, "newer frame 8 is uploaded to texture");
    assert_eq!(app.canvas.key.as_ref().unwrap().revision, 8, "newer frame 8 is uploaded");

    // Finally, the settling frame at revision 10 completes: it is accepted and uploaded.
    let mut rev10_key = initial_key;
    rev10_key.revision = 10;
    let img10 = vectorcraft_render::Rendered { width: 10, height: 10, pixels: vec![u32::MAX; 100] };
    done_tx
        .send(crate::render_worker::Done {
            key: rev10_key,
            doc: doc.clone(),
            opts: vectorcraft_render::RenderOptions::default(),
            img: img10,
            ms: 2.5,
            moved: 0,
            reused: false,
            view_sized: false,
            deferred: false,
            contour_fallback: false,
        })
        .unwrap();

    let mut out = ctx.run_ui(raw, |ui| poll_worker(&mut app, ui, key_doc));
    let set_count = out.textures_delta.set.len();
    out.textures_delta.clear();
    assert_eq!(set_count, 1, "settled frame 10 is uploaded to texture");
    assert_eq!(app.canvas.key.as_ref().unwrap().revision, 10, "settled frame 10 is uploaded");
}

/// The Contour bar's corner styles and Bake, by name.
const CONTOUR_CONTROLS: [&str; 4] = ["Sharp", "Round", "Square", "Bake"];

/// The Contour bar shows with the Contour tool and a shape selected: Sharp, Round and Square set the
/// corner style (of a selected Contour at once, else of the next one), and Bake turns a Contour into
/// plain paths.
#[test]
fn the_contour_bar_sets_corners_and_bakes() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    let shown = |app: &mut VectorcraftApp| on_canvas(app, |rig| CONTOUR_CONTROLS.into_iter().filter(|n| rig.target(n).is_some()).collect::<Vec<_>>());

    // Only the Contour tool shows it.
    app.select_tool("selection");
    assert!(shown(&mut app).is_empty());
    app.select_tool("contour");
    assert_eq!(shown(&mut app), CONTOUR_CONTROLS);
    let offsets = |app: &VectorcraftApp| {
        let mut found = vec![];
        app.session.active().unwrap().doc.walk(|n| {
            if let Some(e) = n.appearance.effects.iter().find(|e| e.id == "path.offsetPath") {
                found.push(e.params["joins"].as_str().unwrap_or_default().to_string());
            }
        });
        found
    };

    // No Contour yet: Round is kept for the next one, and Bake does nothing.
    let steps = app.session.active().unwrap().history.undo.len();
    click(&mut app, "Round");
    assert_eq!(app.session.tool_options()["corners"], json!("round"));
    click(&mut app, "Bake");
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps, "nothing to bake");
    assert!(offsets(&app).is_empty());

    // A Contour made now has round corners; Square changes the selected Contour in place.
    app.session.execute("addon.contour.set", &json!({"offset": 8, "corners": "round"})).unwrap();
    assert_eq!(offsets(&app), ["round"]);
    click(&mut app, "Square");
    assert_eq!(offsets(&app), ["bevel"], "the selected Contour changed, none was added");

    // Bake: the live effect is gone and the art stays.
    click(&mut app, "Bake");
    assert!(offsets(&app).is_empty(), "baked");
}

/// Turns the wheel over the Contour bar's Distance by `notches`, one a frame (up positive), and leaves the wheel gesture
/// open until [`end_wheel`].
fn turn_distance(rig: &mut crate::tests::taskbar::Rig, notches: i32) {
    use craft::ui::testing::pointer::{moved, wheel_lines};
    for _ in 0..notches.abs() {
        let at = rig.fx.by_label("Distance").unwrap().center();
        rig.run_fired();
        rig.fx.frame(vec![moved(at), wheel_lines(notches.signum() as f32)]);
    }
    rig.fx.frame(vec![]);
}

/// Lets the gap that ends a wheel gesture pass.
fn end_wheel(rig: &mut crate::tests::taskbar::Rig) {
    rig.fx.advance(craft::behavior::GESTURE_GAP * 2.0).idle(3);
}

/// The Contour bar keeps its place while a wheel run over Distance grows the Contour under it, so the pointer stays over
/// the field, and hangs clear of the grown Contour after the run.
#[test]
fn the_contour_bar_stays_under_the_pointer_while_the_wheel_turns() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    app.select_tool("contour");
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        let place = rig.fx.by_label("Distance").unwrap().rect;
        turn_distance(rig, 8);
        assert_eq!(rig.fx.by_label("Distance").unwrap().rect, place, "the bar holds still during the run");
        end_wheel(rig);
        assert!(rig.target("Distance").unwrap().rect.top() < place.top(), "the bar clears the grown Contour after it");
    });
}

/// The canvas follows a wheel run over the Contour bar's Distance before the run ends: a Contour shows at once and grows
/// with each notch. The run is one undo step, and a run back to the distance it began with changes nothing.
#[test]
fn a_wheel_run_on_the_contour_distance_shows_on_the_canvas_as_it_turns() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    app.select_tool("contour");
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let mut found = vec![];
        st.doc.walk(|n| found.extend(n.appearance.effects.iter().find(|e| e.id == "path.offsetPath").map(|e| e.params["offset"].as_f64().unwrap())));
        (found, st.history.undo.len())
    };
    let steps = state(&app).1;
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        turn_distance(rig, 4);
        assert_eq!(state(&rig.app()), (vec![2.0], steps), "a new Contour shows before the run ends");
        end_wheel(rig);
        assert_eq!(state(&rig.app()), (vec![2.0], steps + 1), "the run is one undo step");

        rig.click("Distance");
        turn_distance(rig, 2);
        assert_eq!(state(&rig.app()), (vec![3.0], steps + 1), "the selected Contour grows, with none added");
        turn_distance(rig, -2);
        end_wheel(rig);
        assert_eq!(state(&rig.app()), (vec![2.0], steps + 1), "back at 2 pt, nothing changed");

        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(state(&rig.app()), (vec![], steps));
        rig.click("Distance");
        turn_distance(rig, 1);
        assert_eq!(state(&rig.app()).0, [0.5]);
        turn_distance(rig, -1);
        end_wheel(rig);
        assert_eq!(state(&rig.app()), (vec![], steps), "back at 0, no Contour is made");
    });
}

/// An arrow press during a wheel run commits the run and steps from its distance, even back to where the run began.
#[test]
fn a_step_during_a_contour_distance_wheel_run_can_return_to_its_start() {
    use egui::{Key, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    app.run("addon.contour.set", json!({"offset": 2.0, "corners": "sharp"})).unwrap();
    app.select_tool("contour");
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let mut found = vec![];
        st.doc.walk(|n| found.extend(n.appearance.effects.iter().find(|e| e.id == "path.offsetPath").map(|e| e.params["offset"].as_f64().unwrap())));
        (found, st.history.undo.len())
    };
    let steps = state(&app).1;
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        turn_distance(rig, 1);
        assert_eq!(state(&rig.app()), (vec![2.5], steps), "the wheel run previews before the step");
        rig.fx.key(Key::ArrowDown, Modifiers::NONE).settle();
        assert_eq!(state(&rig.app()), (vec![2.0], steps + 2), "the run and the step each add an undo step");
    });
}

/// Arrow presses in the Contour bar's Distance step on from the Contour the first press made, and a value typed for one
/// shape and not yet entered does not reach another shape.
#[test]
fn the_contour_distance_steps_the_contour_it_made_and_drops_a_draft_with_its_shape() {
    use egui::{Key, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let rect = |app: &mut VectorcraftApp, x: i32| {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 80, "height": 60})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 50), rect(&mut app, 200));
    app.select_tool("contour");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let offsets = |app: &VectorcraftApp| {
        let mut found = vec![];
        app.session.active().unwrap().doc.walk(|n| {
            if let Some(e) = n.appearance.effects.iter().find(|e| e.id == "path.offsetPath") {
                found.push(e.params["offset"].as_f64().unwrap());
            }
        });
        found
    };
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        for want in [0.5, 1.0] {
            rig.fx.key(Key::ArrowUp, Modifiers::NONE).settle();
            assert_eq!(offsets(&rig.app()), [want], "each press steps the one Contour");
        }
        rig.app().run("edit.undo", json!({})).unwrap();
        rig.app().run("edit.undo", json!({})).unwrap();
        rig.app().run("select.set", json!({"ids": [a]})).unwrap();
        rig.click("Distance");
        rig.fx.key(Key::A, Modifiers::COMMAND).type_text("3+").settle();
        rig.app().run("select.set", json!({"ids": [b]})).unwrap();
        rig.fx.settle();
        rig.fx.type_text("1").key(Key::Enter, Modifiers::NONE).settle();
        assert_eq!(offsets(&rig.app()), [1.0], "the other shape takes 1 pt, not 3+1");

        // Another shape selected while a run previews ends the run on the shape it began with.
        rig.app().run("edit.undo", json!({})).unwrap();
        rig.app().run("select.set", json!({"ids": [a]})).unwrap();
        rig.click("Distance");
        turn_distance(rig, 4);
        rig.app().run("select.set", json!({"ids": [b]})).unwrap();
        turn_distance(rig, 2);
        end_wheel(rig);
        let app = rig.app();
        assert_eq!(offsets(&app), [2.0], "the Contour of the first shape stays at 2 pt, and the other gets none");
        let doc = &app.session.active().unwrap().doc;
        let mut made = vec![];
        doc.walk(|n| made.extend(n.appearance.effects.iter().any(|e| e.id == "path.offsetPath").then_some(n.id)));
        let first = doc.bounds_of(&[vectorcraft_doc::NodeId(a)], false);
        assert_eq!(doc.bounds_of(&made, false), first, "the Contour stands over the first shape");
    });
}

/// A frame the render worker finished for `job`: white pixels of the job's size.
fn finished(job: &crate::render_worker::Job) -> crate::render_worker::Done {
    let img = vectorcraft_render::Rendered { width: job.w, height: job.h, pixels: vec![u32::MAX; job.w as usize * job.h as usize] };
    crate::render_worker::Done {
        key: job.key.clone(),
        doc: job.doc.clone(),
        opts: job.opts.clone(),
        img,
        ms: 40.0,
        moved: 0,
        reused: false,
        view_sized: false,
        deferred: false,
        contour_fallback: false,
    }
}

/// A job for the render worker to pan over a document of `doc`: a view at 100% moved by `(dx, dy)`
/// device pixels, in a 256×128 frame.
fn pan_job(doc: &std::sync::Arc<vectorcraft_doc::Document>, key: &CacheKey, (dx, dy): (f64, f64)) -> crate::render_worker::Job {
    crate::render_worker::Job {
        key: CacheKey { cx: 128.0 - dx, cy: 64.0 - dy, w: 256, h: 128, ..key.clone() },
        doc: doc.clone(),
        w: 256,
        h: 128,
        view: Affine::translate((dx, dy)),
        opts: vectorcraft_render::RenderOptions::default(),
        scope: vectorcraft_engine::file_access::ScopeHandle::capture(),
        effects: Default::default(),
        may_copy: true,
        may_keep: true,
        display: None,
    }
}

/// The document and the canvas key the render worker tests start from: rectangles on whole pixels.
fn pan_doc() -> (std::sync::Arc<vectorcraft_doc::Document>, CacheKey) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    for (x, color) in [(16, "#c02040"), (96, "#2040c0"), (176, "#20a040")] {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 16, "width": 64, "height": 96})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
    }
    app.canvas.worker_started = true;
    shapes(&mut app, &crate::testing::ui_context());
    let key = app.canvas.key.clone().expect("a frame was rendered");
    (app.session.active().unwrap().doc.clone(), CacheKey { zoom: 1.0, rot: 0.0, ppp: 1.0, pixel: None, ..key })
}

/// A pan by whole device pixels takes the pixels that stay on screen from the last frame: a mark
/// put in that frame moves with the pan, and the frame matches a whole render where the mark is not.
#[test]
fn a_whole_pixel_pan_copies_the_pixels_that_stay_on_screen() {
    keeping_color_settings(a_whole_pixel_pan);
}

fn a_whole_pixel_pan() {
    let (doc, key) = pan_doc();
    for pan in [(10.0, 0.0), (-10.0, 0.0), (0.0, 7.0), (0.0, -7.0), (-13.0, 5.0)] {
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        let first = render_job(&mut r, &mut kept, &pan_job(&doc, &key, (0.0, 0.0)));
        assert!(!first.reused, "the first frame renders whole");
        let k = kept.as_mut().and_then(|k| k.pixels.as_mut()).expect("the frame holds its pixels");
        // The middle of the frame, which stays on screen.
        k[(64 * 256 + 128) * 4..(64 * 256 + 128) * 4 + 4].copy_from_slice(&[1, 2, 3, 4]);
        let job = pan_job(&doc, &key, pan);
        let frame = render_job(&mut r, &mut kept, &job);
        assert!(frame.reused, "{pan:?}");
        let at = ((64 + pan.1 as i64) * 256 + 128 + pan.0 as i64) as usize * 4;
        let mut img = bytemuck::cast_slice::<u32, u8>(&frame.img.pixels).to_vec();
        assert_eq!(img[at..at + 4], [1, 2, 3, 4], "{pan:?}: the marked pixel moved with the art");
        let whole = vectorcraft_render::Renderer::new().render(&doc, 256, 128, job.view, &job.opts);
        img[at..at + 4].copy_from_slice(&whole.pixels[at..at + 4]);
        assert_eq!(img, whole.pixels, "{pan:?}: the same picture as a whole render");
    }
}

/// Wheel steps of part of a device pixel, at a zoom and center that put the document's origin between device pixels,
/// move the frame the render worker kept: every frame that may copy from the last one does.
#[test]
fn wheel_steps_of_part_of_a_pixel_move_the_kept_frame() {
    keeping_color_settings(|| {
        for rulers in [false, true] {
            for scaling in [1.0, 1.75] {
                wheel_steps_of_part_of_a_pixel(rulers, scaling);
            }
        }
    });
}

fn wheel_steps_of_part_of_a_pixel(rulers: bool, scaling: f64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.ui_scaling = scaling;
    app.ui.view.rulers = rulers;
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for x in [20, 160, 300] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 40, "width": 80, "height": 200})).unwrap();
    }
    app.canvas.worker_started = true;
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    {
        let v = app.view_mut().unwrap();
        let zoom = 1.37;
        let scale = f64::from(scaling as f32);
        if scaling != 1.0 {
            assert_ne!((zoom * scale) / scale, zoom, "the UI scaling round trip changes the canvas zoom");
        }
        v.zoom = zoom * scale;
        v.center = Point::new(200.3, 150.7);
    }
    app_step(&mut app, &ctx, vec![]);
    let (worker, jobs, done) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    app.canvas.last_ms = 50.0;
    let at = app.canvas_view().unwrap().rect.center();
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.3, -0.4),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::default(),
        source: egui::MouseWheelSource::Unknown,
    };
    let start = app.canvas_view().unwrap().center;
    let mut r = vectorcraft_render::Renderer::new();
    let (mut kept, mut copying) = (None, 0);
    for _ in 0..10 {
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), wheel.clone()]);
        while let Ok(job) = jobs.try_recv() {
            let may = job.may_copy && kept.is_some();
            let frame = render_job(&mut r, &mut kept, &job);
            copying += usize::from(may);
            if may {
                assert!(frame.reused, "each new frame of the pan copies the kept frame's pixels, rulers: {rulers}, UI scaling: {scaling}");
            }
            let (img, reused, deferred) = (frame.img, frame.reused, frame.deferred);
            done.send(crate::render_worker::Done {
                key: job.key,
                doc: job.doc,
                opts: job.opts,
                img,
                ms: 50.0,
                moved: 0,
                reused,
                view_sized: false,
                deferred,
                contour_fallback: frame.contour_fallback,
            })
            .unwrap();
        }
    }
    assert_ne!(app.canvas_view().unwrap().center, start, "the wheel pans the view");
    assert!(copying >= 3, "the pan asks for new frames: {copying}");
}

/// Pans by part of a device pixel, each from the view the last one settled on, move the document by whole device pixels
/// at the view's zoom and rotation, and the parts left over add up: after each step the document is within half a device
/// pixel of where the pans together put it. A change of more than the center is not a pan.
#[test]
fn pans_by_part_of_a_pixel_move_by_whole_device_pixels_and_add_up() {
    let rect = egui::Rect::from_min_size(pos2(10.5, 7.25), vec2(640.0, 480.0));
    for (zoom, rotation, ppp) in [(1.37, 0.0, 1.0), (0.613, 30.0, 2.0), (7.9, -75.0, 1.25)] {
        let start = CanvasView::new(rect, Point::new(203.17, -48.6), zoom).rotation(rotation);
        let origin = |v: &CanvasView| v.affine() * Point::ZERO;
        let (mut view, mut owed) = (start, (0.0, 0.0));
        // Each step moves the document 0.3 points right and 0.45 points up on screen.
        let step = vec2(0.3, -0.45);
        for n in 1..=12 {
            let mut next = view;
            next.center = view.center - view.unmap_vec(step);
            let (shown, left) = super::pan_step(view, next, owed, ppp).expect("a pan");
            let ppp = f64::from(ppp);
            let (a, b) = (origin(&view), origin(&shown));
            let wanted = origin(&start) + craft_geom::Vec2::new(f64::from(step.x), f64::from(step.y)) * f64::from(n);
            for (from, to, want) in [(a.x, b.x, wanted.x), (a.y, b.y, wanted.y)] {
                let moved = (to - from) * ppp;
                assert!((moved - moved.round()).abs() < 1e-6, "{zoom} {rotation}° step {n}: moved {moved} device pixels");
                assert!(((to - want) * ppp).abs() <= 0.5 + 1e-6, "{zoom} {rotation}° step {n}: {} device pixels short", (want - to) * ppp);
            }
            assert_eq!((shown.zoom, shown.rotation, shown.rect), (start.zoom, start.rotation, start.rect));
            (view, owed) = (shown, left);
        }
        let mut zoomed = view;
        zoomed.zoom = zoom * 1.1;
        assert_eq!(super::pan_step(view, zoomed, owed, ppp), None, "a zoom is not a pan");
    }
}

/// A drag (a button held) sets where the view goes: each pass's view stays within half a device pixel of the view the
/// drag asked for, however many passes it lasts, and moves by whole device pixels from the last one.
#[test]
fn a_drag_s_views_stay_within_half_a_pixel_of_the_pointer() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 480.0));
    let start = CanvasView::new(rect, Point::new(100.0, 80.0), 1.37);
    let mut rest = Some(super::PanRest::none(start, 1.0));
    for n in 1..=20 {
        // The drag asks for the view at its press moved 0.35 points a pass.
        let mut asked = start;
        asked.center = start.center - start.unmap_vec(vec2(0.35, 0.35) * n as f32);
        let last = rest.unwrap().view;
        let (view, next) = super::settled_on_device_pixels(rest, asked, false);
        let [a, b, c] = [last, view, asked].map(|v| v.affine() * Point::ZERO);
        for (from, to, want) in [(a.x, b.x, c.x), (a.y, b.y, c.y)] {
            assert!(((to - from) - (to - from).round()).abs() < 1e-6, "pass {n}: whole pixels from the last view");
            assert!((to - want).abs() <= 0.5 + 1e-6, "pass {n}: {} device pixels from the drag", want - to);
        }
        rest = next;
    }
}

/// A drag's rounding is not owed to the pans after it: a drag by 0.4 device pixels leaves the view where it was and
/// nothing owed, so a later step of 0.2 device pixels does not move the view either.
#[test]
fn a_drag_leaves_nothing_owed_to_later_pans() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 480.0));
    let start = CanvasView::new(rect, Point::new(100.0, 80.0), 1.0);
    let mut asked = start;
    asked.center = start.center - start.unmap_vec(vec2(0.4, 0.0));
    let (view, rest) = super::settled_on_device_pixels(Some(super::PanRest::none(start, 1.0)), asked, false);
    assert_eq!(view.center, start.center, "a drag by 0.4 device pixels rounds to no move");
    assert_eq!(rest.map(|rest| rest.owed), Some((0.0, 0.0)), "the drag leaves nothing owed");
    let mut stepped = view;
    stepped.center = view.center - view.unmap_vec(vec2(0.2, 0.0));
    let (after, _) = super::settled_on_device_pixels(rest, stepped, true);
    assert_eq!(after.center, view.center, "a step of 0.2 device pixels alone does not move the view");
}

/// A drag pass that leaves the view where it was clears what earlier pans left owed, so a later step of 0.2 device
/// pixels after 0.4 owed does not move the view by a whole pixel.
#[test]
fn a_drag_that_leaves_the_view_in_place_clears_what_is_owed() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 480.0));
    let start = CanvasView::new(rect, Point::new(100.0, 80.0), 1.0);
    let owing = super::PanRest { owed: (0.4, 0.0), ..super::PanRest::none(start, 1.0) };
    let (view, rest) = super::settled_on_device_pixels(Some(owing), start, false);
    assert_eq!(view, start, "the drag keeps the view");
    assert_eq!(rest.map(|rest| rest.owed), Some((0.0, 0.0)), "the drag leaves nothing owed");
    let mut stepped = view;
    stepped.center = view.center - view.unmap_vec(vec2(0.2, 0.0));
    let (after, _) = super::settled_on_device_pixels(rest, stepped, true);
    assert_eq!(after.center, view.center, "a step of 0.2 device pixels alone does not move the view");
    // A pass that carries the rest keeps what is owed when the view stays where it was.
    let (_, kept) = super::settled_on_device_pixels(Some(owing), start, true);
    assert_eq!(kept.map(|rest| rest.owed), Some((0.4, 0.0)), "a carrying pass keeps what is owed");
}

/// Steps a tool takes from where the view was (a drag's autoscroll, the Hand's glide) keep the parts of a pixel they
/// leave: after each pass the view is within half a device pixel of all the steps together.
#[test]
fn a_tool_s_steps_keep_the_parts_of_a_pixel_they_leave() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 480.0));
    let start = CanvasView::new(rect, Point::new(100.0, 80.0), 1.37);
    let mut rest = Some(super::PanRest::none(start, 1.25));
    for n in 1..=12 {
        let last = rest.unwrap().view;
        // Each pass the tool moves the view it was given 2.4 device pixels left.
        let mut asked = last;
        asked.center = last.center - last.unmap_vec(vec2(-2.4 / 1.25, 0.0));
        let (view, next) = super::settled_on_device_pixels(rest, asked, true);
        let moved = (view.affine() * Point::ZERO).x - (start.affine() * Point::ZERO).x;
        assert!((moved * 1.25 + 2.4 * f64::from(n)).abs() <= 0.5 + 1e-5, "pass {n}: moved {} device pixels", moved * 1.25);
        rest = next;
    }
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

/// An established Hand drag moves the displayed artwork on its input pass, even while the render
/// worker still owes the frame for the new view.
#[test]
fn a_hand_move_reprojects_the_artwork_in_its_own_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 140, "y": 100, "width": 40, "height": 30})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("hand");
    app.canvas.worker_started = true;
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0));
        let out = crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
        let tex = app.canvas.texture.as_ref().expect("artwork texture").id();
        flat_shapes(out.shapes)
            .into_iter()
            .find_map(|shape| match shape {
                Shape::Mesh(mesh) if mesh.texture_id == tex => Some(mesh.calc_bounds()),
                _ => None,
            })
            .expect("artwork in the frame")
    };
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let pointer = app.canvas_view().expect("canvas view").rect.center();
    let before = frame(&mut app, vec![egui::Event::PointerMoved(pointer), press(pointer, true)]);
    let (worker, _jobs, _done) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    app.canvas.last_ms = 50.0;

    let motion = vec2(36.0, -20.0);
    let moved = frame(&mut app, vec![egui::Event::PointerMoved(pointer + motion)]);
    let painted_motion = moved.center() - before.center();
    assert!((painted_motion - motion).length() < 1.0, "the held move reaches the artwork this pass: {painted_motion:?}");
}

#[test]
fn a_hand_move_reprojects_text_threads_with_the_artwork() {
    let mut app = drag_app();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let a = app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 110, "height": 60}})).unwrap()["id"].clone();
    app.run("text.thread.add", json!({"from": a, "at": [230, 175]})).unwrap();
    app.ui.view.edges = true;
    app.ui.view.text_threads = true;
    app.select_tool("hand");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        painted_points(&mut app, &ctx, vec![]);
    }
    let view = app.canvas_view().expect("canvas view");
    let pointer = view.rect.center();
    let ends = thread_overlays(&app, view.zoom)
        .into_iter()
        .find_map(|overlay| match overlay {
            Overlay::Line { a, b, .. } => Some([view.to_screen(a), view.to_screen(b)]),
            _ => None,
        })
        .expect("visible text thread");
    let before = painted_points(&mut app, &ctx, vec![egui::Event::PointerMoved(pointer), press(pointer, true)]);
    let motion = vec2(36.0, -20.0);
    let after = painted_points(&mut app, &ctx, vec![egui::Event::PointerMoved(pointer + motion)]);
    for end in ends {
        assert!(before.iter().any(|p| p.distance(end) < 1.0), "the text thread is painted at its original position");
        assert!(after.iter().any(|p| p.distance(end + motion) < 1.0), "the text thread moves in the same frame as the artwork");
    }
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

/// A fit the app asks for after a pan by parts of a device pixel, at the zoom the pan kept, puts the view at the fitted
/// center exactly: the pan's leftover part of a pixel does not round it.
#[test]
fn a_fit_after_a_pan_by_part_of_a_pixel_keeps_its_exact_center() {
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
    let fitted = app.canvas_view().unwrap();
    let at = fitted.rect.center();
    // The pans start from a view whose document origin is between device pixels of the fitted one.
    {
        let v = app.view_mut().unwrap();
        v.center = Point::new(v.center.x + 0.37, v.center.y + 0.21);
    }
    step(&mut app, vec![]);
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.3, -0.45),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::default(),
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..3 {
        step(&mut app, vec![egui::Event::PointerMoved(at), wheel.clone()]);
    }
    let panned = app.canvas_view().unwrap();
    assert_ne!(panned.center, fitted.center, "the wheel pans the view");
    assert_eq!(panned.zoom, fitted.zoom, "the pan keeps the zoom");
    assert!(app.view().unwrap().pan_rest.is_some(), "the pan keeps a rest");
    app.view_mut().unwrap().fitted = false;
    step(&mut app, vec![]);
    let refit = app.canvas_view().unwrap();
    assert_eq!(refit.zoom, fitted.zoom, "the fit gives the same zoom");
    let (got, want) = (refit.affine() * Point::ZERO, fitted.affine() * Point::ZERO);
    assert!((got.x - want.x).abs() < 1e-6 && (got.y - want.y).abs() < 1e-6, "the fit is not rounded: {got:?}, fitted at {want:?}");
}

/// Installing, replacing or removing a plug-in draws a document with a plug-in effect again, and a
/// pan from the frame drawn before the change renders whole instead of copying its pixels. The key
/// of a document without a plug-in effect does not follow the plug-ins. The other tests share the
/// plug-in registry, and the plug-in is removed after.
#[test]
fn a_plug_in_change_draws_the_document_s_plug_in_effects_again() {
    keeping_color_settings(a_plug_in_change);
}

fn a_plug_in_change() {
    use vectorcraft_plugins::wat as tpl;
    let id = "test.canvas.redraw";
    let module = vectorcraft_format::base64_encode(&wat::parse_str(tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1)).unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("plugin.install", json!({"dataBase64": module})).unwrap();
    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 16, "y": 16, "width": 64, "height": 96})).unwrap()["id"].clone();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    // Other keys' fields (placed documents' bitmaps) follow what other tests do; this one's don't.
    let plugins = |app: &VectorcraftApp| app.canvas.key.as_ref().expect("a frame was rendered").plugins;
    let plain = plugins(&app);
    app.run("plugin.install", json!({"dataBase64": module})).unwrap();
    shapes(&mut app, &ctx);
    assert_eq!(plugins(&app), plain, "no plug-in effect, so nothing to draw again");
    app.run("effect.apply", json!({"effect": vectorcraft_plugins::effect::effect_id(id), "ids": [rect]})).unwrap();
    shapes(&mut app, &ctx);
    let before = app.canvas.key.clone().expect("a frame was rendered");
    app.run("plugin.install", json!({"dataBase64": module})).unwrap();
    shapes(&mut app, &ctx);
    let after = plugins(&app);
    assert_ne!(after, before.plugins, "drawn again once the plug-in was replaced");
    // The worker's frame from before the change gives no pixels to the next pan.
    let doc = app.session.active().unwrap().doc.clone();
    let at_100 = CacheKey { zoom: 1.0, rot: 0.0, ppp: 1.0, pixel: None, ..before };
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&doc, &at_100, (0.0, 0.0)));
    let pan = pan_job(&doc, &CacheKey { plugins: after, ..at_100.clone() }, (10.0, 0.0));
    assert!(!render_job(&mut r, &mut kept, &pan).reused, "copied from the frame before the change");
    app.run("plugin.remove", json!({"id": id})).unwrap();
    shapes(&mut app, &ctx);
    assert_ne!(plugins(&app), after, "drawn again once the plug-in was removed");
}

/// Installing, replacing or removing a plug-in draws a document again when its only plug-in effect
/// is in the file of a placed document, and a pan from the frame drawn before the change renders
/// whole instead of copying its pixels. The other tests share the plug-in registry, and the
/// plug-in is removed after.
#[test]
fn a_plug_in_change_draws_a_placed_document_s_plug_in_effects_again() {
    keeping_color_settings(a_plug_in_change_in_a_placed_document);
}

fn a_plug_in_change_in_a_placed_document() {
    use vectorcraft_plugins::wat as tpl;
    let id = "test.canvas.placed-redraw";
    let module = vectorcraft_format::base64_encode(&wat::parse_str(tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1)).unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("plugin.install", json!({"dataBase64": module})).unwrap();
    // The placed file: a rectangle with the plug-in effect.
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 70, "height": 40})).unwrap();
    let rect = src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 70, "height": 40})).unwrap()["id"].clone();
    src.execute("effect.apply", &json!({"effect": vectorcraft_plugins::effect::effect_id(id), "ids": [rect]})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-plugins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("badge.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    app.session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [100, 60]})).unwrap();
    let mut own = false;
    app.session.active().unwrap().doc.walk(|n| own |= vectorcraft_render::effects::has_plugin_effect(n));
    assert!(!own, "the document's own art has no plug-in effect");
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    let plugins = |app: &VectorcraftApp| app.canvas.key.as_ref().expect("a frame was rendered").plugins;
    let before = app.canvas.key.clone().expect("a frame was rendered");
    app.run("plugin.install", json!({"dataBase64": module})).unwrap();
    shapes(&mut app, &ctx);
    let after = plugins(&app);
    assert_ne!(after, before.plugins, "drawn again once the plug-in used in the placed file was replaced");
    // The worker's frame from before the change gives no pixels to the next pan.
    let doc = app.session.active().unwrap().doc.clone();
    let at_100 = CacheKey { zoom: 1.0, rot: 0.0, ppp: 1.0, pixel: None, ..before };
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&doc, &at_100, (0.0, 0.0)));
    let pan = pan_job(&doc, &CacheKey { plugins: after, ..at_100.clone() }, (10.0, 0.0));
    assert!(!render_job(&mut r, &mut kept, &pan).reused, "copied from the frame before the change");
    app.run("plugin.remove", json!({"id": id})).unwrap();
    shapes(&mut app, &ctx);
    assert_ne!(plugins(&app), after, "drawn again once the plug-in used in the placed file was removed");
    std::fs::remove_dir_all(&dir).ok();
}

/// Adding a missing font redraws the whole canvas in the next frame, makes the placed document's
/// bitmap again, and changes the placed type's pixels once that bitmap arrives. This test runs in
/// its own process because fonts are shared by the whole process.
#[test]
fn a_font_change_draws_a_document_showing_a_placed_document_again() {
    if !crate::testing::in_own_process("canvas::tests::a_font_change_draws_a_document_showing_a_placed_document_again") {
        return;
    }
    keeping_color_settings(a_font_change_with_a_placed_document);
}

fn a_font_change_with_a_placed_document() {
    // The placed file draws in a substitute until its requested font is available.
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 70, "height": 40})).unwrap();
    src.execute("text.create", &json!({"x": 5, "y": 30, "text": "Card", "font": "Placedredraw Sans", "size": 30})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-fonts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    app.session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [100, 60]})).unwrap();
    let mut own = false;
    app.session.active().unwrap().doc.walk(|n| own |= matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)));
    assert!(!own, "the document's own art has no type");
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    // Keep the canvas picture as the texture uploads replace or patch it.
    let apply = |app: &VectorcraftApp, mut delta: egui::TexturesDelta, picture: &mut Option<egui::ColorImage>| {
        let tex = app.canvas.texture.as_ref().map(|t| t.id());
        let updates = tex.and_then(|t| delta.set.get(&t));
        let uploaded = updates.is_some_and(|updates| !updates.is_empty());
        let whole = updates.and_then(|updates| updates.last()).is_some_and(|d| d.pos.is_none());
        if let Some(updates) = updates {
            for update in updates {
                let egui::ImageData::Color(image) = &update.image;
                if let Some([x, y]) = update.pos {
                    let picture = picture.as_mut().expect("a canvas image precedes its patches");
                    assert!(x + image.size[0] <= picture.size[0] && y + image.size[1] <= picture.size[1]);
                    for row in 0..image.size[1] {
                        let start = (y + row) * picture.size[0] + x;
                        let source = row * image.size[0];
                        picture.pixels[start..start + image.size[0]].copy_from_slice(&image.pixels[source..source + image.size[0]]);
                    }
                } else {
                    *picture = Some(image.as_ref().clone());
                }
            }
        }
        delta.clear();
        (uploaded, whole)
    };
    // The placed document's bitmap arrives from another thread and draws the canvas again; then a
    // frame draws nothing.
    let settle = |app: &mut VectorcraftApp, picture: &mut Option<egui::ColorImage>| {
        for _ in 0..20 {
            vectorcraft_testkit::wait_until("the placed document's bitmap", || !vectorcraft_render::placed_document::busy());
            let (_, delta) = frame_output(app, &ctx);
            if !apply(app, delta, picture).0 {
                return;
            }
        }
        panic!("the canvas did not settle within 20 frames");
    };
    let mut picture = None;
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(apply(&app, delta, &mut picture).1, "the first frame renders all of it");
    settle(&mut app, &mut picture);
    let before_pixels = picture.as_ref().expect("the canvas has a picture").pixels.clone();
    // The canvas picture holds the art over transparent pixels: the type is its opaque pixels.
    let inked = |pixels: &[egui::Color32]| pixels.iter().filter(|p| p.a() >= 128).count();
    let ink_before = inked(&before_pixels);
    let before = app.canvas.key.as_ref().expect("a frame was rendered").fonts;
    let made = vectorcraft_render::placed_document::generation();
    // Inter's outlines, which differ from the substitute's.
    let font = vectorcraft_text::test_fonts::named_copy(true, ("Placedredraw Sans", "Regular", "Version 1.000", "PlacedredrawSans-Regular"));
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font.expect("the test font builds")), 1, "the font is new");
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(apply(&app, delta, &mut picture).1, "the frame after the font was added renders all of it");
    let after = app.canvas.key.as_ref().expect("a frame was rendered").fonts;
    assert_ne!(after, before, "drawn again once a font was added");
    settle(&mut app, &mut picture);
    assert!(vectorcraft_render::placed_document::generation() > made, "the placed document's bitmap is made again");
    // The glyphs of "Card" at 30 pt cover thousands of pixels; a frame drawn without the new
    // bitmap differs from the one before in a few dozen at most.
    let changed = picture.as_ref().expect("the canvas has a picture").pixels.iter().zip(&before_pixels).filter(|(a, b)| a != b).count();
    assert!(changed > 1000, "the placed type draws in the font that was added: {changed} pixels changed");
    // The two faces draw "Card" with ink of a similar area.
    let ink_after = inked(&picture.as_ref().expect("the canvas has a picture").pixels);
    assert!(ink_before > 300, "the substitute draws the type: {ink_before} inked pixels");
    assert!(ink_after * 2 >= ink_before, "the replacement keeps the type: {ink_after} inked pixels after, {ink_before} before");
    std::fs::remove_dir_all(&dir).ok();
}

/// A frame does not copy from the last one when the view moves by part of a pixel or over half the
/// frame, when copying is not allowed, or when a listed key field, render option, zoom, rotation,
/// canvas size or device scale differs. Each such frame has the job's size. The session test
/// compares such frames with a fresh render pixel by pixel.
#[test]
fn a_frame_renders_whole_when_anything_but_a_whole_pixel_pan_changed() {
    keeping_color_settings(a_frame_renders_whole);
}

fn a_frame_renders_whole() {
    let (doc, key) = pan_doc();
    let other_opts = |f: &dyn Fn(&mut vectorcraft_render::RenderOptions)| {
        let mut job = pan_job(&doc, &key, (10.0, 0.0));
        f(&mut job.opts);
        job
    };
    let other_key = |f: &dyn Fn(&mut CacheKey)| {
        let mut job = pan_job(&doc, &key, (10.0, 0.0));
        f(&mut job.key);
        job
    };
    let mut other_doc = (*doc).clone();
    other_doc.layers.clear();
    let scaled = {
        let mut job = pan_job(&doc, &key, (10.0, 0.0));
        job.key.zoom = 2.0;
        job.view = Affine::translate((10.0, 0.0)) * Affine::scale(2.0);
        job
    };
    let turned = {
        let mut job = pan_job(&doc, &key, (10.0, 0.0));
        job.key.rot = 30.0;
        job.view = Affine::translate((10.0, 0.0)) * Affine::rotate(30f64.to_radians());
        job
    };
    let resized = {
        let mut job = pan_job(&doc, &key, (10.0, 0.0));
        (job.key.w, job.w) = (200, 200);
        job
    };
    let denser = other_key(&|k| k.ppp = 2.0);
    let not_allowed = crate::render_worker::Job { may_copy: false, ..pan_job(&doc, &key, (10.0, 0.0)) };
    let cases: Vec<(&str, crate::render_worker::Job)> = vec![
        ("part of a pixel across", pan_job(&doc, &key, (10.5, 0.0))),
        ("part of a pixel down", pan_job(&doc, &key, (0.0, 0.25))),
        ("too far to keep half", pan_job(&doc, &key, (250.0, 0.0))),
        ("zoom", scaled),
        ("rotation", turned),
        ("canvas size", resized),
        ("device scale", denser),
        ("not allowed", not_allowed),
        ("document", other_key(&|k| k.doc += 1)),
        ("revision", crate::render_worker::Job { doc: std::sync::Arc::new(other_doc), ..other_key(&|k| k.revision += 1) }),
        ("interaction", other_key(&|k| k.interacting = true)),
        ("outline key", other_key(&|k| k.outline = true)),
        ("Pixel Preview", other_key(&|k| k.pixel = Some([0, 0, 256, 128]))),
        ("placed bitmaps", other_key(&|k| k.placed += 1)),
        ("plug-ins", other_key(&|k| k.plugins += 1)),
        ("fonts", other_key(&|k| k.fonts += 1)),
        ("outline", other_opts(&|o| o.outline = true)),
        ("proof", other_opts(&|o| o.proof = Some(Default::default()))),
        ("overprint preview", other_opts(&|o| o.overprint_preview = true)),
        ("rich black", other_opts(&|o| o.rich_black = true)),
        ("trim", other_opts(&|o| o.trim = true)),
        ("anti-alias", other_opts(&|o| o.anti_alias = vectorcraft_render::AntiAlias::None)),
        ("smooth images", other_opts(&|o| o.smooth_images = false)),
        ("opacity mask view", other_opts(&|o| o.mask_view = Some(vectorcraft_doc::NodeId(1)))),
    ];
    let mut copied = vec![];
    for (name, job) in cases {
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        render_job(&mut r, &mut kept, &pan_job(&doc, &key, (0.0, 0.0)));
        let frame = render_job(&mut r, &mut kept, &job);
        if frame.reused {
            copied.push(name);
        }
        let whole = vectorcraft_render::Renderer::new().render(&job.doc, job.w, job.h, job.view, &job.opts);
        assert_eq!((frame.img.width, frame.img.height), (whole.width, whole.height), "{name}");
    }
    assert!(copied.is_empty(), "copied from the last frame: {copied:?}");
}

/// The worker keeps a frame only when a later one can copy from it: a frame that does not allow
/// keeping, a frame over the limit and a frame that drew a raster from before its object moved are
/// not kept. A frame that may not copy can still be kept.
#[test]
fn the_render_worker_keeps_one_frame_up_to_its_limit() {
    keeping_color_settings(the_render_worker_keeps_one_frame);
}

fn the_render_worker_keeps_one_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 16, "y": 16, "width": 64, "height": 64})).unwrap()["id"].clone();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("object.move", json!({"dx": 8, "dy": 0})).unwrap();
    let after = app.session.active().unwrap().doc.clone();
    let (_, key) = pan_doc();
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&before, &key, (0.0, 0.0)));
    assert!(kept.is_some(), "kept");
    let mut moved = pan_job(&after, &CacheKey { revision: key.revision + 1, interacting: true, ..key.clone() }, (0.0, 0.0));
    moved.opts.interacting = true;
    let frame = render_job(&mut r, &mut kept, &moved);
    assert!(frame.moved > 0, "the shadow drew from the raster made before the move");
    let mut wrong = vec![];
    if kept.is_some() {
        wrong.push("a frame that drew a raster from before its object moved");
    }

    let (doc, key) = pan_doc();
    render_job(&mut r, &mut kept, &pan_job(&doc, &key, (0.0, 0.0)));
    assert!(kept.is_some(), "kept");
    let off = crate::render_worker::Job { may_keep: false, ..pan_job(&doc, &key, (0.0, 0.0)) };
    render_job(&mut r, &mut kept, &off);
    if kept.is_some() {
        wrong.push("a frame that does not allow keeping");
    }
    let whole = crate::render_worker::Job { may_copy: false, ..pan_job(&doc, &key, (0.0, 0.0)) };
    render_job(&mut r, &mut kept, &whole);
    assert!(kept.is_some(), "a frame that may not copy is kept");
    let mut big = pan_job(&doc, &key, (0.0, 0.0));
    (big.key.w, big.key.h, big.w, big.h) = (4097, 4097, 4097, 4097);
    render_job(&mut r, &mut kept, &big);
    if kept.is_some() {
        wrong.push("a frame over 64 MiB");
    }
    assert!(wrong.is_empty(), "kept: {wrong:?}");
}

/// Through a pan, an edit, an undo, a zoom, a resize, a view mode and a color setting, each frame the
/// worker renders whole matches a fresh render, and each copied frame is within one level of it.
#[test]
fn worker_frames_match_a_fresh_render_through_a_session() {
    keeping_color_settings(worker_frames_match_a_fresh_render);
}

fn worker_frames_match_a_fresh_render() {
    let (doc, key) = pan_doc();
    let mut edited = (*doc).clone();
    edited.layers.reverse();
    let edited = std::sync::Arc::new(edited);
    let pan = |at: (f64, f64)| pan_job(&doc, &key, at);
    let changed = |f: &dyn Fn(&mut crate::render_worker::Job)| {
        let mut job = pan((4.5, -4.0));
        f(&mut job);
        job
    };
    let steps: Vec<(&str, crate::render_worker::Job, bool)> = vec![
        ("still", pan((0.0, 0.0)), false),
        ("pan", pan((10.0, 0.0)), true),
        ("pan back", pan((3.0, -4.0)), true),
        ("part of a pixel", pan((3.5, -4.0)), false),
        ("whole again", pan((4.5, -4.0)), true),
        ("settled", changed(&|j| j.may_copy = false), false),
        ("pan after settling", pan((5.5, -4.0)), true),
        ("back before the edit", pan((4.5, -4.0)), true),
        (
            "edit",
            changed(&|j| {
                j.doc = edited.clone();
                j.key.revision += 1;
            }),
            false,
        ),
        ("undo", pan((4.5, -4.0)), false),
        (
            "zoom",
            changed(&|j| {
                j.key.zoom = 2.0;
                j.view = Affine::translate((4.5, -4.0)) * Affine::scale(2.0);
            }),
            false,
        ),
        (
            "resize",
            changed(&|j| {
                (j.key.w, j.key.h, j.w, j.h) = (200, 100, 200, 100);
            }),
            false,
        ),
        (
            "outline",
            changed(&|j| {
                j.key.outline = true;
                j.opts.outline = true;
            }),
            false,
        ),
        (
            "rich black",
            changed(&|j| {
                j.key.rich_black = true;
                j.opts.rich_black = true;
            }),
            false,
        ),
        ("setting back", pan((4.5, -4.0)), false),
        ("first pan after the setting", pan((5.5, -4.0)), false),
        ("next pan", pan((6.5, -4.0)), true),
    ];
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    for (name, job, copies) in steps {
        let frame = render_job(&mut r, &mut kept, &job);
        assert_eq!(frame.reused, copies, "{name}");
        let whole = vectorcraft_render::Renderer::new().render(&job.doc, job.w, job.h, job.view, &job.opts);
        let pixels: &[u8] = bytemuck::cast_slice(&frame.img.pixels);
        if copies {
            let off = pixels.iter().zip(&whole.pixels).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(off.is_some_and(|d| d <= 1), "{name}: {off:?}");
        } else {
            assert!(pixels == whole.pixels.as_slice(), "{name}");
        }
    }
}

/// [`keeping_color_settings`] with the fonts held steady: a drag's layers are rendered again when
/// the fonts change, and the background scan of the installed fonts changes them once.
fn keeping_fonts_and_color_settings(test: fn()) {
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    keeping_color_settings(test);
}

/// A document for the render worker's drag tests, 256 × 128 pt: a gray backdrop, a red rectangle,
/// a blue one at half opacity, and in a second layer above, a green one; the ids of the red, blue
/// and green rectangles.
fn drag_doc() -> (vectorcraft_doc::Document, [vectorcraft_doc::NodeId; 3]) {
    use vectorcraft_color::{Color, Paint};
    let add = |d: &mut vectorcraft_doc::Document, layer, r: craft_geom::Rect, color: Color| {
        let id = d.alloc_id();
        let n = Node::path(id, craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 1.0));
        d.insert(Some(layer), usize::MAX, n).unwrap()
    };
    let tall = |x: f64| craft_geom::Rect::new(x, 16.0, x + 64.0, 112.0);
    let mut d = vectorcraft_doc::Document::new(256.0, 128.0);
    let bottom = d.layers[0].id;
    add(&mut d, bottom, craft_geom::Rect::new(0.0, 0.0, 256.0, 128.0), Color::rgb(0.8, 0.8, 0.8));
    let red = add(&mut d, bottom, tall(16.0), Color::rgb(0.9, 0.1, 0.1));
    let blue = add(&mut d, bottom, tall(96.0), Color::rgb(0.1, 0.2, 0.9));
    d.node_mut(blue).unwrap().opacity = 0.5;
    let top = d.add_layer(Some("Top"));
    let green = add(&mut d, top, tall(176.0), Color::rgb(0.1, 0.7, 0.2));
    (d, [red, blue, green])
}

/// `doc` with each of `ids` moved by `by` points.
fn moved_in(doc: &vectorcraft_doc::Document, ids: &[vectorcraft_doc::NodeId], by: (f64, f64)) -> std::sync::Arc<vectorcraft_doc::Document> {
    let mut d = doc.clone();
    for &id in ids {
        d.node_mut(id).unwrap().transform(Affine::translate(by), false);
    }
    std::sync::Arc::new(d)
}

/// A job for the render worker of a frame of a tool's drag over `doc` at `revision`: [`pan_job`]
/// at `pan`, while interacting and dragging. The pan puts the art's edges between device pixels.
fn drag_job(doc: &std::sync::Arc<vectorcraft_doc::Document>, key: &CacheKey, revision: u64, pan: (f64, f64)) -> crate::render_worker::Job {
    let mut job = pan_job(doc, &CacheKey { revision, interacting: true, dragging: true, ..key.clone() }, pan);
    (job.opts.interacting, job.opts.dragging) = (true, true);
    job
}

/// The whole frames and the layers of moved objects [`render_job`] renders for `job`, a frame of a
/// drag of `ids`, whether the frame counts as copied, and how far its pixels are from a fresh
/// render of the job, at most: first those the moved objects leave clear or cover with opaque art,
/// then those they cover with translucent art or an antialiased edge.
fn drag_step(
    r: &mut vectorcraft_render::Renderer,
    kept: &mut Option<crate::canvas::KeptFrame>,
    job: &crate::render_worker::Job,
    ids: &[vectorcraft_doc::NodeId],
) -> (usize, usize, bool, [u8; 2]) {
    let counts = || (super::raster::WHOLE_RENDERS.get(), super::raster::LAYER_RENDERS.get());
    let before = counts();
    let frame = render_job(r, kept, job);
    let after = counts();
    let whole = vectorcraft_render::Renderer::new().render(&job.doc, job.w, job.h, job.view, &job.opts);
    let pixels: &[u8] = bytemuck::cast_slice(&frame.img.pixels);
    assert_eq!(pixels.len(), whole.pixels.len(), "the frame's size");
    let others = job.doc.layers.iter().filter_map(|l| l.children()).flatten().map(|n| n.id).filter(|id| !ids.contains(id));
    let alone = vectorcraft_render::RenderOptions { hidden: others.collect(), ..job.opts.clone() };
    let moved = vectorcraft_render::Renderer::new().render(&job.doc, job.w, job.h, job.view, &alone);
    let mut off = [0; 2];
    for ((a, b), m) in pixels.as_chunks::<4>().0.iter().zip(whole.pixels.as_chunks::<4>().0).zip(moved.pixels.as_chunks::<4>().0) {
        let most = &mut off[usize::from((1..255).contains(&m[3]))];
        *most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).fold(*most, u8::max);
    }
    (after.0 - before.0, after.1 - before.1, frame.reused, off)
}

/// Checks `off`, from [`drag_step`]: the pixels match a fresh render, or are within two levels of it
/// where the moved objects are translucent or have an antialiased edge.
fn assert_matches_a_fresh_render(off: [u8; 2], frame: &str) {
    assert_eq!(off[0], 0, "{frame}: levels from a fresh render where the moved art is clear or opaque");
    assert!(off[1] <= 2, "{frame}: {} levels from a fresh render where the moved art is translucent", off[1]);
}

/// The layer of moved art holds the part of it within the frame and an eighth of the frame round
/// it. There is none for art farther away, or where the frame and the part together are over the
/// most bytes kept: on a 3840 × 2160 frame, art that fills the frame gets one, and art that reaches
/// past the frame on every side does not.
#[test]
fn a_drag_layer_and_its_frame_together_stay_within_the_bytes_kept() {
    use super::raster::drag_part;

    assert_eq!(drag_part(80, 64, [-20, -20, 100, 84]), Some([-10, -8, 90, 72]), "cut to the margin");
    assert_eq!(drag_part(80, 64, [91, 0, 100, 64]), None, "past the margin");
    assert_eq!(drag_part(3840, 2160, [0, 0, 3840, 2160]), Some([0, 0, 3840, 2160]), "fills the frame");
    assert_eq!(drag_part(3840, 2160, [-500, -500, 4340, 2660]), None, "over the most bytes kept");
}

/// A drag that only moves flat art renders the canvas once, at its first frame on the render
/// worker: the frame without the moved rectangle and the rectangle on its own. Each later frame
/// draws that rectangle over that frame where it has moved to, without rendering: within two levels
/// of a fresh render where the rectangle draws, which is at half opacity and has edges between device
/// pixels, and the same as a fresh render elsewhere.
/// A frame where it shows under the rectangle of the layer above renders whole, and the frames
/// after it draw from the layers again. The frame after the drag renders whole, as a fresh
/// renderer draws it. An infinite canvas, whose whole frames also fill tiles, does the same.
#[test]
fn a_drag_that_only_moves_flat_art_renders_the_canvas_once() {
    keeping_fonts_and_color_settings(a_drag_renders_once);
}

fn a_drag_renders_once() {
    for canvas in [vectorcraft_doc::CanvasKind::Standard, vectorcraft_doc::CanvasKind::Infinite] {
        a_drag_renders_once_on(canvas);
    }
}

fn a_drag_renders_once_on(canvas: vectorcraft_doc::CanvasKind) {
    let (_, key) = pan_doc();
    let (mut doc, [_, blue, _]) = drag_doc();
    doc.canvas = canvas;
    let pan = (0.5, 0.25);
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, pan));
    let mut steps = vec![];
    for (k, by) in [(1, (2.0, 3.0)), (2, (4.0, 6.0)), (3, (40.0, 0.0)), (4, (6.0, 9.0)), (5, (8.0, 12.0))] {
        let job = drag_job(&moved_in(&doc, &[blue], by), &key, key.revision + k, pan);
        steps.push(drag_step(&mut r, &mut kept, &job, &[blue]));
    }
    let shape: Vec<(usize, usize, bool)> = steps.iter().map(|&(w, l, reused, _)| (w, l, reused)).collect();
    assert_eq!(
        shape,
        [(1, 1, true), (0, 0, true), (1, 0, false), (0, 0, true), (0, 0, true)],
        "the first frame renders the layers, a frame under the green rectangle renders whole, the others render nothing, on the {} canvas",
        canvas.key()
    );
    for (k, step) in steps.iter().enumerate() {
        assert_matches_a_fresh_render(step.3, &format!("frame {} on the {} canvas", k + 1, canvas.key()));
    }
    assert_eq!(steps[2].3, [0, 0], "the frame that renders whole");
    let end = pan_job(&moved_in(&doc, &[blue], (8.0, 12.0)), &CacheKey { revision: key.revision + 6, ..key.clone() }, pan);
    assert_eq!(drag_step(&mut r, &mut kept, &end, &[blue]), (1, 0, false, [0, 0]), "the frame after the drag renders whole");
}

/// A drag renders new layers when the available fonts change.
#[test]
fn a_drag_renders_new_layers_after_a_font_change() {
    keeping_fonts_and_color_settings(|| {
        let (_, key) = pan_doc();
        let fonts = vectorcraft_text::FontDb::global();
        let (doc, [_, blue, _]) = drag_doc();
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, (0.0, 0.0)));

        let first = drag_job(&moved_in(&doc, &[blue], (2.0, 0.0)), &key, key.revision + 1, (0.0, 0.0));
        assert!(render_job(&mut r, &mut kept, &first).reused);
        let layers = super::raster::LAYER_RENDERS.get();

        let inputs = vectorcraft_text::layout_inputs();
        let font = vectorcraft_doc::CompositeFont::new("Drag Layer Composite", "Inter", "Regular");
        let _lent = fonts.lend_composite_fonts(&[font]);
        assert_ne!(vectorcraft_text::layout_inputs(), inputs);

        let next = drag_job(&moved_in(&doc, &[blue], (4.0, 0.0)), &key, key.revision + 2, (0.0, 0.0));
        assert!(render_job(&mut r, &mut kept, &next).reused);
        assert_eq!(super::raster::LAYER_RENDERS.get(), layers + 1);
    });
}

/// A drag gets its layers once the background stacks are ready.
#[test]
fn a_drag_gets_its_layers_after_deferred_stacks() {
    use vectorcraft_color::{Color, Paint};

    keeping_fonts_and_color_settings(|| {
        let (_, key) = pan_doc();
        let mut doc = crate::testing::two_stacks();
        // Give these stacks their own pixels in the shared image cache.
        for blob in doc.images.values_mut() {
            let mut gray = image::load_from_memory_with_format(blob.bytes.as_slice(), image::ImageFormat::Png).unwrap().into_luma8();
            gray.get_pixel_mut(0, 0).0[0] ^= u8::MAX;
            let mut png = std::io::Cursor::new(Vec::new());
            gray.write_to(&mut png, image::ImageFormat::Png).unwrap();
            *blob = vectorcraft_doc::ImageBlob::new("image/png", png.into_inner());
        }
        let layer = doc.layers[0].id;
        let rect = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(150.0, 20.0, 170.0, 40.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let id = doc.insert(Some(layer), usize::MAX, rect).unwrap();
        let doc = std::sync::Arc::new(doc);
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        render_job(&mut r, &mut kept, &pan_job(&doc, &key, (-128.0, 0.0)));

        let job = drag_job(&moved_in(&doc, &[id], (2.0, 0.0)), &key, key.revision + 1, (0.0, 0.0));
        let whole = super::raster::WHOLE_RENDERS.get();
        let layers = super::raster::LAYER_RENDERS.get();
        let budget = super::raster::TEST_STACK_BUDGET.replace(400 * 400 * 2);
        let first = render_job(&mut r, &mut kept, &job);
        super::raster::TEST_STACK_BUDGET.set(budget);
        assert_eq!(super::raster::WHOLE_RENDERS.get() - whole, 2, "the background and then the whole frame render");
        assert!(!first.reused && super::raster::LAYER_RENDERS.get() == layers, "the background leaves stacks for later");

        let job = drag_job(&moved_in(&doc, &[id], (4.0, 0.0)), &key, key.revision + 2, (0.0, 0.0));
        let next = render_job(&mut r, &mut kept, &job);
        assert!(next.reused && !next.deferred, "the next drag frame uses layers");
        assert_eq!(super::raster::LAYER_RENDERS.get(), layers + 1);
    });
}

/// A drag of art whose layer would hold too many bytes renders whole, without measuring the art
/// again, until little enough of it is in the frame.
#[test]
fn a_drag_over_the_most_bytes_gets_layers_once_it_fits() {
    keeping_fonts_and_color_settings(a_drag_that_comes_to_fit);
}

fn a_drag_that_comes_to_fit() {
    let (_, key) = pan_doc();
    let (doc, [_, blue, _]) = drag_doc();
    let pan = (0.5, 0.25);
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, pan));
    // Room for the frame and 4,000 pixels of the rectangle, which is 64 × 96.
    super::raster::TEST_LAYER_BYTES.set((256 * 128 + 4000) * 4);
    let mut steps = vec![];
    for (k, y) in [(1, 2.0), (2, 4.0), (3, 80.0), (4, 78.0)] {
        let before = super::raster::DRAG_MEASURES.get();
        let job = drag_job(&moved_in(&doc, &[blue], (0.0, y)), &key, key.revision + k, pan);
        let (whole, layers, reused, off) = drag_step(&mut r, &mut kept, &job, &[blue]);
        assert_matches_a_fresh_render(off, &format!("frame {k}"));
        steps.push((super::raster::DRAG_MEASURES.get() - before, whole, layers, reused));
    }
    super::raster::TEST_LAYER_BYTES.set(64 << 20);
    assert_eq!(steps, [(1, 1, 0, false), (0, 1, 0, false), (1, 1, 1, true), (0, 0, 0, true)], "measured, whole frames, layers and copied, by frame");
}

/// A drag renders new layers when it brings a cut part into view, then uses those layers again.
#[test]
fn a_drag_renders_new_layers_when_cut_art_comes_into_view() {
    keeping_fonts_and_color_settings(|| {
        let (_, key) = pan_doc();
        let (doc, [red, _, _]) = drag_doc();
        let pan = (0.5, 0.25);
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        // The red rectangle starts 48 points past the left edge, beyond the 32-pixel margin.
        render_job(&mut r, &mut kept, &pan_job(&moved_in(&doc, &[red], (-64.0, 0.0)), &key, pan));
        for (k, x, expected) in [(1, -62.0, (1, 1, true)), (2, -24.0, (1, 1, true)), (3, -22.0, (0, 0, true))] {
            let job = drag_job(&moved_in(&doc, &[red], (x, 0.0)), &key, key.revision + k, pan);
            let (whole, layers, reused, off) = drag_step(&mut r, &mut kept, &job, &[red]);
            assert_eq!((whole, layers, reused), expected, "frame {k}");
            assert_matches_a_fresh_render(off, &format!("frame {k}"));
        }
    });
}

/// A drag that pauses renders its frame whole once it is still, and keeps no copy of that frame next
/// to the layers. The next frame of the drag draws from the layers, also over art that draws for the
/// frame's size: an inner glow that runs past the frame's edge.
#[test]
fn a_paused_drag_renders_whole_and_goes_on_from_its_layers() {
    keeping_fonts_and_color_settings(a_drag_pauses);
}

fn a_drag_pauses() {
    let (_, key) = pan_doc();
    let (doc, [red, blue, _]) = drag_doc();
    let mut glow = (*moved_in(&doc, &[red], (-30.0, 0.0))).clone();
    let inner_glow = vectorcraft_doc::Effect { id: "stylize.innerGlow".into(), params: json!({"blur": 8}), visible: true };
    glow.node_mut(red).unwrap().appearance.effects.push(inner_glow);
    let pan = (0.5, 0.25);
    for (name, doc, view_sized) in [("flat art", doc, false), ("an inner glow", glow, true)] {
        let job = |k: u64, by| drag_job(&moved_in(&doc, &[blue], by), &key, key.revision + k, pan);
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        render_job(&mut r, &mut kept, &drag_job(&std::sync::Arc::new(doc.clone()), &key, key.revision, pan));
        let (whole, layers, reused, _) = drag_step(&mut r, &mut kept, &job(1, (2.0, 3.0)), &[blue]);
        assert_eq!((whole, layers, reused), (1, 1, true), "{name}: the first frame");
        let still = crate::render_worker::Job { may_copy: false, ..job(1, (2.0, 3.0)) };
        let (whole, layers, reused, _) = drag_step(&mut r, &mut kept, &still, &[blue]);
        assert_eq!((whole, layers, reused), (1, 0, false), "{name}: the paused frame");
        assert_eq!(r.stats.view_sized > 0, view_sized, "{name}: drawn for the frame's size");
        assert!(kept.as_ref().is_some_and(|k| k.pixels.is_none()), "{name}: no copy of the frame is kept with the layers");
        let (whole, layers, reused, off) = drag_step(&mut r, &mut kept, &job(2, (4.0, 6.0)), &[blue]);
        assert_eq!((whole, layers, reused), (0, 0, true), "{name}: the frame after the pause");
        assert_matches_a_fresh_render(off, name);
    }
}

/// A drag of art that draws with what is below it, or differently where it is, renders each frame
/// whole: a rectangle with a drop shadow, and one in Multiply.
#[test]
fn a_drag_of_art_with_an_effect_or_a_blending_mode_renders_each_frame_whole() {
    keeping_color_settings(a_drag_of_blending_art);
}

fn a_drag_of_blending_art() {
    let (_, key) = pan_doc();
    let (plain, [_, blue, _]) = drag_doc();
    let mut shadowed = plain.clone();
    shadowed.node_mut(blue).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 6.0, "y": 6.0, "blur": 4.0, "opacity": 75.0}),
        visible: true,
    });
    let mut multiply = plain.clone();
    multiply.node_mut(blue).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    for (name, doc) in [("a drop shadow", shadowed), ("Multiply", multiply)] {
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, (0.0, 0.0)));
        for k in 1..=3 {
            let job = drag_job(&moved_in(&doc, &[blue], (2.0 * k as f64, 3.0 * k as f64)), &key, key.revision + k, (0.0, 0.0));
            let (whole, layers, reused, _) = drag_step(&mut r, &mut kept, &job, &[blue]);
            assert_eq!((whole, layers, reused), (1, 0, false), "{name}, frame {k}");
        }
    }
}

/// A drag that starts under an object that does not move measures the art once and renders each
/// frame whole until the art is clear of that object. The frame that shows it clear measures it
/// again and renders the layers, and the next one draws from them.
#[test]
fn a_drag_that_starts_under_other_art_is_measured_once_until_it_is_clear() {
    keeping_fonts_and_color_settings(a_drag_from_under);
}

fn a_drag_from_under() {
    let (_, key) = pan_doc();
    let (doc, [_, blue, _]) = drag_doc();
    let pan = (0.5, 0.25);
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&moved_in(&doc, &[blue], (50.0, 0.0)), &key, pan));
    let mut steps = vec![];
    for (k, x) in [(1, 45.0), (2, 40.0), (3, 35.0), (4, 5.0), (5, 2.0)] {
        let before = super::raster::DRAG_MEASURES.get();
        let job = drag_job(&moved_in(&doc, &[blue], (x, 0.0)), &key, key.revision + k, pan);
        let (whole, layers, reused, off) = drag_step(&mut r, &mut kept, &job, &[blue]);
        assert_matches_a_fresh_render(off, &format!("frame {k}"));
        steps.push((super::raster::DRAG_MEASURES.get() - before, whole, layers, reused));
    }
    assert_eq!(
        steps,
        [(1, 1, 0, false), (0, 1, 0, false), (0, 1, 0, false), (1, 1, 1, true), (0, 0, 0, true)],
        "measured, whole frames, layers and copied, by frame"
    );
}

/// A drag of three objects at half opacity over each other renders each frame whole: drawn on their
/// own first, they would be rounded in another order. A pan keeps the measurement and a zoom
/// measures them again.
#[test]
fn a_drag_of_three_translucent_objects_over_each_other_renders_each_frame_whole() {
    keeping_fonts_and_color_settings(a_drag_of_a_translucent_stack);
}

fn a_drag_of_a_translucent_stack() {
    let (_, key) = pan_doc();
    let (doc, ids) = drag_doc();
    let [red, blue, green] = ids;
    let mut doc = (*moved_in(&moved_in(&doc, &[red], (76.0, 0.0)), &[green], (-76.0, 0.0))).clone();
    for id in [red, blue, green] {
        doc.node_mut(id).unwrap().opacity = 0.5;
    }
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, (0.0, 0.0)));
    let before = super::raster::DRAG_MEASURES.get();
    // The third frame pans without moving the objects.
    let mut measured = vec![];
    for (k, pan, zoom) in [(1, 0.0, 1.0), (2, 0.0, 1.0), (2, 10.5, 1.0), (3, 10.5, 1.0), (4, 10.5, 2.0), (5, 10.5, 2.0)] {
        let mut job = drag_job(&moved_in(&doc, &ids, (2.0 * k as f64, 3.0 * k as f64)), &key, key.revision + k, (pan, 0.0));
        job.key.zoom *= zoom;
        job.view *= Affine::scale(zoom);
        let (whole, layers, reused, _) = drag_step(&mut r, &mut kept, &job, &ids);
        assert_eq!((whole, layers, reused), (1, 0, false), "frame {k}");
        measured.push(super::raster::DRAG_MEASURES.get() - before);
    }
    assert_eq!(measured, [1, 1, 1, 1, 2, 2], "measured once, and once more after the zoom");
}

/// Scrolling and zooming during a drag each render new layers once. Recoloring another object
/// renders the whole frame, and the next frame renders new layers. Objects moved in two layers
/// are drawn together.
#[test]
fn drag_layers_follow_a_scroll_a_zoom_a_recolor_and_two_layers() {
    keeping_fonts_and_color_settings(drag_layers_follow);
}

fn drag_layers_follow() {
    let (_, key) = pan_doc();
    let (doc, [red, blue, green]) = drag_doc();
    let mut recolored = doc.clone();
    *recolored.node_mut(red).unwrap().appearance = vectorcraft_doc::Appearance::basic(
        vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.5, 0.0, 0.5)),
        vectorcraft_color::Paint::None,
        1.0,
    );
    let zoomed = |mut job: crate::render_worker::Job| {
        job.key.zoom = 2.0;
        job.view *= Affine::scale(2.0);
        job
    };
    let (rev, still, scrolled) = (key.revision, (0.5, 0.25), (10.5, -3.75));
    let steps: Vec<(&str, crate::render_worker::Job, (usize, usize, bool))> = vec![
        ("first", drag_job(&moved_in(&doc, &[blue], (2.0, 3.0)), &key, rev + 1, still), (1, 1, true)),
        ("scroll", drag_job(&moved_in(&doc, &[blue], (4.0, 6.0)), &key, rev + 2, scrolled), (1, 1, true)),
        ("after the scroll", drag_job(&moved_in(&doc, &[blue], (6.0, 6.0)), &key, rev + 3, scrolled), (0, 0, true)),
        ("recolor another object", drag_job(&moved_in(&recolored, &[blue], (8.0, 9.0)), &key, rev + 4, scrolled), (1, 0, false)),
        ("after the recolor", drag_job(&moved_in(&recolored, &[blue], (8.0, 12.0)), &key, rev + 5, scrolled), (1, 1, true)),
        ("next", drag_job(&moved_in(&recolored, &[blue], (6.0, 12.0)), &key, rev + 6, scrolled), (0, 0, true)),
        ("zoom", zoomed(drag_job(&moved_in(&recolored, &[blue], (6.0, 9.0)), &key, rev + 7, still)), (1, 1, true)),
        ("after the zoom", zoomed(drag_job(&moved_in(&recolored, &[blue], (8.0, 9.0)), &key, rev + 8, still)), (0, 0, true)),
    ];
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, (0.5, 0.25)));
    for (name, job, expected) in steps {
        let (whole, layers, reused, off) = drag_step(&mut r, &mut kept, &job, &[blue]);
        assert_eq!((whole, layers, reused), expected, "{name}");
        assert_matches_a_fresh_render(off, name);
    }
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, (0.5, 0.25)));
    for (k, by) in [(1, (2.0, -3.0)), (2, (-4.0, -6.0))] {
        let job = drag_job(&moved_in(&doc, &[blue, green], by), &key, rev + k, (0.5, 0.25));
        let (whole, layers, reused, off) = drag_step(&mut r, &mut kept, &job, &[blue, green]);
        let expected = if k == 1 { (1, 1, true) } else { (0, 0, true) };
        assert_eq!((whole, layers, reused), expected, "two layers, frame {k}");
        assert_matches_a_fresh_render(off, &format!("two layers, frame {k}"));
    }
}

/// A pan over art the frame's size decides stays within one level of a fresh render of the frame,
/// because it renders whole: a full-page raster effect whose raster a part of the frame would make
/// at another scale, and a group drawn offscreen across the exposed part's edge with an Inner Glow
/// child inside the part, whose filter layer starts at another pixel in the part. The worker does
/// not keep such a frame for the pan to copy from.
#[test]
fn a_pan_over_art_the_frame_size_decides_renders_whole() {
    keeping_color_settings(a_pan_over_art);
}

fn a_pan_over_art() {
    let (_, key) = pan_doc();
    let effect = |effect: &str, params: serde_json::Value| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 595, "height": 842})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 595, "height": 842})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": "#1a4de6"})).unwrap();
        app.run("effect.apply", json!({"effect": effect, "ids": [id], "params": params})).unwrap();
        app.session.active().unwrap().doc.clone()
    };
    let group_glow = {
        use craft_geom::{Rect, shapes::rectangle};
        use vectorcraft_doc::Appearance;
        use vectorcraft_doc::color::{BlendMode, Color, Paint};
        let mut d = vectorcraft_doc::Document::new(1600.0, 1200.0);
        let basic = |c: Color| Appearance::basic(Paint::solid(c), Paint::None, 0.0);
        let wide = Node::path(d.alloc_id(), rectangle(Rect::new(100.0, 100.0, 1590.0, 900.0)), basic(Color::rgb(0.9, 0.8, 0.3)));
        let mut child = Node::path(d.alloc_id(), rectangle(Rect::new(1453.0, 200.0, 1583.0, 500.0)), basic(Color::rgb(0.1, 0.3, 0.9)));
        child.appearance.effects = vec![vectorcraft_doc::Effect { id: "stylize.innerGlow".into(), params: json!({"blur": 40}), visible: true }];
        child.blend = BlendMode::Multiply;
        let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(wide), std::sync::Arc::new(child)]);
        group.isolate = true;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        std::sync::Arc::new(d)
    };
    let cases = [
        ("Gaussian Blur 500 pt", effect("blur.gaussian", json!({"radius": 500})), (-200.0, -200.0), 2.0, (1440, 870)),
        ("Craquelure", effect("texture.craquelure", json!({})), (-200.0, -200.0), 10.0, (3840, 2160)),
        ("Inner Glow in a group drawn offscreen", group_glow, (0.0, 0.0), 1.0, (1600, 1200)),
    ];
    for (name, doc, (x, y), zoom, (w, h)) in cases {
        let job = |dx: f64| {
            let mut job = pan_job(&doc, &key, (dx, 0.0));
            (job.key.w, job.key.h, job.w, job.h, job.key.zoom) = (w, h, w, h, zoom);
            job.view = Affine::translate((x + dx, y)) * Affine::scale(zoom);
            job
        };
        let mut r = vectorcraft_render::Renderer::new();
        let mut kept = None;
        render_job(&mut r, &mut kept, &job(0.0));
        let pan = job(-40.0);
        let frame = render_job(&mut r, &mut kept, &pan);
        let whole = vectorcraft_render::Renderer::new().render(&pan.doc, pan.w, pan.h, pan.view, &pan.opts);
        let off = bytemuck::cast_slice::<u32, u8>(&frame.img.pixels).iter().zip(&whole.pixels).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(off.is_some_and(|d| d <= 1), "{name}: a channel differs by {off:?}");
        assert!(!frame.reused, "{name}: the pan renders whole");
        assert!(kept.is_none(), "{name}: the frame is not kept");
    }
}

/// The canvas asks the worker for a frame that may copy pixels when the view moves, keeps the whole
/// frame's time, and renders the frame whole once the view has been still for STILL_SECS, not
/// before and only once.
#[test]
fn a_frame_with_copied_pixels_renders_whole_once_the_view_stops() {
    keeping_color_settings(a_frame_with_copied_pixels);
}

fn a_frame_with_copied_pixels() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp, t: f64| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(t), ..Default::default() };
        ctx.run_ui(raw, |ui| show(app, ui)).textures_delta.clear();
    };
    frame(&mut app, 1.0);
    done_tx.send(finished(&jobs.try_recv().expect("the first frame"))).unwrap();
    frame(&mut app, 1.0);
    assert_eq!(app.canvas.last_ms, 40.0);
    assert!(app.canvas.reused.is_none());

    app.view_mut().unwrap().center.x += 5.0;
    frame(&mut app, 2.0);
    let pan = jobs.try_recv().expect("the pan's frame goes to the worker");
    assert!(pan.may_copy, "a new view may copy");
    done_tx.send(crate::render_worker::Done { ms: 2.0, reused: true, ..finished(&pan) }).unwrap();
    frame(&mut app, 3.0);
    assert_eq!(app.canvas.reused, Some(3.0));
    assert_eq!(app.canvas.last_ms, 40.0, "a frame with copied pixels keeps the whole frame's time");
    assert_eq!(app.perf.render_ms, 2.0);

    frame(&mut app, 3.0 + STILL_SECS / 2.0);
    assert!(jobs.try_recv().is_err(), "the view has not been still long enough");
    frame(&mut app, 3.0 + STILL_SECS);
    let settle = jobs.try_recv().expect("the frame renders whole");
    assert!(!settle.may_copy, "the settling frame copies nothing");
    assert_eq!(settle.key, pan.key);
    frame(&mut app, 3.0 + STILL_SECS * 2.0);
    assert!(jobs.try_recv().is_err(), "queued once");
    done_tx.send(finished(&settle)).unwrap();
    frame(&mut app, 4.0);
    assert!(app.canvas.reused.is_none());
    frame(&mut app, 5.0);
    assert!(jobs.try_recv().is_err(), "nothing to render after it");
}

/// The frame that renders whole after a pan stops copies nothing and stays on the worker, so the
/// first step of the next pan copies from it. The jobs are the ones the canvas asks for.
#[test]
fn a_pan_after_the_settling_frame_copies() {
    keeping_color_settings(a_pan_after_the_settling_frame);
}

fn a_pan_after_the_settling_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp, t: f64| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(t), ..Default::default() };
        ctx.run_ui(raw, |ui| show(app, ui)).textures_delta.clear();
    };
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    let mut render = |name: &str, copies: bool| {
        let job = jobs.try_recv().unwrap_or_else(|_| panic!("{name}: the canvas asks for a frame"));
        let f = render_job(&mut r, &mut kept, &job);
        assert_eq!(f.reused, copies, "{name}");
        let (key, doc, opts, img) = (job.key, job.doc, job.opts, f.img);
        let done = crate::render_worker::Done {
            key,
            doc,
            opts,
            img,
            ms: 40.0,
            moved: f.moved,
            reused: f.reused,
            view_sized: f.view_sized,
            deferred: f.deferred,
            contour_fallback: f.contour_fallback,
        };
        done_tx.send(done).unwrap();
    };
    frame(&mut app, 1.0);
    render("the first frame", false);
    frame(&mut app, 1.0);
    // At 100% the view moves by whole device pixels.
    app.view_mut().unwrap().zoom = 1.0;
    frame(&mut app, 1.5);
    render("the zoom", false);
    frame(&mut app, 1.5);

    app.view_mut().unwrap().center.x += 5.0;
    frame(&mut app, 1.75);
    render("the first pan after the zoom", false);
    frame(&mut app, 1.75);

    app.view_mut().unwrap().center.x += 5.0;
    frame(&mut app, 2.0);
    render("the pan", true);
    frame(&mut app, 3.0);
    frame(&mut app, 3.0 + STILL_SECS);
    render("the settling frame", false);
    frame(&mut app, 4.0);

    app.view_mut().unwrap().center.x += 5.0;
    frame(&mut app, 5.0);
    render("the next pan", true);
}

/// A frame after a zoom or an edit holds no pixels, and the frame before it lets its pixels go. The
/// first pan step after it renders whole and holds its pixels, and the next step copies them.
#[test]
fn a_frame_after_a_zoom_or_an_edit_holds_no_pixels() {
    let (doc, key) = pan_doc();
    let mut edited = (*doc).clone();
    edited.layers.reverse();
    let edited = std::sync::Arc::new(edited);
    let zoomed = |key: &CacheKey, at: f64, zoom: f64| {
        let mut job = pan_job(&doc, key, (at, 0.0));
        job.key.zoom = zoom;
        job.view = Affine::translate((at, 0.0)) * Affine::scale(zoom);
        job
    };
    let revised = CacheKey { revision: key.revision + 1, ..key.clone() };
    let steps: Vec<(&str, crate::render_worker::Job, bool, bool)> = vec![
        ("the first frame", pan_job(&doc, &key, (0.0, 0.0)), false, true),
        ("a zoom", zoomed(&key, 0.0, 2.0), false, false),
        ("another zoom", zoomed(&key, 0.0, 1.5), false, false),
        ("the first pan after the zoom", zoomed(&key, 10.0, 1.5), false, true),
        ("the next pan", zoomed(&key, 20.0, 1.5), true, true),
        ("an edit", crate::render_worker::Job { doc: edited.clone(), ..pan_job(&doc, &revised, (0.0, 0.0)) }, false, false),
        ("the first pan after the edit", crate::render_worker::Job { doc: edited.clone(), ..pan_job(&doc, &revised, (10.0, 0.0)) }, false, true),
        ("the next pan after the edit", crate::render_worker::Job { doc: edited.clone(), ..pan_job(&doc, &revised, (20.0, 0.0)) }, true, true),
    ];
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    for (name, job, copies, holds) in steps {
        assert_eq!(render_job(&mut r, &mut kept, &job).reused, copies, "{name}: copied");
        assert_eq!(kept.as_ref().is_some_and(|k| k.pixels.is_some()), holds, "{name}: holds its pixels");
    }
}

/// The worker thread itself copies pixels on a pan and reports it.
#[test]
fn the_render_worker_thread_copies_a_pan() {
    let (doc, key) = pan_doc();
    let mut worker = crate::render_worker::Worker::spawn(crate::testing::ui_context()).expect("a worker");
    // Blocks until the worker sends its frame. A worker thread that stopped gives None.
    let wait = |worker: &mut crate::render_worker::Worker| worker.wait(std::time::Duration::MAX).expect("the worker sends the frame");
    worker.submit(pan_job(&doc, &key, (0.0, 0.0)));
    assert!(!wait(&mut worker).reused);
    worker.submit(pan_job(&doc, &key, (10.0, 0.0)));
    assert!(wait(&mut worker).reused);
}

/// While a frame renders, a newer job takes the place of the one waiting: the document of every
/// job in between is freed at once, and the worker gets only the newest job.
#[test]
fn a_newer_job_frees_the_document_of_the_one_waiting() {
    let (doc, key) = pan_doc();
    let (mut worker, jobs, _done) = crate::render_worker::Worker::test_channel();
    let mut submit = |revision: u64| {
        let doc = std::sync::Arc::new((*doc).clone());
        let snapshot = std::sync::Arc::downgrade(&doc);
        let key = CacheKey { revision, ..key.clone() };
        assert!(worker.submit(pan_job(&doc, &key, (0.0, 0.0))), "revision {revision} is queued");
        snapshot
    };
    let running = submit(1000);
    // The frame that renders, not finished while the document goes on changing.
    let first = jobs.try_recv().expect("the first job starts");
    let edits: Vec<_> = (1001..1101).map(&mut submit).collect();
    let kept: Vec<usize> = (0..edits.len()).filter(|i| edits[*i].upgrade().is_some()).collect();
    assert_eq!(kept, [99], "only the newest job that waits keeps its document");
    assert!(running.upgrade().is_some(), "and the job that renders");
    drop(first);
    assert_eq!(jobs.try_recv().map(|j| j.key.revision).ok(), Some(1100), "the newest job is next");
    assert!(jobs.try_recv().is_err(), "nothing waits after it");
    assert!(edits[99].upgrade().is_none(), "nothing keeps its document once it is done");
}

/// A worker that stops frees the document of the job that waits, and one that has stopped keeps no
/// document: the canvas is told its job was not queued.
#[test]
fn a_stopped_render_worker_keeps_no_document() {
    let (doc, key) = pan_doc();
    let (mut worker, jobs, _done) = crate::render_worker::Worker::test_channel();
    let mut submit = |dx: f64| {
        let edited = std::sync::Arc::new((*doc).clone());
        let snapshot = std::sync::Arc::downgrade(&edited);
        (worker.submit(pan_job(&edited, &key, (dx, 0.0))), snapshot)
    };
    let (queued, waiting) = submit(0.0);
    assert!(queued && waiting.upgrade().is_some(), "the job waits");
    drop(jobs);
    assert!(waiting.upgrade().is_none(), "the worker frees the document of the job that waits");
    let (queued, late) = submit(10.0);
    assert!(!queued, "not queued");
    assert!(late.upgrade().is_none(), "its document is freed");
}

/// #4155: a document's first frame renders on the render worker, not on the UI thread, where a
/// heavy one froze the window for seconds while it opened. The canvas shows the document's paper
/// meanwhile, does not queue the frame again while it renders, and shows it once it lands.
#[test]
fn a_documents_first_frame_renders_on_the_worker() {
    keeping_color_settings(a_documents_first_frame);
}

fn a_documents_first_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    let frame = |app: &mut VectorcraftApp| ctx.run_ui(raw.clone(), |ui| show(app, ui)).textures_delta.clear();

    frame(&mut app);
    let job = jobs.try_recv().expect("the first frame is queued on the worker");
    assert!(app.canvas.texture.is_none(), "not rendered on the UI thread");
    frame(&mut app);
    assert!(jobs.try_recv().is_err(), "not queued again while it renders");
    assert!(app.canvas.texture.is_none());

    done_tx.send(finished(&job)).unwrap();
    frame(&mut app);
    assert!(app.canvas.texture.is_some(), "shown once it lands");
    assert_eq!(app.canvas.key.as_ref(), Some(&job.key));
    assert!(app.canvas.from_worker);
}

/// The canvas waits for a document's first frame only briefly (`FIRST_FRAME_GRACE`): `wait`
/// returns a frame finished before or during the wait, clearing the pending job, and nothing once
/// the time is up.
#[test]
fn the_render_worker_waits_for_a_frame_only_as_long_as_asked() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, _) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(200.0, 150.0))), ..Default::default() };
    ctx.run_ui(raw, |ui| show(&mut app, ui)).textures_delta.clear();
    let job = jobs.try_recv().expect("a job to finish");

    let (mut w, _, done_tx) = crate::render_worker::Worker::test_channel();
    // No frame finishes: the time is up at once.
    assert!(w.wait(std::time::Duration::ZERO).is_none(), "nothing once the time is up");

    w.pending = Some(job.key.clone());
    done_tx.send(finished(&job)).unwrap();
    assert_eq!(w.wait(super::raster::FIRST_FRAME_GRACE).map(|d| d.key), Some(job.key.clone()), "finished before the wait");
    assert!(w.pending.is_none());

    // The frame is sent once both sides reach the barrier; with no time limit, the wait returns
    // it whether it arrives before or during the wait.
    let late = finished(&job);
    let ready = std::sync::Arc::new(std::sync::Barrier::new(2));
    let sender = std::thread::spawn({
        let ready = ready.clone();
        move || {
            ready.wait();
            done_tx.send(late).unwrap();
        }
    });
    ready.wait();
    assert!(w.wait(std::time::Duration::MAX).is_some(), "finished during the wait");
    sender.join().unwrap();
}

/// A document's first frame that the worker finishes within the wait (`FIRST_FRAME_GRACE`) shows
/// in the frame that queued it, with no frame of bare paper; one that is not finished in time shows
/// once it lands ([`a_documents_first_frame_renders_on_the_worker`]).
#[test]
fn a_first_frame_finished_within_the_wait_shows_in_the_frame_that_queued_it() {
    keeping_color_settings(a_first_frame_finished_within_the_wait);
}

fn a_first_frame_finished_within_the_wait() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    // The worker finishes the job as soon as it receives it, and the canvas waits for it.
    super::raster::TEST_FIRST_FRAME_GRACE.with(|g| g.set(std::time::Duration::MAX));
    let answer = std::thread::spawn(move || {
        let job = jobs.recv().expect("the first frame is queued on the worker");
        done_tx.send(finished(&job)).unwrap();
        job.key
    });
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(200.0, 150.0))), ..Default::default() };
    ctx.run_ui(raw, |ui| show(&mut app, ui)).textures_delta.clear();
    assert!(app.canvas.texture.is_some(), "shown in the frame that queued it");
    assert!(app.canvas.from_worker);
    // Dropping the worker ends the answering thread's wait for a job if none was queued.
    let worker = app.canvas.worker.take().expect("the worker");
    assert!(worker.pending.is_none(), "the job is done");
    drop(worker);
    let key = answer.join().expect("the first frame was queued on the worker");
    assert_eq!(app.canvas.key.as_ref(), Some(&key));
}

/// A document's first frame that the worker finishes as its thread ends, before the canvas waits
/// for it, still shows in the frame that queued it, and the next pass drops the worker.
#[test]
fn a_first_frame_landed_as_the_worker_ends_shows_in_the_frame_that_queued_it() {
    keeping_color_settings(a_first_frame_landed_as_the_worker_ends);
}

fn a_first_frame_landed_as_the_worker_ends() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    // The worker thread finishes the job and ends, dropping both of its ends.
    let answer = std::thread::spawn(move || {
        let job = jobs.recv().expect("the first frame is queued on the worker");
        done_tx.send(finished(&job)).unwrap();
        job.key
    });
    // The canvas waits only after that thread has ended.
    let key = std::rc::Rc::new(std::cell::RefCell::new(None));
    super::raster::TEST_BEFORE_FIRST_FRAME_WAIT.with(|hook| {
        let key = key.clone();
        *hook.borrow_mut() = Some(Box::new(move || *key.borrow_mut() = Some(answer.join().expect("the worker thread ends"))));
    });
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(200.0, 150.0))), ..Default::default() };
    ctx.run_ui(raw.clone(), |ui| show(&mut app, ui)).textures_delta.clear();
    assert!(super::raster::TEST_BEFORE_FIRST_FRAME_WAIT.with(|hook| hook.borrow().is_none()), "the first frame was waited for");
    assert!(app.canvas.texture.is_some(), "shown in the frame that queued it");
    assert!(app.canvas.from_worker, "the worker's frame, not one drawn on this thread");
    assert_eq!(app.canvas.key.as_ref(), key.borrow().as_ref());
    assert!(app.canvas.worker.as_ref().is_some_and(crate::render_worker::Worker::disconnected));
    ctx.run_ui(raw, |ui| show(&mut app, ui)).textures_delta.clear();
    assert!(app.canvas.worker.is_none(), "dropped in the next pass");
}

/// A document with a group of two squares and a third square away from it, drawn on this thread,
/// and the group's id.
fn isolation_canvas(ctx: &egui::Context) -> (VectorcraftApp, serde_json::Value) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let a = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 160, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("shape.rectangle", json!({"x": 400, "y": 300, "width": 40, "height": 40})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let g = app.run("object.group", json!({})).unwrap()["id"].clone();
    shapes(&mut app, ctx); // the first frame fits the view to the artboard
    shapes(&mut app, ctx);
    (app, g)
}

/// Leaving isolation mode shows the frame from before it was entered again, and entering it again
/// shows the dimmed frame again, without rendering the canvas when nothing changed meanwhile: the
/// dimming changes every pixel of the frame (#11360).
#[test]
fn leaving_isolation_shows_the_frame_from_before_it_again() {
    let ctx = crate::testing::ui_context();
    let (mut app, g) = isolation_canvas(&ctx);
    let tex = |app: &VectorcraftApp| app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    let before = tex(&app);
    app.run("object.isolate", json!({"id": g.clone()})).unwrap();
    shapes(&mut app, &ctx);
    let dimmed = tex(&app);
    assert!(app.canvas.key.as_ref().is_some_and(|k| k.isolated.is_some()), "the dimmed frame is shown");
    assert_ne!(dimmed, before, "the dimmed frame is drawn into a texture of its own");
    for (run, params, shown) in [("object.exitIsolation", json!({}), before), ("object.isolate", json!({"id": g}), dimmed)] {
        app.run(run, params).unwrap();
        app.canvas.renderer.stats.drawn = usize::MAX;
        shapes(&mut app, &ctx);
        let st = app.session.active().unwrap();
        let key = app.canvas.key.clone().unwrap();
        assert_eq!((key.isolated, key.revision), (st.isolation.map(|id| id.0), st.revision), "{run}: the frame is shown for the document now");
        assert_eq!(tex(&app), shown, "{run}: the frame kept from before is shown again");
        assert_eq!(app.canvas.renderer.stats.drawn, usize::MAX, "{run}: nothing was rendered");
    }
}

/// An edit in isolation mode is drawn into the frame from before isolation mode when leaving it,
/// as an edit is drawn into the frame shown: only the art near the edit is drawn, not the square
/// away from it. An edit that changes more than half of the frame renders the whole frame instead
/// (#11360).
#[test]
fn leaving_isolation_draws_the_edits_made_in_it() {
    let ctx = crate::testing::ui_context();
    for (big, edit) in
        [(false, json!({"x": 108, "y": 100, "width": 40, "height": 40})), (true, json!({"x": -50, "y": -50, "width": 900, "height": 700}))]
    {
        let (mut app, g) = isolation_canvas(&ctx);
        let tex = |app: &VectorcraftApp| app.canvas.texture.as_ref().map(egui::TextureHandle::id);
        let before = tex(&app);
        app.run("object.isolate", json!({"id": g})).unwrap();
        shapes(&mut app, &ctx);
        // Drawn in isolation mode, the rectangle goes into the group.
        app.run("shape.rectangle", edit).unwrap();
        shapes(&mut app, &ctx);
        app.run("object.exitIsolation", json!({})).unwrap();
        app.canvas.renderer.stats.drawn = usize::MAX;
        let (_, mut delta) = frame_output(&mut app, &ctx);
        let partial = before.and_then(|t| delta.set.iter().find(|(id, _)| **id == t)).and_then(|(_, d)| d.last()).map(|d| d.pos.is_some());
        delta.clear();
        let key = app.canvas.key.clone().unwrap();
        assert_eq!(
            (key.isolated, key.revision),
            (None, app.session.active().unwrap().revision),
            "big {big}: the frame is shown for the document now"
        );
        if !big {
            assert_eq!(partial, Some(true), "big {big}: the part near the edit is uploaded into the frame from before isolation mode");
        }
        let drawn = app.canvas.renderer.stats.drawn;
        assert_ne!(drawn, usize::MAX, "big {big}: the edit was drawn");
        assert_eq!(tex(&app) == before, !big, "big {big}: the frame from before isolation mode shows again only for a small edit");
        // The same frame rendered whole.
        app.canvas.key = None;
        app.canvas.isolation_frame = None;
        shapes(&mut app, &ctx);
        let whole = app.canvas.renderer.stats.drawn;
        if big {
            assert_eq!(drawn, whole, "big {big}: the whole frame was rendered");
        } else {
            assert!(drawn < whole, "big {big}: only the part near the edit was drawn ({drawn} of {whole})");
        }
    }
}

/// A change of interface brightness in isolation mode drops the frame kept from before it, so
/// leaving isolation mode renders the whole frame instead of showing the kept one.
#[test]
fn a_brightness_change_in_isolation_drops_the_frame_from_before_it() {
    let ctx = crate::testing::ui_context();
    let (mut app, g) = isolation_canvas(&ctx);
    let before = app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    app.run("object.isolate", json!({"id": g})).unwrap();
    shapes(&mut app, &ctx);
    assert!(app.canvas.isolation_frame.is_some(), "entering isolation mode keeps the frame from before it");
    let other = if app.ui.brightness.id() == "light" { "dark" } else { "light" };
    app.run("window.brightness", json!({"brightness": other})).unwrap();
    assert!(app.canvas.isolation_frame.is_none(), "the brightness change drops the kept frame");
    app.run("object.exitIsolation", json!({})).unwrap();
    app.canvas.renderer.stats.drawn = usize::MAX;
    shapes(&mut app, &ctx);
    assert_ne!(app.canvas.renderer.stats.drawn, usize::MAX, "leaving isolation mode rendered the frame");
    assert_ne!(app.canvas.texture.as_ref().map(egui::TextureHandle::id), before, "the frame from before isolation mode is not shown");
}

/// After a zoom in isolation mode, leaving it renders the frame for the new view instead of showing
/// the frame kept from before isolation mode, which was drawn at the old zoom.
#[test]
fn leaving_isolation_after_a_zoom_renders_the_new_view() {
    let ctx = crate::testing::ui_context();
    let (mut app, g) = isolation_canvas(&ctx);
    let before = app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    app.run("object.isolate", json!({"id": g})).unwrap();
    shapes(&mut app, &ctx);
    app.view_mut().unwrap().zoom *= 2.0;
    shapes(&mut app, &ctx);
    app.run("object.exitIsolation", json!({})).unwrap();
    app.canvas.renderer.stats.drawn = usize::MAX;
    shapes(&mut app, &ctx);
    assert_ne!(app.canvas.renderer.stats.drawn, usize::MAX, "leaving isolation mode rendered the frame");
    assert_ne!(app.canvas.texture.as_ref().map(egui::TextureHandle::id), before, "the frame drawn at the old zoom is not shown");
}

/// The frame kept from before isolation mode is dropped when the canvas shows another document,
/// and when the UI moves to a new graphics context, whose textures the kept frame does not belong to.
#[test]
fn the_frame_from_before_isolation_is_dropped_with_its_document_and_context() {
    let ctx = crate::testing::ui_context();
    for new_context in [false, true] {
        let (mut app, g) = isolation_canvas(&ctx);
        app.adopt_context(&ctx);
        app.run("object.isolate", json!({"id": g})).unwrap();
        shapes(&mut app, &ctx);
        assert!(app.canvas.isolation_frame.is_some(), "context {new_context}: entering isolation mode keeps the frame from before it");
        if new_context {
            app.adopt_context(&crate::testing::ui_context());
        } else {
            app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
            shapes(&mut app, &ctx);
        }
        assert!(app.canvas.isolation_frame.is_none(), "context {new_context}: the kept frame is dropped");
    }
}

/// The document of [`isolation_canvas`], with an inner glow under the corner of the group's first
/// square when `glow` is set, on a canvas whose frames go to a render worker that the test
/// finishes itself. The frame shown is the worker's.
fn isolation_worker_canvas(ctx: &egui::Context, glow: bool) -> WorkerCanvas {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    app.canvas.worker_started = true;
    app.canvas.renderer.threads = 2;
    let (worker, jobs, done) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    if glow {
        let art = app.run("shape.rectangle", json!({"x": 130, "y": 130, "width": 100, "height": 80})).unwrap()["id"].clone();
        app.run("effect.apply", json!({"ids": [art], "effect": "stylize.innerGlow", "params": {"blur": 8}})).unwrap();
    }
    let a = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 160, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("shape.rectangle", json!({"x": 400, "y": 300, "width": 40, "height": 40})).unwrap();
    app.run("select.set", json!({"ids": [a.clone(), b]})).unwrap();
    let g = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("select.none", json!({})).unwrap();
    finish_worker_frames(&mut app, ctx, &jobs, &done);
    assert!(app.canvas.from_worker, "the frame shown is the worker's");
    WorkerCanvas { app, group: g, square: a, jobs, done }
}

/// A canvas of [`isolation_worker_canvas`]: the group's id, its first square's id, and the
/// worker's jobs and finished frames.
struct WorkerCanvas {
    app: VectorcraftApp,
    group: serde_json::Value,
    square: serde_json::Value,
    jobs: crate::render_worker::Jobs,
    done: crate::render_worker::TestDoneSender,
}

/// Draw canvas frames, finishing each frame the canvas asks the worker for ([`finished`]), until
/// the canvas asks for none.
fn finish_worker_frames(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    jobs: &crate::render_worker::Jobs,
    done: &crate::render_worker::TestDoneSender,
) {
    for _ in 0..8 {
        shapes(app, ctx);
        let Ok(job) = jobs.try_recv() else { return };
        done.send(finished(&job)).unwrap();
    }
    panic!("the canvas keeps asking the worker for frames");
}

/// The dimmed frame of isolation mode that the render worker finishes is uploaded into a texture of
/// its own: the frame kept from before isolation mode shares the texture of the frame shown until
/// then, and leaving isolation mode shows that frame again with its own pixels.
#[test]
fn a_worker_frame_in_isolation_keeps_the_pixels_of_the_frame_from_before_it() {
    keeping_color_settings(a_worker_frame_in_isolation);
}

fn a_worker_frame_in_isolation() {
    let ctx = crate::testing::ui_context();
    let WorkerCanvas { mut app, group: g, jobs, done, .. } = isolation_worker_canvas(&ctx, false);
    let tex = |app: &VectorcraftApp| app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    let before = tex(&app).expect("the worker's frame is shown");
    app.run("object.isolate", json!({"id": g})).unwrap();
    shapes(&mut app, &ctx);
    let dimmed = jobs.try_recv().expect("the dimmed frame goes to the worker");
    assert!(dimmed.key.isolated.is_some(), "the worker renders the dimmed frame");
    assert_eq!(tex(&app), Some(before), "the frame from before isolation mode shows until the dimmed frame lands");
    done.send(finished(&dimmed)).unwrap();
    let (_, mut delta) = frame_output(&mut app, &ctx);
    let overwritten = delta.set.iter().any(|(id, _)| *id == before);
    delta.clear();
    assert!(!overwritten, "the dimmed frame is not uploaded into the texture of the frame kept from before isolation mode");
    assert_eq!(app.canvas.key.as_ref(), Some(&dimmed.key), "the dimmed frame is shown");
    assert_ne!(tex(&app), Some(before), "the dimmed frame shows in a texture of its own");
    app.run("object.exitIsolation", json!({})).unwrap();
    shapes(&mut app, &ctx);
    assert_eq!(tex(&app), Some(before), "leaving isolation mode shows the frame from before it again");
    assert!(jobs.try_recv().is_err(), "leaving isolation mode asks the worker for nothing");
}

/// An edit drawn into the frame shown after leaving isolation mode, before the worker finished the
/// dimmed frame, drops the frame kept from before isolation mode: it shares the texture the edit is
/// drawn into, which then holds other pixels than its own.
#[test]
fn an_edit_before_the_dimmed_frame_lands_drops_the_frame_from_before_isolation() {
    keeping_color_settings(an_edit_before_the_dimmed_frame_lands);
}

fn an_edit_before_the_dimmed_frame_lands() {
    let ctx = crate::testing::ui_context();
    let WorkerCanvas { mut app, group: g, square: a, jobs, done } = isolation_worker_canvas(&ctx, false);
    let tex = |app: &VectorcraftApp| app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    let before = tex(&app).expect("the worker's frame is shown");
    app.run("object.isolate", json!({"id": g})).unwrap();
    shapes(&mut app, &ctx);
    let dimmed = jobs.try_recv().expect("the dimmed frame goes to the worker");
    assert!(app.canvas.isolation_frame.is_some(), "entering isolation mode keeps the frame shown");
    app.run("object.exitIsolation", json!({})).unwrap();
    shapes(&mut app, &ctx);
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [a]})).unwrap();
    let (_, mut delta) = frame_output(&mut app, &ctx);
    let patched = delta.set.iter().find(|(id, _)| **id == before).and_then(|(_, d)| d.last()).map(|d| d.pos.is_some());
    delta.clear();
    assert_eq!(patched, Some(true), "the edit is drawn into a part of the frame shown");
    assert!(app.canvas.isolation_frame.is_none(), "the frame kept from before isolation mode, whose texture now holds the edit, is dropped");
    // The dimmed frame lands after the edit: it is older than the frame shown, and is not shown.
    done.send(finished(&dimmed)).unwrap();
    shapes(&mut app, &ctx);
    let key = app.canvas.key.clone().expect("a frame is shown");
    assert_eq!((key.isolated, key.revision), (None, app.session.active().unwrap().revision), "the frame is shown for the document now");
    assert_eq!(tex(&app), Some(before), "the frame with the edit stays shown");
}

/// Leaving isolation mode after an edit next to art drawn for the frame's size: the frame kept from
/// before isolation mode cannot take the edit as a part drawn again, so the dimmed frame
/// shown stays shown, not the kept frame without the edit, until the worker finishes the whole
/// frame.
#[test]
fn a_refused_part_on_leaving_isolation_keeps_the_frame_shown() {
    keeping_color_settings(a_refused_part_on_leaving_isolation);
}

fn a_refused_part_on_leaving_isolation() {
    let ctx = crate::testing::ui_context();
    let WorkerCanvas { mut app, group: g, square: a, jobs, done } = isolation_worker_canvas(&ctx, true);
    let tex = |app: &VectorcraftApp| app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    let before = tex(&app).expect("the worker's frame is shown");
    app.run("object.isolate", json!({"id": g})).unwrap();
    finish_worker_frames(&mut app, &ctx, &jobs, &done);
    // An edit in isolation mode, over the corner of the glow.
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [a]})).unwrap();
    finish_worker_frames(&mut app, &ctx, &jobs, &done);
    let dimmed = tex(&app);
    let shown = app.canvas.key.clone().expect("the dimmed frame is shown");
    assert!(shown.isolated.is_some(), "the dimmed frame is shown");
    assert_ne!(dimmed, Some(before), "the dimmed frame has a texture of its own");
    app.run("object.exitIsolation", json!({})).unwrap();
    app.canvas.renderer.stats.view_sized = 0;
    shapes(&mut app, &ctx);
    assert!(app.canvas.renderer.stats.view_sized > 0, "the part was drawn over the frame from before isolation mode, and refused");
    assert!(app.canvas.isolation_frame.is_some(), "the frame from before isolation mode is kept again");
    let whole = jobs.try_recv().expect("the frame outside isolation mode goes to the worker");
    assert!(whole.key.isolated.is_none(), "the worker renders the frame outside isolation mode");
    assert_eq!(tex(&app), dimmed, "the frame shown before leaving stays shown, not the frame from before the edit");
    assert_eq!(app.canvas.key.as_ref(), Some(&shown), "the frame shown keeps its key until the whole frame lands");
    done.send(finished(&whole)).unwrap();
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.key.as_ref(), Some(&whole.key), "the whole frame is shown once it lands");
}

/// An edit to a 3D effect renders the part it changed on this thread, measured by the renderer
/// that drew the frame shown ([`vectorcraft_render::Renderer::changed`]): it draws the part with
/// the 3D art it made to measure it.
#[test]
fn an_edit_to_a_3d_effect_redraws_with_the_art_measured() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let id = app.run("shape.rectangle", json!({"x": 380, "y": 280, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "ids": [id], "params": {"depth": 60.0}})).unwrap();
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.renderer.stats.three_d_built, 1, "the whole frame made the art");
    app.run("effect.setParams", json!({"ids": [id], "index": 0, "item": null, "params": {"depth": 5.0}})).unwrap();
    // Drawing only a part keeps the whole frame's time; drawing it whole measures it again.
    app.canvas.last_ms = 7.25;
    shapes(&mut app, &ctx);
    assert!(!app.canvas.from_worker);
    assert_eq!(app.canvas.last_ms, 7.25, "only the part that changed was drawn");
    assert_eq!(app.canvas.renderer.stats.three_d_built, 0, "the part was drawn with the art made to measure the edit");
}

/// An edit to a 3D effect off the view, and one the render worker draws, leave none of the art made
/// to measure them held by this thread's renderer.
#[test]
fn art_measured_for_an_edit_not_drawn_here_is_let_go() {
    for worker in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        app.canvas.worker_started = true; // render on this thread
        // Off the view, or filling it, for the worker to draw.
        let (x, size) = if worker { (0, 800) } else { (5000, 40) };
        let id = app.run("shape.rectangle", json!({"x": x, "y": 0, "width": size, "height": size})).unwrap()["id"].clone();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "ids": [id], "params": {"depth": 60.0}})).unwrap();
        let ctx = crate::testing::ui_context();
        shapes(&mut app, &ctx);
        // A worker whose jobs the test receives: none finishes unless the test says so.
        let mut jobs = None;
        if worker {
            let (w, rx, done) = crate::render_worker::Worker::test_channel();
            app.canvas.worker = Some(w);
            jobs = Some((rx, done));
            app.canvas.last_ms = 100.0;
        }
        app.run("effect.setParams", json!({"ids": [id], "index": 0, "item": null, "params": {"depth": 5.0}})).unwrap();
        // Measured through the canvas's renderer, the edit holds the art made for it.
        let (shown, opts) = app.canvas.shown.clone().unwrap();
        let now = app.session.active().unwrap().doc.clone();
        app.canvas.renderer.changed(&shown, &now, &opts);
        assert!(app.canvas.renderer.measured_bytes() > 0, "worker {worker}: art held");
        if !worker {
            app.canvas.last_ms = 7.25;
        }
        shapes(&mut app, &ctx);
        if !worker {
            // Nothing in view to draw: no frame, whole or part, began since the measure.
            assert_eq!(app.canvas.last_ms, 7.25, "not drawn whole");
            assert!(app.canvas.renderer.stats.three_d_built > 0, "no part drawn");
        }
        if let Some((rx, _)) = &jobs {
            assert!(rx.try_recv().is_ok(), "the worker draws it");
        }
        assert_eq!(app.canvas.renderer.measured_bytes(), 0, "worker {worker}");
        app.canvas.worker = None;
    }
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

/// #8363: a Selection move begun with the guides shown gathers the ruler guides to snap to. When
/// they stop showing during the move (Trim View or Hide Guides turned on), it no longer snaps to
/// them; with them shown throughout, it does.
#[test]
fn a_move_stops_snapping_to_guides_hidden_during_it() {
    // What hides the guides mid-move (none: they stay shown), and whether the move then snaps.
    for (hide, snaps) in [(None, true), (Some("trim"), false), (Some("guides"), false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 50, "height": 50})).unwrap();
        app.session.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
        app.select_tool("selection");
        app.ui.view.smart_guides = false;
        app.ui.view.snap_to_point = true;
        app.ui.view.guides = true;
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let xf = app.canvas_view().unwrap();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // Grabbed at its centre, moved first well away from the guide, then 1.5 px short of it.
        let grab = xf.to_screen(Point::new(75.0, 75.0));
        let away = xf.to_screen(Point::new(120.0, 75.0));
        let near = xf.to_screen(Point::new(200.0, 75.0)) - vec2(1.5, 0.0);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(grab)]);
        frame(&mut app, &ctx, vec![button(grab, true)]);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(away)]);
        match hide {
            Some("trim") => app.ui.view.trim_view = true,
            Some(_) => app.ui.view.guides = false,
            None => {}
        }
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(near)]);
        frame(&mut app, &ctx, vec![button(near, false)]);
        let b = app.session.active().unwrap().doc.art_bounds().unwrap();
        let centre = (b.x0 + b.x1) / 2.0;
        assert_eq!((centre - 200.0).abs() < 1e-6, snaps, "{hide:?}: the grabbed centre at {centre}");
        // Within the precision of the pointer's f32 screen points.
        assert!((centre - xf.to_doc(near).x).abs() < 1e-4 || snaps, "{hide:?}: unsnapped, it follows the pointer: {centre}");
    }
}

/// The canvas keeps the drawing's size through selection, pan and zoom. It measures changed art and
/// artboards, including when Undo or Redo restores them, and keeps a separate size for each drawing.
#[test]
fn the_canvas_measures_the_document_once_per_drawing_snapshot() {
    let _steady_fonts = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let measures = || crate::app::view::CONTENT_MEASURES.with(std::cell::Cell::get);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for i in 0..20 {
        let x = 10.0 + f64::from(i) * 15.0;
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 10, "height": 10})).unwrap();
    }
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let before = measures();
    for _ in 0..10 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert_eq!(measures() - before, 0, "frames that change nothing measure nothing");
    app.session.execute("select.all", &json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.len(), 20);
    app_step(&mut app, &ctx, vec![]);
    app.session.execute("select.none", &json!({})).unwrap();
    assert!(app.session.active().unwrap().selection.is_empty());
    app_step(&mut app, &ctx, vec![]);
    assert_eq!(measures() - before, 0, "selection changes leave full drawing bounds cached");
    let st = app.session.active().unwrap();
    let key = (st.uid, st.revision);
    assert_eq!(app.canvas.content_bounds[0].0, key, "the public cache keeps the current drawing revision");
    app.canvas.content_bounds.clear();
    assert!(app.content_bounds().is_some());
    assert_eq!(measures() - before, 1, "clearing the public cache discards the measurement");
    let before = measures();

    app.run("view.setZoom", json!({"zoom": 200, "center": [30, 40]})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let scheme = crate::app::view::zoom_scheme(None, 1.0, vectorcraft_doc::CanvasKind::Standard, false);
    let size = |app: &mut VectorcraftApp| {
        let win = crate::doc_windows::current(app).unwrap();
        super::view_target(app, win, &scheme).document
    };
    let original = size(&mut app);
    assert_eq!((original.width, original.height), (400.0, 300.0), "the view uses the full drawing size at any zoom");
    assert_eq!(measures() - before, 0, "pan and zoom keep that measurement");

    app.session.execute("shape.rectangle", &json!({"x": 500, "y": 400, "width": 10, "height": 10})).unwrap();
    for _ in 0..5 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert_eq!(measures() - before, 1, "an edit measures once");
    let expanded = size(&mut app);
    assert!(expanded.width >= 510.0 && expanded.height >= 410.0, "the new rectangle is in the fit target: {expanded:?}");
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(size(&mut app), original, "Undo removes the rectangle from the fit target");
    app.session.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(size(&mut app), expanded, "Redo restores the rectangle to the fit target");
    app.session.execute("artboard.setProps", &json!({"index": 0, "width": 800, "height": 600})).unwrap();
    let larger = size(&mut app);
    assert!(larger.width >= 800.0 && larger.height >= 600.0, "the larger artboard is in the fit target: {larger:?}");
    assert_eq!(measures() - before, 4, "each change of the drawing measures once");

    app.session.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    app.sync_views();
    let before = measures();
    for _ in 0..5 {
        app.session.execute("document.activate", &json!({"index": 0})).unwrap();
        assert_eq!(size(&mut app), larger, "the first drawing keeps its measurement");
        app.session.execute("document.activate", &json!({"index": 1})).unwrap();
        let other = size(&mut app);
        assert_eq!((other.width, other.height), (200.0, 100.0), "the second drawing has its own size");
    }
    assert_eq!(measures() - before, 1, "the new document is measured once, and the first keeps its measure");
}

/// Closing a document lets go of the boxes kept for its objects, also when the one left open is not measured again,
/// and when none is left.
#[test]
fn closing_a_document_lets_go_of_its_kept_boxes() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let mut uids = vec![];
    for _ in 0..2 {
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 300, "y": 20, "width": 15, "height": 10})).unwrap();
        assert!(app.content_bounds().is_some());
        uids.push(app.session.active().unwrap().uid);
    }
    let kept = |app: &VectorcraftApp| {
        let mut sources: Vec<u64> = app.canvas.content_bounds_sources.keys().copied().collect();
        let mut spans: Vec<u64> = app.canvas.content_bounds.iter().map(|((uid, _), _)| *uid).collect();
        sources.sort_unstable();
        spans.sort_unstable();
        assert_eq!(sources, spans);
        sources
    };
    assert_eq!(kept(&app), uids);
    app.session.execute("file.close", &json!({"index": 1})).unwrap();
    app.sync_views();
    assert_eq!(kept(&app), uids[..1], "the open document keeps its boxes");
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    app.sync_views();
    assert!(app.session.documents().is_empty());
    assert!(kept(&app).is_empty(), "no document is open");
}

/// The span of the active drawing's art and artboards, every object measured.
fn whole_span(app: &VectorcraftApp) -> Option<craft_geom::Rect> {
    let doc = &app.session.active().unwrap().doc;
    let boards = doc.artboards.iter().map(|a| a.rect).reduce(|r, a| r.union(a));
    craft_geom::union_opt(doc.art_bounds(), boards)
}

/// The canvas's scroll range after 20 moves of one object among 5,000 takes 20 measured objects, and one after a typed
/// character.
#[test]
fn an_edit_measures_the_changed_objects_of_the_drawing() {
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let mut doc = vectorcraft_doc::Document::new(800.0, 600.0);
    let layer = doc.layers[0].id;
    for i in 0..5_000 {
        let (x, y) = (f64::from(i % 100) * 8.0, f64::from(i / 100) * 12.0);
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 6.0, y + 9.0));
        let n = Node::path(doc.alloc_id(), path, vectorcraft_doc::Appearance::default_art());
        doc.insert(Some(layer), i as usize, n).unwrap();
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(doc, None);
    let type_id = app.run("text.create", json!({"x": 700, "y": 590, "text": "Ab", "font": "Source Sans 3"})).unwrap()["id"].clone();
    let measured = |app: &mut VectorcraftApp| {
        let before = vectorcraft_doc::visual_boxes_measured();
        let span = app.content_bounds();
        let count = vectorcraft_doc::visual_boxes_measured() - before;
        assert_eq!(span, whole_span(app));
        count
    };
    assert_eq!(measured(&mut app), 5_001, "the first measure takes in every object");

    let id = app.session.active().unwrap().doc.layers[0].children().unwrap()[2_500].id.0;
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let moves: usize = (0..20)
        .map(|_| {
            app.run("object.move", json!({"dx": 50, "dy": -9})).unwrap();
            measured(&mut app)
        })
        .sum();
    assert_eq!(moves, 20);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(measured(&mut app), 1, "Undo measures the object it moves back");
    app.run("text.editRange", json!({"id": type_id, "start": 2, "end": 2, "insert": "c"})).unwrap();
    assert_eq!(measured(&mut app), 1, "one more character measures the type alone");

    app.run("select.set", json!({"ids": [type_id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx.clone().unwrap();
    // The keymap builds in the first pass.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    measured(&mut app);
    // The frame can measure the span before or after the type takes the character, and it measures the edited type for
    // other marks too.
    let before = vectorcraft_doc::visual_boxes_measured();
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("d".into())]);
    let span = app.content_bounds();
    let count = vectorcraft_doc::visual_boxes_measured() - before;
    let type_id = vectorcraft_doc::NodeId(type_id.as_u64().unwrap());
    let NodeKind::Text(typed) = &app.session.active().unwrap().doc.node(type_id).unwrap().kind else { panic!("type") };
    assert_eq!(typed.plain_text(), "Abcd", "the document holds the typed character");
    assert_eq!(span, whole_span(&app));
    assert!(count < 1_000, "a typed character does not measure the drawing again: {count} objects");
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
fn direct_selection_clears_the_anchor_highlight_when_the_pointer_leaves_the_canvas() {
    use crate::dialogs::confirm::{ReplaceFilesPrompt, ask_replace_files};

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
    let at = app.canvas_view().unwrap().to_screen(anchor);
    let marked = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().any(|o| matches!(o, Overlay::Path { path, .. } if path.bounding_box().center().distance(anchor) < 1e-6))
    };

    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(app.hover_doc.is_some() && marked(&mut app), "hovering the anchor shows its ring");

    let doc = app.session.active().unwrap().uid;
    ask_replace_files(&mut app, doc, &["/tmp/a.svg".to_string()], &[], "file.export", json!({}));
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert!(is_open::<ReplaceFilesPrompt>(&app));
    assert!(app.hover_doc.is_none() && !marked(&mut app), "the modal clears the ring under a resting pointer");
    assert!(app.dialogs().unwrap().with(|h| h.cancel::<ReplaceFilesPrompt>(&ctx)));
    for _ in 0..20 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert!(app.hover_doc.is_some() && marked(&mut app), "closing the modal restores the ring without moving the pointer");

    app_step(&mut app, &ctx, vec![egui::Event::PointerGone]);
    assert!(app.hover_doc.is_none());
    assert!(!marked(&mut app), "leaving the canvas clears the ring");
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

/// While the wheel pans the view under a resting pointer, the canvas keeps the tool's last cursor instead of asking the
/// tool for it in every frame, which hit-tests the art under the pointer each time (#2452). Once the view has been
/// still for `HOVER_STILL_SECS`, the tool is asked again.
#[test]
fn a_wheel_pan_under_a_resting_pointer_keeps_the_tool_cursor() {
    let asks = || super::tool_adapter::CURSOR_ASKS.with(std::cell::Cell::get);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for i in 0..20 {
        let x = f64::from(i) * 15.0;
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 10, "height": 10})).unwrap();
    }
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let at = app.canvas_view().unwrap().rect.center();
    // The pointer comes in and rests, and the view is still: the tool gives its cursor.
    for _ in 0..12 {
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    }
    assert!(asks() > 0, "the tool gives the cursor over a still view");
    let wheel = |dy: f32| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, dy),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::default(),
        source: egui::MouseWheelSource::Unknown,
    };
    let before = (asks(), app.canvas_view().unwrap().center);
    for i in 0..10 {
        app_step(&mut app, &ctx, vec![wheel(if i % 2 == 0 { -2.0 } else { 3.0 })]);
    }
    assert_ne!(app.canvas_view().unwrap().center, before.1, "the wheel pans the view");
    assert_eq!(asks() - before.0, 0, "no frame of the pan asks the tool for its cursor");
    // Still for longer than HOVER_STILL_SECS (egui steps 1/60 s per frame here): the tool is asked again.
    let before = asks();
    for _ in 0..20 {
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    }
    assert!(asks() > before, "once the view is still, the tool gives the cursor again");
}

/// While type is being edited, Alt (Option) with an arrow steps the type and moves no caret: Left and Right the
/// tracking of a range and the kerning at a caret, Down the leading, Shift+Up the baseline shift, and the command
/// modifier five steps (#10523, #10733).
#[test]
fn alt_arrows_step_the_type_being_edited() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let inc = app.session.prefs.tracking_increment;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("abcd".into())]);
    let key = |key, modifiers| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec();
    let style = |app: &VectorcraftApp, byte: usize| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => vectorcraft_text::edit::style_at(&t.runs, byte + 1),
        _ => panic!("not text"),
    };
    let (alt, shift) = (egui::Modifiers::ALT, egui::Modifiers::SHIFT);
    // Select "cd".
    typing_frame(&mut app, &ctx, [key(egui::Key::ArrowLeft, shift), key(egui::Key::ArrowLeft, shift)].concat());
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowRight, alt));
    assert_eq!([0, 1, 2, 3].map(|at| style(&app, at).tracking), [0.0, 0.0, inc, inc], "Alt+Right tracks the range, which stays selected");
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowRight, alt | egui::Modifiers::COMMAND));
    assert_eq!(style(&app, 3).tracking, inc * 6.0, "with the command modifier, five steps");
    let leading = style(&app, 3).leading;
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowDown, alt));
    assert_ne!(style(&app, 3).leading, leading, "Alt+Down steps the leading");
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowUp, alt | shift));
    assert!(style(&app, 3).baseline_shift > 0.0, "Alt+Shift+Up raises the baseline");
    assert_eq!(style(&app, 0).baseline_shift, 0.0);
    // A caret between "b" and "c".
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowLeft, egui::Modifiers::NONE));
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowLeft, alt));
    assert_eq!(style(&app, 1).kerning, Some(-inc), "Alt+Left kerns at the caret");
    // The caret did not move by a word: typing goes in where it was.
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("x".into())]);
    assert_eq!(plain(&app, id), "abxcd");
    // In one frame the steps run in the order the keys came: Alt+Right tracks "abx" before a plain Left collapses it.
    typing_frame(&mut app, &ctx, key(egui::Key::Home, shift));
    typing_frame(&mut app, &ctx, [key(egui::Key::ArrowRight, alt), key(egui::Key::ArrowLeft, egui::Modifiers::NONE)].concat());
    assert_eq!(style(&app, 0).tracking, inc, "the step ran on the range, before the move that collapsed it");
}

/// A worker frame that left stacks of colorized images for a later frame (past its budget for
/// making their pixels) is not kept for a pan to copy from, and the canvas renders it whole again
/// once the view is still; that frame makes them.
#[test]
fn a_frame_that_left_stacks_for_later_renders_again() {
    keeping_color_settings(a_frame_that_left_stacks_renders_again);
}

fn a_frame_that_left_stacks_renders_again() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(crate::testing::two_stacks(), None);
    app.canvas.worker_started = true;
    let (worker, jobs, done_tx) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp, t: f64| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(t), ..Default::default() };
        ctx.run_ui(raw, |ui| show(app, ui)).textures_delta.clear();
    };
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    // Room for the lower stack's pixels (two 400-pixel squares) a frame, not for both stacks'.
    super::raster::TEST_STACK_BUDGET.with(|b| b.set(400 * 400 * 2));
    frame(&mut app, 1.0);
    let job = jobs.try_recv().expect("the canvas asks for a frame");
    let f = render_job(&mut r, &mut kept, &job);
    assert!(f.deferred && !f.reused, "room for one stack: the other is left for later");
    assert!(kept.is_none(), "a frame that left a stack for later is not kept");
    let done = crate::render_worker::Done {
        key: job.key,
        doc: job.doc,
        opts: job.opts,
        img: f.img,
        ms: 40.0,
        moved: f.moved,
        reused: f.reused,
        view_sized: f.view_sized,
        deferred: f.deferred,
        contour_fallback: f.contour_fallback,
    };
    done_tx.send(done).unwrap();
    frame(&mut app, 1.0);
    assert!(jobs.try_recv().is_err(), "shown, not asked for again yet");
    frame(&mut app, 1.0 + STILL_SECS + 0.1);
    let job = jobs.try_recv().expect("still: the canvas asks for the frame again");
    let f = render_job(&mut r, &mut kept, &job);
    super::raster::TEST_STACK_BUDGET.with(|b| b.set(vectorcraft_render::STACK_WORK_BUDGET));
    assert!(!f.reused, "rendered whole");
    assert!(!f.deferred, "it makes the stack left for later");
}

/// A physical wheel over the pasteboard uses the point under the cursor. Ctrl instead
/// scrolls sideways when Zoom with Mouse Wheel is off and the Ctrl-wheel preference is on.
#[test]
fn the_pasteboard_wheel_follows_the_pointer_and_the_horizontal_scroll_preference() {
    let (mut app, ctx, _) = rectangle_tool();
    app.session.prefs.zoom_with_mouse_wheel = true;
    app.session.prefs.ctrl_wheel_scrolls_sideways = true;
    let view = app.view_mut().unwrap();
    // Inside the scroll bars' range, which a wheel pan keeps the view in.
    view.center = Point::new(-150.0, -120.0);
    view.zoom = 1.0;
    view.fitted = true;
    app_step(&mut app, &ctx, vec![]);
    let before = app.canvas_view().unwrap();
    let at = before.rect.center() + vec2(70.0, 60.0);
    let anchor = before.to_doc(at);
    assert!(anchor.x < 0.0 && anchor.y < 0.0);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    let wheel = |modifiers| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        modifiers,
        source: egui::MouseWheelSource::Wheel,
    };
    app_step(&mut app, &ctx, vec![wheel(egui::Modifiers::NONE)]);
    let zoomed = app.canvas_view().unwrap();
    assert!(zoomed.zoom > before.zoom);
    assert!(zoomed.to_doc(at).distance(anchor) < 0.01);
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    app_step(&mut app, &ctx, vec![wheel(ctrl)]);
    // Animated Zoom eases a wheel zoom over the passes after its notch: let it finish before the sideways pan.
    let mut passes = 0;
    loop {
        let zoom = app.canvas_view().unwrap().zoom;
        app_step(&mut app, &ctx, vec![]);
        if app.canvas_view().unwrap().zoom == zoom {
            break;
        }
        passes += 1;
        assert!(passes < 120, "the eased wheel zoom finishes");
    }
    let ctrl_zoomed = app.canvas_view().unwrap();
    assert!(ctrl_zoomed.zoom > zoomed.zoom, "Ctrl-wheel zooms when Zoom with Mouse Wheel is on");

    app.session.prefs.zoom_with_mouse_wheel = false;
    app_step(&mut app, &ctx, vec![wheel(ctrl)]);
    let panned = app.canvas_view().unwrap();
    assert_ne!(panned.center.x, ctrl_zoomed.center.x);
    assert_eq!((panned.center.y, panned.zoom), (ctrl_zoomed.center.y, ctrl_zoomed.zoom));
    app.session.prefs.ctrl_wheel_scrolls_sideways = false;
    assert!(!crate::app::view::navigation(&app.session.prefs).ctrl_wheel_sideways);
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

/// Artboards made with no spacing touch, and the canvas paints every artboard's drop shadow before any artboard's
/// paper, so the lower artboard's shadow does not darken the upper one along the shared edge.
#[test]
fn touching_artboards_cast_no_shadow_on_each_other() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "artboards": 2, "artboardLayout": {"layout": "column", "spacing": 0}})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|ab| ab.rect).collect();
    assert_eq!(boards[0].y1, boards[1].y0, "the artboards touch");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true;
    let ctx = crate::testing::ui_context();
    let _ = shapes(&mut app, &ctx);
    let view = app.view_mut().unwrap();
    (view.zoom, view.center) = (1.0, Point::new(100.0, 200.0));
    let all = shapes(&mut app, &ctx);
    let papers: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s, Shape::Mesh(m) if m.texture_id == egui::TextureId::default() && m.vertices.first().is_some_and(|v| v.color == Color32::WHITE)))
        .map(|(at, _)| at)
        .collect();
    let shadows: Vec<usize> = all.iter().enumerate().filter(|(_, s)| matches!(s, Shape::Rect(r) if r.blur_width > 0.0)).map(|(at, _)| at).collect();
    assert_eq!((papers.len(), shadows.len()), (2, 2), "each artboard paints its paper and casts a shadow");
    assert!(shadows.iter().all(|s| papers.iter().all(|p| s < p)), "every shadow lies under both papers: shadows {shadows:?}, papers {papers:?}");
}

#[test]
fn artboard_shadow_preference_changes_only_normal_preview() {
    let _proof = crate::testing::DefaultProofView::new();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 180, "artboards": 2, "artboardLayout": {"layout": "column", "spacing": 20}})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap();
    let names: Vec<_> = app
        .session
        .active()
        .unwrap()
        .doc
        .artboards
        .iter()
        .enumerate()
        .map(|(index, artboard)| format!("{:02} - {}", index + 1, artboard.name))
        .collect();
    let export = |app: &mut VectorcraftApp| app.run("document.export", json!({"format": "png"})).unwrap();
    let before_export = export(&mut app);
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true;
    let ctx = crate::testing::ui_context();
    let _ = shapes(&mut app, &ctx);
    let view = app.view_mut().unwrap();
    (view.zoom, view.center) = (1.0, Point::new(100.0, 190.0));
    let paint = |app: &mut VectorcraftApp| {
        let output = shapes(app, &ctx);
        let shadow = output.iter().filter(|s| matches!(s, Shape::Rect(r) if r.blur_width > 0.0)).count();
        let paper = output
            .iter()
            .filter(|s| {
                matches!(s, Shape::Mesh(m) if m.texture_id == egui::TextureId::default()
            && m.vertices.first().is_some_and(|v| v.color == Color32::WHITE))
            })
            .count();
        let named = names.iter().all(|name| output.iter().any(|s| matches!(s, Shape::Text(t) if t.galley.text() == name.as_str())));
        (shadow, paper, named)
    };
    assert_eq!(paint(&mut app), (2, 2, true), "normal Preview casts both shadows by default");

    app.run("prefs.set", json!({"key": "showArtboardShadows", "value": false})).unwrap();
    assert_eq!(paint(&mut app), (0, 2, true), "normal Preview still paints both named boards");
    assert_eq!(super::artboards::border(&app, false), craft::ui::canvas::PageBorder::Line);
    assert_eq!(export(&mut app), before_export, "the same artwork exports with shadows off");

    app.run("view.proofColors", json!({"on": true})).unwrap();
    assert!(vectorcraft_render::proof::active_proof().is_some());
    assert!(!vectorcraft_render::proof::overprint_preview_on());
    assert_eq!(paint(&mut app).0, 2, "Proof Colors keeps both shadows with the preference off");
    assert_eq!(super::artboards::border(&app, false), craft::ui::canvas::PageBorder::DropShadow);
    app.run("view.proofColors", json!({"on": false})).unwrap();
    assert_eq!(paint(&mut app), (0, 2, true), "turning Proof Colors off restores normal Preview");

    app.run("view.outline", json!({})).unwrap();
    assert_eq!(paint(&mut app).0, 0);
    assert_eq!(super::artboards::border(&app, true), craft::ui::canvas::PageBorder::Line);
    app.run("view.outline", json!({})).unwrap();
    for mode in ["view.pixelPreview", "view.trimView"] {
        app.run(mode, json!({})).unwrap();
        assert_eq!(super::artboards::border(&app, false), craft::ui::canvas::PageBorder::DropShadow, "{mode}");
        app.run(mode, json!({})).unwrap();
    }
    for show in [false, true] {
        app.run("prefs.set", json!({"key": "showArtboardShadows", "value": show})).unwrap();
        app.run("view.overprintPreview", json!({"on": true})).unwrap();
        assert_eq!(paint(&mut app).0, 0);
        assert_eq!(super::artboards::border(&app, false), craft::ui::canvas::PageBorder::None);
        app.run("view.overprintPreview", json!({"on": false})).unwrap();
    }
    assert_eq!(paint(&mut app), (2, 2, true), "turning the preference on restores normal Preview");
}

#[test]
fn the_worker_s_frame_reaches_its_texture_image_in_the_buffer_it_was_rendered_into() {
    let (doc, key) = pan_doc();
    let mut r = vectorcraft_render::Renderer::new();
    let job = pan_job(&doc, &key, (0.0, 0.0));
    let frame = render_job(&mut r, &mut None, &job).img;
    let at = frame.pixels.as_ptr() as usize;
    let color = color_image_owned(frame);
    assert_eq!(color.pixels.as_ptr() as usize, at, "the frame's pixels are handed to the image, not copied");
    let bytes = vectorcraft_render::Renderer::new().render(&doc, job.w, job.h, job.view, &job.opts);
    assert!(bytemuck::cast_slice::<Color32, u8>(&color.pixels) == bytes.pixels.as_slice(), "the image holds the frame's pixels");
    assert_eq!(color.size, [256, 128]);
    // A raster whose pixels don't match its size gives an empty image of that size.
    let short = vectorcraft_render::Rendered { width: 3, height: 2, pixels: vec![u32::MAX; 5] };
    let empty = color_image_owned(short);
    assert_eq!(empty.pixels.len(), 6, "the empty image has one pixel per position of its size");
    assert!(empty.size == [3, 2] && empty.pixels.iter().all(|c| *c == Color32::TRANSPARENT), "a raster of the wrong length is not shown");
}

/// While a 3D and Materials panel control's drag previews a change, the canvas draws rendered 3D
/// effects at Low quality, and its frames leave the drag running, so the drag stays one undo step;
/// the frame after the release draws them at the quality they hold.
#[test]
fn a_3d_panel_drag_draws_rendered_3d_at_draft_quality() {
    use crate::panels::{Live, three_d};
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.canvas.worker_started = true; // render on this thread
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"render": {"mode": "rendered", "quality": "high"}}})).unwrap();
    let undo_len = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let drawn = |app: &mut VectorcraftApp| {
        shapes(app, &ctx);
        let (key, (_, opts)) = (app.canvas.key.clone().unwrap(), app.canvas.shown.clone().unwrap());
        assert_eq!(key.revision, app.session.active().unwrap().revision, "the edit is drawn");
        (key.three_d_draft, opts.three_d_draft)
    };
    assert_eq!(drawn(&mut app), (false, false), "before the drag");
    let history = undo_len(&app);
    for depth in [80.0, 120.0] {
        three_d::send(&mut app, serde_json::Map::from_iter([("depth".to_string(), json!(depth))]), Live::Dragging);
        assert_eq!(drawn(&mut app), (true, true), "while the drag previews depth {depth}");
        assert!(app.session.in_interaction(), "the frame leaves the drag at depth {depth} running");
    }
    three_d::send(&mut app, serde_json::Map::new(), Live::Released);
    assert_eq!(drawn(&mut app), (false, false), "after the release");
    assert_eq!(undo_len(&app), history + 1, "the drag is one undo step");
}

/// With no worker, a frame that left stacks for a later frame renders whole once the view has been
/// still, though the document didn't change: it is not taken as drawn already.
#[test]
fn a_ui_thread_frame_that_left_stacks_for_later_renders_again() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(crate::testing::two_stacks(), None);
    // No worker: the canvas draws on this thread, with room for the lower stack's pixels (two
    // 400-pixel squares) a frame, not for both stacks'.
    app.canvas.worker_started = true;
    super::raster::TEST_STACK_BUDGET.with(|b| b.set(400 * 400 * 2));
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp, t: f64| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(t), ..Default::default() };
        ctx.run_ui(raw, |ui| show(app, ui)).textures_delta.clear();
    };
    frame(&mut app, 1.0);
    assert!(app.canvas.renderer.stats.stacks_deferred > 0, "the first frame leaves a stack for later");
    frame(&mut app, 1.0);
    frame(&mut app, 1.0 + STILL_SECS + 0.1);
    frame(&mut app, 1.0 + STILL_SECS + 0.2);
    super::raster::TEST_STACK_BUDGET.with(|b| b.set(vectorcraft_render::STACK_WORK_BUDGET));
    assert_eq!(app.canvas.renderer.stats.stacks_deferred, 0, "still: the frame rendered whole made the stack");
}

/// A change during a render discards that frame, clears it from pending, and lets the next job finish.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_worker_discards_a_frame_when_stroke_trimming_changes() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, mpsc};

    use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};

    let (doc, key) = pan_doc();
    let generation = Arc::new(AtomicU64::new(0));
    let generation_at_render = Arc::clone(&generation);
    let (started, rendering) = mpsc::sync_channel(0);
    let (resume, paused) = mpsc::sync_channel(0);
    let mut worker = crate::render_worker::Worker::spawn_with_render(
        crate::testing::ui_context(),
        move || generation_at_render.load(Ordering::Acquire),
        move |renderer, kept, job| {
            assert_eq!(trims_inner_lobes(), job.key.trim_inner_stroke_lobes);
            if !trims_inner_lobes() {
                started.send(()).unwrap();
                paused.recv().unwrap();
            }
            crate::render_worker::render(renderer, kept, job)
        },
    )
    .unwrap();

    with_trim_inner_lobes(false, || {
        let key = CacheKey { trim_inner_stroke_lobes: trims_inner_lobes(), ..key };
        assert!(worker.submit(pan_job(&doc, &key, (0.0, 0.0))));
        rendering.recv().unwrap();
        with_trim_inner_lobes(true, || {
            generation.store(u64::from(trims_inner_lobes()), Ordering::Release);
            resume.send(()).unwrap();
            assert!(worker.wait_for_completion().is_none(), "the stale pixels were discarded");
            assert!(worker.pending.is_none());

            let key = CacheKey { trim_inner_stroke_lobes: trims_inner_lobes(), ..key };
            let job = pan_job(&doc, &key, (0.0, 0.0));
            let expected = job.key.clone();
            assert!(worker.submit(job));
            assert_eq!(worker.wait_for_completion().unwrap().key, expected);
            assert!(worker.pending.is_none());
        });
    });
}

/// An Objects on Path click that attaches nothing says why in the status bar. The click that then
/// attaches clears that message, and leaves a message set since in place.
#[test]
fn an_objects_on_path_click_says_why_it_attached_nothing_until_one_attaches() {
    use vectorcraft_tools::objects_on_path::{CLICK_PATH, SELECT_OBJECTS};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    app.session.execute("shape.line", &json!({"x1": 50, "y1": 200, "x2": 350, "y2": 200})).unwrap();
    let square = id(app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 20, "height": 20})).unwrap());
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("objectsOnPath");
    let view = app.view_info();
    let click = |app: &mut VectorcraftApp, x: f64, y: f64| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(app, &PointerEvent::new(kind, x, y), view);
        }
    };
    click(&mut app, 200.0, 200.0);
    assert_eq!(app.ui.status, SELECT_OBJECTS, "nothing is selected");
    app.session.execute("select.set", &json!({"ids": [square]})).unwrap();
    click(&mut app, 200.0, 280.0);
    assert_eq!(app.ui.status, CLICK_PATH, "the click missed the path");
    click(&mut app, 200.0, 200.0);
    assert_eq!(app.ui.status, "", "the click that attaches clears the message");
    app.session.execute("edit.undo", &json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": [square]})).unwrap();
    click(&mut app, 200.0, 280.0);
    assert_eq!(app.ui.status, CLICK_PATH);
    app.status("A newer message");
    click(&mut app, 200.0, 200.0);
    assert_eq!(app.ui.status, "A newer message", "a message set since stays");

    app.session.execute("shape.line", &json!({"x1": 50, "y1": 250, "x2": 350, "y2": 250})).unwrap();
    app.session.execute("select.set", &json!({"ids": [square]})).unwrap();
    click(&mut app, 200.0, 280.0);
    assert_eq!(app.ui.status, CLICK_PATH);
    click(&mut app, 200.0, 250.0);
    assert!(app.ui.status.contains("an object already on a path can't be attached again"), "the refusal replaces the guidance: {}", app.ui.status);
}

#[test]
fn fit_all_bounds_to_drawing_area_and_does_not_strand_in_void() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }

    // 1. Normal fitAll fits the 800x600 artboard:
    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let v = app.canvas_view().unwrap();
    assert_eq!(v.center, Point::new(400.0, 300.0));
    assert!(v.zoom > 0.5, "zoom was {}", v.zoom);

    // 2. Off-artboard art within the drawing area (e.g. at x=2000) is included:
    app.session.execute("shape.rectangle", &json!({"x": 2000.0, "y": 0.0, "width": 100.0, "height": 100.0})).unwrap();
    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let v_near = app.canvas_view().unwrap();
    assert!(v_near.center.x > 500.0, "center moved to include off-artboard art: {:?}", v_near.center);

    // 2b. Off-area art that can still fit in the window at minimum zoom (e.g. x=9000, past da.x1=8591.5) is included:
    app.session.execute("shape.rectangle", &json!({"x": 9000.0, "y": 0.0, "width": 100.0, "height": 100.0})).unwrap();
    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let v_off_fit = app.canvas_view().unwrap();
    assert!(v_off_fit.visible().x1 >= 9100.0, "fitAll must include off-area art at x=9000 when it fits: {:?}", v_off_fit.visible());
    assert!(v_off_fit.visible().x0 <= 0.0, "fitAll must still show the artboard at x=0: {:?}", v_off_fit.visible());

    // 3. An object placed far away (e.g. 1.4 million pt):
    // Previously this would expand fitAll to 1.4M pt and clamp zoom to 0.0313 at center 700k pt (blank canvas).
    app.session.execute("shape.rectangle", &json!({"x": 1_400_000.0, "y": 0.0, "width": 100.0, "height": 100.0})).unwrap();
    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let v2 = app.canvas_view().unwrap();
    let da = app.session.active().unwrap().doc.drawing_area();
    assert!(da.contains(v2.center), "center {:?} must be within drawing area {:?}", v2.center, da);
    assert!(v2.zoom > 0.05, "zoom was {}, not collapsed to min zoom", v2.zoom);

    // 4. An object partially inside the drawing area and extending beyond its edge:
    // Fit All must include the entire object (not clip it to the drawing area edge).
    let partial_x0 = da.x1 - 500.0;
    let partial_w = 2500.0;
    let partial_x1 = partial_x0 + partial_w;
    app.session.execute("shape.rectangle", &json!({"x": partial_x0, "y": 0.0, "width": partial_w, "height": 500.0})).unwrap();
    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let v3 = app.canvas_view().unwrap();
    let vis = v3.visible();
    assert!(vis.x1 >= partial_x1, "visible right {} must show the full partially-outside object up to {}", vis.x1, partial_x1);
    assert!(v3.center.x > da.x1 / 2.0, "center {:?} must reflect the full object extent past da.x1", v3.center);
}

#[test]
fn large_canvas_zoom_floor_and_artboard_limits() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.prefs.display_print_size = false;

    // 1. Standard document zoom floor is 3.13%:
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
    app.run("view.setZoom", json!({"zoom": 0.1})).unwrap();
    let z_std = app.view().unwrap().zoom;
    let pct_std = crate::state::zoom_display_percent(z_std, app.print_ppi());
    assert!((pct_std - 3.13).abs() < 0.01, "standard document clamps to 3.13%: {pct_std}%");

    // 2. Large canvas document zoom floor is 0.31% (0.00313):
    app.run("file.new", json!({"width": 30_000, "height": 20_000})).unwrap();
    assert!(app.session.active().unwrap().doc.is_large_canvas());
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
    app.run("view.setZoom", json!({"zoom": 0.31})).unwrap();
    let z_large = app.view().unwrap().zoom;
    let pct_large = crate::state::zoom_display_percent(z_large, app.print_ppi());
    assert!((pct_large - 0.31).abs() < 0.01, "large canvas sets zoom to 0.31%: {pct_large}%");

    // Even smaller zoom clamps to floor (0.31%):
    app.run("view.setZoom", json!({"zoom": 0.05})).unwrap();
    let z_min = app.view().unwrap().zoom;
    let pct_min = crate::state::zoom_display_percent(z_min, app.print_ppi());
    assert!((pct_min - 0.31).abs() < 0.01, "large canvas clamps to floor 0.31%: {pct_min}%");

    // Zoom In steps up to next rung (0.42%):
    app.run("view.zoomIn", json!({})).unwrap();
    let z_step_up = app.view().unwrap().zoom;
    let pct_up = crate::state::zoom_display_percent(z_step_up, app.print_ppi());
    assert!((pct_up - 0.42).abs() < 0.01, "zoom in steps to next rung 0.42%: {pct_up}%");

    // Zoom Out steps back down (0.31%):
    app.run("view.zoomOut", json!({})).unwrap();
    let z_step_down = app.view().unwrap().zoom;
    let pct_down = crate::state::zoom_display_percent(z_step_down, app.print_ppi());
    assert!((pct_down - 0.31).abs() < 0.01, "zoom out steps down to 0.31%: {pct_down}%");
}

#[test]
fn fit_on_screen_respects_queue_order_and_unconsumed_fallback() {
    use craft::ui::canvas::{ViewCommands, ViewRequest, ViewTarget};
    let scheme = crate::app::view::zoom_scheme(None, 1.0, vectorcraft_doc::CanvasKind::Standard, false);
    let mut cv = craft::behavior::CanvasView::new(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)), Point::new(0.0, 0.0), 1.0);
    let target = ViewTarget::new(craft_geom::Size::new(2000.0, 1000.0)).artboard(craft_geom::Rect::new(0.0, 0.0, 400.0, 300.0));
    let layers = || None;

    // 1. [FitArtboard, FitOnScreen]: FitArtboard runs first, then FitOnScreen runs last and wins.
    let mut queued = vec![ViewRequest::Command(ViewCommands::FitArtboard), ViewRequest::Command(ViewCommands::FitOnScreen)];
    let mut seen_center_before_fit_all = None;
    let (handled, ease) = apply_queued_fit_on_screen(&mut queued, &mut cv, &target, &layers, 1.0, &scheme, |cv| {
        seen_center_before_fit_all = Some(cv.center);
        cv.center = Point::new(1000.0, 500.0);
        true
    });
    assert!(handled && ease);
    assert!(queued.is_empty(), "both earlier FitArtboard and handled FitOnScreen are consumed");
    assert_eq!(seen_center_before_fit_all, Some(Point::new(200.0, 150.0)), "FitArtboard ran before FitOnScreen");
    assert_eq!(cv.center, Point::new(1000.0, 500.0), "later FitOnScreen won over earlier FitArtboard");

    // 2. [FitOnScreen, FitArtboard]: FitOnScreen runs first; FitArtboard stays queued after it.
    let mut queued = vec![ViewRequest::Command(ViewCommands::FitOnScreen), ViewRequest::Command(ViewCommands::FitArtboard)];
    let (handled, ease) = apply_queued_fit_on_screen(&mut queued, &mut cv, &target, &layers, 1.0, &scheme, |cv| {
        cv.center = Point::new(1000.0, 500.0);
        true
    });
    assert!(handled && ease);
    assert_eq!(queued, vec![ViewRequest::Command(ViewCommands::FitArtboard)], "later FitArtboard stays queued to run after FitOnScreen");

    // 3. When fit_all returns false, FitOnScreen is NOT consumed.
    let mut queued = vec![ViewRequest::Command(ViewCommands::FitOnScreen)];
    let (handled, ease) = apply_queued_fit_on_screen(&mut queued, &mut cv, &target, &layers, 1.0, &scheme, |_| false);
    assert!(!handled && !ease);
    assert_eq!(queued, vec![ViewRequest::Command(ViewCommands::FitOnScreen)], "unhandled FitOnScreen stays in the queue");
}

#[test]
fn wheel_zooms_a_large_document_below_standard_floor() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("prefs.set", &json!({"key": "zoomWithMouseWheel", "value": true})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    app.session.execute("file.new", &json!({"width": 30_000, "height": 20_000})).unwrap();
    assert!(app.session.active().unwrap().doc.is_large_canvas());
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    app.run("view.setZoom", json!({"zoom": 3.13})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let center = app.canvas_view().unwrap().rect.center();
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -5.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::default(),
        source: egui::MouseWheelSource::Unknown,
    };
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(center), wheel]);
    let pct = crate::state::zoom_display_percent(app.view().unwrap().zoom, app.print_ppi());
    assert!((0.31..3.13).contains(&pct), "wheel zoom on large canvas must go below 3.13%: {pct}%");
}
