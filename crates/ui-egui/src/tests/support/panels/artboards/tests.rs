/// A document of `boards` artboards of 100 × 50 pt with the Artboard tool chosen.
fn menu_app(boards: usize) -> VectorcraftApp {
    menu_app_with(boards, Default::default())
}

/// [`menu_app`] over `services`.
fn menu_app_with(boards: usize, services: crate::Services) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.session.execute("file.new", &json!({"width": 100, "height": 50, "units": "Points", "artboards": boards})).unwrap();
    app.select_tool("artboard");
    app
}

/// A menu node's label: an item's or a submenu's, empty for the other rows.
fn label_of(node: &crate::menus::Node) -> &str {
    match node {
        crate::menus::Node::Item(item) => &item.label,
        crate::menus::Node::Submenu { label, .. } => label,
        _ => "",
    }
}

/// A menu node's command id and params, when it runs one.
fn command_of(node: &crate::menus::Node) -> Option<(&str, &Value)> {
    match node {
        crate::menus::Node::Item(item) => Some((&item.command.id, &item.command.params)),
        _ => None,
    }
}

/// A menu node's submenu rows.
fn children_of(node: &crate::menus::Node) -> &[crate::menus::Node] {
    match node {
        crate::menus::Node::Submenu { children, .. } => children,
        _ => &[],
    }
}

/// The labels of `items`, submenus by their own label, separators left out.
fn menu_labels(items: &[crate::menus::Node]) -> Vec<&str> {
    items.iter().map(label_of).filter(|l| !l.is_empty()).collect()
}

/// The entry of the Artboard tool's canvas menu named `label`, chosen as a click on it chooses it.
fn choose(app: &mut VectorcraftApp, label: &str) {
    let items = crate::menus::context_items(app);
    let Some((l, (id, p))) = items.iter().filter(|i| label_of(i) == label).find_map(|i| command_of(i).map(|c| (label_of(i), c))) else {
        panic!("no {label}")
    };
    let (id, p) = crate::menus::click_target(l, id, p);
    crate::menus::invoke(app, &id, p);
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

fn board_names(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().unwrap().doc.artboards.iter().map(|a| a.name.clone()).collect()
}
