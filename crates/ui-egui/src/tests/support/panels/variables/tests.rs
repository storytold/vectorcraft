fn app_with_data() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let t = app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Alice"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    app.session.execute("variable.bind", &json!({"variable": "Name", "ids": [t]})).unwrap();
    app.session.execute("dataset.capture", &json!({})).unwrap();
    app
}

/// Frames of the panel with input events, for typing into its Data Set box and pressing its headers.
struct Driver {
    ctx: egui::Context,
    time: f64,
}

impl Driver {
    fn new() -> Self {
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        Self { ctx, time: 0.0 }
    }

    fn frame(&mut self, app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 0.1;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 600.0));
        let input = egui::RawInput { events, time: Some(self.time), screen_rect: Some(screen), ..Default::default() };
        let mut out = self.ctx.run_ui(input, |ui| show(app, ui));
        out.textures_delta.clear();
        out
    }

    /// The panel's accessibility nodes after two frames without input.
    fn nodes(&mut self, app: &mut VectorcraftApp) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
        self.frame(app, vec![]);
        let out = self.frame(app, vec![]);
        out.platform_output.accesskit_update.expect("an accessibility tree").nodes
    }

    /// Clicks the center of `node`.
    fn click(&mut self, app: &mut VectorcraftApp, node: &egui::accesskit::Node) {
        self.click_button(app, node, egui::PointerButton::Primary);
    }

    fn click_button(&mut self, app: &mut VectorcraftApp, node: &egui::accesskit::Node, button: egui::PointerButton) {
        use egui::{Event, Modifiers};
        let b = node.bounds().expect("bounds");
        let pos = egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
        let none = Modifiers::default();
        self.frame(app, vec![Event::PointerMoved(pos), Event::PointerButton { pos, button, pressed: true, modifiers: none }]);
        self.frame(app, vec![Event::PointerButton { pos, button, pressed: false, modifiers: none }]);
        self.frame(app, vec![]);
    }
}

fn open_row_menu(d: &mut Driver, app: &mut VectorcraftApp, name: &str) -> Vec<egui::accesskit::Node> {
    let nodes = d.nodes(app);
    let row = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::ListItem && n.label() == Some(name)).expect("variable row");
    d.click_button(app, &row.1, egui::PointerButton::Secondary);
    d.nodes(app).into_iter().filter(|(id, _)| !nodes.iter().any(|(before, _)| before == id)).map(|(_, n)| n).collect()
}

fn menu_button(nodes: &[egui::accesskit::Node], label: &str) -> egui::accesskit::Node {
    nodes.iter().find(|n| n.role() == egui::accesskit::Role::MenuItem && n.label().is_some_and(|s| s.trim() == label)).expect(label).clone()
}

fn set_names(app: &mut VectorcraftApp) -> Vec<String> {
    let sets = app.run("dataset.list", json!({})).unwrap();
    sets["datasets"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap_or_default().to_string()).collect()
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}
