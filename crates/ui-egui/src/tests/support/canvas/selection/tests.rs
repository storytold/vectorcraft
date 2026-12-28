fn id_of(made: &serde_json::Value) -> NodeId {
    NodeId(made["id"].as_u64().unwrap())
}

fn blank() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// One frame of the canvas alone with `events`.
fn canvas_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| super::super::show(app, ui));
    out.textures_delta.clear();
    out
}

/// A canvas app with one curve, the task bar off and every frame drawn on this thread.
fn canvas_app() -> (VectorcraftApp, NodeId) {
    let mut app = blank();
    app.ui.task_bar = false;
    app.canvas.worker_started = true;
    let curve = id_of(&app.run("path.create", json!({"d": "M40 40 C60 10 90 10 110 40 S160 70 180 40 L180 90"})).unwrap());
    (app, curve)
}

/// A blend whose spine turns a quarter turn on the way to its last key, aligned to the path: the
/// blend and that key, a bar (220, 240)–(280, 260) drawn turned as (240, 220)–(260, 280).
fn turned_bar(app: &mut VectorcraftApp) -> (NodeId, NodeId) {
    let bar = id_of(&app.run("shape.rectangle", json!({"x": 220, "y": 240, "width": 60, "height": 20})).unwrap());
    (turning_blend(app, bar), bar)
}

/// The blend of [`turned_bar`] with the last key `key`, centered on (250, 250).
fn turning_blend(app: &mut VectorcraftApp, key: NodeId) -> NodeId {
    let first = id_of(&app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    app.run("object.arrange.sendToBack", json!({"ids": [first.0]})).unwrap();
    let blend = id_of(&app.run("object.blend.make", json!({"ids": [first.0, key.0], "steps": 1, "orientation": "path"})).unwrap());
    app.run("object.blend.spine.addAnchor", json!({"id": blend.0, "x": 150, "y": 150})).unwrap();
    app.run("object.blend.spine.moveAnchor", json!({"id": blend.0, "anchor": 1, "x": 250, "y": 50})).unwrap();
    blend
}

/// Whether the box `at` is `want`, within the rounding of a turn and of screen points.
fn is_box(at: craft_geom::Rect, want: craft_geom::Rect) -> bool {
    [at.x0 - want.x0, at.y0 - want.y0, at.x1 - want.x1, at.y1 - want.y1].iter().all(|off| off.abs() < 1e-3)
}
