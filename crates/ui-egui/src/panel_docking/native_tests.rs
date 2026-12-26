//! Floating panels in OS windows of their own: the whole app's frames, with a stand-in for the
//! window system that runs each native window's frame with its own input.
// Clippy's test exemption doesn't cover a `cfg(all(test, …))` module's helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use egui::accesskit::Role;
use egui::{Event, Key, Pos2, Rect, ViewportCommand, ViewportId, pos2, vec2};
use vectorcraft_engine::Session;

use super::*;

const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1600.0, 1000.0));
/// Where the main window's content sits on the desktop.
const ORIGIN: Pos2 = pos2(100.0, 50.0);

struct Window {
    /// Desktop rect of its content.
    rect: Rect,
    /// The physical pixels per point of the display it is on.
    scale: f32,
    tool_window: Option<bool>,
    resizable: Option<bool>,
    events: Vec<Event>,
    /// The OS files held over it, as the OS sends them before a drop.
    hovered: Vec<egui::HoveredFile>,
    dropped: Vec<egui::DroppedFileHandle>,
    close_requested: bool,
    /// Whether the window shows on the desktop: the builder's visibility when it opened, then each
    /// `Visible` command.
    visible: bool,
    /// How many `Visible(false)` commands the window was sent.
    hides: usize,
    /// The title its builder gives it.
    title: Option<String>,
    /// The window its builder names as its owner, which Windows keeps it above.
    owner: Option<ViewportId>,
    /// The level it stands at: the one its builder last changed to or a later `WindowLevel` command set.
    level: Option<egui::WindowLevel>,
    /// Its builder as of its last frame, which the next one patches as the window system does.
    built: egui::ViewportBuilder,
    /// The main window's frame it was last drawn in.
    drawn_in: usize,
    /// Whether the OS reports the window minimized.
    minimized: bool,
    /// How many `Focus` commands the window was sent.
    focus_requests: usize,
    frames: usize,
    /// The texts its last frame drew, with their rects in the window.
    texts: Vec<(String, Rect)>,
    /// The same texts by their layout rects, each with the clip it was painted in: a text cut off by a scroll area
    /// reaches past its clip.
    clipped_texts: Vec<(String, Rect, Rect)>,
    /// The named nodes of the last access tree it gave, with their roles and their rects in the window. Their order
    /// follows their ids, which differ between builds: [`Harness::control`] finds one whatever the order.
    nodes: Vec<(Role, String, Rect)>,
}

/// The texts a frame copied.
fn copied_texts(full: &egui::FullOutput) -> impl Iterator<Item = String> + '_ {
    full.platform_output.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None })
}

struct Host {
    windows: HashMap<ViewportId, Window>,
    /// The window with the keyboard.
    focus: ViewportId,
    /// A control that takes the focus at the start of its native window's next frame.
    focus_control: Option<(ViewportId, egui::Id)>,
    time: f64,
    /// How many frames the main window ran.
    main_frames: usize,
}

impl Host {
    fn infos(&self) -> egui::ViewportIdMap<egui::ViewportInfo> {
        let info = |id: ViewportId, rect: Rect, scale: f32| egui::ViewportInfo {
            inner_rect: Some(rect),
            outer_rect: Some(rect),
            focused: Some(self.focus == id),
            native_pixels_per_point: Some(scale),
            ..Default::default()
        };
        std::iter::once((ViewportId::ROOT, info(ViewportId::ROOT, SCREEN.translate(ORIGIN.to_vec2()), 1.0)))
            .chain(self.windows.iter().map(|(id, w)| {
                let mut info = info(*id, w.rect, w.scale);
                info.minimized = Some(w.minimized);
                if w.close_requested {
                    info.events.push(egui::ViewportEvent::Close);
                }
                (*id, info)
            }))
            .collect()
    }

    fn apply(&mut self, full: &egui::FullOutput) {
        for (id, output) in &full.viewport_output {
            for command in &output.commands {
                let Some(window) = self.windows.get_mut(id) else { continue };
                match command {
                    ViewportCommand::OuterPosition(pos) => window.rect = Rect::from_min_size(*pos, window.rect.size()),
                    ViewportCommand::InnerSize(size) => window.rect = Rect::from_min_size(window.rect.min, *size),
                    ViewportCommand::CancelClose => window.close_requested = false,
                    ViewportCommand::Visible(visible) => {
                        window.visible = *visible;
                        window.hides += usize::from(!*visible);
                    }
                    ViewportCommand::WindowLevel(level) => window.level = Some(*level),
                    ViewportCommand::Focus => window.focus_requests += 1,
                    _ => {}
                }
            }
        }
    }

    /// One native window's frame.
    fn render(host: &RefCell<Self>, ctx: &egui::Context, mut viewport: egui::ImmediateViewport<'_>) {
        let id = viewport.ids.this;
        let input = {
            let mut host = host.borrow_mut();
            let main_frames = host.main_frames;
            let builder = &viewport.builder;
            let rect = Rect::from_min_size(builder.position.unwrap_or_default(), builder.inner_size.unwrap_or(vec2(300.0, 200.0)));
            host.windows.entry(id).or_insert_with(|| Window {
                rect,
                scale: 1.0,
                tool_window: builder.tool_window,
                resizable: builder.resizable,
                events: Vec::new(),
                hovered: Vec::new(),
                dropped: Vec::new(),
                close_requested: false,
                visible: builder.visible != Some(false),
                hides: 0,
                title: builder.title.clone(),
                owner: builder.owner,
                level: builder.window_level,
                built: builder.clone(),
                drawn_in: main_frames,
                minimized: false,
                focus_requests: 0,
                frames: 0,
                texts: Vec::new(),
                clipped_texts: Vec::new(),
                nodes: Vec::new(),
            });
            let viewports = host.infos();
            let (time, focused) = (host.time, host.focus == id);
            let Some(window) = host.windows.get_mut(&id) else { return };
            window.frames += 1;
            window.tool_window = builder.tool_window;
            window.resizable = builder.resizable;
            window.title = builder.title.clone().or(window.title.take());
            // A main frame that did not draw the window closed it, and a builder change can make it anew. A new window
            // stands at its builder's level. `patch` counts a changed owner only when the tests run on Windows.
            let reopened = window.drawn_in + 1 < main_frames || window.owner != builder.owner;
            let (commands, recreated) = window.built.patch(builder.clone());
            if reopened || recreated {
                window.built = builder.clone();
                window.level = builder.window_level;
            }
            for command in commands {
                if let ViewportCommand::WindowLevel(level) = command {
                    window.level = Some(level);
                }
            }
            window.drawn_in = main_frames;
            window.owner = builder.owner;
            egui::RawInput {
                viewport_id: id,
                viewports,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window.rect.size())),
                events: std::mem::take(&mut window.events),
                hovered_files: std::mem::take(&mut window.hovered),
                dropped_files: std::mem::take(&mut window.dropped),
                focused,
                time: Some(time),
                ..Default::default()
            }
        };
        let control = host.borrow_mut().focus_control.take_if(|(window, _)| *window == id);
        let mut full = ctx.run_ui(input, |ui| {
            if let Some((_, control)) = control {
                ui.memory_mut(|m| m.request_focus(control));
            }
            (viewport.viewport_ui_cb)(ui);
        });
        full.textures_delta.clear();
        let shown: Vec<(String, Rect)> = crate::tests_labels::text_shapes(&full)
            .into_iter()
            .map(|(t, transform)| (t.galley.text().to_string(), transform * t.visual_bounding_rect()))
            .collect();
        let clipped = crate::tests_labels::painted_shapes(&full.shapes)
            .into_iter()
            .filter_map(|(shape, transform, clip)| match shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), transform * t.galley.rect.translate(t.pos.to_vec2()), clip)),
                _ => None,
            })
            .collect();
        let nodes = full.platform_output.accesskit_update.as_ref().map_or_else(Vec::new, |update| {
            let rect = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
            update.nodes.iter().filter_map(|(_, node)| Some((node.role(), node.label()?.to_string(), rect(node.bounds()?)))).collect()
        });
        let mut host = host.borrow_mut();
        if let Some(window) = host.windows.get_mut(&id) {
            window.texts = shown;
            window.clipped_texts = clipped;
            if !nodes.is_empty() {
                window.nodes = nodes;
            }
        }
        host.apply(&full);
    }
}

pub(crate) struct Harness {
    pub(crate) app: VectorcraftApp,
    ctx: egui::Context,
    host: Rc<RefCell<Host>>,
}

impl Harness {
    pub(crate) fn new() -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let mut h = Self::with_app(app);
        h.frames(3);
        h
    }

    fn with_app(app: VectorcraftApp) -> Self {
        let host = Rc::new(RefCell::new(Host { windows: HashMap::new(), focus: ViewportId::ROOT, focus_control: None, time: 0.0, main_frames: 0 }));
        let shared = host.clone();
        egui::Context::set_immediate_viewport_renderer(move |ctx, viewport| Host::render(&shared, ctx, viewport));
        let ctx = crate::testing::ui_context();
        ctx.set_embed_viewports(false);
        Self { app, ctx, host }
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.main_frame(events);
    }

    /// One frame with `events` in the main window: the main window's output.
    fn main_frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        let (viewports, focused, time) = {
            let mut host = self.host.borrow_mut();
            host.time += 0.05;
            host.main_frames += 1;
            (host.infos(), host.focus == ViewportId::ROOT, host.time)
        };
        let input = egui::RawInput { time: Some(time), events, screen_rect: Some(SCREEN), viewports, focused, ..Default::default() };
        let full = crate::testing::app_frame(&mut self.app, &self.ctx, input);
        self.host.borrow_mut().apply(&full);
        full
    }

    pub(crate) fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    /// The viewport of the floating window holding `panel`.
    fn viewport(&self, panel: &str) -> ViewportId {
        window_viewport(&self.app, panel).expect("the panel floats in a window of its own")
    }

    /// The rect, in the native window `viewport`, of the one node of its access tree with `role` named `name`: a panel
    /// can give a field and the list it fills the same name. The context has accessibility on.
    fn control(&self, viewport: ViewportId, role: Role, name: &str) -> Rect {
        let host = self.host.borrow();
        let named: Vec<(Role, Rect)> =
            host.windows[&viewport].nodes.iter().filter(|(_, n, _)| n == name).map(|(role, _, rect)| (*role, *rect)).collect();
        let found: Vec<Rect> = named.iter().filter(|(r, _)| *r == role).map(|(_, rect)| *rect).collect();
        assert_eq!(found.len(), 1, "the window shows one {role:?} named {name:?}; the nodes with that name: {named:?}");
        found[0]
    }

    /// Float `panel` into a native window and give that window the keyboard.
    pub(crate) fn float(&mut self, panel: &str) -> ViewportId {
        self.app.run("window.panel.float", json!({"panel": panel, "x": 200, "y": 200})).unwrap();
        self.frames(3);
        let viewport = self.viewport(panel);
        assert!(self.host.borrow().windows.get(&viewport).is_some_and(|w| w.frames > 0), "{panel} opened an OS window");
        self.host.borrow_mut().focus = viewport;
        viewport
    }

    /// Float the current document into a native window and give that window the keyboard.
    pub(crate) fn float_document(&mut self) -> ViewportId {
        let before: Vec<ViewportId> = self.host.borrow().windows.keys().copied().collect();
        self.app.run("window.arrange.floatInWindow", json!({})).unwrap();
        self.frames(3);
        let opened = self.host.borrow().windows.keys().copied().find(|id| !before.contains(id));
        let viewport = opened.expect("the document opened an OS window");
        self.host.borrow_mut().focus = viewport;
        viewport
    }

    /// The app's context, outside its frames.
    pub(crate) fn ctx(&self) -> egui::Context {
        self.ctx.clone()
    }

    /// One frame with `events` sent to the window `viewport`: the main window's output.
    pub(crate) fn events_in(&mut self, viewport: ViewportId, events: Vec<Event>) -> egui::FullOutput {
        if viewport == ViewportId::ROOT { self.main_frame(events) } else { frame_in(self, viewport, events) }
    }

    /// Gives the window `viewport` the keyboard, which brings it to the front.
    pub(crate) fn focus_window(&mut self, viewport: ViewportId) {
        self.host.borrow_mut().focus = viewport;
    }

    /// Puts the native window `viewport` at `rect`, in its own points, on a display with `scale` pixels per point.
    pub(crate) fn place(&mut self, viewport: ViewportId, rect: Rect, scale: f32) {
        let mut host = self.host.borrow_mut();
        let window = host.windows.get_mut(&viewport).expect("the window is open");
        (window.rect, window.scale) = (rect, scale);
    }

    /// Minimizes the native window `viewport`.
    pub(crate) fn minimize(&mut self, viewport: ViewportId) {
        self.host.borrow_mut().windows.get_mut(&viewport).expect("the window is open").minimized = true;
    }

    /// Takes the closed native window `viewport` off the desktop.
    pub(crate) fn forget(&mut self, viewport: ViewportId) {
        self.host.borrow_mut().windows.remove(&viewport).expect("the window was open");
    }

    /// Where the content of the window `viewport` starts on the desktop, in its own points, and its pixels per point.
    fn origin(&self, viewport: ViewportId) -> (Pos2, f32) {
        if viewport == ViewportId::ROOT {
            return (ORIGIN, 1.0);
        }
        let host = self.host.borrow();
        let window = &host.windows[&viewport];
        (window.rect.min, window.scale)
    }

    /// The desktop pixel at the point `at` of the window `viewport`.
    pub(crate) fn pixel_at(&self, viewport: ViewportId, at: Pos2) -> Pos2 {
        let (min, scale) = self.origin(viewport);
        (min + at.to_vec2()) * scale
    }

    /// The desktop pixel `pixel` in the points of the window `viewport`.
    pub(crate) fn point_in(&self, viewport: ViewportId, pixel: Pos2) -> Pos2 {
        let (min, scale) = self.origin(viewport);
        pixel / scale - min.to_vec2()
    }

    /// One frame with the focus on `control` in the window `viewport`.
    pub(crate) fn focus_in(&mut self, viewport: ViewportId, control: egui::Id) {
        if viewport == ViewportId::ROOT {
            self.ctx.memory_mut(|m| m.request_focus(control));
        } else {
            self.host.borrow_mut().focus_control = Some((viewport, control));
        }
        self.frame(vec![]);
    }

    /// Press and release `key` in the window `viewport`, with the text a letter types, then let
    /// the main window run.
    pub(crate) fn key_in(&mut self, viewport: ViewportId, key: Key) {
        let letter = key.name().len() == 1 && key.name().chars().all(|c| c.is_ascii_alphabetic());
        for pressed in [true, false] {
            let mut events = vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() }];
            if pressed && letter {
                events.push(Event::Text(key.name().to_lowercase()));
            }
            if let Some(window) = self.host.borrow_mut().windows.get_mut(&viewport) {
                window.events.extend(events);
            }
            self.frame(vec![]);
        }
        self.frames(2);
    }

    fn objects(&self) -> usize {
        self.app.session.active().map_or(0, |d| d.doc.selectable_art().len())
    }
}

