/// One headless canvas frame on an 800 × 600 window.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| show(app, ui));
    out.textures_delta.clear();
}

/// A document with smart guides and the task bar off, every frame drawn on this thread.
fn drag_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.task_bar = false;
    app.canvas.worker_started = true;
    app
}

fn press(at: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// Whether an opaque gray mesh triangle covers `point`, excluding degenerate triangles.
pub(super) fn band_covers(mesh: &egui::Mesh, point: Pos2) -> bool {
    mesh.indices.as_chunks::<3>().0.iter().any(|indices| {
        let vertices = [indices[0], indices[1], indices[2]].map(|index| mesh.vertices[index as usize]);
        if vertices.iter().any(|v| v.color != Color32::from_rgb(128, 128, 128)) {
            return false;
        }
        let [a, b, c] = vertices.map(|v| v.pos);
        let cross = |u: egui::Vec2, v: egui::Vec2| u.x * v.y - u.y * v.x;
        let area = cross(b - a, c - a);
        if area == 0.0 {
            return false;
        }
        [cross(b - a, point - a), cross(c - b, point - b), cross(a - c, point - c)].iter().all(|side| side * area >= 0.0)
    })
}

/// One frame of the whole app on `ctx` with `events`, in a 1600 × 850 window, as the hosts run it.
fn app_step(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0));
    crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
}

/// A Rectangle tool on a new 400 × 300 document in the whole app, after three frames, with Smart
/// Guides and Snap to Point off → (the app, its context, the canvas view).
fn rectangle_tool() -> (VectorcraftApp, egui::Context, craft::behavior::CanvasView) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let xf = app.canvas_view().unwrap();
    (app, ctx, xf)
}

/// The whole app with the Selection tool, nothing selected and the pointer resting over the middle of a 60 × 30
/// rectangle at (100, 100), run frame by frame as the hosts run it: the commands a frame fired run as the next one
/// begins, when the app knows the next one's input. The fonts and plug-ins the menus list are the whole process's, so
/// each test that uses it runs in a process of its own.
struct Unselected {
    app: VectorcraftApp,
    ctx: egui::Context,
    /// The rectangle's middle on the screen.
    at: Pos2,
}

impl Unselected {
    fn new() -> Self {
        // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends: wait for it.
        vectorcraft_text::FontDb::global().family_list();
        let (mut app, ctx, xf) = rectangle_tool();
        app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 60, "height": 30})).unwrap();
        app.select_tool("selection");
        app.session.execute("select.none", &json!({})).unwrap();
        let mut unselected = Self { app, ctx, at: xf.to_screen(Point::new(130.0, 115.0)) };
        unselected.frame(vec![egui::Event::PointerMoved(unselected.at)]);
        for _ in 0..6 {
            unselected.frame(vec![]);
        }
        assert!(!unselected.group_on(), "nothing is selected");
        unselected
    }

    /// Runs a frame with `events` and returns how many times it built the menus' states again.
    fn frame(&mut self, events: Vec<egui::Event>) -> u64 {
        self.host_frame(egui::RawInput { events, ..Default::default() })
    }

    /// [`Unselected::frame`] with all of the frame's input.
    fn host_frame(&mut self, mut raw: egui::RawInput) -> u64 {
        let Self { app, ctx, .. } = self;
        let before = app.menu_rebuilds();
        raw.screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0)));
        app.raw_input(ctx, &mut raw);
        craft::ui::shell::embed::before_input(ctx, |out| app.frame_input(out));
        let mut out = ctx.run_ui(raw, |ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
        app.menu_rebuilds() - before
    }

    fn button(&self, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: self.at, button, pressed, modifiers: egui::Modifiers::NONE }
    }

    /// The press and the release of a click on the rectangle, each in a frame of its own: how many times each built the
    /// menus' states again.
    fn click(&mut self) -> [u64; 2] {
        [true, false].map(|pressed| self.frame(vec![self.button(egui::PointerButton::Primary, pressed)]))
    }

    /// A move of the pointer by `by` points.
    fn moved(&self, by: f32) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(self.at + vec2(by, 0.0))]
    }

    /// Whether the menus' states have Object › Group on.
    fn group_on(&self) -> bool {
        self.app.menu_states().get(&craft::keymap::CommandRef::new("object.group")).is_some_and(|state| state.is_enabled())
    }
}

