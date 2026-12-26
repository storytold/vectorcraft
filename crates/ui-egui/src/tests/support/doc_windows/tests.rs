/// An app with `n` new 400 × 300 pt documents, the last one current.
fn app_with(n: usize) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    for _ in 0..n {
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    }
    app
}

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
