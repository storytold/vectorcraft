const SIZE: egui::Vec2 = egui::vec2(1000.0, 700.0);
const NAMES: [&str; 4] = ["Alpha", "Bravo", "Charlie", "Delta"];

/// Run a tab-strip frame; → the tabs' accessible names with their rects, and the frame's output.
// PLAN: assumed the shell's context (craft_ui install) is set up by `app()`; tabs are read from the AccessKit tree
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, events: Vec<Event>) -> (Vec<(String, egui::Rect)>, egui::FullOutput) {
    let mut out = ctx.run_ui(
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, SIZE)), time: Some(time), events, ..Default::default() },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| chrome::doc_tabs(app, ui));
        },
    );
    out.textures_delta.clear();
    let tabs = out
        .platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| u.nodes.iter())
        .filter(|(_, n)| n.role() == egui::accesskit::Role::Tab)
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
            Some((n.label()?.to_owned(), rect))
        })
        .collect();
    (tabs, out)
}

/// An app with documents Alpha, Bravo, Charlie and Delta, Delta current, and a context that has
/// drawn the strip once.
fn app() -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    for name in NAMES {
        app.run("file.new", json!({"width": 100, "height": 100, "name": name})).unwrap();
    }
    app.sync_views();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    frame(&mut app, &ctx, 0.0, vec![]);
    (app, ctx)
}

fn order(app: &VectorcraftApp) -> Vec<String> {
    app.session.documents().iter().map(|d| d.title()).collect()
}

fn current(app: &VectorcraftApp) -> String {
    app.session.active().map(|d| d.title()).unwrap_or_default()
}

/// The middle of the accessible close button of `name`'s tab.
fn close_button(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) -> Pos2 {
    let (_, out) = frame(app, ctx, 0.1, vec![]);
    out.platform_output
        .accesskit_update
        .iter()
        .flat_map(|u| &u.nodes)
        .find_map(|(_, n)| {
            if n.role() != egui::accesskit::Role::Button || !n.label()?.starts_with(&format!("Close {name}")) {
                return None;
            }
            let b = n.bounds()?;
            Some(egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        })
        .expect("the tab's close button")
}

/// Click the accessible close button using pointer events, including the release modifiers.
fn click_close(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str, modifiers: egui::Modifiers) {
    let at = close_button(app, ctx, name);
    let click = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
    frame(app, ctx, 0.2, vec![Event::PointerMoved(at), click(true)]);
    frame(app, ctx, 0.3, vec![click(false)]);
}
