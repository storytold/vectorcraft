/// English and two translated interface languages, one of them with another script.
fn some_languages() -> [crate::i18n::Lang; 3] {
    [crate::i18n::Lang::EN, crate::i18n::Lang::from_code("de").expect("de registered"), crate::i18n::Lang::from_code("ja").expect("ja registered")]
}

fn app_with_two_rectangles() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    for x in [10, 60] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
    }
    app
}

/// Returns the number of steps to undo and to redo.
fn depth(app: &VectorcraftApp) -> (usize, usize) {
    let h = &app.session.active().unwrap().history;
    (h.undo.len(), h.redo.len())
}

/// An app whose document has forty overlapping rectangles.
fn app_with_a_row_of_rectangles() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 200})).unwrap();
    for x in (0..400).step_by(10) {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app
}

/// Clicks the art of [`app_with_a_row_of_rectangles`] with the Shape Builder tool, whose edit
/// then waits to be applied.
fn start_tool_edit(s: &mut vectorcraft_engine::Session) {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    s.execute("select.all", &json!({})).unwrap();
    let view = vectorcraft_engine::ViewInfo::default();
    s.select_tool("shapeBuilder", view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 10.0), view).unwrap();
    s.tool_poll(view, true).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 15.0, 10.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 15.0, 10.0), view).unwrap();
    assert!(s.tool_waiting());
    assert!(!s.in_interaction());
}

fn history_harness(app: VectorcraftApp) -> Panel {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(260.0, 400.0));
    panel.frame();
    panel
}

fn row_menu_harness(app: VectorcraftApp, row: usize) -> Panel {
    let mut panel = history_harness(app);
    panel.secondary_click_nth(Role::LIST_ITEM, row);
    panel
}
