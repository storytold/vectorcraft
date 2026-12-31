/// The panel of `app`, drawn and settled.
fn panel_of(app: VectorcraftApp) -> (Fixture, Rc<RefCell<VectorcraftApp>>) {
    let app = Rc::new(RefCell::new(app));
    let drawn = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| show(&mut drawn.borrow_mut(), ui));
    fixture.room(egui::vec2(520.0, 520.0));
    *app.borrow_mut().ui_ctx_mut() = Some(fixture.ctx().clone());
    fixture.settle();
    (fixture, app)
}

/// A panel of the set "Moves", whose action "Mixed" holds two moves, the second with its dialog on, and a copy.
fn dialog_panel() -> (Fixture, Rc<RefCell<VectorcraftApp>>) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui.actions = ActionList::new();
    let step = |dx: u32| ("object.move", json!({"dx": dx, "dy": 0}));
    tests_support::push_set(&mut app, "Moves", vec![tests_support::action("Mixed", &[step(1), step(2), ("edit.copy", json!({}))])]);
    app.ui.actions.set_dialog(0, 1, true).unwrap();
    app.ui.actions_panel.expanded.insert("Mixed".into());
    panel_of(app)
}
