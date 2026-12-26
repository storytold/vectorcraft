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

/// The bounds of the paths in the active document. Each of them has to have a fill or a stroke that draws.
fn drawn_paths(app: &VectorcraftApp) -> Vec<Rect> {
    let mut found = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if n.path_data().is_some() {
            assert!(n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke(), "a path draws nothing: {:?}", n.geometric_bounds());
            found.extend(n.geometric_bounds());
        }
    });
    found
}

/// A primary button event at `pos` with `modifiers` held.
fn primary(pos: Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers }
}

/// The span of the active drawing's art and artboards, every object measured.
fn whole_span(app: &VectorcraftApp) -> Option<craft_geom::Rect> {
    let doc = &app.session.active().unwrap().doc;
    let boards = doc.artboards.iter().map(|a| a.rect).reduce(|r, a| r.union(a));
    craft_geom::union_opt(doc.art_bounds(), boards)
}
