use egui::{Pos2, Shape, pos2, vec2};
use vectorcraft_engine::Session;

use super::*;
use crate::menus::enabled;

/// An app with `n` new 400 × 300 pt documents, the last one current.
fn app_with(n: usize) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    for _ in 0..n {
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    }
    app
}

/// One headless frame of the canvas panel's body (the tabs and the canvas or panes) on a
/// 1200 × 800 window, then the floating document windows, which egui draws inside the window, run
/// as the hosts run a frame → the shapes it drew, `Shape::Vec`s and retained paint chunks flattened.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Shape> {
    let out = run_frame(app, ctx, events);
    crate::tests_labels::flat_painted_shapes(&out.shapes)
}

/// One headless frame of the canvas panel's body and the floating document windows on a 1200 ×
/// 800 window. The windows' access nodes, by name, are kept for [`window_of`].
fn run_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
    // The main window and the OS windows [`native_host`] ran last frame, as egui-winit lists them:
    // a window missing from the list is a closed one.
    let mut viewports = ctx.data_mut(|d| d.remove_temp::<egui::ViewportIdMap<egui::ViewportInfo>>(egui::Id::unique(OS_WINDOWS))).unwrap_or_default();
    viewports.insert(egui::ViewportId::ROOT, main_window(screen));
    let raw = egui::RawInput { screen_rect: Some(screen), max_texture_side: Some(8192), events, viewports, ..Default::default() };
    ctx.enable_accesskit();
    let out = crate::testing::part_frame(app, ctx, raw, |app, ui| {
        app.canvas_area(ui);
        show(app, ui);
    });
    let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
    let named: Vec<Named> = nodes
        .iter()
        .filter(|(_, n)| matches!(n.role(), egui::accesskit::Role::Group | egui::accesskit::Role::TabList))
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            Some((n.role(), n.label()?.to_owned(), egui::Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
        })
        .collect();
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(NAMED), std::sync::Arc::new(named)));
    out
}

/// A group or tab list of the last frame's accessibility tree: its role, name and bounds.
type Named = (egui::accesskit::Role, String, egui::Rect);

/// Where [`run_frame`] keeps the last frame's [`Named`] nodes.
const NAMED: &str = "doc-window-tests-named";

/// Where [`native_host`] keeps the OS windows it ran, for [`run_frame`]'s next frame.
const OS_WINDOWS: &str = "doc-window-tests-os-windows";

/// The main window, with the keyboard, its top-left corner at (0, 0) on the screen.
fn main_window(screen: egui::Rect) -> egui::ViewportInfo {
    egui::ViewportInfo {
        inner_rect: Some(screen),
        outer_rect: Some(screen),
        focused: Some(true),
        native_pixels_per_point: Some(1.0),
        ..Default::default()
    }
}

/// The last frame's [`Named`] nodes of `role` whose name `matches`.
fn named(ctx: &egui::Context, role: egui::accesskit::Role, matches: impl Fn(&str) -> bool) -> Option<egui::Rect> {
    let nodes: std::sync::Arc<Vec<Named>> = ctx.data(|d| d.get_temp(egui::Id::unique(NAMED))).unwrap_or_default();
    nodes.iter().find(|(r, name, _)| *r == role && matches(name)).map(|(_, _, rect)| *rect)
}

/// The main window's document tab strip, as the last frame drew it.
fn strip(ctx: &egui::Context) -> egui::Rect {
    named(ctx, egui::accesskit::Role::TabList, |name| name == "Documents").expect("the tab strip was drawn")
}

/// The tab strip at the top of the floating window drawn at `window` (it starts at the window's left edge, below its
/// title bar), as the last frame drew it.
fn window_strip(ctx: &egui::Context, window: egui::Rect) -> egui::Rect {
    let nodes: std::sync::Arc<Vec<Named>> = ctx.data(|d| d.get_temp(egui::Id::unique(NAMED))).unwrap_or_default();
    nodes
        .iter()
        .find(|(role, name, rect)| {
            *role == egui::accesskit::Role::TabList && name == "Window" && window.contains(rect.min) && (rect.left() - window.left()).abs() < 0.5
        })
        .map(|(_, _, rect)| *rect)
        .expect("the window's tab strip was drawn")
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// A press and release at `pos`, then a frame to settle.
fn click(app: &mut VectorcraftApp, ctx: &egui::Context, pos: Pos2) {
    frame(app, ctx, vec![egui::Event::PointerMoved(pos), button(pos, true)]);
    frame(app, ctx, vec![button(pos, false)]);
    frame(app, ctx, vec![]);
}

/// Where the last frame drew document `i`'s window body: the area of its view.
fn body_of(app: &VectorcraftApp, i: usize) -> egui::Rect {
    let uid = app.session.documents()[i].uid;
    let w = app.ui.floating.iter().find(|w| w.uid == uid).unwrap();
    view(app, find(app, (w.uid, w.view)).unwrap()).unwrap().rect
}

/// Where the current window's view drew its art in the last frame.
fn canvas_rect(app: &VectorcraftApp) -> egui::Rect {
    app.view().unwrap().rect
}

/// The whole of document `i`'s window, title bar included, as the last frame drew it: the bounds
/// of its access node, named by its title.
fn window_of(app: &VectorcraftApp, ctx: &egui::Context, i: usize) -> egui::Rect {
    let title = app.session.documents()[i].title();
    // The name is the title, a `*` while it has unsaved changes, then the zoom and color mode.
    let window = |name: &str| {
        name.strip_prefix(title.as_str()).map(|rest| rest.trim_start_matches('*')).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    };
    named(ctx, egui::accesskit::Role::Group, window).unwrap_or_else(|| panic!("document {i}'s window, {title}, was drawn"))
}

/// Where the last frame drew the tab of the window `window` at the top of its body (the title text
/// drawn last inside it, below the main strip).
fn window_tab_at(shapes: &[Shape], title: &str, window: egui::Rect) -> Pos2 {
    shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Text(t) if t.pos.y >= 35.0 && window.contains(t.pos) && t.galley.text().contains(title) => Some(t.pos + vec2(4.0, 4.0)),
            _ => None,
        })
        .next_back()
        .unwrap()
}

/// A drag with the primary button from `from` to `to`, then a frame to settle.
fn drag(app: &mut VectorcraftApp, ctx: &egui::Context, from: Pos2, to: Pos2) {
    frame(app, ctx, vec![egui::Event::PointerMoved(from)]);
    frame(app, ctx, vec![button(from, true)]);
    for k in 1..=4 {
        frame(app, ctx, vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0))]);
    }
    frame(app, ctx, vec![button(to, false)]);
    frame(app, ctx, vec![]);
}

/// Whether the last frame drew text holding `title` in the tab strip (the top 35 points).
fn tab_drawn(shapes: &[Shape], title: &str) -> bool {
    shapes.iter().any(|s| matches!(s, Shape::Text(t) if t.pos.y < 35.0 && t.galley.text().contains(title)))
}

#[test]
fn tab_menu_closes_the_displayed_docked_view_while_a_floating_view_is_current() {
    let mut app = app_with(2);
    let floating = app.session.documents()[1].uid;
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    assert_eq!(current(&app), Some((1, 1)));
    let displayed = tab_window(&app).unwrap();
    crate::chrome::TabCommand::Close(displayed).run(&mut app);

    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.session.documents()[0].uid, floating);
    assert_eq!(floating_windows(&app), [(0, 1)]);
}

#[test]
fn tab_menu_consolidates_every_floating_view() {
    let mut app = app_with(3);
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    app.run("window.arrange.floatInWindow", json!({"index": 2})).unwrap();
    assert_eq!(floating_windows(&app), [(1, 1), (2, 1)]);
    crate::chrome::TabCommand::Consolidate.run(&mut app);

    assert!(floating_windows(&app).is_empty());
    assert_eq!(docked(&app), [0, 1, 2]);
}

/// The release and a pointer move can come in one pass. The menu follows the release.
#[test]
fn tab_menu_opens_by_where_the_secondary_button_was_released() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let tab = tab_at(&shapes, &app.session.documents()[0].title());
    let room = pos2(strip(&ctx).right() - 20.0, tab.y);
    let below = pos2(room.x, strip(&ctx).bottom() + 200.0);
    let mut release_then_move = |at: Pos2, to: Pos2| {
        let secondary =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), secondary(true)]);
        frame(&mut app, &ctx, vec![secondary(false), egui::Event::PointerMoved(to)]);
        frame(&mut app, &ctx, vec![]);
        let shapes = frame(&mut app, &ctx, vec![]);
        shapes.iter().any(|s| matches!(s, Shape::Text(t) if t.galley.text() == "New Document"))
    };

    assert!(!release_then_move(tab, room), "a release on a tab leaves the menu closed");
    assert!(!release_then_move(below, room), "a release below the strip leaves the menu closed");
    assert!(release_then_move(room, tab), "a release beside the tabs opens the menu");
}

/// The menu beside the tabs names the document closed last, and choosing the item reopens it.
#[test]
fn the_menu_beside_the_tabs_reopens_the_document_closed_last() {
    let mut app = app_with(3);
    let title = app.session.documents()[1].title();
    app.run("file.close", json!({"index": 1})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let room = pos2(strip(&ctx).right() - 20.0, tab_at(&shapes, &app.session.documents()[0].title()).y);
    let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(room), button(room, egui::PointerButton::Secondary, true)]);
    frame(&mut app, &ctx, vec![button(room, egui::PointerButton::Secondary, false)]);
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let label = format!("Reopen “{title}”");
    let item = shapes.iter().find_map(|s| match s {
        Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
        _ => None,
    });
    let item = item.expect("the menu names the closed document");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(item), button(item, egui::PointerButton::Primary, true)]);
    frame(&mut app, &ctx, vec![button(item, egui::PointerButton::Primary, false)]);
    assert_eq!(app.session.documents().len(), 3);
    assert_eq!(app.session.documents()[1].title(), title);
    assert_eq!(app.session.active_index(), Some(1));
}

#[test]
fn float_in_window_moves_the_current_document_out_of_the_tabs() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    let shapes = frame(&mut app, &ctx, vec![]);
    let title = app.session.documents()[2].title();
    assert!(tab_drawn(&shapes, &title), "the current document has a tab");
    let tabbed = canvas_rect(&app);
    assert_eq!(app.run("window.arrange.floatInWindow", json!({})).unwrap(), json!({"floating": [2]}));
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    assert!(!tab_drawn(&shapes, &title), "a floating document has no tab");
    assert!(tab_drawn(&shapes, &app.session.documents()[0].title()));
    assert_eq!(docked(&app), [0, 1]);
    assert_eq!(app.session.active_index(), Some(2), "the floating document stays the current one");
    // Its window holds the canvas, fitted to the window; the main window shows a tabbed document.
    let body = body_of(&app, 2);
    let canvas = canvas_rect(&app);
    assert!(body.contains_rect(canvas) && canvas.width() < tabbed.width(), "the canvas is in the window: {canvas:?} in {body:?}");
    assert!(app.views[2].fitted);
    assert_eq!(tab_document(&app), Some(0));
    assert_eq!(crate::control::inspect(&app, &ctx)["floating"], json!([2]));
    // Floating it again leaves it where it is.
    assert_eq!(app.run("window.arrange.floatInWindow", json!({})).unwrap(), json!({"floating": [2]}));
    assert_eq!(app.ui.floating.len(), 1);
}

#[test]
fn a_script_sees_each_window_at_its_own_size() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
    let shared = crate::script_runs::share_views(&mut app);
    let width = |uid: u64| shared.iter().find(|((u, _), _)| *u == uid).map(|(_, v)| v.size[0]);
    let (floating, tabbed) = (width(uids[2]).unwrap(), width(uids[0]).unwrap());
    assert!(floating < tabbed, "the floating window is narrower than the main window: {floating} and {tabbed}");
    assert_eq!(width(uids[1]), None, "a document never drawn has no view");
}

#[test]
fn script_view_zoom_uses_each_windows_display_percentage_and_keeps_physical_bounds() {
    for print_size in [true, false] {
        let mut app = app_with(1);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        app.run("window.newWindow", json!({})).unwrap();
        frame(&mut app, &ctx, vec![]);
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": print_size})).unwrap();
        for (number, ppi, percent) in [(1, 96.0, 100.0), (2, 144.0, 200.0)] {
            let v = view_mut(&mut app, (0, number)).unwrap();
            v.shown_ppi = Some(crate::ScreenPpi::Read(Some(ppi)));
            v.rotation = 0.0;
            v.zoom = crate::state::zoom_from_display_percent(percent, crate::state::print_ppi(print_size, Some(ppi)));
        }
        let shared = crate::script_runs::share_views(&mut app);
        for (number, (_, script_view)) in (1..).zip(&shared) {
            let camera = view(&app, (0, number)).unwrap();
            let width = f64::from(camera.rect.width()) * f64::from(app.ui_scaling()) / camera.zoom;
            assert!((script_view.visible().width() - width).abs() < 1e-9);
        }
        app.session.script_frames = false;
        let report = app
            .session
            .execute(
                "script.run",
                &json!({"source":
                    "var vs = app.activeDocument.views; vc.log(vs[0].zoom); vc.log(vs[1].zoom); vs[0].zoom = 3; vs[1].zoom = 4;"
                }),
            )
            .unwrap();
        assert_eq!(report["log"], json!([1, 2]), "print size: {print_size}");
        crate::script_runs::take_views(&mut app, &shared);
        for (number, percent) in [(1, 300.0), (2, 400.0)] {
            let shown = crate::state::zoom_display_percent(view(&app, (0, number)).unwrap().zoom, app.print_ppi_of(Some((0, number))));
            assert!((shown - percent).abs() < 1e-9, "window {number}, print size {print_size}: {shown}");
        }
    }
}

