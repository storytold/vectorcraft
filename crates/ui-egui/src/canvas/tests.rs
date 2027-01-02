use craft::pages::ui::marks::{HiddenMark, MarkAnchor, PlacedMark};
use craft::ui::dialog::StackDialog;
use craft_geom::Shape as _;
use craft_geom::{Affine, Point};
use egui::{Color32, Pos2, Shape, pos2, vec2};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_tools::{Mods, Overlay, PointerEvent, PointerKind};

use super::artboards::names_an_artboard;
use super::cursor::still_wait;
use super::fill::{fill_view, polygon_area};
use super::marks::{HiddenMarks, thread_overlays};
use super::outline::{ViewHides, node_outline, node_outline_with_baselines, walk_drawn};
use super::raster::{follow_key, frame_view, pixel_region, placed_changes, placed_key_at, placed_since, poll_worker};
use super::*;
use crate::CacheKey;
use crate::panels::actions::tests_support::{cancel_dialog, is_open};
use crate::tests::taskbar::{click, offer, on_canvas};

include!("../tests/support/canvas/tests.rs");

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

/// Off macOS Ctrl is folded into Cmd, but a Ctrl-held Rotate press only keeps the axis lock when the preference and
/// Smart Guides are on; with either off, Cmd stays and the press borrows the last-used selection tool, as it always
/// did.
#[test]
fn a_ctrl_rotate_press_only_keeps_the_axis_lock_when_the_preference_is_on() {
    use craft::keymap::Platform;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("directSelection");
    app.select_tool("rotate");
    app.ui.view.smart_guides = true;
    let ctx = crate::testing::ui_context();
    craft::ui::testing::windows::set_os(&ctx, Platform::Windows);
    ctx.run_ui(egui::RawInput { events: vec![egui::Event::ModifiersChanged(egui::Modifiers::CTRL)], ..Default::default() }, |_| {})
        .textures_delta
        .clear();
    let held = |app: &VectorcraftApp| held_mods_for(app, &ctx);

    app.session.prefs.rotation_ctrl_axis_lock = false;
    let off = held(&app);
    assert!(off.cmd, "with the preference off Ctrl still counts as Cmd for the borrow");
    assert_eq!(app.session.hover_tool_id(&off), "directSelection", "Ctrl borrows the last-used selection tool");

    app.session.prefs.rotation_ctrl_axis_lock = true;
    let on = held(&app);
    assert!(!on.cmd, "with the preference on, off macOS the folded Cmd is cleared");
    assert_eq!(app.session.hover_tool_id(&on), "rotate", "Rotate keeps the gesture for the axis lock");

    app.ui.view.smart_guides = false;
    let no_guides = held(&app);
    assert!(no_guides.cmd, "with Smart Guides off Ctrl still counts as Cmd for the borrow");
    assert_eq!(app.session.hover_tool_id(&no_guides), "directSelection", "Ctrl borrows the last-used selection tool");

    app.ui.view.smart_guides = true;
    app.session.prefs.allow_snapping = false;
    let no_snapping = held(&app);
    assert!(no_snapping.cmd, "with Allow Snapping off Ctrl still counts as Cmd for the borrow");
    assert_eq!(app.session.hover_tool_id(&no_snapping), "directSelection", "Ctrl borrows the last-used selection tool");

    app.session.prefs.allow_snapping = true;
    app.ui.view.pixel_preview = true;
    let pixel = held(&app);
    assert!(pixel.cmd, "with Pixel Preview on Ctrl still counts as Cmd for the borrow");
    assert_eq!(app.session.hover_tool_id(&pixel), "directSelection", "Ctrl borrows the last-used selection tool");
}

#[test]
fn ctrl_held_rotate_cursor_uses_the_adjusted_mods_of_the_press() {
    use craft::keymap::Platform;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("directSelection");
    app.select_tool("rotate");
    app.ui.view.smart_guides = true;
    app.session.prefs.rotation_ctrl_axis_lock = true;
    let ctx = crate::testing::ui_context();
    craft::ui::testing::windows::set_os(&ctx, Platform::Windows);
    let raw = |events: Vec<egui::Event>| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))),
        events,
        ..Default::default()
    };
    crate::testing::app_frame(&mut app, &ctx, raw(vec![]));
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    crate::testing::app_frame(&mut app, &ctx, raw(vec![egui::Event::ModifiersChanged(egui::Modifiers::CTRL), egui::Event::PointerMoved(at)]));
    let mods = held_mods_for(&app, &ctx);
    assert!(mods.ctrl && !mods.cmd, "Rotate keeps the Ctrl press instead of lending it: {mods:?}");
    let (id, with, cursor) = app.canvas.hover_cursor.expect("the canvas asks the tool for a cursor");
    assert_eq!(id, "rotate");
    assert_eq!(with, mods, "the cursor uses the same adjusted modifiers as the press");
    let doc_at = app.canvas_view().unwrap().to_doc(at);
    assert_eq!(cursor, app.session.cursor(doc_at, mods, app.view_info()), "the cursor is the Rotate tool's");
}

/// Off macOS Ctrl is folded into Cmd for the tools; only Rotate with its axis lock active keeps
/// physical Ctrl. With the Selection tool active on Windows, Ctrl alone gives the cursor Cmd, as
/// the press does.
#[test]
fn selection_cursor_keeps_cmd_and_no_ctrl_on_windows() {
    use craft::keymap::Platform;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    craft::ui::testing::windows::set_os(&ctx, Platform::Windows);
    let raw = |events: Vec<egui::Event>| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))),
        events,
        ..Default::default()
    };
    crate::testing::app_frame(&mut app, &ctx, raw(vec![]));
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    crate::testing::app_frame(&mut app, &ctx, raw(vec![egui::Event::ModifiersChanged(egui::Modifiers::CTRL), egui::Event::PointerMoved(at)]));
    let (id, mods, _) = app.canvas.hover_cursor.expect("the canvas asks the tool for a cursor");
    assert_eq!(id, "selection");
    assert!(mods.cmd && !mods.ctrl, "Selection keeps Cmd and no physical Ctrl for the cursor: {mods:?}");
}

/// On Windows a fast Rotate drag with Ctrl held, whose button comes up in the pass that starts the drag, reports its
/// release in the next pass. Letting go of Ctrl before that pass must still commit the locked turn: the release keeps
/// the Ctrl the button came up with, not the keyboard's state when the release reaches the tool.
#[test]
fn a_fast_ctrl_locked_rotate_drag_commits_the_locked_turn_after_ctrl_is_let_go() {
    use craft::keymap::Platform;
    use egui::{Event, Modifiers};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("rotate");
    app.ui.view.smart_guides = true;
    app.session.prefs.rotation_ctrl_axis_lock = true;
    let ctx = crate::testing::ui_context();
    craft::ui::testing::windows::set_os(&ctx, Platform::Windows);
    let frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), events, ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw);
    };
    frame(&mut app, vec![]);
    let view = app.canvas_view().unwrap();
    // The rectangle turns about its centre (150, 130); press level to its right and drag 80° down.
    let from = view.to_screen(Point::new(250.0, 130.0));
    let (dx, dy) = (80.0_f64.to_radians().cos(), 80.0_f64.to_radians().sin());
    let to = view.to_screen(Point::new(150.0 + 100.0 * dx, 130.0 + 100.0 * dy));
    let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    // Press with Ctrl held.
    frame(&mut app, vec![Event::ModifiersChanged(Modifiers::CTRL), Event::PointerMoved(from), button(from, true, Modifiers::CTRL)]);
    // Move and let go of the button in one frame: the canvas starts the drag in this pass and gets the release in the next.
    frame(&mut app, vec![Event::PointerMoved(to), button(to, false, Modifiers::CTRL)]);
    // Let go of Ctrl before the pass that reports the release.
    frame(&mut app, vec![Event::ModifiersChanged(Modifiers::NONE)]);
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let bounds = node.geometric_bounds().unwrap();
    assert!(
        (bounds.width() - 60.0).abs() < 1e-3 && (bounds.height() - 100.0).abs() < 1e-3,
        "the turn locks upright at 90°, not the free 80° angle: {bounds:?}"
    );
    assert!(bounds.center().distance(Point::new(150.0, 130.0)) < 1e-3, "the turn keeps the centre: {bounds:?}");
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

