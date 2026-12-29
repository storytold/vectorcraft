/// A keyboard on one context, so egui keeps the keys held down from frame to frame and marks a
/// held key's later presses as repeats, with the frame times the test sets. A frame runs the app's own
/// `tick` and `ui`.
struct Keyboard {
    ctx: egui::Context,
}

impl Keyboard {
    fn new() -> Self {
        Self { ctx: crate::testing::ui_context() }
    }

    /// One frame at `time` seconds delivering `events`.
    fn frame(&self, app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>) {
        self.frame_with_focus(app, time, events, true);
    }

    /// [`Self::frame`], with the window having the keyboard (`focused`) or not.
    fn frame_with_focus(&self, app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>, focused: bool) {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
        crate::testing::app_frame(app, &self.ctx, egui::RawInput { events, screen_rect, time: Some(time), focused, ..Default::default() });
    }

    /// `key` pressed (or repeated while it is down) at `time`, typing `letter`, then the pass the app
    /// asks for after it, 10 ms later.
    fn press(&self, app: &mut VectorcraftApp, time: f64, key: Key, letter: &str) {
        self.frame(app, time, vec![key_event(key, true), egui::Event::Text(letter.into())]);
        if self.ctx.has_requested_repaint() {
            self.frame(app, time + 0.01, vec![]);
        }
    }

    fn release(&self, app: &mut VectorcraftApp, time: f64, key: Key) {
        self.frame(app, time, vec![key_event(key, false)]);
    }

    fn press_s(&self, app: &mut VectorcraftApp, time: f64) {
        self.press(app, time, Key::S, "s");
    }

    fn release_s(&self, app: &mut VectorcraftApp, time: f64) {
        self.release(app, time, Key::S);
    }
}

/// The press or release of `key`.
fn key_event(key: Key, pressed: bool) -> egui::Event {
    egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: egui::Modifiers::NONE }
}

/// A document with a selected rectangle and the Pen tool chosen.
fn pen_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap();
    app.select_tool("pen");
    app
}

/// S held from 0 s, its repeats at `repeats`, let go at `release`.
fn hold_s(app: &mut VectorcraftApp, keys: &Keyboard, repeats: &[f64], release: f64) {
    keys.press_s(app, 0.0);
    assert_eq!(app.session.tool_id(), "scale", "the press chooses Scale");
    for &t in repeats {
        keys.press_s(app, t);
        assert_eq!(app.session.tool_id(), "scale", "a repeat at {t} s keeps Scale");
    }
    keys.release_s(app, release);
}
