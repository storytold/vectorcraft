/// The bar's access name, as the framework's `TaskBar` gives it.
pub(crate) const BAR: &str = "Contextual Task Bar";

/// The room of a canvas fixture.
const CANVAS_ROOM: Vec2 = vec2(1000.0, 700.0);

/// An app shown in a framework fixture. The fixture's closure owns what it shows, so the app lives in
/// an `Rc<RefCell<..>>` that [`driven`] moves it into and back out of.
pub(crate) struct Rig {
    app: Rc<RefCell<VectorcraftApp>>,
    /// The fixture, for the input a test sends beyond a click.
    pub(crate) fx: Fixture,
}

impl Rig {
    /// The shown app, for commands and reads between frames.
    pub(crate) fn app(&self) -> RefMut<'_, VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// Runs the commands the frames since the last call fired, as the window runs them, and gives the fixture the
    /// app's input for the next frame.
    pub(crate) fn run_fired(&mut self) {
        crate::testing::fixture_input(&mut self.app.borrow_mut(), &mut self.fx);
    }

    /// Frames until the app is at rest, with the commands they fired run.
    fn settle(&mut self) -> &mut Fixture {
        self.run_fired();
        self.fx.settle();
        self.run_fired();
        &mut self.fx
    }

    /// The node named `name` once the frames have settled.
    pub(crate) fn target(&mut self, name: &str) -> Option<Target> {
        self.settle().by_label(name)
    }

    /// Clicks the node named `name`.
    pub(crate) fn click(&mut self, name: &str) {
        self.click_with(name, Modifiers::NONE);
    }

    /// Clicks the node named `name` with `mods` held.
    pub(crate) fn click_with(&mut self, name: &str, mods: Modifiers) {
        let target = self.target(name).unwrap_or_else(|| panic!("no node named {name:?}"));
        self.fx.hold(mods).click(&target).hold(Modifiers::NONE);
        self.settle();
    }

    /// The runs of text the latest frame painted, with their rects.
    fn texts(&mut self) -> Vec<(String, Rect)> {
        self.settle().texts().iter().map(|t| (t.text.clone(), t.rect)).collect()
    }

    /// Where `text` is painted: a run of it, or a field's value painted as its number with the unit as the next run
    /// on its row ("10 pt" as "10" then "pt").
    fn painted(&mut self, text: &str) -> Vec<Rect> {
        let texts = self.texts();
        let unit_after = |r: &Rect, unit: &str| {
            texts
                .iter()
                .filter(|(_, u)| u.left() >= r.right() && (u.center().y - r.center().y).abs() < 4.0)
                .min_by(|a, b| a.1.left().total_cmp(&b.1.left()))
                .is_some_and(|(t, _)| t == unit)
        };
        // "10 pt" and "360°": the number, then its unit.
        let split = text.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))).map(|i| (&text[..i], text[i..].trim()));
        let parts = split.filter(|(number, unit)| !number.is_empty() && !unit.is_empty());
        texts.iter().filter(|(t, r)| t == text || parts.is_some_and(|(number, unit)| t == number && unit_after(r, unit))).map(|(_, r)| *r).collect()
    }

    fn has_text(&mut self, text: &str) -> bool {
        !self.painted(text).is_empty()
    }

    /// Types `value` into the field painting `field` and presses Enter.
    fn type_into(&mut self, field: &str, value: &str) {
        // The first in reading order: the frame paints the fields in an order of its own.
        let first = self.painted(field).into_iter().min_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
        let at = first.unwrap_or_else(|| panic!("no `{field}` painted")).center();
        self.enter_value(at, value);
    }

    fn enter_value(&mut self, at: Pos2, value: &str) {
        self.fx.click_at(at);
        // A click on a field that already has the keyboard (a popover gives its first field the keyboard as it
        // opens) places the caret: the whole field is selected, so the text typed replaces it.
        self.fx.key(Key::A, Modifiers::COMMAND);
        self.fx.type_text(value);
        self.fx.key(Key::Enter, Modifiers::NONE);
        self.settle();
    }
}

