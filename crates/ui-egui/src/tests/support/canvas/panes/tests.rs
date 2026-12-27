/// An app with `n` new 400 × 300 pt documents, the last one current.
fn app_with(n: usize) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    for _ in 0..n {
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    }
    app
}

/// One headless frame of the canvas panel's body (the tabs and the canvas or panes) on a
/// 1200 × 800 window → the shapes it drew, `Shape::Vec`s flattened.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Shape> {
    frame_in(app, ctx, events, vec2(1200.0, 800.0))
}

/// [`frame`] on a window `size` points large.
fn frame_in(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>, size: egui::Vec2) -> Vec<Shape> {
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, size)), max_texture_side: Some(8192), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| app.canvas_area(ui));
    // A pane's picture is uploaded once, maybe in this frame: [`wait_ready`] finds it later.
    note_uploads(&mut out.textures_delta);
    crate::tests_labels::flat_painted_shapes(&out.shapes)
}

/// A texture's picture: its pixels and size.
type Picture = (Vec<Color32>, [usize; 2]);

thread_local! {
    /// The last picture each texture got in the frames [`frame_in`] and [`wait_ready`] ran, as pixels and size.
    static UPLOADED: std::cell::RefCell<std::collections::HashMap<egui::TextureId, Picture>> = Default::default();
}

/// Notes the last picture each texture got in `delta` in [`UPLOADED`], and handles the uploads.
fn note_uploads(delta: &mut egui::TexturesDelta) {
    for (id, deltas) in &delta.set {
        if let Some(d) = deltas.last() {
            let egui::ImageData::Color(img) = &d.image;
            UPLOADED.with(|u| u.borrow_mut().insert(*id, (img.pixels.clone(), img.size)));
        }
    }
    delta.clear();
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// The documents' indices in the panes the last frame drew, and the panes.
fn panes(app: &VectorcraftApp) -> (Vec<usize>, Vec<egui::Rect>) {
    app.pane_rects().iter().map(|(w, r)| (w.0, *r)).unzip()
}

/// Window `w`'s view as the pane body shows it, in its art area.
fn pane_view(app: &VectorcraftApp, w: Win) -> CanvasView {
    let v = *crate::doc_windows::view(app, w).unwrap();
    v.canvas(app.ui_scaling(), v.rect)
}

/// Whether window `w`'s 400 × 300 artboard is fitted to its pane: the view's extent of it lies in
/// the art area and, with the fit margin on both sides, fills it along one axis.
fn fits(app: &VectorcraftApp, w: Win) -> bool {
    let Some(v) = crate::doc_windows::view(app, w) else { return false };
    let extent = pane_view(app, w).extent(Rect::new(0.0, 0.0, 400.0, 300.0));
    // Fit Artboard leaves 30 points on every side.
    let margin = 60.0;
    let room = v.rect.size() - vec2(margin, margin);
    v.fitted
        && extent.x <= v.rect.width() + 0.01
        && extent.y <= v.rect.height() + 0.01
        && ((extent.x - room.x).abs() < 1.0 || (extent.y - room.y).abs() < 1.0)
}

/// The distinct left and top edges of `c`: how many columns and rows its panes take.
fn columns_and_rows(c: &[egui::Rect]) -> (usize, usize) {
    let lefts: BTreeSet<u32> = c.iter().map(|r| r.left().to_bits()).collect();
    let tops: BTreeSet<u32> = c.iter().map(|r| r.top().to_bits()).collect();
    (lefts.len(), tops.len())
}

/// One headless frame at `time` seconds as the app runs it: the tabs and the panes draw.
fn timed_frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: Option<f64>, events: Vec<egui::Event>) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
        max_texture_side: Some(8192),
        time,
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| app.canvas_area(ui));
    out.textures_delta.clear();
    out
}

/// [`timed_frame`] without a time. → the cursor.
fn app_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::CursorIcon {
    timed_frame(app, ctx, None, events).platform_output.cursor_icon
}

/// Two 400 × 300 pt documents tiled side by side: the first, current, holds a selected 100 pt
/// square at 50, 50 and the second a 50 pt square at 300, 230. The Selection tool is chosen.
fn tiled_pair() -> (VectorcraftApp, egui::Context) {
    let mut app = app_with(0);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 300, "y": 230, "width": 50, "height": 50})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.select_tool("selection");
    app.ui.task_bar = false;
    app.run("window.arrange.tile", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    app_frame(&mut app, &ctx, vec![]);
    app_frame(&mut app, &ctx, vec![]);
    (app, ctx)
}

/// Press on document point `at` on the canvas and move the pointer 20 × 10 points, still on the
/// canvas: the Selection tool moves the art under it.
fn grab(app: &mut VectorcraftApp, ctx: &egui::Context, at: Point) {
    let p = app.canvas_view().unwrap().to_screen(at);
    app_frame(app, ctx, vec![egui::Event::PointerMoved(p), button(p, true)]);
    app_frame(app, ctx, vec![egui::Event::PointerMoved(p + vec2(20.0, 10.0))]);
    assert!(app.session.in_interaction(), "the Selection tool moves the art");
}

/// Window `w`'s pane: the screen point that shows document point `at` in it, and the pane.
fn in_pane(app: &VectorcraftApp, _ctx: &egui::Context, w: Win, at: Point) -> (Pos2, egui::Rect) {
    let (_, cell) = app.pane_rects().iter().copied().find(|(o, _)| *o == w).unwrap();
    (pane_view(app, w).to_screen(at), cell)
}

/// Frames of the document area and the floating windows until the views and the windows' fades rest → the shapes the
/// last one drew.
fn rested(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<Shape> {
    (0..30).map(|_| frame_with_floats(app, ctx)).last().unwrap()
}

/// [`frame`], with the floating windows drawn after the document area.
fn frame_with_floats(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<Shape> {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
        max_texture_side: Some(8192),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        app.canvas_area(ui);
        crate::doc_windows::show(app, ui);
    });
    out.textures_delta.clear();
    crate::tests_labels::flat_painted_shapes(&out.shapes)
}