/// A stroke with more brush art than one description measures says that its bounds are approximate, also in the
/// art of a symbol. The plain object after it does not.
#[test]
fn canvas_accessibility_says_when_brush_bounds_are_approximate() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::Appearance;

    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let past_limit = vectorcraft_effects::MAX_LOOKED_AT + 1;
    for (count, in_symbol, approximate) in [(10, false, 0), (past_limit, false, 1), (10, true, 0), (past_limit, true, 1)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
        let plain = app.run("shape.rectangle", json!({"x": 45, "y": 70, "width": 80, "height": 35})).unwrap()["id"].clone();
        let brushed = {
            let points: Vec<Point> = (0..count).map(|i| Point::new((i % 100) as f64, (i % 2) as f64)).collect();
            let mut look = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            let id = doc.alloc_id();
            let layer = doc.layers[0].id;
            let line = Node::path(id, PathData::new(vec![SubPath::polyline(&points, false)]), look);
            json!(doc.insert(Some(layer), 0, line).unwrap().0)
        };
        let shown = if in_symbol { app.run("symbol.new", json!({"name": "Mark", "ids": [brushed]})).unwrap()["id"].clone() } else { brushed };
        app.session.prefs.use_preview_bounds = true;
        app.run("select.set", json!({"ids": [shown, plain]})).unwrap();
        let win = doc_windows::current(&app).unwrap();
        let (said, _) = canvas_selection_frame(&mut app, &ctx, win, BodyKind::Live, 1.0);
        assert_eq!(said.matches("height ").count(), 2, "{count} anchors, in a symbol: {in_symbol}: {said}");
        assert_eq!(said.matches("Approximate bounds.").count(), approximate, "{count} anchors, in a symbol: {in_symbol}: {said}");
    }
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
    let boxes = st.doc.node_boxes();
    let bounds = node_outline(g, &boxes, ViewHides::default()).bounding_box();
    assert!((bounds.x0 - 100.0).abs() < 0.01 && (bounds.x1 - 200.0).abs() < 0.01, "{bounds:?}");
    assert_eq!(
        node_outline(st.doc.node(line).unwrap(), &boxes, ViewHides::default()).bounding_box().x0,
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
    assert_eq!(node_outline(inst.unwrap(), &st.doc.node_boxes(), ViewHides::default()).bounding_box(), Rect::new(20.0, 30.0, 40.0, 50.0));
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
    let boxes = st.doc.node_boxes();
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
        let got = outline_points(&node_outline(&n, &boxes, ViewHides::default()));
        assert!(same_points(&got, &frame), "{case}: {got:?} is not the frame {frame:?}");
    }
    // In perspective, the frame's corners go through the projection.
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.1, 1.0, 0.0], [0.004, 0.0, 1.0]]);
    let mut n = inst.clone();
    in_perspective(&mut n, h);
    let (_, flat) = placed(Affine::IDENTITY);
    let drawn = flat.map(|p| h.apply(p).unwrap());
    let got = outline_points(&node_outline(&n, &boxes, ViewHides::default()));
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
    let got = outline_points(&node_outline(&n, &st.doc.node_boxes(), ViewHides::default()));
    assert!(same_points(&got, &drawn), "{got:?} is not the projected box {drawn:?}");
    // With its baselines, the line the letters stand on follows, through the projection too. The type stands at y = 150.
    let got = outline_points(&node_outline_with_baselines(&n, &st.doc.node_boxes(), ViewHides::default()));
    let (outline, baseline) = got.split_at(4);
    assert!(same_points(outline, &drawn), "{outline:?} is not the projected box {drawn:?}");
    assert_eq!(baseline.len(), 2, "one line: {baseline:?}");
    for at in baseline.iter().map(|q| h.inverse().unwrap().apply(*q).unwrap()) {
        assert!((at.y - 150.0).abs() < 0.5 && at.x > b.x0 - 1.0 && at.x < b.x1 + 1.0, "{at:?} is not on the baseline");
    }
}

#[test]
fn baselines_past_the_horizon_or_the_point_limit_are_left_out() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let r = s.execute("text.create", &json!({"x": 100, "y": 150, "text": "Hello", "size": 24, "area": {"width": 100, "height": 60}})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    let st = s.active().unwrap();
    let with_baselines = |baselines: Vec<(Point, Point)>| {
        let mut n = st.doc.node(id).unwrap().clone();
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.cached_baselines = baselines;
        n
    };
    let points = |n: &Node| outline_points(&node_outline_with_baselines(n, &st.doc.node_boxes(), ViewHides::default())).len();
    let frame = points(&with_baselines(vec![]));
    let line = |length: f64| (Point::ZERO, Point::new(length, 0.0));
    assert_eq!(points(&with_baselines(vec![line(50.0), line(900.0)])), frame + 4, "both lines");
    // The horizon is at x = 500: the second line runs past it.
    let seen_from_the_side = |baselines| {
        let mut n = with_baselines(baselines);
        in_perspective(&mut n, craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.002, 0.0, 1.0]]));
        points(&n)
    };
    assert_eq!(seen_from_the_side(vec![line(50.0), line(900.0)]), 4 + 2, "the box and the first line");
    // A line left out takes no room from the lines after it.
    let mut baselines = vec![line(50.0); super::outline::OVERLAY_MAX_ANCHORS];
    baselines[0] = line(900.0);
    assert_eq!(seen_from_the_side(baselines), super::outline::OVERLAY_MAX_ANCHORS);
    let long = points(&with_baselines(vec![line(50.0); super::outline::OVERLAY_MAX_ANCHORS]));
    assert!(long > frame && long <= super::outline::OVERLAY_MAX_ANCHORS, "{long} points");
}

/// Type turned before it went into perspective is outlined along its own box, turned with it.
#[test]
fn turned_type_in_perspective_is_outlined_along_its_own_box() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let r = s.execute("text.create", &json!({"x": 100, "y": 150, "text": "Hello world", "size": 24})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    let st = s.active().unwrap();
    let mut n = st.doc.node(id).unwrap().clone();
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    let b = t.bounds().unwrap();
    let turn = Affine::rotate_about(30f64.to_radians(), b.center());
    t.xf = turn * t.xf;
    let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.1, 1.0, 0.0], [0.002, 0.0, 1.0]]);
    in_perspective(&mut n, h);
    let drawn = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(|(x, y)| h.apply(turn * Point::new(x, y)).unwrap());
    let got = outline_points(&node_outline(&n, &st.doc.node_boxes(), ViewHides::default()));
    assert!(same_points(&got, &drawn), "{got:?} is not the projected box {drawn:?}");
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

/// `rgb` as the display transform `t` shows it.
fn convert8(t: &craft::color_ui::display::DisplayTransform, rgb: [u8; 3]) -> [u8; 3] {
    let mut px = [rgb[0], rgb[1], rgb[2], 255];
    t.apply_rgba8(&mut px);
    [px[0], px[1], px[2]]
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

#[test]
fn preview_picker_samples_paper_at_a_clipping_path_outline() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 40, "height": 40})).unwrap();
    let art = app.run("shape.rectangle", json!({"x": 5, "y": 20, "width": 30, "height": 15, "align": false})).unwrap()["id"].clone();
    let mask = app.run("shape.rectangle", json!({"x": 10.5, "y": 10, "width": 20, "height": 20, "align": false})).unwrap()["id"].clone();
    let group = app.run("object.clippingMask.make", json!({"ids": [art, mask]})).unwrap()["id"].clone();
    app.run("object.isolate", json!({"id": group})).unwrap();
    let origin = app.session.active().unwrap().doc.artboards[0].rect.origin();
    let rect = egui::Rect::from_min_size(Pos2::ZERO, vec2(64.0, 64.0));
    let view = CanvasView::new(rect, origin + craft_geom::Vec2::new(20.0, 20.0), 1.0);
    let edge = origin + craft_geom::Vec2::new(10.5, 15.0);
    let ctx = crate::testing::ui_context();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let sample = |app: &mut VectorcraftApp| raster::sample_color(app, ui, &view, edge).unwrap().to_rgba().0;
        let paper = sample(&mut app);
        assert_eq!(paper, [255; 4]);
        app.run("prefs.set", json!({"key": "showClippedArtInIsolation", "value": true})).unwrap();
        assert_eq!(sample(&mut app), paper);
    });
    output.textures_delta.clear();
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
        fonts: Default::default(),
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
                no_inks: false,
                contour_fallback: false,
                placement_refusal: false,
                contour_reduced: false,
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
            no_inks: false,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced: false,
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
            no_inks: false,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced: false,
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
            no_inks: false,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced: false,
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

/// A frame is drawn again when art that a placed document showed while a linked file was missing was
/// replaced ([`CacheKey::stand_ins`]), and not in a document that shows no placed document.
#[test]
fn a_frame_follows_the_replaced_art_of_the_documents_placed_documents() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let uid = app.session.active().unwrap().uid;
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.key.as_ref().map(|k| k.stand_ins), Some(0), "no placed document");
    let shown = app.canvas.key.clone();

    let marked = 0x5eed_u64;
    app.canvas.stand_in_keys.insert(uid, (vectorcraft_doc::placed_document::stand_ins_revision(), marked));
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.key.as_ref().map(|k| k.stand_ins), Some(marked), "the canvas takes the document's value");
    assert!(app.canvas.key != shown, "another frame");

    // A document that shows a placed file, and a read that finds what the file links to.
    app.canvas.stand_in_keys.clear();
    let dir = std::env::temp_dir().join(format!("vectorcraft-stand-in-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&app.session.active().unwrap().doc)).unwrap();
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [60, 50]})).unwrap();
    let mut placed = None;
    app.session.active().unwrap().doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::PlacedDocument(p) = &n.kind {
            placed = Some((**p).clone());
        }
    });
    let mut placed = placed.expect("a placed document");
    placed.key = "stand-in-key".into();
    let bytes = std::sync::Arc::new(vec![1_u8]);
    let read = |found: bool| {
        let mut blob = vectorcraft_doc::ImageBlob::new("image/png", vec![1]);
        blob.proxy = (!found).then(|| blob.bytes.clone());
        let mut d = vectorcraft_doc::Document::new(10.0, 10.0);
        d.images.insert("linked".into(), blob);
        let art = vectorcraft_doc::Node::group(vectorcraft_doc::NodeId(0), vec![]);
        vectorcraft_doc::placed_document::prime(&placed, bytes.clone(), (d, art, craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)));
    };
    let mut keys = || {
        let values = app.session.documents().iter().map(|st| super::raster::followed_keys(&mut app.canvas, &app.session, st)[2]);
        values.collect::<Vec<_>>()
    };
    read(false);
    let before = keys();
    read(true);
    let after = keys();
    assert_eq!((before.len(), before[0], after[0]), (2, 0, 0), "no placed document");
    assert!(after[1] > before[1], "the linked file was found: {before:?}, then {after:?}");
    std::fs::remove_dir_all(&dir).ok();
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