#[test]
fn script_view_center_changes_preserve_zoom_at_camera_limits() {
    for zoom in [0.0313, 640.0] {
        let mut app = app_with(1);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
        let v = view_mut(&mut app, (0, 1)).unwrap();
        v.shown_ppi = Some(crate::ScreenPpi::Read(Some(96.0)));
        v.zoom = zoom;
        let shared = crate::script_runs::share_views(&mut app);
        app.session.script_frames = false;
        app.session.execute("script.run", &json!({"source": "app.activeDocument.views[0].centerPoint = [10, 20];"})).unwrap();
        crate::script_runs::take_views(&mut app, &shared);
        assert_eq!(view(&app, (0, 1)).unwrap().zoom, zoom);
    }
}

#[test]
fn script_view_zoom_refuses_values_outside_each_windows_camera_range() {
    for ppi in [96.0, 144.0] {
        let mut app = app_with(1);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
        view_mut(&mut app, (0, 1)).unwrap().shown_ppi = Some(crate::ScreenPpi::Read(Some(ppi)));
        let shared = crate::script_runs::share_views(&mut app);
        app.session.script_frames = false;
        let requested = 640.0 / crate::state::zoom_baseline(Some(ppi)) * 1.1;
        let source = format!("try {{ app.activeDocument.views[0].zoom = {requested}; vc.log('accepted'); }} catch (e) {{ vc.log(e.name); }}");
        let report = app.session.execute("script.run", &json!({"source": source})).unwrap();
        assert_eq!(report["log"], json!(["RangeError"]));
        crate::script_runs::take_views(&mut app, &shared);
    }
}

#[test]
fn a_script_lists_and_changes_each_view_of_one_document() {
    let mut app = app_with(1);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.newWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let camera = serde_json::to_value(view(&app, (0, 1)).unwrap()).unwrap();
    for number in [1, 2] {
        let v = view_mut(&mut app, (0, number)).unwrap();
        let rect = v.rect;
        *v = serde_json::from_value(camera.clone()).unwrap();
        v.rect = rect;
    }
    view_mut(&mut app, (0, 1)).unwrap().zoom = 1.0;
    view_mut(&mut app, (0, 2)).unwrap().zoom = 2.0;
    let shared = crate::script_runs::share_views(&mut app);
    app.session.script_frames = false;
    let count = app.session.execute("script.run", &json!({"source": "vc.log(app.activeDocument.views.length);"})).unwrap();
    assert_eq!(count["log"], json!([2]));
    let source = "var vs = app.activeDocument.views; vc.log(vs.length); vc.log(vs[0] !== vs[1]); \
        vc.log(vs[0].bounds[2] - vs[0].bounds[0] > vs[1].bounds[2] - vs[1].bounds[0]); \
        vs[0].zoom = 3; vs[1].zoom = 4; vs[0].centerPoint = [10, 20]; vs[1].centerPoint = [30, 40]; \
        vs[1].screenMode = ScreenMode.FULLSCREEN;";
    let report = app.session.execute("script.run", &json!({"source": source})).unwrap();
    assert_eq!(report["log"], json!([2, true, true]));
    show_window(&mut app, (0, 1));
    crate::script_runs::take_views(&mut app, &shared);
    assert_eq!(view(&app, (0, 1)).unwrap().zoom, 3.0);
    assert_eq!(view(&app, (0, 2)).unwrap().zoom, 4.0);
    assert_ne!(view(&app, (0, 1)).unwrap().center, view(&app, (0, 2)).unwrap().center);
    assert_eq!(app.ui.screen_mode, 2);
}

#[test]
fn a_script_retains_view_identity_after_renumbering_and_reusing_a_window_number() {
    let mut app = app_with(1);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.newWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    view_mut(&mut app, (0, 1)).unwrap().zoom = 1.0;
    view_mut(&mut app, (0, 2)).unwrap().zoom = 2.0;
    crate::script_runs::share_views(&mut app);
    app.session.script_frames = true;
    let source = "var vs = app.activeDocument.views, closed = vs[0], kept = vs[1]; alert('ready'); \
        vc.log(kept.zoom); kept.zoom = 5; \
        try { closed.zoom = 9; vc.log('retargeted'); } catch (e) { vc.log(e.message); } vc.log(vs.length);";
    app.session.execute("script.run", &json!({"source": source})).unwrap();
    assert!(app.session.script_pump().is_none());
    assert!(app.session.script_dialog().is_some(), "the script waits after retaining both views");
    close_window(&mut app, (0, 1)).unwrap();
    assert_eq!(windows(&app), [(0, 1)], "the remaining view is renumbered");
    new_window(&mut app).unwrap();
    view_mut(&mut app, (0, 2)).unwrap().zoom = 7.0;
    let shared = crate::script_runs::share_views(&mut app);
    assert!(app.session.script_answer(vectorcraft_engine::script::DialogAnswer::Ok));
    let report = app.session.script_pump().expect("the resumed script ends").unwrap();
    crate::script_runs::take_views(&mut app, &shared);
    assert_eq!(report["log"], json!([2, "Stale view", 2]));
    assert_eq!(view(&app, (0, 1)).unwrap().zoom, 5.0, "the retained view is the one that remained");
    assert_eq!(view(&app, (0, 2)).unwrap().zoom, 7.0, "the new view is not an earlier handle's target");
}

#[test]
fn a_press_in_another_documents_window_or_the_main_window_makes_its_document_current() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1));
    // The lower left of document 0's window, clear of document 1's window, which cascades below
    // and to the right of it, and of the window's resize edges.
    let body = body_of(&app, 0);
    click(&mut app, &ctx, pos2(body.left() + 12.0, body.bottom() - 12.0));
    assert_eq!(app.session.active_index(), Some(0), "a press in its window makes document 0 current");
    assert!(body_of(&app, 0).contains_rect(canvas_rect(&app)), "its window holds the canvas now");
    // The main window shows the only tabbed document as a pane: a press there makes it current.
    assert_eq!(tab_document(&app), Some(2));
    click(&mut app, &ctx, pos2(1100.0, 700.0));
    assert_eq!(app.session.active_index(), Some(2));
    // A press on the title bar of document 0's window, in front, makes document 0 current again.
    let (window, body) = (window_of(&app, &ctx, 0), body_of(&app, 0));
    click(&mut app, &ctx, pos2(window.left() + 60.0, (window.top() + body.top()) / 2.0));
    assert_eq!(app.session.active_index(), Some(0), "a press on its title bar makes document 0 current");
}

#[test]
fn a_resized_window_fits_its_document_again_unless_it_was_zoomed() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let (before, other) = (app.views[1].zoom, app.views[0].zoom);
    // Document 1's window, in front and holding the canvas, grows from its lower-right corner.
    let window = window_of(&app, &ctx, 1);
    drag(&mut app, &ctx, window.right_bottom() - vec2(2.0, 2.0), window.right_bottom() + vec2(150.0, 100.0));
    assert!(window_of(&app, &ctx, 1).width() > window.width() + 100.0, "the window grew");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1));
    assert!(app.views[1].zoom > before, "the document fits its larger window: {before} → {}", app.views[1].zoom);
    assert_eq!(app.views[0].zoom, other, "the other window keeps its size and its document's zoom");
    // A zoomed view keeps its zoom when its window changes size again.
    app.run("view.zoomIn", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let zoomed = app.views[1].zoom;
    let window = window_of(&app, &ctx, 1);
    drag(&mut app, &ctx, window.right_bottom() - vec2(2.0, 2.0), window.right_bottom() - vec2(100.0, 60.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.views[1].zoom, zoomed, "a zoomed document keeps its zoom");
}

/// The windows keep their size on the screen at every UI Scaling and have another number of interface points: a
/// document that is not current fits the points its window has now, not those of the scaling before, and one that was
/// zoomed keeps its zoom.
#[test]
fn a_document_that_is_not_current_fits_its_window_at_each_ui_scaling() {
    let _host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(3);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window and keep their size in points.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    for i in [0, 1] {
        app.run("window.arrange.floatInWindow", json!({"index": i})).unwrap();
    }
    app.run("document.activate", json!({"index": 2})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    app.views[1].zoom *= 2.0;
    let zoomed = app.views[1].zoom;
    for scaling in [1.5, 0.75, 1.0] {
        app.run("prefs.set", json!({"key": "uiScaling", "value": scaling})).unwrap();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.active_index(), Some(2), "the floating documents are not current");
        let v = app.views[0];
        // Fit Artboard leaves 30 points around the 400 × 300 artboard on the side it fills.
        let room = v.rect.size() - vec2(60.0, 60.0);
        let shown = v.canvas(app.ui_scaling(), v.rect).extent(craft_geom::Rect::new(0.0, 0.0, 400.0, 300.0));
        let filled = (shown.x / room.x).max(shown.y / room.y);
        assert!((filled - 1.0).abs() < 1e-3, "UI Scaling {scaling}: the artboard takes {filled} of the room in {:?}", v.rect);
        assert!((app.views[1].zoom - zoomed).abs() < 1e-6, "UI Scaling {scaling}: the zoomed document keeps its zoom");
    }
}

#[test]
fn cascade_floats_every_document_and_stacks_the_windows() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.tile", json!({})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    assert_eq!(app.run("window.arrange.cascade", json!({})).unwrap(), json!({"floating": [0, 1, 2]}));
    assert!(!app.ui.tiled, "Cascade ends Tile");
    assert!(docked(&app).is_empty());
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let area = app.canvas.windows.area.unwrap();
    let places: Vec<egui::Rect> = app.ui.floating.iter().map(|w| w.place).collect();
    assert!(places.iter().all(|p| area.contains_rect(*p)), "every window is inside the document area: {places:?}");
    for pair in places.windows(2) {
        assert!(pair[1].min.x > pair[0].min.x && pair[1].min.y > pair[0].min.y, "each window is below and right of the one before: {places:?}");
    }
    let order: Vec<usize> = app.ui.floating.iter().map(|w| app.session.documents().iter().position(|d| d.uid == w.uid).unwrap()).collect();
    assert_eq!(order, [0, 1, 2], "the windows stack in tab order, document 1's moved from where it floated");
    for (i, place) in places.iter().copied().enumerate() {
        let body = body_of(&app, i);
        assert!((body.left() - place.left()).abs() < 4.0 && body.top() > place.top(), "document {i}'s window is at its place: {body:?} {place:?}");
        assert!(app.views[i].fitted, "document {i} fits its window");
    }
    assert!(body_of(&app, 1).contains_rect(canvas_rect(&app)), "the current document's window holds the canvas");
    // The current window is in front: a press where it overlaps document 0's window reaches it.
    let overlap = places[1].min + vec2(60.0, 10.0);
    app.run("document.activate", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    app.run("document.activate", json!({"index": 1})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    click(&mut app, &ctx, overlap);
    assert_eq!(app.session.active_index(), Some(1), "the current window stays in front of the one it overlaps");
}

#[test]
fn cascade_in_a_right_to_left_interface_stacks_from_the_upper_right() {
    let mut app = app_with(3);
    app.session.prefs.ui_direction = "rtl".to_owned();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.cascade", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let area = app.canvas.windows.area.unwrap();
    let places: Vec<egui::Rect> = app.ui.floating.iter().map(|w| w.place).collect();
    assert_eq!(places.len(), 3);
    assert!(places.iter().all(|p| area.contains_rect(*p)), "every window is inside the document area: {places:?}");
    assert!(area.right() - places[0].right() < places[0].left() - area.left(), "the first window is nearer the right edge: {places:?}");
    for pair in places.windows(2) {
        assert!(pair[1].max.x < pair[0].max.x && pair[1].min.y > pair[0].min.y, "each window is below and left of the one before: {places:?}");
    }
}

#[test]
fn float_all_in_windows_floats_the_tabbed_documents_and_consolidate_brings_them_back() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let tabbed = canvas_rect(&app);
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let first = app.ui.floating[0].place;
    assert_eq!(app.run("window.arrange.floatAllInWindows", json!({})).unwrap(), json!({"floating": [2, 0, 1]}));
    assert_eq!(app.ui.floating[0].place, first, "a window already floating stays where it is");
    assert!(docked(&app).is_empty());
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.run("window.arrange.consolidateAllWindows", json!({})).unwrap(), json!({"tiled": false, "floating": []}));
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    assert_eq!(docked(&app), [0, 1, 2]);
    for d in app.session.documents() {
        assert!(tab_drawn(&shapes, &d.title()), "{} has its tab again", d.title());
    }
    assert_eq!(canvas_rect(&app), tabbed, "the canvas is under the tabs again");
    assert!(app.views[2].fitted);
}

