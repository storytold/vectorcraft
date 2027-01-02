/// Draws part of the window's chrome over the app.
type Draw = Box<dyn FnMut(&mut crate::VectorcraftApp, &mut egui::Ui)>;

/// The app with part of its chrome shown in a framework fixture. Every frame runs on the fixture's one context, so a
/// press and its release, or a hover and its tooltip, reach the same widgets. The part shown can change between
/// frames ([`Shown::draw`]), as the window shows the tabs, the bars and Properties side by side. The commands the
/// frames fire run as the window runs them.
struct Shown {
    fixture: Fixture,
    app: Rc<RefCell<crate::VectorcraftApp>>,
    draw: Rc<RefCell<Draw>>,
}

impl Shown {
    /// `draw` over `app` in a room of size `room`; no frame has run yet.
    fn new(app: crate::VectorcraftApp, room: egui::Vec2, draw: impl FnMut(&mut crate::VectorcraftApp, &mut egui::Ui) + 'static) -> Self {
        let app = Rc::new(RefCell::new(app));
        let draw: Rc<RefCell<Draw>> = Rc::new(RefCell::new(Box::new(draw)));
        let (shown, drawn) = (Rc::clone(&app), Rc::clone(&draw));
        let mut fixture = Fixture::new(move |ui| {
            let mut draw = drawn.borrow_mut();
            (*draw)(&mut shown.borrow_mut(), ui);
        });
        fixture.room(room);
        // The fixture's context is the app's window, as a host's is.
        *app.borrow_mut().ui_ctx_mut() = Some(fixture.ctx().clone());
        Shown { fixture, app, draw }
    }

    /// The app. Drop the borrow before the next frame: the frames borrow the app to draw.
    fn app(&self) -> RefMut<'_, crate::VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// Shows `draw` from the next frame on.
    fn draw(&mut self, draw: impl FnMut(&mut crate::VectorcraftApp, &mut egui::Ui) + 'static) -> &mut Self {
        *self.draw.borrow_mut() = Box::new(draw);
        self
    }

    /// One frame of the canvas, as the window draws it beside the chrome: a fit or zoom a command asked for waits for
    /// the canvas (a view request, canvas-w10 note 3). Then the status bar again, and the view keeps the rect the test
    /// gave it.
    fn canvas_pass(&mut self) -> &mut Self {
        let rect = self.app().view().map(|v| v.rect);
        self.draw(crate::canvas::show).frame(vec![]);
        if let Some(rect) = rect {
            let mut app = self.app();
            if let Some(view) = app.view_mut() {
                view.rect = rect;
            }
        }
        self.draw(status_bar_and_readouts)
    }

    /// The room every following frame shows the chrome in.
    fn room(&mut self, room: egui::Vec2) -> &mut Self {
        self.fixture.room(room);
        self
    }

    /// One frame with `events`, then the commands it fired.
    fn frame(&mut self, events: Vec<egui::Event>) -> &mut Self {
        self.run_fired();
        self.fixture.frame(events);
        self.run_fired();
        self
    }

    /// Frames with no events until the chrome is at rest, then the commands they fired.
    fn settle(&mut self) -> &mut Self {
        self.run_fired();
        self.fixture.settle();
        self.run_fired();
        self
    }

    /// Runs the commands the frames since the last call fired, as the window runs them, and gives the fixture the
    /// app's input for the next frame.
    fn run_fired(&mut self) {
        crate::testing::fixture_input(&mut self.app.borrow_mut(), &mut self.fixture);
    }

    /// Moves the fixture's clock on by `seconds` before the next frame.
    fn advance(&mut self, seconds: f64) -> &mut Self {
        self.fixture.advance(seconds);
        self
    }

    /// The control named `label` in the latest frame.
    fn find(&self, label: &str) -> Option<Target> {
        self.fixture.by_label(label)
    }

    /// A fresh frame, then the control named `label`.
    fn named(&mut self, label: &str) -> Target {
        self.frame(Vec::new());
        self.find(label).unwrap_or_else(|| panic!("no {label:?} in {:?}", self.names()))
    }

    /// The named control in the window's title bar. The Tools panel can have a control with the same name.
    fn app_bar_control(&self, prefix: &str) -> Option<Target> {
        let tree = self.fixture.tree();
        let ctx = self.fixture.ctx();
        let window = ctx.content_rect();
        let title_height = craft::ui::runtime::env::Env::of_root(ctx).tokens.size.bar.title;
        let title_bar = egui::Rect::from_min_size(window.min, egui::vec2(window.width(), title_height));
        tree.keys()
            .into_iter()
            .filter(|key| tree.role_of(*key) != Some(Role::LABEL) && tree.name_of(*key).is_some_and(|name| name.starts_with(prefix)))
            .filter_map(|key| self.fixture.target(key))
            .find(|target| title_bar.contains(target.rect.center()))
    }