/// Appearance of Black › On Screen (#394): Display All Blacks as Rich Black (the default) shows
/// pure CMYK black as RGB black; Display All Blacks Accurately shows it through the CMYK profile,
/// a dark grey. A rich black shows the same either way.
#[test]
fn appearance_of_black_on_screen_shows_pure_black_as_rgb_black() {
    // Other tests draw previews with `blackOnScreen`.
    if !crate::testing::in_own_process("canvas::tests::appearance_of_black_on_screen_shows_pure_black_as_rgb_black") {
        return;
    }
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
    assert_eq!(middle(&mut app).expect("the first frame renders the art"), [0, 0, 0, 255], "RGB black by default");
    app.run("prefs.set", json!({"key": "blackOnScreen", "value": "accurate"})).unwrap();
    let accurate = middle(&mut app).expect("the preference change re-renders");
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
    crate::dialogs::confirm::ask_replace_files(&mut app, doc, &["/tmp/a.svg".to_string()], &[], "", "file.export", json!({}));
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

/// The Contextual Task Bar offers Ungroup for a group used as a clipping path only while Ungroup Keeps Clipping Masks
/// is off.
#[test]
fn the_task_bar_offers_ungroup_for_a_group_mask_only_while_ungroup_takes_it_apart() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let [art, a, b] =
        [20, 30, 50].map(|x| app.session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone());
    let mask = app.session.execute("object.group", &json!({"ids": [a, b]})).unwrap()["id"].clone();
    app.session.execute("object.clippingMask.make", &json!({"ids": [art, mask]})).unwrap();
    app.session.execute("select.set", &json!({"ids": [mask]})).unwrap();
    assert!(task_bar_actions(&mut app).contains(&"Ungroup"));
    app.session.execute("prefs.set", &json!({"key": "ungroupKeepsClippingMasks", "value": true})).unwrap();
    let actions = task_bar_actions(&mut app);
    assert!(actions.contains(&"Duplicate") && !actions.contains(&"Ungroup"), "{actions:?}");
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
    let boxes = doc.node_boxes();
    for view in TraceView::ALL {
        group.extras_mut().trace = Some(Box::new(json!({"view":view.id()})));
        let mut visited = vec![];
        walk_drawn(&group, ViewHides::default(), &mut |n| visited.push(n.id));
        assert_eq!(visited.contains(&NodeId(2)), view.shows_source());
        let want = if view.shows_source() { craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0) } else { craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0) };
        assert_eq!(node_outline(&group, &boxes, ViewHides::default()).bounding_box(), want);
    }
    // Without a trace the image is an ordinary hidden member, which the canvas does not draw.
    group.extras_mut().trace = None;
    assert_eq!(node_outline(&group, &boxes, ViewHides::default()).bounding_box(), craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0));
    // A hidden path sent to the back of a trace is not its source image, in any view.
    let mut path = Node::path(NodeId(4), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default());
    path.visible = false;
    let art = Node::path(NodeId(3), craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0)), Appearance::default());
    let mut group = Node::group(NodeId(1), vec![Arc::new(path), Arc::new(art)]);
    for view in TraceView::ALL {
        group.extras_mut().trace = Some(Box::new(json!({"view":view.id()})));
        assert_eq!(node_outline(&group, &boxes, ViewHides::default()).bounding_box(), craft_geom::Rect::new(20.0, 30.0, 80.0, 90.0), "{view:?}");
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
    let boxes = doc.node_boxes();
    let contours = |n: &Node| node_outline(n, &boxes, ViewHides::default()).elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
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
            no_inks: false,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced: false,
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
            no_inks: false,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced: false,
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
            no_inks: false,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced: false,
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
            no_inks: false,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced: false,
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
        no_inks: false,
        contour_fallback: false,
        placement_refusal: false,
        contour_reduced: false,
    }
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
                no_inks: frame.no_inks,
                contour_fallback: frame.contour_fallback,
                placement_refusal: frame.placement_refusal,
                contour_reduced: frame.contour_reduced,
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

/// A frame of a drag that draws a draft of a contour gradient says so, so an edit does not put a part
/// with finer cells over it. The still frame after it holds no draft.
#[test]
fn a_frame_with_a_draft_of_a_contour_gradient_is_not_patched() {
    use vectorcraft_doc::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let (_, key) = pan_doc();
    let mut doc = vectorcraft_doc::Document::new(2000.0, 2000.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 2000.0, 2000.0));
    doc.insert(Some(layer), 0, Node::path(id, shape, vectorcraft_doc::Appearance::basic(paint, Paint::None, 0.0))).unwrap();
    let doc = std::sync::Arc::new(doc);
    let view_sized = |mut job: crate::render_worker::Job| {
        (job.w, job.h) = (2000, 2000);
        render_job(&mut vectorcraft_render::Renderer::new(), &mut None, &job).view_sized
    };
    assert!(view_sized(drag_job(&doc, &key, 1, (0.0, 0.0))), "a draft");
    assert!(!view_sized(pan_job(&doc, &key, (0.0, 0.0))), "the still frame");
}

/// A frame says that a contour gradient in it is drawn at a lower resolution, also one in a kept
/// effect raster, and is not kept for a pan to copy from, which could not say so.
#[test]
fn a_frame_with_a_reduced_contour_gradient_is_not_copied() {
    keeping_color_settings(a_frame_with_a_reduced_contour_gradient);
}

fn a_frame_with_a_reduced_contour_gradient() {
    use vectorcraft_doc::color::{Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let (_, key) = pan_doc();
    let mut doc = vectorcraft_doc::Document::new(256.0, 128.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    // The ramp reaches the middle of the shape, so every cell measures its distance.
    let contour = ContourGradient { distance: 60.0, ..Default::default() };
    let paint = GradientPaint { contour: Some(contour), ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
    let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(16.0, 16.0, 176.0, 112.0));
    let mut node = Node::path(id, shape, vectorcraft_doc::Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
    node.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2.0}), visible: true });
    doc.insert(Some(layer), 0, node).unwrap();
    let doc = std::sync::Arc::new(doc);
    let frames = || {
        let (mut r, mut kept) = (vectorcraft_render::Renderer::new(), None);
        [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)].map(|pan| {
            let frame = render_job(&mut r, &mut kept, &pan_job(&doc, &key, pan));
            (frame.contour_reduced, frame.reused)
        })
    };
    assert_eq!(vectorcraft_render::with_contour_work_limit(1 << 12, frames), [(true, false); 3], "sampling it takes too much work");
    let [first, .., last] = frames();
    assert_eq!((first, last), ((false, false), (false, true)), "the pans copy a gradient at the view's resolution");
}

/// The frames of a drag that are made from its layers say so too, when art that stays holds a contour
/// gradient drawn at a lower resolution.
#[test]
fn a_drag_over_a_reduced_contour_gradient_says_so() {
    keeping_fonts_and_color_settings(a_drag_over_a_reduced_contour_gradient);
}

fn a_drag_over_a_reduced_contour_gradient() {
    use vectorcraft_doc::color::{Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let (_, key) = pan_doc();
    let (mut doc, [red, _, green]) = drag_doc();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let contour = ContourGradient { distance: 40.0, ..Default::default() };
    let paint = GradientPaint { contour: Some(contour), ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
    let node = doc.node_mut(red).unwrap();
    node.appearance = vectorcraft_doc::Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0).into();
    node.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2.0}), visible: true });
    let drag = || {
        let (mut r, mut kept) = (vectorcraft_render::Renderer::new(), None);
        render_job(&mut r, &mut kept, &pan_job(&std::sync::Arc::new(doc.clone()), &key, (0.0, 0.0)));
        [(1, (0.0, 2.0)), (2, (0.0, 4.0))].map(|(step, by)| {
            let job = drag_job(&moved_in(&doc, &[green], by), &key, key.revision + step, (0.0, 0.0));
            let frame = render_job(&mut r, &mut kept, &job);
            (frame.reused, frame.contour_reduced)
        })
    };
    // The still frame before the drag is not kept, so the first frame of the drag has none to find what moved.
    assert_eq!(vectorcraft_render::with_contour_work_limit(1 << 11, drag), [(false, true), (true, true)], "sampling it takes too much work");
    assert_eq!(drag(), [(true, false); 2], "a gradient at the view's resolution");
}

/// What the status says of a frame with a contour gradient drawn at a lower resolution.
const REDUCED: &str = "A contour gradient is drawn at a lower resolution, and thin parts of it may be missing.";
/// What the status says of a frame with a contour gradient drawn with its first stop.
const FALLBACK: &str = "A contour gradient could not be rasterized. The canvas displays its first color stop.";
/// What the status says of a frame with one of each.
const BOTH: &str = "A contour gradient could not be rasterized, and the canvas displays its first color stop. \
                    Another is drawn at a lower resolution, and thin parts of it may be missing.";