#[derive(Debug)]
struct MockDrop(Vec<u8>);

impl egui::DroppedFile for MockDrop {
    fn path(&self) -> &std::path::Path {
        std::path::Path::new("")
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone())
    }
}

/// A floating palette's OS window asks for the tool-window style and stays resizable, at the rect it was floated at,
/// until it docks again.
#[test]
fn floating_palettes_request_tool_window_style_and_keep_their_geometry() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches", "x": 240, "y": 160, "width": 320, "height": 360})).unwrap();
    h.frames(3);
    let viewport = h.viewport("swatches");
    let rect = {
        let host = h.host.borrow();
        let window = &host.windows[&viewport];
        assert_eq!(window.tool_window, Some(true));
        assert_ne!(window.resizable, Some(false));
        assert_eq!(window.rect, Rect::from_min_size(ORIGIN + vec2(240.0, 160.0), vec2(320.0, 360.0)));
        window.rect
    };
    h.frames(3);
    assert_eq!(h.host.borrow().windows[&viewport].rect, rect);
    h.app.run("window.panel.dock", json!({"panel": "swatches"})).unwrap();
    h.frames(3);
    assert!(layout_of(&h.app.ui).floating.iter().all(|window| !window.panels().any(|panel| panel == "swatches")));
}

/// `ui.screenshot`'s `viewport` aims the capture, and its focus, at the window it names: the main window, a floating
/// panel's OS window by the id of a panel in it, or the Preferences window's. A window that is not open is an error.
#[test]
fn a_screenshot_captures_the_window_its_viewport_names() {
    let shot = |h: &mut Harness, params: serde_json::Value| {
        let (req, _) = craft::automation::ControlRequest::new("ui.screenshot", params);
        crate::control::handle(&mut h.app, &h.ctx, &req)
    };
    let aimed_at = |reply: craft::automation::Reply| match reply {
        craft::automation::Reply::Screenshot { viewport, .. } => viewport,
        craft::automation::Reply::Done(r) => panic!("the capture was refused: {r}"),
        _ => panic!("a screenshot reply"),
    };
    let refused = |reply: craft::automation::Reply| match reply {
        craft::automation::Reply::Done(r) => {
            assert_eq!(r["ok"], false, "{r}");
            r["error"].as_str().unwrap_or_default().to_string()
        }
        _ => panic!("the capture was admitted"),
    };
    let mut h = Harness::new();
    let swatches = h.float("swatches");
    assert_eq!(aimed_at(shot(&mut h, json!({"focus": false}))), ViewportId::ROOT, "the main window by default");
    assert_eq!(aimed_at(shot(&mut h, json!({"viewport": "main", "focus": false}))), ViewportId::ROOT);
    assert_eq!(aimed_at(shot(&mut h, json!({"viewport": "swatches", "focus": false}))), swatches, "the floating panel's window");
    // The focus goes to the window that is captured.
    let asked = |h: &Harness| h.host.borrow().windows[&swatches].focus_requests;
    let before = asked(&h);
    assert_eq!(aimed_at(shot(&mut h, json!({"viewport": "swatches"}))), swatches);
    let full = h.main_frame(vec![]);
    assert_eq!(asked(&h), before + 1, "the panel's window takes the focus");
    let root = full.viewport_output.get(&ViewportId::ROOT).map_or(&[][..], |o| &o.commands[..]);
    assert!(!root.iter().any(|c| matches!(c, ViewportCommand::Focus)), "the main window does not");
    for (params, key) in [
        (json!({"viewport": "layers"}), "layers"),
        (json!({"viewport": "preferences"}), "preferences"),
        (json!({"viewport": "no such window"}), "no such window"),
    ] {
        let error = refused(shot(&mut h, params.clone()));
        assert!(error.contains(&format!("`{key}`")), "{params}: {error}");
    }
    for value in [json!(null), json!(1), json!(false), json!([]), json!({})] {
        assert!(refused(shot(&mut h, json!({"viewport": value}))).contains("`viewport`"), "a name that is not a string");
    }
    crate::prefs_dialog::open(&mut h.app, None);
    h.frames(3);
    let prefs = aimed_at(shot(&mut h, json!({"viewport": "preferences", "focus": false})));
    assert_ne!(prefs, ViewportId::ROOT, "the Preferences window shows in a window of its own");
    assert!(h.host.borrow().windows.get(&prefs).is_some_and(|w| w.frames > 0), "the capture is aimed at the window it drew in");
}

/// A capture queued with a window's open command waits for its first draw. Closing it or reaching the
/// request deadline during that wait answers an error and lets the next request run.
#[test]
fn screenshots_wait_for_new_windows_to_draw() {
    #[derive(Debug)]
    enum Finish {
        Draw,
        Close,
        Expire,
    }
    for panel in ["preferences", "swatches"] {
        for finish in [Finish::Draw, Finish::Close, Finish::Expire] {
            let mut h = Harness::new();
            let (tx, rx) = std::sync::mpsc::channel();
            h.app = h.app.with_control(rx);
            let (command, params) =
                if panel == "preferences" { ("edit.preferences", json!({})) } else { ("window.panel.float", json!({"panel": panel})) };
            let (open, opened) = craft::automation::ControlRequest::new("ui.menu.invoke", json!({"command": command, "params": params}));
            tx.send(open).unwrap();
            let (shot, captured) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": panel}));
            tx.send(shot).unwrap();
            let (next, continued) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
            tx.send(next).unwrap();
            h.app.run_control(&h.ctx);
            assert_eq!(opened.try_recv().unwrap()["ok"], true, "{panel}");
            assert!(captured.try_recv().is_err(), "{panel}: wait for the first draw");
            assert!(continued.try_recv().is_err(), "queue order is preserved");
            assert!(h.app.deferred_control.is_some(), "{panel}: the capture waits in the queue");
            match finish {
                Finish::Draw => {
                    h.frames(3);
                    let viewport = crate::control::screenshot_viewport(&h.app, &json!({"viewport": panel})).unwrap().unwrap();
                    assert_ne!(viewport, ViewportId::ROOT, "{panel}: a window of its own");
                    assert!(h.host.borrow().windows[&viewport].focus_requests > 0, "{panel}: capture targets the drawn window");
                }
                Finish::Close => {
                    if panel == "preferences" {
                        crate::prefs_dialog::cancel(&mut h.app);
                    } else {
                        h.app.run("window.panel.dock", json!({"panel": panel})).unwrap();
                    }
                    h.app.run_control(&h.ctx);
                    let reply = captured.try_recv().unwrap();
                    assert_eq!(reply["ok"], false, "{reply}");
                    assert!(reply["error"].as_str().unwrap().contains("window is open"), "{reply}");
                }
                Finish::Expire => {
                    h.app.deferred_control.as_mut().unwrap().deadline = Some(h.app.instant());
                    h.app.run_control(&h.ctx);
                    let reply = captured.try_recv().unwrap();
                    assert_eq!(reply["ok"], false, "{reply}");
                    assert_eq!(reply["error"], craft::automation::control::expired_error(), "{reply}");
                }
            }
            assert!(h.app.deferred_control.is_none(), "{panel}: {finish:?} ends the wait");
            assert_eq!(continued.try_recv().unwrap()["ok"], true, "the queue continues after {finish:?}");
        }
    }
}

/// A hidden main window must ask the host for a UI pass before a newly opened target can
/// report its viewport. Repaints alone run only the control logic while hidden.
#[test]
fn screenshots_waiting_for_first_draw_paint_while_main_window_is_hidden() {
    for panel in ["preferences", "swatches"] {
        for hidden in ["minimized", "occluded"] {
            let mut h = Harness::new();
            let (tx, rx) = std::sync::mpsc::channel();
            h.app = h.app.with_control(rx);
            let (command, params) =
                if panel == "preferences" { ("edit.preferences", json!({})) } else { ("window.panel.float", json!({"panel": panel})) };
            let (open, opened) = craft::automation::ControlRequest::new("ui.menu.invoke", json!({"command": command, "params": params}));
            let (shot, captured) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": panel}));
            assert!(shot.deadline.is_none());
            let (next, continued) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
            tx.send(open).unwrap();
            tx.send(shot).unwrap();
            tx.send(next).unwrap();
            let mut input = egui::RawInput { screen_rect: Some(SCREEN), ..Default::default() };
            let root = input.viewports.get_mut(&ViewportId::ROOT).unwrap();
            root.minimized = Some(hidden == "minimized");
            root.occluded = Some(hidden == "occluded");
            // The host initially runs only logic. Repeat it to cover a held request as well as
            // admission; each iteration must be able to wake a hidden window's UI.
            for _ in 0..2 {
                let full = h.ctx.run_ui(input.clone(), |_| h.app.run_control(&h.ctx));
                assert!(
                    full.viewport_output[&ViewportId::ROOT].commands.iter().any(|cmd| matches!(cmd, ViewportCommand::RequestPaintWhileHidden)),
                    "{panel}, {hidden}: first-draw wait must wake the UI"
                );
                assert!(h.app.deferred_control.is_some());
                assert!(captured.try_recv().is_err());
                assert!(continued.try_recv().is_err(), "queue order is preserved");
            }
            assert_eq!(opened.try_recv().unwrap()["ok"], true);
            // Honor the host request: draw the UI with the main window still hidden.
            for _ in 0..3 {
                crate::testing::app_frame(&mut h.app, &h.ctx, input.clone());
            }
            let viewport = crate::control::screenshot_viewport(&h.app, &json!({"viewport": panel})).unwrap().unwrap();
            assert_ne!(viewport, ViewportId::ROOT);
            assert!(h.host.borrow().windows[&viewport].focus_requests > 0, "capture targets the newly drawn window");
            assert!(h.app.deferred_control.is_none());
            assert_eq!(continued.try_recv().unwrap()["ok"], true, "the queue continues without a deadline");
        }
    }
}

