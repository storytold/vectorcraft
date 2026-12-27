/// A realistic window for headless frames: `RawInput::default()`'s viewport is huge enough for the
/// canvas texture to exceed egui's 2048-point limit.
fn screen() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))
}

/// One frame through the production entry: the framework hands the app what it accumulated, then the app ticks and
/// draws. `rerun` asks egui to discard the first pass, as the multi-pass widgets do; returns the passes run and the
/// IME descriptor of the last pass.
fn run_frame(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    events: Vec<Event>,
    between: impl FnOnce(&mut VectorcraftApp),
    rerun: bool,
) -> (usize, Option<egui::output::IMEOutput>) {
    // PLAN: assumed `craft::ui::shell::embed::before_input` and `VectorcraftApp::frame_input(FrameOutput) -> FrameInput`
    // (sh.S7, hub-w1); the shell crate's name is not in the bundle.
    craft::ui::shell::embed::before_input(ctx, |output| app.frame_input(output));
    let raw = egui::RawInput { events, screen_rect: Some(screen()), ..Default::default() };
    let mut between = Some(between);
    let mut passes = 0;
    let mut out = ctx.run_ui(raw, |ui| {
        passes += 1;
        app.tick(ui.ctx());
        if let Some(between) = between.take() {
            between(app);
        }
        app.ui(ui);
        if rerun && passes == 1 {
            ui.ctx().request_discard("lifecycle test");
        }
    });
    // The commands the frame fired run as the host's next frame begins (`testing::app_frame`).
    crate::testing::run_fired(app, ctx);
    out.textures_delta.clear();
    (passes, out.platform_output.ime)
}

/// One frame with an optional command applied between the tick and the draw (as a control request drained by `tick`
/// does); returns the IME descriptor of the last pass.
fn ime_frame(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    events: Vec<Event>,
    between: impl FnOnce(&mut VectorcraftApp),
) -> Option<egui::output::IMEOutput> {
    run_frame(app, ctx, events, between, false).1
}

/// Create a blank 400 by 300 document with one text object and return the app and node id;
/// placeholder text is disabled so the object is the only text.
fn app_with_text(text: &str) -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("text.create", json!({"x": 100, "y": 100, "text": text, "size": 24})).unwrap()["id"].as_u64().unwrap();
    (app, id)
}

/// Read the plain text of the given text node in these lifecycle fixtures.
fn plain(app: &VectorcraftApp, id: u64) -> String {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

/// Send a pointer move and a primary press/release pair through the production lifecycle.
fn click(app: &mut VectorcraftApp, ctx: &egui::Context, at: egui::Pos2) {
    let button =
        |pos: egui::Pos2, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    ime_frame(app, ctx, vec![egui::Event::PointerMoved(at), button(at, true)], |_| {});
    ime_frame(app, ctx, vec![button(at, false)], |_| {});
}

/// Start editing `id` with the Type tool and leave the caret where a click into its bounds lands.
fn begin_typing(app: &mut VectorcraftApp, ctx: &egui::Context, id: u64) -> egui::Pos2 {
    app.select_tool("type");
    ime_frame(app, ctx, vec![], |_| {});
    let center = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().center();
    let at = app.canvas_view().unwrap().to_screen(center);
    click(app, ctx, at);
    assert!(app.session.tool_wants_text(), "the click starts editing the text");
    at
}

/// Build an IME pre-edit event whose active clause is an empty character range at `chars`.
fn preedit(t: &str, chars: usize) -> Event {
    Event::Ime(egui::ImeEvent::Preedit { text: t.into(), active_range_chars: Some(chars..chars) })
}