/// The status says once that a contour gradient is drawn at a lower resolution, and `ui.inspect`
/// says so for as long as the canvas shows it. A drag's frames, with drafts in it, leave that as it is.
#[test]
fn the_canvas_reports_a_contour_gradient_drawn_at_a_lower_resolution() {
    keeping_color_settings(the_canvas_reports_a_reduced_contour_gradient);
}

fn the_canvas_reports_a_reduced_contour_gradient() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true;
    let (worker, jobs, _done) = crate::render_worker::Worker::test_channel();
    app.canvas.worker = Some(worker);
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    ctx.run_ui(raw, |ui| show(&mut app, ui)).textures_delta.clear();
    let job = jobs.try_recv().expect("the first frame");
    let done = |interacting: bool, fallback: bool, reduced: bool| {
        let mut done = finished(&job);
        done.key.interacting = interacting;
        (done.contour_fallback, done.contour_reduced) = (fallback, reduced);
        done
    };
    // Whether the frame that shows says something new, and what `ui.inspect` tells after it.
    let mut shown = |done: crate::render_worker::Done| {
        app.ui.status.clear();
        let doc = done.key.doc;
        super::raster::show_worker_frame(&mut app, &ctx, done, doc);
        let told = crate::control::inspect(&app, &ctx);
        (app.ui.status.clone(), told["contourGradientReduced"].as_bool(), told["contourGradientFallback"].as_bool())
    };
    let quiet = |reduced: bool| (String::new(), Some(reduced), Some(false));
    assert_eq!(shown(done(false, false, false)), quiet(false), "a gradient at the view's resolution");
    assert_eq!(shown(done(false, false, true)), (REDUCED.into(), Some(true), Some(false)), "a reduced one");
    assert_eq!(shown(done(false, false, true)), quiet(true), "told once");
    assert_eq!(shown(done(true, false, false)), quiet(true), "a drag's frame");
    assert_eq!(shown(done(false, false, true)), quiet(true), "the still frame after the drag");
    assert_eq!(shown(done(false, false, false)), quiet(false), "a still frame without one");
    assert_eq!(shown(done(true, false, false)), quiet(false), "a drag's frame after it");
    assert_eq!(shown(done(false, false, true)).0, REDUCED, "told again");
    assert_eq!(shown(done(false, true, true)), (FALLBACK.into(), Some(true), Some(true)), "only the fallback is new");
    assert_eq!(shown(done(false, false, false)), quiet(false), "a frame without either");
    assert_eq!(shown(done(false, true, true)), (BOTH.into(), Some(true), Some(true)), "both are new");
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let told = crate::control::inspect(&app, &ctx);
    let flags = [told["contourGradientReduced"].as_bool(), told["contourGradientFallback"].as_bool()];
    assert_eq!(flags, [Some(false), Some(false)], "a document without a frame yet");
}

#[test]
fn the_canvas_reports_nested_placement_refusal_once_until_it_clears() {
    keeping_color_settings(|| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        app.canvas.worker_started = true;
        let (worker, jobs, _done) = crate::render_worker::Worker::test_channel();
        app.canvas.worker = Some(worker);
        let ctx = crate::testing::ui_context();
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        ctx.run_ui(raw, |ui| show(&mut app, ui)).textures_delta.clear();
        let job = jobs.try_recv().expect("the first frame");
        let mut shown = |refused| {
            let mut done = finished(&job);
            done.placement_refusal = refused;
            done.view_sized = refused;
            app.ui.status.clear();
            let doc = done.key.doc;
            super::raster::show_worker_frame(&mut app, &ctx, done, doc);
            (app.ui.status.clone(), app.canvas.placement_refusal)
        };
        let warning = "The canvas reached its drawing limit for nested placed documents. Some show previews or are missing.".to_owned();
        assert_eq!(shown(false), (String::new(), false));
        assert_eq!(shown(true), (warning.clone(), true));
        assert_eq!(shown(true), (String::new(), true), "no repeated status on redraw");
        assert_eq!(shown(false), (String::new(), false));
        assert_eq!(shown(true), (warning, true), "a new refusal after a complete frame is reported");
    });
}

/// The worker's first view can have several losses while the canvas also
/// finishes the document's first-view plug-in deferrals. They must all reach
/// the next pass's status bar, not replace one another within picture().
#[test]
fn the_first_worker_picture_reports_placement_and_deferred_effect_notices_together() {
    keeping_color_settings(|| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        app.canvas.worker_started = true;
        let (worker, jobs, completed) = crate::render_worker::Worker::test_channel();
        app.canvas.worker = Some(worker);
        let ctx = crate::testing::ui_context();
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        ctx.run_ui(raw.clone(), |ui| show(&mut app, ui)).textures_delta.clear();
        let job = jobs.try_recv().expect("the first view");
        assert!(job.effects.opening());
        // A real missing effect produces a deferred stage in this document's
        // first-view budget. The worker-frame landing calls first_view_done.
        job.effects.view(|| {
            let result = vectorcraft_plugins::effect::apply(
                "test.canvas.notice.missing-effect",
                &json!({}),
                &craft_geom::PathData::default(),
                craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0),
                craft_geom::FillRule::NonZero,
                vectorcraft_plugins::effect::Paints::default(),
                None,
            );
            assert!(result.is_none());
        });
        assert_eq!(job.effects.list().len(), 1);
        let mut done = finished(&job);
        done.placement_refusal = true;
        done.view_sized = true;
        done.contour_fallback = true;
        done.no_inks = true;
        completed.send(done).unwrap();

        app.ui.status.clear();
        ctx.run_ui(raw, |ui| show(&mut app, ui)).textures_delta.clear();
        let parts = app.status_parts();
        assert!(app.canvas.placement_refusal, "the refused frame is shown");
        assert!(!job.effects.opening(), "the worker's first view is finished");
        let deferred = crate::i18n::msg_n(
            1,
            "Opened with {n} plug-in effect deferred. Effect › Refresh Deferred Effects runs it.",
            "Opened with {n} plug-in effects deferred. Effect › Refresh Deferred Effects runs them.",
            &[],
        );
        assert!(parts.iter().any(|part| part.contains("drawing limit for nested placed documents")), "{parts:?}");
        assert!(parts.contains(&deferred), "{parts:?}");
        assert!(parts.iter().any(|part| part.contains("contour gradient")), "{parts:?}");
        assert!(parts.iter().any(|part| part.contains("memory for the inks")), "{parts:?}");
        assert!(job.effects.take_report().is_none(), "the deferred report was delivered once");
    });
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
            no_inks: f.no_inks,
            contour_fallback: f.contour_fallback,
            placement_refusal: f.placement_refusal,
            contour_reduced: f.contour_reduced,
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

/// When a document closes, its job that waits and its finished frames are dropped, and those of an open one are kept.
#[test]
fn a_closed_documents_job_and_frames_are_dropped() {
    let ctx = crate::testing::ui_context();
    let (mut app, _) = isolation_canvas(&ctx);
    let closed = app.canvas.key.clone().unwrap();
    let closed_doc = app.session.active().unwrap().doc.clone();
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    shapes(&mut app, &ctx);
    let key = app.canvas.key.clone().unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let open = key.doc as u64;
    assert_ne!(key.doc, closed.doc);
    let (mut worker, jobs, done) = crate::render_worker::Worker::test_channel();

    assert!(worker.submit(pan_job(&closed_doc, &closed, (0.0, 0.0))));
    worker.release_closed(&[open]);
    assert!(worker.pending.is_none() && jobs.try_recv().is_err(), "the closed document's job is gone");

    assert!(worker.submit(pan_job(&doc, &key, (0.0, 0.0))));
    worker.release_closed(&[open]);
    assert!(worker.pending.is_some());
    assert!(matches!(jobs.next(), Ok(crate::render_worker::Work::Release)), "the release goes before the job");
    let job = jobs.try_recv().expect("the open document's job stays");
    done.send(finished(&job)).unwrap();
    worker.forget_closed(&[open]);
    assert!(worker.poll().is_some(), "the open document's frame stays");

    let closed_job = pan_job(&closed_doc, &closed, (0.0, 0.0));
    for release in [false, true] {
        let mut clean = || {
            if release {
                worker.release_closed(&[open]);
            } else {
                worker.forget_closed(&[open]);
            }
            worker.poll().map(|frame| frame.key)
        };
        for order in [[&job, &closed_job], [&closed_job, &job]] {
            for finished_job in order {
                done.send(finished(finished_job)).unwrap();
            }
            assert_eq!(clean(), Some(job.key.clone()), "the open document's arriving frame stays");
        }
    }

    done.send(finished(&job)).unwrap();
    worker.look();
    done.send(finished(&closed_job)).unwrap();
    worker.forget_closed(&[open]);
    assert_eq!(worker.poll().map(|frame| frame.key), Some(job.key), "the open document's ready frame stays");

    // A frame that was rendering when its document closed.
    done.send(finished(&pan_job(&closed_doc, &closed, (0.0, 0.0)))).unwrap();
    done.fail(closed.clone()).unwrap();
    worker.forget_closed(&[open]);
    assert!(worker.poll().is_none() && !worker.failed_in(closed.doc));
}