/// Hidden floating panels fail immediately, including when hidden during a first-draw wait, so a
/// later request can restore the panels even when the capture has no deadline.
#[test]
fn hidden_floating_screenshots_do_not_block_the_control_queue() {
    for hide in ["tab", "shift-tab", "presentation", "full-screen"] {
        for waiting in [false, true] {
            let mut h = Harness::new();
            h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            h.app = h.app.with_control(rx);
            let (shot, captured) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": "swatches"}));
            assert!(shot.deadline.is_none());
            let mut shot = Some(shot);
            if waiting {
                tx.send(shot.take().unwrap()).unwrap();
                h.app.run_control(&h.ctx);
                assert!(h.app.deferred_control.is_some(), "the visible window awaits its first draw");
            } else {
                h.frames(3);
            }
            if matches!(hide, "presentation" | "full-screen") {
                h.app.ui.screen_mode = if hide == "presentation" { 3 } else { 2 };
            } else {
                let toggle = if hide == "tab" { ChromeToggle::Panels } else { ChromeToggle::PanelsKeepTools };
                request_chrome_toggle(&h.ctx, ViewportId::ROOT, toggle);
            }
            h.frame(vec![]);
            if let Some(shot) = shot {
                tx.send(shot).unwrap();
            }
            assert_eq!(floating_window_shown(&h.app, "swatches"), Some(false), "{hide}: the shell hides the floating window");
            assert!(floating_window(layout_of(&h.app.ui), "swatches").is_some(), "the saved layout still contains the panel");
            let (command, params) = match hide {
                "presentation" => ("view.presentation", json!({})),
                "full-screen" => ("view.screenMode", json!({"mode": 0})),
                _ => ("window.panel", json!({"panel": "swatches"})),
            };
            let (show, shown) = craft::automation::ControlRequest::new("ui.menu.invoke", json!({"command": command, "params": params}));
            tx.send(show).unwrap();
            h.app.run_control(&h.ctx);
            let reply = captured.try_recv().expect("a hidden target must fail without waiting for a deadline");
            assert_eq!(reply["ok"], false, "{hide}: {reply}");
            assert!(reply["error"].as_str().unwrap().contains("hidden"), "{reply}");
            assert_eq!(shown.try_recv().unwrap()["ok"], true, "the command behind the capture runs");
            assert!(h.app.deferred_control.is_none());
            h.frames(3);
            assert!(
                crate::control::screenshot_viewport(&h.app, &json!({"viewport": "swatches"})).unwrap().is_some(),
                "the restored window can be captured"
            );
        }
    }
}

/// A mode change queued before a capture refreshes the shell before it accepts or rejects the
/// target. Closing the target or expiring the request during that wait also releases the queue.
#[test]
fn screenshots_refresh_visibility_after_screen_mode_changes() {
    for (before, after) in [(2, 0), (2, 1), (3, 0), (0, 2), (2, 3)] {
        for finish in ["draw", "close", "expire"] {
            let mut h = Harness::new();
            let viewport = h.float("swatches");
            h.app.run("view.screenMode", json!({"mode": before})).unwrap();
            h.frames(3);
            let (tx, rx) = std::sync::mpsc::channel();
            h.app = h.app.with_control(rx);
            let (change, changed) =
                craft::automation::ControlRequest::new("ui.menu.invoke", json!({"command": "view.screenMode", "params": {"mode": after}}));
            let (shot, captured) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": "swatches"}));
            let (next, continued) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
            tx.send(change).unwrap();
            tx.send(shot).unwrap();
            tx.send(next).unwrap();
            h.app.run_control(&h.ctx);
            assert_eq!(changed.try_recv().unwrap()["ok"], true);
            assert!(h.app.deferred_control.is_some(), "{before} to {after}: refresh the shell first");
            assert!(captured.try_recv().is_err());
            assert!(continued.try_recv().is_err());
            let focused = h.host.borrow().windows[&viewport].focus_requests;
            match finish {
                "close" => {
                    h.app.run("window.panel.dock", json!({"panel": "swatches"})).unwrap();
                }
                "expire" => h.app.deferred_control.as_mut().unwrap().deadline = Some(h.app.instant()),
                _ => h.frames(3),
            }
            h.app.run_control(&h.ctx);
            if finish == "draw" && after < 2 {
                assert!(h.host.borrow().windows[&viewport].focus_requests > focused, "the restored window is captured");
            } else {
                let reply = captured.try_recv().expect("an unavailable target must release the queue");
                assert_eq!(reply["ok"], false, "{reply}");
                let expected = match finish {
                    "close" => "window is open".to_owned(),
                    "expire" => craft::automation::control::expired_error(),
                    _ => "hidden".to_owned(),
                };
                assert!(reply["error"].as_str().unwrap().contains(&expected), "{reply}");
                assert_eq!(h.host.borrow().windows[&viewport].focus_requests, focused, "a refused capture does not focus");
            }
            assert!(h.app.deferred_control.is_none());
            assert_eq!(continued.try_recv().unwrap()["ok"], true, "{before} to {after}, {finish}");
        }
    }
}

/// Tab visibility commands and panel restoration apply in the next shell pass, even when the
/// screen mode stays the same. A capture waits for that pass and still releases the queue on error.
#[test]
fn screenshots_wait_for_queued_panel_visibility_changes() {
    for (command, restore) in
        [("window.dock", false), ("window.dock", true), ("window.panels", false), ("window.panels", true), ("window.panel", true)]
    {
        for finish in ["draw", "close", "expire"] {
            let mut h = Harness::new();
            let viewport = h.float("swatches");
            if restore {
                let hide = if command == "window.panel" { "window.dock" } else { command };
                h.app.run(hide, json!({})).unwrap();
                h.frames(3);
                assert_eq!(floating_window_shown(&h.app, "swatches"), Some(false));
            }
            let (tx, rx) = std::sync::mpsc::channel();
            h.app = h.app.with_control(rx);
            let params = if command == "window.panel" { json!({"panel": "swatches"}) } else { json!({}) };
            let (change, changed) = craft::automation::ControlRequest::new("ui.menu.invoke", json!({"command": command, "params": params}));
            let (shot, captured) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": "swatches"}));
            let (next, continued) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
            tx.send(change).unwrap();
            tx.send(shot).unwrap();
            tx.send(next).unwrap();
            h.app.run_control(&h.ctx);
            assert_eq!(changed.try_recv().unwrap()["ok"], true);
            assert!(h.app.deferred_control.is_some(), "{command}: wait for the queued shell toggle");
            assert!(captured.try_recv().is_err());
            assert!(continued.try_recv().is_err());
            match finish {
                "close" => {
                    h.app.run("window.panel.dock", json!({"panel": "swatches"})).unwrap();
                }
                "expire" => h.app.deferred_control.as_mut().unwrap().deadline = Some(h.app.instant()),
                _ => h.frames(3),
            }
            h.app.run_control(&h.ctx);
            if finish == "draw" && restore {
                assert_eq!(crate::control::screenshot_viewport(&h.app, &json!({"viewport": "swatches"})).unwrap(), Some(viewport));
                assert!(h.host.borrow().windows[&viewport].focus_requests > 0);
            } else {
                let reply = captured.try_recv().expect("a refused capture releases the queue");
                assert_eq!(reply["ok"], false, "{reply}");
                let expected = match finish {
                    "close" => "window is open".to_owned(),
                    "expire" => craft::automation::control::expired_error(),
                    _ => "hidden".to_owned(),
                };
                assert!(reply["error"].as_str().unwrap().contains(&expected), "{reply}");
            }
            assert!(h.app.deferred_control.is_none());
            assert_eq!(continued.try_recv().unwrap()["ok"], true, "{command}, {restore}, {finish}");
        }
    }
}

/// A confined caller can capture a loaded library using the panel id returned by `ui.docking`,
/// both before and after its first draw. A missing id fails without focusing a window.
#[test]
fn screenshots_resolve_concealed_library_panel_ids() {
    for drawn in [false, true] {
        let mut h = Harness::new();
        let fixtures = crate::tests_folder::Folder::new("screenshot-library");
        let path = fixtures.as_path().join("palette.gpl");
        std::fs::write(&path, "GIMP Palette\nName: Capture\n255 0 0 Red\n").unwrap();
        let opened = h.app.run("window.swatchLibrary.other", json!({"path": path})).unwrap();
        let panel = opened["panel"].as_str().unwrap().to_owned();
        h.app.run("window.panel.float", json!({"panel": panel})).unwrap();
        if drawn {
            h.frames(3);
        }
        assert_eq!(
            crate::control::screenshot_viewport(&h.app, &json!({"viewport": panel})).unwrap(),
            drawn.then(|| h.viewport(&panel)),
            "an unconfined caller keeps the full library id"
        );
        let root = crate::tests_folder::Folder::new("screenshot-library-roots");
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
        h.app = h.app.with_automation_roots(roots);
        let (inspect, _) = craft::automation::ControlRequest::new("ui.docking", json!({}));
        let docking = h.app.with_control_origin(|app| crate::control::handle(app, &h.ctx, &inspect)).unwrap();
        let craft::automation::Reply::Done(docking) = docking else { panic!("docking reply") };
        let shown = "library:swatches:loaded/palette.gpl";
        assert!(docking.to_string().contains(shown), "{docking}");
        assert!(!docking.to_string().contains(path.to_str().unwrap()), "the path stays concealed");
        let (tx, rx) = std::sync::mpsc::channel();
        h.app = h.app.with_control(rx);
        let (shot, captured) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": shown}));
        tx.send(shot).unwrap();
        h.app.run_control(&h.ctx);
        assert!(captured.try_recv().is_err(), "the named window must be accepted or await its first draw");
        assert_eq!(h.app.deferred_control.is_some(), !drawn);
        h.frames(3);
        let viewport = h.viewport(&panel);
        let focused = h.host.borrow().windows[&viewport].focus_requests;
        assert!(focused > 0, "capture focuses the library's window");
        assert!(h.app.deferred_control.is_none());
        let (bad, refused) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": format!("{shown}.missing")}));
        let (next, continued) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
        tx.send(bad).unwrap();
        tx.send(next).unwrap();
        h.app.run_control(&h.ctx);
        let reply = refused.try_recv().unwrap();
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["error"].as_str().unwrap().contains("window is open"), "{reply}");
        assert_eq!(continued.try_recv().unwrap()["ok"], true);
        h.frames(2);
        assert_eq!(h.host.borrow().windows[&viewport].focus_requests, focused);
    }
}

/// Shift+Tab keeps floating tool rails; Tab hides them too.
#[test]
fn screenshots_allow_floating_tool_rails_while_panels_are_hidden() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": crate::toolbar::TOOLS})).unwrap();
    h.frames(3);
    request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
    h.frames(3);
    let viewport = h.viewport(crate::toolbar::TOOLS);
    assert_eq!(crate::control::screenshot_viewport(&h.app, &json!({"viewport": crate::toolbar::TOOLS})).unwrap(), Some(viewport));
    request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::ShowPanels);
    h.frames(3);
    request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::Panels);
    h.frames(3);
    assert!(crate::control::screenshot_viewport(&h.app, &json!({"viewport": crate::toolbar::TOOLS})).is_err(), "Tab hides the tool rail too");
}

/// A floating panel embedded in the main window will never report a separate viewport.
#[test]
fn screenshots_of_embedded_floating_panels_do_not_wait_for_a_viewport() {
    let mut h = Harness::new();
    h.ctx.set_embed_viewports(true);
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    h.frames(3);
    assert!(window_viewport(&h.app, "swatches").is_none());
    let (tx, rx) = std::sync::mpsc::channel();
    h.app = h.app.with_control(rx);
    let (shot, captured) = craft::automation::ControlRequest::new("ui.screenshot", json!({"viewport": "swatches"}));
    let (next, continued) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
    tx.send(shot).unwrap();
    tx.send(next).unwrap();
    h.app.run_control(&h.ctx);
    let reply = captured.try_recv().expect("an embedded panel cannot acquire a separate viewport");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("no separate window"), "{reply}");
    assert_eq!(continued.try_recv().unwrap()["ok"], true);
    assert!(h.app.deferred_control.is_none());
}

/// `window.panel.float` with a rect moves an OS window the panel already has, in each of the modes
/// (a panel, its group, its column); a missing `x`/`y` or size keeps the window's own.
#[test]
fn an_explicit_float_command_updates_an_existing_native_windows_geometry() {
    for mode in [json!({}), json!({"group": true}), json!({"column": true})] {
        let mut h = Harness::new();
        h.app.run("window.panel.float", json!({"panel": "swatches", "x": 240, "y": 160, "width": 320, "height": 360})).unwrap();
        h.frames(3);
        let viewport = h.viewport("swatches");
        assert_eq!(h.host.borrow().windows[&viewport].rect, Rect::from_min_size(ORIGIN + vec2(240.0, 160.0), vec2(320.0, 360.0)));
        let mut params = json!({"panel": "swatches", "x": 280, "y": 190, "width": 350, "height": 390});
        params.as_object_mut().unwrap().extend(mode.as_object().unwrap().clone());
        h.app.run("window.panel.float", params).unwrap();
        h.frames(3);
        assert_eq!(h.viewport("swatches"), viewport);
        assert_eq!(h.host.borrow().windows[&viewport].rect, Rect::from_min_size(ORIGIN + vec2(280.0, 190.0), vec2(350.0, 390.0)));
        let moved = Rect::from_min_size(pos2(-500.0, 120.0), vec2(380.0, 410.0));
        h.host.borrow_mut().windows.get_mut(&viewport).unwrap().rect = moved;
        h.frames(3);
        let mut params = json!({"panel": "swatches", "width": 400});
        params.as_object_mut().unwrap().extend(mode.as_object().unwrap().clone());
        h.app.run("window.panel.float", params).unwrap();
        h.frames(3);
        let resized = Rect::from_min_size(moved.min, vec2(400.0, moved.height()));
        assert_eq!(h.host.borrow().windows[&viewport].rect, resized);
        let mut params = json!({"panel": "swatches"});
        params.as_object_mut().unwrap().extend(mode.as_object().unwrap().clone());
        h.app.run("window.panel.float", params).unwrap();
        h.frames(3);
        assert_eq!(h.host.borrow().windows[&viewport].rect, resized);
    }
}

