fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()))
}

/// Two values equal, numbers by value so `4` and `4.0` agree.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

fn field(a: &VectorcraftApp, key: &str) -> Value {
    fields(a).and_then(|f| f.get(key).cloned()).unwrap_or(Value::Null)
}

/// Smart Guides, Snap to Grid and Enable Contextual Task Bar, the UI-only rows.
fn ui_rows(a: &VectorcraftApp) -> (bool, bool, bool) {
    (a.ui.view.smart_guides, a.ui.view.snap_to_grid, a.ui.task_bar)
}

fn set_ui_rows(a: &mut VectorcraftApp, rows: (bool, bool, bool)) {
    (a.ui.view.smart_guides, a.ui.view.snap_to_grid, a.ui.task_bar) = rows;
}

/// The Contextual Task Bar workspace `name` was left with.
fn left_task_bar(a: &VectorcraftApp, name: &str) -> bool {
    let id = &crate::workspaces::find(&a.ui, name).expect("a workspace").id;
    a.ui.workspaces.edited.get(id).expect("left").task_bar
}

/// Preferences open on the page of preference `key`, with Keyboard Increment set to `increment`.
fn opened_for(key: &str, increment: Value) -> crate::tests::panel_harness::Panel {
    let sp = spec(key).expect("a preference");
    let mut a = app();
    a.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    open(&mut a, Some(sp.category));
    set_field(&mut a, "keyboardIncrement", increment).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::showing(a, show);
    panel.room(egui::vec2(900.0, 700.0));
    panel.frame();
    panel
}

/// Types the name of preference `key` in the search field.
fn search_for_the_name(panel: &mut crate::tests::panel_harness::Panel, key: &str) {
    let sp = spec(key).expect("a preference");
    set_field(&mut panel.app(), "__search", json!(sp.label)).unwrap();
    panel.frame();
}

/// Preferences open with Keyboard Increment set to `increment`, searching for the name of the preference for new
/// Repeaters.
fn searching_for_the_repeater_option(increment: Value) -> crate::tests::panel_harness::Panel {
    const KEY: &str = "repeaterResizeChangesCount";
    let mut panel = opened_for(KEY, increment);
    assert!(!panel.shows("Open Repeater"), "no row without a search");
    search_for_the_name(&mut panel, KEY);
    panel
}

/// A new, empty folder of its own for test `name`.
fn temp_folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-ui-prefs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An app that writes and reads real files.
fn app_with_files() -> VectorcraftApp {
    let mut a = app();
    a.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    a.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    a
}

/// After a frame of the whole app: whether the root it gives the runtime runs right to left, and whether egui's own
/// widgets are laid out right to left.
fn interface_rtl(a: &mut VectorcraftApp) -> (bool, bool) {
    let ctx = a.ui_ctx().clone().expect("a window context");
    crate::testing::app_frame(a, &ctx, egui::RawInput::default());
    let root = a.frame_input(craft::ui::runtime::frame::take_output(&ctx)).root.direction.is_rtl();
    (root, ctx.global_style().right_to_left)
}

/// One frame of the whole app with `events`, as the hosts run it → its accessibility tree.
fn app_tree(a: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = a.ui_ctx().clone().expect("a window context");
    let raw = egui::RawInput {
        events,
        time: Some(ctx.input(|i| i.time) + 0.1),
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
        focused: true,
        ..Default::default()
    };
    crate::testing::app_frame(a, &ctx, raw).platform_output.accesskit_update.expect("an accessibility tree")
}

/// Frames until the layout holds still → the last one's tree.
fn settled_tree(a: &mut VectorcraftApp) -> egui::accesskit::TreeUpdate {
    for _ in 0..5 {
        app_tree(a, vec![]);
    }
    app_tree(a, vec![])
}

/// The shown controls of `tree` with the role `role` whose name contains `name`, each with its node and box.
fn named(tree: &egui::accesskit::TreeUpdate, name: &str, role: egui::accesskit::Role) -> Vec<(egui::accesskit::NodeId, egui::Rect)> {
    tree.nodes
        .iter()
        .filter(|(_, n)| n.role() == role && n.label().is_some_and(|l| l.contains(name)))
        .filter_map(|(id, n)| n.bounds().map(|b| (*id, b)))
        .map(|(id, b)| (id, egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
        // A control scrolled out of the page has an empty box.
        .filter(|(_, r)| r.area() > 0.0)
        .collect()
}

/// A screen reader's `action` on the control `node`, in one frame of the whole app.
fn act(a: &mut VectorcraftApp, node: egui::accesskit::NodeId, action: egui::accesskit::Action) {
    use egui::accesskit::{ActionRequest, TreeId};
    app_tree(a, vec![egui::Event::AccessKitActionRequest(ActionRequest { action, target_tree: TreeId::ROOT, target_node: node, data: None })]);
}

/// Every name in `tree`, for a failure's message.
fn names(tree: &egui::accesskit::TreeUpdate) -> Vec<String> {
    tree.nodes.iter().filter_map(|(_, n)| n.label().map(str::to_string)).collect()
}

/// The person's click at `at`.
fn click_at(a: &mut VectorcraftApp, at: egui::Pos2) {
    app_tree(a, vec![egui::Event::PointerMoved(at)]);
    for pressed in [true, false] {
        app_tree(a, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
    }
}

/// The one shown control with the role `role` named `name`: its node and the center of its box.
fn the_control(a: &mut VectorcraftApp, name: &str, role: egui::accesskit::Role) -> (egui::accesskit::NodeId, egui::Pos2) {
    let tree = settled_tree(a);
    match named(&tree, name, role)[..] {
        [(id, rect)] => (id, rect.center()),
        ref found => panic!("{} shown {name} controls in {:?}", found.len(), names(&tree)),
    }
}

/// Searches Preferences for the folder row `key`, which leaves that row alone on the page, → the nodes of its Browse…
/// button and of its field, labeled `label`.
fn folder_row(a: &mut VectorcraftApp, key: &str, label: &str) -> (egui::accesskit::NodeId, egui::accesskit::NodeId) {
    use egui::accesskit::Role;
    let (_, search) = the_control(a, "Search", Role::TextInput);
    click_at(a, search);
    app_tree(a, vec![egui::Event::Text(key.to_string())]);
    (the_control(a, "Browse…", Role::Button).0, the_control(a, label, Role::TextInput).0)
}
