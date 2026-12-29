/// One app frame with `events`, a moment after the last.
fn app_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let time = ctx.input(|i| i.time) + 0.05;
    crate::testing::app_frame(app, ctx, egui::RawInput { time: Some(time), focused: true, events, ..Default::default() });
}

/// The rectangle of the control named `name`, as automation finds it; `None` when no control has that name.
fn find(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) -> Option<Vec<f64>> {
    let (find, _) = craft::automation::ControlRequest::new("ui.find", json!({"name": name}));
    match crate::control::handle(app, ctx, &find) {
        craft::automation::Reply::Done(r) if r["ok"] == true => r["result"]["rect"].as_array().map(|r| r.iter().filter_map(Value::as_f64).collect()),
        _ => None,
    }
}

/// Double-clicks the Color Table's cell of `hex` in drawn frames, as a user opens it, and gives the Color Picker the
/// app opens over the dialog for it.
fn open_cell(app: &mut VectorcraftApp, ctx: &egui::Context, hex: &str) -> craft::ui::dialog::DialogId {
    let parent = id(app);
    // The dialog centres itself again as its panes and table fill in: the cell is clicked once it stays put.
    // The cells are named by their index and colour.
    let mut rect = None;
    for _ in 0..20 {
        app_frame(app, ctx, vec![]);
        let now = (0..256).find_map(|i| find(app, ctx, &format!("{i} {hex}")));
        if now.is_some() && now == rect {
            break;
        }
        rect = now;
    }
    let rect = rect.unwrap_or_else(|| panic!("the table shows {hex}"));
    let at = egui::pos2((rect[0] + rect[2] / 2.0) as f32, (rect[1] + rect[3] / 2.0) as f32);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    for events in [
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
        vec![button(true)],
        vec![button(false)],
        vec![],
        vec![],
        vec![],
    ] {
        app_frame(app, ctx, events);
    }
    let top = host(app).with(|h| h.open_dialogs().pop()).expect("a dialog is open");
    assert_eq!(top.parent, Some(parent), "the Color Picker opens over the dialog: {top:?}");
    top.id
}