/// Swatches and Color as tabs of one native window, with its OS window drawn.
fn native_tab_group(h: &mut Harness) -> ViewportId {
    let viewport = h.float("swatches");
    h.app.run("window.panel.float", json!({"panel": "color", "onto": "swatches"})).unwrap();
    h.frames(3);
    assert_eq!(h.viewport("color"), viewport);
    viewport
}

#[test]
fn a_group_float_of_a_tab_group_resizes_its_native_window() {
    let mut h = Harness::new();
    let viewport = native_tab_group(&mut h);
    let id = floating_window(layout_of(&h.app.ui), "swatches").unwrap().id;
    let before = h.host.borrow().windows[&viewport].rect;
    h.app.run("window.panel.float", json!({"panel": "swatches", "group": true, "width": 400})).unwrap();
    h.frames(3);
    assert_eq!(floating_window(layout_of(&h.app.ui), "swatches").unwrap().id, id);
    assert_eq!(h.viewport("color"), viewport);
    assert_eq!(h.host.borrow().windows[&viewport].rect, Rect::from_min_size(before.min, vec2(400.0, before.height())));
}

#[test]
fn home_hides_floating_tools_and_restores_their_placement() {
    let mut h = Harness::new();
    let tools = h.float("tools");
    let swatches = h.float("swatches");
    let placement = floating_window(layout_of(&h.app.ui), "tools").unwrap().rect;
    let before = h.host.borrow().windows[&tools].rect;

    h.app.run("app.home", json!({})).unwrap();
    let home = h.main_frame(vec![]);
    assert!(!home.viewport_output.contains_key(&tools));
    assert!(home.viewport_output.contains_key(&swatches));
    assert!(matches!(
        crate::control::screenshot_viewport(&h.app, &json!({"viewport": "tools"})),
        Err(message) if message.contains("the `tools` window is hidden")
    ));
    assert_eq!(floating_window(layout_of(&h.app.ui), "tools").unwrap().rect, placement);
    let saved = toml::to_string(&crate::settings::from_app(&h.app)).unwrap();
    h.host.borrow_mut().windows.remove(&tools);

    h.app.run("file.new", json!({})).unwrap();
    let editor = h.main_frame(vec![]);
    assert!(editor.viewport_output.contains_key(&tools));
    assert_eq!(h.host.borrow().windows[&tools].rect, before);

    h.app.run("file.close", json!({})).unwrap();
    h.app.run("file.close", json!({})).unwrap();
    assert!(h.app.session.documents().is_empty());
    assert!(!h.main_frame(vec![]).viewport_output.contains_key(&tools));
    h.app.session.prefs.show_home_screen = false;
    assert!(h.main_frame(vec![]).viewport_output.contains_key(&tools));

    let settings: crate::settings::AppSettings = toml::from_str(&saved).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui = settings.ui.sanitized();
    crate::prefs_dialog::restore(&mut app);
    let mut restarted = Harness::with_app(app);
    restarted.frame(vec![]);
    assert!(crate::menus::home_showing(&restarted.app));
    assert!(window_viewport(&restarted.app, "tools").is_none());
    assert_eq!(floating_window(layout_of(&restarted.app.ui), "tools").unwrap().rect, placement);
}

#[test]
fn home_tools_visibility_and_reveal_keep_the_saved_floating_place() {
    let mut h = Harness::new();
    let tools = h.float("tools");
    let params = json!({});
    let placement = floating_window(layout_of(&h.app.ui), "tools").unwrap().rect;
    assert_eq!(crate::menus::checked(&h.app, "window.toolbar", &params), Some(true));

    h.app.run("app.home", json!({})).unwrap();
    assert!(!h.main_frame(vec![]).viewport_output.contains_key(&tools));
    assert!(!visible(&h.app, "tools"));
    assert_eq!(crate::menus::checked(&h.app, "window.toolbar", &params), Some(false));

    let reason = tools_reveal_unavailable(&h.app).unwrap();
    for (command, args) in [
        ("window.toolbar", params.clone()),
        ("window.panel.activate", json!({"panel": "tools"})),
        ("ui.dock", json!({"operation": "open", "panel": "tools"})),
        ("window.panel.layout", json!({"action": Action::activate(String::from("tools"))})),
    ] {
        assert_eq!(h.app.run(command, args).unwrap_err(), reason, "{command}");
        assert_eq!(floating_window(layout_of(&h.app.ui), "tools").unwrap().rect, placement, "{command} retains the open placement");
    }

    h.app.run("window.panel.close", json!({"panel": "tools"})).unwrap();
    assert!(floating_window(layout_of(&h.app.ui), "tools").is_none());
    assert_eq!(h.app.run("window.toolbar", params.clone()).unwrap_err(), reason);
    assert_eq!(h.app.run("window.panel.activate", json!({"panel": "tools"})).unwrap_err(), reason);
    assert!(floating_window(layout_of(&h.app.ui), "tools").is_none());

    h.app.run("file.new", json!({})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": "tools"})).unwrap();
    assert_eq!(floating_window(layout_of(&h.app.ui), "tools").unwrap().rect, placement);

    h.app.run("window.panel.dock", json!({"panel": "tools", "side": "left"})).unwrap();
    h.app.run("app.home", json!({})).unwrap();
    h.main_frame(vec![]);
    assert!(window_viewport(&h.app, "tools").is_none());
    assert!(visible(&h.app, "tools"));
    assert_eq!(crate::menus::checked(&h.app, "window.toolbar", &params), Some(true));
    assert_eq!(h.app.run("window.toolbar", params.clone()).unwrap(), json!(false));
    assert_eq!(crate::menus::checked(&h.app, "window.toolbar", &params), Some(false));
    assert_eq!(h.app.run("window.toolbar", params.clone()).unwrap(), json!(true));
    assert!(visible(&h.app, "tools"));
    assert!(floating_window(layout_of(&h.app.ui), "tools").is_none());
    assert_eq!(crate::menus::checked(&h.app, "window.toolbar", &params), Some(true));
}

#[test]
fn closing_one_document_on_home_shows_floating_tools_on_the_next_frame() {
    let mut h = Harness::new();
    let remaining = h.app.session.active().unwrap().uid;
    let tools = h.float("tools");
    let swatches = h.float("swatches");
    let placement = floating_window(layout_of(&h.app.ui), "tools").unwrap().rect;
    let before = h.host.borrow().windows[&tools].rect;

    h.app.run("file.new", json!({})).unwrap();
    let home_key = crate::menus::home_key(&h.app);
    assert_eq!(home_key.1, 2);
    h.app.run("app.home", json!({})).unwrap();
    let home = h.main_frame(vec![]);
    assert!(!home.viewport_output.contains_key(&tools));
    assert!(home.viewport_output.contains_key(&swatches));
    assert_eq!(floating_window(layout_of(&h.app.ui), "tools").unwrap().rect, placement);
    h.host.borrow_mut().windows.remove(&tools);

    h.app.run("file.close", json!({})).unwrap();
    assert_eq!(crate::menus::home_key(&h.app), (Some(remaining), 1));
    assert_eq!(h.app.ui.home, Some(home_key));
    // The canvas clears the stale key after docking. A layout retry could hide a missed first pass.
    h.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    let editor = h.main_frame(vec![]);
    assert!(editor.viewport_output.contains_key(&tools));
    assert!(editor.viewport_output.contains_key(&swatches));
    assert_eq!(floating_window(layout_of(&h.app.ui), "tools").unwrap().rect, placement);
    assert_eq!(h.host.borrow().windows[&tools].rect, before);
}

#[test]
fn closing_an_inactive_tiled_document_on_home_restores_document_navigation() {
    for draw_frame in [false, true] {
        let mut h = Harness::new();
        h.app.run("file.new", json!({})).unwrap();
        h.app.run("file.new", json!({})).unwrap();
        let tiled = h.app.run("window.arrange.tile", json!({})).unwrap();
        assert_eq!(tiled["panes"], 3);
        h.app.run("document.activate", json!({"index": 0})).unwrap();
        h.app.run("app.home", json!({})).unwrap();
        h.main_frame(vec![]);
        let home = h.app.ui.home.unwrap();

        h.app.run("file.close", json!({"index": 2})).unwrap();
        assert_eq!(h.app.session.active_index(), Some(0));
        assert_eq!(h.app.ui.home, Some(home));
        assert_eq!(crate::doc_windows::docked_windows(&h.app).len(), 2);
        if draw_frame {
            h.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
            h.main_frame(vec![]);
            assert_eq!(h.app.ui.home, None, "the tiled canvas clears stale Home in one pass");
            assert!(h.app.ui.tiled);
        }
        assert_eq!(h.app.run("window.nextDocument", json!({})).unwrap()["index"], 1);
    }
}

/// `window.toolbar.float` with x, y moves the OS window a toolbar made with New Toolbar already has.
#[test]
fn floating_a_toolbar_at_a_point_moves_its_native_window() {
    let mut h = Harness::new();
    h.app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    h.app.run("window.toolbar.float", json!({"name": "Mine", "x": 240, "y": 160})).unwrap();
    h.frames(3);
    let panel = crate::custom_toolbars::panel_id(crate::custom_toolbars::find(&h.app.ui, "Mine").unwrap().id);
    let viewport = h.viewport(&panel);
    assert_eq!(h.host.borrow().windows[&viewport].rect.min, ORIGIN + vec2(240.0, 160.0));
    h.app.run("window.toolbar.float", json!({"name": "Mine", "x": 300, "y": 220})).unwrap();
    h.frames(3);
    assert_eq!(h.viewport(&panel), viewport);
    assert_eq!(h.host.borrow().windows[&viewport].rect.min, ORIGIN + vec2(300.0, 220.0));
}

/// On Windows a floating toolbar's OS window is owned by the main window and stands at the ordinary level, so it stays
/// shown above the main window when another app takes the focus instead of going behind it (#13176).
#[test]
fn a_floating_toolbar_stays_above_the_main_window_on_windows_when_another_app_takes_the_focus() {
    let mut h = Harness::new();
    craft::ui::testing::windows::set_os(&h.ctx, craft::host::target::Os::Windows);
    h.app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    h.app.run("window.toolbar.float", json!({"name": "Mine", "x": 240, "y": 160})).unwrap();
    h.frames(3);
    let panel = crate::custom_toolbars::panel_id(crate::custom_toolbars::find(&h.app.ui, "Mine").unwrap().id);
    let viewport = h.viewport(&panel);
    let standing = |h: &Harness| {
        let host = h.host.borrow();
        let window = &host.windows[&viewport];
        (window.owner, window.level, window.visible)
    };
    let above_main = (Some(ViewportId::ROOT), Some(egui::WindowLevel::Normal), true);
    assert_eq!(standing(&h), above_main, "the toolbar's window is owned by the main window while the app has the focus");
    // Another app takes the focus: no window of this app has it.
    h.host.borrow_mut().focus = ViewportId::from_hash_of("another app");
    h.frames(12);
    let drawn = |h: &Harness| h.host.borrow().windows[&viewport].frames;
    let before = drawn(&h);
    h.frame(vec![]);
    assert!(drawn(&h) > before, "the toolbar's window is still open while another app has the focus");
    assert_eq!(standing(&h), above_main, "the toolbar's window stays above the main window while another app has the focus");
}

/// The stand-in window system keeps the level a `WindowLevel` command gave a window while its builder's level stays the
/// same, so a test sees a window raised above every app's windows. A window that closes and opens again starts at its
/// builder's level.
#[test]
fn the_stand_in_window_system_keeps_the_level_a_command_gave_a_window() {
    let mut h = Harness::new();
    craft::ui::testing::windows::set_os(&h.ctx, craft::host::target::Os::Windows);
    let viewport = h.float("swatches");
    let level = |h: &Harness| h.host.borrow().windows[&viewport].level;
    assert_eq!(level(&h), Some(egui::WindowLevel::Normal), "the window opens at its builder's level");
    h.ctx.send_viewport_cmd_to(viewport, ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
    h.frames(3);
    assert_eq!(level(&h), Some(egui::WindowLevel::AlwaysOnTop), "the command's level stays while the builder's does not change");
    h.app.run("window.panel.dock", json!({"panel": "swatches"})).unwrap();
    h.frames(3);
    let reopened = h.float("swatches");
    let host = h.host.borrow();
    assert_eq!(host.windows[&reopened].level, Some(egui::WindowLevel::Normal), "the reopened window starts at its builder's level");
}

#[test]
fn keys_typed_in_a_native_window_run_the_main_windows_shortcuts() {
    let mut h = Harness::new();
    let viewport = h.float("swatches");
    h.key_in(viewport, Key::P);
    assert_eq!(h.app.session.tool_id(), "pen", "a tool key picks the tool");
    h.key_in(viewport, Key::V);
    assert_eq!(h.app.session.tool_id(), "selection");

    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    let group = h.app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    h.app.run("object.isolate", json!({"id": group})).unwrap();
    h.frames(2);
    h.key_in(viewport, Key::Escape);
    assert!(h.app.session.active().unwrap().isolation.is_none(), "Escape leaves isolation mode");

    h.app.run("select.all", json!({})).unwrap();
    let before = h.objects();
    h.key_in(viewport, Key::Delete);
    assert!(h.objects() < before, "Delete deletes the selection");
    assert!(h.app.session.active().unwrap().selection.objects.is_empty());
}

/// A stand-in for the platform menu bar: the key equivalents it reports.
#[derive(Clone, Default)]
struct FakeMenu(Rc<RefCell<Vec<craft::menu::Event>>>);

impl craft::menu::Backend for FakeMenu {
    fn sync(&mut self, _bar: &craft::menu::MenuBar) {}
    fn drain(&mut self) -> Vec<craft::menu::Event> {
        std::mem::take(&mut self.0.borrow_mut())
    }
    fn attach(&mut self, _dispatch: craft::menu::Dispatch) {}
}

/// The native menu's Undo and Redo key equivalents, made while a floating panel's or a floating toolbar's OS window
/// has the keys and none of its text fields is focused, change the document once each.
#[test]
fn native_undo_and_redo_from_a_floating_window_change_the_document_once() {
    for what in ["panel", "toolbar"] {
        let mut h = Harness::new();
        h.ctx.set_os(egui::os::OperatingSystem::Mac);
        let menu = FakeMenu::default();
        h.app.services.native_menu = Some(craft::menu::NativeMenu::new(Box::new(menu.clone())));
        let viewport = if what == "panel" {
            h.float("swatches")
        } else {
            h.app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
            h.app.run("window.toolbar.float", json!({"name": "Mine", "x": 240, "y": 160})).unwrap();
            h.frames(3);
            let panel = crate::custom_toolbars::panel_id(crate::custom_toolbars::find(&h.app.ui, "Mine").unwrap().id);
            let viewport = h.viewport(&panel);
            h.host.borrow_mut().focus = viewport;
            viewport
        };
        let [first, second] = [10, 80].map(|x| {
            let id = h.app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
            vectorcraft_doc::NodeId(id)
        });
        h.frames(2);
        let host = craft::ui::runtime::windows::WindowHost::of(&h.ctx);
        assert!(host.key_window() == viewport && !host.typing(), "{what}: the floating window has the keys, with no field typing");
        let present = |h: &Harness| {
            let doc = &h.app.session.active().unwrap().doc;
            [first, second].map(|id| doc.node(id).is_some())
        };
        for (chord, shift, after) in [("Cmd+Z", false, [true, false]), ("Cmd+Shift+Z", true, [true, true])] {
            menu.0.borrow_mut().push(craft::menu::Event::Key(craft::menu::Chord::parse(chord).unwrap()));
            h.frame(vec![]);
            // The key-up reaches the window that has the keys.
            let modifiers = craft::keymap::Mods { shift, ..craft::keymap::Mods::CMD }.to_egui(craft::keymap::egui::platform(&h.ctx));
            frame_in(&mut h, viewport, vec![Event::Key { key: Key::Z, physical_key: Some(Key::Z), pressed: false, repeat: false, modifiers }]);
            h.frames(3);
            assert_eq!(present(&h), after, "{what}: {chord} changes the document once");
        }
    }
}

/// Enter that commits a field of a floating panel's window, and Escape that cancels one, are the
/// field's: with an object selected and the Selection tool, Enter didn't also open the Move dialog
/// (#4803).
#[test]
fn enter_and_escape_in_a_native_windows_field_stay_in_the_field() {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    let viewport = h.float("transparency");
    // The window's first text field (Opacity), by the state its text box keeps.
    let ctx = h.ctx.clone();
    let field = ctx
        .viewport_for(viewport, |vp| vp.prev_pass.widgets.layers().flat_map(|(_, w)| w.iter()).map(|w| (w.id, w.rect)).collect::<Vec<_>>())
        .into_iter()
        .find(|(id, _)| egui::TextEdit::load_state(&ctx, *id).is_some())
        .map(|(_, rect)| rect.center())
        .expect("the panel has a text field");
    for key in [Key::Enter, Key::Escape] {
        if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
            window.events.extend([button(field, true), button(field, false)]);
        }
        h.frames(2);
        h.key_in(viewport, key);
        assert!(!h.app.any_dialog_open(), "{key:?} in the field opens no dialog");
        assert_eq!(h.app.session.active().unwrap().selection.objects.len(), 1, "{key:?} in the field keeps the selection");
    }
    // Keys typed with no field editing still reach the main window.
    h.key_in(viewport, Key::Enter);
    assert!(h.app.any_dialog_open(), "Enter outside a field opens the Move dialog");
}

/// A file dropped on a native panel window opens through the same route as one dropped on the app
/// window: the drop's place is unknown, so it is not placed on the canvas.
#[test]
fn a_file_dropped_on_a_native_window_opens() {
    let mut h = Harness::new();
    let viewport = h.float("layers");
    let documents = h.app.session.documents().len();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="10" height="10"/></svg>"#;
    // The OS holds the file over the window first, then drops it.
    if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
        window.hovered.push(egui::HoveredFile::default());
    }
    h.frame(vec![]);
    if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
        window.dropped.push(Arc::new(MockDrop(svg.to_vec())));
    }
    h.frames(4);
    assert_eq!(h.app.session.documents().len(), documents + 1, "the SVG opens as a document");
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