#[test]
fn tile_brings_floating_documents_back_into_the_grid() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.tile", json!({})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let docs: Vec<usize> = app.canvas.panes.last.iter().map(|(w, _)| w.0).collect();
    assert_eq!(docs, [0, 1], "a floating document leaves the grid; the tabbed ones share it");
    assert_eq!(app.run("window.arrange.tile", json!({})).unwrap(), json!({"tiled": true, "panes": 3, "layout": "grid"}));
    frame(&mut app, &ctx, vec![]);
    let docs: Vec<usize> = app.canvas.panes.last.iter().map(|(w, _)| w.0).collect();
    assert_eq!(docs, [0, 1, 2]);
    assert!(app.ui.floating.is_empty());
}

#[test]
fn closing_a_floating_window_closes_its_document_and_asks_to_save_an_unsaved_one() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    // Document 0's window is behind document 1's: its close button is at the top right of its
    // title bar, clear of document 1's window to the right and below.
    let close_button = |app: &VectorcraftApp, i: usize| {
        let area = window_of(app, &ctx, i);
        (area, window_strip(&ctx, area))
    };
    let (area0, tabs0) = close_button(&app, 0);
    assert!(tabs0.top() > area0.top(), "the window has a title bar");
    // Close document 1 (in front): it is unsaved after an edit, so the app asks first.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    assert!(app.session.documents()[1].is_dirty());
    frame(&mut app, &ctx, vec![]);
    // The close button sits near the right end of the title bar.
    let press_close = |app: &mut VectorcraftApp, i: usize| {
        let (area, tabs) = close_button(app, i);
        let bar = (area.top() + tabs.top()) / 2.0;
        let n = app.session.documents().len();
        for dx in (4..40).step_by(3) {
            click(app, &ctx, pos2(area.right() - dx as f32, bar));
            if app.any_dialog_open() || app.session.documents().len() < n {
                return true;
            }
        }
        false
    };
    assert!(press_close(&mut app, 1), "the close button of document 1's window acts");
    assert!(app.any_dialog_open(), "an unsaved document asks to be saved");
    assert_eq!(app.session.documents().len(), 2);
    // While the prompt is open the windows take no press.
    let body = body_of(&app, 0);
    click(&mut app, &ctx, pos2(body.left() + 12.0, body.bottom() - 12.0));
    assert_eq!(app.session.active_index(), Some(1), "a press in another window waits for the prompt");
    // The prompt goes unanswered: document 1 stays open.
    app.dialogs().unwrap().with(|h| {
        for d in h.open_dialogs() {
            h.close_by_id(d.id);
        }
    });
    // Document 0 has no changes: its window closes with it.
    app.run("document.activate", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    assert!(press_close(&mut app, 0), "the close button of document 0's window acts");
    assert_eq!(app.session.documents().len(), 1);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.ui.floating.len(), 1, "its window has gone");
}

#[test]
fn presentation_mode_shows_the_floating_current_document_in_the_main_window() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let body = body_of(&app, 1);
    assert!(body.contains_rect(canvas_rect(&app)), "the current document's window holds the canvas");
    let windowed = (app.views[0].zoom, app.views[1].zoom);
    app.run("view.presentation", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let shown = canvas_rect(&app);
    assert!(shown.width() > body.width() + 100.0, "the main window shows the current document: {shown:?}, its window was {body:?}");
    // The presentation goes on to the other floating document, fitted to the main window, then
    // ends on the first one.
    app.run("document.activate", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    app.run("document.activate", json!({"index": 1})).unwrap();
    frame(&mut app, &ctx, vec![]);
    assert!(app.views[0].zoom > windowed.0, "the presentation fitted document 0 to the main window");
    app.run("view.presentation", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert!(body_of(&app, 1).contains_rect(canvas_rect(&app)), "the window holds the canvas again");
    assert_eq!(app.ui.floating.len(), 2, "the windows come back");
    for (i, before) in [windowed.0, windowed.1].into_iter().enumerate() {
        assert!((app.views[i].zoom - before).abs() < 1e-6, "document {i} fits its window again: {before} → {}", app.views[i].zoom);
    }
}

#[test]
fn a_document_made_current_in_presentation_mode_comes_to_the_front_after_it() {
    for change_during_presentation in [false, true] {
        let mut app = app_with(2);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        // Where the two windows overlap: document 1's title bar, over document 0's body.
        let overlap = app.ui.floating[1].place.min + vec2(60.0, 10.0);
        // Cover both an unchanged current document and one chosen while the windows are hidden.
        if !change_during_presentation {
            app.run("document.activate", json!({"index": 0})).unwrap();
            frame(&mut app, &ctx, vec![]);
        }
        app.run("view.presentation", json!({})).unwrap();
        frame(&mut app, &ctx, vec![]);
        if change_during_presentation {
            app.run("document.activate", json!({"index": 0})).unwrap();
            frame(&mut app, &ctx, vec![]);
        }
        app.run("view.presentation", json!({})).unwrap();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        click(&mut app, &ctx, overlap);
        assert_eq!(
            app.session.active_index(),
            Some(0),
            "document 0's window is in front (changed during presentation: {change_during_presentation})"
        );
    }
}

/// A stand-in for the window system of the documents' OS windows: it runs each one's frame and asks
/// each to close while `close` is set. Each
/// window is 500 × 400 points of the screen (fewer or more interface points at another UI Scaling)
/// with its top-left corner at `origin` on the screen, and its next
/// frame takes `events`. `commands` gathers the commands the windows' frames sent, `strip` and `tab` are where the
/// last window drew its tab strip and its first tab, in its own points, and `last` is that window's viewport.
#[derive(Default)]
struct Host {
    close: bool,
    origin: Pos2,
    events: Vec<egui::Event>,
    hovered_files: Vec<egui::HoveredFile>,
    dropped_files: Vec<egui::DroppedFileHandle>,
    commands: Vec<egui::ViewportCommand>,
    focused: Vec<egui::ViewportId>,
    strip: Option<egui::Rect>,
    tab: Option<egui::Rect>,
    last: Option<egui::ViewportId>,
}

fn native_host() -> std::rc::Rc<std::cell::RefCell<Host>> {
    let host = std::rc::Rc::new(std::cell::RefCell::new(Host::default()));
    let shared = host.clone();
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let id = viewport.ids.this;
        let close = if shared.borrow().close { vec![egui::ViewportEvent::Close] } else { vec![] };
        let size = vec2(500.0, 400.0) / ctx.zoom_factor();
        let rect = egui::Rect::from_min_size(Pos2::ZERO, size);
        let on_screen = egui::Rect::from_min_size(shared.borrow().origin, size);
        let info = egui::ViewportInfo {
            events: close,
            inner_rect: Some(on_screen),
            outer_rect: Some(on_screen),
            focused: Some(false),
            ..Default::default()
        };
        let (events, hovered_files, dropped_files) = {
            let mut s = shared.borrow_mut();
            (std::mem::take(&mut s.events), s.hovered_files.clone(), std::mem::take(&mut s.dropped_files))
        };
        let os_windows = egui::Id::unique(OS_WINDOWS);
        let mut viewports = ctx.data_mut(|d| {
            let windows = d.get_temp_mut_or_default::<egui::ViewportIdMap<egui::ViewportInfo>>(os_windows);
            windows.insert(id, egui::ViewportInfo { events: vec![], ..info.clone() });
            windows.clone()
        });
        viewports.insert(egui::ViewportId::ROOT, main_window(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))));
        viewports.insert(id, info);
        let input =
            egui::RawInput { viewport_id: id, viewports, screen_rect: Some(rect), events, hovered_files, dropped_files, ..Default::default() };
        let mut full = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
        full.textures_delta.clear();
        let mut shared = shared.borrow_mut();
        shared.last = Some(id);
        for (&vp, out) in &full.viewport_output {
            if out.commands.contains(&egui::ViewportCommand::Focus) {
                shared.focused.push(vp);
            }
        }
        shared.commands.extend(full.viewport_output.values().flat_map(|out| out.commands.iter().cloned()));
        let nodes = full.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
        let strip =
            nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::TabList && n.label() == Some("Window")).and_then(|(_, n)| n.bounds());
        if let Some(b) = strip {
            shared.strip = Some(egui::Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
        }
        if let Some(b) = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Tab).and_then(|(_, n)| n.bounds()) {
            shared.tab = Some(egui::Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
        }
    });
    host
}

#[test]
fn closing_an_os_window_keeps_it_while_its_unsaved_document_stays_open() {
    let host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    host.borrow_mut().close = true;
    frame(&mut app, &ctx, vec![]);
    host.borrow_mut().close = false;
    assert!(app.any_dialog_open(), "the unsaved document asks to be saved");
    assert_eq!(app.session.documents().len(), 2);
    assert!(is_floating(&app, 1), "the document still floats");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.ui.floating.len(), 1, "its window is still shown");
}

/// [`crate::testing::ui_context`] with the frame the desktop host gives a window on Windows: no OS title bar, so the
/// app draws the title bar and its caption buttons.
fn integrated_frame_context() -> egui::Context {
    app_frame_context(craft::window::policy::Os::Windows)
}

/// [`crate::testing::ui_context`] with the frame the desktop host gives a window on `os` when the app draws the title
/// bar: on Windows the bar and its caption buttons, on macOS the bar under the OS window buttons.
fn app_frame_context(os: craft::window::policy::Os) -> egui::Context {
    use craft::window::policy::{Backend, Desktop, Runtime, TitleBarPref, WindowKind, decide};
    let desktop = Desktop::detect(Backend::X11);
    let decision = decide(os, Runtime::Native, Backend::X11, &desktop, WindowKind::Main, TitleBarPref::Integrated, None);
    assert!(!matches!(decision.frame, Frame::Native), "{:?}", decision.frame);
    let ctx = egui::Context::default();
    craft::ui::shell::embed::install(&ctx, craft::ui::testing::install_spec().frame(decision), &crate::ui_fonts()).expect("the runtime installs");
    craft::ui::testing::windows::set_os(&ctx, os);
    let prefs = vectorcraft_engine::Prefs::default();
    let print = crate::state::print_ppi(prefs.display_print_size, None);
    craft::ui::runtime::frame::set_input(&ctx, craft::ui::runtime::frame::FrameInput::new(crate::app::root_env(&prefs, 1.0, print)));
    ctx
}

/// A floating document's OS window without an OS title bar moves when the free part of the bar holding its tab is
/// dragged.
#[test]
fn a_floating_os_window_without_an_os_title_bar_moves_by_the_bar_of_its_tab() {
    let host = native_host();
    let ctx = integrated_frame_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window, where the layer's title row moves them.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    // Just right of the tab strip, on the bar's free band, in the window's own points.
    let strip = host.borrow().strip.expect("the window drew its tab strip");
    let commands = drag_in_window(&mut app, &ctx, &host, pos2(strip.right() + 8.0, strip.center().y));
    assert!(commands.contains(&egui::ViewportCommand::StartDrag), "the drag moves the window: {commands:?}");
    assert!(is_floating(&app, 1), "the document still floats");
}

/// Drags from `at` in the floating window [`native_host`] runs, in its own points, 30 points across and 12 down, and
/// releases → the commands the main window's and the floating window's frames sent meanwhile.
fn drag_in_window(app: &mut VectorcraftApp, ctx: &egui::Context, host: &std::cell::RefCell<Host>, at: Pos2) -> Vec<egui::ViewportCommand> {
    host.borrow_mut().commands.clear();
    let mut commands = Vec::new();
    for events in [
        vec![egui::Event::PointerMoved(at)],
        vec![button(at, true)],
        vec![egui::Event::PointerMoved(at + vec2(10.0, 4.0))],
        vec![egui::Event::PointerMoved(at + vec2(30.0, 12.0))],
        vec![button(at + vec2(30.0, 12.0), false)],
    ] {
        host.borrow_mut().events = events;
        let out = run_frame(app, ctx, vec![]);
        commands.extend(out.viewport_output.values().flat_map(|v| v.commands.iter().cloned()));
    }
    commands.append(&mut host.borrow_mut().commands);
    commands
}

