/// An app with a rectangle selected.
fn app_with_rect() -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app
}

/// The Control bar over `app`, in a room wide enough for every group and tall enough for its pop-ups.
fn control_bar(app: VectorcraftApp) -> Panel {
    let mut panel = Panel::new(app, crate::chrome::control_bar);
    panel.room(vec2(2400.0, 1200.0));
    panel.frame();
    panel
}

fn click_popup_menu_item(bar: &mut Panel, name: &str) {
    let role = [Role::MENU_ITEM, Role::MENU_ITEM_CHECK_BOX, Role::MENU_ITEM_RADIO]
        .into_iter()
        .find(|role| bar.shows_role(name, *role))
        .unwrap_or_else(|| panic!("no popup menu item {name:?}"));
    bar.click_role(name, role);
}

/// The views of the panel and of its pop-up, as `ui.panelView` answers them.
fn views(app: &mut VectorcraftApp, panel: &str) -> [Value; 2] {
    [false, true].map(|popup| app.run("ui.panelView", json!({"panel": panel, "popup": popup})).unwrap()["view"].clone())
}
