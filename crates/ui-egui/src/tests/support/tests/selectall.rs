struct App {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
    /// The window has the keyboard.
    focused: bool,
    /// The accessibility nodes of the latest frame, and the one with the keyboard.
    nodes: Vec<(NodeId, Node)>,
    focus: NodeId,
    /// The text on the platform's clipboard, which the host sends as a paste event in the frame after the app asks for
    /// it (`ViewportCommand::RequestPaste`), as egui-winit does.
    paste: Option<String>,
    asked_paste: bool,
}

impl App {
    /// A document with a 37 pt wide rectangle (selected) and a second, unselected one.
    fn new() -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        Self::over(app)
    }

    /// The same document over `app`, which already has a new document.
    fn over(mut app: VectorcraftApp) -> Self {
        app.run("shape.rectangle", json!({"x": 200, "y": 150, "width": 20, "height": 20})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 37, "height": 40})).unwrap();
        let mut a = Self::bare(app);
        for _ in 0..3 {
            a.frame(vec![]);
        }
        a
    }

    /// `app` in a window of its own, with the access tree on; no frame has run.
    fn bare(app: VectorcraftApp) -> Self {
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        Self { app, ctx, time: 0.0, focused: true, nodes: Vec::new(), focus: NodeId(0), paste: None, asked_paste: false }
    }

    /// One whole app frame with `events`, as the hosts run it; `menu`: a system menu item chosen first, as the macOS
    /// host dispatches it before the app's logic.
    fn frame_with(&mut self, mut events: Vec<Event>, menu: Option<&str>) -> egui::FullOutput {
        self.time += 0.1;
        if std::mem::take(&mut self.asked_paste)
            && let Some(text) = &self.paste
        {
            events.insert(0, Event::Paste(text.clone()));
        }
        let raw = egui::RawInput {
            events,
            time: Some(self.time),
            focused: self.focused,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
            ..Default::default()
        };
        let mut out = crate::testing::part_frame(&mut self.app, &self.ctx, raw, |app, ui| {
            if let Some(id) = menu {
                craft::ui::runtime::commands::fire(ui.ctx(), craft::keymap::CommandRef::new(id), craft::ui::runtime::commands::FireSource::Menu);
            }
            app.tick(ui.ctx());
            app.ui(ui);
        });
        if let Some(update) = out.platform_output.accesskit_update.take() {
            self.focus = update.focus;
            self.nodes = update.nodes;
        }
        self.asked_paste = out.viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::RequestPaste));
        out
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.frame_with(events, None)
    }

    fn menu(&mut self, id: &str) -> egui::FullOutput {
        self.frame_with(vec![], Some(id))
    }

    fn selected(&self) -> usize {
        self.app.session.active().unwrap().selection.objects.len()
    }
}

fn press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

fn click(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

/// The copied texts of a frame's output.
fn copied(out: &egui::FullOutput) -> Vec<String> {
    out.platform_output.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }).collect()
}

/// The rectangle of the text `text` painted last in a frame's output.
fn text_rect(out: &egui::FullOutput, text: &str) -> Rect {
    crate::tests_labels::text_shapes(out)
        .into_iter()
        .rev()
        .find(|(shape, ..)| shape.galley.text() == text)
        .map(|(shape, transform)| transform * shape.galley.rect.translate(shape.pos.to_vec2()))
        .unwrap_or_else(|| panic!("no {text:?} painted"))
}

/// Document Info open on its Objects category, after a few frames to lay it out: the last frame.
fn show_document_info(a: &mut App) -> egui::FullOutput {
    a.app.ui.doc_info.category = "objects".into();
    a.app.run("window.panel", json!({"panel": "docInfo"})).unwrap();
    let mut out = a.frame(vec![]);
    for _ in 0..3 {
        out = a.frame(vec![]);
    }
    out
}

/// Drag across the label text `text` painted in `out`, selecting it: the frame after the drag.
fn select_label_text(a: &mut App, out: &egui::FullOutput, text: &str) -> egui::FullOutput {
    let r = text_rect(out, text);
    let (from, to) = (r.left_center() + vec2(1.0, 0.0), r.right_center() - vec2(1.0, 0.0));
    a.frame(vec![Event::PointerMoved(from)]);
    a.frame(vec![click(from, true)]);
    for k in 1..=4 {
        a.frame(vec![Event::PointerMoved(from + (to - from) * k as f32 / 4.0)]);
    }
    a.frame(vec![click(to, false)]);
    a.frame(vec![])
}

/// Cmd+C or Cmd+X (`e`): the chord's frame, then the frame after it, when the keys are let go.
fn clipboard_chord(a: &mut App, e: Event) -> (egui::FullOutput, egui::FullOutput) {
    let out = a.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), e]);
    (out, a.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]))
}

/// Drag across a label in a window of its own (a floating panel's), selecting its text there. The
/// main window's labels then copy nothing on Copy or Cut, which run on the art a pass later.
fn select_label_text_in_another_window(a: &mut App) {
    let window = egui::ViewportId::from_hash_of("floating panel");
    let rect = std::cell::Cell::new(Rect::NOTHING);
    let pass = |a: &mut App, events: Vec<Event>| {
        a.time += 0.1;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0));
        let mut input = egui::RawInput { viewport_id: window, events, time: Some(a.time), screen_rect: Some(screen), ..Default::default() };
        input.viewports.insert(window, egui::ViewportInfo { parent: Some(egui::ViewportId::ROOT), ..Default::default() });
        a.ctx.run_ui(input, |ui| rect.set(ui.label("234 pt").rect)).drop_without_applying_deltas();
    };
    pass(a, vec![]);
    let (from, to) = (rect.get().left_center() + vec2(1.0, 0.0), rect.get().right_center() - vec2(1.0, 0.0));
    pass(a, vec![Event::PointerMoved(from)]);
    pass(a, vec![click(from, true)]);
    for k in 1..=4 {
        pass(a, vec![Event::PointerMoved(from + (to - from) * k as f32 / 4.0)]);
    }
    pass(a, vec![click(to, false)]);
    pass(a, vec![]);
}