    /// The names the latest frame gives screen readers.
    fn names(&self) -> Vec<String> {
        let tree = self.fixture.tree();
        tree.keys().into_iter().filter_map(|key| tree.name_of(key)).map(str::to_owned).collect()
    }

    /// Whether the latest frame names or paints `text`.
    fn shows(&self, text: &str) -> bool {
        self.find(text).is_some() || self.fixture.texts().iter().any(|t| t.text == text)
    }

    /// The latest frame's AccessKit tree.
    fn tree(&self) -> &craft::ui::runtime::egui::access::AccessTree {
        self.fixture.tree()
    }

    /// The texts the latest frame painted, with where each lies.
    fn texts(&self) -> Vec<StatusText> {
        self.fixture.texts().iter().map(|t| StatusText { text: t.text.clone(), at: t.rect.min, bounds: t.rect }).collect()
    }

    /// Clicks the control named `label`.
    fn click(&mut self, label: &str) -> &mut Self {
        let target = self.named(label);
        self.click_on(&target)
    }

    /// Clicks `target`.
    fn click_on(&mut self, target: &Target) -> &mut Self {
        self.fixture.click(target);
        self.run_fired();
        self
    }

    /// A press and release of `key`.
    fn key(&mut self, key: egui::Key) -> &mut Self {
        self.fixture.key(key, egui::Modifiers::NONE);
        self.run_fired();
        self
    }

    /// Whether the node of `target` is checked.
    fn checked(&self, target: &Target) -> bool {
        self.tree().toggled_of(target.node) == Some(Mixed::Same(true))
    }
}

/// A text the status bar painted, with where it lies.
#[derive(Debug)]
struct StatusText {
    text: String,
    at: egui::Pos2,
    bounds: egui::Rect,
}

/// The texts of the status bar at rest.
fn status_readout_frame(bar: &mut Shown) -> Vec<StatusText> {
    bar.settle().texts()
}

/// Find a required text record by prefix, failing the test when it is absent.
fn status_text<'a>(texts: &'a [StatusText], prefix: &str) -> &'a StatusText {
    texts.iter().find(|t| t.text.starts_with(prefix)).unwrap_or_else(|| panic!("missing {prefix:?}: {texts:?}"))
}

/// The status bar with its pointer position and timings, as the window fills them in after the bar.
fn status_bar_and_readouts(app: &mut crate::VectorcraftApp, ui: &mut egui::Ui) {
    super::status_bar(app, ui);
    super::status_readouts(app, ui);
}

/// The status bar shown alone over `app`, in a window 1200 points wide.
fn status_shown(mut app: crate::VectorcraftApp) -> Shown {
    super::status_bar::test_readout_region(&mut app, "en-US");
    Shown::new(app, egui::vec2(1200.0, 300.0), status_bar_and_readouts)
}

/// An English test document with a status message, its status bar shown with its render times in a window 1400 points
/// wide.
fn status_readout_app() -> Shown {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_status_bar_timings = true;
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.ui.status = "Saved recovery data for Untitled-1".to_owned();
    let mut bar = status_shown(app);
    bar.room(egui::vec2(1400.0, 300.0));
    bar
}

/// The Control bar shown alone over `app`, in a window 1600 points wide.
fn control_shown(app: crate::VectorcraftApp) -> Shown {
    Shown::new(app, egui::vec2(1600.0, 300.0), super::control_bar)
}

/// A 20 × 20 PNG, half black and half white, written to a folder `dir` of its own; its path.
fn half_png(dir: &str) -> std::path::PathBuf {
    let img = image::RgbaImage::from_fn(20, 20, |x, _| image::Rgba(if x < 10 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let dir = vectorcraft_testkit::temp_dir(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("half.png");
    std::fs::write(&path, &png).unwrap();
    path
}

/// The names of the bar's X, Y, W and H fields, in their order.
const BAR_FIELDS: [&str; 4] = ["X position", "Y position", "Width", "Height"];

/// The caption of the bar's field named `field`: the link that names it, not the field.
fn caption(bar: &Shown, field: &str) -> Option<Target> {
    let tree = bar.tree();
    bar.fixture.by_role(Role::LINK).into_iter().find(|t| tree.name_of(t.node) == Some(field))
}
