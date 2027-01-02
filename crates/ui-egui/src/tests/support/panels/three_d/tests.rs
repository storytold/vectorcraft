/// An app with a selected blue square.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("paint.setFill", json!({"color": "#338ad6"})).unwrap();
    app
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// `app` drawn by the panel in a trial that runs frame by frame, and the handle the trial reads the app through.
fn shown(app: VectorcraftApp) -> (Rc<RefCell<VectorcraftApp>>, Fixture) {
    let app = Rc::new(RefCell::new(app));
    let drawn = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| show(&mut drawn.borrow_mut(), ui));
    fixture.settle();
    (app, fixture)
}

/// The panel's controls, drawn once with the accessibility tree on.
fn controls(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<egui::accesskit::Node> {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(app, ui));
    out.textures_delta.clear();
    out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
}

/// The control named `label`: a row's side label carries the same name, in no set order among the nodes.
fn named<'a>(nodes: &'a [egui::accesskit::Node], label: &str) -> &'a egui::accesskit::Node {
    nodes.iter().find(|n| n.role() != egui::accesskit::Role::Label && n.label() == Some(label)).unwrap_or_else(|| panic!("no {label:?}"))
}

fn symbols(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().unwrap().doc.symbols.iter().map(|symbol| symbol.name.clone()).collect()
}

/// Answers Yes to the open delete question.
fn answer_yes(panel: &mut crate::tests::panel_harness::Panel) {
    let ctx = panel.ctx().clone();
    {
        let mut app = panel.app();
        let host = app.dialogs().expect("a window");
        let id = host.with(|h| h.open_dialogs()).last().expect("a delete question").id;
        host.with(|h| {
            h.set_json_field(&ctx, id, "choice", json!(craft::ui::dialog::PromptChoice::Proceed)).unwrap();
            h.confirm_by_id(&ctx, id)
        });
        crate::dialogs::host::pump(&mut app, &ctx);
    }
    panel.frame();
}

/// An app with a square given Extrude & Bevel with `params`, and the panel on its Lighting page.
fn lighting(params: Value) -> (Rc<RefCell<VectorcraftApp>>, Fixture) {
    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": params})).unwrap();
    *app.three_d_page_mut() = "lighting".into();
    let (app, mut fixture) = shown(app);
    // As tall as a docked panel: the button below the sphere sits past a 300-point room's bottom.
    fixture.room(egui::vec2(400.0, crate::tests::panel_harness::ROOM.y)).settle();
    (app, fixture)
}

/// The panel on its page `page` with the app's dialogs over it, for a test that answers the Color Picker.
fn with_dialogs(mut app: VectorcraftApp, page: &str) -> crate::tests::panel_harness::Panel {
    *app.three_d_page_mut() = page.into();
    let mut panel = crate::tests::panel_harness::Panel::showing(app, |app, ui| {
        show(app, ui);
        crate::tests::picks::dialogs(app, ui);
    });
    panel.room(egui::vec2(1000.0, 1600.0));
    panel
}

/// Presses the color well `name`, which opens the Color Picker, and returns the picker.
fn press_well(panel: &mut crate::tests::panel_harness::Panel, name: &str) -> craft::ui::dialog::DialogId {
    panel.click_role(name, craft::ui::contract::Role::COLOR_WELL);
    panel.frame();
    let app = panel.app();
    app.picker_ids().last().copied().unwrap_or_else(|| panic!("{name} opened no Color Picker"))
}

/// Closes `picker` with OK on `color`, or with Cancel after `color` was entered when `keep` is false.
fn close_picker(panel: &mut crate::tests::panel_harness::Panel, picker: craft::ui::dialog::DialogId, color: &str, keep: bool) {
    let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
    dialogs.with(|h| h.set_json_field(&ctx, picker, "color", json!(color))).unwrap();
    panel.frame();
    assert!(dialogs.with(|h| if keep { h.confirm_by_id(&ctx, picker) } else { h.cancel_by_id(&ctx, picker) }));
    panel.frame();
    panel.frame();
    assert!(panel.app().picker_ids().is_empty(), "the picker closed");
}

/// The lighting widget's part for light `n` (from 1): its screen-reader name and the control to press.
fn light(fixture: &Fixture, n: usize) -> (String, craft::ui::testing::Target) {
    let tree = fixture.tree();
    let prefix = format!("Light {n}:");
    let key = tree
        .keys()
        .into_iter()
        .find(|key| tree.name_of(*key).is_some_and(|name| name.starts_with(&prefix)))
        .unwrap_or_else(|| panic!("no lighting widget part for light {n}"));
    (tree.name_of(key).unwrap_or_default().to_string(), fixture.target(key).unwrap())
}

/// The panel with the window's dialogs run and their held answers applied, as in the app's frame.
fn show_with_dialogs(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    *app.ui_ctx_mut() = Some(ui.ctx().clone());
    show(app, ui);
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    crate::dialogs::host::pump(app, ui.ctx());
}

/// Object `id`'s 3D effect's render settings.
fn render_of(app: &VectorcraftApp, id: u64) -> Value {
    app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["render"].clone()
}
