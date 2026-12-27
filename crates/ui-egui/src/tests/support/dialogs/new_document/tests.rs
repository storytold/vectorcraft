/// An app with a window context, so New Document has a host to open on.
fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().unwrap()
}

/// The window's frames with the dialog open, laid out; the last frame's output.
fn laid_out(app: &mut VectorcraftApp) -> egui::FullOutput {
    laid_out_in(app, egui::vec2(1280.0, 900.0))
}

/// [`laid_out`] in a window of `size`.
fn laid_out_in(app: &mut VectorcraftApp, size: egui::Vec2) -> egui::FullOutput {
    let ctx = ctx(app);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let mut frame = |i: u32| {
        let input = egui::RawInput { time: Some(0.1 * f64::from(i)), screen_rect: Some(screen), ..Default::default() };
        crate::testing::part_frame(app, &ctx, input, |app, ui| app.ui(ui))
    };
    (0..3).for_each(|i| drop(frame(i)));
    frame(3)
}

/// An app in a window with a `width` × `height` pt rectangle copied onto the internal clipboard, and Offer a
/// Clipboard Preset Sized to Copied Art set to `offer`.
fn copied_rectangle(width: f64, height: f64, offer: bool) -> VectorcraftApp {
    let mut app = app();
    app.run("file.new", json!({"preset": "Letter"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": width, "height": height})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "newDocumentClipboardPreset", "value": offer})).unwrap();
    app
}