/// A floating document's OS window whose bar the app draws moves when the room of its tab strip past the tab is
/// dragged, on Windows (where the window system asks the app what lies under the pointer) and on macOS. A drag of the
/// tab itself does not move the window.
#[test]
fn a_floating_os_window_moves_by_the_room_past_its_tab() {
    use craft::window::policy::Os;
    for os in [Os::Windows, Os::Mac] {
        let host = native_host();
        let ctx = app_frame_context(os);
        ctx.set_embed_viewports(false);
        let mut app = app_with(2);
        if !WindowHost::of(&ctx).viewports_available() {
            // Wayland: the windows are inside the main window, where the layer's title row moves them.
            return;
        }
        frame(&mut app, &ctx, vec![]);
        app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
        frame(&mut app, &ctx, vec![]);
        // The Windows host answers the window's hit test from the parts the app declares.
        let window = host.borrow().last.expect("the document opened its own window");
        let _sink = (os == Os::Windows).then(|| WindowHost::of(&ctx).install_hit_sink(window));
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        let (strip, tab) = {
            let host = host.borrow();
            (host.strip.expect("the window drew its tab strip"), host.tab.expect("the window drew its tab"))
        };
        assert!(tab.right() < strip.right(), "{os:?}: the strip has room past its tab: {tab:?} in {strip:?}");
        let room = pos2((tab.right() + strip.right()) / 2.0, strip.center().y);
        for (at, starts_move) in [(room, os == Os::Mac), (tab.center(), false)] {
            host.borrow_mut().events = vec![egui::Event::PointerMoved(at)];
            frame(&mut app, &ctx, vec![]);
            host.borrow_mut().commands.clear();
            host.borrow_mut().events = vec![button(at, true)];
            let out = run_frame(&mut app, &ctx, vec![]);
            let mut commands = std::mem::take(&mut host.borrow_mut().commands);
            commands.extend(out.viewport_output.values().flat_map(|v| v.commands.iter().cloned()));
            assert_eq!(commands.contains(&egui::ViewportCommand::StartDrag), starts_move, "{os:?}: press at {at:?}: {commands:?}");
            // Motion within a click's reach, release and idle must not send a window move request.
            let near = at + vec2(1.0, 1.0);
            for events in [vec![egui::Event::PointerMoved(near)], vec![button(near, false)], vec![]] {
                host.borrow_mut().commands.clear();
                host.borrow_mut().events = events;
                let out = run_frame(&mut app, &ctx, vec![]);
                let mut ended = std::mem::take(&mut host.borrow_mut().commands);
                ended.extend(out.viewport_output.values().flat_map(|v| v.commands.iter().cloned()));
                assert!(!ended.contains(&egui::ViewportCommand::StartDrag), "{os:?}: small motion, release or idle after {at:?}: {ended:?}");
            }
        }
        let commands = drag_in_window(&mut app, &ctx, &host, room);
        assert!(commands.contains(&egui::ViewportCommand::StartDrag), "{os:?}: the drag of the room moves the window: {commands:?}");
        let commands = drag_in_window(&mut app, &ctx, &host, tab.center());
        assert!(!commands.contains(&egui::ViewportCommand::StartDrag), "{os:?}: the drag of the tab does not move the window: {commands:?}");
        assert!(is_floating(&app, 1), "{os:?}: the document still floats");
    }
}

/// A floating document's tab keeps its close button: a middle click on it, as on a tab under the main strip, closes
/// the window and its document.
#[test]
fn a_floating_documents_tab_closes_its_window() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let title = app.session.documents()[0].title();
    let tab = window_tab_at(&shapes, &title, window_of(&app, &ctx, 0));
    let middle = |pressed| egui::Event::PointerButton { pos: tab, button: egui::PointerButton::Middle, pressed, modifiers: egui::Modifiers::NONE };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(tab), middle(true)]);
    frame(&mut app, &ctx, vec![middle(false)]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.documents().len(), 1, "its document closed");
    assert!(app.ui.floating.is_empty(), "its window closed");
}

/// Closing a floating window whose document's file is being written keeps the window until the file is written.
#[test]
fn a_floating_window_closes_once_its_save_is_written() {
    use crate::tests::background::{Gate, threaded};
    let mut app = app_with(2);
    let gate = Gate::default();
    let writer = gate.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |_: &str, _: &[u8]| {
        writer.wait();
        Ok(())
    }));
    threaded(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 0})).unwrap();
    app.session.set_active(0);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.run("file.save", json!({"path": "/docs/float.vectorcraft"})).unwrap()["background"], true);
    let shapes = frame(&mut app, &ctx, vec![]);
    let title = app.session.documents()[0].title();
    let tab = window_tab_at(&shapes, &title, window_of(&app, &ctx, 0));
    let middle = |pressed| egui::Event::PointerButton { pos: tab, button: egui::PointerButton::Middle, pressed, modifiers: egui::Modifiers::NONE };
    let waited = gate.open_on_wait();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(tab), middle(true)]);
    frame(&mut app, &ctx, vec![middle(false)]);
    frame(&mut app, &ctx, vec![]);
    crate::background::ON_WAIT.set(None);
    assert!(!waited.get(), "the interface waited for the file");
    assert_eq!((app.session.documents().len(), app.ui.floating.len()), (2, 1), "the window stays");
    gate.open();
    crate::background::wait_until(&mut app, |_| false);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    frame(&mut app, &ctx, vec![]);
    assert_eq!((app.session.documents().len(), app.ui.floating.len()), (1, 0));
}

/// A Shift-click on the × of a floating document's tab runs File › Close All as the command does: a font preview ends
/// before the question about the modified document opens.
#[test]
fn a_shift_click_on_a_floating_tabs_close_button_runs_close_all() {
    use craft::behavior::Preview;

    let mut app = app_with(2);
    app.run("text.create", json!({"x": 20, "y": 50, "text": "Gagaku", "font": "Inter"})).unwrap();
    let ctx = crate::unsaved::ready_for_test(&mut app);
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let out = run_frame(&mut app, &ctx, vec![]);
    let window = window_of(&app, &ctx, 1);
    let close = out
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| &u.nodes)
        .filter(|(_, n)| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.starts_with("Close ")))
        .filter_map(|(_, n)| n.bounds())
        .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        .find(|at| window_strip(&ctx, window).contains(*at))
        .expect("the floating tab's close button");
    crate::font_menu::apply_preview(&mut app, egui::Id::unique("font-test"), Preview::Shows("Source Serif 4".into()), None);
    assert!(app.font_preview_owner.is_some(), "a font is previewed");
    let shift = |pressed| egui::Event::PointerButton { pos: close, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::SHIFT };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(close), shift(true)]);
    frame(&mut app, &ctx, vec![shift(false)]);
    assert!(app.closing.is_some(), "Close All asks about the modified document");
    assert!(app.font_preview_owner.is_none(), "the preview ended first");
}

/// The update prompt, opening on its own, takes the keyboard once from a document's OS window that
/// has it, and leaves the keyboard alone when none of those windows has it.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn the_update_prompt_takes_the_keyboard_from_a_document_window() {
    let _host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let focus_commands = |app: &mut VectorcraftApp| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::updates_ui::pump(app, ui.ctx()));
        out.textures_delta.clear();
        out.viewport_output.get(&egui::ViewportId::ROOT).map_or(0, |v| v.commands.iter().filter(|c| **c == egui::ViewportCommand::Focus).count())
    };

    app.ui.floating[0].focused = true;
    assert_eq!(focus_commands(&mut app), 0, "no prompt is open");
    crate::updates_ui::open_prompt_for_test(&mut app);
    assert_eq!(focus_commands(&mut app), 1, "the main window gets the keyboard");
    assert_eq!(focus_commands(&mut app), 0, "once");

    crate::updates_ui::close_dialogs_for_test(&mut app);
    assert_eq!(focus_commands(&mut app), 0, "the prompt closed");
    app.ui.floating[0].focused = false;
    crate::updates_ui::open_prompt_for_test(&mut app);
    assert_eq!(focus_commands(&mut app), 0, "no document window has the keyboard");
}

/// Turning the Application Frame off and on moves the main window over the screen and back. A document's window stays
/// where it is on the desktop.
#[test]
fn a_document_window_stays_put_while_the_application_frame_goes_and_comes_back() {
    let _host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(1);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    app.support_frame_off();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let (framed, covering) = (pos2(300.0, 200.0), pos2(0.0, 25.0));
    // The host's report of a pass: where the main window is, in the OS's points, and whether that is over the screen.
    // Returns where the document's window is, in the OS's points.
    let pass = |app: &mut VectorcraftApp, at: Pos2, over: bool| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
        // Measured before the pass, whose UI Scaling can be a new one.
        let main = screen.translate(at.to_vec2()) / ctx.zoom_factor();
        let viewports = std::iter::once((egui::ViewportId::ROOT, main_window(main))).collect();
        let mut raw = egui::RawInput { screen_rect: Some(screen), viewports, ..Default::default() };
        app.raw_input(&ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| {
            app.follow_frame(ui.ctx(), false, over);
        });
        out.textures_delta.clear();
        app.ui.floating.first().map(|w| (w.place * ctx.zoom_factor()).translate(at.to_vec2()))
    };
    let place = pass(&mut app, framed, false);
    assert!(place.is_some());
    app.ui.application_frame = false;
    assert_eq!(pass(&mut app, framed, false), place);
    assert_eq!(pass(&mut app, covering, true), place, "the frame is off");
    // UI Scaling changes the points the places are given in, and moves nothing.
    for scaling in [2.0, 1.0] {
        ctx.set_zoom_factor(scaling);
        assert_eq!(pass(&mut app, covering, true), place, "in the frame that UI Scaling becomes {scaling}");
        assert_eq!(pass(&mut app, covering, true), place, "after it");
    }
    app.ui.application_frame = true;
    assert_eq!(pass(&mut app, framed, false), place, "the frame is back");
}

/// A stand-in for a window system that shows the main window and one document's window, both in the OS's points. It
/// moves the document's window as the app's commands say, and lists the windows in points of the interface, as they
/// were when it last measured them.
struct Desktop {
    main: egui::Rect,
    document: Option<(egui::ViewportId, egui::Rect)>,
    listed: egui::ViewportIdMap<egui::ViewportInfo>,
}

impl Desktop {
    fn new(main: egui::Rect) -> std::rc::Rc<std::cell::RefCell<Desktop>> {
        let desktop = std::rc::Rc::new(std::cell::RefCell::new(Desktop { main, document: None, listed: Default::default() }));
        let shared = desktop.clone();
        egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let (id, zoom) = (viewport.ids.this, ctx.zoom_factor());
            let raw = {
                let mut desktop = shared.borrow_mut();
                let (at, size) = (viewport.builder.position.unwrap_or_default(), viewport.builder.inner_size.unwrap_or(MIN_SIZE));
                let (_, window) = *desktop.document.get_or_insert((id, egui::Rect::from_min_size(at, size) * zoom));
                desktop.measure_document(zoom);
                let screen = egui::Rect::from_min_size(Pos2::ZERO, window.size() / zoom);
                egui::RawInput { viewport_id: id, viewports: desktop.listed.clone(), screen_rect: Some(screen), ..Default::default() }
            };
            let mut out = ctx.run_ui(raw, |ui| (viewport.viewport_ui_cb)(ui));
            out.textures_delta.clear();
            shared.borrow_mut().obey(&out, zoom);
        });
        desktop
    }

    fn measure_document(&mut self, zoom: f32) {
        if let Some((id, window)) = self.document {
            self.listed.insert(id, egui::ViewportInfo { focused: Some(false), ..main_window(window / zoom) });
        }
    }

    fn obey(&mut self, out: &egui::FullOutput, zoom: f32) {
        let Some((id, window)) = &mut self.document else { return };
        for command in out.viewport_output.get(id).iter().flat_map(|out| &out.commands) {
            match command {
                egui::ViewportCommand::OuterPosition(at) => *window = egui::Rect::from_min_size(*at * zoom, window.size()),
                egui::ViewportCommand::InnerSize(size) => *window = egui::Rect::from_min_size(window.min, *size * zoom),
                _ => {}
            }
        }
    }

    /// Frames of the main window's canvas and the document's window, until both rest.
    fn settle(desktop: &std::cell::RefCell<Desktop>, app: &mut VectorcraftApp, ctx: &egui::Context) {
        for _ in 0..4 {
            let raw = {
                let mut desktop = desktop.borrow_mut();
                let (main, zoom) = (desktop.main, ctx.zoom_factor());
                desktop.listed.insert(egui::ViewportId::ROOT, main_window(main / zoom));
                desktop.measure_document(zoom);
                let screen = egui::Rect::from_min_size(Pos2::ZERO, main.size() / zoom);
                egui::RawInput { screen_rect: Some(screen), max_texture_side: Some(8192), viewports: desktop.listed.clone(), ..Default::default() }
            };
            let out = crate::testing::part_frame(app, ctx, raw, |app, ui| {
                app.canvas_area(ui);
                show(app, ui);
            });
            desktop.borrow_mut().obey(&out, ctx.zoom_factor());
        }
    }

    /// Where the document's window is.
    fn window(&self) -> egui::Rect {
        self.document.expect("the document has an OS window").1
    }
}

