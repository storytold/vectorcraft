fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app
}

/// Shift-clicks the chip named `chip`, which opens its Color Mixer. The chips come before the Color panel's wells of
/// the same names.
fn open_mixer(panel: &mut Panel, chip: &str) {
    panel.click_role_with(chip, Role::COLOR_WELL, Modifiers::SHIFT);
    assert!(panel.shows("Panel menu") && panel.shows_role(chip, Role::DIALOG), "the {chip} chip's Color Mixer is open");
}