// One headless canvas frame → the shapes drawn, `Shape::Vec`s flattened.
fn shapes(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<Shape> {
    let (shapes, mut delta) = frame_output(app, ctx);
    delta.clear();
    shapes
}

/// The shapes of a frame's output, `Shape::Vec`s and retained paint chunks flattened: the canvas's
/// picture slot holds the art's.
fn flat_shapes(clipped: Vec<egui::epaint::ClippedShape>) -> Vec<Shape> {
    crate::tests_labels::flat_painted_shapes(&clipped)
}

/// One headless canvas frame → the shapes drawn ([`flat_shapes`]) and the textures uploaded by it
/// (the art's raster among them, when it was re-rendered).
fn frame_output(app: &mut VectorcraftApp, ctx: &egui::Context) -> (Vec<Shape>, egui::TexturesDelta) {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
    let out = ctx.run_ui(raw, |ui| show(app, ui));
    (flat_shapes(out.shapes), out.textures_delta)
}

/// Run a test that compares two renders with the color settings that are active when it starts,
/// and the default proof view. A test on another thread can change the process's active and working
/// settings; this thread keeps its own. The proof view is the whole process's, so it is held still.
fn keeping_color_settings(test: fn()) {
    let _view = crate::testing::DefaultProofView::new();
    vectorcraft_color::cms::with_active(vectorcraft_color::cms::active(), test);
}

/// Where frame `b` differs from `a`: how many pixels, the first, and the largest channel difference.
fn differing(a: &[Color32], b: Option<&[Color32]>) -> String {
    let Some(b) = b else { return "not rendered".into() };
    if a.len() != b.len() {
        return format!("{} pixels against {}", b.len(), a.len());
    }
    let diff: Vec<(usize, u8)> = a
        .iter()
        .zip(b)
        .enumerate()
        .filter(|(_, (p, q))| p != q)
        .map(|(i, (p, q))| (i, p.to_array().iter().zip(q.to_array()).map(|(x, y)| x.abs_diff(y)).max().unwrap_or(0)))
        .collect();
    let first = diff.first().map(|&(i, _)| (i, a[i], b[i]));
    let most = diff.iter().map(|d| d.1).max().unwrap_or(0);
    format!("{} of {} pixels, first {first:?}, at most {most} apart", diff.len(), a.len())
}

// One frame of the canvas as the app runs it, with Escape taken last in the pass; the commands the
/// frame's keys fired then run, as the next frame's input takes them first.
fn typing_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    typing_frame_at(app, ctx, None, events)
}

/// [`typing_frame`] at `time` seconds, or one frame after the last one.
fn typing_frame_at(app: &mut VectorcraftApp, ctx: &egui::Context, time: Option<f64>, events: Vec<egui::Event>) -> egui::FullOutput {
    *app.ui_ctx_mut() = Some(ctx.clone());
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time, events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        show(app, ui);
        crate::shortcuts::escape(app, ui.ctx());
    });
    out.textures_delta.clear();
    craft::ui::shell::embed::before_input(ctx, |output| app.frame_input(output));
    out
}

fn preedit(t: &str, chars: usize) -> egui::Event {
    egui::Event::Ime(egui::ImeEvent::Preedit { text: t.into(), active_range_chars: Some(chars..chars) })
}

