/// An app over `session` in a window of its own with its menu model built, in English.
pub(super) fn app_on(session: Session) -> VectorcraftApp {
    crate::i18n::set_current(Lang::EN);
    let mut app = crate::testing::windowed(VectorcraftApp::new(session, crate::Services::default()));
    let ctx = app.ui_ctx().clone().unwrap();
    crate::menus::model::refresh(&mut app, &ctx);
    app
}

/// Fires `command` from `source` and runs it as the window runs a fired command.
pub(super) fn fire(app: &mut VectorcraftApp, ctx: &egui::Context, command: CommandRef, source: FireSource) {
    let fired = Fired::new(command, source, FirePhase::Press, ctx.input(|i| i.time));
    crate::shortcuts::run_fired(app, ctx, &fired);
}

/// A pick of result `id`: the command its entry runs ([`crate::keymap::command_of`]), fired
/// from the palette.
fn pick(app: &mut VectorcraftApp, id: &str) {
    let ctx = app.ui_ctx().clone().unwrap();
    fire(app, &ctx, crate::keymap::command_of(id), FireSource::Palette);
}

/// Whether a dialog is open, the active document's undo depth and the status line.
type Outcome = (bool, Option<usize>, String);

/// The [`Outcome`] `app` shows.
fn outcome(app: &VectorcraftApp) -> Outcome {
    (app.any_dialog_open(), app.session.active().map(|st| st.history.undo.len()), app.ui.status.clone())
}

/// Why Object › Ungroup can't run in `session`: the engine's reason.
fn ungroup_reason(session: &Session) -> String {
    (vectorcraft_engine::find_command("object.ungroup").unwrap().enabled)(session).unwrap_err().to_string()
}

/// A Multi document with nothing selected, open in a window, and why Ungroup can't run in it.
fn nothing_selected() -> (Window, String) {
    let mut session = Fixture::Multi.session();
    session.execute("select.none", &json!({})).unwrap();
    let why = ungroup_reason(&session);
    (Window::on(session), why)
}

/// The hint result `id`'s row shows while it can't run, or `None` while it can.
fn hint_of(resolved: &ResolvedCommand) -> Option<String> {
    (!resolved.enabled).then(|| resolved.hint.as_deref().unwrap_or_default().to_string())
}

/// The window's size in the frames of [`Window`].
const WINDOW: egui::Vec2 = egui::vec2(1280.0, 900.0);

/// The whole window, drawn a frame at a time in English with screen readers on.
pub(super) struct Window {
    pub(super) app: VectorcraftApp,
    pub(super) ctx: egui::Context,
    time: f64,
}

impl Window {
    /// A document whose rectangle is selected.
    pub(super) fn new() -> Window {
        let mut window = Window::on(vectorcraft_engine::Session::new());
        window.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        window.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        assert!(!window.app.session.doc().unwrap().selection.is_empty());
        window.frame(vec![]);
        window
    }

    /// The app over `session`, after two frames.
    pub(super) fn on(session: Session) -> Window {
        crate::i18n::set_current(Lang::EN);
        let app = VectorcraftApp::new(session, crate::Services::default());
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut window = Window { app, ctx, time: 0.0 };
        window.frame(vec![]);
        window.frame(vec![]);
        window
    }

    /// One frame of the whole window with `events`: its screen-reader tree.
    pub(super) fn frame(&mut self, events: Vec<egui::Event>) -> Vec<egui::accesskit::Node> {
        self.time += 0.1;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW);
        let input = egui::RawInput { time: Some(self.time), screen_rect: Some(screen), events, ..Default::default() };
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, input);
        out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
    }

    /// Result `id`'s command as the palette's row shows it after the last frame.
    fn resolved(&self, id: &str) -> Arc<ResolvedCommand> {
        commands::resolve(&self.ctx, crate::keymap::command_of(id))
    }
}
