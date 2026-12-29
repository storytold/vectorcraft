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
