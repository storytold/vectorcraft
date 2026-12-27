/// One frame of the whole app with `events`.
fn step(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    crate::testing::app_frame(
        app,
        ctx,
        egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))), events, ..Default::default() },
    )
}

fn key(key: Key, text: &str) -> Vec<Event> {
    let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let mut events = vec![press(true)];
    if !text.is_empty() {
        events.push(Event::Text(text.into()));
    }
    events.push(press(false));
    events
}

/// The Circle tool in the whole app before the first point.
fn circle_tool() -> (VectorcraftApp, egui::Context) {
    circle_tool_with(Default::default())
}

/// [`circle_tool`] with `services`.
fn circle_tool_with(services: crate::Services) -> (VectorcraftApp, egui::Context) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    app.select_tool("circle");
    let ctx = crate::testing::window_context();
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    (app, ctx)
}

/// The Circle tool in the whole app with its first point at (100, 100) and the pointer 40 pt to its right.
fn first_point() -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = circle_tool();
    place_first_point(&mut app, &ctx);
    (app, ctx)
}

/// Clicks the Circle tool's first point at (100, 100) and moves the pointer 40 pt to its right.
fn place_first_point(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let view = app.canvas_view().unwrap();
    let at = view.to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(app, ctx, vec![Event::PointerMoved(at)]);
    step(app, ctx, vec![button(true)]);
    step(app, ctx, vec![button(false)]);
    step(app, ctx, vec![Event::PointerMoved(view.to_screen(Point::new(140.0, 100.0)))]);
}

fn shown(app: &mut VectorcraftApp) -> Option<Vec<ValueCell>> {
    let view = app.view_info();
    cells(&app.session.overlays(view)).map(<[ValueCell]>::to_vec)
}

fn circle(app: &VectorcraftApp) -> Option<craft_geom::Rect> {
    let st = app.session.active().unwrap();
    let id = st.selection.objects.first()?;
    st.doc.node(*id)?.geometric_bounds()
}

/// A system clipboard holding the text of another app's copy, none when it is empty.
struct Board(String);

impl ClipboardBackend for Board {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(flavors.len())
    }

    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Ok((mimes.contains(&TEXT) && !self.0.is_empty()).then(|| Flavor::text(self.0.as_str())))
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&TEXT) && !self.0.is_empty()
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// The Circle tool before its first point in a document with one rectangle, a copy of it on the app's clipboard and
/// `text` on the system clipboard.
fn with_clipboard(text: &str) -> (VectorcraftApp, egui::Context) {
    let services = crate::Services { clipboard: Some(Box::new(Board(text.to_owned()))), ..Default::default() };
    let (mut app, ctx) = circle_tool_with(services);
    let id = app.session.execute("shape.rectangle", &json!({"x": 250, "y": 200, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("edit.copy", &json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": []})).unwrap();
    step(&mut app, &ctx, vec![]);
    (app, ctx)
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.layers[0].children().unwrap().iter().filter(|c| !c.is_ruler_guide()).count()
}

fn chord(key: Key) -> Vec<Event> {
    let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::COMMAND };
    vec![press(true), press(false)]
}

/// A system clipboard another app holds open: the app's writes fail, and reads give the text it held before.
struct HeldOpen(String);

impl ClipboardBackend for HeldOpen {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Err(ClipboardError::Other("another app has the clipboard open".into()))
    }

    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Ok(mimes.contains(&TEXT).then(|| Flavor::text(self.0.as_str())))
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&TEXT)
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// The Circle tool before its first point after a Copy of the text `25` whose formats could not be written while the
/// clipboard held `99`.
fn after_a_failed_copy() -> (VectorcraftApp, egui::Context) {
    after_a_failed_copy_with(crate::Services { clipboard: Some(Box::new(HeldOpen("99".into()))), ..Default::default() })
}

/// [`after_a_failed_copy`] with `services`, whose clipboard fails the Copy's write.
fn after_a_failed_copy_with(services: crate::Services) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = circle_tool_with(services);
    let source = app.run("text.create", json!({"x": 300, "y": 250, "text": "25", "size": 12, "color": "#000000"})).unwrap()["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 2}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    crate::background::wait_all(&mut app);
    app.select_tool("circle");
    step(&mut app, &ctx, vec![]);
    (app, ctx)
}

/// What the status bar says when a paste finds the clipboard held open by another app.
const BUSY_PASTE: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";

/// Clicks the Edit menu's title, which opens or closes the menu.
fn click_edit_menu(app: &mut VectorcraftApp, ctx: &egui::Context) {
    click_menu(app, ctx, "Edit");
}

fn click_menu(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) {
    let out = step(app, ctx, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default();
    let title = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::MenuItem && n.label() == Some(name));
    let at = title.and_then(|(_, n)| n.bounds()).map(|r| pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)).unwrap();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
        step(app, ctx, events);
    }
}

/// A system clipboard another app holds open: every read is `Busy`.
struct Occupied;

impl ClipboardBackend for Occupied {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn read(&mut self, _: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn has(&mut self, _: &[&str]) -> bool {
        true
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// The text of each copy the frames' outputs ask the platform to make.
fn copied(outs: &[egui::FullOutput]) -> Vec<String> {
    outs.iter()
        .flat_map(|out| &out.platform_output.commands)
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The ids of the selected objects.
fn selected(app: &VectorcraftApp) -> Vec<vectorcraft_doc::NodeId> {
    app.session.active().unwrap().selection.objects.clone()
}

/// [`with_clipboard`] with a second rectangle, not the copied one, selected, the first point placed and `typed` typed
/// in the box.
fn typed_with_art_selected(typed: &[(Key, &str)]) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = with_clipboard("");
    let id = app.session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 30, "height": 30})).unwrap()["id"].clone();
    place_first_point(&mut app, &ctx);
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    for (k, text) in typed {
        step(&mut app, &ctx, key(*k, text));
    }
    step(&mut app, &ctx, vec![]);
    assert!(app.session.tool_value_box_open() && !selected(&app).is_empty(), "the box is open with art selected");
    (app, ctx)
}

/// A press of `key` with Cmd held and the clipboard `event` sent with it, as the desktop and the web send a Copy or Cut
/// chord.
fn clip_chord(key: Key, event: Event) -> Vec<Event> {
    let [press, release] = <[Event; 2]>::try_from(chord(key)).unwrap();
    vec![Event::ModifiersChanged(Modifiers::COMMAND), press, event, release, Event::ModifiersChanged(Modifiers::NONE)]
}
