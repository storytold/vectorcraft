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

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// A press and release at `pos`, then a frame to settle.
fn click(app: &mut VectorcraftApp, ctx: &egui::Context, pos: Pos2) {
    frame(app, ctx, vec![egui::Event::PointerMoved(pos), button(pos, true)]);
    frame(app, ctx, vec![button(pos, false)]);
    frame(app, ctx, vec![]);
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
