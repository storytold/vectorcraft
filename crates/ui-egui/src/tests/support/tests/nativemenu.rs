/// A new app, after the installed fonts' scan it starts has ended: until then Type › Font lists
/// only the loaded fonts (#5483), and a scan that ends part way through a test adds items between
/// two reads of the menus.
fn app(doc: bool) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    vectorcraft_text::FontDb::global().family_list();
    if doc {
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 37, "height": 40})).unwrap();
    }
    app
}

/// The item of `bar` that runs `command`.
fn find<'a>(bar: &'a MenuBar, command: &str) -> &'a Item {
    bar.items().into_iter().find(|it| it.command.id == command).unwrap_or_else(|| panic!("no {command} item"))
}

/// A native menu can't turn a plain item into a check item in place: the app's read of the menus
/// is guarded by a state key, and these tests count the reads through a fake backend.
///
/// The fake backend: the menus the app synced, and events to report.
#[derive(Clone, Default)]
struct Fake(Rc<RefCell<(Vec<MenuBar>, Vec<MenuEvent>)>>);

impl Backend for Fake {
    fn sync(&mut self, bar: &MenuBar) {
        self.0.borrow_mut().0.push(bar.clone());
    }
    fn drain(&mut self) -> Vec<MenuEvent> {
        std::mem::take(&mut self.0.borrow_mut().1)
    }
    fn attach(&mut self, _dispatch: Dispatch) {}
}

impl Fake {
    /// How many times the app pushed the menus; the driver pushes only when the app laid them out
    /// again, so one push is one read.
    fn synced(&self) -> usize {
        self.0.borrow().0.len()
    }
    fn last(&self) -> MenuBar {
        self.0.borrow().0.last().cloned().unwrap()
    }
    fn report(&self, e: MenuEvent) {
        self.0.borrow_mut().1.push(e);
    }
}

/// The app with the fake native menu (or none), driven a whole frame at a time like the desktop
/// app.
struct Mac {
    app: VectorcraftApp,
    fake: Fake,
    ctx: egui::Context,
    time: f64,
}

impl Mac {
    fn new(native: bool) -> Self {
        let mut app = app(true);
        let fake = Fake::default();
        if native {
            app.services.native_menu = Some(NativeMenu::new(Box::new(fake.clone())));
        }
        let mut m = Mac { app, fake, ctx: crate::testing::ui_context(), time: 0.0 };
        for _ in 0..3 {
            m.frame(vec![]);
        }
        m
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.1;
        let raw = egui::RawInput {
            events,
            time: Some(self.time),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
            ..Default::default()
        };
        crate::testing::app_frame(&mut self.app, &self.ctx, raw)
    }
}

/// Run `drag` on a new app with the fake native menu, and run it again on another new app until
/// the plug-in and font generations hold still through a run (at most 20 runs). Return that app
/// and what `drag` returned. The generations are process-wide and only grow. A test running
/// alongside can bump them (a font it adds, the installed fonts' scan ending), and the app then
/// reads the menus again, so every step whose menu reads a test counts runs inside `drag`.
fn undisturbed<R>(drag: impl Fn(&mut Mac) -> R) -> (Mac, R) {
    let fonts = vectorcraft_text::FontDb::global();
    let generations = || (crate::menus::plugin_revision(), fonts.generation(), fonts.installed_fonts_ready());
    for _ in 0..20 {
        let mut m = Mac::new(true);
        let before = generations();
        let r = drag(&mut m);
        if generations() == before {
            return (m, r);
        }
    }
    panic!("tests running alongside kept bumping the generations");
}
