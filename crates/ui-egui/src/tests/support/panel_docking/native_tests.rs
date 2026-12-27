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

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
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
