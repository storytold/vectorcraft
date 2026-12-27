/// Whether a dialog of type `D` is open.
fn is_open<D: StackDialog>(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|host| host.is_open::<D>()))
}

/// The fields of the dialog on top.
fn dialog_fields(app: &VectorcraftApp) -> Value {
    app.dialogs().and_then(|d| d.with(|host| host.open_dialogs().pop().and_then(|o| o.fields))).unwrap_or_default()
}

/// Cancel every open dialog.
fn cancel_open(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if let Some(d) = app.dialogs() {
        d.with(|host| {
            for o in host.open_dialogs() {
                host.cancel_by_id(ctx, o.id);
            }
        });
    }
}

/// Set `fields` on the dialog on top and confirm it, as its OK does, then let the app act on the answer.
fn confirm_open(app: &mut VectorcraftApp, ctx: &egui::Context, fields: &[(&str, Value)]) {
    let Some(id) = app.dialogs().and_then(|d| d.with(|host| host.open_dialogs().pop().map(|o| o.id))) else {
        crate::dialogs::host::pump(app, ctx);
        return;
    };
    crate::tests::picks::answer_dialog(app, id, fields, true);
}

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