/// The worker thread keeps its last frame, with that frame's document, until a document closes.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_worker_thread_lets_go_of_a_closed_document() {
    let (doc, key) = pan_doc();
    let doc = std::sync::Arc::new((*doc).clone());
    let snapshot = std::sync::Arc::downgrade(&doc);
    let (held, holds) = std::sync::mpsc::channel();
    let watched = snapshot.clone();
    let mut worker = crate::render_worker::Worker::spawn_with_render(
        crate::testing::ui_context(),
        || 0,
        move |renderer, kept, job| {
            held.send((kept.is_some(), watched.strong_count())).unwrap();
            crate::render_worker::render(renderer, kept, job)
        },
    )
    .unwrap();
    assert!(worker.submit(pan_job(&doc, &key, (0.0, 0.0))));
    drop(worker.wait_for_completion().expect("the frame"));
    assert!(!holds.recv().unwrap().0);
    drop(doc);
    assert!(snapshot.strong_count() > 0, "the kept frame holds the document");

    worker.release_closed(&[]);
    let (other, other_key) = pan_doc();
    assert!(worker.submit(pan_job(&other, &other_key, (0.0, 0.0))));
    assert_eq!(holds.recv().unwrap(), (false, 0), "nothing of the closed document is left");
    drop(worker.wait_for_completion().expect("the second frame"));
    assert!(worker.forget_closed(&[other_key.doc as u64]), "the thread released its caches");
    assert!(!worker.forget_closed(&[other_key.doc as u64]), "the release was already reported");
}

/// A release wakes the worker when no render waits and frees the document held by its last frame.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_release_wakes_an_idle_worker() {
    let (doc, key) = pan_doc();
    let doc = std::sync::Arc::new((*doc).clone());
    let snapshot = std::sync::Arc::downgrade(&doc);
    let ctx = egui::Context::default();
    let (repaint, repaints) = std::sync::mpsc::channel();
    ctx.set_request_repaint_callback(move |_| {
        let _ = repaint.send(());
    });
    let mut worker = crate::render_worker::Worker::spawn_with_render(ctx.clone(), || 0, crate::render_worker::render).unwrap();
    assert!(worker.submit(pan_job(&doc, &key, (0.0, 0.0))));
    drop(worker.wait_for_completion().expect("the frame"));
    repaints.recv().unwrap();
    drop(doc);
    assert!(snapshot.upgrade().is_some(), "the last frame holds the document");

    for _ in 0..10 {
        if !ctx.has_requested_repaint() {
            break;
        }
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint(), "the render's repaint request has been serviced");
    let (repaint, repaints) = std::sync::mpsc::channel();
    ctx.set_request_repaint_callback(move |_| {
        let _ = repaint.send(());
    });
    worker.release_closed(&[]);
    repaints.recv().unwrap();
    assert!(snapshot.upgrade().is_none(), "the release freed the document");
}

/// A stopped worker drops a buffered frame of a closed document and clears its pending job.
#[test]
fn a_release_drops_a_closed_documents_frame_after_the_worker_stops() {
    let (doc, key) = pan_doc();
    let doc = std::sync::Arc::new((*doc).clone());
    let snapshot = std::sync::Arc::downgrade(&doc);
    let (mut worker, jobs, done) = crate::render_worker::Worker::test_channel();
    assert!(worker.submit(pan_job(&doc, &key, (0.0, 0.0))));
    done.send(finished(&jobs.try_recv().unwrap())).unwrap();
    let next_job = pan_job(&doc, &CacheKey { revision: key.revision + 1, ..key }, (0.0, 0.0));
    let next = next_job.key.clone();
    assert!(worker.submit(next_job));
    drop(doc);
    drop(jobs);
    drop(done);
    assert_eq!(worker.pending.as_ref(), Some(&next));
    assert!(snapshot.upgrade().is_some(), "the buffered frame holds the document");

    worker.release_closed(&[]);
    assert!(worker.disconnected() && worker.pending.is_none());
    assert!(snapshot.upgrade().is_none() && worker.poll().is_none());
}

/// Closing a document frees it in both render threads, which keep their last frame of it until then.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_close_frees_the_document_in_both_render_threads() {
    let ctx = crate::testing::ui_context();
    let (mut app, _) = isolation_canvas(&ctx);
    shapes(&mut app, &ctx);
    let key = app.canvas.key.clone().expect("the first document is shown");
    let doc = app.session.active().unwrap().doc.clone();
    let spawn = || {
        // Each thread has a copy of its own, which nothing else holds.
        let doc = std::sync::Arc::new((*doc).clone());
        let (held, holds) = std::sync::mpsc::channel();
        let watched = std::sync::Arc::downgrade(&doc);
        let mut worker = crate::render_worker::Worker::spawn_with_render(
            ctx.clone(),
            || 0,
            move |renderer, kept, job| {
                held.send((kept.is_some(), watched.strong_count())).unwrap();
                crate::render_worker::render(renderer, kept, job)
            },
        )
        .unwrap();
        assert!(worker.submit(pan_job(&doc, &key, (0.0, 0.0))));
        drop(worker.wait_for_completion().expect("a frame of the first document"));
        assert!(!holds.recv().unwrap().0);
        (worker, holds)
    };
    let (worker, holds) = spawn();
    let (fill_worker, fill_holds) = spawn();
    app.canvas.worker = Some(worker);
    app.canvas.fill_worker = Some(fill_worker);
    drop(doc);

    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    app.tick(&ctx);
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    app.tick(&ctx);
    let open = app.session.active().unwrap();
    let (other, other_key) = (open.doc.clone(), CacheKey { doc: open.uid as usize, ..key });
    for (worker, holds) in [(&mut app.canvas.worker, holds), (&mut app.canvas.fill_worker, fill_holds)] {
        let worker = worker.as_mut().unwrap();
        assert!(worker.submit(pan_job(&other, &other_key, (0.0, 0.0))));
        assert_eq!(holds.recv().unwrap(), (false, 0), "nothing of the closed document is left");
        drop(worker.wait_for_completion().expect("a frame of the open document"));
    }
}

/// Closing a document drops the canvas's frame of it, and closing another one leaves the frame shown.
#[test]
fn a_close_drops_the_frame_of_the_closed_document_only() {
    let ctx = crate::testing::ui_context();
    let (mut app, group) = isolation_canvas(&ctx);
    let first = app.session.active().unwrap().uid;
    app.run("object.isolate", json!({"id": group})).unwrap();
    shapes(&mut app, &ctx);
    let shown = app.canvas.key.clone().expect("the isolated document is shown");
    assert_eq!(shown.doc, first as usize);
    assert!(app.canvas.isolation_frame.is_some());

    let (w, h, view) = fill_view(&shown);
    let tex = ctx.load_texture("fill", egui::ColorImage::filled([w as usize, h as usize], Color32::WHITE), egui::TextureOptions::LINEAR);
    let fill_id = tex.id();
    app.canvas.fill = Some(super::fill::Fill { key: shown.clone(), view, size: (w, h), tex });
    app.canvas.still = Some((shown.clone(), 0.0));

    app.tick(&ctx);
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.tick(&ctx);
    assert!(app.session.set_active(0));
    app.session.execute("file.close", &json!({"index": 1})).unwrap();
    app.tick(&ctx);
    assert_eq!(app.canvas.key.as_ref(), Some(&shown), "the other document's close leaves the frame shown");
    assert!(app.canvas.texture.is_some() && app.canvas.isolation_frame.is_some());
    assert_eq!(app.canvas.fill.as_ref().map(|fill| fill.tex.id()), Some(fill_id));
    assert_eq!(app.canvas.still.as_ref().map(|(key, _)| key), Some(&shown));

    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    app.tick(&ctx);
    let canvas = &app.canvas;
    assert!(canvas.key.is_none() && canvas.shown.is_none() && canvas.texture.is_none() && canvas.isolation_frame.is_none());
    assert!(canvas.fill.is_none() && canvas.still.is_none());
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
    // test-lint: allow short-limit the frame is in the channel before the wait starts, so the wait takes it at once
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

/// General › Show Clipped Art in Isolation Mode is off by default. Turning it on draws the isolated
/// canvas again, and an edit then draws the whole frame, since the clipped art shows past the bounds
/// of its clip group. Outside isolation mode the preference does not change the frame.
#[test]
fn showing_clipped_art_redraws_the_isolated_canvas() {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let art = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 400, "height": 300})).unwrap()["id"].clone();
    let mask = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    let group = app.run("object.clippingMask.make", json!({"ids": [art, mask]})).unwrap()["id"].clone();
    let shows = |app: &VectorcraftApp| app.canvas.shown.as_ref().map(|(_, opts)| opts.clipped_art_in_isolation);
    let set = |app: &mut VectorcraftApp, on: bool| app.run("prefs.set", json!({"key": "showClippedArtInIsolation", "value": on})).unwrap();
    shapes(&mut app, &ctx); // the first frame fits the view to the artboard
    shapes(&mut app, &ctx);
    let before = app.canvas.key.clone();
    set(&mut app, true);
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.key, before, "nothing is isolated");
    set(&mut app, false);

    app.run("object.isolate", json!({"id": group})).unwrap();
    shapes(&mut app, &ctx);
    assert_eq!(shows(&app), Some(false), "off");
    set(&mut app, true);
    shapes(&mut app, &ctx);
    assert_eq!(shows(&app), Some(true), "on");
    assert!(app.canvas.shown.as_ref().is_some_and(|(_, opts)| opts.clipped_art_outlines));

    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [art]})).unwrap();
    let shown = app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    let (_, mut delta) = frame_output(&mut app, &ctx);
    let in_part = delta.set.iter().any(|(id, d)| Some(*id) == shown && d.iter().any(|d| d.pos.is_some()));
    delta.clear();
    assert!(!in_part, "the whole frame is drawn, not the part inside the mask");
    assert_eq!(app.canvas.key.as_ref().map(|k| k.revision), app.session.active().map(|st| st.revision), "the edit is drawn");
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