#[test]
fn canvas_alternates_refresh_an_already_floating_glyphs_panel() {
    use vectorcraft_text::FontDb;
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font};

    let mut h = Harness::new();
    let db = FontDb::global();
    db.add_font(alternates_font(true).expect("the test font builds"));
    db.family_list();
    h.app.session.select_tool("type", Default::default()).unwrap();
    let id = h.app.run("text.create", json!({"x": 120, "y": 80, "text": "xay"})).unwrap()["id"].clone();
    h.app.run("text.setRangeStyle", json!({"id": id, "font": alternates_family(true)})).unwrap();
    h.app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    h.app.session.set_tool_option("select", &json!({"start": 1, "end": 2}));
    let viewport = h.float("glyphs");
    h.host.borrow_mut().focus = ViewportId::ROOT;
    h.frames(10);

    let shows = |h: &Harness, category: &str| h.host.borrow().windows[&viewport].texts.iter().any(|(text, _)| text == category);
    assert!(shows(&h, "Entire Font"), "the already-visible window starts with the full grid");
    h.ctx.enable_accesskit();
    let full = h.main_frame(vec![]);
    let update = full.platform_output.accesskit_update.expect("the canvas reports its accessible controls");
    let bounds = update
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Show all alternates in the Glyphs panel"))
        .and_then(|(_, node)| node.bounds())
        .expect("the selected character offers more alternates on the canvas");
    let arrow = pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
    h.frame(vec![Event::PointerMoved(arrow)]);
    h.frame(vec![button(arrow, true)]);
    h.frame(vec![button(arrow, false)]);
    h.frames(3);

    assert_eq!(h.viewport("glyphs"), viewport, "the existing floating window stays open");
    assert_eq!(h.app.ui.glyphs_panel.category, "Alternates for Selection", "the canvas button requests alternates");
    assert!(shows(&h, "Alternates for Selection"), "the floating panel paints the requested category");
    assert!(!shows(&h, "Entire Font"), "the previous category is gone without entering the panel");
}

#[test]
fn select_all_returns_to_the_art_after_closing_a_focused_artboards_window() {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 30, "height": 40})).unwrap();
    for x in [500, 1000] {
        h.app.run("artboard.new", json!({"x": x, "y": 0, "width": 400, "height": 300})).unwrap();
    }
    h.app.run("select.none", json!({})).unwrap();
    h.app.select_tool("artboard");
    let viewport = h.float("artboards");
    h.frames(3);
    let row = h.host.borrow().windows[&viewport].texts.iter().find(|(name, _)| name == "Artboard 2").expect("Artboard 2 row").1.center();
    for events in [vec![Event::PointerMoved(row)], vec![button(row, true)], vec![button(row, false)]] {
        h.host.borrow_mut().windows.get_mut(&viewport).unwrap().events.extend(events);
        h.frame(vec![]);
    }
    assert_eq!(crate::panels::artboards::picked(&h.app, 3), vec![1], "the panel row was selected");
    assert!(crate::panels::artboards::selects_all(&h.app, &h.ctx), "the detached list owns Select All before closing");

    h.host.borrow_mut().windows.get_mut(&viewport).unwrap().close_requested = true;
    h.frame(vec![]);
    assert!(!showing(&h.app.ui, "artboards"), "the platform close hides the Artboards panel");
    {
        let mut host = h.host.borrow_mut();
        host.windows.remove(&viewport);
        host.focus = ViewportId::ROOT;
    }
    h.frames(3);
    h.frame(vec![Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND }]);
    assert_eq!(h.app.session.active().unwrap().selection.objects.len(), 2, "Select All returns to the artwork");
    assert_eq!(crate::panels::artboards::picked(&h.app, 3), vec![1], "the closed panel no longer handles the shortcut");
}

/// With the Selection tool, Select All's keys while the Artboards list has key focus select the art, with one
/// artboard and with several; the list picks no rows of its own.
#[test]
fn select_all_in_a_focused_artboards_list_selects_the_art_with_the_selection_tool() {
    for artboards in [1, 3] {
        let mut h = Harness::new();
        h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
        h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 30, "height": 40})).unwrap();
        for x in (1..artboards).map(|i| i * 500) {
            h.app.run("artboard.new", json!({"x": x, "y": 0, "width": 400, "height": 300})).unwrap();
        }
        h.app.run("select.none", json!({})).unwrap();
        h.app.select_tool("selection");
        let viewport = h.float("artboards");
        h.frames(3);
        let row = h.host.borrow().windows[&viewport].texts.iter().find(|(name, _)| name == "Artboard 1").expect("Artboard 1 row").1.center();
        for events in [vec![Event::PointerMoved(row)], vec![button(row, true)], vec![button(row, false)]] {
            h.host.borrow_mut().windows.get_mut(&viewport).unwrap().events.extend(events);
            h.frame(vec![]);
        }
        assert_eq!(h.app.session.tool_id(), "selection", "{artboards} artboards: a row click keeps the tool");
        assert_eq!(h.app.session.active().unwrap().selection.objects.len(), 0, "{artboards} artboards: no art is selected yet");
        h.host.borrow_mut().focus = viewport;
        let key = Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        h.host.borrow_mut().windows.get_mut(&viewport).unwrap().events.push(key);
        h.frame(vec![]);
        h.frames(2);
        assert_eq!(h.app.session.active().unwrap().selection.objects.len(), 2, "{artboards} artboards: Select All selects the art");
        assert_eq!(crate::panels::artboards::picked(&h.app, artboards), vec![0], "{artboards} artboards: the list picks no rows");
    }
}

/// Art dragged off the canvas onto a panel in an OS window of its own, which lies over the
/// canvas: that panel takes it, and the art stays where it was.
#[test]
fn art_dragged_from_the_canvas_onto_a_native_panel_window_drops_there() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let id = h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    let viewport = h.float("graphicStyles");
    h.host.borrow_mut().focus = ViewportId::ROOT;
    h.frames(2);
    let styles = h.app.session.active().unwrap().doc.graphic_styles.len();
    let art = |h: &Harness| format!("{:?}", h.app.session.active().unwrap().doc.node(id).map(|n| &n.kind));
    let before = art(&h);
    let view = h.app.canvas_view().expect("the canvas was drawn");
    let from = view.to_screen(craft_geom::Point::new(35.0, 30.0));
    // The first style's tile, found by its role and name: the panel takes art dropped onto a style or between styles.
    let first = h.app.session.active().unwrap().doc.graphic_styles[0].name.clone();
    let tile = h.control(viewport, Role::ListItem, &first);
    let to = h.host.borrow().windows[&viewport].rect.min + tile.center().to_vec2() - ORIGIN.to_vec2();
    assert!(view.rect.contains(to), "the window lies over the canvas");
    h.frame(vec![Event::PointerMoved(from), button(from, true)]);
    for k in 1..=8 {
        h.frame(vec![Event::PointerMoved(from + (to - from) * (k as f32 / 8.0))]);
    }
    h.frame(vec![Event::PointerMoved(to), button(to, false)]);
    h.frames(4);
    let st = h.app.session.active().unwrap();
    assert_eq!(st.doc.graphic_styles.len(), styles + 1, "the art became a graphic style");
    assert!(st.interaction.is_none(), "no move is left open");
    assert_eq!(art(&h), before, "the art stays where it was");
}