/// UI Scaling changes the size of a point. A document's OS window keeps its place and size on the desktop, and still
/// goes where the user drags it.
#[test]
fn a_document_window_keeps_its_place_on_the_desktop_when_ui_scaling_changes() {
    let main = egui::Rect::from_min_size(pos2(60.0, 40.0), vec2(1200.0, 800.0));
    let desktop = Desktop::new(main);
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(1);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    let same = |a: egui::Rect, b: egui::Rect| (a.min - b.min).length() < 0.1 && (a.max - b.max).length() < 0.1;
    // Where the app has the window, in the OS's points.
    let known = |app: &VectorcraftApp| (app.ui.floating[0].place * ctx.zoom_factor()).translate(main.min.to_vec2());
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    Desktop::settle(&desktop, &mut app, &ctx);
    let mut at = desktop.borrow().window();
    assert!(same(known(&app), at), "{:?} is at {at:?}", known(&app));
    for scaling in [1.5, 0.75, 1.0, 2.0] {
        app.session.prefs.ui_scaling = f64::from(scaling);
        Desktop::settle(&desktop, &mut app, &ctx);
        assert_eq!(ctx.zoom_factor(), scaling);
        let now = desktop.borrow().window();
        assert!(same(now, at), "UI Scaling {scaling} moved the window from {at:?} to {now:?}");
        assert!(same(known(&app), at), "UI Scaling {scaling}: the app has it at {:?}, not {at:?}", known(&app));
        // The user drags it.
        at = at.translate(vec2(30.0, 20.0));
        if let Some((_, window)) = &mut desktop.borrow_mut().document {
            *window = at;
        }
        Desktop::settle(&desktop, &mut app, &ctx);
        let now = desktop.borrow().window();
        assert!(same(now, at) && same(known(&app), at), "UI Scaling {scaling}: dragged to {at:?}, it is at {now:?}");
    }
}

/// A minimized main window reports no place. The document windows, which are placed from it, count from its last one.
#[test]
fn a_main_window_without_a_place_leaves_the_document_windows_where_they_are() {
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(1);
    let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
    let at = vec2(0.0, 39.0);
    let mut origin = |inner_rect: Option<egui::Rect>| {
        let root = egui::ViewportInfo { inner_rect, ..main_window(screen) };
        let raw =
            egui::RawInput { screen_rect: Some(screen), viewports: std::iter::once((egui::ViewportId::ROOT, root)).collect(), ..Default::default() };
        let mut found = egui::Vec2::ZERO;
        let mut out = ctx.run_ui(raw, |ui| found = last_desktop_origin(&mut app, ui.ctx()));
        out.textures_delta.clear();
        (found, WindowHost::of(&ctx).viewports_available())
    };
    let (shown, os_windows) = origin(Some(screen.translate(at)));
    if !os_windows {
        // Wayland: the windows are inside the main window.
        return;
    }
    assert_eq!(shown, at);
    assert_eq!(origin(None).0, at, "minimized");
}

/// Where the last frame drew the title of `title`'s tab in the tab strip.
fn tab_at(shapes: &[Shape], title: &str) -> Pos2 {
    shapes
        .iter()
        .find_map(|s| match s {
            Shape::Text(t) if t.pos.y < 35.0 && t.galley.text().contains(title) => Some(t.pos + vec2(4.0, 4.0)),
            _ => None,
        })
        .unwrap()
}

#[test]
fn dragging_a_tab_off_the_strip_floats_its_document_at_the_pointer() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let title = app.session.documents()[0].title();
    let tab = tab_at(&shapes, &title);
    // A short drag, and a drag along the strip short of the next tab's middle, leave the tabs as
    // they are.
    // A drag that stays within the strip's height is no tear-off.
    drag(&mut app, &ctx, tab, pos2(tab.x, strip(&ctx).bottom()));
    drag(&mut app, &ctx, tab, tab + vec2(40.0, 0.0));
    assert!(app.ui.floating.is_empty(), "the document stays under its tab");
    assert_eq!(app.session.active_index(), Some(2), "a drag is not a click");
    // Dragged well below the strip, it floats in a window under the pointer and becomes current.
    let to = pos2(300.0, 200.0);
    drag(&mut app, &ctx, tab, to);
    assert_eq!(docked(&app), [1, 2]);
    assert_eq!(app.session.active_index(), Some(0), "the torn-off document is the current one");
    assert_eq!(app.ui.floating[0].place.min, to - GRAB, "its window opens under the pointer");
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    assert!(!tab_drawn(&shapes, &title), "it has left the strip");
    let window = window_of(&app, &ctx, 0);
    assert!(window.contains(to) && (window.min - (to - GRAB)).length() < 1.0, "the pointer is over its window: {window:?}");
    assert!(body_of(&app, 0).contains_rect(canvas_rect(&app)), "its window holds the canvas");
}

#[test]
fn a_window_dragged_by_its_tab_onto_the_strip_goes_back_under_the_tabs() {
    let mut app = app_with(3);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let tab_of = |app: &mut VectorcraftApp, i: usize| {
        let shapes = frame(app, &ctx, vec![]);
        window_tab_at(&shapes, &app.session.documents()[i].title(), window_of(app, &ctx, i))
    };
    // Dropped on the strip, document 2's tab goes back under its tab, current; the other windows stay.
    let from = tab_of(&mut app, 2);
    drag(&mut app, &ctx, from, pos2(600.0, 15.0));
    assert_eq!(docked(&app), [2]);
    assert_eq!(app.session.active_index(), Some(2));
    assert_eq!(app.ui.floating.len(), 2);
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    assert!(tab_drawn(&shapes, &app.session.documents()[2].title()), "it has its tab again");
    assert!(app.views[2].fitted, "it fits the canvas under the tabs");
    let canvas = canvas_rect(&app);
    assert!(canvas.top() >= strip(&ctx).bottom() && canvas.width() > 1000.0, "the canvas under the tabs shows it: {canvas:?}");
    // Torn off again, it opens where its tab is dropped, not where its last window was.
    let to = pos2(200.0, 300.0);
    let tab = tab_at(&shapes, &app.session.documents()[2].title());
    drag(&mut app, &ctx, tab, to);
    frame(&mut app, &ctx, vec![]);
    let window = window_of(&app, &ctx, 2);
    assert!((window.min - (to - GRAB)).length() < 1.0, "its new window is under the pointer: {window:?}");
}

#[test]
fn after_touch_input_a_window_tab_dragged_onto_the_strip_still_docks() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    // A touch first: the tab drop docks all the same.
    let touch = egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(1),
        phase: egui::TouchPhase::Start,
        pos: pos2(1100.0, 700.0),
        force: None,
    };
    frame(&mut app, &ctx, vec![touch]);
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let from = window_tab_at(&shapes, &app.session.documents()[1].title(), window_of(&app, &ctx, 1));
    drag(&mut app, &ctx, from, pos2(600.0, 15.0));
    assert_eq!(docked(&app), [1], "document 1 is back under the tabs");
}

#[test]
fn a_document_floated_again_after_cascade_opens_where_it_is_asked_to() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.cascade", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.consolidateAllWindows", json!({"index": 1})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let at = pos2(200.0, 300.0);
    app.run("window.arrange.floatInWindow", json!({"index": 1, "at": [at.x, at.y]})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let window = window_of(&app, &ctx, 1);
    assert!((window.min - at).length() < 1.0, "its new window opens at {at:?}: {window:?}");
}

#[test]
fn float_in_window_and_consolidate_take_a_document() {
    let mut app = app_with(3);
    assert_eq!(app.run("window.arrange.floatInWindow", json!({"index": 0, "at": [100, 120]})).unwrap(), json!({"floating": [0]}));
    assert_eq!(app.session.active_index(), Some(0), "document 0 becomes the current one");
    assert_eq!(app.ui.floating[0].place.min, pos2(100.0, 120.0));
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    assert_eq!(app.run("window.arrange.floatInWindow", json!({"index": 3})), Err("no such document".to_string()));
    app.run("window.arrange.tile", json!({})).unwrap();
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    assert_eq!(app.run("window.arrange.consolidateAllWindows", json!({"index": 1})).unwrap(), json!({"tiled": true, "floating": [0, 2]}));
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(docked(&app), [1], "only document 1 goes back under the tabs");
    assert_eq!(app.run("window.arrange.consolidateAllWindows", json!({"index": 7})), Err("no such document".to_string()));
    assert_eq!(app.run("window.arrange.consolidateAllWindows", json!({})).unwrap(), json!({"tiled": false, "floating": []}));
}

#[test]
fn with_open_documents_as_tabs_cleared_new_documents_open_in_floating_windows() {
    let mut app = app_with(1);
    let ctx = crate::testing::ui_context();
    app.run("prefs.set", json!({"key": "openDocumentsAsTabs", "value": false})).unwrap();
    assert_eq!(docked(&app), [0], "a document already open stays under its tab");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(docked(&app), [0]);
    assert_eq!(floating_indices(&app), [1, 2], "each new document opens in a window of its own");
    assert_eq!(app.session.active_index(), Some(2), "the newest document is the current one");
    assert_ne!(app.ui.floating[0].place.min, app.ui.floating[1].place.min, "the windows open at cascade places");
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    assert!(!tab_drawn(&shapes, &app.session.documents()[2].title()), "a document in a window has no tab");
    assert!(tab_drawn(&shapes, &app.session.documents()[0].title()));
    assert!(body_of(&app, 2).contains_rect(canvas_rect(&app)), "the new document's window holds the canvas");
}

#[test]
fn documents_open_when_the_app_starts_keep_their_tabs() {
    let mut session = Session::new();
    session.prefs.open_documents_as_tabs = false;
    session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let mut app = VectorcraftApp::new(session, Default::default());
    app.sync_views();
    assert_eq!(docked(&app), [0]);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(floating_indices(&app), [1]);
}

#[test]
fn a_document_created_in_a_batch_that_closes_another_still_floats() {
    let mut app = app_with(2);
    app.run("prefs.set", json!({"key": "openDocumentsAsTabs", "value": false})).unwrap();
    let steps = json!([
        {"command": "file.close", "params": {}},
        {"command": "file.new", "params": {"width": 400, "height": 300}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.session.documents().len(), 2, "one document closed and one opened");
    assert_eq!(docked(&app), [0]);
    assert_eq!(floating_indices(&app), [1], "the new document opens in a window of its own");
}

#[test]
fn each_document_in_a_batch_follows_the_preference_when_it_opened() {
    let mut app = app_with(1);
    let new = json!({"command": "file.new", "params": {"width": 400, "height": 300}});
    let tabs = |on: bool| json!({"command": "prefs.set", "params": {"key": "openDocumentsAsTabs", "value": on}});
    let steps = json!([tabs(false), new, tabs(true), new, tabs(false)]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(floating_indices(&app), [1], "opened with the box cleared");
    assert_eq!(docked(&app), [0, 2], "opened with the box checked");
}

#[test]
fn checking_open_documents_as_tabs_again_leaves_floating_documents_where_they_are() {
    let mut app = app_with(0);
    app.run("prefs.set", json!({"key": "openDocumentsAsTabs", "value": false})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("prefs.set", json!({"key": "openDocumentsAsTabs", "value": true})).unwrap();
    assert_eq!(floating_indices(&app), [0], "the floating document stays in its window");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(docked(&app), [1], "a new document opens under a tab");
    assert_eq!(floating_indices(&app), [0]);
}

#[test]
fn an_os_windows_tab_docks_on_the_strip() {
    let host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    // The OS window's top-left corner is at (300, 300) on the screen; the main window's at (0, 0).
    host.borrow_mut().origin = pos2(300.0, 300.0);
    frame(&mut app, &ctx, vec![]);
    let os_drag = |app: &mut VectorcraftApp, from: Pos2, to: Pos2| {
        let steps = [vec![egui::Event::PointerMoved(from)], vec![button(from, true)]]
            .into_iter()
            .chain((1..=4).map(|k| vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0))]))
            .chain([vec![button(to, false)], vec![]]);
        for events in steps {
            host.borrow_mut().events = events;
            frame(app, &ctx, vec![]);
        }
    };
    // The tab at the top of the window.
    let tab = pos2(20.0, 15.0);
    // Released over the main window's tab strip, it docks.
    let over_strip = strip(&ctx).center().y - 300.0;
    os_drag(&mut app, tab, pos2(20.0, over_strip));
    assert!(app.ui.floating.is_empty(), "the document is back under the tabs");
    assert_eq!(docked(&app), [0, 1]);
    assert_eq!(app.session.active_index(), Some(1));
}

#[test]
fn the_arrange_items_are_enabled_as_the_documents_allow() {
    let ids = [
        "window.arrange.cascade",
        "window.arrange.tile",
        "window.arrange.floatInWindow",
        "window.arrange.floatAllInWindows",
        "window.arrange.consolidateAllWindows",
    ];
    let states = |app: &VectorcraftApp| ids.map(|id| enabled(app, id));
    let mut app = app_with(0);
    assert_eq!(states(&app), [false; 5], "no document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(states(&app), [false, false, true, true, false], "one tabbed document");
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(states(&app), [true, true, true, true, false], "two tabbed documents");
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, false, true, true], "the current document floats, one is tabbed");
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, false, false, true], "every document floats");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    assert_eq!(states(&app), [true, true, true, true, false], "consolidated");
}

