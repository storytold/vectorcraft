const SCREEN: egui::Rect = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1400.0, 800.0));

/// An app in a window of its own.
fn app() -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

/// One frame of `draw` with screen-reader nodes on, given the app's frame input as the hosts give it → the nodes.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Vec<Node> {
    let out = crate::testing::part_frame(app, ctx, egui::RawInput { events, screen_rect: Some(SCREEN), ..Default::default() }, draw);
    out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
}

fn shown(app: &VectorcraftApp) -> bool {
    crate::panel_docking::showing(&app.ui, ID)
}

/// The command and params of Window › Learn.
fn window_learn(app: &VectorcraftApp) -> (String, serde_json::Value) {
    let entry = crate::menus::menu_entries(app).into_iter().find(|e| e.path == ["Window"] && e.label == "Learn").expect("Window › Learn");
    (entry.command.expect("Window › Learn runs a command"), entry.params)
}