fn plain(app: &VectorcraftApp, id: u64) -> String {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

/// Starts editing new point type with the Type tool; returns its id.
fn start_typing(app: &mut VectorcraftApp, ctx: &egui::Context) -> u64 {
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    typing_frame(app, ctx, vec![]);
    app.select_tool("type");
    let xf = app.canvas_view().unwrap();
    let at = xf.to_screen(Point::new(100.0, 100.0));
    let click =
        |p: Pos2, pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    typing_frame(app, ctx, vec![egui::Event::PointerMoved(at), click(at, true)]);
    typing_frame(app, ctx, vec![click(at, false)]);
    assert!(app.session.tool_wants_text());
    app.session.active().unwrap().selection.objects[0].0
}

/// An app with an 800 × 600 document whose host reads the pen itself, after its first frame, with the
/// pointer in the window. The app (`Services::pen`) and the runtime's pointer feed, which pairs each
/// reading with a move, share the pen as in the hosts, so its pressure reaches the tools.
fn pen_app() -> (VectorcraftApp, craft::ui::runtime::pen::PenSource, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let stylus = craft::ui::runtime::pen::PenSource::default();
    let spec = crate::stylus::share_pen(craft::ui::testing::install_spec(), &mut app.services, Some(stylus.clone()));
    let ctx = egui::Context::default();
    craft::ui::shell::embed::install(&ctx, spec, &crate::ui_fonts()).expect("the runtime installs");
    crate::testing::install(&ctx);
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(Pos2::new(400.0, 300.0))]);
    (app, stylus, ctx)
}

/// The pen's tip, with `pressure`.
fn tip(pressure: f32) -> Option<craft::behavior::PointerSample> {
    Some(craft::behavior::PointerSample::new(pressure))
}

/// A job for the render worker to pan over a document of `doc`: a view at 100% moved by `(dx, dy)`
/// device pixels, in a 256×128 frame.
fn pan_job(doc: &std::sync::Arc<vectorcraft_doc::Document>, key: &CacheKey, (dx, dy): (f64, f64)) -> crate::render_worker::Job {
    crate::render_worker::Job {
        key: CacheKey { cx: 128.0 - dx, cy: 64.0 - dy, w: 256, h: 128, ..key.clone() },
        doc: doc.clone(),
        w: 256,
        h: 128,
        view: Affine::translate((dx, dy)),
        opts: vectorcraft_render::RenderOptions::default(),
        scope: vectorcraft_engine::file_access::ScopeHandle::capture(),
        fonts: Default::default(),
        effects: Default::default(),
        may_copy: true,
        may_keep: true,
        display: None,
    }
}

/// The document and the canvas key the render worker tests start from: rectangles on whole pixels.
fn pan_doc() -> (std::sync::Arc<vectorcraft_doc::Document>, CacheKey) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    for (x, color) in [(16, "#c02040"), (96, "#2040c0"), (176, "#20a040")] {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 16, "width": 64, "height": 96})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
    }
    app.canvas.worker_started = true;
    shapes(&mut app, &crate::testing::ui_context());
    let key = app.canvas.key.clone().expect("a frame was rendered");
    (app.session.active().unwrap().doc.clone(), CacheKey { zoom: 1.0, rot: 0.0, ppp: 1.0, pixel: None, ..key })
}

/// A document with a group of two squares and a third square away from it, drawn on this thread,
/// and the group's id.
fn isolation_canvas(ctx: &egui::Context) -> (VectorcraftApp, serde_json::Value) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let a = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 160, "y": 100, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("shape.rectangle", json!({"x": 400, "y": 300, "width": 40, "height": 40})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let g = app.run("object.group", json!({})).unwrap()["id"].clone();
    shapes(&mut app, ctx); // the first frame fits the view to the artboard
    shapes(&mut app, ctx);
    (app, g)
}

/// The span of the active drawing's art and artboards, every object measured.
fn whole_span(app: &VectorcraftApp) -> Option<craft_geom::Rect> {
    let doc = &app.session.active().unwrap().doc;
    let boards = doc.artboards.iter().map(|a| a.rect).reduce(|r, a| r.union(a));
    craft_geom::union_opt(doc.art_bounds(), boards)
}