/// A click on a row of the Appearance panel floating in an OS window of its own gives the panel
/// Delete, as in the main window: the panel removes the highlighted row in its own window, which
/// forwards only the keys its widgets left over, so Edit › Clear doesn't delete the object.
#[test]
fn delete_after_a_row_click_in_a_native_appearance_window_removes_the_row() {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let items = |h: &Harness| {
        h.app.session.active().and_then(|d| d.selection.objects.first().and_then(|id| d.doc.node(*id))).map(|n| n.appearance.items.len())
    };
    assert_eq!(items(&h), Some(2), "a fill and a stroke");
    let viewport = h.float("appearance");
    h.frames(20);
    let fill =
        h.host.borrow().windows.get(&viewport).and_then(|w| w.texts.iter().find(|(t, _)| t == "Fill:").map(|(_, r)| *r)).expect("the Fill row");
    // The row's empty space just right of its label, taken from the label so it holds wherever the swatch sits
    // (the label is a link that opens the Color panel).
    let at = fill.right_center() + vec2(fill.height(), 0.0);
    for (events, pressed) in [(vec![Event::PointerMoved(at)], None), (vec![], Some(true)), (vec![], Some(false))] {
        let mut events = events;
        if let Some(pressed) = pressed {
            events.push(button(at, pressed));
        }
        if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
            window.events.extend(events);
        }
        h.frame(vec![]);
    }
    h.frames(2);
    let before = h.objects();
    h.key_in(viewport, Key::Delete);
    assert_eq!(h.objects(), before, "the object stays");
    assert_eq!(items(&h), Some(1), "the fill row goes");
}

/// The text of the selected label.
const LABEL: &str = "234 pt";

/// Image Trace's OS window opens at its default height and grows once, down from the same corner, where the heading of
/// its Advanced section needs more: in German, with the settings of Color mode. A later pass leaves it there.
#[test]
fn a_new_image_trace_window_grows_to_its_advanced_heading() {
    let mut h = Harness::new();
    h.app.session.prefs.interface_language = "de".into();
    place_and_trace(&mut h);
    h.app.run("imageTrace.make", json!({"preset": "Auto Color"})).unwrap();
    let viewport = h.float("imageTrace");
    h.frames(3);
    let shown = h.host.borrow().windows[&viewport].rect;
    let start = floating_size("imageTrace");
    assert_eq!((shown.min, shown.width()), (ORIGIN + vec2(200.0, 200.0), start.x));
    assert!(shown.height() > start.y, "{shown:?} is taller than {start:?}");
    h.frames(3);
    assert_eq!(h.host.borrow().windows[&viewport].rect, shown);
    // The heading as it is painted: the accessibility bounds of a cut off control end at the scroll area, whose clip ends
    // above the panel's footer.
    let advanced = crate::i18n::tr(crate::i18n::Lang::from_code("de").unwrap(), "Advanced");
    let painted = h.host.borrow().windows[&viewport].clipped_texts.iter().find(|(text, ..)| text == advanced).cloned();
    let (_, heading, clip) = painted.expect("the heading is painted");
    assert!(clip.expand(0.5).contains_rect(heading), "{heading:?} is cut off at {clip:?}");
    let window = floating_window(layout_of(&h.app.ui), "imageTrace").unwrap();
    assert!((window.rect.height() - shown.height()).abs() < 1.0, "the layout records the new height: {:?}", window.rect);
}

/// A new OS window given a placement by a layout action opens at the placement's size and keeps it, at a height of its
/// own and at the default height, where the same panel without a placement grows.
#[test]
fn a_new_os_float_given_a_placement_does_not_grow() {
    let panel = "imageTrace";
    let start = floating_size(panel);
    for size in [vec2(start.x, 300.0), start] {
        let mut h = Harness::new();
        h.app.session.prefs.interface_language = "de".into();
        place_and_trace(&mut h);
        h.app.run("imageTrace.make", json!({"preset": "Auto Color"})).unwrap();
        h.app.run("window.panel.float", json!({"panel": panel})).unwrap();
        let at = ORIGIN + vec2(200.0, 100.0);
        let mut placement = Placement::new(size.into(), 1.0);
        placement.normal.pos = at.into();
        placement.position_px = Some([at.x as i32, at.y as i32]);
        h.app.run("window.panel.layout", json!({"action": Action::set_native(panel.to_owned(), Some(placement))})).unwrap();
        h.frames(5);
        let viewport = h.viewport(panel);
        assert_eq!(h.host.borrow().windows[&viewport].rect.size(), size, "the OS window keeps the placement's size");
        let native = floating_window(layout_of(&h.app.ui), panel).unwrap().native.clone().expect("the placement stays recorded");
        assert_eq!(egui::Vec2::from(native.normal.size), size);
    }
}

/// Image Trace's eye button pressed and held in a floating panel's OS window: the canvas in the
/// main window renders with the selected traced object listed for its source image (its frame
/// key's `trace_source`) until the button is released in that window, while the main window's
/// own pointer stays up.
#[test]
fn holding_the_eye_button_in_a_floating_image_trace_window_shows_the_source_image() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let id = place_and_trace(&mut h);
    let viewport = h.float("imageTrace");
    h.frames(3);
    let eye = h.control(viewport, Role::Button, "Press and hold to view the source image").center();
    frame_in(&mut h, viewport, vec![Event::PointerMoved(eye)]);
    frame_in(&mut h, viewport, vec![button(eye, true)]);
    for held in 0..3 {
        frame_in(&mut h, viewport, vec![]);
        assert_eq!(h.app.ui.trace_hold_source.as_deref(), Some(&vec![id]), "frame {held} of the hold lists the traced object");
        let key = h.app.canvas.key.as_ref().expect("the canvas was drawn");
        assert_eq!(key.trace_source.as_deref(), Some(&vec![id]), "frame {held} of the hold draws the source image");
    }
    frame_in(&mut h, viewport, vec![button(eye, false)]);
    h.frames(2);
    assert_eq!(h.app.ui.trace_hold_source, None, "the release in the floating window ends the hold");
    assert!(h.app.canvas.key.as_ref().is_some_and(|key| key.trace_source.is_none()), "the canvas shows the object's View again");
}

/// Image Trace's eye button pressed and held in the docked panel, in the main window: the canvas
/// renders with the selected traced object listed for its source image (its frame key's
/// `trace_source`) until the button is released.
#[test]
fn holding_the_eye_button_in_the_docked_image_trace_panel_shows_the_source_image() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let id = place_and_trace(&mut h);
    h.app.run("window.panel.dock", json!({"panel": "imageTrace"})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": "imageTrace"})).unwrap();
    h.frames(3);
    let full = h.main_frame(vec![]);
    let eye = main_node(&full, "Press and hold to view the source image").expect("the docked panel's eye button").center();
    h.main_frame(vec![Event::PointerMoved(eye)]);
    h.main_frame(vec![button(eye, true)]);
    for held in 0..3 {
        h.main_frame(vec![]);
        assert_eq!(h.app.ui.trace_hold_source.as_deref(), Some(&vec![id]), "frame {held} of the hold lists the traced object");
        let key = h.app.canvas.key.as_ref().expect("the canvas was drawn");
        assert_eq!(key.trace_source.as_deref(), Some(&vec![id]), "frame {held} of the hold draws the source image");
    }
    h.main_frame(vec![button(eye, false)]);
    h.frames(2);
    assert_eq!(h.app.ui.trace_hold_source, None, "the release ends the hold");
    assert!(h.app.canvas.key.as_ref().is_some_and(|key| key.trace_source.is_none()), "the canvas shows the object's View again");
}

/// With the documents tiled, the canvas still ends the eye button's hold at the release when the
/// Image Trace panel is not drawn to end it, so a later press does not show the source image.
#[test]
fn a_release_ends_the_image_trace_hold_while_the_documents_are_tiled() {
    let mut h = Harness::new();
    let id = place_and_trace(&mut h);
    h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(h.app.run("window.arrange.tile", json!({"layout": "2up"})).unwrap()["tiled"], json!(true));
    h.frames(3);
    let at = SCREEN.center();
    h.main_frame(vec![Event::PointerMoved(at), button(at, true)]);
    h.app.ui.trace_hold_source = Some(std::sync::Arc::new(vec![id]));
    h.main_frame(vec![]);
    assert!(h.app.ui.trace_hold_source.is_some(), "held while the button is down");
    h.main_frame(vec![button(at, false)]);
    assert_eq!(h.app.ui.trace_hold_source, None, "the release ends the hold");
}

/// Place a 20 by 20 pixel image, half black and half white, and trace it with the Default
/// preset: the traced object, which stays selected.
fn place_and_trace(h: &mut Harness) -> vectorcraft_doc::NodeId {
    let img = image::RgbaImage::from_fn(20, 20, |x, _| image::Rgba(if x < 10 { [0, 0, 0, 255] } else { [255; 4] }));
    let (w, ht) = img.dimensions();
    let raw = craft_image_codecs::Image::from_raw(w, ht, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, img.into_raw())
        .unwrap();
    let png = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    h.app.run("file.place", json!({"name": "half.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    h.app.run("imageTrace.make", json!({"preset": "Default"})).unwrap();
    h.app.session.active().unwrap().selection.objects[0]
}

/// One frame with `events` sent to the native window `viewport`: the main window's output.
fn frame_in(h: &mut Harness, viewport: ViewportId, events: Vec<Event>) -> egui::FullOutput {
    if let Some(window) = h.host.borrow_mut().windows.get_mut(&viewport) {
        window.events.extend(events);
    }
    h.main_frame(vec![])
}

/// Drag across a label `text` in a window of its own, selecting its text there: the label stands for one in any
/// window other than the one a test then presses its keys in.
fn select_label_text_in_another_window(h: &mut Harness, text: &str) {
    let window = ViewportId::from_hash_of("window with a selected label");
    let rect = std::cell::Cell::new(Rect::NOTHING);
    let pass = |h: &mut Harness, events: Vec<Event>| {
        let time = {
            let mut host = h.host.borrow_mut();
            host.time += 0.05;
            host.time
        };
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0));
        let mut input = egui::RawInput { viewport_id: window, events, time: Some(time), screen_rect: Some(screen), ..Default::default() };
        input.viewports.insert(window, egui::ViewportInfo { parent: Some(ViewportId::ROOT), ..Default::default() });
        h.ctx.run_ui(input, |ui| rect.set(ui.label(text).rect)).drop_without_applying_deltas();
    };
    pass(h, vec![]);
    let (from, to) = (rect.get().left_center() + vec2(1.0, 0.0), rect.get().right_center() - vec2(1.0, 0.0));
    pass(h, vec![Event::PointerMoved(from)]);
    pass(h, vec![button(from, true)]);
    for k in 1..=4 {
        pass(h, vec![Event::PointerMoved(from + (to - from) * k as f32 / 4.0)]);
    }
    pass(h, vec![button(to, false)]);
    pass(h, vec![]);
    h.frames(2);
    assert!(
        h.ctx.with_plugin(|s: &mut egui::text_selection::LabelSelectionState| s.has_selection()).unwrap_or(false),
        "the text of {text:?} is selected"
    );
}

/// Cmd+C or Cmd+X (`event`) pressed in the window `viewport`, then let go, and the frames after it: the texts they
/// copied, the native windows' included.
fn clipboard_chord_in(h: &mut Harness, viewport: ViewportId, event: Event) -> Vec<String> {
    let frames =
        [vec![Event::ModifiersChanged(egui::Modifiers::COMMAND), event], vec![Event::ModifiersChanged(egui::Modifiers::NONE)], vec![], vec![]];
    let mut copied = Vec::new();
    for events in frames {
        copied.extend(copied_texts(&frame_in(h, viewport, events)));
    }
    copied
}

/// With a label's text selected in another window, Copy and Cut pressed in the OS window of a floating panel, a
/// floating toolbar or a floating document, which shows no selected text, copy and cut the selected art.
#[test]
fn copy_and_cut_in_a_native_window_act_on_the_art_while_another_windows_label_has_text_selected() {
    for what in ["panel", "toolbar", "document"] {
        let mut h = Harness::new();
        h.app.run("shape.rectangle", json!({"x": 200, "y": 150, "width": 20, "height": 20})).unwrap();
        h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 37, "height": 40})).unwrap();
        let viewport = match what {
            "panel" => h.float("swatches"),
            "toolbar" => {
                h.app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
                h.app.run("window.toolbar.float", json!({"name": "Mine", "x": 240, "y": 160})).unwrap();
                h.frames(3);
                h.viewport(&crate::custom_toolbars::panel_id(crate::custom_toolbars::find(&h.app.ui, "Mine").unwrap().id))
            }
            _ => {
                let before: Vec<ViewportId> = h.host.borrow().windows.keys().copied().collect();
                h.app.run("window.arrange.floatInWindow", json!({})).unwrap();
                h.frames(3);
                let opened = h.host.borrow().windows.keys().copied().filter(|id| !before.contains(id)).collect::<Vec<_>>();
                assert_eq!(opened.len(), 1, "the document opened an OS window");
                opened[0]
            }
        };
        h.host.borrow_mut().focus = viewport;
        select_label_text_in_another_window(&mut h, LABEL);
        assert!(h.app.session.clipboard.is_empty(), "{what}: nothing copied yet");
        let copied = clipboard_chord_in(&mut h, viewport, Event::Copy);
        assert!(!h.app.session.clipboard.is_empty(), "{what}: Copy in the floating window copied the art");
        let before = h.objects();
        let cut = clipboard_chord_in(&mut h, viewport, Event::Cut);
        assert_eq!(h.objects(), before - 1, "{what}: Cut in the floating window cut the selected object");
        assert!(![copied, cut].concat().iter().any(|t| t == LABEL), "{what}: the floating window copied no label text");
    }
}