/// Leaving isolation mode shows the frame from before it again, and the status says which contour
/// gradients in that frame are drawn at a lower resolution or with their first stop when the dimmed
/// frame had none.
#[test]
fn leaving_isolation_reports_the_contours_of_the_frame_from_before_it() {
    keeping_color_settings(leaving_isolation_reports_contours);
}

fn leaving_isolation_reports_contours() {
    let ctx = crate::testing::ui_context();
    // Whether each frame has a gradient drawn with its first stop, and one at a lower resolution.
    let left = |before: (bool, bool), dimmed: (bool, bool)| {
        let WorkerCanvas { mut app, group: g, jobs, done, .. } = isolation_worker_canvas(&ctx, false);
        let tex = |app: &VectorcraftApp| app.canvas.texture.as_ref().map(egui::TextureHandle::id);
        let kept = tex(&app);
        (app.canvas.contour_fallback, app.canvas.contour_reduced) = before;
        app.run("object.isolate", json!({"id": g})).unwrap();
        finish_worker_frames(&mut app, &ctx, &jobs, &done);
        assert_ne!(tex(&app), kept, "the dimmed frame is shown");
        (app.canvas.contour_fallback, app.canvas.contour_reduced) = dimmed;
        app.run("object.exitIsolation", json!({})).unwrap();
        app.ui.status.clear();
        shapes(&mut app, &ctx);
        assert_eq!(tex(&app), kept, "the frame from before isolation mode is shown again");
        (app.ui.status.clone(), (app.canvas.contour_fallback, app.canvas.contour_reduced))
    };
    let (none, reduced, fallback, both) = ((false, false), (false, true), (true, false), (true, true));
    assert_eq!(left(reduced, none), (REDUCED.into(), reduced), "a reduced one");
    assert_eq!(left(fallback, none), (FALLBACK.into(), fallback), "one with its first stop");
    assert_eq!(left(both, none), (BOTH.into(), both), "both");
    assert_eq!(left(both, reduced), (FALLBACK.into(), both), "only the fallback is new");
    assert_eq!(left(reduced, reduced), (String::new(), reduced), "the dimmed frame had it too");
    assert_eq!(left(none, reduced), (String::new(), none), "only the dimmed frame had one");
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
    ask_replace_files(&mut app, doc, &["/tmp/a.svg".to_string()], &[], "", "file.export", json!({}));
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
        no_inks: f.no_inks,
        contour_fallback: f.contour_fallback,
        placement_refusal: f.placement_refusal,
        contour_reduced: f.contour_reduced,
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

/// A 400 × 300 document with a CMYK image of inks `ink`, 80 × 80 points at 80, 80.
fn cmyk_image_doc(ink: [u8; 4]) -> vectorcraft_doc::Document {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind, cmyk::Inks};
    let mut d = vectorcraft_doc::Document::new(400.0, 300.0);
    d.images.insert("inks".into(), ImageBlob::cmyk_tiff(&Inks::new(4, 4, ink.repeat(16)).unwrap()).unwrap());
    let xf = Affine::translate((80.0, 80.0)) * Affine::scale(20.0);
    let im = ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    d
}

/// A frame that leaves out a CMYK image, for want of memory for its inks, says so once and is drawn
/// again every [`INKS_RETRY_SECS`] until the image shows, though the document doesn't change.
#[test]
fn a_frame_without_the_memory_for_an_images_inks_is_drawn_again() {
    use vectorcraft_doc::cmyk::with_image_room;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(cmyk_image_doc([0, 191, 13, 57]), None);
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp, t: f64| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(t), ..Default::default() };
        ctx.run_ui(raw, |ui| show(app, ui)).textures_delta.clear();
    };
    app.status("");
    with_image_room(1, || {
        frame(&mut app, 1.0);
        assert_eq!(app.ui.status, "There isn't enough memory for the inks of a CMYK image, so it isn't shown.");
        app.status("");
        frame(&mut app, 1.0);
        let shown = app.canvas.no_inks.expect("the frame lacks the image");
        frame(&mut app, shown + INKS_RETRY_SECS / 2.0);
        assert_eq!(app.canvas.no_inks, Some(shown), "not drawn again yet");
        frame(&mut app, shown + INKS_RETRY_SECS + 0.1);
        assert!(app.canvas.no_inks.is_some_and(|at| at > shown), "drawn again, still without the image");
    });
    assert_eq!(app.ui.status, "", "said once");
    frame(&mut app, 1.0 + 3.0 * INKS_RETRY_SECS);
    assert_eq!(app.canvas.no_inks, None, "the image is drawn");
}

/// A frame that made a placed document's bitmap itself asks for another, which shows that bitmap or
/// tries again for the image it lacks. A frame that made none doesn't.
#[test]
fn a_frame_that_made_a_placed_documents_bitmap_asks_for_another() {
    let ctx = crate::testing::ui_context();
    for _ in 0..5 {
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        if !ctx.has_requested_repaint() {
            break;
        }
    }
    assert!(!ctx.has_requested_repaint(), "the context settled");
    raster::show_bitmaps_made(&ctx, 7, 7);
    assert!(!ctx.has_requested_repaint(), "no bitmap was made");
    raster::show_bitmaps_made(&ctx, 7, 8);
    assert!(ctx.has_requested_repaint(), "a bitmap was made");
}

/// A picture of the document that isn't the canvas's gets a new revision, so it is made again, while
/// it is shown without a CMYK image for want of memory for its inks. This holds for one made at once
/// and for one a job makes.
#[test]
fn a_thumbnail_without_the_memory_for_an_images_inks_is_made_again() {
    use craft::ui::primitives::textures::{LoadedPicture, Revision, ThumbRender, ThumbRequest, ThumbSource};
    use vectorcraft_doc::cmyk::with_image_room;
    struct Pictures(std::sync::Arc<vectorcraft_doc::Document>);
    impl Pictures {
        fn draw(doc: &vectorcraft_doc::Document) -> egui::ColorImage {
            let view = craft_geom::Rect::new(0.0, 0.0, 400.0, 300.0);
            color_image_owned(vectorcraft_render::Renderer::new().render_region_with_words(doc, view, 0.25, &Default::default()))
        }
    }
    impl ThumbSource<bool> for Pictures {
        fn revision(&self, _: &bool, _: &ThumbRequest) -> Revision {
            Revision::new(7)
        }
        fn render(&self, later: &bool, _: &ThumbRequest) -> ThumbRender {
            let doc = self.0.clone();
            if *later {
                ThumbRender::Later(Box::new(move |_| Ok(LoadedPicture::Image(Self::draw(&doc)))))
            } else {
                ThumbRender::Ready(Self::draw(&doc))
            }
        }
    }
    let ctx = crate::testing::ui_context();
    let request = ThumbRequest::for_cell(100.0, 1.0);
    for (later, ink) in [(false, [0, 199, 23, 71]), (true, [0, 201, 29, 73])] {
        let source = Pictures(std::sync::Arc::new(cmyk_image_doc(ink)));
        let retried = crate::ink_retry::InkRetry::new(&ctx, "ink-retry-test", &source);
        let make = || {
            if let ThumbRender::Later(job) = retried.render(&later, &request) {
                assert!(job(&craft::host::queue::Cancel::new()).is_ok());
            }
        };
        let at = |now: f64| retried.revision_at(&later, &request, now);
        assert_eq!(at(0.0), Revision::new(7));
        with_image_room(1, make);
        assert_eq!(at(1.0), Revision::new(7), "shown without the image, later: {later}");
        let again = at(100.0);
        assert_ne!(again, Revision::new(7), "made again, later: {later}");
        make();
        assert_eq!(at(1000.0), again, "the picture with the image stays, later: {later}");
    }
}

/// The worker keeps no frame that leaves out a CMYK image for want of memory for its inks, and copies
/// no pixels when a pan exposes one; the canvas asks for the frame again after [`INKS_RETRY_SECS`].
#[test]
fn a_worker_frame_without_the_memory_for_an_images_inks_is_drawn_again() {
    keeping_color_settings(a_worker_frame_without_an_images_inks);
}

