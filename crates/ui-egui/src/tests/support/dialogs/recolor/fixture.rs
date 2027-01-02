/// Recolor Artwork over an app, in a window-sized fixture.
pub(crate) struct Recolor {
    fixture: Fixture,
    app: Rc<RefCell<VectorcraftApp>>,
}

impl Recolor {
    /// `app` in a fixture whose frames run the window's dialog host and then the app's dialog pump.
    pub(crate) fn new(app: VectorcraftApp) -> Self {
        let app = Rc::new(RefCell::new(app));
        let shared = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| {
            let mut app = shared.borrow_mut();
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            let ctx = ui.ctx().clone();
            crate::dialogs::host::pump(&mut app, &ctx);
        });
        fixture.in_room(Room::Window);
        *app.borrow_mut().ui_ctx_mut() = Some(fixture.ctx().clone());
        Recolor { fixture, app }
    }

    /// The app, for commands and the document; drop it before the next frame.
    pub(crate) fn app(&self) -> RefMut<'_, VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// The dialog's id on the host.
    fn id() -> DialogId {
        dialog_id(KIND)
    }

    /// Runs `f` on the window's dialog host with the fixture's context; `None` without a window.
    pub(crate) fn host<R>(&self, f: impl FnOnce(&mut DialogHost, &egui::Context) -> R) -> Option<R> {
        let dialogs = self.app.borrow().dialogs()?;
        let ctx = self.fixture.ctx().clone();
        Some(dialogs.with(|host| f(host, &ctx)))
    }

    /// One frame without input.
    pub(crate) fn frame(&mut self) -> &mut Self {
        self.fixture.frame(Vec::new());
        self
    }

    /// One frame with `events` and `modifiers` held.
    pub(crate) fn frame_with(&mut self, events: Vec<Event>, modifiers: Modifiers) -> &mut Self {
        self.fixture.hold(modifiers);
        self.fixture.frame(events);
        self.fixture.hold(Modifiers::NONE);
        self
    }

    /// Frames until the window comes to rest.
    pub(crate) fn settled(&mut self) -> &mut Self {
        self.fixture.settle();
        self
    }

    /// Sets `field` as `ui.dialog.set` does, before the next frame; a refused value leaves the
    /// dialog as it was.
    pub(crate) fn set(&mut self, field: &str, value: Value) -> Result<(), String> {
        self.host(|host, ctx| host.set_json_field(ctx, Self::id(), field, value)).unwrap_or_else(|| Err("no window".into()))
    }

    /// Cancel as `ui.dialog.cancel` gives it, and the frame in which the preview goes.
    pub(crate) fn cancel(&mut self) {
        self.host(|host, ctx| host.cancel_by_id(ctx, Self::id()));
        self.frame();
    }

    /// The control named `label`.
    pub(crate) fn by_label(&self, label: &str) -> Option<Target> {
        self.fixture.by_label(label)
    }

    /// The control named `label`; a trial without it fails.
    fn target(&self, label: &str) -> Target {
        self.by_label(label).unwrap_or_else(|| panic!("no control named {label:?}"))
    }

    /// A click on the control named `label`.
    pub(crate) fn click_label(&mut self, label: &str) -> &mut Self {
        let target = self.target(label);
        self.fixture.click(&target);
        self
    }

    /// Two clicks on the control named `label` within the double-click time, after it: clicks before them are not
    /// counted with them.
    pub(crate) fn double_click(&mut self, label: &str) -> &mut Self {
        self.fixture.advance(1.0);
        let at = self.target(label).center();
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.fixture.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false, true, false] {
            self.fixture.frame(vec![button(pressed)]);
        }
        self
    }
}
