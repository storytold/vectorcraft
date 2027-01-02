/// An app with a window, and the context of it.
fn windowed(services: crate::Services) -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), services);
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    (app, ctx)
}

/// A frame of the dialogs and their pump; a second one shows what the first opened.
fn pass(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let dialogs = app.dialogs().expect("a window");
    for _ in 0..2 {
        ctx.run_ui(egui::RawInput::default(), |ui| dialogs.with(|host| host.run(ui))).textures_delta.clear();
        // The dialog layer's pump: the module's, then the held OKs it answers.
        crate::dialogs::host::pump(app, ctx);
    }
}

/// The texts the dialogs paint with where each is drawn and its font, once they have faded in.
fn frame_runs(app: &VectorcraftApp, ctx: &egui::Context) -> Vec<(String, egui::Rect, Option<egui::FontId>)> {
    let dialogs = app.dialogs().expect("a window");
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 1200.0));
    let mut texts = vec![];
    for k in 0..4 {
        let raw = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(k) * 0.25), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| dialogs.with(|host| host.run(ui)));
        out.textures_delta.clear();
        texts = crate::tests_labels::text_shapes(&out)
            .into_iter()
            .map(|(t, transform)| {
                let font = t.galley.job.sections.first().map(|section| section.format.font_id.clone());
                (t.galley.text().to_string(), transform * t.galley.rect.translate(t.pos.to_vec2()), font)
            })
            .collect();
    }
    texts
}

fn saved_names(app: &VectorcraftApp) -> Vec<&str> {
    app.session.prefs.trace_presets.iter().map(|p| p.name.as_str()).collect()
}