fn a_worker_frame_without_an_images_inks() {
    use vectorcraft_doc::cmyk::with_image_room;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.add_document(cmyk_image_doc([0, 193, 17, 61]), None);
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
    frame(&mut app, 1.0);
    let job = jobs.try_recv().expect("the canvas asks for a frame");
    let done = with_image_room(1, || crate::render_worker::render(&mut r, &mut kept, job));
    assert!(done.no_inks && !done.reused && kept.is_none(), "not kept for a pan to copy from");
    done_tx.send(done).unwrap();
    frame(&mut app, 1.0);
    assert!(app.canvas.no_inks.is_some() && jobs.try_recv().is_err(), "shown, not asked for again yet");
    frame(&mut app, 1.0 + INKS_RETRY_SECS + 0.1);
    let job = jobs.try_recv().expect("the canvas asks for the frame again");
    let done = crate::render_worker::render(&mut r, &mut kept, job);
    assert!(!done.no_inks && kept.is_some(), "the image is drawn");

    // A pan left by 40 pixels exposes part of an image that was out of view.
    let (_, key) = pan_doc();
    let doc = std::sync::Arc::new(cmyk_image_doc([0, 197, 19, 67]));
    let at = |x: f64| pan_job(&doc, &key, (x, -40.0));
    let mut r = vectorcraft_render::Renderer::new();
    let mut kept = None;
    with_image_room(1, || {
        assert!(!render_job(&mut r, &mut kept, &at(180.0)).no_inks, "the image is out of view");
        assert!(kept.is_some());
        let panned = render_job(&mut r, &mut kept, &at(140.0));
        assert!(panned.no_inks && !panned.reused && kept.is_none());
    });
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

/// The worker thread draws on after a render that panics, with a new renderer and no kept frame. It
/// takes the same frame once more, and not a third time until it has finished another one.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_worker_draws_on_after_a_render_that_panics() {
    let (doc, key) = pan_doc();
    let (held, holds) = std::sync::mpsc::channel();
    let mut worker = crate::render_worker::Worker::spawn_with_render(
        crate::testing::ui_context(),
        || 0,
        move |renderer, kept, job| {
            held.send(kept.is_some()).unwrap();
            assert!(job.key.cx != 120.0, "a render that fails");
            crate::render_worker::render(renderer, kept, job)
        },
    )
    .unwrap();
    let (good, bad) = (|| pan_job(&doc, &key, (0.0, 0.0)), || pan_job(&doc, &key, (8.0, 0.0)));
    assert!(worker.submit(good()));
    assert!(worker.wait_for_completion().is_some());
    assert!(!holds.recv().unwrap());

    assert!(worker.submit(bad()));
    assert!(worker.wait_for_completion().is_none(), "the render failed");
    assert!(holds.recv().unwrap(), "the frame before was kept");
    assert!(worker.pending.is_none() && !worker.disconnected());
    assert!(worker.failed_in(key.doc) && !worker.gave_up(&bad().key) && !worker.take_gave_up(&bad().key), "it is tried again");

    assert!(worker.submit(bad()));
    assert!(worker.wait_for_completion().is_none(), "the render failed again");
    assert!(!holds.recv().unwrap(), "what the failed render left is dropped");
    assert!(worker.gave_up(&bad().key) && !worker.gave_up(&good().key));
    assert!(!worker.take_gave_up(&good().key), "another frame");
    assert!(worker.take_gave_up(&bad().key));
    assert!(!worker.take_gave_up(&bad().key), "told once");
    assert!(!worker.submit(bad()), "not taken a third time");

    assert!(worker.submit(good()));
    assert_eq!(worker.wait_for_completion().unwrap().key, good().key);
    assert!(!worker.gave_up(&bad().key), "another frame was finished since");
    assert!(worker.failed_in(key.doc) && !worker.failed_in(key.doc + 1), "the document's failure is kept");
}

/// A frame that leaves stacks for later does not end the count of its view's failed renders: the
/// render that makes those stacks may fail each time.
#[test]
fn a_frame_with_stacks_left_for_later_keeps_the_count_of_failed_renders() {
    let (doc, key) = pan_doc();
    let (mut worker, _jobs, done) = crate::render_worker::Worker::test_channel();
    for deferred in [true, false] {
        let job = pan_job(&doc, &key, (0.0, 0.0));
        done.fail(job.key.clone()).unwrap();
        done.send(crate::render_worker::Done { deferred, ..finished(&job) }).unwrap();
        done.fail(job.key.clone()).unwrap();
        assert!(worker.poll().is_some());
        assert_eq!(worker.gave_up(&job.key), deferred);
        // Another view finished: the next pass counts from none.
        done.send(finished(&pan_job(&doc, &key, (8.0, 0.0)))).unwrap();
        assert!(worker.poll().is_some() && !worker.gave_up(&job.key));
    }
}

/// A finished frame shows also when the worker sends a failure after it, before the canvas looks.
#[test]
fn a_failed_render_leaves_the_frame_finished_before_it() {
    let (doc, key) = pan_doc();
    let (mut worker, jobs, done) = crate::render_worker::Worker::test_channel();
    let (first, next) = (|| pan_job(&doc, &key, (0.0, 0.0)), || pan_job(&doc, &key, (8.0, 0.0)));
    done.send(finished(&first())).unwrap();
    assert!(worker.submit(next()));
    done.fail(jobs.try_recv().unwrap().key).unwrap();
    worker.look();
    assert!(worker.failed_in(key.doc));
    assert_eq!(worker.poll().unwrap().key, first().key);
    assert!(worker.poll().is_none(), "the frame is returned once");
    assert!(worker.pending.is_none(), "the failed frame can be asked for again");

    assert!(worker.submit(first()));
    done.send(finished(&jobs.try_recv().unwrap())).unwrap();
    assert!(worker.submit(next()));
    done.send(finished(&jobs.try_recv().unwrap())).unwrap();
    assert!(worker.submit(first()));
    assert_eq!(worker.poll().unwrap().key, next().key);
    assert!(worker.pending.as_ref() == Some(&first().key), "the first view was queued again");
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

    // 5. An artboard far outside the drawing area is left out as the art there is:
    app.session.execute("artboard.new", &json!({"x": -1_400_000.0, "y": 0.0, "width": 100.0, "height": 100.0})).unwrap();
    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let v4 = app.canvas_view().unwrap();
    assert!((v4.center - v3.center).hypot() < 1.0 / v3.zoom, "a far artboard moved the view from {:?} to {:?}", v3.center, v4.center);
    assert!((v4.zoom / v3.zoom - 1.0).abs() < 1e-6, "a far artboard changed the zoom from {} to {}", v3.zoom, v4.zoom);
}

/// Fit All that waits for the canvas's next pass fits the document in the part inside the rulers, as Fit All run at
/// once on the canvas laid out does.
#[test]
fn queued_fit_all_fits_inside_the_rulers() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    app.ui.view.rulers = true;
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let queued = app.canvas_view().unwrap();
    app.view_now(craft::ui::canvas::ViewCommands::FitOnScreen, None);
    let at_once = app.canvas_view().unwrap();
    assert!((queued.zoom / at_once.zoom - 1.0).abs() < 1e-6, "{} against {}", queued.zoom, at_once.zoom);
}

/// With every artboard far outside the drawing area and no art, Fit All shows the first artboard.
#[test]
fn fit_all_shows_the_first_artboard_when_the_drawing_area_is_empty() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600, "artboards": 2})).unwrap();
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }

    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let da = doc.drawing_area();
    let first = Rect::new(1_400_000.0, 0.0, 1_400_800.0, 600.0);
    let second = Rect::new(-1_400_000.0, 0.0, -1_399_200.0, 600.0);
    doc.artboards[0].rect = first;
    doc.artboards[1].rect = second;
    assert_eq!(doc.drawing_area(), da);
    assert!(doc.artboards.iter().all(|a| doc.falls_off_drawing_area(a.rect)));

    app.run("view.fitAll", json!({})).unwrap();
    app_step(&mut app, &ctx, vec![]);
    let visible = app.canvas_view().unwrap().visible();
    assert!(visible.contains(Point::new(first.x0, first.y0)));
    assert!(visible.contains(Point::new(first.x1, first.y1)));
    assert!(!visible.contains(second.center()));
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