/// Shows `show` in a fixture of `room` for the length of `f`; the test keeps its own `app`.
pub(super) fn driven<R>(app: &mut VectorcraftApp, room: Vec2, show: fn(&mut VectorcraftApp, &mut Ui), f: impl FnOnce(&mut Rig) -> R) -> R {
    let held = Rc::new(RefCell::new(std::mem::replace(app, VectorcraftApp::new(Session::new(), Default::default()))));
    let shown = Rc::clone(&held);
    let mut fx = Fixture::new(move |ui| show(&mut shown.borrow_mut(), ui));
    fx.room(room);
    crate::testing::install(fx.ctx());
    // The window's dialog host is the fixture's, as a real window's frame gives the app its context.
    held.borrow_mut().adopt_context(fx.ctx());
    let mut rig = Rig { app: held, fx };
    rig.run_fired();
    let out = f(&mut rig);
    rig.run_fired();
    let Rig { app: held, fx } = rig;
    drop(fx);
    *app = Rc::into_inner(held).expect("the fixture's closure is gone").into_inner();
    out
}

/// [`driven`] on the canvas.
pub(crate) fn on_canvas<R>(app: &mut VectorcraftApp, f: impl FnOnce(&mut Rig) -> R) -> R {
    driven(
        app,
        CANVAS_ROOM,
        |app, ui| {
            crate::addons::select::link_status::refresh(app, ui.input(|input| input.time));
            canvas::show(app, ui);
        },
        f,
    )
}

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

fn id(v: serde_json::Value) -> u64 {
    v["id"].as_u64().unwrap()
}

fn kind(app: &VectorcraftApp, id: u64) -> NodeKind {
    app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind.clone()
}

fn select(app: &mut VectorcraftApp, ids: &[u64]) {
    app.run("select.set", json!({"ids": ids})).unwrap();
}

/// Clicks the canvas's node named `name`.
pub(crate) fn click(app: &mut VectorcraftApp, name: &str) {
    on_canvas(app, |rig| rig.click(name));
}

/// Turns the bar's action or chip `action` on or off (`window.taskBar.actions`).
fn show_action(app: &mut VectorcraftApp, action: &str, visible: bool) {
    let r = app.run("window.taskBar.actions", json!({"action": action, "visible": visible})).unwrap();
    assert_eq!(r, json!({"action": action, "visible": visible}));
}

fn two_shapes(app: &mut VectorcraftApp) -> [u64; 2] {
    let a = id(app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 120, "height": 100})).unwrap());
    let b = id(app.run("shape.ellipse", json!({"x": 70, "y": 60, "width": 50, "height": 50})).unwrap());
    [a, b]
}

fn compound(app: &mut VectorcraftApp) -> u64 {
    let ids = two_shapes(app);
    select(app, &ids);
    id(app.run("object.compoundPath.make", json!({})).unwrap())
}

fn clipping_group(app: &mut VectorcraftApp) -> u64 {
    let ids = two_shapes(app);
    select(app, &ids);
    let g = id(app.run("object.clippingMask.make", json!({})).unwrap());
    select(app, &[g]);
    g
}

/// Places a 2 by 2 pixel image from `dir` and returns its id.
fn place_image(app: &mut VectorcraftApp, dir: &crate::tests_folder::Folder) -> u64 {
    place_tile(app, dir, false)
}

/// Places a 2 by 2 pixel image from `dir`, `link`ed or embedded, and returns its id.
fn place_tile(app: &mut VectorcraftApp, dir: &crate::tests_folder::Folder, link: bool) -> u64 {
    let raw = [0u8, 128, 255, 255].repeat(4);
    let image = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    let png = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let path = dir.file("tile.png", &png);
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    app.run("file.place", json!({"path": path, "link": link})).unwrap();
    let img = app.session.active().unwrap().selection.objects[0].0;
    assert!(matches!(kind(app, img), NodeKind::Image(im) if im.link.is_some() == link));
    img
}