/// The title of window `w`'s tab.
fn title_of(app: &VectorcraftApp, w: Win) -> String {
    crate::chrome::document_window_title(app, w).unwrap()
}

#[test]
fn new_window_opens_a_numbered_view_with_its_own_zoom() {
    let mut app = app_with(1);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let name = app.session.documents()[0].title();
    assert!(!title_of(&app, (0, 1)).contains(&format!("{name}:")), "one view: no number");
    let zoom = app.view().unwrap().zoom;
    assert_eq!(app.run("window.newWindow", json!({})).unwrap(), json!({"index": 0, "view": 2}));
    assert_eq!(windows(&app), [(0, 1), (0, 2)]);
    assert_eq!(current(&app), Some((0, 2)), "the new view is the current window");
    assert_eq!(app.view().unwrap().zoom, zoom, "it opens where the first view is");
    assert!(title_of(&app, (0, 1)).starts_with(&format!("{name}:1 @")), "{}", title_of(&app, (0, 1)));
    assert!(title_of(&app, (0, 2)).starts_with(&format!("{name}:2 @")), "{}", title_of(&app, (0, 2)));
    let shapes = frame(&mut app, &ctx, vec![]);
    assert!(tab_drawn(&shapes, &format!("{name}:1")) && tab_drawn(&shapes, &format!("{name}:2")), "each view has a tab");
    // Each view keeps its own zoom.
    app.run("view.zoomIn", json!({})).unwrap();
    let zoomed = app.view().unwrap().zoom;
    assert_ne!(zoomed, zoom);
    show_window(&mut app, (0, 1));
    assert_eq!(app.view().unwrap().zoom, zoom, "the first view did not zoom");
    assert_eq!(view(&app, (0, 2)).unwrap().zoom, zoomed);
    show_window(&mut app, (0, 2));
    assert_eq!(app.view().unwrap().zoom, zoomed);
    assert_eq!(app.run("window.newWindow", json!({})).unwrap(), json!({"index": 0, "view": 3}));
}

#[test]
fn closing_a_view_leaves_the_document_open() {
    let mut app = crate::testing::windowed(app_with(1));
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    app.run("window.newWindow", json!({})).unwrap();
    app.run("window.newWindow", json!({})).unwrap();
    show_window(&mut app, (0, 2));
    assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"index": 0, "views": 2}));
    assert!(!app.any_dialog_open(), "closing a view does not ask to save");
    assert_eq!((app.session.documents().len(), windows(&app)), (1, vec![(0, 1), (0, 3)]));
    assert_eq!(current(&app), Some((0, 3)), "the next view becomes the current window");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"index": 0, "views": 1}));
    assert_eq!(windows(&app), [(0, 1)], "the view left is the document's only view again");
    let name = app.session.documents()[0].title();
    assert!(!title_of(&app, (0, 1)).contains(&format!("{name}:")), "{}", title_of(&app, (0, 1)));
    // The last view: the document closes, asking to save it first.
    app.run("file.close", json!({})).unwrap();
    assert!(app.any_dialog_open(), "the changed document asks to be saved");
    assert_eq!(app.session.documents().len(), 1);
}

#[test]
fn arrange_treats_each_view_as_a_window() {
    let mut app = app_with(1);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    assert!(!enabled(&app, "window.arrange.tile") && !enabled(&app, "window.arrange.cascade"), "one window");
    app.run("window.newWindow", json!({})).unwrap();
    assert!(enabled(&app, "window.arrange.tile") && enabled(&app, "window.arrange.cascade"), "two views of one document");
    assert_eq!(app.run("window.arrange.tile", json!({})).unwrap(), json!({"tiled": true, "panes": 2, "layout": "grid"}));
    app.run("window.arrange.cascade", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let uid = app.session.documents()[0].uid;
    let floating: Vec<(u64, u32)> = app.ui.floating.iter().map(|w| (w.uid, w.view)).collect();
    assert_eq!(floating, [(uid, 1), (uid, 2)], "each view in a window of its own, in tab order");
    assert_ne!(app.ui.floating[0].place.min, app.ui.floating[1].place.min, "stacked down and to the right");
    assert!(docked_windows(&app).is_empty());
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    assert!(app.ui.floating.is_empty());
    assert_eq!(docked_windows(&app), [(0, 1), (0, 2)]);
    // Float in Window floats the current view only.
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    assert_eq!(app.ui.floating.iter().map(|w| (w.uid, w.view)).collect::<Vec<_>>(), [(uid, 2)]);
    assert_eq!(docked_windows(&app), [(0, 1)], "the first view keeps its tab");
    frame(&mut app, &ctx, vec![]);
    let shapes = frame(&mut app, &ctx, vec![]);
    let name = app.session.documents()[0].title();
    assert!(tab_drawn(&shapes, &format!("{name}:1")) && !tab_drawn(&shapes, &format!("{name}:2")));
    // A new view of a floating view floats too.
    app.run("window.newWindow", json!({})).unwrap();
    assert!(floats(&app, (0, 3)), "it opens beside the view it came from");
    app.run("window.arrange.floatAllInWindows", json!({})).unwrap();
    assert!(docked_windows(&app).is_empty());
    assert_eq!(app.run("window.arrange.consolidateAllWindows", json!({"index": 0, "view": 3})).unwrap()["floating"], json!([0, 0]));
    assert_eq!((docked_windows(&app), current(&app)), (vec![(0, 3)], Some((0, 3))));
}

#[test]
fn next_and_previous_document_step_through_the_views() {
    let mut app = app_with(2);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("window.newWindow", json!({})).unwrap();
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap(), json!({"index": 1}));
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap(), json!({"index": 0, "view": 1}));
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap(), json!({"index": 0, "view": 2}));
    assert_eq!(current(&app), Some((0, 2)));
    assert_eq!(app.run("window.previousDocument", json!({})).unwrap(), json!({"index": 0, "view": 1}));
    assert_eq!(app.run("window.previousDocument", json!({})).unwrap(), json!({"index": 1}));
}

#[test]
fn switching_views_resets_the_tool() {
    let mut app = app_with(2);
    app.run("window.newWindow", json!({})).unwrap();
    let before = app.session.tool_resets();
    show_window(&mut app, (1, 1));
    assert_eq!(app.session.tool_resets(), before + 1, "another view of the current document resets the tool");
    show_window(&mut app, (1, 1));
    assert_eq!(app.session.tool_resets(), before + 1, "the current view stays as it is");
}

#[test]
fn switching_views_targets_the_artboard_the_view_shows() {
    let mut app = app_with(1);
    app.run("artboard.new", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    crate::panels::artboards::select(&mut app, 0);
    app.run("window.newWindow", json!({})).unwrap();
    crate::panels::artboards::select(&mut app, 1);
    assert_eq!(app.session.tool_options()["active"], json!(1));
    show_window(&mut app, (0, 1));
    assert_eq!(app.session.tool_options()["active"], json!(0), "the first view shows the first artboard");
    show_window(&mut app, (0, 2));
    assert_eq!(app.session.tool_options()["active"], json!(1));
}

/// One headless frame as the app runs it: a Selection move released off the canvas ends first
/// ([`crate::canvas::release_over_panel`]), then the tabs and the canvas or panes, then the floating
/// document windows. → the cursor.
fn app_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::CursorIcon {
    run_frame(app, ctx, events).platform_output.cursor_icon
}

/// Two 400 × 300 pt documents on `ctx`: the first, current under its tab, holds a 50 pt square at
/// 300, 230, and the second, in a floating window, a 50 pt square at 50, 50. The Selection tool is
/// chosen.
fn floating_pair(ctx: &egui::Context) -> VectorcraftApp {
    let mut app = app_with(0);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 300, "y": 230, "width": 50, "height": 50})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 50, "height": 50})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.select_tool("selection");
    app.ui.task_bar = false;
    app_frame(&mut app, ctx, vec![]);
    app_frame(&mut app, ctx, vec![]);
    app
}

/// Press on document point `at` on the canvas, clear of document 1's window when it floats, and
/// move the pointer 10 × 5 points: the Selection tool moves the art under it.
fn grab(app: &mut VectorcraftApp, ctx: &egui::Context, at: craft_geom::Point) {
    let p = app.canvas_view().unwrap().to_screen(at);
    if app.session.documents().len() > 1 && app.session.active_index() != Some(1) && is_floating(app, 1) {
        assert!(!window_of(app, ctx, 1).contains(p), "the art is clear of the floating window");
    }
    app_frame(app, ctx, vec![egui::Event::PointerMoved(p), button(p, true)]);
    app_frame(app, ctx, vec![egui::Event::PointerMoved(p + vec2(10.0, 5.0))]);
    assert!(app.session.in_interaction(), "the Selection tool moves the art");
}

/// The screen point that shows document point `at` in window `w`'s pane, through the view the pane
/// last drew with.
fn in_noted(app: &VectorcraftApp, w: Win, at: craft_geom::Point) -> Pos2 {
    let v = view(app, w).unwrap();
    v.canvas(1.0, v.rect).to_screen(at)
}

/// How many objects document `i`'s first layer holds.
fn objects(app: &VectorcraftApp, i: usize) -> usize {
    app.session.documents()[i].doc.layers[0].children().map_or(0, Vec::len)
}

/// The center of the one object selected in the current document.
fn selected_center(app: &VectorcraftApp) -> craft_geom::Point {
    let st = app.session.active().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "one object is selected");
    st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().center()
}

#[test]
fn a_selection_drag_released_in_another_documents_floating_window_copies_the_art_there() {
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    // The target's view differs from the source's: the grab point still lands under the pointer.
    let v = view_mut(&mut app, (1, 1)).unwrap();
    v.zoom *= 0.6;
    v.rotation = 30.0;
    app_frame(&mut app, &ctx, vec![]);
    let source = app.session.documents()[0].doc.clone();
    let source_undo = app.session.documents()[0].history.undo.len();
    let target = app.session.documents()[1].doc.clone();
    let target_undo = app.session.documents()[1].history.undo.len();
    let clipboard = app.session.clipboard.clone();
    grab(&mut app, &ctx, craft_geom::Point::new(325.0, 255.0));
    let drop = in_noted(&app, (1, 1), craft_geom::Point::new(170.0, 120.0));
    let cursor = app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    assert_eq!(cursor, egui::CursorIcon::Copy, "over another document's window the art is copied");
    assert_eq!(app.session.active_index(), Some(0), "holding the art over the window does not switch documents");
    app_frame(&mut app, &ctx, vec![button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1), "the window's document is the current one");
    assert_eq!(objects(&app, 1), 2, "the copy joins the target's square");
    let placed = selected_center(&app);
    assert!((placed.x - 170.0).abs() < 0.01 && (placed.y - 120.0).abs() < 0.01, "{placed:?}");
    assert_eq!(app.session.documents()[1].history.undo.len(), target_undo + 1, "one step to undo");
    assert_eq!(app.session.documents()[0].doc, source, "the source keeps its art where it was");
    assert_eq!(app.session.documents()[0].history.undo.len(), source_undo);
    assert_eq!(app.session.clipboard, clipboard, "the drag leaves the clipboard alone");
    assert!(!app.session.tool_busy());
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.documents()[1].doc, target);
}

#[test]
fn a_release_in_the_first_frame_over_a_floating_window_still_copies_the_art() {
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    let source = app.session.documents()[0].doc.clone();
    grab(&mut app, &ctx, craft_geom::Point::new(325.0, 255.0));
    let drop = in_noted(&app, (1, 1), craft_geom::Point::new(200.0, 150.0));
    // The canvas has not handed the move over yet: the pane takes it before the canvas sees the
    // release.
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop), button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(objects(&app, 1), 2);
    let placed = selected_center(&app);
    assert!((placed.x - 200.0).abs() < 0.01 && (placed.y - 150.0).abs() < 0.01, "{placed:?}");
    assert_eq!(app.session.documents()[0].doc, source);
}