/// A panel or the Tools rail floated out of the dock opens an OS window that shows, in every built-in workspace,
/// including those whose Contextual Task Bar shows over the canvas.
#[test]
fn a_panel_floated_in_any_built_in_workspace_opens_a_shown_window() {
    for workspace in crate::workspaces::builtins() {
        for panel in ["tools", "properties"] {
            let mut h = Harness::new();
            h.app.run("window.workspace", json!({"name": workspace.name})).unwrap();
            h.frames(3);
            h.app.run("window.panel.float", json!({"panel": panel, "x": 200, "y": 200})).unwrap();
            h.frames(6);
            let viewport = h.viewport(panel);
            let host = h.host.borrow();
            let window = host.windows.get(&viewport).expect("the panel opened an OS window");
            assert!(window.visible, "{}: the {panel} window shows", workspace.name);
        }
    }
}

/// Palette windows hide while the main window shows a popup, which an open flyout is: a built-in workspace opens its
/// panel's flyout, and a panel floated then closes it, so its window shows.
#[test]
fn floating_a_panel_closes_the_open_flyout_that_would_hide_its_window() {
    let mut h = Harness::new();
    h.app.run("window.workspace", json!({"name": "Essentials Classic"})).unwrap();
    h.frames(3);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("color"), "Essentials Classic opens its Color flyout");
    h.app.run("window.panel.float", json!({"panel": "tools", "x": 200, "y": 200})).unwrap();
    h.frames(6);
    assert_eq!(h.app.ui.open_panel, None, "the flyout closed");
    let viewport = h.viewport("tools");
    assert!(h.host.borrow().windows[&viewport].visible, "the tools window shows");
}

/// The options panel of a tool can float already in a window of its own: a double-click on the tool's button closes an
/// open flyout, which draws above the panel windows, and brings the panel's window forward.
#[test]
fn double_clicking_a_tool_brings_its_floating_options_panel_forward() {
    let (tool, panel) = (vectorcraft_tools::addons::corner_tool::ID, crate::addons::pathtools::ID);
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    h.app.run("toolbar.addTool", json!({"tool": tool, "slot": 0, "place": "after"})).unwrap();
    let viewport = h.float(panel);
    h.host.borrow_mut().focus = ViewportId::ROOT;
    h.app.run("window.panel", json!({"panel": "color"})).unwrap();
    h.frames(6);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("color"), "the Color flyout is open");
    let label = vectorcraft_tools::tool_info(tool).map(|tool| tl!(tool.label));
    let update = h.main_frame(vec![]).platform_output.accesskit_update.expect("the rail reports its buttons");
    let bounds = update.nodes.iter().find(|(_, node)| node.toggled().is_some() && node.label() == label).and_then(|(_, node)| node.bounds());
    let at = bounds.map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)).expect("the tool is on the rail");
    let raised = h.host.borrow().windows[&viewport].focus_requests;
    h.frame(vec![Event::PointerMoved(at), button(at, true)]);
    h.frame(vec![button(at, false)]);
    h.frame(vec![button(at, true)]);
    h.frame(vec![button(at, false)]);
    h.frames(6);
    assert_eq!(h.app.ui.open_panel, None, "the flyout closed");
    let host = h.host.borrow();
    assert!(host.windows[&viewport].visible, "the panel's window shows");
    assert!(host.windows[&viewport].focus_requests > raised, "the panel's window comes forward");
}

/// With the Tools panel floating in the window that has the keyboard, the options of a tool in a docked panel give the
/// main window the keyboard, so what the user types reaches the field. While another app has the keyboard, they leave it.
#[test]
fn tool_options_in_a_docked_panel_take_the_keyboard_from_a_floating_tools_panel() {
    for (case, other_app) in [("the Tools window has the keyboard", false), ("another app has it", true)] {
        let mut h = Harness::new();
        h.app.run("window.panel.dock", json!({"panel": crate::addons::pathtools::ID, "anchor": "layers"})).unwrap();
        h.float("tools");
        if other_app {
            h.host.borrow_mut().focus = ViewportId::from_hash_of("a window of another app");
        }
        h.frames(2);
        h.app.run("tool.options", json!({"tool": vectorcraft_tools::addons::corner_tool::ID})).unwrap();
        let asks = |full: egui::FullOutput| full.viewport_output[&ViewportId::ROOT].commands.iter().any(|c| matches!(c, ViewportCommand::Focus));
        let asked: Vec<bool> = (0..4).map(|_| asks(h.main_frame(vec![]))).collect();
        assert_eq!(asked.contains(&true), !other_app, "{case}: {asked:?}");
    }
}

/// A panel opened from the Window menu floats in an OS window that keeps showing while the art on
/// the canvas is selected and moved, and the Selection tool's move ends where it is released.
#[test]
fn a_window_menu_panel_stays_shown_while_art_is_selected_and_moved() {
    for (command, params, panel) in
        [("window.learn", json!({}), crate::panels::learn::ID), ("window.panel", json!({"panel": "imageTrace", "toggle": true}), "imageTrace")]
    {
        let mut h = Harness::new();
        h.app.select_tool("selection");
        h.app.ui.view.smart_guides = false;
        h.app.ui.view.snap_to_point = false;
        h.app.ui.view.snap_to_grid = false;
        h.app.ui.view.snap_to_pixel = false;
        let id = h.app.run("shape.rectangle", json!({"x": 280, "y": 180, "width": 60, "height": 50})).unwrap()["id"].as_u64().unwrap();
        let id = vectorcraft_doc::NodeId(id);
        h.app.run("select.none", json!({})).unwrap();
        h.app.run(command, params).unwrap();
        h.frames(4);
        let viewport = h.viewport(panel);
        let shown = |h: &Harness| h.host.borrow().windows.get(&viewport).is_some_and(|w| w.visible);
        assert!(shown(&h), "{panel}: the window shows");
        let corner = |h: &Harness| {
            let b = h.app.session.active().unwrap().doc.node(id).and_then(|n| n.geometric_bounds()).unwrap();
            (b.min_x(), b.min_y())
        };
        let before = corner(&h);
        let undo = h.app.session.active().unwrap().history.undo.len();
        let view = h.app.canvas_view().expect("the canvas was drawn");
        let from = view.to_screen(craft_geom::Point::new(310.0, 205.0));
        let to = from + vec2(-40.0, 30.0);
        let window = h.host.borrow().windows[&viewport].rect.translate(-ORIGIN.to_vec2());
        assert!(view.rect.contains(from) && view.rect.contains(to), "{panel}: the move stays on the canvas");
        assert!(!window.contains(from) && !window.contains(to), "{panel}: the move stays clear of the window");
        h.frame(vec![Event::PointerMoved(from), button(from, true)]);
        assert!(shown(&h), "{panel}: the window shows with the art selected");
        for k in 1..=6 {
            h.frame(vec![Event::PointerMoved(from + (to - from) * (k as f32 / 6.0))]);
            assert!(shown(&h), "{panel}: the window shows during the move");
        }
        h.frame(vec![Event::PointerMoved(to), button(to, false)]);
        h.frames(3);
        assert!(shown(&h), "{panel}: the window shows after the move");
        let st = h.app.session.active().unwrap();
        assert!(st.interaction.is_none(), "{panel}: no move is left open");
        assert_eq!(st.history.undo.len(), undo + 1, "{panel}: the move is one undo step");
        let (dx, dy) = (view.to_doc(to).x - view.to_doc(from).x, view.to_doc(to).y - view.to_doc(from).y);
        let after = corner(&h);
        assert!(
            (after.0 - before.0 - dx).abs() < 0.01 && (after.1 - before.1 - dy).abs() < 0.01,
            "{panel}: the art stays where it was released: moved by ({}, {}), released at ({dx}, {dy})",
            after.0 - before.0,
            after.1 - before.1
        );
    }
}

/// A floating panel's window over the canvas, with the main window holding the keyboard: the window and the point at
/// its middle, in the main window's points.
fn palette_over_canvas(h: &mut Harness) -> (ViewportId, Pos2) {
    let viewport = h.float("graphicStyles");
    h.host.borrow_mut().focus = ViewportId::ROOT;
    h.frames(2);
    let middle = h.host.borrow().windows[&viewport].rect.center() - ORIGIN.to_vec2();
    let view = h.app.canvas_view().expect("the canvas was drawn");
    assert!(view.rect.contains(middle), "the window lies over the canvas");
    assert!(os_window_at(&h.app, &h.ctx, middle), "the shown window covers the canvas under it");
    (viewport, middle)
}

/// A minimized palette window leaves the canvas under the place it had uncovered, and covers it again once restored.
#[test]
fn a_minimized_palette_window_does_not_cover_the_canvas() {
    let mut h = Harness::new();
    let (viewport, middle) = palette_over_canvas(&mut h);
    h.host.borrow_mut().windows.get_mut(&viewport).unwrap().minimized = true;
    h.frames(2);
    assert!(!os_window_at(&h.app, &h.ctx, middle), "a minimized window covers nothing");
    h.host.borrow_mut().windows.get_mut(&viewport).unwrap().minimized = false;
    h.frames(2);
    assert!(os_window_at(&h.app, &h.ctx, middle), "the restored window covers the canvas again");
}

/// A click on a Fill row's swatch, or on the Opacity: link, in a floating Appearance panel's OS window opens its
/// popover in a popup window, and the popover stays open once that window takes the focus (#11217).
#[test]
fn a_native_appearance_windows_popovers_stay_open_when_their_window_takes_the_focus() {
    for (role, opener) in [(Role::ColorWell, "Fill swatch"), (Role::Link, "Opacity:")] {
        let mut h = Harness::new();
        h.ctx.enable_accesskit();
        h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
        h.app.run("select.all", json!({})).unwrap();
        let viewport = h.float("appearance");
        h.frames(2);
        let at = h.control(viewport, role, opener).center();
        let before: Vec<ViewportId> = h.host.borrow().windows.keys().copied().collect();
        frame_in(&mut h, viewport, vec![Event::PointerMoved(at), button(at, true)]);
        frame_in(&mut h, viewport, vec![button(at, false)]);
        h.frames(1);
        let open = |h: &Harness| {
            let panel = &h.app.ui.appearance_panel;
            if opener == "Opacity:" { panel.popup_row.is_some() } else { panel.swatches_for.is_some() }
        };
        assert!(open(&h), "{opener} opens its popover");
        let popup = h.host.borrow().windows.iter().find(|(id, w)| !before.contains(id) && w.visible).map(|(id, _)| *id);
        let popup = popup.unwrap_or_else(|| panic!("{opener}'s popover shows in a popup window"));
        // The OS gives a popup window that opens the focus.
        h.host.borrow_mut().focus = popup;
        for frame in 0..6 {
            h.frames(1);
            assert!(open(&h), "{opener}'s popover is still open {frame} frames after its window took the focus");
        }
    }
}

/// The Image Map list of a floating Attributes panel stays open while the focus settles after it opens: its popup
/// window has the focus for a frame, no window of the app has it for two, and then the popup window has it again
/// (#14289). A click on Rectangle then sets the object's image map.
#[test]
fn a_native_attributes_windows_image_map_list_stays_open_while_the_focus_settles() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    let image_map = |h: &Harness| h.app.session.attributes_info().image_map;
    assert_eq!(image_map(&h), Some(vectorcraft_doc::ImageMap::None), "the object starts without an image map");
    let viewport = h.float("attributes");
    h.frames(2);
    let at = h.control(viewport, Role::ComboBox, "Image Map").center();
    let before: Vec<ViewportId> = h.host.borrow().windows.keys().copied().collect();
    frame_in(&mut h, viewport, vec![Event::PointerMoved(at), button(at, true)]);
    frame_in(&mut h, viewport, vec![button(at, false)]);
    h.frames(1);
    let popup = h.host.borrow().windows.iter().find(|(id, w)| !before.contains(id) && w.visible).map(|(id, _)| *id);
    let popup = popup.expect("the Image Map list shows in a popup window");
    for (focus, frames) in [(popup, 1), (ViewportId::from_hash_of("another app"), 2), (popup, 12)] {
        h.host.borrow_mut().focus = focus;
        h.frames(frames);
    }
    let shown = {
        let host = h.host.borrow();
        host.windows[&popup].drawn_in == host.main_frames
    };
    assert!(shown, "the list is still open after the focus settled");
    let rectangle = h.control(popup, Role::ListBoxOption, "Rectangle").center();
    frame_in(&mut h, popup, vec![Event::PointerMoved(rectangle), button(rectangle, true)]);
    frame_in(&mut h, popup, vec![button(rectangle, false)]);
    h.frames(2);
    assert_eq!(image_map(&h), Some(vectorcraft_doc::ImageMap::Rectangle), "the pick sets the object's image map");
}

