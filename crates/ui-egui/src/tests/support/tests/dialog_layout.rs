type Window = egui_kittest::Harness<'static, VectorcraftApp>;

/// A document with one selected rectangle, in a window that runs whole app frames.
fn window() -> Window {
    window_in(egui::vec2(1200.0, 900.0))
}

/// [`window`] at `size` points.
fn window_in(size: egui::Vec2) -> Window {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 120, "height": 90})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mut fonts = false;
    let mut h = egui_kittest::Harness::builder().with_size(size).build_ui_state(
        move |ui, app: &mut VectorcraftApp| {
            if !std::mem::replace(&mut fonts, true) {
                crate::testing::install(ui.ctx());
                return;
            }
            app.tick(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    let root = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
    root.inner_rect = Some(Rect::from_min_size(Pos2::ZERO, size));
    root.focused = Some(true);
    for _ in 0..2 {
        step(&mut h);
    }
    h
}

/// One frame as the hosts run the window's; the commands it fired run as the next frame begins.
fn step(h: &mut Window) {
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    app.adopt_context(&ctx);
    craft::ui::shell::embed::before_input(&ctx, |out| app.frame_input(out));
    h.step();
    crate::testing::run_fired(h.state_mut(), &ctx);
}