#[test]
fn a_floating_window_drop_lands_where_the_button_went_up() {
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    grab(&mut app, &ctx, craft_geom::Point::new(325.0, 255.0));
    let drop = in_noted(&app, (1, 1), craft_geom::Point::new(200.0, 150.0));
    let later = in_noted(&app, (1, 1), craft_geom::Point::new(120.0, 220.0));
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    // A pointer move later in the frame of the release does not move the drop.
    app_frame(&mut app, &ctx, vec![button(drop, false), egui::Event::PointerMoved(later)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(objects(&app, 1), 2);
    let placed = selected_center(&app);
    assert!((placed.x - 200.0).abs() < 0.01 && (placed.y - 150.0).abs() < 0.01, "{placed:?}");
}

#[test]
fn art_dragged_from_a_floating_window_drops_into_the_main_windows_document() {
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    show_window(&mut app, (1, 1));
    app_frame(&mut app, &ctx, vec![]);
    app_frame(&mut app, &ctx, vec![]);
    assert!(current_floats(&app), "the floating window holds the canvas");
    let target = app.session.documents()[1].doc.clone();
    grab(&mut app, &ctx, craft_geom::Point::new(75.0, 75.0));
    // The main window draws document 0 as a pane; this point is clear of the floating window.
    let at = craft_geom::Point::new(360.0, 40.0);
    let drop = in_noted(&app, (0, 1), at);
    assert!(!window_of(&app, &ctx, 1).contains(drop), "{drop:?}");
    let cursor = app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    assert_eq!(cursor, egui::CursorIcon::Copy);
    app_frame(&mut app, &ctx, vec![button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(0), "the main window's document is the current one");
    assert_eq!(objects(&app, 0), 2);
    let placed = selected_center(&app);
    assert!((placed.x - at.x).abs() < 0.01 && (placed.y - at.y).abs() < 0.01, "{placed:?}");
    assert_eq!(app.session.documents()[1].doc, target, "the source in the floating window is untouched");
}

#[test]
fn a_selection_drag_into_a_floating_view_of_its_document_moves_the_art() {
    let ctx = crate::testing::ui_context();
    let mut app = app_with(0);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 300, "y": 230, "width": 50, "height": 50})).unwrap();
    app.run("window.newWindow", json!({})).unwrap();
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    show_window(&mut app, (0, 1));
    app.select_tool("selection");
    app.ui.task_bar = false;
    app_frame(&mut app, &ctx, vec![]);
    app_frame(&mut app, &ctx, vec![]);
    assert!(floats(&app, (0, 2)) && current(&app) == Some((0, 1)));
    let undo = app.session.documents()[0].history.undo.len();
    grab(&mut app, &ctx, craft_geom::Point::new(325.0, 255.0));
    let drop = in_noted(&app, (0, 2), craft_geom::Point::new(150.0, 100.0));
    let cursor = app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    assert_eq!(cursor, egui::CursorIcon::Move, "another view of the same document moves the art");
    app_frame(&mut app, &ctx, vec![button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(current(&app), Some((0, 2)), "the floating view is the current window");
    assert_eq!(objects(&app, 0), 1, "the square moved, not copied");
    let moved = selected_center(&app);
    assert!((moved.x - 150.0).abs() < 0.01 && (moved.y - 100.0).abs() < 0.01, "{moved:?}");
    assert_eq!(app.session.documents()[0].history.undo.len(), undo + 1);
}

#[test]
fn a_drag_released_on_a_floating_windows_title_bar_or_after_escape_changes_nothing() {
    for (case, escape) in [("title bar", false), ("art area after Escape", true)] {
        let ctx = crate::testing::ui_context();
        let mut app = floating_pair(&ctx);
        let docs: Vec<_> = app.session.documents().iter().map(|d| (d.doc.clone(), d.history.undo.len())).collect();
        grab(&mut app, &ctx, craft_geom::Point::new(325.0, 255.0));
        let (window, body) = (window_of(&app, &ctx, 1), body_of(&app, 1));
        let at = if escape {
            in_noted(&app, (1, 1), craft_geom::Point::new(200.0, 150.0))
        } else {
            pos2(window.left() + 60.0, (window.top() + body.top()) / 2.0)
        };
        app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        if escape {
            let key = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
            app_frame(&mut app, &ctx, vec![key]);
        }
        app_frame(&mut app, &ctx, vec![button(at, false)]);
        app_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.active_index(), Some(0), "{case}: the source stays current");
        let after: Vec<_> = app.session.documents().iter().map(|d| (d.doc.clone(), d.history.undo.len())).collect();
        assert!(after == docs, "{case}: neither document changes");
        assert!(!app.session.in_interaction(), "{case}: the move ended");
    }
}

#[test]
fn a_tab_transfer_whose_source_changed_drops_nothing_in_a_floating_window() {
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    app.run("file.new", json!({"width": 400, "height": 300, "name": "Third"})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.select_tool("selection");
    app_frame(&mut app, &ctx, vec![]);
    let tab = tab_at(&frame(&mut app, &ctx, vec![]), "Third");
    grab(&mut app, &ctx, craft_geom::Point::new(325.0, 255.0));
    // Held over the third document's tab, the drag becomes a transfer to that document.
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(tab)]);
    for _ in 0..60 {
        if app.session.active_index() == Some(2) {
            break;
        }
        app_frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.session.active_index(), Some(2), "the tab hover switched documents");
    let drop = in_noted(&app, (1, 1), craft_geom::Point::new(200.0, 150.0));
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    // The source changes between frames, as a command from the control channel would change it.
    app.session.set_active(0);
    app.session.execute("shape.ellipse", &json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
    app.session.set_active(2);
    let target = app.session.documents()[1].doc.clone();
    let target_undo = app.session.documents()[1].history.undo.len();
    app_frame(&mut app, &ctx, vec![button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.documents()[1].doc, target, "the floating window's document does not take the changed art");
    assert_eq!(app.session.documents()[1].history.undo.len(), target_undo);
    assert_eq!(app.session.active_index(), Some(2), "the window does not become current");
}

#[test]
fn a_tab_transfer_whose_target_is_no_longer_current_drops_nothing_in_a_floating_window() {
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    app.run("file.new", json!({"width": 400, "height": 300, "name": "Third"})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.select_tool("selection");
    app_frame(&mut app, &ctx, vec![]);
    let tab = tab_at(&frame(&mut app, &ctx, vec![]), "Third");
    grab(&mut app, &ctx, craft_geom::Point::new(325.0, 255.0));
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(tab)]);
    for _ in 0..60 {
        if app.session.active_index() == Some(2) {
            break;
        }
        app_frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.session.active_index(), Some(2), "the tab hover switched documents");
    let drop = in_noted(&app, (1, 1), craft_geom::Point::new(200.0, 150.0));
    app_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(drop)]);
    // Another document becomes current between frames, as a command from the control channel
    // would make it.
    app.session.set_active(0);
    let target = app.session.documents()[1].doc.clone();
    let target_undo = app.session.documents()[1].history.undo.len();
    app_frame(&mut app, &ctx, vec![button(drop, false)]);
    app_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.documents()[1].doc, target, "the floating window's document does not take the art");
    assert_eq!(app.session.documents()[1].history.undo.len(), target_undo);
    assert_eq!(app.session.active_index(), Some(0), "the window does not become current");
}

/// Runs view command `command` on window `win`'s view at once, in a 500 × 400 pt canvas at one
/// pixel per point, as the canvas runs a queued one ([`crate::canvas::show_document`]).
fn run_view(app: &mut VectorcraftApp, win: Win, command: craft::ui::canvas::ViewCommands) {
    app.before_view_command(win, command);
    let scheme = crate::app::view::zoom_scheme(app.print_ppi_of(Some(win)), 1.0, app.canvas_of(Some(win)));
    let target = crate::canvas::view_target(app, win, &scheme);
    let scaling = app.ui_scaling();
    let Some(v) = view_mut(app, win) else { return };
    let mut cv = v.canvas(scaling, egui::Rect::from_min_size(Pos2::ZERO, vec2(500.0, 400.0)));
    if command.apply(&mut cv, &target, None, 1.0, &scheme) {
        v.set_canvas(&cv, scaling);
    }
    app.after_view_command(win, command);
}

/// Fit All in Window on a document of one artboard and nothing else shows the artboard as large as Fit Artboard
/// does, also when that takes it past the device's 100 %: a small artboard, and one shown at print size.
#[test]
fn fit_all_zooms_a_lone_artboard_as_far_as_fit_artboard() {
    use craft::ui::canvas::ViewCommands;
    for print_ppi in [None, Some(150.0)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 150})).unwrap();
        if let Some(ppi) = print_ppi {
            app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
            app.set_screen_ppi(Some(ppi));
        }
        let win = crate::doc_windows::current(&app).unwrap();
        run_view(&mut app, win, ViewCommands::FitArtboard);
        let artboard = app.views[0].zoom;
        run_view(&mut app, win, ViewCommands::ActualPixels);
        let actual = app.views[0].zoom;
        assert!(artboard > actual, "the artboard fits past 100 % ({print_ppi:?}): {artboard} against {actual}");
        run_view(&mut app, win, ViewCommands::FitOnScreen);
        let all = app.views[0].zoom;
        assert!(all >= artboard, "Fit All shows the lone artboard as large as Fit Artboard ({print_ppi:?}): {all} against {artboard}");
        assert!(all * 150.0 <= 400.0, "and all of it fits in the canvas ({print_ppi:?}): {all}");
    }
}

/// Fit All in Window shows the art above and left of the first artboard, and a document whose artboards do not start
/// at zero.
#[test]
fn fit_all_shows_content_that_does_not_start_at_zero() {
    use craft::ui::canvas::ViewCommands;
    for moved in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let mut owed = craft_geom::Rect::new(0.0, 0.0, 400.0, 300.0);
        if moved {
            owed = owed + craft_geom::Vec2::new(-2000.0, 5000.0);
            std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).artboards[0].rect = owed;
        } else {
            app.run("shape.rectangle", json!({"x": -700, "y": -400, "width": 100, "height": 80})).unwrap();
            owed = owed.union(craft_geom::Rect::new(-700.0, -400.0, -600.0, -320.0));
        }
        let win = crate::doc_windows::current(&app).unwrap();
        run_view(&mut app, win, ViewCommands::FitOnScreen);
        let v = *crate::doc_windows::view(&app, win).unwrap();
        assert!((v.center - owed.center()).hypot() < 2.0, "centered on the content (artboard moved: {moved}): {:?} for {owed:?}", v.center);
        let shown = v.canvas(app.ui_scaling(), egui::Rect::from_min_size(Pos2::ZERO, vec2(500.0, 400.0))).visible();
        assert!(shown.union(owed) == shown, "all of it shows (artboard moved: {moved}): {owed:?} in {shown:?}");
    }
}

/// #9051: an OS window's display is the one at the window's scale factor that covers most of it. A
/// 1× display to the right of a 2× one on macOS starts, in pixels, inside the 2× display's pixels.
#[test]
fn an_os_window_finds_the_display_at_its_own_scale() {
    use crate::ScreenPpi::Read;
    use crate::services::{ScreenDensity, screen_ppi_at};
    let screens = [
        ScreenDensity { rect: [0, 0, 3024, 1964], scale: 2.0, ppi: Read(Some(127.0)) },
        ScreenDensity { rect: [1512, 0, 1920, 1080], scale: 1.0, ppi: Read(Some(92.0)) },
    ];
    let at = |center: Pos2, native: f32| {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        let info = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        info.native_pixels_per_point = Some(native);
        info.outer_rect = Some(egui::Rect::from_center_size(center, vec2(200.0, 100.0)));
        let mut found = None;
        let mut out = ctx.run_ui(input, |ui| found = screen_ppi_at(&screens, ui.ctx()));
        out.textures_delta.clear();
        found
    };
    assert_eq!(at(pos2(1800.0, 300.0), 1.0), Some(Read(Some(92.0))), "on the 1× display");
    assert_eq!(at(pos2(700.0, 300.0), 2.0), Some(Read(Some(127.0))), "on the 2× display");
    assert_eq!(at(pos2(2000.0, 1100.0), 1.0), Some(Read(Some(92.0))), "partly below the 1× display, its center off it");
    assert_eq!(at(pos2(9000.0, 300.0), 1.0), None, "off every display");
}

