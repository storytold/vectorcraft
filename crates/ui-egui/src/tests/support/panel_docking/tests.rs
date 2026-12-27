const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1600.0, 1000.0));

struct Harness {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
    nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>,
    /// The node with key focus in the last frame's accessibility update.
    focus: Option<egui::accesskit::NodeId>,
    shapes: Vec<egui::epaint::ClippedShape>,
    /// The window each frame is drawn in.
    screen: Rect,
    /// Held by a window from [`settled`], whose runs a test counts.
    _steady: Option<crate::testing::SteadyInputs>,
}

impl Harness {
    /// The first node named `label` in the last frame.
    fn node_named(&self, label: &str) -> Option<&egui::accesskit::Node> {
        self.nodes.iter().map(|(_, node)| node).find(|node| node.label() == Some(label))
    }

    /// Create a blank document and settle the initial docking layout over three frames.
    fn new() -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut h = Self { app, ctx, time: 0.0, nodes: Vec::new(), focus: None, shapes: Vec::new(), screen: SCREEN, _steady: None };
        h.frames(3);
        h
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = egui::RawInput { time: Some(self.time), events, screen_rect: Some(self.screen), ..Default::default() };
        self.run(input);
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    /// Draw one application frame and retain its accessibility output and shapes for assertions.
    fn run(&mut self, input: egui::RawInput) {
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, input);
        let update = out.platform_output.accesskit_update;
        self.focus = update.as_ref().map(|update| update.focus);
        self.nodes = update.map_or_else(Vec::new, |update| update.nodes);
        self.shapes = out.shapes;
    }

    /// The rect of the node of `role` named like `panel` (its title, ignoring case and spaces) in the last frame.
    // PLAN: assumed the dock names a tab and an icon by the panel's title, with the roles Tab and Button.
    fn named(&self, panel: &str, role: egui::accesskit::Role) -> Option<Rect> {
        // A library panel's title is its library's name.
        let title = crate::panels::library_panel::tab_label(&self.app, panel).unwrap_or_else(|| panel.to_owned());
        let wanted = title.to_lowercase().replace(' ', "");
        self.nodes
            .iter()
            .filter(|(_, node)| node.role() == role && node.label().is_some_and(|l| l.to_lowercase().replace(' ', "") == wanted))
            .find_map(|(_, node)| node.bounds())
            .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
    }

    /// The centre of the text field named `label` in the last frame.
    fn text_field(&self, label: &str) -> Option<Pos2> {
        self.nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::accesskit::Role::TextInput && n.label() == Some(label))
            .find_map(|(_, n)| n.bounds())
            .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
    }

    fn tab(&self, panel: &str) -> Option<Rect> {
        self.named(panel, egui::accesskit::Role::Tab)
    }

    fn icon(&self, panel: &str) -> Option<Rect> {
        self.named(panel, egui::accesskit::Role::Button)
    }

    /// The canvas rect as the last frame drew it.
    fn canvas(&self) -> Rect {
        self.app.canvas_view().expect("the canvas was drawn").rect
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at), button(at, true)]);
        self.frame(vec![button(at, false)]);
        self.frame(vec![]);
    }

    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.frame(vec![Event::ModifiersChanged(modifiers), Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        self.frame(vec![Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }]);
    }

    fn f7(&mut self) {
        self.press(egui::Key::F7, egui::Modifiers::NONE);
    }

    /// Press at `from` and move to `to` in steps, holding the button.
    fn press_and_move(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from), button(from, true)]);
        for k in 1..=6 {
            let at = from + (to - from) * (k as f32 / 6.0);
            self.frame(vec![Event::PointerMoved(at)]);
        }
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.press_and_move(from, to);
        self.frame(vec![button(to, false)]);
        self.frames(2);
    }

    fn layout(&self) -> Layout<String> {
        layout_of(&self.app.ui).clone()
    }

    /// Whether the workspace remembers `panel` as hidden.
    fn hidden(&self, panel: &str) -> bool {
        self.app.ui.dock_workspace.hidden().iter().any(|(id, _)| id == panel)
    }

    /// Puts `layout` in place of the workspace's, keeping the closed and floated panels' records.
    fn set_layout(&mut self, layout: Layout<String>) {
        let ws = &self.app.ui.dock_workspace;
        let next = Workspace::from_parts(layout, ws.hidden().to_vec(), ws.floated().to_vec());
        Arc::make_mut(&mut self.app.ui.dock_workspace).replace(next);
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// The columns of the end dock, to set a layout no command makes.
fn end_dock_mut(layout: &mut Layout<String>) -> Option<&mut Vec<Column<String>>> {
    let path = layout.dock_path(DockEdge::End)?;
    let mut node = layout.root.as_mut()?;
    for second_child in path {
        let Node::Split { first, second, .. } = node else { return None };
        node = if second_child { second } else { first };
    }
    match node {
        Node::Dock { columns, .. } => Some(columns),
        _ => None,
    }
}

/// The panels of the group holding `panel`, docked or floating.
fn group_of(layout: &Layout<String>, panel: &String) -> Vec<String> {
    layout.place(panel).and_then(|place| layout.group(&place)).map(|group| group.panels.clone()).unwrap_or_default()
}

/// Is `panel` in a column collapsed to icons?
fn in_iconic_column(layout: &Layout<String>, panel: &str) -> bool {
    layout.opens_in_flyout(&panel.to_owned())
}

fn group_hidden_all(h: &Harness) -> bool {
    ["properties", "layers", "libraries"].iter().all(|panel| !h.layout().contains(&panel.to_string()))
}

/// The rect and the clip rect of the first text painted in the last frame that `matches`.
fn painted_text(h: &Harness, matches: impl Fn(&str) -> bool) -> Option<(Rect, Rect)> {
    crate::tests_labels::painted_shapes(&h.shapes).into_iter().find_map(|(shape, transform, clip)| match shape {
        egui::Shape::Text(t) if matches(t.galley.text()) => Some((transform * t.galley.rect.translate(t.pos.to_vec2()), clip)),
        _ => None,
    })
}

/// The width of the body of the panel titled `title` as the last frame drew it.
fn body_width(h: &Harness, title: &str) -> f32 {
    h.nodes
        .iter()
        .find(|(_, node)| node.role() == egui::accesskit::Role::TabPanel && node.label() == Some(title))
        .and_then(|(_, node)| node.bounds())
        .map(|b| (b.x1 - b.x0) as f32)
        .unwrap_or_else(|| panic!("{title}'s body is drawn"))
}

impl Harness {
    /// The node with key focus in the last frame.
    fn focused_node(&self) -> Option<&egui::accesskit::Node> {
        let focus = self.focus?;
        self.nodes.iter().find(|(id, _)| *id == focus).map(|(_, node)| node)
    }
}

/// A window with the default workspace after the installed fonts' scan and its first frames, with nothing left to
/// settle. While it lasts, no other test's plug-in or font runs the docked columns ([`crate::testing::steady_inputs`]).
fn settled() -> Harness {
    let mut h = Harness::new();
    h._steady = Some(crate::testing::steady_inputs());
    h.frames(10);
    h
}

/// How each docked column took part in the last pass: whether it ran, for each column shown as a memoized view.
fn column_runs(h: &Harness) -> Vec<bool> {
    use craft::ui::testing::{MemoRun, last_pass_memo_runs};
    last_pass_memo_runs(&h.ctx).into_iter().filter(|(name, _, _)| name.contains("ColumnView<")).map(|(_, _, run)| run == MemoRun::Ran).collect()
}
