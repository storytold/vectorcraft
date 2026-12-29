fn step(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
    crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() });
}

/// A window on a drawing of two squares, both selected, after the frames that lay out its canvas.
fn app() -> (VectorcraftApp, egui::Context) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx().clone().unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    for x in [0, 200] {
        app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    (app, ctx)
}

/// Whether the wheel over the canvas scrolls the view while a dialog is open on top.
fn wheel_scrolls_the_view(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    for _ in 0..3 {
        step(app, ctx, vec![]);
    }
    assert!(crate::dialogs::host::top_dialog(app).is_some(), "a dialog is open");
    let at = app.canvas_view().unwrap().rect.left_top() + egui::vec2(20.0, 20.0);
    for _ in 0..3 {
        step(app, ctx, vec![egui::Event::PointerMoved(at)]);
    }
    let before = app.canvas_view().unwrap().center;
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::default(),
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..5 {
        step(app, ctx, vec![egui::Event::PointerMoved(at), wheel.clone()]);
    }
    app.canvas_view().unwrap().center != before
}