/// In a floating Layers panel's OS window, which has no canvas, Down after a click on a selection square nudges the
/// art, and with the preference on Delete after a click on a name deletes that row and leaves the selected art.
#[test]
fn a_native_layers_windows_keys_act_on_what_was_clicked_last() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let [a, b] = [("A", 10), ("B", 80)].map(|(name, x)| {
        let id = h.app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
        h.app.run("layer.setProps", json!({"ids": [id], "name": name})).unwrap();
        vectorcraft_doc::NodeId(id)
    });
    h.app.run("select.none", json!({})).unwrap();
    let layer = h.app.session.active().unwrap().doc.layers[0].id;
    h.app.session.active_mut().unwrap().layers_open.set(layer, true);
    h.app.run("prefs.set", json!({"key": "arrowKeysNudgeAfterLayersClick", "value": true})).unwrap();
    let viewport = h.float("layers");
    h.frames(2);
    let click = |h: &mut Harness, role: Role, name: &str| {
        let at = h.control(viewport, role, name).center();
        frame_in(h, viewport, vec![Event::PointerMoved(at), button(at, true)]);
        frame_in(h, viewport, vec![button(at, false)]);
        h.frames(2);
    };
    let top = |h: &Harness| h.app.session.active().unwrap().doc.node(a).unwrap().geometric_bounds().unwrap().y0;

    click(&mut h, Role::Button, "Select art of A");
    let from = top(&h);
    h.key_in(viewport, Key::ArrowDown);
    let step = h.app.session.prefs.keyboard_increment;
    assert!((top(&h) - from - step).abs() < 1e-6, "Down moves A by one increment, from {from} to {}", top(&h));

    click(&mut h, Role::TreeItem, "B");
    h.key_in(viewport, Key::Delete);
    let doc = &h.app.session.active().unwrap().doc;
    assert!(doc.node(b).is_none(), "Delete deletes the row clicked last");
    assert!(doc.node(a).is_some(), "Delete leaves the selected art");

    // A press in the document's own OS window is a press outside the panel.
    let document = h.float_document();
    click(&mut h, Role::TreeItem, "A");
    assert_eq!(h.app.ui.layers_ui.handed(), Some(true), "Delete is the rows'");
    let at = SCREEN.min + vec2(200.0, 200.0);
    frame_in(&mut h, document, vec![Event::PointerMoved(at), button(at, true)]);
    frame_in(&mut h, document, vec![button(at, false)]);
    assert_eq!(h.app.ui.layers_ui.handed(), None, "Delete is the canvas's again");
}

/// The window a Layers panel leaves keeps no keys of the last click in it: with the preference on, a panel docked by a
/// command after a click on a name lets go of Delete.
#[test]
fn a_layers_panel_moved_to_another_window_lets_go_of_the_last_clicks_keys() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let id = h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].clone();
    h.app.run("layer.setProps", json!({"ids": [id], "name": "A"})).unwrap();
    let layer = h.app.session.active().unwrap().doc.layers[0].id;
    h.app.session.active_mut().unwrap().layers_open.set(layer, true);
    h.app.run("prefs.set", json!({"key": "arrowKeysNudgeAfterLayersClick", "value": true})).unwrap();
    let viewport = h.float("layers");
    h.frames(2);
    let at = h.control(viewport, Role::TreeItem, "A").center();
    frame_in(&mut h, viewport, vec![Event::PointerMoved(at), button(at, true)]);
    frame_in(&mut h, viewport, vec![button(at, false)]);
    h.frames(2);
    assert_eq!(h.app.ui.layers_ui.handed(), Some(true), "Delete is the rows'");
    h.app.run("window.panel.dock", json!({"panel": "layers"})).unwrap();
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    h.frames(3);
    assert!(panel_body_shown(&h.app, "layers"), "the dock shows the panel");
    assert_eq!(h.app.ui.layers_ui.handed(), None, "the docked panel has none of the old window's keys");
}

/// While a dialog shows, the palette windows are hidden and leave the canvas uncovered.
#[test]
fn a_hidden_palette_window_does_not_cover_the_canvas() {
    let mut h = Harness::new();
    let (_, middle) = palette_over_canvas(&mut h);
    crate::menus::invoke(&mut h.app, "view.rotate", json!({}));
    h.frames(2);
    assert!(h.app.any_dialog_open(), "the Rotate View dialog shows");
    assert!(!os_window_at(&h.app, &h.ctx, middle), "a palette hidden behind a dialog covers nothing");
    let ctx = h.app.ui_ctx.clone().expect("a frame ran");
    let id = h.app.dialogs().expect("a window").with(|host| host.open_dialogs().last().map(|d| d.id)).expect("a dialog is open");
    assert!(h.app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, id)), "the dialog took the answer");
    crate::dialogs::host::pump(&mut h.app, &ctx);
    // The palettes show again in the pass after the one that saw the dialog gone, which that pass asks for.
    h.frames(3);
    assert!(!h.app.any_dialog_open(), "the dialog closed");
    assert!(os_window_at(&h.app, &h.ctx, middle), "the palette covers the canvas again once the dialog closes");
}

/// The rect, in the main window, of the topmost node of `full`'s access tree named `name`.
fn main_node(full: &egui::FullOutput, name: &str) -> Option<Rect> {
    let update = full.platform_output.accesskit_update.as_ref()?;
    let rect = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
    let named = update.nodes.iter().filter(|(_, node)| node.label() == Some(name));
    named.filter_map(|(_, node)| node.bounds().map(rect)).min_by(|a, b| a.top().total_cmp(&b.top()))
}

/// A floating Gradient panel under the Select menu stays shown while the menu is open over it: its window gets no
/// `Visible(false)` and draws every frame, and the menu shows in a window of its own that covers the panel's. Escape
/// closes the menu, whose window then draws no more frames, and the panel still shows.
#[test]
fn a_floating_panel_stays_shown_while_a_main_menu_is_open_over_it() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    h.frames(1);
    let full = h.main_frame(vec![]);
    let title = main_node(&full, "Select").expect("the menu bar shows Select");
    let at = title.left_bottom() + vec2(0.0, 8.0);
    h.app.run("window.panel.float", json!({"panel": "gradient", "x": at.x, "y": at.y})).unwrap();
    h.frames(3);
    let panel = h.viewport("gradient");
    let frames_of = |h: &Harness, id: ViewportId| h.host.borrow().windows.get(&id).map_or(0, |w| w.frames);
    let visible = |h: &Harness| h.host.borrow().windows.get(&panel).is_some_and(|w| w.visible && w.hides == 0);
    // One frame of the app: the panel's window is still visible, was never hidden, and drew that frame.
    let shown_next_frame = |h: &mut Harness| {
        let drawn = frames_of(h, panel);
        h.frames(1);
        visible(h) && frames_of(h, panel) > drawn
    };
    assert!(shown_next_frame(&mut h), "the Gradient window shows before the menu opens");
    let before: Vec<ViewportId> = h.host.borrow().windows.keys().copied().collect();
    let click = title.center();
    h.frame(vec![Event::PointerMoved(click), button(click, true)]);
    h.frame(vec![button(click, false)]);
    for frame in 0..4 {
        assert!(shown_next_frame(&mut h), "the Gradient window still shows {frame} frames after the Select menu opened");
    }
    let host = h.host.borrow();
    let panel_rect = host.windows[&panel].rect;
    let lifted =
        host.windows.iter().find(|(id, w)| !before.contains(id) && w.visible && w.title.as_deref().is_some_and(|title| title.starts_with("layer ")));
    let (&menu_id, menu) = lifted.expect("the Select menu shows in a window above the panel's");
    assert!(menu.rect.intersects(panel_rect), "the menu's window covers part of the Gradient window");
    assert!(menu.texts.iter().any(|(text, _)| text == "All"), "the menu's window draws the Select menu's rows");
    drop(host);
    let open_frames = frames_of(&h, menu_id);
    h.frames(1);
    assert!(frames_of(&h, menu_id) > open_frames, "the open menu's window draws every frame");
    h.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    // The menu's window may draw a few more frames while it closes; within six frames it stops.
    let mut stopped = None;
    for frame in 0..6 {
        let drawn = frames_of(&h, menu_id);
        assert!(shown_next_frame(&mut h), "the Gradient window shows {frame} frames after Escape");
        if frames_of(&h, menu_id) == drawn {
            stopped = Some(drawn);
            break;
        }
    }
    let stopped = stopped.expect("Escape closed the menu: its window stops drawing within six frames");
    for frame in 0..3 {
        assert!(shown_next_frame(&mut h), "the Gradient window shows {frame} frames after the menu closed");
    }
    assert_eq!(frames_of(&h, menu_id), stopped, "the closed menu's window draws no more frames");
}

/// A library panel's window that the OS moves in the frame its Next Library button shows another library stays
/// where the OS put it: the button changes the workspace in the dock's pass, and the move lands in a later pass.
#[test]
fn a_native_window_the_os_moves_while_its_panel_shows_the_next_library_stays_put() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let opened = h.app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    let panel = opened["panel"].as_str().expect("the library's panel id").to_string();
    h.frames(3);
    let viewport = h.viewport(&panel);
    let next = h.control(viewport, Role::Button, "Next Library").center();
    for events in [vec![Event::PointerMoved(next)], vec![button(next, true)]] {
        frame_in(&mut h, viewport, events);
    }
    let start = h.host.borrow().windows[&viewport].rect;
    let moved = start.translate(vec2(150.0, 110.0));
    h.host.borrow_mut().windows.get_mut(&viewport).unwrap().rect = moved;
    frame_in(&mut h, viewport, vec![button(next, false)]);
    h.frames(5);
    let shown = h.app.ui.library_panels.iter().map(crate::panels::library_panel::LibraryPanel::panel).find(|p| *p != panel);
    let shown = shown.expect("the panel shows another library");
    assert_eq!(window_viewport(&h.app, &shown), Some(viewport), "the same window holds the next library");
    assert_eq!(h.host.borrow().windows[&viewport].rect, moved, "the window stays where the OS moved it");
    let window = layout_of(&h.app.ui).floating.iter().find(|w| w.contains(&shown)).expect("the next library's window floats");
    let recorded = window.native.as_ref().and_then(|place| place.position());
    assert_eq!(recorded, Some(moved.min.into()), "the workspace records where the OS moved it");
}

/// A palette closed by the OS in the pass that the OS also reports it moved keeps the moved
/// placement as the place it reopens at.
#[test]
fn a_palette_closed_as_it_moves_remembers_the_move() {
    let mut h = Harness::new();
    let panel = "swatches";
    let viewport = h.float(panel);
    h.frames(3);
    let start = h.host.borrow().windows[&viewport].rect;
    let before = h.app.ui.float_rects.get(panel).and_then(|saved| saved.native.as_ref()?.position());
    assert_eq!(before, Some(start.min.into()), "the open palette's record holds where it is");
    let moved = start.translate(start.size());
    {
        let mut host = h.host.borrow_mut();
        let window = host.windows.get_mut(&viewport).unwrap();
        window.rect = moved;
        window.close_requested = true;
    }
    h.frame(vec![]);

    assert!(floating_window(layout_of(&h.app.ui), panel).is_none(), "the platform close takes the palette off the desktop");
    let saved = h.app.ui.float_rects.get(panel).and_then(|saved| saved.native.as_ref()?.position());
    assert_eq!(saved, Some(moved.min.into()), "the record holds the place the OS reported in the closing pass");
}

/// Discover's Escape request saves the native placement reported in the same pass.
#[test]
fn a_palette_that_requests_close_as_it_moves_remembers_the_move() {
    let mut h = Harness::new();
    h.ctx.enable_accesskit();
    let panel = crate::panels::discover::ID;
    let viewport = h.float(panel);
    let search = h.control(viewport, Role::TextInput, "Search").center();
    for events in [vec![Event::PointerMoved(search)], vec![button(search, true)], vec![button(search, false)]] {
        frame_in(&mut h, viewport, events);
    }
    h.key_in(viewport, Key::P);
    assert_eq!(h.app.ui.discover.query, "p", "typing in the native search field updates Discover's query");
    let start = h.host.borrow().windows[&viewport].rect;
    let before = h.app.ui.float_rects.get(panel).and_then(|saved| saved.native.as_ref()?.position());
    assert_eq!(before, Some(start.min.into()), "the open palette's record holds its starting position");

    let moved = start.translate(start.size());
    h.host.borrow_mut().windows.get_mut(&viewport).unwrap().rect = moved;
    let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    frame_in(&mut h, viewport, vec![escape]);

    assert!(floating_window(layout_of(&h.app.ui), panel).is_none(), "Escape in Discover's search field closes the palette in the same frame");
    let saved = h.app.ui.float_rects.get(panel).and_then(|saved| saved.native.as_ref()?.position());
    assert_eq!(saved, Some(moved.min.into()), "the record holds the position the OS reported in the closing pass");
}