#[test]
fn rotated_view_cross_guide_shows_only_while_dragging_and_latches_past_shift_release() {
    fn run(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<egui::Shape> {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1600.0, 850.0))), events, ..Default::default() };
        let mut out = crate::testing::app_frame(app, ctx, raw);
        out.textures_delta.clear();
        out.shapes.into_iter().map(|c| c.shape).collect()
    }

    fn collect_red_cross_lines(shapes: &[egui::Shape], red: Color32, out: &mut Vec<[Pos2; 2]>) {
        for s in shapes {
            match s {
                egui::Shape::LineSegment { points, stroke } if stroke.color == red => out.push(*points),
                egui::Shape::Vec(v) => collect_red_cross_lines(v, red, out),
                _ => {}
            }
        }
    }

    fn red_cross_lines(shapes: &[egui::Shape], red: Color32) -> Vec<[Pos2; 2]> {
        let mut out = Vec::new();
        collect_red_cross_lines(shapes, red, &mut out);
        out
    }

    fn theme_red(app: &mut VectorcraftApp, ctx: &egui::Context) -> Color32 {
        let mut color = Color32::TRANSPARENT;
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1600.0, 850.0))), ..Default::default() };
        let _ = crate::testing::part_frame(app, ctx, raw, |_, ui| {
            let env = Env::of(ui);
            let style = craft::ui::style::StyleCx::of_env(ui.ctx(), &env);
            color = style.color(style.tokens.color.data.red).egui();
        });
        color
    }

    struct TouchReset;
    impl Drop for TouchReset {
        fn drop(&mut self) {
            crate::touch::set_source(crate::touch::Source::Mouse);
            crate::touch::set_pen_seen(false);
        }
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert!(!app.session.prefs.rotated_view_cross_guide, "default off");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("rotateView");
    let ctx = crate::testing::ui_context();
    let none = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    run(&mut app, &ctx, vec![]);
    run(&mut app, &ctx, vec![]);
    let red = theme_red(&mut app, &ctx);

    let center = app.canvas_view().unwrap().rect.center();
    let start = center + vec2(0.0, -80.0);
    let mid = center + vec2(60.0, -40.0);
    let end = center + vec2(80.0, 0.0);
    let button = |pos, pressed, modifiers| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };

    // Off by default: dragging Rotate View shows no red cross.
    let off = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
    assert_eq!(red_cross_lines(&off, red).len(), 0);
    run(&mut app, &ctx, vec![button(start, false, none)]);

    // Turn preference on: selected Rotate View shows 2 red cross lines crossing at the view pivot.
    app.session.execute("prefs.set", &json!({"key": "rotatedViewCrossGuide", "value": true})).unwrap();
    let idle = run(&mut app, &ctx, vec![]);
    assert_eq!(red_cross_lines(&idle, red).len(), 0);
    let drag = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
    let lines = red_cross_lines(&drag, red);
    assert_eq!(lines.len(), 2);
    let horiz = lines.iter().find(|[a, b]| (a.y - b.y).abs() < 0.5).expect("horizontal cross line");
    let vert = lines.iter().find(|[a, b]| (a.x - b.x).abs() < 0.5).expect("vertical cross line");
    assert!((horiz[0].y - center.y).abs() < 0.5, "horizontal line crosses pivot y={}: {:?}", center.y, horiz);
    assert!((vert[0].x - center.x).abs() < 0.5, "vertical line crosses pivot x={}: {:?}", center.x, vert);
    let released = run(&mut app, &ctx, vec![button(start, false, none)]);
    assert_eq!(red_cross_lines(&released, red).len(), 0);

    // One-finger pan after a pen has been seen must not show the cross even with Rotate View selected.
    {
        let _guard = TouchReset;
        crate::touch::set_pen_seen(true);
        crate::touch::set_source(crate::touch::Source::Finger);
        let finger = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
        assert_eq!(red_cross_lines(&finger, red).len(), 0, "finger pan must not show cross");
        run(&mut app, &ctx, vec![button(start, false, none)]);
    }

    // Space+Shift from Selection: releasing Shift mid-drag keeps the cross visible until mouse release.
    app.select_tool("selection");
    run(&mut app, &ctx, vec![]);
    run(&mut app, &ctx, vec![key(egui::Key::Space, true, none)]);
    run(&mut app, &ctx, vec![egui::Event::ModifiersChanged(shift)]);
    let start_shift = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, shift)]);
    assert_eq!(red_cross_lines(&start_shift, red).len(), 2);
    let shift_released = run(&mut app, &ctx, vec![egui::Event::ModifiersChanged(none), egui::Event::PointerMoved(mid)]);
    assert_eq!(red_cross_lines(&shift_released, red).len(), 2, "cross stays latched after Shift release");
    let still_held = run(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    assert_eq!(red_cross_lines(&still_held, red).len(), 2);
    let done = run(&mut app, &ctx, vec![button(end, false, none)]);
    assert_eq!(red_cross_lines(&done, red).len(), 0, "cross hides on mouse release");
    run(&mut app, &ctx, vec![key(egui::Key::Space, false, none)]);

    // Releasing a Rotate View drag and pressing a Hand drag in the same frame clears the latch.
    app.select_tool("rotateView");
    run(&mut app, &ctx, vec![]);
    let start_rot = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
    assert_eq!(red_cross_lines(&start_rot, red).len(), 2);
    app.select_tool("hand");
    let same_frame_hand = run(&mut app, &ctx, vec![button(start, false, none), egui::Event::PointerMoved(mid), button(mid, true, none)]);
    assert_eq!(red_cross_lines(&same_frame_hand, red).len(), 0, "same-frame release and Hand press must hide cross");
    run(&mut app, &ctx, vec![button(mid, false, none)]);

    // Switching away from Rotate View mid-drag hides the cross immediately.
    app.select_tool("rotateView");
    run(&mut app, &ctx, vec![]);
    let mid_rot = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
    assert_eq!(red_cross_lines(&mid_rot, red).len(), 2);
    app.select_tool("selection");
    let after_switch = run(&mut app, &ctx, vec![egui::Event::PointerMoved(mid)]);
    assert_eq!(red_cross_lines(&after_switch, red).len(), 0, "switching tool mid-drag hides cross");
    run(&mut app, &ctx, vec![button(mid, false, none)]);

    // Eyedropper sampling with Rotate View selected must not show the cross.
    app.select_tool("rotateView");
    let fill = vectorcraft_engine::cmd::search_replace::ConditionField::FillColor;
    app.ui.search_replace_panel.conditions[0].set_field(fill);
    app.run("window.panel", json!({"panel": "advancedSearchReplace", "open": true})).unwrap();
    run(&mut app, &ctx, vec![]);
    let field = crate::color_fields::ColorField::SearchReplace { row: 1, replace: false };
    crate::color_fields::activate(&mut app, field);
    crate::color_fields::set_sampling(&mut app, field, true);
    run(&mut app, &ctx, vec![]);
    let rot_before_sample = app.canvas_view().unwrap().rotation;
    let sampling_drag = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
    assert!(crate::color_fields::sampling(&app), "eyedropper remains armed during drag");
    assert_eq!(app.canvas_view().unwrap().rotation, rot_before_sample, "eyedropper drag must not rotate view");
    assert_eq!(red_cross_lines(&sampling_drag, red).len(), 0, "eyedropper sampling must not show cross");
    run(&mut app, &ctx, vec![button(start, false, none)]);

    // Space+Shift drag with an eyedropper armed turns the view and shows the cross.
    crate::color_fields::set_sampling(&mut app, field, true);
    run(&mut app, &ctx, vec![]);
    assert!(crate::color_fields::sampling(&app), "eyedropper is armed before Space+Shift rotate");
    run(&mut app, &ctx, vec![key(egui::Key::Space, true, none)]);
    run(&mut app, &ctx, vec![egui::Event::ModifiersChanged(shift)]);
    let eyedropper_rotate = run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, shift)]);
    let eyedropper_rotate_move = run(&mut app, &ctx, vec![egui::Event::PointerMoved(mid)]);
    assert!(crate::color_fields::sampling(&app), "eyedropper remains armed during Space+Shift rotate");
    assert_ne!(app.canvas_view().unwrap().rotation, rot_before_sample, "Space+Shift drag rotates view despite eyedropper");
    assert_eq!(red_cross_lines(&eyedropper_rotate, red).len(), 2, "Space+Shift drag with eyedropper shows cross");
    assert_eq!(red_cross_lines(&eyedropper_rotate_move, red).len(), 2, "Space+Shift drag with eyedropper keeps cross");
    let eyedropper_rotate_done = run(&mut app, &ctx, vec![button(mid, false, shift)]);
    assert_eq!(red_cross_lines(&eyedropper_rotate_done, red).len(), 0, "cross hides on release");
    run(&mut app, &ctx, vec![egui::Event::ModifiersChanged(none), key(egui::Key::Space, false, none)]);
    crate::color_fields::set_sampling(&mut app, field, false);
    app.run("window.panel", json!({"panel": "advancedSearchReplace", "open": false})).unwrap();
    app.run("view.rotateReset", json!({})).unwrap();
    run(&mut app, &ctx, vec![]);

    // Color Theme Picker drag with Rotate View selected must not rotate the view or show the cross.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("ui.recolorDialog", json!({})).unwrap();
    for _ in 0..8 {
        run(&mut app, &ctx, vec![]);
    }
    assert!(crate::dialogs::recolor::edit_tab::set_theme_picker(&mut app, true), "recolor dialog opens");
    app.select_tool("rotateView");
    for _ in 0..3 {
        run(&mut app, &ctx, vec![]);
    }
    let rot_before_theme = app.canvas_view().unwrap().rotation;
    let theme_start = app.canvas_view().unwrap().rect.left_top() + vec2(20.0, 20.0);
    let theme_end = theme_start + vec2(60.0, 40.0);
    run(&mut app, &ctx, vec![egui::Event::PointerMoved(theme_start)]);
    let theme_drag = run(&mut app, &ctx, vec![button(theme_start, true, none)]);
    let theme_move = run(&mut app, &ctx, vec![egui::Event::PointerMoved(theme_end)]);
    assert!(in_gesture(&app, &ctx), "Color Theme Picker drag runs on the canvas (at={theme_start:?}, layer={:?})", ctx.layer_id_at(theme_start));
    assert_eq!(app.canvas_view().unwrap().rotation, rot_before_theme, "Color Theme Picker drag must not rotate view");
    assert_eq!(red_cross_lines(&theme_drag, red).len(), 0, "Color Theme Picker press must not show cross");
    assert_eq!(red_cross_lines(&theme_move, red).len(), 0, "Color Theme Picker drag must not show cross");
    run(&mut app, &ctx, vec![button(theme_end, false, none)]);
}