/// #9051: with Display Print Size at 100% Zoom on, a document floating in an OS window of its own
/// counts 100% from the display that shows that window. A move of its window to a display of
/// another density keeps its zoom percentage; a move of the main window leaves its zoom alone and
/// keeps the percentage of the documents under the tabs.
#[test]
fn a_floating_window_counts_100_percent_from_its_own_display() {
    use craft::ui::canvas::ViewCommands;
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    app.set_screen_ppi(Some(127.0));
    run_view(&mut app, (1, 1), ViewCommands::ActualPixels);
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let pct = |app: &VectorcraftApp, i: usize| crate::state::zoom_display_percent(app.views[i].zoom, app.print_ppi_of(Some((i, 1))));
    let uid = app.session.documents()[1].uid;
    set_window_ppi(&mut app, (uid, 1), Some(91.0));
    app.settle_screen_ppi();
    assert!((pct(&app, 1) - 100.0).abs() < 1e-9, "the floating document stays at 100%: {}", pct(&app, 1));
    assert!((app.views[1].zoom * 72.0 - 91.0).abs() < 1e-9, "an inch of the document fills an inch of its display");
    let (floating, tabbed, tabbed_pct) = (app.views[1].zoom, app.views[0].zoom, pct(&app, 0));
    assert!(app.set_screen_ppi(Some(150.0)), "the main window moved to a denser display");
    assert_eq!(app.views[1].zoom, floating, "the floating window did not move");
    assert!(app.views[0].zoom > tabbed, "the tabbed document zooms with the denser display");
    assert!((pct(&app, 0) - tabbed_pct).abs() < 1e-9, "and keeps its percentage");
    // Presentation Mode shows the floating document in the main window, on the main window's
    // display, and it keeps its 100% there.
    app.settle_screen_ppi_if_changed();
    app.ui.screen_mode = 3;
    app.settle_screen_ppi_if_changed();
    assert!((app.views[1].zoom * 72.0 - 150.0).abs() < 1e-9, "presented on the main window's display: {}", app.views[1].zoom * 72.0);
    assert!((pct(&app, 1) - 100.0).abs() < 1e-9);
    // Back from its own display under the tabs, a fit made there is kept.
    app.ui.screen_mode = 0;
    app.settle_screen_ppi_if_changed();
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    run_view(&mut app, (1, 1), ViewCommands::FitArtboard);
    let fitted = app.views[1].zoom;
    app.settle_screen_ppi_if_changed();
    assert_eq!(app.views[1].zoom, fitted, "the fit is made for the main window's display");
}

/// What the host found for a floating OS window's display reaches its view: its first display and
/// a move to another keep 100%, a window off every display is unread and keeps its zoom, a fit made
/// in the frame its window reached a new display stays the fit, and the window drawn in the main
/// window again counts from the main window's display.
#[test]
fn a_floating_os_window_takes_the_density_of_the_display_it_is_found_on() {
    use crate::ScreenPpi::Read;
    use craft::ui::canvas::ViewCommands;
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    app.set_screen_ppi(Some(127.0));
    run_view(&mut app, (1, 1), ViewCommands::ActualPixels);
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let uid = app.session.documents()[1].uid;
    let win = (1, 1);
    let body = vec2(500.0, 400.0);
    let inch = |app: &VectorcraftApp| app.views[1].zoom * 72.0;
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(Read(Some(91.0))), Some(body), false));
    assert!((inch(&app) - 91.0).abs() < 1e-9, "its first display keeps 100%: {}", inch(&app));
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(Read(Some(150.0))), Some(body), false));
    assert!((inch(&app) - 150.0).abs() < 1e-9, "and so does a move to a denser one: {}", inch(&app));
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (None, Some(body), false));
    assert_eq!(screen_ppi(&app, win), Some(crate::ScreenPpi::Unread), "off every display it is unread");
    assert!((inch(&app) - 150.0).abs() < 1e-9, "and keeps its zoom");
    // A fit made in the frame the window reaches a display of another density stays the fit.
    run_view(&mut app, win, ViewCommands::FitArtboard);
    crate::canvas::panes::note_fit(&mut app, win, body);
    let zoom = app.views[1].zoom;
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(Read(Some(110.0))), Some(body), true));
    assert_eq!(app.views[1].zoom, zoom, "the fit was made for that display");
    app.run("view.setZoom", json!({"zoom": 100})).unwrap();
    take_window_ppi(&mut app, &ctx, ((uid, 1), false), win, (Some(Read(Some(110.0))), Some(body), false));
    assert!((inch(&app) - 127.0).abs() < 1e-9, "drawn in the main window, 100% counts from the main window's display: {}", inch(&app));
}

/// A fit made while a floating OS window is off every display keeps counting from the density the
/// window was last shown at, and the reading that follows leaves the fit's zoom alone.
#[test]
fn a_fit_made_while_a_floating_window_is_unread_counts_from_its_last_reading() {
    use crate::ScreenPpi::Read;
    use craft::ui::canvas::ViewCommands;
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    app.set_screen_ppi(Some(127.0));
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let uid = app.session.documents()[1].uid;
    let win = (1, 1);
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(Read(Some(150.0))), None, false));
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (None, None, false));
    run_view(&mut app, win, ViewCommands::FitArtboard);
    let zoom = app.views[1].zoom;
    assert_eq!(app.print_ppi_of(Some(win)), Some(150.0), "the fit counts from the last reading");
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(Read(Some(110.0))), None, false));
    assert_eq!(app.views[1].zoom, zoom, "the reading leaves the fit alone");
    assert_eq!(app.print_ppi_of(Some(win)), Some(110.0));
}

/// A zoom set as a percentage on a floating OS window that has not been read yet is not a fit,
/// even when the window recorded that zoom and center as its fit: the first reading of its display
/// keeps the percentage.
#[test]
fn a_zoom_set_before_a_floating_window_is_first_read_keeps_its_percentage() {
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    app.set_screen_ppi(Some(127.0));
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let uid = app.session.documents()[1].uid;
    let win = (1, 1);
    let body = vec2(500.0, 400.0);
    app.run("view.setZoom", json!({"zoom": 100})).unwrap();
    crate::canvas::panes::note_fit(&mut app, win, body);
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(crate::ScreenPpi::Read(Some(91.0))), Some(body), true));
    let pct = crate::state::zoom_display_percent(app.views[1].zoom, app.print_ppi_of(Some(win)));
    assert!((pct - 100.0).abs() < 1e-9, "the first reading keeps 100%: {pct}");
    assert!((app.views[1].zoom * 72.0 - 91.0).abs() < 1e-9, "an inch of the document fills an inch of its display");
}

/// A floating OS window whose view still fits it, moved between two displays read before, keeps
/// fitting it at the zoom the new density gives: the fit kept is the settled one.
#[test]
fn a_fitted_floating_window_moved_to_another_density_keeps_fitting() {
    use crate::ScreenPpi::Read;
    use craft::ui::canvas::ViewCommands;
    let mut app = app_with(2);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    app.set_screen_ppi(Some(127.0));
    app.run("window.arrange.floatInWindow", json!({})).unwrap();
    let uid = app.session.documents()[1].uid;
    let win = (1, 1);
    let body = vec2(500.0, 400.0);
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(Read(Some(91.0))), Some(body), false));
    run_view(&mut app, win, ViewCommands::FitArtboard);
    // Fitted to its window's body, as the canvas leaves a view it fits.
    app.views[1].fitted = true;
    crate::canvas::panes::note_fit(&mut app, win, body);
    let zoom = app.views[1].zoom;
    take_window_ppi(&mut app, &ctx, ((uid, 1), true), win, (Some(Read(Some(150.0))), Some(body), false));
    let v = app.views[1];
    assert_ne!(v.zoom, zoom, "the move to a denser display keeps the zoom percentage");
    assert_eq!(crate::canvas::panes::fit_of(&app, win), Some((body, v.zoom, v.center)), "and the fit kept is the settled zoom");
}

#[test]
fn a_file_dropped_on_an_inactive_floating_document_window_places_in_that_document() {
    #[derive(Debug)]
    struct DroppedPng(std::path::PathBuf, Vec<u8>);
    impl egui::DroppedFile for DroppedPng {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(self.1.clone())
        }
    }

    let img = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255u8; 16])
        .unwrap();
    let png_bytes = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let ctx = crate::testing::ui_context();
    let mut app = floating_pair(&ctx);
    assert_eq!(app.session.active_index(), Some(0));
    let drop_pos = in_noted(&app, (1, 1), craft_geom::Point::new(150.0, 100.0));

    // OS drag-and-drop onto the inactive floating document window places the PNG in doc 1.
    let dropped: egui::DroppedFileHandle = std::sync::Arc::new(DroppedPng(std::path::PathBuf::from("photo.png"), png_bytes));
    let hovered = vec![egui::HoveredFile { path: Some(std::path::PathBuf::from("photo.png")), mime: "image/png".into() }];
    let raw = |events, hovered_files, dropped_files| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
        events,
        hovered_files,
        dropped_files,
        ..Default::default()
    };
    crate::testing::app_frame(&mut app, &ctx, raw(vec![egui::Event::PointerMoved(drop_pos)], hovered, vec![]));
    crate::testing::app_frame(&mut app, &ctx, raw(vec![egui::Event::PointerMoved(drop_pos)], vec![], vec![dropped]));
    crate::testing::app_frame(&mut app, &ctx, raw(vec![], vec![], vec![]));

    assert_eq!(app.session.documents().len(), 2, "file placed in floating doc, not opened as a new tab");
    assert_eq!(app.session.active_index(), Some(1), "floating document became active");
    assert_eq!(objects(&app, 0), 1, "main document untouched");
    assert_eq!(objects(&app, 1), 2, "image placed in floating document");
}

#[test]
fn a_file_dropped_on_a_native_floating_document_window_places_and_focuses_it() {
    #[derive(Debug)]
    struct DroppedBytes(std::path::PathBuf, Vec<u8>);
    impl egui::DroppedFile for DroppedBytes {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(self.1.clone())
        }
    }

    let host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.active_index(), Some(0));

    let child_vp = host.borrow().last.expect("native floating viewport opened");
    let drop_pos = view(&app, (1, 1)).expect("floating window's view was noted").rect.center();

    let img = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255u8; 16])
        .unwrap();
    let png_bytes = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let dropped: egui::DroppedFileHandle = std::sync::Arc::new(DroppedBytes(std::path::PathBuf::from("photo.png"), png_bytes));
    let hovered = vec![egui::HoveredFile { path: Some(std::path::PathBuf::from("photo.png")), mime: "image/png".into() }];

    host.borrow_mut().focused.clear();
    let mut focused = Vec::new();
    let mut step = |app: &mut VectorcraftApp| {
        let out = run_frame(app, &ctx, vec![]);
        for (&vp, vp_out) in &out.viewport_output {
            if vp_out.commands.contains(&egui::ViewportCommand::Focus) {
                focused.push(vp);
            }
        }
    };

    host.borrow_mut().events.push(egui::Event::PointerMoved(drop_pos));
    host.borrow_mut().hovered_files = hovered;
    step(&mut app);

    host.borrow_mut().events.push(egui::Event::PointerMoved(drop_pos));
    host.borrow_mut().hovered_files.clear();
    host.borrow_mut().dropped_files.push(dropped);
    step(&mut app);

    step(&mut app);
    focused.extend(host.borrow().focused.iter().copied());

    assert_eq!(app.session.documents().len(), 2, "canvas drop opens no new document");
    assert_eq!(app.session.active_index(), Some(1), "floating document became active");
    assert_eq!(objects(&app, 0), 0, "main document untouched");
    assert_eq!(objects(&app, 1), 1, "PNG placed in floating document 1");
    assert!(focused.contains(&child_vp), "Focus command sent to child viewport {child_vp:?}: {focused:?}");
}

#[test]
fn an_svg_dropped_off_the_canvas_of_a_native_floating_document_window_opens() {
    #[derive(Debug)]
    struct DroppedBytes(std::path::PathBuf, Vec<u8>);
    impl egui::DroppedFile for DroppedBytes {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(self.1.clone())
        }
    }

    let host = native_host();
    let ctx = crate::testing::ui_context();
    ctx.set_embed_viewports(false);
    let mut app = app_with(2);
    if !WindowHost::of(&ctx).viewports_available() {
        // Wayland: the windows are inside the main window.
        return;
    }
    frame(&mut app, &ctx, vec![]);
    app.run("window.arrange.floatInWindow", json!({"index": 1})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);

    let tab = host.borrow().tab.expect("floating window drew its tab off the canvas");
    let canvas_rect = view(&app, (1, 1)).expect("floating window's view was noted").rect;
    assert!(!canvas_rect.contains(tab.center()), "drop point is off the floating canvas");

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="red"/></svg>"#;
    let dropped: egui::DroppedFileHandle = std::sync::Arc::new(DroppedBytes(std::path::PathBuf::from("art.svg"), svg.to_vec()));
    let hovered = vec![egui::HoveredFile { path: Some(std::path::PathBuf::from("art.svg")), mime: "image/svg+xml".into() }];

    host.borrow_mut().events.push(egui::Event::PointerMoved(tab.center()));
    host.borrow_mut().hovered_files = hovered;
    frame(&mut app, &ctx, vec![]);

    host.borrow_mut().events.push(egui::Event::PointerMoved(tab.center()));
    host.borrow_mut().hovered_files.clear();
    host.borrow_mut().dropped_files.push(dropped);
    frame(&mut app, &ctx, vec![]);

    frame(&mut app, &ctx, vec![]);

    assert_eq!(app.session.documents().len(), 3, "SVG dropped off the canvas opens as a new document via window_files");
    assert_eq!(app.session.active_index(), Some(2), "the opened SVG document is active");
}
