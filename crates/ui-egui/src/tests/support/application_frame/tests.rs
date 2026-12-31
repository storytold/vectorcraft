/// The main window of a Mac whose host can take the frame away, with `documents` open.
struct Window {
    app: VectorcraftApp,
    ctx: egui::Context,
    /// The host has the window over the screen.
    over_screen: bool,
}

impl Window {
    fn new(documents: usize) -> Window {
        let ctx = crate::testing::window_context();
        craft::ui::testing::windows::set_os(&ctx, craft::host::target::Os::Mac);
        let mut app = crate::testing::windowed_in(VectorcraftApp::new(Session::new(), Default::default()), &ctx);
        app.support_frame_off();
        for _ in 0..documents {
            app.run("file.new", json!({ "width": 400, "height": 300 })).unwrap();
        }
        Window { app, ctx, over_screen: false }
    }

    /// One frame as the desktop app runs it.
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
        let raw = RawInput { screen_rect: Some(screen), max_texture_side: Some(8192), events, ..Default::default() };
        let over = self.over_screen;
        let mut wanted = false;
        let out = crate::testing::part_frame(&mut self.app, &self.ctx, raw, |app, ui| {
            wanted = app.follow_frame(ui.ctx(), false, over);
            app.tick(ui.ctx());
            app.ui(ui);
        });
        self.over_screen = wanted;
        out
    }

    fn settle(&mut self) -> egui::FullOutput {
        for _ in 0..4 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    fn run(&mut self, id: &str, p: Value) -> Result<Value, String> {
        self.app.run(id, p)
    }

    fn floating(&self) -> usize {
        self.app.ui.floating.len()
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![press(at, true)]);
        self.frame(vec![press(at, false)]);
    }
}

fn press(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// Where the frame drew the controls and groups named `name`.
fn named(out: &egui::FullOutput, name: &str) -> Vec<Rect> {
    let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |update| &update.nodes[..]);
    let at = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
    nodes.iter().filter(|(_, node)| node.label() == Some(name)).filter_map(|(_, node)| node.bounds().map(at)).collect()
}

fn center_of(out: &egui::FullOutput, name: &str) -> Pos2 {
    named(out, name).first().unwrap_or_else(|| panic!("{name} shows")).center()
}
