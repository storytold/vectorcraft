/// The rect of the one dialog shown.
fn dialog_rect(h: &ThreeD) -> egui::Rect {
    let dialogs = h.fixture.by_role(craft::ui::contract::Role::DIALOG);
    assert_eq!(dialogs.len(), 1, "the 3D dialog is the one dialog shown");
    dialogs[0].rect
}

fn localized_drawing() -> ThreeD {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.prefs.interface_language = "de".to_owned();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    ThreeD::new(app)
}

fn open_localized_dialog(effect: &str, room: egui::Vec2) -> ThreeD {
    let mut h = localized_drawing();
    h.fixture.window(room);
    h.settle();
    h.open(json!({"effect": effect, "item": null}));
    h
}

fn assert_footer_inside(h: &ThreeD, dialog: egui::Rect, effect: &str, page: &str) {
    for label in ["OK", tl!("Cancel")] {
        let rect = h.target(label).rect;
        assert!(rect.is_positive() && dialog.contains_rect(rect), "{effect} {page}: {label} {rect:?} in {dialog:?}");
    }
}