/// Gives `app` a file service that can ask for a file, as the desktop's does, and returns it.
fn can_pick(app: &mut VectorcraftApp) -> std::sync::Arc<craft::host::ScriptedFiles> {
    let files = std::sync::Arc::new(craft::host::ScriptedFiles::held());
    crate::tests::picks::install_files(app, files.clone());
    files
}

/// Saves a document holding a rectangle in `dir`, places it linked in the document that was active and
/// returns the placed document's id.
fn place_document(app: &mut VectorcraftApp, dir: &crate::tests_folder::Folder) -> u64 {
    let path = dir.join("badge.vectorcraft").to_string_lossy().into_owned();
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    app.run("document.save", json!({ "path": path })).unwrap();
    app.run("file.close", json!({})).unwrap();
    app.run("file.place", json!({"path": path, "link": true})).unwrap();
    let placed = app.session.active().unwrap().selection.objects[0].0;
    assert!(matches!(kind(app, placed), NodeKind::PlacedDocument(_)));
    placed
}

/// An image selected with a new ellipse.
fn image_with_art(app: &mut VectorcraftApp) {
    let dir = crate::tests_folder::Folder::new("ui-taskbar-rows");
    let img = place_image(app, &dir);
    let shape = id(app.run("shape.ellipse", json!({"x": 150, "y": 100, "width": 60, "height": 60})).unwrap());
    select(app, &[img, shape]);
}

fn live(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::LiveShape {
    match kind(app, id) {
        NodeKind::Path { live: Some(l), .. } => *l,
        k => panic!("not a live shape: {k:?}"),
    }
}

fn locked(app: &VectorcraftApp, id: u64) -> bool {
    app.session.active().unwrap().doc.node(NodeId(id)).unwrap().locked
}

/// Point type "Hello" at 20 pt, made with `tool` and edited by it as after a click with it.
fn edited_type(app: &mut VectorcraftApp, tool: &str) -> u64 {
    app.run("tool.select", json!({ "tool": tool })).unwrap();
    let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello", "size": 20})).unwrap());
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    assert!(crate::panels::character::text_editing(app).is_some(), "{tool} edits the type");
    t
}

/// The size of each run of type `t`, with its text.
fn sizes(app: &VectorcraftApp, t: u64) -> Vec<(String, f64)> {
    match kind(app, t) {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.size)).collect(),
        k => panic!("{k:?}"),
    }
}

/// Type selected with the Selection tool, so the bar shows its Font Size beside the font controls; its id.
fn type_with_a_size_list(app: &mut VectorcraftApp) -> u64 {
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let t = id(app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello", "size": 20})).unwrap());
    select(app, &[t]);
    t
}

/// The control named `name` in the bar, apart from one of that name elsewhere on the canvas.
fn in_bar(rig: &mut Rig, name: &str) -> Option<Target> {
    let bar = rig.target(BAR)?.rect;
    let tree = rig.fx.tree();
    let keys: Vec<_> = tree.keys().into_iter().filter(|key| tree.name_of(*key) == Some(name)).collect();
    keys.into_iter().filter_map(|key| rig.fx.target(key)).find(|t| bar.contains(t.rect.center()))
}

/// Clicks the control named `name` in the bar.
fn click_in_bar(rig: &mut Rig, name: &str) {
    let target = in_bar(rig, name).unwrap_or_else(|| panic!("no {name:?} in the bar"));
    rig.fx.click(&target);
    rig.settle();
}

/// Whether the dialog of `kind` is open.
fn dialog_open(rig: &mut Rig, kind: &str) -> bool {
    let open = rig.app().dialogs().map(|d| d.with(|host| host.open_dialogs())).unwrap_or_default();
    open.iter().any(|d| d.key.as_deref() == Some(kind))
}

/// The title of the command `id`.
pub(crate) fn command_title(id: &str) -> &'static str {
    crate::menus::UI_COMMANDS.iter().find(|c| c.0 == id).map(|c| c.1).unwrap_or_else(|| panic!("no command {id}"))
}
