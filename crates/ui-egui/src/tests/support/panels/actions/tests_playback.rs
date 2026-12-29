/// The list index of the first action of the first set: the action the fixtures build and these tests edit.
pub(super) fn first_action(app: &VectorcraftApp) -> usize {
    model::flat(&app.ui.actions, 0, 0).unwrap()
}

/// One host frame of the app's window, shown or occluded: the runtime's frame input, then `tick` and a UI pass.
pub(super) fn host_frame(app: &mut VectorcraftApp, hidden: bool) {
    let ctx = app.ui_ctx().clone().unwrap();
    let mut raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))), ..Default::default() };
    if hidden {
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().occluded = Some(true);
    }
    crate::testing::app_frame(app, &ctx, raw);
}

/// Runs `act` on the window's dialog host, as automation's `ui.dialog.*` does, then the frame's dialog pump, which
/// takes the answer. `act` returns whether the host took it.
pub(super) fn on_host(app: &mut VectorcraftApp, act: impl FnOnce(&mut DialogHost, &egui::Context) -> bool) {
    let ctx = app.ui_ctx().clone().unwrap();
    assert!(app.dialogs().unwrap().with(|host| act(host, &ctx)), "the dialog host took it");
    crate::dialogs::host::pump(app, &ctx);
}
